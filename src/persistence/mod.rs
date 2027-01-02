mod state;

pub use state::{
    CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION,
    CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION, CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION,
    CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION, PersistedBlockCell, PersistedBodyState,
    PersistedFluidRuntimeCheckpoint, PersistedFragmentState, PersistedTerrainExcavation,
    PersistedVoxelBlockEdit, PersistedVoxelFluidCell, WorldStateFile,
};

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
};

use avian3d::prelude::{AngularVelocity, LinearVelocity};
use bevy::prelude::*;

use crate::{
    blocks::BlockWorld,
    config::{BodyType, RuntimeConfig},
    engine::AppMode,
    physics::DestructionJournal,
    ui::{MenuFeedback, MenuFeedbackTone},
    voxel::{
        VOXEL_ITEM_CATALOGUE_TARGET_VERSION, VoxelEditLedger, VoxelFluidLedger,
        VoxelInventory, VoxelItemRegistry,
    },
    world::WorldOrigin,
};

#[derive(Component, Clone, Debug)]
pub struct PersistentObjectId(pub String);

/// Marks bodies whose runtime transform and velocities override authored world placement.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PersistRuntimeState;

/// Marks a generated fragment with the definition and local collider dimensions needed for recovery.
#[derive(Component, Clone, Debug)]
pub struct PersistedFragment {
    pub chunk_id: Option<String>,
    pub definition_id: String,
    pub half_extents_m: [f32; 3],
}

#[derive(Resource, Clone, Debug)]
pub struct WorldSaveTarget {
    pub world_id: String,
    pub state_path: PathBuf,
}

fn can_save_world(mode: AppMode, f5_pressed: bool) -> bool {
    mode == AppMode::Simulation && f5_pressed
}

fn known_static_world_object_ids(config: &RuntimeConfig) -> HashSet<String> {
    config
        .world
        .objects
        .iter()
        .filter_map(|instance| {
            config
                .components
                .definitions
                .get(&instance.definition)
                .filter(|definition| matches!(definition.body_type, BodyType::Static))
                .map(|_| instance.id.clone())
        })
        .collect()
}

/// Reconciles the live BlockWorld projection with legacy records that the active catalogue
/// cannot materialize. Preserve unresolved columns and their parcel order when the known
/// subsequence is unchanged; refuse F5 rather than silently deleting or reordering their data.
fn preserve_unavailable_legacy_block_data(
    previous_state: &WorldStateFile,
    current_cells: Vec<PersistedBlockCell>,
    current_inventory: BTreeMap<String, f64>,
    known_block_ids: &HashSet<String>,
) -> Result<(Vec<PersistedBlockCell>, BTreeMap<String, f64>), String> {
    let mut previous_by_column = BTreeMap::<(i64, i64), Vec<PersistedBlockCell>>::new();
    for cell in &previous_state.block_cells {
        previous_by_column
            .entry((cell.coordinate_xz[0], cell.coordinate_xz[1]))
            .or_default()
            .push(cell.clone());
    }

    let mut current_by_column = BTreeMap::<(i64, i64), Vec<PersistedBlockCell>>::new();
    for cell in current_cells {
        current_by_column
            .entry((cell.coordinate_xz[0], cell.coordinate_xz[1]))
            .or_default()
            .push(cell);
    }

    let unavailable_columns = previous_state
        .block_cells
        .iter()
        .filter(|cell| !known_block_ids.contains(&cell.block_id))
        .map(|cell| (cell.coordinate_xz[0], cell.coordinate_xz[1]))
        .collect::<std::collections::BTreeSet<_>>();

    for coordinate in unavailable_columns {
        let Some(previous_column) = previous_by_column.get(&coordinate) else {
            return Err(format!(
                "could not recover saved legacy column {coordinate:?} while preserving unavailable block IDs"
            ));
        };
        let previous_known = previous_column
            .iter()
            .filter(|cell| known_block_ids.contains(&cell.block_id))
            .collect::<Vec<_>>();
        let current_column = current_by_column
            .get(&coordinate)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let known_sequence_is_unchanged = previous_known.len() == current_column.len()
            && previous_known
                .iter()
                .zip(current_column)
                .all(|(previous, current)| {
                    previous.block_id == current.block_id
                        && previous.mass_units == current.mass_units
                });

        if !known_sequence_is_unchanged {
            return Err(format!(
                "column {coordinate:?} contains legacy block IDs unavailable in the active catalogue and its known parcel sequence changed; refusing to discard or reorder unresolved save data"
            ));
        }

        // The runtime projection omits unavailable IDs. Reuse the complete validated saved
        // column, preserving both parcel values and their exact stack order.
        current_by_column.insert(coordinate, previous_column.clone());
    }

    let cells = current_by_column.into_values().flatten().collect();
    let mut inventory = current_inventory;
    for (block_id, mass_units) in &previous_state.block_inventory {
        if !known_block_ids.contains(block_id) {
            inventory.entry(block_id.clone()).or_insert(*mass_units);
        }
    }

    Ok((cells, inventory))
}

