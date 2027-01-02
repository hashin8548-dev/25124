//! Deterministic, bounded scheduling for canonical voxel block behavior.
//!
//! Scheduling is deliberately separate from evaluation: callers capture canonical state in each
//! event, resolve the remaining immutable neighborhood/light inputs, evaluate proposals, then
//! submit the complete write set through the owning region transaction. Queue entries are removed
//! only after a no-op evaluation is acknowledged or the owner transaction succeeds.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bevy::prelude::Resource;

use super::{
    BlockBehaviorHandler, BlockBehaviorInput, BlockBehaviorRegistry, BlockBehaviorTrigger,
    BlockBehaviorWrite, BlockPosition, BlockStateKey, DimensionBounds,
    SOURCE_CHUNKS_PER_TERRAIN_REGION,
    VoxelBehaviorCommitResult, VoxelEditLedger, VoxelOwnerEpochEvent, VoxelWorldEpoch,
    VoxelWorldOwner, block_chunk_address, evaluate_block_behavior,
};

pub const MAX_PENDING_BLOCK_BEHAVIOR_EVENTS: usize = 65_536;
pub const MAX_BLOCK_BEHAVIOR_EVENTS_PER_STEP: usize = 1_024;
pub const MAX_BLOCK_BEHAVIOR_NEIGHBOR_CANDIDATES_PER_INGESTION: usize = 65_536;

/// Identifies the one owner region allowed to evaluate and commit a batch.
///
/// A world can have many independently published owners. Keeping this scope on every event
/// prevents a due-batch read from mixing positions that cannot share one owner transaction.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockBehaviorOwnerScope {
    world_id: String,
    /// Aligned source-chunk origin of the 8x8 source-chunk owner region.
    source_chunk_origin: [i64; 2],
}

impl BlockBehaviorOwnerScope {
    pub fn new(world_id: impl Into<String>, source_chunk_origin: [i64; 2]) -> Result<Self, String> {
        let world_id = world_id.into();
        if world_id.trim().is_empty() || world_id.trim() != world_id {
            return Err(
                "block behavior owner scope requires a canonical non-empty world ID".to_owned(),
            );
        }
        let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let aligned_origin = [
            source_chunk_origin[0].div_euclid(edge) * edge,
            source_chunk_origin[1].div_euclid(edge) * edge,
        ];
        if aligned_origin != source_chunk_origin {
            return Err(format!(
                "block behavior owner origin {source_chunk_origin:?} is not aligned to {edge}-chunk regions"
            ));
        }
        Ok(Self {
            world_id,
            source_chunk_origin,
        })
    }

    pub fn world_id(&self) -> &str {
        &self.world_id
    }

    pub fn source_chunk_origin(&self) -> [i64; 2] {
        self.source_chunk_origin
    }
}

/// A request to add one state-pinned behavior event. Requests can be enqueued as one atomic
/// batch so an owner-history cursor never advances after only part of its derived work is queued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockBehaviorScheduleRequest {
    pub owner_scope: BlockBehaviorOwnerScope,
    pub due_tick: u64,
    pub position: BlockPosition,
    pub expected_state: BlockStateKey,
    pub trigger: BlockBehaviorTrigger,
    /// Previous canonical state for a queued Sponge placement callback.
    pub previous_state: Option<BlockStateKey>,
}

/// A state-pinned behavior event. The sequence is monotonic within one scheduler instance and is
/// used as the stable tie-breaker for events with the same due tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockBehaviorScheduledEvent {
    pub owner_scope: BlockBehaviorOwnerScope,
    pub sequence: u64,
    pub due_tick: u64,
    pub position: BlockPosition,
    pub expected_state: BlockStateKey,
    pub trigger: BlockBehaviorTrigger,
    pub previous_state: Option<BlockStateKey>,
}

impl BlockBehaviorScheduledEvent {
    pub fn key(&self) -> (u64, u64) {
        (self.due_tick, self.sequence)
    }

    fn identity(&self) -> BlockBehaviorScheduleIdentity {
        behavior_schedule_identity(
            &self.owner_scope,
            self.due_tick,
            self.position,
            &self.expected_state,
            self.trigger,
            self.previous_state.as_ref(),
        )
    }
}

/// Stable identity for pending callback deduplication. Placement/neighbor work ignores the
/// causal tick so owner-history replay cannot enqueue the same state-pinned callback twice.
/// Scheduled/random ticks retain their due tick and therefore remain distinct instances.
type BlockBehaviorScheduleIdentity = (
    BlockBehaviorOwnerScope,
    u64,
    (i64, i32, i64),
    BlockStateKey,
    u8,
    Option<BlockStateKey>,
);

fn behavior_trigger_order(trigger: BlockBehaviorTrigger) -> u8 {
    match trigger {
        BlockBehaviorTrigger::Placement => 0,
        BlockBehaviorTrigger::Interaction => 1,
        BlockBehaviorTrigger::NeighborUpdate => 2,
        BlockBehaviorTrigger::ScheduledTick => 3,
        BlockBehaviorTrigger::RandomTick => 4,
        BlockBehaviorTrigger::FluidUpdate => 5,
    }
}

fn behavior_schedule_identity(
    owner_scope: &BlockBehaviorOwnerScope,
    due_tick: u64,
    position: BlockPosition,
    expected_state: &BlockStateKey,
    trigger: BlockBehaviorTrigger,
    previous_state: Option<&BlockStateKey>,
) -> BlockBehaviorScheduleIdentity {
    let identity_tick = if matches!(
        trigger,
        BlockBehaviorTrigger::Placement | BlockBehaviorTrigger::NeighborUpdate
    ) {
        0
    } else {
        due_tick
    };
    (
        owner_scope.clone(),
        identity_tick,
        (position.x, position.y, position.z),
        expected_state.clone(),
        behavior_trigger_order(trigger),
        previous_state.cloned(),
    )
}

/// Result of resolving one candidate neighbor against the current immutable owner snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockBehaviorNeighborhoodSample {
    /// The owner and source chunk are loaded; an absent section is represented by canonical air.
    Loaded(BlockStateKey),
    /// The position is outside the world's vertical dimension and cannot contain a block.
    OutsideDimension,
    /// The position is within the dimension but no current loaded owner snapshot can resolve it.
    Unavailable,
}

/// Immutable source-region plus cardinal-neighbor owner snapshots for behavior sampling.
///
/// All retained epochs must describe the same world revision, per-world edit-ledger revision,
/// dimension, and block registry.
/// The source epoch is retained by shared pointer identity so event history cannot be paired with a
/// replacement publication that happens to share the same numeric world revision.
#[derive(Clone, Debug)]
pub struct BlockBehaviorNeighborhoodSnapshotSet {
    source_scope: BlockBehaviorOwnerScope,
    world_revision: u64,
    edit_ledger_revision: u64,
    dimension_bounds: DimensionBounds,
    owner_epochs: BTreeMap<[i64; 2], Arc<VoxelWorldEpoch>>,
}

