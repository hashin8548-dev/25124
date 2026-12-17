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
    let camera_position_absolute =
        DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from));
    let camera_position_local = (camera_position_absolute - origin.0).as_vec3();
    let atmosphere_settings = AtmosphereSettings {
        // Ground-level gameplay stays inside the atmosphere. Bevy's LUT integration
        // is its high-performance path for this use case; ray marching is intended for
        // cinematic/orbital views and sharper volumetric-shadow accuracy.
        rendering_method: AtmosphereMode::LookupTexture,
        sky_max_samples: 16,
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
            translation: camera_position_local,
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
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let _performance_timer = performance_timer.start("camera.move_camera");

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
    mode: Res<State<AppMode>>,
    mut cameras: Query<(&mut Transform, &mut FreeFlyCamera)>,
) {
    if !config.is_changed() || *mode.get() == AppMode::Simulation {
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
        transform.translation =
            (DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from)) - origin.0)
                .as_vec3();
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
