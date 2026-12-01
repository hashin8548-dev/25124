use std::collections::HashMap;

use crate::{grid::GridSpec, terrain::water::WaterChunkData};

use super::lakes::BigGlobeLakePlacement;
use super::{
    CHUNK_CELLS, FACE_EDGE, SAMPLE_EDGE, TerrainParameters, climate_fields, source_water_surface_y,
    surface_geology_from_samples, terrain_height_with_lakes,
};

const TREE_SPACING_CELLS: i64 = 9;
const TREE_JITTER_CELLS: i64 = 1;
pub(super) const GENERATION_HALO_CELLS: i64 = 13;
const TREE_HALO_CELLS: i64 = GENERATION_HALO_CELLS;
const FLOWER_SPACING_CELLS: i64 = 5;
const MUSHROOM_SPACING_CELLS: i64 = 7;
const INV_U24: f32 = 1.0 / 16_777_216.0;

const TREE_PLACEMENT_SALT: u64 = 0xA9D3_6B17_2F48_C501;
const TREE_DENSITY_SALT: u64 = 0xEB73_21AC_94D6_805F;
const TREE_VARIANT_SALT: u64 = 0x4F1B_7C29_8D62_E305;
const TREE_HEIGHT_SALT: u64 = 0xC8E4_31A7_5B90_D26F;
const TREE_TRUNK_SALT: u64 = 0x27A1_9D53_E6B4_80CF;
const TREE_CANOPY_SALT: u64 = 0xD3B7_0529_8E41_F6AC;
const TREE_BRANCH_SALT: u64 = 0x61E2_A94D_37C8_05FB;
const TREE_LEAF_SALT: u64 = 0xB584_2E71_9C03_D6AF;
const FLOWER_PLACEMENT_SALT: u64 = 0x73D9_0A46_C2E5_1B8F;
const FLOWER_VARIANT_SALT: u64 = 0xE1A6_5D30_8B42_C79F;
const MUSHROOM_PLACEMENT_SALT: u64 = 0x3C85_F1A9_64D2_0E7B;
const MUSHROOM_VARIANT_SALT: u64 = 0x95B2_7E14_A3C8_60DF;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::terrain) enum GroundPlantKind {
    Dandelion,
    Poppy,
    BrownMushroom,
    RedMushroom,
}

impl GroundPlantKind {
    pub(in crate::terrain) const fn block_id(self) -> &'static str {
        match self {
            Self::Dandelion => "dandelion",
            Self::Poppy => "poppy",
            Self::BrownMushroom => "brown_mushroom",
            Self::RedMushroom => "red_mushroom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::terrain) struct LogSegment {
    pub(in crate::terrain) start: [f32; 3],
    pub(in crate::terrain) end: [f32; 3],
    pub radius: f32,
    pub(in crate::terrain) cap_start: bool,
    pub(in crate::terrain) cap_end: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::terrain) struct LeafCard {
    pub center: [f32; 3],
    pub width: f32,
    pub height: f32,
    pub yaw_radians: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::terrain) struct GroundPlant {
    pub center: [f32; 3],
    pub(in crate::terrain) normal: [f32; 3],
    pub width: f32,
    pub height: f32,
    pub yaw_radians: f32,
    pub(in crate::terrain) kind: GroundPlantKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::terrain) struct TrunkCollider {
    pub center: [f32; 3],
    pub(in crate::terrain) base_y: f32,
    pub height: f32,
    pub radius: f32,
}

/// Chunk-owned, render-ready vegetation data. Coordinates are relative to the terrain root:
/// X/Z are metres from the chunk's minimum corner and Y is relative to base_height_m.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::terrain) struct VegetationChunkData {
    pub(in crate::terrain) log_segments: Vec<LogSegment>,
    pub leaves: Vec<LeafCard>,
    pub ground_plants: Vec<GroundPlant>,
    /// One bounded trunk collider per tree whose root cell belongs to this chunk.
    pub trunk_colliders: Vec<TrunkCollider>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OakVariant {
    Compact,
    Standard,
    BroadCanopy,
}

#[derive(Clone, Copy, Debug)]
struct TreeProfile {
    variant: OakVariant,
    supported_biomes: &'static [&'static str],
    trunk_height_m: [f32; 2],
    trunk_radius_m: [f32; 2],
    branch_count: [u8; 2],
    branch_attach_fraction: [f32; 2],
    branch_length_cells: [u8; 2],
    branch_rise_per_cell_m: [f32; 2],
    canopy_radius_m: [f32; 2],
    canopy_half_height_m: [f32; 2],
    canopy_density: f32,
    min_spacing_m: f32,
    min_soil_depth_m: f32,
    moisture_range: [f32; 2],
    temperature_range: [f32; 2],
    max_slope_gradient: f32,
    max_bounds_m: [f32; 3],
}

const OAK_PROFILES: [TreeProfile; 3] = [
    TreeProfile {
        variant: OakVariant::Compact,
        supported_biomes: &["temperate"],
        trunk_height_m: [5.0, 6.5],
        trunk_radius_m: [0.23, 0.30],
        branch_count: [3, 4],
        branch_attach_fraction: [0.50, 0.72],
        branch_length_cells: [2, 3],
        branch_rise_per_cell_m: [0.12, 0.24],
        canopy_radius_m: [2.3, 2.9],
        canopy_half_height_m: [1.45, 1.9],
        canopy_density: 0.82,
        min_spacing_m: 7.0,
        min_soil_depth_m: 0.85,
        moisture_range: [-0.12, 1.0],
        temperature_range: [-0.55, 0.9],
        max_slope_gradient: 0.48,
        max_bounds_m: [7.0, 8.5, 7.0],
    },
    TreeProfile {
        variant: OakVariant::Standard,
        supported_biomes: &["temperate"],
        trunk_height_m: [6.5, 8.5],
        trunk_radius_m: [0.27, 0.36],
        branch_count: [3, 4],
        branch_attach_fraction: [0.54, 0.78],
        branch_length_cells: [3, 4],
        branch_rise_per_cell_m: [0.14, 0.28],
        canopy_radius_m: [3.0, 3.7],
        canopy_half_height_m: [1.8, 2.35],
        canopy_density: 0.76,
        min_spacing_m: 7.2,
        min_soil_depth_m: 0.95,
        moisture_range: [-0.08, 1.0],
        temperature_range: [-0.48, 0.86],
        max_slope_gradient: 0.44,
        max_bounds_m: [9.0, 11.0, 9.0],
    },
    TreeProfile {
        variant: OakVariant::BroadCanopy,
        supported_biomes: &["temperate"],
        trunk_height_m: [7.5, 9.5],
        trunk_radius_m: [0.31, 0.40],
        branch_count: [3, 4],
        branch_attach_fraction: [0.56, 0.80],
        branch_length_cells: [3, 4],
        branch_rise_per_cell_m: [0.16, 0.30],
        canopy_radius_m: [3.65, 4.25],
        canopy_half_height_m: [2.0, 2.65],
        canopy_density: 0.72,
        min_spacing_m: 7.5,
        min_soil_depth_m: 1.05,
        moisture_range: [-0.02, 1.0],
        temperature_range: [-0.42, 0.82],
        max_slope_gradient: 0.40,
        max_bounds_m: [10.0, 12.0, 10.0],
    },
];

