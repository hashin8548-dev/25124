use bevy::prelude::*;

use super::{EnvironmentClock, WindField};

/// Low-frequency weather state. Cloud rendering and precipitation consume this resource;
/// gameplay systems sample the same wind and moisture fields.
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

pub(super) fn evolve_weather(
    clock: Res<EnvironmentClock>,
    mut weather: ResMut<WeatherState>,
    mut wind: ResMut<WindField>,
) {
    // Weather fronts evolve on monotonic time, independently of sunrise resets.
    // Keep phase evaluation in f64 to avoid long-session precision loss.
    let t = clock.elapsed_seconds();
    let slow_front = ((t * 0.000_19).sin() * 0.5 + 0.5) as f32;
    let secondary_front = ((t * 0.000_071 + 2.1).sin() * 0.5 + 0.5) as f32;
    // Clock time is measured in hours from sunrise; hour 6 is the local solar noon peak.
    let diurnal = (((clock.local_hour() - 6.0) / 12.0) * std::f64::consts::PI).cos() as f32;

    weather.humidity = (0.34 + slow_front * 0.48 + secondary_front * 0.12).clamp(0.0, 1.0);
    weather.cloud_coverage =
        (0.12 + weather.humidity * 0.78 + (secondary_front - 0.5) * 0.16).clamp(0.0, 1.0);
    weather.storm_activity =
        ((weather.humidity - 0.68) * 2.8 + (slow_front - 0.5) * 0.7).clamp(0.0, 1.0);
    weather.precipitation =
        (weather.storm_activity * (weather.cloud_coverage - 0.55) * 2.2).clamp(0.0, 1.0);
    weather.temperature_c = 17.0 + diurnal * 5.0 - weather.cloud_coverage * 2.0;

    wind.mean_speed_m_s = 3.0 + weather.storm_activity * 12.0;
    wind.gust_amplitude_m_s = 1.5 + weather.storm_activity * 8.0;
    wind.vertical_draft_amplitude_m_s = 0.5 + weather.storm_activity * 3.0;
}
