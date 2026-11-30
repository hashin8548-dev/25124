use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    camera::{Exposure, Hdr},
    core_pipeline::tonemapping::Tonemapping,
    input::mouse::AccumulatedMouseMotion,
    light::AtmosphereEnvironmentMapLight,
    math::DVec3,
    pbr::{AtmosphereMode, AtmosphereSettings},
    post_process::bloom::Bloom,
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};

use crate::{
    config::RuntimeConfig, engine::AppMode, environment::CloudRenderSettings, world::WorldOrigin,
};

const TERRAIN_SPAWN_CLEARANCE_M: f64 = 2.0;

fn camera_spawn_position_absolute(config: &RuntimeConfig) -> DVec3 {
    let configured = DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from));
    let surface_height = crate::terrain::sample_surface_height(config, configured.x, configured.z);
    ensure_camera_clearance(configured, surface_height)
}

fn ensure_camera_clearance(mut spawn: DVec3, surface_height: Option<f64>) -> DVec3 {
    if let Some(height) = surface_height.filter(|height| height.is_finite()) {
        spawn.y = spawn.y.max(height + TERRAIN_SPAWN_CLEARANCE_M);
    }
    spawn
}

#[derive(Component, Debug)]
pub struct FreeFlyCamera {
    pub(crate) yaw_radians: f32,
    pub(crate) pitch_radians: f32,
}

pub(super) fn spawn_camera(
    mut commands: Commands,
    config: Res<RuntimeConfig>,
    origin: Res<WorldOrigin>,
) {
    let camera = &config.engine.camera;
    let yaw = camera.yaw_degrees.to_radians();
    let pitch = camera.pitch_degrees.to_radians();

    let atmosphere_settings = AtmosphereSettings {
        rendering_method: AtmosphereMode::Raymarched,
        sky_max_samples: 64,
        ..default()
    };

    commands.spawn((
        Camera3d::default(),
        Hdr,
        Projection::Perspective(PerspectiveProjection {
            far: camera.far_clip_distance_m,
            ..default()
        }),
        CloudRenderSettings::default(),
        atmosphere_settings,
        Msaa::Off,
        TemporalAntiAliasing::default(),
        AtmosphereEnvironmentMapLight::default(),
        Exposure { ev100: 13.0 },
        Tonemapping::AcesFitted,
        Bloom::NATURAL,
        FreeFlyCamera {
            yaw_radians: yaw,
            pitch_radians: pitch,
        },
        Transform {
            translation: (camera_spawn_position_absolute(&config) - origin.0).as_vec3(),
            rotation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0),
            ..default()
        },
    ));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn move_camera(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    time: Res<Time>,
    config: Res<RuntimeConfig>,
    menu: Res<crate::ui::MenuState>,
    console: Res<crate::console::ConsoleState>,
    mode: Res<State<AppMode>>,
    mut cameras: Query<(&mut Transform, &mut FreeFlyCamera)>,
) {
    if menu.visible || console.open {
        return;
    }

    let settings = &config.engine.camera;
    let mouse_look =
        *mode.get() == AppMode::Simulation || mouse_buttons.pressed(MouseButton::Right);
    let delta = if mouse_look {
        mouse_motion.delta * settings.mouse_radians_per_pixel
    } else {
        Vec2::ZERO
    };

    for (mut transform, mut controller) in &mut cameras {
        controller.yaw_radians -= delta.x;
        controller.pitch_radians =
            (controller.pitch_radians - delta.y).clamp(-1.553_343, 1.553_343);

        transform.rotation = Quat::from_euler(
            EulerRot::YXZ,
            controller.yaw_radians,
            controller.pitch_radians,
            0.0,
        );

        // In gameplay the camera is positioned by the character-follow system. Mouse input
        // updates only the independent camera/aim orientation; it never translates the player.
        if *mode.get() == AppMode::Simulation {
            continue;
        }

        let forward = transform.forward().as_vec3();
        let right = transform.right().as_vec3();
        let mut movement = Vec3::ZERO;

        if keys.pressed(KeyCode::KeyW) {
            movement += forward;
        }
        if keys.pressed(KeyCode::KeyS) {
            movement -= forward;
        }
        if keys.pressed(KeyCode::KeyD) {
            movement += right;
        }
        if keys.pressed(KeyCode::KeyA) {
            movement -= right;
        }
        if keys.pressed(KeyCode::Space) {
            movement += Vec3::Y;
        }
        if keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight) {
            movement -= Vec3::Y;
        }

        let sprint = if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
            settings.sprint_multiplier
        } else {
            1.0
        };

        transform.translation +=
            movement.normalize_or_zero() * settings.move_speed_m_s * sprint * time.delta_secs();
    }
}

/// Reposition the already-created camera when the selected world's settings change.
pub(super) fn sync_camera_settings(
    config: Res<RuntimeConfig>,
    origin: Res<WorldOrigin>,
    mut cameras: Query<(&mut Transform, &mut FreeFlyCamera)>,
) {
    if !config.is_changed() {
        return;
    }

    let camera = &config.engine.camera;
    let yaw = camera.yaw_degrees.to_radians();
    let pitch = camera
        .pitch_degrees
        .to_radians()
        .clamp(-1.553_343, 1.553_343);
    for (mut transform, mut controller) in &mut cameras {
        controller.yaw_radians = yaw;
        controller.pitch_radians = pitch;
        transform.translation = (camera_spawn_position_absolute(&config) - origin.0).as_vec3();
        transform.rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
    }
}

/// Right mouse button temporarily captures the cursor for predictable camera look.
pub(super) fn update_cursor_grab(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    menu: Res<crate::ui::MenuState>,
    console: Res<crate::console::ConsoleState>,
    mode: Res<State<AppMode>>,
    mut cursors: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    let Ok(mut cursor) = cursors.single_mut() else {
        return;
    };

    let captured = !menu.visible
        && !console.open
        && (*mode.get() == AppMode::Simulation || mouse_buttons.pressed(MouseButton::Right));
    let (visible, grab_mode) = if captured {
        (false, CursorGrabMode::Locked)
    } else {
        (true, CursorGrabMode::None)
    };

    if cursor.visible != visible {
        cursor.visible = visible;
    }
    if cursor.grab_mode != grab_mode {
        cursor.grab_mode = grab_mode;
    }
}

#[cfg(test)]
mod tests {
    use bevy::math::DVec3;

    use super::ensure_camera_clearance;

    #[test]
    fn natural_terrain_camera_spawn_is_raised_above_the_surface() {
        let configured = DVec3::new(7.0, 5.0, 10.0);
        assert_eq!(
            ensure_camera_clearance(configured, Some(24.0)),
            DVec3::new(7.0, 26.0, 10.0)
        );
    }

    #[test]
    fn camera_spawn_above_surface_and_non_terrain_spawn_are_preserved() {
        let configured = DVec3::new(7.0, 40.0, 10.0);
        assert_eq!(ensure_camera_clearance(configured, Some(24.0)), configured);
        assert_eq!(ensure_camera_clearance(configured, None), configured);
    }

    #[test]
    fn non_finite_surface_sample_does_not_modify_camera_spawn() {
        let configured = DVec3::new(7.0, 5.0, 10.0);
        assert_eq!(
            ensure_camera_clearance(configured, Some(f64::NAN)),
            configured
        );
    }
}