#[derive(Clone, Copy, Debug)]
struct SurfaceSample {
    grid_cell: [i64; 2],
    world_cell: [i64; 2],
    world_center: [f64; 3],
    height: f32,
    slope_gradient: f32,
    normal: [f32; 3],
    temperature: f32,
    moisture: f32,
    biome_index: usize,
    soil_depth_m: f32,
    exposed_rock: bool,
    lake_clay: bool,
    water_present: bool,
}

#[derive(Clone, Copy, Debug)]
struct WorldSegment {
    start: [f64; 3],
    end: [f64; 3],
}

#[derive(Clone, Debug)]
struct TreeInstance {
    anchor_world: [i64; 2],
    grid_cell: [i64; 2],
    base_y: f32,
    trunk_height: f32,
    canopy_center_y: f32,
    canopy_radius: f32,
    canopy_half_height: f32,
    leaf_density: f32,
    seed: u64,
    profile: TreeProfile,
    support_segments: Vec<WorldSegment>,
}

#[derive(Clone, Copy, Debug)]
struct TreeCandidate {
    surface: SurfaceSample,
    profile: TreeProfile,
    seed: u64,
}

#[derive(Clone, Copy)]
struct LeafChoice {
    card: LeafCard,
    distance_squared: f64,
    owner_seed: u64,
}

pub(super) fn generate_chunk_vegetation(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
    lakes: &[BigGlobeLakePlacement],
    water: &WaterChunkData,
    height_samples: &[f32],
) -> VegetationChunkData {
    let mut output = VegetationChunkData::default();
    if parameters.biomes.is_empty() || height_samples.len() != SAMPLE_EDGE * SAMPLE_EDGE {
        return output;
    }
    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    if (cell_size - 1.0).abs() > 1.0e-9
        || (origin.x - origin.x.round()).abs() > 1.0e-9
        || (origin.z - origin.z.round()).abs() > 1.0e-9
        || !origin.x.is_finite()
        || !origin.z.is_finite()
        || origin.x.round() < i64::MIN as f64
        || origin.x.round() >= 9_223_372_036_854_775_808.0
        || origin.z.round() < i64::MIN as f64
        || origin.z.round() >= 9_223_372_036_854_775_808.0
    {
        return output;
    }

    let origin_cell_x = origin.x.round() as i64;
    let origin_cell_z = origin.z.round() as i64;
    let Some(chunk_world_start_x) = origin_cell_x.checked_add(chunk_start[0]) else {
        return output;
    };
    let Some(chunk_world_start_z) = origin_cell_z.checked_add(chunk_start[1]) else {
        return output;
    };
    let Some(chunk_world_end_x) = chunk_world_start_x.checked_add(CHUNK_CELLS) else {
        return output;
    };
    let Some(chunk_world_end_z) = chunk_world_start_z.checked_add(CHUNK_CELLS) else {
        return output;
    };

    let mut tree_candidates = Vec::new();
    let tile_min_x = (chunk_world_start_x.saturating_sub(TREE_HALO_CELLS + TREE_SPACING_CELLS))
        .div_euclid(TREE_SPACING_CELLS);
    let tile_max_x = chunk_world_end_x
        .saturating_add(TREE_HALO_CELLS)
        .div_euclid(TREE_SPACING_CELLS);
    let tile_min_z = (chunk_world_start_z.saturating_sub(TREE_HALO_CELLS + TREE_SPACING_CELLS))
        .div_euclid(TREE_SPACING_CELLS);
    let tile_max_z = chunk_world_end_z
        .saturating_add(TREE_HALO_CELLS)
        .div_euclid(TREE_SPACING_CELLS);

    for tile_z in tile_min_z..=tile_max_z {
        for tile_x in tile_min_x..=tile_max_x {
            let Some(candidate_world_x) = tile_x
                .checked_mul(TREE_SPACING_CELLS)
                .and_then(|value| value.checked_add(TREE_SPACING_CELLS / 2))
                .and_then(|value| {
                    value.checked_add(random_integer(
                        hash_feature(parameters.seed, tile_x, tile_z, TREE_PLACEMENT_SALT ^ 0x10),
                        -TREE_JITTER_CELLS,
                        TREE_JITTER_CELLS,
                    ))
                })
            else {
                continue;
            };
            let Some(candidate_world_z) = tile_z
                .checked_mul(TREE_SPACING_CELLS)
                .and_then(|value| value.checked_add(TREE_SPACING_CELLS / 2))
                .and_then(|value| {
                    value.checked_add(random_integer(
                        hash_feature(parameters.seed, tile_x, tile_z, TREE_PLACEMENT_SALT ^ 0x20),
                        -TREE_JITTER_CELLS,
                        TREE_JITTER_CELLS,
                    ))
                })
            else {
                continue;
            };
            if candidate_world_x < chunk_world_start_x.saturating_sub(TREE_HALO_CELLS)
                || candidate_world_x >= chunk_world_end_x.saturating_add(TREE_HALO_CELLS)
                || candidate_world_z < chunk_world_start_z.saturating_sub(TREE_HALO_CELLS)
                || candidate_world_z >= chunk_world_end_z.saturating_add(TREE_HALO_CELLS)
            {
                continue;
            }

            let grid_cell = [
                candidate_world_x - origin_cell_x,
                candidate_world_z - origin_cell_z,
            ];
            let Some(surface) = sample_surface_cell(
                parameters,
                grid,
                grid_cell,
                chunk_start,
                [chunk_world_start_x, chunk_world_start_z],
                water,
                lakes,
            ) else {
                continue;
            };
            let seed = hash_feature(
                parameters.seed,
                candidate_world_x,
                candidate_world_z,
                TREE_PLACEMENT_SALT,
            );
            let profile = choose_oak_profile(seed);
            if !tree_surface_is_eligible(&surface, &parameters.biomes[surface.biome_index], profile)
                || unit_random(seed, TREE_DENSITY_SALT) > tree_density(&surface)
            {
                continue;
            }

            tree_candidates.push(TreeCandidate {
                surface,
                profile,
                seed,
            });
        }
    }

    // Resolve close anchors as an order-independent local-minimum selection. Every tree that
    // can contribute geometry to this chunk is within the canopy/branch extent; the 12 m
    // reconstruction halo therefore contains all spacing competitors. Each candidate is
    // decided from eligible neighbor hashes, never from chunk-local iteration order.
    let mut trees = Vec::new();
    for candidate in &tree_candidates {
        if tree_candidate_is_spacing_winner(candidate, &tree_candidates) {
            trees.push(build_tree(
                parameters,
                grid,
                chunk_start,
                candidate.surface,
                candidate.profile,
                candidate.seed,
                &mut output,
            ));
        }
    }

    let mut selected_leaves = HashMap::<(i64, i64, i8), LeafChoice>::new();
    for tree in &trees {
        generate_tree_leaves(
            tree,
            grid,
            chunk_start,
            parameters.base_height_m,
            height_samples,
            &mut selected_leaves,
        );
    }
    output.leaves = selected_leaves
        .into_values()
        .map(|choice| choice.card)
        .collect();
    output.leaves.sort_by(|left, right| {
        left.center[2]
            .total_cmp(&right.center[2])
            .then_with(|| left.center[0].total_cmp(&right.center[0]))
            .then_with(|| left.center[1].total_cmp(&right.center[1]))
    });

    generate_ground_plants(
        parameters,
        grid,
        chunk_start,
        [chunk_world_start_x, chunk_world_start_z],
        [chunk_world_end_x, chunk_world_end_z],
        water,
        lakes,
        &trees,
        &mut output,
    );
    output.log_segments.sort_by(|left, right| {
        left.start[2]
            .total_cmp(&right.start[2])
            .then_with(|| left.start[0].total_cmp(&right.start[0]))
            .then_with(|| left.start[1].total_cmp(&right.start[1]))
            .then_with(|| left.end[0].total_cmp(&right.end[0]))
    });
    output.ground_plants.sort_by(|left, right| {
        left.center[2]
            .total_cmp(&right.center[2])
            .then_with(|| left.center[0].total_cmp(&right.center[0]))
            .then_with(|| left.kind.block_id().cmp(right.kind.block_id()))
    });
    output
}
fn terrain_quad_center_height(heights: [f32; 4]) -> f32 {
    (heights[1] + heights[2]) * 0.5
}

