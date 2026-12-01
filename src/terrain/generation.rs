use std::borrow::Cow;

use crate::{
    config::{BigGlobeOverworldFieldSettings, TerrainBiomeDefinition, WorldGeneration},
    grid::GridSpec,
};

use super::water::{
    LakeIceColumn, LakeLilyPadAttempt, LakeSurfaceFeatureAttempt, LakeSurfaceFeatureKind,
    WaterBodyKind, WaterChunkData, WaterfallSourceCell,
};
mod big_globe_fields;
mod lakes;
pub(super) mod vegetation;
pub(super) const BIG_GLOBE_LAKE_PRIMARY_SURFACE_DEPTH_M: f32 = 1.0;
use self::lakes::{
    BIG_GLOBE_LAKE_BANK_BLEND_M, BIG_GLOBE_LAKE_ICE_FEATURE_ID_HASH,
    BIG_GLOBE_LAKE_LILY_PAD_FEATURE_ID_HASH, BIG_GLOBE_LAKE_SUGAR_CANE_FEATURE_ID_HASH,
    BIG_GLOBE_LAKE_SURFACE_FEATURE_SEED_SALT, BIG_GLOBE_OCCASIONAL_WATERFALL_FEATURE_ID_HASH,
    BIG_GLOBE_SEA_LEVEL_M, BIG_GLOBE_WATERFALL_COLUMN_SEED_SALT, big_globe_ice_replacement_depth,
    big_globe_lake_ice_depth, big_globe_lake_lily_pad_selected, big_globe_lake_sugar_cane_height,
    big_globe_lake_surface_clay_depth_m, big_globe_lakes_for_bounds, big_globe_ocean_body_id,
    big_globe_permute_i32s, big_globe_waterfall_sources_for_column_bounds,
    sample_terrain_height_with_lakes, terrain_height_with_lakes,
};

#[cfg(test)]
use self::lakes::{
    BIG_GLOBE_LAKE_RADIUS_MAX_M, BIG_GLOBE_LAKE_RADIUS_MIN_M, BigGlobeLakePlacement,
    BigGlobePermuter, JavaLegacyRandom, big_globe_lake_for_region,
    big_globe_waterfall_sources_for_column,
};
#[cfg(test)]
use super::water::WaterBodyId;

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
    pub big_globe_fields: Option<Cow<'a, BigGlobeOverworldFieldSettings>>,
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
            big_globe_fields,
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
            big_globe_fields: big_globe_fields.as_ref().map(Cow::Borrowed),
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
            big_globe_fields: self
                .big_globe_fields
                .as_ref()
                .map(|fields| Cow::Owned((**fields).clone())),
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
    /// Per-face material flag: 0 = soil surface, 1 = naturally exposed rock.
    pub surface_materials: Vec<u8>,
    /// Index into the owning biome's optional surface profile; zero selects its legacy surface ID.
    pub surface_material_indices: Vec<u16>,
    /// Computed soil thickness for each face, used to expose bedrock after excavation.
    pub soil_depths_m: Vec<f32>,
    /// Big Globe lake secondary-surface depth; zero means the biome surface profile applies.
    pub lake_clay_depths_m: Vec<f32>,
    /// Per-column source-compatible climate and snow field outputs; None when the optional
    /// field adjunct is omitted from a legacy world manifest.
    #[allow(dead_code)]
    pub big_globe_fields: Vec<Option<big_globe_fields::BigGlobeFieldSample>>,
    /// Render-only ice coverage/depth; never mutates WaterChunkData volume accounting.
    pub lake_ice: Vec<super::water::LakeIceColumn>,
    /// Source lily-pad attempts after the ice feature has modified the observed block state.
    pub lake_lily_pads: Vec<super::water::LakeLilyPadAttempt>,
    /// Surface-water state generated from the same Big Globe-derived chunk snapshot.
    #[allow(dead_code)]
    pub water: WaterChunkData,
    /// Scripted source-cell metadata retained for the future solver handoff.
    #[allow(dead_code)]
    pub waterfall_sources: Vec<WaterfallSourceCell>,
    /// Neighbor-owned waterfall cells used only to suppress shared render faces at chunk edges.
    #[allow(dead_code)]
    pub waterfall_mesh_halo: Vec<WaterfallSourceCell>,
    /// Source-derived lake-surface feature attempts; block-state placement is a later consumer.
    #[allow(dead_code)]
    pub lake_surface_features: Vec<LakeSurfaceFeatureAttempt>,
    /// Deterministic tree and ground-cover features generated by the same terrain worker.
    pub vegetation: vegetation::VegetationChunkData,
}

impl TerrainChunkData {
    pub fn height_sample(&self, x: usize, z: usize) -> f32 {
        self.heights[z * SAMPLE_EDGE + x]
    }

    pub fn material_sample(&self, x: usize, z: usize) -> u8 {
        self.surface_materials[z * FACE_EDGE + x]
    }

    pub fn surface_material_index_sample(&self, x: usize, z: usize) -> u16 {
        self.surface_material_indices[z * FACE_EDGE + x]
    }

    pub fn biome_sample(&self, x: usize, z: usize) -> usize {
        usize::from(self.biome_indices[z * FACE_EDGE + x])
    }

    pub fn soil_depth_sample(&self, x: usize, z: usize) -> f32 {
        self.soil_depths_m[z * FACE_EDGE + x]
    }

    pub fn lake_clay_depth_sample(&self, x: usize, z: usize) -> Option<f32> {
        let depth = self.lake_clay_depths_m[z * FACE_EDGE + x];
        (depth > 0.0).then_some(depth)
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
    let world_min_x = origin.x + (start_x - 1) as f64 * cell_size;
    let world_max_x = origin.x + (start_x + SAMPLE_EDGE as i64 - 2) as f64 * cell_size;
    let world_min_z = origin.z + (start_z - 1) as f64 * cell_size;
    let world_max_z = origin.z + (start_z + SAMPLE_EDGE as i64 - 2) as f64 * cell_size;
    let lakes = big_globe_lakes_for_bounds(
        &parameters,
        world_min_x,
        world_max_x,
        world_min_z,
        world_max_z,
    );

    let mut heights = vec![0.0_f32; SAMPLE_EDGE * SAMPLE_EDGE];
    for z in 0..SAMPLE_EDGE {
        for x in 0..SAMPLE_EDGE {
            let cell_x = start_x + x as i64 - 1;
            let cell_z = start_z + z as i64 - 1;
            let world_x = origin.x + cell_x as f64 * cell_size;
            let world_z = origin.z + cell_z as f64 * cell_size;
            heights[z * SAMPLE_EDGE + x] =
                terrain_height_with_lakes(&parameters, &lakes, world_x, world_z);
        }
    }

    let mut biome_indices = vec![0_u8; FACE_EDGE * FACE_EDGE];
    let mut surface_materials = vec![0_u8; FACE_EDGE * FACE_EDGE];
    let mut surface_material_indices = vec![0_u16; FACE_EDGE * FACE_EDGE];
    let mut soil_depths_m = vec![0.0_f32; FACE_EDGE * FACE_EDGE];
    let mut lake_clay_depths_m = vec![0.0_f32; FACE_EDGE * FACE_EDGE];
    let mut water_bed_heights_m = vec![0.0_f32; FACE_EDGE * FACE_EDGE];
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
            let geology = surface_geology_from_samples(
                &parameters,
                world_x,
                world_z,
                samples,
                cell_size,
                &lakes,
            );
            let index = z * FACE_EDGE + x;
            water_bed_heights_m[index] = (samples.iter().sum::<f32>()) * 0.25;
            biome_indices[index] = geology.biome_index as u8;
            surface_materials[index] = u8::from(geology.naturally_exposed_rock);
            surface_material_indices[index] = geology.surface_material_index;
            soil_depths_m[index] = geology.soil_depth_m;
            lake_clay_depths_m[index] = geology.lake_clay_depth_m.unwrap_or(0.0);
        }
    }

    let mut water = WaterChunkData::empty_for_terrain(coord, water_bed_heights_m)
        .map_err(|error| format!("could not initialize generated water data: {error}"))?;
    for z in 0..FACE_EDGE {
        for x in 0..FACE_EDGE {
            let index = z * FACE_EDGE + x;
            let world_x = origin.x + (start_x + x as i64) as f64 * cell_size + cell_size * 0.5;
            let world_z = origin.z + (start_z + z as i64) as f64 * cell_size + cell_size * 0.5;
            let lake = lakes.iter().find(|lake| {
                lake.distance(world_x, world_z)
                    < lake.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M
            });
            let lake_depth =
                lake.and_then(|lake| lake.water_depth(water.bed_height_m[index], world_x, world_z));
            if let (Some(lake), Some(depth)) = (lake, lake_depth) {
                // Big Globe lake structure pieces are applied over raw terrain, including
                // sea-level fill, so a generated lake takes precedence at its cells.
                water.body_ids[index] = lake.body_id;
                water.kinds[index] = WaterBodyKind::Lake;
                water.coverage[index] = 1.0;
                water.surface_height_m[index] = lake.water_surface_y() as f32;
                water.depth_m[index] = depth;
            } else if water.bed_height_m[index] < BIG_GLOBE_SEA_LEVEL_M {
                // BigGlobeOverworldChunkGenerator fills every column below sea_level with
                // still water up to that absolute plane.
                water.body_ids[index] = big_globe_ocean_body_id(&parameters);
                water.kinds[index] = WaterBodyKind::Ocean;
                water.coverage[index] = 1.0;
                water.surface_height_m[index] = BIG_GLOBE_SEA_LEVEL_M;
                water.depth_m[index] = BIG_GLOBE_SEA_LEVEL_M - water.bed_height_m[index];
            }
        }
    }
    let big_globe_fields = sample_big_globe_fields(&parameters, grid, [start_x, start_z])?;
    // Lake surface decorators are evaluated in configured-feature order. Ice mutates only the
    // feature-local block-state view; the next lily-pad predicate sees that replacement, while
    // the authoritative continuous WaterChunkData interval remains unchanged.
    let (lake_ice, lake_lily_pads) = generate_lake_ice_and_lily_features(
        &parameters,
        grid,
        [start_x, start_z],
        &lakes,
        &water,
        &big_globe_fields,
    );
    let generated_waterfall_sources =
        generate_waterfall_sources(&parameters, grid, [start_x, start_z], &lakes);
    let chunk_end_x = start_x
        .checked_add(CHUNK_CELLS)
        .ok_or_else(|| "terrain chunk X extent overflowed".to_owned())?;
    let chunk_end_z = start_z
        .checked_add(CHUNK_CELLS)
        .ok_or_else(|| "terrain chunk Z extent overflowed".to_owned())?;
    let (owned_waterfall_sources, waterfall_mesh_halo): (Vec<_>, Vec<_>) =
        generated_waterfall_sources.into_iter().partition(|source| {
            (start_x..chunk_end_x).contains(&source.cell[0])
                && (start_z..chunk_end_z).contains(&source.cell[1])
        });
    let waterfall_sources = apply_waterfall_sources(&mut water, owned_waterfall_sources);
    // Vegetation reconstructs tree anchors beyond the heightfield sample edge. Query the same
    // deterministic lake placements over that larger absolute-coordinate halo so root surfaces
    // and wet/soil eligibility do not depend on which chunk is currently generating.
    let vegetation_lake_halo_m = vegetation::GENERATION_HALO_CELLS as f64 * cell_size;
    let vegetation_lakes = big_globe_lakes_for_bounds(
        &parameters,
        world_min_x - vegetation_lake_halo_m,
        world_max_x + vegetation_lake_halo_m,
        world_min_z - vegetation_lake_halo_m,
        world_max_z + vegetation_lake_halo_m,
    );
    let vegetation = vegetation::generate_chunk_vegetation(
        &parameters,
        grid,
        [start_x, start_z],
        &vegetation_lakes,
        &water,
        &heights,
    );
    let lake_surface_features = generate_lake_surface_features(
        &parameters,
        grid,
        [start_x, start_z],
        &lakes,
        &water,
        &lake_clay_depths_m,
    );
    water
        .validate()
        .map_err(|error| format!("generated Big Globe surface water is invalid: {error}"))?;

    Ok(TerrainChunkData {
        coord,
        start_cell: [start_x, start_z],
        heights,
        biome_indices,
        surface_materials,
        surface_material_indices,
        soil_depths_m,
        lake_clay_depths_m,
        big_globe_fields,
        lake_ice,
        lake_lily_pads,
        water,
        waterfall_sources,
        waterfall_mesh_halo,
        lake_surface_features,
        vegetation,
    })
}

