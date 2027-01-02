use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, RwLock},
};

use super::{
    BlockBehaviorTrigger, BlockBehaviorWrite, BlockCapabilities, BlockPosition, BlockRayHit,
    BlockStateKey, BlockStateRegistry, BlockSupportRule, CollisionShapeTable, VoxelChunk,
    VoxelChunkEventFeed, VoxelChunkLifecycleKind, VoxelChunkRegion, VoxelCollisionSnapshot,
    FluidKind, VoxelEditLedger, VoxelFluidCellWrite, VoxelFluidCommitReceipt,
    VoxelFluidCommittedCellWrite, VoxelFluidLedger, block_chunk_address,
    resolve_block_placement_state, snapshot::fingerprint_registry,
};

pub const VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoxelOwnerEpochChangeKind {
    ChunkPublished,
    RegionPublished,
    RegistryAndShapeTableReplaced,
    ShapeTableReplaced,
    ChunkAvailabilityChanged,
    /// The per-world edit ledger advanced in another region; this owner replayed its bounded
    /// owned/cardinal overlay and synchronized its cursor without rewriting unchanged chunks.
    EditLedgerSynchronized,
    /// The per-world settled-fluid sidecar advanced and this owner validated its loaded state pins.
    FluidLedgerSynchronized,
    Rebased,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelOwnerEpochEvent {
    pub sequence: u64,
    pub owner_epoch_sequence: u64,
    pub kind: VoxelOwnerEpochChangeKind,
    pub world_id: String,
    pub world_revision: u64,
    pub shape_table_revision: u64,
    pub absolute_rebase_origin: BlockPosition,
    pub source_chunk_coord: Option<[i64; 2]>,
    pub chunk_revision: Option<u64>,
    pub event_feed_sequence: u64,
    /// Present for block-edit commits and owner cursor catch-up; identifies the matching
    /// session-overlay revision represented by this immutable epoch.
    pub edit_ledger_revision: Option<u64>,
    /// Present when an owner synchronizes or commits the world-level settled-fluid sidecar.
    pub fluid_ledger_revision: Option<u64>,
    pub edited_position: Option<BlockPosition>,
    pub previous_state: Option<BlockStateKey>,
    pub edited_state: Option<BlockStateKey>,
    /// Complete per-cell payload for one atomic edit or behavior batch.
    pub edited_cells: Vec<VoxelOwnerEpochEditedCell>,
}

/// One canonical cell change included in an immutable owner-epoch edit event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelOwnerEpochEditedCell {
    pub position: BlockPosition,
    pub previous_state: BlockStateKey,
    pub state: BlockStateKey,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
    pub edit_ledger_revision: u64,
    pub trigger: Option<BlockBehaviorTrigger>,
}

/// Immutable publication unit for every consumer of the production voxel owner.
///
/// The region, block registry, shape table, availability state, world identity/revision,
/// rebase origin and event-feed sequence are replaced together under VoxelWorldOwner's
/// single publication lock. Readers retain an Arc and therefore never observe mixed epochs.
#[derive(Clone, Debug)]
pub struct VoxelWorldEpoch {
    owner_epoch_sequence: u64,
    world_id: String,
    world_revision: u64,
    region: Arc<VoxelChunkRegion>,
    registry: Arc<BlockStateRegistry>,
    shape_table: Arc<CollisionShapeTable>,
    unloaded_chunks: Arc<BTreeSet<[i64; 2]>>,
    absolute_rebase_origin: BlockPosition,
    event_feed_sequence: u64,
    edit_ledger_revision: u64,
    fluid_ledger_revision: u64,
    event_feed: Arc<VoxelChunkEventFeed>,
    events: Arc<VecDeque<VoxelOwnerEpochEvent>>,
}

impl VoxelWorldEpoch {
    pub fn owner_epoch_sequence(&self) -> u64 {
        self.owner_epoch_sequence
    }

    pub fn world_id(&self) -> &str {
        &self.world_id
    }

    pub fn world_revision(&self) -> u64 {
        self.world_revision
    }

    pub fn region(&self) -> &VoxelChunkRegion {
        &self.region
    }

    pub fn registry(&self) -> &BlockStateRegistry {
        &self.registry
    }

    pub fn shape_table(&self) -> &CollisionShapeTable {
        &self.shape_table
    }

    pub fn shape_table_revision(&self) -> u64 {
        self.shape_table.revision()
    }

    pub fn absolute_rebase_origin(&self) -> BlockPosition {
        self.absolute_rebase_origin
    }

    pub fn event_feed_sequence(&self) -> u64 {
        self.event_feed_sequence
    }

    /// Latest per-world session-overlay cursor committed with this owner epoch.
    pub fn edit_ledger_revision(&self) -> u64 {
        self.edit_ledger_revision
    }

    /// Latest world-scoped settled-fluid sidecar cursor committed with this owner epoch.
    pub fn fluid_ledger_revision(&self) -> u64 {
        self.fluid_ledger_revision
    }

    /// Immutable view of the exact lifecycle feed whose cursor is part of this epoch.
    pub fn chunk_event_feed(&self) -> &VoxelChunkEventFeed {
        &self.event_feed
    }

    pub fn unloaded_chunks(&self) -> &BTreeSet<[i64; 2]> {
        &self.unloaded_chunks
    }

    pub fn is_chunk_loaded(&self, coord: [i64; 2]) -> bool {
        self.region.contains_source_chunk(coord) && !self.unloaded_chunks.contains(&coord)
    }

    /// Reads owner-publication history using an owner_epoch_sequence cursor. This is
    /// intentionally distinct from chunk_event_feed().events_after(), whose cursor
    /// advances only when the canonical chunk lifecycle feed publishes a notice.
    pub fn events_after(&self, sequence: u64) -> Result<Vec<VoxelOwnerEpochEvent>, String> {
        let Some(oldest) = self.events.front().map(|event| event.sequence) else {
            return Ok(Vec::new());
        };
        if sequence.saturating_add(1) < oldest {
            return Err(format!(
                "owner event history begins at sequence {oldest}; requested events after {sequence} were evicted"
            ));
        }
        Ok(self
            .events
            .iter()
            .filter(|event| event.sequence > sequence)
            .cloned()
            .collect())
    }

    /// Creates a borrowed snapshot whose every input and publication sequence comes from this epoch.
    pub fn collision_snapshot(
        &self,
        origin: BlockPosition,
        dimensions: [u32; 3],
    ) -> Result<VoxelCollisionSnapshot<'_>, String> {
        VoxelCollisionSnapshot::new(
            &self.world_id,
            self.world_revision,
            origin,
            dimensions,
            self.region.dimension_bounds,
            &self.region,
            &self.registry,
            &self.shape_table,
            &self.unloaded_chunks,
        )
        .map(|snapshot| {
            snapshot.with_owner_epoch_metadata(
                self.owner_epoch_sequence,
                self.absolute_rebase_origin,
                self.event_feed_sequence,
            )
        })
    }
}

/// The sole write boundary for the immutable production voxel world epoch.
pub struct VoxelWorldOwner {
    current: RwLock<Arc<VoxelWorldEpoch>>,
}

/// One expected-state-validated write included in an atomic behavior batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelBehaviorWriteCommitResult {
    pub position: BlockPosition,
    pub trigger: BlockBehaviorTrigger,
    pub previous_state: BlockStateKey,
    pub state: BlockStateKey,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
    pub edit_ledger_revision: u64,
}

#[derive(Clone, Debug)]
pub struct VoxelBehaviorCommitResult {
    pub epoch: Arc<VoxelWorldEpoch>,
    pub world_id: String,
    pub world_revision: u64,
    pub owner_epoch_sequence: u64,
    pub owner_event_sequence: u64,
    pub chunk_event_sequences: Vec<([i64; 2], u64)>,
    pub first_edit_ledger_revision: u64,
    pub edit_ledger_revision: u64,
    pub writes: Vec<VoxelBehaviorWriteCommitResult>,
}

#[derive(Clone, Debug)]
pub struct VoxelEditCommitResult {
    pub epoch: Arc<VoxelWorldEpoch>,
    pub world_id: String,
    pub world_revision: u64,
    pub position: BlockPosition,
    pub previous_state: BlockStateKey,
    pub state: BlockStateKey,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
    pub owner_epoch_sequence: u64,
    pub owner_event_sequence: u64,
    pub chunk_event_sequence: u64,
    pub edit_ledger_revision: u64,
}

/// One state-only change selected from the same immutable owner epoch.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelTargetStateChange {
    pub target: BlockRayHit,
    pub next_state: BlockStateKey,
}

fn validate_placement_support(
    epoch: &VoxelWorldEpoch,
    destination: BlockPosition,
    placed_state: &BlockStateKey,
    support_rule: &BlockSupportRule,
) -> Result<(), String> {
    if support_rule.is_none() {
        return Ok(());
    }

    let support_y = destination
        .y
        .checked_sub(1)
        .ok_or_else(|| "placement support Y coordinate underflowed".to_owned())?;
    let support_position = BlockPosition {
        y: support_y,
        ..destination
    };
    if !epoch.region.dimension_bounds.contains(support_position.y) {
        return Err(format!(
            "block {} at {:?} has no in-dimension support cell below",
            placed_state.block_id, destination
        ));
    }

    let address = block_chunk_address(support_position.x, support_position.z);
    let support_chunk = [address.chunk_x, address.chunk_z];
    if !epoch.is_chunk_loaded(support_chunk) {
        return Err(format!(
            "support cell {:?} is unavailable because source chunk {:?} is not loaded",
            support_position, support_chunk
        ));
    }
    let sampled = epoch
        .region
        .get_block_state(support_position)
        .map_err(|error| format!("could not read support cell {support_position:?}: {error}"))?
        .unwrap_or_else(BlockStateKey::air);
    let support_state = epoch
        .registry
        .canonicalize(&sampled)
        .map_err(|error| format!("support cell {support_position:?} is invalid: {error}"))?;
    let support_definition = epoch
        .registry
        .definition(&support_state.block_id)
        .ok_or_else(|| {
            format!(
                "support block '{}' at {:?} has no registered definition",
                support_state.block_id, support_position
            )
        })?;
    let satisfied =
        support_rule.is_satisfied_by(&support_state, support_definition, epoch.registry())?;
    if !satisfied {
        return Err(format!(
            "block {} at {:?} requires {:?} below, but found {} at {:?}",
            placed_state.block_id,
            destination,
            support_rule,
            support_state.block_id,
            support_position
        ));
    }
    Ok(())
}

impl VoxelWorldOwner {
    pub fn new(
        world_id: impl Into<String>,
        world_revision: u64,
        region: VoxelChunkRegion,
        registry: BlockStateRegistry,
        shape_table: CollisionShapeTable,
        unloaded_chunks: BTreeSet<[i64; 2]>,
        absolute_rebase_origin: BlockPosition,
    ) -> Result<Self, String> {
        Self::new_with_edit_ledger_revision(
            world_id,
            world_revision,
            region,
            registry,
            shape_table,
            unloaded_chunks,
            absolute_rebase_origin,
            0,
        )
    }

    pub fn new_with_edit_ledger_revision(
        world_id: impl Into<String>,
        world_revision: u64,
        region: VoxelChunkRegion,
        registry: BlockStateRegistry,
        shape_table: CollisionShapeTable,
        unloaded_chunks: BTreeSet<[i64; 2]>,
        absolute_rebase_origin: BlockPosition,
        edit_ledger_revision: u64,
    ) -> Result<Self, String> {
        Self::new_with_ledgers_revisions(
            world_id,
            world_revision,
            region,
            registry,
            shape_table,
            unloaded_chunks,
            absolute_rebase_origin,
            edit_ledger_revision,
            0,
        )
    }

    /// Constructs an owner whose immutable epoch is already synchronized with both world-level
    /// sidecar cursors. Persistence/streaming restoration must validate the restored ledgers
    /// against this owner before publishing it to runtime consumers.
    pub fn new_with_ledgers_revisions(
        world_id: impl Into<String>,
        world_revision: u64,
        region: VoxelChunkRegion,
        registry: BlockStateRegistry,
        shape_table: CollisionShapeTable,
        unloaded_chunks: BTreeSet<[i64; 2]>,
        absolute_rebase_origin: BlockPosition,
        edit_ledger_revision: u64,
        fluid_ledger_revision: u64,
    ) -> Result<Self, String> {
        let epoch = VoxelWorldEpoch {
            owner_epoch_sequence: 0,
            world_id: world_id.into(),
            world_revision,
            region: Arc::new(region),
            registry: Arc::new(registry),
            shape_table: Arc::new(shape_table),
            unloaded_chunks: Arc::new(unloaded_chunks),
            absolute_rebase_origin,
            event_feed_sequence: 0,
            edit_ledger_revision,
            fluid_ledger_revision,
            event_feed: Arc::new(VoxelChunkEventFeed::default()),
            events: Arc::new(VecDeque::new()),
        };
        Self::validate_epoch(&epoch)?;
        Ok(Self {
            current: RwLock::new(Arc::new(epoch)),
        })
    }

