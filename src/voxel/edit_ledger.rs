use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::Resource;

use super::{
    BlockPosition, BlockStateKey, BlockStateRegistry, SOURCE_CHUNKS_PER_TERRAIN_REGION, VoxelChunk,
    VoxelChunkRegion, block_chunk_address,
};

/// The latest player-authored state for each edited block, independent of streamed region
/// residency. Air is stored explicitly so a break remains authoritative over procedural terrain.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct VoxelEditLedger {
    by_world:
        BTreeMap<String, BTreeMap<[i64; 2], BTreeMap<[i64; 2], BTreeMap<[i64; 3], BlockStateKey>>>>,
    /// Monotonic per-world edit cursor used to reject generation replay captured before a later edit.
    world_revisions: BTreeMap<String, u64>,
}

/// Bounded immutable edit input for one 128 m terrain region and its cardinal culling halo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoxelRegionEditSnapshot {
    terrain_coord: [i64; 2],
    ledger_revision: u64,
    by_source_chunk: BTreeMap<[i64; 2], Vec<([i64; 3], BlockStateKey)>>,
}

impl VoxelEditLedger {
    /// Records the final canonical state of one player-edited block.
    ///
    /// Repeated edits to the same cell replace its previous value. The chunk coordinate is
    /// derived with Euclidean division so negative world coordinates have stable ownership.
    pub fn record(
        &mut self,
        world_id: &str,
        position: BlockPosition,
        state: BlockStateKey,
    ) -> Result<u64, String> {
        if world_id.trim().is_empty() {
            return Err("voxel edit records require a non-empty world identity".to_owned());
        }
        let state = state.canonicalized()?;
        let revision = self
            .world_revisions
            .get(world_id)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| format!("voxel edit revision overflowed for world '{world_id}'"))?;
        let address = block_chunk_address(position.x, position.z);
        let chunk_coord = [address.chunk_x, address.chunk_z];
        let region_coord = [
            chunk_coord[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION),
            chunk_coord[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION),
        ];
        self.by_world
            .entry(world_id.to_owned())
            .or_default()
            .entry(region_coord)
            .or_default()
            .entry(chunk_coord)
            .or_default()
            .insert([position.x, i64::from(position.y), position.z], state);
        self.world_revisions.insert(world_id.to_owned(), revision);
        Ok(revision)
    }

    /// Returns the world's monotonic session-overlay revision. A missing world has revision zero.
    pub fn revision_for_world(&self, world_id: &str) -> u64 {
        self.world_revisions
            .get(world_id)
            .copied()
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn force_world_revision_for_test(&mut self, world_id: &str, revision: u64) {
        self.world_revisions.insert(world_id.to_owned(), revision);
    }

    /// Restores saved edits for a world only when this process has not already retained that
    /// world's in-memory ledger. This compatibility API derives the initial revision from the
    /// supplied replay count; durable world saves should use
    /// `restore_world_with_revision_if_absent` to preserve the exact monotonic cursor.
    pub fn restore_world_if_absent(
        &mut self,
        world_id: &str,
        entries: impl IntoIterator<Item = ([i64; 3], BlockStateKey)>,
    ) -> Result<(), String> {
        if world_id.trim().is_empty() {
            return Err("voxel edit restoration requires a non-empty world identity".to_owned());
        }
        if self.by_world.contains_key(world_id) || self.world_revisions.contains_key(world_id) {
            return Ok(());
        }
        let entries = entries.into_iter().collect::<Vec<_>>();
        let legacy_revision = u64::try_from(entries.len())
            .map_err(|_| "voxel edit restoration record count exceeds u64".to_owned())?;
        self.restore_world_with_revision_if_absent(world_id, legacy_revision, entries)
    }

    /// Restores saved latest-value entries with their exact persisted monotonic edit cursor.
    ///
    /// The cursor may exceed the number of unique positions because repeated edits replace an
    /// entry in-place while still advancing the world revision. The saved cursor must therefore
    /// be at least the number of replayed records, but it is never recomputed from that count.
    /// Existing in-memory state wins so switching worlds cannot overwrite unsaved edits.
    pub fn restore_world_with_revision_if_absent(
        &mut self,
        world_id: &str,
        persisted_revision: u64,
        entries: impl IntoIterator<Item = ([i64; 3], BlockStateKey)>,
    ) -> Result<(), String> {
        if world_id.trim().is_empty() {
            return Err("voxel edit restoration requires a non-empty world identity".to_owned());
        }
        if self.by_world.contains_key(world_id) || self.world_revisions.contains_key(world_id) {
            return Ok(());
        }
        let entries = entries.into_iter().collect::<Vec<_>>();
        let minimum_revision = u64::try_from(entries.len())
            .map_err(|_| "voxel edit restoration record count exceeds u64".to_owned())?;
        if persisted_revision < minimum_revision {
            return Err(format!(
                "persisted voxel edit revision {persisted_revision} is below its {minimum_revision} saved records"
            ));
        }
        let mut staged = Self::default();
        for (encoded_position, state) in entries {
            let y = i32::try_from(encoded_position[1]).map_err(|_| {
                format!(
                    "persisted voxel edit Y coordinate {} is outside the supported i32 block range",
                    encoded_position[1]
                )
            })?;
            staged.record(
                world_id,
                BlockPosition {
                    x: encoded_position[0],
                    y,
                    z: encoded_position[2],
                },
                state,
            )?;
        }

        let world = staged.by_world.remove(world_id).unwrap_or_default();
        self.by_world.insert(world_id.to_owned(), world);
        self.world_revisions
            .insert(world_id.to_owned(), persisted_revision);
        Ok(())
    }

    /// Returns deterministic absolute XYZ records for the requested world, independent of
    /// current streaming residency. The caller owns serialization and save-version policy.
    pub fn entries_for_world(&self, world_id: &str) -> Vec<([i64; 3], BlockStateKey)> {
        self.by_world
            .get(world_id)
            .into_iter()
            .flat_map(|regions| regions.values())
            .flat_map(|chunks| chunks.values())
            .flat_map(|edits| edits.iter())
            .map(|(position, state)| (*position, state.clone()))
            .collect()
    }

    pub fn edited_block_count(&self, world_id: &str) -> usize {
        self.by_world
            .get(world_id)
            .into_iter()
            .flat_map(|regions| regions.values())
            .flat_map(|chunks| chunks.values())
            .map(BTreeMap::len)
            .sum()
    }

    /// Copies only edits that can affect the target region's 64 owned chunks or 32 cardinal
    /// boundary chunks. Diagonal chunks are deliberately excluded because face-neighbour
    /// meshing never queries diagonal occupancy.
    pub fn snapshot_region(
        &self,
        world_id: &str,
        terrain_coord: [i64; 2],
    ) -> Result<VoxelRegionEditSnapshot, String> {
        if world_id.trim().is_empty() {
            return Err("voxel edit snapshots require a non-empty world identity".to_owned());
        }

        let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let start_x = terrain_coord[0]
            .checked_mul(edge)
            .ok_or_else(|| "voxel edit snapshot X origin overflows".to_owned())?;
        let start_z = terrain_coord[1]
            .checked_mul(edge)
            .ok_or_else(|| "voxel edit snapshot Z origin overflows".to_owned())?;
        let end_x = start_x
            .checked_add(edge)
            .ok_or_else(|| "voxel edit snapshot X extent overflows".to_owned())?;
        let end_z = start_z
            .checked_add(edge)
            .ok_or_else(|| "voxel edit snapshot Z extent overflows".to_owned())?;
        let min_x = start_x
            .checked_sub(1)
            .ok_or_else(|| "voxel edit snapshot minimum X halo overflows".to_owned())?;
        let min_z = start_z
            .checked_sub(1)
            .ok_or_else(|| "voxel edit snapshot minimum Z halo overflows".to_owned())?;
        let region_neighbours = [
            terrain_coord,
            [
                terrain_coord[0]
                    .checked_sub(1)
                    .ok_or_else(|| "voxel edit snapshot left region overflows".to_owned())?,
                terrain_coord[1],
            ],
            [
                terrain_coord[0]
                    .checked_add(1)
                    .ok_or_else(|| "voxel edit snapshot right region overflows".to_owned())?,
                terrain_coord[1],
            ],
            [
                terrain_coord[0],
                terrain_coord[1]
                    .checked_sub(1)
                    .ok_or_else(|| "voxel edit snapshot lower region overflows".to_owned())?,
            ],
            [
                terrain_coord[0],
                terrain_coord[1]
                    .checked_add(1)
                    .ok_or_else(|| "voxel edit snapshot upper region overflows".to_owned())?,
            ],
        ];

        let mut by_source_chunk = BTreeMap::new();
        if let Some(world_edits) = self.by_world.get(world_id) {
            // Each source chunk is indexed by its owning 128 m terrain region. A snapshot
            // touches only its own region plus four cardinal neighbours, never world-wide keys.
            for region_coord in region_neighbours {
                let Some(region_edits) = world_edits.get(&region_coord) else {
                    continue;
                };
                for (&coord, edits) in region_edits {
                    let [x, z] = coord;
                    let in_owned = (start_x..end_x).contains(&x) && (start_z..end_z).contains(&z);
                    let in_cardinal_halo = ((x == min_x || x == end_x)
                        && (start_z..end_z).contains(&z))
                        || ((z == min_z || z == end_z) && (start_x..end_x).contains(&x));
                    if in_owned || in_cardinal_halo {
                        by_source_chunk.insert(
                            coord,
                            edits
                                .iter()
                                .map(|(position, state)| (*position, state.clone()))
                                .collect(),
                        );
                    }
                }
            }
        }

        Ok(VoxelRegionEditSnapshot {
            terrain_coord,
            ledger_revision: self.revision_for_world(world_id),
            by_source_chunk,
        })
    }
}