fn sample_big_globe_fields(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
) -> Result<Vec<Option<big_globe_fields::BigGlobeFieldSample>>, String> {
    let Some(settings) = parameters.big_globe_fields.as_deref() else {
        return Ok(vec![None; FACE_EDGE * FACE_EDGE]);
    };
    let cell_size = grid.cell_size_world_units();
    let origin = grid.origin_absolute_world_units();
    if (cell_size - 1.0).abs() > 1.0e-9
        || (origin.x - origin.x.round()).abs() > 1.0e-9
        || (origin.z - origin.z.round()).abs() > 1.0e-9
    {
        return Err(
            "Big Globe source fields require an integer-origin, one-metre XZ grid".to_owned(),
        );
    }

    let mut samples = Vec::with_capacity(FACE_EDGE * FACE_EDGE);
    for local_z in 0..FACE_EDGE {
        for local_x in 0..FACE_EDGE {
            let world_x = origin.x + (chunk_start[0] + local_x as i64) as f64;
            let world_z = origin.z + (chunk_start[1] + local_z as i64) as f64;
            let x = i32::try_from(world_x as i64)
                .map_err(|_| "Big Globe X coordinate exceeds signed 32-bit source range")?;
            let z = i32::try_from(world_z as i64)
                .map_err(|_| "Big Globe Z coordinate exceeds signed 32-bit source range")?;
            samples.push(Some(big_globe_fields::sample(
                settings,
                parameters.seed,
                x,
                z,
            )));
        }
    }
    Ok(samples)
}

/// Run the ice and lily-pad configured features on each column of the lake piece's
/// radius-aligned square bounds. The ice loop is evaluated first and the lily water-below
/// predicate observes that replacement, while the underlying continuous water interval is
/// left untouched for conservation and future solver handoff.
fn generate_lake_ice_and_lily_features(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
    lakes: &[lakes::BigGlobeLakePlacement],
    water: &WaterChunkData,
    fields: &[Option<big_globe_fields::BigGlobeFieldSample>],
) -> (Vec<LakeIceColumn>, Vec<LakeLilyPadAttempt>) {
    let cell_size = grid.cell_size_world_units();
    let origin = grid.origin_absolute_world_units();
    if (cell_size - 1.0).abs() > 1.0e-9
        || (origin.x - origin.x.round()).abs() > 1.0e-9
        || (origin.z - origin.z.round()).abs() > 1.0e-9
        || fields.len() != FACE_EDGE * FACE_EDGE
    {
        return (Vec::new(), Vec::new());
    }

    let mut ice_columns = Vec::new();
    let mut lily_pads = Vec::new();
    for local_z in 0..FACE_EDGE {
        for local_x in 0..FACE_EDGE {
            let index = local_z * FACE_EDGE + local_x;
            let cell = [
                chunk_start[0] + local_x as i64,
                chunk_start[1] + local_z as i64,
            ];
            let world_x = origin.x + cell[0] as f64;
            let world_z = origin.z + cell[1] as f64;
            let (Ok(column_x), Ok(column_z)) =
                (i32::try_from(world_x as i64), i32::try_from(world_z as i64))
            else {
                continue;
            };

            // LakeStructure.Piece's fluid-surface pass visits the piece's square XZ bounds;
            // the individual scripts, not a second circle test, decide whether water exists.
            let Some(lake) = lakes.iter().find(|lake| {
                (world_x - lake.center_x).abs() <= lake.horizontal_radius
                    && (world_z - lake.center_z).abs() <= lake.horizontal_radius
            }) else {
                continue;
            };
            let surface_y_f64 = lake.water_surface_y();
            if !surface_y_f64.is_finite()
                || surface_y_f64 < f64::from(i32::MIN)
                || surface_y_f64 > f64::from(i32::MAX)
            {
                continue;
            }
            let surface_y = surface_y_f64 as i32;

            let available_water_blocks = if water.coverage[index] > 0.0
                && water.kinds[index] == WaterBodyKind::Lake
                && water.body_ids[index] == lake.body_id
                && (f64::from(water.surface_height_m[index]) - surface_y_f64).abs() < 1.0e-5
            {
                let first_water_y = water.bed_height_m[index].ceil() as i32;
                surface_y.saturating_sub(first_water_y).max(0)
            } else {
                0
            };

            let mut replaced_water_blocks = 0;
            if let Some(snow_chance) = fields[index].map(|field| field.snow_chance)
                && snow_chance > 0.0
            {
                let ice_seed = big_globe_permute_i32s(
                    parameters.seed ^ BIG_GLOBE_LAKE_SURFACE_FEATURE_SEED_SALT,
                    &[column_x, column_z, BIG_GLOBE_LAKE_ICE_FEATURE_ID_HASH],
                );
                if let Some(requested_depth) = big_globe_lake_ice_depth(ice_seed, snow_chance)
                    && requested_depth > 0
                {
                    // This is intentionally a downward, first-non-water loop rather than a
                    // depth clamp: the first solid/mud/air block terminates replacement.
                    replaced_water_blocks =
                        big_globe_ice_replacement_depth(requested_depth, |depth| {
                            depth <= available_water_blocks
                        });
                    ice_columns.push(LakeIceColumn {
                        cell,
                        surface_y,
                        body_id: lake.body_id,
                        requested_depth,
                        replaced_water_blocks,
                    });
                }
            }

            // Lily pads are checked after ice. The exact predicate tests the immediately lower
            // block, so replacing even one block suppresses this column's pad.
            let water_below_after_ice = available_water_blocks > 0 && replaced_water_blocks == 0;
            let lily_seed = big_globe_permute_i32s(
                parameters.seed ^ BIG_GLOBE_LAKE_SURFACE_FEATURE_SEED_SALT,
                &[column_x, column_z, BIG_GLOBE_LAKE_LILY_PAD_FEATURE_ID_HASH],
            );
            if big_globe_lake_lily_pad_selected(lily_seed, water_below_after_ice) {
                lily_pads.push(LakeLilyPadAttempt {
                    cell,
                    surface_y,
                    body_id: lake.body_id,
                });
            }
        }
    }
    (ice_columns, lily_pads)
}

