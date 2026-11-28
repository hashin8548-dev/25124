use bevy::math::DVec3;

use crate::environment::WeatherState;

// Keep this period synchronized with the integer-frequency WESL density function. Wrapping
// before scaling keeps world coordinates precise after the floating origin has crossed millions
// of meters, while preserving a continuous, deterministic procedural field.
const CLOUD_SPATIAL_FREQUENCY: f64 = 0.000_1;
const CLOUD_WORLD_PERIOD_M: f64 = std::f64::consts::TAU / CLOUD_SPATIAL_FREQUENCY;

/// Evaluate the same bounded procedural density field used by the GPU cloud compositor.
///
/// world_position_m is absolute world position. The vertical cloud envelope is evaluated in
/// absolute altitude, while integrated cloud advection only translates the procedural noise
/// coordinates. This mirrors assets/shaders/environment/cloud_volume.wesl.
pub fn sample_cloud_density(world_position_m: DVec3, weather: &WeatherState) -> f32 {
    if !world_position_m.is_finite()
        || !weather.cloud_advection_offset_m.is_finite()
        || !weather.cloud_coverage.is_finite()
    {
        return 0.0;
    }

    let coverage = f64::from(weather.cloud_coverage.clamp(0.0, 1.0));
    if coverage <= 0.001 {
        return 0.0;
    }

    let advected = world_position_m - weather.cloud_advection_offset_m;
    let periodic_position = DVec3::new(
        advected.x.rem_euclid(CLOUD_WORLD_PERIOD_M),
        advected.y.rem_euclid(CLOUD_WORLD_PERIOD_M),
        advected.z.rem_euclid(CLOUD_WORLD_PERIOD_M),
    );
    let p = periodic_position * CLOUD_SPATIAL_FREQUENCY;

    let coarse_wave = (p.x + p.y + p.z + 0.28 * (p.x + p.z).sin()).sin();
    let detail_wave =
        (6.0 * p.x + 9.0 * p.y + 4.0 * p.z + 0.35 * (5.0 * p.y + 3.0 * p.z).cos())
            .sin();
    let erosion_wave = (16.0 * p.x + 13.0 * p.y + 19.0 * p.z).cos();
    let shape = 0.5 + 0.5 * (0.61 * coarse_wave + 0.27 * detail_wave + 0.12 * erosion_wave);

    let threshold = 0.76 + (0.31 - 0.76) * coverage;
    let coverage_density = smoothstep(threshold, (threshold + 0.24).min(1.0), shape);

    // Match the GPU shader's 900 m cloud base and 5,200 m cloud top. Advection does not
    // change the absolute altitude envelope; it moves cloud features within that layer.
    let normalized_height = (world_position_m.y - 900.0) / 4_300.0;
    let vertical_profile = smooth01(normalized_height / 0.16)
        * (1.0 - smooth01((normalized_height - 0.68) / 0.32));

    (coverage_density * vertical_profile).clamp(0.0, 1.0) as f32
}

fn smooth01(value: f64) -> f64 {
    let t = value.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn smoothstep(edge0: f64, edge1: f64, value: f64) -> f64 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::{CLOUD_WORLD_PERIOD_M, sample_cloud_density};
    use crate::environment::WeatherState;
    use bevy::math::DVec3;

    #[test]
    fn cloud_density_is_finite_and_bounded_at_local_and_large_world_coordinates() {
        let weather = WeatherState::default();
        for position in [
            DVec3::new(120.0, 3_000.0, -80.0),
            DVec3::new(127_500_000.0, 3_000.0, -127_500_000.0),
        ] {
            let density = sample_cloud_density(position, &weather);
            assert!(density.is_finite());
            assert!((0.0..=1.0).contains(&density));
        }
    }

    #[test]
    fn cloud_density_matches_the_gpu_cloud_layer_altitude_envelope() {
        let weather = WeatherState {
            cloud_coverage: 1.0,
            ..WeatherState::default()
        };

        for altitude in [0.0, 899.0, 900.0, 5_200.0, 5_201.0, 8_000.0] {
            assert_eq!(
                sample_cloud_density(DVec3::new(12_345.0, altitude, -9_876.0), &weather),
                0.0,
                "cloud density should be zero at altitude {altitude}"
            );
        }

        let inside_layer =
            sample_cloud_density(DVec3::new(12_345.0, 3_000.0, -9_876.0), &weather);
        assert!(inside_layer > 0.0);
    }

    #[test]
    fn cloud_density_is_periodic_in_horizontal_coordinates_like_the_gpu_shader() {
        let weather = WeatherState {
            cloud_coverage: 0.9,
            cloud_advection_offset_m: DVec3::new(31.25, 4.0, -72.5),
            ..WeatherState::default()
        };
        let position = DVec3::new(123_456_789.0, 3_000.0, -98_765_432.0);
        let shifted = position + DVec3::new(CLOUD_WORLD_PERIOD_M, 0.0, -CLOUD_WORLD_PERIOD_M);

        let a = sample_cloud_density(position, &weather);
        let b = sample_cloud_density(shifted, &weather);
        assert!((a - b).abs() < 1.0e-5);
    }

    #[test]
    fn increasing_cloud_coverage_does_not_reduce_density() {
        let position = DVec3::new(12_345.0, 3_000.0, -9_876.0);
        let low = WeatherState {
            cloud_coverage: 0.2,
            ..WeatherState::default()
        };
        let high = WeatherState {
            cloud_coverage: 0.9,
            ..WeatherState::default()
        };

        assert!(sample_cloud_density(position, &high) >= sample_cloud_density(position, &low));
    }

    #[test]
    fn cloud_density_changes_continuously_with_small_advection_steps() {
        let mut weather = WeatherState::default();
        let position = DVec3::new(120.0, 3_000.0, -80.0);
        let before = sample_cloud_density(position, &weather);
        weather.cloud_advection_offset_m.x += 0.001;
        let after = sample_cloud_density(position, &weather);
        assert!((before - after).abs() < 0.01);
    }

    #[test]
    fn invalid_density_inputs_return_zero_instead_of_nan() {
        let invalid_coverage = WeatherState {
            cloud_coverage: f32::NAN,
            ..WeatherState::default()
        };
        assert_eq!(
            sample_cloud_density(DVec3::new(0.0, 3_000.0, 0.0), &invalid_coverage),
            0.0
        );
    }
}
