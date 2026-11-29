mod generation;

use std::collections::{HashMap, HashSet, VecDeque};

use avian3d::prelude::{Collider, RigidBody};
use bevy::{
    asset::RenderAssetUsages,
    math::DVec3,
    mesh::{Indices, Mesh, PrimitiveTopology},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, futures_lite::future::poll_once},
};

use crate::{
    blocks::{BlockMaterials, BlockWorld},
    camera::FreeFlyCamera,
    config::{RuntimeConfig, WorldGeneration},
    engine::AppMode,
    grid::GridSpec,
    world::WorldOrigin,
};

use generation::{CHUNK_CELLS, SAMPLE_EDGE, TerrainChunkData, TerrainParameters};

#[derive(Component)]
struct TerrainChunkRoot {
    coord: [i64; 2],
    data: TerrainChunkData,
    surface_entities: Vec<Entity>,
    block_revision: u64,
}

#[derive(Clone, Debug)]
struct TerrainConfigFingerprint {
    world_id: String,
    generation: WorldGeneration,
    grid: GridSpec,
}

impl TerrainConfigFingerprint {
    fn new(world_id: &str, generation: &WorldGeneration, grid: GridSpec) -> Self {
        Self {
            world_id: world_id.to_owned(),
            generation: generation.clone(),
            grid,
        }
    }

    fn matches(&self, world_id: &str, generation: &WorldGeneration, grid: GridSpec) -> bool {
        self.world_id == world_id && self.generation.eq(generation) && self.grid == grid
    }
}

#[derive(Resource, Default)]
struct TerrainStreamingState {
    fingerprint: Option<TerrainConfigFingerprint>,
    pending: HashMap<[i64; 2], Task<Result<TerrainChunkData, String>>>,
    ready: VecDeque<TerrainChunkData>,
    loaded: HashMap<[i64; 2], Entity>,
    failed: HashSet<[i64; 2]>,
}

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TerrainStreamingState>().add_systems(
            Update,
            (stream_terrain_chunks, refresh_terrain_surfaces)
                .chain()
                .after(crate::camera::CameraUpdateSet)
                .after(crate::world::ChunkStreamingUpdateSet)
                .after(crate::blocks::BlockUpdateSet),
        );
    }
}

pub(crate) fn sample_surface_height(
    config: &RuntimeConfig,
    world_x: f64,
    world_z: f64,
) -> Option<f64> {
    let generation = config.world.generation.as_ref()?;
    generation::sample_surface_height(generation, world_x, world_z)
}

pub(crate) fn sample_surface_block_id(
    config: &RuntimeConfig,
    world_x: f64,
    world_z: f64,
    excavation_depth_m: f32,
    cell_size_m: f64,
) -> Option<String> {
    let generation = config.world.generation.as_ref()?;
    generation::sample_surface_block_id(
        generation,
        world_x,
        world_z,
        excavation_depth_m,
        cell_size_m,
    )
}