impl VoxelRegionEditSnapshot {
    /// Per-world overlay cursor represented by this immutable snapshot.
    pub fn ledger_revision(&self) -> u64 {
        self.ledger_revision
    }

    pub fn is_empty(&self) -> bool {
        self.by_source_chunk.is_empty()
    }

    pub fn edited_block_count(&self) -> usize {
        self.by_source_chunk.values().map(Vec::len).sum()
    }

    /// Replays the snapshot onto freshly generated source chunks before any render or collision
    /// products are built. Owned chunks and available cardinal halo copies are both patched.
    pub fn apply_to_region(
        &self,
        region: &VoxelChunkRegion,
        registry: &BlockStateRegistry,
    ) -> Result<VoxelChunkRegion, String> {
        if region.terrain_coord != self.terrain_coord {
            return Err(format!(
                "voxel edit snapshot targets region {:?}, received {:?}",
                self.terrain_coord, region.terrain_coord
            ));
        }
        if self.is_empty() {
            return Ok(region.clone());
        }

        let mut applied_chunks = BTreeSet::new();
        let mut source_replacements = Vec::new();
        for chunk in region.source_chunks() {
            let coord = chunk.chunk_coord;
            let Some(edits) = self.by_source_chunk.get(&coord) else {
                continue;
            };
            source_replacements.push(replay_chunk_edits(chunk, coord, edits, registry)?);
            applied_chunks.insert(coord);
        }

        let mut boundary_replacements = Vec::new();
        for chunk in region.boundary_chunks() {
            let coord = chunk.chunk_coord;
            let Some(edits) = self.by_source_chunk.get(&coord) else {
                continue;
            };
            boundary_replacements.push(replay_chunk_edits(chunk, coord, edits, registry)?);
            applied_chunks.insert(coord);
        }

        let source_origin = region.source_chunk_origin;
        let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let end_x = source_origin[0]
            .checked_add(edge)
            .ok_or_else(|| "generated voxel region X extent overflows".to_owned())?;
        let end_z = source_origin[1]
            .checked_add(edge)
            .ok_or_else(|| "generated voxel region Z extent overflows".to_owned())?;
        let min_x = source_origin[0]
            .checked_sub(1)
            .ok_or_else(|| "generated voxel region minimum X halo overflows".to_owned())?;
        let min_z = source_origin[1]
            .checked_sub(1)
            .ok_or_else(|| "generated voxel region minimum Z halo overflows".to_owned())?;

        // Owned-chunk edits must always be applied. A cardinal-halo edit is applied only when
        // that neighbour is currently loaded and supplied in this region's boundary snapshot.
        // If the neighbour is unloaded, leave the edit in the ledger: its own region will replay
        // it when that source chunk is regenerated. This is normal during asynchronous streaming.
        if let Some(missing) = self.by_source_chunk.keys().find(|coord| {
            if applied_chunks.contains(*coord) {
                return false;
            }
            let [x, z] = **coord;
            let owned =
                (source_origin[0]..end_x).contains(&x) && (source_origin[1]..end_z).contains(&z);
            let cardinal_halo = ((x == min_x || x == end_x)
                && (source_origin[1]..end_z).contains(&z))
                || ((z == min_z || z == end_z) && (source_origin[0]..end_x).contains(&x));
            owned || !cardinal_halo
        }) {
            return Err(format!(
                "voxel edit snapshot is missing owned or invalid source chunk {missing:?}"
            ));
        }

        region.with_replaced_chunks(source_replacements, boundary_replacements)
    }
}