fn sample_surface_cell(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    grid_cell: [i64; 2],
    chunk_start: [i64; 2],
    _chunk_world_start: [i64; 2],
    water: &WaterChunkData,
    lakes: &[BigGlobeLakePlacement],
) -> Option<SurfaceSample> {
    let cell_size = grid.cell_size_world_units();
    let origin = grid.origin_absolute_world_units();
    let world_cell_x = (origin.x + grid_cell[0] as f64 * cell_size).round() as i64;
    let world_cell_z = (origin.z + grid_cell[1] as f64 * cell_size).round() as i64;
    let x0 = origin.x + grid_cell[0] as f64 * cell_size;
    let z0 = origin.z + grid_cell[1] as f64 * cell_size;
    let x1 = x0 + cell_size;
    let z1 = z0 + cell_size;
    let heights = [
        terrain_height_with_lakes(parameters, lakes, x0, z0),
        terrain_height_with_lakes(parameters, lakes, x1, z0),
        terrain_height_with_lakes(parameters, lakes, x0, z1),
        terrain_height_with_lakes(parameters, lakes, x1, z1),
    ];
    if heights.iter().any(|height| !height.is_finite()) {
        return None;
    }

    let world_center_x = (x0 + x1) * 0.5;
    let world_center_z = (z0 + z1) * 0.5;
    let [h00, h10, h01, h11] = heights;
    // TerrainMeshBuffers emits the upward quad as triangles [h00,h01,h10] and
    // [h10,h01,h11]. The cell centre lies on their shared diagonal, so its exact
    // height is the mean of h10 and h01 (not the four-corner average).
    let height = terrain_quad_center_height(heights);
    let inverse_cell_size = 1.0 / cell_size as f32;
    let first_triangle_slope = ((h10 - h00).hypot(h01 - h00)) * inverse_cell_size;
    let second_triangle_slope = ((h11 - h01).hypot(h11 - h10)) * inverse_cell_size;
    let slope_gradient = first_triangle_slope.max(second_triangle_slope);
    let slope_x = ((h10 - h00) + (h11 - h01)) * 0.5 * inverse_cell_size;
    let slope_z = ((h01 - h00) + (h11 - h10)) * 0.5 * inverse_cell_size;
    let normal_length = (slope_x * slope_x + 1.0 + slope_z * slope_z).sqrt();
    let normal = [
        -slope_x / normal_length,
        1.0 / normal_length,
        -slope_z / normal_length,
    ];
    let geology = surface_geology_from_samples(
        parameters,
        world_center_x,
        world_center_z,
        heights,
        cell_size,
        lakes,
    );
    let climate = climate_fields(parameters, world_center_x, world_center_z, height);
    let local_x = grid_cell[0] - chunk_start[0];
    let local_z = grid_cell[1] - chunk_start[1];
    let water_index = if (0..CHUNK_CELLS).contains(&local_x) && (0..CHUNK_CELLS).contains(&local_z)
    {
        Some(local_z as usize * FACE_EDGE + local_x as usize)
    } else {
        None
    };
    let target_water = water_index.is_some_and(|index| water.coverage[index] > 0.0);
    let source_water = i32::try_from(world_cell_x)
        .ok()
        .zip(i32::try_from(world_cell_z).ok())
        .and_then(|(x, z)| source_water_surface_y(lakes, x, z, height))
        .is_some_and(|surface_y| surface_y > f64::from(height) + 0.025);
    Some(SurfaceSample {
        grid_cell,
        world_cell: [world_cell_x, world_cell_z],
        world_center: [world_center_x, f64::from(height), world_center_z],
        height,
        slope_gradient,
        normal,
        temperature: climate.0,
        moisture: climate.1,
        biome_index: geology.biome_index,
        soil_depth_m: geology.soil_depth_m,
        exposed_rock: geology.naturally_exposed_rock,
        lake_clay: geology.lake_clay_depth_m.is_some(),
        water_present: target_water || source_water,
    })
}

fn tree_surface_is_eligible(
    sample: &SurfaceSample,
    biome: &crate::config::TerrainBiomeDefinition,
    profile: TreeProfile,
) -> bool {
    let biome_id = biome.id.to_ascii_lowercase();
    profile
        .supported_biomes
        .iter()
        .any(|supported| biome_id == *supported)
        && sample.temperature >= profile.temperature_range[0]
        && sample.temperature <= profile.temperature_range[1]
        && sample.moisture >= profile.moisture_range[0]
        && sample.moisture <= profile.moisture_range[1]
        && sample.soil_depth_m >= profile.min_soil_depth_m
        && !sample.exposed_rock
        && !sample.lake_clay
        && !sample.water_present
        && sample.slope_gradient <= profile.max_slope_gradient
}

fn tree_density(sample: &SurfaceSample) -> f32 {
    (0.48 + sample.moisture.clamp(-0.4, 0.9) * 0.13).clamp(0.40, 0.60)
}

fn tree_candidate_is_spacing_winner(
    candidate: &TreeCandidate,
    candidates: &[TreeCandidate],
) -> bool {
    !candidates.iter().any(|other| {
        if other.seed == candidate.seed && other.surface.world_cell == candidate.surface.world_cell
        {
            return false;
        }
        let dx = other.surface.world_cell[0] - candidate.surface.world_cell[0];
        let dz = other.surface.world_cell[1] - candidate.surface.world_cell[1];
        let required = candidate
            .profile
            .min_spacing_m
            .max(other.profile.min_spacing_m);
        let within_spacing = (dx as f64).hypot(dz as f64) < f64::from(required);
        let higher_priority = other.seed < candidate.seed
            || (other.seed == candidate.seed
                && other.surface.world_cell < candidate.surface.world_cell);
        within_spacing && higher_priority
    })
}

fn choose_oak_profile(seed: u64) -> TreeProfile {
    let selection = unit_random(seed, TREE_VARIANT_SALT);
    let index = if selection < 0.22 {
        0
    } else if selection < 0.80 {
        1
    } else {
        2
    };
    OAK_PROFILES[index]
}

