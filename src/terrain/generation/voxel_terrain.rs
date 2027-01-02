use std::{
    collections::{BTreeMap, HashMap},
    time::Instant,
};

use bevy::tasks::AsyncComputeTaskPool;

use crate::{
    grid::GridSpec,
    voxel::{
        BlockStateKey, BlockStateRegistry, DimensionBounds, SECTION_EDGE, SECTION_VOLUME,
        SOURCE_CHUNK_EDGE, VoxelChunk, VoxelChunkRegion, VoxelRegionEditSnapshot, VoxelSection,
    },
};

use super::{bigglobe_bedrock, CHUNK_CELLS, TerrainChunkData, TerrainParameters};

const REGION_EDGE_BLOCKS: i64 = CHUNK_CELLS;
const SOURCE_CHUNKS_PER_REGION: i64 = REGION_EDGE_BLOCKS / SOURCE_CHUNK_EDGE;
const CAVE_SEED_SALT: u64 = 0xA076_1D64_78BD_642F;
const OVERHANG_SEED_SALT: u64 = 0xE703_7ED1_A0B4_28DB;

type NoiseLatticeKey = (u64, i64, i64, i64);

#[derive(Default)]
struct NoiseLatticeCache {
    values: HashMap<NoiseLatticeKey, f64>,
}

impl NoiseLatticeCache {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            values: HashMap::with_capacity(capacity),
        }
    }

    #[inline]
    fn sample(&mut self, seed: u64, x: i64, y: i64, z: i64) -> f64 {
        *self
            .values
            .entry((seed, x, y, z))
            .or_insert_with(|| lattice_value(seed, x, y, z))
    }
}

/// Generate a complete 128 m streamed region from a 3D density field.
///
/// The 64 source chunks own every generated cell. A one-source-chunk ring is attached as
/// read-only culling context so the mesher can remove shared faces across region boundaries
/// without duplicating collision ownership.
pub(super) fn generate_chunk(
    coord: [i64; 2],
    parameters: TerrainParameters<'_>,
    grid: GridSpec,
    registry: &BlockStateRegistry,
) -> Result<TerrainChunkData, String> {
    let generation_started = Instant::now();
    let dimension = parameters.dimension_bounds;
    dimension.validate()?;
    let origin = grid.origin_absolute_world_units();
    let origin_x = exact_integral_origin(origin.x, "X")?;
    let origin_z = exact_integral_origin(origin.z, "Z")?;
    let start_cell_x = coord[0]
        .checked_mul(CHUNK_CELLS)
        .ok_or_else(|| "voxel terrain region X coordinate overflowed".to_owned())?;
    let start_cell_z = coord[1]
        .checked_mul(CHUNK_CELLS)
        .ok_or_else(|| "voxel terrain region Z coordinate overflowed".to_owned())?;
    let absolute_start_x = origin_x
        .checked_add(start_cell_x)
        .ok_or_else(|| "absolute voxel terrain X origin overflowed".to_owned())?;
    let absolute_start_z = origin_z
        .checked_add(start_cell_z)
        .ok_or_else(|| "absolute voxel terrain Z origin overflowed".to_owned())?;

    if absolute_start_x.rem_euclid(REGION_EDGE_BLOCKS) != 0
        || absolute_start_z.rem_euclid(REGION_EDGE_BLOCKS) != 0
    {
        return Err(format!(
            "voxel terrain region origin [{absolute_start_x}, {absolute_start_z}] is not 128-block aligned"
        ));
    }

    let settings = parameters.voxel_terrain.as_ref();
    // Terrain settings select a block type; the production catalogue owns its complete
    // canonical state domain. Resolve omitted properties to catalogue defaults before any
    // section is built so worker output is immediately valid for owner/render/collision use.
    let block_state = registry
        .canonicalize(&BlockStateKey::simple(&settings.block_id)?)
        .map_err(|error| {
            format!(
                "VoxelTerrain block '{}' has no canonical catalogue state: {error}",
                settings.block_id
            )
        })?;
    // Big Globe's Overworld bedrock decorator is source-defined, but it is only active
    // when the canonical runtime registry has admitted a static, unbreakable Bedrock state.
    // Unresolved catalogue fallbacks are deliberately not treated as that source state.
    let bedrock_state = bigglobe_bedrock::source_state_if_admitted(registry)?;
    let terrain_coord = [
        absolute_start_x.div_euclid(REGION_EDGE_BLOCKS),
        absolute_start_z.div_euclid(REGION_EDGE_BLOCKS),
    ];
    let source_origin = [
        absolute_start_x.div_euclid(SOURCE_CHUNK_EDGE),
        absolute_start_z.div_euclid(SOURCE_CHUNK_EDGE),
    ];

    let mut boundary_chunks = Vec::with_capacity(32);
    let halo_max_x = source_origin[0] + SOURCE_CHUNKS_PER_REGION;
    let halo_max_z = source_origin[1] + SOURCE_CHUNKS_PER_REGION;

    let owned_started = Instant::now();
    let owned_chunk_coords = (source_origin[1]..halo_max_z)
        .flat_map(|chunk_z| (source_origin[0]..halo_max_x).map(move |chunk_x| [chunk_x, chunk_z]))
        .collect::<Vec<_>>();

    // Source chunks are independent immutable jobs. Run them on Bevy's existing bounded
    // async-compute pool, not on newly-created OS threads and never from Bevy Update.
    // Scope completion is local to this background region worker; it cooperatively drives
    // the shared pool and keeps the region's canonical ownership/assembly boundary intact.
    let generated_chunks = AsyncComputeTaskPool::get().scope(|scope| {
        for chunk_coord in owned_chunk_coords.iter().copied() {
            let settings = settings;
            let block_state = &block_state;
            let bedrock_state = bedrock_state.as_ref();
            scope.spawn(async move {
                generate_source_chunk(
                    chunk_coord,
                    settings,
                    dimension,
                    block_state,
                    bedrock_state,
                )
            });
        }
    });
    let mut owned_chunks = generated_chunks
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    owned_chunks.sort_unstable_by_key(|chunk| chunk.chunk_coord);
    let owned_elapsed = owned_started.elapsed();

    // Face culling only ever queries the immediately adjacent row/column beyond the
    // owned 8×8 region. Generate those 32 edge chunks as one-column occupancy masks;
    // diagonal corner chunks cannot be queried by a face-neighbour lookup.
    let boundary_started = Instant::now();
    for offset in 0..SOURCE_CHUNKS_PER_REGION {
        let x = source_origin[0] + offset;
        let z = source_origin[1] + offset;
        boundary_chunks.push(generate_boundary_source_chunk(
            [x, source_origin[1] - 1],
            settings,
            dimension,
            &block_state,
            BoundaryEdge::MaxZ,
            bedrock_state.as_ref(),
        )?);
        boundary_chunks.push(generate_boundary_source_chunk(
            [x, halo_max_z],
            settings,
            dimension,
            &block_state,
            BoundaryEdge::MinZ,
            bedrock_state.as_ref(),
        )?);
        boundary_chunks.push(generate_boundary_source_chunk(
            [source_origin[0] - 1, z],
            settings,
            dimension,
            &block_state,
            BoundaryEdge::MaxX,
            bedrock_state.as_ref(),
        )?);
        boundary_chunks.push(generate_boundary_source_chunk(
            [halo_max_x, z],
            settings,
            dimension,
            &block_state,
            BoundaryEdge::MinX,
            bedrock_state.as_ref(),
        )?);
    }

    let boundary_elapsed = boundary_started.elapsed();

    // with_boundary_chunks performs the final aggregate validation, including all 64 owned
    // chunks and the read-only halo. Avoid a redundant second full-region validation pass.
    let assembly_started = Instant::now();
    let region = VoxelChunkRegion::new(terrain_coord, source_origin, owned_chunks)?
        .with_boundary_chunks(boundary_chunks)?;
    let assembly_elapsed = assembly_started.elapsed();

    bevy::log::info!(
        "[VOXEL GEN] region {:?}: owned=64 in {:.1} ms, boundary=32 sparse face chunks in {:.1} ms, region validation={:.1} ms, total={:.1} ms",
        coord,
        owned_elapsed.as_secs_f64() * 1000.0,
        boundary_elapsed.as_secs_f64() * 1000.0,
        assembly_elapsed.as_secs_f64() * 1000.0,
        generation_started.elapsed().as_secs_f64() * 1000.0
    );

    Ok(TerrainChunkData {
        coord,
        start_cell: [start_cell_x, start_cell_z],
        voxel_region: Some(region),
    })
}