impl BlockBehaviorNeighborhoodSnapshotSet {
    /// Rejects use of a neighborhood after its source owner published a replacement epoch.
    /// Numeric world revisions are insufficient because owners can republish within one revision.
    pub fn validate_current_source_epoch(
        &self,
        current_epoch: &VoxelWorldEpoch,
    ) -> Result<(), String> {
        let source_origin = self.source_scope.source_chunk_origin();
        let Some(snapshot_epoch) = self.owner_epochs.get(&source_origin) else {
            return Err("behavior snapshot set does not contain its source owner".to_owned());
        };
        if !std::ptr::eq(snapshot_epoch.as_ref(), current_epoch) {
            return Err(
                "behavior neighborhood source epoch was superseded before event execution"
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// Creates a bounded snapshot set from one source owner and its four cardinal neighbors.
    ///
    /// Missing neighbors are intentionally omitted and resolve as Unavailable. Diagonal
    /// owners are not needed for six-axis block-neighbor invalidation and are rejected.
    pub fn new(
        source_scope: BlockBehaviorOwnerScope,
        source_epoch: Arc<VoxelWorldEpoch>,
        neighbor_epochs: impl IntoIterator<Item = Arc<VoxelWorldEpoch>>,
    ) -> Result<Self, String> {
        validate_owner_scope_epoch(&source_scope, &source_epoch)?;
        let source_origin = source_scope.source_chunk_origin();
        let source_revision = source_epoch.world_revision();
        let source_edit_ledger_revision = source_epoch.edit_ledger_revision();
        let source_bounds = source_epoch.region().dimension_bounds;
        let source_registry_fingerprint = source_epoch.shape_table().registry_fingerprint();

        let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let mut allowed_neighbor_origins = BTreeSet::new();
        if let Some(x) = source_origin[0].checked_sub(edge) {
            allowed_neighbor_origins.insert([x, source_origin[1]]);
        }
        if let Some(x) = source_origin[0].checked_add(edge) {
            allowed_neighbor_origins.insert([x, source_origin[1]]);
        }
        if let Some(z) = source_origin[1].checked_sub(edge) {
            allowed_neighbor_origins.insert([source_origin[0], z]);
        }
        if let Some(z) = source_origin[1].checked_add(edge) {
            allowed_neighbor_origins.insert([source_origin[0], z]);
        }

        let mut owner_epochs = BTreeMap::from([(source_origin, Arc::clone(&source_epoch))]);
        for epoch in neighbor_epochs {
            let region = epoch.region();
            let origin = region.source_chunk_origin;
            if !allowed_neighbor_origins.remove(&origin) {
                return Err(format!(
                    "behavior snapshot owner {origin:?} is duplicated or is not cardinally adjacent to source region {source_origin:?}"
                ));
            }
            if epoch.world_id() != source_scope.world_id() {
                return Err(format!(
                    "behavior snapshot owner {origin:?} belongs to world '{}', expected '{}'",
                    epoch.world_id(),
                    source_scope.world_id()
                ));
            }
            if epoch.world_revision() != source_revision {
                return Err(format!(
                    "behavior snapshot owner {origin:?} has world revision {}, expected {}",
                    epoch.world_revision(),
                    source_revision
                ));
            }
            if epoch.edit_ledger_revision() != source_edit_ledger_revision {
                return Err(format!(
                    "behavior snapshot owner {origin:?} has edit-ledger revision {}, expected {}",
                    epoch.edit_ledger_revision(),
                    source_edit_ledger_revision
                ));
            }
            if region.dimension_bounds != source_bounds {
                return Err(format!(
                    "behavior snapshot owner {origin:?} has dimension bounds {:?}, expected {:?}",
                    region.dimension_bounds, source_bounds
                ));
            }
            if epoch.shape_table().registry_fingerprint() != source_registry_fingerprint {
                return Err(format!(
                    "behavior snapshot owner {origin:?} uses a different block registry fingerprint"
                ));
            }
            owner_epochs.insert(origin, epoch);
        }

        Ok(Self {
            source_scope,
            world_revision: source_revision,
            edit_ledger_revision: source_edit_ledger_revision,
            dimension_bounds: source_bounds,
            owner_epochs,
        })
    }

    pub fn world_revision(&self) -> u64 {
        self.world_revision
    }

    /// Per-world edit-overlay revision represented by every retained owner epoch.
    pub fn edit_ledger_revision(&self) -> u64 {
        self.edit_ledger_revision
    }

    /// Resolves one absolute block position without conflating exterior air with missing data.
    pub fn sample_neighborhood(
        &self,
        position: BlockPosition,
    ) -> Result<BlockBehaviorNeighborhoodSample, String> {
        if !self.dimension_bounds.contains(position.y) {
            return Ok(BlockBehaviorNeighborhoodSample::OutsideDimension);
        }

        let address = block_chunk_address(position.x, position.z);
        let source_chunk_coord = [address.chunk_x, address.chunk_z];
        let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let owner_origin = [
            source_chunk_coord[0].div_euclid(edge) * edge,
            source_chunk_coord[1].div_euclid(edge) * edge,
        ];
        let Some(epoch) = self.owner_epochs.get(&owner_origin) else {
            return Ok(BlockBehaviorNeighborhoodSample::Unavailable);
        };
        if !epoch.is_chunk_loaded(source_chunk_coord)
            || epoch.region().source_chunk(source_chunk_coord).is_none()
        {
            return Ok(BlockBehaviorNeighborhoodSample::Unavailable);
        }

        let state = epoch
            .region()
            .get_block_state_ref(position)
            .map_err(|error| {
                format!("could not sample behavior neighbor at {position:?}: {error:?}")
            })?;
        // The owner and source chunk were proved loaded above, and vertical bounds were checked
        // before the lookup. None can therefore only represent a sparse absent section/cell,
        // which is canonical air rather than unavailable owner data.
        let state = match state {
            Some(state) => epoch.registry().canonicalize(state)?,
            None => epoch.registry().canonicalize(&BlockStateKey::air())?,
        };
        Ok(BlockBehaviorNeighborhoodSample::Loaded(state))
    }

    fn validate_source_epoch(
        &self,
        source_scope: &BlockBehaviorOwnerScope,
        source_epoch: &Arc<VoxelWorldEpoch>,
    ) -> Result<(), String> {
        if &self.source_scope != source_scope {
            return Err(
                "behavior snapshot set belongs to a different source owner scope".to_owned(),
            );
        }
        let source_origin = source_scope.source_chunk_origin();
        let Some(snapshot_epoch) = self.owner_epochs.get(&source_origin) else {
            return Err("behavior snapshot set does not contain its source owner".to_owned());
        };
        if !Arc::ptr_eq(snapshot_epoch, source_epoch) {
            return Err(
                "behavior source epoch was replaced after the neighborhood snapshot set was captured"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

/// Derives neighbor invalidations only from the coherent snapshot set that contains the exact
/// source epoch used to read the owner event history.
pub fn derive_neighbor_update_requests_from_snapshots(
    source_scope: &BlockBehaviorOwnerScope,
    events: &[VoxelOwnerEpochEvent],
    current_tick: u64,
    behaviors: &BlockBehaviorRegistry,
    source_epoch: &Arc<VoxelWorldEpoch>,
    snapshots: &BlockBehaviorNeighborhoodSnapshotSet,
) -> Result<Vec<BlockBehaviorScheduleRequest>, String> {
    snapshots.validate_source_epoch(source_scope, source_epoch)?;
    derive_neighbor_update_requests(source_scope, events, current_tick, behaviors, |position| {
        snapshots.sample_neighborhood(position)
    })
}


/// Derives Sponge placement callbacks only when the canonical block descriptor and behavior
/// registry both expose the exact registerable SpongeWaterAbsorption handler. Generic placement
/// fallbacks and blocked/unresolved behavior definitions deliberately produce no lifecycle event.
pub fn derive_sponge_placement_requests_from_snapshots(
    source_scope: &BlockBehaviorOwnerScope,
    events: &[VoxelOwnerEpochEvent],
    current_tick: u64,
    behaviors: &BlockBehaviorRegistry,
    source_epoch: &Arc<VoxelWorldEpoch>,
    snapshots: &BlockBehaviorNeighborhoodSnapshotSet,
) -> Result<Vec<BlockBehaviorScheduleRequest>, String> {
    snapshots.validate_source_epoch(source_scope, source_epoch)?;
    let sponge_id = super::NamespacedId::parse("minecraft:sponge")?;
    let mut placements = BTreeMap::<(i64, i32, i64), (BlockStateKey, BlockStateKey)>::new();

    for event in events {
        if event.world_id != source_scope.world_id() {
            return Err("Sponge placement history contains a different world ID".to_owned());
        }
        for edited in &event.edited_cells {
            let address = block_chunk_address(edited.position.x, edited.position.z);
            let source_chunk = [address.chunk_x, address.chunk_z];
            let source_origin = [
                address.chunk_x.div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                address.chunk_z.div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    * SOURCE_CHUNKS_PER_TERRAIN_REGION,
            ];
            if source_chunk != edited.source_chunk_coord
                || source_origin != source_scope.source_chunk_origin()
            {
                return Err(format!(
                    "Sponge placement edit at {:?} is not owned by source scope {:?}",
                    edited.position,
                    source_scope.source_chunk_origin()
                ));
            }

            let edited_state = source_epoch.registry().canonicalize(&edited.state)?;
            if edited_state.block_id != sponge_id {
                continue;
            }
            let live_state = source_epoch
                .region()
                .get_block_state(edited.position)
                .map_err(|error| format!(
                    "could not validate Sponge placement at {:?}: {error}",
                    edited.position
                ))?
                .unwrap_or_else(BlockStateKey::air);
            if source_epoch.registry().canonicalize(&live_state)? != edited_state {
                continue;
            }

            let runtime_definition = source_epoch
                .registry()
                .definition(&sponge_id)
                .ok_or_else(|| "minecraft:sponge has no canonical runtime definition".to_owned())?;
            if runtime_definition.capabilities.behavior != BlockBehaviorHandler::SpongeWaterAbsorption {
                continue;
            }
            let Some(behavior_definition) = behaviors.registerable_definition(&sponge_id) else {
                // The production Unresolved/Blocked row remains dormant despite generic placement.
                continue;
            };
            if behavior_definition.handler != runtime_definition.capabilities.behavior
                || !behavior_definition.handler.supports_trigger(BlockBehaviorTrigger::Placement)
            {
                continue;
            }

            let previous_state = source_epoch.registry().canonicalize(&edited.previous_state)?;
            if previous_state.block_id == sponge_id {
                continue;
            }
            placements.insert(
                (edited.position.x, edited.position.y, edited.position.z),
                (edited_state, previous_state),
            );
        }
    }

    if placements.len() > MAX_BLOCK_BEHAVIOR_NEIGHBOR_CANDIDATES_PER_INGESTION {
        return Err(format!(
            "Sponge placement history exceeds its {MAX_BLOCK_BEHAVIOR_NEIGHBOR_CANDIDATES_PER_INGESTION}-event limit"
        ));
    }
    Ok(placements.into_iter().map(|((x, y, z), (expected_state, previous_state))| {
        BlockBehaviorScheduleRequest {
            owner_scope: source_scope.clone(),
            due_tick: current_tick,
            position: BlockPosition { x, y, z },
            expected_state,
            trigger: BlockBehaviorTrigger::Placement,
            previous_state: Some(previous_state),
        }
    }).collect())
}

/// Per-owner cursor over immutable owner-epoch history.
///
/// The cursor and scheduler are updated as one logical ingestion step: history is validated,
/// requests are fully derived and validated, the scheduler batch is inserted, and only then is
/// the cursor advanced. A failed history read, derivation, or enqueue leaves the cursor unchanged.
#[derive(Resource, Clone, Debug, Default)]
pub struct BlockBehaviorOwnerEventCursor {
    last_sequence_by_owner: BTreeMap<BlockBehaviorOwnerScope, u64>,
}

impl BlockBehaviorOwnerEventCursor {
    pub fn last_sequence(&self, owner_scope: &BlockBehaviorOwnerScope) -> Option<u64> {
        self.last_sequence_by_owner.get(owner_scope).copied()
    }

    /// Consume all owner events represented by one immutable epoch snapshot.
    ///
    /// The request builder can derive work for this owner and adjacent owner regions, but every
    /// target position must map to the scope supplied on that request. Source snapshots and
    /// loaded-state checks remain the builder's responsibility.
    pub fn ingest_owner_epoch<F>(
        &mut self,
        scheduler: &mut BlockBehaviorScheduler,
        owner_scope: &BlockBehaviorOwnerScope,
        epoch: &VoxelWorldEpoch,
        current_tick: u64,
        derive_requests: F,
    ) -> Result<usize, String>
    where
        F: FnOnce(
            &[VoxelOwnerEpochEvent],
            u64,
        ) -> Result<Vec<BlockBehaviorScheduleRequest>, String>,
    {
        validate_owner_scope_epoch(owner_scope, epoch)?;
        let previous_sequence = self.last_sequence(owner_scope).unwrap_or(0);
        let events = epoch.events_after(previous_sequence)?;
        self.ingest_history(
            scheduler,
            owner_scope,
            current_tick,
            epoch.world_id(),
            epoch.region().source_chunk_origin,
            epoch.owner_epoch_sequence(),
            previous_sequence,
            &events,
            derive_requests,
        )
    }

    /// Recovery entry point after history eviction or owner replacement. Call this before
    /// rebuilding all pending derived work for the owner from the supplied canonical snapshot.
    /// Existing work for this owner is cancelled; other owner scopes are unaffected.
    pub fn resynchronize_owner_before_snapshot_rebuild(
        &mut self,
        scheduler: &mut BlockBehaviorScheduler,
        owner_scope: &BlockBehaviorOwnerScope,
        epoch: &VoxelWorldEpoch,
    ) -> Result<usize, String> {
        validate_owner_scope_epoch(owner_scope, epoch)?;
        let cancelled = scheduler.cancel_owner_scope(owner_scope);
        self.last_sequence_by_owner
            .insert(owner_scope.clone(), epoch.owner_epoch_sequence());
        Ok(cancelled)
    }

    /// Forget one unloaded owner. A newly created owner must establish a fresh cursor or use the
    /// explicit snapshot-resynchronization path if its retained history no longer starts at one.
    pub fn forget_owner_scope(
        &mut self,
        scheduler: &mut BlockBehaviorScheduler,
        owner_scope: &BlockBehaviorOwnerScope,
    ) -> usize {
        self.last_sequence_by_owner.remove(owner_scope);
        scheduler.cancel_owner_scope(owner_scope)
    }

    /// Forget every world-scoped cursor and queued event at one terrain-region key.
    ///
    /// TerrainVoxelOwnerRuntime is keyed by source-region origin and can retain only one world
    /// owner at that key. Replacing or unloading that entry therefore invalidates all scopes at
    /// the origin, including queued cross-owner work that has no event cursor of its own.
    pub fn forget_owner_region(
        &mut self,
        scheduler: &mut BlockBehaviorScheduler,
        source_chunk_origin: [i64; 2],
    ) -> usize {
        self.last_sequence_by_owner
            .retain(|scope, _| scope.source_chunk_origin() != source_chunk_origin);
        scheduler.cancel_owner_region(source_chunk_origin)
    }

    fn ingest_history<F>(
        &mut self,
        scheduler: &mut BlockBehaviorScheduler,
        owner_scope: &BlockBehaviorOwnerScope,
        current_tick: u64,
        world_id: &str,
        source_chunk_origin: [i64; 2],
        latest_owner_epoch_sequence: u64,
        previous_sequence: u64,
        events: &[VoxelOwnerEpochEvent],
        derive_requests: F,
    ) -> Result<usize, String>
    where
        F: FnOnce(
            &[VoxelOwnerEpochEvent],
            u64,
        ) -> Result<Vec<BlockBehaviorScheduleRequest>, String>,
    {
        if world_id != owner_scope.world_id()
            || source_chunk_origin != owner_scope.source_chunk_origin()
        {
            return Err(
                "owner event history does not match the requested world/region scope".to_owned(),
            );
        }
        validate_owner_event_history(
            world_id,
            previous_sequence,
            latest_owner_epoch_sequence,
            events,
        )?;

        let requests = derive_requests(events, current_tick)?;
        let region_edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
        for request in &requests {
            if request.owner_scope.world_id() != owner_scope.world_id() {
                return Err("derived behavior request belongs to a different world".to_owned());
            }
            let address = block_chunk_address(request.position.x, request.position.z);
            let expected_origin = [
                address.chunk_x.div_euclid(region_edge) * region_edge,
                address.chunk_z.div_euclid(region_edge) * region_edge,
            ];
            if request.owner_scope.source_chunk_origin() != expected_origin {
                return Err(format!(
                    "derived behavior request at {:?} is assigned to region {:?}, expected {:?}",
                    request.position,
                    request.owner_scope.source_chunk_origin(),
                    expected_origin
                ));
            }
        }

        scheduler.schedule_batch(&requests)?;
        self.last_sequence_by_owner
            .insert(owner_scope.clone(), latest_owner_epoch_sequence);
        Ok(events.len())
    }
}

/// Derive immediate neighbor-update events from owner edit history.
///
/// The resolver must read only immutable canonical owner snapshots. Unavailable positions
/// fail the whole derivation so the caller can retain its history cursor; positions outside the
/// world dimension are skipped; loaded absent sections must be returned as canonical air.
/// Requests are deduplicated, position-sorted, region-scoped, and admitted only for a registerable
/// definition whose handler explicitly supports NeighborUpdate.
pub fn derive_neighbor_update_requests<F>(
    source_scope: &BlockBehaviorOwnerScope,
    events: &[VoxelOwnerEpochEvent],
    current_tick: u64,
    behaviors: &BlockBehaviorRegistry,
    mut sample_neighborhood: F,
) -> Result<Vec<BlockBehaviorScheduleRequest>, String>
where
    F: FnMut(BlockPosition) -> Result<BlockBehaviorNeighborhoodSample, String>,
{
    let region_edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
    let mut candidates = BTreeSet::<(i64, i32, i64)>::new();

    for event in events {
        if event.world_id != source_scope.world_id() {
            return Err("neighbor invalidation history contains a different world ID".to_owned());
        }
        for edited in &event.edited_cells {
            let address = block_chunk_address(edited.position.x, edited.position.z);
            let source_chunk_coord = [address.chunk_x, address.chunk_z];
            if source_chunk_coord != edited.source_chunk_coord {
                return Err(format!(
                    "edited cell {:?} is assigned to source chunk {:?}, expected {:?}",
                    edited.position, edited.source_chunk_coord, source_chunk_coord
                ));
            }
            let source_origin = [
                address.chunk_x.div_euclid(region_edge) * region_edge,
                address.chunk_z.div_euclid(region_edge) * region_edge,
            ];
            if source_origin != source_scope.source_chunk_origin() {
                return Err(format!(
                    "edited cell {:?} does not belong to source owner region {:?}",
                    edited.position,
                    source_scope.source_chunk_origin()
                ));
            }

            for neighbor in checked_adjacent_positions(edited.position)
                .into_iter()
                .flatten()
            {
                candidates.insert((neighbor.x, neighbor.y, neighbor.z));
                if candidates.len() > MAX_BLOCK_BEHAVIOR_NEIGHBOR_CANDIDATES_PER_INGESTION {
                    return Err(format!(
                        "neighbor invalidation exceeds its {MAX_BLOCK_BEHAVIOR_NEIGHBOR_CANDIDATES_PER_INGESTION}-position limit"
                    ));
                }
            }
        }
    }

    let mut requests = Vec::new();
    for (x, y, z) in candidates {
        let position = BlockPosition { x, y, z };
        let state = match sample_neighborhood(position)? {
            BlockBehaviorNeighborhoodSample::Loaded(state) => state,
            BlockBehaviorNeighborhoodSample::OutsideDimension => continue,
            BlockBehaviorNeighborhoodSample::Unavailable => {
                return Err(format!(
                    "neighbor state at {position:?} is unavailable from loaded owner snapshots"
                ));
            }
        };
        let state = state.canonicalized()?;
        let Some(definition) = behaviors.registerable_definition(&state.block_id) else {
            continue;
        };
        if !definition
            .handler
            .supports_trigger(BlockBehaviorTrigger::NeighborUpdate)
        {
            continue;
        }

        let address = block_chunk_address(position.x, position.z);
        let target_origin = [
            address.chunk_x.div_euclid(region_edge) * region_edge,
            address.chunk_z.div_euclid(region_edge) * region_edge,
        ];
        requests.push(BlockBehaviorScheduleRequest {
            owner_scope: BlockBehaviorOwnerScope::new(source_scope.world_id(), target_origin)?,
            due_tick: current_tick,
            position,
            expected_state: state,
            trigger: BlockBehaviorTrigger::NeighborUpdate,
            previous_state: None,
        });
    }
    Ok(requests)
}

fn checked_adjacent_positions(position: BlockPosition) -> [Option<BlockPosition>; 6] {
    [
        position
            .x
            .checked_sub(1)
            .map(|x| BlockPosition { x, ..position }),
        position
            .x
            .checked_add(1)
            .map(|x| BlockPosition { x, ..position }),
        position
            .y
            .checked_sub(1)
            .map(|y| BlockPosition { y, ..position }),
        position
            .y
            .checked_add(1)
            .map(|y| BlockPosition { y, ..position }),
        position
            .z
            .checked_sub(1)
            .map(|z| BlockPosition { z, ..position }),
        position
            .z
            .checked_add(1)
            .map(|z| BlockPosition { z, ..position }),
    ]
}

fn validate_owner_scope_epoch(
    owner_scope: &BlockBehaviorOwnerScope,
    epoch: &VoxelWorldEpoch,
) -> Result<(), String> {
    if epoch.world_id() != owner_scope.world_id()
        || epoch.region().source_chunk_origin != owner_scope.source_chunk_origin()
    {
        return Err("voxel owner epoch does not match the requested behavior scope".to_owned());
    }
    Ok(())
}

fn validate_owner_event_history(
    world_id: &str,
    previous_sequence: u64,
    latest_owner_epoch_sequence: u64,
    events: &[VoxelOwnerEpochEvent],
) -> Result<(), String> {
    if latest_owner_epoch_sequence < previous_sequence {
        return Err("owner event cursor is ahead of the supplied epoch".to_owned());
    }
    let mut expected_sequence = previous_sequence;
    for event in events {
        expected_sequence = expected_sequence
            .checked_add(1)
            .ok_or_else(|| "owner event sequence overflowed while validating history".to_owned())?;
        if event.sequence != expected_sequence
            || event.owner_epoch_sequence != event.sequence
            || event.world_id != world_id
        {
            return Err(format!(
                "owner event history is non-contiguous or belongs to another world at sequence {}",
                event.sequence
            ));
        }
    }
    if expected_sequence != latest_owner_epoch_sequence {
        return Err(format!(
            "owner event history ends at sequence {expected_sequence}, but epoch is {}",
            latest_owner_epoch_sequence
        ));
    }
    Ok(())
}

/// In-memory deterministic event queue. It does not invent random selections, neighborhood
/// samples, light values, or persistence semantics; those are supplied by the authoritative
/// world/simulation layer before evaluation.
#[derive(Resource, Clone, Debug, Default)]
pub struct BlockBehaviorScheduler {
    next_sequence: u64,
    pending: BTreeMap<(u64, u64), BlockBehaviorScheduledEvent>,
    pending_by_identity: BTreeMap<BlockBehaviorScheduleIdentity, (u64, u64)>,
}

impl BlockBehaviorScheduler {
    /// Enqueue a tick at an absolute simulation tick.
    ///
    /// This convenience API is for neighbor, scheduled, and externally selected random ticks.
    /// Sponge placement callbacks are derived from owner edit history and use schedule_batch with
    /// their canonical previous state. Fluid and block-entity behavior remain unsupported here.
    pub fn schedule_at(
        &mut self,
        owner_scope: BlockBehaviorOwnerScope,
        due_tick: u64,
        position: BlockPosition,
        expected_state: BlockStateKey,
        trigger: BlockBehaviorTrigger,
    ) -> Result<u64, String> {
        let request = BlockBehaviorScheduleRequest {
            owner_scope,
            due_tick,
            position,
            expected_state,
            trigger,
            previous_state: None,
        };
        self.schedule_batch(std::slice::from_ref(&request))?
            .into_iter()
            .next()
            .ok_or_else(|| "single behavior schedule returned no sequence".to_owned())
    }

    /// Atomically enqueue requests. Placement and neighbor callbacks are deduplicated by state
    /// pin; timed ticks retain their due-tick identity. Placement is limited to Sponge and carries
    /// the exact previous canonical state required by its source-defined same-block guard.
    pub fn schedule_batch(
        &mut self,
        requests: &[BlockBehaviorScheduleRequest],
    ) -> Result<Vec<u64>, String> {
        if requests.is_empty() {
            return Ok(Vec::new());
        }

        let mut sequence = self.next_sequence;
        let mut new_events = Vec::<(BlockBehaviorScheduleIdentity, BlockBehaviorScheduledEvent)>::new();
        let mut new_sequences = BTreeMap::<BlockBehaviorScheduleIdentity, u64>::new();
        let mut result_sequences = Vec::with_capacity(requests.len());

        for request in requests {
            let expected_state = request.expected_state.canonicalized()?;
            let previous_state = request.previous_state.as_ref()
                .map(BlockStateKey::canonicalized)
                .transpose()?;

            match request.trigger {
                BlockBehaviorTrigger::Placement => {
                    if expected_state.block_id != super::NamespacedId::parse("minecraft:sponge")?
                        || previous_state.is_none()
                    {
                        return Err(
                            "queued placement is restricted to Sponge with its previous canonical state"
                                .to_owned(),
                        );
                    }
                }
                BlockBehaviorTrigger::NeighborUpdate
                | BlockBehaviorTrigger::ScheduledTick
                | BlockBehaviorTrigger::RandomTick => {
                    if previous_state.is_some() {
                        return Err(
                            "only a Sponge placement event may carry a previous state".to_owned(),
                        );
                    }
                }
                _ => {
                    return Err(format!(
                        "behavior trigger {:?} is not supported by the tick scheduler",
                        request.trigger
                    ));
                }
            }

            let identity = behavior_schedule_identity(
                &request.owner_scope,
                request.due_tick,
                request.position,
                &expected_state,
                request.trigger,
                previous_state.as_ref(),
            );
            if let Some((_, existing_sequence)) = self.pending_by_identity.get(&identity) {
                result_sequences.push(*existing_sequence);
                continue;
            }
            if let Some(existing_sequence) = new_sequences.get(&identity) {
                result_sequences.push(*existing_sequence);
                continue;
            }

            sequence = sequence
                .checked_add(1)
                .ok_or_else(|| "block behavior event sequence overflowed".to_owned())?;
            let event = BlockBehaviorScheduledEvent {
                owner_scope: request.owner_scope.clone(),
                sequence,
                due_tick: request.due_tick,
                position: request.position,
                expected_state,
                trigger: request.trigger,
                previous_state,
            };
            new_sequences.insert(identity.clone(), sequence);
            new_events.push((identity, event));
            result_sequences.push(sequence);
        }

        let resulting_count = self.pending.len().checked_add(new_events.len())
            .ok_or_else(|| "pending block behavior event count overflowed".to_owned())?;
        if resulting_count > MAX_PENDING_BLOCK_BEHAVIOR_EVENTS {
            return Err(format!(
                "pending block behavior queue would exceed its {MAX_PENDING_BLOCK_BEHAVIOR_EVENTS}-event limit"
            ));
        }

        for (identity, event) in new_events {
            let key = event.key();
            let previous = self.pending.insert(key, event);
            debug_assert!(previous.is_none(), "new behavior sequence must be unique");
            self.pending_by_identity.insert(identity, key);
        }
        self.next_sequence = sequence;
        Ok(result_sequences)
    }

    /// Schedule a source-defined delayed tick. A zero delay is rejected; the due tick uses
    /// checked arithmetic so a world clock near u64::MAX fails closed.
    pub fn schedule_after(
        &mut self,
        owner_scope: BlockBehaviorOwnerScope,
        current_tick: u64,
        delay_ticks: u32,
        position: BlockPosition,
        expected_state: BlockStateKey,
    ) -> Result<u64, String> {
        if delay_ticks == 0 {
            return Err("scheduled block behavior delay must be positive".to_owned());
        }
        let due_tick = current_tick
            .checked_add(u64::from(delay_ticks))
            .ok_or_else(|| "scheduled block behavior due tick overflowed".to_owned())?;
        self.schedule_at(
            owner_scope,
            due_tick,
            position,
            expected_state,
            BlockBehaviorTrigger::ScheduledTick,
        )
    }

    /// Return a stable, bounded snapshot of due events for exactly one owner. This is intentionally
    /// non-destructive; the caller may retry evaluation/commit without losing work.
    pub fn due_batch(
        &self,
        owner_scope: &BlockBehaviorOwnerScope,
        current_tick: u64,
        budget: usize,
    ) -> Result<Vec<BlockBehaviorScheduledEvent>, String> {
        if budget == 0 || budget > MAX_BLOCK_BEHAVIOR_EVENTS_PER_STEP {
            return Err(format!(
                "behavior event budget must be in 1..={MAX_BLOCK_BEHAVIOR_EVENTS_PER_STEP}"
            ));
        }
        Ok(self
            .pending
            .range(..=(current_tick, u64::MAX))
            .filter(|(_, event)| &event.owner_scope == owner_scope)
            .take(budget)
            .map(|(_, event)| event.clone())
            .collect())
    }

    /// Acknowledge events whose evaluation produced no writes, or discard events proven stale by
    /// a fresh canonical snapshot. The whole batch is validated before any event is removed.
    pub fn acknowledge_noop(
        &mut self,
        owner_scope: &BlockBehaviorOwnerScope,
        current_tick: u64,
        events: &[BlockBehaviorScheduledEvent],
    ) -> Result<usize, String> {
        self.validate_batch(owner_scope, current_tick, events)?;
        self.remove_validated(events);
        Ok(events.len())
    }

    /// Commit all proposals from one evaluated owner batch through the canonical owner+ledger
    /// transaction. A failed owner commit leaves every event pending. A successful no-op batch is
    /// acknowledged without manufacturing an empty owner revision.
    pub fn commit_evaluated_batch(
        &mut self,
        owner_scope: &BlockBehaviorOwnerScope,
        current_tick: u64,
        events: &[BlockBehaviorScheduledEvent],
        writes: &[BlockBehaviorWrite],
        owner: &VoxelWorldOwner,
        expected_world_id: &str,
        expected_world_revision: u64,
        expected_owner_epoch_sequence: u64,
        ledger: &mut VoxelEditLedger,
    ) -> Result<Option<VoxelBehaviorCommitResult>, String> {
        self.validate_batch(owner_scope, current_tick, events)?;
        if expected_world_id != owner_scope.world_id() {
            return Err("behavior commit world ID does not match its owner scope".to_owned());
        }
        let epoch = owner.read_epoch()?;
        if epoch.world_id() != owner_scope.world_id()
            || epoch.region().source_chunk_origin != owner_scope.source_chunk_origin()
            || epoch.world_revision() != expected_world_revision
            || epoch.owner_epoch_sequence() != expected_owner_epoch_sequence
        {
            return Err(
                "behavior commit snapshot does not match its owner scope and epoch".to_owned(),
            );
        }
        if writes
            .iter()
            .any(|write| !events.iter().any(|event| event.trigger == write.trigger))
        {
            return Err(
                "behavior write trigger is not represented by the evaluated event batch".to_owned(),
            );
        }
        if writes.is_empty() {
            self.remove_validated(events);
            return Ok(None);
        }

        let result = owner.commit_behavior_writes(
            expected_world_id,
            expected_world_revision,
            expected_owner_epoch_sequence,
            writes,
            ledger,
        )?;
        self.remove_validated(events);
        Ok(Some(result))
    }

    /// Evaluates a synchronous lifecycle callback against one fresh canonical owner epoch.
    ///
    /// Placement/interaction callbacks use this path rather than entering the tick queue.
    /// The input builder must derive environmental samples from the captured epoch (and any
    /// coherent neighboring epochs it retains). The complete proposal commits through the
    /// existing owner + edit-ledger transaction; failed validation publishes no partial writes.
    pub fn evaluate_immediate<F>(
        &self,
        owner: &VoxelWorldOwner,
        ledger: &mut VoxelEditLedger,
        position: BlockPosition,
        trigger: BlockBehaviorTrigger,
        mut build_input: F,
    ) -> Result<Option<VoxelBehaviorCommitResult>, String>
    where
        F: FnMut(&VoxelWorldEpoch, &BlockStateKey) -> Result<BlockBehaviorInput, String>,
    {
        if matches!(
            trigger,
            BlockBehaviorTrigger::NeighborUpdate
                | BlockBehaviorTrigger::ScheduledTick
                | BlockBehaviorTrigger::RandomTick
        ) {
            return Err(format!(
                "behavior trigger {:?} must use the owner event/tick scheduler",
                trigger
            ));
        }

        let epoch = owner.read_epoch()?;
        let address = block_chunk_address(position.x, position.z);
        let source_chunk = [address.chunk_x, address.chunk_z];
        if !epoch.is_chunk_loaded(source_chunk) {
            return Err(format!(
                "immediate behavior position {position:?} is outside the loaded owner snapshot"
            ));
        }
        let sampled = epoch
            .region()
            .get_block_state(position)
            .map_err(|error| {
                format!("could not sample immediate behavior at {position:?}: {error}")
            })?
            .unwrap_or_else(BlockStateKey::air);
        let actual = epoch
            .registry()
            .canonicalize(&sampled)
            .map_err(|error| format!("immediate behavior found an invalid current state: {error}"))?;
        let definition = epoch
            .registry()
            .definition(&actual.block_id)
            .ok_or_else(|| format!("{} has no canonical runtime block definition", actual.block_id))?;
        let handler = &definition.capabilities.behavior;
        if !handler.is_registerable() || !handler.supports_trigger(trigger) {
            return Err(format!(
                "{} has no registerable behavior handler for immediate trigger {:?}",
                actual.block_id, trigger
            ));
        }

        let input = build_input(&epoch, &actual)?;
        if input.position != position || input.state != actual || input.trigger != trigger {
            return Err(
                "immediate behavior input does not preserve its pinned position, state and trigger"
                    .to_owned(),
            );
        }
        let writes = evaluate_block_behavior(handler, &input)?;
        if writes.iter().any(|write| write.trigger != trigger) {
            return Err(format!(
                "immediate behavior evaluator for {} emitted a write with a different trigger",
                actual.block_id
            ));
        }
        if writes.is_empty() {
            return Ok(None);
        }
        let committed = owner.commit_behavior_writes(
            epoch.world_id(),
            epoch.world_revision(),
            epoch.owner_epoch_sequence(),
            &writes,
            ledger,
        )?;
        Ok(Some(committed))
    }

    /// Evaluate one due owner batch from a single immutable owner epoch and commit all
    /// resulting writes through the owner+ledger transaction. The caller supplies only the
    /// source-backed neighborhood/light/RNG samples that are not stored in the block state.
    ///
    /// Stale state-pinned events are acknowledged without writes. An unavailable sample,
    /// invalid input, unsupported trigger or failed owner commit leaves the whole batch queued.
    pub fn evaluate_due_batch<F>(
        &mut self,
        owner_scope: &BlockBehaviorOwnerScope,
        current_tick: u64,
        budget: usize,
        owner: &VoxelWorldOwner,
        ledger: &mut VoxelEditLedger,
        mut build_input: F,
    ) -> Result<Option<VoxelBehaviorCommitResult>, String>
    where
        F: FnMut(
            &BlockBehaviorScheduledEvent,
            &VoxelWorldEpoch,
        ) -> Result<BlockBehaviorInput, String>,
    {
        let events = self.due_batch(owner_scope, current_tick, budget)?;
        if events.is_empty() {
            return Ok(None);
        }

        let epoch = owner.read_epoch()?;
        validate_owner_scope_epoch(owner_scope, &epoch)?;
        let mut writes = Vec::new();

        for event in &events {
            let address = block_chunk_address(event.position.x, event.position.z);
            let source_chunk = [address.chunk_x, address.chunk_z];
            if !epoch.is_chunk_loaded(source_chunk) {
                return Err(format!(
                    "behavior event {} position {:?} is outside the loaded owner snapshot",
                    event.sequence, event.position
                ));
            }
            let sampled = epoch
                .region()
                .get_block_state(event.position)
                .map_err(|error| {
                    format!(
                        "could not sample behavior event {} at {:?}: {error}",
                        event.sequence, event.position
                    )
                })?
                .unwrap_or_else(BlockStateKey::air);
            let actual = epoch
                .registry()
                .canonicalize(&sampled)
                .map_err(|error| {
                    format!(
                        "behavior event {} found an invalid current state: {error}",
                        event.sequence
                    )
                })?;
            let expected = epoch
                .registry()
                .canonicalize(&event.expected_state)
                .map_err(|error| {
                    format!(
                        "behavior event {} carries an invalid expected state: {error}",
                        event.sequence
                    )
                })?;

            // The event is obsolete when a later canonical edit replaced its state. It is
            // safe to acknowledge only after every remaining event has evaluated successfully.
            if actual != expected {
                continue;
            }

            let definition = epoch
                .registry()
                .definition(&actual.block_id)
                .expect("registry canonicalization guarantees a block definition");
            if !definition.capabilities.behavior.supports_trigger(event.trigger) {
                return Err(format!(
                    "block {} does not support scheduled behavior trigger {:?}",
                    actual.block_id, event.trigger
                ));
            }

            let mut input = build_input(event, &epoch)?;
            if let Some(previous_state) = event.previous_state.as_ref() {
                let previous_state = epoch.registry().canonicalize(previous_state)
                    .map_err(|error| format!(
                        "behavior event {} carries an invalid previous state: {error}",
                        event.sequence
                    ))?;
                input.set_previous_state(previous_state);
            }
            if input.position != event.position
                || input.state != actual
                || input.trigger != event.trigger
            {
                return Err(format!(
                    "behavior input for event {} does not preserve its pinned position, canonical state and trigger",
                    event.sequence
                ));
            }
            let proposed = evaluate_block_behavior(&definition.capabilities.behavior, &input)?;
            if proposed.iter().any(|write| write.trigger != event.trigger) {
                return Err(format!(
                    "behavior evaluator for {} emitted a write with a different trigger",
                    actual.block_id
                ));
            }
            writes.extend(proposed);
        }

        self.commit_evaluated_batch(
            owner_scope,
            current_tick,
            &events,
            &writes,
            owner,
            epoch.world_id(),
            epoch.world_revision(),
            epoch.owner_epoch_sequence(),
            ledger,
        )
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Cancel pending work when an owner is unloaded, replaced, or known to have lost the event
    /// history needed to resume safely. Other world/region queues remain untouched.
    pub fn cancel_owner_scope(&mut self, owner_scope: &BlockBehaviorOwnerScope) -> usize {
        let removed = self.pending.values()
            .filter(|event| &event.owner_scope == owner_scope)
            .map(BlockBehaviorScheduledEvent::identity)
            .collect::<Vec<_>>();
        let previous_count = self.pending.len();
        self.pending.retain(|_, event| &event.owner_scope != owner_scope);
        for identity in &removed {
            self.pending_by_identity.remove(identity);
        }
        previous_count - self.pending.len()
    }

    /// Cancel pending work for a terrain-region key removed or replaced by the owner runtime.
    ///
    /// The runtime's region map has one entry per origin, so a lifecycle transition invalidates
    /// every world scope at that origin, including cross-owner requests from other regions.
    pub fn cancel_owner_region(&mut self, source_chunk_origin: [i64; 2]) -> usize {
        let removed = self.pending.values()
            .filter(|event| event.owner_scope.source_chunk_origin() == source_chunk_origin)
            .map(BlockBehaviorScheduledEvent::identity)
            .collect::<Vec<_>>();
        let previous_count = self.pending.len();
        self.pending.retain(|_, event| {
            event.owner_scope.source_chunk_origin() != source_chunk_origin
        });
        for identity in &removed {
            self.pending_by_identity.remove(identity);
        }
        previous_count - self.pending.len()
    }

    pub fn pending_count_for_owner(&self, owner_scope: &BlockBehaviorOwnerScope) -> usize {
        self.pending
            .values()
            .filter(|event| &event.owner_scope == owner_scope)
            .count()
    }

    pub fn next_due_tick(&self, owner_scope: &BlockBehaviorOwnerScope) -> Option<u64> {
        self.pending
            .values()
            .filter(|event| &event.owner_scope == owner_scope)
            .map(|event| event.due_tick)
            .min()
    }

    fn validate_batch(
        &self,
        owner_scope: &BlockBehaviorOwnerScope,
        current_tick: u64,
        events: &[BlockBehaviorScheduledEvent],
    ) -> Result<(), String> {
        if events.is_empty() {
            return Err("cannot acknowledge an empty behavior event batch".to_owned());
        }
        let mut seen = BTreeSet::new();
        let mut previous_key = None;
        for event in events {
            if &event.owner_scope != owner_scope {
                return Err(format!(
                    "behavior event {} belongs to a different world or owner region",
                    event.sequence
                ));
            }
            if !seen.insert(event.sequence) {
                return Err(format!(
                    "behavior event batch contains duplicate sequence {}",
                    event.sequence
                ));
            }
            if event.due_tick > current_tick {
                return Err(format!(
                    "behavior event {} is not due until tick {}",
                    event.sequence, event.due_tick
                ));
            }
            if previous_key.is_some_and(|key| event.key() <= key) {
                return Err("behavior event batch is not in deterministic queue order".to_owned());
            }
            if self.pending.get(&event.key()) != Some(event) {
                return Err(format!(
                    "behavior event {} is stale, altered, or no longer pending",
                    event.sequence
                ));
            }
            previous_key = Some(event.key());
        }
        Ok(())
    }

    /// Only called after validate_batch and, for writes, successful owner publication. No
    /// fallible operation remains between canonical commit and queue acknowledgement.
    fn remove_validated(&mut self, events: &[BlockBehaviorScheduledEvent]) {
        for event in events {
            self.pending.remove(&event.key());
            self.pending_by_identity.remove(&event.identity());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        BehaviorDisposition, BlockBehaviorDefinition, BlockBehaviorHandler, BlockBehaviorInput,
        NamespacedId,
    };
    use super::*;

    fn state(id: &str) -> BlockStateKey {
        BlockStateKey::simple(id).unwrap()
    }

    fn position(x: i64, y: i32, z: i64) -> BlockPosition {
        BlockPosition { x, y, z }
    }

    fn owner_scope(world_id: &str, source_chunk_origin: [i64; 2]) -> BlockBehaviorOwnerScope {
        BlockBehaviorOwnerScope::new(world_id, source_chunk_origin).unwrap()
    }

    fn owner_block_hit(
        epoch: &VoxelWorldEpoch,
        position: BlockPosition,
        face: super::super::BlockFace,
    ) -> super::super::BlockRayHit {
        let address = block_chunk_address(position.x, position.z);
        let source_chunk_coord = [address.chunk_x, address.chunk_z];
        let chunk = epoch.region().source_chunk(source_chunk_coord)
            .expect("hit source chunk must belong to its owner");
        let state = epoch.region().get_block_state(position).unwrap()
            .expect("hit source block must be present in the owner snapshot");
        super::super::BlockRayHit {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            source_chunk_coord,
            chunk_revision: chunk.chunk_revision(),
            position,
            state,
            face: Some(face),
            distance: 1.0,
            point: [
                position.x as f64 + 0.5,
                f64::from(position.y) + 0.5,
                position.z as f64 + 0.5,
            ],
            breakable: true,
            placeable: true,
        }
    }

    fn owner_event(sequence: u64) -> VoxelOwnerEpochEvent {
        use super::super::VoxelOwnerEpochChangeKind;

        VoxelOwnerEpochEvent {
            sequence,
            owner_epoch_sequence: sequence,
            kind: VoxelOwnerEpochChangeKind::ChunkPublished,
            world_id: "world".to_owned(),
            world_revision: 1,
            shape_table_revision: 1,
            absolute_rebase_origin: position(0, 0, 0),
            source_chunk_coord: None,
            chunk_revision: None,
            event_feed_sequence: sequence,
            edit_ledger_revision: None,
            fluid_ledger_revision: None,
            edited_position: None,
            previous_state: None,
            edited_state: None,
            edited_cells: Vec::new(),
        }
    }

    fn schedule_request(
        owner_scope: BlockBehaviorOwnerScope,
        due_tick: u64,
        position: BlockPosition,
        trigger: BlockBehaviorTrigger,
    ) -> BlockBehaviorScheduleRequest {
        BlockBehaviorScheduleRequest {
            owner_scope,
            due_tick,
            position,
            expected_state: state("minecraft:stone"),
            trigger,
            previous_state: None,
        }
    }

    fn owner_event_with_edit(position: BlockPosition) -> VoxelOwnerEpochEvent {
        let address = block_chunk_address(position.x, position.z);
        let mut event = owner_event(1);
        event
            .edited_cells
            .push(super::super::VoxelOwnerEpochEditedCell {
                position,
                previous_state: state("minecraft:air"),
                state: state("minecraft:stone"),
                source_chunk_coord: [address.chunk_x, address.chunk_z],
                chunk_revision: 1,
                edit_ledger_revision: 1,
                trigger: None,
            });
        event
    }

    fn neighbor_registry() -> BlockBehaviorRegistry {
        let mut registry = BlockBehaviorRegistry::default();
        registry
            .register(
                NamespacedId::parse("test:leaves").unwrap(),
                BlockBehaviorDefinition {
                    disposition: BehaviorDisposition::Implemented,
                    handler: BlockBehaviorHandler::LeafDistanceDecay {
                        distance_property: "distance".to_owned(),
                        persistent_property: "persistent".to_owned(),
                        maximum_distance: 7,
                    },
                    blockers: Vec::new(),
                },
            )
            .unwrap();
        registry
    }

    fn snapshot_registry() -> super::super::BlockStateRegistry {
        let mut registry = super::super::BlockStateRegistry::new();
        for block_id in ["minecraft:stone", "test:leaves"] {
            registry
                .register(super::super::BlockStateDefinition::full_cube(block_id).unwrap())
                .unwrap();
        }
        registry
    }

    fn snapshot_owner(
        world_id: &str,
        world_revision: u64,
        source_chunk_origin: [i64; 2],
        dimension_bounds: super::super::DimensionBounds,
        registry: super::super::BlockStateRegistry,
        unloaded_chunks: std::collections::BTreeSet<[i64; 2]>,
        state_at: Option<(BlockPosition, BlockStateKey)>,
    ) -> super::super::VoxelWorldOwner {
        const REGION_EDGE: i64 = 8;
        let mut chunks = (0..REGION_EDGE)
            .flat_map(|z| {
                (0..REGION_EDGE).map(move |x| {
                    super::super::VoxelChunk::new(
                        [source_chunk_origin[0] + x, source_chunk_origin[1] + z],
                        dimension_bounds,
                    )
                    .unwrap()
                })
            })
            .collect::<Vec<_>>();

        if let Some((position, state)) = state_at {
            let address = block_chunk_address(position.x, position.z);
            let coord = [address.chunk_x, address.chunk_z];
            let chunk = chunks
                .iter_mut()
                .find(|chunk| chunk.chunk_coord == coord)
                .expect("fixture state must belong to the owner region");
            chunk
                .set_block_state_registered(position, state, &registry)
                .unwrap();
        }

        let region = super::super::VoxelChunkRegion::new(
            [
                source_chunk_origin[0].div_euclid(REGION_EDGE),
                source_chunk_origin[1].div_euclid(REGION_EDGE),
            ],
            source_chunk_origin,
            chunks,
        )
        .unwrap();
        let shape_table = super::super::CollisionShapeTable::from_registry(&registry).unwrap();
        super::super::VoxelWorldOwner::new(
            world_id,
            world_revision,
            region,
            registry,
            shape_table,
            unloaded_chunks,
            BlockPosition {
                x: source_chunk_origin[0] * super::super::SOURCE_CHUNK_EDGE,
                y: dimension_bounds.min_y,
                z: source_chunk_origin[1] * super::super::SOURCE_CHUNK_EDGE,
            },
        )
        .unwrap()
    }

    fn leaf_state(distance: u8, persistent: bool) -> BlockStateKey {
        BlockStateKey::new(
            NamespacedId::parse("test:leaves").unwrap(),
            [
                ("distance".to_owned(), distance.to_string()),
                ("persistent".to_owned(), persistent.to_string()),
            ],
        )
        .unwrap()
    }

    fn leaf_runtime_registry() -> super::super::BlockStateRegistry {
        let mut registry = super::super::BlockStateRegistry::new();
        let mut definition =
            super::super::BlockStateDefinition::full_cube("test:leaves").unwrap();
        definition.properties.insert(
            "distance".to_owned(),
            super::super::StatePropertyDefinition::enumeration(
                (1..=7).map(|value| value.to_string()),
                Some("7".to_owned()),
            )
            .unwrap(),
        );
        definition.properties.insert(
            "persistent".to_owned(),
            super::super::StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        definition.capabilities.behavior = BlockBehaviorHandler::LeafDistanceDecay {
            distance_property: "distance".to_owned(),
            persistent_property: "persistent".to_owned(),
            maximum_distance: 7,
        };
        registry.register(definition).unwrap();
        registry
    }

    fn snapshot_owner_with_edit_ledger_revision(
        owner: super::super::VoxelWorldOwner,
        edit_ledger_revision: u64,
    ) -> super::super::VoxelWorldOwner {
        let epoch = owner.read_epoch().unwrap();
        super::super::VoxelWorldOwner::new_with_edit_ledger_revision(
            epoch.world_id().to_owned(),
            epoch.world_revision(),
            epoch.region().clone(),
            epoch.registry().clone(),
            epoch.shape_table().clone(),
            epoch.unloaded_chunks().clone(),
            epoch.absolute_rebase_origin(),
            edit_ledger_revision,
        )
        .unwrap()
    }

    fn sponge_test_owner(
        world_id: &str,
        sponge_position: BlockPosition,
        water_position: Option<BlockPosition>,
    ) -> VoxelWorldOwner {
        use super::super::{
            BlockStateDefinition, BlockStateRegistry, CollisionShapeTable, DimensionBounds,
            VoxelChunk, VoxelChunkRegion,
        };

        let mut registry = BlockStateRegistry::new();
        let mut sponge = BlockStateDefinition::full_cube("minecraft:sponge").unwrap();
        sponge.capabilities.behavior = BlockBehaviorHandler::SpongeWaterAbsorption;
        registry.register(sponge).unwrap();
        for id in ["minecraft:wet_sponge", "minecraft:water", "minecraft:stone"] {
            registry.register(BlockStateDefinition::full_cube(id).unwrap()).unwrap();
        }

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let support_position = BlockPosition {
            x: sponge_position.x,
            y: sponge_position.y,
            z: sponge_position.z.checked_sub(1).expect("test support Z is representable"),
        };
        let support_address = block_chunk_address(support_position.x, support_position.z);
        let support_chunk = chunks.iter_mut()
            .find(|chunk| chunk.chunk_coord == [support_address.chunk_x, support_address.chunk_z])
            .expect("Sponge support fixture must belong to the test owner");
        support_chunk.set_block_state_registered(
            support_position,
            state("minecraft:stone"),
            &registry,
        ).unwrap();
        let address = block_chunk_address(sponge_position.x, sponge_position.z);
        let coord = [address.chunk_x, address.chunk_z];
        chunks
            .iter_mut()
            .find(|chunk| chunk.chunk_coord == coord)
            .expect("sponge block belongs to the fixture owner")
            .set_block_state_registered(
                sponge_position,
                state("minecraft:sponge"),
                &registry,
            )
            .unwrap();

        if let Some(water_position) = water_position {
            let address = block_chunk_address(water_position.x, water_position.z);
            let coord = [address.chunk_x, address.chunk_z];
            let chunk = chunks
                .iter_mut()
                .find(|chunk| chunk.chunk_coord == coord)
                .expect("in-owner water fixture must belong to the fixture region");
            chunk
                .set_block_state_registered(
                    water_position,
                    state("minecraft:water"),
                    &registry,
                )
                .unwrap();
        }

        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        VoxelWorldOwner::new(
            world_id,
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            position(0, bounds.min_y, 0),
        )
        .unwrap()
    }

    fn sponge_event_test_owner(
        world_id: &str,
        sponge_position: BlockPosition,
        include_sponge: bool,
        water_position: Option<BlockPosition>,
    ) -> VoxelWorldOwner {
        use super::super::{
            BlockStateDefinition, BlockStateRegistry, CollisionShapeTable, DimensionBounds,
            VoxelChunk, VoxelChunkRegion,
        };

        let mut registry = BlockStateRegistry::new();
        let mut sponge = BlockStateDefinition::full_cube("minecraft:sponge").unwrap();
        sponge.capabilities.behavior = BlockBehaviorHandler::SpongeWaterAbsorption;
        registry.register(sponge).unwrap();
        for id in ["minecraft:wet_sponge", "minecraft:water", "minecraft:stone"] {
            registry.register(BlockStateDefinition::full_cube(id).unwrap()).unwrap();
        }

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let support_position = BlockPosition {
            x: sponge_position.x,
            y: sponge_position.y,
            z: sponge_position.z.checked_sub(1).expect("test support Z is representable"),
        };
        let support_address = block_chunk_address(support_position.x, support_position.z);
        let support_chunk = chunks.iter_mut()
            .find(|chunk| chunk.chunk_coord == [support_address.chunk_x, support_address.chunk_z])
            .expect("Sponge support fixture must belong to the test owner");
        support_chunk.set_block_state_registered(
            support_position,
            state("minecraft:stone"),
            &registry,
        ).unwrap();
        if include_sponge {
            let address = block_chunk_address(sponge_position.x, sponge_position.z);
            let chunk = chunks.iter_mut()
                .find(|chunk| chunk.chunk_coord == [address.chunk_x, address.chunk_z])
                .expect("Sponge fixture must belong to its test owner");
            chunk.set_block_state_registered(
                sponge_position,
                state("minecraft:sponge"),
                &registry,
            ).unwrap();
        }
        if let Some(water_position) = water_position {
            let address = block_chunk_address(water_position.x, water_position.z);
            let chunk = chunks.iter_mut()
                .find(|chunk| chunk.chunk_coord == [address.chunk_x, address.chunk_z])
                .expect("water fixture must belong to its test owner");
            chunk.set_block_state_registered(
                water_position,
                state("minecraft:water"),
                &registry,
            ).unwrap();
        }

        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        VoxelWorldOwner::new(
            world_id,
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            position(0, bounds.min_y, 0),
        ).unwrap()
    }

    fn sponge_behavior_registry() -> BlockBehaviorRegistry {
        let mut registry = BlockBehaviorRegistry::default();
        registry.register(
            NamespacedId::parse("minecraft:sponge").unwrap(),
            BlockBehaviorDefinition {
                disposition: BehaviorDisposition::Implemented,
                handler: BlockBehaviorHandler::SpongeWaterAbsorption,
                blockers: Vec::new(),
            },
        ).unwrap();
        registry
    }

    fn blocked_sponge_behavior_registry() -> BlockBehaviorRegistry {
        let mut registry = BlockBehaviorRegistry::default();
        let dependency =
            "Sponge source neighborhood and lifecycle side effects remain blocked".to_owned();
        registry.register(
            NamespacedId::parse("minecraft:sponge").unwrap(),
            BlockBehaviorDefinition {
                disposition: BehaviorDisposition::Blocked,
                handler: BlockBehaviorHandler::Blocked {
                    dependencies: vec![dependency.clone()],
                },
                blockers: vec![dependency],
            },
        ).unwrap();
        registry
    }

    fn add_immediate_sponge_samples(
        input: &mut BlockBehaviorInput,
        sponge_position: BlockPosition,
        water_position: BlockPosition,
    ) {
        let mut positions = BTreeSet::new();
        for center in [sponge_position, water_position] {
            for (dx, dy, dz) in [
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
                (-1, 0, 0),
                (1, 0, 0),
            ] {
                let sample = BlockPosition {
                    x: center.x + dx,
                    y: center.y + dy,
                    z: center.z + dz,
                };
                if sample != sponge_position {
                    positions.insert((sample.x, sample.y, sample.z));
                }
            }
        }
        for (x, y, z) in positions {
            let sample = position(x, y, z);
            if sample == water_position {
                input
                    .push_sponge_loaded_neighbor_sample(
                        sample,
                        state("minecraft:water"),
                        true,
                        None,
                        true,
                        false,
                    )
                    .unwrap();
            } else if sample.x == sponge_position.x
                && sample.y == sponge_position.y
                && sample.z == sponge_position.z - 1
            {
                input
                    .push_sponge_loaded_neighbor_sample(
                        sample,
                        state("minecraft:stone"),
                        false,
                        None,
                        false,
                        false,
                    )
                    .unwrap();
            } else {
                input
                    .push_sponge_loaded_neighbor_sample(
                        sample,
                        state("minecraft:air"),
                        false,
                        None,
                        false,
                        false,
                    )
                    .unwrap();
            }
        }
    }

    #[test]
    fn owner_placement_event_enqueues_and_commits_sponge_absorption() {
        let sponge_position = position(8, 4, 8);
        let water_position = position(9, 4, 8);
        let owner = sponge_event_test_owner(
            "sponge-owner-event-placement",
            sponge_position,
            false,
            Some(water_position),
        );
        let mut ledger = VoxelEditLedger::default();
        let initial = owner.read_epoch().unwrap();
        let support_position = position(8, 4, 7);
        let placement_hit = owner_block_hit(
            &initial,
            support_position,
            super::super::BlockFace::South,
        );
        let placement = owner.place_target_with_ledger(
            &placement_hit,
            state("minecraft:sponge"),
            &mut ledger,
            |candidate, _| candidate == sponge_position,
        ).unwrap();

        let scope = owner_scope("sponge-owner-event-placement", [0, 0]);
        let epoch = Arc::clone(&placement.epoch);
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            scope.clone(),
            Arc::clone(&epoch),
            std::iter::empty(),
        ).unwrap();
        let behaviors = sponge_behavior_registry();
        let mut cursor = BlockBehaviorOwnerEventCursor::default();
        let mut scheduler = BlockBehaviorScheduler::default();
        assert_eq!(
            cursor.ingest_owner_epoch(
                &mut scheduler,
                &scope,
                &epoch,
                epoch.owner_epoch_sequence(),
                |events, tick| derive_sponge_placement_requests_from_snapshots(
                    &scope, events, tick, &behaviors, &epoch, &snapshots,
                ),
            ).unwrap(),
            1
        );
        assert_eq!(scheduler.pending_count_for_owner(&scope), 1);
        assert_eq!(
            cursor.ingest_owner_epoch(
                &mut scheduler,
                &scope,
                &epoch,
                epoch.owner_epoch_sequence(),
                |events, tick| derive_sponge_placement_requests_from_snapshots(
                    &scope, events, tick, &behaviors, &epoch, &snapshots,
                ),
            ).unwrap(),
            0
        );

        let due = scheduler.due_batch(&scope, epoch.owner_epoch_sequence(), 4).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].trigger, BlockBehaviorTrigger::Placement);
        assert_eq!(due[0].previous_state, Some(state("minecraft:air")));
        let committed = scheduler.evaluate_due_batch(
            &scope,
            epoch.owner_epoch_sequence(),
            4,
            &owner,
            &mut ledger,
            |event, _| {
                let mut input = BlockBehaviorInput::new(
                    event.trigger,
                    event.position,
                    event.expected_state.clone(),
                );
                // This unit fixture supplies the explicit typed sample contract. Production
                // classification remains gated until BucketPickup/water-plant adapters exist.
                add_immediate_sponge_samples(&mut input, sponge_position, water_position);
                Ok(input)
            },
        ).unwrap().expect("queued Sponge placement must commit its absorption write-set");
        assert_eq!(committed.writes.len(), 2);
        let after = owner.read_epoch().unwrap();
        assert_eq!(
            after.region().get_block_state(sponge_position).unwrap(),
            Some(state("minecraft:wet_sponge"))
        );
        assert_eq!(
            after.region().get_block_state(water_position).unwrap(),
            Some(state("minecraft:air"))
        );
        assert_eq!(after.owner_epoch_sequence(), epoch.owner_epoch_sequence() + 1);
        assert_eq!(scheduler.pending_count_for_owner(&scope), 0);
        assert!(ledger.revision_for_world("sponge-owner-event-placement") >= 2);
    }

    #[test]
    fn owner_neighbor_event_enqueues_and_commits_sponge_absorption() {
        let sponge_position = position(8, 4, 8);
        let water_position = position(9, 4, 8);
        let owner = sponge_event_test_owner(
            "sponge-owner-event-neighbor",
            sponge_position,
            true,
            None,
        );
        let mut ledger = VoxelEditLedger::default();
        let initial = owner.read_epoch().unwrap();
        let water_hit = owner_block_hit(
            &initial,
            sponge_position,
            super::super::BlockFace::East,
        );
        let water_edit = owner.place_target_with_ledger(
            &water_hit,
            state("minecraft:water"),
            &mut ledger,
            |candidate, _| candidate == water_position,
        ).unwrap();

        let scope = owner_scope("sponge-owner-event-neighbor", [0, 0]);
        let epoch = Arc::clone(&water_edit.epoch);
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            scope.clone(),
            Arc::clone(&epoch),
            std::iter::empty(),
        ).unwrap();
        let behaviors = sponge_behavior_registry();
        let events = epoch.events_after(0).unwrap();
        let requests = derive_neighbor_update_requests_from_snapshots(
            &scope,
            &events,
            epoch.owner_epoch_sequence(),
            &behaviors,
            &epoch,
            &snapshots,
        ).unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].position, sponge_position);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler.schedule_batch(&requests).unwrap();
        let due = scheduler.due_batch(&scope, epoch.owner_epoch_sequence(), 4).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].trigger, BlockBehaviorTrigger::NeighborUpdate);

        let committed = scheduler.evaluate_due_batch(
            &scope,
            epoch.owner_epoch_sequence(),
            4,
            &owner,
            &mut ledger,
            |event, _| {
                let mut input = BlockBehaviorInput::new(
                    event.trigger,
                    event.position,
                    event.expected_state.clone(),
                );
                add_immediate_sponge_samples(&mut input, sponge_position, water_position);
                Ok(input)
            },
        ).unwrap().expect("queued Sponge neighbor update must commit");
        assert_eq!(committed.writes.len(), 2);
        let after = owner.read_epoch().unwrap();
        assert_eq!(
            after.region().get_block_state(sponge_position).unwrap(),
            Some(state("minecraft:wet_sponge"))
        );
        assert_eq!(
            after.region().get_block_state(water_position).unwrap(),
            Some(state("minecraft:air"))
        );
        assert_eq!(scheduler.pending_count_for_owner(&scope), 0);
    }

    #[test]
    fn unresolved_sponge_behavior_descriptor_keeps_placement_dormant() {
        let sponge_position = position(8, 4, 8);
        let owner = sponge_event_test_owner(
            "sponge-unresolved-dormant",
            sponge_position,
            false,
            None,
        );
        let mut ledger = VoxelEditLedger::default();
        let initial = owner.read_epoch().unwrap();
        let placement_hit = owner_block_hit(
            &initial,
            position(8, 4, 7),
            super::super::BlockFace::South,
        );
        let placement = owner.place_target_with_ledger(
            &placement_hit,
            state("minecraft:sponge"),
            &mut ledger,
            |candidate, _| candidate == sponge_position,
        ).unwrap();
        let scope = owner_scope("sponge-unresolved-dormant", [0, 0]);
        let epoch = Arc::clone(&placement.epoch);
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            scope.clone(),
            Arc::clone(&epoch),
            std::iter::empty(),
        ).unwrap();
        let blocked = blocked_sponge_behavior_registry();
        let requests = derive_sponge_placement_requests_from_snapshots(
            &scope,
            &epoch.events_after(0).unwrap(),
            epoch.owner_epoch_sequence(),
            &blocked,
            &epoch,
            &snapshots,
        ).unwrap();
        assert!(requests.is_empty());
    }

    #[test]
    fn sponge_neighbor_snapshot_rejects_stale_event_and_keeps_transaction_pending() {
        let sponge_position = position(8, 4, 8);
        let water_position = position(9, 4, 8);
        let owner = sponge_event_test_owner(
            "sponge-stale-neighborhood",
            sponge_position,
            true,
            Some(water_position),
        );
        let scope = owner_scope("sponge-stale-neighborhood", [0, 0]);
        let captured = owner.read_epoch().unwrap();
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            scope.clone(),
            Arc::clone(&captured),
            std::iter::empty(),
        ).unwrap();
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler.schedule_at(
            scope.clone(),
            captured.owner_epoch_sequence(),
            sponge_position,
            state("minecraft:sponge"),
            BlockBehaviorTrigger::NeighborUpdate,
        ).unwrap();

        let mut ledger = VoxelEditLedger::default();
        owner.commit_behavior_writes(
            "sponge-stale-neighborhood",
            captured.world_revision(),
            captured.owner_epoch_sequence(),
            &[BlockBehaviorWrite {
                position: water_position,
                expected_state: state("minecraft:water"),
                next_state: state("minecraft:air"),
                trigger: BlockBehaviorTrigger::NeighborUpdate,
            }],
            &mut ledger,
        ).unwrap();
        let current = owner.read_epoch().unwrap();
        assert!(snapshots.validate_current_source_epoch(&current).is_err());
        assert!(snapshots.validate_current_source_epoch(&captured).is_ok());

        let error = scheduler.evaluate_due_batch(
            &scope,
            current.owner_epoch_sequence(),
            4,
            &owner,
            &mut ledger,
            |event, fresh_epoch| {
                snapshots.validate_current_source_epoch(fresh_epoch)?;
                Ok(BlockBehaviorInput::new(
                    event.trigger,
                    event.position,
                    event.expected_state.clone(),
                ))
            },
        ).unwrap_err();
        assert!(error.contains("superseded"), "{error}");
        assert_eq!(scheduler.pending_count_for_owner(&scope), 1);
        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), current.owner_epoch_sequence());
        assert_eq!(after.edit_ledger_revision(), current.edit_ledger_revision());
    }

    #[test]
    fn scheduler_coalesces_replayed_sponge_lifecycle_requests() {
        let scope = owner_scope("sponge-scheduler-dedup", [0, 0]);
        let first = BlockBehaviorScheduleRequest {
            owner_scope: scope.clone(),
            due_tick: 7,
            position: position(3, 4, 3),
            expected_state: state("minecraft:sponge"),
            trigger: BlockBehaviorTrigger::Placement,
            previous_state: Some(state("minecraft:air")),
        };
        let mut replay = first.clone();
        replay.due_tick = 8;
        let neighbor = BlockBehaviorScheduleRequest {
            owner_scope: scope.clone(),
            due_tick: 7,
            position: position(4, 4, 3),
            expected_state: state("minecraft:sponge"),
            trigger: BlockBehaviorTrigger::NeighborUpdate,
            previous_state: None,
        };
        let mut neighbor_replay = neighbor.clone();
        neighbor_replay.due_tick = 8;
        let mut scheduler = BlockBehaviorScheduler::default();
        assert_eq!(
            scheduler.schedule_batch(&[first, replay, neighbor, neighbor_replay]).unwrap(),
            vec![1, 1, 2, 2]
        );
        assert_eq!(scheduler.pending_count_for_owner(&scope), 2);
        assert_eq!(scheduler.due_batch(&scope, 7, 4).unwrap().len(), 2);
    }

    #[test]
    fn immediate_sponge_placement_commits_absorption_through_owner_and_edit_ledger() {
        let sponge_position = position(8, 4, 8);
        let water_position = position(9, 4, 8);
        let owner = sponge_test_owner(
            "sponge-immediate-owner",
            sponge_position,
            Some(water_position),
        );
        let before = owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let scheduler = BlockBehaviorScheduler::default();

        let commit = scheduler
            .evaluate_immediate(
                &owner,
                &mut ledger,
                sponge_position,
                BlockBehaviorTrigger::Placement,
                |_, current| {
                    let mut input = BlockBehaviorInput::new(
                        BlockBehaviorTrigger::Placement,
                        sponge_position,
                        current.clone(),
                    );
                    input.set_previous_state(state("minecraft:air"));
                    add_immediate_sponge_samples(&mut input, sponge_position, water_position);
                    Ok(input)
                },
            )
            .unwrap()
            .expect("water absorption should produce a write-set");

        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), before.owner_epoch_sequence() + 1);
        assert_eq!(
            after.region().get_block_state(sponge_position).unwrap(),
            Some(state("minecraft:wet_sponge"))
        );
        assert_eq!(
            after.region().get_block_state(water_position).unwrap(),
            Some(state("minecraft:air"))
        );
        assert!(ledger.revision_for_world("sponge-immediate-owner") >= 2);
        assert_eq!(commit.owner_epoch_sequence, after.owner_epoch_sequence());
    }

    #[test]
    fn immediate_sponge_cross_owner_absorption_rejects_all_writes() {
        let sponge_position = position(127, 4, 8);
        let water_position = position(128, 4, 8);
        let owner = sponge_test_owner("sponge-cross-owner", sponge_position, None);
        let before = owner.read_epoch().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let scheduler = BlockBehaviorScheduler::default();

        let error = scheduler
            .evaluate_immediate(
                &owner,
                &mut ledger,
                sponge_position,
                BlockBehaviorTrigger::Placement,
                |_, current| {
                    let mut input = BlockBehaviorInput::new(
                        BlockBehaviorTrigger::Placement,
                        sponge_position,
                        current.clone(),
                    );
                    input.set_previous_state(state("minecraft:air"));
                    add_immediate_sponge_samples(&mut input, sponge_position, water_position);
                    Ok(input)
                },
            )
            .unwrap_err();

        let after = owner.read_epoch().unwrap();
        assert!(error.contains("outside the owner region"), "{error}");
        assert_eq!(after.owner_epoch_sequence(), before.owner_epoch_sequence());
        assert_eq!(
            after.region().get_block_state(sponge_position).unwrap(),
            Some(state("minecraft:sponge"))
        );
        assert_eq!(ledger.revision_for_world("sponge-cross-owner"), 0);
    }

    #[test]
    fn neighbor_derivation_is_sorted_deduplicated_and_routes_cross_region() {
        let source = owner_scope("world", [0, 0]);
        let mut event = owner_event_with_edit(position(127, 3, 0));
        event.edited_cells.push(
            owner_event_with_edit(position(127, 5, 0))
                .edited_cells
                .remove(0),
        );
        let events = [event];
        let registry = neighbor_registry();
        let target = position(128, 3, 0);
        let shared_neighbor = position(127, 4, 0);

        let requests =
            derive_neighbor_update_requests(&source, &events, 41, &registry, |sample_position| {
                Ok(BlockBehaviorNeighborhoodSample::Loaded(
                    if sample_position == target || sample_position == shared_neighbor {
                        state("test:leaves")
                    } else {
                        state("minecraft:air")
                    },
                ))
            })
            .unwrap();

        assert_eq!(requests.len(), 2);
        assert!(requests.iter().any(|request| request.position == target));
        assert!(
            requests
                .iter()
                .any(|request| request.position == shared_neighbor)
        );
        let cross_region = requests
            .iter()
            .find(|request| request.position == target)
            .unwrap();
        assert_eq!(cross_region.due_tick, 41);
        assert_eq!(cross_region.trigger, BlockBehaviorTrigger::NeighborUpdate);
        assert_eq!(cross_region.owner_scope, owner_scope("world", [8, 0]));
        assert_eq!(cross_region.expected_state, state("test:leaves"));
    }

    #[test]
    fn neighbor_derivation_rejects_unavailable_samples_without_inventing_air() {
        let source = owner_scope("world", [0, 0]);
        let events = [owner_event_with_edit(position(127, 3, 0))];
        let registry = neighbor_registry();

        let result = derive_neighbor_update_requests(&source, &events, 2, &registry, |_| {
            Ok(BlockBehaviorNeighborhoodSample::Unavailable)
        });

        assert!(result.is_err());
    }

    #[test]
    fn neighbor_derivation_skips_out_of_dimension_and_non_neighbor_handlers() {
        let source = owner_scope("world", [0, 0]);
        let events = [owner_event_with_edit(position(1, 0, 1))];
        let mut registry = BlockBehaviorRegistry::default();
        registry
            .register(
                NamespacedId::parse("test:gravity").unwrap(),
                BlockBehaviorDefinition {
                    disposition: BehaviorDisposition::Implemented,
                    handler: BlockBehaviorHandler::Gravity {
                        maximum_fall_distance: 64,
                    },
                    blockers: Vec::new(),
                },
            )
            .unwrap();

        let requests =
            derive_neighbor_update_requests(&source, &events, 2, &registry, |sample_position| {
                Ok(if sample_position.y < 0 {
                    BlockBehaviorNeighborhoodSample::OutsideDimension
                } else {
                    BlockBehaviorNeighborhoodSample::Loaded(state("test:gravity"))
                })
            })
            .unwrap();

        assert!(requests.is_empty());
    }

    #[test]
    fn neighbor_derivation_rejects_foreign_history_and_misassigned_source_cells() {
        let source = owner_scope("world", [0, 0]);
        let registry = neighbor_registry();

        let mut foreign_event = owner_event_with_edit(position(1, 3, 1));
        foreign_event.world_id = "other-world".to_owned();
        assert!(
            derive_neighbor_update_requests(&source, &[foreign_event], 2, &registry, |_| panic!(
                "foreign history must be rejected before sampling"
            ),)
            .is_err()
        );

        let mut malformed_event = owner_event_with_edit(position(1, 3, 1));
        malformed_event.edited_cells[0].source_chunk_coord = [8, 0];
        assert!(
            derive_neighbor_update_requests(&source, &[malformed_event], 2, &registry, |_| panic!(
                "misassigned source cell must be rejected before sampling"
            ),)
            .is_err()
        );
    }

    #[test]
    fn evaluate_due_batch_commits_leaf_neighbor_updates_atomically() {
        let at = position(1, 3, 1);
        let initial = leaf_state(7, false);
        let owner = snapshot_owner(
            "world",
            1,
            [0, 0],
            DimensionBounds::new(-64, 320).unwrap(),
            leaf_runtime_registry(),
            BTreeSet::new(),
            Some((at, initial.clone())),
        );
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                scope.clone(),
                2,
                at,
                initial,
                BlockBehaviorTrigger::NeighborUpdate,
            )
            .unwrap();
        let mut ledger = VoxelEditLedger::default();

        let committed = scheduler
            .evaluate_due_batch(
                &scope,
                2,
                8,
                &owner,
                &mut ledger,
                |event, _epoch| {
                    let mut input = BlockBehaviorInput::new(
                        event.trigger,
                        event.position,
                        event.expected_state.clone(),
                    );
                    input.leaf_neighbor_distances = vec![Some(1)];
                    Ok(input)
                },
            )
            .unwrap()
            .expect("leaf distance change must commit");

        assert_eq!(committed.writes.len(), 1);
        assert_eq!(committed.writes[0].position, at);
        assert_eq!(committed.writes[0].state.property("distance"), Some("2"));
        let epoch = owner.read_epoch().unwrap();
        assert_eq!(epoch.owner_epoch_sequence(), 1);
        assert_eq!(epoch.edit_ledger_revision(), 1);
        assert_eq!(
            epoch.region().get_block_state(at).unwrap().unwrap().property("distance"),
            Some("2")
        );
        assert_eq!(ledger.revision_for_world("world"), 1);
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn evaluate_due_batch_acknowledges_state_stale_events_without_owner_revision() {
        let at = position(1, 3, 1);
        let actual = leaf_state(6, false);
        let stale_expected = leaf_state(7, false);
        let owner = snapshot_owner(
            "world",
            1,
            [0, 0],
            DimensionBounds::new(-64, 320).unwrap(),
            leaf_runtime_registry(),
            BTreeSet::new(),
            Some((at, actual)),
        );
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                scope.clone(),
                2,
                at,
                stale_expected,
                BlockBehaviorTrigger::NeighborUpdate,
            )
            .unwrap();
        let mut ledger = VoxelEditLedger::default();
        let before = owner.read_epoch().unwrap();

        let result = scheduler
            .evaluate_due_batch(
                &scope,
                2,
                8,
                &owner,
                &mut ledger,
                |_, _| panic!("stale state events must not invoke the input resolver"),
            )
            .unwrap();

        assert!(result.is_none());
        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), before.owner_epoch_sequence());
        assert_eq!(after.edit_ledger_revision(), before.edit_ledger_revision());
        assert_eq!(ledger.revision_for_world("world"), 0);
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn evaluate_due_batch_keeps_events_when_input_does_not_match_state_pin() {
        let at = position(1, 3, 1);
        let initial = leaf_state(7, false);
        let owner = snapshot_owner(
            "world",
            1,
            [0, 0],
            DimensionBounds::new(-64, 320).unwrap(),
            leaf_runtime_registry(),
            BTreeSet::new(),
            Some((at, initial.clone())),
        );
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                scope.clone(),
                2,
                at,
                initial.clone(),
                BlockBehaviorTrigger::NeighborUpdate,
            )
            .unwrap();
        let mut ledger = VoxelEditLedger::default();

        let error = scheduler
            .evaluate_due_batch(
                &scope,
                2,
                8,
                &owner,
                &mut ledger,
                |event, _epoch| {
                    let mut input = BlockBehaviorInput::new(
                        event.trigger,
                        event.position,
                        leaf_state(6, false),
                    );
                    input.leaf_neighbor_distances = vec![Some(1)];
                    Ok(input)
                },
            )
            .unwrap_err();

        assert!(error.contains("does not preserve its pinned position"));
        assert_eq!(scheduler.pending_count(), 1);
        assert_eq!(owner.read_epoch().unwrap().owner_epoch_sequence(), 0);
        assert_eq!(ledger.revision_for_world("world"), 0);
    }

    #[test]
    fn owner_cursor_retries_neighbor_derivation_until_loaded_samples_are_available() {
        let source = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let events = [owner_event_with_edit(position(127, 3, 0))];
        let registry = neighbor_registry();
        let target = position(128, 3, 0);
        let mut cursor = BlockBehaviorOwnerEventCursor::default();
        let mut scheduler = BlockBehaviorScheduler::default();

        let unavailable = cursor.ingest_history(
            &mut scheduler,
            &source,
            9,
            "world",
            [0, 0],
            1,
            0,
            &events,
            |history, tick| {
                derive_neighbor_update_requests(&source, history, tick, &registry, |_| {
                    Ok(BlockBehaviorNeighborhoodSample::Unavailable)
                })
            },
        );
        assert!(unavailable.is_err());
        assert_eq!(cursor.last_sequence(&source), None);
        assert_eq!(scheduler.pending_count(), 0);

        let retried = cursor
            .ingest_history(
                &mut scheduler,
                &source,
                9,
                "world",
                [0, 0],
                1,
                0,
                &events,
                |history, tick| {
                    derive_neighbor_update_requests(
                        &source,
                        history,
                        tick,
                        &registry,
                        |sample_position| {
                            Ok(BlockBehaviorNeighborhoodSample::Loaded(
                                if sample_position == target {
                                    state("test:leaves")
                                } else {
                                    state("minecraft:air")
                                },
                            ))
                        },
                    )
                },
            )
            .unwrap();

        assert_eq!(retried, 1);
        assert_eq!(cursor.last_sequence(&source), Some(1));
        assert_eq!(scheduler.pending_count_for_owner(&east), 1);
        assert_eq!(
            scheduler.due_batch(&east, 9, 4).unwrap()[0].position,
            target
        );
    }

    #[test]
    fn owner_event_history_requires_exact_contiguous_epoch_coverage() {
        let events = [owner_event(1), owner_event(2)];
        assert!(validate_owner_event_history("world", 0, 2, &events).is_ok());
        assert!(validate_owner_event_history("world", 0, 3, &events).is_err());
        assert!(
            validate_owner_event_history("world", 0, 2, &[owner_event(1), owner_event(3)]).is_err()
        );
        assert!(
            validate_owner_event_history("world", 0, 2, &[owner_event(1), owner_event(1)]).is_err()
        );

        let mut foreign = owner_event(2);
        foreign.world_id = "other-world".to_owned();
        assert!(validate_owner_event_history("world", 0, 2, &[owner_event(1), foreign]).is_err());
    }

    #[test]
    fn ingestion_enqueues_cross_region_batch_before_advancing_cursor() {
        let source = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let events = [owner_event(1), owner_event(2)];
        let mut scheduler = BlockBehaviorScheduler::default();
        let mut cursor = BlockBehaviorOwnerEventCursor::default();

        let consumed = cursor
            .ingest_history(
                &mut scheduler,
                &source,
                12,
                "world",
                [0, 0],
                2,
                0,
                &events,
                |history, tick| {
                    assert_eq!(history.len(), 2);
                    assert_eq!(tick, 12);
                    Ok(vec![
                        schedule_request(
                            source.clone(),
                            tick + 1,
                            position(127, 4, 0),
                            BlockBehaviorTrigger::NeighborUpdate,
                        ),
                        schedule_request(
                            east.clone(),
                            tick + 1,
                            position(128, 4, 0),
                            BlockBehaviorTrigger::NeighborUpdate,
                        ),
                    ])
                },
            )
            .unwrap();

        assert_eq!(consumed, 2);
        assert_eq!(cursor.last_sequence(&source), Some(2));
        assert_eq!(scheduler.pending_count_for_owner(&source), 1);
        assert_eq!(scheduler.pending_count_for_owner(&east), 1);
    }

    #[test]
    fn ingestion_derivation_or_enqueue_failure_preserves_cursor_and_queue() {
        let source = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let events = [owner_event(1)];
        let mut scheduler = BlockBehaviorScheduler::default();
        let mut cursor = BlockBehaviorOwnerEventCursor::default();

        let derivation_error = cursor.ingest_history(
            &mut scheduler,
            &source,
            5,
            "world",
            [0, 0],
            1,
            0,
            &events,
            |_, _| Err("neighborhood unavailable".to_owned()),
        );
        assert!(derivation_error.is_err());
        assert_eq!(cursor.last_sequence(&source), None);
        assert_eq!(scheduler.pending_count(), 0);

        let enqueue_error = cursor.ingest_history(
            &mut scheduler,
            &source,
            5,
            "world",
            [0, 0],
            1,
            0,
            &events,
            |_, tick| {
                Ok(vec![
                    schedule_request(
                        source.clone(),
                        tick + 1,
                        position(1, 4, 0),
                        BlockBehaviorTrigger::NeighborUpdate,
                    ),
                    schedule_request(
                        east.clone(),
                        tick + 1,
                        position(128, 4, 0),
                        BlockBehaviorTrigger::Placement,
                    ),
                ])
            },
        );
        assert!(enqueue_error.is_err());
        assert_eq!(cursor.last_sequence(&source), None);
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn ingestion_rejects_wrong_target_region_and_history_gap_without_advancing() {
        let source = owner_scope("world", [0, 0]);
        let wrong = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        let mut cursor = BlockBehaviorOwnerEventCursor::default();
        let event = [owner_event(1)];

        let bad_scope = cursor.ingest_history(
            &mut scheduler,
            &source,
            2,
            "world",
            [0, 0],
            1,
            0,
            &event,
            |_, tick| {
                Ok(vec![schedule_request(
                    wrong,
                    tick + 1,
                    position(128, 4, 0),
                    BlockBehaviorTrigger::NeighborUpdate,
                )])
            },
        );
        assert!(bad_scope.is_err());
        assert_eq!(cursor.last_sequence(&source), None);
        assert_eq!(scheduler.pending_count(), 0);

        let gap = [owner_event(2)];
        let gap_result = cursor.ingest_history(
            &mut scheduler,
            &source,
            2,
            "world",
            [0, 0],
            2,
            0,
            &gap,
            |_, _| panic!("request derivation must not run for an incomplete history"),
        );
        assert!(gap_result.is_err());
        assert_eq!(cursor.last_sequence(&source), None);
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn due_batch_is_stable_bounded_and_non_destructive() {
        let scope = owner_scope("test-world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                scope.clone(),
                8,
                position(4, 2, 0),
                state("minecraft:stone"),
                BlockBehaviorTrigger::NeighborUpdate,
            )
            .unwrap();
        scheduler
            .schedule_at(
                scope.clone(),
                5,
                position(2, 3, 0),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        scheduler
            .schedule_at(
                scope.clone(),
                5,
                position(1, 3, 0),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();

        let first = scheduler.due_batch(&scope, 5, 1).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].position, position(2, 3, 0));
        assert_eq!(scheduler.pending_count(), 3);

        let all_due = scheduler.due_batch(&scope, 5, 8).unwrap();
        assert_eq!(all_due.len(), 2);
        assert!(all_due[0].sequence < all_due[1].sequence);
        assert_eq!(scheduler.next_due_tick(&scope), Some(5));
    }

    #[test]
    fn owner_scopes_isolate_due_batches_and_pending_counts() {
        let west = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let other_world = owner_scope("other-world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();

        scheduler
            .schedule_at(
                west.clone(),
                4,
                position(1, 2, 1),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        scheduler
            .schedule_at(
                east.clone(),
                3,
                position(129, 2, 1),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        scheduler
            .schedule_at(
                other_world.clone(),
                2,
                position(1, 2, 1),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();

        assert_eq!(scheduler.due_batch(&west, 4, 8).unwrap().len(), 1);
        assert_eq!(scheduler.due_batch(&east, 4, 8).unwrap().len(), 1);
        assert_eq!(scheduler.due_batch(&other_world, 4, 8).unwrap().len(), 1);
        assert_eq!(scheduler.pending_count_for_owner(&west), 1);
        assert_eq!(scheduler.pending_count(), 3);
    }

    #[test]
    fn owner_scope_requires_canonical_world_and_aligned_region_origin() {
        assert!(BlockBehaviorOwnerScope::new("", [0, 0]).is_err());
        assert!(BlockBehaviorOwnerScope::new(" world", [0, 0]).is_err());
        assert!(BlockBehaviorOwnerScope::new("world", [1, 0]).is_err());
        assert!(BlockBehaviorOwnerScope::new("world", [0, 7]).is_err());
        assert!(BlockBehaviorOwnerScope::new("world", [-8, -8]).is_ok());
    }

    #[test]
    fn delayed_tick_uses_checked_positive_delay() {
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        assert!(
            scheduler
                .schedule_after(
                    scope.clone(),
                    10,
                    0,
                    position(0, 4, 0),
                    state("minecraft:sand"),
                )
                .is_err()
        );
        assert!(
            scheduler
                .schedule_after(
                    scope.clone(),
                    u64::MAX,
                    1,
                    position(0, 4, 0),
                    state("minecraft:sand"),
                )
                .is_err()
        );
        let sequence = scheduler
            .schedule_after(
                scope.clone(),
                10,
                4,
                position(0, 4, 0),
                state("minecraft:sand"),
            )
            .unwrap();
        let due = scheduler.due_batch(&scope, 14, 1).unwrap();
        assert_eq!(due[0].sequence, sequence);
        assert_eq!(due[0].due_tick, 14);
    }

    #[test]
    fn unsupported_immediate_or_unimplemented_triggers_are_rejected() {
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        for trigger in [
            BlockBehaviorTrigger::Placement,
            BlockBehaviorTrigger::FluidUpdate,
        ] {
            assert!(
                scheduler
                    .schedule_at(
                        scope.clone(),
                        1,
                        position(0, 0, 0),
                        state("minecraft:stone"),
                        trigger,
                    )
                    .is_err()
            );
        }
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn acknowledgement_validates_the_entire_batch_before_removal() {
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                scope.clone(),
                2,
                position(0, 0, 0),
                state("minecraft:stone"),
                BlockBehaviorTrigger::NeighborUpdate,
            )
            .unwrap();
        scheduler
            .schedule_at(
                scope.clone(),
                2,
                position(1, 0, 0),
                state("minecraft:stone"),
                BlockBehaviorTrigger::NeighborUpdate,
            )
            .unwrap();
        let mut batch = scheduler.due_batch(&scope, 2, 2).unwrap();
        batch[1].expected_state = state("minecraft:dirt");
        assert!(scheduler.acknowledge_noop(&scope, 2, &batch).is_err());
        assert_eq!(scheduler.pending_count(), 2);

        let batch = scheduler.due_batch(&scope, 2, 2).unwrap();
        assert_eq!(scheduler.acknowledge_noop(&scope, 2, &batch).unwrap(), 2);
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn acknowledgement_rejects_duplicate_and_out_of_order_events() {
        let scope = owner_scope("world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                scope.clone(),
                3,
                position(0, 0, 0),
                state("minecraft:stone"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        scheduler
            .schedule_at(
                scope.clone(),
                3,
                position(1, 0, 0),
                state("minecraft:stone"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        let batch = scheduler.due_batch(&scope, 3, 2).unwrap();
        assert!(
            scheduler
                .acknowledge_noop(&scope, 3, &[batch[0].clone(), batch[0].clone()])
                .is_err()
        );
        assert!(
            scheduler
                .acknowledge_noop(&scope, 3, &[batch[1].clone(), batch[0].clone()])
                .is_err()
        );
        assert_eq!(scheduler.pending_count(), 2);
    }

    #[test]
    fn acknowledgement_rejects_cross_owner_batch_without_removing_either_event() {
        let west = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_at(
                west.clone(),
                1,
                position(0, 0, 0),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        scheduler
            .schedule_at(
                east,
                1,
                position(128, 0, 0),
                state("minecraft:sand"),
                BlockBehaviorTrigger::ScheduledTick,
            )
            .unwrap();
        let mixed = scheduler.due_batch(&west, 1, 8).unwrap();
        assert_eq!(mixed.len(), 1);
        assert!(
            scheduler
                .acknowledge_noop(&owner_scope("world", [8, 0]), 1, &mixed)
                .is_err()
        );
        assert_eq!(scheduler.pending_count(), 2);
    }

    #[test]
    fn schedule_batch_is_atomic_across_validation_and_owner_scopes() {
        let west = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        let requests = [
            BlockBehaviorScheduleRequest {
                owner_scope: west.clone(),
                due_tick: 4,
                position: position(0, 2, 0),
                expected_state: state("minecraft:sand"),
                trigger: BlockBehaviorTrigger::ScheduledTick,
                previous_state: None,
            },
            BlockBehaviorScheduleRequest {
                owner_scope: east.clone(),
                due_tick: 4,
                position: position(128, 2, 0),
                expected_state: state("minecraft:sand"),
                trigger: BlockBehaviorTrigger::Placement,
                previous_state: None,
            },
        ];
        assert!(scheduler.schedule_batch(&requests).is_err());
        assert_eq!(scheduler.pending_count(), 0);
        assert_eq!(scheduler.next_due_tick(&west), None);
        assert_eq!(scheduler.next_due_tick(&east), None);

        let valid = [
            requests[0].clone(),
            BlockBehaviorScheduleRequest {
                trigger: BlockBehaviorTrigger::NeighborUpdate,
                ..requests[1].clone()
            },
        ];
        assert_eq!(scheduler.schedule_batch(&valid).unwrap(), vec![1, 2]);
        assert_eq!(scheduler.due_batch(&west, 4, 4).unwrap().len(), 1);
        assert_eq!(scheduler.due_batch(&east, 4, 4).unwrap().len(), 1);
    }

    #[test]
    fn cancel_owner_scope_preserves_other_regions() {
        let west = owner_scope("world", [0, 0]);
        let east = owner_scope("world", [8, 0]);
        let other_world = owner_scope("other-world", [0, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        for scope in [west.clone(), east.clone(), other_world.clone()] {
            scheduler
                .schedule_at(
                    scope,
                    9,
                    position(0, 1, 0),
                    state("minecraft:stone"),
                    BlockBehaviorTrigger::NeighborUpdate,
                )
                .unwrap();
        }
        assert_eq!(scheduler.cancel_owner_scope(&west), 1);
        assert_eq!(scheduler.pending_count(), 2);
        assert_eq!(scheduler.pending_count_for_owner(&east), 1);
        assert_eq!(scheduler.pending_count_for_owner(&other_world), 1);
    }

    #[test]
    fn owner_region_lifecycle_cancels_cross_world_queues_and_forgets_all_cursors() {
        let stale = owner_scope("stale-world", [0, 0]);
        let replacement = owner_scope("replacement-world", [0, 0]);
        let retained = owner_scope("replacement-world", [8, 0]);
        let mut scheduler = BlockBehaviorScheduler::default();
        for (scope, target) in [
            (stale.clone(), position(0, 1, 0)),
            (replacement.clone(), position(1, 1, 0)),
            (retained.clone(), position(128, 1, 0)),
        ] {
            scheduler
                .schedule_at(
                    scope,
                    4,
                    target,
                    state("minecraft:stone"),
                    BlockBehaviorTrigger::NeighborUpdate,
                )
                .unwrap();
        }

        let mut cursor = BlockBehaviorOwnerEventCursor::default();
        cursor.last_sequence_by_owner.insert(stale.clone(), 7);
        cursor.last_sequence_by_owner.insert(retained.clone(), 3);

        assert_eq!(cursor.forget_owner_region(&mut scheduler, [0, 0]), 2);
        assert_eq!(cursor.last_sequence(&stale), None);
        assert_eq!(cursor.last_sequence(&replacement), None);
        assert_eq!(cursor.last_sequence(&retained), Some(3));
        assert_eq!(scheduler.pending_count(), 1);
        assert_eq!(scheduler.pending_count_for_owner(&stale), 0);
        assert_eq!(scheduler.pending_count_for_owner(&replacement), 0);
        assert_eq!(scheduler.pending_count_for_owner(&retained), 1);
    }

    #[test]
    fn handlers_declare_only_their_supported_queued_triggers() {
        use super::super::behavior::BlockBehaviorHandler;

        let gravity = BlockBehaviorHandler::Gravity {
            maximum_fall_distance: 64,
        };
        assert!(gravity.supports_trigger(BlockBehaviorTrigger::ScheduledTick));
        assert!(!gravity.supports_trigger(BlockBehaviorTrigger::NeighborUpdate));

        let leaves = BlockBehaviorHandler::LeafDistanceDecay {
            distance_property: "distance".to_owned(),
            persistent_property: "persistent".to_owned(),
            maximum_distance: 7,
        };
        assert!(leaves.supports_trigger(BlockBehaviorTrigger::NeighborUpdate));
        assert!(!leaves.supports_trigger(BlockBehaviorTrigger::ScheduledTick));

        let blocked = BlockBehaviorHandler::Blocked {
            dependencies: vec!["source lifecycle".to_owned()],
        };
        assert!(!blocked.supports_trigger(BlockBehaviorTrigger::NeighborUpdate));
        assert!(!blocked.supports_trigger(BlockBehaviorTrigger::RandomTick));
    }

    #[test]
    fn coherent_snapshot_set_samples_loaded_states_air_and_vertical_exterior() {
        let bounds = super::super::DimensionBounds::new(-64, 320).unwrap();
        let registry = snapshot_registry();
        let source_owner = snapshot_owner(
            "world",
            7,
            [0, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            Some((position(127, 3, 0), state("minecraft:stone"))),
        );
        let east_owner = snapshot_owner(
            "world",
            7,
            [8, 0],
            bounds,
            registry,
            std::collections::BTreeSet::new(),
            Some((position(128, 3, 0), state("test:leaves"))),
        );
        let source_epoch = source_owner.read_epoch().unwrap();
        let east_epoch = east_owner.read_epoch().unwrap();
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            owner_scope("world", [0, 0]),
            std::sync::Arc::clone(&source_epoch),
            [east_epoch],
        )
        .unwrap();

        assert_eq!(
            snapshots.sample_neighborhood(position(127, 3, 0)).unwrap(),
            BlockBehaviorNeighborhoodSample::Loaded(state("minecraft:stone"))
        );
        assert_eq!(
            snapshots.sample_neighborhood(position(128, 3, 0)).unwrap(),
            BlockBehaviorNeighborhoodSample::Loaded(state("test:leaves"))
        );
        assert_eq!(
            snapshots.sample_neighborhood(position(129, 32, 0)).unwrap(),
            BlockBehaviorNeighborhoodSample::Loaded(state("minecraft:air"))
        );
        assert_eq!(
            snapshots
                .sample_neighborhood(position(128, 320, 0))
                .unwrap(),
            BlockBehaviorNeighborhoodSample::OutsideDimension
        );
        assert_eq!(
            snapshots.sample_neighborhood(position(-1, 3, 0)).unwrap(),
            BlockBehaviorNeighborhoodSample::Unavailable
        );
    }

    #[test]
    fn snapshot_set_rejects_mixed_world_revision_dimension_registry_and_diagonal_owners() {
        let bounds = super::super::DimensionBounds::new(-64, 320).unwrap();
        let registry = snapshot_registry();
        let source_owner = snapshot_owner(
            "world",
            7,
            [0, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            None,
        );
        let source_epoch = source_owner.read_epoch().unwrap();
        let scope = owner_scope("world", [0, 0]);

        let wrong_revision = snapshot_owner(
            "world",
            8,
            [8, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            None,
        )
        .read_epoch()
        .unwrap();
        assert!(
            BlockBehaviorNeighborhoodSnapshotSet::new(
                scope.clone(),
                std::sync::Arc::clone(&source_epoch),
                [wrong_revision],
            )
            .is_err()
        );

        let wrong_ledger_revision = snapshot_owner_with_edit_ledger_revision(
            snapshot_owner(
                "world",
                7,
                [8, 0],
                bounds,
                registry.clone(),
                std::collections::BTreeSet::new(),
                None,
            ),
            1,
        )
        .read_epoch()
        .unwrap();
        assert!(
            BlockBehaviorNeighborhoodSnapshotSet::new(
                scope.clone(),
                std::sync::Arc::clone(&source_epoch),
                [wrong_ledger_revision],
            )
            .is_err(),
            "owner snapshots from different per-world edit-ledger revisions are not coherent"
        );

        let wrong_world = snapshot_owner(
            "other-world",
            7,
            [8, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            None,
        )
        .read_epoch()
        .unwrap();
        assert!(
            BlockBehaviorNeighborhoodSnapshotSet::new(
                scope.clone(),
                std::sync::Arc::clone(&source_epoch),
                [wrong_world],
            )
            .is_err()
        );

        let wrong_dimension = snapshot_owner(
            "world",
            7,
            [8, 0],
            super::super::DimensionBounds::new(-60, 320).unwrap(),
            registry.clone(),
            std::collections::BTreeSet::new(),
            None,
        )
        .read_epoch()
        .unwrap();
        assert!(
            BlockBehaviorNeighborhoodSnapshotSet::new(
                scope.clone(),
                std::sync::Arc::clone(&source_epoch),
                [wrong_dimension],
            )
            .is_err()
        );

        let wrong_registry = snapshot_owner(
            "world",
            7,
            [8, 0],
            bounds,
            super::super::BlockStateRegistry::new(),
            std::collections::BTreeSet::new(),
            None,
        )
        .read_epoch()
        .unwrap();
        assert!(
            BlockBehaviorNeighborhoodSnapshotSet::new(
                scope.clone(),
                std::sync::Arc::clone(&source_epoch),
                [wrong_registry],
            )
            .is_err()
        );

        let diagonal = snapshot_owner(
            "world",
            7,
            [8, 8],
            bounds,
            registry,
            std::collections::BTreeSet::new(),
            None,
        )
        .read_epoch()
        .unwrap();
        assert!(
            BlockBehaviorNeighborhoodSnapshotSet::new(scope, source_epoch, [diagonal],).is_err()
        );
    }

    #[test]
    fn snapshot_set_treats_absent_and_unloaded_cardinal_owners_as_unavailable() {
        let bounds = super::super::DimensionBounds::new(-64, 320).unwrap();
        let registry = snapshot_registry();
        let source_owner = snapshot_owner(
            "world",
            7,
            [0, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            None,
        );
        let source_epoch = source_owner.read_epoch().unwrap();
        let missing_neighbour_set = BlockBehaviorNeighborhoodSnapshotSet::new(
            owner_scope("world", [0, 0]),
            std::sync::Arc::clone(&source_epoch),
            [],
        )
        .unwrap();
        assert_eq!(
            missing_neighbour_set
                .sample_neighborhood(position(128, 3, 0))
                .unwrap(),
            BlockBehaviorNeighborhoodSample::Unavailable
        );

        let unloaded_owner = snapshot_owner(
            "world",
            7,
            [8, 0],
            bounds,
            registry,
            std::collections::BTreeSet::from([[8, 0]]),
            None,
        );
        let unloaded_set = BlockBehaviorNeighborhoodSnapshotSet::new(
            owner_scope("world", [0, 0]),
            source_epoch,
            [unloaded_owner.read_epoch().unwrap()],
        )
        .unwrap();
        assert_eq!(
            unloaded_set
                .sample_neighborhood(position(128, 3, 0))
                .unwrap(),
            BlockBehaviorNeighborhoodSample::Unavailable
        );
    }

    #[test]
    fn snapshot_derived_neighbor_requests_use_registry_canonical_loaded_samples() {
        let bounds = super::super::DimensionBounds::new(-64, 320).unwrap();
        let registry = snapshot_registry();
        let source_owner = snapshot_owner(
            "world",
            7,
            [0, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            Some((position(127, 3, 0), state("minecraft:stone"))),
        );
        let east_owner = snapshot_owner(
            "world",
            7,
            [8, 0],
            bounds,
            registry.clone(),
            std::collections::BTreeSet::new(),
            Some((position(128, 3, 0), state("test:leaves"))),
        );
        let southern_owner = snapshot_owner(
            "world",
            7,
            [0, -8],
            bounds,
            registry,
            std::collections::BTreeSet::new(),
            None,
        );
        let source_epoch = source_owner.read_epoch().unwrap();
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            owner_scope("world", [0, 0]),
            std::sync::Arc::clone(&source_epoch),
            [
                east_owner.read_epoch().unwrap(),
                southern_owner.read_epoch().unwrap(),
            ],
        )
        .unwrap();
        let source_scope = owner_scope("world", [0, 0]);
        let events = [owner_event_with_edit(position(127, 3, 0))];

        let requests = derive_neighbor_update_requests_from_snapshots(
            &source_scope,
            &events,
            41,
            &neighbor_registry(),
            &source_epoch,
            &snapshots,
        )
        .unwrap();

        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].position, position(128, 3, 0));
        assert_eq!(requests[0].expected_state, state("test:leaves"));
        assert_eq!(requests[0].owner_scope, owner_scope("world", [8, 0]));
        assert_eq!(requests[0].due_tick, 41);
    }

    #[test]
    fn unresolved_flower_owner_event_uses_canonical_dirt_tag_without_runtime_admission() {
        use std::{collections::BTreeSet, fs, path::PathBuf, sync::Arc};

        use crate::voxel::{
            BlockBehaviorDefinition, BlockBehaviorHandler, BlockBehaviorInput,
            BlockBehaviorRegistry, BlockFace, BlockRayHit, BlockStateDefinition,
            BlockStateRegistry, BlockSupportRule, CollisionShapeTable, DimensionBounds, VoxelChunk,
            VoxelChunkRegion, evaluate_block_behavior,
        };

        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let data_root = project_root.join("data");
        let catalogue_source = fs::read_to_string(data_root.join("voxel_block_catalogue.json"))
            .expect("canonical voxel catalogue must be readable");
        let catalogue: serde_json::Value = serde_json::from_str(&catalogue_source)
            .expect("canonical voxel catalogue must remain valid JSON");
        let candidate_source = fs::read_to_string(data_root.join("voxel_block_candidates.json"))
            .expect("flower candidate supplement must be readable");
        let candidates: serde_json::Value = serde_json::from_str(&candidate_source)
            .expect("flower candidate supplement must remain valid JSON");
        let tag_source = fs::read_to_string(data_root.join("voxel_block_tags.json"))
            .expect("pinned block-tag manifest must be readable");
        let tag_manifest: serde_json::Value = serde_json::from_str(&tag_source)
            .expect("pinned block-tag manifest must remain valid JSON");

        let dirt_entry = catalogue["entries"]
            .as_array()
            .expect("canonical catalogue must contain entries")
            .iter()
            .find(|entry| entry["block_id"] == "minecraft:dirt")
            .expect("canonical Dirt identity must exist");
        let flower_entry = candidates["entries"]
            .as_array()
            .expect("candidate supplement must contain entries")
            .iter()
            .find(|entry| entry["block_id"] == "minecraft:dandelion")
            .expect("unresolved Dandelion candidate must exist");
        assert_eq!(dirt_entry["status"], "unresolved");
        assert_eq!(flower_entry["status"], "unresolved");

        let dirt_id = NamespacedId::parse("minecraft:dirt").unwrap();
        let flower_id = NamespacedId::parse("minecraft:dandelion").unwrap();
        let dirt_definition: BlockStateDefinition =
            serde_json::from_value(dirt_entry["definition"].clone())
                .expect("canonical Dirt descriptor must deserialize");
        let flower_definition: BlockStateDefinition =
            serde_json::from_value(flower_entry["definition"].clone())
                .expect("unresolved Dandelion descriptor must deserialize");
        let flower_behavior: BlockBehaviorDefinition =
            serde_json::from_value(flower_entry["behavior_definition"].clone())
                .expect("unresolved Dandelion behavior definition must deserialize");

        let dirt_tag = tag_manifest["tags"]
            .as_array()
            .expect("pinned tag manifest must contain tags")
            .iter()
            .find(|entry| entry["tag_id"] == "minecraft:dirt")
            .expect("pinned Minecraft dirt tag must exist");
        assert_eq!(
            dirt_tag["source"]["repository"],
            "InventivetalentDev/minecraft-assets"
        );
        assert_eq!(dirt_tag["source"]["ref"], "1.19.2");
        assert_eq!(
            dirt_tag["source"]["path"],
            "data/minecraft/tags/blocks/dirt.json"
        );
        assert_eq!(
            dirt_tag["source"]["git_blob_sha1"],
            "a75db4a093fb1a08e190c879218a74a451707851"
        );
        let dirt_members = dirt_tag["members"]
            .as_array()
            .expect("pinned Dirt tag must contain its source members")
            .iter()
            .map(|member| {
                NamespacedId::parse(
                    member
                        .as_str()
                        .expect("pinned block tag members must be strings"),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .expect("pinned Dirt tag members must use canonical namespaced IDs");

        assert_eq!(
            flower_definition.capabilities.support,
            BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::BlockTag {
                        tag: dirt_id.clone()
                    },
                    BlockSupportRule::BlockIds {
                        ids: vec![NamespacedId::parse("minecraft:farmland").unwrap()],
                    },
                ],
            },
            "the unresolved flower must retain the canonical dirt-tag OR farmland support rule"
        );
        let mut behavior_registry = BlockBehaviorRegistry::default();
        behavior_registry
            .register(flower_id.clone(), flower_behavior)
            .expect(
                "the candidate PlantSupport definition must be registerable in the isolated test",
            );
        let behavior = behavior_registry
            .registerable_definition(&flower_id)
            .expect("the unresolved flower PlantSupport handler must be available to this test");
        let support_rule = match &behavior.handler {
            BlockBehaviorHandler::PlantSupport { support } => support,
            other => panic!("Dandelion must use typed PlantSupport behavior, got {other:?}"),
        };
        assert_eq!(support_rule, &flower_definition.capabilities.support);

        // This registry exists only inside the test. The canonical candidate statuses remain
        // unresolved; no production registry or VoxelTerrain world recipe is modified.
        let mut registry = BlockStateRegistry::new();
        registry
            .register_block_tag(dirt_id.clone(), dirt_members)
            .expect("pinned Dirt tag membership must register in the isolated test registry");
        assert!(
            registry.block_tag_contains(&dirt_id, &dirt_id).unwrap(),
            "the pinned Dirt tag must include minecraft:dirt"
        );
        assert!(
            registry.definition(&dirt_id).is_none() && registry.definition(&flower_id).is_none(),
            "the test registry must begin without candidate state admission"
        );
        registry
            .register(dirt_definition)
            .expect("canonical unresolved Dirt descriptor must validate in the test registry");
        registry
            .register(flower_definition)
            .expect("unresolved Dandelion descriptor must validate in the test registry");

        let dimension = DimensionBounds::new(-64, 320).unwrap();
        let dirt_position = position(8, 0, 8);
        let flower_position = position(8, 1, 8);
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], dimension).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(dirt_position, state("minecraft:dirt"), &registry)
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new(
            "canonical-dirt-flower-test",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            position(8, 0, 8),
        )
        .unwrap();
        let initial_epoch = owner.read_epoch().unwrap();
        let initial_support = initial_epoch
            .region()
            .get_block_state(dirt_position)
            .expect("initial canonical Dirt support cell must be readable")
            .expect("initial canonical Dirt support state must be present");
        let initial_support = initial_epoch
            .registry()
            .canonicalize(&initial_support)
            .expect("initial Dirt support state must be canonical");
        let initial_support_definition = initial_epoch
            .registry()
            .definition(&initial_support.block_id)
            .expect("canonical Dirt definition must be registered in the isolated owner");
        assert!(
            support_rule
                .is_satisfied_by(
                    &initial_support,
                    initial_support_definition,
                    initial_epoch.registry(),
                )
                .expect("the exact unresolved flower support rule must accept canonical Dirt"),
            "pinned minecraft:dirt tag membership must satisfy Dandelion support before the break"
        );
        let source_chunk = initial_epoch
            .region()
            .source_chunk([0, 0])
            .expect("Dirt must belong to the source chunk");

        let dirt_hit = BlockRayHit {
            world_id: initial_epoch.world_id().to_owned(),
            world_revision: initial_epoch.world_revision(),
            owner_epoch_sequence: initial_epoch.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source_chunk.chunk_revision(),
            position: dirt_position,
            state: state("minecraft:dirt"),
            face: Some(BlockFace::Up),
            distance: 1.0,
            point: [8.5, 0.0, 8.5],
            breakable: true,
            placeable: true,
        };
        let mut ledger = VoxelEditLedger::default();
        let flower_placement = owner
            .place_target_with_ledger(
                &dirt_hit,
                state("minecraft:dandelion"),
                &mut ledger,
                |position, _| position == flower_position,
            )
            .expect("canonical Dirt-tag membership must allow real Dandelion placement");
        assert_eq!(flower_placement.position, flower_position);
        assert_eq!(flower_placement.previous_state, BlockStateKey::air());
        assert_eq!(flower_placement.state, state("minecraft:dandelion"));
        assert_eq!(flower_placement.edit_ledger_revision, 1);

        let placed_epoch = flower_placement.epoch;
        assert_eq!(
            placed_epoch
                .region()
                .get_block_state(flower_position)
                .unwrap(),
            Some(state("minecraft:dandelion")),
            "the owner transaction must publish the placed unresolved flower state"
        );
        let placed_source_chunk = placed_epoch
            .region()
            .source_chunk([0, 0])
            .expect("the placed flower must remain in the Dirt source chunk");
        let break_hit = BlockRayHit {
            world_id: placed_epoch.world_id().to_owned(),
            world_revision: placed_epoch.world_revision(),
            owner_epoch_sequence: placed_epoch.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: placed_source_chunk.chunk_revision(),
            position: dirt_position,
            state: state("minecraft:dirt"),
            face: Some(BlockFace::Up),
            distance: 1.0,
            point: [8.5, 0.0, 8.5],
            breakable: true,
            placeable: true,
        };
        let dirt_break = owner
            .break_target_with_ledger(&break_hit, &mut ledger)
            .expect("canonical Dirt break must commit through owner and edit ledger");
        assert_eq!(dirt_break.state, BlockStateKey::air());
        assert_eq!(dirt_break.edit_ledger_revision, 2);

        let post_break_epoch = dirt_break.epoch;
        let owner_events = post_break_epoch
            .events_after(placed_epoch.owner_epoch_sequence())
            .expect("Dirt break must remain in owner event history");
        assert_eq!(owner_events.len(), 1);
        assert_eq!(owner_events[0].edited_cells.len(), 1);
        assert_eq!(
            owner_events[0].edited_cells[0].previous_state,
            state("minecraft:dirt")
        );
        assert_eq!(owner_events[0].edited_cells[0].state, BlockStateKey::air());

        let scope = owner_scope("canonical-dirt-flower-test", [0, 0]);
        let snapshots = BlockBehaviorNeighborhoodSnapshotSet::new(
            scope.clone(),
            Arc::clone(&post_break_epoch),
            [],
        )
        .unwrap();
        let requests = derive_neighbor_update_requests_from_snapshots(
            &scope,
            &owner_events,
            17,
            &behavior_registry,
            &post_break_epoch,
            &snapshots,
        )
        .expect("the canonical owner snapshot must derive flower neighbor work after Dirt removal");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].position, flower_position);
        assert_eq!(requests[0].expected_state, state("minecraft:dandelion"));
        assert_eq!(requests[0].trigger, BlockBehaviorTrigger::NeighborUpdate);

        let mut scheduler = BlockBehaviorScheduler::default();
        scheduler
            .schedule_batch(&requests)
            .expect("the flower neighbor event must enqueue as one bounded batch");
        let due = scheduler
            .due_batch(&scope, 17, MAX_BLOCK_BEHAVIOR_EVENTS_PER_STEP)
            .unwrap();
        assert_eq!(due.len(), 1);

        let current_support = post_break_epoch
            .region()
            .get_block_state(dirt_position)
            .expect("current Dirt support cell must be readable")
            .unwrap_or_else(BlockStateKey::air);
        let current_support = post_break_epoch
            .registry()
            .canonicalize(&current_support)
            .unwrap();
        let support_definition = post_break_epoch
            .registry()
            .definition(&current_support.block_id)
            .expect("canonical air support sample must have a registered definition");
        let support_satisfied = support_rule
            .is_satisfied_by(
                &current_support,
                support_definition,
                post_break_epoch.registry(),
            )
            .expect("pinned Dirt-tag OR farmland predicate must resolve on the current sample");
        assert!(!support_satisfied, "air must not satisfy flower support");

        let mut input = BlockBehaviorInput::new(
            due[0].trigger,
            due[0].position,
            due[0].expected_state.clone(),
        );
        input.support_satisfied = Some(support_satisfied);
        let writes = evaluate_block_behavior(&behavior.handler, &input)
            .expect("the unresolved Dandelion PlantSupport handler must evaluate");
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].position, flower_position);
        assert_eq!(writes[0].expected_state, state("minecraft:dandelion"));
        assert_eq!(writes[0].next_state, BlockStateKey::air());

        let committed = scheduler
            .commit_evaluated_batch(
                &scope,
                17,
                &due,
                &writes,
                &owner,
                post_break_epoch.world_id(),
                post_break_epoch.world_revision(),
                post_break_epoch.owner_epoch_sequence(),
                &mut ledger,
            )
            .expect("the flower removal must commit with the owner and ledger");
        let committed =
            committed.expect("the negative support sample must produce one owner write");
        assert_eq!(committed.writes.len(), 1);
        assert_eq!(scheduler.pending_count(), 0);
        assert_eq!(ledger.revision_for_world("canonical-dirt-flower-test"), 3);
        let final_epoch = owner.read_epoch().unwrap();
        assert_eq!(
            final_epoch
                .region()
                .get_block_state(flower_position)
                .unwrap(),
            Some(BlockStateKey::air()),
            "the unresolved flower fixture must be removed by the real owner-event path"
        );
        assert_eq!(dirt_entry["status"], "unresolved");
        assert_eq!(flower_entry["status"], "unresolved");
    }

    #[test]
    fn snapshot_derivation_rejects_a_replaced_source_owner_epoch() {
        let bounds = super::super::DimensionBounds::new(-64, 320).unwrap();
        let owner = snapshot_owner(
            "world",
            7,
            [0, 0],
            bounds,
            snapshot_registry(),
            std::collections::BTreeSet::new(),
            None,
        );
        let stale_epoch = owner.read_epoch().unwrap();
        let unchanged_chunk = stale_epoch.region().source_chunk([0, 0]).unwrap().clone();
        owner.publish_chunk(unchanged_chunk, 7).unwrap();
        let current_epoch = owner.read_epoch().unwrap();
        assert_eq!(stale_epoch.world_revision(), current_epoch.world_revision());
        assert_ne!(
            stale_epoch.owner_epoch_sequence(),
            current_epoch.owner_epoch_sequence()
        );

        let source_scope = owner_scope("world", [0, 0]);
        let snapshots =
            BlockBehaviorNeighborhoodSnapshotSet::new(source_scope.clone(), current_epoch, [])
                .unwrap();
        assert!(
            derive_neighbor_update_requests_from_snapshots(
                &source_scope,
                &[],
                1,
                &neighbor_registry(),
                &stale_epoch,
                &snapshots,
            )
            .is_err()
        );
    }
}