fn build_tree(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
    surface: SurfaceSample,
    profile: TreeProfile,
    seed: u64,
    output: &mut VegetationChunkData,
) -> TreeInstance {
    let trunk_height =
        random_range(seed, TREE_HEIGHT_SALT, profile.trunk_height_m).min(profile.max_bounds_m[1]);
    let trunk_radius = random_range(seed, TREE_TRUNK_SALT, profile.trunk_radius_m);
    let canopy_radius = random_range(seed, TREE_CANOPY_SALT, profile.canopy_radius_m)
        .min(profile.max_bounds_m[0] * 0.5)
        .min(profile.max_bounds_m[2] * 0.5);
    let canopy_half_height =
        random_range(seed, TREE_CANOPY_SALT ^ 0xCA, profile.canopy_half_height_m);
    let base_y = surface.height;
    let anchor_grid = surface.grid_cell;
    let in_owner_chunk = cell_is_owned(anchor_grid, chunk_start);
    let chunk_origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    let mut support_segments = Vec::new();

    let anchor_x = chunk_origin.x + (anchor_grid[0] as f64 + 0.5) * cell_size;
    let anchor_z = chunk_origin.z + (anchor_grid[1] as f64 + 0.5) * cell_size;
    let trunk_start = [anchor_x, f64::from(base_y), anchor_z];
    let trunk_end = [anchor_x, f64::from(base_y + trunk_height), anchor_z];
    support_segments.push(WorldSegment {
        start: trunk_start,
        end: trunk_end,
    });

    if in_owner_chunk {
        let local_x = ((anchor_grid[0] - chunk_start[0]) as f64 + 0.5) * cell_size;
        let local_z = ((anchor_grid[1] - chunk_start[1]) as f64 + 0.5) * cell_size;
        let local_base_y = base_y - parameters.base_height_m;
        output.log_segments.push(LogSegment {
            start: [local_x as f32, local_base_y, local_z as f32],
            end: [local_x as f32, local_base_y + trunk_height, local_z as f32],
            radius: trunk_radius,
            cap_start: false,
            cap_end: true,
        });
        output.trunk_colliders.push(TrunkCollider {
            center: [local_x as f32, local_base_y, local_z as f32],
            base_y: local_base_y,
            height: trunk_height,
            radius: (trunk_radius * 0.92).max(0.18),
        });
    }

    let branch_count = random_integer(
        hash_feature(
            seed,
            surface.world_cell[0],
            surface.world_cell[1],
            TREE_BRANCH_SALT,
        ),
        i64::from(profile.branch_count[0]),
        i64::from(profile.branch_count[1]),
    ) as usize;
    let first_direction = (hash_feature(
        seed,
        surface.world_cell[0],
        surface.world_cell[1],
        TREE_BRANCH_SALT ^ 0xA1,
    ) % 4) as usize;
    let directions = [(1_i64, 0_i64), (0, 1), (-1, 0), (0, -1)];

    for branch_index in 0..branch_count {
        let direction_index = (first_direction + branch_index * 4 / branch_count.max(1)) % 4;
        let (direction_x, direction_z) = directions[direction_index];
        let stream = branch_index as u64;
        let attach_fraction = random_range(
            seed,
            TREE_BRANCH_SALT ^ (0x100 + stream),
            profile.branch_attach_fraction,
        );
        let rise_per_cell = random_range(
            seed,
            TREE_BRANCH_SALT ^ (0x200 + stream),
            profile.branch_rise_per_cell_m,
        );
        let branch_length = random_integer(
            hash_feature(
                seed,
                surface.world_cell[0],
                surface.world_cell[1],
                TREE_BRANCH_SALT ^ (0x300 + stream),
            ),
            i64::from(profile.branch_length_cells[0]),
            i64::from(profile.branch_length_cells[1]).min(profile.max_bounds_m[0].floor() as i64),
        ) as usize;
        let attach_y = base_y + trunk_height * attach_fraction;
        let mut previous_cell = anchor_grid;
        for step in 0..branch_length {
            let next_cell = [
                previous_cell[0] + direction_x,
                previous_cell[1] + direction_z,
            ];
            let start_y = attach_y + step as f32 * rise_per_cell;
            let end_y = start_y + rise_per_cell;
            let start = [
                chunk_origin.x + (previous_cell[0] as f64 + 0.5) * cell_size,
                f64::from(start_y),
                chunk_origin.z + (previous_cell[1] as f64 + 0.5) * cell_size,
            ];
            let end = [
                chunk_origin.x + (next_cell[0] as f64 + 0.5) * cell_size,
                f64::from(end_y),
                chunk_origin.z + (next_cell[1] as f64 + 0.5) * cell_size,
            ];
            let segment = WorldSegment { start, end };
            support_segments.push(segment);
            let branch_radius = (trunk_radius * (0.62 - step as f32 * 0.075)).max(0.115);
            emit_chunk_split_branch(
                output,
                segment,
                previous_cell,
                next_cell,
                branch_radius,
                step + 1 == branch_length,
                grid,
                chunk_start,
                parameters.base_height_m,
            );
            previous_cell = next_cell;
        }
    }

    TreeInstance {
        anchor_world: surface.world_cell,
        grid_cell: anchor_grid,
        base_y,
        trunk_height,
        canopy_center_y: base_y + trunk_height - 1.2,
        canopy_radius,
        canopy_half_height,
        leaf_density: profile.canopy_density,
        seed,
        profile,
        support_segments,
    }
}

fn emit_chunk_split_branch(
    output: &mut VegetationChunkData,
    segment: WorldSegment,
    start_cell: [i64; 2],
    end_cell: [i64; 2],
    radius: f32,
    cap_end: bool,
    grid: GridSpec,
    chunk_start: [i64; 2],
    base_height_m: f32,
) {
    let midpoint = [
        (segment.start[0] + segment.end[0]) * 0.5,
        (segment.start[1] + segment.end[1]) * 0.5,
        (segment.start[2] + segment.end[2]) * 0.5,
    ];
    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    let chunk_origin_x = origin.x + chunk_start[0] as f64 * cell_size;
    let chunk_origin_z = origin.z + chunk_start[1] as f64 * cell_size;
    let localize = |point: [f64; 3]| {
        [
            (point[0] - chunk_origin_x) as f32,
            (point[1] as f32) - base_height_m,
            (point[2] - chunk_origin_z) as f32,
        ]
    };
    if cell_is_owned(start_cell, chunk_start) {
        output.log_segments.push(LogSegment {
            start: localize(segment.start),
            end: localize(midpoint),
            radius,
            cap_start: false,
            cap_end: false,
        });
    }
    if cell_is_owned(end_cell, chunk_start) {
        output.log_segments.push(LogSegment {
            start: localize(midpoint),
            end: localize(segment.end),
            radius,
            cap_start: false,
            cap_end,
        });
    }
}

