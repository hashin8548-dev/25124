use std::fs;

use anyhow::{Result, ensure};
use avian3d::prelude::Collider;
use bevy::{math::DVec3, prelude::*};

use crate::{
    config::{
        BodyType, ChunkFile, ComponentCatalog, RuntimeConfig, WorldDimension, WorldGeneration,
        validate_chunk_file,
    },
    grid::GridSpec,
    terrain::TerrainChunkRoot,
};

const SPAWN_CLEARANCE_M: f64 = 0.1;
const REGION_EDGE_CELLS: i64 = crate::terrain::TERRAIN_REGION_EDGE_CELLS;
const SPAWN_REGION_MARGIN_CELLS: i64 = 32;

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct WorldSpawnCoordinationSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorldSpawnStage {
    WorldCreated,
    SpawnResolved,
    TerrainRequested,
    ColliderReady,
    PlayerSpawned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpawnProvider {
    VoxelTerrain,

    Legacy,
}

#[derive(Clone, Copy, Debug)]
struct SpawnRequest {
    candidate_absolute: DVec3,
    provider: SpawnProvider,
    region: [i64; 2],
    preserve_authored_y: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedWorldSpawn {
    pub(crate) feet_absolute: DVec3,
    pub(crate) voxel_support: Option<([i64; 2], crate::voxel::DimensionBounds)>,
    pub(crate) requested_absolute: DVec3,
}

#[derive(Clone, Debug, PartialEq)]
struct WorldSpawnFingerprint {
    world_id: String,
    generation: Option<WorldGeneration>,
    dimension: Option<WorldDimension>,
    spawn_position_m: Option<[f64; 3]>,
    grid: GridSpec,
}

#[derive(Resource, Clone, Copy, Debug)]
pub(crate) struct WorldSpawnDefaults {
    pub(crate) legacy_position_m: [f32; 3],
    pub(crate) capsule_radius_m: f32,
    pub(crate) capsule_height_m: f32,
}

impl Default for WorldSpawnDefaults {
    fn default() -> Self {
        Self {
            legacy_position_m: [0.0, 2.5, 0.0],
            capsule_radius_m: 0.32,
            capsule_height_m: 2.0,
        }
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WorldSpawnPlayer {
    pub(crate) session_id: u64,
}

#[derive(Resource, Default, Debug)]
pub(crate) struct WorldSpawnCoordinator {
    session_id: u64,
    was_simulating: bool,
    fingerprint: Option<WorldSpawnFingerprint>,
    stage: Option<WorldSpawnStage>,
    request: Option<SpawnRequest>,
    resolved: Option<ResolvedWorldSpawn>,
    last_error: Option<String>,
    terrain_request_logged: bool,
    collider_wait_diagnostic_logged: bool,
    camera_handoff_complete: bool,
}

impl WorldSpawnCoordinator {
    pub(crate) fn stage(&self) -> Option<WorldSpawnStage> {
        self.stage
    }

    pub(crate) fn session_id(&self) -> u64 {
        self.session_id
    }

    pub(crate) fn resolved(&self) -> Option<ResolvedWorldSpawn> {
        self.resolved
    }

    /// Keep streaming pinned to the spawn candidate until the camera has actually
    /// followed the newly spawned player. Once handed off, never retarget to the old spawn.
    pub(crate) fn stream_focus(&mut self, camera_absolute: DVec3) -> Option<DVec3> {
        let request = self.request?;
        match self.stage {
            Some(WorldSpawnStage::PlayerSpawned) => {
                if self.camera_handoff_complete {
                    return None;
                }

                let camera_distance = (camera_absolute.x - request.candidate_absolute.x)
                    .hypot(camera_absolute.z - request.candidate_absolute.z);
                if camera_distance <= 16.0 {
                    self.camera_handoff_complete = true;
                    None
                } else {
                    Some(request.candidate_absolute)
                }
            }
            Some(WorldSpawnStage::WorldCreated) | None => None,
            Some(_) => Some(request.candidate_absolute),
        }
    }

    pub(crate) fn mark_player_spawned(&mut self, session_id: u64) -> bool {
        if session_id != self.session_id || self.stage != Some(WorldSpawnStage::ColliderReady) {
            return false;
        }
        self.stage = Some(WorldSpawnStage::PlayerSpawned);
        self.camera_handoff_complete = false;
        true
    }

    pub(crate) fn retry_after_death(&mut self) {
        if self.stage != Some(WorldSpawnStage::PlayerSpawned) {
            return;
        }
        self.resolved = None;
        self.camera_handoff_complete = false;
        self.stage = self.request.map(|request| match request.provider {
            SpawnProvider::VoxelTerrain => WorldSpawnStage::TerrainRequested,
            SpawnProvider::Legacy => WorldSpawnStage::ColliderReady,
        });
    }

    fn begin_session(&mut self, fingerprint: WorldSpawnFingerprint) {
        self.session_id = self.session_id.wrapping_add(1).max(1);
        self.fingerprint = Some(fingerprint);
        self.stage = Some(WorldSpawnStage::WorldCreated);
        self.request = None;
        self.resolved = None;
        self.last_error = None;
        self.terrain_request_logged = false;
        self.collider_wait_diagnostic_logged = false;
        self.camera_handoff_complete = false;
    }

    fn leave_simulation(&mut self) {
        self.was_simulating = false;
        self.fingerprint = None;
        self.stage = None;
        self.request = None;
        self.resolved = None;
        self.last_error = None;
        self.terrain_request_logged = false;
        self.collider_wait_diagnostic_logged = false;
        self.camera_handoff_complete = false;
    }
}

fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn seeded_region_offset(seed: u64, salt: u64) -> i64 {
    SPAWN_REGION_MARGIN_CELLS
        + (splitmix64(seed ^ salt) % (REGION_EDGE_CELLS - 2 * SPAWN_REGION_MARGIN_CELLS) as u64)
            as i64
}

fn deterministic_generation_anchor(seed: u64, grid: GridSpec, y: f64) -> DVec3 {
    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    DVec3::new(
        origin.x + (seeded_region_offset(seed, 0x243f_6a88_85a3_08d3) as f64 + 0.5) * cell_size,
        y,
        origin.z + (seeded_region_offset(seed, 0x1319_8a2e_0370_7344) as f64 + 0.5) * cell_size,
    )
}

fn region_coordinate(position: DVec3, grid: GridSpec) -> Result<[i64; 2]> {
    let cell = grid.world_to_cell(position)?;
    Ok([
        cell.x.div_euclid(REGION_EDGE_CELLS),
        cell.z.div_euclid(REGION_EDGE_CELLS),
    ])
}

fn select_spawn_request(
    runtime: &RuntimeConfig,
    defaults: WorldSpawnDefaults,
    grid: GridSpec,
) -> Result<SpawnRequest> {
    let explicit = runtime.world.spawn_position_m.map(DVec3::from_array);
    let legacy = DVec3::from_array(defaults.legacy_position_m.map(f64::from));

    let (candidate_absolute, provider) = match runtime.world.generation.as_ref() {
        Some(WorldGeneration::VoxelTerrain { settings }) => {
            let dimension = runtime.world.dimension.ok_or_else(|| {
                anyhow::anyhow!("VoxelTerrain spawn resolution requires world dimension bounds")
            })?;
            let anchor_y =
                (f64::from(dimension.min_y) + f64::from(dimension.max_y_exclusive)) * 0.5;
            (
                explicit.unwrap_or_else(|| {
                    deterministic_generation_anchor(settings.seed, grid, anchor_y)
                }),
                SpawnProvider::VoxelTerrain,
            )
        }
        Some(WorldGeneration::FlatPlatform { .. }) | None => {
            (explicit.unwrap_or(legacy), SpawnProvider::Legacy)
        }
    };

    ensure!(
        candidate_absolute.is_finite(),
        "world '{}' resolved a non-finite spawn candidate",
        runtime.world.id
    );
    let region = region_coordinate(candidate_absolute, grid)?;
    Ok(SpawnRequest {
        candidate_absolute,
        provider,
        region,
        preserve_authored_y: explicit.is_some(),
    })
}

fn circle_intersects_xz_bounds(
    center: DVec3,
    radius: f64,
    min_x: f64,
    max_x: f64,
    min_z: f64,
    max_z: f64,
) -> bool {
    let closest_x = center.x.clamp(min_x, max_x);
    let closest_z = center.z.clamp(min_z, max_z);
    let dx = center.x - closest_x;
    let dz = center.z - closest_z;
    dx * dx + dz * dz <= radius * radius
}

fn generated_platform_surface_y_at_spawn(
    center: DVec3,
    radius: f64,
    generation: &WorldGeneration,
) -> Option<f64> {
    let WorldGeneration::FlatPlatform {
        size_units,
        border_height_units,
        border_thickness_units,
    } = generation
    else {
        return None;
    };
    let size = i64::try_from(*size_units).ok()?;
    let min_cell = -(size / 2);
    let max_cell = min_cell + size;

    if center.x + radius <= min_cell as f64
        || center.x - radius >= max_cell as f64
        || center.z + radius <= min_cell as f64
        || center.z - radius >= max_cell as f64
    {
        return None;
    }

    let min_x = ((center.x - radius).floor() as i64).max(min_cell);
    let max_x = ((center.x + radius).floor() as i64).min(max_cell - 1);
    let min_z = ((center.z - radius).floor() as i64).max(min_cell);
    let max_z = ((center.z + radius).floor() as i64).min(max_cell - 1);
    let border_min = min_cell + i64::from(*border_thickness_units);
    let border_max = max_cell - i64::from(*border_thickness_units);
    let border_surface_y = f64::from(*border_height_units) + 1.0;
    let mut highest_surface_y: Option<f64> = None;

    for z in min_z..=max_z {
        for x in min_x..=max_x {
            if !circle_intersects_xz_bounds(
                center,
                radius,
                x as f64,
                (x + 1) as f64,
                z as f64,
                (z + 1) as f64,
            ) {
                continue;
            }
            let surface_y =
                if x < border_min || x >= border_max || z < border_min || z >= border_max {
                    border_surface_y
                } else {
                    1.0
                };
            highest_surface_y =
                Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
        }
    }
    highest_surface_y
}

fn highest_static_chunk_surface_y(
    chunk: &ChunkFile,
    components: &ComponentCatalog,
    center: DVec3,
    radius: f64,
) -> Result<Option<f64>> {
    let voxel_size = f64::from(chunk.voxel_size_m);
    let chunk_origin = DVec3::new(
        f64::from(chunk.coordinate[0]) * f64::from(chunk.dimensions[0]) * voxel_size,
        f64::from(chunk.coordinate[1]) * f64::from(chunk.dimensions[1]) * voxel_size,
        f64::from(chunk.coordinate[2]) * f64::from(chunk.dimensions[2]) * voxel_size,
    );
    let mut highest_surface_y: Option<f64> = None;

    for layer in &chunk.layers {
        let surface_y = chunk_origin.y + (f64::from(layer.y) + 1.0) * voxel_size;
        for (z, row) in layer.rows.iter().enumerate() {
            for (x, character) in row.chars().enumerate() {
                let palette_index = character.to_digit(16).ok_or_else(|| {
                    anyhow::anyhow!("chunk '{}' contains an invalid palette cell", chunk.id)
                })? as usize;
                if palette_index == 0 {
                    continue;
                }
                let definition_id = chunk.palette.get(palette_index).ok_or_else(|| {
                    anyhow::anyhow!(
                        "chunk '{}' references missing palette index {palette_index}",
                        chunk.id
                    )
                })?;
                let definition = components.definitions.get(definition_id).ok_or_else(|| {
                    anyhow::anyhow!(
                        "chunk '{}' references missing component '{definition_id}'",
                        chunk.id
                    )
                })?;
                if definition.body_type != BodyType::Static {
                    continue;
                }

                let min_x = chunk_origin.x + x as f64 * voxel_size;
                let min_z = chunk_origin.z + z as f64 * voxel_size;
                if !circle_intersects_xz_bounds(
                    center,
                    radius,
                    min_x,
                    min_x + voxel_size,
                    min_z,
                    min_z + voxel_size,
                ) {
                    continue;
                }
                highest_surface_y =
                    Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
            }
        }
    }
    Ok(highest_surface_y)
}

fn resolve_legacy_authored_spawn(
    runtime: &RuntimeConfig,
    requested: DVec3,
    capsule_radius_m: f32,
) -> Result<DVec3> {
    ensure!(
        requested.is_finite() && capsule_radius_m.is_finite() && capsule_radius_m > 0.0,
        "legacy player spawn and capsule radius must be finite, with positive radius"
    );
    let radius = f64::from(capsule_radius_m);
    let mut highest_surface_y = runtime.world.generation.as_ref().and_then(|generation| {
        generated_platform_surface_y_at_spawn(requested, radius, generation)
    });

    for source in runtime.chunks.iter().filter(|source| !source.generated) {
        let voxel_size = f64::from(source.voxel_size_m);
        let min_x = f64::from(source.coordinate[0]) * f64::from(source.dimensions[0]) * voxel_size;
        let min_z = f64::from(source.coordinate[2]) * f64::from(source.dimensions[2]) * voxel_size;
        let max_x = min_x + f64::from(source.dimensions[0]) * voxel_size;
        let max_z = min_z + f64::from(source.dimensions[2]) * voxel_size;
        if !circle_intersects_xz_bounds(requested, radius, min_x, max_x, min_z, max_z) {
            continue;
        }

        let contents = fs::read_to_string(&source.path).map_err(|error| {
            anyhow::anyhow!("could not read terrain chunk '{}': {error}", source.id)
        })?;
        let chunk: ChunkFile = serde_json::from_str(&contents).map_err(|error| {
            anyhow::anyhow!(
                "terrain chunk '{}' contains invalid JSON: {error}",
                source.id
            )
        })?;
        validate_chunk_file(&chunk, source, &runtime.components).map_err(|error| {
            anyhow::anyhow!("terrain chunk '{}' failed validation: {error:#}", source.id)
        })?;

        if let Some(surface_y) =
            highest_static_chunk_surface_y(&chunk, &runtime.components, requested, radius)?
        {
            highest_surface_y =
                Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
        }
    }

    Ok(DVec3::new(
        requested.x,
        highest_surface_y.map_or(requested.y, |surface_y| {
            requested.y.max(surface_y + SPAWN_CLEARANCE_M)
        }),
        requested.z,
    ))
}

fn voxel_support_from_colliders<'a>(
    preferred: DVec3,
    defaults: WorldSpawnDefaults,
    grid: GridSpec,
    preserve_authored_y: bool,
    terrain: impl Iterator<Item = (&'a TerrainChunkRoot, bool)>,
) -> Option<ResolvedWorldSpawn> {
    terrain
        .filter(|(_, collider_installed)| *collider_installed)
        .filter_map(|(root, _)| {
            let mut feet = root.find_voxel_spawn_position(
                preferred,
                defaults.capsule_radius_m,
                defaults.capsule_height_m,
                SPAWN_CLEARANCE_M,
                grid,
            )?;
            let bounds = root.voxel_dimension_bounds()?;
            if preserve_authored_y {
                feet.y = feet.y.max(preferred.y);
                if feet.y < f64::from(bounds.min_y)
                    || feet.y + f64::from(defaults.capsule_height_m)
                        >= f64::from(bounds.max_y_exclusive)
                {
                    return None;
                }
            }
            if !root.covers_world_position(feet, grid) {
                return None;
            }
            Some(ResolvedWorldSpawn {
                feet_absolute: feet,
                voxel_support: Some((root.coord(), bounds)),
                requested_absolute: preferred,
            })
        })
        .min_by(|left, right| {
            let distance = |position: DVec3| {
                (position.x - preferred.x).powi(2) + (position.z - preferred.z).powi(2)
            };
            distance(left.feet_absolute)
                .total_cmp(&distance(right.feet_absolute))
                .then_with(|| left.feet_absolute.y.total_cmp(&right.feet_absolute.y))
        })
}

pub(super) fn coordinate_world_spawn(
    mut commands: Commands,
    mode: Res<State<crate::engine::AppMode>>,
    runtime: Res<RuntimeConfig>,
    defaults: Res<WorldSpawnDefaults>,
    grid: Res<GridSpec>,
    mut coordinator: ResMut<WorldSpawnCoordinator>,
    terrain_chunks: Query<(&TerrainChunkRoot, Option<&Collider>)>,
    existing_players: Query<(Entity, &WorldSpawnPlayer)>,
) {
    if *mode.get() != crate::engine::AppMode::Simulation {
        if coordinator.was_simulating {
            coordinator.leave_simulation();
        }
        return;
    }

    let fingerprint = WorldSpawnFingerprint {
        world_id: runtime.world.id.clone(),
        generation: runtime.world.generation.clone(),
        dimension: runtime.world.dimension,
        spawn_position_m: runtime.world.spawn_position_m,
        grid: *grid,
    };
    let new_session =
        !coordinator.was_simulating || coordinator.fingerprint.as_ref() != Some(&fingerprint);
    if new_session {
        coordinator.begin_session(fingerprint);
        for (entity, player_session) in &existing_players {
            if player_session.session_id != coordinator.session_id {
                commands.entity(entity).despawn();
            }
        }
        info!(
            "[WORLD SPAWN] world='{}' session={} stage=WorldCreated grid_origin={:?} generation={:?} dimension={:?}",
            runtime.world.id,
            coordinator.session_id,
            grid.origin_absolute_world_units(),
            runtime
                .world
                .generation
                .as_ref()
                .map(|generation| match generation {
                    WorldGeneration::VoxelTerrain { .. } => "voxel_terrain",
                    WorldGeneration::FlatPlatform { .. } => "flat_platform",
                }),
            runtime.world.dimension
        );
    }
    coordinator.was_simulating = true;

    if coordinator.stage == Some(WorldSpawnStage::WorldCreated) {
        match select_spawn_request(&runtime, *defaults, *grid) {
            Ok(request) => {
                info!(
                    "[WORLD SPAWN] world='{}' session={} stage=SpawnResolved provider={:?} candidate={:?} region={:?}",
                    runtime.world.id,
                    coordinator.session_id,
                    request.provider,
                    request.candidate_absolute,
                    request.region
                );
                coordinator.request = Some(request);
                coordinator.stage = Some(WorldSpawnStage::SpawnResolved);
            }
            Err(error) => {
                let message = format!("{error:#}");
                if coordinator.last_error.as_deref() != Some(message.as_str()) {
                    error!(
                        "[WORLD SPAWN] world='{}' could not select a spawn: {message}",
                        runtime.world.id
                    );
                    coordinator.last_error = Some(message);
                }
                return;
            }
        }
    }

    if coordinator.stage == Some(WorldSpawnStage::SpawnResolved) {
        let Some(request) = coordinator.request else {
            return;
        };
        match request.provider {
            SpawnProvider::VoxelTerrain => {
                coordinator.stage = Some(WorldSpawnStage::TerrainRequested);
            }
            SpawnProvider::Legacy => {
                let resolved = resolve_legacy_authored_spawn(
                    &runtime,
                    request.candidate_absolute,
                    defaults.capsule_radius_m,
                );
                match resolved {
                    Ok(feet_absolute) => {
                        coordinator.resolved = Some(ResolvedWorldSpawn {
                            feet_absolute,
                            voxel_support: None,
                            requested_absolute: request.candidate_absolute,
                        });
                        coordinator.stage = Some(WorldSpawnStage::ColliderReady);
                    }
                    Err(error) => {
                        let message = format!("{error:#}");
                        if coordinator.last_error.as_deref() != Some(message.as_str()) {
                            error!(
                                "[WORLD SPAWN] world='{}' authored/legacy resolution failed: {message}",
                                runtime.world.id
                            );
                            coordinator.last_error = Some(message);
                        }
                        return;
                    }
                }
            }
        }
    }

    if coordinator.stage == Some(WorldSpawnStage::TerrainRequested)
        && !coordinator.terrain_request_logged
    {
        let Some(request) = coordinator.request else {
            return;
        };
        info!(
            "[WORLD SPAWN] world='{}' session={} stage=TerrainRequested provider={:?} region={:?} candidate={:?}",
            runtime.world.id,
            coordinator.session_id,
            request.provider,
            request.region,
            request.candidate_absolute
        );
        coordinator.terrain_request_logged = true;
    }

    // A new world has just invalidated the previous world's terrain later in this same Update.
    // Never inspect the previous world's still-visible colliders in the session-creation frame.
    // Because this system runs before TerrainStreamingUpdateSet, its resolved candidate is
    // already the stream focus for the first generation request.
    if new_session {
        return;
    }

    if coordinator.stage != Some(WorldSpawnStage::TerrainRequested) {
        return;
    }
    let Some(request) = coordinator.request else {
        return;
    };

    let resolved = match request.provider {
        SpawnProvider::VoxelTerrain => voxel_support_from_colliders(
            request.candidate_absolute,
            *defaults,
            *grid,
            request.preserve_authored_y,
            terrain_chunks
                .iter()
                // Voxel support is admitted only by this region's complete current
                // per-source-chunk product gate. A separate/legacy collider elsewhere must
                // never make an incomplete voxel region appear ready for spawn.
                .map(|(root, _collider)| (root, root.voxel_collision_ready())),
        ),
        SpawnProvider::Legacy => None,
    };

    if let Some(resolved) = resolved {
        info!(
            "[WORLD SPAWN] world='{}' session={} stage=ColliderReady provider={:?} region={:?} candidate={:?} feet={:?} collider=installed",
            runtime.world.id,
            coordinator.session_id,
            request.provider,
            request.region,
            request.candidate_absolute,
            resolved.feet_absolute
        );
        coordinator.resolved = Some(resolved);
        coordinator.stage = Some(WorldSpawnStage::ColliderReady);
    } else if !coordinator.collider_wait_diagnostic_logged {
        let mut collider_roots = 0_usize;
        for (root, _collider) in &terrain_chunks {
            collider_roots += 1;
            let support = if request.provider == SpawnProvider::VoxelTerrain {
                root.find_voxel_spawn_position(
                    request.candidate_absolute,
                    defaults.capsule_radius_m,
                    defaults.capsule_height_m,
                    SPAWN_CLEARANCE_M,
                    *grid,
                )
            } else {
                None
            };
            info!(
                "[WORLD SPAWN WAIT] world='{}' session={} provider={:?} region={:?} candidate={:?} collider_root={:?} covers_candidate={} dimension_bounds={:?} voxel_support={:?} covers_support={}",
                runtime.world.id,
                coordinator.session_id,
                request.provider,
                request.region,
                request.candidate_absolute,
                root.coord(),
                root.covers_world_position(request.candidate_absolute, *grid),
                root.voxel_dimension_bounds(),
                support,
                support.is_some_and(|feet| root.covers_world_position(feet, *grid))
            );
        }
        if collider_roots > 0 {
            info!(
                "[WORLD SPAWN WAIT] world='{}' session={} provider={:?} region={:?} collider_roots={} candidate={:?}",
                runtime.world.id,
                coordinator.session_id,
                request.provider,
                request.region,
                collider_roots,
                request.candidate_absolute
            );
            coordinator.collider_wait_diagnostic_logged = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SPAWN_CLEARANCE_M, SpawnProvider, WorldSpawnCoordinator, WorldSpawnDefaults,
        WorldSpawnFingerprint, WorldSpawnStage, deterministic_generation_anchor,
        generated_platform_surface_y_at_spawn, region_coordinate, resolve_legacy_authored_spawn,
        seeded_region_offset, voxel_support_from_colliders,
    };
    use crate::{
        config::{RuntimeConfig, WorldDimension, WorldGeneration},
        grid::GridSpec,
        terrain::{
            TerrainChunkRoot, test_terrain_chunk_root, test_terrain_chunk_root_with_voxel_spawn,
        },
        voxel::DimensionBounds,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use avian3d::prelude::Collider;
    use bevy::{math::DVec3, prelude::*};

    fn flat_platform_runtime() -> (RuntimeConfig, PathBuf) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("25124-world-spawn-legacy-{nonce}"));
        fs::create_dir_all(&directory).expect("temporary world directory must be created");
        let manifest_path = directory.join("world.json");
        fs::write(
            &manifest_path,
            r#"{
                "schema_version": 1,
                "id": "spawn-safety-platform",
                "name": "Spawn Safety Platform",
                "gravity_m_s2": null,
                "regions": [],
                "objects": []
            }"#,
        )
        .expect("temporary world manifest must be written");
        let mut runtime =
            RuntimeConfig::load(root.join("data"), root.join("assets"), manifest_path)
                .expect("authored test world without a production generator must load");
        // FlatPlatform remains an in-memory compatibility fixture; production manifests reject
        // the retired procedural generation recipe.
        runtime.world.generation = Some(WorldGeneration::FlatPlatform {
            size_units: 256,
            border_height_units: 4,
            border_thickness_units: 2,
        });
        (runtime, directory)
    }

    fn voxel_generation(seed: u64) -> WorldGeneration {
        WorldGeneration::VoxelTerrain {
            settings: crate::config::VoxelTerrainSettings {
                seed,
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
            },
        }
    }

    #[test]
    fn new_world_spawn_uses_seed_dimension_origin_waits_for_its_collider_and_resets_once() {
        let seed = 90317;
        let dimension = WorldDimension {
            min_y: -96,
            max_y_exclusive: 256,
        };
        let grid = GridSpec::new(1.0, DVec3::new(512.0, 0.0, -256.0)).unwrap();
        let candidate = deterministic_generation_anchor(
            seed,
            grid,
            (f64::from(dimension.min_y) + f64::from(dimension.max_y_exclusive)) * 0.5,
        );
        let project_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut runtime = RuntimeConfig::load(
            project_root.join("data"),
            project_root.join("assets"),
            project_root.join("worlds/voxel-overworld-25124/world.json"),
        )
        .expect("existing VoxelTerrain project fixture must load");
        runtime.world.id = "new-seed-new-dimension-new-origin".to_owned();
        runtime.world.generation = Some(voxel_generation(seed));
        runtime.world.dimension = Some(dimension);
        runtime.world.origin_absolute_world_units = Some([512.0, 0.0, -256.0]);
        let selected = super::select_spawn_request(&runtime, WorldSpawnDefaults::default(), grid)
            .expect("new world's generation settings must resolve its spawn");
        assert_eq!(selected.provider, SpawnProvider::VoxelTerrain);
        assert_eq!(selected.candidate_absolute, candidate);
        assert_ne!(candidate, DVec3::new(7.0, 5.0, 10.0));
        assert!(candidate.x >= 544.0 && candidate.x < 608.0);
        assert!(candidate.z >= -224.0 && candidate.z < -160.0);
        assert_ne!(
            seeded_region_offset(seed, 0x243f_6a88_85a3_08d3),
            seeded_region_offset(25124, 0x243f_6a88_85a3_08d3)
        );
        assert_eq!(region_coordinate(candidate, grid).unwrap(), [0, 0]);
        assert_eq!(selected.region, [0, 0]);
        let negative_relative = grid.origin_absolute_world_units() + DVec3::new(-0.5, 0.0, -0.5);
        assert_eq!(
            region_coordinate(negative_relative, grid).unwrap(),
            [-1, -1]
        );

        let mut coordinator = WorldSpawnCoordinator::default();
        coordinator.begin_session(WorldSpawnFingerprint {
            world_id: "new-seed-new-dimension-new-origin".to_owned(),
            generation: Some(voxel_generation(seed)),
            dimension: Some(dimension),
            spawn_position_m: None,
            grid,
        });
        coordinator.was_simulating = true;
        coordinator.stage = Some(WorldSpawnStage::TerrainRequested);
        coordinator.request = Some(super::SpawnRequest {
            candidate_absolute: candidate,
            provider: SpawnProvider::VoxelTerrain,
            region: [0, 0],
            preserve_authored_y: false,
        });
        assert_eq!(coordinator.stage(), Some(WorldSpawnStage::TerrainRequested));
        assert_eq!(coordinator.stream_focus(DVec3::ZERO), Some(candidate));

        let cell = grid.world_to_cell(candidate).unwrap();
        let origin = grid.origin_absolute_world_units();
        let origin_cell_x = (origin.x / grid.cell_size_world_units()).round() as i64;
        let origin_cell_z = (origin.z / grid.cell_size_world_units()).round() as i64;
        let global_cell_x = origin_cell_x + cell.x;
        let global_cell_z = origin_cell_z + cell.z;
        assert_eq!((global_cell_x, global_cell_z), (586, -216));
        let root = test_terrain_chunk_root_with_voxel_spawn(
            [0, 0],
            DimensionBounds::new(-96, 256).unwrap(),
            &[(global_cell_x, global_cell_z, 65)],
        );
        let mut world = World::new();
        let terrain_entity = world.spawn(root).id();
        let mut terrain_query = world.query::<(&TerrainChunkRoot, Option<&Collider>)>();
        let unavailable = terrain_query
            .iter(&world)
            .map(|(root, collider)| (root, collider.is_some()));
        assert!(
            voxel_support_from_colliders(
                candidate,
                WorldSpawnDefaults::default(),
                grid,
                false,
                unavailable
            )
            .is_none()
        );

        // An unrelated region collider cannot satisfy the target region's terrain request.
        world.spawn((
            test_terrain_chunk_root([1, 0]),
            Collider::cuboid(128.0, 1.0, 128.0),
        ));
        let wrong_region = terrain_query
            .iter(&world)
            .map(|(root, collider)| (root, collider.is_some()));
        assert!(
            voxel_support_from_colliders(
                candidate,
                WorldSpawnDefaults::default(),
                grid,
                false,
                wrong_region
            )
            .is_none()
        );

        // Only the region root that owns this canonical support column carries its collider.
        world
            .entity_mut(terrain_entity)
            .insert(Collider::cuboid(128.0, 1.0, 128.0));
        let correct_region = terrain_query
            .iter(&world)
            .map(|(root, collider)| (root, collider.is_some()));
        let resolved = voxel_support_from_colliders(
            candidate,
            WorldSpawnDefaults::default(),
            grid,
            false,
            correct_region,
        )
        .expect("correct region collider should unlock spawn");
        assert_eq!(resolved.voxel_support.unwrap().0, [0, 0]);
        assert_eq!(resolved.feet_absolute.x, candidate.x);
        assert_eq!(resolved.feet_absolute.z, candidate.z);
        assert_eq!(resolved.feet_absolute.z, candidate.z);
        assert_eq!(resolved.feet_absolute.y, 66.1);

        coordinator.resolved = Some(resolved);
        coordinator.stage = Some(WorldSpawnStage::ColliderReady);
        let first_commit = coordinator.mark_player_spawned(coordinator.session_id());
        let repeated_commit = coordinator.mark_player_spawned(coordinator.session_id());
        assert!(first_commit);
        assert!(!repeated_commit);
        assert_eq!(coordinator.stage(), Some(WorldSpawnStage::PlayerSpawned));
        assert_eq!(coordinator.stream_focus(DVec3::ZERO), Some(candidate));
        assert_eq!(
            coordinator.stream_focus(candidate + DVec3::new(-5.0, 3.0, 0.0)),
            None
        );
        assert_eq!(
            coordinator.stream_focus(candidate + DVec3::new(128.0, 3.0, 0.0)),
            None,
            "once the camera handoff completes, moving away must stream around the camera"
        );

        // Respawn reuses the request but returns streaming focus to the new spawn gate.
        coordinator.retry_after_death();
        assert_eq!(coordinator.stream_focus(DVec3::ZERO), Some(candidate));
        assert_eq!(coordinator.stage(), Some(WorldSpawnStage::TerrainRequested));
        assert!(
            voxel_support_from_colliders(
                candidate,
                WorldSpawnDefaults::default(),
                grid,
                false,
                terrain_query.iter(&world).map(|(root, _)| (root, true))
            )
            .is_some()
        );

        // A different active world gets a new token and cannot reuse the previous completion.
        let previous_session = coordinator.session_id();
        coordinator.begin_session(WorldSpawnFingerprint {
            world_id: "switched-world".to_owned(),
            generation: Some(voxel_generation(seed + 1)),
            dimension: Some(WorldDimension {
                min_y: -128,
                max_y_exclusive: 320,
            }),
            spawn_position_m: None,
            grid: GridSpec::new(1.0, DVec3::new(-1024.0, 0.0, 768.0)).unwrap(),
        });
        assert_ne!(coordinator.session_id(), previous_session);
        assert_eq!(coordinator.stage(), Some(WorldSpawnStage::WorldCreated));
        assert_eq!(coordinator.resolved(), None);
        assert_eq!(coordinator.stream_focus(DVec3::ZERO), None);
    }

    #[test]
    fn legacy_flat_platform_and_authored_chunk_spawn_semantics_are_preserved() {
        let (runtime, directory) = flat_platform_runtime();
        let interior = resolve_legacy_authored_spawn(&runtime, DVec3::new(0.0, -10.0, 0.0), 0.32)
            .expect("flat-platform interior spawn must resolve");
        let perimeter =
            resolve_legacy_authored_spawn(&runtime, DVec3::new(-127.5, -10.0, 0.0), 0.32)
                .expect("flat-platform perimeter spawn must resolve");
        let outside = resolve_legacy_authored_spawn(&runtime, DVec3::new(200.0, -10.0, 0.0), 0.32)
            .expect("spawn outside the platform must retain authored height");

        assert!((interior.y - (1.0 + SPAWN_CLEARANCE_M)).abs() < 1.0e-9);
        assert!((perimeter.y - (5.0 + SPAWN_CLEARANCE_M)).abs() < 1.0e-9);
        assert_eq!(outside.y, -10.0);
        assert_eq!(
            generated_platform_surface_y_at_spawn(
                DVec3::new(-127.5, 0.0, 0.0),
                0.32,
                runtime.world.generation.as_ref().unwrap(),
            ),
            Some(5.0)
        );
        fs::remove_dir_all(directory).expect("temporary world directory must be removed");

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let authored = RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("tests/fixtures/sandbox/world.json"),
        )
        .expect("authored terrain fixture must load");
        let resolved = resolve_legacy_authored_spawn(&authored, DVec3::new(7.5, -10.0, 7.5), 0.32)
            .expect("authored static chunk spawn must resolve");
        assert!((resolved.y - (1.0 + SPAWN_CLEARANCE_M)).abs() < 1.0e-9);
    }
}
