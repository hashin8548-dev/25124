//! P1-27 Phase A black-box contract tests.
//!
//! This test crate imports the existing public voxel surface and the persistence state module
//! directly because the application is currently a binary-only Cargo package (no src/lib.rs).
//! It intentionally does not reach into terrain scheduling, input/UI, or private F5 systems.
//! Those cross-system cases are specified in phase_a_voxel_acceptance.feature and the JSON
//! acceptance matrix; they remain blocked until P1-22..P1-26 publish stable integration contracts.

#[path = "../src/config/schema.rs"]
#[allow(dead_code)]
pub(crate) mod config_schema;

mod config {
    pub(crate) use crate::config_schema as schema;
}

/// The persistence module is also compiled as a standalone integration-test crate. Include the
/// production liquid data/runtime modules (not LiquidPlugin) so its checkpoint DTOs and validators
/// use the exact same types as the binary without pulling in the application-only config plugin.
pub(crate) mod liquid {
    pub(crate) mod block_fluid {
        include!("../src/liquid/block_fluid.rs");
    }
    pub(crate) mod runtime {
        include!("../src/liquid/runtime.rs");
    }
    pub(crate) mod wake {
        include!("../src/liquid/wake.rs");
    }

    pub(crate) use block_fluid::*;
    pub(crate) use runtime::*;
    pub(crate) use wake::*;
}

#[path = "../src/persistence/state.rs"]
mod persistence_state;
#[path = "../src/voxel/mod.rs"]
mod voxel;

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use persistence_state::{
    CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION, CURRENT_WORLD_STATE_FORMAT_VERSION,
    PersistedBlockCell, PersistedBodyState, PersistedTerrainExcavation, PersistedVoxelBlockEdit,
    WorldStateFile,
};
use voxel::{
    BlockFace, BlockModelSelection, BlockPosition, BlockRay, BlockRayHit, BlockRaycastResult,
    BlockStateDefinition, BlockStateKey, BlockStateRegistry, CollisionShapeTable, DimensionBounds,
    VoxelChunk, VoxelChunkRegion, VoxelEditLedger, VoxelWorldOwner, block_chunk_address,
    raycast_blocks, section_address,
};

const WORLD_ID: &str = "p1-27-isolated-test-world";

fn bounds() -> DimensionBounds {
    DimensionBounds::new(-64, 192).expect("test dimension bounds are valid")
}

fn granite_registry() -> BlockStateRegistry {
    let mut registry = BlockStateRegistry::new();
    registry
        .register(BlockStateDefinition::full_cube("minecraft:granite").unwrap())
        .unwrap();
    registry
}

fn empty_region(terrain_coord: [i64; 2], source_chunk_origin: [i64; 2]) -> VoxelChunkRegion {
    let dimension = bounds();
    let mut chunks = Vec::with_capacity(64);
    for z in 0_i64..8 {
        for x in 0_i64..8 {
            chunks.push(
                VoxelChunk::new(
                    [source_chunk_origin[0] + x, source_chunk_origin[1] + z],
                    dimension,
                )
                .unwrap(),
            );
        }
    }
    VoxelChunkRegion::new(terrain_coord, source_chunk_origin, chunks).unwrap()
}

fn region_with_granite(registry: &BlockStateRegistry, position: BlockPosition) -> VoxelChunkRegion {
    let dimension = bounds();
    let mut chunks = Vec::with_capacity(64);
    for z in 0_i64..8 {
        for x in 0_i64..8 {
            let coord = [x, z];
            let mut chunk = VoxelChunk::new(coord, dimension).unwrap();
            if coord == [0, 0] {
                chunk
                    .set_block_state_registered(
                        position,
                        BlockStateKey::simple("minecraft:granite").unwrap(),
                        registry,
                    )
                    .unwrap();
            }
            chunks.push(chunk);
        }
    }
    VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap()
}