fn generate_tree_leaves(
    tree: &TreeInstance,
    grid: GridSpec,
    chunk_start: [i64; 2],
    base_height_m: f32,
    height_samples: &[f32],
    selected: &mut HashMap<(i64, i64, i8), LeafChoice>,
) {
    let radius = tree.canopy_radius.ceil() as i64;
    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    let canopy_center_x = origin.x + (tree.grid_cell[0] as f64 + 0.5) * cell_size;
    let canopy_center_z = origin.z + (tree.grid_cell[1] as f64 + 0.5) * cell_size;
    let layer_offsets = [-2.0_f32, -1.0, 0.0, 1.0, 2.0];
    let broad_factors = [0.62_f32, 0.92, 1.0, 0.94, 0.64];
    let standard_factors = [0.48_f32, 0.84, 1.0, 0.91, 0.58];
    let compact_factors = [0.42_f32, 0.78, 1.0, 0.82, 0.44];

    for layer_index in 0..5 {
        let layer = layer_index as i8 - 2;
        let radius_factor = match tree.profile.variant {
            OakVariant::Compact => compact_factors[layer_index],
            OakVariant::Standard => standard_factors[layer_index],
            OakVariant::BroadCanopy => broad_factors[layer_index],
        };
        let layer_y =
            tree.canopy_center_y + layer_offsets[layer_index] * 0.5 * tree.canopy_half_height;
        let radius_at_layer = tree.canopy_radius * radius_factor;
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                let cell = [tree.grid_cell[0] + dx, tree.grid_cell[1] + dz];
                if !cell_is_owned(cell, chunk_start) {
                    continue;
                }
                let center_x = origin.x + (cell[0] as f64 + 0.5) * cell_size;
                let center_z = origin.z + (cell[1] as f64 + 0.5) * cell_size;
                let radial_distance =
                    (center_x - canopy_center_x).hypot(center_z - canopy_center_z);
                if radial_distance > f64::from(radius_at_layer) {
                    continue;
                }
                let leaf_hash = hash_feature(
                    tree.seed,
                    cell[0],
                    cell[1],
                    TREE_LEAF_SALT ^ (layer as u64).wrapping_mul(0x9E37_79B9),
                );
                if unit_random(leaf_hash, TREE_LEAF_SALT ^ 0x51) > tree.leaf_density {
                    continue;
                }
                let center = [center_x, f64::from(layer_y), center_z];
                if !is_supported_leaf(center, &tree.support_segments, 2.85)
                    || layer_y - 0.55 < tree.base_y + 0.65
                    || layer_y + 0.55 > tree.base_y + tree.trunk_height + 2.4
                {
                    continue;
                }
                let leaf_width = 0.86 + unit_random(leaf_hash, TREE_LEAF_SALT ^ 0x61) * 0.12;
                let leaf_height = 0.82 + unit_random(leaf_hash, TREE_LEAF_SALT ^ 0x71) * 0.16;
                let local_x = (cell[0] - chunk_start[0]) as usize;
                let local_z = (cell[1] - chunk_start[1]) as usize;
                let height_index = (local_z + 1) * SAMPLE_EDGE + local_x + 1;
                let maximum_surface_y = [
                    height_samples[height_index],
                    height_samples[height_index + 1],
                    height_samples[height_index + SAMPLE_EDGE],
                    height_samples[height_index + SAMPLE_EDGE + 1],
                ]
                .into_iter()
                .fold(f32::NEG_INFINITY, f32::max);
                // The full card bottom must clear every terrain corner in this cell. This
                // prevents hillside canopies from clipping into the continuous heightfield.
                if layer_y - leaf_height * 0.5 <= maximum_surface_y + 0.08 {
                    continue;
                }
                let yaw = unit_random(leaf_hash, TREE_LEAF_SALT ^ 0x81) * std::f32::consts::TAU;
                let card = LeafCard {
                    center: [
                        ((center_x - (origin.x + chunk_start[0] as f64 * cell_size)) as f32),
                        layer_y - base_height_m,
                        ((center_z - (origin.z + chunk_start[1] as f64 * cell_size)) as f32),
                    ],
                    width: leaf_width,
                    height: leaf_height,
                    yaw_radians: yaw,
                };
                let key = (cell[0], cell[1], layer);
                let dx_anchor = center_x - canopy_center_x;
                let dz_anchor = center_z - canopy_center_z;
                let distance_squared = dx_anchor * dx_anchor + dz_anchor * dz_anchor;
                let choice = LeafChoice {
                    card,
                    distance_squared,
                    owner_seed: tree.seed,
                };
                let replace = selected.get(&key).is_none_or(|previous| {
                    distance_squared < previous.distance_squared
                        || (distance_squared == previous.distance_squared
                            && tree.seed < previous.owner_seed)
                });
                if replace {
                    selected.insert(key, choice);
                }
            }
        }
    }
}

fn is_supported_leaf(center: [f64; 3], supports: &[WorldSegment], maximum_distance: f64) -> bool {
    supports.iter().any(|segment| {
        point_segment_distance_squared(center, segment.start, segment.end)
            <= maximum_distance * maximum_distance
    })
}