    pub fn read_epoch(&self) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.current
            .read()
            .map(|epoch| Arc::clone(&epoch))
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())
    }

    /// Clones a set of owner epochs while every owner's publication read lock is held.
    ///
    /// Locks are acquired by owner address, matching cross-owner write transactions. The returned
    /// vector preserves caller order. Repeated owner handles are rejected because recursively
    /// acquiring the same RwLock is not a safe snapshot contract.
    pub fn read_epochs_consistently(owners: &[&Self]) -> Result<Vec<Arc<VoxelWorldEpoch>>, String> {
        let mut lock_order = (0..owners.len()).collect::<Vec<_>>();
        lock_order.sort_unstable_by_key(|index| owners[*index] as *const Self as usize);
        if lock_order
            .windows(2)
            .any(|pair| std::ptr::eq(owners[pair[0]], owners[pair[1]]))
        {
            return Err("consistent voxel snapshot contains a duplicate owner handle".to_owned());
        }

        let mut guards = Vec::with_capacity(owners.len());
        for index in &lock_order {
            guards.push(
                owners[*index]
                    .current
                    .read()
                    .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?,
            );
        }

        let mut epochs = vec![None; owners.len()];
        for (index, guard) in lock_order.iter().zip(guards.iter()) {
            epochs[*index] = Some(Arc::clone(&*guard));
        }
        epochs
            .into_iter()
            .map(|epoch| {
                epoch.ok_or_else(|| "consistent voxel snapshot omitted an owner epoch".to_owned())
            })
            .collect()
    }

    /// Runs a read operation while the current owner-epoch lock remains held.
    ///
    /// Use this for short cross-subsystem operations that must exclude publication
    /// (for example, the solver adapter's revision check plus queue submission).
    /// Long packing work should instead clone read_epoch() once and operate on that
    /// immutable Arc without blocking writers.
    ///
    /// The callback must not re-enter this owner or attempt a publication.
    pub fn with_current_epoch<R>(
        &self,
        read: impl FnOnce(&VoxelWorldEpoch) -> R,
    ) -> Result<R, String> {
        let guard = self
            .current
            .read()
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?;
        Ok(read(guard.as_ref()))
    }

    /// Publishes one revised source chunk with copy-on-write region replacement.
    pub fn publish_chunk(
        &self,
        chunk: VoxelChunk,
        world_revision: u64,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            ensure_world_revision_not_older(world_revision, next.world_revision)?;
            let coord = chunk.chunk_coord;
            let was_unloaded = next.unloaded_chunks.contains(&coord);
            let previous = next.region.source_chunk(coord).ok_or_else(|| {
                format!("source chunk {coord:?} is not owned by the published voxel region")
            })?;
            if chunk.chunk_revision() < previous.chunk_revision() {
                return Err(format!(
                    "source chunk {coord:?} revision regressed from {} to {}",
                    previous.chunk_revision(),
                    chunk.chunk_revision()
                ));
            }
            chunk.validate_with_registry(&next.registry)?;
            let replacement = next.region.with_replaced_source_chunk(chunk.clone())?;
            next.region = Arc::new(replacement);
            publish_chunk_notice(
                next,
                if was_unloaded {
                    VoxelChunkLifecycleKind::Loaded
                } else {
                    VoxelChunkLifecycleKind::Revised
                },
                &chunk,
                world_revision,
            );
            let mut unloaded = (*next.unloaded_chunks).clone();
            unloaded.remove(&coord);
            next.unloaded_chunks = Arc::new(unloaded);
            next.world_revision = world_revision;
            Ok((
                VoxelOwnerEpochChangeKind::ChunkPublished,
                Some(coord),
                Some(chunk.chunk_revision()),
            ))
        })
    }

    /// Test-only compatibility surface for pre-transaction interaction fixtures. Production
    /// builds expose only the owner-plus-ledger commit method below.
    #[cfg(test)]
    pub fn break_target(&self, target: &BlockRayHit) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.break_target_with_ledger(target, &mut VoxelEditLedger::default())
            .map(|commit| commit.epoch)
    }

    /// Commits a break to both the live owner and the in-memory world overlay under one owner
    /// publication boundary. The overlay write is validated before the new epoch becomes visible.
    pub fn break_target_with_ledger(
        &self,
        target: &BlockRayHit,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelEditCommitResult, String> {
        self.commit_edit(ledger, |next| {
            validate_interaction_target(next, target)?;
            let coord = target.source_chunk_coord;
            let mut chunk = next.region.source_chunk(coord).cloned().ok_or_else(|| {
                format!("voxel target chunk {coord:?} is outside the owner region")
            })?;
            let definition = next
                .registry
                .definition(&target.state.block_id)
                .ok_or_else(|| {
                    format!(
                        "voxel target block {} is no longer registered",
                        target.state.block_id
                    )
                })?;
            if !definition.capabilities.interactions.breakable || target.state.is_air() {
                return Err(format!("block {} is not breakable", target.state.block_id));
            }

            chunk
                .set_block_state_registered(target.position, BlockStateKey::air(), &next.registry)
                .map_err(|error| {
                    format!(
                        "could not break voxel block at {:?}: {error}",
                        target.position
                    )
                })?;
            let revision = chunk.chunk_revision();
            let replacement = next.region.with_replaced_source_chunk(chunk.clone())?;
            next.region = Arc::new(replacement);
            Ok((
                target.position,
                target.state.clone(),
                BlockStateKey::air(),
                coord,
                revision,
            ))
        })
    }

    /// Applies a property-state transition to the exact block selected by a current ray hit.
    /// Block identity is immutable; the registered state schema validates every replacement
    /// property. This is the common owner/ledger commit boundary for stateful block adapters.
    pub fn update_target_state_with_ledger(
        &self,
        target: &BlockRayHit,
        state: BlockStateKey,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelEditCommitResult, String> {
        self.commit_edit(ledger, |next| {
            validate_interaction_target(next, target)?;
            let state = next
                .registry
                .canonicalize(&state)
                .map_err(|error| format!("replacement block state is invalid: {error}"))?;
            if state.block_id != target.state.block_id {
                return Err(format!(
                    "target-state update cannot replace block identity {} with {}",
                    target.state.block_id, state.block_id
                ));
            }
            if state == target.state {
                return Err(format!(
                    "target-state update for {} contains no property changes",
                    state.block_id
                ));
            }

            let coord = target.source_chunk_coord;
            let mut chunk = next.region.source_chunk(coord).cloned().ok_or_else(|| {
                format!("voxel target chunk {coord:?} is outside the owner region")
            })?;
            chunk
                .set_block_state_registered(target.position, state.clone(), &next.registry)
                .map_err(|error| {
                    format!(
                        "could not update voxel block state at {:?}: {error}",
                        target.position
                    )
                })?;
            let revision = chunk.chunk_revision();
            let replacement = next.region.with_replaced_source_chunk(chunk)?;
            next.region = Arc::new(replacement);
            Ok((
                target.position,
                target.state.clone(),
                state,
                coord,
                revision,
            ))
        })
    }

    /// Applies multiple declared state-property changes in one owner and edit-ledger
    /// transaction. This is the reusable reducer for multi-property block interactions.
    pub fn set_target_properties_with_ledger(
        &self,
        target: &BlockRayHit,
        changes: &BTreeMap<String, String>,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        if changes.is_empty() {
            return Err("target-state update must contain at least one property change".to_owned());
        }
        let epoch = self.read_epoch()?;
        validate_interaction_target(&epoch, target)?;
        let definition = epoch
            .registry
            .definition(&target.state.block_id)
            .ok_or_else(|| format!("voxel target block {} is no longer registered", target.state.block_id))?;
        let mut properties = target.state.properties.clone();
        for (name, value) in changes {
            if name.trim().is_empty()
                || name.trim() != name
                || !name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
            {
                return Err(format!("target-state property name '{name}' is not canonical"));
            }
            let property = definition.properties.get(name).ok_or_else(|| {
                format!(
                    "block {} has no declared state property '{}'",
                    target.state.block_id, name
                )
            })?;
            if !property.allowed_values.contains(value) {
                return Err(format!(
                    "block {} property '{}' does not allow '{}'",
                    target.state.block_id, name, value
                ));
            }
            properties.insert(name.clone(), value.clone());
        }
        let state = BlockStateKey::new(target.state.block_id.clone(), properties)?;
        self.update_target_state_batch_with_ledger(
            &[VoxelTargetStateChange {
                target: target.clone(),
                next_state: state,
            }],
            ledger,
        )
    }

    /// Sets one explicitly declared property to an allowed value.
    pub fn set_target_property_with_ledger(
        &self,
        target: &BlockRayHit,
        property_name: &str,
        value: &str,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        self.set_target_properties_with_ledger(
            target,
            &BTreeMap::from([(property_name.to_owned(), value.to_owned())]),
            ledger,
        )
    }

    /// Toggles an explicitly declared boolean property. This is a state reducer only:
    /// timed releases, redstone propagation and family-specific lifecycle remain separate.
    pub fn toggle_target_boolean_property_with_ledger(
        &self,
        target: &BlockRayHit,
        property_name: &str,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        let epoch = self.read_epoch()?;
        validate_interaction_target(&epoch, target)?;
        let definition = epoch
            .registry
            .definition(&target.state.block_id)
            .ok_or_else(|| format!("voxel target block {} is no longer registered", target.state.block_id))?;
        let property = definition.properties.get(property_name).ok_or_else(|| {
            format!(
                "block {} has no declared state property '{}'",
                target.state.block_id, property_name
            )
        })?;
        if property.allowed_values != BTreeSet::from(["false".to_owned(), "true".to_owned()]) {
            return Err(format!(
                "block {} property '{}' is not an explicit boolean domain",
                target.state.block_id, property_name
            ));
        }
        let current = target.state.property(property_name).ok_or_else(|| {
            format!(
                "current state for {} is missing property '{}'",
                target.state.block_id, property_name
            )
        })?;
        let value = if current == "true" { "false" } else { "true" };
        self.set_target_property_with_ledger(target, property_name, value, ledger)
    }

    /// Sets the waterlogged state bit for blocks whose registered source descriptor
    /// explicitly declares waterloggable=true and a boolean waterlogged property.
    /// This does not simulate bucket items, fluid placement, source-fluid checks or flow.
    pub fn set_waterlogged_target_with_ledger(
        &self,
        target: &BlockRayHit,
        waterlogged: bool,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        let epoch = self.read_epoch()?;
        validate_interaction_target(&epoch, target)?;
        let definition = epoch
            .registry
            .definition(&target.state.block_id)
            .ok_or_else(|| {
                format!(
                    "voxel target block {} is no longer registered",
                    target.state.block_id
                )
            })?;
        if !definition.capabilities.waterloggable {
            return Err(format!(
                "block {} does not declare waterloggable capability",
                target.state.block_id
            ));
        }
        let property = definition.properties.get("waterlogged").ok_or_else(|| {
            format!(
                "waterloggable block {} has no waterlogged state property",
                target.state.block_id
            )
        })?;
        if property.allowed_values != BTreeSet::from(["false".to_owned(), "true".to_owned()]) {
            return Err(format!(
                "waterlogged property for {} must be the explicit boolean domain",
                target.state.block_id
            ));
        }
        self.set_target_property_with_ledger(
            target,
            "waterlogged",
            if waterlogged { "true" } else { "false" },
            ledger,
        )
    }

    /// Test-only compatibility surface for pre-transaction interaction fixtures.
    #[cfg(test)]
    pub fn place_target(
        &self,
        target: &BlockRayHit,
        state: BlockStateKey,
        placement_guard: impl FnOnce(BlockPosition, &BlockCapabilities) -> bool,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.place_target_with_ledger(
            target,
            state,
            &mut VoxelEditLedger::default(),
            placement_guard,
        )
        .map(|commit| commit.epoch)
    }

    /// Commits placement to both the live owner and the in-memory world overlay. The guard runs
    /// under the owner write lock and the overlay is recorded before the new epoch is published.
    pub fn place_target_with_ledger(
        &self,
        target: &BlockRayHit,
        state: BlockStateKey,
        ledger: &mut VoxelEditLedger,
        placement_guard: impl FnOnce(BlockPosition, &BlockCapabilities) -> bool,
    ) -> Result<VoxelEditCommitResult, String> {
        self.commit_edit(ledger, |next| {
            validate_interaction_target(next, target)?;
            let destination = target
                .placement_position()
                .ok_or_else(|| "voxel target has no unambiguous placement face".to_owned())?;
            let address = super::block_chunk_address(destination.x, destination.z);
            let coord = [address.chunk_x, address.chunk_z];
            if !next.region.contains_source_chunk(coord) {
                return Err(format!(
                    "voxel placement destination {:?} is outside the published region",
                    destination
                ));
            }
            if !next.is_chunk_loaded(coord) {
                return Err(format!(
                    "voxel placement destination chunk {coord:?} is not loaded"
                ));
            }

            let placement_face = target.face.ok_or_else(|| {
                "voxel target has no unambiguous placement face".to_owned()
            })?;
            let state = resolve_block_placement_state(&state, placement_face, &next.registry)?;

            let previous_state = next
                .region
                .get_block_state(destination)
                .map_err(|error| format!("could not read voxel placement destination: {error}"))?
                .unwrap_or_else(BlockStateKey::air);
            let previous_state = next
                .registry
                .canonicalize(&previous_state)
                .map_err(|error| format!("placement destination state is invalid: {error}"))?;
            if !previous_state.is_air() {
                let current_definition = next
                    .registry
                    .definition(&previous_state.block_id)
                    .expect("canonicalized destination state must be registered");
                let replaceable = current_definition.capabilities.interactions.replaceable
                    || current_definition
                        .capabilities
                        .fluid
                        .as_ref()
                        .is_some_and(|fluid| fluid.replaceable);
                if !replaceable {
                    return Err(format!(
                        "voxel placement destination {:?} contains non-replaceable block {}",
                        destination, previous_state.block_id
                    ));
                }
            }

            let state = next
                .registry
                .canonicalize(&state)
                .map_err(|error| format!("selected placement state is invalid: {error}"))?;
            if state.is_air() {
                return Err("air is not a placeable block state".to_owned());
            }
            let definition = next
                .registry
                .definition(&state.block_id)
                .expect("canonicalized placement state must be registered");
            if !definition.capabilities.interactions.placeable {
                return Err(format!("block {} is not placeable", state.block_id));
            }
            validate_placement_support(
                next,
                destination,
                &state,
                &definition.capabilities.support,
            )?;
            if !placement_guard(destination, &definition.capabilities) {
                return Err(format!(
                    "voxel placement at {:?} would overlap the player collision volume",
                    destination
                ));
            }

            let mut chunk = next
                .region
                .source_chunk(coord)
                .cloned()
                .ok_or_else(|| format!("voxel placement chunk {coord:?} is unavailable"))?;
            chunk
                .set_block_state_registered(destination, state.clone(), &next.registry)
                .map_err(|error| {
                    format!("could not place voxel block at {:?}: {error}", destination)
                })?;
            let revision = chunk.chunk_revision();
            let replacement = next.region.with_replaced_source_chunk(chunk.clone())?;
            next.region = Arc::new(replacement);
            Ok((destination, previous_state, state, coord, revision))
        })
    }

    /// Atomically places into an adjacent owner when the selected block and destination
    /// fall on opposite sides of a source-region boundary.
    ///
    /// Both owner publication locks are acquired in a stable address order. The source epoch is
    /// held read-stable while its hit token is validated; the destination epoch is then staged
    /// with the world overlay and lifecycle event before either owner lock is released. Only the
    /// destination epoch advances because only its owned chunk changes. A rejected validation,
    /// placement guard, sequence reservation, or ledger write publishes neither state.
    pub fn place_target_across_owners_with_ledger(
        source_owner: &Self,
        destination_owner: &Self,
        target: &BlockRayHit,
        state: BlockStateKey,
        ledger: &mut VoxelEditLedger,
        placement_guard: impl FnOnce(BlockPosition, &BlockCapabilities) -> bool,
    ) -> Result<VoxelEditCommitResult, String> {
        let source_address = source_owner as *const Self as usize;
        let destination_address = destination_owner as *const Self as usize;
        if source_address == destination_address {
            return source_owner.place_target_with_ledger(target, state, ledger, placement_guard);
        }

        // Never acquire two owner locks in caller-supplied order: simultaneous placements from
        // opposite sides of a boundary must not deadlock by locking A→B and B→A respectively.
        let source_is_first = source_address < destination_address;
        let (mut first_guard, mut second_guard) =
            if source_is_first {
                (
                    source_owner.current.write().map_err(|_| {
                        "source voxel owner publication lock is poisoned".to_owned()
                    })?,
                    destination_owner.current.write().map_err(|_| {
                        "destination voxel owner publication lock is poisoned".to_owned()
                    })?,
                )
            } else {
                (
                    destination_owner.current.write().map_err(|_| {
                        "destination voxel owner publication lock is poisoned".to_owned()
                    })?,
                    source_owner.current.write().map_err(|_| {
                        "source voxel owner publication lock is poisoned".to_owned()
                    })?,
                )
            };
        let (source_epoch, destination_epoch) = if source_is_first {
            (&**first_guard, &**second_guard)
        } else {
            (&**second_guard, &**first_guard)
        };

        validate_interaction_target(source_epoch, target)?;
        let destination = target
            .placement_position()
            .ok_or_else(|| "voxel target has no unambiguous placement face".to_owned())?;
        if !(destination_epoch.region.dimension_bounds.min_y
            ..destination_epoch.region.dimension_bounds.max_y_exclusive)
            .contains(&destination.y)
        {
            return Err(format!(
                "voxel placement destination {:?} is outside the destination dimension bounds",
                destination
            ));
        }

        let destination_address = block_chunk_address(destination.x, destination.z);
        let destination_chunk_coord = [destination_address.chunk_x, destination_address.chunk_z];
        if !source_epoch
            .region
            .contains_source_chunk(target.source_chunk_coord)
            || source_epoch
                .region
                .contains_source_chunk(destination_chunk_coord)
            || !destination_epoch
                .region
                .contains_source_chunk(destination_chunk_coord)
            || destination_epoch
                .region
                .contains_source_chunk(target.source_chunk_coord)
        {
            return Err(format!(
                "cross-owner placement does not resolve to two disjoint owners for source chunk {:?} and destination chunk {:?}",
                target.source_chunk_coord, destination_chunk_coord
            ));
        }
        let chunk_delta_x =
            i128::from(destination_chunk_coord[0]) - i128::from(target.source_chunk_coord[0]);
        let chunk_delta_z =
            i128::from(destination_chunk_coord[1]) - i128::from(target.source_chunk_coord[1]);
        if chunk_delta_x.abs() + chunk_delta_z.abs() != 1 {
            return Err(format!(
                "cross-owner placement must cross exactly one cardinal source-chunk boundary, got {:?} to {:?}",
                target.source_chunk_coord, destination_chunk_coord
            ));
        }
        if !destination_epoch.is_chunk_loaded(destination_chunk_coord) {
            return Err(format!(
                "voxel placement destination chunk {destination_chunk_coord:?} is not loaded"
            ));
        }

        if source_epoch.world_id != destination_epoch.world_id
            || source_epoch.world_revision != destination_epoch.world_revision
            || source_epoch.region.dimension_bounds != destination_epoch.region.dimension_bounds
            || source_epoch.absolute_rebase_origin != destination_epoch.absolute_rebase_origin
            || source_epoch.shape_table.revision() != destination_epoch.shape_table.revision()
            || source_epoch.shape_table.registry_fingerprint()
                != destination_epoch.shape_table.registry_fingerprint()
        {
            return Err(
                "cross-owner placement requires matching world/dimension, absolute rebase origin, registry fingerprint and shape-table revision"
                    .to_owned(),
            );
        }
        let world_id = source_epoch.world_id.clone();
        let world_revision = source_epoch.world_revision;
        let ledger_revision = ledger.revision_for_world(&world_id);
        if source_epoch.edit_ledger_revision != ledger_revision
            || destination_epoch.edit_ledger_revision != ledger_revision
        {
            return Err(format!(
                "cross-owner placement requires both owners at world edit-ledger revision {ledger_revision}; source is {}, destination is {}",
                source_epoch.edit_ledger_revision, destination_epoch.edit_ledger_revision
            ));
        }

        let placement_face = target.face.ok_or_else(|| {
            "voxel target has no unambiguous placement face".to_owned()
        })?;
        let state = resolve_block_placement_state(&state, placement_face, &destination_epoch.registry)?;

        let previous_state = destination_epoch
            .region
            .get_block_state(destination)
            .map_err(|error| format!("could not read voxel placement destination: {error}"))?
            .unwrap_or_else(BlockStateKey::air);
        let previous_state = destination_epoch
            .registry
            .canonicalize(&previous_state)
            .map_err(|error| format!("placement destination state is invalid: {error}"))?;
        if !previous_state.is_air() {
            let current_definition = destination_epoch
                .registry
                .definition(&previous_state.block_id)
                .expect("canonicalized destination state must be registered");
            let replaceable = current_definition.capabilities.interactions.replaceable
                || current_definition
                    .capabilities
                    .fluid
                    .as_ref()
                    .is_some_and(|fluid| fluid.replaceable);
            if !replaceable {
                return Err(format!(
                    "voxel placement destination {:?} contains non-replaceable block {}",
                    destination, previous_state.block_id
                ));
            }
        }

        let state = destination_epoch
            .registry
            .canonicalize(&state)
            .map_err(|error| format!("selected placement state is invalid: {error}"))?;
        if state.is_air() {
            return Err("air is not a placeable block state".to_owned());
        }
        let definition = destination_epoch
            .registry
            .definition(&state.block_id)
            .expect("canonicalized placement state must be registered");
        if !definition.capabilities.interactions.placeable {
            return Err(format!("block {} is not placeable", state.block_id));
        }
        validate_placement_support(
            destination_epoch,
            destination,
            &state,
            &definition.capabilities.support,
        )?;
        if !placement_guard(destination, &definition.capabilities) {
            return Err(format!(
                "voxel placement at {:?} would overlap the player collision volume",
                destination
            ));
        }

        let mut chunk = destination_epoch
            .region
            .source_chunk(destination_chunk_coord)
            .cloned()
            .ok_or_else(|| {
                format!("voxel placement chunk {destination_chunk_coord:?} is unavailable")
            })?;
        chunk
            .set_block_state_registered(destination, state.clone(), &destination_epoch.registry)
            .map_err(|error| {
                format!("could not place voxel block at {:?}: {error}", destination)
            })?;
        let chunk_revision = chunk.chunk_revision();
        let replacement = destination_epoch
            .region
            .with_replaced_source_chunk(chunk.clone())?;

        let committed_ledger_revision = ledger_revision
            .checked_add(1)
            .ok_or_else(|| format!("voxel edit revision overflowed for world '{world_id}'"))?;
        let mut next = destination_epoch.clone();
        next.owner_epoch_sequence = next
            .owner_epoch_sequence
            .checked_add(1)
            .ok_or_else(|| "voxel owner epoch sequence overflowed".to_owned())?;
        let owner_event_sequence = next.owner_epoch_sequence;
        next.region = Arc::new(replacement);
        next.edit_ledger_revision = committed_ledger_revision;

        let mut lifecycle_feed = (*next.event_feed).clone();
        lifecycle_feed.ensure_next_sequence_available()?;
        lifecycle_feed.publish_owner_revised(
            &world_id,
            world_revision,
            owner_event_sequence,
            committed_ledger_revision,
            &chunk,
        );
        next.event_feed_sequence = lifecycle_feed.latest_sequence();
        next.event_feed = Arc::new(lifecycle_feed);
        let chunk_event_sequence = next.event_feed_sequence;

        let event = VoxelOwnerEpochEvent {
            sequence: owner_event_sequence,
            owner_epoch_sequence: owner_event_sequence,
            kind: VoxelOwnerEpochChangeKind::ChunkPublished,
            world_id: world_id.clone(),
            world_revision,
            shape_table_revision: next.shape_table.revision(),
            absolute_rebase_origin: next.absolute_rebase_origin,
            source_chunk_coord: Some(destination_chunk_coord),
            chunk_revision: Some(chunk_revision),
            event_feed_sequence: chunk_event_sequence,
            edit_ledger_revision: Some(committed_ledger_revision),
            fluid_ledger_revision: None,
            edited_position: Some(destination),
            previous_state: Some(previous_state.clone()),
            edited_state: Some(state.clone()),
            edited_cells: vec![VoxelOwnerEpochEditedCell {
                position: destination,
                previous_state: previous_state.clone(),
                state: state.clone(),
                source_chunk_coord: destination_chunk_coord,
                chunk_revision,
                edit_ledger_revision: committed_ledger_revision,
                trigger: None,
            }],
        };
        let mut owner_events = (*next.events).clone();
        owner_events.push_back(event);
        while owner_events.len() > VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT {
            owner_events.pop_front();
        }
        next.events = Arc::new(owner_events);
        Self::validate_epoch(&next)?;

        // All owner/event validation and sequence reservations are complete. record() performs
        // its own canonicalization and revision-overflow checks before changing the overlay;
        // after it returns, only infallible Arc publication remains under the two owner locks.
        let recorded_ledger_revision = ledger.record(&world_id, destination, state.clone())?;
        debug_assert_eq!(recorded_ledger_revision, committed_ledger_revision);

        let epoch = Arc::new(next);
        if source_is_first {
            *second_guard = Arc::clone(&epoch);
        } else {
            *first_guard = Arc::clone(&epoch);
        }

        Ok(VoxelEditCommitResult {
            epoch,
            world_id,
            world_revision,
            position: destination,
            previous_state,
            state,
            source_chunk_coord: destination_chunk_coord,
            chunk_revision,
            owner_epoch_sequence: owner_event_sequence,
            owner_event_sequence,
            chunk_event_sequence,
            edit_ledger_revision: committed_ledger_revision,
        })
    }

    /// Atomically replaces the full immutable 64-chunk terrain tile.
    pub fn publish_region(
        &self,
        region: VoxelChunkRegion,
        world_revision: u64,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            ensure_world_revision_not_older(world_revision, next.world_revision)?;
            if region.terrain_coord != next.region.terrain_coord
                || region.source_chunk_origin != next.region.source_chunk_origin
                || region.dimension_bounds != next.region.dimension_bounds
            {
                return Err(
                    "published voxel region must retain the owner's terrain, source origin and dimension bounds"
                        .to_owned(),
                );
            }
            validate_region(&region, &next.registry, &next.unloaded_chunks)?;
            next.region = Arc::new(region);
            next.world_revision = world_revision;
            publish_all_region_notices(next);
            Ok((VoxelOwnerEpochChangeKind::RegionPublished, None, None))
        })
    }

    /// Advances a region owner's per-world edit cursor after replaying the corresponding
    /// bounded overlay snapshot. Only source chunks whose canonical contents actually changed
    /// publish Revised notices; unchanged chunks do not fan a remote edit out to the full tile.
    pub fn publish_region_with_edit_ledger_revision(
        &self,
        region: VoxelChunkRegion,
        world_revision: u64,
        edit_ledger_revision: u64,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            ensure_world_revision_not_older(world_revision, next.world_revision)?;
            if edit_ledger_revision < next.edit_ledger_revision {
                return Err(format!(
                    "voxel owner edit-ledger revision regressed from {} to {}",
                    next.edit_ledger_revision, edit_ledger_revision
                ));
            }
            if region.terrain_coord != next.region.terrain_coord
                || region.source_chunk_origin != next.region.source_chunk_origin
                || region.dimension_bounds != next.region.dimension_bounds
            {
                return Err(
                    "edit-ledger replay must retain the owner's terrain, source origin and dimension bounds"
                        .to_owned(),
                );
            }
            validate_region(&region, &next.registry, &next.unloaded_chunks)?;
            let next_owner_epoch_sequence = next
                .owner_epoch_sequence
                .checked_add(1)
                .ok_or_else(|| "voxel owner epoch sequence overflowed".to_owned())?;
            let previous_region = Arc::clone(&next.region);
            next.region = Arc::new(region);
            next.world_revision = world_revision;
            next.edit_ledger_revision = edit_ledger_revision;
            publish_changed_source_chunk_notices(
                next,
                &previous_region,
                next_owner_epoch_sequence,
            )?;
            Ok((VoxelOwnerEpochChangeKind::EditLedgerSynchronized, None, None))
        })
    }

    /// Advances this owner's cursor after the world-scoped fluid sidecar changes.
    ///
    /// The sidecar's absolute positions are checked against this immutable owner epoch before
    /// publication. Records in other regions or currently unloaded chunks remain durable but
    /// are validated when those source chunks are loaded into an owner. A bad state pin prevents
    /// the cursor from advancing, so fluid simulation must keep deferring for this owner.
    pub fn publish_fluid_ledger_revision(
        &self,
        ledger: &VoxelFluidLedger,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            let revision = ledger.revision_for_world(&next.world_id);
            if revision < next.fluid_ledger_revision {
                return Err(format!(
                    "voxel owner fluid-ledger revision regressed from {} to {}",
                    next.fluid_ledger_revision, revision
                ));
            }
            if revision == next.fluid_ledger_revision {
                return Err(format!(
                    "voxel owner already represents fluid-ledger revision {revision}"
                ));
            }
            validate_fluid_ledger_for_epoch(next, ledger)?;
            next.fluid_ledger_revision = revision;
            Ok((VoxelOwnerEpochChangeKind::FluidLedgerSynchronized, None, None))
        })
    }

    /// Registry and shape table share one commit; a consumer cannot observe mismatched revisions.
    pub fn replace_registry_and_shape_table(
        &self,
        registry: BlockStateRegistry,
        shape_table: CollisionShapeTable,
        world_revision: u64,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            ensure_world_revision_not_older(world_revision, next.world_revision)?;
            if shape_table.registry_fingerprint() != fingerprint_registry(&registry)? {
                return Err(
                    "replacement collision shape table does not match the replacement registry"
                        .to_owned(),
                );
            }
            validate_region(&next.region, &registry, &next.unloaded_chunks)?;
            next.registry = Arc::new(registry);
            next.shape_table = Arc::new(shape_table);
            next.world_revision = world_revision;
            publish_all_region_notices(next);
            Ok((
                VoxelOwnerEpochChangeKind::RegistryAndShapeTableReplaced,
                None,
                None,
            ))
        })
    }

    /// Replaces only shape data when its registry fingerprint remains identical.
    pub fn replace_shape_table(
        &self,
        shape_table: CollisionShapeTable,
        world_revision: u64,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            ensure_world_revision_not_older(world_revision, next.world_revision)?;
            if shape_table.registry_fingerprint() != fingerprint_registry(&next.registry)? {
                return Err(
                    "replacement collision shape table does not match the published registry"
                        .to_owned(),
                );
            }
            next.shape_table = Arc::new(shape_table);
            next.world_revision = world_revision;
            publish_all_region_notices(next);
            Ok((VoxelOwnerEpochChangeKind::ShapeTableReplaced, None, None))
        })
    }

    pub fn mark_chunk_unloaded(&self, coord: [i64; 2]) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            if !next.region.contains_source_chunk(coord) {
                return Err(format!(
                    "cannot mark non-owned source chunk {coord:?} unloaded in this voxel epoch"
                ));
            }
            let mut unloaded = (*next.unloaded_chunks).clone();
            unloaded.insert(coord);
            next.unloaded_chunks = Arc::new(unloaded);
            let chunk = next.region.source_chunk(coord).unwrap().clone();
            let world_revision = next.world_revision;
            publish_chunk_notice(
                next,
                VoxelChunkLifecycleKind::Unloaded,
                &chunk,
                world_revision,
            );
            Ok((
                VoxelOwnerEpochChangeKind::ChunkAvailabilityChanged,
                Some(coord),
                next.region
                    .source_chunk(coord)
                    .map(VoxelChunk::chunk_revision),
            ))
        })
    }

    pub fn mark_chunk_loaded(&self, coord: [i64; 2]) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            if !next.region.contains_source_chunk(coord) {
                return Err(format!(
                    "cannot mark non-owned source chunk {coord:?} loaded in this voxel epoch"
                ));
            }
            let mut unloaded = (*next.unloaded_chunks).clone();
            unloaded.remove(&coord);
            next.unloaded_chunks = Arc::new(unloaded);
            let chunk = next.region.source_chunk(coord).unwrap().clone();
            let world_revision = next.world_revision;
            publish_chunk_notice(
                next,
                VoxelChunkLifecycleKind::Loaded,
                &chunk,
                world_revision,
            );
            Ok((
                VoxelOwnerEpochChangeKind::ChunkAvailabilityChanged,
                Some(coord),
                next.region
                    .source_chunk(coord)
                    .map(VoxelChunk::chunk_revision),
            ))
        })
    }

    pub fn publish_rebase(
        &self,
        absolute_rebase_origin: BlockPosition,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        self.commit(|next| {
            next.absolute_rebase_origin = absolute_rebase_origin;
            Ok((VoxelOwnerEpochChangeKind::Rebased, None, None))
        })
    }

    /// Applies several interaction-driven state changes to one immutable owner epoch.
    /// All target tokens and replacement schemas are checked before a single owner+ledger
    /// publication. This supports paired state transitions without sequential partial commits;
    /// source-specific pair rules and placement/survival checks remain the caller's responsibility.
    pub fn update_target_state_batch_with_ledger(
        &self,
        changes: &[VoxelTargetStateChange],
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        if changes.is_empty() {
            return Err("target-state batch contains no changes".to_owned());
        }
        let epoch = self.read_epoch()?;
        let mut seen = BTreeSet::new();
        let mut writes = Vec::with_capacity(changes.len());
        for change in changes {
            validate_interaction_target(&epoch, &change.target)?;
            let position = change.target.position;
            if !seen.insert((position.x, position.y, position.z)) {
                return Err(format!("target-state batch contains duplicate position {position:?}"));
            }
            let next_state = epoch
                .registry
                .canonicalize(&change.next_state)
                .map_err(|error| format!("replacement state at {position:?} is invalid: {error}"))?;
            if next_state.block_id != change.target.state.block_id {
                return Err(format!(
                    "interaction batch cannot replace block identity {} with {} at {position:?}",
                    change.target.state.block_id, next_state.block_id
                ));
            }
            writes.push(BlockBehaviorWrite {
                position,
                expected_state: change.target.state.clone(),
                next_state,
                trigger: BlockBehaviorTrigger::Interaction,
            });
        }
        self.commit_behavior_writes(
            epoch.world_id(),
            epoch.world_revision(),
            epoch.owner_epoch_sequence(),
            &writes,
            ledger,
        )
    }

    /// Applies a deterministic behavior write-set against the exact immutable epoch that
    /// produced it. All expected states, owner availability and replacement states are checked
    /// before any ledger or owner publication; every write then commits in one owner epoch.
    pub fn commit_behavior_writes(
        &self,
        expected_world_id: &str,
        expected_world_revision: u64,
        expected_owner_epoch_sequence: u64,
        writes: &[BlockBehaviorWrite],
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        if expected_world_id.trim().is_empty() {
            return Err("behavior commits require a non-empty world identity".to_owned());
        }
        if writes.is_empty() {
            return Err("behavior commit contains no proposed writes".to_owned());
        }

        let mut guard = self
            .current
            .write()
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?;
        if guard.world_id != expected_world_id
            || guard.world_revision != expected_world_revision
            || guard.owner_epoch_sequence != expected_owner_epoch_sequence
        {
            return Err(format!(
                "stale behavior intent: expected world '{expected_world_id}' revision {expected_world_revision} owner epoch {expected_owner_epoch_sequence}, current world '{}' revision {} owner epoch {}",
                guard.world_id, guard.world_revision, guard.owner_epoch_sequence
            ));
        }

        let mut next = (**guard).clone();
        let mut seen_positions = BTreeSet::new();
        let mut staged_chunks = BTreeMap::<[i64; 2], VoxelChunk>::new();
        let mut proposals = Vec::with_capacity(writes.len());

        for write in writes {
            let position_key = [
                write.position.x,
                i64::from(write.position.y),
                write.position.z,
            ];
            if !seen_positions.insert(position_key) {
                return Err(format!(
                    "behavior intent contains duplicate writes for block {:?}",
                    write.position
                ));
            }

            let address = super::block_chunk_address(write.position.x, write.position.z);
            let source_chunk_coord = [address.chunk_x, address.chunk_z];
            if !next.region.contains_source_chunk(source_chunk_coord) {
                return Err(format!(
                    "behavior write {:?} is outside the owner region",
                    write.position
                ));
            }
            if !next.is_chunk_loaded(source_chunk_coord) {
                return Err(format!(
                    "behavior write source chunk {source_chunk_coord:?} is not loaded"
                ));
            }

            let current_state = next
                .region
                .get_block_state(write.position)
                .map_err(|error| {
                    format!(
                        "could not read behavior write at {:?}: {error}",
                        write.position
                    )
                })?
                .unwrap_or_else(BlockStateKey::air);
            let current_state = next
                .registry
                .canonicalize(&current_state)
                .map_err(|error| format!("current behavior state is invalid: {error}"))?;
            let expected_state = next
                .registry
                .canonicalize(&write.expected_state)
                .map_err(|error| format!("behavior expected state is invalid: {error}"))?;
            if current_state != expected_state {
                return Err(format!(
                    "stale behavior write at {:?}: expected {:?}, found {:?}",
                    write.position, expected_state, current_state
                ));
            }

            let state = next
                .registry
                .canonicalize(&write.next_state)
                .map_err(|error| format!("behavior replacement state is invalid: {error}"))?;
            if current_state == state {
                continue;
            }

            let chunk = staged_chunks.entry(source_chunk_coord).or_insert_with(|| {
                next.region
                    .source_chunk(source_chunk_coord)
                    .expect("owned source chunk was validated above")
                    .clone()
            });
            chunk
                .set_block_state_registered(write.position, state.clone(), &next.registry)
                .map_err(|error| {
                    format!(
                        "could not stage behavior write at {:?}: {error}",
                        write.position
                    )
                })?;
            proposals.push((
                write.position,
                write.trigger,
                current_state,
                state,
                source_chunk_coord,
            ));
        }

        if proposals.is_empty() {
            return Err("behavior commit produced no state changes".to_owned());
        }

        let changed_chunk_revisions = staged_chunks
            .iter()
            .map(|(coord, chunk)| (*coord, chunk.chunk_revision()))
            .collect::<BTreeMap<_, _>>();
        let changed_chunk_count = changed_chunk_revisions.len();
        let owner_event_sequence = next
            .owner_epoch_sequence
            .checked_add(1)
            .ok_or_else(|| "voxel owner epoch sequence overflowed".to_owned())?;
        next.region = Arc::new(
            next.region
                .with_replaced_chunks(staged_chunks.into_values(), std::iter::empty())?,
        );
        next.owner_epoch_sequence = owner_event_sequence;
        Self::validate_epoch(&next)?;

        if ledger.revision_for_world(expected_world_id) != next.edit_ledger_revision {
            return Err(format!(
                "voxel owner and session overlay revisions diverged for world '{expected_world_id}': owner {}, ledger {}",
                next.edit_ledger_revision,
                ledger.revision_for_world(expected_world_id)
            ));
        }
        let mut staged_ledger = ledger.clone();
        let mut committed_writes = Vec::with_capacity(proposals.len());
        for (position, trigger, previous_state, state, source_chunk_coord) in proposals {
            let edit_ledger_revision =
                staged_ledger.record(expected_world_id, position, state.clone())?;
            committed_writes.push(VoxelBehaviorWriteCommitResult {
                position,
                trigger,
                previous_state,
                state,
                source_chunk_coord,
                chunk_revision: *changed_chunk_revisions
                    .get(&source_chunk_coord)
                    .expect("every committed write has one staged source chunk"),
                edit_ledger_revision,
            });
        }
        let first_edit_ledger_revision = committed_writes
            .first()
            .expect("a non-empty behavior proposal has a committed write")
            .edit_ledger_revision;
        let edit_ledger_revision = staged_ledger.revision_for_world(expected_world_id);
        let mut lifecycle_feed = (*next.event_feed).clone();
        lifecycle_feed.ensure_additional_sequences_available(changed_chunk_count)?;

        let mut chunk_event_sequences = Vec::with_capacity(changed_chunk_count);
        for (source_chunk_coord, chunk_revision) in &changed_chunk_revisions {
            let chunk = next
                .region
                .source_chunk(*source_chunk_coord)
                .expect("every staged behavior chunk remains in the owner region");
            lifecycle_feed.publish_owner_revised(
                expected_world_id,
                expected_world_revision,
                owner_event_sequence,
                edit_ledger_revision,
                chunk,
            );
            chunk_event_sequences.push((*source_chunk_coord, lifecycle_feed.latest_sequence()));
            debug_assert_eq!(chunk.chunk_revision(), *chunk_revision);
        }
        next.event_feed_sequence = lifecycle_feed.latest_sequence();
        next.event_feed = Arc::new(lifecycle_feed);
        next.edit_ledger_revision = edit_ledger_revision;

        let edited_cells = committed_writes
            .iter()
            .map(|write| VoxelOwnerEpochEditedCell {
                position: write.position,
                previous_state: write.previous_state.clone(),
                state: write.state.clone(),
                source_chunk_coord: write.source_chunk_coord,
                chunk_revision: write.chunk_revision,
                edit_ledger_revision: write.edit_ledger_revision,
                trigger: Some(write.trigger),
            })
            .collect::<Vec<_>>();
        let single_write = (committed_writes.len() == 1).then(|| &committed_writes[0]);
        let single_chunk = (changed_chunk_revisions.len() == 1)
            .then(|| changed_chunk_revisions.keys().next().copied())
            .flatten();
        let event = VoxelOwnerEpochEvent {
            sequence: owner_event_sequence,
            owner_epoch_sequence: owner_event_sequence,
            kind: VoxelOwnerEpochChangeKind::ChunkPublished,
            world_id: expected_world_id.to_owned(),
            world_revision: expected_world_revision,
            shape_table_revision: next.shape_table.revision(),
            absolute_rebase_origin: next.absolute_rebase_origin,
            source_chunk_coord: single_chunk,
            chunk_revision: single_chunk
                .and_then(|coord| changed_chunk_revisions.get(&coord).copied()),
            event_feed_sequence: next.event_feed_sequence,
            edit_ledger_revision: Some(edit_ledger_revision),
            fluid_ledger_revision: Some(fluid_ledger_revision),
            edited_position: single_write.map(|write| write.position),
            previous_state: single_write.map(|write| write.previous_state.clone()),
            edited_state: single_write.map(|write| write.state.clone()),
            edited_cells,
        };
        let mut events = (*next.events).clone();
        events.push_back(event);
        while events.len() > VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT {
            events.pop_front();
        }
        next.events = Arc::new(events);

        let epoch = Arc::new(next);
        *ledger = staged_ledger;
        *guard = Arc::clone(&epoch);
        Ok(VoxelBehaviorCommitResult {
            epoch,
            world_id: expected_world_id.to_owned(),
            world_revision: expected_world_revision,
            owner_epoch_sequence: owner_event_sequence,
            owner_event_sequence,
            chunk_event_sequences,
            first_edit_ledger_revision,
            edit_ledger_revision,
            writes: committed_writes,
        })
    }


    /// Commits one complete, ordered settled-fluid batch to this owner only.
    ///
    /// The owner write lock covers token validation, canonical block-state writes, the edit
    /// overlay, the world fluid sidecar, lifecycle notices and immutable epoch publication.
    /// Cross-owner positions are rejected; no donor debit can publish without an included,
    /// loaded same-owner credit because the entire batch must conserve volume per fluid kind.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_fluid_step_with_ledgers(
        &self,
        expected_world_id: &str,
        expected_world_revision: u64,
        expected_owner_epoch_sequence: u64,
        expected_shape_table_revision: u64,
        expected_event_feed_sequence: u64,
        expected_edit_ledger_revision: u64,
        expected_fluid_ledger_revision: u64,
        writes: &[VoxelFluidCellWrite],
        edit_ledger: &mut VoxelEditLedger,
        fluid_ledger: &mut VoxelFluidLedger,
    ) -> Result<VoxelFluidCommitReceipt, String> {
        if expected_world_id.trim().is_empty() || expected_world_id.trim() != expected_world_id {
            return Err("fluid commits require a canonical non-empty world identity".to_owned());
        }
        if writes.is_empty() {
            return Err("fluid commit contains no proposed cell writes".to_owned());
        }

        let mut guard = self
            .current
            .write()
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?;
        if guard.world_id != expected_world_id
            || guard.world_revision != expected_world_revision
            || guard.owner_epoch_sequence != expected_owner_epoch_sequence
            || guard.shape_table.revision() != expected_shape_table_revision
            || guard.event_feed_sequence != expected_event_feed_sequence
            || guard.edit_ledger_revision != expected_edit_ledger_revision
            || guard.fluid_ledger_revision != expected_fluid_ledger_revision
        {
            return Err(format!(
                "stale fluid intent: expected world '{expected_world_id}' revision {expected_world_revision} owner epoch {expected_owner_epoch_sequence} shape {} event {expected_event_feed_sequence} edit {expected_edit_ledger_revision} fluid {expected_fluid_ledger_revision}; current world '{}' revision {} owner epoch {} shape {} event {} edit {} fluid {}",
                expected_shape_table_revision,
                guard.world_id,
                guard.world_revision,
                guard.owner_epoch_sequence,
                guard.shape_table.revision(),
                guard.event_feed_sequence,
                guard.edit_ledger_revision,
                guard.fluid_ledger_revision
            ));
        }
        if edit_ledger.revision_for_world(expected_world_id) != expected_edit_ledger_revision {
            return Err(format!(
                "voxel owner and edit ledger revisions diverged for world '{expected_world_id}': owner {}, ledger {}",
                expected_edit_ledger_revision,
                edit_ledger.revision_for_world(expected_world_id)
            ));
        }
        if fluid_ledger.revision_for_world(expected_world_id) != expected_fluid_ledger_revision {
            return Err(format!(
                "voxel owner and fluid ledger revisions diverged for world '{expected_world_id}': owner {}, ledger {}",
                expected_fluid_ledger_revision,
                fluid_ledger.revision_for_world(expected_world_id)
            ));
        }

        let mut next = (**guard).clone();
        validate_fluid_ledger_for_epoch(&next, fluid_ledger)?;

        let mut seen_positions = BTreeSet::new();
        let mut previous_position = None;
        let mut staged_chunks = BTreeMap::<[i64; 2], VoxelChunk>::new();
        let mut changed_state_chunks = BTreeSet::<[i64; 2]>::new();
        let mut proposals = Vec::with_capacity(writes.len());
        let mut initial_volume = [0_u64; 3];
        let mut final_volume = [0_u64; 3];
        let mut sidecar_changed = false;

        for write in writes {
            let position_key = [
                write.position.x,
                i64::from(write.position.y),
                write.position.z,
            ];
            if !seen_positions.insert(position_key) {
                return Err(format!(
                    "fluid intent contains duplicate writes for block {:?}",
                    write.position
                ));
            }
            if previous_position.is_some_and(|previous| previous >= position_key) {
                return Err(format!(
                    "fluid writes must be strictly ordered by absolute XYZ; {:?} is not after {:?}",
                    write.position,
                    previous_position.expect("checked above")
                ));
            }
            previous_position = Some(position_key);

            let address = block_chunk_address(write.position.x, write.position.z);
            let source_chunk_coord = [address.chunk_x, address.chunk_z];
            if !next.region.contains_source_chunk(source_chunk_coord) {
                return Err(format!(
                    "fluid write {:?} is outside this owner region; cross-owner transfer is disabled",
                    write.position
                ));
            }
            if !next.is_chunk_loaded(source_chunk_coord) {
                return Err(format!(
                    "fluid write source chunk {source_chunk_coord:?} is unavailable or unloaded"
                ));
            }

            let current_state = next
                .region
                .get_block_state(write.position)
                .map_err(|error| format!("could not read fluid write at {:?}: {error}", write.position))?
                .ok_or_else(|| format!("fluid write {:?} is outside the loaded dimension", write.position))?;
            let current_state = next
                .registry
                .canonicalize(&current_state)
                .map_err(|error| format!("current fluid block state is invalid: {error}"))?;
            let expected_state = next
                .registry
                .canonicalize(&write.expected_block_state)
                .map_err(|error| format!("fluid expected block state is invalid: {error}"))?;
            if current_state != expected_state {
                return Err(format!(
                    "stale fluid block write at {:?}: expected {:?}, found {:?}",
                    write.position, expected_state, current_state
                ));
            }

            let actual_fluid = fluid_ledger.get(expected_world_id, write.position).cloned();
            if actual_fluid != write.expected_fluid {
                return Err(format!(
                    "stale fluid sidecar write at {:?}: expected {:?}, found {:?}",
                    write.position, write.expected_fluid, actual_fluid
                ));
            }
            if let Some(record) = &write.expected_fluid {
                record.validate()?;
                if record.block_state != current_state {
                    return Err(format!(
                        "expected fluid sidecar at {:?} is pinned to a different canonical block state",
                        write.position
                    ));
                }
                let kind = fluid_volume_slot(record.value.kind);
                initial_volume[kind] = initial_volume[kind]
                    .checked_add(u64::from(record.value.level))
                    .ok_or_else(|| "initial fluid volume counter overflowed".to_owned())?;
            }

            let next_state = next
                .registry
                .canonicalize(&write.next_block_state)
                .map_err(|error| format!("fluid replacement block state is invalid: {error}"))?;
            if write.expected_fluid.as_ref().is_some_and(|expected| expected.value.source)
                && write.next_fluid.as_ref() != write.expected_fluid.as_ref()
            {
                return Err(format!(
                    "infinite source fluid cannot be removed, debited or reconfigured at {:?}",
                    write.position
                ));
            }
            if let Some(record) = &write.next_fluid {
                record.validate()?;
                let record_state = next
                    .registry
                    .canonicalize(&record.block_state)
                    .map_err(|error| format!("next fluid sidecar block state is invalid: {error}"))?;
                if record_state != next_state || record.block_state != next_state {
                    return Err(format!(
                        "next fluid sidecar at {:?} is not pinned to its exact canonical replacement state",
                        write.position
                    ));
                }
                if write.expected_fluid.as_ref().is_some_and(|expected| {
                    expected.value.kind != record.value.kind
                }) {
                    return Err(format!(
                        "fluid kind conversion is disabled at {:?}",
                        write.position
                    ));
                }
                if write.expected_fluid.as_ref().is_some_and(|expected| {
                    expected.value.source != record.value.source
                }) || (write.expected_fluid.is_none() && record.value.source) {
                    return Err(format!(
                        "source creation or source-flag mutation is disabled at {:?}",
                        write.position
                    ));
                }
                if write.expected_fluid.as_ref().is_some_and(|expected| {
                    expected.value.source && expected.value != record.value
                }) {
                    return Err(format!(
                        "infinite source fluid cannot be debited or reconfigured at {:?}",
                        write.position
                    ));
                }
                let kind = fluid_volume_slot(record.value.kind);
                final_volume[kind] = final_volume[kind]
                    .checked_add(u64::from(record.value.level))
                    .ok_or_else(|| "final fluid volume counter overflowed".to_owned())?;
            }

            if current_state == next_state && write.expected_fluid == write.next_fluid {
                continue;
            }
            sidecar_changed |= write.expected_fluid != write.next_fluid;

            if current_state != next_state {
                changed_state_chunks.insert(source_chunk_coord);
                let chunk = staged_chunks.entry(source_chunk_coord).or_insert_with(|| {
                    next.region
                        .source_chunk(source_chunk_coord)
                        .expect("owned source chunk was validated above")
                        .clone()
                });
                chunk
                    .set_block_state_registered(write.position, next_state.clone(), &next.registry)
                    .map_err(|error| {
                        format!("could not stage fluid block write at {:?}: {error}", write.position)
                    })?;
            }
            proposals.push((
                write.position,
                source_chunk_coord,
                current_state,
                next_state,
                write.expected_fluid.clone(),
                write.next_fluid.clone(),
            ));
        }

        if proposals.is_empty() {
            return Err("fluid commit produced no changed cells".to_owned());
        }
        if !sidecar_changed {
            return Err("fluid commit must change at least one settled-fluid sidecar record".to_owned());
        }
        if initial_volume != final_volume {
            return Err(format!(
                "same-owner fluid batch must conserve volume per kind (water/lava/custom): before {initial_volume:?}, after {final_volume:?}; source generation and sink consumption are disabled"
            ));
        }

        if !staged_chunks.is_empty() {
            next.region = Arc::new(
                next.region
                    .with_replaced_chunks(staged_chunks.into_values(), std::iter::empty())?,
            );
        }

        let mut staged_edit_ledger = edit_ledger.clone();
        let mut staged_fluid_ledger = fluid_ledger.clone();
        let mut staged_write_revisions = Vec::with_capacity(proposals.len());
        for (position, source_chunk_coord, previous_state, state, previous_fluid, fluid) in proposals {
            let write_edit_revision = if previous_state != state {
                staged_edit_ledger.record(expected_world_id, position, state.clone())?
            } else {
                staged_edit_ledger.revision_for_world(expected_world_id)
            };
            let write_fluid_revision = if previous_fluid != fluid {
                staged_fluid_ledger.set_record(expected_world_id, position, fluid.clone())?
            } else {
                staged_fluid_ledger.revision_for_world(expected_world_id)
            };
            staged_write_revisions.push((
                position,
                source_chunk_coord,
                previous_state,
                state,
                previous_fluid,
                fluid,
                write_edit_revision,
                write_fluid_revision,
            ));
        }

        let edit_ledger_revision = staged_edit_ledger.revision_for_world(expected_world_id);
        let fluid_ledger_revision = staged_fluid_ledger.revision_for_world(expected_world_id);
        let owner_event_sequence = next
            .owner_epoch_sequence
            .checked_add(1)
            .ok_or_else(|| "voxel owner epoch sequence overflowed".to_owned())?;
        next.owner_epoch_sequence = owner_event_sequence;
        next.edit_ledger_revision = edit_ledger_revision;
        next.fluid_ledger_revision = fluid_ledger_revision;
        Self::validate_epoch(&next)?;
        validate_fluid_ledger_for_epoch(&next, &staged_fluid_ledger)?;

        let changed_chunk_revisions = changed_state_chunks
            .iter()
            .map(|coord| {
                let chunk = next
                    .region
                    .source_chunk(*coord)
                    .ok_or_else(|| format!("fluid commit lost owned source chunk {coord:?}"))?;
                Ok((*coord, chunk.chunk_revision()))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        let mut lifecycle_feed = (*next.event_feed).clone();
        lifecycle_feed.ensure_additional_sequences_available(changed_chunk_revisions.len())?;
        let mut chunk_event_sequences = Vec::with_capacity(changed_chunk_revisions.len());
        for (source_chunk_coord, _) in &changed_chunk_revisions {
            let chunk = next
                .region
                .source_chunk(*source_chunk_coord)
                .expect("fluid commit chunk remains in the owner region");
            lifecycle_feed.publish_owner_revised(
                expected_world_id,
                expected_world_revision,
                owner_event_sequence,
                edit_ledger_revision,
                chunk,
            );
            chunk_event_sequences.push((*source_chunk_coord, lifecycle_feed.latest_sequence()));
        }
        next.event_feed_sequence = lifecycle_feed.latest_sequence();
        next.event_feed = Arc::new(lifecycle_feed);

        let mut committed_writes = Vec::with_capacity(staged_write_revisions.len());
        for (
            position,
            source_chunk_coord,
            previous_state,
            state,
            previous_fluid,
            fluid,
            write_edit_revision,
            write_fluid_revision,
        ) in staged_write_revisions
        {
            committed_writes.push(VoxelFluidCommittedCellWrite {
                position,
                previous_block_state: previous_state,
                block_state: state,
                previous_fluid,
                fluid,
                source_chunk_coord,
                chunk_revision: next
                    .region
                    .source_chunk(source_chunk_coord)
                    .expect("every fluid write remains in an owned source chunk")
                    .chunk_revision(),
                edit_ledger_revision: write_edit_revision,
                fluid_ledger_revision: write_fluid_revision,
            });
        }

        let edited_cells = committed_writes
            .iter()
            .map(|write| VoxelOwnerEpochEditedCell {
                position: write.position,
                previous_state: write.previous_block_state.clone(),
                state: write.block_state.clone(),
                source_chunk_coord: write.source_chunk_coord,
                chunk_revision: write.chunk_revision,
                edit_ledger_revision: write.edit_ledger_revision,
                trigger: Some(BlockBehaviorTrigger::FluidUpdate),
            })
            .collect::<Vec<_>>();
        let single_write = (committed_writes.len() == 1).then(|| &committed_writes[0]);
        let single_chunk = (changed_chunk_revisions.len() == 1)
            .then(|| changed_chunk_revisions.keys().next().copied())
            .flatten();
        let event = VoxelOwnerEpochEvent {
            sequence: owner_event_sequence,
            owner_epoch_sequence: owner_event_sequence,
            kind: VoxelOwnerEpochChangeKind::ChunkPublished,
            world_id: expected_world_id.to_owned(),
            world_revision: expected_world_revision,
            shape_table_revision: next.shape_table.revision(),
            absolute_rebase_origin: next.absolute_rebase_origin,
            source_chunk_coord: single_chunk,
            chunk_revision: single_chunk
                .and_then(|coord| changed_chunk_revisions.get(&coord).copied()),
            event_feed_sequence: next.event_feed_sequence,
            edit_ledger_revision: Some(edit_ledger_revision),
            fluid_ledger_revision: None,
            edited_position: single_write.map(|write| write.position),
            previous_state: single_write.map(|write| write.previous_block_state.clone()),
            edited_state: single_write.map(|write| write.block_state.clone()),
            edited_cells,
        };
        let mut events = (*next.events).clone();
        events.push_back(event);
        while events.len() > VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT {
            events.pop_front();
        }
        next.events = Arc::new(events);

        let epoch = Arc::new(next);
        *edit_ledger = staged_edit_ledger;
        *fluid_ledger = staged_fluid_ledger;
        *guard = Arc::clone(&epoch);
        let event_feed_sequence = epoch.event_feed_sequence();
        Ok(VoxelFluidCommitReceipt {
            epoch,
            world_id: expected_world_id.to_owned(),
            world_revision: expected_world_revision,
            owner_epoch_sequence: owner_event_sequence,
            edit_ledger_revision,
            fluid_ledger_revision,
            event_feed_sequence,
            chunk_event_sequences,
            writes: committed_writes,
        })
    }

    /// Checks that every sidecar record whose absolute position belongs to this owner region
    /// pins the exact registered canonical block state in the immutable owner epoch.
    pub fn validate_fluid_ledger(&self, ledger: &VoxelFluidLedger) -> Result<(), String> {
        let guard = self
            .current
            .read()
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?;
        if ledger.revision_for_world(&guard.world_id) != guard.fluid_ledger_revision {
            return Err(format!(
                "voxel owner and fluid ledger revisions diverged for world '{}': owner {}, ledger {}",
                guard.world_id,
                guard.fluid_ledger_revision,
                ledger.revision_for_world(&guard.world_id)
            ));
        }
        validate_fluid_ledger_for_epoch(&guard, ledger)
    }

    /// Serializes the canonical owner mutation and its session-overlay delta as one public
    /// commit. The ledger write runs while the owner write lock is held, before the replacement
    /// epoch is made visible; a rejected ledger write cannot leave an owner-only edit.
    fn commit_edit(
        &self,
        ledger: &mut VoxelEditLedger,
        mutate: impl FnOnce(
            &mut VoxelWorldEpoch,
        ) -> Result<
            (BlockPosition, BlockStateKey, BlockStateKey, [i64; 2], u64),
            String,
        >,
    ) -> Result<VoxelEditCommitResult, String> {
        let mut guard = self
            .current
            .write()
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?;
        let mut next = (**guard).clone();
        let (position, previous_state, state, source_chunk_coord, chunk_revision) =
            mutate(&mut next)?;

        next.owner_epoch_sequence = next
            .owner_epoch_sequence
            .checked_add(1)
            .ok_or_else(|| "voxel owner epoch sequence overflowed".to_owned())?;
        next.event_feed_sequence = next.event_feed.latest_sequence();
        Self::validate_epoch(&next)?;

        let owner_event_sequence = next.owner_epoch_sequence;
        let world_id = next.world_id.clone();
        let world_revision = next.world_revision;
        let changed_chunk = next
            .region
            .source_chunk(source_chunk_coord)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "voxel edit commit lost source chunk {source_chunk_coord:?} before publication"
                )
            })?;
        next.event_feed.ensure_next_sequence_available()?;

        // The ledger validates/canonicalizes and advances its cursor before the immutable
        // owner epoch is published. Every remaining operation below is infallible under the
        // standard library's non-exhausted allocation assumptions.
        if ledger.revision_for_world(&world_id) != next.edit_ledger_revision {
            return Err(format!(
                "voxel owner and session overlay revisions diverged for world '{world_id}': owner {}, ledger {}",
                next.edit_ledger_revision,
                ledger.revision_for_world(&world_id)
            ));
        }
        let ledger_revision = ledger.record(&world_id, position, state.clone())?;
        next.edit_ledger_revision = ledger_revision;

        let mut lifecycle_feed = (*next.event_feed).clone();
        lifecycle_feed.publish_owner_revised(
            &world_id,
            world_revision,
            owner_event_sequence,
            ledger_revision,
            &changed_chunk,
        );
        next.event_feed_sequence = lifecycle_feed.latest_sequence();
        next.event_feed = Arc::new(lifecycle_feed);
        let chunk_event_sequence = next.event_feed_sequence;

        let event = VoxelOwnerEpochEvent {
            sequence: owner_event_sequence,
            owner_epoch_sequence: owner_event_sequence,
            kind: VoxelOwnerEpochChangeKind::ChunkPublished,
            world_id: world_id.clone(),
            world_revision,
            shape_table_revision: next.shape_table.revision(),
            absolute_rebase_origin: next.absolute_rebase_origin,
            source_chunk_coord: Some(source_chunk_coord),
            chunk_revision: Some(chunk_revision),
            event_feed_sequence: chunk_event_sequence,
            edit_ledger_revision: Some(ledger_revision),
            fluid_ledger_revision: None,
            edited_position: Some(position),
            previous_state: Some(previous_state.clone()),
            edited_state: Some(state.clone()),
            edited_cells: vec![VoxelOwnerEpochEditedCell {
                position,
                previous_state: previous_state.clone(),
                state: state.clone(),
                source_chunk_coord,
                chunk_revision,
                edit_ledger_revision: ledger_revision,
                trigger: None,
            }],
        };
        let mut events = (*next.events).clone();
        events.push_back(event);
        while events.len() > VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT {
            events.pop_front();
        }
        next.events = Arc::new(events);

        let epoch = Arc::new(next);
        *guard = Arc::clone(&epoch);
        Ok(VoxelEditCommitResult {
            epoch,
            world_id,
            world_revision,
            position,
            previous_state,
            state,
            source_chunk_coord,
            chunk_revision,
            owner_epoch_sequence: owner_event_sequence,
            owner_event_sequence,
            chunk_event_sequence,
            edit_ledger_revision: ledger_revision,
        })
    }

    fn commit(
        &self,
        mutate: impl FnOnce(
            &mut VoxelWorldEpoch,
        ) -> Result<
            (VoxelOwnerEpochChangeKind, Option<[i64; 2]>, Option<u64>),
            String,
        >,
    ) -> Result<Arc<VoxelWorldEpoch>, String> {
        let mut guard = self
            .current
            .write()
            .map_err(|_| "voxel owner publication lock is poisoned".to_owned())?;
        let mut next = (**guard).clone();
        let (kind, source_chunk_coord, chunk_revision) = mutate(&mut next)?;
        next.owner_epoch_sequence = next
            .owner_epoch_sequence
            .checked_add(1)
            .ok_or_else(|| "voxel owner epoch sequence overflowed".to_owned())?;
        next.event_feed_sequence = next.event_feed.latest_sequence();
        Self::validate_epoch(&next)?;

        let event = VoxelOwnerEpochEvent {
            sequence: next.owner_epoch_sequence,
            owner_epoch_sequence: next.owner_epoch_sequence,
            kind,
            world_id: next.world_id.clone(),
            world_revision: next.world_revision,
            shape_table_revision: next.shape_table.revision(),
            absolute_rebase_origin: next.absolute_rebase_origin,
            source_chunk_coord,
            chunk_revision,
            event_feed_sequence: next.event_feed_sequence,
            edit_ledger_revision: matches!(kind, VoxelOwnerEpochChangeKind::EditLedgerSynchronized)
                .then_some(next.edit_ledger_revision),
            fluid_ledger_revision: matches!(kind, VoxelOwnerEpochChangeKind::FluidLedgerSynchronized)
                .then_some(next.fluid_ledger_revision),
            edited_position: None,
            previous_state: None,
            edited_state: None,
            edited_cells: Vec::new(),
        };
        let mut events = (*next.events).clone();
        events.push_back(event);
        while events.len() > VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT {
            events.pop_front();
        }
        next.events = Arc::new(events);

        let next = Arc::new(next);
        *guard = Arc::clone(&next);
        Ok(next)
    }

    fn validate_epoch(epoch: &VoxelWorldEpoch) -> Result<(), String> {
        if epoch.world_id.trim().is_empty() {
            return Err("voxel owner epochs require a non-empty world identity".to_owned());
        }
        if epoch.shape_table.registry_fingerprint() != fingerprint_registry(&epoch.registry)? {
            return Err("voxel owner shape table does not match its block registry".to_owned());
        }
        if epoch.event_feed_sequence != epoch.event_feed.latest_sequence() {
            return Err(
                "voxel owner event-feed sequence does not match its immutable lifecycle feed"
                    .to_owned(),
            );
        }
        validate_region(&epoch.region, &epoch.registry, &epoch.unloaded_chunks)
    }
}