/// The chunk stream requires several independent Bevy resources and query sets.
#[allow(clippy::too_many_arguments)]
fn stream_terrain_chunks(
    mode: Res<State<AppMode>>,
    config: Res<RuntimeConfig>,
    grid: Res<GridSpec>,
    origin: Res<WorldOrigin>,
    camera: Query<&Transform, With<FreeFlyCamera>>,
    block_world: Res<BlockWorld>,
    block_materials: Res<BlockMaterials>,
    mut state: ResMut<TerrainStreamingState>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    roots: Query<(Entity, &TerrainChunkRoot)>,
) {
    if *mode.get() != AppMode::Simulation {
        return;
    }
    let Some(generation) = config.world.generation.as_ref() else {
        clear_terrain(&mut state, &mut commands, &roots);
        return;
    };
    let Some(parameters) = TerrainParameters::from_generation(generation) else {
        clear_terrain(&mut state, &mut commands, &roots);
        return;
    };

    // Generated meshes, queued results, worker tasks, and failed-coordinate cache entries
    // are valid only for the exact world-generation recipe and absolute grid they sampled.
    // Compare against an owned snapshot without cloning the recipe on every Update; clone only
    // when a changed configuration requires invalidation.
    if state
        .fingerprint
        .as_ref()
        .is_none_or(|current| !current.matches(&config.world.id, generation, *grid))
    {
        clear_terrain(&mut state, &mut commands, &roots);
        state.fingerprint = Some(TerrainConfigFingerprint::new(
            &config.world.id,
            generation,
            *grid,
        ));
    }

    let camera_local = camera.iter().next().map_or_else(
        || {
            (DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from)) - origin.0)
                .as_vec3()
        },
        |transform| transform.translation,
    );
    let camera_absolute = origin.0 + camera_local.as_dvec3();
    let Ok(camera_cell) = grid.world_to_cell(camera_absolute) else {
        return;
    };
    let center_chunk = [
        camera_cell.x.div_euclid(CHUNK_CELLS),
        camera_cell.z.div_euclid(CHUNK_CELLS),
    ];
    let load_radius = i64::from(config.engine.streaming.load_radius_chunks);
    let unload_radius = i64::from(config.engine.streaming.unload_radius_chunks);
    let chunk_world_size = CHUNK_CELLS as f64 * grid.cell_size_world_units();

    // Unload outside the hysteresis radius. Child render meshes are removed with their root.
    let unload = state
        .loaded
        .iter()
        .filter_map(|(coord, entity)| {
            let distance =
                horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, *coord, *grid);
            (distance > unload_radius as f64 * chunk_world_size).then_some((*coord, *entity))
        })
        .collect::<Vec<_>>();
    for (coord, entity) in unload {
        commands.entity(entity).despawn();
        state.loaded.remove(&coord);
    }

    // Poll background jobs. Workers return only deterministic terrain data; ECS entities,
    // render assets and collision meshes are created on the main thread after residency checks.
    let mut completed = Vec::new();
    for (coord, task) in &mut state.pending {
        if let Some(result) = block_on(poll_once(task)) {
            completed.push((*coord, result));
        }
    }
    for (coord, result) in completed {
        state.pending.remove(&coord);
        match result {
            Ok(data) => state.ready.push_back(data),
            Err(error) => {
                state.failed.insert(coord);
                error!("Could not generate terrain chunk {:?}: {error}", coord);
            }
        }
    }

    let mut candidates = Vec::new();
    for dz in -load_radius..=load_radius {
        for dx in -load_radius..=load_radius {
            let Some(x) = center_chunk[0].checked_add(dx) else {
                continue;
            };
            let Some(z) = center_chunk[1].checked_add(dz) else {
                continue;
            };
            let coord = [x, z];
            let distance =
                horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, coord, *grid);
            if distance > load_radius as f64 * chunk_world_size
                || state.loaded.contains_key(&coord)
                || state.pending.contains_key(&coord)
                || state.ready.iter().any(|data| data.coord == coord)
                || state.failed.contains(&coord)
            {
                continue;
            }
            candidates.push((distance, coord));
        }
    }
    candidates.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
    });

    let parallel_budget = config
        .engine
        .streaming
        .max_parallel_chunk_loads
        .saturating_sub(state.pending.len() as u32) as usize;
    for (_, coord) in candidates.into_iter().take(parallel_budget) {
        let grid = *grid;
        let task_parameters = parameters.owned_clone();
        let task = AsyncComputeTaskPool::get()
            .spawn(async move { generation::generate_chunk(coord, task_parameters, grid) });
        state.pending.insert(coord, task);
    }

    if !block_materials.is_ready() {
        return;
    }

    // Build nearest ready chunks first and discard jobs which completed after the camera moved
    // beyond the unload radius.
    let mut ready = state.ready.drain(..).collect::<Vec<_>>();
    ready.sort_by(|left, right| {
        horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, left.coord, *grid)
            .total_cmp(&horizontal_distance_to_chunk(
                camera_absolute.x,
                camera_absolute.z,
                right.coord,
                *grid,
            ))
            .then_with(|| left.coord.cmp(&right.coord))
    });

    let mut spawned = 0_u32;
    for data in ready {
        let distance =
            horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, data.coord, *grid);
        if distance > unload_radius as f64 * chunk_world_size {
            continue;
        }
        if spawned >= config.engine.streaming.max_chunk_spawns_per_frame {
            state.ready.push_back(data);
            continue;
        }

        let coord = data.coord;
        let (minimum_height, maximum_height) = data.heights.iter().copied().fold(
            (f32::INFINITY, f32::NEG_INFINITY),
            |(minimum, maximum), height| (minimum.min(height), maximum.max(height)),
        );
        let (surface_meshes, collider_mesh) =
            build_terrain_meshes(&data, &block_world, &config, *grid, &parameters);
        let surface_group_count = surface_meshes.len();
        let Some(collider) = Collider::trimesh_from_mesh(&collider_mesh) else {
            state.failed.insert(coord);
            error!(
                "Terrain chunk {:?} did not produce a valid collision mesh",
                coord
            );
            continue;
        };

        let start_x = grid.origin_absolute_world_units().x
            + data.start_cell[0] as f64 * grid.cell_size_world_units();
        let start_z = grid.origin_absolute_world_units().z
            + data.start_cell[1] as f64 * grid.cell_size_world_units();
        let base_y = f64::from(parameters.base_height_m);
        let root = commands
            .spawn((
                Name::new(format!("terrain:{}:{}", coord[0], coord[1])),
                RigidBody::Static,
                collider,
                Transform::from_translation(Vec3::new(
                    (start_x - origin.0.x) as f32,
                    (base_y - origin.0.y) as f32,
                    (start_z - origin.0.z) as f32,
                )),
            ))
            .id();

        let mut surface_entities = Vec::new();
        for (block_id, mesh) in surface_meshes {
            let Some(material) = block_materials.materials.get(&block_id) else {
                continue;
            };
            let child = commands
                .spawn((
                    Name::new(format!("terrain:{}:{}:{block_id}", coord[0], coord[1])),
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(material.clone()),
                    Transform::default(),
                    ChildOf(root),
                ))
                .id();
            surface_entities.push(child);
        }
        commands.entity(root).insert(TerrainChunkRoot {
            coord,
            data,
            surface_entities,
            block_revision: block_world.revision(),
        });
        state.loaded.insert(coord, root);
        info!(
            "Streamed terrain chunk {:?}: elevation {:.1}..{:.1} m, {} surface material groups",
            coord, minimum_height, maximum_height, surface_group_count
        );
        spawned += 1;
    }
}

