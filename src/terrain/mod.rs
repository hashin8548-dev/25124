mod generation;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use avian3d::prelude::{Collider, RigidBody};
use bevy::{
    asset::RenderAssetUsages,
    math::DVec3,
    mesh::{Indices, Mesh, PrimitiveTopology},
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, futures_lite::future::poll_once},
};

use crate::{
    blocks::{BlockMaterials, BlockParcel, BlockWorld},
    camera::FreeFlyCamera,
    config::{RuntimeConfig, WorldGeneration},
    engine::AppMode,
    grid::GridSpec,
    world::WorldOrigin,
};

use generation::{CHUNK_CELLS, TerrainChunkData, TerrainParameters};

#[derive(Component)]
pub(crate) struct TerrainChunkRoot {
    coord: [i64; 2],
    data: TerrainChunkData,
    surface_entities: Vec<Entity>,
    block_revision: u64,
}

impl TerrainChunkRoot {
    pub(crate) fn has_render_surface(&self) -> bool {
        !self.surface_entities.is_empty()
    }

    pub(crate) fn covers_world_position(&self, position: DVec3, grid: GridSpec) -> bool {
        let Ok(cell) = grid.world_to_cell(position) else {
            return false;
        };
        [
            cell.x.div_euclid(CHUNK_CELLS),
            cell.z.div_euclid(CHUNK_CELLS),
        ] == self.coord
    }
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
                GlobalTransform::default(),
                Visibility::Visible,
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

#[derive(Clone, Copy)]
enum TerrainCellEdge {
    PositiveX,
    PositiveZ,
}

#[derive(Clone, Copy)]
enum QuadWinding {
    Up,
    PositiveX,
    NegativeX,
    PositiveZ,
    NegativeZ,
}

impl QuadWinding {
    fn indices(self) -> [u32; 6] {
        match self {
            Self::PositiveX | Self::NegativeZ => [0, 2, 1, 1, 2, 3],
            Self::Up | Self::NegativeX | Self::PositiveZ => [0, 1, 2, 2, 1, 3],
        }
    }
}

#[derive(Default)]
struct TerrainMeshBuffers {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    tangents: Vec<[f32; 4]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    shared_vertex_indices: HashMap<u64, u32>,
}

impl TerrainMeshBuffers {
    fn push_quad(
        &mut self,
        positions: [[f32; 3]; 4],
        normals: [[f32; 3]; 4],
        tangents: [[f32; 4]; 4],
        uvs: [[f32; 2]; 4],
        winding: QuadWinding,
    ) {
        let base = self.positions.len() as u32;
        self.positions.extend(positions);
        self.normals.extend(normals);
        self.tangents.extend(tangents);
        self.uvs.extend(uvs);
        self.indices
            .extend(winding.indices().into_iter().map(|index| base + index));
    }

    fn push_quad_shared(
        &mut self,
        positions: [[f32; 3]; 4],
        normals: [[f32; 3]; 4],
        tangents: [[f32; 4]; 4],
        uvs: [[f32; 2]; 4],
        vertex_keys: [u64; 4],
        winding: QuadWinding,
    ) {
        let mut quad_indices = [0_u32; 4];
        for index in 0..4 {
            let vertex_index =
                if let Some(&cached) = self.shared_vertex_indices.get(&vertex_keys[index]) {
                    cached
                } else {
                    let vertex_index = self.positions.len() as u32;
                    self.positions.push(positions[index]);
                    self.normals.push(normals[index]);
                    self.tangents.push(tangents[index]);
                    self.uvs.push(uvs[index]);
                    self.shared_vertex_indices
                        .insert(vertex_keys[index], vertex_index);
                    vertex_index
                };
            quad_indices[index] = vertex_index;
        }
        self.indices.extend(
            winding
                .indices()
                .into_iter()
                .map(|index| quad_indices[index as usize]),
        );
    }

    fn into_mesh(self, usage: RenderAssetUsages) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, usage);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, self.tangents);
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }
}

/// Stable collision-vertex key combining the regular terrain-grid vertex with its
/// discrete vertical surface offset. UV seams do not affect collider vertex sharing.
fn collision_vertex_key(vertex_index: usize, surface_offset: f32) -> u64 {
    ((vertex_index as u64) << 32) | u64::from(surface_offset.to_bits())
}

