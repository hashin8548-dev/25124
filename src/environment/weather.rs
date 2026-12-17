use bevy::prelude::*;

use super::EnvironmentClock;

/// Low-frequency weather state consumed by cloud rendering and precipitation.
#[derive(Resource, Clone, Copy, Debug)]
pub struct WeatherState {
    pub cloud_coverage: f32,
    pub humidity: f32,
    pub precipitation: f32,
    pub temperature_c: f32,
    pub storm_activity: f32,
}

impl Default for WeatherState {
    fn default() -> Self {
        Self {
            cloud_coverage: 0.42,
            humidity: 0.58,
            precipitation: 0.0,
            temperature_c: 18.0,
            storm_activity: 0.0,
        }
    }
}

fn diurnal_temperature_factor(local_hour: f64) -> f32 {
    (((local_hour - 6.0) / 24.0) * std::f64::consts::TAU).cos() as f32
}

pub(super) fn evolve_weather(
    clock: Res<EnvironmentClock>,
    mut weather: ResMut<WeatherState>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let _performance_timer = performance_timer.start("environment.evolve_weather");

    // Weather fronts evolve on monotonic time, independently of sunrise resets.
    // Keep phase evaluation in f64 to avoid long-session precision loss.
    let t = clock.elapsed_seconds();
    let slow_front = ((t * 0.000_19).sin() * 0.5 + 0.5) as f32;
    let secondary_front = ((t * 0.000_071 + 2.1).sin() * 0.5 + 0.5) as f32;
    // Clock time is measured in hours from sunrise; hour 6 is the local solar noon peak.
    let diurnal = diurnal_temperature_factor(clock.local_hour());

    weather.humidity = (0.34 + slow_front * 0.48 + secondary_front * 0.12).clamp(0.0, 1.0);
    weather.cloud_coverage =
        (0.12 + weather.humidity * 0.78 + (secondary_front - 0.5) * 0.16).clamp(0.0, 1.0);
    weather.storm_activity =
        ((weather.humidity - 0.68) * 2.8 + (slow_front - 0.5) * 0.7).clamp(0.0, 1.0);
    weather.precipitation =
        (weather.storm_activity * (weather.cloud_coverage - 0.55) * 2.2).clamp(0.0, 1.0);
    weather.temperature_c = 17.0 + diurnal * 5.0 - weather.cloud_coverage * 2.0;
}

#[cfg(test)]
mod tests {
    use super::diurnal_temperature_factor;

    #[test]
    fn diurnal_temperature_curve_has_one_peak_and_one_trough_per_day() {
        assert!(diurnal_temperature_factor(6.0) > 0.999);
        assert!(diurnal_temperature_factor(18.0) < -0.999);
        assert!(diurnal_temperature_factor(0.0).abs() < 1.0e-6);
        assert!(diurnal_temperature_factor(12.0).abs() < 1.0e-6);
        assert!(
            (diurnal_temperature_factor(0.0) - diurnal_temperature_factor(24.0)).abs() < 1.0e-6
        );
    }
}