fn point_segment_distance_squared(point: [f64; 3], start: [f64; 3], end: [f64; 3]) -> f64 {
    let direction = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
    let relative = [
        point[0] - start[0],
        point[1] - start[1],
        point[2] - start[2],
    ];
    let length_squared = direction
        .iter()
        .map(|component| component * component)
        .sum::<f64>();
    let projection = if length_squared > f64::EPSILON {
        (relative[0] * direction[0] + relative[1] * direction[1] + relative[2] * direction[2])
            / length_squared
    } else {
        0.0
    };
    let t = projection.clamp(0.0, 1.0);
    let dx = point[0] - (start[0] + direction[0] * t);
    let dy = point[1] - (start[1] + direction[1] * t);
    let dz = point[2] - (start[2] + direction[2] * t);
    dx * dx + dy * dy + dz * dz
}
fn generate_ground_plants(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
    chunk_world_start: [i64; 2],
    chunk_world_end: [i64; 2],
    water: &WaterChunkData,
    lakes: &[BigGlobeLakePlacement],
    trees: &[TreeInstance],
    output: &mut VegetationChunkData,
) {
    let flower_min_x = chunk_world_start[0]
        .saturating_sub(FLOWER_SPACING_CELLS)
        .div_euclid(FLOWER_SPACING_CELLS);
    let flower_max_x = chunk_world_end[0]
        .saturating_add(FLOWER_SPACING_CELLS)
        .div_euclid(FLOWER_SPACING_CELLS);
    let flower_min_z = chunk_world_start[1]
        .saturating_sub(FLOWER_SPACING_CELLS)
        .div_euclid(FLOWER_SPACING_CELLS);
    let flower_max_z = chunk_world_end[1]
        .saturating_add(FLOWER_SPACING_CELLS)
        .div_euclid(FLOWER_SPACING_CELLS);

    for tile_z in flower_min_z..=flower_max_z {
        for tile_x in flower_min_x..=flower_max_x {
            let Some(world_x) = tile_candidate(
                tile_x,
                FLOWER_SPACING_CELLS,
                parameters.seed,
                FLOWER_PLACEMENT_SALT ^ 0x11,
            ) else {
                continue;
            };
            let Some(world_z) = tile_candidate(
                tile_z,
                FLOWER_SPACING_CELLS,
                parameters.seed,
                FLOWER_PLACEMENT_SALT ^ 0x22,
            ) else {
                continue;
            };
            if !world_cell_is_owned([world_x, world_z], chunk_world_start, chunk_world_end) {
                continue;
            }
            let origin = grid.origin_absolute_world_units();
            let grid_cell = [
                world_x - origin.x.round() as i64,
                world_z - origin.z.round() as i64,
            ];
            let Some(surface) = sample_surface_cell(
                parameters,
                grid,
                grid_cell,
                chunk_start,
                chunk_world_start,
                water,
                lakes,
            ) else {
                continue;
            };
            if !flower_surface_is_eligible(&surface, &parameters.biomes[surface.biome_index])
                || is_under_canopy(surface, trees, 0.88)
            {
                continue;
            }

            let seed = hash_feature(parameters.seed, world_x, world_z, FLOWER_PLACEMENT_SALT);
            let density = (0.13 + surface.moisture.clamp(-0.2, 0.9) * 0.045).clamp(0.07, 0.18);
            if unit_random(seed, FLOWER_PLACEMENT_SALT ^ 0x31) > density {
                continue;
            }
            let kind = if unit_random(seed, FLOWER_VARIANT_SALT) < 0.56 {
                GroundPlantKind::Dandelion
            } else {
                GroundPlantKind::Poppy
            };
            let size = unit_random(seed, FLOWER_VARIANT_SALT ^ 0x41);
            output.ground_plants.push(GroundPlant {
                center: local_surface_position(
                    surface,
                    grid,
                    chunk_start,
                    parameters.base_height_m,
                ),
                normal: surface.normal,
                width: 0.38 + size * 0.12,
                height: 0.68 + size * 0.26,
                yaw_radians: unit_random(seed, FLOWER_VARIANT_SALT ^ 0x51) * std::f32::consts::TAU,
                kind,
            });
        }
    }

    let mushroom_min_x = chunk_world_start[0]
        .saturating_sub(MUSHROOM_SPACING_CELLS)
        .div_euclid(MUSHROOM_SPACING_CELLS);
    let mushroom_max_x = chunk_world_end[0]
        .saturating_add(MUSHROOM_SPACING_CELLS)
        .div_euclid(MUSHROOM_SPACING_CELLS);
    let mushroom_min_z = chunk_world_start[1]
        .saturating_sub(MUSHROOM_SPACING_CELLS)
        .div_euclid(MUSHROOM_SPACING_CELLS);
    let mushroom_max_z = chunk_world_end[1]
        .saturating_add(MUSHROOM_SPACING_CELLS)
        .div_euclid(MUSHROOM_SPACING_CELLS);

    for tile_z in mushroom_min_z..=mushroom_max_z {
        for tile_x in mushroom_min_x..=mushroom_max_x {
            let Some(world_x) = tile_candidate(
                tile_x,
                MUSHROOM_SPACING_CELLS,
                parameters.seed,
                MUSHROOM_PLACEMENT_SALT ^ 0x11,
            ) else {
                continue;
            };
            let Some(world_z) = tile_candidate(
                tile_z,
                MUSHROOM_SPACING_CELLS,
                parameters.seed,
                MUSHROOM_PLACEMENT_SALT ^ 0x22,
            ) else {
                continue;
            };
            if !world_cell_is_owned([world_x, world_z], chunk_world_start, chunk_world_end) {
                continue;
            }
            let origin = grid.origin_absolute_world_units();
            let grid_cell = [
                world_x - origin.x.round() as i64,
                world_z - origin.z.round() as i64,
            ];
            let Some(surface) = sample_surface_cell(
                parameters,
                grid,
                grid_cell,
                chunk_start,
                chunk_world_start,
                water,
                lakes,
            ) else {
                continue;
            };
            if !mushroom_surface_is_eligible(&surface, &parameters.biomes[surface.biome_index])
                || !is_under_canopy(surface, trees, 0.86)
                || !is_clear_of_tree_trunks(surface, trees)
            {
                continue;
            }

            let seed = hash_feature(parameters.seed, world_x, world_z, MUSHROOM_PLACEMENT_SALT);
            let moisture_weight = smooth_range(0.28, 0.75, surface.moisture);
            let density = 0.12 + moisture_weight * 0.22;
            if unit_random(seed, MUSHROOM_PLACEMENT_SALT ^ 0x31) > density {
                continue;
            }
            let variant = unit_random(seed, MUSHROOM_VARIANT_SALT);
            let (kind, width, height) = if variant < 0.72 {
                (GroundPlantKind::BrownMushroom, 0.28, 0.32)
            } else {
                (GroundPlantKind::RedMushroom, 0.34, 0.40)
            };
            output.ground_plants.push(GroundPlant {
                center: local_surface_position(
                    surface,
                    grid,
                    chunk_start,
                    parameters.base_height_m,
                ),
                normal: surface.normal,
                width,
                height,
                yaw_radians: unit_random(seed, MUSHROOM_VARIANT_SALT ^ 0x51)
                    * std::f32::consts::TAU,
                kind,
            });
        }
    }
}

fn flower_surface_is_eligible(
    sample: &SurfaceSample,
    biome: &crate::config::TerrainBiomeDefinition,
) -> bool {
    let biome_id = biome.id.to_ascii_lowercase();
    biome_id == "temperate"
        && sample.temperature >= -0.48
        && sample.temperature <= 0.92
        && sample.moisture >= -0.18
        && sample.moisture <= 0.82
        && sample.soil_depth_m >= 0.4
        && !sample.exposed_rock
        && !sample.water_present
        && sample.slope_gradient <= 0.34
}

fn mushroom_surface_is_eligible(
    sample: &SurfaceSample,
    biome: &crate::config::TerrainBiomeDefinition,
) -> bool {
    let biome_id = biome.id.to_ascii_lowercase();
    biome_id == "temperate"
        && sample.temperature >= -0.35
        && sample.temperature <= 0.86
        && sample.moisture >= 0.28
        && sample.soil_depth_m >= 0.55
        && !sample.exposed_rock
        && !sample.water_present
        && sample.slope_gradient <= 0.32
}

fn is_clear_of_tree_trunks(sample: SurfaceSample, trees: &[TreeInstance]) -> bool {
    trees.iter().all(|tree| {
        let dx = sample.world_center[0] - (tree.anchor_world[0] as f64 + 0.5);
        let dz = sample.world_center[2] - (tree.anchor_world[1] as f64 + 0.5);
        let exclusion_radius = f64::from(tree.profile.trunk_radius_m[1] + 0.45);
        dx.hypot(dz) >= exclusion_radius
    })
}

fn is_under_canopy(sample: SurfaceSample, trees: &[TreeInstance], radius_fraction: f32) -> bool {
    trees.iter().any(|tree| {
        let x = sample.world_center[0] - (tree.anchor_world[0] as f64 + 0.5);
        let z = sample.world_center[2] - (tree.anchor_world[1] as f64 + 0.5);
        let radius = f64::from(tree.canopy_radius * radius_fraction);
        x * x + z * z <= radius * radius
            && sample.world_center[1] < f64::from(tree.canopy_center_y - 0.2)
            && sample.world_center[1] > f64::from(tree.base_y - 0.2)
    })
}