fn append_collider_quad_shared(
    positions: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
    shared_vertex_indices: &mut HashMap<u64, u32>,
    quad: [[f32; 3]; 4],
    vertex_keys: [u64; 4],
    winding: QuadWinding,
) {
    let mut quad_indices = [0_u32; 4];
    for index in 0..4 {
        let vertex_index = if let Some(&cached) = shared_vertex_indices.get(&vertex_keys[index]) {
            cached
        } else {
            let vertex_index = positions.len() as u32;
            positions.push(quad[index]);
            shared_vertex_indices.insert(vertex_keys[index], vertex_index);
            vertex_index
        };
        quad_indices[index] = vertex_index;
    }
    indices.extend(
        winding
            .indices()
            .into_iter()
            .map(|index| quad_indices[index as usize]),
    );
}

fn append_collider_quad(
    positions: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
    quad: [[f32; 3]; 4],
    winding: QuadWinding,
) {
    let base = positions.len() as u32;
    positions.extend(quad);
    indices.extend(winding.indices().into_iter().map(|index| base + index));
}

/// Build an independently offset top quad for every material column. Shared vertices are not
/// suitable for excavation: averaging adjacent cut depths turns a discrete 0.25 m cut into a
/// shallow depression. Duplicated face vertices let the mesher close each real height step with
/// a vertical, geology-aware wall while retaining smooth normals over the natural heightfield.
fn build_terrain_meshes(
    data: &TerrainChunkData,
    block_world: &BlockWorld,
    config: &RuntimeConfig,
    grid: GridSpec,
    parameters: &TerrainParameters<'_>,
) -> (Vec<(String, Mesh)>, Mesh) {
    let cell_size = grid.cell_size_world_units() as f32;
    let cell_size_world = grid.cell_size_world_units();
    let absolute_origin = grid.origin_absolute_world_units();
    let chunk_origin_x = absolute_origin.x + data.start_cell[0] as f64 * cell_size_world;
    let chunk_origin_z = absolute_origin.z + data.start_cell[1] as f64 * cell_size_world;
    let base_height = parameters.base_height_m;
    let vertex_edge = CHUNK_CELLS as usize + 1;
    let mut vertex_frames = Vec::with_capacity(vertex_edge * vertex_edge);
    for vertex_z in 0..vertex_edge {
        for vertex_x in 0..vertex_edge {
            vertex_frames.push(terrain_vertex_frame(data, vertex_x, vertex_z, cell_size));
        }
    }

    let mut groups = HashMap::<String, TerrainMeshBuffers>::new();
    let mut collider_positions = Vec::with_capacity(vertex_edge * vertex_edge);
    let mut collider_top_vertex_indices = HashMap::with_capacity(vertex_edge * vertex_edge);
    let mut collider_indices = Vec::with_capacity(128 * 128 * 6);

    for z in 0..128_usize {
        for x in 0..128_usize {
            let cell_x = data.start_cell[0] + x as i64;
            let cell_z = data.start_cell[1] + z as i64;
            let cell = [cell_x, cell_z];
            let excavation = block_world.excavation_depth(cell_x, cell_z);
            let overlay_height = block_world.column_height(cell_x, cell_z, config);
            let surface_offset = -excavation + overlay_height;
            let biome = &parameters.biomes[data.biome_sample(x, z)];
            let generated_block_id =
                if data.material_sample(x, z) == 1 || excavation >= data.soil_depth_sample(x, z) {
                    biome.rock_block_id.as_str()
                } else {
                    biome.surface_block_id.as_str()
                };
            let block_id = block_world
                .top_block_id(cell_x, cell_z)
                .filter(|id| config.blocks.blocks.contains_key(*id))
                .unwrap_or(generated_block_id);

            let positions = [
                terrain_vertex_position(data, x, z, surface_offset, base_height, cell_size),
                terrain_vertex_position(data, x, z + 1, surface_offset, base_height, cell_size),
                terrain_vertex_position(data, x + 1, z, surface_offset, base_height, cell_size),
                terrain_vertex_position(data, x + 1, z + 1, surface_offset, base_height, cell_size),
            ];
            let frame_indices = [
                z * vertex_edge + x,
                (z + 1) * vertex_edge + x,
                z * vertex_edge + x + 1,
                (z + 1) * vertex_edge + x + 1,
            ];
            let normals = frame_indices.map(|index| vertex_frames[index].0);
            let tangents = frame_indices.map(|index| vertex_frames[index].1);
            let vertex_keys =
                frame_indices.map(|index| collision_vertex_key(index, surface_offset));
            // Match top-face scale to the material's configured world-space texture period.
            // The same world-aligned mapping is used for sidewalls, so parallax displacement
            // has the intended physical scale and remains continuous across chunk boundaries.
            let texture_scale = block_texture_scale(config, block_id);
            let local_x_world = x as f64 * cell_size_world;
            let local_z_world = z as f64 * cell_size_world;
            let uvs = [
                world_aligned_material_uv(
                    chunk_origin_x,
                    chunk_origin_z,
                    local_x_world,
                    local_z_world,
                    texture_scale,
                ),
                world_aligned_material_uv(
                    chunk_origin_x,
                    chunk_origin_z,
                    local_x_world,
                    local_z_world + cell_size_world,
                    texture_scale,
                ),
                world_aligned_material_uv(
                    chunk_origin_x,
                    chunk_origin_z,
                    local_x_world + cell_size_world,
                    local_z_world,
                    texture_scale,
                ),
                world_aligned_material_uv(
                    chunk_origin_x,
                    chunk_origin_z,
                    local_x_world + cell_size_world,
                    local_z_world + cell_size_world,
                    texture_scale,
                ),
            ];
            groups
                .entry(block_id.to_owned())
                .or_default()
                .push_quad_shared(
                    positions,
                    normals,
                    tangents,
                    uvs,
                    vertex_keys,
                    QuadWinding::Up,
                );
            // Physics geometry remains position-shared; it has no UV seam requirement.
            append_collider_quad_shared(
                &mut collider_positions,
                &mut collider_indices,
                &mut collider_top_vertex_indices,
                positions,
                vertex_keys,
                QuadWinding::Up,
            );

            // Emit each undirected edge once: the west/south cell owns its +X/+Z boundary.
            // A neighboring chunk's sample halo supplies the exact shared edge heights, while
            // the outside face's biome profile is sampled deterministically from absolute space.
            let east_cell = [cell_x + 1, cell_z];
            let east_excavation = block_world.excavation_depth(east_cell[0], east_cell[1]);
            let east_overlay = block_world.column_height(east_cell[0], east_cell[1], config);
            append_boundary_wall(
                TerrainCellEdge::PositiveX,
                cell,
                east_cell,
                excavation,
                surface_offset,
                east_excavation,
                -east_excavation + east_overlay,
                data,
                block_world,
                config,
                grid,
                parameters,
                chunk_origin_x,
                chunk_origin_z,
                &mut groups,
                &mut collider_positions,
                &mut collider_indices,
            );

            let north_cell = [cell_x, cell_z + 1];
            let north_excavation = block_world.excavation_depth(north_cell[0], north_cell[1]);
            let north_overlay = block_world.column_height(north_cell[0], north_cell[1], config);
            append_boundary_wall(
                TerrainCellEdge::PositiveZ,
                cell,
                north_cell,
                excavation,
                surface_offset,
                north_excavation,
                -north_excavation + north_overlay,
                data,
                block_world,
                config,
                grid,
                parameters,
                chunk_origin_x,
                chunk_origin_z,
                &mut groups,
                &mut collider_positions,
                &mut collider_indices,
            );
        }
    }

    let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
    let mut collider = Mesh::new(PrimitiveTopology::TriangleList, usage);
    collider.insert_attribute(Mesh::ATTRIBUTE_POSITION, collider_positions);
    collider.insert_indices(Indices::U32(collider_indices));

    let mut surface_meshes = Vec::new();
    let mut material_groups = groups.into_iter().collect::<Vec<_>>();
    material_groups.sort_by(|left, right| left.0.cmp(&right.0));
    for (block_id, buffers) in material_groups {
        surface_meshes.push((block_id, buffers.into_mesh(usage)));
    }

    (surface_meshes, collider)
}

