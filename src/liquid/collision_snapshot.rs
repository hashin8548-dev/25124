//! Revision-safe GPU consumer for voxel collision snapshot v2.
//!
//! Agent 1 owns canonical chunks, the block registry, and collision shape table.
//! This module borrows those owners only long enough to validate and pack one
//! immutable snapshot. It owns only solver-ABI bytes and GPU staging buffers.
//! It is intentionally not wired to the prediction probe or production graph.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[cfg(test)]
use std::time::Duration;

use bevy::{
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::{
            Buffer, BufferDescriptor, BufferInitDescriptor, BufferUsages, CommandEncoderDescriptor,
            PollType,
        },
        renderer::{RenderDevice, RenderQueue},
    },
};

use crate::voxel::{
    BlockPosition, BlockStateRegistry, CollisionShape, VoxelChunkEventFeed, VoxelChunkNoticeBatch,
    VoxelCollisionSnapshot, VoxelSnapshotAvailability, VoxelSnapshotSample, VoxelWorldEpoch,
    VoxelWorldOwner,
};

const SNAPSHOT_VERSION: u32 = 2;
const SOLVER_DIMS: [u32; 3] = [128, 96, 128];
const SOURCE_CHUNK_EDGE_BLOCKS: i64 = 16;
const SOURCE_CHUNKS_PER_TILE: i64 = 8;
const SOURCE_SHAPE_CAPACITY: usize = 4096;
const SOURCE_SHAPE_COLUMNS: usize = 256;
const SOURCE_SHAPE_WORDS: usize = 128;
#[cfg(test)]
const MAX_GPU_WAIT: Duration = Duration::from_secs(30);

/// Coherent owner token. The world owner must read this token and the event-feed
/// cursor in the same synchronization/epoch as it acquires the borrowed snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollisionSnapshotRevision {
    pub world_id: String,
    pub world_revision: u64,
    pub shape_table_revision: u64,
    pub absolute_rebase_origin: BlockPosition,
    /// Latest VoxelChunkEventFeed sequence captured in the same owner epoch.
    pub event_feed_sequence: u64,
    /// Monotonic immutable publication sequence from Agent 1's production owner.
    pub owner_epoch_sequence: u64,
}

/// Supplies the current live world/shape/rebase token at every race boundary.
pub trait CollisionRevisionSource: Sync {
    /// Holds the owner's epoch read guard for the entire callback. Implementations must
    /// protect world ID/revision, shape revision, rebase origin and feed sequence
    /// with one coherent owner lock until the callback returns.
    fn with_current_revision<R>(
        &self,
        accept: impl FnOnce(&CollisionSnapshotRevision) -> R,
    ) -> Result<R, String>;

    fn current_revision(&self) -> Result<CollisionSnapshotRevision, String> {
        self.with_current_revision(Clone::clone)
    }
}

/// Read-only event-feed interface. The locked implementation is useful when the
/// owner publishes notices from another thread while an upload is in flight.
pub trait CollisionEventSource: Sync {
    fn latest_sequence(&self) -> u64;
    fn events_after(&self, sequence: u64) -> VoxelChunkNoticeBatch;
}

impl CollisionEventSource for VoxelChunkEventFeed {
    fn latest_sequence(&self) -> u64 {
        VoxelChunkEventFeed::latest_sequence(self)
    }

    fn events_after(&self, sequence: u64) -> VoxelChunkNoticeBatch {
        VoxelChunkEventFeed::events_after(self, sequence)
    }
}

impl CollisionEventSource for Arc<Mutex<VoxelChunkEventFeed>> {
    fn latest_sequence(&self) -> u64 {
        self.lock()
            .expect("collision event feed mutex poisoned")
            .latest_sequence()
    }

    fn events_after(&self, sequence: u64) -> VoxelChunkNoticeBatch {
        self.lock()
            .expect("collision event feed mutex poisoned")
            .events_after(sequence)
    }
}

/// One immutable production owner epoch. Its canonical region, registry, shape
/// table, availability set and event history remain owned by Agent 1.
#[derive(Clone)]
struct PinnedVoxelWorldEpoch(Arc<VoxelWorldEpoch>);

fn collision_revision_from_epoch(epoch: &VoxelWorldEpoch) -> CollisionSnapshotRevision {
    CollisionSnapshotRevision {
        world_id: epoch.world_id().to_owned(),
        world_revision: epoch.world_revision(),
        shape_table_revision: epoch.shape_table_revision(),
        absolute_rebase_origin: epoch.absolute_rebase_origin(),
        event_feed_sequence: epoch.event_feed_sequence(),
        owner_epoch_sequence: epoch.owner_epoch_sequence(),
    }
}

impl CollisionRevisionSource for VoxelWorldOwner {
    fn with_current_revision<R>(
        &self,
        accept: impl FnOnce(&CollisionSnapshotRevision) -> R,
    ) -> Result<R, String> {
        self.with_current_epoch(|epoch| {
            let revision = collision_revision_from_epoch(epoch);
            accept(&revision)
        })
    }
}

impl CollisionEventSource for PinnedVoxelWorldEpoch {
    fn latest_sequence(&self) -> u64 {
        self.0.event_feed_sequence()
    }

    fn events_after(&self, sequence: u64) -> VoxelChunkNoticeBatch {
        // This is the chunk lifecycle cursor, not the distinct owner publication
        // sequence. Both values are pinned together by the immutable epoch.
        self.0.chunk_event_feed().events_after(sequence)
    }
}

#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
pub struct CollisionSnapshotOwner {
    owner: Option<Arc<VoxelWorldOwner>>,
    /// Explicit ABI overrides are optional; the default map is derived from the current
    /// epoch registry on every snapshot generation, so catalogue revisions cannot stale it.
    source_kinds: Option<Arc<BTreeMap<String, u8>>>,
}

impl CollisionSnapshotOwner {
    /// Install the Agent 1 production owner and an explicit source-kind mapping.
    /// The mapping is solver ABI metadata; it does not mutate the voxel registry.
    pub fn set_owner(&mut self, owner: Arc<VoxelWorldOwner>, source_kinds: BTreeMap<String, u8>) {
        self.owner = Some(owner);
        self.source_kinds = Some(Arc::new(source_kinds));
    }

    /// Install the production owner and derive solver kind sentinels from its canonical
    /// registry for each immutable epoch. Shape IDs carry the actual collision geometry.
    pub fn set_owner_from_registry(&mut self, owner: Arc<VoxelWorldOwner>) {
        self.owner = Some(owner);
        self.source_kinds = None;
    }

    pub fn clear_owner(&mut self) {
        self.owner = None;
        self.source_kinds = None;
    }

    /// Return the currently accepted collision allocation only after revalidating its owner
    /// revision, event cursor, and generation. The lease pins the allocation while a bind group
    /// references it; dispatch still acquires a separate queue-completion lease.
    pub fn active_buffer_lease(
        &self,
        consumer: &CollisionSnapshotGpuConsumer,
    ) -> Option<CollisionSnapshotBufferLease> {
        let owner = self.owner.as_ref()?;
        let epoch = owner.read_epoch().ok()?;
        let events = PinnedVoxelWorldEpoch(epoch);
        consumer.active_buffer_lease(&events, owner.as_ref())
    }

    /// Keep the owner epoch locked through the actual PBF queue submission. This is the
    /// dispatch-side counterpart to active_buffer_lease used while preparing bind groups.
    pub fn with_active_buffer_for_dispatch<R>(
        &self,
        consumer: &CollisionSnapshotGpuConsumer,
        render_queue: &RenderQueue,
        dispatch: impl FnOnce(&Buffer, &CollisionSnapshotBufferTag) -> R,
    ) -> Option<R> {
        let owner = self.owner.as_ref()?;
        let epoch = owner.read_epoch().ok()?;
        let events = PinnedVoxelWorldEpoch(epoch);
        consumer.with_active_buffer_for_dispatch(render_queue, &events, owner.as_ref(), dispatch)
    }

    pub fn has_owner(&self) -> bool {
        self.owner.is_some()
    }
}

/// Per-chunk owner revisions retained with the GPU allocation's identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollisionChunkRevision {
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
}

/// Immutable identity of one completely packed solver collision allocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollisionSnapshotBufferTag {
    pub generation: u64,
    pub world_id: String,
    pub world_revision: u64,
    pub shape_table_revision: u64,
    pub absolute_rebase_origin: BlockPosition,
    pub dimensions: [u32; 3],
    pub shape_record_count: u32,
    pub source_chunk_origin: [i64; 2],
    pub source_chunk_revisions: Vec<CollisionChunkRevision>,
    pub event_feed_sequence: u64,
    /// None only for the isolated low-level fixtures built without Agent 1's owner.
    pub owner_epoch_sequence: Option<u64>,
}

/// Receipt issued only after the queue submission completes and the owner's live
/// token, event cursor, and generation are revalidated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuCollisionUploadReceipt {
    pub tag: CollisionSnapshotBufferTag,
    pub uploaded_bytes: usize,
    pub gpu_submission_completed: bool,
    pub accepted_as_active: bool,
}

/// One GPU allocation remains pinned while a dispatch lease or retired-list
/// reference exists. Allocations are never recycled into a new generation.
struct CollisionBufferAllocation {
    buffer: Buffer,
    tag: CollisionSnapshotBufferTag,
    in_flight_dispatches: AtomicUsize,
    retired: AtomicBool,
}

#[derive(Clone)]
struct ActiveCollisionBuffer {
    allocation: Arc<CollisionBufferAllocation>,
}

/// Strong allocation reference held by a prepared PBF bind group. The queue dispatch path
/// takes an additional independent completion lease before submitting compute work.
#[derive(Clone)]
pub struct CollisionSnapshotBufferLease {
    allocation: Arc<CollisionBufferAllocation>,
}

impl CollisionSnapshotBufferLease {
    pub fn buffer(&self) -> &Buffer {
        &self.allocation.buffer
    }

    pub fn tag(&self) -> &CollisionSnapshotBufferTag {
        &self.allocation.tag
    }
}

