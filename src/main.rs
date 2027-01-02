mod blocks;
mod camera;
mod config;
mod console;
mod engine;
mod entity;
pub(crate) mod environment;
pub mod grid;
pub mod liquid;
mod performance;
mod persistence;
mod physics;
mod rendering;
mod terrain;
mod texture_utils;
mod ui;
pub mod voxel;
mod world;

use anyhow::{Error, Result};
use bevy::{
    asset::{AssetMode, AssetPlugin},
    math::DVec3,
    prelude::*,
};

use crate::{
    config::{BodyType, RuntimeConfig, WorldLibrary},
    engine::{AppMode, EnginePlugin},
    persistence::WorldStateFile,
    ui::HumanSmokeTestMenuOverride,
    voxel::{VoxelEditLedger, VoxelFluidLedger},
    world::{WorldOrigin, parse_voxel_instance_id},
};

fn main() {
    if let Err(error) = run() {
        eprintln!("Fatal startup error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    #[cfg(debug_assertions)]
    if std::env::args().any(|argument| argument == "--owner-pbr-review") {
        blocks::owner_pbr_windowed_review::run_owner_pbr_review()?;
        return Ok(());
    }

    let human_smoke_test = std::env::args().any(|argument| argument == "--human-smoke-test");
    let Some(config) = RuntimeConfig::from_environment()? else {
        return Ok(());
    };
    let start_in_library = config.start_in_library;
    let diagnostics_enabled = config.diagnostics_enabled;
    let world_state = if start_in_library {
        // The first valid world only bootstraps shared engine/content settings. Do not read its
        // save file until the user explicitly selects it in the library.
        WorldStateFile::new(config.world.id.clone())
    } else {
        let state = WorldStateFile::load_or_default_with_grid(
            &config.paths.world_state,
            &config.world.id,
            config.engine.grid.cell_size_world_units,
        )?;
        report_saved_state_compatibility(&config, &state);
        state
    };
    let mut voxel_edit_ledger = VoxelEditLedger::default();
    let mut voxel_fluid_ledger = VoxelFluidLedger::default();
    if !start_in_library {
        voxel_edit_ledger
            .restore_world_if_absent(
                &world_state.world_id,
                world_state
                    .voxel_edits
                    .iter()
                    .map(|edit| (edit.position, edit.state.clone())),
            )
            .map_err(Error::msg)?;
        world_state
            .restore_voxel_fluid_ledger(&mut voxel_fluid_ledger)
            .map_err(Error::msg)?;
    }
    let world_origin = WorldOrigin(DVec3::from_array(world_state.origin_m));
    let library = WorldLibrary::discover(&config.paths.project_root)?;
    for warning in &library.warnings {
        warn!("World library entry was skipped: {warning}");
    }
    let asset_root = config.paths.assets_dir.to_string_lossy().into_owned();

    let mut app = App::new();
    app.insert_resource(config)
        .insert_resource(library)
        .insert_resource(world_state)
        .insert_resource(voxel_edit_ledger)
        .insert_resource(voxel_fluid_ledger)
        .insert_resource(world_origin)
        .add_plugins(DefaultPlugins.set(AssetPlugin {
            file_path: asset_root,
            // Material KTX2 assets are compiled offline and loaded directly.
            // Do not copy or recompress them through the runtime AssetProcessor.
            mode: AssetMode::Unprocessed,
            ..default()
        }))
        .add_plugins(EnginePlugin);

    if diagnostics_enabled {
        app.add_plugins(performance::PerformanceDiagnosticsPlugin);
    }

    if !start_in_library || human_smoke_test {
        app.insert_resource(NextState::Pending(AppMode::Simulation));
    }
    if human_smoke_test {
        app.insert_resource(HumanSmokeTestMenuOverride);
        entity::enable_human_smoke_test(&mut app);
    }
    app.run();

    Ok(())
}

fn report_saved_state_compatibility(config: &RuntimeConfig, world_state: &WorldStateFile) {
    for id in world_state.bodies.keys() {
        if let Some((chunk_id, coordinate)) = parse_voxel_instance_id(id)
            && config.chunks.iter().any(|chunk| {
                chunk.id == chunk_id
                    && coordinate[0] < chunk.dimensions[0]
                    && coordinate[1] < chunk.dimensions[1]
                    && coordinate[2] < chunk.dimensions[2]
            })
        {
            continue;
        }

        let Some(instance) = config
            .world
            .objects
            .iter()
            .find(|instance| instance.id == *id)
        else {
            eprintln!(
                "Warning: save contains unresolved object id '{id}'. Its state is preserved for content that may be loaded later."
            );
            continue;
        };

        let definition = config
            .components
            .definitions
            .get(&instance.definition)
            .expect("world definitions are validated before app startup");
        if matches!(definition.body_type, BodyType::Static) {
            eprintln!(
                "Warning: ignoring persisted state for static object '{id}'; its transform is authored by the world manifest. The stale record will be removed on the next save."
            );
        }
    }
}