fn fluid_volume_slot(kind: FluidKind) -> usize {
    match kind {
        FluidKind::Water => 0,
        FluidKind::Lava => 1,
        FluidKind::Custom => 2,
    }
}

fn validate_fluid_ledger_for_epoch(
    epoch: &VoxelWorldEpoch,
    ledger: &VoxelFluidLedger,
) -> Result<(), String> {
    for (position, record) in ledger.entries_for_world(&epoch.world_id) {
        let address = block_chunk_address(position.x, position.z);
        let coord = [address.chunk_x, address.chunk_z];
        if !epoch.region.contains_source_chunk(coord) || !epoch.is_chunk_loaded(coord) {
            // A sidecar record survives streaming unload. Its canonical block-state pin is
            // revalidated after that source chunk becomes available again.
            continue;
        }
        record.validate()?;
        let state = epoch
            .region
            .get_block_state(position)
            .map_err(|error| format!("could not validate fluid record at {position:?}: {error}"))?
            .ok_or_else(|| format!("fluid record at {position:?} has no in-dimension canonical owner block"))?;
        let state = epoch
            .registry
            .canonicalize(&state)
            .map_err(|error| format!("canonical owner state at {position:?} is invalid: {error}"))?;
        let record_state = epoch
            .registry
            .canonicalize(&record.block_state)
            .map_err(|error| format!("fluid record state at {position:?} is not registered: {error}"))?;
        if record_state != state || record.block_state != state {
            return Err(format!(
                "fluid sidecar record at {position:?} is pinned to {:?}, but its canonical owner block is {:?}",
                record.block_state, state
            ));
        }
    }
    Ok(())
}