fn generate_waterfall_sources(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
    lakes: &[lakes::BigGlobeLakePlacement],
) -> Vec<WaterfallSourceCell> {
    let cell_size = grid.cell_size_world_units();
    let grid_origin = grid.origin_absolute_world_units();
    if (cell_size - 1.0).abs() > 1.0e-9
        || (grid_origin.x - grid_origin.x.round()).abs() > 1.0e-9
        || (grid_origin.z - grid_origin.z.round()).abs() > 1.0e-9
    {
        // Big Globe's surface decorators are defined on integer block columns. A fractional
        // grid origin has no source-equivalent mapping to the 1 m output lattice.
        return Vec::new();
    }

    let mut sources = Vec::new();
    // The waterfall pattern extends up to four columns from its origin. Generate the
    // current chunk plus a one-cell target halo so its renderer can cull cross-chunk sides.
    // The halo is metadata only: source ownership and volume remain with the adjacent chunk.
    let (Some(target_min_x), Some(target_max_x), Some(target_min_z), Some(target_max_z)) = (
        chunk_start[0].checked_sub(1),
        chunk_start[0].checked_add(CHUNK_CELLS + 1),
        chunk_start[1].checked_sub(1),
        chunk_start[1].checked_add(CHUNK_CELLS + 1),
    ) else {
        return Vec::new();
    };
    let (Some(min_x), Some(max_x), Some(min_z), Some(max_z)) = (
        target_min_x.checked_sub(4),
        target_max_x.checked_add(3),
        target_min_z.checked_sub(4),
        target_max_z.checked_add(3),
    ) else {
        return Vec::new();
    };
    for cell_z in min_z..=max_z {
        for cell_x in min_x..=max_x {
            let world_x = grid_origin.x + cell_x as f64 * cell_size;
            let world_z = grid_origin.z + cell_z as f64 * cell_size;
            let column_x = world_x.round() as i64;
            let column_z = world_z.round() as i64;
            let (Ok(column_x), Ok(column_z)) = (i32::try_from(column_x), i32::try_from(column_z))
            else {
                continue;
            };
            let final_height = terrain_height_with_lakes(
                parameters,
                lakes,
                f64::from(column_x),
                f64::from(column_z),
            );
            let origin_height = f64::from(final_height.ceil());
            if !final_height.is_finite()
                || origin_height < f64::from(i32::MIN) + 1.0
                || origin_height > f64::from(i32::MAX) - 3.0
            {
                continue;
            }
            let origin_y = origin_height as i32;
            let water_surface = source_water_surface_y(lakes, column_x, column_z, final_height);
            let above_origin_y = origin_y + 1;
            let is_air_above_origin =
                is_waterfall_source_block_replaceable(above_origin_y, water_surface);
            let column_seed = big_globe_permute_i32s(
                parameters.seed ^ BIG_GLOBE_WATERFALL_COLUMN_SEED_SALT,
                &[column_x, column_z],
            );
            let block_seed = lakes::big_globe_permute_i32(column_seed, origin_y);
            let feature_seed = lakes::big_globe_permute_i32(
                block_seed,
                BIG_GLOBE_OCCASIONAL_WATERFALL_FEATURE_ID_HASH,
            );
            sources.extend(big_globe_waterfall_sources_for_column_bounds(
                feature_seed,
                column_x,
                column_z,
                origin_y,
                [target_min_x, target_min_z],
                [target_max_x, target_max_z],
                is_air_above_origin,
                |block_x, block_y, block_z| {
                    let height = terrain_height_with_lakes(
                        parameters,
                        lakes,
                        f64::from(block_x),
                        f64::from(block_z),
                    );
                    if !height.is_finite() || f64::from(block_y) < f64::from(height.ceil()) {
                        return false;
                    }
                    // Minecraft water is not replaceable. Lake structure water takes
                    // precedence locally; Big Globe's global sea fill occupies every block
                    // below the sea plane. Neither fluid may be cleared by this decorator.
                    is_waterfall_source_block_replaceable(
                        block_y,
                        source_water_surface_y(lakes, block_x, block_z, height),
                    )
                },
            ));
        }
    }

    // Multiple source scripts may write the same source block. Keep a stable single emitter
    // record per absolute cell and elevation in this target-side output representation.
    sources.sort_by_key(|source| {
        (
            source.cell[1],
            source.cell[0],
            source.surface_height_m.to_bits(),
            source.body_id.0,
        )
    });
    sources.dedup_by(|left, right| {
        left.cell == right.cell && left.surface_height_m == right.surface_height_m
    });
    sources
}

fn apply_waterfall_sources(
    water: &mut WaterChunkData,
    sources: Vec<WaterfallSourceCell>,
) -> Vec<WaterfallSourceCell> {
    let mut accepted = Vec::with_capacity(sources.len());
    for source in sources {
        if source.body_id.is_none() {
            continue;
        }
        let local_x = source.cell[0] - water.start_cell[0];
        let local_z = source.cell[1] - water.start_cell[1];
        if !(0..CHUNK_CELLS).contains(&local_x) || !(0..CHUNK_CELLS).contains(&local_z) {
            continue;
        }
        let index = WaterChunkData::index(local_x as usize, local_z as usize)
            .expect("waterfall source is inside the owning terrain chunk");

        match water.kinds[index] {
            // A Big Globe waterfall writes a single 1 m water block at the source location.
            // The 2D payload records that block's own bottom/top interval; using the terrain
            // bed here would incorrectly turn a detached source block into a full water column.
            // Keep all source records for the future volumetric solver, while projecting the
            // highest source block into this one-cell surface representation.
            WaterBodyKind::Waterfall => {
                if source.surface_height_m > water.surface_height_m[index] {
                    let depth = 1.0_f32;
                    let bed_height = source.surface_height_m - depth;
                    if bed_height.is_finite() {
                        water.body_ids[index] = source.body_id;
                        water.bed_height_m[index] = bed_height;
                        water.surface_height_m[index] = source.surface_height_m;
                        water.depth_m[index] = depth;
                    }
                }
            }
            // Existing lake, ocean, river, and pond cells are not replaceable blocks.
            WaterBodyKind::Lake
            | WaterBodyKind::Ocean
            | WaterBodyKind::River
            | WaterBodyKind::Pond => continue,
            WaterBodyKind::Dry => {
                let depth = 1.0_f32;
                let bed_height = source.surface_height_m - depth;
                if !bed_height.is_finite() {
                    continue;
                }
                water.body_ids[index] = source.body_id;
                water.kinds[index] = WaterBodyKind::Waterfall;
                water.coverage[index] = 1.0;
                water.bed_height_m[index] = bed_height;
                water.surface_height_m[index] = source.surface_height_m;
                water.depth_m[index] = depth;
            }
        }
        accepted.push(source);
    }

    accepted
}

fn is_waterfall_source_block_replaceable(block_y: i32, lake_surface_y: Option<f64>) -> bool {
    // Lake structure water occupies blocks below its surface plane, and the global Overworld
    // fill occupies every block below sea level. Both are non-replaceable by the waterfall script.
    f64::from(block_y) >= f64::from(BIG_GLOBE_SEA_LEVEL_M)
        && !lake_surface_y.is_some_and(|surface| f64::from(block_y) < surface)
}

fn source_sugar_cane_has_adjacent_water(
    parameters: &TerrainParameters<'_>,
    lakes: &[lakes::BigGlobeLakePlacement],
    column_x: i32,
    column_z: i32,
    surface_y: i32,
) -> bool {
    [(-1_i32, 0_i32), (1, 0), (0, -1), (0, 1)]
        .into_iter()
        .any(|(offset_x, offset_z)| {
            let Some(neighbor_x) = column_x.checked_add(offset_x) else {
                return false;
            };
            let Some(neighbor_z) = column_z.checked_add(offset_z) else {
                return false;
            };
            let bed_height = terrain_height_with_lakes(
                parameters,
                lakes,
                f64::from(neighbor_x),
                f64::from(neighbor_z),
            );
            bed_height.is_finite()
                && source_water_surface_y(lakes, neighbor_x, neighbor_z, bed_height)
                    .is_some_and(|neighbor_surface| neighbor_surface >= f64::from(surface_y))
        })
}

fn generate_lake_surface_features(
    parameters: &TerrainParameters<'_>,
    grid: GridSpec,
    chunk_start: [i64; 2],
    lakes: &[lakes::BigGlobeLakePlacement],
    water: &WaterChunkData,
    lake_clay_depths_m: &[f32],
) -> Vec<LakeSurfaceFeatureAttempt> {
    let cell_size = grid.cell_size_world_units();
    let grid_origin = grid.origin_absolute_world_units();
    if (cell_size - 1.0).abs() > 1.0e-9
        || (grid_origin.x - grid_origin.x.round()).abs() > 1.0e-9
        || (grid_origin.z - grid_origin.z.round()).abs() > 1.0e-9
    {
        return Vec::new();
    }

    let mut features = Vec::new();
    for local_z in 0..FACE_EDGE {
        for local_x in 0..FACE_EDGE {
            let index = local_z * FACE_EDGE + local_x;
            if lake_clay_depths_m.get(index).copied().unwrap_or(0.0) <= 0.0 {
                continue;
            }
            let cell = [
                chunk_start[0] + local_x as i64,
                chunk_start[1] + local_z as i64,
            ];
            let world_x = grid_origin.x + cell[0] as f64 * cell_size;
            let world_z = grid_origin.z + cell[1] as f64 * cell_size;
            let (Ok(column_x), Ok(column_z)) = (
                i32::try_from(world_x.round() as i64),
                i32::try_from(world_z.round() as i64),
            ) else {
                continue;
            };
            let Some(lake) = lakes
                .iter()
                .find(|lake| lake.distance(world_x, world_z) < lake.horizontal_radius)
            else {
                continue;
            };
            let surface_y = lake.water_surface_y();
            if !surface_y.is_finite()
                || surface_y < f64::from(i32::MIN)
                || surface_y > f64::from(i32::MAX)
            {
                continue;
            }
            let surface_y = surface_y as i32;
            // LakeStructure.Piece invokes surface features at its exclusive water-surface
            // Y. Sugar cane's wrapper requires mud immediately below that coordinate. In the
            // 1 m target lattice, that is the muddy terrain top where ceil(bedY) == surfaceY.
            if f64::from(water.bed_height_m[index].ceil()) != f64::from(surface_y) {
                continue;
            }

            let feature_seed = big_globe_permute_i32s(
                parameters.seed ^ BIG_GLOBE_LAKE_SURFACE_FEATURE_SEED_SALT,
                &[
                    column_x,
                    column_z,
                    BIG_GLOBE_LAKE_SUGAR_CANE_FEATURE_ID_HASH,
                ],
            );
            let Some(requested_height) = big_globe_lake_sugar_cane_height(feature_seed) else {
                continue;
            };
            let water_adjacent = source_sugar_cane_has_adjacent_water(
                parameters, lakes, column_x, column_z, surface_y,
            );
            features.push(LakeSurfaceFeatureAttempt {
                cell,
                surface_y,
                body_id: lake.body_id,
                kind: LakeSurfaceFeatureKind::SugarCane,
                water_adjacent,
                requested_height,
            });
        }
    }
    features.sort_by_key(|feature| (feature.cell[1], feature.cell[0], feature.kind as u8));
    features
}

