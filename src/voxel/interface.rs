use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bevy::prelude::Resource;

use super::{
    BlockCapabilities, BlockPosition, BlockStateKey, BlockStateRegistry, CollisionShape,
    DimensionBounds, SelectionShape, VoxelAccessError, VoxelBehaviorCommitResult, VoxelChunk,
    VoxelEditCommitResult, block_chunk_address, section_address,
};

pub const VOXEL_COLLISION_INTERFACE_VERSION: u32 = 3;
const MAX_RETAINED_CHUNK_NOTICES: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct VoxelBlockSample {
    pub interface_version: u32,
    pub world_id: String,
    pub world_revision: u64,
    pub chunk_revision: u64,
    pub owner_epoch_sequence: Option<u64>,
    pub edit_ledger_revision: Option<u64>,
    pub absolute_position: BlockPosition,
    pub source_chunk_coord: [i64; 2],
    pub section_y: i32,
    pub dimension_bounds: DimensionBounds,
    pub state: BlockStateKey,
    pub capabilities: BlockCapabilities,
    pub collision_shape: CollisionShape,
    pub selection_shape: SelectionShape,
}

/// Read-only view for Agent 2's source collision adapter. The borrowed chunk and registry cannot
/// be mutated through this interface; every sample carries enough absolute/revision context to
/// be cached or invalidated safely by the solver owner.
pub struct VoxelChunkReadView<'a> {
    world_id: &'a str,
    world_revision: u64,
    owner_epoch_sequence: Option<u64>,
    edit_ledger_revision: Option<u64>,
    chunk: &'a VoxelChunk,
    registry: &'a BlockStateRegistry,
}

impl<'a> VoxelChunkReadView<'a> {
    pub fn new(
        world_id: &'a str,
        world_revision: u64,
        chunk: &'a VoxelChunk,
        registry: &'a BlockStateRegistry,
    ) -> Result<Self, String> {
        if world_id.trim().is_empty() {
            return Err("voxel collision read views require a non-empty world identity".to_owned());
        }
        chunk.validate_with_registry(registry)?;
        Ok(Self::from_validated_snapshot(
            world_id,
            world_revision,
            None,
            None,
            chunk,
            registry,
        ))
    }

    fn from_validated_snapshot(
        world_id: &'a str,
        world_revision: u64,
        owner_epoch_sequence: Option<u64>,
        edit_ledger_revision: Option<u64>,
        chunk: &'a VoxelChunk,
        registry: &'a BlockStateRegistry,
    ) -> Self {
        Self {
            world_id,
            world_revision,
            owner_epoch_sequence,
            edit_ledger_revision,
            chunk,
            registry,
        }
    }

    pub fn interface_version(&self) -> u32 {
        VOXEL_COLLISION_INTERFACE_VERSION
    }

    pub fn world_id(&self) -> &str {
        self.world_id
    }

    pub fn world_revision(&self) -> u64 {
        self.world_revision
    }

    pub fn chunk_revision(&self) -> u64 {
        self.chunk.chunk_revision()
    }

    pub fn source_chunk_coord(&self) -> [i64; 2] {
        self.chunk.chunk_coord
    }

    pub fn dimension_bounds(&self) -> DimensionBounds {
        self.chunk.dimension_bounds
    }