fn refresh_terrain_surfaces(
    mut commands: Commands,
    mut roots: Query<(Entity, &mut TerrainChunkRoot)>,
    mut block_world: ResMut<BlockWorld>,
    block_materials: Res<BlockMaterials>,
    config: Res<RuntimeConfig>,
    grid: Res<GridSpec>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if !block_materials.is_ready() {
        return;
    }
    let Some(generation) = config.world.generation.as_ref() else {
        return;
    };
    let Some(parameters) = TerrainParameters::from_generation(generation) else {
        return;
    };

    let revision = block_world.revision();
    let dirty_columns = block_world.dirty_columns().collect::<Vec<_>>();
    let mut refresh_failed = false;
    for (entity, mut root) in &mut roots {
        if root.block_revision == revision {
            continue;
        }

        // Terrain chunks only depend on the overlay columns touched by their height halo.
        // Changes in distant chunks advance the global revision but do not rebuild this mesh.
        let first_x = root.data.start_cell[0] - 2;
        let last_x = root.data.start_cell[0] + CHUNK_CELLS + 1;
        let first_z = root.data.start_cell[1] - 2;
        let last_z = root.data.start_cell[1] + CHUNK_CELLS + 1;
        let intersects_dirty = dirty_columns
            .iter()
            .any(|&(x, z)| (first_x..=last_x).contains(&x) && (first_z..=last_z).contains(&z));
        if !intersects_dirty {
            root.block_revision = revision;
            continue;
        }

        let (surfaces, collider_mesh) =
            build_terrain_meshes(&root.data, &block_world, &config, *grid, &parameters);
        let Some(collider) = Collider::trimesh_from_mesh(&collider_mesh) else {
            refresh_failed = true;
            continue;
        };

        for child in root.surface_entities.drain(..) {
            commands.entity(child).despawn();
        }
        for (block_id, mesh) in surfaces {
            let Some(material) = block_materials.materials.get(&block_id) else {
                continue;
            };
            let child = commands
                .spawn((
                    Name::new(format!(
                        "terrain:{}:{}:{block_id}",
                        root.coord[0], root.coord[1]
                    )),
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(material.clone()),
                    Transform::default(),
                    ChildOf(entity),
                ))
                .id();
            root.surface_entities.push(child);
        }

        commands.entity(entity).insert(collider);
        root.block_revision = revision;
    }
    // Keep dirty coordinates until every intersecting resident chunk has rebuilt. A
    // transient collider failure must not make an edit disappear from the next refresh pass.
    if !refresh_failed {
        block_world.clear_dirty_columns();
    }
}

fn clear_terrain(
    state: &mut TerrainStreamingState,
    commands: &mut Commands,
    roots: &Query<(Entity, &TerrainChunkRoot)>,
) {
    for (entity, _) in roots {
        commands.entity(entity).despawn();
    }
    state.pending.clear();
    state.ready.clear();
    state.loaded.clear();
    state.failed.clear();
    state.fingerprint = None;
}