fn owner_with_target(position: BlockPosition) -> VoxelWorldOwner {
    let registry = granite_registry();
    let region = region_with_granite(&registry, position);
    let shapes = CollisionShapeTable::from_registry(&registry).unwrap();
    VoxelWorldOwner::new(
        WORLD_ID,
        1,
        region,
        registry,
        shapes,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
    )
    .unwrap()
}

fn target_hit(owner: &VoxelWorldOwner, position: BlockPosition) -> BlockRayHit {
    let epoch = owner.read_epoch().unwrap();
    let state = epoch
        .region()
        .get_block_state(position)
        .unwrap()
        .expect("the target's owning source chunk is present");
    let source_chunk_coord = [
        block_chunk_address(position.x, position.z).chunk_x,
        block_chunk_address(position.x, position.z).chunk_z,
    ];
    let chunk_revision = epoch
        .region()
        .source_chunk(source_chunk_coord)
        .unwrap()
        .chunk_revision();
    BlockRayHit {
        world_id: epoch.world_id().to_owned(),
        world_revision: epoch.world_revision(),
        owner_epoch_sequence: epoch.owner_epoch_sequence(),
        source_chunk_coord,
        chunk_revision,
        position,
        state,
        face: Some(BlockFace::North),
        distance: 1.5,
        point: [
            position.x as f64 + 0.5,
            position.y as f64 + 0.5,
            position.z as f64,
        ],
        breakable: true,
        placeable: true,
    }
}

#[test]
fn phase_a_voxel_state_is_canonical_absolute_xyz_and_true_3d_occupancy() {
    let registry = granite_registry();
    let mut chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
    let lower = BlockPosition {
        x: 15,
        y: -17,
        z: 15,
    };
    let next_vertical_cell = BlockPosition {
        x: 15,
        y: -16,
        z: 15,
    };
    let upper_section = BlockPosition {
        x: 15,
        y: 16,
        z: 15,
    };
    let granite = BlockStateKey::simple("minecraft:granite").unwrap();

    for position in [lower, next_vertical_cell, upper_section] {
        chunk
            .set_block_state_registered(position, granite.clone(), &registry)
            .unwrap();
    }

    assert_eq!(chunk.get_block_state(lower).unwrap(), granite);
    assert_eq!(chunk.get_block_state(next_vertical_cell).unwrap(), granite);
    assert_eq!(chunk.get_block_state(upper_section).unwrap(), granite);
    assert!(
        chunk
            .get_block_state(BlockPosition {
                x: 15,
                y: -18,
                z: 15
            })
            .unwrap()
            .is_air()
    );
    assert!(
        chunk
            .get_block_state(BlockPosition {
                x: 14,
                y: -17,
                z: 15
            })
            .unwrap()
            .is_air()
    );
    assert!(
        chunk
            .get_block_state(BlockPosition {
                x: 15,
                y: -17,
                z: 14
            })
            .unwrap()
            .is_air()
    );

    let minimum_y = BlockPosition {
        x: 15,
        y: -64,
        z: 15,
    };
    let maximum_valid_y = BlockPosition {
        x: 15,
        y: 191,
        z: 15,
    };
    let below_minimum = BlockPosition {
        x: 15,
        y: -65,
        z: 15,
    };
    let at_exclusive_maximum = BlockPosition {
        x: 15,
        y: 192,
        z: 15,
    };
    chunk
        .set_block_state_registered(minimum_y, granite.clone(), &registry)
        .unwrap();
    chunk
        .set_block_state_registered(maximum_valid_y, granite.clone(), &registry)
        .unwrap();
    assert!(chunk.get_block_state(below_minimum).is_err());
    assert!(chunk.get_block_state(at_exclusive_maximum).is_err());
    assert!(
        chunk
            .set_block_state_registered(below_minimum, granite.clone(), &registry)
            .is_err()
    );
    assert!(
        chunk
            .set_block_state_registered(at_exclusive_maximum, granite, &registry)
            .is_err()
    );
    assert_eq!(chunk.chunk_revision(), 5);
}

