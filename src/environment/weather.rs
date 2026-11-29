use bevy::{math::DVec3, prelude::*};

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
    /// Integrated absolute cloud translation, accumulated with the time-varying mean wind.
    pub cloud_advection_offset_m: DVec3,
}

impl Default for WeatherState {
    fn default() -> Self {
        Self {
            cloud_coverage: 0.42,
            humidity: 0.58,
            precipitation: 0.0,
            temperature_c: 18.0,
            storm_activity: 0.0,
            cloud_advection_offset_m: DVec3::ZERO,
        }
    }
}

fn diurnal_temperature_factor(local_hour: f64) -> f32 {
    (((local_hour - 6.0) / 24.0) * std::f64::consts::TAU).cos() as f32
}

impl WeatherState {
    /// Integrate large-scale cloud translation from the current mean wind.
    /// Gusts and turbulence are local deformation and are not part of global advection.
    fn advance_cloud_advection(&mut self, wind: &WindField, real_delta_seconds: f64) {
        if !real_delta_seconds.is_finite() || real_delta_seconds <= 0.0 {
            return;
        }

        // Limit a single update's integration interval to prevent suspended frames
        // from teleporting the weather field across the world.
        let delta_seconds = real_delta_seconds.min(5.0);
        let direction = wind.prevailing_direction.normalize_or_zero().as_dvec3();
        let speed = f64::from(wind.mean_speed_m_s.max(0.0));
        let displacement = direction * speed * delta_seconds;
        if displacement.is_finite() {
            self.cloud_advection_offset_m += displacement;
        }
    }
}

pub(super) fn evolve_weather(
    time: Res<Time<Real>>,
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
    let diurnal = diurnal_temperature_factor(clock.local_hour());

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

    weather.advance_cloud_advection(&wind, time.delta_secs_f64());
}

#[cfg(test)]
mod tests {
    use super::{WeatherState, diurnal_temperature_factor};
    use crate::environment::WindField;
    use bevy::prelude::Vec3;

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

    #[test]
    fn cloud_advection_integrates_each_wind_interval() {
        let mut weather = WeatherState::default();
        let initial_wind = WindField {
            prevailing_direction: Vec3::X,
            mean_speed_m_s: 10.0,
            ..WindField::default()
        };
        weather.advance_cloud_advection(&initial_wind, 2.0);

        let stronger_wind = WindField {
            mean_speed_m_s: 20.0,
            ..initial_wind
        };
        weather.advance_cloud_advection(&stronger_wind, 2.0);

        // Clouds advect at the mean-wind velocity: 10 m/s * 2 s + 20 m/s * 2 s.
        assert!((weather.cloud_advection_offset_m.x - 60.0).abs() < 1.0e-9);
        assert_eq!(weather.cloud_advection_offset_m.y, 0.0);
        assert_eq!(weather.cloud_advection_offset_m.z, 0.0);
    }

    #[test]
    fn cloud_advection_ignores_invalid_or_negative_deltas() {
        let mut weather = WeatherState::default();
        let wind = WindField::default();
        weather.advance_cloud_advection(&wind, -1.0);
        weather.advance_cloud_advection(&wind, f64::NAN);
        assert_eq!(weather.cloud_advection_offset_m, bevy::math::DVec3::ZERO);
    }
}