fn horizontal_distance_to_chunk(x: f64, z: f64, coord: [i64; 2], grid: GridSpec) -> f64 {
    let edge = CHUNK_CELLS as f64 * grid.cell_size_world_units();
    let min_x = grid.origin_absolute_world_units().x + coord[0] as f64 * edge;
    let min_z = grid.origin_absolute_world_units().z + coord[1] as f64 * edge;
    let nearest_x = x.clamp(min_x, min_x + edge);
    let nearest_z = z.clamp(min_z, min_z + edge);
    ((x - nearest_x).powi(2) + (z - nearest_z).powi(2)).sqrt()
}

fn build_terrain_meshes(
    data: &TerrainChunkData,
    block_world: &BlockWorld,
    config: &RuntimeConfig,
    grid: GridSpec,
    parameters: &TerrainParameters<'_>,
) -> (Vec<(String, Mesh)>, Mesh) {
    let cell_size = grid.cell_size_world_units() as f32;
    let mut positions = Vec::with_capacity(129 * 129);
    let mut normals = Vec::with_capacity(129 * 129);
    let mut tangents = Vec::with_capacity(129 * 129);
    let mut heights = vec![0.0_f32; SAMPLE_EDGE * SAMPLE_EDGE];

    for z in 0..SAMPLE_EDGE {
        for x in 0..SAMPLE_EDGE {
            let excavation = averaged_vertex_excavation(data, x, z, block_world);
            let overlay = averaged_vertex_overlay(data, x, z, block_world, config);
            heights[z * SAMPLE_EDGE + x] = data.height_sample(x, z) - excavation + overlay;
        }
    }

    for z in 0..=128 {
        for x in 0..=128 {
            let sample_x = x + 1;
            let sample_z = z + 1;
            let left = heights[sample_z * SAMPLE_EDGE + sample_x - 1];
            let right = heights[sample_z * SAMPLE_EDGE + sample_x + 1];
            let back = heights[(sample_z - 1) * SAMPLE_EDGE + sample_x];
            let front = heights[(sample_z + 1) * SAMPLE_EDGE + sample_x];
            let dhdx = (right - left) / (2.0 * cell_size);
            let dhdz = (front - back) / (2.0 * cell_size);
            let normal = Vec3::new(-dhdx, 1.0, -dhdz).normalize_or_zero();
            let tangent = Vec3::new(1.0, dhdx, 0.0).normalize_or_zero();
            let height = heights[sample_z * SAMPLE_EDGE + sample_x];

            positions.push([
                x as f32 * cell_size,
                height - parameters.base_height_m,
                z as f32 * cell_size,
            ]);
            normals.push(normal.to_array());
            // UV0 grows toward +Z. The negative handedness converts N x T into +Z.
            tangents.push([tangent.x, tangent.y, tangent.z, -1.0]);
        }
    }

    let mut surface_indices = HashMap::<String, Vec<u32>>::new();
    let mut collider_indices = Vec::with_capacity(128 * 128 * 6);
    for z in 0..128 {
        for x in 0..128 {
            let cell_x = data.start_cell[0] + x as i64;
            let cell_z = data.start_cell[1] + z as i64;
            let biome = &parameters.biomes[data.biome_sample(x, z)];
            let excavated_depth = block_world.excavation_depth(cell_x, cell_z);
            let generated_block_id = if data.material_sample(x, z) == 1
                || excavated_depth >= data.soil_depth_sample(x, z)
            {
                biome.rock_block_id.as_str()
            } else {
                biome.surface_block_id.as_str()
            };
            let block_id = block_world
                .top_block_id(cell_x, cell_z)
                .filter(|id| config.blocks.blocks.contains_key(*id))
                .unwrap_or(generated_block_id);
            let first = (z * 129 + x) as u32;
            let next_z = first + 129;
            let next_x = first + 1;
            let diagonal = next_z + 1;
            let triangles = [first, next_z, next_x, next_x, next_z, diagonal];
            collider_indices.extend_from_slice(&triangles);
            surface_indices
                .entry(block_id.to_owned())
                .or_default()
                .extend_from_slice(&triangles);
        }
    }

    let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
    let mut collider = Mesh::new(PrimitiveTopology::TriangleList, usage);
    collider.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
    collider.insert_indices(Indices::U32(collider_indices));

    let mut surface_meshes = Vec::new();
    let mut material_groups = surface_indices.into_iter().collect::<Vec<_>>();
    material_groups.sort_by(|left, right| left.0.cmp(&right.0));
    for (block_id, indices) in material_groups {
        let texture_scale_m = config
            .blocks
            .blocks
            .get(&block_id)
            .map_or(1.0, |definition| definition.textures.texture_scale_m);
        let mut uvs = Vec::with_capacity(129 * 129);
        let absolute_origin = grid.origin_absolute_world_units();
        let cell_size = grid.cell_size_world_units();
        let chunk_origin_x = absolute_origin.x + data.start_cell[0] as f64 * cell_size;
        let chunk_origin_z = absolute_origin.z + data.start_cell[1] as f64 * cell_size;
        for z in 0..=128 {
            for x in 0..=128 {
                uvs.push(world_aligned_uv(
                    chunk_origin_x,
                    chunk_origin_z,
                    x as f64 * cell_size,
                    z as f64 * cell_size,
                    texture_scale_m,
                ));
            }
        }

        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, usage);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents.clone());
        mesh.insert_indices(Indices::U32(indices));
        surface_meshes.push((block_id, mesh));
    }

    (surface_meshes, collider)
}