fn replay_chunk_edits(
    source: &VoxelChunk,
    expected_coord: [i64; 2],
    edits: &[([i64; 3], BlockStateKey)],
    registry: &BlockStateRegistry,
) -> Result<VoxelChunk, String> {
    let mut chunk = source.clone();
    for (encoded_position, state) in edits {
        let y = i32::try_from(encoded_position[1]).map_err(|_| {
            format!(
                "voxel edit Y coordinate {} is outside the supported i32 block range",
                encoded_position[1]
            )
        })?;
        let position = BlockPosition {
            x: encoded_position[0],
            y,
            z: encoded_position[2],
        };
        let address = block_chunk_address(position.x, position.z);
        let actual_coord = [address.chunk_x, address.chunk_z];
        if actual_coord != expected_coord {
            return Err(format!(
                "voxel edit at {position:?} belongs to source chunk {actual_coord:?}, not {expected_coord:?}"
            ));
        }
        chunk
            .set_block_state_registered(position, state.clone(), registry)
            .map_err(|error| format!("could not replay voxel edit at {position:?}: {error}"))?;
    }
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use super::VoxelEditLedger;
    use crate::voxel::{
        BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry, DimensionBounds,
        VoxelChunk, VoxelChunkRegion,
    };

    fn registry() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:granite").unwrap())
            .unwrap();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        registry
    }

    fn generated_region(terrain_coord: [i64; 2]) -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-8, 32).unwrap();
        let start_x = terrain_coord[0] * 8;
        let start_z = terrain_coord[1] * 8;
        let mut chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| VoxelChunk::new([start_x + x, start_z + z], bounds).unwrap())
            })
            .collect::<Vec<_>>();

        let source_position = BlockPosition {
            x: start_x * 16 + 1,
            y: 0,
            z: start_z * 16 + 4,
        };
        let source_address = super::block_chunk_address(source_position.x, source_position.z);
        let source_coord = [source_address.chunk_x, source_address.chunk_z];
        let source = chunks
            .iter_mut()
            .find(|chunk| chunk.chunk_coord == source_coord)
            .unwrap();
        source
            .set_block_state_registered(
                source_position,
                BlockStateKey::simple("minecraft:granite").unwrap(),
                &registry(),
            )
            .unwrap();

        let mut region = VoxelChunkRegion::new(terrain_coord, [start_x, start_z], chunks).unwrap();
        let boundary_coord = [start_x - 1, start_z];
        let mut boundary = VoxelChunk::new(boundary_coord, bounds).unwrap();
        let boundary_position = BlockPosition {
            x: boundary_coord[0] * 16 + 15,
            y: 0,
            z: boundary_coord[1] * 16 + 4,
        };
        boundary
            .set_block_state_registered(
                boundary_position,
                BlockStateKey::simple("minecraft:granite").unwrap(),
                &registry(),
            )
            .unwrap();
        region = region.with_boundary_chunks([boundary]).unwrap();
        region
    }

    #[test]
    fn edits_replay_over_generated_cells_and_cardinal_halo() {
        let region = generated_region([0, 0]);
        let source_position = BlockPosition { x: 1, y: 0, z: 4 };
        let boundary_position = BlockPosition { x: -1, y: 0, z: 4 };
        let mut ledger = VoxelEditLedger::default();
        ledger
            .record("overworld", source_position, BlockStateKey::air())
            .unwrap();
        ledger
            .record(
                "overworld",
                boundary_position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();

        let snapshot = ledger.snapshot_region("overworld", [0, 0]).unwrap();
        assert_eq!(snapshot.edited_block_count(), 2);
        let rebuilt = snapshot.apply_to_region(&region, &registry()).unwrap();

        assert_eq!(
            rebuilt
                .source_chunk([0, 0])
                .unwrap()
                .get_block_state(source_position)
                .unwrap(),
            BlockStateKey::air()
        );
        assert_eq!(
            rebuilt
                .boundary_chunks()
                .find(|chunk| chunk.chunk_coord == [-1, 0])
                .unwrap()
                .get_block_state(boundary_position)
                .unwrap(),
            BlockStateKey::simple("minecraft:stone").unwrap()
        );
        assert_eq!(ledger.edited_block_count("overworld"), 2);
    }

    #[test]
    fn saved_edits_restore_once_without_overwriting_unsaved_in_memory_changes() {
        let saved_position = BlockPosition {
            x: -1,
            y: -17,
            z: 4,
        };
        let mut ledger = VoxelEditLedger::default();
        ledger
            .restore_world_if_absent(
                "overworld",
                [(
                    [
                        saved_position.x,
                        i64::from(saved_position.y),
                        saved_position.z,
                    ],
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                )],
            )
            .unwrap();

        assert_eq!(ledger.edited_block_count("overworld"), 1);
        assert_eq!(
            ledger.entries_for_world("overworld"),
            vec![(
                [
                    saved_position.x,
                    i64::from(saved_position.y),
                    saved_position.z
                ],
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )]
        );

        // A later world-library revisit must not reload stale disk data over an unsaved break.
        ledger
            .record("overworld", saved_position, BlockStateKey::air())
            .unwrap();
        ledger
            .restore_world_if_absent(
                "overworld",
                [(
                    [
                        saved_position.x,
                        i64::from(saved_position.y),
                        saved_position.z,
                    ],
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                )],
            )
            .unwrap();
        assert_eq!(
            ledger.entries_for_world("overworld")[0].1,
            BlockStateKey::air()
        );
        assert!(ledger.entries_for_world("other-world").is_empty());
    }

    #[test]
    fn restored_edit_cursor_preserves_overwrite_history_beyond_live_entry_count() {
        let position = BlockPosition { x: -1, y: -17, z: 4 };
        let saved = [(
            [position.x, i64::from(position.y), position.z],
            BlockStateKey::simple("minecraft:oak_planks").unwrap(),
        )];
        let mut ledger = VoxelEditLedger::default();
        ledger
            .restore_world_with_revision_if_absent("overworld", 7, saved)
            .unwrap();

        assert_eq!(ledger.edited_block_count("overworld"), 1);
        assert_eq!(ledger.revision_for_world("overworld"), 7);
        assert_eq!(
            ledger.entries_for_world("overworld")[0].1,
            BlockStateKey::simple("minecraft:oak_planks").unwrap()
        );

        let next = ledger
            .record(
                "overworld",
                BlockPosition { x: 8, y: 9, z: 10 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();
        assert_eq!(next, 8);
        assert_eq!(ledger.revision_for_world("overworld"), 8);
    }

    #[test]
    fn exact_edit_restore_keeps_existing_unsaved_world_before_validating_disk_cursor() {
        let position = BlockPosition { x: 3, y: 4, z: 5 };
        let mut ledger = VoxelEditLedger::default();
        ledger
            .restore_world_with_revision_if_absent(
                "overworld",
                9,
                [(
                    [position.x, i64::from(position.y), position.z],
                    BlockStateKey::simple("minecraft:oak_planks").unwrap(),
                )],
            )
            .unwrap();

        // The process already owns this world's newer in-memory view. A stale disk cursor
        // must not replace it or turn a world revisit into a restore failure.
        ledger
            .restore_world_with_revision_if_absent(
                "overworld",
                0,
                [(
                    [position.x, i64::from(position.y), position.z],
                    BlockStateKey::air(),
                )],
            )
            .unwrap();

        assert_eq!(ledger.revision_for_world("overworld"), 9);
        assert_eq!(
            ledger.entries_for_world("overworld")[0].1,
            BlockStateKey::simple("minecraft:oak_planks").unwrap()
        );
    }

    #[test]
    fn restored_edit_cursor_below_saved_record_count_fails_without_mutation() {
        let entries = [
            ([0, 0, 0], BlockStateKey::simple("minecraft:stone").unwrap()),
            ([1, 0, 0], BlockStateKey::simple("minecraft:dirt").unwrap()),
        ];
        let mut ledger = VoxelEditLedger::default();
        let error = ledger
            .restore_world_with_revision_if_absent("overworld", 1, entries)
            .unwrap_err();

        assert!(error.contains("below its 2 saved records"));
        assert_eq!(ledger.revision_for_world("overworld"), 0);
        assert!(ledger.entries_for_world("overworld").is_empty());
    }

    #[test]
    fn unloaded_cardinal_halo_edits_are_deferred_to_their_owning_region() {
        let position = BlockPosition { x: -1, y: 0, z: 4 };
        let mut ledger = VoxelEditLedger::default();
        ledger
            .record(
                "world",
                position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();

        // Region [0, 0] can be generated while its left neighbour is unloaded. The halo edit
        // must not make that otherwise valid region build fail or be mistaken for a lost edit.
        let first_region = generated_region([0, 0])
            .with_boundary_chunks(std::iter::empty())
            .unwrap();
        let first_snapshot = ledger.snapshot_region("world", [0, 0]).unwrap();
        let first_rebuilt = first_snapshot
            .apply_to_region(&first_region, &registry())
            .unwrap();
        assert!(first_rebuilt.boundary_chunks().next().is_none());

        // When the owning left region is generated, the same absolute edit is now an owned
        // source-chunk edit and must be materialized into that chunk.
        let owner_region = generated_region([-1, 0])
            .with_boundary_chunks(std::iter::empty())
            .unwrap();
        let owner_snapshot = ledger.snapshot_region("world", [-1, 0]).unwrap();
        let owner_rebuilt = owner_snapshot
            .apply_to_region(&owner_region, &registry())
            .unwrap();
        assert_eq!(
            owner_rebuilt
                .source_chunk([-1, 0])
                .unwrap()
                .get_block_state(position)
                .unwrap(),
            BlockStateKey::simple("minecraft:stone").unwrap()
        );
        assert_eq!(ledger.edited_block_count("world"), 1);
    }

    #[test]
    fn snapshots_are_world_scoped_and_exclude_diagonal_or_distant_chunks() {
        let mut ledger = VoxelEditLedger::default();
        ledger
            .record(
                "world-a",
                BlockPosition { x: -1, y: 0, z: -1 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();
        ledger
            .record(
                "world-a",
                BlockPosition {
                    x: -144,
                    y: 0,
                    z: -1,
                },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();
        ledger
            .record(
                "world-a",
                BlockPosition { x: 320, y: 0, z: 4 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();

        let other_world = ledger.snapshot_region("world-b", [0, 0]).unwrap();
        let target_region = ledger.snapshot_region("world-a", [0, 0]).unwrap();
        assert!(other_world.is_empty());
        assert!(target_region.is_empty());
    }

    #[test]
    fn replay_is_idempotent_for_a_regenerated_region() {
        let region = generated_region([0, 0]);
        let position = BlockPosition { x: 1, y: 0, z: 4 };
        let mut ledger = VoxelEditLedger::default();
        ledger
            .record("world", position, BlockStateKey::air())
            .unwrap();
        let snapshot = ledger.snapshot_region("world", [0, 0]).unwrap();

        let first = snapshot.apply_to_region(&region, &registry()).unwrap();
        let regenerated = generated_region([0, 0]);
        let second = snapshot.apply_to_region(&regenerated, &registry()).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn unknown_replayed_block_states_fail_without_mutating_the_source_region() {
        let region = generated_region([0, 0]);
        let mut ledger = VoxelEditLedger::default();
        ledger
            .record(
                "world",
                BlockPosition { x: 2, y: 0, z: 4 },
                BlockStateKey::simple("example:missing").unwrap(),
            )
            .unwrap();
        let snapshot = ledger.snapshot_region("world", [0, 0]).unwrap();

        assert!(
            snapshot.apply_to_region(&region, &registry()).is_err(),
            "missing registry mappings must fail closed"
        );
        assert_eq!(
            region
                .source_chunk([0, 0])
                .unwrap()
                .get_block_state(BlockPosition { x: 2, y: 0, z: 4 })
                .unwrap(),
            BlockStateKey::air()
        );
    }

    #[test]
    fn ledger_revision_is_monotonic_per_world_and_captured_by_region_snapshot() {
        let mut ledger = VoxelEditLedger::default();
        let position = BlockPosition { x: -1, y: 0, z: 4 };
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();

        assert_eq!(ledger.revision_for_world("world-a"), 0);
        assert_eq!(
            ledger.record("world-a", position, stone.clone()).unwrap(),
            1
        );
        assert_eq!(
            ledger
                .snapshot_region("world-a", [-1, 0])
                .unwrap()
                .ledger_revision(),
            1
        );
        assert_eq!(
            ledger
                .record("world-a", position, BlockStateKey::air())
                .unwrap(),
            2
        );
        assert_eq!(
            ledger
                .snapshot_region("world-a", [-1, 0])
                .unwrap()
                .ledger_revision(),
            2
        );

        assert_eq!(ledger.record("world-b", position, stone).unwrap(), 1);
        assert_eq!(ledger.revision_for_world("world-a"), 2);
        assert_eq!(ledger.revision_for_world("world-b"), 1);
    }
}
