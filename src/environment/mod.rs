mod atmosphere;
mod celestial;
mod clock;
mod clouds;
mod weather;
mod wind;

use bevy::prelude::*;

pub use clock::{DAY_CYCLE_SECONDS, EnvironmentClock};
pub use clouds::sample_cloud_density;

pub use weather::WeatherState;
pub use wind::{WindField, WindSample, aerodynamic_drag_force};

/// Owns the deterministic environment simulation shared by rendering and gameplay.
pub struct EnvironmentPlugin;

impl Plugin for EnvironmentPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EnvironmentClock>()
            .init_resource::<WeatherState>()
            .init_resource::<WindField>()
            .add_systems(
                Startup,
                (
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
            );
    }
}

#[cfg(test)]
mod tests {
    use super::{DAY_CYCLE_SECONDS, EnvironmentClock};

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