fn terrain_vertex_position(
    data: &TerrainChunkData,
    vertex_x: usize,
    vertex_z: usize,
    surface_offset: f32,
    base_height: f32,
    cell_size: f32,
) -> [f32; 3] {
    [
        vertex_x as f32 * cell_size,
        data.height_sample(vertex_x + 1, vertex_z + 1) + surface_offset - base_height,
        vertex_z as f32 * cell_size,
    ]
}

fn terrain_vertex_frame(
    data: &TerrainChunkData,
    vertex_x: usize,
    vertex_z: usize,
    cell_size: f32,
) -> ([f32; 3], [f32; 4]) {
    let sample_x = vertex_x + 1;
    let sample_z = vertex_z + 1;
    let left = data.height_sample(sample_x - 1, sample_z);
    let right = data.height_sample(sample_x + 1, sample_z);
    let back = data.height_sample(sample_x, sample_z - 1);
    let front = data.height_sample(sample_x, sample_z + 1);
    let dhdx = (right - left) / (2.0 * cell_size);
    let dhdz = (front - back) / (2.0 * cell_size);
    let normal = Vec3::new(-dhdx, 1.0, -dhdz).normalize_or_zero();
    let tangent = Vec3::new(1.0, dhdx, 0.0).normalize_or_zero();
    (normal.to_array(), [tangent.x, tangent.y, tangent.z, -1.0])
}