fn publish_changed_source_chunk_notices(
    epoch: &mut VoxelWorldEpoch,
    previous_region: &VoxelChunkRegion,
    owner_epoch_sequence: u64,
) -> Result<(), String> {
    let world_id = epoch.world_id.clone();
    let world_revision = epoch.world_revision;
    let edit_ledger_revision = epoch.edit_ledger_revision;
    let unloaded = Arc::clone(&epoch.unloaded_chunks);
    let changed_chunks = epoch
        .region
        .source_chunks()
        .filter(|chunk| {
            !unloaded.contains(&chunk.chunk_coord)
                && !previous_region
                    .source_chunk(chunk.chunk_coord)
                    .is_some_and(|previous| previous == *chunk)
        })
        .collect::<Vec<_>>();
    let mut feed = (*epoch.event_feed).clone();
    feed.ensure_additional_sequences_available(changed_chunks.len())?;
    for chunk in changed_chunks {
        feed.publish_owner_revised(
            &world_id,
            world_revision,
            owner_epoch_sequence,
            edit_ledger_revision,
            chunk,
        );
    }
    epoch.event_feed = Arc::new(feed);
    Ok(())
}

fn publish_chunk_notice(
    epoch: &mut VoxelWorldEpoch,
    kind: VoxelChunkLifecycleKind,
    chunk: &VoxelChunk,
    world_revision: u64,
) {
    let mut feed = (*epoch.event_feed).clone();
    match kind {
        VoxelChunkLifecycleKind::Loaded => {
            feed.publish_loaded(&epoch.world_id, world_revision, chunk)
        }
        VoxelChunkLifecycleKind::Revised => {
            feed.publish_revised(&epoch.world_id, world_revision, chunk)
        }
        VoxelChunkLifecycleKind::Unloaded => {
            feed.publish_unloaded(&epoch.world_id, world_revision, chunk)
        }
    }
    epoch.event_feed = Arc::new(feed);
}

