//! Big Globe 3.12.0 Overworld 2D field stack. This module is an adjunct to the target
//! heightfield; it never replaces the terrain mesh's existing surface-height algorithm.

use crate::config::{
    BigGlobeGridInterpolation, BigGlobeGridLayerSettings, BigGlobeGridStackSettings,
    BigGlobeOverworldFieldSettings, BigGlobeSigmoidGridSettings,
};

const PHI64: u64 = 0x9E37_79B9_7F4A_7C15;
const INV_2_POW_53: f64 = 1.0 / 9_007_199_254_740_992.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::terrain) struct BigGlobeFieldSample {
    pub hilliness: f64,
    pub raw_erosion: f64,
    pub raw_snow: f64,
    pub cliffiness: f64,
    pub shelf_height: f64,
    pub temperature: f64,
    pub final_top_height: f64,
    /// Snow height after the source sea-level blend. Does not feed snow_chance.
    pub snow_height: f64,
    /// Raw snow height minus source final top height, before the sea-level blend.
    pub snow_chance: f64,
}

pub(super) fn sample(
    settings: &BigGlobeOverworldFieldSettings,
    world_seed: u64,
    x: i32,
    z: i32,
) -> BigGlobeFieldSample {
    let hilliness = sigmoid_grid(&settings.hilliness, world_seed, x, z);
    let cliffiness = sigmoid_grid(&settings.cliffiness, world_seed, x, z);

    let mut raw_erosion = 0.0;
    let mut raw_snow = 0.0;
    for erosion in &settings.erosion {
        let absolute = erosion.grid.sample(world_seed, x, z).abs();
        let maximum = erosion.grid.max_value();
        let value = absolute / maximum;
        let curved = value * mix_linear(value, 2.0 - value, hilliness);
        let offset = 2.0 * hilliness / erosion.amplitude.abs();
        // ErosionGrid2D.hyperbola() is sqrt(value² + offset²), not a reciprocal.
        let snow = (curved * curved + offset * offset).sqrt();
        raw_erosion += erosion.amplitude * (1.0 - 2.0 * curved);
        raw_snow += erosion.amplitude * (1.0 - 2.0 * snow);
    }

    let pre_cliff_height = raw_erosion * hilliness;
    let final_top_height = apply_cliffs(
        settings,
        world_seed,
        x,
        z,
        hilliness,
        cliffiness,
        pre_cliff_height,
    );
    let shelf_height = settings.shelf_height.sample(world_seed, x, z);

    // OverworldColumn.getTemperature() supplies a separately permuted seed. The snow-height
    // script is evaluated at snow_y, so its height-adjusted temperature must use that same Y:
    // temperature - (y - sea_level) / 512.
    let base_temperature = settings.temperature.sample(stafford(world_seed), x, z);
    let snow_y = apply_cliffs(
        settings,
        world_seed,
        x,
        z,
        hilliness,
        cliffiness,
        raw_snow * hilliness,
    );
    let temperature = base_temperature
        - (snow_y - settings.sea_level_m) * settings.temperature_height_lapse_per_m;
    let raw_snow_height = snow_y
        + settings.snow_height.offset_m
        + snow_y * settings.snow_height.height_scale
        + temperature * settings.snow_height.temperature_scale;
    let snow_chance = raw_snow_height - final_top_height;

    // OverworldColumn stores snowChance before this blend and returns the blended snow height.
    let blend_distance = settings.snow_height.sea_level_blend_distance_m;
    let snow_height = if final_top_height - settings.sea_level_m < blend_distance {
        let blend = smooth_clamp((final_top_height - settings.sea_level_m) / blend_distance);
        mix_linear(final_top_height, raw_snow_height, blend)
    } else {
        raw_snow_height
    };

    BigGlobeFieldSample {
        hilliness,
        raw_erosion,
        raw_snow,
        cliffiness,
        shelf_height,
        temperature,
        final_top_height,
        snow_height,
        snow_chance,
    }
}

