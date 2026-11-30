use bevy::prelude::*;

use crate::environment::EnvironmentPlugin;

pub struct RenderingPlugin;

impl Plugin for RenderingPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EnvironmentPlugin);
    }
}