#[test]
fn phase_a_voxel_negative_chunk_and_section_coordinates_use_euclidean_ownership() {
    let address = block_chunk_address(-1, -16);
    assert_eq!([address.chunk_x, address.chunk_z], [-1, -1]);
    assert_eq!([address.local_x, address.local_z], [15, 0]);

    let adjacent = block_chunk_address(-16, -17);
    assert_eq!([adjacent.chunk_x, adjacent.chunk_z], [-1, -2]);
    assert_eq!([adjacent.local_x, adjacent.local_z], [0, 15]);

    assert_eq!(section_address(-1), (-1, 15));
    assert_eq!(section_address(-16), (-1, 0));
    assert_eq!(section_address(-17), (-2, 15));
    assert!(bounds().contains(-64));
    assert!(!bounds().contains(192));
}

#[test]
fn phase_a_voxel_16m_chunk_edge_15_16_is_two_owned_neighbors_in_one_region() {
    let region = empty_region([0, 0], [0, 0]);
    let left = block_chunk_address(15, 4);
    let right = block_chunk_address(16, 4);
    assert_eq!(left.chunk_x, 0);
    assert_eq!(left.local_x, 15);
    assert_eq!(right.chunk_x, 1);
    assert_eq!(right.local_x, 0);
    assert!(region.source_chunk([left.chunk_x, left.chunk_z]).is_some());
    assert!(
        region
            .source_chunk([right.chunk_x, right.chunk_z])
            .is_some()
    );
    assert_eq!(region.source_chunk_count(), 64);
}

#[test]
fn phase_a_voxel_128m_region_edge_127_128_has_single_chunk_ownership() {
    let west = empty_region([0, 0], [0, 0]);
    let east = empty_region([1, 0], [8, 0]);

    let at_127 = block_chunk_address(127, 3);
    let at_128 = block_chunk_address(128, 3);
    assert_eq!(at_127.chunk_x, 7);
    assert_eq!(at_127.local_x, 15);
    assert_eq!(at_128.chunk_x, 8);
    assert_eq!(at_128.local_x, 0);
    assert!(west.source_chunk([7, 0]).is_some());
    assert!(west.source_chunk([8, 0]).is_none());
    assert!(east.source_chunk([8, 0]).is_some());
    assert!(east.source_chunk([7, 0]).is_none());

    let with_halo = west
        .with_boundary_chunks([VoxelChunk::new([8, 0], bounds()).unwrap()])
        .unwrap();
    assert_eq!(with_halo.source_chunk_count(), 64);
    assert_eq!(with_halo.boundary_chunk_count(), 1);
    assert!(with_halo.source_chunk([8, 0]).is_none());
}

#[test]
fn phase_a_voxel_negative_region_owns_minus_one_and_replays_negative_xyz() {
    let region = empty_region([-1, -1], [-8, -8]);
    let position = BlockPosition {
        x: -1,
        y: -17,
        z: -1,
    };
    let address = block_chunk_address(position.x, position.z);
    assert_eq!([address.chunk_x, address.chunk_z], [-1, -1]);
    assert!(
        region
            .source_chunk([address.chunk_x, address.chunk_z])
            .is_some()
    );

    let mut ledger = VoxelEditLedger::default();
    ledger
        .record(
            WORLD_ID,
            position,
            BlockStateKey::simple("minecraft:granite").unwrap(),
        )
        .unwrap();
    let snapshot = ledger.snapshot_region(WORLD_ID, [-1, -1]).unwrap();
    let replayed = snapshot
        .apply_to_region(&region, &granite_registry())
        .unwrap();

    assert_eq!(
        replayed.get_block_state(position).unwrap().unwrap(),
        BlockStateKey::simple("minecraft:granite").unwrap()
    );
}