/// Generates canonical base terrain and applies the immutable session-overlay snapshot before
/// returning the payload to the render/collider pipeline. The streaming owner must still recheck
/// its overlay/owner revision before installation; a dispatch snapshot alone is not a freshness
/// guarantee.
pub(super) fn generate_chunk_with_edit_snapshot(
    coord: [i64; 2],
    parameters: TerrainParameters<'_>,
    grid: GridSpec,
    registry: &BlockStateRegistry,
    edit_snapshot: VoxelRegionEditSnapshot,
) -> Result<TerrainChunkData, String> {
    let mut data = generate_chunk(coord, parameters, grid, registry)?;
    let generated_region = data
        .voxel_region
        .as_ref()
        .ok_or_else(|| format!("VoxelTerrain worker returned no canonical region for {coord:?}"))?;
    let edited_region = edit_snapshot.apply_to_region(generated_region, registry)?;
    data.voxel_region = Some(edited_region);
    Ok(data)
}

fn exact_integral_origin(value: f64, axis: &str) -> Result<i64, String> {
    if !value.is_finite()
        || (value - value.round()).abs() > 1.0e-9
        || value.abs() > (1_u64 << 52) as f64
    {
        return Err(format!(
            "voxel terrain world-grid {axis} origin must be a finite, exactly representable integer block coordinate"
        ));
    }
    Ok(value as i64)
}

#[derive(Clone, Copy)]
enum BoundaryEdge {
    MinX,
    MaxX,
    MinZ,
    MaxZ,
}

fn generate_source_chunk(
    chunk_coord: [i64; 2],
    settings: &crate::config::VoxelTerrainSettings,
    dimension: DimensionBounds,
    block: &BlockStateKey,
    bedrock: Option<&BlockStateKey>,
) -> Result<VoxelChunk, String> {
    generate_source_chunk_masked(chunk_coord, settings, dimension, block, None, bedrock)
}

fn generate_boundary_source_chunk(
    chunk_coord: [i64; 2],
    settings: &crate::config::VoxelTerrainSettings,
    dimension: DimensionBounds,
    block: &BlockStateKey,
    edge: BoundaryEdge,
    bedrock: Option<&BlockStateKey>,
) -> Result<VoxelChunk, String> {
    generate_source_chunk_masked(chunk_coord, settings, dimension, block, Some(edge), bedrock)
}