/// Return unwrapped local UV distances in metres. Only the chunk origin is reduced modulo
/// the texture period; per-vertex UVs then increase continuously so GPU interpolation never
/// crosses a modulo discontinuity inside a triangle. StandardMaterial's uv_transform applies
/// the reciprocal period and the repeating sampler supplies the wrap.
fn world_aligned_uv(
    chunk_origin_x: f64,
    chunk_origin_z: f64,
    local_x: f64,
    local_z: f64,
    texture_scale_m: f32,
) -> [f32; 2] {
    let period = if texture_scale_m.is_finite() && texture_scale_m > 0.0 {
        f64::from(texture_scale_m)
    } else {
        1.0
    };
    [
        (chunk_origin_x.rem_euclid(period) + local_x) as f32,
        (chunk_origin_z.rem_euclid(period) + local_z) as f32,
    ]
}

fn averaged_vertex_excavation(
    data: &TerrainChunkData,
    sample_x: usize,
    sample_z: usize,
    block_world: &BlockWorld,
) -> f32 {
    // Match the vertex's four adjacent faces so neighboring excavations form one continuous
    // surface and normals remain stable across chunk edges.
    let cell_x = data.start_cell[0] + sample_x as i64 - 2;
    let cell_z = data.start_cell[1] + sample_z as i64 - 2;
    let depths = [
        block_world.excavation_depth(cell_x, cell_z),
        block_world.excavation_depth(cell_x + 1, cell_z),
        block_world.excavation_depth(cell_x, cell_z + 1),
        block_world.excavation_depth(cell_x + 1, cell_z + 1),
    ];
    depths.iter().sum::<f32>() * 0.25
}

