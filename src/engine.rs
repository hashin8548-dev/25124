use avian3d::{
    dynamics::solver::SolverConfig,
    prelude::{Gravity, PhysicsPlugins, SubstepCount, TimeToSleep},
};
use bevy::prelude::*;

#[derive(States, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum AppMode {
    #[default]
    WorldLibrary,
    Simulation,
}

use crate::{
    blocks::BlockPlugin,
    camera::CameraPlugin,
    config::RuntimeConfig,
    console::ConsolePlugin,
    entity::EntityPlugin,
    grid::GridPlugin,
    liquid::{LiquidPlugin, PbfGpuSettings},
    persistence::{PersistencePlugin, WorldSaveTarget},
    physics::ContactPlugin,
    rendering::RenderingPlugin,
    terrain::TerrainPlugin,
    ui::MenuPlugin,
    world::WorldPlugin,
};

pub struct EnginePlugin;

impl Plugin for EnginePlugin {
    fn build(&self, app: &mut App) {
        let config = app.world().resource::<RuntimeConfig>().clone();
        let physics = &config.engine.physics;
        let gravity_vector = config.effective_gravity_m_s2();
        log_effective_gravity(&config);

        app.init_state::<AppMode>()
            .add_plugins(PhysicsPlugins::default())
            .insert_resource(Time::<Fixed>::from_hz(physics.fixed_hz))
            .insert_resource(SubstepCount(physics.substeps))
            .insert_resource(TimeToSleep(physics.sleep_after_seconds))
            .insert_resource(Gravity(Vec3::from_array(gravity_vector)))
            .insert_resource(SolverConfig {
                restitution_threshold: physics.restitution_threshold_m_s,
                restitution_iterations: physics.restitution_iterations as usize,
                contact_damping_ratio: physics.contact_damping_ratio,
                contact_frequency_factor: physics.contact_frequency_factor,
                max_overlap_solve_speed: physics.max_overlap_solve_speed_m_s,
                warm_start_coefficient: physics.warm_start_coefficient,
            })
            .insert_resource(WorldSaveTarget {
                world_id: config.world.id.clone(),
                state_path: config.paths.world_state.clone(),
            })
            .add_systems(Update, sync_physics_settings)
            .add_plugins((
                GridPlugin,
                LiquidPlugin,
                WorldPlugin,
                BlockPlugin,
                TerrainPlugin,
                RenderingPlugin,
                CameraPlugin,
                EntityPlugin,
                ContactPlugin,
                PersistencePlugin,
                MenuPlugin,
                ConsolePlugin,
            ));
    }
}

/// Re-apply per-world engine settings after the world library replaces RuntimeConfig.
fn sync_physics_settings(
    config: Res<RuntimeConfig>,
    mut fixed_time: ResMut<Time<Fixed>>,
    mut substeps: ResMut<SubstepCount>,
    mut time_to_sleep: ResMut<TimeToSleep>,
    mut gravity: ResMut<Gravity>,
    mut solver: ResMut<SolverConfig>,
    mut liquid_settings: ResMut<PbfGpuSettings>,
) {
    if !config.is_changed() {
        return;
    }

    let physics = &config.engine.physics;
    *fixed_time = Time::<Fixed>::from_hz(physics.fixed_hz);
    substeps.0 = physics.substeps;
    time_to_sleep.0 = physics.sleep_after_seconds;
    gravity.0 = Vec3::from_array(config.effective_gravity_m_s2());
    liquid_settings.fixed_delta_seconds = (1.0 / physics.fixed_hz) as f32;
    liquid_settings.gravity = gravity.0;
    log_effective_gravity(&config);
    *solver = SolverConfig {
        restitution_threshold: physics.restitution_threshold_m_s,
        restitution_iterations: physics.restitution_iterations as usize,
        contact_damping_ratio: physics.contact_damping_ratio,
        contact_frequency_factor: physics.contact_frequency_factor,
        max_overlap_solve_speed: physics.max_overlap_solve_speed_m_s,
        warm_start_coefficient: physics.warm_start_coefficient,
    };
}

const STANDARD_EARTH_GRAVITY_M_S2: f64 = 9.81;
const LOW_GRAVITY_WARNING_THRESHOLD_M_S2: f64 = STANDARD_EARTH_GRAVITY_M_S2 * 0.9;

/// Report the actual gravity vector used by Avian, including whether a world overrides the
/// shared engine default. Low values are deliberately allowed for authored low-gravity worlds,
/// but are surfaced because they make every unsupported body fall more slowly.
fn log_effective_gravity(config: &RuntimeConfig) {
    let gravity = config.effective_gravity_m_s2();
    let magnitude_m_s2 = gravity
        .iter()
        .map(|component| f64::from(*component).powi(2))
        .sum::<f64>()
        .sqrt();
    let source = if config.uses_world_gravity_override() {
        "world override"
    } else {
        "engine default"
    };

    if magnitude_m_s2 < LOW_GRAVITY_WARNING_THRESHOLD_M_S2 {
        warn!(
            "World '{}' uses low effective gravity: {:.3} m/s^2 (vector {:?}, source: {}). Standard Earth gravity is approximately {:.2} m/s^2; this lower value slows the fall of every unsupported body.",
            config.world.name, magnitude_m_s2, gravity, source, STANDARD_EARTH_GRAVITY_M_S2
        );
    } else {
        info!(
            "World '{}' effective gravity: {:.3} m/s^2 (vector {:?}, source: {}).",
            config.world.name, magnitude_m_s2, gravity, source
        );
    }
}
