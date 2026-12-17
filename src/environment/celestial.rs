use bevy::{light::SunDisk, prelude::*};

use super::EnvironmentClock;
use crate::config::RuntimeConfig;

#[derive(Component)]
pub(super) struct CelestialKeyLight;

#[derive(Component)]
pub(super) struct MoonVisual;

type CelestialLightQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut DirectionalLight,
        &'static mut Transform,
        &'static mut SunDisk,
    ),
    (With<CelestialKeyLight>, Without<MoonVisual>),
>;

type CelestialCameraQuery<'w, 's> = Query<
    'w,
    's,
    &'static Transform,
    (
        With<Camera3d>,
        Without<MoonVisual>,
        Without<CelestialKeyLight>,
    ),
>;

pub(super) fn spawn_moon_visual(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Sphere::new(220.0).mesh().uv(48, 32));
    let material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.72, 0.76, 0.84),
        emissive: LinearRgba::rgb(0.025, 0.03, 0.045),
        unlit: true,
        ..default()
    });
    commands.spawn((
        MoonVisual,
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::default(),
    ));
}

/// Spawn one directional key light and drive it from the shared celestial clock.
/// A single key light avoids contradictory shadow directions and duplicate full-scene lighting.
pub(super) fn spawn_celestial_light(mut commands: Commands, config: Res<RuntimeConfig>) {
    commands.spawn((
        CelestialKeyLight,
        SunDisk::EARTH,
        DirectionalLight {
            illuminance: config.engine.rendering.key_light_illuminance_lux,
            shadow_maps_enabled: config.engine.rendering.shadows_enabled,
            ..default()
        },
        Transform::default(),
    ));
}

pub(super) fn update_celestial_light(
    clock: Res<EnvironmentClock>,
    config: Res<RuntimeConfig>,
    mut lights: CelestialLightQuery,
    cameras: CelestialCameraQuery,
    mut moons: Query<&mut Transform, With<MoonVisual>>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let _performance_timer = performance_timer.start("environment.update_celestial_light");

    let phase = clock.phase() as f32;
    let angle = phase * std::f32::consts::TAU;
    let solar_elevation = angle.sin();
    let horizontal = angle.cos();
    let sun_direction = Vec3::new(horizontal, solar_elevation, 0.0).normalize_or_zero();

    // One key light transitions from sunlight to opposing moonlight after sunset.
    let daylight = smoothstep(-0.12, 0.16, solar_elevation);
    let twilight = (1.0 - solar_elevation.abs() / 0.22).clamp(0.0, 1.0);
    let sun_lux = config.engine.rendering.key_light_illuminance_lux;
    let moon_lux = 0.25_f32;
    let illuminance = moon_lux + (sun_lux - moon_lux) * daylight;

    let sun_color = Color::srgb(1.0, 0.91, 0.78);
    let twilight_color = Color::srgb(1.0, 0.48, 0.25);
    let moon_color = Color::srgb(0.48, 0.58, 0.82);
    let color = if daylight > 0.05 {
        sun_color.mix(&twilight_color, twilight * (1.0 - daylight) * 0.65)
    } else {
        moon_color
    };
    let light_direction = if daylight > 0.05 {
        -sun_direction
    } else {
        sun_direction
    };

    if let Ok(camera) = cameras.single() {
        let moon_direction = -sun_direction;
        for mut moon in &mut moons {
            moon.translation = camera.translation + moon_direction * 50_000.0;
        }
    }

    for (mut light, mut transform, mut sun_disk) in &mut lights {
        light.illuminance = illuminance;
        sun_disk.intensity = daylight;
        light.color = color;
        light.shadow_maps_enabled = config.engine.rendering.shadows_enabled;
        transform.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, light_direction);
    }
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