fn local_surface_position(
    sample: SurfaceSample,
    grid: GridSpec,
    chunk_start: [i64; 2],
    base_height_m: f32,
) -> [f32; 3] {
    let cell_size = grid.cell_size_world_units();
    let origin = grid.origin_absolute_world_units();
    let chunk_origin_x = origin.x + chunk_start[0] as f64 * cell_size;
    let chunk_origin_z = origin.z + chunk_start[1] as f64 * cell_size;
    [
        (sample.world_center[0] - chunk_origin_x) as f32,
        sample.height - base_height_m,
        (sample.world_center[2] - chunk_origin_z) as f32,
    ]
}

fn cell_is_owned(cell: [i64; 2], chunk_start: [i64; 2]) -> bool {
    let local_x = cell[0] - chunk_start[0];
    let local_z = cell[1] - chunk_start[1];
    (0..CHUNK_CELLS).contains(&local_x) && (0..CHUNK_CELLS).contains(&local_z)
}

fn world_cell_is_owned(cell: [i64; 2], chunk_start: [i64; 2], chunk_end: [i64; 2]) -> bool {
    (chunk_start[0]..chunk_end[0]).contains(&cell[0])
        && (chunk_start[1]..chunk_end[1]).contains(&cell[1])
}

fn tile_candidate(tile: i64, spacing: i64, seed: u64, salt: u64) -> Option<i64> {
    tile.checked_mul(spacing)?
        .checked_add(spacing / 2)?
        .checked_add(random_integer(hash_feature(seed, tile, 0, salt), -1, 1))
}

fn random_integer(hash: u64, minimum: i64, maximum: i64) -> i64 {
    let range = (maximum - minimum + 1) as u64;
    minimum + (mix64(hash) % range) as i64
}

fn random_range(seed: u64, salt: u64, range: [f32; 2]) -> f32 {
    range[0] + (range[1] - range[0]) * unit_random(seed, salt)
}

fn unit_random(seed: u64, salt: u64) -> f32 {
    ((mix64(seed ^ salt) >> 40) as f32) * INV_U24
}

fn hash_feature(seed: u64, x: i64, z: i64, salt: u64) -> u64 {
    mix64(
        seed ^ salt
            ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (z as u64).wrapping_mul(0xD1B5_4A32_D192_ED03),
    )
}

