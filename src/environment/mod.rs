mod atmosphere;
mod celestial;
mod clock;
mod clouds;
mod weather;
mod wind;

use bevy::{prelude::*, transform::TransformSystems};

pub(crate) use clock::EnvironmentClock;
pub(crate) use clouds::{CloudRenderPlugin, CloudRenderSettings, sample_cloud_density};
pub(crate) use weather::WeatherState;
pub(crate) use wind::{WindField, aerodynamic_drag_force};

/// Owns the deterministic environment simulation shared by rendering and gameplay.
pub struct EnvironmentPlugin;

impl Plugin for EnvironmentPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(CloudRenderPlugin)
            .init_resource::<EnvironmentClock>()
            .init_resource::<WeatherState>()
            .init_resource::<WindField>()
            .add_systems(
                Startup,
                (
                    clock::configure_clock,
                    atmosphere::spawn_earth_atmosphere,
                    celestial::spawn_celestial_light,
                    celestial::spawn_moon_visual,
                ),
            )
            .add_systems(
                Update,
                (
                    clock::advance_clock,
                    weather::evolve_weather,
                    celestial::update_celestial_light,
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                (
                    atmosphere::follow_camera.before(TransformSystems::Propagate),
                    clouds::update_cloud_render_settings,
                ),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::{EnvironmentClock, clock::DAY_CYCLE_SECONDS};

    #[test]
    fn full_cycle_is_two_real_hours() {
        assert_eq!(DAY_CYCLE_SECONDS, 7_200.0);
        let mut clock = EnvironmentClock::default();
        clock.advance(DAY_CYCLE_SECONDS * 0.25);
        assert!((clock.phase() - 0.25).abs() < f64::EPSILON);
        clock.advance(DAY_CYCLE_SECONDS * 0.75);
        assert!(clock.phase().abs() < 1.0e-12);
    }

    #[test]
    fn clock_keeps_monotonic_weather_time_across_day_boundaries() {
        let mut clock = EnvironmentClock::default();
        clock.advance(DAY_CYCLE_SECONDS + 1.25);
        assert!((clock.elapsed_seconds() - (DAY_CYCLE_SECONDS + 1.25)).abs() < 1.0e-9);
        assert!((clock.phase() - 1.25 / DAY_CYCLE_SECONDS).abs() < 1.0e-12);
    }
}
