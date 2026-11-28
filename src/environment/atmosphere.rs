use bevy::{
    light::{Atmosphere, atmosphere::ScatteringMedium},
    math::DVec3,
    prelude::*,
};

use crate::world::WorldOrigin;

#[derive(Component)]
struct CameraCenteredAtmosphere;

/// Install Bevy's physically based Earth atmosphere. The sandbox uses a very large flat
/// platform rather than spherical terrain, so the atmosphere's local planet center follows
/// the active camera horizontally while retaining the global sea-level plane.
pub(super) fn spawn_earth_atmosphere(
    mut commands: Commands,
    mut scattering_media: ResMut<Assets<ScatteringMedium>>,
) {
    let earth_medium = scattering_media.add(ScatteringMedium::earth(256, 256));
    let atmosphere = Atmosphere::earth(earth_medium);
    let initial_center = Vec3::NEG_Y * atmosphere.inner_radius;

    commands.spawn((
        CameraCenteredAtmosphere,
        atmosphere,
        Transform::from_translation(initial_center),
    ));
}

/// Keep the atmosphere centered under the active camera.
///
/// WorldOrigin maps rebased local coordinates back to absolute coordinates. The atmosphere
/// center's absolute X/Z follows the camera, while its absolute Y remains one Earth radius
/// below sea level. Updating before transform propagation makes the new center available to
/// Bevy's atmosphere extraction in the same frame.
pub(super) fn follow_camera(
    origin: Res<WorldOrigin>,
    cameras: Query<&Transform, (With<Camera3d>, Without<CameraCenteredAtmosphere>)>,
    mut atmospheres: Query<(&Atmosphere, &mut Transform), With<CameraCenteredAtmosphere>>,
) {
    let Ok(camera) = cameras.single() else {
        return;
    };

    for (atmosphere, mut transform) in &mut atmospheres {
        let Some(center) = camera_centered_atmosphere_translation(
            camera.translation,
            origin.0,
            atmosphere.inner_radius,
        ) else {
            continue;
        };

        if transform.translation != center {
            transform.translation = center;
        }
    }
}

fn camera_centered_atmosphere_translation(
    camera_local_position: Vec3,
    world_origin: DVec3,
    inner_radius_m: f32,
) -> Option<Vec3> {
    if !camera_local_position.is_finite()
        || !world_origin.is_finite()
        || !inner_radius_m.is_finite()
        || inner_radius_m <= 0.0
    {
        return None;
    }

    // Absolute sea level is Y=0. Convert the Earth center back into the current local frame.
    let center_y = (-world_origin.y - f64::from(inner_radius_m)) as f32;
    if !center_y.is_finite() {
        return None;
    }

    Some(Vec3::new(
        camera_local_position.x,
        center_y,
        camera_local_position.z,
    ))
}

#[cfg(test)]
mod tests {
    use super::camera_centered_atmosphere_translation;
    use bevy::{math::DVec3, prelude::Vec3};

    #[test]
    fn atmosphere_tracks_camera_across_large_horizontal_world_coordinates() {
        let camera_local = Vec3::new(32.0, 7.0, -64.0);
        let world_origin = DVec3::new(120_000_000.0, 0.0, -90_000_000.0);
        let inner_radius = 6_371_000.0;

        let center =
            camera_centered_atmosphere_translation(camera_local, world_origin, inner_radius)
                .expect("finite camera and origin should produce an atmosphere center");

        assert_eq!(center.x, camera_local.x);
        assert_eq!(center.z, camera_local.z);
        assert_eq!(center.y, -inner_radius);

        let camera_absolute = world_origin + camera_local.as_dvec3();
        let center_absolute = world_origin + center.as_dvec3();
        assert!((camera_absolute.x - center_absolute.x).abs() < 1.0e-6);
        assert!((camera_absolute.z - center_absolute.z).abs() < 1.0e-6);
        assert!(
            (camera_absolute.y - center_absolute.y - f64::from(inner_radius) - 7.0).abs()
                < 1.0e-6
        );
    }

    #[test]
    fn atmosphere_center_remains_at_global_sea_level_after_vertical_rebasing() {
        let world_origin = DVec3::new(0.0, 2_048.0, 0.0);
        let camera_local = Vec3::new(0.0, 12.0, 0.0);
        let inner_radius = 6_371_000.0;

        let center =
            camera_centered_atmosphere_translation(camera_local, world_origin, inner_radius)
                .expect("finite camera and origin should produce an atmosphere center");

        let center_absolute_y = world_origin.y + f64::from(center.y);
        assert!((center_absolute_y + f64::from(inner_radius)).abs() < 0.5);
    }

    #[test]
    fn atmosphere_center_rejects_non_finite_inputs() {
        assert!(
            camera_centered_atmosphere_translation(
                Vec3::splat(f32::NAN),
                DVec3::ZERO,
                6_371_000.0,
            )
            .is_none()
        );
    }
}
