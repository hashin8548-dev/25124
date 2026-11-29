use crate::{config::WorldGeneration, grid::GridSpec};

pub(super) const CHUNK_CELLS: i64 = 128;
pub(super) const SAMPLE_EDGE: usize = CHUNK_CELLS as usize + 3;
pub(super) const FACE_EDGE: usize = CHUNK_CELLS as usize;

#[derive(Clone, Copy, Debug)]
pub(super) struct TerrainParameters {
    pub seed: u64,
    pub base_height_m: f32,
    pub height_amplitude_m: f32,
    pub cliff_strength: f32,
    pub erosion_strength: f32,
}

impl TerrainParameters {
    pub fn from_generation(generation: &WorldGeneration) -> Option<Self> {
        let WorldGeneration::NaturalTerrain {
            seed,
            base_height_m,
            height_amplitude_m,
            cliff_strength,
            erosion_strength,
            ..
        } = generation
        else {
            return None;
        };
        Some(Self {
            seed: *seed,
            base_height_m: *base_height_m,
            height_amplitude_m: *height_amplitude_m,
            cliff_strength: *cliff_strength,
            erosion_strength: *erosion_strength,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct TerrainChunkData {
    pub coord: [i64; 2],
    pub start_cell: [i64; 2],
    /// 131x131 vertex-height halo around the 129x129 visible vertex patch.
    pub heights: Vec<f32>,
    /// Palette index per face: 0 = configured surface block, 1 = configured exposed-rock block.
    pub surface_materials: Vec<u8>,
}

impl TerrainChunkData {
    pub fn height_sample(&self, x: usize, z: usize) -> f32 {
        self.heights[z * SAMPLE_EDGE + x]
    }

    pub fn material_sample(&self, x: usize, z: usize) -> u8 {
        self.surface_materials[z * FACE_EDGE + x]
    }
}

/// Generate a chunk entirely from absolute, double-precision coordinates. Neighboring chunks
/// therefore sample the exact same shared edge even after the simulation origin is rebased.
pub(super) fn generate_chunk(
    coord: [i64; 2],
    parameters: TerrainParameters,
    grid: GridSpec,
) -> Result<TerrainChunkData, String> {
    let start_x = coord[0]
        .checked_mul(CHUNK_CELLS)
        .ok_or_else(|| "terrain chunk X coordinate overflowed".to_owned())?;
    let start_z = coord[1]
        .checked_mul(CHUNK_CELLS)
        .ok_or_else(|| "terrain chunk Z coordinate overflowed".to_owned())?;
    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();

    let mut heights = vec![0.0_f32; SAMPLE_EDGE * SAMPLE_EDGE];
    for z in 0..SAMPLE_EDGE {
        for x in 0..SAMPLE_EDGE {
            let cell_x = start_x + x as i64 - 1;
            let cell_z = start_z + z as i64 - 1;
            let world_x = origin.x + cell_x as f64 * cell_size;
            let world_z = origin.z + cell_z as f64 * cell_size;
            heights[z * SAMPLE_EDGE + x] = terrain_height(parameters, world_x, world_z);
        }
    }

    let mut surface_materials = vec![0_u8; FACE_EDGE * FACE_EDGE];
    for z in 0..FACE_EDGE {
        for x in 0..FACE_EDGE {
            let world_x = origin.x + (start_x + x as i64) as f64 * cell_size + cell_size * 0.5;
            let world_z = origin.z + (start_z + z as i64) as f64 * cell_size + cell_size * 0.5;
            let h00 = heights[(z + 1) * SAMPLE_EDGE + x + 1];
            let h10 = heights[(z + 1) * SAMPLE_EDGE + x + 2];
            let h01 = heights[(z + 2) * SAMPLE_EDGE + x + 1];
            let h11 = heights[(z + 2) * SAMPLE_EDGE + x + 2];
            let slope_x = ((h10 + h11) - (h00 + h01)) / (2.0 * cell_size as f32);
            let slope_z = ((h01 + h11) - (h00 + h10)) / (2.0 * cell_size as f32);
            let slope = (slope_x * slope_x + slope_z * slope_z).sqrt();
            let surface_height = (h00 + h10 + h01 + h11) * 0.25;
            let rock = exposed_rock(parameters, world_x, world_z, surface_height, slope);
            surface_materials[z * FACE_EDGE + x] = u8::from(rock);
        }
    }

    Ok(TerrainChunkData {
        coord,
        start_cell: [start_x, start_z],
        heights,
        surface_materials,
    })
}

pub(crate) fn sample_surface_height(
    generation: &WorldGeneration,
    world_x: f64,
    world_z: f64,
) -> Option<f64> {
    let parameters = TerrainParameters::from_generation(generation)?;
    Some(f64::from(terrain_height(parameters, world_x, world_z)))
}

/// Sample the generated surface material at the centre of one configured grid cell.
pub(crate) fn sample_surface_is_stone(
    generation: &WorldGeneration,
    world_x: f64,
    world_z: f64,
    cell_size: f64,
) -> Option<bool> {
    if !cell_size.is_finite() || cell_size <= 0.0 {
        return None;
    }
    let parameters = TerrainParameters::from_generation(generation)?;
    let half_cell = cell_size * 0.5;
    let h00 = terrain_height(parameters, world_x - half_cell, world_z - half_cell);
    let h10 = terrain_height(parameters, world_x + half_cell, world_z - half_cell);
    let h01 = terrain_height(parameters, world_x - half_cell, world_z + half_cell);
    let h11 = terrain_height(parameters, world_x + half_cell, world_z + half_cell);
    let slope_x = ((h10 + h11) - (h00 + h01)) / (2.0 * cell_size as f32);
    let slope_z = ((h01 + h11) - (h00 + h10)) / (2.0 * cell_size as f32);
    let slope = (slope_x * slope_x + slope_z * slope_z).sqrt();
    let surface_height = (h00 + h10 + h01 + h11) * 0.25;
    Some(exposed_rock(
        parameters,
        world_x,
        world_z,
        surface_height,
        slope,
    ))
}

fn terrain_height(parameters: TerrainParameters, x: f64, z: f64) -> f32 {
    let seed = parameters.seed;
    // Low-frequency domain warping breaks the mechanical symmetry of regular noise lattices.
    // Noise coordinates remain f64 so cell detail survives at very large absolute positions.
    let warp_x = octave_noise(
        seed ^ 0xA076_1D64_78BD_642F,
        x,
        z,
        &[512.0, 256.0, 128.0],
        &[1.0, 0.45, 0.2],
    ) * 54.0;
    let warp_z = octave_noise(
        seed ^ 0xE703_7ED1_A0B4_28DB,
        x + 731.0,
        z - 419.0,
        &[512.0, 256.0, 128.0],
        &[1.0, 0.45, 0.2],
    ) * 54.0;
    let wx = x + f64::from(warp_x);
    let wz = z + f64::from(warp_z);

    // Continental relief: broad cubic-smoothed fields carry the silhouette over kilometres.
    let continental = octave_noise(
        seed ^ 0x8EBC_6AF0_9C88_C6E3,
        wx,
        wz,
        &[4096.0, 2048.0, 1024.0, 512.0, 256.0, 128.0, 64.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625, 0.0078125],
    );
    // Secondary hill systems add regional shoulders and rolling terrain without voxel steps.
    let hills = octave_noise(
        seed ^ 0x5899_65CC_7537_4CC3,
        wx * 1.11,
        wz * 1.11,
        &[512.0, 256.0, 128.0, 64.0, 32.0, 16.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625],
    );

    // Separate cliffiness and shelf-height fields produce broad escarpments and rounded benches.
    let cliff_field = octave_noise(
        seed ^ 0x1D8E_4E27_C47D_124F,
        wx,
        wz,
        &[1024.0, 512.0, 256.0, 128.0, 64.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125],
    );
    let ridge = 1.0 - cliff_field.abs();
    let cliff_mask = smoothstep(0.34, 0.78, ridge) * parameters.cliff_strength;
    let shelf_a = octave_noise(
        seed ^ 0xEB44_ACC8_2B11_8C3A,
        wx,
        wz,
        &[512.0, 256.0, 128.0],
        &[0.5, 0.25, 0.125],
    );
    let shelf_b = octave_noise(
        seed ^ 0xC6BC_2796_92B5_C323,
        wx,
        wz,
        &[256.0, 128.0, 64.0],
        &[0.5, 0.25, 0.125],
    );
    let shelf_c = octave_noise(
        seed ^ 0xD1B5_4A32_D192_ED03,
        wx,
        wz,
        &[128.0, 64.0, 32.0],
        &[0.5, 0.25, 0.125],
    );
    let shelf_d = octave_noise(
        seed ^ 0xABC9_8328_7AFA_92A1,
        wx,
        wz,
        &[64.0, 32.0, 16.0],
        &[0.5, 0.25, 0.125],
    );
    let shelf = shelf_curve(shelf_a * 0.5 - shelf_b * 0.25 + shelf_c * 0.125 - shelf_d * 0.0625);

    // Signed multi-scale erosion breaks down slopes and produces long, asymmetric drainage forms.
    let erosion = octave_noise(
        seed ^ 0xDB4F_0B91_75AE_2165,
        wx * 0.93,
        wz * 0.93,
        &[
            4096.0, 2048.0, 1024.0, 512.0, 256.0, 128.0, 64.0, 32.0, 16.0, 8.0, 4.0,
        ],
        &[
            0.5,
            -0.25,
            0.125,
            -0.0625,
            0.03125,
            -0.015625,
            0.0078125,
            -0.00390625,
            0.001953125,
            -0.0009765625,
            0.00048828125,
        ],
    );

    let large_relief = continental * 0.72 + hills * 0.28;
    let shoulder = shelf * parameters.height_amplitude_m * 0.095;
    let escarpment =
        (cliff_mask - 0.25).max(0.0) * parameters.height_amplitude_m * 0.16 * cliff_field.signum();
    let erosion_relief =
        erosion * parameters.height_amplitude_m * 0.11 * parameters.erosion_strength;
    parameters.base_height_m
        + large_relief * parameters.height_amplitude_m * 0.52
        + shoulder
        + escarpment
        + erosion_relief
}

fn exposed_rock(
    parameters: TerrainParameters,
    x: f64,
    z: f64,
    surface_height: f32,
    slope: f32,
) -> bool {
    let foliage = octave_noise(
        parameters.seed ^ 0x94D0_49BB_1331_11EB,
        x,
        z,
        &[256.0, 128.0, 64.0, 32.0],
        &[0.5, 0.25, 0.125, 0.0625],
    );
    let rock_patch = octave_noise(
        parameters.seed ^ 0xBF58_476D_1CE4_E5B9,
        x,
        z,
        &[64.0, 32.0, 16.0, 8.0],
        &[0.5, 0.25, 0.125, 0.0625],
    );
    let altitude = surface_height - parameters.base_height_m;
    let soil_depth =
        (1.65 + foliage * 0.75 + rock_patch * 0.25 - slope * 1.05 - altitude.max(0.0) * 0.006)
            .clamp(0.2, 3.5);
    slope > 0.78 || (slope > 0.34 && rock_patch > 0.47) || (soil_depth < 0.48 && rock_patch > -0.12)
}

fn octave_noise(seed: u64, x: f64, z: f64, scales: &[f64], amplitudes: &[f32]) -> f32 {
    let mut sum = 0.0;
    let mut weight_sum = 0.0;
    for (index, (&scale, &amplitude)) in scales.iter().zip(amplitudes).enumerate() {
        let layer_seed = seed.wrapping_add((index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        sum += value_noise(layer_seed, x, z, scale) * amplitude;
        weight_sum += amplitude.abs();
    }
    if weight_sum > 0.0 {
        sum / weight_sum
    } else {
        0.0
    }
}

fn value_noise(seed: u64, x: f64, z: f64, scale: f64) -> f32 {
    let scale = scale.max(0.001);
    let gx = x / scale;
    let gz = z / scale;
    let x0 = gx.floor() as i64;
    let z0 = gz.floor() as i64;
    let tx = fade((gx - x0 as f64) as f32);
    let tz = fade((gz - z0 as f64) as f32);
    let a = hash_value(seed, x0, z0);
    let b = hash_value(seed, x0.saturating_add(1), z0);
    let c = hash_value(seed, x0, z0.saturating_add(1));
    let d = hash_value(seed, x0.saturating_add(1), z0.saturating_add(1));
    lerp(lerp(a, b, tx), lerp(c, d, tx), tz)
}

fn hash_value(seed: u64, x: i64, z: i64) -> f32 {
    let mut value = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as u64).wrapping_mul(0xD1B5_4A32_D192_ED03);
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^= value >> 31;
    let unit = ((value >> 40) as f32) / ((1_u32 << 24) as f32);
    unit * 2.0 - 1.0
}

fn fade(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn shelf_curve(value: f32) -> f32 {
    let value = (value / 0.875).clamp(-1.0, 1.0);
    1.0 - 2.0 * (1.0 - (1.0 - value.abs()).powi(2)).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::DVec3;

    fn params() -> TerrainParameters {
        TerrainParameters {
            seed: 25124,
            base_height_m: 24.0,
            height_amplitude_m: 52.0,
            cliff_strength: 1.0,
            erosion_strength: 1.0,
        }
    }

    #[test]
    fn terrain_height_is_seeded_and_repeatable() {
        let p = params();
        let a = terrain_height(p, -138.25, 71.5);
        let b = terrain_height(p, -138.25, 71.5);
        assert_eq!(a, b);
        assert_ne!(
            a,
            terrain_height(
                TerrainParameters {
                    seed: p.seed + 1,
                    ..p
                },
                -138.25,
                71.5
            )
        );
    }

    #[test]
    fn chunk_boundaries_share_identical_absolute_samples() {
        let grid = GridSpec::new(0.25, DVec3::ZERO).unwrap();
        let left = generate_chunk([0, 0], params(), grid).unwrap();
        let right = generate_chunk([1, 0], params(), grid).unwrap();
        for z in 0..SAMPLE_EDGE {
            assert_eq!(left.height_sample(129, z), right.height_sample(1, z));
        }
    }

    #[test]
    fn negative_chunk_coordinates_are_deterministic() {
        let grid = GridSpec::new(0.25, DVec3::ZERO).unwrap();
        let a = generate_chunk([-2, -1], params(), grid).unwrap();
        let b = generate_chunk([-2, -1], params(), grid).unwrap();
        assert_eq!(a.heights, b.heights);
        assert_eq!(a.surface_materials, b.surface_materials);
    }

    #[test]
    fn large_absolute_coordinates_retain_sub_meter_terrain_detail() {
        let p = params();
        let x = 100_000_000.125_f64;
        let a = terrain_height(p, x, -82_000_000.125);
        let b = terrain_height(p, x + 0.25, -82_000_000.125);
        assert_ne!(a, b);
    }
}