    pub fn sample(
        &self,
        absolute_position: BlockPosition,
    ) -> Result<VoxelBlockSample, VoxelAccessError> {
        let address = block_chunk_address(absolute_position.x, absolute_position.z);
        let source_chunk_coord = [address.chunk_x, address.chunk_z];
        if source_chunk_coord != self.chunk.chunk_coord {
            return Err(VoxelAccessError::WrongChunk {
                expected: self.chunk.chunk_coord,
                actual: source_chunk_coord,
                position: [absolute_position.x, absolute_position.z],
            });
        }

        let state = self.chunk.get_block_state(absolute_position)?;
        let state = self
            .registry
            .canonicalize(&state)
            .map_err(VoxelAccessError::InvalidSection)?;
        let definition = self
            .registry
            .definition(&state.block_id)
            .expect("registry canonicalization guarantees a definition");
        let capabilities = definition.capabilities.clone();
        let (section_y, _) = section_address(absolute_position.y);

        Ok(VoxelBlockSample {
            interface_version: VOXEL_COLLISION_INTERFACE_VERSION,
            world_id: self.world_id.to_owned(),
            world_revision: self.world_revision,
            chunk_revision: self.chunk.chunk_revision(),
            owner_epoch_sequence: self.owner_epoch_sequence,
            edit_ledger_revision: self.edit_ledger_revision,
            absolute_position,
            source_chunk_coord,
            section_y,
            dimension_bounds: self.chunk.dimension_bounds,
            collision_shape: capabilities.collision_for_state(&state).clone(),
            selection_shape: capabilities.selection_for_state(&state).clone(),
            capabilities,
            state,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoxelChunkLifecycleKind {
    Loaded,
    Revised,
    Unloaded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelChunkLifecycleNotice {
    pub interface_version: u32,
    pub sequence: u64,
    pub kind: VoxelChunkLifecycleKind,
    pub world_id: String,
    pub world_revision: u64,
    pub chunk_revision: u64,
    pub source_chunk_coord: [i64; 2],
    pub dimension_bounds: DimensionBounds,
    pub owner_epoch_sequence: Option<u64>,
    pub edit_ledger_revision: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoxelChunkNoticeBatch {
    /// True when the requested cursor predates retained notices. The consumer must resnapshot.
    pub resync_required: bool,
    pub oldest_retained_sequence: u64,
    pub latest_sequence: u64,
    pub notices: Vec<VoxelChunkLifecycleNotice>,
}

/// Bevy resource carrying loaded/revised/unloaded source-chunk notifications. Readers retain a
/// sequence cursor and call events_after(); this avoids sharing mutable voxel state with solvers.
#[derive(Clone, Resource, Debug, Default)]
pub struct VoxelChunkEventFeed {
    next_sequence: u64,
    notices: VecDeque<VoxelChunkLifecycleNotice>,
}

impl VoxelChunkEventFeed {
    pub fn latest_sequence(&self) -> u64 {
        self.next_sequence
    }

    pub(crate) fn ensure_next_sequence_available(&self) -> Result<(), String> {
        self.ensure_additional_sequences_available(1)
    }

    pub(crate) fn ensure_additional_sequences_available(
        &self,
        additional: usize,
    ) -> Result<(), String> {
        let additional = u64::try_from(additional)
            .map_err(|_| "voxel lifecycle event batch is too large".to_owned())?;
        self.next_sequence
            .checked_add(additional)
            .map(|_| ())
            .ok_or_else(|| "voxel lifecycle event sequence exhausted".to_owned())
    }

    pub fn events_after(&self, sequence: u64) -> VoxelChunkNoticeBatch {
        let oldest_retained_sequence = self
            .notices
            .front()
            .map_or(self.next_sequence.saturating_add(1), |notice| {
                notice.sequence
            });
        let resync_required =
            sequence.saturating_add(1) < oldest_retained_sequence && sequence < self.next_sequence;
        VoxelChunkNoticeBatch {
            resync_required,
            oldest_retained_sequence,
            latest_sequence: self.next_sequence,
            notices: self
                .notices
                .iter()
                .filter(|notice| notice.sequence > sequence)
                .cloned()
                .collect(),
        }
    }

    pub(crate) fn publish_loaded(
        &mut self,
        world_id: &str,
        world_revision: u64,
        chunk: &VoxelChunk,
    ) {
        self.publish(
            VoxelChunkLifecycleKind::Loaded,
            world_id,
            world_revision,
            chunk,
        );
    }

    pub(crate) fn publish_revised(
        &mut self,
        world_id: &str,
        world_revision: u64,
        chunk: &VoxelChunk,
    ) {
        self.publish(
            VoxelChunkLifecycleKind::Revised,
            world_id,
            world_revision,
            chunk,
        );
    }

    pub(crate) fn publish_unloaded(
        &mut self,
        world_id: &str,
        world_revision: u64,
        chunk: &VoxelChunk,
    ) {
        self.publish(
            VoxelChunkLifecycleKind::Unloaded,
            world_id,
            world_revision,
            chunk,
        );
    }

    pub(crate) fn publish_owner_revised(
        &mut self,
        world_id: &str,
        world_revision: u64,
        owner_epoch_sequence: u64,
        edit_ledger_revision: u64,
        chunk: &VoxelChunk,
    ) {
        self.publish_with_metadata(
            VoxelChunkLifecycleKind::Revised,
            world_id,
            world_revision,
            chunk,
            Some(owner_epoch_sequence),
            Some(edit_ledger_revision),
        );
    }

    fn publish(
        &mut self,
        kind: VoxelChunkLifecycleKind,
        world_id: &str,
        world_revision: u64,
        chunk: &VoxelChunk,
    ) {
        self.publish_with_metadata(kind, world_id, world_revision, chunk, None, None);
    }

    fn publish_with_metadata(
        &mut self,
        kind: VoxelChunkLifecycleKind,
        world_id: &str,
        world_revision: u64,
        chunk: &VoxelChunk,
        owner_epoch_sequence: Option<u64>,
        edit_ledger_revision: Option<u64>,
    ) {
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .expect("voxel lifecycle event sequence exhausted");
        self.notices.push_back(VoxelChunkLifecycleNotice {
            interface_version: VOXEL_COLLISION_INTERFACE_VERSION,
            sequence: self.next_sequence,
            kind,
            world_id: world_id.to_owned(),
            world_revision,
            chunk_revision: chunk.chunk_revision(),
            source_chunk_coord: chunk.chunk_coord,
            dimension_bounds: chunk.dimension_bounds,
            owner_epoch_sequence,
            edit_ledger_revision,
        });
        while self.notices.len() > MAX_RETAINED_CHUNK_NOTICES {
            self.notices.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VOXEL_COLLISION_INTERFACE_VERSION, VoxelChunkEventFeed, VoxelChunkLifecycleKind,
        VoxelChunkReadStore, VoxelChunkReadView,
    };
    use crate::voxel::{
        BlockBehaviorTrigger, BlockBehaviorWrite, BlockPosition, BlockStateDefinition,
        BlockStateKey, BlockStateRegistry, CollisionShape, CollisionShapeTable, DimensionBounds,
        VoxelChunk, VoxelChunkRegion, VoxelEditLedger, VoxelWorldOwner,
    };

    #[test]
    fn read_view_exposes_absolute_state_revision_bounds_and_collision_metadata() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let mut chunk = VoxelChunk::new([-1, 0], DimensionBounds::new(-64, 320).unwrap()).unwrap();
        let position = BlockPosition {
            x: -1,
            y: -17,
            z: 4,
        };
        chunk
            .set_block_state_registered(
                position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();

        let view = VoxelChunkReadView::new("world-uuid", 27, &chunk, &registry).unwrap();
        let sample = view.sample(position).unwrap();
        assert_eq!(sample.interface_version, VOXEL_COLLISION_INTERFACE_VERSION);
        assert_eq!(sample.world_id, "world-uuid");
        assert_eq!(sample.world_revision, 27);
        assert_eq!(sample.chunk_revision, 1);
        assert_eq!(sample.source_chunk_coord, [-1, 0]);
        assert_eq!(sample.section_y, -2);
        assert_eq!(sample.dimension_bounds, chunk.dimension_bounds);
        assert_eq!(
            sample.state,
            BlockStateKey::simple("minecraft:stone").unwrap()
        );
        assert_eq!(sample.collision_shape, CollisionShape::FullCube);
        assert_eq!(sample.selection_shape, sample.capabilities.selection);
    }

    #[test]
    fn read_view_rejects_wrong_chunk_identity_and_unknown_states() {
        let registry = BlockStateRegistry::new();
        let chunk = VoxelChunk::new([0, 0], DimensionBounds::new(-64, 320).unwrap()).unwrap();
        let view = VoxelChunkReadView::new("world", 1, &chunk, &registry).unwrap();
        assert!(view.sample(BlockPosition { x: -1, y: 0, z: 0 }).is_err());
        assert!(VoxelChunkReadView::new("", 1, &chunk, &registry).is_err());
    }

    #[test]
    fn lifecycle_feed_emits_versioned_load_revise_unload_notices() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let mut chunk = VoxelChunk::new([2, -3], DimensionBounds::new(-64, 320).unwrap()).unwrap();
        let mut events = VoxelChunkEventFeed::default();

        events.publish_loaded("world", 7, &chunk);
        chunk
            .set_block_state_registered(
                BlockPosition {
                    x: 32,
                    y: 0,
                    z: -48,
                },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        events.publish_revised("world", 7, &chunk);
        events.publish_unloaded("world", 7, &chunk);

        let batch = events.events_after(0);
        assert!(!batch.resync_required);
        assert_eq!(batch.latest_sequence, 3);
        assert_eq!(batch.notices.len(), 3);
        assert_eq!(batch.notices[0].kind, VoxelChunkLifecycleKind::Loaded);
        assert_eq!(batch.notices[1].kind, VoxelChunkLifecycleKind::Revised);
        assert_eq!(batch.notices[2].kind, VoxelChunkLifecycleKind::Unloaded);
        assert_eq!(batch.notices[1].chunk_revision, 1);
        assert_eq!(batch.notices[2].source_chunk_coord, [2, -3]);
        let empty = events.events_after(3);
        assert!(empty.notices.is_empty());
        assert_eq!(empty.latest_sequence, 3);
        assert!(!empty.resync_required);
    }

    #[test]
    fn read_store_publishes_source_chunk_load_revision_and_unload_snapshots() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:granite").unwrap())
            .unwrap();

        let empty_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let first_region = VoxelChunkRegion::new([0, 0], [0, 0], empty_chunks).unwrap();

        let mut store = VoxelChunkReadStore::default();
        let mut events = VoxelChunkEventFeed::default();
        store
            .publish_region_loaded("world", 3, &first_region, &registry, &mut events)
            .unwrap();
        assert_eq!(store.len(), 64);
        let load_batch = events.events_after(0);
        assert_eq!(load_batch.notices.len(), 64);
        assert!(load_batch.notices.iter().all(|notice| {
            notice.kind == VoxelChunkLifecycleKind::Loaded
                && notice.interface_version == VOXEL_COLLISION_INTERFACE_VERSION
        }));

        let mut revised_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let sample_position = BlockPosition { x: 15, y: 5, z: 4 };
        revised_chunks[0]
            .set_block_state_registered(
                sample_position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        let revised_region = VoxelChunkRegion::new([0, 0], [0, 0], revised_chunks).unwrap();
        store
            .publish_region_loaded("world", 3, &revised_region, &registry, &mut events)
            .unwrap();

        let revised_batch = events.events_after(64);
        assert_eq!(revised_batch.notices.len(), 1);
        assert_eq!(
            revised_batch.notices[0].kind,
            VoxelChunkLifecycleKind::Revised
        );
        assert_eq!(revised_batch.notices[0].source_chunk_coord, [0, 0]);
        assert_eq!(revised_batch.notices[0].chunk_revision, 1);
        let sample = store.sample(sample_position).unwrap().unwrap();
        assert_eq!(
            sample.state,
            BlockStateKey::simple("minecraft:stone").unwrap()
        );
        assert_eq!(sample.world_revision, 3);
        assert_eq!(sample.chunk_revision, 1);

        // Replacing the complete source chunk can produce different contents with the same
        // per-instance edit count. A Revised event must still invalidate the consumer by sequence.
        let mut same_counter_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        same_counter_chunks[0]
            .set_block_state_registered(
                sample_position,
                BlockStateKey::simple("minecraft:granite").unwrap(),
                &registry,
            )
            .unwrap();
        let same_counter_region =
            VoxelChunkRegion::new([0, 0], [0, 0], same_counter_chunks).unwrap();
        store
            .publish_region_loaded("world", 3, &same_counter_region, &registry, &mut events)
            .unwrap();
        let equal_revision_batch = events.events_after(65);
        assert_eq!(equal_revision_batch.notices.len(), 1);
        assert_eq!(
            equal_revision_batch.notices[0].kind,
            VoxelChunkLifecycleKind::Revised
        );
        assert_eq!(equal_revision_batch.notices[0].chunk_revision, 1);
        assert_eq!(
            store.sample(sample_position).unwrap().unwrap().state,
            BlockStateKey::simple("minecraft:granite").unwrap()
        );

        store.publish_region_unloaded("world", 3, &same_counter_region, &mut events);
        assert!(store.is_empty());
        let unload_batch = events.events_after(66);
        assert_eq!(unload_batch.notices.len(), 64);
        assert!(
            unload_batch
                .notices
                .iter()
                .all(|notice| { notice.kind == VoxelChunkLifecycleKind::Unloaded })
        );
        assert_eq!(store.sample(sample_position).unwrap(), None);
    }

    #[test]
    fn owner_unloaded_source_chunks_are_removed_from_read_store_until_reloaded() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let mut store = VoxelChunkReadStore::default();
        let mut events = VoxelChunkEventFeed::default();
        store
            .publish_region_loaded("world", 8, &region, &registry, &mut events)
            .unwrap();
        assert_eq!(store.len(), 64);

        store
            .publish_region_loaded_with_metadata_excluding_unloaded(
                "world",
                8,
                Some(4),
                Some(2),
                &std::collections::BTreeSet::from([[0, 0]]),
                &region,
                &registry,
                &mut events,
            )
            .unwrap();
        assert_eq!(store.len(), 63);
        assert!(!store.contains_source_chunk([0, 0]));
        assert!(store.read_view([0, 0]).unwrap().is_none());
        let unloaded = events.events_after(64);
        assert_eq!(unloaded.notices.len(), 1);
        assert_eq!(unloaded.notices[0].kind, VoxelChunkLifecycleKind::Unloaded);
        assert_eq!(unloaded.notices[0].source_chunk_coord, [0, 0]);

        store
            .publish_region_loaded_with_metadata(
                "world",
                8,
                Some(5),
                Some(3),
                &region,
                &registry,
                &mut events,
            )
            .unwrap();
        assert_eq!(store.len(), 64);
        assert!(store.contains_source_chunk([0, 0]));
        let loaded = events.events_after(65);
        assert_eq!(loaded.notices.len(), 1);
        assert_eq!(loaded.notices[0].kind, VoxelChunkLifecycleKind::Loaded);
        assert_eq!(loaded.notices[0].source_chunk_coord, [0, 0]);
    }

    #[test]
    fn region_read_cache_preflight_prevents_partial_publication() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let empty_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let initial_region = VoxelChunkRegion::new([0, 0], [0, 0], empty_chunks).unwrap();
        let mut store = VoxelChunkReadStore::default();
        let mut events = VoxelChunkEventFeed::default();
        store
            .publish_region_loaded_with_metadata(
                "world",
                4,
                Some(12),
                Some(7),
                &initial_region,
                &registry,
                &mut events,
            )
            .unwrap();
        let initial_sequence = events.latest_sequence();

        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        chunks[63]
            .set_block_state(
                BlockPosition {
                    x: 112,
                    y: 0,
                    z: 112,
                },
                BlockStateKey::simple("example:unregistered").unwrap(),
            )
            .unwrap();
        let invalid_region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();

        assert!(
            store
                .publish_region_loaded_with_metadata(
                    "world",
                    4,
                    Some(13),
                    Some(8),
                    &invalid_region,
                    &registry,
                    &mut events,
                )
                .is_err()
        );
        assert_eq!(events.latest_sequence(), initial_sequence);
        let sample = store
            .sample(BlockPosition { x: 0, y: 0, z: 0 })
            .unwrap()
            .unwrap();
        assert!(sample.state.is_air());
        assert_eq!(sample.owner_epoch_sequence, Some(12));
        assert_eq!(sample.edit_ledger_revision, Some(7));
    }

    #[test]
    fn behavior_commit_publishes_all_changed_chunks_to_the_read_interface() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new(
            "behavior-read-world",
            4,
            region,
            registry,
            shape_table,
            std::collections::BTreeSet::new(),
            BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap();
        let initial = owner.read_epoch().unwrap();
        let mut store = VoxelChunkReadStore::default();
        let mut events = VoxelChunkEventFeed::default();
        store
            .publish_region_loaded_with_metadata(
                initial.world_id(),
                initial.world_revision(),
                Some(initial.owner_epoch_sequence()),
                Some(initial.edit_ledger_revision()),
                initial.region(),
                initial.registry(),
                &mut events,
            )
            .unwrap();

        let writes = vec![
            BlockBehaviorWrite {
                position: BlockPosition { x: 0, y: 0, z: 0 },
                expected_state: BlockStateKey::air(),
                next_state: BlockStateKey::simple("minecraft:stone").unwrap(),
                trigger: BlockBehaviorTrigger::ScheduledTick,
            },
            BlockBehaviorWrite {
                position: BlockPosition { x: 16, y: 0, z: 0 },
                expected_state: BlockStateKey::air(),
                next_state: BlockStateKey::simple("minecraft:stone").unwrap(),
                trigger: BlockBehaviorTrigger::ScheduledTick,
            },
        ];
        let mut ledger = VoxelEditLedger::default();
        let commit = owner
            .commit_behavior_writes(
                initial.world_id(),
                initial.world_revision(),
                initial.owner_epoch_sequence(),
                &writes,
                &mut ledger,
            )
            .unwrap();
        let before = events.latest_sequence();
        store
            .publish_owner_behavior_commit(&commit, &mut events)
            .unwrap();

        let batch = events.events_after(before);
        assert_eq!(batch.notices.len(), 2);
        assert_eq!(batch.notices[0].source_chunk_coord, [0, 0]);
        assert_eq!(batch.notices[1].source_chunk_coord, [1, 0]);
        assert!(batch.notices.iter().all(|notice| {
            notice.kind == VoxelChunkLifecycleKind::Revised
                && notice.owner_epoch_sequence == Some(commit.owner_epoch_sequence)
                && notice.edit_ledger_revision == Some(commit.edit_ledger_revision)
        }));
        let first = store
            .sample(BlockPosition { x: 0, y: 0, z: 0 })
            .unwrap()
            .unwrap();
        let second = store
            .sample(BlockPosition { x: 16, y: 0, z: 0 })
            .unwrap()
            .unwrap();
        assert_eq!(first.state.block_id.to_string(), "minecraft:stone");
        assert_eq!(second.state.block_id.to_string(), "minecraft:stone");
        assert_eq!(first.edit_ledger_revision, Some(2));
        assert_eq!(second.edit_ledger_revision, Some(2));
    }

    #[test]
    fn versioned_read_cache_carries_cursors_without_false_chunk_revisions() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let mut store = VoxelChunkReadStore::default();
        let mut events = VoxelChunkEventFeed::default();

        store
            .publish_region_loaded("world", 4, &region, &registry, &mut events)
            .unwrap();
        let prior_sequence = events.latest_sequence();
        store
            .publish_region_loaded_with_metadata(
                "world",
                4,
                Some(12),
                Some(7),
                &region,
                &registry,
                &mut events,
            )
            .unwrap();

        assert!(events.events_after(prior_sequence).notices.is_empty());
        let unchanged_sample = store
            .sample(BlockPosition { x: 16, y: 0, z: 0 })
            .unwrap()
            .unwrap();
        assert_eq!(unchanged_sample.owner_epoch_sequence, Some(12));
        assert_eq!(unchanged_sample.edit_ledger_revision, Some(7));

        let mut changed_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        changed_chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        let changed_region = VoxelChunkRegion::new([0, 0], [0, 0], changed_chunks).unwrap();
        let before_edit_sequence = events.latest_sequence();
        store
            .publish_region_loaded_with_metadata(
                "world",
                4,
                Some(13),
                Some(8),
                &changed_region,
                &registry,
                &mut events,
            )
            .unwrap();

        let batch = events.events_after(before_edit_sequence);
        assert_eq!(batch.notices.len(), 1);
        assert_eq!(batch.notices[0].kind, VoxelChunkLifecycleKind::Revised);
        assert_eq!(batch.notices[0].source_chunk_coord, [0, 0]);
        assert_eq!(batch.notices[0].owner_epoch_sequence, Some(13));
        assert_eq!(batch.notices[0].edit_ledger_revision, Some(8));

        let changed_sample = store
            .sample(BlockPosition { x: 0, y: 0, z: 0 })
            .unwrap()
            .unwrap();
        assert_eq!(
            changed_sample.state,
            BlockStateKey::simple("minecraft:stone").unwrap()
        );
        assert_eq!(changed_sample.owner_epoch_sequence, Some(13));
        assert_eq!(changed_sample.edit_ledger_revision, Some(8));
        let unchanged_sample = store
            .sample(BlockPosition { x: 16, y: 0, z: 0 })
            .unwrap()
            .unwrap();
        assert_eq!(unchanged_sample.owner_epoch_sequence, Some(13));
        assert_eq!(unchanged_sample.edit_ledger_revision, Some(8));
        assert!(store.contains_source_chunk_snapshot("world", 4, [0, 0], 1, Some(13), Some(8)));
        assert!(!store.contains_source_chunk_snapshot("world", 4, [0, 0], 0, Some(13), Some(8)));
    }

    #[test]
    fn bounded_event_feed_requires_resnapshot_after_overrun() {
        let chunk = VoxelChunk::new([0, 0], DimensionBounds::new(-64, 320).unwrap()).unwrap();
        let mut events = VoxelChunkEventFeed::default();
        for revision in 0..4100 {
            events.publish_loaded("world", revision, &chunk);
        }
        let batch = events.events_after(0);
        assert!(batch.resync_required);
        assert_eq!(batch.notices.len(), 4096);
        assert_eq!(batch.oldest_retained_sequence, 5);
    }
}

#[derive(Clone)]
struct StoredVoxelChunk {
    world_id: String,
    world_revision: u64,
    chunk: VoxelChunk,
    registry: BlockStateRegistry,
    owner_epoch_sequence: Option<u64>,
    edit_ledger_revision: Option<u64>,
}

/// Main-world snapshot cache for cross-workstream consumers. Terrain owns updates; systems such
/// as the liquid collision adapter receive only Bevy Res<VoxelChunkReadStore> and cannot mutate
/// canonical voxel storage through this resource.
#[derive(Resource, Default)]
pub struct VoxelChunkReadStore {
    chunks: BTreeMap<[i64; 2], StoredVoxelChunk>,
}

impl VoxelChunkReadStore {
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn contains_source_chunk(&self, chunk_coord: [i64; 2]) -> bool {
        self.chunks.contains_key(&chunk_coord)
    }

    pub fn contains_source_chunk_revision(
        &self,
        world_id: &str,
        world_revision: u64,
        chunk_coord: [i64; 2],
        chunk_revision: u64,
    ) -> bool {
        self.chunks.get(&chunk_coord).is_some_and(|entry| {
            entry.world_id == world_id
                && entry.world_revision == world_revision
                && entry.chunk.chunk_revision() == chunk_revision
        })
    }

    pub fn contains_source_chunk_snapshot(
        &self,
        world_id: &str,
        world_revision: u64,
        chunk_coord: [i64; 2],
        chunk_revision: u64,
        owner_epoch_sequence: Option<u64>,
        edit_ledger_revision: Option<u64>,
    ) -> bool {
        self.chunks.get(&chunk_coord).is_some_and(|entry| {
            entry.world_id == world_id
                && entry.world_revision == world_revision
                && entry.chunk.chunk_revision() == chunk_revision
                && entry.owner_epoch_sequence == owner_epoch_sequence
                && entry.edit_ledger_revision == edit_ledger_revision
        })
    }

    pub fn read_view(
        &self,
        chunk_coord: [i64; 2],
    ) -> Result<Option<VoxelChunkReadView<'_>>, String> {
        let Some(entry) = self.chunks.get(&chunk_coord) else {
            return Ok(None);
        };
        Ok(Some(VoxelChunkReadView::from_validated_snapshot(
            &entry.world_id,
            entry.world_revision,
            entry.owner_epoch_sequence,
            entry.edit_ledger_revision,
            &entry.chunk,
            &entry.registry,
        )))
    }

    pub fn sample(
        &self,
        absolute_position: BlockPosition,
    ) -> Result<Option<VoxelBlockSample>, VoxelAccessError> {
        let address = block_chunk_address(absolute_position.x, absolute_position.z);
        let Some(entry) = self.chunks.get(&[address.chunk_x, address.chunk_z]) else {
            return Ok(None);
        };
        let view = VoxelChunkReadView::from_validated_snapshot(
            &entry.world_id,
            entry.world_revision,
            entry.owner_epoch_sequence,
            entry.edit_ledger_revision,
            &entry.chunk,
            &entry.registry,
        );
        view.sample(absolute_position).map(Some)
    }

    pub(crate) fn publish_region_loaded(
        &mut self,
        world_id: &str,
        world_revision: u64,
        region: &super::VoxelChunkRegion,
        registry: &BlockStateRegistry,
        events: &mut VoxelChunkEventFeed,
    ) -> Result<(), String> {
        self.publish_region_loaded_with_metadata(
            world_id,
            world_revision,
            None,
            None,
            region,
            registry,
            events,
        )
    }

    pub(crate) fn publish_region_loaded_with_metadata(
        &mut self,
        world_id: &str,
        world_revision: u64,
        owner_epoch_sequence: Option<u64>,
        edit_ledger_revision: Option<u64>,
        region: &super::VoxelChunkRegion,
        registry: &BlockStateRegistry,
        events: &mut VoxelChunkEventFeed,
    ) -> Result<(), String> {
        self.publish_region_loaded_with_metadata_excluding_unloaded(
            world_id,
            world_revision,
            owner_epoch_sequence,
            edit_ledger_revision,
            &BTreeSet::new(),
            region,
            registry,
            events,
        )
    }

    /// Publishes one canonical region snapshot while excluding owner-marked unloaded source
    /// chunks. Excluded cache entries are removed and receive Unloaded notices in the same
    /// preflighted event transaction; stale chunk bytes retained by the owner are never
    /// reintroduced into read-only interaction/collision consumers.
    pub(crate) fn publish_region_loaded_with_metadata_excluding_unloaded(
        &mut self,
        world_id: &str,
        world_revision: u64,
        owner_epoch_sequence: Option<u64>,
        edit_ledger_revision: Option<u64>,
        unloaded_source_chunks: &BTreeSet<[i64; 2]>,
        region: &super::VoxelChunkRegion,
        registry: &BlockStateRegistry,
        events: &mut VoxelChunkEventFeed,
    ) -> Result<(), String> {
        // Preflight the complete region before mutating any cached chunk or event cursor. A bad
        // late chunk must not leave the read interface half on the old epoch and half on the new.
        region.validate()?;
        let mut additional_events = unloaded_source_chunks
            .iter()
            .filter(|coord| {
                region.source_chunk(**coord).is_some() && self.chunks.contains_key(*coord)
            })
            .count();
        for chunk in region.source_chunks() {
            let coord = chunk.chunk_coord;
            if unloaded_source_chunks.contains(&coord) {
                continue;
            }
            chunk.validate_with_registry(registry)?;
            if let Some(previous) = self.chunks.get(&coord) {
                if previous.world_id == world_id {
                    if previous.world_revision > world_revision {
                        return Err(format!(
                            "voxel read-cache world revision regressed for {coord:?} from {} to {world_revision}",
                            previous.world_revision
                        ));
                    }
                    if previous.world_revision == world_revision
                        && previous.chunk.chunk_revision() > chunk.chunk_revision()
                    {
                        return Err(format!(
                            "voxel read-cache chunk revision regressed for {coord:?} from {} to {}",
                            previous.chunk.chunk_revision(),
                            chunk.chunk_revision()
                        ));
                    }
                    if previous.owner_epoch_sequence.is_some() && owner_epoch_sequence.is_none() {
                        return Err(format!(
                            "voxel read-cache owner epoch metadata disappeared for {coord:?}"
                        ));
                    }
                    if let (Some(previous_owner), Some(next_owner)) =
                        (previous.owner_epoch_sequence, owner_epoch_sequence)
                        && previous_owner > next_owner
                    {
                        return Err(format!(
                            "voxel read-cache owner epoch regressed for {coord:?} from {previous_owner} to {next_owner}"
                        ));
                    }
                    if previous.edit_ledger_revision.is_some() && edit_ledger_revision.is_none() {
                        return Err(format!(
                            "voxel read-cache edit ledger metadata disappeared for {coord:?}"
                        ));
                    }
                    if let (Some(previous_ledger), Some(next_ledger)) =
                        (previous.edit_ledger_revision, edit_ledger_revision)
                        && previous_ledger > next_ledger
                    {
                        return Err(format!(
                            "voxel read-cache edit ledger revision regressed for {coord:?} from {previous_ledger} to {next_ledger}"
                        ));
                    }
                }
            }
            additional_events = additional_events.saturating_add(match self.chunks.get(&coord) {
                None => 1,
                Some(previous)
                    if previous.world_id == world_id
                        && previous.world_revision == world_revision
                        && previous.chunk == *chunk =>
                {
                    0
                }
                Some(previous)
                    if previous.world_id == world_id
                        && previous.world_revision == world_revision =>
                {
                    1
                }
                Some(_) => 2,
            });
        }
        events.ensure_additional_sequences_available(additional_events)?;

        // Remove excluded owner-unloaded chunks only after every retained chunk has passed
        // validation and the complete event sequence budget has been reserved.
        for coord in unloaded_source_chunks {
            if region.source_chunk(*coord).is_some() {
                self.publish_source_chunk_unloaded(world_id, world_revision, *coord, events);
            }
        }

        for chunk in region.source_chunks() {
            let coord = chunk.chunk_coord;
            if unloaded_source_chunks.contains(&coord) {
                continue;
            }
            if let Some(previous) = self.chunks.get(&coord) {
                if previous.world_id == world_id {
                    if previous.world_revision > world_revision {
                        return Err(format!(
                            "voxel read-cache world revision regressed for {coord:?} from {} to {world_revision}",
                            previous.world_revision
                        ));
                    }
                    if previous.world_revision == world_revision
                        && previous.chunk.chunk_revision() > chunk.chunk_revision()
                    {
                        return Err(format!(
                            "voxel read-cache chunk revision regressed for {coord:?} from {} to {}",
                            previous.chunk.chunk_revision(),
                            chunk.chunk_revision()
                        ));
                    }
                    if previous.owner_epoch_sequence.is_some() && owner_epoch_sequence.is_none() {
                        return Err(format!(
                            "voxel read-cache owner epoch metadata disappeared for {coord:?}"
                        ));
                    }
                    if let (Some(previous_owner), Some(next_owner)) =
                        (previous.owner_epoch_sequence, owner_epoch_sequence)
                        && previous_owner > next_owner
                    {
                        return Err(format!(
                            "voxel read-cache owner epoch regressed for {coord:?} from {previous_owner} to {next_owner}"
                        ));
                    }
                    if previous.edit_ledger_revision.is_some() && edit_ledger_revision.is_none() {
                        return Err(format!(
                            "voxel read-cache edit ledger metadata disappeared for {coord:?}"
                        ));
                    }
                    if let (Some(previous_ledger), Some(next_ledger)) =
                        (previous.edit_ledger_revision, edit_ledger_revision)
                        && previous_ledger > next_ledger
                    {
                        return Err(format!(
                            "voxel read-cache edit ledger revision regressed for {coord:?} from {previous_ledger} to {next_ledger}"
                        ));
                    }
                }
            }

            let unchanged = self.chunks.get(&coord).is_some_and(|previous| {
                previous.world_id == world_id
                    && previous.world_revision == world_revision
                    && previous.chunk == *chunk
            });
            if unchanged {
                // Advance the snapshot cursors without emitting a false chunk-content revision.
                // The 64 chunks in a region share an owner epoch, but only edited cells/chunks
                // should invalidate downstream chunk consumers.
                if let Some(entry) = self.chunks.get_mut(&coord) {
                    entry.registry = registry.clone();
                    entry.owner_epoch_sequence = owner_epoch_sequence;
                    entry.edit_ledger_revision = edit_ledger_revision;
                }
                continue;
            }

            match self.chunks.get(&coord) {
                Some(previous)
                    if previous.world_id == world_id
                        && previous.world_revision == world_revision =>
                {
                    if let (Some(owner_sequence), Some(ledger_revision)) =
                        (owner_epoch_sequence, edit_ledger_revision)
                    {
                        events.publish_owner_revised(
                            world_id,
                            world_revision,
                            owner_sequence,
                            ledger_revision,
                            chunk,
                        );
                    } else {
                        events.publish_revised(world_id, world_revision, chunk);
                    }
                }
                Some(previous) => {
                    events.publish_unloaded(
                        &previous.world_id,
                        previous.world_revision,
                        &previous.chunk,
                    );
                    events.publish_loaded(world_id, world_revision, chunk);
                }
                None => events.publish_loaded(world_id, world_revision, chunk),
            }
            self.chunks.insert(
                coord,
                StoredVoxelChunk {
                    world_id: world_id.to_owned(),
                    world_revision,
                    chunk: chunk.clone(),
                    registry: registry.clone(),
                    owner_epoch_sequence,
                    edit_ledger_revision,
                },
            );
        }
        Ok(())
    }

    /// Publishes every chunk changed by one atomic behavior batch after validating the complete
    /// immutable owner result. No cache entry or lifecycle cursor advances on a partial batch.
    pub(crate) fn publish_owner_behavior_commit(
        &mut self,
        commit: &VoxelBehaviorCommitResult,
        events: &mut VoxelChunkEventFeed,
    ) -> Result<(), String> {
        let epoch = &commit.epoch;
        if epoch.world_id() != commit.world_id
            || epoch.world_revision() != commit.world_revision
            || epoch.owner_epoch_sequence() != commit.owner_epoch_sequence
            || epoch.edit_ledger_revision() != commit.edit_ledger_revision
            || commit.writes.is_empty()
        {
            return Err(
                "voxel behavior commit does not match its published immutable owner epoch"
                    .to_owned(),
            );
        }

        let mut changed_revisions = BTreeMap::new();
        for write in &commit.writes {
            let chunk_revision = changed_revisions
                .entry(write.source_chunk_coord)
                .or_insert(write.chunk_revision);
            if *chunk_revision != write.chunk_revision {
                return Err(format!(
                    "voxel behavior commit contains inconsistent chunk revisions for {:?}",
                    write.source_chunk_coord
                ));
            }
        }
        if changed_revisions.len() != commit.chunk_event_sequences.len() {
            return Err(
                "voxel behavior commit chunk event list does not cover its changed chunks"
                    .to_owned(),
            );
        }
        let committed_sequences = commit
            .chunk_event_sequences
            .iter()
            .copied()
            .collect::<BTreeMap<_, _>>();
        if committed_sequences.len() != changed_revisions.len()
            || committed_sequences.keys().ne(changed_revisions.keys())
        {
            return Err(
                "voxel behavior commit chunk event sequence map does not match its changed chunks"
                    .to_owned(),
            );
        }
        for (coord, sequence) in &committed_sequences {
            let batch = epoch
                .chunk_event_feed()
                .events_after(sequence.saturating_sub(1));
            let notice_matches = batch.notices.iter().any(|notice| {
                notice.sequence == *sequence
                    && notice.kind == VoxelChunkLifecycleKind::Revised
                    && notice.world_id == commit.world_id
                    && notice.world_revision == commit.world_revision
                    && notice.source_chunk_coord == *coord
                    && notice.owner_epoch_sequence == Some(commit.owner_epoch_sequence)
                    && notice.edit_ledger_revision == Some(commit.edit_ledger_revision)
                    && changed_revisions.get(coord) == Some(&notice.chunk_revision)
            });
            if !notice_matches {
                return Err(format!(
                    "voxel behavior commit lifecycle sequence {sequence} does not match changed chunk {coord:?}"
                ));
            }
        }

        let mut changed_chunks = BTreeMap::new();
        for (source_chunk_coord, expected_revision) in &changed_revisions {
            let chunk = epoch
                .region()
                .source_chunk(*source_chunk_coord)
                .ok_or_else(|| {
                    format!(
                        "voxel behavior commit references unavailable source chunk {source_chunk_coord:?}"
                    )
                })?;
            if chunk.chunk_revision() != *expected_revision {
                return Err(format!(
                    "voxel behavior commit source chunk {source_chunk_coord:?} revision does not match its immutable epoch"
                ));
            }
            chunk.validate_with_registry(epoch.registry())?;
            if let Some(previous) = self.chunks.get(source_chunk_coord)
                && previous.world_id == commit.world_id
                && (previous.world_revision > commit.world_revision
                    || previous.chunk.chunk_revision() > *expected_revision
                    || previous
                        .owner_epoch_sequence
                        .is_some_and(|value| value > commit.owner_epoch_sequence)
                    || previous
                        .edit_ledger_revision
                        .is_some_and(|value| value > commit.edit_ledger_revision))
            {
                return Err(format!(
                    "voxel behavior commit source chunk {source_chunk_coord:?} is older than the derived read cache"
                ));
            }
            changed_chunks.insert(*source_chunk_coord, chunk);
        }

        let mut additional_events = 0_usize;
        for (coord, chunk) in &changed_chunks {
            let unchanged = self.chunks.get(coord).is_some_and(|previous| {
                previous.world_id == commit.world_id
                    && previous.world_revision == commit.world_revision
                    && previous.chunk == **chunk
                    && previous.owner_epoch_sequence == Some(commit.owner_epoch_sequence)
                    && previous.edit_ledger_revision == Some(commit.edit_ledger_revision)
            });
            if unchanged {
                continue;
            }
            additional_events += match self.chunks.get(coord) {
                None => 1,
                Some(previous)
                    if previous.world_id == commit.world_id
                        && previous.world_revision == commit.world_revision =>
                {
                    1
                }
                Some(_) => 2,
            };
        }
        events.ensure_additional_sequences_available(additional_events)?;

        for (coord, chunk) in changed_chunks {
            let unchanged = self.chunks.get(&coord).is_some_and(|previous| {
                previous.world_id == commit.world_id
                    && previous.world_revision == commit.world_revision
                    && previous.chunk == *chunk
                    && previous.owner_epoch_sequence == Some(commit.owner_epoch_sequence)
                    && previous.edit_ledger_revision == Some(commit.edit_ledger_revision)
            });
            if unchanged {
                continue;
            }
            match self.chunks.get(&coord) {
                Some(previous)
                    if previous.world_id == commit.world_id
                        && previous.world_revision == commit.world_revision =>
                {
                    events.publish_owner_revised(
                        &commit.world_id,
                        commit.world_revision,
                        commit.owner_epoch_sequence,
                        commit.edit_ledger_revision,
                        chunk,
                    );
                }
                Some(previous) => {
                    events.publish_unloaded(
                        &previous.world_id,
                        previous.world_revision,
                        &previous.chunk,
                    );
                    events.publish_loaded(&commit.world_id, commit.world_revision, chunk);
                }
                None => events.publish_loaded(&commit.world_id, commit.world_revision, chunk),
            }
            self.chunks.insert(
                coord,
                StoredVoxelChunk {
                    world_id: commit.world_id.clone(),
                    world_revision: commit.world_revision,
                    chunk: chunk.clone(),
                    registry: epoch.registry().clone(),
                    owner_epoch_sequence: Some(commit.owner_epoch_sequence),
                    edit_ledger_revision: Some(commit.edit_ledger_revision),
                },
            );
        }
        Ok(())
    }

    /// Immediately publishes the canonical post-edit chunk into the derived read interface.
    /// The supplied commit is verified against its immutable owner epoch before cache mutation.
    pub(crate) fn publish_owner_edit(
        &mut self,
        commit: &VoxelEditCommitResult,
        events: &mut VoxelChunkEventFeed,
    ) -> Result<(), String> {
        let epoch = &commit.epoch;
        if epoch.world_id() != commit.world_id
            || epoch.world_revision() != commit.world_revision
            || epoch.owner_epoch_sequence() != commit.owner_epoch_sequence
            || epoch.edit_ledger_revision() != commit.edit_ledger_revision
        {
            return Err(
                "voxel owner edit result does not match its published immutable epoch".to_owned(),
            );
        }
        let chunk = epoch
            .region()
            .source_chunk(commit.source_chunk_coord)
            .ok_or_else(|| {
                "voxel owner edit result references an unavailable source chunk".to_owned()
            })?;
        if chunk.chunk_revision() != commit.chunk_revision {
            return Err(
                "voxel owner edit result chunk revision does not match its immutable epoch"
                    .to_owned(),
            );
        }
        chunk.validate_with_registry(epoch.registry())?;

        let additional_events = match self.chunks.get(&commit.source_chunk_coord) {
            None => 1,
            Some(previous)
                if previous.world_id == commit.world_id
                    && previous.world_revision == commit.world_revision
                    && previous.chunk == *chunk
                    && previous.owner_epoch_sequence == Some(commit.owner_epoch_sequence)
                    && previous.edit_ledger_revision == Some(commit.edit_ledger_revision) =>
            {
                0
            }
            Some(previous)
                if previous.world_id == commit.world_id
                    && previous.world_revision == commit.world_revision =>
            {
                1
            }
            Some(_) => 2,
        };
        events.ensure_additional_sequences_available(additional_events)?;

        if let Some(previous) = self.chunks.get(&commit.source_chunk_coord) {
            if previous.world_id == commit.world_id {
                if previous.world_revision > commit.world_revision
                    || previous.chunk.chunk_revision() > commit.chunk_revision
                    || previous
                        .owner_epoch_sequence
                        .is_some_and(|value| value > commit.owner_epoch_sequence)
                    || previous
                        .edit_ledger_revision
                        .is_some_and(|value| value > commit.edit_ledger_revision)
                {
                    return Err(
                        "voxel owner edit result is older than the derived read cache".to_owned(),
                    );
                }
                if previous.world_revision == commit.world_revision
                    && previous.chunk == *chunk
                    && previous.owner_epoch_sequence == Some(commit.owner_epoch_sequence)
                    && previous.edit_ledger_revision == Some(commit.edit_ledger_revision)
                {
                    return Ok(());
                }
                events.publish_owner_revised(
                    &commit.world_id,
                    commit.world_revision,
                    commit.owner_epoch_sequence,
                    commit.edit_ledger_revision,
                    chunk,
                );
            } else {
                events.publish_unloaded(
                    &previous.world_id,
                    previous.world_revision,
                    &previous.chunk,
                );
                events.publish_loaded(&commit.world_id, commit.world_revision, chunk);
            }
        } else {
            events.publish_loaded(&commit.world_id, commit.world_revision, chunk);
        }

        self.chunks.insert(
            commit.source_chunk_coord,
            StoredVoxelChunk {
                world_id: commit.world_id.clone(),
                world_revision: commit.world_revision,
                chunk: chunk.clone(),
                registry: epoch.registry().clone(),
                owner_epoch_sequence: Some(commit.owner_epoch_sequence),
                edit_ledger_revision: Some(commit.edit_ledger_revision),
            },
        );
        Ok(())
    }

    pub(crate) fn publish_region_unloaded(
        &mut self,
        world_id: &str,
        world_revision: u64,
        region: &super::VoxelChunkRegion,
        events: &mut VoxelChunkEventFeed,
    ) {
        for chunk in region.source_chunks() {
            self.publish_source_chunk_unloaded(world_id, world_revision, chunk.chunk_coord, events);
        }
    }

    pub(crate) fn publish_source_chunk_unloaded(
        &mut self,
        world_id: &str,
        world_revision: u64,
        chunk_coord: [i64; 2],
        events: &mut VoxelChunkEventFeed,
    ) {
        let Some(previous) = self.chunks.remove(&chunk_coord) else {
            return;
        };
        events.publish_unloaded(
            if previous.world_id == world_id {
                world_id
            } else {
                &previous.world_id
            },
            if previous.world_id == world_id {
                world_revision
            } else {
                previous.world_revision
            },
            &previous.chunk,
        );
    }
}