fn averaged_vertex_overlay(
    data: &TerrainChunkData,
    sample_x: usize,
    sample_z: usize,
    block_world: &BlockWorld,
    config: &RuntimeConfig,
) -> f32 {
    // A heightfield vertex is shared by four face cells. Average their added material heights
    // to avoid cracks and preserve a continuous normal field across deposited block boundaries.
    let cell_x = data.start_cell[0] + sample_x as i64 - 2;
    let cell_z = data.start_cell[1] + sample_z as i64 - 2;
    let heights = [
        block_world.column_height(cell_x, cell_z, config),
        block_world.column_height(cell_x + 1, cell_z, config),
        block_world.column_height(cell_x, cell_z + 1, config),
        block_world.column_height(cell_x + 1, cell_z + 1, config),
    ];
    heights.iter().sum::<f32>() * 0.25
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::DVec3;

    fn test_natural_generation() -> WorldGeneration {
        WorldGeneration::NaturalTerrain {
            seed: 25_124,
            biomes: vec![crate::config::TerrainBiomeDefinition {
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
            }],
            chunk_size_cells: 128,
            base_height_m: 24.0,
            height_amplitude_m: 52.0,
            cliff_strength: 1.0,
            erosion_strength: 1.0,
        }
    }

    #[test]
    fn terrain_config_fingerprint_detects_generation_and_grid_changes() {
        let grid = GridSpec::new(0.25, DVec3::ZERO).unwrap();
        let generation = test_natural_generation();
        let fingerprint = TerrainConfigFingerprint::new("test-world", &generation, grid);

        assert!(fingerprint.matches("test-world", &generation, grid));
        assert!(!fingerprint.matches("different-world", &generation, grid));

        let mut changed_seed = generation.clone();
        let WorldGeneration::NaturalTerrain { seed, .. } = &mut changed_seed else {
            unreachable!();
        };
        *seed += 1;
        assert!(!fingerprint.matches("test-world", &changed_seed, grid));

        let mut changed_biome = generation.clone();
        let WorldGeneration::NaturalTerrain { biomes, .. } = &mut changed_biome else {
            unreachable!();
        };
        biomes[0].soil_depth_m += 0.5;
        assert!(!fingerprint.matches("test-world", &changed_biome, grid));

        let mut removed_biome = generation.clone();
        let WorldGeneration::NaturalTerrain { biomes, .. } = &mut removed_biome else {
            unreachable!();
        };
        biomes.clear();
        assert!(!fingerprint.matches("test-world", &removed_biome, grid));

        let changed_cell_size = GridSpec::new(0.5, DVec3::ZERO).unwrap();
        assert!(!fingerprint.matches("test-world", &generation, changed_cell_size));

        let changed_origin = GridSpec::new(0.25, DVec3::new(32.0, 0.0, -16.0)).unwrap();
        assert!(!fingerprint.matches("test-world", &generation, changed_origin));
    }

    #[test]
    fn terrain_grid_uses_the_configured_quarter_unit_lattice() {
        let grid = GridSpec::new(0.25, DVec3::ZERO).unwrap();
        let cell = grid.world_to_cell(DVec3::new(-0.01, 0.0, 0.26)).unwrap();
        assert_eq!(cell.to_array(), [-1, 0, 1]);
    }

    #[test]
    fn world_aligned_uvs_match_on_shared_chunk_edges() {
        let scale = 0.8_f32;
        let left_edge = world_aligned_uv(0.0, -17.25, 32.0, 0.0, scale);
        let right_edge = world_aligned_uv(32.0, -17.25, 0.0, 0.0, scale);
        for axis in 0..2 {
            let left_phase = (left_edge[axis] / scale).rem_euclid(1.0);
            let right_phase = (right_edge[axis] / scale).rem_euclid(1.0);
            let phase_delta = (left_phase - right_phase).abs();
            let wrapped_delta = phase_delta.min(1.0 - phase_delta);
            assert!(wrapped_delta < 1.0e-6);
        }
    }

    #[test]
    fn world_aligned_uvs_remain_continuous_across_texture_repeat_boundaries() {
        let scale = 0.8_f32;
        let before = world_aligned_uv(0.75, -0.25, 0.0, 0.0, scale);
        let after = world_aligned_uv(0.75, -0.25, 0.25, 0.0, scale);
        assert!((after[0] - before[0] - 0.25).abs() < 1.0e-6);
        assert!(after[0] > before[0]);
    }

    #[test]
    fn world_aligned_uvs_match_the_material_uv_transform() {
        let scale = 0.8_f32;
        let raw = world_aligned_uv(32.0, -17.25, 0.5, 0.25, scale);
        let shader_uv = [raw[0] / scale, raw[1] / scale];
        let expected = [
            ((32.0_f64.rem_euclid(f64::from(scale)) + 0.5) / f64::from(scale)).rem_euclid(1.0)
                as f32,
            ((-17.25_f64.rem_euclid(f64::from(scale)) + 0.25) / f64::from(scale)).rem_euclid(1.0)
                as f32,
        ];
        assert!((shader_uv[0].rem_euclid(1.0) - expected[0]).abs() < 1.0e-6);
        assert!((shader_uv[1].rem_euclid(1.0) - expected[1]).abs() < 1.0e-6);
    }

    #[test]
    fn world_aligned_uvs_repeat_consistently_at_negative_coordinates() {
        let a = world_aligned_uv(-0.25, -1.0, 0.0, 0.0, 0.8);
        let b = world_aligned_uv(0.55, -0.2, 0.0, 0.0, 0.8);
        assert!((a[0] / 0.8 - b[0] / 0.8).rem_euclid(1.0).abs() < 1.0e-6);
        assert!((a[1] / 0.8 - b[1] / 0.8).rem_euclid(1.0).abs() < 1.0e-6);
    }

    #[test]
    fn chunk_world_size_is_exactly_thirty_two_metres() {
        assert_eq!(CHUNK_CELLS as f64 * 0.25, 32.0);
    }
}