struct PendingCollisionUpload {
    allocation: Arc<CollisionBufferAllocation>,
    staging: Buffer,
    completed: Arc<AtomicBool>,
    uploaded_bytes: usize,
}

#[derive(Default)]
struct ConsumerState {
    generation: u64,
    event_cursor: u64,
    cursor_initialized: bool,
    needs_resnapshot: bool,
    active: Option<ActiveCollisionBuffer>,
    pending: Vec<PendingCollisionUpload>,
    retired: Vec<Arc<CollisionBufferAllocation>>,
    owner_world_id: Option<String>,
    last_attempt_revision: Option<CollisionSnapshotRevision>,
}

#[derive(Clone)]
struct PackedCollisionSnapshot {
    tag: CollisionSnapshotBufferTag,
    bytes: Arc<[u8]>,
}

/// The returned generation token identifies an in-flight upload, not an active
/// collision world. A receipt is issued only after later-frame acceptance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionSnapshotUploadTicket {
    pub generation: u64,
    pub uploaded_bytes: usize,
}

/// Solver-side staging consumer. The shared state is extracted into RenderApp;
/// the main world never owns or duplicates Agent 1's canonical voxel data.
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
pub struct CollisionSnapshotGpuConsumer {
    state: Arc<Mutex<ConsumerState>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UploadPhase {
    Acquired,
    MidPack,
    Packed,
    BeforeSubmission,
    SubmittingUnderEpoch,
    Submitted,
    Completed,
}

impl CollisionSnapshotGpuConsumer {
    pub fn generation(&self) -> u64 {
        self.state
            .lock()
            .expect("collision consumer mutex poisoned")
            .generation
    }

    pub fn pending_upload_count(&self) -> usize {
        self.state.lock().map_or(0, |state| state.pending.len())
    }

    pub fn retired_allocation_count(&self) -> usize {
        self.state.lock().map_or(0, |state| state.retired.len())
    }

    pub fn is_ready(&self) -> bool {
        let state = self
            .state
            .lock()
            .expect("collision consumer mutex poisoned");
        !state.needs_resnapshot && state.active.is_some()
    }

    /// Submit a tagged collision upload without waiting for GPU completion.
    pub fn stage_snapshot(
        &self,
        render_device: &RenderDevice,
        render_queue: &RenderQueue,
        snapshot: &VoxelCollisionSnapshot<'_>,
        captured_event_sequence: u64,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
        source_kinds: &BTreeMap<String, u8>,
    ) -> Result<CollisionSnapshotUploadTicket, String> {
        self.stage_snapshot_inner(
            render_device,
            render_queue,
            snapshot,
            captured_event_sequence,
            events,
            live_revision,
            source_kinds,
            |_| {},
        )
    }

    #[cfg(test)]
    fn stage_snapshot_with_hook(
        &self,
        render_device: &RenderDevice,
        render_queue: &RenderQueue,
        snapshot: &VoxelCollisionSnapshot<'_>,
        captured_event_sequence: u64,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
        source_kinds: &BTreeMap<String, u8>,
        hook: impl FnMut(UploadPhase),
    ) -> Result<CollisionSnapshotUploadTicket, String> {
        self.stage_snapshot_inner(
            render_device,
            render_queue,
            snapshot,
            captured_event_sequence,
            events,
            live_revision,
            source_kinds,
            hook,
        )
    }

    fn stage_snapshot_inner(
        &self,
        render_device: &RenderDevice,
        render_queue: &RenderQueue,
        snapshot: &VoxelCollisionSnapshot<'_>,
        captured_event_sequence: u64,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
        source_kinds: &BTreeMap<String, u8>,
        mut hook: impl FnMut(UploadPhase),
    ) -> Result<CollisionSnapshotUploadTicket, String> {
        let captured_revision = live_revision.with_current_revision(|revision| {
            validate_snapshot_token(snapshot, revision)?;
            if revision.event_feed_sequence != captured_event_sequence
                || events.latest_sequence() != captured_event_sequence
            {
                return Err(
                    "snapshot, owner revision and event-feed cursor are not one epoch".to_owned(),
                );
            }
            Ok(revision.clone())
        })??;

        let (tile_origin, _) = validate_tile(snapshot)?;
        let generation = self.begin_generation(captured_revision)?;
        hook(UploadPhase::Acquired);
        self.check_live(generation, tile_origin, snapshot, events, live_revision)?;

        let packed = pack_snapshot(
            snapshot,
            generation,
            captured_event_sequence,
            source_kinds,
            || hook(UploadPhase::MidPack),
        )?;
        hook(UploadPhase::Packed);
        self.check_live(
            generation,
            packed.tag.source_chunk_origin,
            snapshot,
            events,
            live_revision,
        )?;

        let uploaded_bytes = packed.bytes.len();
        let byte_size = u64::try_from(uploaded_bytes)
            .map_err(|_| "packed collision payload exceeds u64 buffer size".to_owned())?;
        if byte_size == 0 || byte_size > render_device.limits().max_buffer_size {
            return Err(format!(
                "packed collision payload size {byte_size} exceeds device buffer limit {}",
                render_device.limits().max_buffer_size
            ));
        }

        let staging = render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("25124 collision snapshot upload staging"),
            contents: &packed.bytes,
            usage: BufferUsages::COPY_SRC,
        });
        let target = render_device.create_buffer(&BufferDescriptor {
            label: Some("25124 revision-tagged solver collision snapshot"),
            size: byte_size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let allocation = Arc::new(CollisionBufferAllocation {
            buffer: target,
            tag: packed.tag,
            in_flight_dispatches: AtomicUsize::new(0),
            retired: AtomicBool::new(false),
        });
        let mut encoder =
            render_device
                .wgpu_device()
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("25124 collision snapshot upload"),
                });
        encoder.copy_buffer_to_buffer(&staging, 0, &allocation.buffer, 0, byte_size);
        let completed = Arc::new(AtomicBool::new(false));

        // Keep the owner epoch locked through queue submission and completion
        // callback registration, so owner publication cannot slip between them.
        hook(UploadPhase::BeforeSubmission);
        live_revision.with_current_revision(|current| {
            let latest = events.latest_sequence();
            let mut state = self
                .state
                .lock()
                .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
            let valid = tag_matches_revision(&allocation.tag, current)
                && current.event_feed_sequence == latest
                && state.event_cursor == latest
                && state.generation == generation
                && state.needs_resnapshot;
            if !valid {
                if state.generation == generation {
                    state.generation = state.generation.wrapping_add(1).max(1);
                    state.event_cursor = latest;
                    state.cursor_initialized = true;
                    state.needs_resnapshot = true;
                    retire_active(&mut state);
                }
                return Err(
                    "collision owner/feed/generation changed before GPU submission".to_owned(),
                );
            }

            hook(UploadPhase::SubmittingUnderEpoch);
            render_queue.submit([encoder.finish()]);
            let completion_flag = Arc::clone(&completed);
            render_queue.on_submitted_work_done(move || {
                completion_flag.store(true, Ordering::Release);
            });
            state.pending.push(PendingCollisionUpload {
                allocation: Arc::clone(&allocation),
                staging,
                completed,
                uploaded_bytes,
            });
            Ok(())
        })??;
        hook(UploadPhase::Submitted);