#[test]
fn phase_a_voxel_overlay_replay_preserves_explicit_air_and_world_scope() {
    let registry = granite_registry();
    let region = region_with_granite(&registry, BlockPosition { x: 15, y: 3, z: 1 });
    let placement = BlockPosition { x: 16, y: 3, z: 1 };
    let mut ledger = VoxelEditLedger::default();

    ledger
        .record(
            WORLD_ID,
            BlockPosition { x: 15, y: 3, z: 1 },
            BlockStateKey::air(),
        )
        .unwrap();
    ledger
        .record(
            WORLD_ID,
            placement,
            BlockStateKey::simple("minecraft:granite").unwrap(),
        )
        .unwrap();
    ledger
        .record(
            "other-world",
            BlockPosition { x: 15, y: 3, z: 1 },
            BlockStateKey::simple("minecraft:granite").unwrap(),
        )
        .unwrap();

    let snapshot = ledger.snapshot_region(WORLD_ID, [0, 0]).unwrap();
    let replayed = snapshot.apply_to_region(&region, &registry).unwrap();
    assert!(
        replayed
            .get_block_state(BlockPosition { x: 15, y: 3, z: 1 })
            .unwrap()
            .unwrap()
            .is_air()
    );
    assert_eq!(
        replayed.get_block_state(placement).unwrap().unwrap(),
        BlockStateKey::simple("minecraft:granite").unwrap()
    );
    assert_eq!(ledger.entries_for_world(WORLD_ID).len(), 2);
    assert_eq!(ledger.entries_for_world("other-world").len(), 1);
}

#[test]
fn phase_a_voxel_dda_returns_exact_cell_and_registered_selection_face() {
    let position = BlockPosition { x: 2, y: 3, z: 2 };
    let owner = owner_with_target(position);
    let epoch = owner.read_epoch().unwrap();
    let ray = BlockRay::new([2.5, 3.5, 0.5], [0.0, 0.0, 1.0], 8.0).unwrap();

    match raycast_blocks(&epoch, ray, 32).unwrap() {
        BlockRaycastResult::Hit(hit) => {
            assert_eq!(hit.position, position);
            assert_eq!(
                hit.state,
                BlockStateKey::simple("minecraft:granite").unwrap()
            );
            assert_eq!(hit.face, Some(BlockFace::North));
            assert_eq!(hit.owner_epoch_sequence, epoch.owner_epoch_sequence());
            assert_eq!(hit.chunk_revision, 1);
        }
        other => panic!("expected the Granite hit, received {other:?}"),
    }
}

