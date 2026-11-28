use bevy::prelude::Vec3;

use crate::environment::{WeatherState, WindField};

/// Evaluate a bounded procedural cloud-density field in world coordinates.
/// The low-resolution weather state controls coverage while multi-frequency
/// deterministic structure provides detail; wind advects the sample coordinates.
pub fn sample_cloud_density(
    world_position_m: Vec3,
    simulation_seconds: f64,
    weather: &WeatherState,
    wind: &WindField,
) -> f32 {
    let wind_velocity = wind
        .sample(world_position_m, simulation_seconds)
        .velocity_m_s;
    let advection_seconds = simulation_seconds.rem_euclid(3_600.0) as f32;
    let advected = world_position_m - wind_velocity * advection_seconds * 0.08;
    let altitude = advected.y;
    let altitude_profile =
        smoothstep(650.0, 1_200.0, altitude) * (1.0 - smoothstep(3_800.0, 5_200.0, altitude));
    if altitude_profile <= 0.0 {
        return 0.0;
    }

    let p = advected * 0.001_7;
    let base = (p.x * 1.7 + p.y * 2.3 + p.z * 1.9).sin() * 0.5 + 0.5;
    let detail = (p.x * 5.1 + (p.y + p.z) * 4.3).sin() * 0.5 + 0.5;
    let erosion = (p.z * 11.0 - p.x * 8.0 + p.y * 6.0).cos() * 0.5 + 0.5;
    let shape = base * 0.62 + detail * 0.27 + erosion * 0.11;
    let coverage_threshold = 1.0 - weather.cloud_coverage.clamp(0.0, 1.0);
    let density = ((shape - coverage_threshold * 0.72) / 0.42).clamp(0.0, 1.0);

    (density * altitude_profile).clamp(0.0, 1.0)
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::sample_cloud_density;
    use crate::environment::{WeatherState, WindField};
    use bevy::prelude::Vec3;

    #[test]
    fn cloud_density_is_finite_and_bounded() {
        let weather = WeatherState::default();
        let wind = WindField::default();
        for y in [0.0, 700.0, 1_500.0, 3_000.0, 5_500.0] {
            let density = sample_cloud_density(Vec3::new(120.0, y, -80.0), 42.0, &weather, &wind);
            assert!(density.is_finite());
            assert!((0.0..=1.0).contains(&density));
        }
    }
}