fn mix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn smooth_range(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fixture() -> SurfaceSample {
        SurfaceSample {
            grid_cell: [0, 0],
            world_cell: [0, 0],
            world_center: [0.5, 24.0, 0.5],
            height: 24.0,
            slope_gradient: 0.0,
            normal: [0.0, 1.0, 0.0],
            temperature: 0.2,
            moisture: 0.6,
            biome_index: 0,
            soil_depth_m: 2.0,
            exposed_rock: false,
            lake_clay: false,
            water_present: false,
        }
    }

    fn biome_fixture(id: &str) -> crate::config::TerrainBiomeDefinition {
        crate::config::TerrainBiomeDefinition {
            id: id.to_owned(),
            priority: 0,
            temperature_range: [-1.0, 1.0],
            moisture_range: [-1.0, 1.0],
            relief_scale: 1.0,
            erosion_scale: 1.0,
            cliff_scale: 1.0,
            soil_depth_m: 2.0,
            surface_block_id: "dirt".to_owned(),
            rock_block_id: "stone".to_owned(),
            surface_materials: Vec::new(),
            rock_layers: Vec::new(),
        }
    }

    #[test]
    fn environment_eligibility_checks_biome_soil_moisture_slope_rock_and_water() {
        let biome = biome_fixture("temperate");
        let profile = OAK_PROFILES[1];
        let sample = sample_fixture();
        assert!(tree_surface_is_eligible(&sample, &biome, profile));

        let mut rejected = sample;
        rejected.soil_depth_m = profile.min_soil_depth_m - 0.01;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        let mut rejected = sample;
        rejected.moisture = profile.moisture_range[0] - 0.01;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        let mut rejected = sample;
        rejected.temperature = profile.temperature_range[1] + 0.01;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        let mut rejected = sample;
        rejected.slope_gradient = profile.max_slope_gradient + 0.01;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        let mut rejected = sample;
        rejected.exposed_rock = true;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        let mut rejected = sample;
        rejected.lake_clay = true;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        let mut rejected = sample;
        rejected.water_present = true;
        assert!(!tree_surface_is_eligible(&rejected, &biome, profile));

        assert!(!tree_surface_is_eligible(
            &sample,
            &biome_fixture("alpine"),
            profile
        ));
    }

    #[test]
    fn flowers_need_open_temperate_ground_and_mushrooms_need_damp_temperate_ground() {
        let biome = biome_fixture("temperate");
        let sample = sample_fixture();
        assert!(flower_surface_is_eligible(&sample, &biome));
        assert!(mushroom_surface_is_eligible(&sample, &biome));

        let mut wet = sample;
        wet.water_present = true;
        assert!(!flower_surface_is_eligible(&wet, &biome));
        assert!(!mushroom_surface_is_eligible(&wet, &biome));

        let mut dry = sample;
        dry.moisture = 0.1;
        assert!(flower_surface_is_eligible(&dry, &biome));
        assert!(!mushroom_surface_is_eligible(&dry, &biome));

        let mut steep = sample;
        steep.slope_gradient = 0.5;
        assert!(!flower_surface_is_eligible(&steep, &biome));
        assert!(!mushroom_surface_is_eligible(&steep, &biome));

        assert!(!flower_surface_is_eligible(&sample, &biome_fixture("arid")));
        assert!(!mushroom_surface_is_eligible(
            &sample,
            &biome_fixture("alpine")
        ));
    }

    #[test]
    fn mushrooms_keep_clearance_from_tree_trunk_collision_radius() {
        let sample = sample_fixture();
        let tree = TreeInstance {
            anchor_world: [0, 0],
            grid_cell: [0, 0],
            base_y: 24.0,
            trunk_height: 8.0,
            canopy_center_y: 30.8,
            canopy_radius: 3.5,
            canopy_half_height: 2.0,
            leaf_density: 0.75,
            seed: 12,
            profile: OAK_PROFILES[1],
            support_segments: Vec::new(),
        };
        assert!(!is_clear_of_tree_trunks(sample, &[tree.clone()]));
        let mut distant = sample;
        distant.world_center = [3.5, 24.0, 0.5];
        assert!(is_clear_of_tree_trunks(distant, &[tree]));
    }

    #[test]
    fn root_height_matches_the_terrain_mesh_triangle_diagonal() {
        let heights = [0.0, 10.0, 20.0, 40.0];
        assert_eq!(terrain_quad_center_height(heights), 15.0);
        assert_ne!(
            terrain_quad_center_height(heights),
            heights.iter().sum::<f32>() * 0.25
        );
    }

    #[test]
    fn oak_profiles_keep_all_variants_inside_declared_bounds() {
        for profile in OAK_PROFILES {
            assert!(profile.trunk_height_m[0] > 0.0);
            assert!(
                profile.trunk_height_m[1] + profile.canopy_half_height_m[1] - 0.2
                    <= profile.max_bounds_m[1]
            );
            assert!(2.0 * (profile.canopy_radius_m[1] + 0.5) <= profile.max_bounds_m[0]);
            assert!(2.0 * (profile.canopy_radius_m[1] + 0.5) <= profile.max_bounds_m[2]);
            assert!(profile.min_spacing_m >= 7.0);
            assert!(profile.max_slope_gradient < 0.5);
            assert!(profile.branch_count[0] >= 3 && profile.branch_count[1] <= 4);
        }
    }

    #[test]
    fn random_streams_are_absolute_coordinate_and_salt_stable() {
        let first = hash_feature(25124, -4097, 8123, TREE_PLACEMENT_SALT);
        let repeated = hash_feature(25124, -4097, 8123, TREE_PLACEMENT_SALT);
        let changed_x = hash_feature(25124, -4096, 8123, TREE_PLACEMENT_SALT);
        let changed_salt = hash_feature(25124, -4097, 8123, TREE_VARIANT_SALT);
        assert_eq!(first, repeated);
        assert_ne!(first, changed_x);
        assert_ne!(first, changed_salt);
    }

    #[test]
    fn leaf_support_distance_is_measured_against_real_trunk_and_branch_segments() {
        let trunk = WorldSegment {
            start: [0.5, 0.0, 0.5],
            end: [0.5, 8.0, 0.5],
        };
        let branch = WorldSegment {
            start: [0.5, 5.0, 0.5],
            end: [3.5, 5.8, 0.5],
        };
        assert!(is_supported_leaf([2.7, 5.7, 0.5], &[trunk, branch], 1.0));
        assert!(!is_supported_leaf([4.8, 5.7, 4.8], &[trunk, branch], 1.0));
        assert!(
            (point_segment_distance_squared([0.5, 4.0, 0.5], trunk.start, trunk.end) - 0.0).abs()
                < 1.0e-12
        );
    }

    #[test]
    fn split_branch_halves_have_a_shared_boundary_and_single_cell_ownership() {
        let a = [127_i64, 40_i64];
        let b = [128_i64, 40_i64];
        let segment = WorldSegment {
            start: [127.5, 5.0, 40.5],
            end: [128.5, 5.25, 40.5],
        };
        let midpoint = [
            (segment.start[0] + segment.end[0]) * 0.5,
            (segment.start[1] + segment.end[1]) * 0.5,
            (segment.start[2] + segment.end[2]) * 0.5,
        ];
        assert_eq!(midpoint, [128.0, 5.125, 40.5]);
        assert!(cell_is_owned(a, [0, 0]));
        assert!(!cell_is_owned(b, [0, 0]));
        assert!(!cell_is_owned(a, [128, 0]));
        assert!(cell_is_owned(b, [128, 0]));
    }

    #[test]
    fn placeable_materials_are_not_natural_feature_kinds() {
        let ids: Vec<_> = [
            GroundPlantKind::Dandelion,
            GroundPlantKind::Poppy,
            GroundPlantKind::BrownMushroom,
            GroundPlantKind::RedMushroom,
        ]
        .into_iter()
        .map(GroundPlantKind::block_id)
        .collect();
        assert!(!ids.contains(&"oak_planks"));
        assert!(!ids.contains(&"sponge"));
        assert!(!ids.contains(&"oak_sapling"));
    }

    fn candidate_at(x: i64, z: i64, seed: u64, profile: TreeProfile) -> TreeCandidate {
        TreeCandidate {
            surface: SurfaceSample {
                grid_cell: [x, z],
                world_cell: [x, z],
                world_center: [x as f64 + 0.5, 0.0, z as f64 + 0.5],
                height: 0.0,
                slope_gradient: 0.0,
                normal: [0.0, 1.0, 0.0],
                temperature: 0.0,
                moisture: 0.6,
                biome_index: 0,
                soil_depth_m: 2.0,
                exposed_rock: false,
                lake_clay: false,
                water_present: false,
            },
            profile,
            seed,
        }
    }

    #[test]
    fn tree_spacing_winners_do_not_depend_on_chunk_or_iteration_order() {
        let candidates = [
            candidate_at(0, 0, 100, OAK_PROFILES[0]),
            candidate_at(7, 0, 20, OAK_PROFILES[2]),
            candidate_at(15, 0, 200, OAK_PROFILES[1]),
        ];
        let mut forward = candidates
            .iter()
            .map(|candidate| {
                (
                    candidate.surface.world_cell,
                    tree_candidate_is_spacing_winner(candidate, &candidates),
                )
            })
            .collect::<Vec<_>>();
        let reversed = candidates.iter().rev().copied().collect::<Vec<_>>();
        let mut backward = reversed
            .iter()
            .map(|candidate| {
                (
                    candidate.surface.world_cell,
                    tree_candidate_is_spacing_winner(candidate, &reversed),
                )
            })
            .collect::<Vec<_>>();
        forward.sort_unstable();
        backward.sort_unstable();
        assert_eq!(forward, backward);
        assert_eq!(
            forward,
            vec![([0, 0], false), ([7, 0], true), ([15, 0], true)]
        );
    }

    #[test]
    fn different_world_seeds_vary_profiles_and_dimensions_within_profile_bounds() {
        let baseline = choose_oak_profile(hash_feature(0, 120, -87, TREE_VARIANT_SALT));
        assert!((1..64).any(|seed| {
            choose_oak_profile(hash_feature(seed, 120, -87, TREE_VARIANT_SALT)).variant
                != baseline.variant
        }));
        let first = choose_oak_profile(hash_feature(1, 120, -87, TREE_VARIANT_SALT));
        let second = choose_oak_profile(hash_feature(2, 120, -87, TREE_VARIANT_SALT));
        let first_height = random_range(1, TREE_HEIGHT_SALT, first.trunk_height_m);
        let second_height = random_range(2, TREE_HEIGHT_SALT, second.trunk_height_m);
        let first_canopy = random_range(1, TREE_CANOPY_SALT, first.canopy_radius_m);
        let second_canopy = random_range(2, TREE_CANOPY_SALT, second.canopy_radius_m);
        assert!((first.trunk_height_m[0]..=first.trunk_height_m[1]).contains(&first_height));
        assert!((second.trunk_height_m[0]..=second.trunk_height_m[1]).contains(&second_height));
        assert!((first.canopy_radius_m[0]..=first.canopy_radius_m[1]).contains(&first_canopy));
        assert!((second.canopy_radius_m[0]..=second.canopy_radius_m[1]).contains(&second_canopy));
        assert!(first_height <= first.max_bounds_m[1]);
        assert!(second_height <= second.max_bounds_m[1]);
    }

    #[test]
    fn feature_ownership_is_half_open_and_absolute_for_negative_coordinates() {
        assert!(world_cell_is_owned([-128, -128], [-128, -128], [0, 0]));
        assert!(!world_cell_is_owned([0, -128], [-128, -128], [0, 0]));
        assert!(!world_cell_is_owned([-129, -128], [-128, -128], [0, 0]));
        assert!(cell_is_owned([-1, -1], [-128, -128]));
        assert!(!cell_is_owned([0, -1], [-128, -128]));
    }
}