#[test]
fn phase_a_voxel_owner_break_commits_with_session_overlay_and_event() {
    let position = BlockPosition { x: 2, y: 3, z: 2 };
    let owner = owner_with_target(position);
    let hit = target_hit(&owner, position);
    let old_epoch = owner.read_epoch().unwrap().owner_epoch_sequence();
    let mut ledger = VoxelEditLedger::default();

    let committed = owner.break_target_with_ledger(&hit, &mut ledger).unwrap();
    assert_eq!(committed.world_id, WORLD_ID);
    assert_eq!(committed.chunk_revision, 2);
    assert_eq!(
        committed.chunk_event_sequence,
        committed.epoch.event_feed_sequence()
    );
    assert!(committed.owner_epoch_sequence > old_epoch);
    assert_eq!(committed.position, position);
    assert!(committed.state.is_air());
    assert_eq!(
        committed.epoch.owner_epoch_sequence(),
        committed.owner_epoch_sequence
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
    assert_eq!(committed.edit_ledger_revision, 1);
    assert_eq!(committed.epoch.edit_ledger_revision(), 1);
    assert_eq!(ledger.revision_for_world(WORLD_ID), 1);
    assert_eq!(
        ledger.entries_for_world(WORLD_ID),
        vec![(
            [position.x, i64::from(position.y), position.z],
            BlockStateKey::air()
        )]
    );

    let owner_events = committed.epoch.events_after(old_epoch).unwrap();
    assert_eq!(owner_events.len(), 1);
    assert_eq!(owner_events[0].edit_ledger_revision, Some(1));
    assert_eq!(owner_events[0].edited_position, Some(position));
    assert_eq!(
        owner_events[0].edited_state.as_ref(),
        Some(&BlockStateKey::air())
    );
    assert!(owner.break_target_with_ledger(&hit, &mut ledger).is_err());
    let after_rejection = owner.read_epoch().unwrap();
    assert_eq!(
        after_rejection.owner_epoch_sequence(),
        committed.owner_epoch_sequence
    );
    assert_eq!(after_rejection.edit_ledger_revision(), 1);
    assert_eq!(ledger.revision_for_world(WORLD_ID), 1);
}

#[test]
fn phase_a_voxel_owner_places_and_records_the_exact_adjacent_face_cell() {
    let target = BlockPosition { x: 2, y: 3, z: 2 };
    let owner = owner_with_target(target);
    let hit = target_hit(&owner, target);
    let destination = hit.placement_position().unwrap();
    assert_eq!(destination, BlockPosition { x: 2, y: 3, z: 1 });
    let mut ledger = VoxelEditLedger::default();

    let committed = owner
        .place_target_with_ledger(
            &hit,
            BlockStateKey::simple("minecraft:granite").unwrap(),
            &mut ledger,
            |_position, _capabilities| true,
        )
        .unwrap();

    assert_eq!(
        committed
            .epoch
            .region()
            .get_block_state(destination)
            .unwrap()
            .unwrap(),
        BlockStateKey::simple("minecraft:granite").unwrap()
    );
    assert_eq!(committed.world_id, WORLD_ID);
    assert_eq!(committed.position, destination);
    assert_eq!(committed.chunk_revision, 2);
    assert_eq!(
        committed.chunk_event_sequence,
        committed.epoch.event_feed_sequence()
    );
    assert_eq!(committed.edit_ledger_revision, 1);
    assert_eq!(committed.epoch.edit_ledger_revision(), 1);
    assert_eq!(ledger.revision_for_world(WORLD_ID), 1);
    assert_eq!(
        ledger.entries_for_world(WORLD_ID),
        vec![(
            [destination.x, i64::from(destination.y), destination.z],
            BlockStateKey::simple("minecraft:granite").unwrap()
        )]
    );
    let events = committed.epoch.events_after(0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].edited_position, Some(destination));
    assert_eq!(
        events[0].edited_state.as_ref(),
        Some(&BlockStateKey::simple("minecraft:granite").unwrap())
    );
}

struct IsolatedSave(PathBuf);