        Ok(CollisionSnapshotUploadTicket {
            generation,
            uploaded_bytes,
        })
    }

    /// Poll GPU callbacks once without blocking, then validate and activate any
    /// completed upload under the live owner epoch.
    pub fn poll_pending_uploads(
        &self,
        render_device: &RenderDevice,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
    ) -> Result<Vec<GpuCollisionUploadReceipt>, String> {
        render_device
            .poll(PollType::Poll)
            .map_err(|error| format!("non-blocking collision GPU poll failed: {error}"))?;
        self.accept_completed_uploads(events, live_revision)
    }

    fn accept_completed_uploads(
        &self,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
    ) -> Result<Vec<GpuCollisionUploadReceipt>, String> {
        let completed = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
            let mut pending_uploads = std::mem::take(&mut state.pending);
            let mut ready = Vec::new();
            for pending in pending_uploads.drain(..) {
                if pending.completed.load(Ordering::Acquire) {
                    ready.push(pending);
                } else {
                    state.pending.push(pending);
                }
            }
            ready
        };

        let mut receipts = Vec::with_capacity(completed.len());
        for pending in completed {
            let tag = &pending.allocation.tag;
            let generation = tag.generation;
            if self.generation() != generation {
                continue;
            }
            if self.sync_events(generation, tag, events).is_err() {
                continue;
            }

            let accepted = live_revision.with_current_revision(|current| {
                let latest = events.latest_sequence();
                let Ok(mut state) = self.state.lock() else {
                    return false;
                };
                let valid = tag_matches_revision(tag, current)
                    && current.event_feed_sequence == latest
                    && state.event_cursor == latest
                    && state.generation == generation
                    && state.needs_resnapshot;
                if !valid {
                    if state.generation == generation {
                        state.generation = state.generation.wrapping_add(1).max(1);
                        state.event_cursor = latest;
                        state.cursor_initialized = true;
                        state.needs_resnapshot = true;
                        retire_active(&mut state);
                    }
                    return false;
                }
                retire_active(&mut state);
                state.active = Some(ActiveCollisionBuffer {
                    allocation: Arc::clone(&pending.allocation),
                });
                state.needs_resnapshot = false;
                true
            })?;
            if accepted {
                info!(
                    "[LIQUID COLLISION] accepted generation={} world={} owner_epoch={} chunk_feed={} shape_revision={} bytes={}",
                    generation,
                    tag.world_id,
                    tag.owner_epoch_sequence.unwrap_or_default(),
                    tag.event_feed_sequence,
                    tag.shape_table_revision,
                    pending.uploaded_bytes,
                );
                receipts.push(GpuCollisionUploadReceipt {
                    tag: pending.allocation.tag.clone(),
                    uploaded_bytes: pending.uploaded_bytes,
                    gpu_submission_completed: true,
                    accepted_as_active: true,
                });
            }
            // Keep the staging allocation alive through its upload completion.
            drop(pending.staging);
        }
        self.collect_retired_buffers();
        Ok(receipts)
    }

    /// Clone the accepted allocation under the same owner/feed/generation validation used
    /// for dispatch. The caller must retain the returned lease while a GPU bind group refers
    /// to the buffer; the dispatch method adds a submission-completion lease separately.
    pub fn active_buffer_lease(
        &self,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
    ) -> Option<CollisionSnapshotBufferLease> {
        let (generation, tag) = {
            let state = self.state.lock().ok()?;
            if state.needs_resnapshot {
                return None;
            }
            let active = state.active.as_ref()?;
            (
                active.allocation.tag.generation,
                active.allocation.tag.clone(),
            )
        };
        if self.sync_events(generation, &tag, events).is_err() {
            self.invalidate_generation(generation, events.latest_sequence());
            return None;
        }

        live_revision
            .with_current_revision(|revision| {
                let latest = events.latest_sequence();
                let mut state = self.state.lock().ok()?;
                if !tag_matches_revision(&tag, revision)
                    || revision.event_feed_sequence != latest
                    || state.event_cursor != latest
                    || state.generation != generation
                    || state.needs_resnapshot
                    || state
                        .active
                        .as_ref()
                        .is_none_or(|active| active.allocation.tag.generation != generation)
                {
                    if state.generation == generation {
                        state.generation = state.generation.wrapping_add(1).max(1);
                        state.event_cursor = latest;
                        state.cursor_initialized = true;
                        state.needs_resnapshot = true;
                        retire_active(&mut state);
                    }
                    return None;
                }
                Some(CollisionSnapshotBufferLease {
                    allocation: Arc::clone(&state.active.as_ref()?.allocation),
                })
            })
            .ok()
            .flatten()
    }

    /// Submit collision-dependent GPU work while the owner epoch is locked. The
    /// dispatch lease is released only by a queue-completion callback.
    pub fn with_active_buffer_for_dispatch<R>(
        &self,
        render_queue: &RenderQueue,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
        dispatch: impl FnOnce(&Buffer, &CollisionSnapshotBufferTag) -> R,
    ) -> Option<R> {
        let (generation, tag) = {
            let state = self.state.lock().ok()?;
            if state.needs_resnapshot {
                return None;
            }
            let active = state.active.as_ref()?;
            (
                active.allocation.tag.generation,
                active.allocation.tag.clone(),
            )
        };
        if self.sync_events(generation, &tag, events).is_err() {
            self.invalidate_generation(generation, events.latest_sequence());
            return None;
        }

        live_revision
            .with_current_revision(|revision| {
                let latest = events.latest_sequence();
                let mut state = self.state.lock().ok()?;
                if !tag_matches_revision(&tag, revision)
                    || revision.event_feed_sequence != latest
                    || state.event_cursor != latest
                    || state.generation != generation
                    || state.needs_resnapshot
                    || state
                        .active
                        .as_ref()
                        .is_none_or(|active| active.allocation.tag.generation != generation)
                {
                    if state.generation == generation {
                        state.generation = state.generation.wrapping_add(1).max(1);
                        state.event_cursor = latest;
                        state.cursor_initialized = true;
                        state.needs_resnapshot = true;
                        retire_active(&mut state);
                    }
                    return None;
                }
                let allocation = Arc::clone(&state.active.as_ref()?.allocation);
                allocation
                    .in_flight_dispatches
                    .fetch_add(1, Ordering::AcqRel);

                // Keep the owner epoch guard held for the real queue-submit callback.
                let result = dispatch(&allocation.buffer, &allocation.tag);
                let dispatch_lease = Arc::clone(&allocation);
                render_queue.on_submitted_work_done(move || {
                    dispatch_lease
                        .in_flight_dispatches
                        .fetch_sub(1, Ordering::AcqRel);
                });
                Some(result)
            })
            .ok()
            .flatten()
    }

    fn begin_generation(&self, revision: CollisionSnapshotRevision) -> Result<u64, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
        let new_world = state
            .owner_world_id
            .as_deref()
            .is_some_and(|current| current != revision.world_id);
        if new_world {
            // Event cursors are namespaced by world. A new world's sequence may
            // legitimately restart at zero and must not be treated as regression.
            state.event_cursor = revision.event_feed_sequence;
            state.cursor_initialized = true;
            state.last_attempt_revision = None;
            retire_active(&mut state);
        } else if state.cursor_initialized && revision.event_feed_sequence < state.event_cursor {
            return Err(format!(
                "snapshot event sequence {} predates consumer cursor {}",
                revision.event_feed_sequence, state.event_cursor
            ));
        }
        state.generation = state.generation.wrapping_add(1).max(1);
        state.event_cursor = revision.event_feed_sequence;
        state.cursor_initialized = true;
        state.needs_resnapshot = true;
        state.owner_world_id = Some(revision.world_id.clone());
        state.last_attempt_revision = Some(revision);
        retire_active(&mut state);
        Ok(state.generation)
    }

    fn ensure_generation(&self, generation: u64) -> Result<(), String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
        if state.generation != generation {
            return Err(format!(
                "collision candidate has stale generation {generation}; current generation is {}",
                state.generation
            ));
        }
        if !state.needs_resnapshot {
            return Err("collision candidate is no longer awaiting acceptance".to_owned());
        }
        Ok(())
    }

    fn check_live(
        &self,
        generation: u64,
        tile_origin: [i64; 2],
        snapshot: &VoxelCollisionSnapshot<'_>,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
    ) -> Result<(), String> {
        self.ensure_generation(generation)?;
        let tag = CollisionSnapshotBufferTag {
            generation,
            world_id: snapshot.world_id().to_owned(),
            world_revision: snapshot.world_revision(),
            shape_table_revision: snapshot.shape_table_revision(),
            absolute_rebase_origin: snapshot.origin(),
            dimensions: snapshot.dimensions(),
            shape_record_count: u32::try_from(snapshot.shape_table().records().len())
                .unwrap_or(u32::MAX),
            source_chunk_origin: tile_origin,
            source_chunk_revisions: Vec::new(),
            event_feed_sequence: snapshot.event_feed_sequence().unwrap_or(0),
            owner_epoch_sequence: snapshot.owner_epoch_sequence(),
        };
        self.sync_events(generation, &tag, events)?;
        let validation = live_revision.with_current_revision(|current| {
            let latest = events.latest_sequence();
            let state = self
                .state
                .lock()
                .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
            if !snapshot.matches_revision(
                &current.world_id,
                current.world_revision,
                current.shape_table_revision,
            ) || current.absolute_rebase_origin != snapshot.origin()
                || current.event_feed_sequence != latest
                || snapshot
                    .owner_epoch_sequence()
                    .is_some_and(|sequence| sequence != current.owner_epoch_sequence)
                || state.event_cursor != latest
            {
                return Err(
                    "world/shape/rebase/event-feed revision changed while staging collision data"
                        .to_owned(),
                );
            }
            Ok(())
        });
        if let Err(error) = validation {
            self.invalidate_generation(generation, events.latest_sequence());
            return Err(error);
        }
        Ok(())
    }

    fn sync_events(
        &self,
        generation: u64,
        tag: &CollisionSnapshotBufferTag,
        events: &impl CollisionEventSource,
    ) -> Result<(), String> {
        let cursor = {
            let state = self
                .state
                .lock()
                .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
            if state.generation != generation {
                return Err("collision event check belongs to a stale generation".to_owned());
            }
            state.event_cursor
        };
        let batch = events.events_after(cursor);
        if batch.resync_required {
            self.invalidate_generation(generation, batch.latest_sequence);
            return Err("collision event feed overran; full resnapshot required".to_owned());
        }
        if batch.latest_sequence < cursor {
            self.invalidate_generation(generation, batch.latest_sequence);
            return Err("collision event-feed sequence moved backwards".to_owned());
        }
        let relevant = batch.notices.iter().any(|notice| {
            notice.world_id == tag.world_id
                && (notice.world_revision != tag.world_revision
                    || chunk_in_tile(notice.source_chunk_coord, tag.source_chunk_origin))
        });
        if relevant {
            self.invalidate_generation(generation, batch.latest_sequence);
            return Err(
                "collision tile changed or unloaded; full snapshot replacement required".to_owned(),
            );
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "collision consumer mutex poisoned".to_owned())?;
        if state.generation != generation {
            return Err("collision event check was superseded".to_owned());
        }
        state.event_cursor = batch.latest_sequence;
        Ok(())
    }

    fn invalidate_generation(&self, generation: u64, latest_sequence: u64) {
        if let Ok(mut state) = self.state.lock()
            && state.generation == generation
        {
            state.generation = state.generation.wrapping_add(1).max(1);
            state.event_cursor = latest_sequence;
            state.cursor_initialized = true;
            state.needs_resnapshot = true;
            state.last_attempt_revision = None;
            retire_active(&mut state);
        }
    }

    pub(crate) fn invalidate_all(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.generation = state.generation.wrapping_add(1).max(1);
            state.event_cursor = 0;
            state.cursor_initialized = false;
            state.needs_resnapshot = true;
            state.owner_world_id = None;
            state.last_attempt_revision = None;
            retire_active(&mut state);
        }
        self.collect_retired_buffers();
    }

    fn needs_snapshot_for_revision(&self, revision: &CollisionSnapshotRevision) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if state.needs_resnapshot == false {
            return state.active.as_ref().is_none_or(|active| {
                !tag_matches_revision(&active.allocation.tag, revision)
                    || active.allocation.tag.event_feed_sequence != revision.event_feed_sequence
            });
        }
        if state.pending.iter().any(|pending| {
            tag_matches_revision(&pending.allocation.tag, revision)
                && pending.allocation.tag.event_feed_sequence == revision.event_feed_sequence
        }) {
            return false;
        }
        state.last_attempt_revision.as_ref() != Some(revision)
    }

    fn collect_retired_buffers(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.retired.retain(|allocation| {
                allocation.retired.load(Ordering::Acquire)
                    && (allocation.in_flight_dispatches.load(Ordering::Acquire) != 0
                        || Arc::strong_count(allocation) > 1)
            });
        }
    }

    fn poll_gpu_callbacks_and_retire(&self, render_device: &RenderDevice) {
        if let Err(error) = render_device.poll(PollType::Poll) {
            error!("Non-blocking collision GPU poll failed: {error}");
            return;
        }
        self.collect_retired_buffers();
    }

    #[cfg(test)]
    fn wait_for_upload_for_test(
        &self,
        render_device: &RenderDevice,
        ticket: CollisionSnapshotUploadTicket,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
    ) -> Result<GpuCollisionUploadReceipt, String> {
        render_device
            .poll(PollType::Wait {
                submission_index: None,
                timeout: Some(MAX_GPU_WAIT),
            })
            .map_err(|error| format!("test-only collision GPU wait failed: {error}"))?;
        let receipts = self.accept_completed_uploads(events, live_revision)?;
        receipts.into_iter().find(|receipt| receipt.tag.generation == ticket.generation)
            .ok_or_else(|| format!(
                "collision upload generation {} completed but was not accepted (current generation {})",
                ticket.generation, self.generation()
            ))
    }

    #[cfg(test)]
    fn wait_for_upload_for_test_with_hook(
        &self,
        render_device: &RenderDevice,
        ticket: CollisionSnapshotUploadTicket,
        events: &impl CollisionEventSource,
        live_revision: &impl CollisionRevisionSource,
        hook: impl FnOnce(UploadPhase),
    ) -> Result<GpuCollisionUploadReceipt, String> {
        render_device
            .poll(PollType::Wait {
                submission_index: None,
                timeout: Some(MAX_GPU_WAIT),
            })
            .map_err(|error| format!("test-only collision GPU wait failed: {error}"))?;
        hook(UploadPhase::Completed);
        let receipts = self.accept_completed_uploads(events, live_revision)?;
        receipts.into_iter().find(|receipt| receipt.tag.generation == ticket.generation)
            .ok_or_else(|| format!(
                "collision upload generation {} completed but was not accepted (current generation {})",
                ticket.generation, self.generation()
            ))
    }
}

