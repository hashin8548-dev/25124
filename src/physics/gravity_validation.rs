//! Integration tests for the configured free-fall behavior.
//!
//! These tests use Avian's real physics schedule and the engine's fixed-step/substep settings.
//! The probes deliberately have no aerodynamic or externally applied forces.

use std::{path::Path, time::Duration};

use avian3d::prelude::{
    Collider, Gravity, GravityScale, LinearVelocity, Mass, PhysicsPlugins, Position, RigidBody,
    SubstepCount,
};
use bevy::{prelude::*, time::TimeUpdateStrategy};

#[derive(Component, Clone, Copy)]
struct FreeFallProbe(usize);

#[derive(Clone, Copy, Default)]
struct FreeFallState {
    position: Vec3,
    velocity: Vec3,
}

fn free_fall_app(gravity: Vec3) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        TransformPlugin,
        PhysicsPlugins::default(),
        bevy::asset::AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
    ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 120.0,
    )))
    .insert_resource(Time::<Fixed>::from_hz(120.0))
    .insert_resource(SubstepCount(16))
    .insert_resource(Gravity(gravity))
    .add_systems(Startup, spawn_free_fall_probes);

    app.finish();
    app
}

fn spawn_free_fall_probes(mut commands: Commands) {
    for (index, x, mass_kg) in [(0, 0.0, 1.0), (1, 2.0, 70.0)] {
        commands.spawn((
            FreeFallProbe(index),
            Transform::from_xyz(x, 100.0, 0.0),
            RigidBody::Dynamic,
            Collider::sphere(0.25),
            Mass(mass_kg),
            GravityScale(1.0),
        ));
    }
}

fn capture_free_fall_states(app: &mut App) -> [FreeFallState; 2] {
    let mut states = [FreeFallState::default(); 2];
    let mut found = [false; 2];
    let mut query = app
        .world_mut()
        .query::<(&FreeFallProbe, &Position, &LinearVelocity)>();

    for (probe, position, velocity) in query.iter(app.world()) {
        assert!(probe.0 < states.len(), "unexpected free-fall probe index");
        states[probe.0] = FreeFallState {
            position: position.0,
            velocity: velocity.0,
        };
        found[probe.0] = true;
    }

    assert!(found.into_iter().all(|was_found| was_found));
    states
}

fn simulate(app: &mut App, steps: usize) {
    for _ in 0..steps {
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 120.0,
        )));
        app.update();
    }
}

#[test]
fn configured_gravity_produces_mass_independent_free_fall() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = crate::config::RuntimeConfig::load(
        root.join("data"),
        root.join("assets"),
        root.join("tests/fixtures/sandbox/world.json"),
    )
    .expect("checked-in engine physics settings must load");
    let expected_acceleration_m_s2 = Vec3::from_array(config.effective_gravity_m_s2());
    let mut app = free_fall_app(expected_acceleration_m_s2);
    app.update();

    let before = capture_free_fall_states(&mut app);
    simulate(&mut app, 120);
    let after = capture_free_fall_states(&mut app);

    let elapsed_seconds = 1.0;
    let expected_velocity_change = expected_acceleration_m_s2 * elapsed_seconds;

    for index in 0..before.len() {
        let measured_acceleration =
            (after[index].velocity - before[index].velocity) / elapsed_seconds;
        assert!(
            (measured_acceleration - expected_acceleration_m_s2).length() < 0.05,
            "probe {index} did not accelerate at configured gravity: measured={measured_acceleration:?}"
        );

        let expected_displacement = before[index].velocity * elapsed_seconds
            + 0.5 * expected_acceleration_m_s2 * elapsed_seconds.powi(2);
        let measured_displacement = after[index].position - before[index].position;
        assert!(
            (measured_displacement - expected_displacement).length() < 0.15,
            "probe {index} missed its ballistic displacement: measured={measured_displacement:?}, expected={expected_displacement:?}"
        );

        assert!(
            (after[index].velocity - before[index].velocity - expected_velocity_change).length()
                < 0.05
        );
    }

    let light_body_acceleration = after[0].velocity - before[0].velocity;
    let heavy_body_acceleration = after[1].velocity - before[1].velocity;
    assert!(
        (light_body_acceleration - heavy_body_acceleration).length() < 0.03,
        "free-fall acceleration should be independent of body mass: light={light_body_acceleration:?}, heavy={heavy_body_acceleration:?}"
    );
}