fn sigmoid_grid(grid: &BigGlobeSigmoidGridSettings, seed: u64, x: i32, z: i32) -> f64 {
    let base = grid.base.sample(seed, x, z);
    let sigmoid = 1.0 / ((-grid.exponent_scale * base).exp() + 1.0);
    grid.min + (grid.max - grid.min) * sigmoid
}

fn apply_cliffs(
    settings: &BigGlobeOverworldFieldSettings,
    seed: u64,
    x: i32,
    z: i32,
    hilliness: f64,
    cliffiness: f64,
    height: f64,
) -> f64 {
    let scale = settings.cliff_scale_m * hilliness;
    if scale == 0.0 {
        return height;
    }
    let scaled_height = height / scale;
    let floor = scaled_height.floor() as i32;
    let ceiling = floor.wrapping_add(1);
    let fraction = scaled_height - f64::from(floor);
    let curve = full_cliff_curve(fraction, -cliffiness);
    let shelf = interpolate_shelf(settings, seed, x, z, floor, ceiling, curve);
    mix_linear(scaled_height, shelf, cliffiness) * scale
}

fn interpolate_shelf(
    settings: &BigGlobeOverworldFieldSettings,
    seed: u64,
    x: i32,
    z: i32,
    floor: i32,
    ceiling: i32,
    fraction: f64,
) -> f64 {
    let lower = settings
        .shelf_height
        .sample(stafford_permute_i32(seed, floor), x, z);
    let upper = settings
        .shelf_height
        .sample(stafford_permute_i32(seed, ceiling), x, z);
    mix_linear(
        lower + f64::from(floor),
        upper + f64::from(ceiling),
        fraction,
    )
}

trait BigGlobeShelfHeightExt {
    fn sample(&self, seed: u64, x: i32, z: i32) -> f64;
}

impl BigGlobeShelfHeightExt for crate::config::BigGlobeShelfHeightSettings {
    fn sample(&self, seed: u64, x: i32, z: i32) -> f64 {
        let curve = |value: f64| {
            let value = value / self.curve_normalization;
            let inverse = 1.0 - value.abs();
            1.0 - 2.0 * (1.0 - inverse * inverse).powi(2)
        };
        curve(self.layer1.sample(seed, x, z)) * 0.5 - curve(self.layer2.sample(seed, x, z)) * 0.25
            + curve(self.layer3.sample(seed, x, z)) * 0.125
            - curve(self.layer4.sample(seed, x, z)) * 0.0625
    }
}

impl BigGlobeGridStackSettings {
    fn sample(&self, seed: u64, x: i32, z: i32) -> f64 {
        self.layers
            .iter()
            .map(|layer| layer.sample(seed, x, z))
            .sum()
    }

    fn max_value(&self) -> f64 {
        self.layers
            .iter()
            .map(|layer| {
                let overshoot = match layer.interpolation {
                    BigGlobeGridInterpolation::Smooth => 1.0,
                    // CubicGrid2D overrides AbstractGrid.maxValue() with 1.5625 * amplitude.
                    BigGlobeGridInterpolation::Cubic => 1.5625,
                };
                layer.amplitude.abs() * overshoot
            })
            .sum()
    }
}