fn retire_active(state: &mut ConsumerState) {
    if let Some(active) = state.active.take() {
        active.allocation.retired.store(true, Ordering::Release);
        state.retired.push(active.allocation);
    }
}

pub(super) struct CollisionSnapshotGpuPlugin;

impl Plugin for CollisionSnapshotGpuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CollisionSnapshotGpuConsumer>()
            .init_resource::<CollisionSnapshotOwner>()
            .add_plugins((
                ExtractResourcePlugin::<CollisionSnapshotGpuConsumer>::default(),
                ExtractResourcePlugin::<CollisionSnapshotOwner>::default(),
            ));
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app.add_systems(
                Render,
                prepare_collision_snapshot_gpu
                    .in_set(RenderSystems::Prepare)
                    .before(RenderSystems::PrepareBindGroups),
            );
        }
    }
}

/// One non-blocking render-frame step. The owner epoch is pinned once for
/// acquisition/packing/event history; live owner checks use the owner's RwLock
/// guard only for short submit, acceptance, and dispatch callbacks.
fn run_collision_snapshot_upload_step(
    render_device: &RenderDevice,
    render_queue: &RenderQueue,
    consumer: &CollisionSnapshotGpuConsumer,
    owner_resource: &CollisionSnapshotOwner,
) {
    let Some(owner) = owner_resource.owner.as_ref() else {
        consumer.invalidate_all();
        consumer.poll_gpu_callbacks_and_retire(render_device);
        return;
    };

    let epoch = match owner.read_epoch() {
        Ok(epoch) => epoch,
        Err(error) => {
            error!("Unable to acquire voxel owner epoch for collision snapshot: {error}");
            consumer.invalidate_all();
            consumer.poll_gpu_callbacks_and_retire(render_device);
            return;
        }
    };
    let revision = collision_revision_from_epoch(&epoch);
    let events = PinnedVoxelWorldEpoch(Arc::clone(&epoch));

    if let Err(error) = consumer.poll_pending_uploads(render_device, &events, owner.as_ref()) {
        error!("Non-blocking collision upload acceptance failed: {error}");
    }

    if !consumer.needs_snapshot_for_revision(&revision) {
        return;
    }

    let snapshot = match epoch.collision_snapshot(revision.absolute_rebase_origin, SOLVER_DIMS) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            error!("Voxel owner epoch cannot supply a complete liquid collision snapshot: {error}");
            if let Ok(mut state) = consumer.state.lock() {
                state.last_attempt_revision = Some(revision);
            }
            return;
        }
    };

    let derived_source_kinds = owner_resource
        .source_kinds
        .as_deref()
        .cloned()
        .unwrap_or_else(|| source_kind_map_for_registry(epoch.registry()));
    if let Err(error) = consumer.stage_snapshot(
        render_device,
        render_queue,
        &snapshot,
        revision.event_feed_sequence,
        &events,
        owner.as_ref(),
        &derived_source_kinds,
    ) {
        error!("Liquid collision snapshot upload submission was rejected: {error}");
    }
}

fn prepare_collision_snapshot_gpu(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    consumer: Res<CollisionSnapshotGpuConsumer>,
    owner: Res<CollisionSnapshotOwner>,
) {
    run_collision_snapshot_upload_step(&render_device, &render_queue, &consumer, &owner);
}

fn validate_snapshot_token(
    snapshot: &VoxelCollisionSnapshot<'_>,
    live: &CollisionSnapshotRevision,
) -> Result<(), String> {
    if snapshot.interface_version() != SNAPSHOT_VERSION {
        return Err(format!(
            "unsupported collision snapshot version {}; expected {SNAPSHOT_VERSION}",
            snapshot.interface_version()
        ));
    }
    if !snapshot.matches_revision(
        &live.world_id,
        live.world_revision,
        live.shape_table_revision,
    ) {
        return Err("snapshot world identity/revision or shape-table revision is stale".to_owned());
    }
    if snapshot.origin() != live.absolute_rebase_origin {
        return Err("snapshot absolute origin does not match the live solver rebase".to_owned());
    }
    if snapshot.dimensions() != SOLVER_DIMS {
        return Err(format!(
            "solver collision dimensions {:?} do not match {SOLVER_DIMS:?}",
            snapshot.dimensions()
        ));
    }
    Ok(())
}

fn tag_matches_revision(
    tag: &CollisionSnapshotBufferTag,
    live: &CollisionSnapshotRevision,
) -> bool {
    tag.world_id == live.world_id
        && tag.world_revision == live.world_revision
        && tag.shape_table_revision == live.shape_table_revision
        && tag.absolute_rebase_origin == live.absolute_rebase_origin
        && tag
            .owner_epoch_sequence
            .is_none_or(|sequence| sequence == live.owner_epoch_sequence)
}

fn chunk_in_tile(coord: [i64; 2], tile_origin: [i64; 2]) -> bool {
    (tile_origin[0]..tile_origin[0] + SOURCE_CHUNKS_PER_TILE).contains(&coord[0])
        && (tile_origin[1]..tile_origin[1] + SOURCE_CHUNKS_PER_TILE).contains(&coord[1])
}

fn validate_tile(
    snapshot: &VoxelCollisionSnapshot<'_>,
) -> Result<([i64; 2], BTreeMap<[i64; 2], u64>), String> {
    if snapshot.dimensions() != SOLVER_DIMS {
        return Err(
            "snapshot dimensions do not cover the complete 128×96×128 solver region".to_owned(),
        );
    }
    let mut revisions = BTreeMap::new();
    for chunk in snapshot.source_chunks() {
        if revisions
            .insert(chunk.chunk_coord, chunk.chunk_revision())
            .is_some()
        {
            return Err(format!(
                "duplicate collision ownership for source chunk {:?}",
                chunk.chunk_coord
            ));
        }
    }
    if revisions.len() != 64 {
        return Err(format!(
            "collision snapshot owns {} chunks; exactly 64 are required",
            revisions.len()
        ));
    }
    let min_x = revisions.keys().map(|coord| coord[0]).min().unwrap();
    let min_z = revisions.keys().map(|coord| coord[1]).min().unwrap();
    if min_x.rem_euclid(SOURCE_CHUNKS_PER_TILE) != 0
        || min_z.rem_euclid(SOURCE_CHUNKS_PER_TILE) != 0
    {
        return Err("collision ownership is not aligned to an 8×8 source-chunk tile".to_owned());
    }
    for z in min_z..min_z + SOURCE_CHUNKS_PER_TILE {
        for x in min_x..min_x + SOURCE_CHUNKS_PER_TILE {
            if !revisions.contains_key(&[x, z]) {
                return Err(format!(
                    "collision ownership tile is missing source chunk [{x}, {z}]"
                ));
            }
        }
    }
    let origin = snapshot.origin();
    let expected_x = min_x
        .checked_mul(SOURCE_CHUNK_EDGE_BLOCKS)
        .ok_or_else(|| "source tile X block origin overflows".to_owned())?;
    let expected_z = min_z
        .checked_mul(SOURCE_CHUNK_EDGE_BLOCKS)
        .ok_or_else(|| "source tile Z block origin overflows".to_owned())?;
    if origin.x != expected_x || origin.z != expected_z {
        return Err(format!(
            "absolute solver origin X/Z [{}, {}] does not match ownership tile origin [{expected_x}, {expected_z}]",
            origin.x, origin.z
        ));
    }
    Ok(([min_x, min_z], revisions))
}

/// Derive the source collision sentinel for each canonical block identifier. Kind zero
/// means no collision; kind one means a collision shape follows in the packed shape table.
/// Geometry is never guessed from a material name: CollisionShapeTable carries the exact shape.
pub fn source_kind_map_for_registry(registry: &BlockStateRegistry) -> BTreeMap<String, u8> {
    registry
        .definitions()
        .map(|definition| {
            let kind = u8::from(definition.capabilities.collision != CollisionShape::None);
            (definition.block_id.to_string(), kind)
        })
        .collect()
}