fn source_water_surface_y(
    lakes: &[lakes::BigGlobeLakePlacement],
    column_x: i32,
    column_z: i32,
    bed_height_m: f32,
) -> Option<f64> {
    let x = f64::from(column_x);
    let z = f64::from(column_z);
    let lake = lakes
        .iter()
        .find(|lake| lake.distance(x, z) < lake.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M);
    if let Some(lake) = lake {
        if lake.water_depth(bed_height_m, x, z).is_some() {
            return Some(lake.water_surface_y());
        }
    }
    (bed_height_m < BIG_GLOBE_SEA_LEVEL_M).then_some(f64::from(BIG_GLOBE_SEA_LEVEL_M))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SurfaceGeology {
    pub biome_index: usize,
    pub naturally_exposed_rock: bool,
    pub soil_depth_m: f32,
    /// Index into the biome profile; zero uses the original biome surface material.
    pub surface_material_index: u16,
    /// Integer absolute-world cell owning the material column, shared by every chunk sampler.
    pub column_cell: [i64; 2],
    /// Present when Big Globe's per-column lake-surface test selects mud over this column.
    pub lake_clay_depth_m: Option<f32>,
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
    let lakes = big_globe_lakes_for_bounds(
        parameters,
        world_x - half_cell,
        world_x + half_cell,
        world_z - half_cell,
        world_z + half_cell,
    );
    let samples = [
        terrain_height_with_lakes(parameters, &lakes, world_x - half_cell, world_z - half_cell),
        terrain_height_with_lakes(parameters, &lakes, world_x + half_cell, world_z - half_cell),
        terrain_height_with_lakes(parameters, &lakes, world_x - half_cell, world_z + half_cell),
        terrain_height_with_lakes(parameters, &lakes, world_x + half_cell, world_z + half_cell),
    ];
    surface_geology_from_samples(parameters, world_x, world_z, samples, cell_size_m, &lakes)
}

fn surface_geology_from_samples(
    parameters: &TerrainParameters<'_>,
    world_x: f64,
    world_z: f64,
    samples: [f32; 4],
    cell_size_m: f64,
    lakes: &[lakes::BigGlobeLakePlacement],
) -> SurfaceGeology {
    let [h00, h10, h01, h11] = samples;
    let slope_x = ((h10 + h11) - (h00 + h01)) / (2.0 * cell_size_m as f32);
    let slope_z = ((h01 + h11) - (h00 + h10)) / (2.0 * cell_size_m as f32);
    let slope = (slope_x * slope_x + slope_z * slope_z).sqrt();
    let surface_height = (h00 + h10 + h01 + h11) * 0.25;
    let climate = climate_fields(parameters, world_x, world_z, surface_height);
    let biome_index = choose_biome_index(&parameters.biomes, climate.0, climate.1);
    let (naturally_exposed_rock, soil_depth_m) =
        exposed_rock(parameters, world_x, world_z, surface_height, slope, climate);
    let column_x = world_x.floor() as i64;
    let column_z = world_z.floor() as i64;
    // Match terrain_height_with_lakes(): the first structure within its bank blend owns
    // this column, even when the column itself lies outside that lake's circular basin.
    let lake = lakes.iter().find(|lake| {
        lake.distance(column_x as f64, column_z as f64)
            < lake.horizontal_radius + BIG_GLOBE_LAKE_BANK_BLEND_M
    });
    let lake_clay_depth_m = lake.and_then(|lake| {
        let final_height =
            terrain_height_with_lakes(parameters, lakes, column_x as f64, column_z as f64);
        big_globe_lake_surface_clay_depth_m(parameters, *lake, column_x, column_z, final_height)
    });
    let biome = &parameters.biomes[biome_index];
    let surface_material_index = select_surface_material(
        parameters.seed,
        biome,
        climate,
        surface_height,
        slope,
        world_x,
        world_z,
    );
    SurfaceGeology {
        biome_index,
        naturally_exposed_rock,
        soil_depth_m,
        surface_material_index,
        column_cell: [column_x, column_z],
        lake_clay_depth_m,
    }
}

fn select_surface_material(
    seed: u64,
    biome: &TerrainBiomeDefinition,
    climate: (f32, f32),
    elevation_m: f32,
    slope: f32,
    world_x: f64,
    world_z: f64,
) -> u16 {
    if biome.surface_materials.is_empty() {
        // This is the compatibility path: legacy biome surface IDs, including dirt, remain
        // unchanged unless a world explicitly opts into a surface-material profile.
        return 0;
    }

    let mut selected_index = 0_u16;
    // Preserve the biome's original surface material as the baseline candidate. New
    // profile materials compete deterministically only where their suitability ranges match.
    let mut best_score =
        stable_weighted_material_score(seed, &biome.surface_block_id, world_x, world_z, 96.0, 1.0);

    for (rule_index, rule) in biome.surface_materials.iter().enumerate() {
        if !range_contains(rule.temperature_range, climate.0)
            || !range_contains(rule.moisture_range, climate.1)
            || !range_contains(rule.elevation_range_m, elevation_m)
            || !range_contains(rule.slope_range, slope)
        {
            continue;
        }
        let score = stable_weighted_material_score(
            seed,
            &rule.block_id,
            world_x,
            world_z,
            rule.patch_scale_m,
            rule.weight,
        );
        if score < best_score {
            selected_index = (rule_index + 1) as u16;
            best_score = score;
        }
    }
    selected_index
}

fn range_contains(range: Option<[f32; 2]>, value: f32) -> bool {
    range.is_none_or(|[minimum, maximum]| value >= minimum && value <= maximum)
}

fn stable_weighted_material_score(
    seed: u64,
    block_id: &str,
    world_x: f64,
    world_z: f64,
    patch_scale_m: f64,
    weight: f32,
) -> f32 {
    let mut salt = 0xcbf2_9ce4_8422_2325_u64;
    for byte in block_id.bytes() {
        salt = (salt ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    let field = value_noise(
        seed ^ salt ^ 0xD6E8_FEB8_6659_FD93,
        world_x,
        world_z,
        patch_scale_m,
    );
    let unit = (field * 0.5 + 0.5).clamp(1.0e-6, 1.0 - f32::EPSILON);
    -unit.ln() / weight.max(f32::MIN_POSITIVE)
}

pub(super) fn rock_material_at_depth(
    parameters: &TerrainParameters<'_>,
    biome: &TerrainBiomeDefinition,
    column_cell: [i64; 2],
    rock_depth_m: f32,
) -> String {
    let eligible = biome
        .rock_layers
        .iter()
        .filter(|rule| {
            rock_depth_m >= rule.depth_range_m[0] && rock_depth_m < rule.depth_range_m[1]
        })
        .collect::<Vec<_>>();
    if let Some(boundary) = eligible.iter().find(|rule| rule.boundary) {
        return boundary.block_id.clone();
    }
    if eligible.is_empty() {
        return biome.rock_block_id.clone();
    }

    let world_x = column_cell[0] as f64 + 0.5;
    let world_z = column_cell[1] as f64 + 0.5;
    let mut selected_id = biome.rock_block_id.as_str();
    let mut best_score = stable_weighted_material_score(
        parameters.seed ^ 0xA076_1D64_78BD_642F,
        selected_id,
        world_x,
        world_z,
        256.0,
        1.0,
    );
    for rule in eligible {
        let score = stable_weighted_material_score(
            parameters.seed ^ 0xA076_1D64_78BD_642F,
            &rule.block_id,
            world_x,
            world_z,
            rule.patch_scale_m,
            rule.weight,
        );
        if score < best_score {
            selected_id = &rule.block_id;
            best_score = score;
        }
    }
    selected_id.to_owned()
}

pub(crate) fn sample_surface_height(
    generation: &WorldGeneration,
    world_x: f64,
    world_z: f64,
) -> Option<f64> {
    let parameters = TerrainParameters::from_generation(generation)?;
    Some(f64::from(sample_terrain_height_with_lakes(
        &parameters,
        world_x,
        world_z,
    )))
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
    Some(surface_block_id_for_geology(
        &parameters,
        &geology,
        biome,
        excavation_depth_m,
    ))
}

pub(super) fn surface_material_id_from_profile(
    biome: &TerrainBiomeDefinition,
    profile_index: u16,
) -> &str {
    let index = usize::from(profile_index);
    if index == 0 {
        &biome.surface_block_id
    } else {
        biome
            .surface_materials
            .get(index - 1)
            .map_or(&biome.surface_block_id, |rule| rule.block_id.as_str())
    }
}

pub(super) fn surface_block_id_for_geology(
    parameters: &TerrainParameters<'_>,
    geology: &SurfaceGeology,
    biome: &TerrainBiomeDefinition,
    excavation_depth_m: f32,
) -> String {
    if let Some(clay_depth_m) = geology.lake_clay_depth_m {
        if excavation_depth_m < BIG_GLOBE_LAKE_PRIMARY_SURFACE_DEPTH_M {
            return "mud".to_owned();
        }
        if excavation_depth_m < clay_depth_m {
            return "clay".to_owned();
        }
    }

    if geology.naturally_exposed_rock || excavation_depth_m >= geology.soil_depth_m {
        let rock_depth_m = if geology.naturally_exposed_rock {
            excavation_depth_m
        } else {
            excavation_depth_m - geology.soil_depth_m
        };
        rock_material_at_depth(parameters, biome, geology.column_cell, rock_depth_m)
    } else {
        surface_material_id_from_profile(biome, geology.surface_material_index).to_owned()
    }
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
                    surface_materials: Vec::new(),
                    rock_layers: Vec::new(),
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
                    surface_materials: Vec::new(),
                    rock_layers: Vec::new(),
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
                    surface_materials: Vec::new(),
                    rock_layers: Vec::new(),
                },
            ]),
            big_globe_fields: None,
        }
    }

    #[test]
    fn vegetation_output_is_deterministic_when_adjacent_chunks_generate_in_reverse_order() {
        let mut parameters = params();
        parameters.height_amplitude_m = 0.0;
        parameters.cliff_strength = 0.0;
        parameters.erosion_strength = 0.0;
        let mut temperate = parameters.biomes[2].clone();
        temperate.temperature_range = [-1.0, 1.0];
        temperate.moisture_range = [-1.0, 1.0];
        temperate.soil_depth_m = 4.0;
        parameters.biomes = Cow::Owned(vec![temperate]);

        let base_height_m = parameters.base_height_m;
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let left_first = generate_chunk([0, 0], parameters.clone(), grid).unwrap();
        let right_second = generate_chunk([1, 0], parameters.clone(), grid).unwrap();
        let right_first = generate_chunk([1, 0], parameters.clone(), grid).unwrap();
        let left_second = generate_chunk([0, 0], parameters, grid).unwrap();

        assert_eq!(left_first.vegetation, left_second.vegetation);
        assert_eq!(right_second.vegetation, right_first.vegetation);
        assert!(
            !left_first.vegetation.log_segments.is_empty()
                || !right_second.vegetation.log_segments.is_empty()
        );

        for chunk in [&left_first, &right_second] {
            for leaf in &chunk.vegetation.leaves {
                let local_x = leaf.center[0].floor() as usize;
                let local_z = leaf.center[2].floor() as usize;
                let index = (local_z + 1) * SAMPLE_EDGE + local_x + 1;
                let maximum_surface = [
                    chunk.heights[index],
                    chunk.heights[index + 1],
                    chunk.heights[index + SAMPLE_EDGE],
                    chunk.heights[index + SAMPLE_EDGE + 1],
                ]
                .into_iter()
                .fold(f32::NEG_INFINITY, f32::max);
                assert!(
                    leaf.center[1] + base_height_m - leaf.height * 0.5 > maximum_surface + 0.08
                );
            }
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
            big_globe_fields: None,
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
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let left = generate_chunk([0, 0], params(), grid).unwrap();
        let right = generate_chunk([1, 0], params(), grid).unwrap();
        for z in 0..SAMPLE_EDGE {
            assert_eq!(left.height_sample(129, z), right.height_sample(1, z));
        }
    }

    #[test]
    fn negative_chunk_coordinates_are_deterministic() {
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let a = generate_chunk([-2, -1], params(), grid).unwrap();
        let b = generate_chunk([-2, -1], params(), grid).unwrap();
        assert_eq!(a.heights, b.heights);
        assert_eq!(a.biome_indices, b.biome_indices);
        assert_eq!(a.surface_materials, b.surface_materials);
        assert_eq!(a.surface_material_indices, b.surface_material_indices);
        assert_eq!(a.soil_depths_m, b.soil_depths_m);
        assert_eq!(a.lake_clay_depths_m, b.lake_clay_depths_m);
    }

    #[test]
    fn generated_chunk_stores_bounded_soil_depth_for_every_face() {
        let data =
            generate_chunk([0, 0], params(), GridSpec::new(1.0, DVec3::ZERO).unwrap()).unwrap();

        assert_eq!(data.soil_depths_m.len(), FACE_EDGE * FACE_EDGE);
        assert!(
            data.soil_depths_m
                .iter()
                .all(|depth| (0.1..=8.0).contains(depth))
        );
        assert_eq!(data.lake_clay_depths_m.len(), FACE_EDGE * FACE_EDGE);
        assert!(
            data.lake_clay_depths_m
                .iter()
                .all(|depth| { *depth == 0.0 || (3.0..=7.0).contains(depth) })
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
            big_globe_fields: None,
        };

        assert_eq!(
            sample_surface_block_id(&generation, 0.0, 0.0, 0.0, 1.0).as_deref(),
            Some("dirt")
        );
        assert_eq!(
            sample_surface_block_id(&generation, 0.0, 0.0, 8.0, 1.0).as_deref(),
            Some("stone")
        );
    }

    #[test]
    fn surface_material_profiles_apply_climate_filters_and_repeat_at_absolute_coordinates() {
        let mut biome = params().biomes[2].clone();
        biome.surface_materials = vec![crate::config::schema::TerrainSurfaceMaterialRule {
            block_id: "grass_block".to_owned(),
            weight: 1000.0,
            patch_scale_m: 48.0,
            temperature_range: Some([0.25, 1.0]),
            moisture_range: Some([0.1, 1.0]),
            elevation_range_m: Some([-100.0, 5000.0]),
            slope_range: Some([0.0, 1.0]),
        }];

        let selected =
            select_surface_material(0x25124, &biome, (0.5, 0.7), 128.0, 0.2, -987654.5, 123456.5);
        let repeated =
            select_surface_material(0x25124, &biome, (0.5, 0.7), 128.0, 0.2, -987654.5, 123456.5);
        assert_eq!(selected, 1);
        assert_eq!(selected, repeated);
        assert_eq!(
            surface_material_id_from_profile(&biome, selected),
            "grass_block"
        );

        let ineligible = select_surface_material(
            0x25124,
            &biome,
            (-0.5, 0.7),
            128.0,
            0.2,
            -987654.5,
            123456.5,
        );
        assert_eq!(ineligible, 0);
        assert_eq!(surface_material_id_from_profile(&biome, ineligible), "dirt");
    }

    #[test]
    fn every_eligible_surface_material_is_selectable_and_repeatable() {
        for block_id in [
            "grass_block",
            "coarse_dirt",
            "podzol",
            "mycelium",
            "sand",
            "red_sand",
            "gravel",
            "clay",
            "mud",
        ] {
            let mut biome = params().biomes[2].clone();
            biome.surface_materials = vec![crate::config::schema::TerrainSurfaceMaterialRule {
                block_id: block_id.to_owned(),
                weight: 1000.0,
                patch_scale_m: 64.0,
                temperature_range: Some([-1.0, 1.0]),
                moisture_range: Some([-1.0, 1.0]),
                elevation_range_m: Some([-10_000.0, 10_000.0]),
                slope_range: Some([0.0, 8.0]),
            }];

            let first = select_surface_material(
                0x25124,
                &biome,
                (0.25, 0.75),
                128.0,
                0.3,
                -12345.5,
                67890.5,
            );
            let repeated = select_surface_material(
                0x25124,
                &biome,
                (0.25, 0.75),
                128.0,
                0.3,
                -12345.5,
                67890.5,
            );
            assert_eq!(
                first, 1,
                "{block_id} should be selected when it is the only eligible rule"
            );
            assert_eq!(
                first, repeated,
                "{block_id} selection must be deterministic"
            );
            assert_eq!(surface_material_id_from_profile(&biome, first), block_id);
        }
    }

    #[test]
    fn rock_profiles_select_each_geological_material_by_depth_and_preserve_bedrock_boundary() {
        let mut parameters = params();
        parameters.biomes.to_mut()[2].rock_layers = vec![
            ("granite", [0.0, 4.0], false),
            ("diorite", [4.0, 8.0], false),
            ("andesite", [8.0, 12.0], false),
            ("cobblestone", [12.0, 16.0], false),
            ("tuff", [16.0, 20.0], false),
            ("calcite", [20.0, 24.0], false),
            ("obsidian", [24.0, 28.0], false),
            ("cobbled_deepslate", [28.0, 32.0], false),
            ("deepslate", [32.0, 64.0], false),
            ("bedrock", [64.0, 512.0], true),
        ]
        .into_iter()
        .map(
            |(block_id, depth_range_m, boundary)| crate::config::schema::TerrainRockLayerRule {
                block_id: block_id.to_owned(),
                depth_range_m,
                weight: 1000.0,
                patch_scale_m: 64.0,
                boundary,
            },
        )
        .collect();
        let biome = &parameters.biomes[2];

        let cases = [
            (2.0, "granite"),
            (6.0, "diorite"),
            (10.0, "andesite"),
            (14.0, "cobblestone"),
            (18.0, "tuff"),
            (22.0, "calcite"),
            (26.0, "obsidian"),
            (30.0, "cobbled_deepslate"),
            (48.0, "deepslate"),
            (100.0, "bedrock"),
        ];
        for (depth, expected) in cases {
            let first = rock_material_at_depth(&parameters, biome, [-128, 4096], depth);
            let repeated = rock_material_at_depth(&parameters, biome, [-128, 4096], depth);
            assert_eq!(first, expected, "rock depth {depth} m");
            assert_eq!(first, repeated, "rock selection at depth {depth} m");
        }
        assert_eq!(
            rock_material_at_depth(&parameters, biome, [-128, 4096], 600.0),
            "stone"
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
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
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
        assert_eq!(
            sampled.lake_clay_depth_m,
            data.lake_clay_depth_sample(cell_x, cell_z)
        );
        assert_eq!(
            sampled.surface_material_index,
            data.surface_material_index_sample(cell_x, cell_z)
        );
    }

    #[test]
    fn profiled_material_indices_are_repeatable_at_positive_and_negative_chunk_edges() {
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let mut parameters = params();
        for biome in parameters.biomes.to_mut() {
            biome.surface_materials = vec![crate::config::schema::TerrainSurfaceMaterialRule {
                block_id: "grass_block".to_owned(),
                weight: 1000.0,
                patch_scale_m: 64.0,
                temperature_range: None,
                moisture_range: None,
                elevation_range_m: None,
                slope_range: None,
            }];
        }

        for coord in [[0, 0], [1, 0], [-1, 0], [-2, -1]] {
            let first = generate_chunk(coord, parameters.clone(), grid).unwrap();
            let second = generate_chunk(coord, parameters.clone(), grid).unwrap();
            assert_eq!(
                first.surface_material_indices,
                second.surface_material_indices
            );
            assert_eq!(first.heights, second.heights);

            let edge_local_x = if coord[0].is_negative() {
                CHUNK_CELLS as usize - 1
            } else {
                0
            };
            for z in [0_usize, 63, 127] {
                let world_cell_x = coord[0] * CHUNK_CELLS + edge_local_x as i64;
                let world_cell_z = coord[1] * CHUNK_CELLS + z as i64;
                let sampled = sample_surface_geology(
                    &parameters,
                    world_cell_x as f64 + 0.5,
                    world_cell_z as f64 + 0.5,
                    1.0,
                );
                assert_eq!(
                    sampled.surface_material_index,
                    first.surface_material_index_sample(edge_local_x, z),
                    "profile index must be world-coordinate stable at {world_cell_x},{world_cell_z}"
                );
                let biome = &parameters.biomes[sampled.biome_index];
                assert_eq!(
                    surface_material_id_from_profile(biome, sampled.surface_material_index),
                    "grass_block"
                );
            }
        }
    }

    #[test]
    fn lake_surface_resolves_mud_clay_then_the_original_biome_profile() {
        let p = params();
        let biome = &p.biomes[2];
        let geology = SurfaceGeology {
            biome_index: 2,
            naturally_exposed_rock: false,
            soil_depth_m: 2.4,
            surface_material_index: 0,
            column_cell: [0, 0],
            lake_clay_depth_m: Some(5.0),
        };

        assert_eq!(
            surface_block_id_for_geology(&p, &geology, biome, 0.0),
            "mud"
        );
        assert_eq!(
            surface_block_id_for_geology(&p, &geology, biome, 0.999),
            "mud"
        );
        assert_eq!(
            surface_block_id_for_geology(&p, &geology, biome, 1.0),
            "clay"
        );
        assert_eq!(
            surface_block_id_for_geology(&p, &geology, biome, 4.999),
            "clay"
        );
        assert_eq!(
            surface_block_id_for_geology(&p, &geology, biome, 5.0),
            "stone"
        );
    }
}

#[cfg(test)]
mod big_globe_lake_tests {
    use super::*;
    use bevy::math::DVec3;

    fn flat_parameters(seed: u64) -> TerrainParameters<'static> {
        TerrainParameters {
            seed,
            base_height_m: 24.0,
            height_amplitude_m: 0.0,
            cliff_strength: 0.0,
            erosion_strength: 0.0,
            // Water-generation unit fixtures must provide a valid biome profile: the
            // production geology resolver intentionally does not invent a material fallback
            // for an empty registry.
            biomes: Cow::Owned(vec![TerrainBiomeDefinition {
                id: "test".to_owned(),
                priority: 1,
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
            }]),
            big_globe_fields: None,
        }
    }

    #[test]
    fn legacy_structure_random_matches_java_random_reference_sequence() {
        let mut random = JavaLegacyRandom::new(0);
        assert_eq!(random.next_int(24), 0);
        assert_eq!(random.next_int(24), 4);
        assert_eq!(random.next_int(3), 1);

        let mut doubles = JavaLegacyRandom::new(0);
        assert!((doubles.next_double() - 0.730_967_787_376_657).abs() < 1.0e-15);
        assert!((doubles.next_double() - 0.240_536_415_671_485_87).abs() < 1.0e-15);
    }

    #[test]
    fn big_globe_permuter_matches_stafford_and_positive_double_sequence() {
        let mut random = BigGlobePermuter::new(0);
        assert_eq!(random.next_long(), 16_294_208_416_658_607_535);
        assert!((random.next_double() - 0.431_527_997_048_509_97).abs() < 1.0e-15);
    }

    #[test]
    fn lake_surface_material_uses_source_in_lake_weight_and_column_randomness() {
        let parameters = flat_parameters(916);
        let lake = BigGlobeLakePlacement {
            start_chunk: [0, 0],
            center_x: 0.0,
            center_z: 0.0,
            surface_reference_y: 20.0,
            horizontal_radius: 64.0,
            vertical_depth: 12.0,
            radial_seed: 42,
            body_id: WaterBodyId(7),
        };

        let outside_in_lake_blend =
            lakes::big_globe_lake_surface_clay_depth_m(&parameters, lake, 0, 0, 20.0);
        assert_eq!(outside_in_lake_blend, None);

        let first = lakes::big_globe_lake_surface_clay_depth_m(&parameters, lake, 0, 0, 16.0)
            .expect("full in-lake blend must select the mud/clay surface");
        let second = lakes::big_globe_lake_surface_clay_depth_m(&parameters, lake, 0, 0, 16.0)
            .expect("same absolute column must repeat the same source random values");
        assert_eq!(first, second);
        assert!((3.0..=7.0).contains(&first));

        assert_eq!(
            lakes::big_globe_lake_surface_clay_depth_m(&parameters, lake, 65, 0, 16.0),
            None,
            "the secondary surface does not extend beyond the lake radius"
        );
    }

    #[test]
    fn lake_piece_preserves_the_source_basin_bank_and_waterline_profile() {
        let lake = BigGlobeLakePlacement {
            start_chunk: [0, 0],
            center_x: 0.0,
            center_z: 0.0,
            surface_reference_y: 20.0,
            horizontal_radius: 64.0,
            vertical_depth: 12.0,
            radial_seed: 0xA55A_2512,
            body_id: WaterBodyId(42),
        };

        assert_eq!(lake.water_surface_y(), 16.0);
        assert!((lake.apply_height(10.0, 0.0, 0.0) - 8.0).abs() < 1.0e-9);
        assert!((lake.apply_height(10.0, 72.0, 0.0) - 15.0).abs() < 1.0e-9);
        assert!((lake.apply_height(10.0, 80.01, 0.0) - 10.0).abs() < 1.0e-9);
        assert!((lake.water_depth(8.0, 0.0, 0.0).unwrap() - 8.0).abs() < 1.0e-6);
        assert!(lake.water_depth(8.0, 64.0, 0.0).is_none());
        assert!(lake.water_depth(8.0, 72.0, 0.0).is_none());
    }

    #[test]
    fn source_structure_region_and_lake_candidate_are_deterministic() {
        let parameters = flat_parameters(916);
        let first = big_globe_lake_for_region(&parameters, 0, 0).unwrap();
        let second = big_globe_lake_for_region(&parameters, 0, 0).unwrap();

        assert_eq!(first, second);
        assert_eq!(first.start_chunk, [1, 0]);
        assert!(
            (BIG_GLOBE_LAKE_RADIUS_MIN_M..=BIG_GLOBE_LAKE_RADIUS_MAX_M)
                .contains(&first.horizontal_radius)
        );
        assert!((first.center_x - 30.484_521_282_108_478).abs() < 1.0e-12);
        assert!((first.center_z - 7.295_613_650_130_477).abs() < 1.0e-12);
        assert!((first.horizontal_radius - 46.586_634_259_369_31).abs() < 1.0e-12);
        assert!((first.vertical_depth - 4.805_494_463_414_016).abs() < 1.0e-12);
        assert!(!first.body_id.is_none());
    }

    #[test]
    fn generated_chunk_contains_deterministic_lake_water_from_the_same_terrain_worker() {
        let parameters = flat_parameters(916);
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let first = generate_chunk([0, 0], parameters.clone(), grid).unwrap();
        let second = generate_chunk([0, 0], parameters, grid).unwrap();

        assert_eq!(first.heights, second.heights);
        assert_eq!(first.water, second.water);
        assert_eq!(first.lake_clay_depths_m, second.lake_clay_depths_m);
        assert_eq!(first.lake_surface_features, second.lake_surface_features);
        assert!(
            !first.lake_surface_features.is_empty(),
            "the source-aligned lake chunk should emit at least one deterministic surface feature attempt"
        );
        assert!(
            first
                .lake_surface_features
                .iter()
                .any(|feature| feature.water_adjacent),
            "the generated source-aligned lake fixture should include at least one sugar-cane attempt with valid cardinal water adjacency"
        );
        assert!(first.lake_clay_depths_m.iter().any(|depth| *depth > 0.0));
        assert!(
            first
                .lake_clay_depths_m
                .iter()
                .all(|depth| { *depth == 0.0 || (3.0..=7.0).contains(depth) })
        );
        first.water.validate().unwrap();
        assert!(
            first
                .water
                .kinds
                .iter()
                .any(|kind| *kind == WaterBodyKind::Lake)
        );
        assert!(
            first
                .water
                .total_volume_m3(grid.cell_size_world_units())
                .unwrap()
                > 0.0
        );
    }

    #[test]
    fn sea_level_water_is_generated_as_one_deterministic_ocean_body() {
        let mut parameters = flat_parameters(916);
        parameters.base_height_m = -2.0;
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let first = generate_chunk([2, 2], parameters.clone(), grid).unwrap();
        let second = generate_chunk([2, 2], parameters, grid).unwrap();

        assert_eq!(first.water, second.water);
        first.water.validate().unwrap();
        assert!(
            first
                .water
                .kinds
                .iter()
                .all(|kind| *kind == WaterBodyKind::Ocean)
        );
        assert!(
            first
                .water
                .body_ids
                .iter()
                .all(|id| *id == first.water.body_ids[0])
        );
        assert!(!first.water.body_ids[0].is_none());
        assert!(
            first
                .water
                .surface_height_m
                .iter()
                .all(|height| *height == BIG_GLOBE_SEA_LEVEL_M)
        );
        assert!(
            first
                .water
                .depth_m
                .iter()
                .all(|depth| (*depth - 2.0).abs() < 1.0e-6)
        );
        assert!(
            (first
                .water
                .total_volume_m3(grid.cell_size_world_units())
                .unwrap()
                - 32768.0)
                .abs()
                < 1.0e-6
        );
    }

    #[test]
    fn lake_water_identity_and_surface_are_continuous_across_chunk_boundaries() {
        let parameters = flat_parameters(916);
        let lake = big_globe_lake_for_region(&parameters, 0, 0)
            .expect("fixture region should place a water lake");
        // Place the test grid's chunk boundary through the lake centre. At 1 m cells,
        // chunks are 128 m wide, not the former 32 m, so the boundary must move too.
        let grid_origin = DVec3::new(lake.center_x - 128.0, 0.0, lake.center_z - 20.5);
        let grid = GridSpec::new(1.0, grid_origin).unwrap();

        // Generate in reverse spatial order to ensure lake identity is absolute-coordinate
        // based rather than tied to the first chunk requested by the streaming worker.
        let right = generate_chunk([1, 0], parameters.clone(), grid).unwrap();
        let left = generate_chunk([0, 0], parameters, grid).unwrap();
        let right_again = generate_chunk([1, 0], flat_parameters(916), grid).unwrap();
        assert_eq!(right.water, right_again.water);

        let left_edge = WaterChunkData::index(127, 20).unwrap();
        let right_edge = WaterChunkData::index(0, 20).unwrap();
        assert_eq!(left.water.kinds[left_edge], WaterBodyKind::Lake);
        assert_eq!(right.water.kinds[right_edge], WaterBodyKind::Lake);
        assert_eq!(
            left.water.body_ids[left_edge],
            right.water.body_ids[right_edge]
        );
        assert_eq!(
            left.water.surface_height_m[left_edge],
            right.water.surface_height_m[right_edge]
        );
    }

    #[test]
    fn waterfall_nested_feature_random_order_matches_big_globe_3120() {
        // The outer occasional_waterfall script consumes nextDouble for its 1/96 gate
        // before placeFeature invokes the nested waterfall's random eight-way symmetry.
        // Seed 196 is a regression fixture: chance=0.00424739..., symmetry=FLIP_0 (4).
        let mut checked_blocks = 0;
        let sources =
            big_globe_waterfall_sources_for_column(196, 10, 20, 30, [0, 0], true, |_, _, _| {
                checked_blocks += 1;
                true
            });

        assert_eq!(checked_blocks, 100);
        assert_eq!(
            sources.iter().map(|source| source.cell).collect::<Vec<_>>(),
            vec![
                [9, 20],
                [9, 21],
                [8, 19],
                [8, 20],
                [7, 19],
                [7, 20],
                [7, 21]
            ]
        );
        assert!(
            sources
                .iter()
                .all(|source| source.body_id == WaterBodyId(196))
        );
        assert!(sources.iter().all(|source| source.surface_height_m == 31.0));
        assert!(
            sources
                .iter()
                .all(|source| source.flow_direction_xz == [-1, 0])
        );
        assert!(sources.iter().all(|source| source.symmetry == 4));

        let repeated =
            big_globe_waterfall_sources_for_column(196, 10, 20, 30, [0, 0], true, |_, _, _| true);
        assert_eq!(sources, repeated);
    }

    #[test]
    fn waterfall_source_cells_are_owned_once_across_adjacent_chunks() {
        let left =
            big_globe_waterfall_sources_for_column(196, 130, 20, 30, [0, 0], true, |_, _, _| true);
        let right =
            big_globe_waterfall_sources_for_column(196, 130, 20, 30, [128, 0], true, |_, _, _| {
                true
            });

        assert!(left.iter().all(|source| source.cell[0] < 128));
        assert!(right.iter().all(|source| source.cell[0] >= 128));
        let mut combined = left
            .iter()
            .chain(&right)
            .map(|source| source.cell)
            .collect::<Vec<_>>();
        combined.sort_unstable();
        assert_eq!(
            combined,
            vec![
                [127, 19],
                [127, 20],
                [127, 21],
                [128, 19],
                [128, 20],
                [129, 20],
                [129, 21],
            ]
        );
    }

    #[test]
    fn waterfall_source_bounds_emit_one_cell_neighbor_render_halo() {
        let sources = big_globe_waterfall_sources_for_column_bounds(
            196,
            130,
            20,
            30,
            [-1, 0],
            [129, 128],
            true,
            |_, _, _| true,
        );
        let mut cells = sources.iter().map(|source| source.cell).collect::<Vec<_>>();
        cells.sort_unstable();
        assert_eq!(
            cells,
            vec![[127, 19], [127, 20], [127, 21], [128, 19], [128, 20]]
        );
    }

    #[test]
    fn waterfall_script_short_circuits_the_outer_chance_air_and_replaceability_gates() {
        assert!(!is_waterfall_source_block_replaceable(-1, None));
        assert!(!is_waterfall_source_block_replaceable(15, Some(16.0)));
        assert!(is_waterfall_source_block_replaceable(16, Some(16.0)));
        assert!(is_waterfall_source_block_replaceable(0, None));

        assert!(
            big_globe_waterfall_sources_for_column(0, 10, 20, 30, [0, 0], true, |_, _, _| panic!(
                "failed 1/96 chance must not inspect blocks"
            ),)
            .is_empty()
        );

        assert!(
            big_globe_waterfall_sources_for_column(
                196,
                10,
                20,
                30,
                [0, 0],
                false,
                |_, _, _| panic!("non-air origin must not invoke the nested feature"),
            )
            .is_empty()
        );

        let mut inspected = 0;
        let sources =
            big_globe_waterfall_sources_for_column(196, 10, 20, 30, [0, 0], true, |_, _, _| {
                inspected += 1;
                inspected < 2
            });
        assert!(sources.is_empty());
        assert_eq!(inspected, 2);
    }

    #[test]
    fn waterfall_sources_populate_one_surface_column_and_keep_all_solver_records() {
        let mut water = WaterChunkData::empty_for_terrain(
            [0, 0],
            vec![8.0; super::super::water::WATER_CHUNK_CELL_COUNT],
        )
        .unwrap();
        let lake_index = WaterChunkData::index(3, 2).unwrap();
        water.body_ids[lake_index] = WaterBodyId(77);
        water.kinds[lake_index] = WaterBodyKind::Lake;
        water.coverage[lake_index] = 1.0;
        water.surface_height_m[lake_index] = 12.0;
        water.depth_m[lake_index] = 4.0;

        let source = |cell, surface_height_m, body_id, flow_direction_xz| WaterfallSourceCell {
            cell,
            surface_height_m,
            body_id: WaterBodyId(body_id),
            flow_direction_xz,
            symmetry: 0,
        };
        let sources = vec![
            source([1, 2], 10.0, 42, [1, 0]),
            source([1, 2], 12.0, 43, [0, 1]),
            source([2, 2], 8.0, 44, [1, 0]),
            source([3, 2], 13.0, 46, [0, -1]),
            source([128, 0], 12.0, 45, [1, 0]),
        ];

        let accepted = apply_waterfall_sources(&mut water, sources);
        water.validate().unwrap();
        assert_eq!(
            accepted.len(),
            3,
            "all three valid source blocks stay available to the solver"
        );

        let index = WaterChunkData::index(1, 2).unwrap();
        assert_eq!(water.kinds[index], WaterBodyKind::Waterfall);
        assert_eq!(water.body_ids[index], WaterBodyId(43));
        assert_eq!(water.coverage[index], 1.0);
        assert_eq!(water.bed_height_m[index], 11.0);
        assert_eq!(water.surface_height_m[index], 12.0);
        assert_eq!(water.depth_m[index], 1.0);
        let second_source_index = WaterChunkData::index(2, 2).unwrap();
        assert_eq!(water.bed_height_m[second_source_index], 7.0);
        assert_eq!(water.surface_height_m[second_source_index], 8.0);
        assert_eq!(water.depth_m[second_source_index], 1.0);
        assert_eq!(
            water.total_volume_m3(1.0).unwrap(),
            6.0,
            "the two 1 m³ source blocks plus the preserved 4 m³ lake column remain accounted"
        );
        assert_eq!(accepted[0].flow_direction_xz, [1, 0]);
        assert_eq!(accepted[1].flow_direction_xz, [0, 1]);
        assert_eq!(water.kinds[lake_index], WaterBodyKind::Lake);
        assert_eq!(water.body_ids[lake_index], WaterBodyId(77));
        assert_eq!(water.surface_height_m[lake_index], 12.0);
    }

    #[test]
    fn lake_sugar_cane_nested_feature_uses_the_shared_source_permuter_stream() {
        // The lake-surface wrapper performs nextBoolean(1/16), then placeFeature passes
        // the same Permuter through MojangPermuter into sugar_cane.json's nextInt(1, 5).
        assert_eq!(big_globe_lake_sugar_cane_height(0), None);
        assert_eq!(big_globe_lake_sugar_cane_height(10), Some(3));
        assert_eq!(big_globe_lake_sugar_cane_height(10), Some(3));
    }

    #[test]
    fn lake_sugar_cane_placement_requires_adjacent_source_water() {
        let parameters = flat_parameters(0);
        let lake = BigGlobeLakePlacement {
            start_chunk: [0, 0],
            center_x: 32.0,
            center_z: 32.0,
            surface_reference_y: 24.0,
            horizontal_radius: 64.0,
            vertical_depth: 16.0,
            radial_seed: 0xA55A_2512,
            body_id: WaterBodyId(42),
        };
        assert!(
            source_sugar_cane_has_adjacent_water(&parameters, &[lake], 32, 32, 20),
            "a sufficiently deep source lake must satisfy the vanilla sugar-cane water adjacency test"
        );

        let dry_lake = BigGlobeLakePlacement {
            vertical_depth: 4.0,
            surface_reference_y: 20.0,
            horizontal_radius: 32.0,
            ..lake
        };
        assert!(
            !source_sugar_cane_has_adjacent_water(&parameters, &[dry_lake], 32, 32, 16),
            "mud support and a random attempt are not sufficient when no adjacent water exists"
        );
    }

    #[test]
    fn lake_sugar_cane_attempts_are_owned_by_the_chunk_and_require_mud_at_the_waterline() {
        let parameters = flat_parameters(0);
        let lake = BigGlobeLakePlacement {
            start_chunk: [0, 0],
            center_x: 32.0,
            center_z: 32.0,
            surface_reference_y: 20.0,
            horizontal_radius: 32.0,
            vertical_depth: 4.0,
            radial_seed: 0xA55A_2512,
            body_id: WaterBodyId(42),
        };
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let water = WaterChunkData::empty_for_terrain(
            [0, 0],
            vec![16.0; super::super::water::WATER_CHUNK_CELL_COUNT],
        )
        .unwrap();
        let mud = vec![1.0; super::super::water::WATER_CHUNK_CELL_COUNT];

        let first =
            generate_lake_surface_features(&parameters, grid, [0, 0], &[lake], &water, &mud);
        let second =
            generate_lake_surface_features(&parameters, grid, [0, 0], &[lake], &water, &mud);
        assert_eq!(first, second);
        assert!(!first.is_empty());
        assert!(
            first
                .iter()
                .any(|feature| { feature.cell == [32, 4] && feature.requested_height == 4 }),
            "world seed 0 / source column (32, 4) must match Big Globe's Identifier hash and nested RNG fixture"
        );
        assert!(first.iter().all(|feature| {
            feature.kind == LakeSurfaceFeatureKind::SugarCane
                && feature.surface_y == 16
                && feature.body_id == WaterBodyId(42)
                && (1..=4).contains(&feature.requested_height)
                && (feature.cell[0] - lake.center_x as i64).pow(2)
                    + (feature.cell[1] - lake.center_z as i64).pow(2)
                    < 32_i64.pow(2)
        }));

        let no_mud = vec![0.0; super::super::water::WATER_CHUNK_CELL_COUNT];
        assert!(
            generate_lake_surface_features(&parameters, grid, [0, 0], &[lake], &water, &no_mud)
                .is_empty()
        );

        let offset_grid = GridSpec::new(1.0, DVec3::new(0.5, 0.0, 0.0)).unwrap();
        assert!(
            generate_lake_surface_features(&parameters, offset_grid, [0, 0], &[lake], &water, &mud)
                .is_empty(),
            "source block-column features require an integer-aligned 1 m lattice"
        );
    }

    #[test]
    fn non_flat_chunk_generation_attaches_deterministic_waterfall_source_records() {
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let mut parameters = flat_parameters(0);
        parameters.height_amplitude_m = 52.0;
        parameters.cliff_strength = 1.0;
        parameters.erosion_strength = 1.0;

        let first = generate_chunk([0, 0], parameters.clone(), grid).unwrap();
        let second = generate_chunk([0, 0], parameters, grid).unwrap();
        assert_eq!(first.waterfall_sources, second.waterfall_sources);
        assert_eq!(first.waterfall_mesh_halo, second.waterfall_mesh_halo);
        assert_eq!(first.water, second.water);
        assert_eq!(first.waterfall_sources.len(), 16);
        assert!(first.waterfall_mesh_halo.iter().all(|source| {
            source.cell[0] == -1
                || source.cell[0] == CHUNK_CELLS
                || source.cell[1] == -1
                || source.cell[1] == CHUNK_CELLS
        }));

        for source in &first.waterfall_sources {
            let local_x = (source.cell[0] - first.water.start_cell[0]) as usize;
            let local_z = (source.cell[1] - first.water.start_cell[1]) as usize;
            let index = WaterChunkData::index(local_x, local_z).unwrap();
            assert_eq!(first.water.kinds[index], WaterBodyKind::Waterfall);
            assert_eq!(first.water.body_ids[index], source.body_id);
        }
    }

    #[test]
    fn lake_ice_depth_uses_source_rounding_for_both_random_branches() {
        assert_eq!(big_globe_lake_ice_depth(0, 0.25), Some(0));
        assert_eq!(big_globe_lake_ice_depth(0, 0.5), Some(1));
        assert_eq!(big_globe_lake_ice_depth(0, 1.0), Some(1));
        assert_eq!(big_globe_lake_ice_depth(0, 2.0), Some(2));
        assert_eq!(big_globe_lake_ice_depth(0, 3.0), Some(3));
        assert_eq!(big_globe_lake_ice_depth(0, 8.0), Some(7));
        assert_eq!(big_globe_lake_ice_depth(0, 16.0), Some(14));
        assert_eq!(big_globe_lake_ice_depth(0, 0.0), None);
        assert_eq!(big_globe_lake_ice_depth(0, f64::NAN), None);
    }

    #[test]
    fn ice_replacement_stops_at_the_first_non_water_block() {
        let mut visited = Vec::new();
        let replaced = big_globe_ice_replacement_depth(6, |depth| {
            visited.push(depth);
            depth <= 2
        });
        assert_eq!(replaced, 2);
        assert_eq!(visited, [1, 2, 3]);

        let mut no_water_visited = Vec::new();
        assert_eq!(
            big_globe_ice_replacement_depth(4, |depth| {
                no_water_visited.push(depth);
                false
            }),
            0
        );
        assert_eq!(no_water_visited, [1]);
    }

    #[test]
    fn ice_runs_before_lily_and_replacement_suppresses_the_water_below_gate() {
        let lily_seed = 120;
        assert!(big_globe_lake_lily_pad_selected(lily_seed, true));
        let ice_depth = big_globe_lake_ice_depth(0, 3.0).unwrap();
        let replaced = big_globe_ice_replacement_depth(ice_depth, |depth| depth == 1);
        assert_eq!(replaced, 1);
        assert!(
            !big_globe_lake_lily_pad_selected(lily_seed, replaced == 0),
            "the lily script must see the ice-mutated block state below its origin"
        );
    }

    #[test]
    fn source_lake_feature_identifier_hashes_match_the_configured_feature_tag() {
        assert_eq!(BIG_GLOBE_LAKE_ICE_FEATURE_ID_HASH, 479_570_157);
        assert_eq!(BIG_GLOBE_LAKE_LILY_PAD_FEATURE_ID_HASH, 408_954_268);
        assert_eq!(BIG_GLOBE_LAKE_SUGAR_CANE_FEATURE_ID_HASH, -327_731_235);
    }

    #[test]
    fn source_field_samples_are_identical_across_adjacent_chunk_boundaries() {
        let settings = big_globe_fields::tests::source_fixture_settings();
        let mut parameters = flat_parameters(12_345);
        parameters.big_globe_fields = Some(Cow::Owned(settings.clone()));
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();

        let left = sample_big_globe_fields(&parameters, grid, [0, 0]).unwrap();
        let right = sample_big_globe_fields(&parameters, grid, [128, 0]).unwrap();
        let index_left = 49 * FACE_EDGE + 127;
        let index_right = 49 * FACE_EDGE;
        let direct_left = big_globe_fields::sample(&settings, 12_345, 127, 49);
        let direct_right = big_globe_fields::sample(&settings, 12_345, 128, 49);
        assert_eq!(left[index_left], Some(direct_left));
        assert_eq!(right[index_right], Some(direct_right));
        assert_ne!(left[index_left], right[index_right]);
    }

    #[test]
    fn source_field_and_feature_chunk_generation_is_deterministic() {
        let mut parameters = flat_parameters(12_345);
        parameters.biomes = Cow::Owned(vec![TerrainBiomeDefinition {
            id: "fixture".to_owned(),
            priority: 1,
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
        }]);
        parameters.big_globe_fields = Some(Cow::Owned(
            big_globe_fields::tests::source_fixture_settings(),
        ));
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let first = generate_chunk([0, 0], parameters.clone(), grid).unwrap();
        let second = generate_chunk([0, 0], parameters, grid).unwrap();
        assert_eq!(first.big_globe_fields, second.big_globe_fields);
        assert_eq!(first.lake_ice, second.lake_ice);
        assert_eq!(first.lake_lily_pads, second.lake_lily_pads);
        assert_eq!(first.water, second.water);
    }

    #[test]
    fn lake_ice_uses_snow_chance_then_suppresses_lily_without_mutating_water_volume() {
        let parameters = flat_parameters(0);
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let lake = BigGlobeLakePlacement {
            start_chunk: [0, 0],
            center_x: 32.0,
            center_z: 32.0,
            surface_reference_y: 24.0,
            horizontal_radius: 32.0,
            vertical_depth: 4.0,
            radial_seed: 0xA55A_2512,
            body_id: WaterBodyId(77),
        };
        let mut water = WaterChunkData::empty_for_terrain(
            [0, 0],
            vec![16.0; super::super::water::WATER_CHUNK_CELL_COUNT],
        )
        .unwrap();
        let target = WaterChunkData::index(32, 32).unwrap();
        water.coverage[target] = 1.0;
        water.kinds[target] = WaterBodyKind::Lake;
        water.body_ids[target] = lake.body_id;
        water.surface_height_m[target] = 20.0;
        water.depth_m[target] = 4.0;
        let water_before = water.clone();

        let mut fields = vec![None; FACE_EDGE * FACE_EDGE];
        fields[target] = Some(big_globe_fields::BigGlobeFieldSample {
            snow_chance: 3.0,
            ..Default::default()
        });
        let (ice, pads) = generate_lake_ice_and_lily_features(
            &parameters,
            grid,
            [0, 0],
            &[lake],
            &water,
            &fields,
        );
        assert_eq!(
            ice,
            [LakeIceColumn {
                cell: [32, 32],
                surface_y: 20,
                body_id: lake.body_id,
                requested_depth: 3,
                replaced_water_blocks: 3,
            }]
        );
        assert!(
            pads.is_empty(),
            "ice replaces the block required by the lily water-below gate"
        );
        assert_eq!(
            water, water_before,
            "render-only ice must not mutate continuous water volume"
        );

        fields[target] = Some(big_globe_fields::BigGlobeFieldSample {
            snow_chance: -2.0,
            ..Default::default()
        });
        // World seed 131 gives this absolute lake column a source-correct lily-pad selector
        // success. Keep the water/support fixture fixed while exercising the independent seed.
        let no_snow_parameters = flat_parameters(131);
        let (ice_without_snow, lily_without_ice) = generate_lake_ice_and_lily_features(
            &no_snow_parameters,
            grid,
            [0, 0],
            &[lake],
            &water,
            &fields,
        );
        assert!(ice_without_snow.is_empty());
        assert_eq!(
            lily_without_ice,
            [LakeLilyPadAttempt {
                cell: [32, 32],
                surface_y: 20,
                body_id: lake.body_id,
            }]
        );
        assert_eq!(water, water_before);
    }
}