/// Whole-region and shape-table changes invalidate every source chunk from the
/// consumer's perspective. Keep availability distinctions in the canonical feed.
fn publish_all_region_notices(epoch: &mut VoxelWorldEpoch) {
    let world_id = epoch.world_id.clone();
    let world_revision = epoch.world_revision;
    let unloaded = Arc::clone(&epoch.unloaded_chunks);
    let mut feed = (*epoch.event_feed).clone();
    for chunk in epoch.region.source_chunks() {
        if unloaded.contains(&chunk.chunk_coord) {
            feed.publish_unloaded(&world_id, world_revision, chunk);
        } else {
            feed.publish_revised(&world_id, world_revision, chunk);
        }
    }
    epoch.event_feed = Arc::new(feed);
}

fn validate_interaction_target(
    epoch: &VoxelWorldEpoch,
    target: &BlockRayHit,
) -> Result<(), String> {
    if epoch.world_id != target.world_id {
        return Err("voxel interaction target belongs to a different world".to_owned());
    }
    if epoch.world_revision != target.world_revision {
        return Err(format!(
            "voxel interaction target world revision is stale (expected {}, current {})",
            target.world_revision, epoch.world_revision
        ));
    }
    if epoch.owner_epoch_sequence != target.owner_epoch_sequence {
        return Err(format!(
            "voxel interaction target owner epoch is stale (expected {}, current {})",
            target.owner_epoch_sequence, epoch.owner_epoch_sequence
        ));
    }

    let address = super::block_chunk_address(target.position.x, target.position.z);
    let actual_coord = [address.chunk_x, address.chunk_z];
    if actual_coord != target.source_chunk_coord {
        return Err(format!(
            "voxel interaction target chunk {:?} does not own position {:?}",
            target.source_chunk_coord, target.position
        ));
    }
    if !epoch.is_chunk_loaded(actual_coord) {
        return Err(format!(
            "voxel interaction target chunk {actual_coord:?} is unloaded"
        ));
    }
    let chunk = epoch.region.source_chunk(actual_coord).ok_or_else(|| {
        format!("voxel interaction target chunk {actual_coord:?} is outside the owner region")
    })?;
    if chunk.chunk_revision() != target.chunk_revision {
        return Err(format!(
            "voxel interaction target chunk revision is stale (expected {}, current {})",
            target.chunk_revision,
            chunk.chunk_revision()
        ));
    }
    let current = chunk
        .get_block_state(target.position)
        .map_err(|error| format!("could not validate voxel interaction target: {error}"))?;
    let current = epoch
        .registry
        .canonicalize(&current)
        .map_err(|error| format!("current voxel interaction target is invalid: {error}"))?;
    if current != target.state {
        return Err(format!(
            "voxel interaction target state changed from {:?} to {:?}",
            target.state, current
        ));
    }
    Ok(())
}

fn ensure_world_revision_not_older(candidate: u64, current: u64) -> Result<(), String> {
    if candidate < current {
        return Err(format!(
            "voxel world revision cannot regress from {current} to {candidate}"
        ));
    }
    Ok(())
}