fn sample_word(
    sample: VoxelSnapshotSample<'_>,
    position: BlockPosition,
    expected_chunk_revisions: &BTreeMap<[i64; 2], u64>,
    source_kinds: &BTreeMap<String, u8>,
    shape_count: usize,
) -> Result<u32, String> {
    let kind = match sample.availability {
        VoxelSnapshotAvailability::Loaded => match sample.state {
            Some(state) => {
                let kind = source_kinds
                    .get(&state.block_id.to_string())
                    .copied()
                    .ok_or_else(|| {
                        format!("no source voxel-kind mapping exists for {}", state.block_id)
                    })?;
                if kind == 0 && sample.collision_shape_id != 0 {
                    return Err(format!(
                        "non-colliding block {} carries non-zero collision shape ID {}",
                        state.block_id, sample.collision_shape_id
                    ));
                }
                kind
            }
            None if sample.collision_shape_id == 0 => 0,
            None => {
                return Err(format!(
                    "loaded canonical air at {position:?} carries non-air shape ID {}",
                    sample.collision_shape_id
                ));
            }
        },
        VoxelSnapshotAvailability::Unloaded => {
            return Err(format!("source chunk is unloaded at {position:?}"));
        }
        VoxelSnapshotAvailability::Missing => {
            return Err(format!("collision snapshot is missing {position:?}"));
        }
        VoxelSnapshotAvailability::OutOfDimension => {
            return Err(format!(
                "collision sample is outside dimension at {position:?}"
            ));
        }
    };
    let expected_revision = expected_chunk_revisions
        .get(&sample.source_chunk_coord)
        .ok_or_else(|| {
            format!(
                "collision sample {position:?} references an unowned source chunk {:?}",
                sample.source_chunk_coord
            )
        })?;
    if sample.chunk_revision != Some(*expected_revision) {
        return Err(format!(
            "collision sample {position:?} has chunk revision {:?}; expected {expected_revision}",
            sample.chunk_revision
        ));
    }
    let shape_id = usize::from(sample.collision_shape_id);
    if shape_id > shape_count || shape_id > SOURCE_SHAPE_CAPACITY {
        return Err(format!(
            "shape ID {} is absent from the pinned source table",
            sample.collision_shape_id
        ));
    }
    Ok(u32::from(kind) | (u32::from(sample.collision_shape_id) << 18))
}