fn generate_source_chunk_masked(
    chunk_coord: [i64; 2],
    settings: &crate::config::VoxelTerrainSettings,
    dimension: DimensionBounds,
    block: &BlockStateKey,
    boundary_edge: Option<BoundaryEdge>,
    bedrock: Option<&BlockStateKey>,
) -> Result<VoxelChunk, String> {
    let mut sections = BTreeMap::<i32, VoxelSection>::new();
    let mut noise_cache = NoiseLatticeCache::with_capacity(32);
    let chunk_min_x = chunk_coord[0]
        .checked_mul(SOURCE_CHUNK_EDGE)
        .ok_or_else(|| "source chunk X coordinate overflowed".to_owned())?;
    let chunk_min_z = chunk_coord[1]
        .checked_mul(SOURCE_CHUNK_EDGE)
        .ok_or_else(|| "source chunk Z coordinate overflowed".to_owned())?;

    let (x_start, x_end, z_start, z_end) = match boundary_edge {
        None => (0_i64, 16_i64, 0_i64, 16_i64),
        Some(BoundaryEdge::MinX) => (0, 1, 0, 16),
        Some(BoundaryEdge::MaxX) => (15, 16, 0, 16),
        Some(BoundaryEdge::MinZ) => (0, 16, 0, 1),
        Some(BoundaryEdge::MaxZ) => (0, 16, 15, 16),
    };
    let mut column_tops = [0.0_f64; 16 * 16];
    let mut min_top = f64::INFINITY;
    let mut max_top = f64::NEG_INFINITY;
    for local_z in z_start..z_end {
        for local_x in x_start..x_end {
            let top = terrain_top_y(settings, chunk_min_x + local_x, chunk_min_z + local_z);
            column_tops[(local_z * 16 + local_x) as usize] = top;
            min_top = min_top.min(top);
            max_top = max_top.max(top);
        }
    }

    let bedrock_min_y = i64::from(dimension.min_y);
    let bedrock_max_y = bedrock_min_y + 16;
    // The source feature receives finalBottomHeightI - 1. This 3D VoxelTerrain adapter
    // anchors its basal 16-cell decorator band to the configured dimension lower bound.
    let bedrock_decorator_y = dimension.min_y.checked_sub(1)
        .ok_or_else(|| "Big Globe bedrock decorator Y underflowed the runtime coordinate domain".to_owned())?;

    // Reproduce the source column -> Y -> configured-feature seed chain independently per column.
    let mut bedrock_masks = [0_u16; 16 * 16];
    if bedrock.is_some() {
        for local_z in z_start..z_end {
            for local_x in x_start..x_end {
                let x = chunk_min_x + local_x;
                let z = chunk_min_z + local_z;
                bedrock_masks[(local_z * 16 + local_x) as usize] =
                    bigglobe_bedrock::source_offset_mask(
                        settings.seed,
                        x,
                        z,
                        bedrock_decorator_y,
                    )?;
            }
        }
    }

    for section_y in dimension.section_y_range() {
        let section_base = section_y
            .checked_mul(SECTION_EDGE)
            .ok_or_else(|| format!("section Y coordinate {section_y} overflows"))?;
        let section_end = section_base
            .checked_add(SECTION_EDGE)
            .ok_or_else(|| "voxel section end overflows".to_owned())?;
        if section_base >= dimension.max_y_exclusive || section_end <= dimension.min_y {
            continue;
        }

        // The source decorator can replace any of the first 16 in-dimension Y cells,
        // independent of the density field. Sections intersecting that band must therefore
        // bypass the density-only uniform-solid and implicit-air shortcuts.
        let has_bedrock_band = bedrock.is_some()
            && i64::from(section_base) < bedrock_max_y
            && i64::from(section_end) > bedrock_min_y;
        let guaranteed_solid_below =
            min_top - f64::from(settings.cave_depth_m) - settings.overhang_amplitude_m - 1.0;
        let guaranteed_air_above = max_top + settings.overhang_amplitude_m + 1.0;
        if !has_bedrock_band
            && boundary_edge.is_none()
            && section_base >= dimension.min_y
            && section_end <= dimension.max_y_exclusive
            && f64::from(section_end) <= guaranteed_solid_below
        {
            sections.insert(section_y, VoxelSection::uniform(block.clone())?);
            continue;
        }
        if !has_bedrock_band && f64::from(section_base) >= guaranteed_air_above {
            continue;
        }

        // from_states is used only for the narrow bedrock band so its source states are
        // canonicalized into the section's sorted palette in one pass. Other sections retain
        // the existing compact index-generation fast path.
        let mut bedrock_cells = has_bedrock_band
            .then(|| vec![BlockStateKey::air(); SECTION_VOLUME]);
        let mut indices = (!has_bedrock_band).then(|| vec![0_u16; SECTION_VOLUME]);
        let mut solid_count = 0_usize;
        for local_y in 0..16_i32 {
            let y = section_base + local_y;
            if !dimension.contains(y) {
                continue;
            }
            for local_z in z_start..z_end {
                for local_x in x_start..x_end {
                    let x = chunk_min_x + local_x;
                    let z = chunk_min_z + local_z;
                    let top = column_tops[(local_z * 16 + local_x) as usize];
                    let index = (local_y as usize * 16 * 16)
                        + (local_z as usize * 16)
                        + local_x as usize;
                    let offset_y = i64::from(y) - bedrock_min_y;
                    let is_bedrock = (0..16).contains(&offset_y)
                        && bedrock_masks[(local_z * 16 + local_x) as usize]
                            & (1_u16 << offset_y as u32)
                            != 0;
                    if is_bedrock {
                        bedrock_cells.as_mut().expect("bedrock band was allocated")[index] =
                            bedrock.expect("bedrock mask requires its admitted state").clone();
                        solid_count += 1;
                    } else if is_solid_cached(settings, x, y, z, top, &mut noise_cache) {
                        if let Some(cells) = bedrock_cells.as_mut() {
                            cells[index] = block.clone();
                        } else {
                            indices.as_mut().expect("density index buffer exists")[index] = 1;
                        }
                        solid_count += 1;
                    }
                }
            }
        }
        if solid_count == 0 {
            continue;
        }
        let section = if let Some(cells) = bedrock_cells {
            VoxelSection::from_states(cells)?
        } else if boundary_edge.is_none() && solid_count == SECTION_VOLUME {
            VoxelSection::uniform(block.clone())?
        } else {
            VoxelSection::from_palette_indices(
                vec![BlockStateKey::air(), block.clone()],
                indices.expect("density index buffer exists"),
            )?
        };
        sections.insert(section_y, section);
    }

    VoxelChunk::from_sections(chunk_coord, dimension, sections)
}