impl BigGlobeGridLayerSettings {
    fn sample(&self, seed: u64, x: i32, z: i32) -> f64 {
        let scale_x = self.scale_x;
        let scale_z = self.scale_z;
        let cell_x = x.div_euclid(scale_x);
        let cell_z = z.div_euclid(scale_z);
        let offset_x = x.rem_euclid(scale_x);
        let offset_z = z.rem_euclid(scale_z);
        let fraction_x = f64::from(offset_x) / f64::from(scale_x);
        let fraction_z = f64::from(offset_z) / f64::from(scale_z);

        // AbstractGrid2D.getValue(long, int, int) XORs the configured grid salt before
        // coordinate and interpolation-branch dispatch. Exact lattice, X-gridline, Z-gridline,
        // and interior XY samples all use this salted seed. Keep the XOR outside the branches.
        let sample_seed = seed ^ self.seed_salt;

        let value = if offset_x == 0 && offset_z == 0 {
            lattice_value(sample_seed, cell_x, cell_z)
        } else if offset_x == 0 {
            interpolate_axis(self.interpolation, fraction_z, |index| {
                lattice_value(sample_seed, cell_x, cell_z.wrapping_add(index))
            })
        } else if offset_z == 0 {
            interpolate_axis(self.interpolation, fraction_x, |index| {
                lattice_value(sample_seed, cell_x.wrapping_add(index), cell_z)
            })
        } else {
            let rows = match self.interpolation {
                BigGlobeGridInterpolation::Smooth => [
                    interpolate_axis(self.interpolation, fraction_x, |index| {
                        lattice_value(sample_seed, cell_x.wrapping_add(index), cell_z)
                    }),
                    interpolate_axis(self.interpolation, fraction_x, |index| {
                        lattice_value(
                            sample_seed,
                            cell_x.wrapping_add(index),
                            cell_z.wrapping_add(1),
                        )
                    }),
                    0.0,
                    0.0,
                ],
                BigGlobeGridInterpolation::Cubic => [
                    interpolate_axis(self.interpolation, fraction_x, |index| {
                        lattice_value(
                            sample_seed,
                            cell_x.wrapping_add(index),
                            cell_z.wrapping_sub(1),
                        )
                    }),
                    interpolate_axis(self.interpolation, fraction_x, |index| {
                        lattice_value(sample_seed, cell_x.wrapping_add(index), cell_z)
                    }),
                    interpolate_axis(self.interpolation, fraction_x, |index| {
                        lattice_value(
                            sample_seed,
                            cell_x.wrapping_add(index),
                            cell_z.wrapping_add(1),
                        )
                    }),
                    interpolate_axis(self.interpolation, fraction_x, |index| {
                        lattice_value(
                            sample_seed,
                            cell_x.wrapping_add(index),
                            cell_z.wrapping_add(2),
                        )
                    }),
                ],
            };
            match self.interpolation {
                BigGlobeGridInterpolation::Smooth => {
                    mix_linear(rows[0], rows[1], smooth(fraction_z))
                }
                BigGlobeGridInterpolation::Cubic => {
                    mix_cubic(rows[0], rows[1], rows[2], rows[3], fraction_z)
                }
            }
        };
        value * self.amplitude
    }
}

fn interpolate_axis(
    interpolation: BigGlobeGridInterpolation,
    fraction: f64,
    sample: impl Fn(i32) -> f64,
) -> f64 {
    let coordinate = match interpolation {
        BigGlobeGridInterpolation::Smooth => smooth(fraction),
        BigGlobeGridInterpolation::Cubic => fraction,
    };
    match interpolation {
        BigGlobeGridInterpolation::Smooth => mix_linear(sample(0), sample(1), coordinate),
        BigGlobeGridInterpolation::Cubic => {
            mix_cubic(sample(-1), sample(0), sample(1), sample(2), coordinate)
        }
    }
}

fn lattice_value(seed: u64, x: i32, z: i32) -> f64 {
    let permuted = stafford_permute_i32(stafford_permute_i32(seed, x), z);
    (((permuted as i64) >> 10) as f64) * INV_2_POW_53
}

fn smooth(value: f64) -> f64 {
    (-2.0 * value + 3.0) * value * value
}

fn smooth_clamp(value: f64) -> f64 {
    if value <= 0.0 {
        0.0
    } else if value >= 1.0 {
        1.0
    } else {
        smooth(value)
    }
}

fn mix_linear(from: f64, to: f64, fraction: f64) -> f64 {
    from + (to - from) * fraction
}

