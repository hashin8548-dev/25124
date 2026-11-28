#![allow(dead_code)] // CPU reference field retained for deterministic tests and renderer parity checks.

use bevy::math::DVec3;

use crate::environment::{WeatherState, WindField};

/// Evaluate bounded procedural cloud density at an absolute world position.
/// Wind advection uses monotonic time without arbitrary-hour wrapping, preserving continuity.
pub fn sample_cloud_density(
    world_position_m: DVec3,
    simulation_seconds: f64,
    weather: &WeatherState,
    wind: &WindField,
) -> f32 {
    if !world_position_m.is_finite() || !simulation_seconds.is_finite() {
        return 0.0;
    }

    // Cloud translation uses the integrated mean flow; gust/turbulence are local motion
    // and are deliberately not multiplied by total elapsed time.
    let mean_wind = wind.prevailing_direction.normalize_or_zero().as_dvec3()
        * f64::from(wind.mean_speed_m_s.max(0.0));
    let advected = world_position_m - mean_wind * simulation_seconds.max(0.0) * 0.08;
    let altitude_profile =
        smoothstep(650.0, 1_200.0, advected.y) * (1.0 - smoothstep(3_800.0, 5_200.0, advected.y));
    if altitude_profile <= 0.0 {
        return 0.0;
    }

    let p = advected * 0.001_7;
    let base = (p.x * 1.7 + p.y * 2.3 + p.z * 1.9).sin() * 0.5 + 0.5;
    let detail = (p.x * 5.1 + (p.y + p.z) * 4.3).sin() * 0.5 + 0.5;
    let erosion = (p.z * 11.0 - p.x * 8.0 + p.y * 6.0).cos() * 0.5 + 0.5;
    let shape = base * 0.62 + detail * 0.27 + erosion * 0.11;
    let coverage_threshold = 1.0 - f64::from(weather.cloud_coverage.clamp(0.0, 1.0));
    let density = ((shape - coverage_threshold * 0.72) / 0.42).clamp(0.0, 1.0);

    (density * altitude_profile).clamp(0.0, 1.0) as f32
}

fn smoothstep(edge0: f64, edge1: f64, value: f64) -> f64 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::sample_cloud_density;
    use crate::environment::{WeatherState, WindField};
    use bevy::math::DVec3;

    #[test]
    fn cloud_density_is_finite_and_bounded() {
        let weather = WeatherState::default();
        let wind = WindField::default();
        for y in [0.0, 700.0, 1_500.0, 3_000.0, 5_500.0] {
            let density = sample_cloud_density(DVec3::new(120.0, y, -80.0), 42.0, &weather, &wind);
            assert!(density.is_finite());
            assert!((0.0..=1.0).contains(&density));
        }
    }

    #[test]
    fn cloud_advection_is_continuous_across_the_previous_hour_boundary() {
        let weather = WeatherState::default();
        let wind = WindField::default();
        let position = DVec3::new(120.0, 1_500.0, -80.0);
        let before = sample_cloud_density(position, 3_599.999, &weather, &wind);
        let after = sample_cloud_density(position, 3_600.001, &weather, &wind);
        assert!((before - after).abs() < 0.01);
    }
}