fn terrain_top_y(settings: &crate::config::VoxelTerrainSettings, x: i64, z: i64) -> f64 {
    let continental = value_noise_2d(
        settings.seed ^ 0xD6E8_FEB8_6659_FD93,
        x as f64 + 0.5,
        z as f64 + 0.5,
        f64::from(settings.continental_scale_m),
    );
    let regional = value_noise_2d(
        settings.seed ^ 0xA5A3_58F1_2D7B_4C69,
        x as f64 + 0.5,
        z as f64 + 0.5,
        f64::from(settings.terrain_scale_m),
    );
    let detail = value_noise_2d(
        settings.seed ^ 0x9E37_79B9_7F4A_7C15,
        x as f64 + 0.5,
        z as f64 + 0.5,
        (f64::from(settings.terrain_scale_m) * 0.25).max(8.0),
    );
    settings.base_elevation_m
        + continental * settings.continental_amplitude_m
        + regional * settings.terrain_amplitude_m
        + detail * settings.terrain_amplitude_m * 0.2
}

fn is_solid(
    settings: &crate::config::VoxelTerrainSettings,
    x: i64,
    y: i32,
    z: i64,
    top: f64,
) -> bool {
    is_solid_with_noise(settings, x, y, z, top, value_noise_3d)
}

fn is_solid_cached(
    settings: &crate::config::VoxelTerrainSettings,
    x: i64,
    y: i32,
    z: i64,
    top: f64,
    cache: &mut NoiseLatticeCache,
) -> bool {
    is_solid_with_noise(
        settings,
        x,
        y,
        z,
        top,
        |seed, sample_x, sample_y, sample_z, scale| {
            value_noise_3d_cached(seed, sample_x, sample_y, sample_z, scale, cache)
        },
    )
}

fn is_solid_with_noise(
    settings: &crate::config::VoxelTerrainSettings,
    x: i64,
    y: i32,
    z: i64,
    top: f64,
    mut sample_noise: impl FnMut(u64, f64, f64, f64, f64) -> f64,
) -> bool {
    let sample_y = f64::from(y) + 0.5;
    let depth_below_top = top - sample_y;
    let maximum_overhang = settings.overhang_amplitude_m;
    let cave_depth = f64::from(settings.cave_depth_m);

    // Most terrain samples are far inside solid rock or far above the density surface.
    // Resolve those analytically before evaluating any 3D noise. This is a strict bound because
    // value_noise_3d is constrained to [-1, 1]; cave carving cannot reach below cave_depth,
    // and overhang displacement cannot exceed maximum_overhang.
    if depth_below_top > cave_depth && depth_below_top > maximum_overhang {
        return true;
    }
    if depth_below_top < -maximum_overhang {
        return false;
    }

    if depth_below_top <= maximum_overhang {
        let sample_x = x as f64 + 0.5;
        let sample_z = z as f64 + 0.5;
        let overhang = maximum_overhang
            * sample_noise(
                settings.seed ^ OVERHANG_SEED_SALT,
                sample_x,
                sample_y,
                sample_z,
                f64::from(settings.overhang_scale_m),
            );
        if depth_below_top + overhang <= 0.0 {
            return false;
        }
    }

    if (3.0..=cave_depth).contains(&depth_below_top) {
        let sample_x = x as f64 + 0.5;
        let sample_z = z as f64 + 0.5;
        if sample_noise(
            settings.seed ^ CAVE_SEED_SALT,
            sample_x,
            sample_y,
            sample_z,
            f64::from(settings.cave_scale_m),
        ) > settings.cave_threshold
        {
            return false;
        }
    }
    true
}

fn value_noise_2d(seed: u64, x: f64, z: f64, scale: f64) -> f64 {
    let sx = x / scale;
    let sz = z / scale;
    let ix = sx.floor() as i64;
    let iz = sz.floor() as i64;
    let tx = fade(sx - sx.floor());
    let tz = fade(sz - sz.floor());
    let a = lattice_value(seed, ix, 0, iz);
    let b = lattice_value(seed, ix + 1, 0, iz);
    let c = lattice_value(seed, ix, 0, iz + 1);
    let d = lattice_value(seed, ix + 1, 0, iz + 1);
    lerp(lerp(a, b, tx), lerp(c, d, tx), tz)
}

fn value_noise_3d(seed: u64, x: f64, y: f64, z: f64, scale: f64) -> f64 {
    let sx = x / scale;
    let sy = y / scale;
    let sz = z / scale;
    let ix = sx.floor() as i64;
    let iy = sy.floor() as i64;
    let iz = sz.floor() as i64;
    let tx = fade(sx - sx.floor());
    let ty = fade(sy - sy.floor());
    let tz = fade(sz - sz.floor());
    let mut planes = [[0.0; 2]; 2];
    for dz in 0..2_i64 {
        for dy in 0..2_i64 {
            let a = lattice_value(seed, ix, iy + dy, iz + dz);
            let b = lattice_value(seed, ix + 1, iy + dy, iz + dz);
            planes[dz as usize][dy as usize] = lerp(a, b, tx);
        }
    }
    let near = lerp(planes[0][0], planes[0][1], ty);
    let far = lerp(planes[1][0], planes[1][1], ty);
    lerp(near, far, tz)
}

#[inline]
fn value_noise_3d_cached(
    seed: u64,
    x: f64,
    y: f64,
    z: f64,
    scale: f64,
    cache: &mut NoiseLatticeCache,
) -> f64 {
    let sx = x / scale;
    let sy = y / scale;
    let sz = z / scale;
    let ix = sx.floor() as i64;
    let iy = sy.floor() as i64;
    let iz = sz.floor() as i64;
    let tx = fade(sx - sx.floor());
    let ty = fade(sy - sy.floor());
    let tz = fade(sz - sz.floor());
    let mut planes = [[0.0; 2]; 2];
    for dz in 0..2_i64 {
        for dy in 0..2_i64 {
            let a = cache.sample(seed, ix, iy + dy, iz + dz);
            let b = cache.sample(seed, ix + 1, iy + dy, iz + dz);
            planes[dz as usize][dy as usize] = lerp(a, b, tx);
        }
    }
    let near = lerp(planes[0][0], planes[0][1], ty);
    let far = lerp(planes[1][0], planes[1][1], ty);
    lerp(near, far, tz)
}

fn lattice_value(seed: u64, x: i64, y: i64, z: i64) -> f64 {
    let mut value = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B1_85EB_CA87)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (z as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^= value >> 31;
    let unit = (value >> 11) as f64 / ((1_u64 << 53) as f64);
    unit * 2.0 - 1.0
}