fn pack_snapshot(
    snapshot: &VoxelCollisionSnapshot<'_>,
    generation: u64,
    event_feed_sequence: u64,
    source_kinds: &BTreeMap<String, u8>,
    mut mid_pack: impl FnMut(),
) -> Result<PackedCollisionSnapshot, String> {
    let (source_chunk_origin, chunk_revisions) = validate_tile(snapshot)?;
    let records = snapshot.shape_table().records();
    if records.len() > SOURCE_SHAPE_CAPACITY {
        return Err("source collision shape table exceeds 4096 records".to_owned());
    }

    for (index, record) in records.iter().enumerate() {
        let expected_id =
            u16::try_from(index + 1).map_err(|_| "source shape ID exceeds u16".to_owned())?;
        if record.shape_id != expected_id || record.columns.len() != SOURCE_SHAPE_COLUMNS {
            return Err(format!(
                "shape record {} is not contiguous 256-column source ABI data",
                record.shape_id
            ));
        }
        for (column_index, column) in record.columns.iter().enumerate() {
            if column.lower_32nds > column.upper_32nds || column.upper_32nds > 32 {
                return Err(format!(
                    "shape {} column {column_index} has invalid 1/32 interval [{},{}]",
                    record.shape_id, column.lower_32nds, column.upper_32nds
                ));
            }
        }
    }

    let voxel_count = (SOLVER_DIMS[0] as usize)
        .checked_mul(SOLVER_DIMS[1] as usize)
        .and_then(|count| count.checked_mul(SOLVER_DIMS[2] as usize))
        .ok_or_else(|| "solver collision voxel count overflowed".to_owned())?;
    let word_count = voxel_count
        .checked_add(records.len() * SOURCE_SHAPE_WORDS)
        .ok_or_else(|| "solver collision payload word count overflowed".to_owned())?;
    let byte_count = word_count
        .checked_mul(4)
        .ok_or_else(|| "solver collision payload byte count overflowed".to_owned())?;
    let mut bytes = vec![0_u8; byte_count];
    let origin = snapshot.origin();
    let mut visited = 0_usize;
    let mut hook_called = false;
    let mut first_error = None;
    snapshot
        .for_each_cell(|position, sample| {
            if !hook_called && visited >= voxel_count / 2 {
                mid_pack();
                hook_called = true;
            }
            match sample_word(
                sample,
                position,
                &chunk_revisions,
                source_kinds,
                records.len(),
            ) {
                Ok(word) => {
                    let x = usize::try_from(position.x - origin.x)
                        .expect("validated solver X coordinate is non-negative");
                    let y = usize::try_from(position.y - origin.y)
                        .expect("validated solver Y coordinate is non-negative");
                    let z = usize::try_from(position.z - origin.z)
                        .expect("validated solver Z coordinate is non-negative");
                    let index = (y * SOLVER_DIMS[2] as usize + z) * SOLVER_DIMS[0] as usize + x;
                    let offset = index * 4;
                    bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
            visited += 1;
        })
        .map_err(|error| format!("snapshot traversal failed: {error}"))?;
    if visited != voxel_count {
        return Err(format!(
            "snapshot traversal visited {visited} cells; expected {voxel_count}"
        ));
    }
    if !hook_called {
        mid_pack();
    }
    if let Some(error) = first_error {
        return Err(error);
    }

    for (record_index, record) in records.iter().enumerate() {
        let record_base = voxel_count + record_index * SOURCE_SHAPE_WORDS;
        for word_index in 0..SOURCE_SHAPE_WORDS {
            let column_a = record.columns[word_index * 2];
            let column_b = record.columns[word_index * 2 + 1];
            let interval_a =
                u32::from(column_a.lower_32nds) | (u32::from(column_a.upper_32nds) << 8);
            let interval_b =
                u32::from(column_b.lower_32nds) | (u32::from(column_b.upper_32nds) << 8);
            let word = interval_a | (interval_b << 16);
            let offset = (record_base + word_index) * 4;
            bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
    }

    let chunk_revisions = chunk_revisions
        .into_iter()
        .map(
            |(source_chunk_coord, chunk_revision)| CollisionChunkRevision {
                source_chunk_coord,
                chunk_revision,
            },
        )
        .collect();
    Ok(PackedCollisionSnapshot {
        tag: CollisionSnapshotBufferTag {
            generation,
            world_id: snapshot.world_id().to_owned(),
            world_revision: snapshot.world_revision(),
            shape_table_revision: snapshot.shape_table_revision(),
            absolute_rebase_origin: origin,
            dimensions: snapshot.dimensions(),
            shape_record_count: u32::try_from(records.len())
                .map_err(|_| "source shape record count exceeds u32".to_owned())?,
            source_chunk_origin,
            source_chunk_revisions: chunk_revisions,
            event_feed_sequence,
            owner_epoch_sequence: snapshot.owner_epoch_sequence(),
        },
        bytes: Arc::from(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::{
        BlockStateDefinition, BlockStateKey, BlockStateRegistry, CollisionShapeTable,
        DimensionBounds, VoxelChunk, VoxelChunkLifecycleKind, VoxelChunkRegion,
    };
    use bevy::render::render_resource::MapMode;
    use std::{
        future::Future,
        sync::{Arc, Mutex, mpsc},
        task::{Context, Poll, Wake, Waker},
        thread,
        time::Duration,
    };

    struct ThreadWake(thread::Thread);

    impl Wake for ThreadWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(value) => return value,
                Poll::Pending => thread::park_timeout(Duration::from_millis(25)),
            }
        }
    }

    fn gpu_context() -> (RenderDevice, RenderQueue, wgpu::AdapterInfo) {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = match std::env::var("LIQUID_TEST_BACKEND").as_deref() {
            Ok("dx12") => wgpu::Backends::DX12,
            _ => wgpu::Backends::VULKAN,
        };
        let instance = wgpu::Instance::new(descriptor);
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .expect("revision-safe collision snapshot adapter");
        let info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 revision-safe voxel collision consumer"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("revision-safe collision snapshot device");
        (RenderDevice::from(device), RenderQueue::new(queue), info)
    }

    fn fixture() -> (
        BlockStateRegistry,
        CollisionShapeTable,
        VoxelChunkRegion,
        std::collections::BTreeSet<[i64; 2]>,
        BlockPosition,
        BTreeMap<String, u8>,
    ) {
        let bounds = DimensionBounds::new(-64, 32).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let shapes = CollisionShapeTable::from_registry(&registry).unwrap();
        let mut chunks = Vec::with_capacity(64);
        for z in 0..8 {
            for x in 0..8 {
                let mut chunk = VoxelChunk::new([x, z], bounds).unwrap();
                if x == 0 && z == 0 {
                    chunk
                        .set_block_state_registered(
                            BlockPosition { x: 0, y: 0, z: 0 },
                            BlockStateKey::simple("minecraft:stone").unwrap(),
                            &registry,
                        )
                        .unwrap();
                }
                chunks.push(chunk);
            }
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        (
            registry,
            shapes,
            region,
            std::collections::BTreeSet::new(),
            BlockPosition { x: 0, y: -64, z: 0 },
            BTreeMap::from([("minecraft:stone".to_owned(), 1_u8)]),
        )
    }

    fn production_owner_fixture(world_id: &str) -> Arc<VoxelWorldOwner> {
        let bounds = DimensionBounds::new(-64, 32).unwrap();
        let registry = BlockStateRegistry::new();
        let shapes = CollisionShapeTable::from_registry(&registry).unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        Arc::new(
            VoxelWorldOwner::new(
                world_id,
                1,
                region,
                registry,
                shapes,
                std::collections::BTreeSet::new(),
                BlockPosition { x: 0, y: -64, z: 0 },
            )
            .unwrap(),
        )
    }

    fn revision(
        world_revision: u64,
        shape_revision: u64,
        origin: BlockPosition,
    ) -> CollisionSnapshotRevision {
        CollisionSnapshotRevision {
            world_id: "collision-world".to_owned(),
            world_revision,
            shape_table_revision: shape_revision,
            absolute_rebase_origin: origin,
            event_feed_sequence: 0,
            owner_epoch_sequence: 0,
        }
    }

    #[derive(Clone)]
    struct TestOwnerEpoch {
        revision: Arc<Mutex<CollisionSnapshotRevision>>,
        feed: Arc<Mutex<VoxelChunkEventFeed>>,
    }

    impl TestOwnerEpoch {
        fn new(revision: CollisionSnapshotRevision) -> Self {
            Self {
                revision: Arc::new(Mutex::new(revision)),
                feed: Arc::new(Mutex::new(VoxelChunkEventFeed::default())),
            }
        }

        fn mutate_revision(&self, mutate: impl FnOnce(&mut CollisionSnapshotRevision)) {
            let mut revision = self.revision.lock().unwrap();
            mutate(&mut revision);
        }

        fn publish(&self, publish: impl FnOnce(&mut VoxelChunkEventFeed)) {
            // Match the owner lock order used by with_current_revision: epoch first,
            // then the event feed. This keeps the captured token and cursor coherent.
            let mut revision = self.revision.lock().unwrap();
            let mut feed = self.feed.lock().unwrap();
            publish(&mut feed);
            revision.event_feed_sequence = feed.latest_sequence();
        }
    }

    impl CollisionRevisionSource for TestOwnerEpoch {
        fn with_current_revision<R>(
            &self,
            accept: impl FnOnce(&CollisionSnapshotRevision) -> R,
        ) -> Result<R, String> {
            let revision = self.revision.lock().unwrap();
            Ok(accept(&revision))
        }
    }

    impl CollisionEventSource for TestOwnerEpoch {
        fn latest_sequence(&self) -> u64 {
            self.feed.lock().unwrap().latest_sequence()
        }

        fn events_after(&self, sequence: u64) -> VoxelChunkNoticeBatch {
            self.feed.lock().unwrap().events_after(sequence)
        }
    }

    fn snapshot<'a>(
        region: &'a VoxelChunkRegion,
        registry: &'a BlockStateRegistry,
        shapes: &'a CollisionShapeTable,
        unloaded: &'a std::collections::BTreeSet<[i64; 2]>,
        origin: BlockPosition,
        world_revision: u64,
    ) -> VoxelCollisionSnapshot<'a> {
        VoxelCollisionSnapshot::new(
            "collision-world",
            world_revision,
            origin,
            SOLVER_DIMS,
            DimensionBounds::new(-64, 32).unwrap(),
            region,
            registry,
            shapes,
            unloaded,
        )
        .unwrap()
    }

    fn read_buffer(
        device: &RenderDevice,
        queue: &RenderQueue,
        source: &Buffer,
        size: u64,
    ) -> Vec<u8> {
        let readback = device.create_buffer(&BufferDescriptor {
            label: Some("25124 collision snapshot readback"),
            size,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device
            .wgpu_device()
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("25124 collision snapshot readback copy"),
            });
        encoder.copy_buffer_to_buffer(source, 0, &readback, 0, size);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        device.map_buffer(&slice, MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for collision snapshot readback");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("collision snapshot readback callback")
            .expect("map collision snapshot readback");
        let mapped = slice.get_mapped_range().expect("mapped collision readback");
        let bytes = mapped.to_vec();
        drop(mapped);
        readback.unmap();
        bytes
    }

    #[test]
    fn source_kind_map_is_derived_from_collision_shape_semantics_not_material_names() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let mut decorative = BlockStateDefinition::full_cube("minecraft:flower").unwrap();
        decorative.capabilities.collision = CollisionShape::None;
        registry.register(decorative).unwrap();

        let kinds = source_kind_map_for_registry(&registry);
        assert_eq!(kinds["minecraft:air"], 0);
        assert_eq!(kinds["minecraft:flower"], 0);
        assert_eq!(kinds["minecraft:stone"], 1);
    }

    #[test]
    fn collision_snapshot_agent1_owner_epoch_adapter_replays_the_canonical_chunk_feed() {
        let owner = production_owner_fixture("production-owner-world");
        let initial = owner.read_epoch().unwrap();
        let initial_revision = collision_revision_from_epoch(&initial);
        assert_eq!(initial_revision.owner_epoch_sequence, 0);
        assert_eq!(initial_revision.event_feed_sequence, 0);

        let first_chunk = initial.region().source_chunks().next().unwrap().clone();
        owner.publish_chunk(first_chunk, 2).unwrap();
        let revised = owner.read_epoch().unwrap();
        let revised_events = PinnedVoxelWorldEpoch(Arc::clone(&revised)).events_after(0);
        assert_eq!(revised_events.latest_sequence, 1);
        assert_eq!(revised_events.notices.len(), 1);
        assert_eq!(
            revised_events.notices[0].kind,
            crate::voxel::VoxelChunkLifecycleKind::Revised
        );
        assert_eq!(revised_events.notices[0].source_chunk_coord, [0, 0]);
        assert_eq!(revised.owner_epoch_sequence(), 1);

        owner.mark_chunk_unloaded([1, 1]).unwrap();
        let unloaded = owner.read_epoch().unwrap();
        let unloaded_events = PinnedVoxelWorldEpoch(Arc::clone(&unloaded))
            .events_after(revised.event_feed_sequence());
        assert_eq!(unloaded_events.notices.len(), 1);
        assert_eq!(
            unloaded_events.notices[0].kind,
            crate::voxel::VoxelChunkLifecycleKind::Unloaded
        );
        assert!(!unloaded.is_chunk_loaded([1, 1]));

        owner.mark_chunk_loaded([1, 1]).unwrap();
        let loaded = owner.read_epoch().unwrap();
        let loaded_events =
            PinnedVoxelWorldEpoch(Arc::clone(&loaded)).events_after(unloaded.event_feed_sequence());
        assert_eq!(loaded_events.notices.len(), 1);
        assert_eq!(
            loaded_events.notices[0].kind,
            crate::voxel::VoxelChunkLifecycleKind::Loaded
        );
        assert!(loaded.is_chunk_loaded([1, 1]));

        let before_region_feed = loaded.event_feed_sequence();
        owner
            .publish_region(loaded.region().clone(), loaded.world_revision() + 1)
            .unwrap();
        let replaced = owner.read_epoch().unwrap();
        let replacement_events =
            PinnedVoxelWorldEpoch(Arc::clone(&replaced)).events_after(before_region_feed);
        assert_eq!(replacement_events.notices.len(), 64);
        assert!(
            replacement_events
                .notices
                .iter()
                .all(|notice| notice.kind == crate::voxel::VoxelChunkLifecycleKind::Revised)
        );

        let previous_token = collision_revision_from_epoch(&replaced);
        owner
            .publish_rebase(BlockPosition { x: 0, y: 1, z: 0 })
            .unwrap();
        let rebased = owner.read_epoch().unwrap();
        let rebased_token = collision_revision_from_epoch(&rebased);
        assert_eq!(rebased_token.absolute_rebase_origin.y, 1);
        assert!(rebased_token.owner_epoch_sequence > previous_token.owner_epoch_sequence);
        assert_eq!(
            rebased_token.event_feed_sequence, previous_token.event_feed_sequence,
            "a pure rebase advances the owner epoch, not the chunk lifecycle feed"
        );

        let mut registry = rebased.registry().clone();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let old_shape_revision = rebased.shape_table_revision();
        owner
            .replace_registry_and_shape_table(registry, shape_table, rebased.world_revision() + 1)
            .unwrap();
        let rebuilt = owner.read_epoch().unwrap();
        assert_ne!(rebuilt.shape_table_revision(), old_shape_revision);
        assert!(rebuilt.owner_epoch_sequence() > rebased.owner_epoch_sequence());
        assert_eq!(
            rebuilt.chunk_event_feed().latest_sequence(),
            rebuilt.event_feed_sequence()
        );

        // A new world has its own feed namespace and may legitimately restart
        // its chunk-event sequence at zero; the old world generation is retired.
        let consumer = CollisionSnapshotGpuConsumer::default();
        let mut first_world = initial_revision.clone();
        first_world.world_id = "world-a".to_owned();
        first_world.event_feed_sequence = 42;
        let generation_a = consumer.begin_generation(first_world).unwrap();
        let mut second_world = initial_revision;
        second_world.world_id = "world-b".to_owned();
        second_world.event_feed_sequence = 0;
        let generation_b = consumer.begin_generation(second_world).unwrap();
        assert!(generation_b > generation_a);
        let state = consumer.state.lock().unwrap();
        assert_eq!(state.owner_world_id.as_deref(), Some("world-b"));
        assert_eq!(state.event_cursor, 0);
    }

    #[test]
    fn collision_snapshot_render_prepare_uploads_and_accepts_a_scheduled_64_chunk_owner_epoch() {
        let (device, queue, info) = gpu_context();
        let owner = production_owner_fixture("scheduled-liquid-owner-world");
        let mut owner_resource = CollisionSnapshotOwner::default();
        owner_resource.set_owner(Arc::clone(&owner), BTreeMap::new());
        let consumer = CollisionSnapshotGpuConsumer::default();

        let mut app = bevy::prelude::App::new();
        app.insert_resource(device.clone())
            .insert_resource(queue.clone())
            .insert_resource(consumer.clone())
            .insert_resource(owner_resource)
            .add_systems(bevy::prelude::Update, prepare_collision_snapshot_gpu);

        app.update();
        assert_eq!(consumer.pending_upload_count(), 1);
        assert!(!consumer.is_ready());

        // Replace the full region while the initial upload may still be in flight.
        let initial_epoch = owner.read_epoch().unwrap();
        owner
            .publish_region(
                initial_epoch.region().clone(),
                initial_epoch.world_revision() + 1,
            )
            .unwrap();
        app.update();
        assert!(!consumer.is_ready());

        device
            .poll(PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for scheduled owner collision uploads");
        app.update();
        assert!(consumer.is_ready());
        assert_eq!(consumer.pending_upload_count(), 0);

        let accepted_epoch = owner.read_epoch().unwrap();
        let pinned = PinnedVoxelWorldEpoch(Arc::clone(&accepted_epoch));
        let expected_bytes =
            (SOLVER_DIMS[0] as usize) * (SOLVER_DIMS[1] as usize) * (SOLVER_DIMS[2] as usize) * 4;
        let (tag, bytes) = consumer
            .with_active_buffer_for_dispatch(&queue, &pinned, owner.as_ref(), |buffer, tag| {
                (
                    tag.clone(),
                    read_buffer(&device, &queue, buffer, expected_bytes as u64),
                )
            })
            .expect("accepted production owner buffer must be dispatchable");
        assert_eq!(tag.world_id, "scheduled-liquid-owner-world");
        assert_eq!(tag.world_revision, accepted_epoch.world_revision());
        assert_eq!(
            tag.owner_epoch_sequence,
            Some(accepted_epoch.owner_epoch_sequence())
        );
        assert_eq!(
            tag.event_feed_sequence,
            accepted_epoch.event_feed_sequence()
        );
        assert_eq!(tag.source_chunk_revisions.len(), 64);
        assert_eq!(bytes.len(), expected_bytes);
        assert!(bytes.iter().all(|byte| *byte == 0));
        device
            .poll(PollType::Poll)
            .expect("advance dispatch lease completion callback");

        eprintln!(
            "Scheduled production owner collision upload: {} ({:?}, {:?}); {} bytes read back from 64 pinned chunks at owner epoch {}",
            info.name,
            info.device_type,
            info.backend,
            bytes.len(),
            accepted_epoch.owner_epoch_sequence()
        );
    }

    #[test]
    fn collision_snapshot_gpu_upload_readback_and_stale_completion_are_revision_safe() {
        let (device, queue, info) = gpu_context();
        let (registry, shapes, region, unloaded, origin, kinds) = fixture();
        let owner = TestOwnerEpoch::new(revision(41, shapes.revision(), origin));
        let snapshot = snapshot(&region, &registry, &shapes, &unloaded, origin, 41);
        let consumer = CollisionSnapshotGpuConsumer::default();
        let mut upload_submit_guard_held = false;
        let ticket = consumer
            .stage_snapshot_with_hook(
                &device,
                &queue,
                &snapshot,
                0,
                &owner,
                &owner,
                &kinds,
                |phase| {
                    if phase == UploadPhase::SubmittingUnderEpoch {
                        upload_submit_guard_held = owner.revision.try_lock().is_err();
                    }
                },
            )
            .unwrap();
        assert!(
            upload_submit_guard_held,
            "GPU upload submission must occur under the coherent owner epoch guard"
        );
        assert_eq!(consumer.pending_upload_count(), 1);
        assert!(
            !consumer.is_ready(),
            "submitted upload is not active before GPU completion"
        );
        let receipt = consumer
            .wait_for_upload_for_test(&device, ticket, &owner, &owner)
            .expect("GPU completion followed by owner-epoch acceptance");
        assert!(receipt.gpu_submission_completed && receipt.accepted_as_active);
        assert_eq!(receipt.tag.source_chunk_revisions.len(), 64);
        assert_eq!(receipt.tag.world_revision, 41);
        assert_eq!(receipt.tag.shape_table_revision, shapes.revision());
        assert_eq!(receipt.tag.shape_record_count, 1);
        assert_eq!(receipt.uploaded_bytes, (128 * 96 * 128 + 128) * 4);
        let (gpu_bytes, owner_guard_held) = consumer
            .with_active_buffer_for_dispatch(&queue, &owner, &owner, |buffer, _tag| {
                // The actual queue readback submit runs before the owner guard is released.
                let bytes = read_buffer(&device, &queue, buffer, receipt.uploaded_bytes as u64);
                (bytes, owner.revision.try_lock().is_err())
            })
            .expect("fresh collision buffer is dispatchable");
        assert!(
            owner_guard_held,
            "dispatch submission callback must execute inside the coherent owner epoch"
        );
        assert_eq!(&gpu_bytes[..4], &0_u32.to_le_bytes());
        let stone_index = ((64_usize * 128 * 128) * 4) as usize;
        assert_eq!(
            u32::from_le_bytes(gpu_bytes[stone_index..stone_index + 4].try_into().unwrap()),
            1 | (1 << 18)
        );
        assert_eq!(
            u32::from_le_bytes(
                gpu_bytes[(128 * 96 * 128 * 4)..(128 * 96 * 128 * 4 + 4)]
                    .try_into()
                    .unwrap()
            ),
            0x2000_2000
        );

        // Queue two uploads before polling completion. Both may complete on the
        // same FIFO queue poll, but only the newest generation can be activated.
        let old_generation = consumer.generation();
        let old_ticket = consumer
            .stage_snapshot(&device, &queue, &snapshot, 0, &owner, &owner, &kinds)
            .expect("older generation is submitted asynchronously");
        let new_ticket = consumer
            .stage_snapshot(&device, &queue, &snapshot, 0, &owner, &owner, &kinds)
            .expect("newer generation is submitted asynchronously");
        assert!(old_ticket.generation > old_generation);
        assert!(new_ticket.generation > old_ticket.generation);
        let newest_receipt = consumer
            .wait_for_upload_for_test(&device, new_ticket, &owner, &owner)
            .expect("newest generation wins completion arbitration");
        assert_eq!(newest_receipt.tag.generation, new_ticket.generation);
        assert_eq!(consumer.pending_upload_count(), 0);
        let newest_generation = consumer
            .with_active_buffer_for_dispatch(&queue, &owner, &owner, |_buffer, tag| tag.generation)
            .expect("newer completed collision generation remains active");
        assert_eq!(newest_generation, new_ticket.generation);
        assert!(consumer.is_ready());

        // A bounded-feed overrun invalidates even a previously accepted buffer.
        // Notices are for a different tile, but overrun loses the evidence needed
        // to prove that; only a complete fresh 8×8 snapshot may recover.
        let other_chunk = VoxelChunk::new([8, 8], DimensionBounds::new(-64, 32).unwrap()).unwrap();
        owner.publish(|feed| {
            for _ in 0..4100 {
                feed.publish_loaded("collision-world", 41, &other_chunk);
            }
        });
        let generation_before_overrun = consumer.generation();
        assert!(
            consumer
                .with_active_buffer_for_dispatch(&queue, &owner, &owner, |_buffer, _tag| ())
                .is_none()
        );
        assert!(consumer.generation() > generation_before_overrun);
        assert!(!consumer.is_ready());
        let latest_sequence = owner.latest_sequence();
        let resnapshot_ticket = consumer
            .stage_snapshot(
                &device,
                &queue,
                &snapshot,
                latest_sequence,
                &owner,
                &owner,
                &kinds,
            )
            .expect("full snapshot queues after feed overrun");
        let full_resnapshot = consumer
            .wait_for_upload_for_test(&device, resnapshot_ticket, &owner, &owner)
            .expect("completed full snapshot re-establishes validity after feed overrun");
        assert_eq!(full_resnapshot.tag.event_feed_sequence, latest_sequence);
        assert!(consumer.is_ready());

        eprintln!(
            "Revision-safe collision snapshot: {} ({:?}, {:?}); GPU upload/readback, stale-completion arbitration and overrun resnapshot passed",
            info.name, info.device_type, info.backend
        );
    }

    #[test]
    fn collision_snapshot_retirement_waits_for_all_dispatch_queue_callbacks() {
        let (device, queue, info) = gpu_context();
        let (registry, shapes, region, unloaded, origin, kinds) = fixture();
        let owner = TestOwnerEpoch::new(revision(41, shapes.revision(), origin));
        let snapshot = snapshot(&region, &registry, &shapes, &unloaded, origin, 41);
        let consumer = CollisionSnapshotGpuConsumer::default();

        let ticket = consumer
            .stage_snapshot(&device, &queue, &snapshot, 0, &owner, &owner, &kinds)
            .expect("accepted buffer must be uploaded asynchronously");
        assert_eq!(consumer.pending_upload_count(), 1);
        assert!(!consumer.is_ready(), "upload submission is not acceptance");

        let receipt = consumer
            .wait_for_upload_for_test(&device, ticket, &owner, &owner)
            .expect("test-only wait advances upload completion and acceptance");
        assert!(receipt.accepted_as_active);

        // Submit two real GPU reads through separate dispatch leases. Neither
        // lease is released when command recording returns; queue completion
        // callbacks own that transition.
        for label in [
            "25124 lease test dispatch one",
            "25124 lease test dispatch two",
        ] {
            consumer
                .with_active_buffer_for_dispatch(&queue, &owner, &owner, |source, _tag| {
                    let sink = device.create_buffer(&BufferDescriptor {
                        label: Some(label),
                        size: ticket.uploaded_bytes as u64,
                        usage: BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    let mut encoder = device
                        .wgpu_device()
                        .create_command_encoder(&CommandEncoderDescriptor { label: Some(label) });
                    encoder.copy_buffer_to_buffer(
                        source,
                        0,
                        &sink,
                        0,
                        ticket.uploaded_bytes as u64,
                    );
                    queue.submit([encoder.finish()]);
                })
                .expect("accepted generation must acquire a dispatch lease");
        }

        {
            let state = consumer.state.lock().unwrap();
            let active = state.active.as_ref().expect("active collision buffer");
            assert!(
                active
                    .allocation
                    .in_flight_dispatches
                    .load(Ordering::Acquire)
                    > 0,
                "submitted GPU reads must retain at least one queue-completion lease"
            );
        }

        // Retire the active allocation while at least one dispatch submission still
        // references it. The retired list must retain it until all callbacks.
        consumer.invalidate_all();
        consumer.collect_retired_buffers();
        {
            let state = consumer.state.lock().unwrap();
            assert_eq!(state.retired.len(), 1);
            assert!(
                state.retired[0]
                    .in_flight_dispatches
                    .load(Ordering::Acquire)
                    > 0,
                "retired buffer must remain pinned by an outstanding GPU dispatch"
            );
        }

        device
            .poll(PollType::Wait {
                submission_index: None,
                timeout: Some(MAX_GPU_WAIT),
            })
            .expect("test-only wait completes queued dispatches and callbacks");
        consumer.collect_retired_buffers();
        assert_eq!(
            consumer.retired_allocation_count(),
            0,
            "retired allocation is released only after every dispatch callback"
        );

        eprintln!(
            "Collision dispatch lease retirement: {} ({:?}, {:?}); two in-flight queue submissions held the retired allocation until completion",
            info.name, info.device_type, info.backend
        );
    }

    #[test]
    fn collision_snapshot_live_revision_changes_at_all_upload_boundaries_are_rejected() {
        let (device, queue, _info) = gpu_context();
        let (registry, shapes, region, unloaded, origin, kinds) = fixture();
        let snapshot = snapshot(&region, &registry, &shapes, &unloaded, origin, 41);

        for (phase_to_change, label) in [
            (UploadPhase::MidPack, "during pack"),
            (UploadPhase::Packed, "after pack"),
            (UploadPhase::BeforeSubmission, "before submission"),
            (UploadPhase::Submitted, "during GPU upload"),
            (
                UploadPhase::Completed,
                "after GPU completion before publication",
            ),
        ] {
            let owner = TestOwnerEpoch::new(revision(41, shapes.revision(), origin));
            let consumer = CollisionSnapshotGpuConsumer::default();
            let mut changed = false;
            let submitted = consumer.stage_snapshot_with_hook(
                &device,
                &queue,
                &snapshot,
                0,
                &owner,
                &owner,
                &kinds,
                |phase| {
                    if phase == phase_to_change && phase != UploadPhase::Completed && !changed {
                        changed = true;
                        match phase_to_change {
                            UploadPhase::MidPack => {
                                owner.mutate_revision(|token| token.world_revision += 1);
                            }
                            UploadPhase::Packed => {
                                owner.mutate_revision(|token| token.shape_table_revision += 1);
                            }
                            UploadPhase::BeforeSubmission => {
                                owner
                                    .mutate_revision(|token| token.absolute_rebase_origin.x += 128);
                            }
                            UploadPhase::Submitted => {
                                let changed_chunk =
                                    VoxelChunk::new([0, 0], DimensionBounds::new(-64, 32).unwrap())
                                        .unwrap();
                                owner.publish(|feed| {
                                    feed.publish_revised("collision-world", 41, &changed_chunk);
                                });
                            }
                            UploadPhase::Completed => unreachable!(),
                            _ => unreachable!(),
                        }
                    }
                },
            );
            let result = match submitted {
                Err(error) => Err(error),
                Ok(ticket) if phase_to_change == UploadPhase::Completed => consumer
                    .wait_for_upload_for_test_with_hook(&device, ticket, &owner, &owner, |phase| {
                        if phase == UploadPhase::Completed && !changed {
                            changed = true;
                            owner.mutate_revision(|token| token.shape_table_revision += 1);
                        }
                    }),
                Ok(ticket) => consumer.wait_for_upload_for_test(&device, ticket, &owner, &owner),
            };
            assert!(changed, "the {label} race hook must execute");
            assert!(
                result.is_err(),
                "revision mutation {label} must reject upload"
            );
            assert!(
                !consumer.is_ready(),
                "rejected {label} bytes must not be active"
            );
            assert!(
                consumer
                    .with_active_buffer_for_dispatch(&queue, &owner, &owner, |_buffer, _tag| ())
                    .is_none(),
                "rejected {label} bytes must not be dispatchable"
            );
        }
    }

    #[test]
    fn collision_snapshot_revision_tile_and_availability_validation_fail_closed() {
        let (registry, shapes, region, unloaded, origin, kinds) = fixture();
        let snapshot = snapshot(&region, &registry, &shapes, &unloaded, origin, 41);
        let good = revision(41, shapes.revision(), origin);
        assert!(validate_snapshot_token(&snapshot, &good).is_ok());

        let mut stale = good.clone();
        stale.world_id = "another-world".to_owned();
        assert!(validate_snapshot_token(&snapshot, &stale).is_err());
        stale = good.clone();
        stale.world_revision += 1;
        assert!(validate_snapshot_token(&snapshot, &stale).is_err());
        stale = good.clone();
        stale.shape_table_revision += 1;
        assert!(validate_snapshot_token(&snapshot, &stale).is_err());
        stale = good.clone();
        stale.absolute_rebase_origin.x += 128;
        assert!(validate_snapshot_token(&snapshot, &stale).is_err());

        let expected_revisions = BTreeMap::from([([0, 0], 0_u64)]);
        let sample = |availability| VoxelSnapshotSample {
            availability,
            state: None,
            collision_shape_id: 0,
            source_chunk_coord: [0, 0],
            chunk_revision: Some(0),
        };
        let at = BlockPosition { x: 1, y: 0, z: 0 };
        assert_eq!(
            sample_word(
                sample(VoxelSnapshotAvailability::Loaded),
                at,
                &expected_revisions,
                &kinds,
                shapes.records().len()
            )
            .unwrap(),
            0,
            "loaded canonical air is a valid empty voxel"
        );
        for availability in [
            VoxelSnapshotAvailability::Missing,
            VoxelSnapshotAvailability::Unloaded,
            VoxelSnapshotAvailability::OutOfDimension,
        ] {
            assert!(
                sample_word(
                    sample(availability),
                    at,
                    &expected_revisions,
                    &kinds,
                    shapes.records().len()
                )
                .is_err(),
                "{availability:?} must never be synthesized as air"
            );
        }
        let mut bad_shape = sample(VoxelSnapshotAvailability::Loaded);
        bad_shape.collision_shape_id = 2;
        assert!(
            sample_word(
                bad_shape,
                at,
                &expected_revisions,
                &kinds,
                shapes.records().len()
            )
            .is_err()
        );
        let mut stale_chunk = sample(VoxelSnapshotAvailability::Loaded);
        stale_chunk.chunk_revision = Some(1);
        assert!(
            sample_word(
                stale_chunk,
                at,
                &expected_revisions,
                &kinds,
                shapes.records().len()
            )
            .is_err(),
            "sampled chunk revision must match the pinned ownership tile revision"
        );

        let bounds = DimensionBounds::new(-64, 32).unwrap();
        let incomplete = (0..8)
            .flat_map(|z| {
                (0..8).filter_map(move |x| {
                    (x != 7 || z != 7).then(|| VoxelChunk::new([x, z], bounds).unwrap())
                })
            })
            .collect::<Vec<_>>();
        assert!(
            VoxelChunkRegion::new([0, 0], [0, 0], incomplete).is_err(),
            "63/64 source chunks cannot form a collision snapshot"
        );
    }

    #[test]
    fn collision_snapshot_chunk_notices_and_feed_overrun_invalidate_generation() {
        let origin = BlockPosition { x: 0, y: -64, z: 0 };
        let tag = CollisionSnapshotBufferTag {
            generation: 0,
            world_id: "collision-world".to_owned(),
            world_revision: 41,
            shape_table_revision: 77,
            absolute_rebase_origin: origin,
            dimensions: SOLVER_DIMS,
            shape_record_count: 0,
            source_chunk_origin: [0, 0],
            source_chunk_revisions: Vec::new(),
            event_feed_sequence: 0,
            owner_epoch_sequence: None,
        };
        let chunk = VoxelChunk::new([0, 0], DimensionBounds::new(-64, 32).unwrap()).unwrap();

        for kind in [
            VoxelChunkLifecycleKind::Loaded,
            VoxelChunkLifecycleKind::Revised,
            VoxelChunkLifecycleKind::Unloaded,
        ] {
            let consumer = CollisionSnapshotGpuConsumer::default();
            let generation = consumer.begin_generation(revision(41, 77, origin)).unwrap();
            let mut feed = VoxelChunkEventFeed::default();
            match kind {
                VoxelChunkLifecycleKind::Loaded => {
                    feed.publish_loaded("collision-world", 41, &chunk)
                }
                VoxelChunkLifecycleKind::Revised => {
                    feed.publish_revised("collision-world", 41, &chunk)
                }
                VoxelChunkLifecycleKind::Unloaded => {
                    feed.publish_unloaded("collision-world", 41, &chunk)
                }
            }
            assert!(
                consumer.sync_events(generation, &tag, &feed).is_err(),
                "{kind:?} in the owned tile invalidates collision"
            );
            assert!(consumer.generation() > generation);
            assert!(!consumer.is_ready());
            assert!(consumer.state.lock().unwrap().active.is_none());
        }

        let consumer = CollisionSnapshotGpuConsumer::default();
        let generation = consumer.begin_generation(revision(41, 77, origin)).unwrap();
        let mut feed = VoxelChunkEventFeed::default();
        for _ in 0..4100 {
            feed.publish_loaded("collision-world", 41, &chunk);
        }
        let error = consumer.sync_events(generation, &tag, &feed).unwrap_err();
        assert!(error.contains("overran"));
        assert!(feed.events_after(0).resync_required);
        assert!(consumer.generation() > generation);
        assert!(!consumer.is_ready());

        // A new full snapshot captured at the latest cursor starts a new generation
        // beyond the overrun. No partial notice replay is treated as recovery.
        let latest = feed.latest_sequence();
        let mut resnapshot_revision = revision(41, 77, origin);
        resnapshot_revision.event_feed_sequence = latest;
        let resnapshot_generation = consumer.begin_generation(resnapshot_revision).unwrap();
        assert!(
            consumer
                .sync_events(resnapshot_generation, &tag, &feed)
                .is_ok()
        );
    }
}
