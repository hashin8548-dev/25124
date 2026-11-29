use bevy::{math::DVec3, prelude::*};

use crate::{config::RuntimeConfig, grid::GridSpec};

/// Installs the validated, application-wide spatial grid specification.
///
/// The resource is refreshed only when RuntimeConfig changes. It creates no entities for
/// empty cells and performs no per-frame spatial work.
pub struct GridPlugin;

impl Plugin for GridPlugin {
    fn build(&self, app: &mut App) {
        let settings = app.world().resource::<RuntimeConfig>().engine.grid;
        let grid = GridSpec::new(
            settings.cell_size_world_units,
            DVec3::from_array(settings.origin_absolute_world_units),
        )
        .expect("grid settings are validated before the engine plugin is installed");

        app.insert_resource(grid)
            .add_systems(PreUpdate, sync_grid_spec);
    }
}

fn sync_grid_spec(config: Res<RuntimeConfig>, mut grid: ResMut<GridSpec>) {
    if !config.is_changed() {
        return;
    }

    let settings = config.engine.grid;
    let Ok(updated) = GridSpec::new(
        settings.cell_size_world_units,
        DVec3::from_array(settings.origin_absolute_world_units),
    ) else {
        // Runtime configuration is validated before replacement. Preserve the last known-good
        // resource if a future caller bypasses that validation boundary.
        warn!("Ignoring invalid runtime grid settings");
        return;
    };

    grid.set_if_neq(updated);
}
