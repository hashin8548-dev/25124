use std::borrow::Cow;

use crate::{
    config::{TerrainBiomeDefinition, WorldGeneration},
    grid::GridSpec,
};

pub(super) const CHUNK_CELLS: i64 = 128;
pub(super) const SAMPLE_EDGE: usize = CHUNK_CELLS as usize + 3;
pub(super) const FACE_EDGE: usize = CHUNK_CELLS as usize;

#[derive(Clone, Debug)]
pub(super) struct TerrainParameters<'a> {
    pub seed: u64,
    pub base_height_m: f32,
    pub height_amplitude_m: f32,
    pub cliff_strength: f32,
    pub erosion_strength: f32,
    pub biomes: Cow<'a, [TerrainBiomeDefinition]>,
}

impl<'a> TerrainParameters<'a> {
    /// Borrow static world-generation data for synchronous sampling without per-sample allocation.
    pub fn from_generation(generation: &'a WorldGeneration) -> Option<Self> {
        let WorldGeneration::NaturalTerrain {
            seed,
            base_height_m,
            height_amplitude_m,
            cliff_strength,
            erosion_strength,
            biomes,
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
            biomes: Cow::Borrowed(biomes.as_slice()),
        })
    }

    /// Create the owned snapshot required by worker tasks after the RuntimeConfig borrow ends.
    pub fn owned_clone(&self) -> TerrainParameters<'static> {
        TerrainParameters {
            seed: self.seed,
            base_height_m: self.base_height_m,
            height_amplitude_m: self.height_amplitude_m,
            cliff_strength: self.cliff_strength,
            erosion_strength: self.erosion_strength,
            biomes: Cow::Owned(self.biomes.to_vec()),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct TerrainChunkData {
    pub coord: [i64; 2],
    pub start_cell: [i64; 2],
    /// 131x131 vertex-height halo around the 129x129 visible vertex patch.
    pub heights: Vec<f32>,
    /// Per-face biome index into the active world's data-driven biome profile list.
    pub biome_indices: Vec<u8>,
    /// Per-face material flag: 0 = biome surface block, 1 = biome exposed-rock block.
    pub surface_materials: Vec<u8>,
    /// Computed soil thickness for each face, used to expose bedrock after excavation.
    pub soil_depths_m: Vec<f32>,
}

impl TerrainChunkData {
    pub fn height_sample(&self, x: usize, z: usize) -> f32 {
        self.heights[z * SAMPLE_EDGE + x]
    }

    pub fn material_sample(&self, x: usize, z: usize) -> u8 {
        self.surface_materials[z * FACE_EDGE + x]
    }

    pub fn biome_sample(&self, x: usize, z: usize) -> usize {
        usize::from(self.biome_indices[z * FACE_EDGE + x])
    }

    pub fn soil_depth_sample(&self, x: usize, z: usize) -> f32 {
        self.soil_depths_m[z * FACE_EDGE + x]
    }
}

/// Generate a chunk entirely from absolute, double-precision coordinates. Neighboring chunks
/// therefore sample the exact same shared edge even after the simulation origin is rebased.
pub(super) fn generate_chunk(
    coord: [i64; 2],
    parameters: TerrainParameters<'_>,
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
            heights[z * SAMPLE_EDGE + x] = terrain_height(&parameters, world_x, world_z);
        }
    }

    let mut biome_indices = vec![0_u8; FACE_EDGE * FACE_EDGE];
    let mut surface_materials = vec![0_u8; FACE_EDGE * FACE_EDGE];
    let mut soil_depths_m = vec![0.0_f32; FACE_EDGE * FACE_EDGE];
    for z in 0..FACE_EDGE {
        for x in 0..FACE_EDGE {
            let world_x = origin.x + (start_x + x as i64) as f64 * cell_size + cell_size * 0.5;
            let world_z = origin.z + (start_z + z as i64) as f64 * cell_size + cell_size * 0.5;
            let samples = [
                heights[(z + 1) * SAMPLE_EDGE + x + 1],
                heights[(z + 1) * SAMPLE_EDGE + x + 2],
                heights[(z + 2) * SAMPLE_EDGE + x + 1],
                heights[(z + 2) * SAMPLE_EDGE + x + 2],
            ];
            let geology = surface_geology_from_samples(&parameters, world_x, world_z, samples, cell_size);
            let index = z * FACE_EDGE + x;
            biome_indices[index] = geology.biome_index as u8;
            surface_materials[index] = u8::from(geology.naturally_exposed_rock);
            soil_depths_m[index] = geology.soil_depth_m;
        }
    }

    Ok(TerrainChunkData {
        coord,
        start_cell: [start_x, start_z],
        heights,
        biome_indices,
        surface_materials,
        soil_depths_m,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SurfaceGeology {
    pub biome_index: usize,
    pub naturally_exposed_rock: bool,
    pub soil_depth_m: f32,
}

/// Sample a face-centred geology profile outside a resident chunk, using the same four-corner
/// slope and climate inputs as the asynchronous chunk generator.
pub(super) fn sample_surface_geology(
    parameters: &TerrainParameters<'_>,
    world_x: f64,
    world_z: f64,
    cell_size_m: f64,
) -> SurfaceGeology {
    let half_cell = cell_size_m * 0.5;
    let samples = [
        terrain_height(parameters, world_x - half_cell, world_z - half_cell),
        terrain_height(parameters, world_x + half_cell, world_z - half_cell),
        terrain_height(parameters, world_x - half_cell, world_z + half_cell),
        terrain_height(parameters, world_x + half_cell, world_z + half_cell),
    ];
    surface_geology_from_samples(parameters, world_x, world_z, samples, cell_size_m)
}

fn surface_geology_from_samples(
    parameters: &TerrainParameters<'_>,
    world_x: f64,
    world_z: f64,
    samples: [f32; 4],
    cell_size_m: f64,
) -> SurfaceGeology {
    let [h00, h10, h01, h11] = samples;
    let slope_x = ((h10 + h11) - (h00 + h01)) / (2.0 * cell_size_m as f32);
    let slope_z = ((h01 + h11) - (h00 + h10)) / (2.0 * cell_size_m as f32);
    let slope = (slope_x * slope_x + slope_z * slope_z).sqrt();
    let surface_height = (h00 + h10 + h01 + h11) * 0.25;
    let climate = climate_fields(parameters, world_x, world_z, surface_height);
    let biome_index = choose_biome_index(&parameters.biomes, climate.0, climate.1);
    let (naturally_exposed_rock, soil_depth_m) = exposed_rock(
        parameters,
        world_x,
        world_z,
        surface_height,
        slope,
        climate,
    );
    SurfaceGeology {
        biome_index,
        naturally_exposed_rock,
        soil_depth_m,
    }
}

pub(crate) fn sample_surface_height(
    generation: &WorldGeneration,
    world_x: f64,
    world_z: f64,
) -> Option<f64> {
    let parameters = TerrainParameters::from_generation(generation)?;
    Some(f64::from(terrain_height(&parameters, world_x, world_z)))
}

/// Resolve the natural material at a column's current excavation depth.
/// Steep or naturally thin-soil faces start as rock; digging through the stored soil depth
/// exposes the biome's rock block without relying on a visual-only material switch.
pub(crate) fn sample_surface_block_id(
    generation: &WorldGeneration,
    world_x: f64,
    world_z: f64,
    excavation_depth_m: f32,
    cell_size_m: f64,
) -> Option<String> {
    let parameters = TerrainParameters::from_generation(generation)?;
    if !excavation_depth_m.is_finite()
        || excavation_depth_m < 0.0
        || !cell_size_m.is_finite()
        || cell_size_m <= 0.0
    {
        return None;
    }

    let geology = sample_surface_geology(&parameters, world_x, world_z, cell_size_m);
    let biome = &parameters.biomes[geology.biome_index];
    let block_id = if geology.naturally_exposed_rock || excavation_depth_m >= geology.soil_depth_m {
        &biome.rock_block_id
    } else {
        &biome.surface_block_id
    };
    Some(block_id.clone())
}

fn terrain_height(parameters: &TerrainParameters<'_>, x: f64, z: f64) -> f32 {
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

    let continental = octave_noise(
        seed ^ 0x8EBC_6AF0_9C88_C6E3,
        wx,
        wz,
        &[4096.0, 2048.0, 1024.0, 512.0, 256.0, 128.0, 64.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625, 0.0078125],
    );
    let hills = octave_noise(
        seed ^ 0x5899_65CC_7537_4CC3,
        wx * 1.11,
        wz * 1.11,
        &[512.0, 256.0, 128.0, 64.0, 32.0, 16.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625],
    );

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

    // The continental fields shape broad regions, but by themselves they vary too slowly
    // inside the initial streaming radius. Add independent meso-scale hills and ridges so a
    // newly-created world has visible relief before the player travels hundreds of metres.
    let local_hills = octave_noise(
        seed ^ 0xE915_B3E6_A127_A9D1,
        wx,
        wz,
        &[256.0, 128.0, 64.0, 32.0, 16.0, 8.0],
        &[0.5, 0.4, 0.3, 0.2, 0.1, 0.05],
    );
    let ridge_field = octave_noise(
        seed ^ 0x4CF5_AD43_2745_937F,
        wx * 0.9,
        wz * 0.9,
        &[512.0, 256.0, 128.0, 64.0, 32.0, 16.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625],
    );
    let broad_relief = continental * 0.25 + hills * 0.75;
    let ridge_relief = 1.0 - ridge_field.abs() - 0.68;
    let preliminary_height = parameters.base_height_m
        + (broad_relief * 0.45 + local_hills * 0.95 + ridge_relief * 0.20)
            * parameters.height_amplitude_m;
    // Blend climate profiles for continuous geometry. Surface material selection remains
    // categorical per face, but biome boundaries must not introduce height discontinuities.
    let climate = climate_fields(parameters, x, z, preliminary_height);
    let [relief_scale, erosion_scale, cliff_scale, _] =
        blended_biome_parameters(&parameters.biomes, climate);

    let shoulder = shelf * parameters.height_amplitude_m * 0.095 * relief_scale;
    let escarpment = (cliff_mask - 0.25).max(0.0)
        * parameters.height_amplitude_m
        * 0.16
        * cliff_field.signum()
        * cliff_scale;
    let erosion_relief = erosion
        * parameters.height_amplitude_m
        * 0.11
        * parameters.erosion_strength
        * erosion_scale;

    // A warped zero-contour field forms branching drainage channels. Moisture gates channel
    // strength, while biome erosion controls their depth; this is not a rasterized river grid.
    let drainage_warp = octave_noise(
        seed ^ 0xC13F_A9A9_02A6_328F,
        x,
        z,
        &[1024.0, 512.0, 256.0],
        &[0.5, 0.25, 0.125],
    ) * 86.0;
    let drainage = octave_noise(
        seed ^ 0x91E1_0DA5_C79E_7B1D,
        wx + f64::from(drainage_warp),
        wz - f64::from(drainage_warp) * 0.63,
        &[2048.0, 1024.0, 512.0, 256.0, 128.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125],
    );
    let moisture = climate.1;
    let channel_mask = 1.0 - smoothstep(0.025, 0.14, drainage.abs());
    let moisture_gate = smoothstep(-0.55, 0.15, moisture);
    let river_carve =
        channel_mask * moisture_gate * parameters.height_amplitude_m * 0.075 * erosion_scale;

    preliminary_height + shoulder + escarpment + erosion_relief - river_carve
}

fn climate_fields(
    parameters: &TerrainParameters<'_>,
    x: f64,
    z: f64,
    surface_height: f32,
) -> (f32, f32) {
    let seed = parameters.seed;
    let temperature = octave_noise(
        seed ^ 0xA24B_AED4_963E_E407,
        x - 2831.0,
        z + 617.0,
        &[8192.0, 4096.0, 2048.0, 1024.0, 512.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125],
    );
    let thermal_lapse = (surface_height - parameters.base_height_m).max(0.0) * 0.0016;
    let temperature = (temperature - thermal_lapse).clamp(-1.0, 1.0);

    let moisture_warp_x = octave_noise(
        seed ^ 0x9FB2_1C65_1E98_DF25,
        x,
        z,
        &[2048.0, 1024.0, 512.0],
        &[0.5, 0.25, 0.125],
    ) * 128.0;
    let moisture_warp_z = octave_noise(
        seed ^ 0xC6A4_A793_5BD1_E995,
        x - 119.0,
        z + 877.0,
        &[2048.0, 1024.0, 512.0],
        &[0.5, 0.25, 0.125],
    ) * 128.0;
    let moisture = octave_noise(
        seed ^ 0xD6E8_FEB8_6659_FD93,
        x + f64::from(moisture_warp_x),
        z + f64::from(moisture_warp_z),
        &[4096.0, 2048.0, 1024.0, 512.0, 256.0, 128.0],
        &[0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625],
    )
    .clamp(-1.0, 1.0);

    (temperature, moisture)
}

fn interval_distance(value: f32, interval: [f32; 2]) -> f32 {
    if value < interval[0] {
        interval[0] - value
    } else if value > interval[1] {
        value - interval[1]
    } else {
        0.0
    }
}

/// Smoothly blend landform controls across climate-profile boundaries.
fn blended_biome_parameters(biomes: &[TerrainBiomeDefinition], climate: (f32, f32)) -> [f32; 4] {
    if biomes.is_empty() {
        return [1.0, 1.0, 1.0, 1.5];
    }

    const TRANSITION_WIDTH: f32 = 0.35;
    let lowest_priority = biomes.iter().map(|biome| biome.priority).min().unwrap_or(0);
    let mut total_weight = 0.0_f32;
    let mut relief = 0.0_f32;
    let mut erosion = 0.0_f32;
    let mut cliffs = 0.0_f32;
    let mut soil_depth = 0.0_f32;

    for biome in biomes {
        let distance = interval_distance(climate.0, biome.temperature_range)
            + interval_distance(climate.1, biome.moisture_range);
        let proximity = (1.0 - distance / TRANSITION_WIDTH).clamp(0.0, 1.0);
        let proximity = proximity * proximity * (3.0 - 2.0 * proximity);
        let priority_delta = (i64::from(biome.priority) - i64::from(lowest_priority)) as f32;
        let priority_weight = 1.0 + priority_delta.clamp(0.0, 50.0) * 0.01;
        let weight = proximity * priority_weight;
        total_weight += weight;
        relief += biome.relief_scale * weight;
        erosion += biome.erosion_scale * weight;
        cliffs += biome.cliff_scale * weight;
        soil_depth += biome.soil_depth_m * weight;
    }

    if total_weight <= f32::EPSILON {
        let nearest = choose_biome_index(biomes, climate.0, climate.1);
        let biome = &biomes[nearest];
        return [
            biome.relief_scale,
            biome.erosion_scale,
            biome.cliff_scale,
            biome.soil_depth_m,
        ];
    }

    [
        relief / total_weight,
        erosion / total_weight,
        cliffs / total_weight,
        soil_depth / total_weight,
    ]
}

fn choose_biome_index(biomes: &[TerrainBiomeDefinition], temperature: f32, moisture: f32) -> usize {
    let mut matching: Option<(i32, usize)> = None;
    let mut nearest: Option<(f32, i32, usize)> = None;

    for (index, biome) in biomes.iter().enumerate() {
        let distance = interval_distance(temperature, biome.temperature_range)
            + interval_distance(moisture, biome.moisture_range);
        if distance == 0.0 && matching.is_none_or(|(priority, _)| biome.priority > priority) {
            matching = Some((biome.priority, index));
        }
        if nearest.is_none_or(|(best_distance, best_priority, _)| {
            distance < best_distance
                || (distance == best_distance && biome.priority > best_priority)
        }) {
            nearest = Some((distance, biome.priority, index));
        }
    }

    matching
        .map(|(_, index)| index)
        .or_else(|| nearest.map(|(_, _, index)| index))
        .unwrap_or(0)
}

fn exposed_rock(
    parameters: &TerrainParameters<'_>,
    x: f64,
    z: f64,
    surface_height: f32,
    slope: f32,
    climate: (f32, f32),
) -> (bool, f32) {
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
    let moisture = climate.1;
    let altitude = surface_height - parameters.base_height_m;
    let [_, _, cliff_scale, base_soil_depth] =
        blended_biome_parameters(&parameters.biomes, climate);
    let soil_depth = (base_soil_depth + foliage * 0.45 + moisture * 0.22 + rock_patch * 0.2
        - slope * 1.05
        - altitude.max(0.0) * 0.006)
        .clamp(0.1, 8.0);
    let cliff_scale = cliff_scale.max(0.25);
    let cliff_threshold = 0.78 / cliff_scale;
    let exposed = slope > cliff_threshold
        || (slope > 0.34 / cliff_scale && rock_patch > 0.47)
        || (soil_depth < 0.48 && rock_patch > -0.12);
    (exposed, soil_depth)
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

/// Bicubic value noise. Four lattice samples per axis provide smooth first derivatives
/// across cell boundaries, matching the cubic-grid character used by the reference fields.
fn value_noise(seed: u64, x: f64, z: f64, scale: f64) -> f32 {
    let scale = scale.max(0.001);
    let gx = x / scale;
    let gz = z / scale;
    let x0 = gx.floor() as i64;
    let z0 = gz.floor() as i64;
    let tx = (gx - x0 as f64) as f32;
    let tz = (gz - z0 as f64) as f32;

    let mut rows = [0.0_f32; 4];
    for (row_index, row) in rows.iter_mut().enumerate() {
        let sample_z = z0.saturating_add(row_index as i64 - 1);
        let samples = [
            hash_value(seed, x0.saturating_sub(1), sample_z),
            hash_value(seed, x0, sample_z),
            hash_value(seed, x0.saturating_add(1), sample_z),
            hash_value(seed, x0.saturating_add(2), sample_z),
        ];
        *row = cubic_interpolate(samples[0], samples[1], samples[2], samples[3], tx);
    }

    cubic_interpolate(rows[0], rows[1], rows[2], rows[3], tz)
}

fn cubic_interpolate(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + b) * t + c) * t + p1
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

    fn params() -> TerrainParameters<'static> {
        TerrainParameters {
            seed: 25124,
            base_height_m: 24.0,
            height_amplitude_m: 52.0,
            cliff_strength: 1.0,
            erosion_strength: 1.0,
            biomes: Cow::Owned(vec![
                TerrainBiomeDefinition {
                    id: "alpine".to_owned(),
                    priority: 30,
                    temperature_range: [-1.0, -0.55],
                    moisture_range: [-1.0, 1.0],
                    relief_scale: 1.2,
                    erosion_scale: 1.25,
                    cliff_scale: 1.35,
                    soil_depth_m: 0.4,
                    surface_block_id: "dirt".to_owned(),
                    rock_block_id: "stone".to_owned(),
                },
                TerrainBiomeDefinition {
                    id: "arid".to_owned(),
                    priority: 20,
                    temperature_range: [0.15, 1.0],
                    moisture_range: [-1.0, -0.25],
                    relief_scale: 1.05,
                    erosion_scale: 0.7,
                    cliff_scale: 1.15,
                    soil_depth_m: 0.65,
                    surface_block_id: "dirt".to_owned(),
                    rock_block_id: "stone".to_owned(),
                },
                TerrainBiomeDefinition {
                    id: "temperate".to_owned(),
                    priority: 10,
                    temperature_range: [-0.55, 1.0],
                    moisture_range: [-0.25, 1.0],
                    relief_scale: 1.0,
                    erosion_scale: 1.0,
                    cliff_scale: 1.0,
                    soil_depth_m: 2.4,
                    surface_block_id: "dirt".to_owned(),
                    rock_block_id: "stone".to_owned(),
                },
            ]),
        }
    }

    #[test]
    fn synchronous_sampling_borrows_biomes_and_worker_snapshots_own_them() {
        let source = params();
        let generation = WorldGeneration::NaturalTerrain {
            seed: source.seed,
            biomes: source.biomes.to_vec(),
            chunk_size_cells: 128,
            base_height_m: source.base_height_m,
            height_amplitude_m: source.height_amplitude_m,
            cliff_strength: source.cliff_strength,
            erosion_strength: source.erosion_strength,
        };
        let borrowed = TerrainParameters::from_generation(&generation).unwrap();
        let WorldGeneration::NaturalTerrain { biomes, .. } = &generation else {
            unreachable!();
        };
        assert!(matches!(borrowed.biomes, Cow::Borrowed(_)));
        assert!(std::ptr::eq(borrowed.biomes.as_ptr(), biomes.as_ptr()));

        let worker_snapshot = borrowed.owned_clone();
        assert!(matches!(worker_snapshot.biomes, Cow::Owned(_)));
        assert_eq!(
            terrain_height(&borrowed, -1234.5, 6789.25),
            terrain_height(&worker_snapshot, -1234.5, 6789.25)
        );
    }

    #[test]
    fn terrain_height_is_seeded_and_repeatable() {
        let p = params();
        let a = terrain_height(&p, -138.25, 71.5);
        let b = terrain_height(&p, -138.25, 71.5);
        assert_eq!(a, b);
        let mut other_seed = p.clone();
        other_seed.seed += 1;
        assert_ne!(a, terrain_height(&other_seed, -138.25, 71.5));
    }

    #[test]
    fn initial_chunk_has_visible_elevation_relief_for_multiple_seeds() {
        for seed in [25_124_u64, 1_000, 1_764_412_345_678_901] {
            let mut parameters = params();
            parameters.seed = seed;
            let mut minimum = f32::INFINITY;
            let mut maximum = f32::NEG_INFINITY;

            // A 1 m probe grid covers the first 32 m chunk seen by a new player.
            for z in 0..=32 {
                for x in 0..=32 {
                    let height = terrain_height(&parameters, f64::from(x), f64::from(z));
                    minimum = minimum.min(height);
                    maximum = maximum.max(height);
                }
            }

            assert!(
                maximum - minimum >= 7.0,
                "seed {seed} produced only {:.2} m of relief in the initial chunk",
                maximum - minimum
            );
        }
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
        assert_eq!(a.biome_indices, b.biome_indices);
        assert_eq!(a.surface_materials, b.surface_materials);
        assert_eq!(a.soil_depths_m, b.soil_depths_m);
    }

    #[test]
    fn generated_chunk_stores_bounded_soil_depth_for_every_face() {
        let data =
            generate_chunk([0, 0], params(), GridSpec::new(0.25, DVec3::ZERO).unwrap()).unwrap();

        assert_eq!(data.soil_depths_m.len(), FACE_EDGE * FACE_EDGE);
        assert!(
            data.soil_depths_m
                .iter()
                .all(|depth| (0.1..=8.0).contains(depth))
        );
    }

    #[test]
    fn sample_surface_material_reveals_rock_after_soil_is_removed() {
        let mut source = params();
        source.height_amplitude_m = 0.0;
        source.cliff_strength = 0.0;
        for biome in source.biomes.to_mut() {
            biome.soil_depth_m = 8.0;
        }
        let generation = WorldGeneration::NaturalTerrain {
            seed: source.seed,
            biomes: source.biomes.to_vec(),
            chunk_size_cells: 128,
            base_height_m: source.base_height_m,
            height_amplitude_m: source.height_amplitude_m,
            cliff_strength: source.cliff_strength,
            erosion_strength: source.erosion_strength,
        };

        assert_eq!(
            sample_surface_block_id(&generation, 0.0, 0.0, 0.0, 0.25).as_deref(),
            Some("dirt")
        );
        assert_eq!(
            sample_surface_block_id(&generation, 0.0, 0.0, 8.0, 0.25).as_deref(),
            Some("stone")
        );
    }

    #[test]
    fn biome_landform_parameters_blend_continuously_across_profile_edges() {
        let p = params();
        let boundary = -0.55_f32;
        let epsilon = 1.0e-4_f32;
        let left = blended_biome_parameters(&p.biomes, (boundary - epsilon, 0.0));
        let at = blended_biome_parameters(&p.biomes, (boundary, 0.0));
        let right = blended_biome_parameters(&p.biomes, (boundary + epsilon, 0.0));

        for index in 0..4 {
            assert!((left[index] - at[index]).abs() < 1.0e-3);
            assert!((right[index] - at[index]).abs() < 1.0e-3);
        }
    }

    #[test]
    fn biome_landform_parameters_resolve_to_single_profile_away_from_edges() {
        let p = params();
        let alpine = blended_biome_parameters(&p.biomes, (-0.9, 0.8));
        assert!((alpine[0] - 1.2).abs() < 1.0e-6);
        assert!((alpine[1] - 1.25).abs() < 1.0e-6);
        assert!((alpine[2] - 1.35).abs() < 1.0e-6);
        assert!((alpine[3] - 0.4).abs() < 1.0e-6);
    }

    #[test]
    fn biome_selection_uses_climate_ranges_and_priority() {
        let p = params();
        assert_eq!(choose_biome_index(&p.biomes, -0.8, 0.4), 0);
        assert_eq!(choose_biome_index(&p.biomes, 0.55, -0.65), 1);
        assert_eq!(choose_biome_index(&p.biomes, 0.1, 0.65), 2);
    }

    #[test]
    fn climate_fields_are_deterministic_at_negative_and_large_coordinates() {
        let p = params();
        let a = climate_fields(&p, -987654.25, 1234567.5, 31.0);
        let b = climate_fields(&p, -987654.25, 1234567.5, 31.0);
        assert_eq!(a, b);
        assert!((-1.0..=1.0).contains(&a.0));
        assert!((-1.0..=1.0).contains(&a.1));
    }

    #[test]
    fn bicubic_noise_interpolates_its_lattice_values_exactly() {
        let seed = 0x25124_u64;
        let scale = 73.0;
        for z in -4_i64..=4 {
            for x in -4_i64..=4 {
                let sampled = value_noise(seed, x as f64 * scale, z as f64 * scale, scale);
                assert_eq!(sampled, hash_value(seed, x, z));
            }
        }
    }

    #[test]
    fn bicubic_noise_is_continuous_across_lattice_boundaries() {
        let seed = 0x00C0_FFEE_u64;
        let scale = 128.0;
        let epsilon = scale * 1.0e-6;
        for boundary in -8_i64..=8 {
            let x = boundary as f64 * scale;
            let before = value_noise(seed, x - epsilon, 19.75, scale);
            let at = value_noise(seed, x, 19.75, scale);
            let after = value_noise(seed, x + epsilon, 19.75, scale);
            assert!((before - at).abs() < 1.0e-4);
            assert!((after - at).abs() < 1.0e-4);
        }
    }

    #[test]
    fn large_absolute_coordinates_retain_sub_meter_terrain_detail() {
        let p = params();
        let x = 100_000_000.125_f64;
        let a = terrain_height(&p, x, -82_000_000.125);
        let b = terrain_height(&p, x + 0.25, -82_000_000.125);
        assert_ne!(a, b);
    }
    #[test]
    fn independent_face_geology_sampler_matches_generated_chunk_profiles() {
        let grid = GridSpec::new(0.25, DVec3::ZERO).unwrap();
        let p = params();
        let data = generate_chunk([0, 0], p.clone(), grid).unwrap();
        let cell_x = 43_usize;
        let cell_z = 77_usize;
        let world_x = (cell_x as f64 + 0.5) * grid.cell_size_world_units();
        let world_z = (cell_z as f64 + 0.5) * grid.cell_size_world_units();
        let sampled = sample_surface_geology(&p, world_x, world_z, grid.cell_size_world_units());
        assert_eq!(sampled.biome_index, data.biome_sample(cell_x, cell_z));
        assert_eq!(
            sampled.naturally_exposed_rock,
            data.material_sample(cell_x, cell_z) == 1
        );
        assert!((sampled.soil_depth_m - data.soil_depth_sample(cell_x, cell_z)).abs() < 1.0e-4);
    }


}