fn block_texture_scale(config: &RuntimeConfig, block_id: &str) -> f32 {
    config
        .blocks
        .blocks
        .get(block_id)
        .map_or(1.0, |definition| definition.textures.texture_scale_m)
}

#[allow(clippy::too_many_arguments)]
fn append_boundary_wall(
    edge: TerrainCellEdge,
    current_cell: [i64; 2],
    neighbor_cell: [i64; 2],
    current_excavation: f32,
    current_offset: f32,
    neighbor_excavation: f32,
    neighbor_offset: f32,
    data: &TerrainChunkData,
    block_world: &BlockWorld,
    config: &RuntimeConfig,
    grid: GridSpec,
    parameters: &TerrainParameters<'_>,
    chunk_origin_x: f64,
    chunk_origin_z: f64,
    groups: &mut HashMap<String, TerrainMeshBuffers>,
    collider_positions: &mut Vec<[f32; 3]>,
    collider_indices: &mut Vec<u32>,
) {
    if (current_offset - neighbor_offset).abs() <= 1.0e-4 {
        return;
    }
    let (high_cell, high_excavation, low_offset, high_offset, high_is_current) =
        if current_offset > neighbor_offset {
            (
                current_cell,
                current_excavation,
                neighbor_offset,
                current_offset,
                true,
            )
        } else {
            (
                neighbor_cell,
                neighbor_excavation,
                current_offset,
                neighbor_offset,
                false,
            )
        };

    let geology = terrain_cell_geology(data, high_cell, grid, parameters);
    let biome = &parameters.biomes[geology.biome_index];
    let overlay_layers = block_world
        .column(high_cell[0], high_cell[1])
        .unwrap_or(&[]);
    let segments = geological_sidewall_segments(
        low_offset,
        high_offset,
        high_excavation,
        overlay_layers,
        &config.blocks.blocks,
        geology.soil_depth_m,
        geology.naturally_exposed_rock,
        &biome.surface_block_id,
        &biome.rock_block_id,
    );
    if segments.is_empty() {
        return;
    }

    let local_x = (current_cell[0] - data.start_cell[0]) as usize;
    let local_z = (current_cell[1] - data.start_cell[1]) as usize;
    let (
        start,
        end,
        base_start,
        base_end,
        along_start,
        along_end,
        normal,
        tangent,
        handedness,
        winding,
    ) = match edge {
        TerrainCellEdge::PositiveX => {
            let cell_size = grid.cell_size_world_units() as f32;
            let edge_x = (local_x + 1) as f32 * cell_size;
            let start_z = local_z as f32 * cell_size;
            let end_z = (local_z + 1) as f32 * cell_size;
            let sign = if high_is_current { 1.0 } else { -1.0 };
            (
                [edge_x, 0.0, start_z],
                [edge_x, 0.0, end_z],
                data.height_sample(local_x + 2, local_z + 1),
                data.height_sample(local_x + 2, local_z + 2),
                chunk_origin_z + local_z as f64 * grid.cell_size_world_units(),
                chunk_origin_z + (local_z + 1) as f64 * grid.cell_size_world_units(),
                Vec3::X * sign,
                Vec3::Z,
                -sign,
                if sign > 0.0 {
                    QuadWinding::PositiveX
                } else {
                    QuadWinding::NegativeX
                },
            )
        }
        TerrainCellEdge::PositiveZ => {
            let cell_size = grid.cell_size_world_units() as f32;
            let start_x = local_x as f32 * cell_size;
            let end_x = (local_x + 1) as f32 * cell_size;
            let edge_z = (local_z + 1) as f32 * cell_size;
            let sign = if high_is_current { 1.0 } else { -1.0 };
            (
                [start_x, 0.0, edge_z],
                [end_x, 0.0, edge_z],
                data.height_sample(local_x + 1, local_z + 2),
                data.height_sample(local_x + 2, local_z + 2),
                chunk_origin_x + local_x as f64 * grid.cell_size_world_units(),
                chunk_origin_x + (local_x + 1) as f64 * grid.cell_size_world_units(),
                Vec3::Z * sign,
                Vec3::X,
                sign,
                if sign > 0.0 {
                    QuadWinding::PositiveZ
                } else {
                    QuadWinding::NegativeZ
                },
            )
        }
    };

    for (block_id, bottom_offset, top_offset) in segments {
        let bottom_start_y = base_start + bottom_offset - parameters.base_height_m;
        let bottom_end_y = base_end + bottom_offset - parameters.base_height_m;
        let top_start_y = base_start + top_offset - parameters.base_height_m;
        let top_end_y = base_end + top_offset - parameters.base_height_m;
        let quad = [
            [start[0], bottom_start_y, start[2]],
            [end[0], bottom_end_y, end[2]],
            [start[0], top_start_y, start[2]],
            [end[0], top_end_y, end[2]],
        ];
        let normal_array = normal.to_array();
        let tangent_array = [tangent.x, tangent.y, tangent.z, handedness];
        let normals = [normal_array; 4];
        let tangents = [tangent_array; 4];
        let texture_scale = block_texture_scale(config, &block_id);
        let uv_origin_y = f64::from(base_start + bottom_offset);
        let along_length = along_end - along_start;
        let bottom_end_y = f64::from(base_end + bottom_offset);
        let top_start_y = f64::from(base_start + top_offset);
        let top_end_y = f64::from(base_end + top_offset);
        let uvs = [
            world_aligned_material_uv(along_start, uv_origin_y, 0.0, 0.0, texture_scale),
            world_aligned_material_uv(
                along_start,
                uv_origin_y,
                along_length,
                bottom_end_y - uv_origin_y,
                texture_scale,
            ),
            world_aligned_material_uv(
                along_start,
                uv_origin_y,
                0.0,
                top_start_y - uv_origin_y,
                texture_scale,
            ),
            world_aligned_material_uv(
                along_start,
                uv_origin_y,
                along_length,
                top_end_y - uv_origin_y,
                texture_scale,
            ),
        ];
        groups
            .entry(block_id)
            .or_default()
            .push_quad(quad, normals, tangents, uvs, winding);
        append_collider_quad(collider_positions, collider_indices, quad, winding);
    }
}