fn fade(value: f64) -> f64 {
    value * value * value * (value * (value * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f64, b: f64, amount: f64) -> f64 {
    a + (b - a) * amount
}

#[cfg(test)]
mod tests {
    use super::{
        CAVE_SEED_SALT, NoiseLatticeCache, is_solid, is_solid_cached, terrain_top_y,
        value_noise_3d, value_noise_3d_cached,
    };
    use crate::config::VoxelTerrainSettings;

    fn settings() -> VoxelTerrainSettings {
        VoxelTerrainSettings {
            seed: 0x25124,
            base_elevation_m: 72.0,
            continental_scale_m: 4096,
            continental_amplitude_m: 22.0,
            terrain_scale_m: 384,
            terrain_amplitude_m: 24.0,
            overhang_scale_m: 96,
            overhang_amplitude_m: 18.0,
            cave_scale_m: 36,
            cave_threshold: 0.72,
            cave_depth_m: 72,
            block_id: "minecraft:granite".to_owned(),
        }
    }

    #[test]
    fn density_is_deterministic_and_uses_all_three_dimensions() {
        let settings = settings();
        let top = terrain_top_y(&settings, -31, 65);
        let first = is_solid(&settings, -31, 65, 65, top);
        let repeated = is_solid(&settings, -31, 65, 65, top);
        assert_eq!(first, repeated);

        let a = value_noise_3d(7, -13.25, 41.5, 9.75, 64.0);
        let b = value_noise_3d(7, -13.25, 42.5, 9.75, 64.0);
        let c = value_noise_3d(7, -13.25, 41.5, 10.75, 64.0);
        assert!(a != b && a != c, "3D noise must vary in Y and Z");
    }

    #[test]
    fn cached_3d_density_matches_reference_bits_and_reuses_lattice_vertices() {
        let mut cache = NoiseLatticeCache::with_capacity(32);
        let mut samples = 0_usize;
        for z in 0..8 {
            for x in 0..8 {
                for y in 58..78 {
                    let point = (x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5);
                    let expected =
                        value_noise_3d(0x25124 ^ CAVE_SEED_SALT, point.0, point.1, point.2, 36.0);
                    let actual = value_noise_3d_cached(
                        0x25124 ^ CAVE_SEED_SALT,
                        point.0,
                        point.1,
                        point.2,
                        36.0,
                        &mut cache,
                    );
                    assert_eq!(actual.to_bits(), expected.to_bits());
                    samples += 1;
                }
            }
        }
        assert!(
            cache.values.len() < samples,
            "adjacent lattice samples should reuse cached corners"
        );

        let settings = settings();
        let mut occupancy_cache = NoiseLatticeCache::with_capacity(32);
        for z in -8..8 {
            for x in -8..8 {
                let top = terrain_top_y(&settings, x, z);
                for y in (top.floor() as i32 - 80)..=(top.ceil() as i32 + 24) {
                    assert_eq!(
                        is_solid_cached(&settings, x, y, z, top, &mut occupancy_cache),
                        is_solid(&settings, x, y, z, top),
                        "cached density changed canonical occupancy at [{x}, {y}, {z}]"
                    );
                }
            }
        }
    }

    #[test]
    fn density_contains_overhang_and_cave_branches_not_a_column_fill() {
        let settings = settings();
        let mut found_overhang = false;
        let mut found_cave = false;
        for z in -96..96 {
            for x in -96..96 {
                let top = terrain_top_y(&settings, x, z);
                let mut occupied = Vec::new();
                for y in (top.floor() as i32 - 80)..=(top.ceil() as i32 + 24) {
                    if is_solid(&settings, x, y, z, top) {
                        occupied.push(y);
                    }
                }
                found_overhang |= occupied.iter().any(|y| {
                    f64::from(*y) + 0.5 > top && *y < (top + settings.overhang_amplitude_m) as i32
                });
                found_cave |= occupied.windows(2).any(|pair| pair[1] - pair[0] > 1);
                if found_overhang && found_cave {
                    return;
                }
            }
        }
        assert!(
            found_overhang,
            "3D density must produce occupied cells above the base top field"
        );
        assert!(
            found_cave,
            "3D density must produce interior void intervals"
        );
    }

    #[test]
    fn generation_fails_closed_when_the_configured_block_is_not_in_the_catalogue() {
        use bevy::math::DVec3;

        use crate::{
            config::{WorldDimension, WorldGeneration},
            grid::GridSpec,
            terrain::generation::TerrainParameters,
            voxel::BlockStateRegistry,
        };

        let recipe = WorldGeneration::VoxelTerrain {
            settings: settings(),
        };
        let dimension = WorldDimension {
            min_y: -64,
            max_y_exclusive: 320,
        };
        let parameters =
            TerrainParameters::from_generation_with_dimension(&recipe, Some(dimension))
                .expect("voxel world worker snapshot must be created from the world dimension");
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();

        let error =
            super::super::generate_chunk([0, 0], parameters, grid, &BlockStateRegistry::new())
                .expect_err("an unregistered terrain block must not generate fallback geometry");
        assert!(
            error.contains("no canonical catalogue state"),
            "the worker must report the missing authoritative catalogue mapping: {error}"
        );
    }

    #[test]
    fn production_generation_materializes_3d_occupancy_across_vertical_sections_and_region_halo() {
        use std::collections::BTreeSet;

        use bevy::{
            math::DVec3,
            tasks::{AsyncComputeTaskPool, TaskPoolBuilder},
        };

        AsyncComputeTaskPool::get_or_init(|| TaskPoolBuilder::new().num_threads(4).build());

        use crate::{
            config::{WorldDimension, WorldGeneration},
            grid::GridSpec,
            terrain::generation::TerrainParameters,
            voxel::{
                BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry,
                DimensionBounds, NamespacedId, StatePropertyDefinition, block_chunk_address,
                section_address,
            },
        };

        let mut terrain_settings = settings();
        terrain_settings.block_id = "test:axis_block".to_owned();
        let overhang_base_top = terrain_top_y(&terrain_settings, -8, -100);
        let recipe = WorldGeneration::VoxelTerrain {
            settings: terrain_settings,
        };
        let mut definition = BlockStateDefinition::full_cube("test:axis_block").unwrap();
        definition.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        let dimension = WorldDimension {
            min_y: -64,
            max_y_exclusive: 320,
        };
        let parameters =
            TerrainParameters::from_generation_with_dimension(&recipe, Some(dimension))
                .expect("voxel world worker snapshot must be created from the world dimension");
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();

        let generated = super::super::generate_chunk([-1, -1], parameters, grid, &registry).expect(
            "normal terrain worker must generate the full negative-coordinate voxel region",
        );
        assert_eq!(generated.coord, [-1, -1]);
        assert_eq!(generated.start_cell, [-128, -128]);
        let region = generated
            .voxel_region
            .expect("VoxelTerrain must never return a heightfield-only chunk");

        assert_eq!(region.terrain_coord, [-1, -1]);
        assert_eq!(region.source_chunk_origin, [-8, -8]);
        assert_eq!(region.source_chunk_count(), 64);
        assert_eq!(region.boundary_chunk_count(), 32);
        let owned_coordinates = region
            .source_chunks()
            .map(|chunk| chunk.chunk_coord)
            .collect::<BTreeSet<_>>();
        assert_eq!(owned_coordinates.len(), 64);
        for z in -8..0 {
            for x in -8..0 {
                assert!(
                    owned_coordinates.contains(&[x, z]),
                    "negative region must own source chunk [{x}, {z}]"
                );
            }
        }
        let boundary_coordinates = region
            .boundary_chunks()
            .map(|chunk| chunk.chunk_coord)
            .collect::<BTreeSet<_>>();
        assert_eq!(boundary_coordinates.len(), 32);
        for offset in 0..8 {
            let x = -8 + offset;
            let z = -8 + offset;
            assert!(boundary_coordinates.contains(&[x, -9]));
            assert!(boundary_coordinates.contains(&[x, 0]));
            assert!(boundary_coordinates.contains(&[-9, z]));
            assert!(boundary_coordinates.contains(&[0, z]));
        }
        assert!(!boundary_coordinates.contains(&[-9, -9]));
        assert!(!boundary_coordinates.contains(&[0, 0]));

        assert!(
            region
                .source_chunks()
                .all(|chunk| !chunk.sections().is_empty())
        );
        let floor_state = region
            .get_block_state(BlockPosition {
                x: -128,
                y: -64,
                z: -128,
            })
            .unwrap()
            .expect("dimension floor must be solid at this seed");
        assert_eq!(
            floor_state.block_id,
            NamespacedId::parse("test:axis_block").unwrap()
        );
        assert_eq!(
            floor_state.properties.get("axis").map(String::as_str),
            Some("y")
        );
        assert!(
            region
                .source_chunks()
                .all(|chunk| chunk.validate_with_registry(&registry).is_ok()),
            "all generated source chunks must already contain canonical default properties"
        );
        assert!(
            region
                .boundary_chunks()
                .all(|chunk| chunk.validate_with_registry(&registry).is_ok()),
            "all generated culling-halo chunks must use the same canonical catalogue state"
        );

        // Euclidean address mapping must stay stable across the -128 m region boundary and
        // every 16 m source-chunk boundary (including negative remainder coordinates).
        for (coordinate, expected_chunk, expected_local) in [
            (-128, -8, 0),
            (-113, -8, 15),
            (-112, -7, 0),
            (-1, -1, 15),
            (0, 0, 0),
        ] {
            let address = block_chunk_address(coordinate, -128);
            assert_eq!(address.chunk_x, expected_chunk);
            assert_eq!(address.local_x, expected_local);
            assert_eq!(address.chunk_z, -8);
            assert_eq!(address.local_z, 0);
        }
        assert_eq!(section_address(-64), (-4, 0));
        assert_eq!(section_address(-49), (-4, 15));
        assert_eq!(section_address(-48), (-3, 0));
        assert_eq!(section_address(-1), (-1, 15));
        assert_eq!(section_address(0), (0, 0));
        assert_eq!(section_address(15), (0, 15));
        assert_eq!(section_address(16), (1, 0));

        for x in [-128, -113, -112, -1] {
            assert!(
                region
                    .get_block_state(BlockPosition { x, y: -64, z: -128 })
                    .unwrap()
                    .is_some_and(|state| !state.is_air()),
                "owned cell at the horizontal source boundary x={x} must be present"
            );
        }
        assert!(
            region
                .get_block_state(BlockPosition {
                    x: -129,
                    y: -64,
                    z: -128,
                })
                .unwrap()
                .is_some_and(|state| !state.is_air()),
            "the one-column western cardinal halo must preserve face-neighbour occupancy"
        );
        assert!(
            region
                .get_block_state(BlockPosition {
                    x: -130,
                    y: -64,
                    z: -128,
                })
                .unwrap()
                .is_some_and(|state| state.is_air()),
            "the interior of the sparse halo chunk must remain air"
        );
        assert!(
            region
                .get_block_state(BlockPosition {
                    x: -128,
                    y: -64,
                    z: -129,
                })
                .unwrap()
                .is_some_and(|state| !state.is_air()),
            "the northern cardinal halo must be available at negative Z"
        );
        assert!(
            region
                .get_block_state(BlockPosition {
                    x: -128,
                    y: -64,
                    z: 0,
                })
                .unwrap()
                .is_some_and(|state| !state.is_air()),
            "the southern cardinal halo must be available at the positive edge"
        );
        assert!(
            region
                .get_block_state(BlockPosition {
                    x: -128,
                    y: 160,
                    z: -128,
                })
                .unwrap()
                .is_some_and(|state| state.is_air()),
            "high air must remain implicit in sparse voxel sections"
        );

        // This worker-facing generation call must publish real 3D occupancy, not just a
        // heightfield/surface shell. The fixed seed gives an interior four-cell cave interval
        // at [-41, -24..=-21, -1], bracketed by solid cells in the same vertical section.
        let solid = floor_state.clone();
        let air = BlockStateKey::air();
        let state_at = |x, y, z| {
            region
                .get_block_state(BlockPosition { x, y, z })
                .expect("in-region block lookup must succeed")
        };

        assert_eq!(
            region.dimension_bounds,
            DimensionBounds::new(-64, 320).unwrap()
        );
        assert_eq!(region.dimension_bounds.section_y_range(), -4..=19);
        region
            .validate()
            .expect("worker output must preserve owned and halo region bounds");
        assert!(
            region
                .source_chunks()
                .all(|chunk| chunk.dimension_bounds == region.dimension_bounds),
            "every owned source chunk must carry the exact world-owned vertical bounds"
        );
        assert!(
            region
                .boundary_chunks()
                .all(|chunk| chunk.dimension_bounds == region.dimension_bounds),
            "every cardinal halo chunk must use the same vertical bounds"
        );

        let cave_address = block_chunk_address(-41, -1);
        assert_eq!(
            (
                cave_address.chunk_x,
                cave_address.chunk_z,
                cave_address.local_x,
                cave_address.local_z
            ),
            (-3, -1, 7, 15),
            "the cave sample must resolve inside its owned 16x16 source chunk"
        );
        let cave_owner = region
            .source_chunk([-3, -1])
            .expect("the cave's 16x16 source chunk must be owned by this region");
        assert!(
            cave_owner.section(-2).is_some(),
            "the cave-bearing vertical section must be physically materialized"
        );
        assert_eq!(state_at(-41, -25, -1), Some(solid.clone()));
        assert_eq!(state_at(-41, -24, -1), Some(air.clone()));
        assert_eq!(state_at(-41, -23, -1), Some(air.clone()));
        assert_eq!(state_at(-41, -22, -1), Some(air.clone()));
        assert_eq!(state_at(-41, -21, -1), Some(air.clone()));
        assert_eq!(state_at(-41, -20, -1), Some(solid.clone()));

        // At [-8, 52, -100], the block centre is >4.9 m above the same column's
        // 2D terrain_top_y baseline, yet 3D overhang density keeps it occupied.
        // The next sample at y=58 lies above that displaced solid volume and remains air.
        assert!(
            52.5 > overhang_base_top + 4.9,
            "the overhang sample must be materially above the base heightfield: {overhang_base_top}"
        );
        let overhang_address = block_chunk_address(-8, -100);
        assert_eq!(
            (
                overhang_address.chunk_x,
                overhang_address.chunk_z,
                overhang_address.local_x,
                overhang_address.local_z
            ),
            (-1, -7, 8, 12),
            "the overhang sample must resolve inside an owned 16x16 source chunk"
        );
        assert!(
            region
                .source_chunk([-1, -7])
                .is_some_and(|chunk| chunk.section(3).is_some()),
            "the overhang's positive-Y section must be stored on its owning source chunk"
        );
        assert_eq!(state_at(-8, 52, -100), Some(solid.clone()));
        assert_eq!(state_at(-8, 58, -100), Some(air.clone()));

        // The upper dimension remains bounded: y=319 is in-world air; y=320 is exterior.
        assert_eq!(state_at(-41, 319, -1), Some(air.clone()));
        assert_eq!(state_at(-41, 320, -1), None);

        // Cardinal halo samples are generated by the same 3D density function. They remain
        // non-owning face-culling context and agree at the negative/positive region edges.
        assert!(region.source_chunk([-9, -1]).is_none());
        assert!(region.source_chunk([0, -1]).is_none());
        assert!(
            region
                .boundary_chunks()
                .any(|chunk| chunk.chunk_coord == [-9, -1])
        );
        assert_eq!(state_at(-129, -24, -1), Some(solid.clone()));
        assert_eq!(state_at(-128, -24, -1), Some(solid.clone()));
        assert_eq!(state_at(0, -24, -1), Some(solid.clone()));
        assert_eq!(state_at(-41, -24, -129), Some(solid.clone()));
        assert_eq!(state_at(-41, -24, 0), Some(air.clone()));
    }

    #[test]
    fn edit_snapshot_replays_owned_air_and_cardinal_halo_before_generation_returns() {
        use bevy::{
            math::DVec3,
            tasks::{AsyncComputeTaskPool, TaskPoolBuilder},
        };

        AsyncComputeTaskPool::get_or_init(|| TaskPoolBuilder::new().num_threads(4).build());

        use crate::{
            config::{WorldDimension, WorldGeneration},
            grid::GridSpec,
            terrain::generation::TerrainParameters,
            voxel::{
                BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry,
                VoxelEditLedger,
            },
        };

        let mut terrain_settings = settings();
        terrain_settings.block_id = "test:axis_block".to_owned();
        let recipe = WorldGeneration::VoxelTerrain {
            settings: terrain_settings,
        };
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("test:axis_block").unwrap())
            .unwrap();
        let dimension = WorldDimension {
            min_y: -64,
            max_y_exclusive: 320,
        };
        let parameters =
            TerrainParameters::from_generation_with_dimension(&recipe, Some(dimension))
                .expect("the negative-region worker snapshot must be valid");
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();

        let owned_position = BlockPosition {
            x: -128,
            y: -64,
            z: -128,
        };
        let halo_position = BlockPosition {
            x: 0,
            y: -64,
            z: -128,
        };
        let placed_state = BlockStateKey::simple("test:axis_block").unwrap();
        let mut ledger = VoxelEditLedger::default();
        ledger
            .record("world", owned_position, BlockStateKey::air())
            .unwrap();
        ledger
            .record("world", halo_position, placed_state.clone())
            .unwrap();
        let snapshot = ledger.snapshot_region("world", [-1, -1]).unwrap();

        let generated = super::generate_chunk_with_edit_snapshot(
            [-1, -1],
            parameters,
            grid,
            &registry,
            snapshot,
        )
        .expect("base generation and edit replay should both succeed");
        assert_eq!(generated.start_cell, [-128, -128]);
        let region = generated.voxel_region.unwrap();
        assert_eq!(
            region
                .source_chunk([-8, -8])
                .unwrap()
                .get_block_state(owned_position)
                .unwrap(),
            BlockStateKey::air(),
            "an explicit AIR edit must override regenerated negative-coordinate base terrain"
        );
        assert_eq!(
            region
                .boundary_chunks()
                .find(|chunk| chunk.chunk_coord == [0, -8])
                .expect("the east cardinal halo must be present")
                .get_block_state(halo_position)
                .unwrap(),
            placed_state,
            "an available cardinal-halo edit must be applied before derived output"
        );
    }
    #[test]
    fn source_bedrock_profile_matches_each_owned_column_and_its_boundary_copy() {
        use super::{generate_source_chunk_masked, BoundaryEdge};
        use crate::terrain::generation::bigglobe_bedrock::{
            source_offset_mask, source_state_if_admitted,
        };
        use crate::voxel::{
            BlockBehaviorHandler, BlockPosition, BlockStateDefinition, BlockStateKey,
            BlockStateRegistry, DimensionBounds,
        };

        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("test:base").unwrap())
            .unwrap();
        let mut bedrock_definition =
            BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        bedrock_definition.capabilities.behavior = BlockBehaviorHandler::Static;
        bedrock_definition.capabilities.interactions.breakable = false;
        bedrock_definition.capabilities.mining.hardness = Some(-1.0);
        bedrock_definition.capabilities.mining.diggable = Some(false);
        registry.register(bedrock_definition).unwrap();

        let bedrock = source_state_if_admitted(&registry)
            .unwrap()
            .expect("the source-compatible static/unbreakable state must be admitted");
        let base = BlockStateKey::simple("test:base").unwrap();
        let settings = settings();
        // This interval is well below the configured cave/overhang reach, so every cell not
        // explicitly replaced by the decorator must remain the base terrain state.
        let dimension = DimensionBounds::new(-128, -112).unwrap();
        let owned = generate_source_chunk_masked(
            [0, 0], &settings, dimension, &base, None, Some(&bedrock),
        )
        .unwrap();
        let east_boundary = generate_source_chunk_masked(
            [0, 0], &settings, dimension, &base, Some(BoundaryEdge::MaxX), Some(&bedrock),
        )
        .unwrap();

        for z in 0_i64..16 {
            let mask = source_offset_mask(settings.seed, 15, z, dimension.min_y - 1).unwrap();
            for offset in 0_i32..16 {
                let y = dimension.min_y + offset;
                let expected = if mask & (1_u16 << offset as u32) != 0 {
                    &bedrock
                } else {
                    &base
                };
                let position = BlockPosition { x: 15, y, z };
                assert_eq!(
                    owned.get_block_state(position).unwrap(),
                    *expected,
                    "wrong source bedrock profile at [{}, {}, {}]",
                    position.x, position.y, position.z
                );
                assert_eq!(
                    east_boundary.get_block_state(position).unwrap(),
                    *expected,
                    "non-owning boundary copy diverged at [{}, {}, {}]",
                    position.x, position.y, position.z
                );
            }
        }
    }


    #[test]
    fn voxel_surface_bigglobe_bedrock_seed_stages_match_owner_bytecode_vectors() {
        let source_seed_chain = super::super::bigglobe_bedrock::source_seed_chain;
        for (seed, x, z, decorator_y, expected) in [
            (
                0_u64,
                0_i32,
                0_i32,
                -129_i32,
                (
                    0xB0C6_0ADF_8391_1D72_u64,
                    0x989F_FCB5_55F7_71AF_u64,
                    0x65E0_40DD_F323_80E6_u64,
                ),
            ),
            (
                0x25124_u64,
                -41_i32,
                -1_i32,
                -65_i32,
                (
                    0x89C4_8EA9_8808_266A_u64,
                    0x21BA_512A_879A_1378_u64,
                    0x1E42_B65B_8FBC_A784_u64,
                ),
            ),
            (
                0x1234_5678_9ABC_DEF0_u64,
                i32::MAX,
                i32::MIN,
                -65_i32,
                (
                    0xE4EE_09FA_A0EA_C9C7_u64,
                    0xA718_E173_3CB1_3176_u64,
                    0xE3F3_5B40_672A_BDF0_u64,
                ),
            ),
            (
                u64::MAX,
                -1_i32,
                -1_i32,
                -1_i32,
                (
                    0xE9FB_62B6_77DB_F192_u64,
                    0xE7EF_BFD3_90A0_1E3E_u64,
                    0x6D1D_B907_D8C7_CF00_u64,
                ),
            ),
        ] {
            assert_eq!(
                source_seed_chain(seed, x, z, decorator_y),
                expected,
                "seed {seed:#018x}, XZ [{x}, {z}], decorator Y {decorator_y}"
            );
        }
    }

    #[test]
    fn voxel_surface_bigglobe_bedrock_random_if_preserves_source_draw_order() {
        let source_seed_chain = super::super::bigglobe_bedrock::source_seed_chain;
        let source_random_if = super::super::bigglobe_bedrock::source_random_if;
        let next_positive_double = super::super::bigglobe_bedrock::next_positive_double;
        let (_, _, feature_seed) = source_seed_chain(0, 0, 0, -129);
        let mut state = feature_seed;

        assert!(source_random_if(&mut state, 1.0));
        assert_eq!(state, feature_seed, "offset zero is certain and consumes no draw");

        for expected in [
            0x3FD5_F4EA_1DE9_9CC6_u64,
            0x3FDF_3007_DC61_1084_u64,
            0x3FA8_C4A6_F5E6_3470_u64,
        ] {
            assert_eq!(next_positive_double(&mut state).to_bits(), expected);
        }

        let before_zero_probability = state;
        assert!(!source_random_if(&mut state, 0.0));
        assert_eq!(state, before_zero_probability);
        assert_eq!(
            state,
            feature_seed.wrapping_add(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(3))
        );
    }


}