pub struct PersistencePlugin;

impl Plugin for PersistencePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MenuFeedback>()
            .init_resource::<VoxelInventory>()
            .add_systems(
                Update,
                save_world_on_f5
                    .after(crate::world::ChunkStreamingUpdateSet)
                    .after(crate::blocks::BlockUpdateSet)
                    .after(crate::terrain::TerrainStreamingUpdateSet),
            );
    }
}

// Bevy injects each resource and query separately so component access remains explicit.
#[allow(clippy::too_many_arguments)]
fn save_world_on_f5(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<State<AppMode>>,
    target: Res<WorldSaveTarget>,
    mut menu_feedback: ResMut<MenuFeedback>,
    config: Res<RuntimeConfig>,
    mut previous_state: ResMut<WorldStateFile>,
    voxel_edit_ledger: Res<VoxelEditLedger>,
    voxel_fluid_ledger: Res<VoxelFluidLedger>,
    mut fluid_runtime_coordinator: Option<ResMut<crate::terrain::SettledFluidCoordinatorRuntime>>,
    voxel_inventory: Res<VoxelInventory>,
    origin: Res<WorldOrigin>,
    destruction_journal: Res<DestructionJournal>,
    block_world: Res<BlockWorld>,
    bodies: Query<
        (
            &PersistentObjectId,
            &Transform,
            &LinearVelocity,
            &AngularVelocity,
        ),
        With<PersistRuntimeState>,
    >,
    fragments: Query<(
        &PersistentObjectId,
        &PersistedFragment,
        &Transform,
        &LinearVelocity,
        &AngularVelocity,
    )>,
) {
    // Pausing keeps the app in Simulation, so F5 also works from the pause and quit dialogs.
    if !can_save_world(*mode.get(), keys.just_pressed(KeyCode::F5)) {
        return;
    }

    // Never combine state from a previous world with the active world's save target.
    if target.world_id != config.world.id || previous_state.world_id != target.world_id {
        let reason = format!(
            "active world/save identity mismatch (target='{}', config='{}', loaded_state='{}')",
            target.world_id, config.world.id, previous_state.world_id
        );
        error!("Could not save world state: {reason}");
        menu_feedback.message = format!("Save failed: {reason}");
        menu_feedback.tone = MenuFeedbackTone::Notice;
        return;
    }
    let item_registry = match VoxelItemRegistry::from_json(
        include_str!("../../data/voxel_item_catalogue.json"),
        VOXEL_ITEM_CATALOGUE_TARGET_VERSION,
    ) {
        Ok(registry) => registry,
        Err(error) => {
            let reason = format!("voxel item catalogue failed save preflight: {error}");
            error!("{reason}");
            menu_feedback.message = format!("Save failed: {reason}");
            menu_feedback.tone = MenuFeedbackTone::Notice;
            return;
        }
    };
    if let Err(error) = voxel_inventory.validate(&item_registry) {
        let reason = format!("voxel inventory failed save preflight: {error}");
        error!("{reason}");
        menu_feedback.message = format!("Save failed: {reason}");
        menu_feedback.tone = MenuFeedbackTone::Notice;
        return;
    }

    // Keep state for streamed-out chunks and unavailable mod content. Live bodies and fragments
    // overwrite their records below, while static authored cells remain manifest-owned.
    let mut snapshot = WorldStateFile::new(target.world_id.clone());
    snapshot.origin_m = origin.0.to_array();
    snapshot.grid_cell_size_m = config.engine.grid.cell_size_world_units;
    // Keep body records for chunks that are currently streamed out. Live entities below
    // overwrite their own IDs with current runtime state.
    let static_ids = known_static_world_object_ids(&config);
    snapshot.bodies = previous_state
        .bodies
        .iter()
        .filter(|(id, _)| !static_ids.contains(*id))
        .map(|(id, state)| (id.clone(), state.clone()))
        .collect();
    snapshot.fractured = destruction_journal.fractured.clone();
    snapshot.broken_bonds = destruction_journal.broken_bonds.clone();
    snapshot.damaged_bonds = destruction_journal.damaged_bonds.clone();
    snapshot.fragments = previous_state.fragments.clone();
    let known_block_ids = config.blocks.blocks.keys().cloned().collect::<HashSet<_>>();
    let (block_cells, block_inventory) = match preserve_unavailable_legacy_block_data(
        &previous_state,
        block_world.to_persisted_cells(),
        block_world.to_persisted_inventory(),
        &known_block_ids,
    ) {
        Ok(persisted) => persisted,
        Err(reason) => {
            error!("Could not safely snapshot legacy terrain material data: {reason}");
            menu_feedback.message =
                format!("Save failed to preserve legacy terrain data: {reason}");
            menu_feedback.tone = MenuFeedbackTone::Notice;
            return;
        }
    };
    snapshot.block_cells = block_cells;
    snapshot.block_excavations = block_world.to_persisted_excavations();
    snapshot.block_inventory = block_inventory;
    snapshot.voxel_edit_overlay_schema_version = CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION;
    snapshot.voxel_edits = voxel_edit_ledger
        .entries_for_world(&target.world_id)
        .into_iter()
        .map(|(position, state)| PersistedVoxelBlockEdit { position, state })
        .collect();
    snapshot.voxel_edit_ledger_revision =
        voxel_edit_ledger.revision_for_world(&target.world_id);
    snapshot.voxel_inventory_schema_version = CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION;
    snapshot.voxel_inventory = voxel_inventory.clone();
    snapshot.voxel_fluid_ledger_schema_version = CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION;
    snapshot.voxel_fluid_ledger_revision =
        voxel_fluid_ledger.revision_for_world(&target.world_id);
    snapshot.settled_fluids = voxel_fluid_ledger
        .entries_for_world(&target.world_id)
        .into_iter()
        .map(|(position, record)| PersistedVoxelFluidCell {
            position: [position.x, i64::from(position.y), position.z],
            record,
        })
        .collect();
    // Preserve per-owner scheduler checkpoints even while the production profile set is
    // unavailable. The dormant FixedUpdate path must not erase a previously durable queue,
    // frontier, fairness cursor or tick just because no admitted profiles are mounted.
    snapshot.fluid_runtime_checkpoint_schema_version =
        CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION;
    snapshot.fluid_runtime_checkpoints = previous_state.fluid_runtime_checkpoints.clone();
    if let Some(coordinator) = fluid_runtime_coordinator.as_deref() {
        for checkpoint in coordinator.persisted_checkpoints(&target.world_id) {
            if let Some(previous) = snapshot.fluid_runtime_checkpoints.iter_mut().find(|saved| {
                saved.owner_identity.world_id == checkpoint.owner_identity.world_id
                    && saved.owner_identity.terrain_coord == checkpoint.owner_identity.terrain_coord
                    && saved.owner_identity.source_chunk_origin == checkpoint.owner_identity.source_chunk_origin
            }) {
                *previous = checkpoint;
            } else {
                snapshot.fluid_runtime_checkpoints.push(checkpoint);
            }
        }
        snapshot.fluid_runtime_checkpoints.sort_unstable_by_key(|checkpoint| {
            (
                checkpoint.owner_identity.world_id.clone(),
                checkpoint.owner_identity.terrain_coord,
                checkpoint.owner_identity.source_chunk_origin,
            )
        });
    }

    for (id, transform, linear_velocity, angular_velocity) in &bodies {
        snapshot.bodies.insert(
            id.0.clone(),
            PersistedBodyState {
                translation_m: transform.translation.to_array(),
                rotation_xyzw: transform.rotation.to_array(),
                linear_velocity_m_s: linear_velocity.0.to_array(),
                angular_velocity_rad_s: angular_velocity.0.to_array(),
            },
        );
    }

    for (id, fragment, transform, linear_velocity, angular_velocity) in &fragments {
        snapshot.fragments.insert(
            id.0.clone(),
            PersistedFragmentState {
                chunk_id: fragment.chunk_id.clone(),
                definition_id: fragment.definition_id.clone(),
                half_extents_m: fragment.half_extents_m,
                translation_m: transform.translation.to_array(),
                rotation_xyzw: transform.rotation.to_array(),
                linear_velocity_m_s: linear_velocity.0.to_array(),
                angular_velocity_rad_s: angular_velocity.0.to_array(),
            },
        );
    }

    if let Err(reason) = snapshot.validate_fluid_runtime_checkpoint_updates_from(&previous_state) {
        error!("Could not safely snapshot settled-fluid runtime checkpoints: {reason}");
        menu_feedback.message =
            format!("Save failed to preserve settled-fluid runtime checkpoint: {reason}");
        menu_feedback.tone = MenuFeedbackTone::Notice;
        return;
    }

    match snapshot.write_atomic(&target.state_path) {
        Ok(()) => {
            // The primary now durably contains the merged donor frontier and the exact
            // sequence-bound wake receipts. Only now may the in-memory queue acknowledge them.
            if let Some(coordinator) = fluid_runtime_coordinator.as_deref_mut() {
                coordinator.acknowledge_after_durable_checkpoint(&target.world_id);
            }
            // The in-memory previous state is the monotonic baseline for every subsequent save.
            *previous_state = snapshot.clone();
            let message = format!(
                "Saved {} body states, {} fragments, {} excavated terrain columns, and {} edited voxel blocks.",
                snapshot.bodies.len(),
                snapshot.fragments.len(),
                snapshot.block_excavations.len(),
                snapshot.voxel_edits.len()
            );
            info!(
                "{message} {} damage records saved to '{}'",
                snapshot.fractured.len() + snapshot.broken_bonds.len(),
                target.state_path.display()
            );
            menu_feedback.message = message;
            menu_feedback.tone = MenuFeedbackTone::Success;
        }
        Err(error) => {
            error!(
                "Could not save world state to '{}': {error:#}",
                target.state_path.display()
            );
            menu_feedback.message =
                "Save failed. Check the application log for the error details.".to_owned();
            menu_feedback.tone = MenuFeedbackTone::Notice;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use bevy::prelude::*;

    use crate::{
        blocks::BlockWorld,
        config::RuntimeConfig,
        engine::AppMode,
        physics::DestructionJournal,
        ui::{MenuFeedback, MenuFeedbackTone},
        voxel::{
            BlockPosition, BlockStateKey, FluidKind, NamespacedId,
            VOXEL_ITEM_CATALOGUE_TARGET_VERSION, VoxelEditLedger, VoxelFluidLedger,
            VoxelFluidRecord, VoxelFluidValue, VoxelInventory, VoxelItemRegistry,
        },
        world::WorldOrigin,
    };

    use super::{
        CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION, CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION,
        PersistedBlockCell, PersistedBodyState, WorldSaveTarget, WorldStateFile,
        preserve_unavailable_legacy_block_data, save_world_on_f5,
    };

    fn unique_save_path(label: &str) -> PathBuf {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "physics-sandbox-{label}-{}-{timestamp}.json",
            std::process::id()
        ))
    }

    fn cleanup_save_files(path: &Path) {
        for candidate in [
            path.to_owned(),
            path.with_extension("json.tmp"),
            path.with_extension("json.prev"),
            path.with_extension("json.prev.tmp"),
            path.with_extension("json.bak"),
        ] {
            let _ = std::fs::remove_file(candidate);
        }
    }

    #[test]
    fn f5_save_is_available_in_simulation_but_not_in_world_library() {
        use crate::engine::AppMode;

        assert!(super::can_save_world(AppMode::Simulation, true));
        assert!(!super::can_save_world(AppMode::Simulation, false));
        assert!(!super::can_save_world(AppMode::WorldLibrary, true));
    }

    #[test]
    fn save_snapshot_can_preserve_dynamic_states_for_unloaded_chunks() {
        let mut previous = WorldStateFile::new("test-world".to_owned());
        previous.bodies.insert(
            "voxel:chunk_a:1:2:3".to_owned(),
            PersistedBodyState {
                translation_m: [8.0, 3.0, -2.0],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                linear_velocity_m_s: [1.0, 0.0, 0.0],
                angular_velocity_rad_s: [0.0; 3],
            },
        );
        let snapshot = previous.clone();

        assert_eq!(
            snapshot.bodies["voxel:chunk_a:1:2:3"].translation_m,
            [8.0, 3.0, -2.0]
        );
        assert_eq!(
            snapshot.bodies["voxel:chunk_a:1:2:3"].linear_velocity_m_s,
            [1.0, 0.0, 0.0]
        );
    }

    #[test]
    fn unavailable_legacy_parcels_and_inventory_survive_an_unchanged_column_snapshot() {
        let mut previous = WorldStateFile::new("test-world".to_owned());
        previous.block_cells = vec![
            PersistedBlockCell {
                coordinate_xz: [1, -2],
                block_id: "known:soil".to_owned(),
                mass_units: 0.75,
            },
            PersistedBlockCell {
                coordinate_xz: [1, -2],
                block_id: "missing:modded_rock".to_owned(),
                mass_units: 0.125,
            },
            PersistedBlockCell {
                coordinate_xz: [3, 4],
                block_id: "known:soil".to_owned(),
                mass_units: 1.0,
            },
        ];
        previous
            .block_inventory
            .insert("missing:modded_rock".to_owned(), 0.375);

        let current_cells = vec![
            PersistedBlockCell {
                coordinate_xz: [1, -2],
                block_id: "known:soil".to_owned(),
                mass_units: 0.75,
            },
            PersistedBlockCell {
                coordinate_xz: [3, 4],
                block_id: "known:soil".to_owned(),
                mass_units: 1.25,
            },
        ];
        let mut current_inventory = std::collections::BTreeMap::new();
        current_inventory.insert("known:soil".to_owned(), 0.5);
        let known = std::collections::HashSet::from(["known:soil".to_owned()]);

        let (cells, inventory) = preserve_unavailable_legacy_block_data(
            &previous,
            current_cells,
            current_inventory,
            &known,
        )
        .expect("unchanged unresolved columns should be preserved");

        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0].coordinate_xz, [1, -2]);
        assert_eq!(cells[0].block_id, "known:soil");
        assert_eq!(cells[0].mass_units, 0.75);
        assert_eq!(cells[1].coordinate_xz, [1, -2]);
        assert_eq!(cells[1].block_id, "missing:modded_rock");
        assert_eq!(cells[1].mass_units, 0.125);
        assert_eq!(cells[2].coordinate_xz, [3, 4]);
        assert_eq!(cells[2].mass_units, 1.25);
        assert_eq!(inventory["known:soil"], 0.5);
        assert_eq!(inventory["missing:modded_rock"], 0.375);
    }

    #[test]
    fn save_snapshot_fails_closed_when_a_column_with_unavailable_legacy_parcels_changes() {
        let mut previous = WorldStateFile::new("test-world".to_owned());
        previous.block_cells = vec![
            PersistedBlockCell {
                coordinate_xz: [-1, 2],
                block_id: "known:soil".to_owned(),
                mass_units: 0.75,
            },
            PersistedBlockCell {
                coordinate_xz: [-1, 2],
                block_id: "missing:modded_rock".to_owned(),
                mass_units: 0.125,
            },
        ];
        let changed_current = vec![PersistedBlockCell {
            coordinate_xz: [-1, 2],
            block_id: "known:soil".to_owned(),
            mass_units: 0.5,
        }];
        let known = std::collections::HashSet::from(["known:soil".to_owned()]);

        let result = preserve_unavailable_legacy_block_data(
            &previous,
            changed_current,
            std::collections::BTreeMap::new(),
            &known,
        );
        assert!(
            result.is_err(),
            "F5 must refuse to rewrite an unresolved mixed column from an incomplete runtime projection"
        );
    }

    #[test]
    fn f5_system_persists_only_the_active_world_voxel_edits() {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let config = RuntimeConfig::load(
            project_root.join("data"),
            project_root.join("assets"),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("checked-in voxel world configuration should load");
        let world_id = config.world.id.clone();
        let save_path = unique_save_path("f5-voxel-edits");
        let item_registry = VoxelItemRegistry::from_json(
            include_str!("../../data/voxel_item_catalogue.json"),
            VOXEL_ITEM_CATALOGUE_TARGET_VERSION,
        )
        .unwrap();
        let mut voxel_inventory = VoxelInventory::default();
        voxel_inventory
            .insert(
                &NamespacedId::parse("minecraft:stone").unwrap(),
                12,
                0,
                &item_registry,
            )
            .unwrap();
        voxel_inventory
            .insert(
                &NamespacedId::parse("minecraft:diamond_pickaxe").unwrap(),
                1,
                0,
                &item_registry,
            )
            .unwrap();
        voxel_inventory
            .add_enchantment_to_slot(
                1,
                NamespacedId::parse("minecraft:silk_touch").unwrap(),
                1,
                &item_registry,
            )
            .unwrap();

        let mut ledger = VoxelEditLedger::default();
        ledger
            .record(
                &world_id,
                BlockPosition {
                    x: -1,
                    y: -17,
                    z: 4,
                },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .expect("active-world edit should be recorded");
        ledger
            .record(
                &world_id,
                BlockPosition {
                    x: -128,
                    y: -64,
                    z: 127,
                },
                BlockStateKey::air(),
            )
            .expect("active-world break should be recorded explicitly as air");
        ledger
            .record(
                &world_id,
                BlockPosition {
                    x: -1,
                    y: -17,
                    z: 4,
                },
                BlockStateKey::simple("minecraft:oak_planks").unwrap(),
            )
            .expect("re-editing an existing cell should advance the ledger without adding an overlay entry");
        ledger
            .record(
                "unrelated-world",
                BlockPosition { x: 8, y: 12, z: 3 },
                BlockStateKey::simple("minecraft:dirt").unwrap(),
            )
            .expect("unrelated-world edit should be recorded");

        let mut voxel_fluid_ledger = VoxelFluidLedger::default();
        voxel_fluid_ledger
            .restore_world_if_absent(
                &world_id,
                7,
                [
                    (
                        BlockPosition { x: -128, y: -64, z: 127 },
                        VoxelFluidRecord {
                            block_state: BlockStateKey::simple("minecraft:water").unwrap(),
                            value: VoxelFluidValue { kind: FluidKind::Water, level: 4, source: false },
                        },
                    ),
                ],
            )
            .expect("settled fluid sidecar should be seeded for the active world");
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::F5);

        let mut app = App::new();
        app.insert_resource(keys)
            .insert_resource(State::new(AppMode::Simulation))
            .insert_resource(config)
            .insert_resource(WorldSaveTarget {
                world_id: world_id.clone(),
                state_path: save_path.clone(),
            })
            .insert_resource(MenuFeedback::default())
            .insert_resource(WorldStateFile::new(world_id.clone()))
            .insert_resource(ledger)
            .insert_resource(voxel_fluid_ledger)
            .insert_resource(WorldOrigin::default())
            .insert_resource(DestructionJournal::default())
            .insert_resource(BlockWorld::default())
            .insert_resource(voxel_inventory)
            .add_systems(Update, save_world_on_f5);

        app.update();

        let feedback = app.world().resource::<MenuFeedback>();
        assert_eq!(feedback.tone, MenuFeedbackTone::Success);
        assert!(feedback.message.contains("2 edited voxel blocks"));

        let saved = WorldStateFile::load_or_default(&save_path, &world_id)
            .expect("F5 system output should reload through the normal save loader");
        assert_eq!(
            saved.format_version,
            super::state::CURRENT_WORLD_STATE_FORMAT_VERSION
        );
        assert_eq!(
            saved.voxel_edit_overlay_schema_version,
            CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
        );
        assert_eq!(saved.voxel_edits.len(), 2);
        assert_eq!(saved.voxel_edit_ledger_revision, 3);
        assert_eq!(
            saved.voxel_fluid_ledger_schema_version,
            CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION
        );
        assert_eq!(saved.voxel_fluid_ledger_revision, 7);
        assert_eq!(saved.settled_fluids.len(), 1);
        assert_eq!(saved.settled_fluids[0].position, [-128, -64, 127]);
        assert_eq!(saved.settled_fluids[0].record.value.level, 4);
        assert_eq!(
            saved.voxel_inventory_schema_version,
            super::CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION
        );
        assert_eq!(
            saved.voxel_inventory.slot(0).unwrap().item_id.to_string(),
            "minecraft:stone"
        );
        assert_eq!(saved.voxel_inventory.slot(0).unwrap().count, 12);
        let saved_pickaxe = saved.voxel_inventory.slot(1).unwrap();
        assert_eq!(
            saved_pickaxe.item_id.to_string(),
            "minecraft:diamond_pickaxe"
        );
        assert_eq!(
            saved_pickaxe.enchantment_level(&NamespacedId::parse("minecraft:silk_touch").unwrap()),
            Some(1)
        );
        assert!(saved.voxel_edits.iter().any(|edit| {
            edit.position == [-1, -17, 4]
                && edit.state == BlockStateKey::simple("minecraft:oak_planks").unwrap()
        }));
        assert!(saved.voxel_edits.iter().any(|edit| {
            edit.position == [-128, -64, 127] && edit.state == BlockStateKey::air()
        }));

        // Startup restoration must retain the exact overwrite history, not just the two
        // latest-value position records. The next edit therefore advances from revision 3.
        let mut restored_ledger = VoxelEditLedger::default();
        saved.restore_voxel_edit_ledger(&mut restored_ledger).unwrap();
        assert_eq!(restored_ledger.edited_block_count(&world_id), 2);
        assert_eq!(restored_ledger.revision_for_world(&world_id), 3);
        assert_eq!(
            restored_ledger
                .record(
                    &world_id,
                    BlockPosition { x: 32, y: -8, z: -16 },
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                )
                .unwrap(),
            4
        );

        // Schema v1 had no durable cursor. Migration can recover only the number of
        // unique saved records; it must not claim to reconstruct overwritten edit history.
        let legacy_path = unique_save_path("f5-voxel-edits-schema-v1-migration");
        let mut legacy = serde_json::to_value(&saved).unwrap();
        legacy["voxel_edit_overlay_schema_version"] = serde_json::json!(1);
        legacy.as_object_mut().unwrap().remove("voxel_edit_ledger_revision");
        std::fs::write(&legacy_path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();
        let migrated = WorldStateFile::load_or_default(&legacy_path, &world_id).unwrap();
        assert_eq!(
            migrated.voxel_edit_overlay_schema_version,
            CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
        );
        assert_eq!(migrated.voxel_edit_ledger_revision, 2);
        assert_eq!(migrated.voxel_edits.len(), 2);

        // A schema-v2 cursor is authoritative and therefore cannot be silently repaired.
        let invalid_path = unique_save_path("f5-voxel-edits-invalid-schema-v2-cursor");
        let mut invalid = serde_json::to_value(&saved).unwrap();
        invalid["voxel_edit_ledger_revision"] = serde_json::json!(1);
        std::fs::write(&invalid_path, serde_json::to_vec_pretty(&invalid).unwrap()).unwrap();
        assert!(
            WorldStateFile::load_or_default(&invalid_path, &world_id)
                .unwrap_err()
                .to_string()
                .contains("below its 2 saved records")
        );

        cleanup_save_files(&legacy_path);
        cleanup_save_files(&invalid_path);
        cleanup_save_files(&save_path);
    }

    #[test]
    fn f5_failure_never_reports_a_disk_persistent_save() {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let config = RuntimeConfig::load(
            project_root.join("data"),
            project_root.join("assets"),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("checked-in voxel world configuration should load");
        let world_id = config.world.id.clone();
        let blocking_parent = unique_save_path("f5-failure-parent");
        std::fs::write(&blocking_parent, b"this path is a file, not a directory")
            .expect("isolated save-path blocker should be created");
        let save_path = blocking_parent.join("world.json");

        let mut ledger = VoxelEditLedger::default();
        ledger
            .record(
                &world_id,
                BlockPosition {
                    x: -1,
                    y: -17,
                    z: 4,
                },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .expect("active-world edit should be recorded in memory");

        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::F5);

        let mut app = App::new();
        app.insert_resource(keys)
            .insert_resource(State::new(AppMode::Simulation))
            .insert_resource(config)
            .insert_resource(WorldSaveTarget {
                world_id: world_id.clone(),
                state_path: save_path.clone(),
            })
            .insert_resource(MenuFeedback::default())
            .insert_resource(WorldStateFile::new(world_id.clone()))
            .insert_resource(ledger)
            .insert_resource(VoxelFluidLedger::default())
            .insert_resource(WorldOrigin::default())
            .insert_resource(DestructionJournal::default())
            .insert_resource(BlockWorld::default())
            .insert_resource(VoxelInventory::default())
            .add_systems(Update, save_world_on_f5);

        app.update();

        let feedback = app.world().resource::<MenuFeedback>();
        assert_eq!(feedback.tone, MenuFeedbackTone::Notice);
        assert!(feedback.message.contains("Save failed"));
        assert!(!feedback.message.starts_with("Saved"));
        assert!(
            !save_path.exists(),
            "a failed F5 write must not create a save"
        );

        std::fs::remove_file(&blocking_parent).expect("isolated blocker should be removed");
    }
}
