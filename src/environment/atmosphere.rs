use bevy::{
    light::{Atmosphere, atmosphere::ScatteringMedium},
    prelude::*,
};

/// Install Bevy's physically based Earth atmosphere. The default atmosphere transform
/// places the planet center one Earth radius below the world origin, aligning the surface
/// with the sandbox's Y=0 ground plane.
pub(super) fn spawn_earth_atmosphere(
    mut commands: Commands,
    mut scattering_media: ResMut<Assets<ScatteringMedium>>,
) {
    let earth_medium = scattering_media.add(ScatteringMedium::earth(256, 256));
    commands.spawn(Atmosphere::earth(earth_medium));
}