fn terrain_cell_geology(
    data: &TerrainChunkData,
    cell: [i64; 2],
    grid: GridSpec,
    parameters: &TerrainParameters<'_>,
) -> generation::SurfaceGeology {
    let local_x = cell[0] - data.start_cell[0];
    let local_z = cell[1] - data.start_cell[1];
    if (0..CHUNK_CELLS).contains(&local_x) && (0..CHUNK_CELLS).contains(&local_z) {
        let x = local_x as usize;
        let z = local_z as usize;
        return generation::SurfaceGeology {
            biome_index: data.biome_sample(x, z),
            naturally_exposed_rock: data.material_sample(x, z) == 1,
            soil_depth_m: data.soil_depth_sample(x, z),
        };
    }

    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    let world_x = origin.x + cell[0] as f64 * cell_size + cell_size * 0.5;
    let world_z = origin.z + cell[1] as f64 * cell_size + cell_size * 0.5;
    generation::sample_surface_geology(parameters, world_x, world_z, cell_size)
}

#[allow(clippy::too_many_arguments)]
fn geological_sidewall_segments(
    low_offset: f32,
    high_offset: f32,
    high_excavation: f32,
    overlay_layers: &[BlockParcel],
    block_definitions: &BTreeMap<String, crate::config::schema::BlockDefinition>,
    soil_depth_m: f32,
    naturally_exposed_rock: bool,
    soil_block_id: &str,
    rock_block_id: &str,
) -> Vec<(String, f32, f32)> {
    if !low_offset.is_finite()
        || !high_offset.is_finite()
        || !high_excavation.is_finite()
        || !soil_depth_m.is_finite()
        || high_offset <= low_offset
    {
        return Vec::new();
    }

    let mut segments = Vec::new();
    let floor_offset = -high_excavation;
    let geology_top = high_offset.min(floor_offset);
    if geology_top > low_offset {
        if naturally_exposed_rock {
            segments.push((rock_block_id.to_owned(), low_offset, geology_top));
        } else {
            let rock_boundary_offset = -soil_depth_m;
            let rock_top = geology_top.min(rock_boundary_offset);
            if rock_top > low_offset {
                segments.push((rock_block_id.to_owned(), low_offset, rock_top));
            }
            let soil_bottom = low_offset.max(rock_boundary_offset);
            if geology_top > soil_bottom {
                segments.push((soil_block_id.to_owned(), soil_bottom, geology_top));
            }
        }
    }

    let mut layer_bottom = floor_offset;
    for parcel in overlay_layers {
        let Some(definition) = block_definitions.get(&parcel.block_id) else {
            continue;
        };
        if !parcel.mass_units.is_finite()
            || parcel.mass_units <= 0.0
            || !definition.mass_per_placement.is_finite()
            || definition.mass_per_placement <= 0.0
            || !definition.height_per_placement_m.is_finite()
            || definition.height_per_placement_m <= 0.0
        {
            continue;
        }
        let layer_height = definition.height_per_placement_m
            * (parcel.mass_units / f64::from(definition.mass_per_placement)) as f32;
        if !layer_height.is_finite() || layer_height <= 0.0 {
            continue;
        }
        let layer_top = layer_bottom + layer_height;
        let clipped_bottom = low_offset.max(layer_bottom);
        let clipped_top = high_offset.min(layer_top);
        if clipped_top > clipped_bottom {
            segments.push((parcel.block_id.clone(), clipped_bottom, clipped_top));
        }
        layer_bottom = layer_top;
    }

    segments.sort_by(|left, right| {
        left.1
            .total_cmp(&right.1)
            .then_with(|| left.2.total_cmp(&right.2))
            .then_with(|| left.0.cmp(&right.0))
    });
    segments
}