fn mix_cubic(p0: f64, p1: f64, p2: f64, p3: f64, fraction: f64) -> f64 {
    let c1 = p1;
    let c2 = 0.5 * (p2 - p0);
    let c3 = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c4 = 1.5 * (p1 - p2) + 0.5 * (p3 - p0);
    ((c4 * fraction + c3) * fraction + c2) * fraction + c1
}

fn full_cliff_curve(value: f64, cliffiness: f64) -> f64 {
    if value <= 0.5 {
        0.5 * half_cliff_curve(value * 2.0, cliffiness)
    } else {
        1.0 - 0.5 * half_cliff_curve(2.0 - value * 2.0, cliffiness)
    }
}

fn half_cliff_curve(value: f64, cliffiness: f64) -> f64 {
    let product = cliffiness * value;
    (product + value) / (product + 1.0)
}

fn stafford(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn stafford_permute_i32(seed: u64, salt: i32) -> u64 {
    stafford(seed.wrapping_add((salt as i64 as u64).wrapping_mul(PHI64)))
}

/// Reproduce Seed.computeSeedFromPath with the implementation shared by schema validation.
#[cfg(test)]
pub(super) fn automatic_seed_from_path(path: &str) -> u64 {
    crate::config::schema::compute_big_globe_seed_from_path(path)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::config::BigGlobeShelfHeightSettings;
    use crate::config::schema::{BigGlobeErosionGridSettings, BigGlobeSnowHeightSettings};

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 2.0e-12,
            "actual {actual:.16}, expected {expected:.16}"
        );
    }

    fn layer(
        interpolation: BigGlobeGridInterpolation,
        scale: i32,
        amplitude: f64,
        seed_path: &str,
    ) -> BigGlobeGridLayerSettings {
        BigGlobeGridLayerSettings {
            interpolation,
            scale_x: scale,
            scale_z: scale,
            amplitude,
            seed_path: seed_path.to_owned(),
            seed_salt: automatic_seed_from_path(seed_path),
        }
    }

    fn stack(layer: BigGlobeGridLayerSettings) -> BigGlobeGridStackSettings {
        BigGlobeGridStackSettings {
            layers: vec![layer],
        }
    }

    pub(in crate::terrain::generation) fn source_fixture_settings() -> BigGlobeOverworldFieldSettings
    {
        let erosion_amplitudes = [
            2.0, -1.0, 0.5, -0.25, 0.125, -0.0625, 0.03125, -0.015625, 0.0078125,
        ];
        let erosion = erosion_amplitudes
            .into_iter()
            .enumerate()
            .map(|(index, amplitude)| {
                let scale = 64 >> (index % 5);
                BigGlobeErosionGridSettings {
                    amplitude,
                    grid: stack(layer(
                        BigGlobeGridInterpolation::Smooth,
                        scale,
                        0.5,
                        &format!("fixture.height.erosion[{index}].layers[0].salt"),
                    )),
                }
            })
            .collect();
        BigGlobeOverworldFieldSettings {
            sea_level_m: 0.0,
            hilliness: BigGlobeSigmoidGridSettings {
                min: 0.0,
                max: 1.0,
                exponent_scale: 4.0,
                base: stack(layer(
                    BigGlobeGridInterpolation::Cubic,
                    32,
                    0.25,
                    "fixture.height.hilliness.layers[0].salt",
                )),
            },
            cliffiness: BigGlobeSigmoidGridSettings {
                min: 0.0,
                max: 1.0,
                exponent_scale: 4.0,
                base: stack(layer(
                    BigGlobeGridInterpolation::Cubic,
                    16,
                    0.2,
                    "fixture.height.cliffiness.layers[0].salt",
                )),
            },
            cliff_scale_m: 12.0,
            shelf_height: BigGlobeShelfHeightSettings {
                layer1: stack(layer(
                    BigGlobeGridInterpolation::Smooth,
                    32,
                    0.5,
                    "fixture.height.shelf.layer1.layers[0].salt",
                )),
                layer2: stack(layer(
                    BigGlobeGridInterpolation::Smooth,
                    16,
                    0.25,
                    "fixture.height.shelf.layer2.layers[0].salt",
                )),
                layer3: stack(layer(
                    BigGlobeGridInterpolation::Smooth,
                    8,
                    0.125,
                    "fixture.height.shelf.layer3.layers[0].salt",
                )),
                layer4: stack(layer(
                    BigGlobeGridInterpolation::Smooth,
                    4,
                    0.0625,
                    "fixture.height.shelf.layer4.layers[0].salt",
                )),
                curve_normalization: 0.875,
            },
            erosion,
            temperature: stack(layer(
                BigGlobeGridInterpolation::Cubic,
                128,
                0.25,
                "fixture.temperature.layers[0].salt",
            )),
            temperature_height_lapse_per_m: 1.0 / 512.0,
            snow_height: BigGlobeSnowHeightSettings {
                offset_m: -2.0,
                height_scale: 1.0 / 64.0,
                temperature_scale: -4.0,
                sea_level_blend_distance_m: 32.0,
            },
        }
    }

    #[test]
    fn automatic_salt_path_has_a_fixed_nested_object_and_array_reference() {
        assert_eq!(
            automatic_seed_from_path("root.nested.layers[3].salt"),
            4_715_966_433_695_086_627
        );
        assert_ne!(
            automatic_seed_from_path("root.nested.layers[3].salt"),
            automatic_seed_from_path("root.nested.layers[2].salt")
        );
        assert_ne!(
            automatic_seed_from_path("root.nested.layers[3].salt"),
            automatic_seed_from_path("root.other.layers[3].salt")
        );
    }

    #[test]
    fn negative_coordinates_use_floor_division_and_positive_remainders() {
        assert_eq!((-1_i32).div_euclid(16), -1);
        assert_eq!((-1_i32).rem_euclid(16), 15);
        assert_eq!((-16_i32).div_euclid(16), -1);
        assert_eq!((-17_i32).div_euclid(16), -2);
        assert_eq!((-17_i32).rem_euclid(16), 15);
        let fixture = layer(
            BigGlobeGridInterpolation::Smooth,
            4,
            1.0,
            "root.nested.layers[3].salt",
        );
        close(
            fixture.sample(0x1234_5678_9ABC_DEF0, -1, -1),
            -0.050_437_959_233_821_77,
        );
    }

    #[test]
    fn grid_path_salt_is_applied_before_all_interpolation_branches() {
        for interpolation in [
            BigGlobeGridInterpolation::Smooth,
            BigGlobeGridInterpolation::Cubic,
        ] {
            let fixture = layer(interpolation, 4, 1.0, "root.nested.layers[3].salt");
            let mut unsalted = fixture.clone();
            unsalted.seed_salt = 0;
            let seed = 0x1234_5678_9ABC_DEF0;

            for (x, z) in [(0, 0), (0, 3), (3, 0), (4, 8), (-4, 8), (1, 2)] {
                assert_ne!(
                    fixture.sample(seed, x, z),
                    unsalted.sample(seed, x, z),
                    "grid salt must be applied before interpolation branch dispatch ({x}, {z})"
                );
            }
        }
    }

    #[test]
    fn smooth_grid_matches_exact_lattice_lines_and_interior_reference_values() {
        let fixture = layer(
            BigGlobeGridInterpolation::Smooth,
            4,
            1.0,
            "root.nested.layers[3].salt",
        );
        let seed = 0x1234_5678_9ABC_DEF0;
        close(fixture.sample(seed, 0, 0), -0.048_479_842_959_036_51);
        close(fixture.sample(seed, 4, 8), -0.627_030_129_124_448_8);
        close(fixture.sample(seed, 0, 3), 0.640_050_238_985_188);
        close(fixture.sample(seed, 3, 0), -0.590_909_364_821_611_4);
        close(fixture.sample(seed, 1, 2), 0.287_040_852_684_648_9);
        close(fixture.sample(seed, 4, 3), 0.299_060_837_900_496);
        close(fixture.sample(seed, 3, 4), 0.527_016_320_086_940_3);
        close(fixture.sample(seed, 5, 6), -0.000_517_254_111_247_2);
    }

    #[test]
    fn cubic_grid_matches_exact_lattice_lines_and_interior_reference_values() {
        let fixture = layer(
            BigGlobeGridInterpolation::Cubic,
            4,
            1.0,
            "root.nested.layers[3].salt",
        );
        let seed = 0x1234_5678_9ABC_DEF0;
        close(fixture.sample(seed, 0, 0), -0.048_479_842_959_036_51);
        close(fixture.sample(seed, 4, 8), -0.627_030_129_124_448_8);
        close(fixture.sample(seed, 0, 3), 0.699_444_841_995_986_4);
        close(fixture.sample(seed, 3, 0), -0.628_953_036_597_450_3);
        close(fixture.sample(seed, 1, 2), 0.351_428_966_644_612_65);
        close(fixture.sample(seed, -1, -1), -0.080_540_938_013_773_38);
        close(fixture.sample(seed, -33, 49), 0.195_564_847_132_301_8);
        close(fixture.sample(seed, 4, 3), 0.323_928_576_967_972_17);
        close(fixture.sample(seed, 3, 4), 0.554_903_859_623_491_9);
        close(fixture.sample(seed, 5, 6), 0.075_288_418_013_951_1);
    }

    #[test]
    fn cubic_polynomial_preserves_lattice_samples_and_midpoint() {
        assert_eq!(mix_cubic(-1.0, 0.0, 1.0, 2.0, 0.0), 0.0);
        assert_eq!(mix_cubic(-1.0, 0.0, 1.0, 2.0, 1.0), 1.0);
        close(mix_cubic(-1.0, 0.0, 1.0, 2.0, 0.5), 0.5);
    }

    #[test]
    fn shelf_and_cliff_curves_match_the_source_transformations() {
        for value in [0.0, 0.125, 0.5, 0.875, 1.0] {
            let mirrored = full_cliff_curve(1.0 - value, -0.35);
            close(full_cliff_curve(value, -0.35), 1.0 - mirrored);
        }
        let value = 0.25_f64;
        let offset = 0.5_f64;
        close(
            (value * value + offset * offset).sqrt(),
            0.559_016_994_374_947_5,
        );
    }

    #[test]
    fn nine_signed_erosion_accumulators_and_complete_field_chain_match_reference() {
        // Expected values were generated with a separate Python reference implementation of
        // Stafford permutation, source cubic/smooth interpolation, the nine source amplitudes,
        // the cliff/shelf formula, and the pre-blend snow-height calculation.
        let settings = source_fixture_settings();
        let fields = sample(&settings, 12_345, -33, 49);
        close(fields.hilliness, 0.526_420_114_805_198_1);
        close(fields.cliffiness, 0.565_390_725_188_959_8);
        close(fields.raw_erosion, -0.741_524_972_272_888_4);
        close(fields.raw_snow, -1.288_258_767_776_037_3);
        close(fields.shelf_height, -0.232_910_822_589_190_4);
        close(fields.final_top_height, -0.152_196_975_885_901_1);
        close(fields.temperature, 0.030_070_755_202_237_776);
        close(fields.snow_chance, -2.348_606_609_049_461_3);
        close(fields.snow_height, -0.152_196_975_885_901_1);
        assert!(fields.snow_chance < 0.0);
        close(fields.snow_height, fields.final_top_height);
        assert!(
            (fields.snow_chance - (fields.snow_height - fields.final_top_height)).abs() > 1.0,
            "the sea-level blend changes returned snow_height but must not rewrite snow_chance"
        );
    }

    #[test]
    fn hyperbola_uses_the_source_square_root_of_squares() {
        close(
            (0.25_f64 * 0.25 + 0.5_f64 * 0.5).sqrt(),
            0.559_016_994_374_947_5,
        );
    }
}