impl IsolatedSave {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self(std::env::temp_dir().join(format!(
            "phase-a-voxel-p1-27-{label}-{}-{nonce}.json",
            std::process::id()
        )))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for IsolatedSave {
    fn drop(&mut self) {
        for path in [
            self.0.clone(),
            self.0.with_extension("json.tmp"),
            self.0.with_extension("json.prev"),
            self.0.with_extension("json.prev.tmp"),
            self.0.with_extension("json.bak"),
        ] {
            let _ = fs::remove_file(path);
        }
    }
}

#[test]
fn phase_a_voxel_current_format_round_trip_persists_absolute_xyz_and_air() {
    let save = IsolatedSave::new("current-format");
    let mut state = WorldStateFile::new(WORLD_ID.to_owned());
    state.voxel_edits = vec![
        PersistedVoxelBlockEdit {
            position: [-1, -17, 4],
            state: BlockStateKey::simple("minecraft:granite").unwrap(),
        },
        PersistedVoxelBlockEdit {
            position: [16, 191, -128],
            state: BlockStateKey::air(),
        },
    ];

    state.write_atomic(save.path()).unwrap();
    let loaded = WorldStateFile::load_or_default_with_grid(save.path(), WORLD_ID, 1.0).unwrap();
    assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
    assert_eq!(
        loaded.voxel_edit_overlay_schema_version,
        CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
    );
    assert_eq!(loaded.voxel_edits.len(), 2);
    assert_eq!(loaded.voxel_edits[0].position, [-1, -17, 4]);
    assert_eq!(loaded.voxel_edits[1].position, [16, 191, -128]);
    assert!(loaded.voxel_edits[1].state.is_air());
}

#[test]
fn phase_a_voxel_format7_migration_preserves_legacy_world_records() {
    let save = IsolatedSave::new("format7");
    let mut legacy = WorldStateFile::new(WORLD_ID.to_owned());
    legacy.format_version = 7;
    legacy.fractured.insert("fractured-body".to_owned());
    legacy.broken_bonds.insert("broken-bond".to_owned());
    legacy.damaged_bonds.insert("damaged-bond".to_owned(), 0.5);
    legacy.block_cells.push(PersistedBlockCell {
        coordinate_xz: [-8, 17],
        block_id: "dirt".to_owned(),
        mass_units: 0.25,
    });
    legacy.block_excavations.push(PersistedTerrainExcavation {
        coordinate_xz: [-8, 17],
        depth_m: 0.25,
    });
    legacy.block_inventory.insert("dirt".to_owned(), 0.125);
    legacy.bodies.insert(
        "body-a".to_owned(),
        PersistedBodyState {
            translation_m: [1.0, 2.0, 3.0],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            linear_velocity_m_s: [0.0; 3],
            angular_velocity_rad_s: [0.0; 3],
        },
    );
    let mut encoded = serde_json::to_value(legacy).unwrap();
    let legacy_object = encoded.as_object_mut().unwrap();
    legacy_object.remove("voxel_edits");
    legacy_object.remove("voxel_edit_overlay_schema_version");
    fs::write(save.path(), serde_json::to_vec_pretty(&encoded).unwrap()).unwrap();

    let loaded = WorldStateFile::load_or_default_with_grid(save.path(), WORLD_ID, 1.0).unwrap();
    assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
    assert!(loaded.voxel_edits.is_empty());
    assert_eq!(loaded.block_cells[0].coordinate_xz, [-8, 17]);
    assert_eq!(loaded.block_cells[0].mass_units, 0.25);
    assert_eq!(loaded.block_excavations[0].depth_m, 0.25);
    assert_eq!(loaded.block_inventory["dirt"], 0.125);
    assert!(loaded.fractured.contains("fractured-body"));
    assert!(loaded.broken_bonds.contains("broken-bond"));
    assert_eq!(loaded.damaged_bonds["damaged-bond"], 0.5);
    assert_eq!(loaded.bodies["body-a"].translation_m, [1.0, 2.0, 3.0]);
}

#[test]
fn phase_a_voxel_candidate_resolves_a_registered_model_selection() {
    let registry = granite_registry();
    let state = BlockStateKey::simple("minecraft:granite").unwrap();
    let definition = registry.definition(&state.block_id).unwrap();
    let selection: BlockModelSelection<'_> = definition
        .capabilities
        .resolve_model_for_state(&state, BlockPosition { x: 0, y: 0, z: 0 })
        .unwrap();

    assert_eq!(selection.variant_index, None);
    assert_eq!(selection.transform, Default::default());
}

#[test]
fn phase_a_voxel_cross_region_placement_commits_one_destination_owner_and_overlay() {
    let registry = granite_registry();
    let mut west_region = empty_region([0, 0], [0, 0]);
    let east_region = empty_region([1, 0], [8, 0]);
    let target_position = BlockPosition { x: 127, y: 3, z: 3 };
    let destination = BlockPosition { x: 128, y: 3, z: 3 };
    let granite = BlockStateKey::simple("minecraft:granite").unwrap();

    let mut west_edge_chunk = west_region.source_chunk([7, 0]).unwrap().clone();
    west_edge_chunk
        .set_block_state_registered(target_position, granite.clone(), &registry)
        .unwrap();
    west_region = west_region
        .with_replaced_source_chunk(west_edge_chunk)
        .unwrap();

    let west_shapes = CollisionShapeTable::from_registry(&registry).unwrap();
    let west_owner = VoxelWorldOwner::new(
        WORLD_ID,
        1,
        west_region,
        registry.clone(),
        west_shapes,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
    )
    .unwrap();
    let east_shapes = CollisionShapeTable::from_registry(&registry).unwrap();
    let east_owner = VoxelWorldOwner::new(
        WORLD_ID,
        1,
        east_region,
        registry,
        east_shapes,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
    )
    .unwrap();

    let west_before = west_owner.read_epoch().unwrap();
    let east_before = east_owner.read_epoch().unwrap();
    let hit = BlockRayHit {
        world_id: WORLD_ID.to_owned(),
        world_revision: west_before.world_revision(),
        owner_epoch_sequence: west_before.owner_epoch_sequence(),
        source_chunk_coord: [7, 0],
        chunk_revision: west_before
            .region()
            .source_chunk([7, 0])
            .unwrap()
            .chunk_revision(),
        position: target_position,
        state: granite.clone(),
        face: Some(BlockFace::East),
        distance: 1.0,
        point: [128.0, 3.5, 3.5],
        breakable: true,
        placeable: true,
    };
    let mut ledger = VoxelEditLedger::default();

    // A failed destination guard is a rejected prepare, not a source-owner or overlay mutation.
    assert!(
        VoxelWorldOwner::place_target_across_owners_with_ledger(
            &west_owner,
            &east_owner,
            &hit,
            granite.clone(),
            &mut ledger,
            |_position, _capabilities| false,
        )
        .is_err()
    );
    let west_rejected = west_owner.read_epoch().unwrap();
    let east_rejected = east_owner.read_epoch().unwrap();
    assert_eq!(
        west_rejected.owner_epoch_sequence(),
        west_before.owner_epoch_sequence()
    );
    assert_eq!(
        west_rejected.event_feed_sequence(),
        west_before.event_feed_sequence()
    );
    assert_eq!(
        east_rejected.owner_epoch_sequence(),
        east_before.owner_epoch_sequence()
    );
    assert_eq!(
        east_rejected.event_feed_sequence(),
        east_before.event_feed_sequence()
    );
    assert_eq!(
        east_rejected.region().get_block_state(destination).unwrap(),
        Some(BlockStateKey::air())
    );
    assert_eq!(ledger.revision_for_world(WORLD_ID), 0);
    assert!(ledger.entries_for_world(WORLD_ID).is_empty());

    let committed = VoxelWorldOwner::place_target_across_owners_with_ledger(
        &west_owner,
        &east_owner,
        &hit,
        granite.clone(),
        &mut ledger,
        |position, _capabilities| position == destination,
    )
    .unwrap();

    let west_after = west_owner.read_epoch().unwrap();
    let east_after = east_owner.read_epoch().unwrap();
    assert_eq!(
        west_after.owner_epoch_sequence(),
        west_before.owner_epoch_sequence()
    );
    assert_eq!(
        west_after.event_feed_sequence(),
        west_before.event_feed_sequence()
    );
    assert_eq!(
        east_after.owner_epoch_sequence(),
        east_before.owner_epoch_sequence() + 1
    );
    assert_eq!(
        east_after.event_feed_sequence(),
        east_before.event_feed_sequence() + 1
    );
    assert_eq!(
        west_after
            .region()
            .get_block_state(target_position)
            .unwrap(),
        Some(granite.clone())
    );
    assert_eq!(
        east_after.region().get_block_state(destination).unwrap(),
        Some(granite.clone())
    );
    assert_eq!(committed.position, destination);
    assert_eq!(committed.source_chunk_coord, [8, 0]);
    assert_eq!(committed.edit_ledger_revision, 1);
    assert_eq!(
        committed.chunk_event_sequence,
        east_after.event_feed_sequence()
    );
    assert_eq!(east_after.edit_ledger_revision(), 1);
    assert_eq!(ledger.revision_for_world(WORLD_ID), 1);
    assert_eq!(
        ledger.entries_for_world(WORLD_ID),
        vec![(
            [destination.x, i64::from(destination.y), destination.z],
            granite
        )]
    );
}