fn validate_region(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    unloaded_chunks: &BTreeSet<[i64; 2]>,
) -> Result<(), String> {
    region.validate()?;
    for chunk in region.source_chunks() {
        chunk.validate_with_registry(registry)?;
    }
    for coord in unloaded_chunks {
        if !region.contains_source_chunk(*coord) {
            return Err(format!(
                "unloaded source chunk {coord:?} is outside the published 64-chunk region"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::{
        BlockStateDefinition, BlockStateKey, DimensionBounds, FluidKind, NamespacedId,
        VoxelFluidRecord, VoxelFluidValue,
    };
    #[test]
    fn owner_fluid_ledger_revision_sync_publishes_a_causal_epoch_event() {
        let owner = owner_at([0, 0]);
        let mut fluid_ledger = VoxelFluidLedger::default();
        fluid_ledger
            .restore_world_if_absent(
                "world-owner-test",
                4,
                std::iter::empty::<(BlockPosition, VoxelFluidRecord)>(),
            )
            .unwrap();

        let before = owner.read_epoch().unwrap();
        let after = owner.publish_fluid_ledger_revision(&fluid_ledger).unwrap();
        assert_eq!(after.fluid_ledger_revision(), 4);
        assert_eq!(after.owner_epoch_sequence(), before.owner_epoch_sequence() + 1);
        let events = after.events_after(before.owner_epoch_sequence()).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, VoxelOwnerEpochChangeKind::FluidLedgerSynchronized);
        assert_eq!(events[0].fluid_ledger_revision, Some(4));
        assert_eq!(events[0].edit_ledger_revision, None);
    }

    #[test]
    fn owner_fluid_ledger_revision_sync_rejects_loaded_state_pin_mismatch_without_publish() {
        let owner = owner_at([0, 0]);
        let mut fluid_ledger = VoxelFluidLedger::default();
        fluid_ledger
            .restore_world_if_absent(
                "world-owner-test",
                1,
                [(
                    BlockPosition { x: 0, y: 0, z: 0 },
                    VoxelFluidRecord {
                        block_state: BlockStateKey::simple("minecraft:stone").unwrap(),
                        value: VoxelFluidValue {
                            kind: FluidKind::Water,
                            level: 3,
                            source: false,
                        },
                    },
                )],
            )
            .unwrap();

        let before = owner.read_epoch().unwrap();
        let error = owner
            .publish_fluid_ledger_revision(&fluid_ledger)
            .expect_err("a fluid sidecar pinned to stone must not attach to the owner's air cell");
        assert!(error.contains("pinned to"));
        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), before.owner_epoch_sequence());
        assert_eq!(after.fluid_ledger_revision(), before.fluid_ledger_revision());
        assert_eq!(after.events_after(before.owner_epoch_sequence()).unwrap().len(), 0);
    }

    #[test]
    fn multi_target_interaction_state_changes_publish_in_one_epoch() {
        let mut registry = BlockStateRegistry::new();
        let mut panel = BlockStateDefinition::full_cube("test:panel").unwrap();
        panel.properties = BTreeMap::from([(
            "open".to_owned(),
            crate::voxel::StatePropertyDefinition::enumeration(
                vec!["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            ).unwrap(),
        )]);
        registry.register(panel).unwrap();
        let owner = owner_at_with_registry([0, 0], registry);
        let positions = [
            BlockPosition { x: 1, y: 4, z: 1 },
            BlockPosition { x: 2, y: 4, z: 1 },
        ];
        let initial_state = BlockStateKey::new(
            NamespacedId::parse("test:panel").unwrap(),
            BTreeMap::from([("open".to_owned(), "false".to_owned())]),
        ).unwrap();
        let mut chunk = owner.read_epoch().unwrap().region().source_chunk([0, 0]).unwrap().clone();
        for position in positions {
            chunk.set_block_state_registered(position, initial_state.clone(), owner.read_epoch().unwrap().registry()).unwrap();
        }
        let seeded = owner.publish_chunk(chunk, owner.read_epoch().unwrap().world_revision()).unwrap();
        let make_hit = |position: BlockPosition| {
            let source = seeded.region().source_chunk([0, 0]).unwrap();
            BlockRayHit {
                world_id: seeded.world_id().to_owned(),
                world_revision: seeded.world_revision(),
                owner_epoch_sequence: seeded.owner_epoch_sequence(),
                source_chunk_coord: [0, 0],
                chunk_revision: source.chunk_revision(),
                position,
                state: initial_state.clone(),
                face: Some(crate::voxel::BlockFace::Up),
                distance: 1.0,
                point: [position.x as f64 + 0.5, f64::from(position.y) + 1.0, position.z as f64 + 0.5],
                breakable: true,
                placeable: true,
            }
        };
        let open_state = BlockStateKey::new(
            NamespacedId::parse("test:panel").unwrap(),
            BTreeMap::from([("open".to_owned(), "true".to_owned())]),
        ).unwrap();
        let changes = positions.map(|position| VoxelTargetStateChange {
            target: make_hit(position),
            next_state: open_state.clone(),
        });
        let mut ledger = VoxelEditLedger::default();
        let before = owner.read_epoch().unwrap();
        let result = owner.update_target_state_batch_with_ledger(&changes, &mut ledger).unwrap();

        assert_eq!(result.writes.len(), 2);
        assert_eq!(result.owner_epoch_sequence, before.owner_epoch_sequence() + 1);
        assert_eq!(result.edit_ledger_revision, 2);
        assert_eq!(result.first_edit_ledger_revision, 1);
        assert!(result.writes.iter().all(|write| write.trigger == BlockBehaviorTrigger::Interaction));
        assert_eq!(result.epoch.region().get_block_state(positions[0]).unwrap(), Some(open_state.clone()));
        assert_eq!(result.epoch.region().get_block_state(positions[1]).unwrap(), Some(open_state));
        let event = result.epoch.events_after(before.owner_epoch_sequence()).unwrap();
        assert_eq!(event.len(), 1);
        assert_eq!(event[0].edited_cells.len(), 2);
        assert!(event[0].edited_cells.iter().all(|cell| cell.trigger == Some(BlockBehaviorTrigger::Interaction)));
        assert_eq!(ledger.edited_block_count(result.world_id.as_str()), 2);
    }

    #[test]
    fn target_property_batch_boolean_toggle_and_waterlogged_state_commit_atomically() {
        let mut registry = BlockStateRegistry::new();
        let mut panel = BlockStateDefinition::full_cube("test:panel").unwrap();
        panel.properties = BTreeMap::from([
            (
                "open".to_owned(),
                crate::voxel::StatePropertyDefinition::enumeration(
                    vec!["false".to_owned(), "true".to_owned()],
                    Some("false".to_owned()),
                )
                .unwrap(),
            ),
            (
                "facing".to_owned(),
                crate::voxel::StatePropertyDefinition::enumeration(
                    vec![
                        "north".to_owned(),
                        "south".to_owned(),
                        "east".to_owned(),
                        "west".to_owned(),
                    ],
                    Some("north".to_owned()),
                )
                .unwrap(),
            ),
            (
                "waterlogged".to_owned(),
                crate::voxel::StatePropertyDefinition::enumeration(
                    vec!["false".to_owned(), "true".to_owned()],
                    Some("false".to_owned()),
                )
                .unwrap(),
            ),
        ]);
        panel.capabilities.waterloggable = true;
        registry.register(panel).unwrap();

        let owner = owner_at_with_registry([0, 0], registry);
        let position = BlockPosition { x: 1, y: 4, z: 1 };
        let initial = owner.read_epoch().unwrap();
        let state = BlockStateKey::new(
            NamespacedId::parse("test:panel").unwrap(),
            BTreeMap::from([
                ("open".to_owned(), "false".to_owned()),
                ("facing".to_owned(), "north".to_owned()),
                ("waterlogged".to_owned(), "false".to_owned()),
            ]),
        )
        .unwrap();
        let mut chunk = initial.region().source_chunk([0, 0]).unwrap().clone();
        chunk
            .set_block_state_registered(position, state.clone(), initial.registry())
            .unwrap();
        let seeded = owner
            .publish_chunk(chunk, initial.world_revision())
            .unwrap();

        let make_hit = |epoch: &VoxelWorldEpoch, state: BlockStateKey| {
            let source = epoch.region().source_chunk([0, 0]).unwrap();
            BlockRayHit {
                world_id: epoch.world_id().to_owned(),
                world_revision: epoch.world_revision(),
                owner_epoch_sequence: epoch.owner_epoch_sequence(),
                source_chunk_coord: [0, 0],
                chunk_revision: source.chunk_revision(),
                position,
                state,
                face: Some(crate::voxel::BlockFace::Up),
                distance: 1.0,
                point: [1.5, 5.0, 1.5],
                breakable: true,
                placeable: true,
            }
        };

        let mut ledger = VoxelEditLedger::default();
        let hit = make_hit(&seeded, state);
        let changed = owner
            .set_target_properties_with_ledger(
                &hit,
                &BTreeMap::from([
                    ("open".to_owned(), "true".to_owned()),
                    ("facing".to_owned(), "east".to_owned()),
                ]),
                &mut ledger,
            )
            .unwrap();
        assert_eq!(changed.writes[0].state.property("open"), Some("true"));
        assert_eq!(changed.writes[0].state.property("facing"), Some("east"));
        assert_eq!(changed.writes[0].state.property("waterlogged"), Some("false"));
        assert_eq!(changed.edit_ledger_revision, 1);

        let after_batch = owner.read_epoch().unwrap();
        let hit = make_hit(&after_batch, changed.writes[0].state.clone());
        let toggled = owner
            .toggle_target_boolean_property_with_ledger(&hit, "open", &mut ledger)
            .unwrap();
        assert_eq!(toggled.writes[0].state.property("open"), Some("false"));
        assert_eq!(toggled.edit_ledger_revision, 2);

        let after_toggle = owner.read_epoch().unwrap();
        let hit = make_hit(&after_toggle, toggled.writes[0].state.clone());
        let waterlogged = owner
            .set_waterlogged_target_with_ledger(&hit, true, &mut ledger)
            .unwrap();
        assert_eq!(waterlogged.writes[0].state.property("waterlogged"), Some("true"));
        assert_eq!(waterlogged.edit_ledger_revision, 3);
        assert_eq!(ledger.revision_for_world(after_toggle.world_id()), 3);
        assert_eq!(waterlogged.epoch.owner_epoch_sequence(), waterlogged.owner_epoch_sequence);
    }


    fn registry() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        registry
    }

    fn region() -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap()
    }

    fn owner() -> VoxelWorldOwner {
        owner_at([0, 0])
    }

    fn owner_at(terrain_coord: [i64; 2]) -> VoxelWorldOwner {
        owner_at_with_ledger_revision(terrain_coord, 0)
    }

    fn owner_at_with_registry(
        terrain_coord: [i64; 2],
        registry: BlockStateRegistry,
    ) -> VoxelWorldOwner {
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let source_chunk_origin = [
            terrain_coord[0] * super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION,
            terrain_coord[1] * super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION,
        ];
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .flat_map(|z| {
                (0..super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION).map(move |x| {
                    VoxelChunk::new(
                        [source_chunk_origin[0] + x, source_chunk_origin[1] + z],
                        bounds,
                    )
                    .unwrap()
                })
            })
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new(terrain_coord, source_chunk_origin, chunks).unwrap();
        VoxelWorldOwner::new(
            "world-owner-test",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap()
    }

    fn owner_at_with_ledger_revision(
        terrain_coord: [i64; 2],
        edit_ledger_revision: u64,
    ) -> VoxelWorldOwner {
        owner_at_with_ledger_revision_and_rebase(
            terrain_coord,
            edit_ledger_revision,
            BlockPosition { x: 0, y: 0, z: 0 },
        )
    }

    fn owner_at_with_ledger_revision_and_rebase(
        terrain_coord: [i64; 2],
        edit_ledger_revision: u64,
        absolute_rebase_origin: BlockPosition,
    ) -> VoxelWorldOwner {
        let registry = registry();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let source_chunk_origin = [
            terrain_coord[0] * super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION,
            terrain_coord[1] * super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION,
        ];
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .flat_map(|z| {
                (0..super::super::SOURCE_CHUNKS_PER_TERRAIN_REGION).map(move |x| {
                    VoxelChunk::new(
                        [source_chunk_origin[0] + x, source_chunk_origin[1] + z],
                        bounds,
                    )
                    .unwrap()
                })
            })
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new(terrain_coord, source_chunk_origin, chunks).unwrap();
        VoxelWorldOwner::new_with_edit_ledger_revision(
            "world-owner-test",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            absolute_rebase_origin,
            edit_ledger_revision,
        )
        .unwrap()
    }

    fn full_region_snapshot(epoch: &VoxelWorldEpoch) -> VoxelCollisionSnapshot<'_> {
        epoch
            .collision_snapshot(BlockPosition { x: 0, y: -64, z: 0 }, [128, 384, 128])
            .unwrap()
    }

    #[test]
    fn consistent_epoch_reads_preserve_caller_order_and_reject_duplicate_handles() {
        let west_owner = owner_at([0, 0]);
        let east_owner = owner_at([1, 0]);

        let epochs = VoxelWorldOwner::read_epochs_consistently(&[&east_owner, &west_owner])
            .expect("distinct owners should produce a consistent epoch set");
        assert_eq!(epochs.len(), 2);
        assert_eq!(epochs[0].region().source_chunk_origin, [8, 0]);
        assert_eq!(epochs[1].region().source_chunk_origin, [0, 0]);

        let duplicate = VoxelWorldOwner::read_epochs_consistently(&[&west_owner, &west_owner])
            .expect_err("a repeated publication lock must be rejected");
        assert!(duplicate.contains("duplicate owner handle"));
    }

    fn west_boundary_target(owner: &VoxelWorldOwner) -> BlockRayHit {
        let epoch = owner.read_epoch().unwrap();
        let mut chunk = epoch.region().source_chunk([8, 0]).unwrap().clone();
        let position = BlockPosition { x: 128, y: 0, z: 0 };
        let state = BlockStateKey::simple("minecraft:stone").unwrap();
        chunk
            .set_block_state_registered(position, state.clone(), epoch.registry())
            .unwrap();
        owner.publish_chunk(chunk, epoch.world_revision()).unwrap();

        let epoch = owner.read_epoch().unwrap();
        let source = epoch.region().source_chunk([8, 0]).unwrap();
        BlockRayHit {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            source_chunk_coord: [8, 0],
            chunk_revision: source.chunk_revision(),
            position,
            state,
            face: Some(crate::voxel::BlockFace::West),
            distance: 1.0,
            point: [128.0, 0.5, 0.5],
            breakable: true,
            placeable: true,
        }
    }

    fn east_boundary_target(owner: &VoxelWorldOwner) -> BlockRayHit {
        let epoch = owner.read_epoch().unwrap();
        let mut chunk = epoch.region().source_chunk([7, 0]).unwrap().clone();
        let position = BlockPosition { x: 127, y: 0, z: 0 };
        let state = BlockStateKey::simple("minecraft:stone").unwrap();
        chunk
            .set_block_state_registered(position, state.clone(), epoch.registry())
            .unwrap();
        owner.publish_chunk(chunk, epoch.world_revision()).unwrap();

        let epoch = owner.read_epoch().unwrap();
        let source = epoch.region().source_chunk([7, 0]).unwrap();
        BlockRayHit {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            source_chunk_coord: [7, 0],
            chunk_revision: source.chunk_revision(),
            position,
            state,
            face: Some(crate::voxel::BlockFace::East),
            distance: 1.0,
            point: [128.0, 0.5, 0.5],
            breakable: true,
            placeable: true,
        }
    }

    #[test]
    fn placement_support_is_checked_inside_the_owner_and_ledger_transaction() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let mut plant = BlockStateDefinition::full_cube("test:plant").unwrap();
        plant.capabilities.support = BlockSupportRule::SolidFaceBelow;
        plant.capabilities.behavior = super::super::BlockBehaviorHandler::PlantSupport {
            support: BlockSupportRule::SolidFaceBelow,
        };
        registry.register(plant).unwrap();

        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new(
            "world-owner-test",
            1,
            region(),
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap();
        let initial = owner.read_epoch().unwrap();
        let mut chunk = initial.region().source_chunk([0, 0]).unwrap().clone();
        let support_position = BlockPosition { x: 0, y: 0, z: 0 };
        chunk
            .set_block_state_registered(
                support_position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                initial.registry(),
            )
            .unwrap();
        let seeded = owner
            .publish_chunk(chunk, initial.world_revision())
            .unwrap();

        let make_hit = |epoch: &VoxelWorldEpoch, face: crate::voxel::BlockFace| {
            let chunk = epoch.region().source_chunk([0, 0]).unwrap();
            BlockRayHit {
                world_id: epoch.world_id().to_owned(),
                world_revision: epoch.world_revision(),
                owner_epoch_sequence: epoch.owner_epoch_sequence(),
                source_chunk_coord: [0, 0],
                chunk_revision: chunk.chunk_revision(),
                position: support_position,
                state: BlockStateKey::simple("minecraft:stone").unwrap(),
                face: Some(face),
                distance: 1.0,
                point: [0.5, 1.0, 0.5],
                breakable: true,
                placeable: true,
            }
        };

        let mut ledger = VoxelEditLedger::default();
        let supported = owner
            .place_target_with_ledger(
                &make_hit(&seeded, crate::voxel::BlockFace::Up),
                BlockStateKey::simple("test:plant").unwrap(),
                &mut ledger,
                |_, _| true,
            )
            .unwrap();
        assert_eq!(supported.position, BlockPosition { x: 0, y: 1, z: 0 });
        assert_eq!(supported.edit_ledger_revision, 1);

        let unsupported_owner_epoch = owner.read_epoch().unwrap();
        let rejected = owner
            .place_target_with_ledger(
                &make_hit(&unsupported_owner_epoch, crate::voxel::BlockFace::East),
                BlockStateKey::simple("test:plant").unwrap(),
                &mut ledger,
                |_, _| true,
            )
            .unwrap_err();
        assert!(rejected.contains("requires SolidFaceBelow"));
        let after = owner.read_epoch().unwrap();
        assert_eq!(
            after.owner_epoch_sequence(),
            unsupported_owner_epoch.owner_epoch_sequence()
        );
        assert_eq!(after.edit_ledger_revision(), 1);
        assert_eq!(ledger.revision_for_world("world-owner-test"), 1);
    }

    #[test]
    fn cross_owner_placement_commits_destination_owner_and_ledger_together() {
        let source_owner = owner_at([0, 0]);
        let destination_owner = owner_at([1, 0]);
        let target = east_boundary_target(&source_owner);
        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let destination = BlockPosition { x: 128, y: 0, z: 0 };
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();

        let committed = VoxelWorldOwner::place_target_across_owners_with_ledger(
            &source_owner,
            &destination_owner,
            &target,
            stone.clone(),
            &mut ledger,
            |position, _| position == destination,
        )
        .unwrap();

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence()
        );
        assert_eq!(
            source_after
                .region()
                .get_block_state(target.position)
                .unwrap(),
            Some(target.state.clone())
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence() + 1
        );
        assert_eq!(destination_after.edit_ledger_revision(), 1);
        assert_eq!(
            destination_after
                .region()
                .get_block_state(destination)
                .unwrap(),
            Some(stone.clone())
        );
        assert_eq!(committed.position, destination);
        assert_eq!(committed.previous_state, BlockStateKey::air());
        assert_eq!(committed.state, stone);
        assert_eq!(committed.source_chunk_coord, [8, 0]);
        assert_eq!(committed.chunk_event_sequence, 1);
        assert_eq!(ledger.revision_for_world("world-owner-test"), 1);
        assert_eq!(ledger.edited_block_count("world-owner-test"), 1);

        let notices = destination_after.chunk_event_feed().events_after(0);
        assert_eq!(notices.latest_sequence, 1);
        assert_eq!(notices.notices.len(), 1);
        assert_eq!(notices.notices[0].kind, VoxelChunkLifecycleKind::Revised);
        assert_eq!(notices.notices[0].source_chunk_coord, [8, 0]);
        assert_eq!(
            notices.notices[0].owner_epoch_sequence,
            Some(destination_after.owner_epoch_sequence())
        );
        assert_eq!(
            notices.notices[0].edit_ledger_revision,
            Some(destination_after.edit_ledger_revision())
        );
    }

    #[test]
    fn cross_owner_axis_oriented_placement_commits_resolved_state_to_destination_owner() {
        let mut registry = registry();
        let mut pillar = BlockStateDefinition::full_cube("test:pillar").unwrap();
        pillar.properties.insert(
            "axis".to_owned(),
            crate::voxel::StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        pillar.capabilities.behavior = crate::voxel::BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        registry.register(pillar).unwrap();

        let source_owner = owner_at_with_registry([0, 0], registry.clone());
        let destination_owner = owner_at_with_registry([1, 0], registry);
        let target = east_boundary_target(&source_owner);
        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let destination = target.placement_position().unwrap();
        assert_eq!(destination, BlockPosition { x: 128, y: 0, z: 0 });

        let selected_state = BlockStateKey::simple("test:pillar").unwrap();
        let mut ledger = VoxelEditLedger::default();
        let committed = VoxelWorldOwner::place_target_across_owners_with_ledger(
            &source_owner,
            &destination_owner,
            &target,
            selected_state,
            &mut ledger,
            |position, _| position == destination,
        )
        .unwrap();

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence(),
            "the source owner must not publish a destination-owned placement"
        );
        assert_eq!(
            source_after
                .region()
                .get_block_state(target.position)
                .unwrap(),
            Some(target.state.clone())
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence() + 1
        );
        assert_eq!(destination_after.edit_ledger_revision(), 1);
        let committed_state = destination_after
            .region()
            .get_block_state(destination)
            .unwrap()
            .expect("the destination owner must contain the committed pillar");
        assert_eq!(committed_state.property("axis"), Some("x"));
        assert_eq!(committed.position, destination);
        assert_eq!(committed.state.property("axis"), Some("x"));
        assert_eq!(committed.source_chunk_coord, [8, 0]);
        assert_eq!(committed.edit_ledger_revision, 1);
        assert_eq!(ledger.revision_for_world("world-owner-test"), 1);
        assert_eq!(ledger.edited_block_count("world-owner-test"), 1);
    }

    #[test]
    fn cross_owner_placement_guard_failure_publishes_neither_owner_nor_overlay() {
        let source_owner = owner_at([0, 0]);
        let destination_owner = owner_at([1, 0]);
        let target = east_boundary_target(&source_owner);
        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let destination = BlockPosition { x: 128, y: 0, z: 0 };

        assert!(
            VoxelWorldOwner::place_target_across_owners_with_ledger(
                &source_owner,
                &destination_owner,
                &target,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &mut ledger,
                |_, _| false,
            )
            .is_err()
        );

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence()
        );
        assert_eq!(
            source_after.event_feed_sequence(),
            source_before.event_feed_sequence()
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence()
        );
        assert_eq!(
            destination_after.event_feed_sequence(),
            destination_before.event_feed_sequence()
        );
        assert_eq!(destination_after.edit_ledger_revision(), 0);
        assert_eq!(
            destination_after
                .region()
                .get_block_state(destination)
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(ledger.revision_for_world("world-owner-test"), 0);
        assert_eq!(ledger.edited_block_count("world-owner-test"), 0);
        assert_eq!(destination_after.event_feed_sequence(), 0);
    }

    #[test]
    fn cross_owner_placement_ledger_overflow_rejects_before_publication() {
        let maximum = u64::MAX;
        let source_owner = owner_at_with_ledger_revision([0, 0], maximum);
        let destination_owner = owner_at_with_ledger_revision([1, 0], maximum);
        let target = east_boundary_target(&source_owner);
        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        ledger.force_world_revision_for_test("world-owner-test", maximum);
        let destination = BlockPosition { x: 128, y: 0, z: 0 };

        assert!(
            VoxelWorldOwner::place_target_across_owners_with_ledger(
                &source_owner,
                &destination_owner,
                &target,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &mut ledger,
                |_, _| true,
            )
            .is_err()
        );

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence()
        );
        assert_eq!(
            source_after.event_feed_sequence(),
            source_before.event_feed_sequence()
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence()
        );
        assert_eq!(
            destination_after.event_feed_sequence(),
            destination_before.event_feed_sequence()
        );
        assert_eq!(
            destination_after
                .region()
                .get_block_state(destination)
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(destination_after.edit_ledger_revision(), maximum);
        assert_eq!(ledger.revision_for_world("world-owner-test"), maximum);
        assert!(ledger.entries_for_world("world-owner-test").is_empty());
    }

    #[test]
    fn cross_owner_placement_rejects_divergent_owner_overlay_cursors() {
        let source_owner = owner_at([0, 0]);
        let destination_owner = owner_at_with_ledger_revision([1, 0], 1);
        let target = east_boundary_target(&source_owner);
        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let destination = BlockPosition { x: 128, y: 0, z: 0 };

        assert!(
            VoxelWorldOwner::place_target_across_owners_with_ledger(
                &source_owner,
                &destination_owner,
                &target,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &mut ledger,
                |_, _| panic!("placement guard must not run after ledger cursor divergence"),
            )
            .is_err()
        );

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence()
        );
        assert_eq!(
            source_after.event_feed_sequence(),
            source_before.event_feed_sequence()
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence()
        );
        assert_eq!(
            destination_after.event_feed_sequence(),
            destination_before.event_feed_sequence()
        );
        assert_eq!(destination_after.edit_ledger_revision(), 1);
        assert_eq!(
            destination_after
                .region()
                .get_block_state(destination)
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(ledger.revision_for_world("world-owner-test"), 0);
        assert!(ledger.entries_for_world("world-owner-test").is_empty());
    }

    #[test]
    fn cross_owner_placement_rejects_divergent_absolute_rebase_origins() {
        let source_owner = owner_at([0, 0]);
        let destination_owner =
            owner_at_with_ledger_revision_and_rebase([1, 0], 0, BlockPosition { x: 1, y: 0, z: 0 });
        let target = east_boundary_target(&source_owner);
        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let destination = BlockPosition { x: 128, y: 0, z: 0 };

        assert!(
            VoxelWorldOwner::place_target_across_owners_with_ledger(
                &source_owner,
                &destination_owner,
                &target,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &mut ledger,
                |_, _| panic!(
                    "placement guard must not run across mismatched render-origin frames"
                ),
            )
            .is_err()
        );

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence()
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence()
        );
        assert_eq!(
            source_after.event_feed_sequence(),
            source_before.event_feed_sequence()
        );
        assert_eq!(
            destination_after.event_feed_sequence(),
            destination_before.event_feed_sequence()
        );
        assert_eq!(destination_after.edit_ledger_revision(), 0);
        assert_eq!(
            destination_after
                .region()
                .get_block_state(destination)
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(ledger.revision_for_world("world-owner-test"), 0);
        assert!(ledger.entries_for_world("world-owner-test").is_empty());
    }

    #[test]
    fn cross_owner_placement_uses_stable_lock_order_when_source_address_is_second() {
        let west_owner = owner_at([0, 0]);
        let east_owner = owner_at([1, 0]);
        let west_address = &west_owner as *const VoxelWorldOwner as usize;
        let east_address = &east_owner as *const VoxelWorldOwner as usize;
        let (source_owner, destination_owner, target, destination, expected_chunk) =
            if west_address < east_address {
                // Source is east (higher address); the coordinator must lock destination first.
                (
                    &east_owner,
                    &west_owner,
                    west_boundary_target(&east_owner),
                    BlockPosition { x: 127, y: 0, z: 0 },
                    [7, 0],
                )
            } else {
                // Source is west (higher address); this is the same reverse pointer-order branch
                // with the opposite cardinal face and source/destination regions.
                (
                    &west_owner,
                    &east_owner,
                    east_boundary_target(&west_owner),
                    BlockPosition { x: 128, y: 0, z: 0 },
                    [8, 0],
                )
            };
        let source_address = source_owner as *const VoxelWorldOwner as usize;
        let destination_address = destination_owner as *const VoxelWorldOwner as usize;
        assert!(source_address > destination_address);

        let source_before = source_owner.read_epoch().unwrap();
        let destination_before = destination_owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();

        let committed = VoxelWorldOwner::place_target_across_owners_with_ledger(
            source_owner,
            destination_owner,
            &target,
            stone.clone(),
            &mut ledger,
            |position, _| position == destination,
        )
        .unwrap();

        let source_after = source_owner.read_epoch().unwrap();
        let destination_after = destination_owner.read_epoch().unwrap();
        assert_eq!(
            source_after.owner_epoch_sequence(),
            source_before.owner_epoch_sequence()
        );
        assert_eq!(
            source_after.event_feed_sequence(),
            source_before.event_feed_sequence()
        );
        assert_eq!(
            destination_after.owner_epoch_sequence(),
            destination_before.owner_epoch_sequence() + 1
        );
        assert_eq!(
            destination_after
                .region()
                .get_block_state(destination)
                .unwrap(),
            Some(stone.clone())
        );
        assert_eq!(
            source_after
                .region()
                .get_block_state(target.position)
                .unwrap(),
            Some(target.state.clone())
        );
        assert_eq!(committed.source_chunk_coord, expected_chunk);
        assert_eq!(committed.position, destination);
        assert_eq!(committed.edit_ledger_revision, 1);
        assert_eq!(ledger.revision_for_world("world-owner-test"), 1);
        assert_eq!(ledger.entries_for_world("world-owner-test").len(), 1);
    }

    #[test]
    fn immutable_reads_pin_atomic_region_availability_rebase_and_event_metadata() {
        let owner = owner();
        let first = owner.read_epoch().unwrap();
        let first_snapshot = full_region_snapshot(&first);
        assert_eq!(first.owner_epoch_sequence(), 0);
        assert_eq!(first.event_feed_sequence(), 0);
        assert_eq!(first_snapshot.owner_epoch_sequence(), Some(0));
        assert_eq!(first_snapshot.event_feed_sequence(), Some(0));
        assert_eq!(
            first_snapshot.absolute_rebase_origin(),
            Some(BlockPosition { x: 0, y: 0, z: 0 })
        );

        let registry = first.registry().clone();
        let mut changed_chunk = first.region().source_chunk([0, 0]).unwrap().clone();
        changed_chunk
            .set_block_state_registered(
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        let second = owner.publish_chunk(changed_chunk, 2).unwrap();

        assert_eq!(first.owner_epoch_sequence(), 0);
        assert!(
            first_snapshot
                .sample(BlockPosition { x: 0, y: 0, z: 0 })
                .unwrap()
                .state
                .is_none()
        );
        assert_eq!(second.owner_epoch_sequence(), 1);
        assert_eq!(second.world_revision(), 2);
        assert_eq!(second.event_feed_sequence(), 1);
        assert_eq!(
            full_region_snapshot(&second)
                .sample(BlockPosition { x: 0, y: 0, z: 0 })
                .unwrap()
                .state
                .unwrap()
                .block_id
                .to_string(),
            "minecraft:stone"
        );
        let events = second.events_after(0).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, VoxelOwnerEpochChangeKind::ChunkPublished);
        assert_eq!(events[0].owner_epoch_sequence, 1);
        assert_eq!(events[0].source_chunk_coord, Some([0, 0]));
        assert_eq!(events[0].chunk_revision, Some(1));
        assert_eq!(events[0].event_feed_sequence, 1);
        let revised_feed = second.chunk_event_feed().events_after(0);
        assert_eq!(revised_feed.latest_sequence, 1);
        assert_eq!(revised_feed.notices.len(), 1);
        assert_eq!(
            revised_feed.notices[0].kind,
            VoxelChunkLifecycleKind::Revised
        );

        let unloaded = owner.mark_chunk_unloaded([0, 0]).unwrap();
        assert_eq!(unloaded.owner_epoch_sequence(), 2);
        assert_eq!(unloaded.event_feed_sequence(), 2);
        let unloaded_feed = unloaded.chunk_event_feed().events_after(1);
        assert_eq!(unloaded_feed.latest_sequence, 2);
        assert_eq!(unloaded_feed.notices.len(), 1);
        assert_eq!(
            unloaded_feed.notices[0].kind,
            VoxelChunkLifecycleKind::Unloaded
        );
        assert!(!unloaded.is_chunk_loaded([0, 0]));
        assert!(second.is_chunk_loaded([0, 0]));
        assert_eq!(
            full_region_snapshot(&unloaded)
                .sample(BlockPosition { x: 0, y: 0, z: 0 })
                .unwrap()
                .availability,
            super::super::VoxelSnapshotAvailability::Unloaded
        );

        let loaded = owner.mark_chunk_loaded([0, 0]).unwrap();
        assert_eq!(loaded.owner_epoch_sequence(), 3);
        assert_eq!(loaded.event_feed_sequence(), 3);
        assert_eq!(
            loaded.chunk_event_feed().events_after(2).notices[0].kind,
            VoxelChunkLifecycleKind::Loaded
        );
        assert!(
            loaded.is_chunk_loaded([0, 0]),
            "the availability transition is serialized with the region contents"
        );

        let rebased = owner
            .publish_rebase(BlockPosition {
                x: 1024,
                y: 64,
                z: -2048,
            })
            .unwrap();
        assert_eq!(rebased.owner_epoch_sequence(), 4);
        assert_eq!(rebased.event_feed_sequence(), 3);
        assert_eq!(rebased.events_after(3).unwrap()[0].event_feed_sequence, 3);
        assert_eq!(
            full_region_snapshot(&rebased).absolute_rebase_origin(),
            Some(BlockPosition {
                x: 1024,
                y: 64,
                z: -2048
            })
        );
        assert_eq!(
            rebased.events_after(3).unwrap()[0].kind,
            VoxelOwnerEpochChangeKind::Rebased
        );
    }

    #[test]
    fn remote_edit_ledger_catch_up_replays_cardinal_halo_and_advances_owner_cursor() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = registry();
        registry
            .register(BlockStateDefinition::full_cube("test:placed").unwrap())
            .unwrap();
        let mut source_chunks = (0..8)
            .flat_map(|z| (8..16).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let owned_position = BlockPosition { x: 128, y: 0, z: 0 };
        source_chunks
            .iter_mut()
            .find(|chunk| chunk.chunk_coord == [8, 0])
            .unwrap()
            .set_block_state_registered(
                owned_position,
                BlockStateKey::simple("test:placed").unwrap(),
                &registry,
            )
            .unwrap();
        let west_halo = VoxelChunk::new([7, 0], bounds).unwrap();
        let region = VoxelChunkRegion::new([1, 0], [8, 0], source_chunks)
            .unwrap()
            .with_boundary_chunks([west_halo])
            .unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new(
            "world-owner-test",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition { x: 128, y: 0, z: 0 },
        )
        .unwrap();
        let mut ledger = VoxelEditLedger::default();

        // The edit belongs to neighboring terrain tile [0, 0], but [7, 0] is this
        // owner's west cardinal halo. The owner must replay it before accepting a later edit.
        let halo_position = BlockPosition { x: 112, y: 0, z: 0 };
        ledger
            .record(
                "world-owner-test",
                halo_position,
                BlockStateKey::simple("test:placed").unwrap(),
            )
            .unwrap();
        let halo_snapshot = ledger.snapshot_region("world-owner-test", [1, 0]).unwrap();
        assert_eq!(halo_snapshot.ledger_revision(), 1);
        let initial = owner.read_epoch().unwrap();
        let replayed = halo_snapshot
            .apply_to_region(initial.region(), initial.registry())
            .unwrap();
        let caught_up = owner
            .publish_region_with_edit_ledger_revision(replayed, 1, 1)
            .unwrap();
        assert_eq!(caught_up.edit_ledger_revision(), 1);
        assert_eq!(caught_up.owner_epoch_sequence(), 1);
        assert_eq!(
            caught_up
                .region()
                .boundary_chunks()
                .find(|chunk| chunk.chunk_coord == [7, 0])
                .unwrap()
                .get_block_state(halo_position)
                .unwrap(),
            BlockStateKey::simple("test:placed").unwrap()
        );
        let sync_event = caught_up.events_after(0).unwrap();
        assert_eq!(sync_event.len(), 1);
        assert_eq!(
            sync_event[0].kind,
            VoxelOwnerEpochChangeKind::EditLedgerSynchronized
        );
        assert_eq!(sync_event[0].edit_ledger_revision, Some(1));
        assert_eq!(caught_up.event_feed_sequence(), 0);

        // A later edit in this owner's own tile can now commit against the shared per-world
        // ledger cursor. Without catch-up, commit_edit would reject the cursor as divergent.
        let owned_chunk = caught_up.region().source_chunk([8, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: "world-owner-test".to_owned(),
            world_revision: caught_up.world_revision(),
            owner_epoch_sequence: caught_up.owner_epoch_sequence(),
            source_chunk_coord: [8, 0],
            chunk_revision: owned_chunk.chunk_revision(),
            position: owned_position,
            state: BlockStateKey::simple("test:placed").unwrap(),
            face: Some(super::super::BlockFace::Up),
            distance: 1.0,
            point: [128.5, 1.0, 0.5],
            breakable: true,
            placeable: true,
        };
        let committed = owner.break_target_with_ledger(&hit, &mut ledger).unwrap();
        assert_eq!(committed.edit_ledger_revision, 2);
        assert_eq!(committed.epoch.edit_ledger_revision(), 2);
        assert_eq!(committed.epoch.owner_epoch_sequence(), 2);
    }

    #[test]
    fn registry_and_shape_table_are_replaced_in_one_validated_publication() {
        let owner = owner();
        let old = owner.read_epoch().unwrap();
        let mut next_registry = old.registry().clone();
        next_registry
            .register(BlockStateDefinition::full_cube("minecraft:granite").unwrap())
            .unwrap();
        let next_shapes = CollisionShapeTable::from_registry(&next_registry).unwrap();

        assert!(
            owner
                .replace_registry_and_shape_table(old.registry().clone(), next_shapes.clone(), 2)
                .is_err(),
            "a shape table for a different registry cannot be published on its own"
        );
        assert_eq!(owner.read_epoch().unwrap().owner_epoch_sequence(), 0);

        let next = owner
            .replace_registry_and_shape_table(next_registry.clone(), next_shapes, 2)
            .unwrap();
        assert_eq!(next.owner_epoch_sequence(), 1);
        assert_eq!(next.world_revision(), 2);
        assert_eq!(
            next.shape_table().registry_fingerprint(),
            fingerprint_registry(&next_registry).unwrap()
        );
        assert_eq!(next.shape_table_revision(), next.shape_table().revision());
        assert_eq!(next.event_feed_sequence(), 64);
        let shape_feed = next.chunk_event_feed().events_after(0);
        assert_eq!(shape_feed.notices.len(), 64);
        assert!(
            shape_feed
                .notices
                .iter()
                .all(|notice| { notice.kind == VoxelChunkLifecycleKind::Revised })
        );
        assert_eq!(
            next.events_after(0).unwrap()[0].kind,
            VoxelOwnerEpochChangeKind::RegistryAndShapeTableReplaced
        );
        assert!(
            owner
                .replace_shape_table(old.shape_table().clone(), 3)
                .is_err()
        );
        assert_eq!(owner.read_epoch().unwrap().owner_epoch_sequence(), 1);
    }

    #[test]
    fn current_epoch_read_holds_the_publication_guard_for_cross_system_callbacks() {
        let owner = owner();
        let result = owner
            .with_current_epoch(|epoch| {
                assert_eq!(epoch.owner_epoch_sequence(), 0);
                assert_eq!(
                    epoch.event_feed_sequence(),
                    epoch.chunk_event_feed().latest_sequence()
                );
                assert!(matches!(
                    owner.current.try_write(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                epoch.world_id().to_owned()
            })
            .unwrap();
        assert_eq!(result, "world-owner-test");
        assert!(owner.current.try_write().is_ok());
    }

    #[test]
    fn behavior_write_batch_commits_all_chunks_in_one_owner_epoch_and_overlay() {
        let owner = owner();
        let initial = owner.read_epoch().unwrap();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        let mut first_chunk = initial.region().source_chunk([0, 0]).unwrap().clone();
        first_chunk
            .set_block_state_registered(
                BlockPosition { x: 0, y: 0, z: 0 },
                stone.clone(),
                initial.registry(),
            )
            .unwrap();
        owner
            .publish_chunk(first_chunk, initial.world_revision())
            .unwrap();
        let snapshot = owner.read_epoch().unwrap();
        let writes = vec![
            BlockBehaviorWrite {
                position: BlockPosition { x: 0, y: 0, z: 0 },
                expected_state: stone.clone(),
                next_state: BlockStateKey::air(),
                trigger: BlockBehaviorTrigger::ScheduledTick,
            },
            BlockBehaviorWrite {
                position: BlockPosition { x: 16, y: 0, z: 0 },
                expected_state: BlockStateKey::air(),
                next_state: stone.clone(),
                trigger: BlockBehaviorTrigger::ScheduledTick,
            },
        ];
        let mut ledger = VoxelEditLedger::default();
        let committed = owner
            .commit_behavior_writes(
                snapshot.world_id(),
                snapshot.world_revision(),
                snapshot.owner_epoch_sequence(),
                &writes,
                &mut ledger,
            )
            .unwrap();

        assert_eq!(
            committed.owner_epoch_sequence,
            snapshot.owner_epoch_sequence() + 1
        );
        assert_eq!(committed.edit_ledger_revision, 2);
        assert_eq!(committed.first_edit_ledger_revision, 1);
        assert_eq!(committed.writes.len(), 2);
        assert_eq!(
            committed.chunk_event_sequences,
            vec![([0, 0], 2), ([1, 0], 3)]
        );
        assert!(
            committed
                .epoch
                .region()
                .get_block_state(BlockPosition { x: 0, y: 0, z: 0 })
                .unwrap()
                .unwrap()
                .is_air()
        );
        assert_eq!(
            committed
                .epoch
                .region()
                .get_block_state(BlockPosition { x: 16, y: 0, z: 0 })
                .unwrap()
                .unwrap(),
            stone
        );
        assert_eq!(ledger.edited_block_count(snapshot.world_id()), 2);
        let event = committed
            .epoch
            .events_after(snapshot.owner_epoch_sequence())
            .unwrap();
        assert_eq!(event.len(), 1);
        assert_eq!(event[0].edited_cells.len(), 2);
        assert_eq!(event[0].edited_cells[0].edit_ledger_revision, 1);
        assert_eq!(event[0].edited_cells[1].edit_ledger_revision, 2);
        assert_eq!(event[0].source_chunk_coord, None);
        assert_eq!(event[0].chunk_revision, None);

        // A stale expectation in the second cell rejects the whole multi-chunk write-set.
        let current = owner.read_epoch().unwrap();
        let stale_batch = vec![
            BlockBehaviorWrite {
                position: BlockPosition { x: 32, y: 0, z: 0 },
                expected_state: BlockStateKey::air(),
                next_state: stone.clone(),
                trigger: BlockBehaviorTrigger::ScheduledTick,
            },
            BlockBehaviorWrite {
                position: BlockPosition { x: 16, y: 0, z: 0 },
                expected_state: BlockStateKey::air(),
                next_state: BlockStateKey::air(),
                trigger: BlockBehaviorTrigger::ScheduledTick,
            },
        ];
        assert!(
            owner
                .commit_behavior_writes(
                    current.world_id(),
                    current.world_revision(),
                    current.owner_epoch_sequence(),
                    &stale_batch,
                    &mut ledger,
                )
                .is_err()
        );
        let after_rejection = owner.read_epoch().unwrap();
        assert_eq!(
            after_rejection.owner_epoch_sequence(),
            current.owner_epoch_sequence()
        );
        assert_eq!(after_rejection.edit_ledger_revision(), 2);
        assert_eq!(ledger.revision_for_world(current.world_id()), 2);
        assert!(
            after_rejection
                .region()
                .get_block_state(BlockPosition { x: 32, y: 0, z: 0 })
                .unwrap()
                .unwrap()
                .is_air()
        );
    }

    #[test]
    fn behavior_ledger_overflow_rejects_the_entire_owner_batch() {
        let owner = owner();
        let initial = owner.read_epoch().unwrap();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        let writes = vec![BlockBehaviorWrite {
            position: BlockPosition { x: 0, y: 0, z: 0 },
            expected_state: BlockStateKey::air(),
            next_state: stone,
            trigger: BlockBehaviorTrigger::ScheduledTick,
        }];
        let mut ledger = VoxelEditLedger::default();
        ledger.force_world_revision_for_test("world-owner-test", u64::MAX);

        assert!(
            owner
                .commit_behavior_writes(
                    initial.world_id(),
                    initial.world_revision(),
                    initial.owner_epoch_sequence(),
                    &writes,
                    &mut ledger,
                )
                .is_err()
        );
        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), initial.owner_epoch_sequence());
        assert_eq!(after.event_feed_sequence(), initial.event_feed_sequence());
        assert_eq!(after.edit_ledger_revision(), initial.edit_ledger_revision());
        assert!(
            after
                .region()
                .get_block_state(BlockPosition { x: 0, y: 0, z: 0 })
                .unwrap()
                .unwrap()
                .is_air()
        );
        assert_eq!(ledger.revision_for_world("world-owner-test"), u64::MAX);
        assert!(ledger.entries_for_world("world-owner-test").is_empty());
    }

    #[test]
    fn owner_edit_commit_publishes_one_owner_overlay_and_lifecycle_revision() {
        let owner = owner();
        let position = BlockPosition { x: 0, y: 0, z: 0 };
        let mut initial = owner.read_epoch().unwrap();
        let mut chunk = initial.region().source_chunk([0, 0]).unwrap().clone();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        chunk
            .set_block_state_registered(position, stone.clone(), initial.registry())
            .unwrap();
        initial = owner.publish_chunk(chunk, 2).unwrap();
        let source = initial.region().source_chunk([0, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: initial.world_id().to_owned(),
            world_revision: initial.world_revision(),
            owner_epoch_sequence: initial.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source.chunk_revision(),
            position,
            state: stone,
            face: Some(crate::voxel::BlockFace::Up),
            distance: 1.0,
            point: [0.5, 1.0, 0.5],
            breakable: true,
            placeable: true,
        };

        let mut ledger = VoxelEditLedger::default();
        let committed = owner.break_target_with_ledger(&hit, &mut ledger).unwrap();
        assert_eq!(committed.position, position);
        assert!(committed.state.is_air());
        assert_eq!(
            committed.previous_state.block_id.to_string(),
            "minecraft:stone"
        );
        assert_eq!(committed.chunk_revision, 2);
        assert_eq!(
            committed.owner_epoch_sequence,
            committed.epoch.owner_epoch_sequence()
        );
        assert_eq!(
            committed.owner_event_sequence,
            committed.owner_epoch_sequence
        );
        assert_eq!(
            committed.chunk_event_sequence,
            committed.epoch.event_feed_sequence()
        );
        assert_eq!(committed.edit_ledger_revision, 1);
        assert_eq!(ledger.revision_for_world("world-owner-test"), 1);
        assert_eq!(
            ledger.entries_for_world("world-owner-test"),
            vec![([0, 0, 0], BlockStateKey::air())]
        );
        assert!(
            committed
                .epoch
                .region()
                .get_block_state(position)
                .unwrap()
                .unwrap()
                .is_air()
        );
        let event = committed
            .epoch
            .events_after(initial.owner_epoch_sequence())
            .unwrap();
        assert_eq!(event.len(), 1);
        assert_eq!(event[0].edit_ledger_revision, Some(1));
        let lifecycle = committed
            .epoch
            .chunk_event_feed()
            .events_after(initial.event_feed_sequence());
        assert_eq!(lifecycle.notices.len(), 1);
        assert_eq!(
            lifecycle.notices[0].sequence,
            committed.chunk_event_sequence
        );
        assert_eq!(lifecycle.notices[0].kind, VoxelChunkLifecycleKind::Revised);
        assert_eq!(
            lifecycle.notices[0].owner_epoch_sequence,
            Some(committed.owner_epoch_sequence)
        );
        assert_eq!(lifecycle.notices[0].edit_ledger_revision, Some(1));
        assert_eq!(event[0].edited_position, Some(position));
        assert_eq!(
            event[0].previous_state.as_ref(),
            Some(&BlockStateKey::simple("minecraft:stone").unwrap())
        );
        assert_eq!(event[0].edited_state.as_ref(), Some(&BlockStateKey::air()));

        // The same hit is now stale. Rejection must not advance either side of the commit.
        assert!(owner.break_target_with_ledger(&hit, &mut ledger).is_err());
        let after_rejection = owner.read_epoch().unwrap();
        assert_eq!(
            after_rejection.owner_epoch_sequence(),
            committed.owner_epoch_sequence
        );
        assert_eq!(after_rejection.edit_ledger_revision(), 1);
        assert_eq!(ledger.revision_for_world("world-owner-test"), 1);
        assert_eq!(ledger.edited_block_count("world-owner-test"), 1);
    }

    #[test]
    fn ledger_revision_failure_leaves_the_live_owner_unmodified() {
        let owner = owner();
        let position = BlockPosition { x: 0, y: 0, z: 0 };
        let initial = owner.read_epoch().unwrap();
        let mut chunk = initial.region().source_chunk([0, 0]).unwrap().clone();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        chunk
            .set_block_state_registered(position, stone.clone(), initial.registry())
            .unwrap();
        let seeded = owner
            .publish_chunk(chunk, initial.world_revision())
            .unwrap();
        let source = seeded.region().source_chunk([0, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: seeded.world_id().to_owned(),
            world_revision: seeded.world_revision(),
            owner_epoch_sequence: seeded.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source.chunk_revision(),
            position,
            state: stone.clone(),
            face: Some(crate::voxel::BlockFace::Up),
            distance: 1.0,
            point: [0.5, 1.0, 0.5],
            breakable: true,
            placeable: true,
        };

        let mut ledger = VoxelEditLedger::default();
        ledger.force_world_revision_for_test("world-owner-test", u64::MAX);
        assert!(
            owner.break_target_with_ledger(&hit, &mut ledger).is_err(),
            "overlay revision overflow must reject the complete edit"
        );

        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), seeded.owner_epoch_sequence());
        assert_eq!(after.event_feed_sequence(), seeded.event_feed_sequence());
        assert_eq!(
            after.region().get_block_state(position).unwrap().unwrap(),
            stone,
            "the staged owner mutation must not publish before the ledger accepts it"
        );
        assert_eq!(ledger.revision_for_world("world-owner-test"), u64::MAX);
        assert!(ledger.entries_for_world("world-owner-test").is_empty());
    }

    #[test]
    fn failed_publications_do_not_consume_epoch_or_event_sequences() {
        let owner = owner();
        assert!(owner.mark_chunk_unloaded([8, 0]).is_err());
        assert!(owner.publish_region(region(), 0).is_err());
        let epoch = owner.read_epoch().unwrap();
        assert_eq!(epoch.owner_epoch_sequence(), 0);
        assert_eq!(epoch.event_feed_sequence(), 0);
        assert!(epoch.events_after(0).unwrap().is_empty());
    }
}