fn world_aligned_material_uv(
    origin_along_world: f64,
    origin_world_y: f64,
    local_along_world: f64,
    local_world_y: f64,
    texture_scale_m: f32,
) -> [f32; 2] {
    let period = if texture_scale_m.is_finite() && texture_scale_m > 0.0 {
        f64::from(texture_scale_m)
    } else {
        1.0
    };
    [
        ((origin_along_world.rem_euclid(period) + local_along_world) / period) as f32,
        ((origin_world_y.rem_euclid(period) + local_world_y) / period) as f32,
    ]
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
    fn top_faces_use_configured_world_texture_scale_and_share_uv_edges() {
        let normals = [[0.0, 1.0, 0.0]; 4];
        let tangents = [[1.0, 0.0, 0.0, -1.0]; 4];
        let texture_scale = 0.8_f32;
        let cell_size = 0.25_f64;
        let left_positions = [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.25],
            [0.25, 0.0, 0.0],
            [0.25, 0.0, 0.25],
        ];
        let right_positions = [
            [0.25, 0.0, 0.0],
            [0.25, 0.0, 0.25],
            [0.5, 0.0, 0.0],
            [0.5, 0.0, 0.25],
        ];
        let left_uvs = [
            world_aligned_material_uv(0.0, 0.0, 0.0, 0.0, texture_scale),
            world_aligned_material_uv(0.0, 0.0, 0.0, cell_size, texture_scale),
            world_aligned_material_uv(0.0, 0.0, cell_size, 0.0, texture_scale),
            world_aligned_material_uv(0.0, 0.0, cell_size, cell_size, texture_scale),
        ];
        let right_uvs = [
            world_aligned_material_uv(0.0, 0.0, cell_size, 0.0, texture_scale),
            world_aligned_material_uv(0.0, 0.0, cell_size, cell_size, texture_scale),
            world_aligned_material_uv(0.0, 0.0, 2.0 * cell_size, 0.0, texture_scale),
            world_aligned_material_uv(0.0, 0.0, 2.0 * cell_size, cell_size, texture_scale),
        ];
        let left_keys = [0, 129, 1, 130].map(|index| collision_vertex_key(index, 0.0));
        let right_keys = [1, 130, 2, 131].map(|index| collision_vertex_key(index, 0.0));
        let mut buffers = TerrainMeshBuffers::default();
        buffers.push_quad_shared(
            left_positions,
            normals,
            tangents,
            left_uvs,
            left_keys,
            QuadWinding::Up,
        );
        buffers.push_quad_shared(
            right_positions,
            normals,
            tangents,
            right_uvs,
            right_keys,
            QuadWinding::Up,
        );

        let expected_cell_uv_span = cell_size as f32 / texture_scale;
        assert_eq!(buffers.positions.len(), 6);
        assert_eq!(buffers.positions[2], right_positions[0]);
        assert_eq!(buffers.uvs[1], [0.0, expected_cell_uv_span]);
        assert_eq!(buffers.uvs[2], [expected_cell_uv_span, 0.0]);
        assert_eq!(buffers.uvs[4], [2.0 * expected_cell_uv_span, 0.0]);
        assert_eq!(buffers.indices, vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5]);
        assert!((left_uvs[2][0] - left_uvs[0][0] - expected_cell_uv_span).abs() < 1.0e-6);
        assert!((right_uvs[2][0] - right_uvs[0][0] - expected_cell_uv_span).abs() < 1.0e-6);
        assert!((left_uvs[1][1] - left_uvs[0][1] - expected_cell_uv_span).abs() < 1.0e-6);
        assert!((right_uvs[1][1] - right_uvs[0][1] - expected_cell_uv_span).abs() < 1.0e-6);
    }

    #[test]
    fn top_face_uv_phase_is_continuous_across_chunk_boundaries() {
        let texture_scale = 0.7_f32;
        let chunk_edge_world = 128.0 * 0.25;
        let before = world_aligned_material_uv(0.0, 0.0, chunk_edge_world, 8.0, texture_scale);
        let after = world_aligned_material_uv(chunk_edge_world, 0.0, 0.0, 8.0, texture_scale);

        assert!((before[0].fract() - after[0].fract()).abs() < 1.0e-5);
        assert!((before[1].fract() - after[1].fract()).abs() < 1.0e-5);
    }

    #[test]
    fn uniform_chunk_top_faces_share_the_129_by_129_grid() {
        const CELLS: usize = 128;
        let mut buffers = TerrainMeshBuffers::default();
        let normals = [[0.0, 1.0, 0.0]; 4];
        let tangents = [[1.0, 0.0, 0.0, -1.0]; 4];
        let vertex_edge = CELLS + 1;

        for z in 0..CELLS {
            for x in 0..CELLS {
                let vertex_indices = [
                    z * vertex_edge + x,
                    (z + 1) * vertex_edge + x,
                    z * vertex_edge + x + 1,
                    (z + 1) * vertex_edge + x + 1,
                ];
                let positions = [
                    [x as f32 * 0.25, 0.0, z as f32 * 0.25],
                    [x as f32 * 0.25, 0.0, (z + 1) as f32 * 0.25],
                    [(x + 1) as f32 * 0.25, 0.0, z as f32 * 0.25],
                    [(x + 1) as f32 * 0.25, 0.0, (z + 1) as f32 * 0.25],
                ];
                let cell_size = 0.25_f64;
                let texture_scale = 0.8_f32;
                let uvs = [
                    world_aligned_material_uv(
                        0.0,
                        0.0,
                        x as f64 * cell_size,
                        z as f64 * cell_size,
                        texture_scale,
                    ),
                    world_aligned_material_uv(
                        0.0,
                        0.0,
                        x as f64 * cell_size,
                        (z + 1) as f64 * cell_size,
                        texture_scale,
                    ),
                    world_aligned_material_uv(
                        0.0,
                        0.0,
                        (x + 1) as f64 * cell_size,
                        z as f64 * cell_size,
                        texture_scale,
                    ),
                    world_aligned_material_uv(
                        0.0,
                        0.0,
                        (x + 1) as f64 * cell_size,
                        (z + 1) as f64 * cell_size,
                        texture_scale,
                    ),
                ];
                let keys = vertex_indices.map(|index| collision_vertex_key(index, 0.0));
                buffers.push_quad_shared(positions, normals, tangents, uvs, keys, QuadWinding::Up);
            }
        }

        assert_eq!(buffers.positions.len(), vertex_edge * vertex_edge);
        assert!((buffers.uvs.last().expect("last top UV")[0] - 40.0).abs() < 1.0e-5);
        assert_eq!(buffers.indices.len(), CELLS * CELLS * 6);
    }

    #[test]
    fn collision_top_vertices_stay_shared_but_height_steps_do_not_weld() {
        let left_positions = [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.25],
            [0.25, 0.0, 0.0],
            [0.25, 0.0, 0.25],
        ];
        let right_positions = [
            [0.25, 0.0, 0.0],
            [0.25, 0.0, 0.25],
            [0.5, 0.0, 0.0],
            [0.5, 0.0, 0.25],
        ];
        let left_keys = [0, 129, 1, 130].map(|index| collision_vertex_key(index, 0.0));
        let right_keys = [1, 130, 2, 131].map(|index| collision_vertex_key(index, 0.0));
        let elevated_keys = [1, 130, 2, 131].map(|index| collision_vertex_key(index, 0.25));

        let mut collider_positions = Vec::new();
        let mut collider_indices = Vec::new();
        let mut shared_vertex_indices = HashMap::new();
        append_collider_quad_shared(
            &mut collider_positions,
            &mut collider_indices,
            &mut shared_vertex_indices,
            left_positions,
            left_keys,
            QuadWinding::Up,
        );
        append_collider_quad_shared(
            &mut collider_positions,
            &mut collider_indices,
            &mut shared_vertex_indices,
            right_positions,
            right_keys,
            QuadWinding::Up,
        );
        assert_eq!(collider_positions.len(), 6);

        let elevated_positions = right_positions.map(|mut position| {
            position[1] += 0.25;
            position
        });
        append_collider_quad_shared(
            &mut collider_positions,
            &mut collider_indices,
            &mut shared_vertex_indices,
            elevated_positions,
            elevated_keys,
            QuadWinding::Up,
        );
        assert_eq!(collider_positions.len(), 10);
        assert_eq!(collider_indices.len(), 18);
    }

    #[test]
    fn chunk_world_size_is_exactly_thirty_two_metres() {
        assert_eq!(CHUNK_CELLS as f64 * 0.25, 32.0);
    }
    #[test]
    fn excavation_sidewalls_split_soil_and_rock_at_the_profile_boundary() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let segments = geological_sidewall_segments(
            -2.0,
            0.0,
            0.0,
            &[],
            &catalog.blocks,
            1.5,
            false,
            "dirt",
            "stone",
        );
        assert_eq!(
            segments,
            vec![
                ("stone".to_owned(), -2.0, -1.5),
                ("dirt".to_owned(), -1.5, 0.0),
            ]
        );
    }

    #[test]
    fn naturally_exposed_sidewalls_remain_rock_through_the_full_cut_depth() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let segments = geological_sidewall_segments(
            -3.0,
            0.0,
            0.0,
            &[],
            &catalog.blocks,
            2.0,
            true,
            "dirt",
            "stone",
        );
        assert_eq!(segments, vec![("stone".to_owned(), -3.0, 0.0)]);
    }

    #[test]
    fn overlay_sidewalls_retain_each_data_driven_parcel_material() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let overlays = [
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 0.25,
            },
            BlockParcel {
                block_id: "stone".to_owned(),
                mass_units: 0.25,
            },
        ];
        let segments = geological_sidewall_segments(
            0.1,
            0.425,
            0.0,
            &overlays,
            &catalog.blocks,
            2.0,
            false,
            "dirt",
            "stone",
        );
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].0, "dirt");
        assert!((segments[0].1 - 0.1).abs() < 1.0e-6);
        assert!((segments[0].2 - 0.175).abs() < 1.0e-6);
        assert_eq!(segments[1].0, "stone");
        assert!((segments[1].1 - 0.175).abs() < 1.0e-6);
        assert!((segments[1].2 - 0.425).abs() < 1.0e-6);
    }

    #[test]
    fn sidewall_winding_faces_the_low_column_without_reversing_top_faces() {
        let a = Vec3::ZERO;
        let bottom_end = Vec3::Z;
        let top_start = Vec3::Y;
        let positive_x = (top_start - a).cross(bottom_end - a);
        let negative_x = (bottom_end - a).cross(top_start - a);
        let top_positive_y = Vec3::Z.cross(Vec3::X);
        assert!(positive_x.dot(Vec3::X) > 0.0);
        assert!(negative_x.dot(-Vec3::X) > 0.0);
        assert!(top_positive_y.dot(Vec3::Y) > 0.0);
        assert_eq!(QuadWinding::PositiveX.indices(), [0, 2, 1, 1, 2, 3]);
        assert_eq!(QuadWinding::NegativeX.indices(), [0, 1, 2, 2, 1, 3]);
    }
    #[test]
    fn material_uvs_remain_world_aligned_and_repeat_by_texture_period() {
        let scale = 0.8_f32;
        let start = world_aligned_material_uv(0.75, -3.5, 0.0, 0.0, scale);
        let end = world_aligned_material_uv(0.75, -3.5, 0.25, 0.0, scale);
        let upper = world_aligned_material_uv(0.75, -3.5, 0.0, 0.2, scale);

        assert!((end[0] - start[0] - 0.25 / scale).abs() < 1.0e-6);
        assert!((upper[1] - start[1] - 0.2 / scale).abs() < 1.0e-6);
        assert!(end[0] > start[0]);
        assert!(upper[1] > start[1]);
    }
}
