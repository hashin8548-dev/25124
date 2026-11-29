use bevy::{math::DVec3, prelude::*};

use crate::{config::RuntimeConfig, grid::GridSpec};

/// Installs the validated, application-wide spatial grid specification.
///
/// The grid is immutable runtime configuration; it has no per-frame systems and creates no
/// entities for empty cells.
pub struct GridPlugin;

impl Plugin for GridPlugin {
    fn build(&self, app: &mut App) {
        let settings = app.world().resource::<RuntimeConfig>().engine.grid;
        let grid = GridSpec::new(
            settings.cell_size_world_units,
            DVec3::from_array(settings.origin_absolute_world_units),
        )
        .expect("grid settings are validated before the engine plugin is installed");

        app.insert_resource(grid);
    }
}
