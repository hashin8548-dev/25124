mod generation;
mod voxel_collision;
mod voxel_mesh;
#[cfg(test)]
mod voxel_mesh_source_state_tests;
#[cfg(test)]
mod settled_fluid_coordinator_tests {
    use super::{
        SettledFluidCoordinatorRuntime, SettledFluidOwnerRuntimeState,
        SettledFluidProfileAdmission, settled_fluid_owner_key, settled_fluid_profile_gate,
    };
    use crate::liquid::{
        FLUID_OWNER_WAKE_SCHEMA_VERSION, FluidDonorCursor, FluidOwnerEventWakeFrontier,
        FluidOwnerIdentity, FluidPersistentPosition, FluidRuntimeProfileSet,
        FluidWakeCandidate, FluidWakePromotionReceipt, FluidWorldEpochToken,
    };
    use crate::voxel::BlockPosition;

    #[test]
    fn absent_profiles_keep_the_registered_coordinator_strictly_dormant() {
        let identity = FluidOwnerIdentity {
            world_id: "test-world".to_owned(),
            terrain_coord: [0, 0],
            source_chunk_origin: [0, 0],
        };
        let mut coordinator = SettledFluidCoordinatorRuntime::default();
        coordinator.by_owner.insert(
            settled_fluid_owner_key(&identity),
            SettledFluidOwnerRuntimeState {
                owner_identity: identity.clone(),
                dimension_min_y: -64,
                dimension_max_y_exclusive: 320,
                token: FluidWorldEpochToken {
                    world_id: "test-world".to_owned(),
                    world_revision: 1,
                    owner_epoch_sequence: 1,
                    shape_table_revision: 1,
                    event_feed_sequence: 1,
                    edit_ledger_revision: 0,
                    fluid_ledger_revision: 0,
                },
                tick: 7,
                donor_cursor: FluidDonorCursor {
                    last_processed_position: Some(FluidPersistentPosition { x: 0, y: 0, z: 0 }),
                },
                active_donor_frontier: Some(vec![BlockPosition { x: 0, y: 0, z: 0 }]),
                owner_event_wake_frontier: FluidOwnerEventWakeFrontier {
                    schema_version: FLUID_OWNER_WAKE_SCHEMA_VERSION,
                    owner_identity: identity.clone(),
                    event_cursor: 1,
                    pending_event_sequence: None,
                    pending_cell_offset: 0,
                    pending_wakes: vec![FluidWakeCandidate {
                        position: FluidPersistentPosition { x: 0, y: 1, z: 0 },
                        first_event_sequence: 1,
                        last_event_sequence: 1,
                    }],
                },
                pending_acknowledgements: vec![FluidWakePromotionReceipt {
                    owner_identity: identity,
                    owner_epoch_sequence: 1,
                    event_cursor: 1,
                    active_donor_positions: vec![BlockPosition { x: 0, y: 0, z: 0 }],
                    resolved_candidates: Vec::new(),
                    retained_unloaded_candidates: 0,
                    discarded_non_donor_candidates: 0,
                }],
            },
        );
        let before = coordinator.clone();
        let admission = SettledFluidProfileAdmission::default();

        // The registered system returns at this exact gate before event intake, promotion,
        // run_same_owner_fluid_fixed_step, or acknowledge_resolved_wakes can be reached.
        assert!(admission.admitted_profiles().is_none());
        assert!(!settled_fluid_profile_gate(admission.admitted_profiles()));
        if admission.admitted_profiles().is_some() {
            panic!("absent profiles must not enter the coordinator mutation path");
        }
        assert_eq!(coordinator, before);
        assert!(FluidRuntimeProfileSet::new([]).is_err());
    }
}
mod voxel_state_cache;
pub(crate) mod voxel_surface;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use avian3d::prelude::{Collider, RigidBody};
use bevy::ecs::system::SystemParam;
use bevy::{
    input::mouse::MouseButton,
    math::DVec3,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, block_on, futures_lite::future::poll_once},
    text::FontSize,
};

use crate::{
    blocks::BlockMaterials,
    camera::FreeFlyCamera,
    config::{RuntimeConfig, WorldDimension, WorldGeneration},
    engine::AppMode,
    grid::GridSpec,
    liquid::{
        CollisionSnapshotGpuConsumer, CollisionSnapshotOwner, FLUID_OWNER_WAKE_SCHEMA_VERSION,
        FluidDonorCursor, FluidOwnerEventWakeFrontier, FluidOwnerIdentity,
        FluidPersistentPosition, FluidRuntimeProfileSet, FluidStepRules, FluidWakePromotionReceipt,
        FluidWorldEpochToken, MAX_FLUID_CELLS_PER_STEP, MAX_FLUID_WAKE_EVENTS_PER_INGEST,
        run_same_owner_fluid_fixed_step,
    },
    persistence::{PersistedFluidRuntimeCheckpoint, WorldStateFile},
    voxel::{
        BlockBehaviorHandler, BlockBehaviorInput, BlockBehaviorOwnerScope, BlockBehaviorTrigger,
        BlockFace, BlockPosition, BlockRay, BlockRaycastResult, BlockStateKey, BlockStateRegistry,
        BlockSupportRule, CollisionShape, CollisionShapeTable, FaceTextureMaps,
        MinecraftBlockStateAssetCatalog, MinecraftModelAssetCatalog, ModelGeometry, NamespacedId,
        RenderClass, SOURCE_CHUNK_EDGE, SOURCE_CHUNKS_PER_TERRAIN_REGION, SelectionShape,
        StaticBlockAdapter, BooleanStateInteractionAdapter, BigGlobeSourceAdapter, SourceBlockstateGeometryAdapter, WaterloggedBlockAdapter, UnitBox,
        VoxelChunkEventFeed, VoxelChunkReadStore, VoxelEditLedger, VoxelFluidLedger,
        VoxelWorldOwner,
        block_chunk_address, derive_neighbor_update_requests_from_snapshots,
        derive_sponge_placement_requests_from_snapshots, minecraft_model_material_key,
        raycast_blocks,
    },
    world::{WorldOrigin, WorldSpawnCoordinator},
};

use generation::{CHUNK_CELLS, TerrainChunkData, TerrainParameters};
use voxel_state_cache::{VoxelChunkProductIdentity, VoxelProductOwnerRevision, VoxelSpawnColumn};

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TerrainStreamingUpdateSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoxelChunkBuildIdentity {
    world_id: String,
    world_revision: u64,
    shape_table_revision: u64,
    terrain_coord: [i64; 2],
    source_chunk_origin: [i64; 2],
    dimension_bounds: crate::voxel::DimensionBounds,
    target_chunk: [i64; 2],
    source_chunk_revision: u64,
    /// Cardinal horizontal neighbours only; None records an unloaded or absent neighbour.
    neighbour_chunk_revisions: Vec<([i64; 2], Option<u64>)>,
    /// Complete owner/registry/overlay/origin/chunk/halo identity used by all three builders.
    /// `None` is retained only for lightweight unit fixtures; production captures require it.
    product_identity: Option<VoxelChunkProductIdentity>,
}

impl VoxelChunkBuildIdentity {
    pub(crate) fn world_id(&self) -> &str {
        &self.world_id
    }

    pub(crate) fn world_revision(&self) -> u64 {
        self.world_revision
    }

    pub(crate) fn shape_table_revision(&self) -> u64 {
        self.shape_table_revision
    }

    pub(crate) fn terrain_coord(&self) -> [i64; 2] {
        self.terrain_coord
    }

    pub(crate) fn source_chunk_origin(&self) -> [i64; 2] {
        self.source_chunk_origin
    }

    pub(crate) fn target_chunk(&self) -> [i64; 2] {
        self.target_chunk
    }

    pub(crate) fn source_chunk_revision(&self) -> u64 {
        self.source_chunk_revision
    }

    pub(crate) fn neighbour_chunk_revisions(&self) -> &[([i64; 2], Option<u64>)] {
        &self.neighbour_chunk_revisions
    }

    pub(crate) fn capture(
        epoch: &crate::voxel::VoxelWorldEpoch,
        build_region: &crate::voxel::VoxelChunkRegion,
        target_chunk: [i64; 2],
    ) -> Option<Self> {
        let source = epoch.region().source_chunk(target_chunk)?;
        if !epoch.is_chunk_loaded(target_chunk) {
            return None;
        }

        let neighbour_coords = [
            [target_chunk[0].checked_sub(1)?, target_chunk[1]],
            [target_chunk[0].checked_add(1)?, target_chunk[1]],
            [target_chunk[0], target_chunk[1].checked_sub(1)?],
            [target_chunk[0], target_chunk[1].checked_add(1)?],
        ];
        let neighbour_chunk_revisions = neighbour_coords
            .into_iter()
            .map(|coord| {
                let revision = if let Some(chunk) = epoch.region().source_chunk(coord) {
                    epoch
                        .is_chunk_loaded(coord)
                        .then_some(chunk.chunk_revision())
                } else {
                    build_region
                        .boundary_chunks()
                        .find(|chunk| chunk.chunk_coord == coord)
                        .map(|chunk| chunk.chunk_revision())
                };
                (coord, revision)
            })
            .collect();

        Some(Self {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            shape_table_revision: epoch.shape_table_revision(),
            terrain_coord: build_region.terrain_coord,
            source_chunk_origin: build_region.source_chunk_origin,
            dimension_bounds: build_region.dimension_bounds,
            target_chunk,
            source_chunk_revision: source.chunk_revision(),
            neighbour_chunk_revisions,
            product_identity: None,
        })
    }

    fn from_product_identity(product_identity: VoxelChunkProductIdentity) -> Option<Self> {
        let owner = product_identity.owner.as_ref()?;
        Some(Self {
            world_id: owner.world_id.clone(),
            world_revision: owner.world_revision,
            shape_table_revision: owner.shape_table_revision,
            terrain_coord: product_identity.source_region.terrain_coord,
            source_chunk_origin: product_identity.source_region.source_chunk_origin,
            dimension_bounds: product_identity.source_region.dimension_bounds,
            target_chunk: product_identity.source_chunk_coord,
            source_chunk_revision: product_identity.source_chunk_revision,
            neighbour_chunk_revisions: product_identity
                .cardinal_neighbors
                .iter()
                .map(|neighbor| (neighbor.chunk_coord, neighbor.chunk_revision))
                .collect(),
            product_identity: Some(product_identity),
        })
    }

    /// Captures the exact revision-aware identity that render and both collider builders use.
    /// Callers processing multiple chunks in one immutable snapshot should precompute
    /// `VoxelProductOwnerRevision` once and use this method rather than re-fingerprinting the
    /// complete 64-chunk owner region for every target.
    fn capture_with_product_revision(
        owner_revision: &VoxelProductOwnerRevision,
        build_region: &crate::voxel::VoxelChunkRegion,
        target_chunk: [i64; 2],
    ) -> Option<Self> {
        let mut identities = voxel_state_cache::build_voxel_product_identities(
            build_region,
            Some(target_chunk),
            Some(owner_revision),
        )
        .ok()?;
        Self::from_product_identity(identities.remove(&target_chunk)?)
    }

    /// Uses a source-region fingerprint that has already been validated once for a
    /// multi-chunk scheduler pass; only target and cardinal content fingerprints are computed
    /// for each individual key.
    fn capture_with_validated_product_revision(
        owner_revision: &VoxelProductOwnerRevision,
        build_region: &crate::voxel::VoxelChunkRegion,
        target_chunk: [i64; 2],
    ) -> Option<Self> {
        let mut identities =
            voxel_state_cache::build_voxel_product_identities_for_validated_owner_revision(
                build_region,
                Some(target_chunk),
                owner_revision,
            )
            .ok()?;
        Self::from_product_identity(identities.remove(&target_chunk)?)
    }

    fn capture_with_products(
        epoch: &crate::voxel::VoxelWorldEpoch,
        build_region: &crate::voxel::VoxelChunkRegion,
        target_chunk: [i64; 2],
        terrain_origin_absolute: DVec3,
    ) -> Option<Self> {
        let owner_revision =
            voxel_state_cache::voxel_product_owner_revision(epoch, terrain_origin_absolute).ok()?;
        Self::capture_with_product_revision(&owner_revision, build_region, target_chunk)
    }
}

/// The production completion gate shared by async rebuild installation and its regressions.
/// Re-capture every geometry input from the current immutable owner epoch; comparing a task's
/// captured identity to itself would not detect owner publication while mesh/collider work ran.
fn voxel_chunk_rebuild_result_is_current(
    requested: &VoxelChunkBuildIdentity,
    expected_root_entity: Entity,
    loaded_root_entity: Option<Entity>,
    current_epoch: &crate::voxel::VoxelWorldEpoch,
    current_build_region: &crate::voxel::VoxelChunkRegion,
) -> bool {
    loaded_root_entity == Some(expected_root_entity)
        && VoxelChunkBuildIdentity::capture(
            current_epoch,
            current_build_region,
            requested.target_chunk,
        )
        .is_some_and(|current| &current == requested)
}

#[derive(Clone)]
struct SourceModelBuildAssets {
    library: Arc<crate::voxel::MinecraftBlockModelLibrary>,
    adapter: Arc<SourceBlockstateGeometryAdapter>,
}

fn capture_source_model_build_assets(
    runtime: &MinecraftBlockStateAssetRuntime,
) -> Option<Arc<SourceModelBuildAssets>> {
    Some(Arc::new(SourceModelBuildAssets {
        library: Arc::clone(runtime.model_library.as_ref()?),
        adapter: Arc::clone(runtime.source_geometry_adapter.as_ref()?),
    }))
}

#[derive(Clone)]
struct VoxelRegionBuildSnapshot {
    root_entity: Entity,
    owner_epoch: Arc<crate::voxel::VoxelWorldEpoch>,
    build_region: crate::voxel::VoxelChunkRegion,
    registry: BlockStateRegistry,
    model_assets: Option<Arc<MinecraftModelAssetCatalog>>,
    source_models: Option<Arc<SourceModelBuildAssets>>,
}

#[derive(Clone)]
struct VoxelChunkBuildRequest {
    snapshot: Arc<VoxelRegionBuildSnapshot>,
    identity: VoxelChunkBuildIdentity,
}

struct VoxelChunkRebuildTask {
    request: VoxelChunkBuildRequest,
    task: Task<Result<VoxelBuildOutput, String>>,
}

#[derive(Clone, Default)]
struct VoxelChunkInstalledChildren {
    collision_entities: Vec<Entity>,
    render_entities: Vec<Entity>,
    render_meshes: Vec<Handle<Mesh>>,
    render_identity: Option<VoxelChunkBuildIdentity>,
    collision_identity: Option<VoxelChunkBuildIdentity>,
}

fn install_voxel_chunk_render_meshes(
    commands: &mut Commands<'_, '_>,
    meshes: &mut Assets<Mesh>,
    block_materials: &BlockMaterials,
    parent: Entity,
    terrain_coord: [i64; 2],
    source_coord: [i64; 2],
    render_meshes: Vec<(String, Mesh)>,
    installed: &mut VoxelChunkInstalledChildren,
) -> Result<usize, String> {
    if let Some((missing_key, _)) = render_meshes
        .iter()
        .find(|(material_key, _)| !block_materials.materials.contains_key(material_key))
    {
        return Err(format!(
            "cannot install source chunk {source_coord:?} in terrain region {terrain_coord:?}: material key '{missing_key}' is not loaded"
        ));
    }

    let mut vertex_count = 0usize;
    for (material_key, mesh) in render_meshes {
        let material = block_materials
            .materials
            .get(&material_key)
            .expect("all render material keys were preflighted before installation");
        vertex_count = vertex_count.saturating_add(mesh.count_vertices());
        let mesh_handle = meshes.add(mesh);
        let child = commands
            .spawn((
                Name::new(format!(
                    "terrain-voxel:{}:{}:{}:{}:{material_key}",
                    terrain_coord[0], terrain_coord[1], source_coord[0], source_coord[1]
                )),
                Mesh3d(mesh_handle.clone()),
                MeshMaterial3d(material.clone()),
                Visibility::Inherited,
                Transform::default(),
                ChildOf(parent),
            ))
            .id();
        installed.render_entities.push(child);
        installed.render_meshes.push(mesh_handle);
    }
    Ok(vertex_count)
}

fn publish_voxel_chunk_installed_product(
    installed_chunks: &mut BTreeMap<[i64; 2], VoxelChunkInstalledChildren>,
    products: &mut VoxelChunkProductRegistry,
    region_origin: [i64; 2],
    source_chunk: [i64; 2],
    mut installed: VoxelChunkInstalledChildren,
    identity: VoxelChunkBuildIdentity,
) {
    installed.render_identity = Some(identity.clone());
    installed.collision_identity = Some(identity.clone());
    installed_chunks.insert(source_chunk, installed);
    products.set(
        region_origin,
        source_chunk,
        VoxelChunkProductStatus::Current { identity },
    );
}

/// A region is collision-ready only when every *currently loaded* owned source chunk has a
/// matching render/collider identity from the current global geometry frame. The rebuild
/// scheduler has already revalidated each local target/cardinal content key before marking it
/// Current; this aggregate gate checks completeness without re-fingerprinting all 64 chunks
/// after every individual install. Empty source chunks are valid when their identity is present.
fn voxel_region_collision_products_ready(
    owner_epoch: &crate::voxel::VoxelWorldEpoch,
    build_region: &crate::voxel::VoxelChunkRegion,
    terrain_origin_absolute: DVec3,
    installed_chunks: &BTreeMap<[i64; 2], VoxelChunkInstalledChildren>,
) -> bool {
    let geometry_owner = match voxel_state_cache::voxel_product_geometry_owner_identity(
        owner_epoch,
        terrain_origin_absolute,
    ) {
        Ok(owner) => owner,
        Err(_) => return false,
    };
    if build_region.terrain_coord != owner_epoch.region().terrain_coord
        || build_region.source_chunk_origin != owner_epoch.region().source_chunk_origin
        || build_region.dimension_bounds != owner_epoch.region().dimension_bounds
        || geometry_owner.source_region.terrain_coord != build_region.terrain_coord
        || geometry_owner.source_region.source_chunk_origin != build_region.source_chunk_origin
        || geometry_owner.source_region.dimension_bounds != build_region.dimension_bounds
    {
        return false;
    }
    let loaded_chunk_count = owner_epoch
        .region()
        .source_chunks()
        .filter(|chunk| owner_epoch.is_chunk_loaded(chunk.chunk_coord))
        .count();
    if loaded_chunk_count == 0 || installed_chunks.len() != loaded_chunk_count {
        return false;
    }
    owner_epoch
        .region()
        .source_chunks()
        .filter(|chunk| owner_epoch.is_chunk_loaded(chunk.chunk_coord))
        .all(|source_chunk| {
            let coord = source_chunk.chunk_coord;
            let Some(installed) = installed_chunks.get(&coord) else {
                return false;
            };
            let (Some(render), Some(collision)) = (
                installed.render_identity.as_ref(),
                installed.collision_identity.as_ref(),
            ) else {
                return false;
            };
            let Some(product_identity) = render.product_identity.as_ref() else {
                return false;
            };
            render == collision
                && render.target_chunk == coord
                && product_identity.source_chunk_coord == coord
                && product_identity.owner.as_ref() == Some(&geometry_owner)
                && product_identity.source_region == geometry_owner.source_region
        })
}

fn voxel_terrain_origin_absolute(terrain_coord: [i64; 2], grid: GridSpec) -> DVec3 {
    let origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    DVec3::new(
        origin.x + terrain_coord[0] as f64 * CHUNK_CELLS as f64 * cell_size,
        0.0,
        origin.z + terrain_coord[1] as f64 * CHUNK_CELLS as f64 * cell_size,
    )
}

/// Constructs the initial immutable owner used by both the terrain installer and an initial
/// generation worker. Sharing this constructor keeps the worker's product epoch identical to
/// the owner that will become authoritative after the generated region is installed.
fn create_initial_terrain_voxel_owner(
    world_id: String,
    world_revision: u64,
    region: &crate::voxel::VoxelChunkRegion,
    registry: BlockStateRegistry,
    edit_ledger_revision: u64,
    fluid_ledger_revision: u64,
) -> Result<VoxelWorldOwner, String> {
    let shape_table = CollisionShapeTable::from_registry(&registry)?;
    let initial_origin = BlockPosition {
        x: region.source_chunk_origin[0]
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "terrain owner initial rebase X coordinate overflows".to_owned())?,
        y: region.dimension_bounds.min_y,
        z: region.source_chunk_origin[1]
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "terrain owner initial rebase Z coordinate overflows".to_owned())?,
    };
    VoxelWorldOwner::new_with_ledgers_revisions(
        world_id,
        world_revision,
        region.clone(),
        registry,
        shape_table,
        BTreeSet::new(),
        initial_origin,
        edit_ledger_revision,
        fluid_ledger_revision,
    )
}

/// Externally readable coherence state for one source chunk's installed render/collider pair.
/// A stale render may remain as a visual fallback, but a non-current collider is invalidated;
/// targeting and spawn readiness remain gated until both product identities match desired input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VoxelChunkProductStatus {
    WaitingForOwner,
    Current {
        identity: VoxelChunkBuildIdentity,
    },
    Rebuilding {
        desired: VoxelChunkBuildIdentity,
        render_identity: Option<VoxelChunkBuildIdentity>,
        collision_identity: Option<VoxelChunkBuildIdentity>,
        attempts: u8,
    },
    Degraded {
        desired: VoxelChunkBuildIdentity,
        render_identity: Option<VoxelChunkBuildIdentity>,
        collision_identity: Option<VoxelChunkBuildIdentity>,
        attempts: u8,
        terminal: bool,
        last_error: String,
    },
}

impl VoxelChunkProductStatus {
    pub(crate) fn is_current(&self) -> bool {
        matches!(self, Self::Current { .. })
    }

    pub(crate) fn is_terminal(&self) -> bool {
        matches!(self, Self::Degraded { terminal: true, .. })
    }

    pub(crate) fn desired_identity(&self) -> Option<&VoxelChunkBuildIdentity> {
        match self {
            Self::Current { identity } => Some(identity),
            Self::Rebuilding { desired, .. } | Self::Degraded { desired, .. } => Some(desired),
            Self::WaitingForOwner => None,
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct VoxelChunkProductRegistry {
    by_source_chunk: BTreeMap<([i64; 2], [i64; 2]), VoxelChunkProductStatus>,
}

impl VoxelChunkProductRegistry {
    pub(crate) fn status_for(
        &self,
        region_origin: [i64; 2],
        source_chunk: [i64; 2],
    ) -> Option<&VoxelChunkProductStatus> {
        self.by_source_chunk.get(&(region_origin, source_chunk))
    }

    /// Tests product readiness for an integer source-chunk coordinate. Euclidean division is
    /// essential at negative world coordinates and avoids round-tripping chunk IDs through f64.
    pub(crate) fn source_chunk_is_current(&self, source_chunk: [i64; 2]) -> bool {
        let region_origin = [
            source_chunk[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                * SOURCE_CHUNKS_PER_TERRAIN_REGION,
            source_chunk[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                * SOURCE_CHUNKS_PER_TERRAIN_REGION,
        ];
        self.status_for(region_origin, source_chunk)
            .is_some_and(VoxelChunkProductStatus::is_current)
    }

    /// Tests exact per-source-chunk product readiness at an absolute position. This is used by
    /// the player controller to prevent entering a streamed chunk whose authoritative collider
    /// is absent or rebuilding; region-wide readiness is intentionally more conservative.
    pub(crate) fn source_chunk_is_current_at(&self, position: DVec3, grid: GridSpec) -> bool {
        let Ok(cell) = grid.world_to_cell(position) else {
            return false;
        };
        self.source_chunk_is_current([
            cell.x.div_euclid(SOURCE_CHUNK_EDGE),
            cell.z.div_euclid(SOURCE_CHUNK_EDGE),
        ])
    }

    fn set(
        &mut self,
        region_origin: [i64; 2],
        source_chunk: [i64; 2],
        status: VoxelChunkProductStatus,
    ) {
        self.by_source_chunk
            .insert((region_origin, source_chunk), status);
    }

    fn retain_regions(&mut self, live_regions: &BTreeSet<[i64; 2]>) {
        self.by_source_chunk
            .retain(|(region_origin, _), _| live_regions.contains(region_origin));
    }

    fn invalidate_source_and_cardinal_neighbors(
        &mut self,
        region_origin: [i64; 2],
        changed_chunk: [i64; 2],
    ) -> Vec<([i64; 2], [i64; 2])> {
        let mut affected = BTreeSet::from([changed_chunk]);
        for neighbour in [
            [changed_chunk[0].checked_sub(1), Some(changed_chunk[1])],
            [changed_chunk[0].checked_add(1), Some(changed_chunk[1])],
            [Some(changed_chunk[0]), changed_chunk[1].checked_sub(1)],
            [Some(changed_chunk[0]), changed_chunk[1].checked_add(1)],
        ] {
            if let (Some(x), Some(z)) = (neighbour[0], neighbour[1]) {
                affected.insert([x, z]);
            }
        }
        let mut invalidated = Vec::with_capacity(affected.len());
        for source_chunk in affected {
            let source_region = if source_chunk == changed_chunk {
                region_origin
            } else {
                [
                    source_chunk[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                        * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                    source_chunk[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                        * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                ]
            };
            self.set(
                source_region,
                source_chunk,
                VoxelChunkProductStatus::WaitingForOwner,
            );
            invalidated.push((source_region, source_chunk));
        }
        invalidated
    }

    fn clear(&mut self) {
        self.by_source_chunk.clear();
    }
}

fn invalidate_region_collision_products(root: &mut TerrainChunkRoot, commands: &mut Commands) {
    for installed in root.voxel_chunks.values_mut() {
        for entity in installed.collision_entities.drain(..) {
            commands.entity(entity).despawn();
        }
        installed.collision_identity = None;
    }
    root.voxel_collision_ready = false;
}

fn disable_invalidated_voxel_colliders(
    commands: &mut Commands,
    roots: &mut Query<&mut TerrainChunkRoot>,
    invalidated: &[([i64; 2], [i64; 2])],
) {
    if invalidated.is_empty() {
        return;
    }
    for mut root in roots.iter_mut() {
        let Some(region) = root.data.voxel_region.as_ref() else {
            continue;
        };
        let region_origin = region.source_chunk_origin;
        let affected_chunks = invalidated
            .iter()
            .filter_map(|(affected_region, source_chunk)| {
                (*affected_region == region_origin).then_some(*source_chunk)
            })
            .collect::<Vec<_>>();
        for source_chunk in affected_chunks {
            let Some(installed) = root.voxel_chunks.get_mut(&source_chunk) else {
                continue;
            };
            // Keep a stale render as a visible degraded fallback, but remove its collider
            // immediately. Physics must never continue using collision built from old occupancy.
            for entity in installed.collision_entities.drain(..) {
                commands.entity(entity).despawn();
            }
            installed.collision_identity = None;
        }
        root.voxel_collision_ready = false;
    }
}

#[derive(Clone)]
struct VoxelChunkRebuildFailure {
    identity: VoxelChunkBuildIdentity,
    attempts: u8,
    retry_after: Instant,
    last_error: String,
}

const VOXEL_REBUILD_MAX_ATTEMPTS: u8 = 5;
const VOXEL_REBUILD_RETRY_BASE: Duration = Duration::from_millis(200);

fn record_voxel_rebuild_failure(
    state: &mut TerrainStreamingState,
    products: &mut VoxelChunkProductRegistry,
    task_key: ([i64; 2], [i64; 2]),
    identity: VoxelChunkBuildIdentity,
    error: String,
) {
    let previous_attempts = state
        .rebuild_failed
        .get(&task_key)
        .filter(|failure| failure.identity == identity)
        .map_or(0, |failure| failure.attempts);
    let attempts = previous_attempts
        .saturating_add(1)
        .min(VOXEL_REBUILD_MAX_ATTEMPTS);
    let exponent = u32::from(attempts.saturating_sub(1)).min(4);
    let delay = Duration::from_millis(
        VOXEL_REBUILD_RETRY_BASE
            .as_millis()
            .min(u128::from(u64::MAX)) as u64
            * (1_u64 << exponent),
    );
    let retry_after = Instant::now() + delay;
    let terminal = attempts >= VOXEL_REBUILD_MAX_ATTEMPTS;

    let (render_identity, collision_identity) = products
        .status_for(task_key.0, task_key.1)
        .map(|status| match status {
            VoxelChunkProductStatus::Current { identity } => {
                (Some(identity.clone()), Some(identity.clone()))
            }
            VoxelChunkProductStatus::Rebuilding {
                render_identity,
                collision_identity,
                ..
            }
            | VoxelChunkProductStatus::Degraded {
                render_identity,
                collision_identity,
                ..
            } => (render_identity.clone(), collision_identity.clone()),
            VoxelChunkProductStatus::WaitingForOwner => (None, None),
        })
        .unwrap_or((None, None));

    state.rebuild_failed.insert(
        task_key,
        VoxelChunkRebuildFailure {
            identity: identity.clone(),
            attempts,
            retry_after,
            last_error: error.clone(),
        },
    );
    products.set(
        task_key.0,
        task_key.1,
        VoxelChunkProductStatus::Degraded {
            desired: identity,
            render_identity,
            collision_identity,
            attempts,
            terminal,
            last_error: error,
        },
    );
}

#[derive(Component)]
pub(crate) struct TerrainChunkRoot {
    coord: [i64; 2],
    data: TerrainChunkData,
    voxel_chunks: BTreeMap<[i64; 2], VoxelChunkInstalledChildren>,
    voxel_collision_ready: bool,
    voxel_registry: Option<BlockStateRegistry>,
    voxel_spawn_bounds: Option<crate::voxel::DimensionBounds>,
    voxel_spawn_columns: Vec<VoxelSpawnColumn>,
}

impl TerrainChunkRoot {
    /// Resolve feet from the canonical occupied voxel columns owned by this region.
    pub(crate) fn find_voxel_spawn_position(
        &self,
        preferred_absolute: DVec3,
        capsule_radius_m: f32,
        capsule_height_m: f32,
        clearance_m: f64,
        grid: GridSpec,
    ) -> Option<DVec3> {
        let bounds = self.voxel_spawn_bounds?;
        if !preferred_absolute.is_finite()
            || !capsule_radius_m.is_finite()
            || capsule_radius_m <= 0.0
            || capsule_radius_m >= 0.5
            || !capsule_height_m.is_finite()
            || capsule_height_m <= 0.0
            || !clearance_m.is_finite()
            || clearance_m < 0.0
        {
            return None;
        }

        let min_y = f64::from(bounds.min_y);
        let max_y = f64::from(bounds.max_y_exclusive);
        const MAX_SPAWN_HORIZONTAL_OFFSET_M: f64 = 32.0;
        self.voxel_spawn_columns
            .iter()
            .filter_map(|column| {
                let cell_size = grid.cell_size_world_units();
                // Spawn columns are already in absolute world-zero block coordinates.
                let feet = DVec3::new(
                    (column.block_x as f64 + 0.5) * cell_size,
                    f64::from(column.top_solid_y) + 1.0 + clearance_m,
                    (column.block_z as f64 + 0.5) * cell_size,
                );
                let horizontal_distance_squared = (feet.x - preferred_absolute.x).powi(2)
                    + (feet.z - preferred_absolute.z).powi(2);
                (horizontal_distance_squared <= MAX_SPAWN_HORIZONTAL_OFFSET_M.powi(2)
                    && feet.y >= min_y
                    && feet.y + f64::from(capsule_height_m) < max_y)
                    .then_some(feet)
            })
            .min_by(|left, right| {
                let left_distance = (left.x - preferred_absolute.x).powi(2)
                    + (left.z - preferred_absolute.z).powi(2);
                let right_distance = (right.x - preferred_absolute.x).powi(2)
                    + (right.z - preferred_absolute.z).powi(2);
                left_distance
                    .total_cmp(&right_distance)
                    .then_with(|| left.x.total_cmp(&right.x))
                    .then_with(|| left.z.total_cmp(&right.z))
                    .then_with(|| left.y.total_cmp(&right.y))
            })
    }

    pub(crate) fn coord(&self) -> [i64; 2] {
        self.coord
    }

    pub(crate) fn voxel_dimension_bounds(&self) -> Option<crate::voxel::DimensionBounds> {
        self.voxel_spawn_bounds
    }

    pub(crate) fn voxel_collision_ready(&self) -> bool {
        self.voxel_collision_ready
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

#[cfg(test)]
pub(crate) fn test_terrain_chunk_root(coord: [i64; 2]) -> TerrainChunkRoot {
    let start_cell = [
        coord[0]
            .checked_mul(CHUNK_CELLS)
            .expect("test terrain chunk X coordinate must fit"),
        coord[1]
            .checked_mul(CHUNK_CELLS)
            .expect("test terrain chunk Z coordinate must fit"),
    ];
    TerrainChunkRoot {
        coord,
        data: TerrainChunkData {
            coord,
            start_cell,
            voxel_region: None,
        },
        voxel_chunks: BTreeMap::new(),
        voxel_collision_ready: false,
        voxel_registry: None,
        voxel_spawn_bounds: None,
        voxel_spawn_columns: Vec::new(),
    }
}

#[cfg(test)]
pub(crate) fn test_terrain_chunk_root_with_voxel_spawn(
    coord: [i64; 2],
    bounds: crate::voxel::DimensionBounds,
    columns: &[(i64, i64, i32)],
) -> TerrainChunkRoot {
    let mut root = test_terrain_chunk_root(coord);
    root.voxel_spawn_bounds = Some(bounds);
    root.voxel_spawn_columns = columns
        .iter()
        .map(|&(block_x, block_z, top_solid_y)| VoxelSpawnColumn {
            block_x,
            block_z,
            top_solid_y,
        })
        .collect();
    root
}

#[derive(Clone, Debug)]
struct TerrainConfigFingerprint {
    world_id: String,
    generation: WorldGeneration,
    dimension: Option<WorldDimension>,
    grid: GridSpec,
}

impl TerrainConfigFingerprint {
    fn new(
        world_id: &str,
        generation: &WorldGeneration,
        dimension: Option<WorldDimension>,
        grid: GridSpec,
    ) -> Self {
        Self {
            world_id: world_id.to_owned(),
            generation: generation.clone(),
            dimension,
            grid,
        }
    }

    fn matches(
        &self,
        world_id: &str,
        generation: &WorldGeneration,
        dimension: Option<WorldDimension>,
        grid: GridSpec,
    ) -> bool {
        self.world_id == world_id
            && self.generation.eq(generation)
            && self.dimension == dimension
            && self.grid == grid
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VoxelGenerationOwnerChunkIdentity {
    source_chunk_coord: [i64; 2],
    owner_region_origin: [i64; 2],
    owner_present: bool,
    owner_world_revision: Option<u64>,
    owner_shape_table_revision: Option<u64>,
    owner_edit_ledger_revision: Option<u64>,
    owner_dimension_bounds: Option<crate::voxel::DimensionBounds>,
    owner_chunk_loaded: bool,
    owner_chunk_revision: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VoxelGenerationSnapshotIdentity {
    world_id: String,
    world_revision: u64,
    terrain_coord: [i64; 2],
    source_chunk_origin: [i64; 2],
    dimension_bounds: crate::voxel::DimensionBounds,
    edit_ledger_revision: u64,
    /// The exact 64 owned chunks and 32 cardinal halo chunks observed at dispatch.
    /// This records owner presence, availability and content revisions without pinning
    /// unrelated owner-epoch changes.
    owner_chunks: Vec<VoxelGenerationOwnerChunkIdentity>,
}

fn capture_voxel_generation_snapshot_identity(
    world_id: &str,
    world_revision: u64,
    terrain_coord: [i64; 2],
    dimension_bounds: crate::voxel::DimensionBounds,
    edit_ledger_revision: u64,
    owner_runtime: &TerrainVoxelOwnerRuntime,
) -> Result<VoxelGenerationSnapshotIdentity, String> {
    let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
    let start_x = terrain_coord[0]
        .checked_mul(edge)
        .ok_or_else(|| "voxel generation source X origin overflowed".to_owned())?;
    let start_z = terrain_coord[1]
        .checked_mul(edge)
        .ok_or_else(|| "voxel generation source Z origin overflowed".to_owned())?;
    let end_x = start_x
        .checked_add(edge)
        .ok_or_else(|| "voxel generation source X extent overflowed".to_owned())?;
    let end_z = start_z
        .checked_add(edge)
        .ok_or_else(|| "voxel generation source Z extent overflowed".to_owned())?;
    let min_x = start_x
        .checked_sub(1)
        .ok_or_else(|| "voxel generation west halo coordinate overflowed".to_owned())?;
    let min_z = start_z
        .checked_sub(1)
        .ok_or_else(|| "voxel generation north halo coordinate overflowed".to_owned())?;

    let mut source_chunks = BTreeSet::new();
    for chunk_z in start_z..end_z {
        for chunk_x in start_x..end_x {
            source_chunks.insert([chunk_x, chunk_z]);
        }
    }
    for offset in 0..edge {
        let x = start_x
            .checked_add(offset)
            .ok_or_else(|| "voxel generation cardinal halo X coordinate overflowed".to_owned())?;
        let z = start_z
            .checked_add(offset)
            .ok_or_else(|| "voxel generation cardinal halo Z coordinate overflowed".to_owned())?;
        source_chunks.insert([min_x, z]);
        source_chunks.insert([end_x, z]);
        source_chunks.insert([x, min_z]);
        source_chunks.insert([x, end_z]);
    }

    // Read each target/cardinal owner epoch once. Diagonal owners are deliberately excluded.
    let mut owner_epochs: BTreeMap<[i64; 2], Option<Arc<crate::voxel::VoxelWorldEpoch>>> =
        BTreeMap::new();
    let mut owner_chunks = Vec::with_capacity(source_chunks.len());
    for source_chunk_coord in source_chunks {
        let owner_region_origin = [
            source_chunk_coord[0].div_euclid(edge) * edge,
            source_chunk_coord[1].div_euclid(edge) * edge,
        ];
        if !owner_epochs.contains_key(&owner_region_origin) {
            let epoch = match owner_runtime.by_region.get(&owner_region_origin) {
                Some(owner) => Some(owner.read_epoch()?),
                None => None,
            };
            owner_epochs.insert(owner_region_origin, epoch);
        }

        let owner_epoch = owner_epochs
            .get(&owner_region_origin)
            .expect("owner epoch cache entry was inserted");
        let Some(epoch) = owner_epoch.as_deref() else {
            owner_chunks.push(VoxelGenerationOwnerChunkIdentity {
                source_chunk_coord,
                owner_region_origin,
                owner_present: false,
                owner_world_revision: None,
                owner_shape_table_revision: None,
                owner_edit_ledger_revision: None,
                owner_dimension_bounds: None,
                owner_chunk_loaded: false,
                owner_chunk_revision: None,
            });
            continue;
        };

        if epoch.world_id() != world_id {
            return Err(format!(
                "voxel generation boundary owner {:?} belongs to world '{}', expected '{}'",
                owner_region_origin,
                epoch.world_id(),
                world_id
            ));
        }
        if epoch.world_revision() != world_revision {
            return Err(format!(
                "voxel generation boundary owner {:?} has world revision {}, expected {}",
                owner_region_origin,
                epoch.world_revision(),
                world_revision
            ));
        }
        if epoch.region().dimension_bounds != dimension_bounds {
            return Err(format!(
                "voxel generation boundary owner {:?} has dimension {:?}, expected {:?}",
                owner_region_origin,
                epoch.region().dimension_bounds,
                dimension_bounds
            ));
        }
        let chunk = epoch.region().source_chunk(source_chunk_coord);
        owner_chunks.push(VoxelGenerationOwnerChunkIdentity {
            source_chunk_coord,
            owner_region_origin,
            owner_present: true,
            owner_world_revision: Some(epoch.world_revision()),
            owner_shape_table_revision: Some(epoch.shape_table_revision()),
            owner_edit_ledger_revision: Some(epoch.edit_ledger_revision()),
            owner_dimension_bounds: Some(epoch.region().dimension_bounds),
            owner_chunk_loaded: epoch.is_chunk_loaded(source_chunk_coord),
            owner_chunk_revision: chunk.map(|chunk| chunk.chunk_revision()),
        });
    }

    Ok(VoxelGenerationSnapshotIdentity {
        world_id: world_id.to_owned(),
        world_revision,
        terrain_coord,
        source_chunk_origin: [start_x, start_z],
        dimension_bounds,
        edit_ledger_revision,
        owner_chunks,
    })
}

/// Replaces only the captured live-owner halo entries while preserving all generated fallback
/// halo chunks for cardinal regions that are not currently loaded.
fn merge_voxel_generation_boundary_overrides(
    generated_region: crate::voxel::VoxelChunkRegion,
    overrides: impl IntoIterator<Item = crate::voxel::VoxelChunk>,
) -> Result<crate::voxel::VoxelChunkRegion, String> {
    let mut boundary = generated_region
        .boundary_chunks()
        .map(|chunk| (chunk.chunk_coord, chunk.clone()))
        .collect::<BTreeMap<_, _>>();
    for chunk in overrides {
        boundary.insert(chunk.chunk_coord, chunk);
    }
    generated_region.with_boundary_chunks(boundary.into_values())
}

/// Captures loaded cardinal owner chunks so initial region meshing uses the same live halo
/// authority as later source-chunk rebuilds. The matching snapshot identity is checked again
/// after the worker completes and immediately before installation.
fn capture_voxel_generation_boundary_overrides(
    world_id: &str,
    world_revision: u64,
    terrain_coord: [i64; 2],
    dimension_bounds: crate::voxel::DimensionBounds,
    owner_runtime: &TerrainVoxelOwnerRuntime,
) -> Result<Vec<crate::voxel::VoxelChunk>, String> {
    let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;
    let start_x = terrain_coord[0]
        .checked_mul(edge)
        .ok_or_else(|| "voxel generation halo X origin overflowed".to_owned())?;
    let start_z = terrain_coord[1]
        .checked_mul(edge)
        .ok_or_else(|| "voxel generation halo Z origin overflowed".to_owned())?;
    let end_x = start_x
        .checked_add(edge)
        .ok_or_else(|| "voxel generation halo X extent overflowed".to_owned())?;
    let end_z = start_z
        .checked_add(edge)
        .ok_or_else(|| "voxel generation halo Z extent overflowed".to_owned())?;
    let min_x = start_x
        .checked_sub(1)
        .ok_or_else(|| "voxel generation west halo coordinate overflowed".to_owned())?;
    let min_z = start_z
        .checked_sub(1)
        .ok_or_else(|| "voxel generation north halo coordinate overflowed".to_owned())?;
    let mut boundary_coords = BTreeSet::new();
    for offset in 0..edge {
        let x = start_x
            .checked_add(offset)
            .ok_or_else(|| "voxel generation halo X coordinate overflowed".to_owned())?;
        let z = start_z
            .checked_add(offset)
            .ok_or_else(|| "voxel generation halo Z coordinate overflowed".to_owned())?;
        boundary_coords.insert([min_x, z]);
        boundary_coords.insert([end_x, z]);
        boundary_coords.insert([x, min_z]);
        boundary_coords.insert([x, end_z]);
    }

    let mut owner_epochs: BTreeMap<[i64; 2], Option<Arc<crate::voxel::VoxelWorldEpoch>>> =
        BTreeMap::new();
    let mut overrides = Vec::with_capacity(boundary_coords.len());
    for coord in boundary_coords {
        let owner_region_origin = [
            coord[0].div_euclid(edge) * edge,
            coord[1].div_euclid(edge) * edge,
        ];
        if !owner_epochs.contains_key(&owner_region_origin) {
            let epoch = match owner_runtime.by_region.get(&owner_region_origin) {
                Some(owner) => Some(owner.read_epoch()?),
                None => None,
            };
            owner_epochs.insert(owner_region_origin, epoch);
        }
        let Some(epoch) = owner_epochs
            .get(&owner_region_origin)
            .expect("owner epoch cache entry was inserted")
            .as_deref()
        else {
            continue;
        };
        if epoch.world_id() != world_id {
            return Err(format!(
                "voxel generation halo owner {:?} belongs to world '{}', expected '{}'",
                owner_region_origin,
                epoch.world_id(),
                world_id
            ));
        }
        if epoch.world_revision() != world_revision {
            return Err(format!(
                "voxel generation halo owner {:?} has world revision {}, expected {}",
                owner_region_origin,
                epoch.world_revision(),
                world_revision
            ));
        }
        if epoch.region().dimension_bounds != dimension_bounds {
            return Err(format!(
                "voxel generation halo owner {:?} has dimension {:?}, expected {:?}",
                owner_region_origin,
                epoch.region().dimension_bounds,
                dimension_bounds
            ));
        }
        if !epoch.is_chunk_loaded(coord) {
            continue;
        }
        if let Some(chunk) = epoch.region().source_chunk(coord) {
            overrides.push(chunk.clone());
        }
    }
    Ok(overrides)
}

/// A generation result is installable only when both the world-wide authored overlay cursor
/// and every target/cardinal owner input still equal the immutable dispatch identity.
fn voxel_generation_snapshot_is_current(
    requested: &VoxelGenerationSnapshotIdentity,
    world_id: &str,
    world_revision: u64,
    ledger: &VoxelEditLedger,
    owner_runtime: &TerrainVoxelOwnerRuntime,
) -> Result<bool, String> {
    if requested.world_id != world_id || requested.world_revision != world_revision {
        return Ok(false);
    }
    let ledger_revision = ledger.revision_for_world(world_id);
    if requested.edit_ledger_revision != ledger_revision {
        return Ok(false);
    }
    let current = capture_voxel_generation_snapshot_identity(
        world_id,
        world_revision,
        requested.terrain_coord,
        requested.dimension_bounds,
        ledger_revision,
        owner_runtime,
    )?;
    Ok(current == *requested)
}

#[derive(Clone)]
struct VoxelGenerationRetryState {
    attempts: u8,
    retry_after: Instant,
    last_error: String,
}

const VOXEL_GENERATION_MAX_STALE_RETRIES: u8 = 5;

fn record_stale_voxel_generation(
    state: &mut TerrainStreamingState,
    coord: [i64; 2],
    reason: String,
) {
    let attempts = state
        .generation_retry
        .get(&coord)
        .map_or(0, |retry| retry.attempts)
        .saturating_add(1)
        .min(VOXEL_GENERATION_MAX_STALE_RETRIES);
    let exponent = u32::from(attempts.saturating_sub(1)).min(4);
    let delay = Duration::from_millis(200_u64.saturating_mul(1_u64 << exponent));
    let terminal = attempts >= VOXEL_GENERATION_MAX_STALE_RETRIES;
    state.generation_retry.insert(
        coord,
        VoxelGenerationRetryState {
            attempts,
            retry_after: Instant::now() + delay,
            last_error: reason.clone(),
        },
    );
    if terminal {
        state.failed.insert(coord);
        error!(
            "[VOXEL GENERATION] region {coord:?} reached the bounded stale-snapshot retry limit ({attempts}); region remains uninstalled: {reason}"
        );
    } else {
        warn!(
            "[VOXEL GENERATION] rejected stale region {coord:?} snapshot (attempt {attempts}/{VOXEL_GENERATION_MAX_STALE_RETRIES}); retry scheduled in {} ms: {reason}",
            delay.as_millis()
        );
    }
}

struct GeneratedTerrainChunk {
    data: TerrainChunkData,
    voxel_build: VoxelBuildOutput,
    owner_epoch: Arc<crate::voxel::VoxelWorldEpoch>,
    snapshot_identity: VoxelGenerationSnapshotIdentity,
}

struct VoxelChunkBuildOutput {
    /// The exact shared identity returned by the render and both collider builders.
    product_identity: VoxelChunkProductIdentity,
    render_meshes: Vec<(String, Mesh)>,
    collider: Option<Collider>,
    partial_collider: Option<Collider>,
    partial_collider_box_count: usize,
    spawn_columns: Vec<VoxelSpawnColumn>,
    collision_vertex_count: usize,
    block_count: usize,
    visible_face_count: usize,
}

struct VoxelBuildOutput {
    chunks: BTreeMap<[i64; 2], VoxelChunkBuildOutput>,
    block_count: usize,
    visible_face_count: usize,
    collision_vertex_count: usize,
    partial_collider_box_count: usize,
    meshing_elapsed: Duration,
    collision_elapsed: Duration,
}

#[derive(Resource, Default)]
struct TerrainStreamingState {
    fingerprint: Option<TerrainConfigFingerprint>,
    world_revision: u64,
    /// Terminal latch: no new world identity may reuse an exhausted revision.
    world_revision_exhausted: bool,
    pending: HashMap<[i64; 2], Task<Result<GeneratedTerrainChunk, String>>>,
    ready: VecDeque<GeneratedTerrainChunk>,
    rebuild_pending: HashMap<([i64; 2], [i64; 2]), VoxelChunkRebuildTask>,
    rebuild_failed: HashMap<([i64; 2], [i64; 2]), VoxelChunkRebuildFailure>,
    generation_retry: HashMap<[i64; 2], VoxelGenerationRetryState>,
    loaded: HashMap<[i64; 2], Entity>,
    failed: HashSet<[i64; 2]>,
}

impl TerrainStreamingState {
    /// Advance to a fresh world identity, permanently latching when the counter is exhausted.
    fn advance_world_revision(&mut self) -> bool {
        if self.world_revision_exhausted {
            return false;
        }
        let Some(next_revision) = self.world_revision.checked_add(1) else {
            self.world_revision_exhausted = true;
            return false;
        };
        self.world_revision = next_revision;
        true
    }
}

#[derive(Resource, Clone, Copy, Debug)]
pub(crate) struct VoxelInteractionSettings {
    /// Maximum block-targeting distance in metres.
    pub reach_distance_m: f64,
    /// Hard bound on cells visited by one camera ray.
    pub max_cells_per_raycast: usize,
}

impl Default for VoxelInteractionSettings {
    fn default() -> Self {
        Self {
            reach_distance_m: 6.0,
            max_cells_per_raycast: 128,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum VoxelInteractionTargetStatus {
    #[default]
    Inactive,
    OwnerUnavailable {
        source_chunk_origin: [i64; 2],
    },
    Raycast(BlockRaycastResult),
    Error(String),
}

#[derive(Resource, Clone, Debug, Default)]
pub(crate) struct VoxelInteractionTarget {
    pub status: VoxelInteractionTargetStatus,
    pub world_id: Option<String>,
    pub owner_epoch_sequence: Option<u64>,
}

#[derive(Resource, Default)]
struct TerrainVoxelOwnerRuntime {
    by_region: BTreeMap<[i64; 2], Arc<VoxelWorldOwner>>,
    active_owner: Option<Arc<VoxelWorldOwner>>,
    /// Avoid rechecking immutable, already-published voxel source chunks on every Update.
    published_regions: BTreeMap<[i64; 2], (Entity, u64)>,
}

type SettledFluidOwnerKey = (String, [i64; 2], [i64; 2]);

#[derive(Clone, Debug, PartialEq, Eq)]
struct SettledFluidOwnerRuntimeState {
    owner_identity: FluidOwnerIdentity,
    dimension_min_y: i32,
    dimension_max_y_exclusive: i32,
    token: FluidWorldEpochToken,
    tick: u64,
    donor_cursor: FluidDonorCursor,
    /// None is uninitialized; Some(empty) is initialized but currently idle.
    active_donor_frontier: Option<Vec<BlockPosition>>,
    owner_event_wake_frontier: FluidOwnerEventWakeFrontier,
    /// Only acknowledged after a WorldStateFile containing the merged frontier is durably published.
    pending_acknowledgements: Vec<FluidWakePromotionReceipt>,
}

/// Single explicit admission slot for the coordinator. It is empty in production until
/// source-backed, complete reversible block profiles have been independently approved.
/// FluidRuntimeProfileSet itself is intentionally a plain immutable value, not a Bevy Resource.
#[derive(Resource, Clone, Default)]
pub(crate) struct SettledFluidProfileAdmission {
    profiles: Option<FluidRuntimeProfileSet>,
}

impl SettledFluidProfileAdmission {
    /// The caller must provide a profile set that already passed its exact-state/reversible
    /// codec validation in FluidRuntimeProfileSet::new.
    pub(crate) fn with_admitted_profiles(profiles: FluidRuntimeProfileSet) -> Self {
        Self { profiles: Some(profiles) }
    }

    fn admitted_profiles(&self) -> Option<&FluidRuntimeProfileSet> {
        self.profiles.as_ref().filter(|profiles| !profiles.is_empty())
    }
}

#[derive(Resource, Default, Clone, Debug, PartialEq, Eq)]
pub(crate) struct SettledFluidCoordinatorRuntime {
    /// Retained by stable owner identity, not by the currently streamed owner handle.
    /// Unloaded owners remain here and cannot be rebound to a newly constructed epoch.
    by_owner: BTreeMap<SettledFluidOwnerKey, SettledFluidOwnerRuntimeState>,
}

impl SettledFluidCoordinatorRuntime {
    pub(crate) fn persisted_checkpoints(
        &self,
        world_id: &str,
    ) -> Vec<PersistedFluidRuntimeCheckpoint> {
        self.by_owner
            .values()
            .filter(|state| state.owner_identity.world_id == world_id)
            .map(|state| {
                let mut frontier = state.active_donor_frontier.as_ref().map(|positions| {
                    let mut positions = positions.iter().copied()
                        .map(FluidPersistentPosition::from)
                        .collect::<Vec<_>>();
                    positions.sort_unstable();
                    positions
                });
                PersistedFluidRuntimeCheckpoint {
                    owner_identity: state.owner_identity.clone(),
                    dimension_min_y: state.dimension_min_y,
                    dimension_max_y_exclusive: state.dimension_max_y_exclusive,
                    token: state.token.clone(),
                    tick: state.tick,
                    donor_cursor: state.donor_cursor,
                    active_donor_frontier: frontier,
                    owner_event_wake_frontier: state.owner_event_wake_frontier.clone(),
                }
            })
            .collect()
    }

    /// The first successful save contains both the active donor frontier and its source wake
    /// candidates. Only after that atomic publication may the in-memory queue acknowledge them.
    /// A crash before the following save merely replays already represented candidates.
    pub(crate) fn acknowledge_after_durable_checkpoint(&mut self, world_id: &str) {
        for state in self.by_owner.values_mut()
            .filter(|state| state.owner_identity.world_id == world_id)
        {
            for receipt in std::mem::take(&mut state.pending_acknowledgements) {
                if let Err(error) = state.owner_event_wake_frontier
                    .acknowledge_resolved_wakes(&receipt)
                {
                    warn!(
                        "Settled-fluid wake acknowledgement remains queued for owner {:?}: {error}",
                        state.owner_identity
                    );
                }
            }
        }
    }
}

fn settled_fluid_owner_key(identity: &FluidOwnerIdentity) -> SettledFluidOwnerKey {
    (
        identity.world_id.clone(),
        identity.terrain_coord,
        identity.source_chunk_origin,
    )
}

fn settled_fluid_epoch_token(epoch: &crate::voxel::VoxelWorldEpoch) -> FluidWorldEpochToken {
    FluidWorldEpochToken {
        world_id: epoch.world_id().to_owned(),
        world_revision: epoch.world_revision(),
        owner_epoch_sequence: epoch.owner_epoch_sequence(),
        shape_table_revision: epoch.shape_table_revision(),
        event_feed_sequence: epoch.event_feed_sequence(),
        edit_ledger_revision: epoch.edit_ledger_revision(),
        fluid_ledger_revision: epoch.fluid_ledger_revision(),
    }
}

fn validate_settled_fluid_event_history(
    epoch: &crate::voxel::VoxelWorldEpoch,
    cursor: u64,
) -> Result<(), String> {
    let events = epoch.events_after(cursor)?;
    if events.is_empty() {
        if epoch.owner_epoch_sequence() != cursor {
            return Err(format!(
                "settled-fluid owner event history is missing after cursor {cursor} (current owner sequence {})",
                epoch.owner_epoch_sequence()
            ));
        }
        return Ok(());
    }
    let mut expected = cursor.checked_add(1)
        .ok_or_else(|| "settled-fluid owner event cursor overflowed".to_owned())?;
    for event in &events {
        if event.sequence != expected || event.owner_epoch_sequence != expected {
            return Err(format!(
                "settled-fluid owner event history is discontinuous at sequence {} (expected {expected})",
                event.sequence
            ));
        }
        expected = expected.checked_add(1)
            .ok_or_else(|| "settled-fluid owner event sequence overflowed".to_owned())?;
    }
    if events.last().map(|event| event.sequence) != Some(epoch.owner_epoch_sequence()) {
        return Err("settled-fluid owner event history does not reach the current owner epoch".to_owned());
    }
    Ok(())
}

impl SettledFluidOwnerRuntimeState {
    fn from_persisted(
        checkpoint: &PersistedFluidRuntimeCheckpoint,
        epoch: &crate::voxel::VoxelWorldEpoch,
    ) -> Result<Self, String> {
        checkpoint.validate_for_epoch(epoch)?;
        if checkpoint.dimension_min_y != epoch.region().dimension_bounds.min_y
            || checkpoint.dimension_max_y_exclusive != epoch.region().dimension_bounds.max_y_exclusive
        {
            return Err("settled-fluid checkpoint dimension bounds changed for the same stable owner; explicit validated initialization is required".to_owned());
        }
        validate_settled_fluid_event_history(epoch, checkpoint.owner_event_wake_frontier.event_cursor)?;
        Ok(Self {
            owner_identity: checkpoint.owner_identity.clone(),
            dimension_min_y: checkpoint.dimension_min_y,
            dimension_max_y_exclusive: checkpoint.dimension_max_y_exclusive,
            token: checkpoint.token.clone(),
            tick: checkpoint.tick,
            donor_cursor: checkpoint.donor_cursor,
            active_donor_frontier: checkpoint.active_donor_frontier.as_ref().map(|positions| {
                positions.iter().copied().map(BlockPosition::from).collect()
            }),
            owner_event_wake_frontier: checkpoint.owner_event_wake_frontier.clone(),
            pending_acknowledgements: Vec::new(),
        })
    }

    fn initialize_from_owner(
        epoch: &crate::voxel::VoxelWorldEpoch,
    ) -> Result<Self, String> {
        let owner_identity = FluidOwnerIdentity::from_epoch(epoch)?;
        let owner_event_wake_frontier = FluidOwnerEventWakeFrontier {
            schema_version: FLUID_OWNER_WAKE_SCHEMA_VERSION,
            owner_identity: owner_identity.clone(),
            // Start at the beginning of this in-memory owner's bounded history. If that history
            // was already evicted, initialization fails rather than skipping unobserved edits.
            event_cursor: 0,
            pending_event_sequence: None,
            pending_cell_offset: 0,
            pending_wakes: Vec::new(),
        };
        owner_event_wake_frontier.validate_for_epoch(epoch)?;
        validate_settled_fluid_event_history(epoch, 0)?;
        Ok(Self {
            owner_identity,
            dimension_min_y: epoch.region().dimension_bounds.min_y,
            dimension_max_y_exclusive: epoch.region().dimension_bounds.max_y_exclusive,
            token: settled_fluid_epoch_token(epoch),
            tick: 0,
            donor_cursor: FluidDonorCursor::default(),
            active_donor_frontier: None,
            owner_event_wake_frontier,
            pending_acknowledgements: Vec::new(),
        })
    }

    fn validate_for_epoch(
        &self,
        epoch: &crate::voxel::VoxelWorldEpoch,
    ) -> Result<(), String> {
        if FluidOwnerIdentity::from_epoch(epoch)? != self.owner_identity {
            return Err("settled-fluid coordinator refuses to rebind a queue to a different stable owner".to_owned());
        }
        if self.dimension_min_y != epoch.region().dimension_bounds.min_y
            || self.dimension_max_y_exclusive != epoch.region().dimension_bounds.max_y_exclusive
        {
            return Err("settled-fluid coordinator refuses to rebind a queue across changed dimension bounds".to_owned());
        }
        let current = settled_fluid_epoch_token(epoch);
        if current.world_revision < self.token.world_revision
            || current.owner_epoch_sequence < self.token.owner_epoch_sequence
            || current.shape_table_revision < self.token.shape_table_revision
            || current.event_feed_sequence < self.token.event_feed_sequence
            || current.edit_ledger_revision < self.token.edit_ledger_revision
            || current.fluid_ledger_revision < self.token.fluid_ledger_revision
        {
            return Err("settled-fluid coordinator rejected a regressed owner/ledger epoch after streaming or unload".to_owned());
        }
        self.owner_event_wake_frontier.validate_for_epoch(epoch)?;
        validate_settled_fluid_event_history(epoch, self.owner_event_wake_frontier.event_cursor)?;
        Ok(())
    }
}

fn synchronize_settled_fluid_owner_revisions(
    owner: &VoxelWorldOwner,
    world_id: &str,
    edit_ledger: &VoxelEditLedger,
    fluid_ledger: &VoxelFluidLedger,
) -> Result<Arc<crate::voxel::VoxelWorldEpoch>, String> {
    let mut epoch = owner.read_epoch()?;
    if epoch.world_id() != world_id {
        return Err("settled-fluid coordinator owner world identity changed".to_owned());
    }

    let edit_revision = edit_ledger.revision_for_world(world_id);
    if edit_revision < epoch.edit_ledger_revision() {
        return Err(format!(
            "settled-fluid owner edit revision {} is ahead of world ledger {edit_revision}",
            epoch.edit_ledger_revision()
        ));
    }
    if edit_revision > epoch.edit_ledger_revision() {
        let snapshot = edit_ledger.snapshot_region(world_id, epoch.region().terrain_coord)?;
        if snapshot.ledger_revision() != edit_revision {
            return Err("settled-fluid owner edit snapshot changed during revision synchronization".to_owned());
        }
        let region = snapshot.apply_to_region(epoch.region(), epoch.registry())?;
        owner.publish_region_with_edit_ledger_revision(
            region,
            epoch.world_revision(),
            edit_revision,
        )?;
        epoch = owner.read_epoch()?;
    }

    let fluid_revision = fluid_ledger.revision_for_world(world_id);
    if fluid_revision < epoch.fluid_ledger_revision() {
        return Err(format!(
            "settled-fluid owner fluid revision {} is ahead of world sidecar {fluid_revision}",
            epoch.fluid_ledger_revision()
        ));
    }
    if fluid_revision > epoch.fluid_ledger_revision() {
        epoch = owner.publish_fluid_ledger_revision(fluid_ledger)?;
    }
    if epoch.edit_ledger_revision() != edit_ledger.revision_for_world(world_id)
        || epoch.fluid_ledger_revision() != fluid_ledger.revision_for_world(world_id)
    {
        return Err("settled-fluid owner revisions changed during fixed-step snapshot synchronization".to_owned());
    }
    Ok(epoch)
}

fn settled_fluid_profile_gate(profiles: Option<&FluidRuntimeProfileSet>) -> bool {
    profiles.is_some_and(|profiles| !profiles.is_empty())
}

impl TerrainVoxelOwnerRuntime {
    /// Capture the source owner and only its four cardinal neighbors as one revision-coherent set.
    ///
    /// Every available owner publication read lock is acquired in the same address order as
    /// cross-owner writers, and all epoch Arcs are cloned before any guard is released. The
    /// captured set is then checked for map-key/world identity and common world, dimension,
    /// registry, and edit-ledger revisions. Missing cardinal owners remain unavailable.
    fn capture_behavior_neighborhood_snapshot_set(
        &self,
        ledger: &VoxelEditLedger,
        source_scope: &crate::voxel::BlockBehaviorOwnerScope,
    ) -> Result<
        (
            Arc<crate::voxel::VoxelWorldEpoch>,
            crate::voxel::BlockBehaviorNeighborhoodSnapshotSet,
        ),
        String,
    > {
        let source_origin = source_scope.source_chunk_origin();
        let world_id = source_scope.world_id();
        let expected_ledger_revision = ledger.revision_for_world(world_id);
        let edge = SOURCE_CHUNKS_PER_TERRAIN_REGION;

        let source_owner = self.by_region.get(&source_origin).cloned().ok_or_else(|| {
            format!("behavior source owner region {source_origin:?} is not currently loaded")
        })?;
        let mut owner_handles = BTreeMap::from([(source_origin, source_owner)]);
        for neighbor_origin in [
            source_origin[0]
                .checked_sub(edge)
                .map(|x| [x, source_origin[1]]),
            source_origin[0]
                .checked_add(edge)
                .map(|x| [x, source_origin[1]]),
            source_origin[1]
                .checked_sub(edge)
                .map(|z| [source_origin[0], z]),
            source_origin[1]
                .checked_add(edge)
                .map(|z| [source_origin[0], z]),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(owner) = self.by_region.get(&neighbor_origin) {
                owner_handles.insert(neighbor_origin, Arc::clone(owner));
            }
        }

        let owner_refs = owner_handles.values().map(Arc::as_ref).collect::<Vec<_>>();
        let owner_epochs = VoxelWorldOwner::read_epochs_consistently(&owner_refs)?;
        let captured_epochs = owner_handles
            .keys()
            .copied()
            .zip(owner_epochs)
            .collect::<BTreeMap<_, _>>();
        for (origin, epoch) in &captured_epochs {
            if epoch.world_id() != world_id || epoch.region().source_chunk_origin != *origin {
                return Err(format!(
                    "behavior owner handle at {origin:?} no longer matches world '{world_id}' and its region key"
                ));
            }
            if epoch.edit_ledger_revision() != expected_ledger_revision {
                return Err(format!(
                    "behavior owner {origin:?} has edit-ledger revision {}, current world ledger is {}",
                    epoch.edit_ledger_revision(),
                    expected_ledger_revision
                ));
            }
        }

        let source_epoch = captured_epochs
            .get(&source_origin)
            .cloned()
            .ok_or_else(|| "behavior capture lost its source owner epoch".to_owned())?;
        let source_world_revision = source_epoch.world_revision();
        let source_dimension_bounds = source_epoch.region().dimension_bounds;
        let source_registry_fingerprint = source_epoch.shape_table().registry_fingerprint();

        for (origin, epoch) in &captured_epochs {
            if epoch.world_revision() != source_world_revision
                || epoch.region().dimension_bounds != source_dimension_bounds
                || epoch.shape_table().registry_fingerprint() != source_registry_fingerprint
            {
                return Err(format!(
                    "behavior owner {origin:?} is not coherent with source world revision, dimension, and block registry"
                ));
            }
        }

        if ledger.revision_for_world(world_id) != expected_ledger_revision {
            return Err(
                "world edit ledger changed during behavior neighborhood snapshot capture"
                    .to_owned(),
            );
        }

        let neighbor_epochs = captured_epochs
            .iter()
            .filter(|(origin, _)| **origin != source_origin)
            .map(|(_, epoch)| Arc::clone(epoch));
        let snapshots = crate::voxel::BlockBehaviorNeighborhoodSnapshotSet::new(
            source_scope.clone(),
            Arc::clone(&source_epoch),
            neighbor_epochs,
        )?;
        Ok((source_epoch, snapshots))
    }
}

#[derive(Resource, Default)]
struct VoxelCatalogueRuntime {
    loaded: bool,
    catalogue: Option<crate::voxel::LoadedBlockCatalogue>,
    source_block_use: Option<Arc<crate::voxel::SourceBlockUseAdapter>>,
    source_block_use_error: Option<String>,
    source_tick_adapter: Option<Arc<crate::voxel::SourceTickBehaviorAdapter>>,
    source_tick_adapter_error: Option<String>,
    error: Option<String>,
}

#[derive(Resource, Default)]
struct MinecraftModelAssetRuntime {
    started: bool,
    ready: bool,
    catalog: Option<Arc<MinecraftModelAssetCatalog>>,
    pending: BTreeMap<String, PendingMinecraftModelMaterial>,
    errors: BTreeMap<String, String>,
}

#[derive(Resource, Default)]
struct MinecraftBlockStateAssetRuntime {
    loaded: bool,
    catalog: Option<Arc<MinecraftBlockStateAssetCatalog>>,
    /// Source-only 1.19.2 blockstate/model AST library compiled from the pinned client closure.
    /// This never registers blocks or assigns source textures as project materials.
    model_library: Option<Arc<crate::voxel::MinecraftBlockModelLibrary>>,
    model_library_error: Option<String>,
    /// State-domain checked source geometry descriptors for the pinned 911 blockstate cohort.
    source_geometry_adapter: Option<Arc<SourceBlockstateGeometryAdapter>>,
    source_geometry_adapter_error: Option<String>,
    /// Separate Big Globe 3.12.0 registry/state evidence; not a vanilla model-index fallback.
    bigglobe_source_adapter: Option<Arc<BigGlobeSourceAdapter>>,
    bigglobe_source_adapter_error: Option<String>,
    /// Canonical source-static descriptors; separate from runtime registry admission.
    static_adapter: Option<Arc<StaticBlockAdapter>>,
    static_adapter_error: Option<String>,
    boolean_interaction_adapter: Option<Arc<BooleanStateInteractionAdapter>>,
    waterlogged_adapter: Option<Arc<WaterloggedBlockAdapter>>,
    error: Option<String>,
}

struct PendingMinecraftModelMaterial {
    image: Option<Handle<Image>>,
    owner_pbr_key: Option<String>,
    render_class: RenderClass,
    alpha_cutoff: Option<f32>,
}

#[derive(Resource, Default)]
struct VoxelItemCatalogueRuntime {
    loaded: bool,
    registry: Option<crate::voxel::VoxelItemRegistry>,
    loot_registry: Option<crate::voxel::VoxelLootRegistry>,
    error: Option<String>,
    active_world_id: Option<String>,
    inventory_valid: bool,
}

const VOXEL_HOTBAR_SLOT_COUNT: usize = 9;

#[derive(Component)]
struct VoxelHotbarHudText;

#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
struct VoxelHotbar {
    slots: Vec<BlockStateKey>,
    selected_slot: usize,
    page: usize,
}

impl VoxelHotbar {
    fn populate_from_catalogue(&mut self, catalogue: &crate::voxel::LoadedBlockCatalogue) {
        self.slots = build_voxel_hotbar_slots(&catalogue.ordered_entries, &catalogue.registry);
        self.selected_slot = 0;
        self.page = 0;
    }

    fn page_count(&self) -> usize {
        self.slots.len().div_ceil(VOXEL_HOTBAR_SLOT_COUNT)
    }

    fn visible_slots(&self) -> &[BlockStateKey] {
        let start = self.page.saturating_mul(VOXEL_HOTBAR_SLOT_COUNT);
        let end = start.saturating_add(VOXEL_HOTBAR_SLOT_COUNT).min(self.slots.len());
        self.slots.get(start..end).unwrap_or(&[])
    }

    fn selected_state(&self) -> Option<&BlockStateKey> {
        self.visible_slots().get(self.selected_slot)
    }

    fn select_slot(&mut self, slot: usize) -> bool {
        if slot >= self.visible_slots().len() {
            return false;
        }
        self.selected_slot = slot;
        true
    }

    fn next_page(&mut self) -> bool {
        let last_page = self.page_count().saturating_sub(1);
        if self.page >= last_page {
            return false;
        }
        self.page += 1;
        self.selected_slot = 0;
        true
    }

    fn previous_page(&mut self) -> bool {
        if self.page == 0 {
            return false;
        }
        self.page -= 1;
        self.selected_slot = 0;
        true
    }
}

/// Builds the complete deterministic creative catalogue. Rendering style and source behavior
/// do not gate basic placement; every non-air identity has a registered placeable definition.
fn build_voxel_hotbar_slots(
    entries: &[crate::voxel::CatalogueEntry],
    registry: &BlockStateRegistry,
) -> Vec<BlockStateKey> {
    entries
        .iter()
        .filter_map(|entry| {
            let raw_state = BlockStateKey::simple(&entry.block_id).ok()?;
            if raw_state.is_air() {
                return None;
            }
            let state = registry.canonicalize(&raw_state).ok()?;
            let definition = registry.definition(&state.block_id)?;
            definition.capabilities.interactions.placeable.then_some(state)
        })
        .collect()
}

fn spawn_voxel_hotbar_hud(mut commands: Commands) {
    commands.spawn((
        VoxelHotbarHudText,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            bottom: Val::Px(24.0),
            width: Val::Px(720.0),
            margin: UiRect::left(Val::Px(-360.0)),
            padding: UiRect::all(Val::Px(10.0)),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border_radius: BorderRadius::MAX,
            ..default()
        },
        BackgroundColor(Color::srgba(0.025, 0.035, 0.045, 0.82)),
        Text::new("Loading voxel catalogue..."),
        TextFont {
            font_size: FontSize::Px(14.0),
            ..default()
        },
        TextColor(Color::WHITE),
        Visibility::Hidden,
    ));
}

fn sync_voxel_hotbar_hud(
    hotbar: Res<VoxelHotbar>,
    inventory: Res<crate::voxel::VoxelInventory>,
    mining_session: Res<crate::voxel::VoxelMiningSession>,
    mode: Res<State<AppMode>>,
    menu: Res<crate::ui::MenuState>,
    console: Res<crate::console::ConsoleState>,
    mut last_content: Local<Option<String>>,
    mut hud: Query<(&mut Text, &mut Visibility), With<VoxelHotbarHudText>>,
) {
    let Ok((mut label, mut visibility)) = hud.single_mut() else {
        return;
    };
    let should_show = *mode.get() == AppMode::Simulation && !menu.visible && !console.open;
    *visibility = if should_show {
        Visibility::Visible
    } else {
        Visibility::Hidden
    };

    let slots = if hotbar.slots.is_empty() {
        "No placeable catalogue blocks".to_owned()
    } else {
        hotbar
            .visible_slots()
            .iter()
            .enumerate()
            .map(|(slot, state)| {
                if slot == hotbar.selected_slot {
                    format!("[{}:{}]", slot + 1, state.block_id.path())
                } else {
                    format!(" {}:{} ", slot + 1, state.block_id.path())
                }
            })
            .collect::<Vec<_>>()
            .join("   ")
    };
    let page = if hotbar.page_count() == 0 {
        "No pages".to_owned()
    } else {
        format!(
            "Page {}/{} · {} placeable blocks",
            hotbar.page + 1,
            hotbar.page_count(),
            hotbar.slots.len()
        )
    };
    let selected_item = inventory.selected_stack().map_or_else(
        || "Empty hand".to_owned(),
        |stack| format!("{} ×{}", stack.item_id.path(), stack.count),
    );
    let mining = if mining_session.progress() > 0.0 {
        format!("Mining {:.0}%", mining_session.progress() * 100.0)
    } else {
        "Hold LMB to mine".to_owned()
    };
    let content = format!("1–9 select · PageUp/PageDown browse · {page}  |  {selected_item}  |  {mining}  |  RMB place\n{slots}");
    if last_content.as_ref() == Some(&content) {
        return;
    }
    *last_content = Some(content.clone());
    *label = Text::new(content);
}

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TerrainStreamingState>()
            .init_resource::<VoxelCatalogueRuntime>()
            .init_resource::<MinecraftModelAssetRuntime>()
            .init_resource::<MinecraftBlockStateAssetRuntime>()
            .init_resource::<VoxelItemCatalogueRuntime>()
            .init_resource::<crate::voxel::VoxelInventory>()
            .init_resource::<crate::voxel::VoxelMiningSession>()
            .init_resource::<VoxelHotbar>()
            .add_systems(
                Startup,
                (
                    load_voxel_block_catalogue,
                    load_minecraft_source_blockstates,
                    spawn_voxel_hotbar_hud,
                )
                    .chain(),
            )
            .init_resource::<VoxelChunkEventFeed>()
            .init_resource::<VoxelChunkReadStore>()
            .init_resource::<TerrainVoxelOwnerRuntime>()
            .init_resource::<SettledFluidCoordinatorRuntime>()
            .init_resource::<SettledFluidProfileAdmission>()
            .init_resource::<crate::voxel::BlockBehaviorScheduler>()
            .init_resource::<crate::voxel::BlockBehaviorOwnerEventCursor>()
            .init_resource::<VoxelChunkProductRegistry>()
            .init_resource::<VoxelEditLedger>()
            .init_resource::<VoxelFluidLedger>()
            .init_resource::<VoxelInteractionSettings>()
            .init_resource::<VoxelInteractionTarget>()
            // FixedUpdate is the single coordinator-owned settled block-fluid operation.
            // It performs the owner/edit/fluid revision catch-up itself before the later Update
            // read-view/collision refresh. Without an explicitly admitted profile resource it is
            // a strict no-op: no queue intake, promotion, tick, or wake acknowledgement.
            .add_systems(FixedUpdate, coordinate_settled_fluid_fixed_step)
            .add_systems(
                Update,
                (
                    prepare_minecraft_model_assets,
                    complete_minecraft_model_material_loads,
                    sync_voxel_item_catalogue,
                    stream_terrain_chunks,
                    sync_voxel_chunk_read_views,
                    rebuild_voxel_region_snapshots,
                )
                    .chain()
                    .after(crate::camera::CameraUpdateSet)
                    .after(crate::world::ChunkStreamingUpdateSet)
                    .after(crate::blocks::BlockUpdateSet)
                    .in_set(TerrainStreamingUpdateSet),
            )
            .add_systems(
                Update,
                (
                    process_voxel_block_behaviors,
                    update_voxel_interaction_target,
                    handle_voxel_interaction_input,
                    sync_voxel_hotbar_hud,
                    draw_voxel_interaction_highlight,
                )
                    .chain()
                    .after(rebuild_voxel_region_snapshots)
                    .after(crate::camera::CameraUpdateSet)
                    .after(crate::world::ChunkStreamingUpdateSet)
                    .after(crate::blocks::BlockUpdateSet)
                    .in_set(TerrainStreamingUpdateSet),
            );
    }
}

/// One owner-scoped FixedUpdate operation in the canonical VoxelTerrain lifecycle.
///
/// Owner revision synchronization runs first. The profile gate then makes the whole scheduling
/// operation inert until a complete explicit FluidRuntimeProfileSet is mounted. This intentionally
/// leaves the current production runtime dormant while source/admission evidence is incomplete.
fn coordinate_settled_fluid_fixed_step(
    mode: Res<State<AppMode>>,
    config: Res<RuntimeConfig>,
    owner_runtime: Res<TerrainVoxelOwnerRuntime>,
    world_state: Res<WorldStateFile>,
    profile_admission: Res<SettledFluidProfileAdmission>,
    mut coordinator: ResMut<SettledFluidCoordinatorRuntime>,
    mut edit_ledger: ResMut<VoxelEditLedger>,
    mut fluid_ledger: ResMut<VoxelFluidLedger>,
) {
    if *mode.get() != AppMode::Simulation
        || !config.world.generation.as_ref().is_some_and(|generation| {
            matches!(generation, WorldGeneration::VoxelTerrain { .. })
        })
    {
        return;
    }

    // Capture every loaded owner's exact synchronized epoch. This precedes the Update read-view
    // and collision refresh; the owner transaction rechecks the same token at commit.
    let mut owner_snapshots = Vec::new();
    for (region_origin, owner) in &owner_runtime.by_region {
        let epoch = match synchronize_settled_fluid_owner_revisions(
            owner,
            &config.world.id,
            &edit_ledger,
            &fluid_ledger,
        ) {
            Ok(epoch) => epoch,
            Err(error) => {
                warn!(
                    "Settled-fluid fixed step deferred for owner region {region_origin:?}: {error}"
                );
                continue;
            }
        };
        if epoch.region().source_chunk_origin != *region_origin {
            warn!(
                "Settled-fluid coordinator rejected owner handle whose region key changed from {region_origin:?}"
            );
            continue;
        }
        owner_snapshots.push((owner.clone(), epoch));
    }

    let Some(profiles) = profile_admission.admitted_profiles() else {
        // No sidecar-wide seeding, event intake, candidate acknowledgement or fixed tick without
        // a complete explicitly admitted reversible profile set.
        return;
    };
    if !settled_fluid_profile_gate(Some(profiles)) {
        return;
    }

    for (owner, epoch) in owner_snapshots {
        let identity = match FluidOwnerIdentity::from_epoch(&epoch) {
            Ok(identity) => identity,
            Err(error) => {
                warn!("Settled-fluid owner identity is invalid: {error}");
                continue;
            }
        };
        let key = settled_fluid_owner_key(&identity);
        let mut state = if let Some(current) = coordinator.by_owner.get(&key) {
            current.clone()
        } else if let Some(checkpoint) = world_state.fluid_runtime_checkpoints.iter().find(|saved| {
            saved.owner_identity == identity
        }) {
            match SettledFluidOwnerRuntimeState::from_persisted(checkpoint, &epoch) {
                Ok(state) => state,
                Err(error) => {
                    warn!(
                        "Settled-fluid checkpoint for owner {identity:?} is not safely restorable: {error}"
                    );
                    continue;
                }
            }
        } else {
            match SettledFluidOwnerRuntimeState::initialize_from_owner(&epoch) {
                Ok(state) => state,
                Err(error) => {
                    warn!(
                        "Settled-fluid event intake for owner {identity:?} requires explicit validated initialization: {error}"
                    );
                    continue;
                }
            }
        };

        if let Err(error) = state.validate_for_epoch(&epoch) {
            // Keep the old entry untouched. In particular, never reset a stale queue to a new
            // owner epoch after streaming/unload or a lost bounded event-history range.
            warn!("Settled-fluid owner {identity:?} is fenced from execution: {error}");
            continue;
        }

        let ingest = match state.owner_event_wake_frontier
            .ingest_owner_events(&owner, MAX_FLUID_WAKE_EVENTS_PER_INGEST)
        {
            Ok(receipt) => receipt,
            Err(error) => {
                warn!("Settled-fluid event intake failed closed for owner {identity:?}: {error}");
                coordinator.by_owner.insert(key, state);
                continue;
            }
        };
        if ingest.has_more_events {
            // Preserve the bounded event cursor and let the next fixed tick continue at the
            // exact partial-event offset.
        }

        let promotion = match state.owner_event_wake_frontier
            .promote_active_donor_wakes(&owner, &fluid_ledger, profiles)
        {
            Ok(receipt) => receipt,
            Err(error) => {
                warn!("Settled-fluid wake promotion failed closed for owner {identity:?}: {error}");
                coordinator.by_owner.insert(key, state);
                continue;
            }
        };

        let mut donors = state.active_donor_frontier
            .as_ref()
            .map(|frontier| frontier.iter().map(|position| (position.x, position.y, position.z)).collect::<BTreeSet<_>>())
            .unwrap_or_default();
        donors.extend(promotion.active_donor_positions.iter().map(|position| {
            (position.x, position.y, position.z)
        }));
        if donors.len() > MAX_FLUID_CELLS_PER_STEP {
            warn!(
                "Settled-fluid active-donor frontier for owner {identity:?} exceeds {MAX_FLUID_CELLS_PER_STEP}; candidate acknowledgement is deferred"
            );
            coordinator.by_owner.insert(key, state);
            continue;
        }
        if state.active_donor_frontier.is_some() || !promotion.active_donor_positions.is_empty() {
            state.active_donor_frontier = Some(donors.iter().map(|(x, y, z)| {
                BlockPosition { x: *x, y: *y, z: *z }
            }).collect());
        }
        if !promotion.resolved_candidates.is_empty() {
            // Keep exact sequence-bound receipts pending until F5 has durably published both
            // this queue and the merged active-donor frontier in one WorldStateFile generation.
            state.pending_acknowledgements.push(promotion.clone());
        }

        if let Some(frontier) = state.active_donor_frontier.as_deref()
            && !frontier.is_empty()
        {
            let next_tick = match state.tick.checked_add(1) {
                Some(tick) => tick,
                None => {
                    warn!("Settled-fluid fixed tick overflowed for owner {identity:?}");
                    coordinator.by_owner.insert(key, state);
                    continue;
                }
            };
            match run_same_owner_fluid_fixed_step(
                &owner,
                &mut edit_ledger,
                &mut fluid_ledger,
                profiles,
                frontier,
                &mut state.donor_cursor,
                next_tick,
                FluidStepRules::default(),
            ) {
                Ok(receipt) => {
                    state.tick = receipt.tick;
                    state.active_donor_frontier = Some(receipt.next_active_donor_positions);
                }
                Err(error) => {
                    warn!("Settled-fluid same-owner fixed step failed closed for {identity:?}: {error}");
                }
            }
        }

        match owner.read_epoch() {
            Ok(current) => state.token = settled_fluid_epoch_token(&current),
            Err(error) => warn!("Could not refresh settled-fluid checkpoint token for {identity:?}: {error}"),
        }
        coordinator.by_owner.insert(key, state);
    }
}

/// Advance owner-scoped neighbor behavior using only coherent canonical owner snapshots.
///
/// The owner epoch sequence is used as a causal ordering token for immediate neighbor updates,
/// not as a simulated game tick. Random/scheduled ticks remain disabled until the runtime has an
/// authoritative source clock and source-defined RNG inputs.
fn process_voxel_block_behaviors(
    config: Res<RuntimeConfig>,
    catalogue_runtime: Res<VoxelCatalogueRuntime>,
    owner_runtime: Res<TerrainVoxelOwnerRuntime>,
    mut scheduler: ResMut<crate::voxel::BlockBehaviorScheduler>,
    mut owner_event_cursor: ResMut<crate::voxel::BlockBehaviorOwnerEventCursor>,
    mut ledger: ResMut<VoxelEditLedger>,
) {
    let Some(catalogue) = catalogue_runtime.catalogue.as_ref() else {
        return;
    };
    let behavior_registry = &catalogue.behavior_registry;
    let world_id = config.world.id.as_str();
    let region_origins = owner_runtime.by_region.keys().copied().collect::<Vec<_>>();

    for region_origin in region_origins {
        let scope = match BlockBehaviorOwnerScope::new(world_id, region_origin) {
            Ok(scope) => scope,
            Err(error) => {
                error!("Invalid voxel behavior owner scope {region_origin:?}: {error}");
                continue;
            }
        };
        let (source_epoch, neighborhood) = match owner_runtime
            .capture_behavior_neighborhood_snapshot_set(&ledger, &scope)
        {
            Ok(snapshot) => snapshot,
            Err(error) => {
                // A missing/stale cardinal owner is unavailable data, not air. Leave the
                // history cursor and pending work untouched so the next frame can retry.
                warn!(
                    "Voxel behavior owner {:?} is waiting for a coherent source/cardinal snapshot: {error}",
                    region_origin
                );
                continue;
            }
        };
        let causal_tick = source_epoch.owner_epoch_sequence();
        let derived = owner_event_cursor.ingest_owner_epoch(
            &mut scheduler,
            &scope,
            &source_epoch,
            causal_tick,
            |events, current_tick| {
                let mut requests = derive_neighbor_update_requests_from_snapshots(
                    &scope,
                    events,
                    current_tick,
                    behavior_registry,
                    &source_epoch,
                    &neighborhood,
                )?;
                // A Sponge neighbor callback can write multiple water cells. Keep it scoped to
                // the same owner whose immutable epoch is committed by evaluate_due_batch.
                let sponge_id = NamespacedId::parse("minecraft:sponge")?;
                requests.retain(|request| {
                    request.expected_state.block_id != sponge_id
                        || &request.owner_scope == &scope
                });
                // Placement is separately admitted only when the canonical owner descriptor
                // and behavior registry both expose the exact registerable Sponge reducer.
                requests.extend(derive_sponge_placement_requests_from_snapshots(
                    &scope,
                    events,
                    current_tick,
                    behavior_registry,
                    &source_epoch,
                    &neighborhood,
                )?);
                Ok(requests)
            },
        );
        if let Err(error) = derived {
            // In particular, event-history eviction and unavailable cross-region samples are
            // not silently skipped. The cursor remains at its last successfully ingested epoch.
            warn!(
                "Voxel behavior event ingestion for owner {:?} was deferred: {error}",
                region_origin
            );
            continue;
        }

        // One event per owner per frame keeps every write-set tied to the same immutable epoch.
        // Owner publication may invalidate the other queued events, which are revalidated on the
        // next frame before they can mutate canonical state.
        let due = match scheduler.due_batch(&scope, causal_tick, 1) {
            Ok(events) => events,
            Err(error) => {
                warn!(
                    "Could not read due voxel behavior events for {:?}: {error}",
                    region_origin
                );
                continue;
            }
        };
        let Some(owner) = owner_runtime.by_region.get(&region_origin) else {
            continue;
        };
        if let Err(error) = execute_neighbor_block_behavior_event(
            &scope,
            &due,
            owner.as_ref(),
            &source_epoch,
            &neighborhood,
            behavior_registry,
            &mut scheduler,
            &mut ledger,
        ) {
            warn!(
                "Voxel neighbor behavior for owner {:?} was deferred: {error}",
                region_origin
            );
        }
    }
}

/// Collects leaf-distance handlers through a data-driven handler tree.
fn collect_leaf_distance_parameters<'a>(
    handler: &'a BlockBehaviorHandler,
    output: &mut Vec<(&'a str, &'a str, u8)>,
) {
    match handler {
        BlockBehaviorHandler::LeafDistanceDecay {
            distance_property,
            persistent_property,
            maximum_distance,
        } => output.push((distance_property, persistent_property, *maximum_distance)),
        BlockBehaviorHandler::Composite { handlers } => {
            for child in handlers {
                collect_leaf_distance_parameters(child, output);
            }
        }
        _ => {}
    }
}

/// Returns one leaf-distance behavior or an error for ambiguous composite definitions.
fn leaf_distance_parameters(
    handler: &BlockBehaviorHandler,
) -> Result<Option<(&str, &str, u8)>, String> {
    let mut matches = Vec::new();
    collect_leaf_distance_parameters(handler, &mut matches);
    match matches.as_slice() {
        [] => Ok(None),
        [parameters] => Ok(Some(*parameters)),
        _ => Err(format!(
            "neighbor handler contains {} leaf-distance reducers; exactly one is supported",
            matches.len()
        )),
    }
}

/// Collects plant-support rules through a data-driven handler tree.
fn collect_plant_support_rules<'a>(
    handler: &'a BlockBehaviorHandler,
    output: &mut Vec<&'a BlockSupportRule>,
) {
    match handler {
        BlockBehaviorHandler::PlantSupport { support } => output.push(support),
        BlockBehaviorHandler::Composite { handlers } => {
            for child in handlers {
                collect_plant_support_rules(child, output);
            }
        }
        _ => {}
    }
}

/// Returns one plant-support rule or an error for ambiguous composite definitions.
fn plant_support_rule(handler: &BlockBehaviorHandler) -> Result<Option<&BlockSupportRule>, String> {
    let mut matches = Vec::new();
    collect_plant_support_rules(handler, &mut matches);
    match matches.as_slice() {
        [] => Ok(None),
        [support] => Ok(Some(*support)),
        _ => Err(format!(
            "neighbor handler contains {} plant-support reducers; exactly one is supported",
            matches.len()
        )),
    }
}

/// Samples one neighboring cell for the source-defined leaf-distance calculation.
///
/// Logs are distance zero. Other leaves contribute their stored distance. Non-leaf blocks and
/// exterior cells contribute no distance. Missing owner data is an error, never implicit air.
fn sample_leaf_neighbor_distance(
    position: BlockPosition,
    maximum_distance: u8,
    neighborhood: &crate::voxel::BlockBehaviorNeighborhoodSnapshotSet,
    registry: &BlockStateRegistry,
    behavior_registry: &crate::voxel::BlockBehaviorRegistry,
    logs_tag: &crate::voxel::NamespacedId,
) -> Result<Option<u8>, String> {
    let neighbor_state = match neighborhood.sample_neighborhood(position)? {
        crate::voxel::BlockBehaviorNeighborhoodSample::Loaded(state) => state,
        crate::voxel::BlockBehaviorNeighborhoodSample::OutsideDimension => return Ok(None),
        crate::voxel::BlockBehaviorNeighborhoodSample::Unavailable => {
            return Err(format!(
                "leaf-distance neighbor at {:?} is unavailable from loaded owner snapshots",
                position
            ));
        }
    };

    if registry.block_tag_contains(logs_tag, &neighbor_state.block_id)? {
        return Ok(Some(0));
    }

    let Some(neighbor_behavior) =
        behavior_registry.registerable_definition(&neighbor_state.block_id)
    else {
        return Ok(None);
    };
    let Some((distance_property, _, neighbor_maximum)) =
        leaf_distance_parameters(&neighbor_behavior.handler)?
    else {
        return Ok(None);
    };
    let value = neighbor_state
        .property(distance_property)
        .ok_or_else(|| {
            format!(
                "leaf neighbor '{}' at {:?} is missing distance property '{}'",
                neighbor_state.block_id, position, distance_property
            )
        })?
        .parse::<u8>()
        .map_err(|error| {
            format!(
                "leaf neighbor '{}' at {:?} has invalid distance: {error}",
                neighbor_state.block_id, position
            )
        })?;
    if value == 0 || value > neighbor_maximum || value > maximum_distance {
        return Err(format!(
            "leaf neighbor '{}' at {:?} has out-of-range distance {}",
            neighbor_state.block_id, position, value
        ));
    }
    Ok(Some(value))
}

/// Evaluates one state-pinned neighbor behavior from coherent source/cardinal snapshots.
///
/// A successful commit advances the owner epoch, so subsequent events are revalidated against a
/// fresh snapshot on the next frame. Plant support and leaf-distance propagation each have their
/// own explicit sample contracts; unknown behavior handlers remain deferred.
fn execute_neighbor_block_behavior_event(
    scope: &BlockBehaviorOwnerScope,
    due: &[crate::voxel::BlockBehaviorScheduledEvent],
    owner: &VoxelWorldOwner,
    source_epoch: &crate::voxel::VoxelWorldEpoch,
    neighborhood: &crate::voxel::BlockBehaviorNeighborhoodSnapshotSet,
    behavior_registry: &crate::voxel::BlockBehaviorRegistry,
    scheduler: &mut crate::voxel::BlockBehaviorScheduler,
    ledger: &mut VoxelEditLedger,
) -> Result<Option<crate::voxel::VoxelBehaviorCommitResult>, String> {
    if due.len() != 1 {
        return Err("neighbor behavior executor requires exactly one due event".to_owned());
    }
    if due[0].owner_scope != *scope
        || !matches!(
            due[0].trigger,
            BlockBehaviorTrigger::Placement | BlockBehaviorTrigger::NeighborUpdate
        )
    {
        return Err(
            "neighbor behavior event has the wrong owner scope or lifecycle trigger".to_owned(),
        );
    }
    let causal_tick = source_epoch.owner_epoch_sequence();
    let logs_tag = crate::voxel::NamespacedId::parse("minecraft:logs")?;

    // The scheduler owns state-pin validation, stale-event acknowledgement, evaluation,
    // owner/ledger atomic commit and queue removal. This closure only resolves the source-backed
    // neighborhood inputs specific to the existing neighbor lifecycle adapters.
    scheduler.evaluate_due_batch(
        scope,
        causal_tick,
        1,
        owner,
        ledger,
        |event, epoch| {
            let sampled = match neighborhood.sample_neighborhood(event.position)? {
                crate::voxel::BlockBehaviorNeighborhoodSample::Loaded(state) => state,
                crate::voxel::BlockBehaviorNeighborhoodSample::OutsideDimension => {
                    return Err(format!(
                        "neighbor behavior position {:?} is outside the active dimension",
                        event.position
                    ));
                }
                crate::voxel::BlockBehaviorNeighborhoodSample::Unavailable => {
                    return Err(format!(
                        "neighbor behavior state at {:?} is unavailable from loaded owner snapshots",
                        event.position
                    ));
                }
            };
            let state = epoch.registry().canonicalize(&sampled)?;
            if state != event.expected_state {
                return Err(format!(
                    "neighbor behavior neighborhood sample at {:?} differs from its pinned state",
                    event.position
                ));
            }

            let runtime_definition = epoch
                .registry()
                .definition(&state.block_id)
                .ok_or_else(|| format!("{} has no runtime block definition", state.block_id))?;
            let behavior_definition = behavior_registry
                .registerable_definition(&state.block_id)
                .ok_or_else(|| format!("{} has no registerable behavior definition", state.block_id))?;
            if behavior_definition.handler != runtime_definition.capabilities.behavior {
                return Err(format!(
                    "{} runtime capability handler differs from the source behavior registry",
                    state.block_id
                ));
            }

            if matches!(
                &runtime_definition.capabilities.behavior,
                BlockBehaviorHandler::SpongeWaterAbsorption
            ) {
                let sponge_behavior = behavior_registry
                    .registerable_definition(&state.block_id)
                    .ok_or_else(|| format!(
                        "{} has no registerable Sponge lifecycle descriptor",
                        state.block_id
                    ))?;
                if sponge_behavior.handler != runtime_definition.capabilities.behavior
                    || !sponge_behavior.handler.supports_trigger(event.trigger)
                {
                    return Err(format!(
                        "{} Sponge lifecycle descriptor does not match the canonical owner handler for {:?}",
                        state.block_id, event.trigger
                    ));
                }
                if event.trigger == BlockBehaviorTrigger::Placement
                    && event.previous_state.is_none()
                {
                    return Err(
                        "Sponge placement callback is missing its canonical previous state"
                            .to_owned(),
                    );
                }

                // evaluate_due_batch re-reads the owner. Reject a mixed-epoch neighborhood
                // before the reducer can inspect any samples.
                neighborhood.validate_current_source_epoch(epoch)?;

                // No production adapter currently proves Water FluidState plus the
                // BucketPickup callback/replacement, LiquidBlock dispatch, or water-plant
                // dropResources side effects. The Sponge entry therefore stays Unresolved and
                // this branch fails closed if a future registry attempts to activate it.
                return Err(
                    "Sponge production absorption is deferred: source-proven BucketPickup, LiquidBlock, and water-plant dropResources adapters are not available"
                        .to_owned(),
                );
            }

            let support_rule = plant_support_rule(&runtime_definition.capabilities.behavior)?;
            let leaf_parameters = leaf_distance_parameters(&runtime_definition.capabilities.behavior)?;
            if support_rule.is_none() && leaf_parameters.is_none() {
                return Err(format!(
                    "neighbor handler for {} has no dedicated production reducer",
                    state.block_id
                ));
            }

            let mut input = BlockBehaviorInput::new(event.trigger, event.position, state);
            if let Some(support_rule) = support_rule {
                let support_satisfied = match event.position.y.checked_sub(1) {
                    None => false,
                    Some(y) => {
                        let support_position = BlockPosition {
                            y,
                            ..event.position
                        };
                        match neighborhood.sample_neighborhood(support_position)? {
                            crate::voxel::BlockBehaviorNeighborhoodSample::OutsideDimension => false,
                            crate::voxel::BlockBehaviorNeighborhoodSample::Unavailable => {
                                return Err(format!(
                                    "plant-support cell {:?} is unavailable from loaded owner snapshots",
                                    support_position
                                ));
                            }
                            crate::voxel::BlockBehaviorNeighborhoodSample::Loaded(support_state) => {
                                let support_definition = epoch
                                    .registry()
                                    .definition(&support_state.block_id)
                                    .ok_or_else(|| {
                                        format!(
                                            "support block '{}' at {:?} has no registered definition",
                                            support_state.block_id, support_position
                                        )
                                    })?;
                                support_rule.is_satisfied_by(
                                    &support_state,
                                    support_definition,
                                    epoch.registry(),
                                )?
                            }
                        }
                    }
                };
                input.support_satisfied = Some(support_satisfied);
            }

            if let Some((_, _, maximum_distance)) = leaf_parameters {
                const NEIGHBOR_OFFSETS: [(i64, i32, i64); 6] = [
                    (0, -1, 0),
                    (0, 1, 0),
                    (0, 0, -1),
                    (0, 0, 1),
                    (-1, 0, 0),
                    (1, 0, 0),
                ];
                let mut distances = Vec::with_capacity(NEIGHBOR_OFFSETS.len());
                for (dx, dy, dz) in NEIGHBOR_OFFSETS {
                    let position = BlockPosition {
                        x: event.position.x.checked_add(dx).ok_or_else(|| {
                            format!("leaf-distance X neighbor overflows at {:?}", event.position)
                        })?,
                        y: event.position.y.checked_add(dy).ok_or_else(|| {
                            format!("leaf-distance Y neighbor overflows at {:?}", event.position)
                        })?,
                        z: event.position.z.checked_add(dz).ok_or_else(|| {
                            format!("leaf-distance Z neighbor overflows at {:?}", event.position)
                        })?,
                    };
                    distances.push(sample_leaf_neighbor_distance(
                        position,
                        maximum_distance,
                        neighborhood,
                        epoch.registry(),
                        behavior_registry,
                        &logs_tag,
                    )?);
                }
                input.leaf_neighbor_distances = distances;
            }
            Ok(input)
        },
    )
}

fn sync_voxel_item_catalogue(
    config: Res<RuntimeConfig>,
    world_state: Res<crate::persistence::WorldStateFile>,
    mut runtime: ResMut<VoxelItemCatalogueRuntime>,
    mut inventory: ResMut<crate::voxel::VoxelInventory>,
) {
    if !runtime.loaded {
        runtime.loaded = true;
        let path = config.paths.data_dir.join("voxel_item_catalogue.json");
        let source = match std::fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                let message = format!(
                    "could not read production voxel item catalogue {}: {error}",
                    path.display()
                );
                warn!("{message}; voxel item mutations remain disabled");
                runtime.error = Some(message);
                String::new()
            }
        };
        if !source.is_empty() {
            match crate::voxel::VoxelItemRegistry::from_json(
                &source,
                crate::voxel::VOXEL_ITEM_CATALOGUE_TARGET_VERSION,
            ) {
                Ok(registry) => {
                    info!(
                        "[VOXEL ITEMS] loaded {} canonical item identities and {} enchantments for Minecraft {} (items blob {}, materials blob {}, enchantments blob {})",
                        registry.len(),
                        registry.enchantment_count(),
                        registry.target_version(),
                        registry.source_item_blob_sha1(),
                        registry.source_materials_blob_sha1(),
                        registry.source_enchantments_blob_sha1()
                    );
                    let loot_path = config.paths.data_dir.join("voxel_loot_catalogue.json");
                    match std::fs::read_to_string(&loot_path) {
                        Ok(loot_source) => match crate::voxel::VoxelLootRegistry::from_json(
                            &loot_source,
                            crate::voxel::VOXEL_ITEM_CATALOGUE_TARGET_VERSION,
                            &registry,
                        ) {
                            Ok(loot) => {
                                info!(
                                    "[VOXEL LOOT] loaded {} block loot tables for Minecraft {} ({} deterministic tables admitted; remainder blocked)",
                                    loot.len(),
                                    loot.target_version(),
                                    loot.supported_count()
                                );
                                runtime.loot_registry = Some(loot);
                            }
                            Err(error) => {
                                let message = format!(
                                    "production voxel loot catalogue validation failed: {error}"
                                );
                                error!("{message}; survival mining remains disabled");
                                runtime.error = Some(message);
                            }
                        },
                        Err(error) => {
                            let message = format!(
                                "could not read production voxel loot catalogue {}: {error}",
                                loot_path.display()
                            );
                            error!("{message}; survival mining remains disabled");
                            runtime.error = Some(message);
                        }
                    }
                    runtime.registry = Some(registry);
                }
                Err(error) => {
                    let message =
                        format!("production voxel item catalogue validation failed: {error}");
                    error!(
                        "{message}; numeric source IDs are not admitted as runtime item handles"
                    );
                    runtime.error = Some(message);
                }
            }
        }
    }

    let world_changed = runtime.active_world_id.as_deref() != Some(world_state.world_id.as_str())
        || world_state.is_changed();
    if !world_changed {
        return;
    }

    // The world-state resource is the authoritative source when selecting or restoring a world.
    // Copy even when registry validation fails so a fail-closed runtime never drops persisted data.
    *inventory = world_state.voxel_inventory.clone();
    runtime.active_world_id = Some(world_state.world_id.clone());
    runtime.inventory_valid = false;
    if let Some(registry) = runtime.registry.as_ref() {
        match inventory.validate(registry) {
            Ok(()) => {
                runtime.inventory_valid = true;
                info!(
                    "[VOXEL ITEMS] restored {} inventory slots for world '{}'",
                    inventory.slots().len(),
                    world_state.world_id
                );
            }
            Err(error) => {
                let message = format!(
                    "saved voxel inventory for world '{}' failed item-registry validation: {error}",
                    world_state.world_id
                );
                error!("{message}; inventory is preserved but unavailable for gameplay");
                runtime.error = Some(message);
            }
        }
    }
}

fn prepare_minecraft_model_assets(
    config: Res<RuntimeConfig>,
    block_materials: Res<BlockMaterials>,
    catalogue_runtime: Res<VoxelCatalogueRuntime>,
    asset_server: Res<AssetServer>,
    mut runtime: ResMut<MinecraftModelAssetRuntime>,
) {
    if runtime.started || !catalogue_runtime.loaded || !block_materials.is_ready() {
        return;
    }
    runtime.started = true;

    let Some(catalogue) = catalogue_runtime.catalogue.as_ref() else {
        runtime.ready = true;
        return;
    };
    let catalog = match MinecraftModelAssetCatalog::load(
        &config.paths.data_dir,
        &config.paths.assets_dir,
        &catalogue.registry,
    ) {
        Ok(catalog) => catalog,
        Err(error) => {
            error!(
                "Minecraft custom-model asset cache could not be initialized: {error}; custom-model blocks remain fail-closed"
            );
            runtime
                .errors
                .insert("resource_pack_manifest".to_owned(), error);
            runtime.ready = true;
            return;
        }
    };

    let mut pending = BTreeMap::new();
    let mut seen_bindings = BTreeSet::new();
    for definition in catalogue.registry.definitions() {
        let capabilities = &definition.capabilities;
        let models = std::iter::once(&capabilities.model).chain(
            capabilities
                .model_variants
                .iter()
                .map(|variant| &variant.model),
        );
        for model in models {
            let ModelGeometry::Custom { model_id } = &model.geometry else {
                continue;
            };
            if !seen_bindings.insert((definition.block_id.clone(), model_id.clone())) {
                continue;
            }
            let Some(cached_model) = catalog.model(model_id) else {
                let message = catalog
                    .error(model_id)
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!("custom model '{model_id}' is absent from the loaded model cache")
                    });
                let key = format!("{}::{model_id}", definition.block_id);
                error!(
                    "Voxel custom-model binding {key} is unavailable: {message}; no material fallback will be created"
                );
                runtime.errors.insert(key, message);
                continue;
            };
            let alpha_cutoff = match custom_model_alpha_contract(
                &definition.block_id,
                capabilities.render_class,
                &config,
            ) {
                Ok(cutoff) => cutoff,
                Err(error) => {
                    let key = format!("{}::{model_id}", definition.block_id);
                    error!("Voxel custom-model binding {key} rejected: {error}");
                    runtime.errors.insert(key, error);
                    continue;
                }
            };

            for batch in &cached_model.material_batches {
                let key =
                    minecraft_model_material_key(&definition.block_id, model_id, &batch.texture_id);
                let owner_pbr_key = match resolve_model_owner_pbr_material_key(
                    &definition.block_id,
                    &batch.asset_path,
                    &config,
                ) {
                    Ok(owner_key) => owner_key,
                    Err(error) => {
                        error!(
                            "Voxel custom-model material '{key}' has an ambiguous owner PBR binding: {error}"
                        );
                        runtime.errors.insert(key, error);
                        continue;
                    }
                };
                let image = if let Some(owner_key) = &owner_pbr_key {
                    if let Err(message) = validate_model_owner_pbr_material_available(
                        &block_materials,
                        owner_key,
                        &batch.asset_path,
                    ) {
                        error!("{message}; no albedo-only material fallback will be created");
                        runtime.errors.insert(key, message);
                        continue;
                    }
                    None
                } else {
                    Some(
                        asset_server
                            .load_builder()
                            .with_settings(|settings: &mut bevy::image::ImageLoaderSettings| {
                                settings.is_srgb = true;
                                settings.asset_usage = bevy::asset::RenderAssetUsages::MAIN_WORLD
                                    | bevy::asset::RenderAssetUsages::RENDER_WORLD;
                            })
                            .load(batch.asset_path.clone()),
                    )
                };
                pending.insert(
                    key,
                    PendingMinecraftModelMaterial {
                        image,
                        owner_pbr_key,
                        render_class: capabilities.render_class,
                        alpha_cutoff,
                    },
                );
            }
        }
    }

    for (model_id, message) in catalog.errors() {
        warn!(
            "Minecraft custom model '{model_id}' was not cached: {message}; registered binding admission remains fail-closed"
        );
    }
    info!(
        "[VOXEL MODEL ASSETS] cached_models={} rejected_models={} pending_texture_materials={}",
        catalog.models().count(),
        catalog.errors().count(),
        pending.len()
    );
    runtime.catalog = Some(Arc::new(catalog));
    runtime.pending = pending;
    runtime.ready = runtime.pending.is_empty();
}

fn validate_model_owner_pbr_material_available(
    block_materials: &BlockMaterials,
    owner_key: &str,
    asset_path: &str,
) -> Result<(), String> {
    if let Some(failure) = block_materials.failures.get(owner_key) {
        return Err(format!(
            "configured owner PBR material '{owner_key}' failed before custom-model binding: {failure}"
        ));
    }
    if !block_materials.materials.contains_key(owner_key) {
        return Err(format!(
            "configured owner PBR material '{owner_key}' is missing for source texture '{asset_path}'"
        ));
    }
    Ok(())
}

fn resolve_model_owner_pbr_material_key(
    block_id: &NamespacedId,
    asset_path: &str,
    config: &RuntimeConfig,
) -> Result<Option<String>, String> {
    if block_id.namespace() != "minecraft" {
        return Ok(None);
    }
    let Some(definition) = config.blocks.blocks.get(block_id.path()) else {
        return Ok(None);
    };

    let face_matches = definition
        .textures
        .face_variants
        .iter()
        .filter(|(_, variant)| variant.albedo == asset_path)
        .map(|(face, _)| format!("{}::{face}", block_id.path()))
        .collect::<Vec<_>>();

    match face_matches.as_slice() {
        // A source path shared by the base texture and exactly one explicit face variant is
        // intentionally face-scoped. C47 established this precedence for Oak Log side.
        [face_key] => Ok(Some(face_key.clone())),
        [] if definition.textures.albedo == asset_path => Ok(Some(block_id.path().to_owned())),
        [] => Ok(None),
        _ => Err(format!(
            "asset path '{asset_path}' matches multiple configured face PBR slots for '{block_id}'"
        )),
    }
}

/// Resolve a pinned vanilla model texture to an optional project-owned PBR material by
/// exact asset path. Shared vanilla textures may legitimately map to one owner material.
/// Genuine absence is distinct from ambiguity: only absence may use the existing Dirt fallback.
fn try_resolve_source_preview_owner_pbr_material_key(
    texture_id: &NamespacedId,
    config: &RuntimeConfig,
) -> Result<Option<String>, String> {
    if texture_id.namespace() != "minecraft" {
        return Err(format!(
            "source texture '{texture_id}' is outside the pinned Minecraft owner-art namespace"
        ));
    }
    let asset_path = format!("textures/{}.png", texture_id.path());
    let mut matches = Vec::new();

    for (material_key, definition) in &config.blocks.blocks {
        let face_matches = definition
            .textures
            .face_variants
            .iter()
            .filter(|(_, variant)| variant.albedo == asset_path)
            .map(|(face, _)| format!("{material_key}::{face}"))
            .collect::<Vec<_>>();

        if !face_matches.is_empty() {
            // Face variants take precedence over the base map for the same material, matching
            // the established Oak Log side/top binding rule.
            matches.extend(face_matches);
        } else if definition.textures.albedo == asset_path {
            matches.push(material_key.clone());
        }
    }

    matches.sort();
    matches.dedup();
    match matches.as_slice() {
        [owner_key] => Ok(Some(owner_key.clone())),
        [] => Ok(None),
        _ => Err(format!(
            "source asset path '{asset_path}' has ambiguous owner PBR bindings: {}",
            matches.join(", ")
        )),
    }
}

/// Strict preview resolver: unlike unresolved render-only fallback, preview admission requires
/// an exact owner PBR binding for every source texture.
fn resolve_source_preview_owner_pbr_material_key(
    texture_id: &NamespacedId,
    config: &RuntimeConfig,
) -> Result<String, String> {
    try_resolve_source_preview_owner_pbr_material_key(texture_id, config)?.ok_or_else(|| {
        format!(
            "no configured project PBR albedo has the exact source asset path 'textures/{}.png'",
            texture_id.path()
        )
    })
}

fn custom_model_alpha_contract(
    block_id: &NamespacedId,
    render_class: RenderClass,
    config: &RuntimeConfig,
) -> Result<Option<f32>, String> {
    match render_class {
        RenderClass::Opaque => Ok(None),
        RenderClass::Cutout | RenderClass::DoubleSidedCutout => {
            let cutoff = if block_id.namespace() == "minecraft" {
                config
                    .blocks
                    .blocks
                    .get(block_id.path())
                    .and_then(|definition| definition.textures.alpha_cutoff)
            } else {
                None
            }
            .ok_or_else(|| {
                format!(
                    "{render_class:?} custom model for '{block_id}' requires an explicit configured alpha_cutoff"
                )
            })?;
            if !cutoff.is_finite() || !(0.0..=1.0).contains(&cutoff) {
                return Err(format!(
                    "custom model alpha_cutoff for '{block_id}' must be finite and within [0, 1]"
                ));
            }
            Ok(Some(cutoff))
        }
        unsupported => Err(format!(
            "custom model render class {unsupported:?} is not implemented by the VoxelTerrain material cache"
        )),
    }
}

fn complete_minecraft_model_material_loads(
    asset_server: Res<AssetServer>,
    mut image_assets: ResMut<Assets<Image>>,
    mut standard_materials: ResMut<Assets<StandardMaterial>>,
    mut block_materials: ResMut<BlockMaterials>,
    mut runtime: ResMut<MinecraftModelAssetRuntime>,
) {
    if !runtime.started || runtime.ready || !block_materials.is_ready() {
        return;
    }

    let mut waiting_for_assets = false;
    let mut failures = BTreeMap::<String, String>::new();
    for (key, pending) in &runtime.pending {
        if let Some(owner_key) = &pending.owner_pbr_key {
            match block_materials.materials.get(owner_key) {
                Some(owner_handle) if standard_materials.get(owner_handle).is_some() => {}
                Some(_) => {
                    failures.insert(
                        key.clone(),
                        format!(
                            "configured owner PBR material '{owner_key}' has no resident StandardMaterial asset"
                        ),
                    );
                }
                None => {
                    let detail = block_materials
                        .failures
                        .get(owner_key)
                        .map(String::as_str)
                        .unwrap_or("owner PBR handle is absent");
                    failures.insert(
                        key.clone(),
                        format!(
                            "configured owner PBR material '{owner_key}' is unavailable: {detail}"
                        ),
                    );
                }
            }
            continue;
        }

        let Some(image) = pending.image.as_ref() else {
            failures.insert(
                key.clone(),
                "pending custom-model material has neither an owner PBR alias nor an image"
                    .to_owned(),
            );
            continue;
        };
        match asset_server.load_state(image.id()) {
            bevy::asset::LoadState::Failed(error) => {
                failures.insert(key.clone(), format!("model texture load failed: {error}"));
            }
            bevy::asset::LoadState::Loaded => {
                match asset_server.recursive_dependency_load_state(image.id()) {
                    bevy::asset::RecursiveDependencyLoadState::Loaded => {}
                    bevy::asset::RecursiveDependencyLoadState::Failed(error) => {
                        failures.insert(
                            key.clone(),
                            format!("model texture dependency load failed: {error}"),
                        );
                    }
                    _ => waiting_for_assets = true,
                }
            }
            _ => waiting_for_assets = true,
        }
    }
    if waiting_for_assets {
        return;
    }

    for (key, pending) in std::mem::take(&mut runtime.pending) {
        if let Some(error) = failures.remove(&key) {
            warn!(
                "Voxel custom-model material '{key}' rejected without a replacement texture: {error}"
            );
            block_materials.failures.insert(key.clone(), error.clone());
            runtime.errors.insert(key, error);
            continue;
        }

        if let Some(owner_key) = pending.owner_pbr_key {
            let Some(owner_handle) = block_materials.materials.get(&owner_key).cloned() else {
                let error = format!(
                    "configured owner PBR material '{owner_key}' disappeared before model-key alias installation"
                );
                block_materials.failures.insert(key.clone(), error.clone());
                runtime.errors.insert(key.clone(), error.clone());
                warn!("Voxel custom-model material '{key}' rejected: {error}");
                continue;
            };
            if standard_materials.get(&owner_handle).is_none() {
                let error = format!(
                    "configured owner PBR material '{owner_key}' lost its resident StandardMaterial asset before alias installation"
                );
                block_materials.failures.insert(key.clone(), error.clone());
                runtime.errors.insert(key.clone(), error.clone());
                warn!("Voxel custom-model material '{key}' rejected: {error}");
                continue;
            }
            block_materials.materials.insert(key, owner_handle);
            continue;
        }

        let Some(image_handle) = pending.image else {
            let error = "pending custom-model material has neither an owner PBR alias nor an image"
                .to_owned();
            block_materials.failures.insert(key.clone(), error.clone());
            runtime.errors.insert(key.clone(), error.clone());
            warn!("Voxel custom-model material '{key}' rejected: {error}");
            continue;
        };
        let Some(mut image) = image_assets.get_mut(&image_handle) else {
            let error = "AssetServer reported a loaded custom-model texture without an Image asset"
                .to_owned();
            warn!("Voxel custom-model material '{key}' rejected: {error}");
            block_materials.failures.insert(key.clone(), error.clone());
            runtime.errors.insert(key, error);
            continue;
        };
        if !crate::blocks::prepare_terrain_albedo_image(&mut image) {
            warn!(
                "Voxel custom-model texture '{key}' uses an unsupported pixel layout for generated sRGB mipmaps; retaining it with the terrain sampler and base level"
            );
        }

        let alpha_mode = match (pending.render_class, pending.alpha_cutoff) {
            (RenderClass::Opaque, None) => AlphaMode::Opaque,
            (RenderClass::Cutout, Some(cutoff))
            | (RenderClass::DoubleSidedCutout, Some(cutoff)) => AlphaMode::Mask(cutoff),
            _ => {
                let error = format!(
                    "custom-model material '{key}' has an inconsistent render-class/alpha contract"
                );
                warn!("{error}; no material was installed");
                block_materials.failures.insert(key.clone(), error.clone());
                runtime.errors.insert(key, error);
                continue;
            }
        };
        let double_sided = pending.render_class == RenderClass::DoubleSidedCutout;
        let material = standard_materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(image_handle),
            alpha_mode,
            double_sided,
            cull_mode: if double_sided {
                None
            } else {
                Some(bevy::render::render_resource::Face::Back)
            },
            ..default()
        });
        block_materials.materials.insert(key, material);
    }
    runtime.ready = true;
}

fn load_voxel_block_catalogue(
    config: Res<RuntimeConfig>,
    mut runtime: ResMut<VoxelCatalogueRuntime>,
    mut hotbar: ResMut<VoxelHotbar>,
) {
    if runtime.loaded {
        return;
    }
    runtime.loaded = true;
    let path = config.paths.data_dir.join("voxel_block_catalogue.json");
    let source = match std::fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) => {
            let message = format!(
                "could not read production voxel catalogue {}: {error}",
                path.display()
            );
            warn!(
                "{message}; VoxelTerrain chunks will fail closed rather than use fallback geometry"
            );
            runtime.error = Some(message);
            return;
        }
    };
    let context = crate::voxel::CatalogueLoadContext {
        project_root: config.paths.project_root.clone(),
        data_root: config.paths.data_dir.clone(),
        project_materials: &config.blocks,
        assets_root: &config.paths.assets_dir,
    };
    match crate::voxel::load_placeable_block_catalogue(&source, context) {
        Ok(catalogue) => {
            let mut counts = [0_usize; 5];
            for entry in &catalogue.ordered_entries {
                let index = match entry.status {
                    crate::voxel::MappingStatus::Available => 0,
                    crate::voxel::MappingStatus::LocalOnly => 1,
                    crate::voxel::MappingStatus::Unresolved => 2,
                    crate::voxel::MappingStatus::Incompatible => 3,
                    crate::voxel::MappingStatus::Unsupported => 4,
                };
                counts[index] += 1;
            }
            info!(
                "Loaded voxel catalogue '{}' schema v{}: available={}, local_only={}, unresolved={}, incompatible={}, unsupported={}; registered states (including placement fallbacks)={}",
                catalogue.catalogue_id,
                crate::voxel::VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION,
                counts[0],
                counts[1],
                counts[2],
                counts[3],
                counts[4],
                catalogue.registry.definitions().count()
            );
            match crate::voxel::SourceTickBehaviorAdapter::from_catalogue(&catalogue) {
                Ok(adapter) => {
                    let coverage = adapter.coverage();
                    info!(
                        "[VOXEL SOURCE TICK ADAPTER] identities={}, random_tick={}, scheduled_tick={}, both={}, registerable_handlers={}, admitted_random={}, admitted_scheduled={}; timing_and_rng=caller_supplied",
                        coverage.identities,
                        coverage.random_tick_identities,
                        coverage.scheduled_tick_identities,
                        coverage.identities_with_both_tick_kinds,
                        coverage.registerable_handlers,
                        coverage.admitted_random_tick_identities,
                        coverage.admitted_scheduled_tick_identities,
                    );
                    runtime.source_tick_adapter = Some(Arc::new(adapter));
                }
                Err(error) => {
                    warn!("[VOXEL SOURCE TICK ADAPTER] {error}; tick scheduling remains unavailable");
                    runtime.source_tick_adapter_error = Some(error);
                }
            }
            match crate::voxel::SourceBlockUseAdapter::from_catalogue(&catalogue) {
                Ok(adapter) => {
                    let coverage = adapter.coverage();
                    info!(
                        "[VOXEL SOURCE USE ADAPTER] identities={}, paired_doors={}, fence_gates={}, trapdoors={}; runtime_admission=unchanged",
                        coverage.block_identities,
                        coverage.paired_door_identities,
                        coverage.fence_gate_identities,
                        coverage.trapdoor_identities,
                    );
                    runtime.source_block_use = Some(Arc::new(adapter));
                }
                Err(error) => {
                    warn!("[VOXEL SOURCE USE ADAPTER] {error}; source interaction remains unavailable");
                    runtime.source_block_use_error = Some(error);
                }
            }
            hotbar.populate_from_catalogue(&catalogue);
            info!(
                "[VOXEL HOTBAR] populated {} placeable non-air catalogue identities across {} pages; page 1 contains {} entries",
                hotbar.slots.len(),
                hotbar.page_count(),
                hotbar.visible_slots().len(),
            );
            runtime.catalogue = Some(catalogue);
        }
        Err(error) => {
            let message = format!("production voxel catalogue validation failed: {error}");
            error!("{message}; no block mapping was registered");
            runtime.error = Some(message);
        }
    }
}

fn load_minecraft_source_blockstates(
    config: Res<RuntimeConfig>,
    catalogue_runtime: Res<VoxelCatalogueRuntime>,
    mut runtime: ResMut<MinecraftBlockStateAssetRuntime>,
) {
    if runtime.loaded {
        return;
    }
    runtime.loaded = true;

    // The deterministic compiler artifact is generated from the exact pinned client JAR by
    // the validation/build pipeline. Load it only from the active project root; reject links,
    // non-regular files and path escapes before parsing the 1,728 model / 829 texture AST.
    let model_manifest_path = config.paths.project_root.join(
        "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
    );
    match std::fs::symlink_metadata(&model_manifest_path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            let message = format!(
                "generated Minecraft block implementation manifest '{}' must be a regular non-symlink file",
                model_manifest_path.display()
            );
            warn!("{message}; full source model library is unavailable");
            runtime.model_library_error = Some(message);
        }
        Ok(_) => {
            let load_result = (|| {
                let canonical_root = std::fs::canonicalize(&config.paths.project_root)
                    .map_err(|error| format!("could not canonicalize project root: {error}"))?;
                let canonical_manifest = std::fs::canonicalize(&model_manifest_path)
                    .map_err(|error| format!("could not canonicalize generated manifest: {error}"))?;
                if !canonical_manifest.starts_with(&canonical_root) {
                    return Err("generated Minecraft model manifest escapes the active project root".to_owned());
                }
                crate::voxel::MinecraftBlockModelLibrary::load_implementation_manifest(
                    &canonical_manifest,
                )
            })();
            match load_result {
                Ok(library) => {
                    info!(
                        "[VOXEL SOURCE MODEL LIBRARY] loaded source-only templates: models={}, textures={}, vanilla_blockstates={}, closure_sha256={}",
                        library.model_count(),
                        library.texture_count(),
                        library.blockstate_count(),
                        library.closure_sha256()
                    );
                    if let Some(catalogue) = catalogue_runtime.catalogue.as_ref() {
                        match SourceBlockstateGeometryAdapter::from_catalogue(catalogue, &library) {
                            Ok(adapter) => {
                                let coverage = adapter.coverage();
                                info!(
                                    "[VOXEL SOURCE GEOMETRY ADAPTER] indexed={}, complete_closures={}, incomplete_closures={}, model_applications={}, outside_model_index={}; admission_effect=none",
                                    coverage.indexed_identities,
                                    coverage.complete_model_closures,
                                    coverage.incomplete_model_closures,
                                    coverage.model_applications,
                                    coverage.outside_model_index,
                                );
                                runtime.source_geometry_adapter = Some(Arc::new(adapter));
                            }
                            Err(error) => {
                                let message = format!("source blockstate geometry adapter failed: {error}");
                                warn!("{message}; source geometry resolution remains unavailable");
                                runtime.source_geometry_adapter_error = Some(message);
                            }
                        }
                    }
                    runtime.model_library = Some(Arc::new(library));
                }
                Err(error) => {
                    let message = format!("pinned Minecraft source model library failed to load: {error}");
                    warn!("{message}; source model applications remain unavailable");
                    runtime.model_library_error = Some(message);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            runtime.model_library_error = Some(format!(
                "generated Minecraft block implementation manifest is not present at '{}'; run the source-driven block compiler to generate it",
                model_manifest_path.display()
            ));
        }
        Err(error) => {
            let message = format!(
                "could not inspect generated Minecraft block implementation manifest '{}': {error}",
                model_manifest_path.display()
            );
            warn!("{message}");
            runtime.model_library_error = Some(message);
        }
    }

    let Some(catalogue) = catalogue_runtime.catalogue.as_ref() else {
        let reason = catalogue_runtime
            .error
            .as_deref()
            .unwrap_or("the canonical voxel catalogue is unavailable");
        let message =
            format!("pinned Minecraft source blockstates were not loaded because {reason}");
        warn!("{message}; no candidate definitions or fallback models were created");
        runtime.error = Some(message);
        return;
    };

    match BigGlobeSourceAdapter::from_catalogue(catalogue) {
        Ok(adapter) => {
            let coverage = adapter.coverage();
            info!(
                "[VOXEL BIG GLOBE SOURCE ADAPTER] identities={}, verified_registry_bindings={}, blockstate_assets={}, missing_assets={}, complete_state_contracts={}, reviewed_behavior_contracts={}, descriptors_without_known_blockers={}; admission_effect=none",
                coverage.identities,
                coverage.verified_registry_bindings,
                coverage.blockstate_asset_pins,
                coverage.missing_blockstate_assets,
                coverage.complete_state_contracts,
                coverage.reviewed_behavior_contracts,
                coverage.descriptors_without_known_blockers,
            );
            runtime.bigglobe_source_adapter = Some(Arc::new(adapter));
        }
        Err(error) => {
            let message = format!("Big Globe source adapter failed to build: {error}");
            warn!("{message}; Big Globe admission remains unchanged");
            runtime.bigglobe_source_adapter_error = Some(message);
        }
    }

    match BooleanStateInteractionAdapter::from_registry(&catalogue.registry) {
        Ok(adapter) => {
            let coverage = adapter.coverage();
            info!(
                "[VOXEL BOOLEAN STATE ADAPTER] block_identities={}, boolean_properties={}; owner_transaction=atomic",
                coverage.block_identities,
                coverage.boolean_properties,
            );
            runtime.boolean_interaction_adapter = Some(Arc::new(adapter));
        }
        Err(error) => warn!("[VOXEL BOOLEAN STATE ADAPTER] {error}"),
    }
    match WaterloggedBlockAdapter::from_registry(&catalogue.registry) {
        Ok(adapter) => {
            let coverage = adapter.coverage();
            info!(
                "[VOXEL WATERLOGGED ADAPTER] block_identities={}; fill_drain=owner_transactional",
                coverage.block_identities,
            );
            runtime.waterlogged_adapter = Some(Arc::new(adapter));
        }
        Err(error) => warn!("[VOXEL WATERLOGGED ADAPTER] {error}"),
    }

    match StaticBlockAdapter::from_catalogue(catalogue, runtime.model_library.as_deref()) {
        Ok(adapter) => {
            let coverage = adapter.coverage();
            info!(
                "[VOXEL STATIC BLOCK ADAPTER] identities={}, indexed_models={}, complete_models={}, owner_materials={}, collision={}, selection={}, physical={}, descriptors_without_known_blockers={}; admission_effect=none",
                coverage.identities,
                coverage.indexed_model_sources,
                coverage.complete_model_sources,
                coverage.owner_material_bindings,
                coverage.collision_descriptors,
                coverage.selection_descriptors,
                coverage.physical_descriptors,
                coverage.descriptors_without_known_blockers,
            );
            runtime.static_adapter = Some(Arc::new(adapter));
        }
        Err(error) => {
            let message = format!("source-static block adapter failed to build: {error}");
            warn!("{message}; canonical block admission is unchanged");
            runtime.static_adapter_error = Some(message);
        }
    }

    match MinecraftBlockStateAssetCatalog::load(
        &config.paths.data_dir,
        &config.paths.assets_dir,
        catalogue,
    ) {
        Ok(source_catalog) => {
            let block_count = source_catalog.blockstates().count();
            let variant_count = source_catalog
                .blockstates()
                .map(|(_, definition)| definition.variants.len())
                .sum::<usize>();
            let model_count = source_catalog.model_dependencies().count();
            let owner_texture_count = source_catalog.owner_texture_paths().count();
            let owner_map_count = source_catalog.owner_map_paths().count();
            info!(
                "[VOXEL SOURCE BLOCKSTATES] loaded source-only records: blocks={block_count}, variants={variant_count}, pinned_model_documents={model_count}, owner_albedos={owner_texture_count}, owner_pbr_maps={owner_map_count}; canonical BlockStateRegistry and candidate status are unchanged"
            );
            runtime.catalog = Some(Arc::new(source_catalog));
        }
        Err(error) => {
            let message = format!("pinned Minecraft source blockstate load failed: {error}");
            warn!("{message}; source model candidates remain unresolved; generic placement fallbacks remain available");
            runtime.error = Some(message);
        }
    }
}

pub(crate) const TERRAIN_REGION_EDGE_CELLS: i64 = CHUNK_CELLS;

#[derive(SystemParam)]
struct TerrainStreamingAssetParams<'w> {
    mode: Res<'w, State<AppMode>>,
    config: Res<'w, RuntimeConfig>,
    grid: Res<'w, GridSpec>,
    block_materials: Res<'w, BlockMaterials>,
    model_assets: Res<'w, MinecraftModelAssetRuntime>,
    source_model_assets: Res<'w, MinecraftBlockStateAssetRuntime>,
    voxel_catalogue: Res<'w, VoxelCatalogueRuntime>,
    voxel_edit_ledger: Res<'w, VoxelEditLedger>,
    voxel_fluid_ledger: Res<'w, VoxelFluidLedger>,
}

#[derive(SystemParam)]
struct TerrainStreamingWorldParams<'w, 's> {
    origin: Res<'w, WorldOrigin>,
    camera: Query<'w, 's, &'static Transform, With<FreeFlyCamera>>,
    spawn_coordinator: ResMut<'w, WorldSpawnCoordinator>,
    owner_runtime: Res<'w, TerrainVoxelOwnerRuntime>,
    product_registry: ResMut<'w, VoxelChunkProductRegistry>,
    state: ResMut<'w, TerrainStreamingState>,
    voxel_events: ResMut<'w, VoxelChunkEventFeed>,
    voxel_store: ResMut<'w, VoxelChunkReadStore>,
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

#[derive(SystemParam)]
struct TerrainStreamingSystemParams<'w, 's> {
    assets: TerrainStreamingAssetParams<'w>,
    world: TerrainStreamingWorldParams<'w, 's>,
}

fn stream_terrain_chunks(
    params: TerrainStreamingSystemParams,
    roots: Query<(Entity, &TerrainChunkRoot)>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let TerrainStreamingSystemParams { assets, world } = params;
    let TerrainStreamingAssetParams {
        mode,
        config,
        grid,
        block_materials,
        model_assets,
        source_model_assets,
        voxel_catalogue,
        voxel_edit_ledger,
        voxel_fluid_ledger,
    } = assets;
    let TerrainStreamingWorldParams {
        origin,
        camera,
        spawn_coordinator: mut spawn_coordinator,
        owner_runtime,
        product_registry: mut product_registry,
        state: mut state,
        voxel_events: mut voxel_events,
        voxel_store: mut voxel_store,
        commands: mut commands,
        meshes: mut meshes,
    } = world;
    let _performance_timer = performance_timer.start("terrain.stream_terrain_chunks");
    if *mode.get() != AppMode::Simulation || state.world_revision_exhausted || !model_assets.ready {
        return;
    }

    let Some(generation) = config.world.generation.as_ref() else {
        unload_voxel_views_for_loaded_terrain(
            &config.world.id,
            state.world_revision,
            &state,
            &roots,
            &mut voxel_store,
            &mut voxel_events,
        );
        clear_terrain(&mut state, &mut commands, &roots, &mut product_registry);
        return;
    };
    let WorldGeneration::VoxelTerrain { settings } = generation else {
        error!(
            "World '{}' does not use the supported canonical VoxelTerrain generation mode",
            config.world.id
        );
        unload_voxel_views_for_loaded_terrain(
            &config.world.id,
            state.world_revision,
            &state,
            &roots,
            &mut voxel_store,
            &mut voxel_events,
        );
        clear_terrain(&mut state, &mut commands, &roots, &mut product_registry);
        return;
    };
    let Some(parameters) =
        TerrainParameters::from_generation_with_dimension(generation, config.world.dimension)
    else {
        error!(
            "VoxelTerrain world '{}' has no valid world-owned dimension bounds",
            config.world.id
        );
        unload_voxel_views_for_loaded_terrain(
            &config.world.id,
            state.world_revision,
            &state,
            &roots,
            &mut voxel_store,
            &mut voxel_events,
        );
        clear_terrain(&mut state, &mut commands, &roots, &mut product_registry);
        return;
    };

    if state.fingerprint.as_ref().is_none_or(|current| {
        !current.matches(&config.world.id, generation, config.world.dimension, *grid)
    }) {
        let previous_world_id = state
            .fingerprint
            .as_ref()
            .map_or(config.world.id.as_str(), |fingerprint| {
                fingerprint.world_id.as_str()
            });
        unload_voxel_views_for_loaded_terrain(
            previous_world_id,
            state.world_revision,
            &state,
            &roots,
            &mut voxel_store,
            &mut voxel_events,
        );
        clear_terrain(&mut state, &mut commands, &roots, &mut product_registry);
        if !state.advance_world_revision() {
            error!(
                "VoxelTerrain world '{}' exhausted its world revision identity space; streaming is disabled until process restart",
                config.world.id
            );
            return;
        }
        state.fingerprint = Some(TerrainConfigFingerprint::new(
            &config.world.id,
            generation,
            config.world.dimension,
            *grid,
        ));
    }

    let Some(catalogue) = voxel_catalogue.catalogue.as_ref() else {
        error!(
            "VoxelTerrain world '{}' cannot stream because its production voxel catalogue is unavailable: {:?}",
            config.world.id, voxel_catalogue.error
        );
        return;
    };
    if !catalogue.ordered_entries.iter().any(|entry| {
        entry.block_id == settings.block_id
            && entry.status == crate::voxel::MappingStatus::Available
    }) {
        error!(
            "VoxelTerrain block '{}' has no validated available catalogue mapping",
            settings.block_id
        );
        return;
    }
    let worker_context = (config.as_ref().clone(), catalogue.registry.clone());

    let camera_transform = camera.iter().next();
    let camera_local = camera_transform.map_or_else(
        || {
            (DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from)) - origin.0)
                .as_vec3()
        },
        |transform| transform.translation,
    );
    let camera_absolute = origin.0 + camera_local.as_dvec3();
    let camera_absolute = spawn_coordinator
        .stream_focus(camera_absolute)
        .unwrap_or(camera_absolute);

    let Ok(camera_cell) = grid.world_to_cell(camera_absolute) else {
        return;
    };
    let center_region = [
        camera_cell.x.div_euclid(CHUNK_CELLS),
        camera_cell.z.div_euclid(CHUNK_CELLS),
    ];
    let load_radius = i64::from(config.engine.streaming.voxel_region_load_radius);
    let unload_radius = i64::from(config.engine.streaming.voxel_region_unload_radius);
    let region_world_size = CHUNK_CELLS as f64 * grid.cell_size_world_units();

    // Unload regions outside the configured residency hysteresis radius.
    let unload = state
        .loaded
        .iter()
        .filter_map(|(coord, entity)| {
            let distance =
                horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, *coord, *grid);
            (distance > unload_radius as f64 * region_world_size).then_some((*coord, *entity))
        })
        .collect::<Vec<_>>();
    for (coord, entity) in unload {
        if let Ok((_, root)) = roots.get(entity)
            && let Some(region) = root.data.voxel_region.as_ref()
        {
            voxel_store.publish_region_unloaded(
                &config.world.id,
                state.world_revision,
                region,
                &mut voxel_events,
            );
            state
                .rebuild_pending
                .retain(|(origin, _), _| origin != &region.source_chunk_origin);
            state
                .rebuild_failed
                .retain(|(origin, _), _| origin != &region.source_chunk_origin);
        }
        commands.entity(entity).despawn();
        state.loaded.remove(&coord);
    }

    // Collect only completed worker tasks; Update never waits for a region build.
    let mut completed = Vec::new();
    for (coord, task) in &mut state.pending {
        if let Some(result) = block_on(poll_once(task)) {
            completed.push((*coord, result));
        }
    }
    for (coord, result) in completed {
        state.pending.remove(&coord);
        match result {
            Ok(generated) => {
                match voxel_generation_snapshot_is_current(
                    &generated.snapshot_identity,
                    &config.world.id,
                    state.world_revision,
                    &voxel_edit_ledger,
                    &owner_runtime,
                ) {
                    Ok(true) => state.ready.push_back(generated),
                    Ok(false) => record_stale_voxel_generation(
                        &mut state,
                        coord,
                        "overlay cursor or target/cardinal owner inputs changed while the generation worker ran".to_owned(),
                    ),
                    Err(error) => record_stale_voxel_generation(
                        &mut state,
                        coord,
                        format!("could not revalidate completed generation snapshot: {error}"),
                    ),
                }
            }
            Err(error) => {
                state.failed.insert(coord);
                error!("Could not generate VoxelTerrain region {coord:?}: {error}");
            }
        }
    }

    let mut candidates = Vec::new();
    for dz in -load_radius..=load_radius {
        for dx in -load_radius..=load_radius {
            let Some(x) = center_region[0].checked_add(dx) else {
                continue;
            };
            let Some(z) = center_region[1].checked_add(dz) else {
                continue;
            };
            let coord = [x, z];
            let distance =
                horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, coord, *grid);
            if distance > load_radius as f64 * region_world_size
                || state.loaded.contains_key(&coord)
                || state.pending.contains_key(&coord)
                || state
                    .ready
                    .iter()
                    .any(|generated| generated.data.coord == coord)
                || state.failed.contains(&coord)
                || state
                    .generation_retry
                    .get(&coord)
                    .is_some_and(|retry| Instant::now() < retry.retry_after)
            {
                continue;
            }
            if let Some(retry) = state.generation_retry.get(&coord) {
                info!(
                    "[VOXEL GENERATION] retrying region {coord:?} after stale snapshot attempt {}: {}",
                    retry.attempts, retry.last_error
                );
            }
            candidates.push((distance, coord));
        }
    }
    candidates.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
    });

    let parallel_limit = config.engine.streaming.max_parallel_voxel_region_builds;
    let parallel_budget = parallel_limit.saturating_sub(state.pending.len() as u32) as usize;
    for (_, coord) in candidates.into_iter().take(parallel_budget) {
        let edit_snapshot = match voxel_edit_ledger.snapshot_region(&config.world.id, coord) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                state.failed.insert(coord);
                error!("Could not snapshot player voxel edits for region {coord:?}: {error}");
                continue;
            }
        };
        let replayed_edit_count = edit_snapshot.edited_block_count();
        let edit_ledger_revision = edit_snapshot.ledger_revision();
        let fluid_ledger_revision = voxel_fluid_ledger.revision_for_world(&config.world.id);
        let snapshot_identity = match capture_voxel_generation_snapshot_identity(
            &config.world.id,
            state.world_revision,
            coord,
            parameters.dimension_bounds,
            edit_ledger_revision,
            &owner_runtime,
        ) {
            Ok(identity) => identity,
            Err(error) => {
                record_stale_voxel_generation(
                    &mut state,
                    coord,
                    format!(
                        "could not capture target/cardinal owner identity at dispatch: {error}"
                    ),
                );
                continue;
            }
        };
        let worker_boundary_overrides = match capture_voxel_generation_boundary_overrides(
            &config.world.id,
            state.world_revision,
            coord,
            parameters.dimension_bounds,
            &owner_runtime,
        ) {
            Ok(overrides) => overrides,
            Err(error) => {
                record_stale_voxel_generation(
                    &mut state,
                    coord,
                    format!("could not snapshot loaded cardinal owner chunks: {error}"),
                );
                continue;
            }
        };
        let owner_halo_override_count = worker_boundary_overrides.len();
        let worker_snapshot_identity = snapshot_identity.clone();
        let worker_world_revision = state.world_revision;
        let worker_fluid_ledger_revision = fluid_ledger_revision;
        let task_parameters = parameters.owned_clone();
        let (worker_config, worker_registry) = worker_context.clone();
        let task_grid = *grid;
        let dispatch_origin = grid.origin_absolute_world_units();
        let dispatch_cell_size = grid.cell_size_world_units();
        let absolute_region_origin = DVec3::new(
            dispatch_origin.x + coord[0] as f64 * CHUNK_CELLS as f64 * dispatch_cell_size,
            0.0,
            dispatch_origin.z + coord[1] as f64 * CHUNK_CELLS as f64 * dispatch_cell_size,
        );
        info!(
            "[VOXEL DISPATCH] world='{}' region={coord:?} camera_absolute={camera_absolute:?} camera_local={camera_local:?} region_origin_absolute={absolute_region_origin:?} world_origin={:?} dimension={:?}",
            config.world.id, origin.0, config.world.dimension
        );

        let worker_model_assets = model_assets.catalog.clone();
        let worker_source_models = capture_source_model_build_assets(&source_model_assets);
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let worker_started = Instant::now();
            let mut data = generation::generate_chunk_with_edit_snapshot(
                coord,
                task_parameters,
                task_grid,
                &worker_registry,
                edit_snapshot,
            )?;
            if !worker_boundary_overrides.is_empty() {
                let generated_region = data
                    .voxel_region
                    .as_ref()
                    .ok_or_else(|| {
                        format!("VoxelTerrain worker returned no canonical region for {coord:?}")
                    })?
                    .clone();
                data.voxel_region = Some(merge_voxel_generation_boundary_overrides(
                    generated_region,
                    worker_boundary_overrides,
                )?);
            }
            if replayed_edit_count > 0 {
                info!(
                    "[VOXEL EDIT REPLAY] world='{}' region={coord:?} replayed_blocks={replayed_edit_count} ledger_revision={edit_ledger_revision}",
                    worker_config.world.id
                );
            }
            let region = data.voxel_region.as_ref().ok_or_else(|| {
                format!("VoxelTerrain worker returned no canonical voxel region for {coord:?}")
            })?;
            // Build against the exact initial owner epoch that sync_voxel_chunk_read_views
            // will construct after installation. This binds registry, shape table, world and
            // overlay cursor before any render/collider products are accepted.
            let worker_owner = create_initial_terrain_voxel_owner(
                worker_config.world.id.clone(),
                worker_world_revision,
                region,
                worker_registry.clone(),
                edit_ledger_revision,
                worker_fluid_ledger_revision,
            )?;
            let worker_owner_epoch = worker_owner.read_epoch()?;

            let voxel_build = build_voxel_region_output(
                region,
                &worker_registry,
                &worker_config,
                &worker_owner_epoch,
                absolute_region_origin,
                None,
                worker_model_assets.as_deref(),
                worker_source_models.as_deref(),
            )?;
            if voxel_build.chunks.values().all(|chunk| chunk.spawn_columns.is_empty()) {
                warn!(
                    "[VOXEL SPAWN] region {coord:?} contains no full-cube occupied columns suitable for player support"
                );
            }

            info!(
                "[VOXEL WORKER COMPLETE] region={coord:?} owner_halo_overrides={owner_halo_override_count} occupied_blocks={} visible_faces={} render_meshes={} spawn_columns={} collision_vertices={} partial_boxes={} mesh_ms={:.2} collision_ms={:.2} total_ms={:.2}",
                voxel_build.block_count,
                voxel_build.visible_face_count,
                voxel_build.chunks.values().map(|chunk| chunk.render_meshes.len()).sum::<usize>(),
                voxel_build.chunks.values().map(|chunk| chunk.spawn_columns.len()).sum::<usize>(),
                voxel_build.collision_vertex_count,
                voxel_build.partial_collider_box_count,
                voxel_build.meshing_elapsed.as_secs_f64() * 1000.0,
                voxel_build.collision_elapsed.as_secs_f64() * 1000.0,
                worker_started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(GeneratedTerrainChunk {
                data,
                voxel_build,
                owner_epoch: worker_owner_epoch,
                snapshot_identity: worker_snapshot_identity,
            })
        });
        state.pending.insert(coord, task);
    }

    if !block_materials.is_ready() {
        return;
    }

    let mut ready = state.ready.drain(..).collect::<Vec<_>>();
    ready.sort_by(|left, right| {
        horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, left.data.coord, *grid)
            .total_cmp(&horizontal_distance_to_chunk(
                camera_absolute.x,
                camera_absolute.z,
                right.data.coord,
                *grid,
            ))
            .then_with(|| left.data.coord.cmp(&right.data.coord))
    });

    let mut spawned = 0_u32;
    for generated in ready {
        let GeneratedTerrainChunk {
            data,
            voxel_build,
            owner_epoch,
            snapshot_identity,
        } = generated;
        let coord = data.coord;
        match voxel_generation_snapshot_is_current(
            &snapshot_identity,
            &config.world.id,
            state.world_revision,
            &voxel_edit_ledger,
            &owner_runtime,
        ) {
            Ok(true) => {}
            Ok(false) => {
                record_stale_voxel_generation(
                    &mut state,
                    coord,
                    "overlay cursor or target/cardinal owner inputs changed before initial region installation".to_owned(),
                );
                continue;
            }
            Err(error) => {
                record_stale_voxel_generation(
                    &mut state,
                    coord,
                    format!("could not revalidate initial region before installation: {error}"),
                );
                continue;
            }
        }
        let distance =
            horizontal_distance_to_chunk(camera_absolute.x, camera_absolute.z, coord, *grid);
        if distance > unload_radius as f64 * region_world_size {
            continue;
        }
        if spawned >= config.engine.streaming.max_chunk_spawns_per_frame {
            state.ready.push_back(GeneratedTerrainChunk {
                data,
                voxel_build,
                owner_epoch,
                snapshot_identity,
            });
            continue;
        }

        let install_started = Instant::now();
        let region = data
            .voxel_region
            .as_ref()
            .ok_or_else(|| format!("ready VoxelTerrain chunk {coord:?} lost its canonical region"));
        let Ok(region) = region else {
            state.failed.insert(coord);
            continue;
        };

        if let Some((missing_key, _)) = voxel_build
            .chunks
            .values()
            .flat_map(|chunk| chunk.render_meshes.iter())
            .find(|(key, _)| !block_materials.materials.contains_key(key))
        {
            state.failed.insert(coord);
            error!(
                "VoxelTerrain chunk {:?} has no resolved StandardMaterial handle for '{missing_key}'",
                coord
            );
            continue;
        }

        let voxel_registry = catalogue.registry.clone();
        let voxel_spawn_bounds = Some(region.dimension_bounds);
        let voxel_spawn_columns = voxel_build
            .chunks
            .values()
            .flat_map(|chunk| chunk.spawn_columns.iter().copied())
            .collect::<Vec<_>>();
        let block_count = voxel_build.block_count;
        let visible_face_count = voxel_build.visible_face_count;
        let partial_collider_box_count = voxel_build.partial_collider_box_count;

        let start_x = grid.origin_absolute_world_units().x
            + data.start_cell[0] as f64 * grid.cell_size_world_units();
        let start_z = grid.origin_absolute_world_units().z
            + data.start_cell[1] as f64 * grid.cell_size_world_units();
        let root_local_translation = Vec3::new(
            (start_x - origin.0.x) as f32,
            -origin.0.y as f32,
            (start_z - origin.0.z) as f32,
        );
        let root = commands
            .spawn((
                Name::new(format!("voxel-region:{}:{}", coord[0], coord[1])),
                RigidBody::Static,
                Visibility::default(),
                Transform::from_translation(root_local_translation),
            ))
            .id();

        let mut installed_chunks = BTreeMap::new();
        let mut render_vertex_count = 0_usize;
        for (source_coord, chunk_build) in voxel_build.chunks {
            let installed_identity = VoxelChunkBuildIdentity::from_product_identity(
                chunk_build.product_identity.clone(),
            )
            .expect("revision-aware terrain builders return owner-bound product identities");
            let mut installed = VoxelChunkInstalledChildren::default();

            if let Some(collider) = chunk_build.collider {
                let child = commands
                    .spawn((
                        Name::new(format!(
                            "terrain-voxel-full-collision:{}:{}:{}:{}",
                            coord[0], coord[1], source_coord[0], source_coord[1]
                        )),
                        collider,
                        Transform::default(),
                        ChildOf(root),
                    ))
                    .id();
                installed.collision_entities.push(child);
            }
            if let Some(collider) = chunk_build.partial_collider {
                let child = commands
                    .spawn((
                        Name::new(format!(
                            "terrain-voxel-partial-collision:{}:{}:{}:{}",
                            coord[0], coord[1], source_coord[0], source_coord[1]
                        )),
                        collider,
                        Transform::default(),
                        ChildOf(root),
                    ))
                    .id();
                installed.collision_entities.push(child);
            }

            render_vertex_count = render_vertex_count.saturating_add(
                install_voxel_chunk_render_meshes(
                    &mut commands,
                    &mut meshes,
                    &block_materials,
                    root,
                    coord,
                    source_coord,
                    chunk_build.render_meshes,
                    &mut installed,
                )
                .expect("voxel material keys were validated before entity creation"),
            );
            installed.render_identity = Some(installed_identity.clone());
            installed.collision_identity = Some(installed_identity);
            installed_chunks.insert(source_coord, installed);
        }
        let voxel_collision_ready = voxel_region_collision_products_ready(
            &owner_epoch,
            region,
            voxel_terrain_origin_absolute(coord, *grid),
            &installed_chunks,
        );

        info!(
            "[VOXEL INSTALL] world='{}' region={coord:?} root={root:?} occupied_blocks={block_count} visible_faces={visible_face_count} render_vertices={render_vertex_count} spawn_columns={} source_chunks={} partial_boxes={} child_avian_colliders_installed={voxel_collision_ready} origin_absolute=({start_x}, {}, {start_z}) origin_local={root_local_translation:?} world_origin={:?}",
            config.world.id,
            voxel_spawn_columns.len(),
            installed_chunks.len(),
            partial_collider_box_count,
            -origin.0.y,
            origin.0
        );

        commands.entity(root).insert(TerrainChunkRoot {
            coord,
            data,
            voxel_chunks: installed_chunks,
            voxel_collision_ready,
            voxel_registry: Some(voxel_registry),
            voxel_spawn_bounds,
            voxel_spawn_columns,
        });
        state.loaded.insert(coord, root);
        state.generation_retry.remove(&coord);
        info!(
            "[VOXEL WORLD] streamed {:?}: {} canonical occupied blocks, {} visible voxel faces, source-chunk meshes/colliders installed",
            coord, block_count, visible_face_count
        );
        info!(
            target: "performance",
            "TERRAIN_INSTALL region={coord:?} main_thread_install_ms={:.2} worker_mesh_ms={:.2} worker_collision_ms={:.2}",
            install_started.elapsed().as_secs_f64() * 1000.0,
            voxel_build.meshing_elapsed.as_secs_f64() * 1000.0,
            voxel_build.collision_elapsed.as_secs_f64() * 1000.0
        );
        spawned += 1;
    }
}

fn clear_terrain(
    state: &mut TerrainStreamingState,
    commands: &mut Commands,
    roots: &Query<(Entity, &TerrainChunkRoot)>,
    products: &mut VoxelChunkProductRegistry,
) {
    for (entity, _) in roots {
        commands.entity(entity).despawn();
    }
    state.pending.clear();
    state.ready.clear();
    state.rebuild_pending.clear();
    state.rebuild_failed.clear();
    state.generation_retry.clear();
    state.loaded.clear();
    state.failed.clear();
    products.clear();
    // Clearing installed terrain does not mint an identity or reset revision exhaustion.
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

fn resolve_voxel_material_key(
    state: &BlockStateKey,
    face: BlockFace,
    maps: &FaceTextureMaps,
    config: &RuntimeConfig,
) -> Result<String, String> {
    if maps.albedo.as_deref() == Some("builtin://unresolved-voxel-block") {
        // Generic placement geometry uses the exact existing project-owned Dirt PBR key.
        // No synthetic material entry or arbitrary source-texture substitution is required.
        return Ok("dirt".to_owned());
    }
    if state.block_id.namespace() != "minecraft" {
        return Err(format!(
            "voxel material resolver has no verified catalogue namespace for {}",
            state.block_id
        ));
    }
    let block_id = state.block_id.path();
    let definition = config.blocks.blocks.get(block_id).ok_or_else(|| {
        format!(
            "voxel block '{}' has no existing project material definition",
            state.block_id
        )
    })?;

    let face_key = match face {
        BlockFace::Up => "top",
        BlockFace::Down
        | BlockFace::North
        | BlockFace::South
        | BlockFace::West
        | BlockFace::East => "side",
    };
    let variant = definition.textures.face_variants.get(face_key);
    let expected_albedo = variant
        .map(|variant| variant.albedo.as_str())
        .unwrap_or(definition.textures.albedo.as_str());
    let expected_normal = variant
        .and_then(|variant| variant.normal.as_deref())
        .or(definition.textures.normal.as_deref());
    let expected_specular = variant
        .and_then(|variant| variant.specular.as_deref())
        .or(definition.textures.specular.as_deref());

    if maps.albedo.as_deref() != Some(expected_albedo)
        || maps.normal.as_deref() != expected_normal
        || maps.specular.as_deref() != expected_specular
    {
        return Err(format!(
            "voxel {face:?} face maps for '{block_id}' do not exactly match its configured project texture definition"
        ));
    }
    // Match the catalogue/material contract: an explicitly declared procedural alpha
    // silhouette may replace only the missing authored albedo. Referenced auxiliary maps
    // remain mandatory and a material without that capability remains fail-closed.
    let allow_procedural_albedo = definition.textures.procedural_alpha_shape.is_some();
    for (role, path) in [
        ("albedo", maps.albedo.as_deref()),
        ("normal", maps.normal.as_deref()),
        ("specular", maps.specular.as_deref()),
    ] {
        let Some(path) = path else {
            continue;
        };
        if !config.paths.assets_dir.join(path).is_file()
            && !(role == "albedo" && allow_procedural_albedo)
        {
            return Err(format!(
                "voxel {face:?} face references missing {role} asset '{path}' for '{block_id}'"
            ));
        }
    }
    Ok(if variant.is_some() {
        format!("{block_id}::{face_key}")
    } else {
        block_id.to_owned()
    })
}

#[cfg(test)]
mod voxel_material_resolver_tests {
    use super::{
        resolve_source_preview_owner_pbr_material_key,
        try_resolve_source_preview_owner_pbr_material_key,
        resolve_voxel_material_key,
    };
    use crate::{
        config::RuntimeConfig,
        voxel::{BlockFace, BlockStateKey, FaceTextureMaps, NamespacedId},
    };

    fn project_runtime_config() -> RuntimeConfig {
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        RuntimeConfig::load(
            project_root.join("data"),
            project_root.join("assets"),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("project runtime config must load for source owner-material mapping")
    }

    #[test]
    fn source_preview_material_mapping_uses_exact_project_asset_paths_and_face_slots() {
        let config = project_runtime_config();
        assert_eq!(
            try_resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("minecraft:block/stone").unwrap(),
                &config,
            )
            .unwrap(),
            Some("stone".to_owned()),
            "a unique exact configured owner asset reuses its existing PBR material key"
        );
        assert_eq!(
            resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("minecraft:block/stone").unwrap(),
                &config,
            )
            .unwrap(),
            "stone"
        );
        let dirt = try_resolve_source_preview_owner_pbr_material_key(
            &NamespacedId::parse("minecraft:block/dirt").unwrap(),
            &config,
        ).unwrap_err();
        assert!(dirt.contains("ambiguous owner PBR bindings"));
        assert!(dirt.contains("dirt"));
        assert!(dirt.contains("mud"));
        assert_eq!(
            resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("minecraft:block/oak_log").unwrap(),
                &config,
            )
            .unwrap(),
            "oak_log::side"
        );
        assert_eq!(
            resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("minecraft:block/oak_log_top").unwrap(),
                &config,
            )
            .unwrap(),
            "oak_log::top"
        );
    }

    #[test]
    fn source_preview_material_mapping_rejects_missing_non_minecraft_and_ambiguous_paths() {
        let mut config = project_runtime_config();
        assert_eq!(
            try_resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("minecraft:block/not_a_project_texture").unwrap(),
                &config,
            )
            .unwrap(),
            None,
            "only a truly unmapped source path may enter the existing Dirt sentinel fallback"
        );
        assert!(
            resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("minecraft:block/not_a_project_texture").unwrap(),
                &config,
            )
            .unwrap_err()
            .contains("no configured project PBR albedo")
        );
        assert!(
            resolve_source_preview_owner_pbr_material_key(
                &NamespacedId::parse("bigglobe:block/dirt").unwrap(),
                &config,
            )
            .unwrap_err()
            .contains("outside the pinned Minecraft owner-art namespace")
        );

        config
            .blocks
            .blocks
            .get_mut("bedrock")
            .expect("Bedrock owner material must be present")
            .textures
            .albedo = "textures/block/dirt.png".to_owned();
        let ambiguous = resolve_source_preview_owner_pbr_material_key(
            &NamespacedId::parse("minecraft:block/dirt").unwrap(),
            &config,
        )
        .unwrap_err();
        assert!(ambiguous.contains("ambiguous owner PBR bindings"));
        assert!(ambiguous.contains("bedrock"));
        assert!(ambiguous.contains("dirt"));
    }

    #[test]
    fn procedural_alpha_materials_allow_only_missing_authored_albedo() {
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = project_root.join("assets");
        let mut config = RuntimeConfig::load(
            project_root.join("data"),
            assets_root,
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("project runtime config must load for the material resolver regression");

        let flower_state = BlockStateKey::simple("minecraft:dandelion").unwrap();
        let flower = config.blocks.blocks.get("dandelion").unwrap();
        let flower_maps = FaceTextureMaps {
            albedo: Some(flower.textures.albedo.clone()),
            normal: flower.textures.normal.clone(),
            specular: flower.textures.specular.clone(),
            ..Default::default()
        };
        assert_eq!(
            resolve_voxel_material_key(&flower_state, BlockFace::Up, &flower_maps, &config)
                .unwrap(),
            "dandelion",
            "a declared procedural flower silhouette may replace its absent authored albedo"
        );

        let flower = config.blocks.blocks.get_mut("dandelion").unwrap();
        flower.textures.normal = Some("textures/block/dandelion_missing_n.png".to_owned());
        let flower_maps = FaceTextureMaps {
            albedo: Some(flower.textures.albedo.clone()),
            normal: flower.textures.normal.clone(),
            specular: flower.textures.specular.clone(),
            ..Default::default()
        };
        let auxiliary_error =
            resolve_voxel_material_key(&flower_state, BlockFace::Up, &flower_maps, &config)
                .unwrap_err();
        assert!(
            auxiliary_error.contains("missing normal asset"),
            "procedural alpha must not hide a missing configured normal map: {auxiliary_error}"
        );

        let solid_state = BlockStateKey::simple("minecraft:granite").unwrap();
        let solid = config.blocks.blocks.get_mut("granite").unwrap();
        solid.textures.albedo = "textures/block/granite_missing.png".to_owned();
        let solid_maps = FaceTextureMaps {
            albedo: Some(solid.textures.albedo.clone()),
            normal: solid.textures.normal.clone(),
            specular: solid.textures.specular.clone(),
            ..Default::default()
        };
        let authored_error =
            resolve_voxel_material_key(&solid_state, BlockFace::Up, &solid_maps, &config)
                .unwrap_err();
        assert!(
            authored_error.contains("missing albedo asset"),
            "materials without procedural alpha must still require authored albedo: {authored_error}"
        );
    }
}

fn source_region_matches_owner_epoch(
    root_region: &crate::voxel::VoxelChunkRegion,
    epoch: &crate::voxel::VoxelWorldEpoch,
) -> bool {
    let owner_region = epoch.region();
    root_region.terrain_coord == owner_region.terrain_coord
        && root_region.source_chunk_origin == owner_region.source_chunk_origin
        && root_region.dimension_bounds == owner_region.dimension_bounds
        && root_region.source_chunks().count() == owner_region.source_chunks().count()
        && owner_region
            .source_chunks()
            .all(|chunk| root_region.source_chunk(chunk.chunk_coord) == Some(chunk))
}

fn make_voxel_region_build_snapshot(
    root_entity: Entity,
    owner: Arc<VoxelWorldOwner>,
    owner_runtime: &TerrainVoxelOwnerRuntime,
    model_assets: Option<Arc<MinecraftModelAssetCatalog>>,
    source_models: Option<Arc<SourceModelBuildAssets>>,
) -> Result<Arc<VoxelRegionBuildSnapshot>, String> {
    const REGION_SOURCE_CHUNKS: i64 = 8;

    let owner_epoch = owner.read_epoch()?;
    let source_origin = owner_epoch.region().source_chunk_origin;
    let end_x = source_origin[0]
        .checked_add(REGION_SOURCE_CHUNKS)
        .ok_or_else(|| "voxel rebuild region X source-chunk extent overflows".to_owned())?;
    let end_z = source_origin[1]
        .checked_add(REGION_SOURCE_CHUNKS)
        .ok_or_else(|| "voxel rebuild region Z source-chunk extent overflows".to_owned())?;
    let min_x = source_origin[0].saturating_sub(1);
    let min_z = source_origin[1].saturating_sub(1);

    // Keep the generator's deterministic cardinal halo when a neighbouring region is not
    // streamed yet. Loaded neighbouring owners below supersede these cached copies by key.
    let mut boundary_chunks = owner_epoch
        .region()
        .boundary_chunks()
        .filter(|chunk| {
            let [chunk_x, chunk_z] = chunk.chunk_coord;
            ((chunk_x == min_x || chunk_x == end_x) && (source_origin[1]..end_z).contains(&chunk_z))
                || ((chunk_z == min_z || chunk_z == end_z)
                    && (source_origin[0]..end_x).contains(&chunk_x))
        })
        .map(|chunk| (chunk.chunk_coord, chunk.clone()))
        .collect::<BTreeMap<_, _>>();
    for neighbour_owner in owner_runtime.by_region.values() {
        if Arc::ptr_eq(neighbour_owner, &owner) {
            continue;
        }
        let neighbour_epoch = neighbour_owner.read_epoch()?;
        if neighbour_epoch.world_id() != owner_epoch.world_id()
            || neighbour_epoch.region().dimension_bounds != owner_epoch.region().dimension_bounds
        {
            continue;
        }
        for chunk in neighbour_epoch.region().source_chunks() {
            let [chunk_x, chunk_z] = chunk.chunk_coord;
            // The voxel mesher asks only for face-adjacent chunks. Do not capture the four
            // diagonal corner owners: they are neither culling dependencies nor part of the
            // generated region's 32-chunk cardinal halo.
            let in_cardinal_halo = ((chunk_x == min_x || chunk_x == end_x)
                && (source_origin[1]..end_z).contains(&chunk_z))
                || ((chunk_z == min_z || chunk_z == end_z)
                    && (source_origin[0]..end_x).contains(&chunk_x));
            if !in_cardinal_halo {
                continue;
            }
            if neighbour_epoch.world_revision() != owner_epoch.world_revision()
                || neighbour_epoch.shape_table().registry_fingerprint()
                    != owner_epoch.shape_table().registry_fingerprint()
            {
                return Err(format!(
                    "cardinal voxel owner {:?} is not on the same world/registry epoch as region {:?}",
                    neighbour_epoch.region().source_chunk_origin,
                    source_origin
                ));
            }
            if neighbour_epoch.is_chunk_loaded(chunk.chunk_coord) {
                boundary_chunks.insert(chunk.chunk_coord, chunk.clone());
            } else {
                // A live owner that explicitly unloaded this source chunk supersedes any
                // generator-cached boundary copy. Keeping old bytes here would make the
                // render/collider builders treat the unavailable neighbor as real geometry.
                boundary_chunks.remove(&chunk.chunk_coord);
            }
        }
    }

    let build_region = owner_epoch
        .region()
        .clone()
        .with_boundary_chunks(boundary_chunks.into_values())?;
    let registry = owner_epoch.registry().clone();
    Ok(Arc::new(VoxelRegionBuildSnapshot {
        root_entity,
        owner_epoch,
        build_region,
        registry,
        model_assets,
        source_models,
    }))
}

fn build_voxel_region_output(
    region: &crate::voxel::VoxelChunkRegion,
    registry: &BlockStateRegistry,
    config: &RuntimeConfig,
    owner_epoch: &crate::voxel::VoxelWorldEpoch,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    model_assets: Option<&MinecraftModelAssetCatalog>,
    source_models: Option<&SourceModelBuildAssets>,
) -> Result<VoxelBuildOutput, String> {
    let owner_revision =
        voxel_state_cache::voxel_product_owner_revision(owner_epoch, terrain_origin_absolute)?;
    let mut spawn_columns =
        voxel_state_cache::build_voxel_spawn_columns_for_chunk(region, registry, target_chunk)?;
    spawn_columns.retain(|column| {
        let source_chunk = [
            column.block_x.div_euclid(SOURCE_CHUNK_EDGE),
            column.block_z.div_euclid(SOURCE_CHUNK_EDGE),
        ];
        !owner_revision.unloaded_chunk_coords.contains(&source_chunk)
    });

    let meshing_started = Instant::now();
    let render = if let Some(source_models) = source_models {
        voxel_mesh::build_voxel_region_products_with_source_models(
            region,
            registry,
            terrain_origin_absolute,
            target_chunk,
            false,
            &owner_revision,
            model_assets,
            &source_models.library,
            &source_models.adapter,
            |texture_id| try_resolve_source_preview_owner_pbr_material_key(texture_id, config),
            |state, face, maps| resolve_voxel_material_key(state, face, maps, config),
        )?
    } else {
        voxel_mesh::build_voxel_region_products_with_models(
            region,
            registry,
            terrain_origin_absolute,
            target_chunk,
            false,
            &owner_revision,
            model_assets,
            |state, face, maps| resolve_voxel_material_key(state, face, maps, config),
        )?
    };
    let meshing_elapsed = meshing_started.elapsed();

    let collision_started = Instant::now();
    let collision_meshes = voxel_collision::build_voxel_collision_products(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        &owner_revision,
    )?;
    let partial_collision_shapes = voxel_mesh::build_voxel_partial_collision_products(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        &owner_revision,
    )?;

    if render.product_identities != collision_meshes.product_identities
        || render.product_identities != partial_collision_shapes.product_identities
    {
        return Err(
            "revision-aware render, full-collider and partial-collider builders returned different per-source-chunk product identities"
                .to_owned(),
        );
    }

    // The product map defines the exact loaded source-chunk set. This deliberately excludes
    // owner-marked unloaded chunks even if their old bytes remain in a region snapshot.
    let product_identities = render.product_identities.clone();
    let mut chunks = BTreeMap::new();
    for (coord, product_identity) in &product_identities {
        chunks.insert(
            *coord,
            VoxelChunkBuildOutput {
                product_identity: product_identity.clone(),
                render_meshes: Vec::new(),
                collider: None,
                partial_collider: None,
                partial_collider_box_count: 0,
                spawn_columns: Vec::new(),
                collision_vertex_count: 0,
                block_count: 0,
                visible_face_count: 0,
            },
        );
    }

    for (chunk_coord, _material_key, mesh) in render.meshes {
        if let Some(chunk) = chunks.get_mut(&chunk_coord) {
            chunk.render_meshes.push((_material_key, mesh));
        }
    }
    for column in spawn_columns {
        let chunk_coord = [
            column.block_x.div_euclid(SOURCE_CHUNK_EDGE),
            column.block_z.div_euclid(SOURCE_CHUNK_EDGE),
        ];
        if let Some(chunk) = chunks.get_mut(&chunk_coord) {
            chunk.spawn_columns.push(column);
        }
    }

    let mut collision_vertex_count = 0_usize;
    for (chunk_coord, mesh) in collision_meshes.meshes {
        let vertices = mesh.count_vertices();
        let collider = Collider::trimesh_from_mesh(&mesh).ok_or_else(|| {
            format!(
                "canonical voxel collision mesh for source chunk {chunk_coord:?} in region {:?} is not a valid Avian trimesh",
                region.terrain_coord
            )
        })?;
        let chunk = chunks
            .get_mut(&chunk_coord)
            .expect("collision builder only returns requested source chunks");
        chunk.collision_vertex_count = vertices;
        chunk.collider = Some(collider);
        collision_vertex_count = collision_vertex_count.saturating_add(vertices);
    }

    let mut partial_collider_box_count = 0_usize;
    for (chunk_coord, shapes) in partial_collision_shapes.shapes {
        let box_count = shapes.len();
        let chunk = chunks
            .get_mut(&chunk_coord)
            .expect("partial collision builder only returns requested source chunks");
        if !shapes.is_empty() {
            chunk.partial_collider = Some(Collider::compound(shapes));
        }
        chunk.partial_collider_box_count = box_count;
        partial_collider_box_count = partial_collider_box_count.saturating_add(box_count);
    }

    let block_count = render.block_count;
    let visible_face_count = render.visible_face_count;
    if let Some(target) = target_chunk
        && let Some(chunk) = chunks.get_mut(&target)
    {
        chunk.block_count = block_count;
        chunk.visible_face_count = visible_face_count;
    }

    let collision_elapsed = collision_started.elapsed();
    Ok(VoxelBuildOutput {
        chunks,
        block_count,
        visible_face_count,
        collision_vertex_count,
        partial_collider_box_count,
        meshing_elapsed,
        collision_elapsed,
    })
}

fn unload_voxel_views_for_loaded_terrain(
    world_id: &str,
    world_revision: u64,
    state: &TerrainStreamingState,
    roots: &Query<(Entity, &TerrainChunkRoot)>,
    store: &mut VoxelChunkReadStore,
    events: &mut VoxelChunkEventFeed,
) {
    for entity in state.loaded.values() {
        if let Ok((_, root)) = roots.get(*entity)
            && let Some(region) = root.data.voxel_region.as_ref()
        {
            store.publish_region_unloaded(world_id, world_revision, region, events);
        }
    }
}

#[derive(SystemParam)]
struct VoxelChunkReadViewStateParams<'w> {
    config: Res<'w, RuntimeConfig>,
    state: Res<'w, TerrainStreamingState>,
    voxel_edit_ledger: Res<'w, VoxelEditLedger>,
    voxel_fluid_ledger: Res<'w, VoxelFluidLedger>,
    grid: Res<'w, GridSpec>,
    origin: Res<'w, WorldOrigin>,
    model_assets: Res<'w, MinecraftModelAssetRuntime>,
    source_model_assets: Res<'w, MinecraftBlockStateAssetRuntime>,
    behavior_scheduler: ResMut<'w, crate::voxel::BlockBehaviorScheduler>,
    behavior_owner_event_cursor: ResMut<'w, crate::voxel::BlockBehaviorOwnerEventCursor>,
    products: ResMut<'w, VoxelChunkProductRegistry>,
    collision_owner: Option<ResMut<'w, CollisionSnapshotOwner>>,
    collision_consumer: Option<Res<'w, CollisionSnapshotGpuConsumer>>,
}

#[derive(SystemParam)]
struct VoxelChunkReadViewWorldParams<'w, 's> {
    roots: Query<'w, 's, (Entity, &'static mut TerrainChunkRoot)>,
    store: ResMut<'w, VoxelChunkReadStore>,
    events: ResMut<'w, VoxelChunkEventFeed>,
    owner_runtime: ResMut<'w, TerrainVoxelOwnerRuntime>,
}

#[derive(SystemParam)]
struct VoxelChunkReadViewSystemParams<'w, 's> {
    state: VoxelChunkReadViewStateParams<'w>,
    world: VoxelChunkReadViewWorldParams<'w, 's>,
}

fn sync_voxel_chunk_read_views(
    params: VoxelChunkReadViewSystemParams,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let VoxelChunkReadViewSystemParams { state, world } = params;
    let VoxelChunkReadViewStateParams {
        config,
        state,
        voxel_edit_ledger,
        voxel_fluid_ledger,
        grid,
        origin,
        model_assets,
        source_model_assets,
        behavior_scheduler: mut behavior_scheduler,
        behavior_owner_event_cursor: mut behavior_owner_event_cursor,
        products: mut products,
        collision_owner: mut collision_owner,
        collision_consumer,
    } = state;
    let VoxelChunkReadViewWorldParams {
        roots: mut roots,
        store: mut store,
        events: mut events,
        owner_runtime: mut owner_runtime,
    } = world;
    let _performance_timer = performance_timer.start("terrain.sync_voxel_chunk_read_views");
    let mut live_region_origins = BTreeSet::new();
    for (root_entity, root) in &mut roots {
        let (Some(root_region), Some(root_registry)) = (
            root.data.voxel_region.as_ref(),
            root.voxel_registry.as_ref(),
        ) else {
            continue;
        };
        let region_key = root_region.source_chunk_origin;
        live_region_origins.insert(region_key);

        // Once an owner exists, it—not the root's originally generated region—is the
        // authoritative post-edit source for read views and downstream snapshots. The edit
        // ledger cursor is per-world, so every loaded owner region must catch up after a write
        // committed in another region before it can accept its own next edit.
        let mut owner_epoch_snapshot = if let Some(owner) =
            owner_runtime.by_region.get(&region_key).cloned()
        {
            let mut epoch = match owner.read_epoch() {
                Ok(epoch) => epoch,
                Err(error) => {
                    error!(
                        "Could not read canonical voxel owner for {:?}: {error}",
                        root.coord
                    );
                    continue;
                }
            };
            let ledger_revision = voxel_edit_ledger.revision_for_world(&config.world.id);
            if ledger_revision < epoch.edit_ledger_revision() {
                error!(
                    "VoxelTerrain region {:?} owner overlay cursor {} is ahead of world ledger {}",
                    root.coord,
                    epoch.edit_ledger_revision(),
                    ledger_revision
                );
                continue;
            }
            if ledger_revision > epoch.edit_ledger_revision() {
                let edit_snapshot = match voxel_edit_ledger
                    .snapshot_region(&config.world.id, epoch.region().terrain_coord)
                {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        error!(
                            "Could not snapshot remote voxel edits for {:?}: {error}",
                            root.coord
                        );
                        continue;
                    }
                };
                if edit_snapshot.ledger_revision() != ledger_revision {
                    warn!(
                        "VoxelTerrain region {:?} edit snapshot changed during owner catch-up (captured {}, current {})",
                        root.coord,
                        edit_snapshot.ledger_revision(),
                        ledger_revision
                    );
                    continue;
                }
                let replayed_region =
                    match edit_snapshot.apply_to_region(epoch.region(), epoch.registry()) {
                        Ok(region) => region,
                        Err(error) => {
                            error!(
                                "Could not replay world edit overlay into {:?}: {error}",
                                root.coord
                            );
                            continue;
                        }
                    };
                if let Err(error) = owner.publish_region_with_edit_ledger_revision(
                    replayed_region,
                    epoch.world_revision(),
                    ledger_revision,
                ) {
                    error!(
                        "Could not synchronize voxel owner overlay cursor for {:?}: {error}",
                        root.coord
                    );
                    continue;
                }
                epoch = match owner.read_epoch() {
                    Ok(epoch) => epoch,
                    Err(error) => {
                        error!(
                            "Could not reread synchronized voxel owner for {:?}: {error}",
                            root.coord
                        );
                        continue;
                    }
                };
            }
            let fluid_ledger_revision = voxel_fluid_ledger.revision_for_world(&config.world.id);
            if fluid_ledger_revision < epoch.fluid_ledger_revision() {
                warn!(
                    "VoxelTerrain region {:?} owner fluid-ledger cursor {} is ahead of world ledger {}; keeping the prior read epoch and deferring fluid work",
                    root.coord,
                    epoch.fluid_ledger_revision(),
                    fluid_ledger_revision
                );
            } else if fluid_ledger_revision > epoch.fluid_ledger_revision() {
                match owner.publish_fluid_ledger_revision(&voxel_fluid_ledger) {
                    Ok(synchronized) => epoch = synchronized,
                    Err(error) => warn!(
                        "VoxelTerrain region {:?} could not validate/catch up its settled-fluid ledger; read rendering remains available and fluid work stays deferred: {error}",
                        root.coord
                    ),
                }
            }
            Some(epoch)
        } else {
            None
        };
        let (region, registry, world_revision, owner_sequence, edit_revision) =
            if let Some(epoch) = owner_epoch_snapshot.as_deref() {
                (
                    epoch.region(),
                    root_registry,
                    epoch.world_revision(),
                    Some(epoch.owner_epoch_sequence()),
                    Some(epoch.edit_ledger_revision()),
                )
            } else {
                (root_region, root_registry, state.world_revision, None, None)
            };
        let shape_table = match CollisionShapeTable::from_registry(registry) {
            Ok(table) => table,
            Err(error) => {
                error!(
                    "Terrain {:?} has no source-representable collision shape table: {error}",
                    root.coord
                );
                behavior_owner_event_cursor
                    .forget_owner_region(&mut behavior_scheduler, region_key);
                owner_runtime.by_region.remove(&region_key);
                continue;
            }
        };

        // The read interface represents only owner-loaded chunks. Old chunk bytes may remain
        // in the immutable owner region after an unload, but they are unavailable to interaction,
        // collision adapters and liquid consumers until the owner explicitly reloads them.
        let unloaded_source_chunks = owner_epoch_snapshot
            .as_deref()
            .map(|epoch| epoch.unloaded_chunks().clone())
            .unwrap_or_default();

        // Validate the cache against exact canonical source-chunk revisions and availability. A
        // mere key-presence check would retain stale pre-edit or owner-unloaded snapshots.
        let publication_is_current = owner_runtime
            .published_regions
            .get(&region_key)
            .is_some_and(|(published_entity, published_revision)| {
                *published_entity == root_entity && *published_revision == state.world_revision
            })
            && owner_runtime.by_region.contains_key(&region_key)
            && owner_epoch_snapshot.as_deref().is_some_and(|epoch| {
                epoch.shape_table().registry_fingerprint() == shape_table.registry_fingerprint()
            })
            && region
                .source_chunks()
                .filter(|chunk| !unloaded_source_chunks.contains(&chunk.chunk_coord))
                .all(|chunk| {
                    store.contains_source_chunk_snapshot(
                        &config.world.id,
                        world_revision,
                        chunk.chunk_coord,
                        chunk.chunk_revision(),
                        owner_sequence,
                        edit_revision,
                    )
                })
            && region
                .source_chunks()
                .filter(|chunk| unloaded_source_chunks.contains(&chunk.chunk_coord))
                .all(|chunk| !store.contains_source_chunk(chunk.chunk_coord));
        if publication_is_current {
            continue;
        }

        let previous_sequence = events.latest_sequence();
        if let Err(error) = store.publish_region_loaded_with_metadata_excluding_unloaded(
            &config.world.id,
            world_revision,
            owner_sequence,
            edit_revision,
            &unloaded_source_chunks,
            region,
            registry,
            &mut events,
        ) {
            error!(
                "Could not publish voxel read interface for terrain chunk {:?}: {error}",
                root.coord
            );
            continue;
        }
        let published_notices = events.latest_sequence().saturating_sub(previous_sequence);
        if published_notices > 0 {
            info!(
                "[VOXEL INTERFACE] terrain {:?} published {} source-chunk lifecycle notices (world revision {})",
                root.coord, published_notices, state.world_revision
            );
        }

        let existing = owner_runtime.by_region.get(&region_key).cloned();
        let owner = if let Some(owner) = existing {
            let epoch = match owner.read_epoch() {
                Ok(epoch) => epoch,
                Err(error) => {
                    error!("Could not read terrain voxel owner epoch: {error}");
                    behavior_owner_event_cursor
                        .forget_owner_region(&mut behavior_scheduler, region_key);
                    owner_runtime.by_region.remove(&region_key);
                    continue;
                }
            };
            let incompatible_region = epoch.world_id() != config.world.id
                || epoch.region().terrain_coord != region.terrain_coord
                || epoch.region().source_chunk_origin != region.source_chunk_origin
                || epoch.region().dimension_bounds != region.dimension_bounds;

            if incompatible_region {
                None
            } else {
                let registry_changed = epoch.shape_table().registry_fingerprint()
                    != shape_table.registry_fingerprint();
                let shape_table_changed = epoch.shape_table_revision() != shape_table.revision();
                let mut revision_published = false;
                if registry_changed {
                    if let Err(error) = owner.replace_registry_and_shape_table(
                        registry.clone(),
                        shape_table.clone(),
                        state.world_revision,
                    ) {
                        error!("Could not publish terrain voxel registry/shape epoch: {error}");
                        behavior_owner_event_cursor
                            .forget_owner_region(&mut behavior_scheduler, region_key);
                        owner_runtime.by_region.remove(&region_key);
                        continue;
                    }
                    revision_published = true;
                } else if shape_table_changed {
                    if let Err(error) =
                        owner.replace_shape_table(shape_table.clone(), state.world_revision)
                    {
                        error!("Could not publish terrain collision shape epoch: {error}");
                        behavior_owner_event_cursor
                            .forget_owner_region(&mut behavior_scheduler, region_key);
                        owner_runtime.by_region.remove(&region_key);
                        continue;
                    }
                    revision_published = true;
                }

                let latest = match owner.read_epoch() {
                    Ok(epoch) => epoch,
                    Err(error) => {
                        error!("Could not reread terrain voxel owner epoch: {error}");
                        behavior_owner_event_cursor
                            .forget_owner_region(&mut behavior_scheduler, region_key);
                        owner_runtime.by_region.remove(&region_key);
                        continue;
                    }
                };
                if latest.region() != region
                    || (latest.world_revision() != state.world_revision && !revision_published)
                {
                    if let Err(error) = owner.publish_region(region.clone(), state.world_revision) {
                        error!("Could not publish terrain source-region revision: {error}");
                        behavior_owner_event_cursor
                            .forget_owner_region(&mut behavior_scheduler, region_key);
                        owner_runtime.by_region.remove(&region_key);
                        continue;
                    }
                }
                Some(owner)
            }
        } else {
            None
        };

        let owner = if let Some(owner) = owner {
            owner
        } else {
            match create_initial_terrain_voxel_owner(
                config.world.id.clone(),
                state.world_revision,
                region,
                registry.clone(),
                voxel_edit_ledger.revision_for_world(&config.world.id),
                voxel_fluid_ledger.revision_for_world(&config.world.id),
            ) {
                Ok(owner) => Arc::new(owner),
                Err(error) => {
                    error!(
                        "Could not construct terrain VoxelWorldOwner for {:?}: {error}",
                        root.coord
                    );
                    behavior_owner_event_cursor
                        .forget_owner_region(&mut behavior_scheduler, region_key);
                    owner_runtime.by_region.remove(&region_key);
                    continue;
                }
            }
        };
        if owner_runtime
            .by_region
            .get(&region_key)
            .is_some_and(|current| !Arc::ptr_eq(current, &owner))
        {
            behavior_owner_event_cursor.forget_owner_region(&mut behavior_scheduler, region_key);
        }
        owner_runtime.by_region.insert(region_key, owner);
        owner_runtime
            .published_regions
            .insert(region_key, (root_entity, state.world_revision));
    }
    let unloaded_owner_regions = owner_runtime
        .by_region
        .keys()
        .copied()
        .filter(|region_origin| !live_region_origins.contains(region_origin))
        .collect::<Vec<_>>();
    for region_origin in unloaded_owner_regions {
        behavior_owner_event_cursor.forget_owner_region(&mut behavior_scheduler, region_origin);
    }
    owner_runtime
        .by_region
        .retain(|region_origin, _| live_region_origins.contains(region_origin));
    owner_runtime
        .published_regions
        .retain(|region_origin, _| live_region_origins.contains(region_origin));
    products.retain_regions(&live_region_origins);

    let rebase_position = if (grid.cell_size_world_units() - 1.0).abs() <= 1.0e-9 {
        absolute_world_origin_block_position(origin.0).ok()
    } else {
        None
    };
    let active_owner = rebase_position.and_then(|rebase| {
        owner_runtime.by_region.values().find_map(|owner| {
            let epoch = owner.read_epoch().ok()?;
            let region = epoch.region();
            let expected_x = region.source_chunk_origin[0].checked_mul(SOURCE_CHUNK_EDGE)?;
            let expected_z = region.source_chunk_origin[1].checked_mul(SOURCE_CHUNK_EDGE)?;
            let max_y = rebase.y.checked_add(96)?;
            (rebase.x == expected_x
                && rebase.z == expected_z
                && rebase.y >= region.dimension_bounds.min_y
                && max_y <= region.dimension_bounds.max_y_exclusive)
                .then(|| (owner.clone(), rebase))
        })
    });

    if let (Some((owner, rebase)), Some(snapshot_owner), Some(consumer)) = (
        active_owner,
        collision_owner.as_deref_mut(),
        collision_consumer.as_deref(),
    ) {
        let current_origin = owner
            .read_epoch()
            .map(|epoch| epoch.absolute_rebase_origin());
        if current_origin != Ok(rebase) {
            if let Err(error) = owner.publish_rebase(rebase) {
                error!("Could not publish terrain collision rebase: {error}");
                if owner_runtime.active_owner.take().is_some() {
                    consumer.invalidate_all();
                    snapshot_owner.clear_owner();
                }
                return;
            }
        }

        let changed = owner_runtime
            .active_owner
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(active, &owner));
        if changed || !snapshot_owner.has_owner() {
            if changed {
                consumer.invalidate_all();
            }
            match owner.read_epoch() {
                Ok(epoch) => info!(
                    "[VOXEL COLLISION] installed terrain owner world={} world_revision={} owner_epoch={} chunk_feed={} shape_revision={} region={:?} rebase={:?}",
                    epoch.world_id(),
                    epoch.world_revision(),
                    epoch.owner_epoch_sequence(),
                    epoch.event_feed_sequence(),
                    epoch.shape_table_revision(),
                    epoch.region().source_chunk_origin,
                    epoch.absolute_rebase_origin(),
                ),
                Err(error) => {
                    error!("Could not inspect installed terrain owner epoch: {error}");
                    consumer.invalidate_all();
                    snapshot_owner.clear_owner();
                    owner_runtime.active_owner = None;
                    return;
                }
            }
            snapshot_owner.set_owner_from_registry(owner.clone());
            owner_runtime.active_owner = Some(owner);
        }
    } else if let (Some(snapshot_owner), Some(consumer)) = (
        collision_owner.as_deref_mut(),
        collision_consumer.as_deref(),
    ) {
        if owner_runtime.active_owner.take().is_some() {
            consumer.invalidate_all();
            snapshot_owner.clear_owner();
        }
    }

    // Initial products predate owner creation. Record separate render and collider identities
    // only when their immutable input still equals the newly published owner epoch.
    for (root_entity, mut root) in &mut roots {
        let Some(region) = root.data.voxel_region.as_ref() else {
            continue;
        };
        let region_origin = region.source_chunk_origin;
        let Some(owner) = owner_runtime.by_region.get(&region_origin) else {
            continue;
        };
        let Ok(epoch) = owner.read_epoch() else {
            continue;
        };
        if !source_region_matches_owner_epoch(region, &epoch) {
            let source_chunks = root.voxel_chunks.keys().copied().collect::<Vec<_>>();
            for source_chunk in source_chunks {
                products.set(
                    region_origin,
                    source_chunk,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
            }
            continue;
        }
        let Ok(snapshot) = make_voxel_region_build_snapshot(
            root_entity,
            owner.clone(),
            &owner_runtime,
            model_assets.catalog.clone(),
            capture_source_model_build_assets(&source_model_assets),
        ) else {
            continue;
        };
        let terrain_origin_absolute =
            voxel_terrain_origin_absolute(snapshot.owner_epoch.region().terrain_coord, *grid);
        let owner_revision = match voxel_state_cache::voxel_product_owner_revision(
            &snapshot.owner_epoch,
            terrain_origin_absolute,
        ) {
            Ok(revision) => revision,
            Err(error) => {
                warn!(
                    "Could not capture VoxelTerrain product revision for {:?}: {error}",
                    root.coord
                );
                continue;
            }
        };
        if let Err(error) = voxel_state_cache::validate_voxel_product_owner_revision(
            &owner_revision,
            &snapshot.build_region,
            &snapshot.registry,
            terrain_origin_absolute,
        ) {
            warn!(
                "VoxelTerrain product snapshot for {:?} does not match its owner epoch: {error}",
                root.coord
            );
            for source_chunk in root.voxel_chunks.keys().copied() {
                products.set(
                    region_origin,
                    source_chunk,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
            }
            continue;
        }
        let identities = root
            .voxel_chunks
            .keys()
            .map(|source_coord| {
                (
                    *source_coord,
                    VoxelChunkBuildIdentity::capture_with_validated_product_revision(
                        &owner_revision,
                        &snapshot.build_region,
                        *source_coord,
                    ),
                )
            })
            .collect::<Vec<_>>();
        for (source_coord, identity) in identities {
            let Some(identity) = identity else {
                products.set(
                    region_origin,
                    source_coord,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
                continue;
            };
            if let Some(installed) = root.voxel_chunks.get_mut(&source_coord) {
                // Never infer product provenance from the current owner snapshot. Initial and
                // rebuilt products must carry the exact identity returned by their builders.
                let render_identity = installed.render_identity.clone();
                let collision_identity = installed.collision_identity.clone();
                if render_identity.as_ref() == Some(&identity)
                    && collision_identity.as_ref() == Some(&identity)
                {
                    products.set(
                        region_origin,
                        source_coord,
                        VoxelChunkProductStatus::Current { identity },
                    );
                } else {
                    products.set(
                        region_origin,
                        source_coord,
                        VoxelChunkProductStatus::Rebuilding {
                            desired: identity,
                            render_identity,
                            collision_identity,
                            attempts: 0,
                        },
                    );
                }
            }
        }
    }
}

/// Rebuilds only source chunks whose own or cardinal-neighbour geometry inputs changed.
///
/// Each task is bounded to one 16×16 source chunk and carries the complete product identity
/// from one immutable owner/halo snapshot. The stale render may remain as a visual fallback,
/// but outdated collision is invalidated and target/spawn readiness remain gated on failure.
fn rebuild_voxel_region_snapshots(
    params: TerrainStreamingSystemParams,
    mut roots: Query<(Entity, &mut TerrainChunkRoot)>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let TerrainStreamingSystemParams { assets, world } = params;
    let TerrainStreamingAssetParams {
        mode,
        config,
        grid,
        block_materials,
        model_assets,
        source_model_assets,
        ..
    } = assets;
    let TerrainStreamingWorldParams {
        origin,
        camera,
        owner_runtime,
        state: mut state,
        product_registry: mut products,
        voxel_store: mut store,
        voxel_events: mut events,
        commands: mut commands,
        meshes: mut meshes,
        ..
    } = world;

    let _performance_timer = performance_timer.start("terrain.rebuild_voxel_source_chunks");
    if *mode.get() != AppMode::Simulation || !block_materials.is_ready() || !model_assets.ready {
        return;
    }

    // Poll completed work without blocking the Update schedule.
    let mut completed = Vec::new();
    for (task_key, pending) in &mut state.rebuild_pending {
        if let Some(result) = block_on(poll_once(&mut pending.task)) {
            completed.push((*task_key, result));
        }
    }

    for (task_key, result) in completed {
        let Some(pending) = state.rebuild_pending.remove(&task_key) else {
            continue;
        };
        let request = pending.request;
        let target_chunk = request.identity.target_chunk;
        let region_origin = request.identity.source_chunk_origin;
        let voxel_build = match result {
            Ok(build) => build,
            Err(error) => {
                error!(
                    "VoxelTerrain rebuild failed for source chunk {target_chunk:?} in region {:?}: {error}; leaving the installed state unchanged and readiness gated by current product identity",
                    request.identity.terrain_coord
                );
                record_voxel_rebuild_failure(
                    &mut state,
                    &mut products,
                    task_key,
                    request.identity.clone(),
                    error.clone(),
                );
                continue;
            }
        };

        let Some(current_owner) = owner_runtime.by_region.get(&region_origin) else {
            products.set(
                region_origin,
                target_chunk,
                VoxelChunkProductStatus::WaitingForOwner,
            );
            continue;
        };
        let current_snapshot = match make_voxel_region_build_snapshot(
            request.snapshot.root_entity,
            current_owner.clone(),
            &owner_runtime,
            model_assets.catalog.clone(),
            capture_source_model_build_assets(&source_model_assets),
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                warn!(
                    "Could not validate VoxelTerrain source chunk {target_chunk:?} in region {:?}: {error}",
                    request.identity.terrain_coord
                );
                record_voxel_rebuild_failure(
                    &mut state,
                    &mut products,
                    task_key,
                    request.identity.clone(),
                    error,
                );
                continue;
            }
        };
        let loaded_root_entity = state.loaded.get(&request.identity.terrain_coord).copied();
        let terrain_origin_absolute =
            voxel_terrain_origin_absolute(request.identity.terrain_coord, *grid);
        let current_owner_revision = voxel_state_cache::voxel_product_owner_revision(
            &current_snapshot.owner_epoch,
            terrain_origin_absolute,
        )
        .ok();
        let current_identity = current_owner_revision.as_ref().and_then(|owner_revision| {
            VoxelChunkBuildIdentity::capture_with_product_revision(
                owner_revision,
                &current_snapshot.build_region,
                target_chunk,
            )
        });
        if loaded_root_entity != Some(request.snapshot.root_entity)
            || current_identity.as_ref() != Some(&request.identity)
        {
            if loaded_root_entity != Some(request.snapshot.root_entity)
                || current_identity.is_none()
            {
                products.set(
                    region_origin,
                    target_chunk,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
            } else {
                // A stale worker is never installed. Expose the latest desired identity as
                // degraded and back off before scheduling its replacement; preserve only the
                // existing render fallback, never a collider whose identity no longer matches.
                let current_identity =
                    current_identity.expect("the current identity was checked above");
                let message = format!(
                    "discarded stale async build captured from {:?}; current target/cardinal identity is {:?}",
                    request.identity, current_identity
                );
                warn!(
                    "VoxelTerrain stale rebuild rejected for source chunk {target_chunk:?} in region {:?}: {message}; stale collision remains invalidated and only a visual fallback may remain",
                    request.identity.terrain_coord
                );
                record_voxel_rebuild_failure(
                    &mut state,
                    &mut products,
                    task_key,
                    current_identity,
                    message,
                );
            }
            continue;
        }

        let Some(mut chunk_build) = voxel_build
            .chunks
            .into_iter()
            .next()
            .map(|(_, build)| build)
        else {
            error!(
                "VoxelTerrain rebuild produced no output for requested source chunk {target_chunk:?}; retaining its installed pair"
            );
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                request.identity.clone(),
                "worker returned no source chunk result".to_owned(),
            );
            continue;
        };

        if let Some((missing_key, _)) = chunk_build
            .render_meshes
            .iter()
            .find(|(key, _)| !block_materials.materials.contains_key(key))
        {
            let message = format!("source chunk references unavailable material '{missing_key}'");
            error!(
                "VoxelTerrain source chunk {target_chunk:?} references unavailable material '{missing_key}'; retaining its installed pair"
            );
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                request.identity.clone(),
                message,
            );
            continue;
        }

        let Some(source_chunk) = current_snapshot.build_region.source_chunk(target_chunk) else {
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                request.identity.clone(),
                format!("current build region omitted target source chunk {target_chunk:?}"),
            );
            continue;
        };
        if let Err(error) = source_chunk.validate_with_registry(&current_snapshot.registry) {
            error!(
                "VoxelTerrain source chunk {target_chunk:?} failed validation before install: {error}; retaining its installed pair"
            );
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                request.identity.clone(),
                error.clone(),
            );
            continue;
        }

        let Ok((_, mut root)) = roots.get_mut(request.snapshot.root_entity) else {
            products.set(
                region_origin,
                target_chunk,
                VoxelChunkProductStatus::WaitingForOwner,
            );
            continue;
        };
        if root.coord != request.identity.terrain_coord
            || root.data.voxel_region.as_ref().is_none_or(|region| {
                region.source_chunk_origin != request.identity.source_chunk_origin
            })
        {
            products.set(
                region_origin,
                target_chunk,
                VoxelChunkProductStatus::WaitingForOwner,
            );
            continue;
        }

        // Re-read the owner immediately before replacing installed products. The completion
        // snapshot above is not sufficient: the owner may advance while material/read-cache
        // checks run. Require both the exact request identity and the builder-returned identity
        // to match this final immutable owner epoch.
        let install_snapshot = match make_voxel_region_build_snapshot(
            request.snapshot.root_entity,
            current_owner.clone(),
            &owner_runtime,
            model_assets.catalog.clone(),
            capture_source_model_build_assets(&source_model_assets),
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                record_voxel_rebuild_failure(
                    &mut state,
                    &mut products,
                    task_key,
                    request.identity.clone(),
                    format!(
                        "could not capture final owner epoch before product installation: {error}"
                    ),
                );
                continue;
            }
        };
        let produced_identity_matches_request =
            request.identity.product_identity.as_ref() == Some(&chunk_build.product_identity);
        let install_owner_revision = match voxel_state_cache::voxel_product_owner_revision(
            &install_snapshot.owner_epoch,
            terrain_origin_absolute,
        ) {
            Ok(revision) => revision,
            Err(error) => {
                record_voxel_rebuild_failure(
                    &mut state,
                    &mut products,
                    task_key,
                    request.identity.clone(),
                    format!("could not capture final voxel owner revision: {error}"),
                );
                continue;
            }
        };
        let final_scheduler_identity = VoxelChunkBuildIdentity::capture_with_product_revision(
            &install_owner_revision,
            &install_snapshot.build_region,
            target_chunk,
        );
        let final_product_current = final_scheduler_identity
            .as_ref()
            .and_then(|identity| identity.product_identity.as_ref())
            == Some(&chunk_build.product_identity);
        if !produced_identity_matches_request
            || !final_product_current
            || final_scheduler_identity.as_ref() != Some(&request.identity)
        {
            let failure_identity =
                final_scheduler_identity.unwrap_or_else(|| request.identity.clone());
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                failure_identity,
                "rejected voxel products because their captured owner/overlay/registry/origin/chunk/halo identity changed immediately before installation".to_owned(),
            );
            continue;
        }

        // Publish the same final snapshot that authorized the product replacement.
        if let Err(error) = store.publish_region_loaded_with_metadata_excluding_unloaded(
            &request.identity.world_id,
            request.identity.world_revision,
            Some(install_snapshot.owner_epoch.owner_epoch_sequence()),
            Some(install_snapshot.owner_epoch.edit_ledger_revision()),
            install_snapshot.owner_epoch.unloaded_chunks(),
            &install_snapshot.build_region,
            &install_snapshot.registry,
            &mut events,
        ) {
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                request.identity.clone(),
                format!("could not publish final read view before product installation: {error}"),
            );
            continue;
        }

        if let Some(previous) = root.voxel_chunks.remove(&target_chunk) {
            for child in previous.collision_entities {
                commands.entity(child).despawn();
            }
            for child in previous.render_entities {
                commands.entity(child).despawn();
            }
        }

        let partial_box_count = chunk_build.partial_collider_box_count;
        let collision_vertex_count = chunk_build.collision_vertex_count;
        let block_count = chunk_build.block_count;
        let visible_face_count = chunk_build.visible_face_count;
        let mut installed = VoxelChunkInstalledChildren::default();

        if let Some(collider) = chunk_build.collider.take() {
            let child = commands
                .spawn((
                    Name::new(format!(
                        "terrain-voxel-full-collision:{}:{}:{}:{}",
                        root.coord[0], root.coord[1], target_chunk[0], target_chunk[1]
                    )),
                    collider,
                    Transform::default(),
                    ChildOf(request.snapshot.root_entity),
                ))
                .id();
            installed.collision_entities.push(child);
        }
        if let Some(collider) = chunk_build.partial_collider.take() {
            let child = commands
                .spawn((
                    Name::new(format!(
                        "terrain-voxel-partial-collision:{}:{}:{}:{}",
                        root.coord[0], root.coord[1], target_chunk[0], target_chunk[1]
                    )),
                    collider,
                    Transform::default(),
                    ChildOf(request.snapshot.root_entity),
                ))
                .id();
            installed.collision_entities.push(child);
        }

        let render_vertex_count = install_voxel_chunk_render_meshes(
            &mut commands,
            &mut meshes,
            &block_materials,
            request.snapshot.root_entity,
            root.coord,
            target_chunk,
            chunk_build.render_meshes,
            &mut installed,
        )
        .expect("voxel material keys were preflighted before chunk replacement");

        let installed_identity =
            VoxelChunkBuildIdentity::from_product_identity(chunk_build.product_identity.clone())
                .expect("revision-aware rebuild output contains an owner-bound product identity");
        publish_voxel_chunk_installed_product(
            &mut root.voxel_chunks,
            &mut products,
            region_origin,
            target_chunk,
            installed,
            installed_identity,
        );
        root.data.voxel_region = Some(install_snapshot.build_region.clone());
        root.voxel_registry = Some(install_snapshot.registry.clone());
        root.voxel_spawn_bounds = Some(install_snapshot.owner_epoch.region().dimension_bounds);
        root.voxel_collision_ready = voxel_region_collision_products_ready(
            &install_snapshot.owner_epoch,
            &install_snapshot.build_region,
            terrain_origin_absolute,
            &root.voxel_chunks,
        );
        root.voxel_spawn_columns.retain(|column| {
            [
                column.block_x.div_euclid(SOURCE_CHUNK_EDGE),
                column.block_z.div_euclid(SOURCE_CHUNK_EDGE),
            ] != target_chunk
        });
        root.voxel_spawn_columns
            .extend(chunk_build.spawn_columns.into_iter());

        info!(
            "[VOXEL CHUNK REBUILD INSTALL] world='{}' region={:?} source_chunk={target_chunk:?} owner_epoch={} source_revision={} neighbour_revisions={:?} block_count={block_count} visible_faces={visible_face_count} render_vertices={render_vertex_count} render_meshes={} collision_vertices={collision_vertex_count} partial_boxes={partial_box_count} collision_ready={} mesh_ms={:.2} collision_ms={:.2}",
            request.identity.world_id,
            request.identity.terrain_coord,
            install_snapshot.owner_epoch.owner_epoch_sequence(),
            request.identity.source_chunk_revision,
            request.identity.neighbour_chunk_revisions,
            root.voxel_chunks
                .get(&target_chunk)
                .map_or(0, |chunk| chunk.render_entities.len()),
            root.voxel_collision_ready,
            voxel_build.meshing_elapsed.as_secs_f64() * 1000.0,
            voxel_build.collision_elapsed.as_secs_f64() * 1000.0,
        );
        state.rebuild_failed.remove(&task_key);
    }

    // One immutable region/halo snapshot is shared by all candidate source-chunk tasks.
    // Work remains bounded by the existing max_parallel_voxel_region_builds setting.
    let camera_absolute = camera.iter().next().map_or_else(
        || DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from)),
        |transform| origin.0 + transform.translation.as_dvec3(),
    );
    let dispatch_origin = grid.origin_absolute_world_units();
    let cell_size = grid.cell_size_world_units();
    let mut candidates = Vec::new();

    for (root_entity, mut root) in roots.iter_mut() {
        let Some(region) = root.data.voxel_region.as_ref() else {
            continue;
        };
        let region_origin = region.source_chunk_origin;
        let Some(owner) = owner_runtime.by_region.get(&region_origin) else {
            invalidate_region_collision_products(&mut root, &mut commands);
            for source_chunk in root.voxel_chunks.keys().copied() {
                products.set(
                    region_origin,
                    source_chunk,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
            }
            continue;
        };
        let snapshot = match make_voxel_region_build_snapshot(
            root_entity,
            owner.clone(),
            &owner_runtime,
            model_assets.catalog.clone(),
            capture_source_model_build_assets(&source_model_assets),
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                warn!(
                    "Could not snapshot VoxelTerrain region {:?} for source-chunk rebuild: {error}",
                    root.coord
                );
                invalidate_region_collision_products(&mut root, &mut commands);
                for source_chunk in root.voxel_chunks.keys().copied() {
                    products.set(
                        region_origin,
                        source_chunk,
                        VoxelChunkProductStatus::WaitingForOwner,
                    );
                }
                continue;
            }
        };

        let terrain_origin_absolute =
            voxel_terrain_origin_absolute(snapshot.owner_epoch.region().terrain_coord, *grid);
        let owner_revision = match voxel_state_cache::voxel_product_owner_revision(
            &snapshot.owner_epoch,
            terrain_origin_absolute,
        ) {
            Ok(revision) => revision,
            Err(error) => {
                warn!(
                    "Could not capture VoxelTerrain product revision for {:?}: {error}",
                    root.coord
                );
                invalidate_region_collision_products(&mut root, &mut commands);
                continue;
            }
        };
        if let Err(error) = voxel_state_cache::validate_voxel_product_owner_revision(
            &owner_revision,
            &snapshot.build_region,
            &snapshot.registry,
            terrain_origin_absolute,
        ) {
            warn!(
                "VoxelTerrain product snapshot for {:?} does not match its owner epoch: {error}",
                root.coord
            );
            invalidate_region_collision_products(&mut root, &mut commands);
            continue;
        }

        for source_chunk in snapshot.owner_epoch.region().source_chunks() {
            let target_chunk = source_chunk.chunk_coord;
            if !snapshot.owner_epoch.is_chunk_loaded(target_chunk) {
                // Owner unload is a real lifecycle transition, not an instruction to keep
                // displaying/using the previous source chunk. Remove both product classes and
                // any spawn candidates; the readiness gate stays closed until a later load has
                // rebuilt and installed a current revision-aware pair.
                if let Some(unloaded) = root.voxel_chunks.remove(&target_chunk) {
                    for entity in unloaded.collision_entities {
                        commands.entity(entity).despawn();
                    }
                    for entity in unloaded.render_entities {
                        commands.entity(entity).despawn();
                    }
                }
                root.voxel_spawn_columns.retain(|column| {
                    [
                        column.block_x.div_euclid(SOURCE_CHUNK_EDGE),
                        column.block_z.div_euclid(SOURCE_CHUNK_EDGE),
                    ] != target_chunk
                });
                root.voxel_collision_ready = false;
                products.set(
                    region_origin,
                    target_chunk,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
                continue;
            }
            let Some(identity) = VoxelChunkBuildIdentity::capture_with_validated_product_revision(
                &owner_revision,
                &snapshot.build_region,
                target_chunk,
            ) else {
                products.set(
                    region_origin,
                    target_chunk,
                    VoxelChunkProductStatus::WaitingForOwner,
                );
                continue;
            };
            let task_key = (region_origin, target_chunk);

            let (render_identity, mut collision_identity) = root
                .voxel_chunks
                .get(&target_chunk)
                .map(|chunk| {
                    (
                        chunk.render_identity.clone(),
                        chunk.collision_identity.clone(),
                    )
                })
                .unwrap_or((None, None));

            if collision_identity.as_ref() != Some(&identity) {
                if let Some(installed) = root.voxel_chunks.get_mut(&target_chunk) {
                    // A newer owner/build identity invalidates the old collider immediately.
                    // Preserve only its stale render fallback while the bounded replacement runs.
                    for entity in installed.collision_entities.drain(..) {
                        commands.entity(entity).despawn();
                    }
                    installed.collision_identity = None;
                }
                collision_identity = None;
                root.voxel_collision_ready = false;
            }

            if render_identity.as_ref() == Some(&identity)
                && collision_identity.as_ref() == Some(&identity)
            {
                products.set(
                    region_origin,
                    target_chunk,
                    VoxelChunkProductStatus::Current {
                        identity: identity.clone(),
                    },
                );
                state.rebuild_failed.remove(&task_key);
                continue;
            }

            if state
                .rebuild_pending
                .get(&task_key)
                .is_some_and(|pending| pending.request.identity != identity)
            {
                state.rebuild_pending.remove(&task_key);
            }
            if state
                .rebuild_pending
                .get(&task_key)
                .is_some_and(|pending| pending.request.identity == identity)
            {
                let attempts = state
                    .rebuild_failed
                    .get(&task_key)
                    .filter(|failure| failure.identity == identity)
                    .map_or(0, |failure| failure.attempts);
                products.set(
                    region_origin,
                    target_chunk,
                    VoxelChunkProductStatus::Rebuilding {
                        desired: identity.clone(),
                        render_identity,
                        collision_identity,
                        attempts,
                    },
                );
                continue;
            }

            let mut attempts = 0;
            if let Some(failure) = state.rebuild_failed.get(&task_key).cloned() {
                if failure.identity != identity {
                    state.rebuild_failed.remove(&task_key);
                } else {
                    attempts = failure.attempts;
                    if failure.attempts >= VOXEL_REBUILD_MAX_ATTEMPTS
                        || Instant::now() < failure.retry_after
                    {
                        products.set(
                            region_origin,
                            target_chunk,
                            VoxelChunkProductStatus::Degraded {
                                desired: identity.clone(),
                                render_identity,
                                collision_identity,
                                attempts: failure.attempts,
                                terminal: failure.attempts >= VOXEL_REBUILD_MAX_ATTEMPTS,
                                last_error: failure.last_error.clone(),
                            },
                        );
                        continue;
                    }
                    // Keep the prior failure record through retry dispatch so the next
                    // failure increments the same bounded attempt counter. Success clears it.
                }
            }

            products.set(
                region_origin,
                target_chunk,
                VoxelChunkProductStatus::Rebuilding {
                    desired: identity.clone(),
                    render_identity: render_identity.clone(),
                    collision_identity: collision_identity.clone(),
                    attempts,
                },
            );
            let region_distance = horizontal_distance_to_chunk(
                camera_absolute.x,
                camera_absolute.z,
                identity.terrain_coord,
                *grid,
            );
            candidates.push((
                region_distance,
                region_origin,
                target_chunk,
                snapshot.clone(),
                identity,
            ));
        }
    }

    candidates.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    let parallel_limit = config.engine.streaming.max_parallel_voxel_region_builds as usize;
    let parallel_budget = parallel_limit.saturating_sub(state.rebuild_pending.len());

    for (_, region_origin, target_chunk, snapshot, identity) in
        candidates.into_iter().take(parallel_budget)
    {
        let task_key = (region_origin, target_chunk);
        let worker_config = config.as_ref().clone();
        let terrain_origin_absolute = DVec3::new(
            dispatch_origin.x + identity.terrain_coord[0] as f64 * CHUNK_CELLS as f64 * cell_size,
            0.0,
            dispatch_origin.z + identity.terrain_coord[1] as f64 * CHUNK_CELLS as f64 * cell_size,
        );
        let worker_region = snapshot.build_region.clone();
        let worker_registry = snapshot.registry.clone();
        let worker_snapshot = snapshot.clone();
        let worker_target = target_chunk;
        let task = AsyncComputeTaskPool::get().spawn(async move {
            build_voxel_region_output(
                &worker_region,
                &worker_registry,
                &worker_config,
                &worker_snapshot.owner_epoch,
                terrain_origin_absolute,
                Some(worker_target),
                worker_snapshot.model_assets.as_deref(),
                worker_snapshot.source_models.as_deref(),
            )
        });
        let request = VoxelChunkBuildRequest {
            snapshot: snapshot.clone(),
            identity,
        };
        info!(
            "[VOXEL CHUNK REBUILD DISPATCH] world='{}' region={:?} source_chunk={target_chunk:?} owner_epoch={} source_revision={} neighbours={:?} pending={}",
            request.identity.world_id,
            request.identity.terrain_coord,
            snapshot.owner_epoch.owner_epoch_sequence(),
            request.identity.source_chunk_revision,
            request.identity.neighbour_chunk_revisions,
            state.rebuild_pending.len() + 1
        );
        state
            .rebuild_pending
            .insert(task_key, VoxelChunkRebuildTask { request, task });
    }
}

/// Publishes the current camera's read-only block target from one immutable owner epoch.
/// The ray is expressed in absolute world coordinates so world-origin rebasing cannot move a
/// target independently of its voxel state.
fn update_voxel_interaction_target(
    cameras: Query<&Transform, With<FreeFlyCamera>>,
    origin: Res<WorldOrigin>,
    mode: Res<State<AppMode>>,
    menu: Res<crate::ui::MenuState>,
    console: Res<crate::console::ConsoleState>,
    settings: Res<VoxelInteractionSettings>,
    owner_runtime: Res<TerrainVoxelOwnerRuntime>,
    products: Res<VoxelChunkProductRegistry>,
    mut target: ResMut<VoxelInteractionTarget>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let _performance_timer = performance_timer.start("terrain.update_voxel_interaction_target");
    if *mode.get() != AppMode::Simulation || menu.visible || console.open {
        *target = VoxelInteractionTarget::default();
        return;
    }

    let Ok(camera) = cameras.single() else {
        *target = VoxelInteractionTarget {
            status: VoxelInteractionTargetStatus::Inactive,
            ..default()
        };
        return;
    };
    let camera_absolute = origin.0 + camera.translation.as_dvec3();
    if !camera_absolute.is_finite() {
        *target = VoxelInteractionTarget {
            status: VoxelInteractionTargetStatus::Error(
                "camera absolute position is not finite".to_owned(),
            ),
            ..default()
        };
        return;
    }

    let floor_x = camera_absolute.x.floor();
    let floor_z = camera_absolute.z.floor();
    if floor_x < i64::MIN as f64
        || floor_x >= i64::MAX as f64
        || floor_z < i64::MIN as f64
        || floor_z >= i64::MAX as f64
    {
        *target = VoxelInteractionTarget {
            status: VoxelInteractionTargetStatus::Error(
                "camera position exceeds representable voxel X/Z coordinates".to_owned(),
            ),
            ..default()
        };
        return;
    }
    let camera_chunk = block_chunk_address(floor_x as i64, floor_z as i64);
    let camera_chunk_coord = [camera_chunk.chunk_x, camera_chunk.chunk_z];

    let Some(epoch) = owner_runtime.by_region.values().find_map(|owner| {
        let epoch = owner.read_epoch().ok()?;
        epoch
            .region()
            .contains_source_chunk(camera_chunk_coord)
            .then_some(epoch)
    }) else {
        *target = VoxelInteractionTarget {
            status: VoxelInteractionTargetStatus::OwnerUnavailable {
                source_chunk_origin: camera_chunk_coord,
            },
            ..default()
        };
        return;
    };

    let ray = match BlockRay::new(
        camera_absolute.to_array(),
        camera.forward().as_vec3().as_dvec3().to_array(),
        settings.reach_distance_m,
    ) {
        Ok(ray) => ray,
        Err(error) => {
            *target = VoxelInteractionTarget {
                status: VoxelInteractionTargetStatus::Error(error.to_string()),
                world_id: Some(epoch.world_id().to_owned()),
                owner_epoch_sequence: Some(epoch.owner_epoch_sequence()),
            };
            return;
        }
    };

    let mut status = match raycast_blocks(&epoch, ray, settings.max_cells_per_raycast) {
        Ok(result) => VoxelInteractionTargetStatus::Raycast(result),
        Err(error) => VoxelInteractionTargetStatus::Error(error.to_string()),
    };
    let product_blocker = match &status {
        VoxelInteractionTargetStatus::Raycast(BlockRaycastResult::Hit(hit)) => {
            let region_origin = [
                hit.source_chunk_coord[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                hit.source_chunk_coord[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    * SOURCE_CHUNKS_PER_TERRAIN_REGION,
            ];
            match products.status_for(region_origin, hit.source_chunk_coord) {
                Some(product_status) if product_status.is_current() => None,
                Some(product_status) => Some(format!(
                    "source chunk {:?} derived render/collider products are not current: {product_status:?}",
                    hit.source_chunk_coord
                )),
                None => Some(format!(
                    "source chunk {:?} has no accepted render/collider product identity yet",
                    hit.source_chunk_coord
                )),
            }
        }
        _ => None,
    };
    if let Some(reason) = product_blocker {
        status = VoxelInteractionTargetStatus::Error(reason);
    }
    *target = VoxelInteractionTarget {
        status,
        world_id: Some(epoch.world_id().to_owned()),
        owner_epoch_sequence: Some(epoch.owner_epoch_sequence()),
    };
}

#[derive(SystemParam)]
struct VoxelInteractionInputSystemParams<'w, 's> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    time: Res<'w, Time>,
    mode: Res<'w, State<AppMode>>,
    menu: Res<'w, crate::ui::MenuState>,
    console: Res<'w, crate::console::ConsoleState>,
    hotbar: ResMut<'w, VoxelHotbar>,
    target: ResMut<'w, VoxelInteractionTarget>,
    mining_session: ResMut<'w, crate::voxel::VoxelMiningSession>,
    inventory: ResMut<'w, crate::voxel::VoxelInventory>,
    catalogue_runtime: Res<'w, VoxelCatalogueRuntime>,
    item_runtime: Res<'w, VoxelItemCatalogueRuntime>,
    voxel_edit_ledger: ResMut<'w, VoxelEditLedger>,
    owner_runtime: Res<'w, TerrainVoxelOwnerRuntime>,
    products: ResMut<'w, VoxelChunkProductRegistry>,
    voxel_store: ResMut<'w, VoxelChunkReadStore>,
    voxel_events: ResMut<'w, VoxelChunkEventFeed>,
    origin: Res<'w, WorldOrigin>,
    players: Query<
        'w,
        's,
        (
            &'static Transform,
            &'static crate::entity::PlayerCapsuleGeometry,
        ),
    >,
    commands: Commands<'w, 's>,
    roots: Query<'w, 's, &'static mut TerrainChunkRoot>,
}

/// Applies the current revision-checked voxel target to the canonical owner.
/// Number keys select catalogue-derived transient creative slots; mouse buttons invoke the
/// existing atomic owner transactions. No legacy parcel inventory or save state is touched.
fn handle_voxel_interaction_input(params: VoxelInteractionInputSystemParams) {
    let VoxelInteractionInputSystemParams {
        keys,
        mouse,
        time,
        mode,
        menu,
        console,
        mut hotbar,
        mut target,
        mut mining_session,
        mut inventory,
        catalogue_runtime,
        item_runtime,
        mut voxel_edit_ledger,
        owner_runtime,
        mut products,
        mut voxel_store,
        mut voxel_events,
        origin,
        players,
        mut commands,
        mut roots,
    } = params;
    if *mode.get() != AppMode::Simulation || menu.visible || console.open {
        mining_session.reset();
        return;
    }

    if keys.just_pressed(KeyCode::PageDown) && hotbar.next_page() {
        info!("[VOXEL HOTBAR] selected page {}/{}", hotbar.page + 1, hotbar.page_count());
    }
    if keys.just_pressed(KeyCode::PageUp) && hotbar.previous_page() {
        info!("[VOXEL HOTBAR] selected page {}/{}", hotbar.page + 1, hotbar.page_count());
    }

    const SLOT_KEYS: [KeyCode; VOXEL_HOTBAR_SLOT_COUNT] = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ];
    for (slot, key) in SLOT_KEYS.into_iter().enumerate() {
        if !keys.just_pressed(key) {
            continue;
        }
        if hotbar.select_slot(slot) {
            if let Some(state) = hotbar.selected_state() {
                info!(
                    "[VOXEL HOTBAR] selected_slot={} block={}",
                    slot + 1,
                    state.block_id
                );
            }
        }
        if inventory.select_hotbar_slot(slot) {
            if let Some(stack) = inventory.selected_stack() {
                info!(
                    "[VOXEL ITEM HOTBAR] selected_slot={} item={} count={} damage={}",
                    slot + 1,
                    stack.item_id,
                    stack.count,
                    stack.damage
                );
            } else {
                info!("[VOXEL ITEM HOTBAR] selected_slot={} empty", slot + 1);
            }
        }
    }

    let break_pressed = mouse.pressed(MouseButton::Left);
    let place_pressed = mouse.just_pressed(MouseButton::Right);
    if !break_pressed && !place_pressed {
        mining_session.reset();
        return;
    }

    if place_pressed {
        mining_session.reset();
    }

    let VoxelInteractionTargetStatus::Raycast(BlockRaycastResult::Hit(hit)) = &target.status else {
        mining_session.reset();
        return;
    };
    let Some(world_id) = target.world_id.clone() else {
        mining_session.reset();
        return;
    };
    let Some(owner_epoch_sequence) = target.owner_epoch_sequence else {
        mining_session.reset();
        return;
    };

    // Resolve the exact 128 m owner tile from the hit's source-chunk coordinate.
    // div_euclid preserves region alignment for negative world coordinates.
    let region_origin = [
        hit.source_chunk_coord[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            * SOURCE_CHUNKS_PER_TERRAIN_REGION,
        hit.source_chunk_coord[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            * SOURCE_CHUNKS_PER_TERRAIN_REGION,
    ];
    let Some(owner) = owner_runtime.by_region.get(&region_origin) else {
        warn!(
            "[VOXEL INPUT] target source chunk {:?} has no loaded owner region {:?}",
            hit.source_chunk_coord, region_origin
        );
        mining_session.reset();
        return;
    };
    let Ok(current_epoch) = owner.read_epoch() else {
        warn!(
            "[VOXEL INPUT] could not read owner epoch for region {:?}",
            region_origin
        );
        mining_session.reset();
        return;
    };
    if current_epoch.world_id() != world_id.as_str()
        || current_epoch.owner_epoch_sequence() != owner_epoch_sequence
    {
        // Do not execute actions against a target produced from an earlier owner snapshot.
        // The owner transaction repeats stale-hit validation under its write lock.
        mining_session.reset();
        return;
    }
    if !products
        .status_for(region_origin, hit.source_chunk_coord)
        .is_some_and(VoxelChunkProductStatus::is_current)
    {
        warn!(
            "[VOXEL INPUT] rejected edit because source chunk {:?} render/collider products are stale or unavailable",
            hit.source_chunk_coord
        );
        *target = VoxelInteractionTarget::default();
        mining_session.reset();
        return;
    }
    let hit = hit.clone();
    // The destination owner is resolved before the transaction. The owner API acquires both
    // publication locks in a stable order and revalidates the target and shared ledger cursor.
    let mut placement_owner = std::sync::Arc::clone(owner);

    if place_pressed {
        if let Some(adapter) = catalogue_runtime.source_block_use.as_ref() {
            match adapter.use_target(owner, &hit, &mut voxel_edit_ledger) {
                Ok(Some(commit)) => {
                    if let Err(error) = voxel_store.publish_owner_behavior_commit(&commit, &mut voxel_events) {
                        error!("[VOXEL SOURCE USE] owner commit publication failed: {error}");
                        *target = VoxelInteractionTarget::default();
                        mining_session.reset();
                        return;
                    }
                    for (changed_chunk, _) in &commit.chunk_event_sequences {
                        let changed_region = [
                            changed_chunk[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                                * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                            changed_chunk[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                                * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                        ];
                        let invalidated =
                            products.invalidate_source_and_cardinal_neighbors(changed_region, *changed_chunk);
                        disable_invalidated_voxel_colliders(&mut commands, &mut roots, &invalidated);
                    }
                    info!(
                        "[VOXEL SOURCE USE COMMIT] block={} writes={} owner_epoch={} ledger_revision={}",
                        hit.state.block_id,
                        commit.writes.len(),
                        commit.owner_epoch_sequence,
                        commit.edit_ledger_revision,
                    );
                    *target = VoxelInteractionTarget::default();
                    mining_session.reset();
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    warn!(
                        "[VOXEL SOURCE USE] block={} position={:?} rejected: {error}",
                        hit.state.block_id,
                        hit.position
                    );
                    *target = VoxelInteractionTarget::default();
                    mining_session.reset();
                    return;
                }
            }
        }
        let Some(destination) = hit.placement_position() else {
            warn!("[VOXEL PLACE] rejected: target has no unambiguous adjacent placement cell");
            return;
        };
        let destination_address = block_chunk_address(destination.x, destination.z);
        let destination_chunk = [destination_address.chunk_x, destination_address.chunk_z];
        let destination_region = [
            destination_chunk[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                * SOURCE_CHUNKS_PER_TERRAIN_REGION,
            destination_chunk[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                * SOURCE_CHUNKS_PER_TERRAIN_REGION,
        ];
        if destination_region != region_origin {
            let Some(resolved_owner) = owner_runtime.by_region.get(&destination_region).cloned()
            else {
                warn!(
                    "[VOXEL PLACE] rejected: destination {:?} belongs to unloaded owner region {:?}",
                    destination, destination_region
                );
                *target = VoxelInteractionTarget::default();
                return;
            };
            placement_owner = resolved_owner;
        }
        if !products
            .status_for(destination_region, destination_chunk)
            .is_some_and(VoxelChunkProductStatus::is_current)
        {
            warn!(
                "[VOXEL PLACE] rejected: destination source chunk {:?} does not have a current render/collider product pair",
                destination_chunk
            );
            *target = VoxelInteractionTarget::default();
            return;
        }
    }

    if break_pressed {
        let selected_stack = inventory.selected_stack().cloned();
        let selected_tool = selected_stack.as_ref().map(|stack| stack.item_id.clone());
        let mining_target = crate::voxel::VoxelMiningTargetKey::from_hit(
            world_id.clone(),
            &hit,
            selected_stack.clone(),
        );
        if mining_session.is_blocked_for(&mining_target) {
            return;
        }
        let Some(catalogue) = catalogue_runtime.catalogue.as_ref() else {
            mining_session.block_current_target(mining_target);
            warn!("[VOXEL MINING] block catalogue is unavailable; mining fails closed");
            return;
        };
        let block_id = hit.state.block_id.to_string();
        let Some(block_entry) = catalogue
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == block_id)
        else {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] no pinned block semantics exist for {}",
                hit.state.block_id
            );
            return;
        };
        if block_entry.status != crate::voxel::MappingStatus::Available {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] {} remains {:?}; candidate-specific model/material/collision acceptance is required before it can be mined",
                hit.state.block_id, block_entry.status
            );
            return;
        }
        let Some(semantics) = block_entry.target_semantics.as_ref() else {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] {} has no admitted target mining semantics",
                hit.state.block_id
            );
            return;
        };
        let Some(item_registry) = item_runtime.registry.as_ref() else {
            mining_session.block_current_target(mining_target);
            warn!("[VOXEL MINING] pinned item registry is unavailable");
            return;
        };
        let Some(loot_registry) = item_runtime.loot_registry.as_ref() else {
            mining_session.block_current_target(mining_target);
            warn!("[VOXEL MINING] pinned block loot registry is unavailable");
            return;
        };
        if !item_runtime.inventory_valid {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] active world inventory failed validation; survival mining is disabled"
            );
            return;
        }
        let Some(block_definition) = current_epoch.registry().definition(&hit.state.block_id)
        else {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] {} has no canonical runtime block-state definition",
                hit.state.block_id
            );
            return;
        };
        if !block_definition.capabilities.interactions.breakable || !hit.breakable {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] {} is not admitted as breakable",
                hit.state.block_id
            );
            return;
        }
        let mining = match item_registry.resolve_target_mining_properties(
            semantics.hardness,
            semantics.blast_resistance,
            semantics.diggable,
            semantics.harvest_tool_item_ids.as_deref(),
            &semantics.drop_item_numeric_ids,
            &semantics.material,
        ) {
            Ok(mining) => mining,
            Err(error) => {
                mining_session.block_current_target(mining_target);
                warn!(
                    "[VOXEL MINING] {} has invalid source mining semantics: {error}",
                    hit.state.block_id
                );
                return;
            }
        };
        if mining.diggable != Some(true) || mining.hardness.is_none() {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] {} is not diggable in the pinned target semantics",
                hit.state.block_id
            );
            return;
        }
        let can_harvest = mining.can_harvest_with(selected_tool.as_ref());
        // Mining speed and harvest eligibility are independent source properties: an item may
        // mine a material faster without satisfying the block's required-tool/drop predicate.
        let tool_speed = selected_tool
            .as_ref()
            .map(|item_id| item_registry.mining_speed(item_id, mining.material.as_deref()))
            .unwrap_or(1.0);
        let hardness = mining.hardness.unwrap_or(-1.0);
        let complete = match mining_session.advance(
            mining_target.clone(),
            hardness,
            tool_speed,
            can_harvest,
            time.delta_secs(),
        ) {
            Ok(complete) => complete,
            Err(error) => {
                mining_session.block_current_target(mining_target);
                warn!(
                    "[VOXEL MINING] {} cannot advance: {error}",
                    hit.state.block_id
                );
                return;
            }
        };
        if !complete {
            debug!(
                "[VOXEL MINING] block={} position=({}, {}, {}) progress={:.3}",
                hit.state.block_id,
                hit.position.x,
                hit.position.y,
                hit.position.z,
                mining_session.progress()
            );
            return;
        }

        let drops = if can_harvest {
            match loot_registry.evaluate_player_break(
                &hit.state,
                selected_stack.as_ref(),
                item_registry,
            ) {
                Ok(drops) => drops,
                Err(error) => {
                    mining_session.block_current_target(mining_target);
                    warn!(
                        "[VOXEL MINING] {} loot table is blocked: {error}",
                        hit.state.block_id
                    );
                    return;
                }
            }
        } else {
            Vec::new()
        };
        if drops
            .iter()
            .any(|drop| !mining.drop_items.contains(&drop.item_id))
        {
            mining_session.block_current_target(mining_target);
            warn!(
                "[VOXEL MINING] {} loot table produced an item outside the pinned block drop-item set",
                hit.state.block_id
            );
            return;
        }

        // Prepare every inventory mutation before the owner edit. If an item cannot fit, the
        // block remains intact; item loss is never substituted with silent drop deletion.
        let mut next_inventory = inventory.clone();
        let should_damage_tool = selected_tool.as_ref().is_some_and(|tool_id| {
            mining.harvest_tools.contains(tool_id)
                || item_registry
                    .definition(tool_id)
                    .is_some_and(|definition| definition.is_mining_tool())
        });
        if should_damage_tool {
            if let Err(error) = next_inventory.damage_selected_item(1, item_registry) {
                mining_session.block_current_target(mining_target);
                warn!("[VOXEL MINING] selected tool damage could not be staged: {error}");
                return;
            }
        }
        for drop in &drops {
            match next_inventory.insert(&drop.item_id, drop.count, 0, item_registry) {
                Ok(0) => {}
                Ok(remainder) => {
                    mining_session.block_current_target(mining_target);
                    warn!(
                        "[VOXEL MINING] inventory capacity is insufficient for {} remaining {} item(s); block edit rejected",
                        remainder, drop.item_id
                    );
                    return;
                }
                Err(error) => {
                    mining_session.block_current_target(mining_target);
                    warn!("[VOXEL MINING] drop insertion was rejected: {error}");
                    return;
                }
            }
        }
        if let Err(error) = next_inventory.validate(item_registry) {
            mining_session.block_current_target(mining_target);
            warn!("[VOXEL MINING] prepared inventory failed validation: {error}");
            return;
        }

        match owner.break_target_with_ledger(&hit, &mut voxel_edit_ledger) {
            Ok(commit) => {
                *inventory = next_inventory;
                if let Err(error) = voxel_store.publish_owner_edit(&commit, &mut voxel_events) {
                    error!(
                        "[VOXEL INTERFACE] owner edit committed but immediate read-cache publication failed: {error}"
                    );
                }
                let invalidated = products.invalidate_source_and_cardinal_neighbors(
                    region_origin,
                    commit.source_chunk_coord,
                );
                disable_invalidated_voxel_colliders(&mut commands, &mut roots, &invalidated);
                info!(
                    "[VOXEL BREAK COMMIT] block={} position=({}, {}, {}) drops={} tool={:?} owner_epoch={} chunk_revision={} ledger_revision={}",
                    hit.state.block_id,
                    commit.position.x,
                    commit.position.y,
                    commit.position.z,
                    drops
                        .iter()
                        .map(|drop| format!("{}x{}", drop.count, drop.item_id))
                        .collect::<Vec<_>>()
                        .join(","),
                    selected_tool,
                    commit.owner_epoch_sequence,
                    commit.chunk_revision,
                    commit.edit_ledger_revision,
                );
                mining_session.reset();
                *target = VoxelInteractionTarget::default();
            }
            Err(error) => {
                mining_session.reset();
                warn!("[VOXEL BREAK] rejected target {:?}: {error}", hit.position);
            }
        }
        return;
    }

    let Some(selected_state) = hotbar.selected_state().cloned() else {
        warn!("[VOXEL PLACE] rejected: no available placeable catalogue entries in the hotbar");
        return;
    };
    let Ok((player_transform, capsule)) = players.single() else {
        warn!("[VOXEL PLACE] rejected: the active player capsule is unavailable");
        return;
    };

    let Some(placement_face) = hit.face else {
        warn!("[VOXEL PLACE] rejected: target has no unambiguous placement face");
        *target = VoxelInteractionTarget::default();
        return;
    };
    let placement_epoch = match placement_owner.read_epoch() {
        Ok(epoch) => epoch,
        Err(error) => {
            warn!("[VOXEL PLACE] rejected: destination owner epoch is unavailable: {error}");
            *target = VoxelInteractionTarget::default();
            return;
        }
    };
    if placement_epoch.world_id() != world_id.as_str()
        || placement_epoch.world_revision() != current_epoch.world_revision()
    {
        warn!(
            "[VOXEL PLACE] rejected: destination owner does not share the current world revision"
        );
        *target = VoxelInteractionTarget::default();
        return;
    }
    let selected_state = match crate::voxel::resolve_block_placement_state(
        &selected_state,
        placement_face,
        placement_epoch.registry(),
    ) {
        Ok(state) => state,
        Err(error) => {
            warn!(
                "[VOXEL PLACE] rejected: {} placement state could not be resolved: {error}",
                selected_state.block_id
            );
            *target = VoxelInteractionTarget::default();
            return;
        }
    };

    // The callback executes while the source and destination owner locks are held. It is a
    // pure geometry test over the live player pose and proposed, face-resolved block state.
    let world_origin_absolute = origin.0;
    match crate::voxel::VoxelWorldOwner::place_target_across_owners_with_ledger(
        owner.as_ref(),
        placement_owner.as_ref(),
        &hit,
        selected_state.clone(),
        &mut voxel_edit_ledger,
        |destination, capabilities| {
            capsule.may_place_block(
                player_transform,
                world_origin_absolute,
                destination,
                capabilities,
            )
        },
    ) {
        Ok(commit) => {
            if let Err(error) = voxel_store.publish_owner_edit(&commit, &mut voxel_events) {
                error!(
                    "[VOXEL INTERFACE] owner edit committed but immediate read-cache publication failed: {error}"
                );
            }
            let committed_region_origin = [
                commit.source_chunk_coord[0].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    * SOURCE_CHUNKS_PER_TERRAIN_REGION,
                commit.source_chunk_coord[1].div_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION)
                    * SOURCE_CHUNKS_PER_TERRAIN_REGION,
            ];
            let invalidated = products.invalidate_source_and_cardinal_neighbors(
                committed_region_origin,
                commit.source_chunk_coord,
            );
            disable_invalidated_voxel_colliders(&mut commands, &mut roots, &invalidated);
            info!(
                "[VOXEL PLACE COMMIT] block={} position=({}, {}, {}) owner_epoch={} chunk_revision={} ledger_revision={}",
                commit.state.block_id,
                commit.position.x,
                commit.position.y,
                commit.position.z,
                commit.owner_epoch_sequence,
                commit.chunk_revision,
                commit.edit_ledger_revision,
            );
            *target = VoxelInteractionTarget::default();
        }
        Err(error) => {
            warn!(
                "[VOXEL PLACE] block={} target={:?} rejected: {error}",
                selected_state.block_id, hit.position
            );
        }
    }
}

/// Draws only the target's registered selection geometry, never its render or collision mesh.
fn draw_voxel_interaction_highlight(
    target: Res<VoxelInteractionTarget>,
    owner_runtime: Res<TerrainVoxelOwnerRuntime>,
    origin: Res<WorldOrigin>,
    mut gizmos: Gizmos,
) {
    let VoxelInteractionTargetStatus::Raycast(BlockRaycastResult::Hit(hit)) = &target.status else {
        return;
    };
    let (Some(world_id), Some(owner_epoch_sequence)) =
        (target.world_id.as_deref(), target.owner_epoch_sequence)
    else {
        return;
    };
    let Some(epoch) = owner_runtime.by_region.values().find_map(|owner| {
        let epoch = owner.read_epoch().ok()?;
        (epoch.world_id() == world_id
            && epoch.owner_epoch_sequence() == owner_epoch_sequence
            && epoch.region().contains_source_chunk(hit.source_chunk_coord))
        .then_some(epoch)
    }) else {
        return;
    };
    let Some(definition) = epoch.registry().definition(&hit.state.block_id) else {
        return;
    };
    let position_offset = match definition
        .capabilities
        .position_offset
        .resolve(hit.position)
    {
        Ok(offset) => offset,
        Err(error) => {
            warn!(
                "Could not resolve voxel selection position offset for {:?}: {error}",
                hit.position
            );
            return;
        }
    };

    match &definition.capabilities.selection {
        SelectionShape::None => {}
        SelectionShape::FullCube => {
            draw_voxel_selection_box(
                &mut gizmos,
                hit.position,
                &FULL_BLOCK_SELECTION_BOX,
                origin.0,
                position_offset,
            );
        }
        SelectionShape::Boxes { boxes } => {
            for shape in boxes {
                draw_voxel_selection_box(
                    &mut gizmos,
                    hit.position,
                    shape,
                    origin.0,
                    position_offset,
                );
            }
        }
        SelectionShape::SameAsCollision => match &definition.capabilities.collision {
            CollisionShape::None => {}
            CollisionShape::FullCube => {
                draw_voxel_selection_box(
                    &mut gizmos,
                    hit.position,
                    &FULL_BLOCK_SELECTION_BOX,
                    origin.0,
                    position_offset,
                );
            }
            CollisionShape::Boxes { boxes } => {
                for shape in boxes {
                    draw_voxel_selection_box(
                        &mut gizmos,
                        hit.position,
                        shape,
                        origin.0,
                        position_offset,
                    );
                }
            }
        },
    }
}

const FULL_BLOCK_SELECTION_BOX: UnitBox = UnitBox {
    min: [0.0, 0.0, 0.0],
    max: [1.0, 1.0, 1.0],
};

fn draw_voxel_selection_box(
    gizmos: &mut Gizmos<'_, '_>,
    position: BlockPosition,
    shape: &UnitBox,
    absolute_origin: DVec3,
    position_offset: [f32; 2],
) {
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 3),
        (3, 2),
        (2, 0),
        (4, 5),
        (5, 7),
        (7, 6),
        (6, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];

    let min_x = position.x as f64 + f64::from(position_offset[0]) + f64::from(shape.min[0]);
    let min_y = f64::from(position.y) + f64::from(shape.min[1]);
    let min_z = position.z as f64 + f64::from(position_offset[1]) + f64::from(shape.min[2]);
    let max_x = position.x as f64 + f64::from(position_offset[0]) + f64::from(shape.max[0]);
    let max_y = f64::from(position.y) + f64::from(shape.max[1]);
    let max_z = position.z as f64 + f64::from(position_offset[1]) + f64::from(shape.max[2]);
    let corners = [
        DVec3::new(min_x, min_y, min_z),
        DVec3::new(max_x, min_y, min_z),
        DVec3::new(min_x, max_y, min_z),
        DVec3::new(max_x, max_y, min_z),
        DVec3::new(min_x, min_y, max_z),
        DVec3::new(max_x, min_y, max_z),
        DVec3::new(min_x, max_y, max_z),
        DVec3::new(max_x, max_y, max_z),
    ]
    .map(|corner| (corner - absolute_origin).as_vec3());

    let color = Color::srgb(1.0, 0.82, 0.12);
    for (start, end) in EDGES {
        gizmos.line(corners[start], corners[end], color);
    }
}

fn absolute_world_origin_block_position(origin: DVec3) -> Result<BlockPosition, String> {
    fn exact_i64(value: f64, axis: &str) -> Result<i64, String> {
        if !value.is_finite() || (value - value.round()).abs() > 1.0e-7 {
            return Err(format!(
                "world rebase {axis} coordinate {value} is not an integer block"
            ));
        }
        let rounded = value.round();
        if rounded < i64::MIN as f64 || rounded >= i64::MAX as f64 {
            return Err(format!(
                "world rebase {axis} coordinate {value} exceeds i64"
            ));
        }
        i64::try_from(rounded as i128)
            .map_err(|_| format!("world rebase {axis} coordinate {value} exceeds i64"))
    }

    let x = exact_i64(origin.x, "X")?;
    let y = exact_i64(origin.y, "Y")?;
    let z = exact_i64(origin.z, "Z")?;
    Ok(BlockPosition {
        x,
        y: i32::try_from(y).map_err(|_| format!("world rebase Y coordinate {y} exceeds i32"))?,
        z,
    })
}

#[cfg(test)]
mod voxel_rebuild_identity_tests {
    use super::*;
    use crate::{entity::voxel_movement_path_is_current, voxel::BlockRayHit};

    fn identity() -> VoxelChunkBuildIdentity {
        VoxelChunkBuildIdentity {
            world_id: "phase-a-test-world".to_owned(),
            world_revision: 7,
            shape_table_revision: 2,
            terrain_coord: [-1, 2],
            source_chunk_origin: [-8, 16],
            dimension_bounds: crate::voxel::DimensionBounds {
                min_y: -64,
                max_y_exclusive: 320,
            },
            target_chunk: [-8, 16],
            source_chunk_revision: 3,
            neighbour_chunk_revisions: vec![
                ([-9, 16], Some(5)),
                ([-7, 16], Some(6)),
                ([-8, 15], None),
                ([-8, 17], Some(9)),
            ],
            product_identity: None,
        }
    }

    #[test]
    fn terrain_world_revision_advancement_is_monotonic_and_latches_exhaustion() {
        let mut active = TerrainStreamingState::default();
        assert!(active.advance_world_revision());
        assert_eq!(active.world_revision, 1);
        assert!(active.advance_world_revision());
        assert_eq!(active.world_revision, 2);
        assert!(!active.world_revision_exhausted);

        let mut exhausted = TerrainStreamingState {
            world_revision: u64::MAX,
            ..TerrainStreamingState::default()
        };
        assert!(!exhausted.advance_world_revision());
        assert_eq!(exhausted.world_revision, u64::MAX);
        assert!(exhausted.world_revision_exhausted);

        assert!(!exhausted.advance_world_revision());
        assert_eq!(exhausted.world_revision, u64::MAX);
    }

    #[test]
    fn chunk_identity_matches_only_the_same_world_and_geometry_catalogue() {
        let captured = identity();
        assert_eq!(captured, identity());

        let mut current = identity();
        current.world_id.push_str("-other");
        assert_ne!(captured, current);

        let mut current = identity();
        current.world_revision += 1;
        assert_ne!(captured, current);

        let mut current = identity();
        current.shape_table_revision += 1;
        assert_ne!(captured, current);
    }

    #[test]
    fn chunk_identity_rejects_target_or_cardinal_neighbour_revision_changes() {
        let captured = identity();

        let mut current = identity();
        current.source_chunk_revision += 1;
        assert_ne!(captured, current);

        let mut current = identity();
        current.neighbour_chunk_revisions[0].1 = Some(6);
        assert_ne!(captured, current);

        let mut current = identity();
        current.neighbour_chunk_revisions[3].1 = None;
        assert_ne!(captured, current);
    }

    #[test]
    fn chunk_identity_tracks_exactly_the_four_cardinal_neighbours() {
        let captured = identity();
        let neighbour_coords = captured
            .neighbour_chunk_revisions
            .iter()
            .map(|(coord, _)| *coord)
            .collect::<Vec<_>>();

        assert_eq!(
            neighbour_coords,
            vec![[-9, 16], [-7, 16], [-8, 15], [-8, 17]]
        );
        assert!(!neighbour_coords.contains(&[-9, 15]));
        assert!(!neighbour_coords.contains(&[-7, 17]));
    }

    fn owner_fixture(
        world_id: &str,
        terrain_coord: [i64; 2],
        include_cardinal_halo: bool,
    ) -> Arc<VoxelWorldOwner> {
        const REGION_CHUNKS: i64 = 8;
        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let source_origin = [
            terrain_coord[0] * REGION_CHUNKS,
            terrain_coord[1] * REGION_CHUNKS,
        ];
        let chunks = (source_origin[1]..source_origin[1] + REGION_CHUNKS)
            .flat_map(|z| {
                (source_origin[0]..source_origin[0] + REGION_CHUNKS)
                    .map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region =
            crate::voxel::VoxelChunkRegion::new(terrain_coord, source_origin, chunks).unwrap();

        if include_cardinal_halo {
            let mut halo = Vec::with_capacity(32);
            for offset in 0..REGION_CHUNKS {
                let x = source_origin[0] + offset;
                let z = source_origin[1] + offset;
                halo.push(
                    crate::voxel::VoxelChunk::new([x, source_origin[1] - 1], bounds).unwrap(),
                );
                halo.push(
                    crate::voxel::VoxelChunk::new([x, source_origin[1] + REGION_CHUNKS], bounds)
                        .unwrap(),
                );
                halo.push(
                    crate::voxel::VoxelChunk::new([source_origin[0] - 1, z], bounds).unwrap(),
                );
                halo.push(
                    crate::voxel::VoxelChunk::new([source_origin[0] + REGION_CHUNKS, z], bounds)
                        .unwrap(),
                );
            }
            region = region.with_boundary_chunks(halo).unwrap();
        }

        let mut registry = BlockStateRegistry::new();
        registry
            .register(crate::voxel::BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        registry
            .register(crate::voxel::BlockStateDefinition::full_cube("test:placed").unwrap())
            .unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        Arc::new(
            VoxelWorldOwner::new(
                world_id,
                1,
                region,
                registry,
                shape_table,
                BTreeSet::new(),
                crate::voxel::BlockPosition { x: 0, y: 0, z: 0 },
            )
            .unwrap(),
        )
    }

    #[test]
    fn collision_readiness_requires_every_loaded_source_chunk_product_identity() {
        let owner = owner_fixture("phase-a-collision-readiness", [0, 0], true);
        let epoch = owner.read_epoch().unwrap();
        let region = epoch.region().clone();
        let mut installed = BTreeMap::new();

        for source_chunk in region.source_chunks() {
            let identity = VoxelChunkBuildIdentity::capture_with_products(
                &epoch,
                &region,
                source_chunk.chunk_coord,
                DVec3::ZERO,
            )
            .expect("every owned fixture chunk must have a complete revision-aware identity");
            installed.insert(
                source_chunk.chunk_coord,
                VoxelChunkInstalledChildren {
                    // Empty entity lists are valid for empty/non-collidable source chunks. The
                    // product identity, not entity cardinality, proves that collision was built.
                    render_identity: Some(identity.clone()),
                    collision_identity: Some(identity),
                    ..default()
                },
            );
        }

        assert!(voxel_region_collision_products_ready(
            &epoch,
            &region,
            DVec3::ZERO,
            &installed,
        ));

        let first_chunk = region.source_chunks().next().unwrap().chunk_coord;
        let mut missing_product = installed.clone();
        missing_product.remove(&first_chunk);
        assert!(!voxel_region_collision_products_ready(
            &epoch,
            &region,
            DVec3::ZERO,
            &missing_product,
        ));

        let mut collision_not_current = installed.clone();
        collision_not_current
            .get_mut(&first_chunk)
            .unwrap()
            .collision_identity = None;
        assert!(!voxel_region_collision_products_ready(
            &epoch,
            &region,
            DVec3::ZERO,
            &collision_not_current,
        ));

        let mut legacy_identity = installed;
        legacy_identity
            .get_mut(&first_chunk)
            .unwrap()
            .render_identity = Some(identity());
        assert!(!voxel_region_collision_products_ready(
            &epoch,
            &region,
            DVec3::ZERO,
            &legacy_identity,
        ));
    }

    #[test]
    fn collision_readiness_tracks_the_owner_loaded_set_and_cardinal_availability() {
        let owner = owner_fixture("phase-a-unloaded-collision-readiness", [0, 0], true);
        let original_epoch = owner.read_epoch().unwrap();
        let original_region = original_epoch.region().clone();
        let original_owner_revision =
            voxel_state_cache::voxel_product_owner_revision(&original_epoch, DVec3::ZERO).unwrap();
        let original_identities = voxel_state_cache::build_voxel_product_identities(
            &original_region,
            None,
            Some(&original_owner_revision),
        )
        .unwrap();
        let original_installed = original_identities
            .into_iter()
            .map(|(coord, identity)| {
                let identity = VoxelChunkBuildIdentity::from_product_identity(identity).unwrap();
                (
                    coord,
                    VoxelChunkInstalledChildren {
                        render_identity: Some(identity.clone()),
                        collision_identity: Some(identity),
                        ..default()
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();

        let unloaded_epoch = owner.mark_chunk_unloaded([0, 0]).unwrap();
        let unloaded_region = unloaded_epoch.region().clone();
        let unloaded_owner_revision =
            voxel_state_cache::voxel_product_owner_revision(&unloaded_epoch, DVec3::ZERO).unwrap();
        let unloaded_identities = voxel_state_cache::build_voxel_product_identities(
            &unloaded_region,
            None,
            Some(&unloaded_owner_revision),
        )
        .unwrap();
        assert_eq!(unloaded_identities.len(), 63);
        let unloaded_installed = unloaded_identities
            .into_iter()
            .map(|(coord, identity)| {
                let identity = VoxelChunkBuildIdentity::from_product_identity(identity).unwrap();
                (
                    coord,
                    VoxelChunkInstalledChildren {
                        render_identity: Some(identity.clone()),
                        collision_identity: Some(identity),
                        ..default()
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();

        assert!(voxel_region_collision_products_ready(
            &unloaded_epoch,
            &unloaded_region,
            DVec3::ZERO,
            &unloaded_installed,
        ));
        assert!(
            !voxel_region_collision_products_ready(
                &unloaded_epoch,
                &unloaded_region,
                DVec3::ZERO,
                &original_installed,
            ),
            "old products for the unloaded chunk and its changed cardinal halo are not ready"
        );
    }

    #[test]
    fn live_unloaded_cardinal_owner_removes_generator_cached_halo_fallback() {
        let target_owner = owner_fixture("phase-a-halo-availability", [0, 0], true);
        let neighbour_owner = owner_fixture("phase-a-halo-availability", [1, 0], true);
        let unloaded_epoch = neighbour_owner.mark_chunk_unloaded([8, 0]).unwrap();
        assert!(!unloaded_epoch.is_chunk_loaded([8, 0]));

        let mut owner_runtime = TerrainVoxelOwnerRuntime::default();
        owner_runtime.by_region.insert([0, 0], target_owner.clone());
        owner_runtime
            .by_region
            .insert([8, 0], neighbour_owner.clone());
        let root_entity = World::new().spawn_empty().id();
        let snapshot =
            make_voxel_region_build_snapshot(root_entity, target_owner, &owner_runtime, None, None)
                .unwrap();

        assert!(
            snapshot
                .build_region
                .boundary_chunks()
                .all(|chunk| chunk.chunk_coord != [8, 0]),
            "a currently loaded neighboring owner must supersede and remove a stale generator halo copy for an explicitly unloaded source chunk"
        );
        let owner_revision =
            voxel_state_cache::voxel_product_owner_revision(&snapshot.owner_epoch, DVec3::ZERO)
                .unwrap();
        let identities = voxel_state_cache::build_voxel_product_identities(
            &snapshot.build_region,
            Some([7, 0]),
            Some(&owner_revision),
        )
        .unwrap();
        let east = &identities[&[7, 0]].cardinal_neighbors[1];
        assert_eq!(east.chunk_coord, [8, 0]);
        assert_eq!(east.chunk_revision, None);
        assert_eq!(
            east.source,
            voxel_state_cache::VoxelNeighborChunkSource::Unavailable
        );
    }

    #[test]
    fn player_movement_readiness_gates_positive_and_negative_source_chunk_edges() {
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let mut products = VoxelChunkProductRegistry::default();
        let desired = identity();

        // Cross X=15/16: both Euclidean source chunks must be Current.
        let positive_start = DVec3::new(15.5, 64.0, 0.5);
        let positive_delta = DVec3::new(2.0, 0.0, 0.0);
        products.set(
            [0, 0],
            [0, 0],
            VoxelChunkProductStatus::Current {
                identity: desired.clone(),
            },
        );
        assert!(!voxel_movement_path_is_current(
            positive_start,
            positive_delta,
            0.0,
            grid,
            &products,
        ));
        products.set(
            [0, 0],
            [1, 0],
            VoxelChunkProductStatus::Current {
                identity: desired.clone(),
            },
        );
        assert!(voxel_movement_path_is_current(
            positive_start,
            positive_delta,
            0.0,
            grid,
            &products,
        ));

        // Cross X=-1/0: negative chunk ownership uses Euclidean division and spans two
        // different 128 m owner regions, not truncating division toward zero.
        let negative_start = DVec3::new(-0.5, 64.0, 0.5);
        let negative_delta = DVec3::new(2.0, 0.0, 0.0);
        let mut negative_products = VoxelChunkProductRegistry::default();
        negative_products.set(
            [-8, 0],
            [-1, 0],
            VoxelChunkProductStatus::Current {
                identity: desired.clone(),
            },
        );
        assert!(!voxel_movement_path_is_current(
            negative_start,
            negative_delta,
            0.0,
            grid,
            &negative_products,
        ));
        negative_products.set(
            [0, 0],
            [0, 0],
            VoxelChunkProductStatus::Current { identity: desired },
        );
        assert!(voxel_movement_path_is_current(
            negative_start,
            negative_delta,
            0.0,
            grid,
            &negative_products,
        ));
    }

    #[test]
    fn player_movement_readiness_includes_capsule_radius_at_chunk_edges() {
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let mut products = VoxelChunkProductRegistry::default();
        let desired = identity();
        products.set(
            [0, 0],
            [0, 0],
            VoxelChunkProductStatus::Current {
                identity: desired.clone(),
            },
        );
        let near_edge = DVec3::new(15.8, 64.0, 0.5);
        assert!(voxel_movement_path_is_current(
            near_edge,
            DVec3::ZERO,
            0.0,
            grid,
            &products,
        ));
        assert!(
            !voxel_movement_path_is_current(near_edge, DVec3::ZERO, 0.32, grid, &products,),
            "the player's configured horizontal capsule radius overlaps the unready next chunk"
        );
        products.set(
            [0, 0],
            [1, 0],
            VoxelChunkProductStatus::Current { identity: desired },
        );
        assert!(voxel_movement_path_is_current(
            near_edge,
            DVec3::ZERO,
            0.32,
            grid,
            &products,
        ));
    }

    #[test]
    fn player_movement_readiness_rejects_non_finite_and_unbounded_sweeps() {
        let grid = GridSpec::new(1.0, DVec3::ZERO).unwrap();
        let products = VoxelChunkProductRegistry::default();
        assert!(!voxel_movement_path_is_current(
            DVec3::NAN,
            DVec3::ZERO,
            0.0,
            grid,
            &products,
        ));
        assert!(!voxel_movement_path_is_current(
            DVec3::ZERO,
            DVec3::splat(1.0e9),
            0.0,
            grid,
            &products,
        ));
    }

    #[test]
    fn owned_region_identity_ignores_refreshed_cardinal_halo_but_not_owned_changes() {
        let owner = owner_fixture("phase-a-owner-region", [0, 0], true);
        let epoch = owner.read_epoch().unwrap();
        let owner_region = epoch.region();

        let mut refreshed_halo = owner_region
            .boundary_chunks()
            .find(|chunk| chunk.chunk_coord == [-1, 0])
            .unwrap()
            .clone();
        refreshed_halo
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: -1, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                epoch.registry(),
            )
            .unwrap();
        let root_region = owner_region
            .clone()
            .with_replaced_boundary_chunk(refreshed_halo)
            .unwrap();
        assert!(source_region_matches_owner_epoch(&root_region, &epoch));

        let mut changed_owned = owner_region.source_chunk([0, 0]).unwrap().clone();
        changed_owned
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                epoch.registry(),
            )
            .unwrap();
        let stale_root_region = owner_region
            .clone()
            .with_replaced_source_chunk(changed_owned)
            .unwrap();
        assert!(!source_region_matches_owner_epoch(
            &stale_root_region,
            &epoch
        ));
    }

    #[test]
    fn product_invalidation_crosses_region_and_negative_coordinate_boundaries() {
        let mut products = VoxelChunkProductRegistry::default();
        let identity = identity();
        products.set(
            [0, 0],
            [0, 0],
            VoxelChunkProductStatus::Current {
                identity: identity.clone(),
            },
        );
        products.set(
            [-8, 0],
            [-1, 0],
            VoxelChunkProductStatus::Current {
                identity: identity.clone(),
            },
        );
        products.set(
            [0, 0],
            [2, 0],
            VoxelChunkProductStatus::Current {
                identity: identity.clone(),
            },
        );

        products.invalidate_source_and_cardinal_neighbors([0, 0], [0, 0]);

        for (region, source) in [
            ([0, 0], [0, 0]),
            ([-8, 0], [-1, 0]),
            ([0, 0], [1, 0]),
            ([0, -8], [0, -1]),
            ([0, 0], [0, 1]),
        ] {
            assert!(matches!(
                products.status_for(region, source),
                Some(VoxelChunkProductStatus::WaitingForOwner)
            ));
        }
        assert!(matches!(
            products.status_for([0, 0], [2, 0]),
            Some(VoxelChunkProductStatus::Current { .. })
        ));

        products.set(
            [0, 0],
            [7, 0],
            VoxelChunkProductStatus::Current {
                identity: identity.clone(),
            },
        );
        products.set(
            [8, 0],
            [8, 0],
            VoxelChunkProductStatus::Current { identity },
        );
        products.invalidate_source_and_cardinal_neighbors([0, 0], [7, 0]);
        assert!(matches!(
            products.status_for([0, 0], [7, 0]),
            Some(VoxelChunkProductStatus::WaitingForOwner)
        ));
        assert!(matches!(
            products.status_for([8, 0], [8, 0]),
            Some(VoxelChunkProductStatus::WaitingForOwner)
        ));
    }

    #[test]
    fn rebuild_failures_have_bounded_attempts_and_terminal_status() {
        let mut state = TerrainStreamingState::default();
        let mut products = VoxelChunkProductRegistry::default();
        let task_key = ([0, 0], [0, 0]);
        let identity = identity();
        let mut installed_render_identity = identity.clone();
        installed_render_identity.source_chunk_revision = 2;
        let mut installed_collision_identity = identity.clone();
        installed_collision_identity.shape_table_revision = 3;
        products.set(
            task_key.0,
            task_key.1,
            VoxelChunkProductStatus::Rebuilding {
                desired: identity.clone(),
                render_identity: Some(installed_render_identity.clone()),
                collision_identity: Some(installed_collision_identity.clone()),
                attempts: 0,
            },
        );

        for attempts in 1..=VOXEL_REBUILD_MAX_ATTEMPTS {
            record_voxel_rebuild_failure(
                &mut state,
                &mut products,
                task_key,
                identity.clone(),
                format!("failure {attempts}"),
            );
            match products.status_for(task_key.0, task_key.1).unwrap() {
                VoxelChunkProductStatus::Degraded {
                    attempts: actual,
                    terminal,
                    render_identity,
                    collision_identity,
                    ..
                } => {
                    assert_eq!(*actual, attempts);
                    assert_eq!(*terminal, attempts == VOXEL_REBUILD_MAX_ATTEMPTS);
                    assert_eq!(render_identity.as_ref(), Some(&installed_render_identity));
                    assert_eq!(
                        collision_identity.as_ref(),
                        Some(&installed_collision_identity)
                    );
                    assert_ne!(render_identity, collision_identity);
                }
                other => panic!("expected degraded state after failed rebuild, got {other:?}"),
            }
        }
    }

    #[test]
    fn production_rebuild_gate_rejects_owner_and_revision_changes() {
        let owner = owner_fixture("phase-a-rebuild-world", [0, 0], true);
        let original = owner.read_epoch().unwrap();
        let original_region = original.region().clone();
        let requested = VoxelChunkBuildIdentity::capture(&original, &original_region, [0, 0])
            .expect("the loaded target chunk must yield a production build identity");
        let mut ecs_world = World::new();
        let root_entity = ecs_world.spawn_empty().id();

        assert!(voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &original,
            &original_region,
        ));
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            None,
            &original,
            &original_region,
        ));

        // A target edit is published through the real owner write path.
        let mut target = original_region.source_chunk([0, 0]).unwrap().clone();
        target
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                original.registry(),
            )
            .unwrap();
        let target_changed = owner
            .publish_chunk(target, original.world_revision())
            .unwrap();
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &target_changed,
            target_changed.region(),
        ));

        // A changed loaded cardinal neighbour also invalidates the target mesh/collider result.
        let neighbour_owner = owner_fixture("phase-a-rebuild-world", [0, 0], true);
        let neighbour_epoch = neighbour_owner.read_epoch().unwrap();
        let mut neighbour = neighbour_epoch
            .region()
            .source_chunk([1, 0])
            .unwrap()
            .clone();
        neighbour
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 16, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                neighbour_epoch.registry(),
            )
            .unwrap();
        let neighbour_changed = neighbour_owner
            .publish_chunk(neighbour, neighbour_epoch.world_revision())
            .unwrap();
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &neighbour_changed,
            neighbour_changed.region(),
        ));

        // A live cardinal halo owner is a culling dependency even though it is not owned here.
        let halo_owner = owner_fixture("phase-a-rebuild-world", [0, 0], true);
        let halo_epoch = halo_owner.read_epoch().unwrap();
        let mut west_halo = halo_epoch
            .region()
            .boundary_chunks()
            .find(|chunk| chunk.chunk_coord == [-1, 0])
            .unwrap()
            .clone();
        west_halo
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: -1, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                halo_epoch.registry(),
            )
            .unwrap();
        let halo_region = halo_epoch
            .region()
            .with_replaced_boundary_chunk(west_halo)
            .unwrap();
        let halo_changed = halo_owner
            .publish_region(halo_region, halo_epoch.world_revision())
            .unwrap();
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &halo_changed,
            halo_changed.region(),
        ));

        // World revision and shape-table revision are inputs to the same completion gate.
        let world_revision_owner = owner_fixture("phase-a-rebuild-world", [0, 0], true);
        let world_revision_epoch = world_revision_owner.read_epoch().unwrap();
        let world_revision_changed = world_revision_owner
            .publish_region(
                world_revision_epoch.region().clone(),
                world_revision_epoch.world_revision() + 1,
            )
            .unwrap();
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &world_revision_changed,
            world_revision_changed.region(),
        ));

        let shape_owner = owner_fixture("phase-a-rebuild-world", [0, 0], true);
        let shape_epoch = shape_owner.read_epoch().unwrap();
        let mut next_registry = shape_epoch.registry().clone();
        next_registry
            .register(crate::voxel::BlockStateDefinition::full_cube("test:new_shape").unwrap())
            .unwrap();
        let next_shape_table = CollisionShapeTable::from_registry(&next_registry).unwrap();
        let shape_changed = shape_owner
            .replace_registry_and_shape_table(
                next_registry,
                next_shape_table,
                shape_epoch.world_revision() + 1,
            )
            .unwrap();
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &shape_changed,
            shape_changed.region(),
        ));

        let other_world = owner_fixture("other-world", [0, 0], true);
        let other_epoch = other_world.read_epoch().unwrap();
        assert!(!voxel_chunk_rebuild_result_is_current(
            &requested,
            root_entity,
            Some(root_entity),
            &other_epoch,
            other_epoch.region(),
        ));
    }

    #[test]
    fn behavior_snapshot_capture_requires_cardinal_owners_on_one_edit_ledger_revision() {
        let world_id = "phase-a-behavior-snapshot-world";
        let source_owner = owner_fixture(world_id, [0, 0], false);
        let east_owner = owner_fixture(world_id, [1, 0], false);
        let diagonal_owner = owner_fixture(world_id, [1, 1], false);
        let mut owners = TerrainVoxelOwnerRuntime::default();
        owners.by_region.insert([0, 0], source_owner.clone());
        owners.by_region.insert([8, 0], east_owner.clone());
        owners.by_region.insert([8, 8], diagonal_owner);

        let source_scope = crate::voxel::BlockBehaviorOwnerScope::new(world_id, [0, 0]).unwrap();
        let mut ledger = VoxelEditLedger::default();
        let (source_epoch, snapshots) = owners
            .capture_behavior_neighborhood_snapshot_set(&ledger, &source_scope)
            .unwrap();
        assert_eq!(source_epoch.edit_ledger_revision(), 0);
        assert_eq!(snapshots.edit_ledger_revision(), 0);
        assert_eq!(
            snapshots
                .sample_neighborhood(BlockPosition { x: 128, y: 3, z: 0 })
                .unwrap(),
            crate::voxel::BlockBehaviorNeighborhoodSample::Loaded(BlockStateKey::air())
        );
        assert_eq!(
            snapshots
                .sample_neighborhood(BlockPosition {
                    x: 128,
                    y: 3,
                    z: 128
                })
                .unwrap(),
            crate::voxel::BlockBehaviorNeighborhoodSample::Unavailable,
            "diagonal owners are outside the six-axis behavior neighborhood"
        );

        ledger
            .record(
                world_id,
                BlockPosition { x: 0, y: -64, z: 0 },
                BlockStateKey::air(),
            )
            .unwrap();
        let source_current = source_owner.read_epoch().unwrap();
        let source_overlay = ledger
            .snapshot_region(world_id, source_current.region().terrain_coord)
            .unwrap();
        let source_region = source_overlay
            .apply_to_region(source_current.region(), source_current.registry())
            .unwrap();
        source_owner
            .publish_region_with_edit_ledger_revision(
                source_region,
                source_current.world_revision(),
                source_overlay.ledger_revision(),
            )
            .unwrap();

        assert!(
            owners
                .capture_behavior_neighborhood_snapshot_set(&ledger, &source_scope)
                .is_err(),
            "a cardinal owner behind the current per-world overlay must block capture"
        );

        let east_current = east_owner.read_epoch().unwrap();
        let east_overlay = ledger
            .snapshot_region(world_id, east_current.region().terrain_coord)
            .unwrap();
        let east_region = east_overlay
            .apply_to_region(east_current.region(), east_current.registry())
            .unwrap();
        east_owner
            .publish_region_with_edit_ledger_revision(
                east_region,
                east_current.world_revision(),
                east_overlay.ledger_revision(),
            )
            .unwrap();

        let (synchronized_source, synchronized_snapshots) = owners
            .capture_behavior_neighborhood_snapshot_set(&ledger, &source_scope)
            .unwrap();
        assert_eq!(synchronized_source.edit_ledger_revision(), 1);
        assert_eq!(synchronized_snapshots.edit_ledger_revision(), 1);
    }

    #[test]
    fn axis_oriented_placement_commits_face_resolved_state_atomically() {
        let world_id = "phase-a-axis-oriented-placement";
        let target_position = BlockPosition { x: 8, y: 0, z: 8 };
        let stone_state = BlockStateKey::simple("minecraft:stone").unwrap();

        let mut registry = BlockStateRegistry::new();
        registry
            .register(crate::voxel::BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let mut pillar = crate::voxel::BlockStateDefinition::full_cube("test:pillar").unwrap();
        pillar.properties.insert(
            "axis".to_owned(),
            crate::voxel::StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        pillar.capabilities.behavior = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        registry.register(pillar).unwrap();

        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region = crate::voxel::VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let mut source_chunk = region.source_chunk([0, 0]).unwrap().clone();
        source_chunk
            .set_block_state_registered(target_position, stone_state.clone(), &registry)
            .unwrap();
        region = region.with_replaced_source_chunk(source_chunk).unwrap();

        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new(
            world_id,
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap();
        let epoch = owner.read_epoch().unwrap();
        let source_chunk = epoch.region().source_chunk([0, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source_chunk.chunk_revision(),
            position: target_position,
            state: stone_state,
            face: Some(BlockFace::West),
            distance: 1.0,
            point: [8.0, 0.5, 8.5],
            breakable: true,
            placeable: true,
        };

        let selected_state = BlockStateKey::simple("test:pillar").unwrap();
        let resolved = crate::voxel::resolve_block_placement_state(
            &selected_state,
            hit.face.unwrap(),
            epoch.registry(),
        )
        .unwrap();
        assert_eq!(resolved.property("axis"), Some("x"));
        let destination = hit.placement_position().unwrap();
        let mut ledger = VoxelEditLedger::default();
        let commit = owner
            .place_target_with_ledger(&hit, resolved, &mut ledger, |_, _| true)
            .unwrap();

        assert_eq!(commit.position, destination);
        assert_eq!(commit.state.property("axis"), Some("x"));
        assert_eq!(commit.edit_ledger_revision, 1);
        let committed_epoch = owner.read_epoch().unwrap();
        assert_eq!(
            committed_epoch
                .region()
                .get_block_state(destination)
                .unwrap()
                .unwrap()
                .property("axis"),
            Some("x"),
            "the oriented state must be the canonical owner state after the ledger commit"
        );
        assert_eq!(ledger.revision_for_world(world_id), 1);
    }

    #[test]
    fn owner_event_runner_removes_flower_after_dirt_tag_support_is_broken() {
        let world_id = "phase-a-flower-dirt-support-runtime";
        let support_position = BlockPosition { x: 8, y: 0, z: 8 };
        let plant_position = BlockPosition { x: 8, y: 1, z: 8 };
        let grass_state = BlockStateKey::simple("minecraft:grass_block").unwrap();
        let plant_state = BlockStateKey::simple("test:flower").unwrap();

        let mut registry = BlockStateRegistry::new();
        registry
            .register(
                crate::voxel::BlockStateDefinition::full_cube("minecraft:grass_block").unwrap(),
            )
            .unwrap();
        registry
            .register_block_tag(
                crate::voxel::NamespacedId::parse("minecraft:dirt").unwrap(),
                [crate::voxel::NamespacedId::parse("minecraft:grass_block").unwrap()],
            )
            .unwrap();
        let support_rule = BlockSupportRule::AnyOf {
            rules: vec![
                BlockSupportRule::BlockTag {
                    tag: crate::voxel::NamespacedId::parse("minecraft:dirt").unwrap(),
                },
                BlockSupportRule::BlockIds {
                    ids: vec![crate::voxel::NamespacedId::parse("minecraft:farmland").unwrap()],
                },
            ],
        };
        let mut plant = crate::voxel::BlockStateDefinition::full_cube("test:flower").unwrap();
        plant.capabilities.support = support_rule.clone();
        plant.capabilities.behavior = BlockBehaviorHandler::PlantSupport {
            support: support_rule.clone(),
        };
        registry.register(plant).unwrap();

        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region = crate::voxel::VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let mut source_chunk = region.source_chunk([0, 0]).unwrap().clone();
        source_chunk
            .set_block_state_registered(support_position, grass_state.clone(), &registry)
            .unwrap();
        source_chunk
            .set_block_state_registered(plant_position, plant_state.clone(), &registry)
            .unwrap();
        region = region.with_replaced_source_chunk(source_chunk).unwrap();

        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = Arc::new(
            VoxelWorldOwner::new(
                world_id,
                1,
                region,
                registry,
                shape_table,
                BTreeSet::new(),
                BlockPosition { x: 0, y: 0, z: 0 },
            )
            .unwrap(),
        );
        let initial = owner.read_epoch().unwrap();
        let source = initial.region().source_chunk([0, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: initial.world_id().to_owned(),
            world_revision: initial.world_revision(),
            owner_epoch_sequence: initial.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source.chunk_revision(),
            position: support_position,
            state: grass_state,
            face: Some(BlockFace::Up),
            distance: 1.0,
            point: [8.5, 1.0, 8.5],
            breakable: true,
            placeable: true,
        };

        let mut ledger = VoxelEditLedger::default();
        let broken = owner.break_target_with_ledger(&hit, &mut ledger).unwrap();
        assert_eq!(broken.edit_ledger_revision, 1);
        assert_eq!(
            broken
                .epoch
                .region()
                .get_block_state(plant_position)
                .unwrap(),
            Some(plant_state.clone())
        );

        let mut behavior_registry = crate::voxel::BlockBehaviorRegistry::default();
        behavior_registry
            .register(
                crate::voxel::NamespacedId::parse("test:flower").unwrap(),
                crate::voxel::BlockBehaviorDefinition {
                    disposition: crate::voxel::BehaviorDisposition::Implemented,
                    handler: BlockBehaviorHandler::PlantSupport {
                        support: support_rule,
                    },
                    blockers: Vec::new(),
                },
            )
            .unwrap();

        let mut owner_runtime = TerrainVoxelOwnerRuntime::default();
        owner_runtime.by_region.insert([0, 0], owner.clone());
        let scope = BlockBehaviorOwnerScope::new(world_id, [0, 0]).unwrap();
        let (source_epoch, neighborhood) = owner_runtime
            .capture_behavior_neighborhood_snapshot_set(&ledger, &scope)
            .unwrap();
        let mut scheduler = crate::voxel::BlockBehaviorScheduler::default();
        let mut cursor = crate::voxel::BlockBehaviorOwnerEventCursor::default();
        let causal_tick = source_epoch.owner_epoch_sequence();
        let ingested = cursor
            .ingest_owner_epoch(
                &mut scheduler,
                &scope,
                &source_epoch,
                causal_tick,
                |events, current_tick| {
                    derive_neighbor_update_requests_from_snapshots(
                        &scope,
                        events,
                        current_tick,
                        &behavior_registry,
                        &source_epoch,
                        &neighborhood,
                    )
                },
            )
            .unwrap();
        assert_eq!(ingested, 1);
        let due = scheduler.due_batch(&scope, causal_tick, 1).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].position, plant_position);

        let committed = execute_neighbor_block_behavior_event(
            &scope,
            &due,
            owner.as_ref(),
            &source_epoch,
            &neighborhood,
            &behavior_registry,
            &mut scheduler,
            &mut ledger,
        )
        .unwrap()
        .expect("lost dirt-tag support must publish one canonical flower removal");
        assert_eq!(committed.writes.len(), 1);
        assert_eq!(committed.writes[0].previous_state, plant_state);
        assert!(committed.writes[0].state.is_air());
        assert_eq!(committed.edit_ledger_revision, 2);
        assert_eq!(ledger.revision_for_world(world_id), 2);
        assert_eq!(
            owner
                .read_epoch()
                .unwrap()
                .region()
                .get_block_state(plant_position)
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn owner_event_runner_removes_flower_after_farmland_support_is_broken() {
        let world_id = "phase-a-flower-farmland-support-runtime";
        let support_position = BlockPosition { x: 8, y: 0, z: 8 };
        let plant_position = BlockPosition { x: 8, y: 1, z: 8 };
        let farmland_state = BlockStateKey::simple("minecraft:farmland").unwrap();
        let plant_state = BlockStateKey::simple("test:flower").unwrap();

        let mut registry = BlockStateRegistry::new();
        registry
            .register(crate::voxel::BlockStateDefinition::full_cube("minecraft:farmland").unwrap())
            .unwrap();
        registry
            .register_block_tag(
                crate::voxel::NamespacedId::parse("minecraft:dirt").unwrap(),
                [crate::voxel::NamespacedId::parse("minecraft:grass_block").unwrap()],
            )
            .unwrap();
        let support_rule = BlockSupportRule::AnyOf {
            rules: vec![
                BlockSupportRule::BlockTag {
                    tag: crate::voxel::NamespacedId::parse("minecraft:dirt").unwrap(),
                },
                BlockSupportRule::BlockIds {
                    ids: vec![crate::voxel::NamespacedId::parse("minecraft:farmland").unwrap()],
                },
            ],
        };
        let mut plant = crate::voxel::BlockStateDefinition::full_cube("test:flower").unwrap();
        plant.capabilities.support = support_rule.clone();
        plant.capabilities.behavior = BlockBehaviorHandler::PlantSupport {
            support: support_rule.clone(),
        };
        registry.register(plant).unwrap();

        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region = crate::voxel::VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let mut source_chunk = region.source_chunk([0, 0]).unwrap().clone();
        source_chunk
            .set_block_state_registered(support_position, farmland_state.clone(), &registry)
            .unwrap();
        source_chunk
            .set_block_state_registered(plant_position, plant_state.clone(), &registry)
            .unwrap();
        region = region.with_replaced_source_chunk(source_chunk).unwrap();

        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = Arc::new(
            VoxelWorldOwner::new(
                world_id,
                1,
                region,
                registry,
                shape_table,
                BTreeSet::new(),
                BlockPosition { x: 0, y: 0, z: 0 },
            )
            .unwrap(),
        );
        let initial = owner.read_epoch().unwrap();
        let source = initial.region().source_chunk([0, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: initial.world_id().to_owned(),
            world_revision: initial.world_revision(),
            owner_epoch_sequence: initial.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source.chunk_revision(),
            position: support_position,
            state: farmland_state,
            face: Some(BlockFace::Up),
            distance: 1.0,
            point: [8.5, 1.0, 8.5],
            breakable: true,
            placeable: true,
        };

        let mut ledger = VoxelEditLedger::default();
        let broken = owner.break_target_with_ledger(&hit, &mut ledger).unwrap();
        assert_eq!(broken.edit_ledger_revision, 1);
        assert_eq!(
            broken
                .epoch
                .region()
                .get_block_state(plant_position)
                .unwrap(),
            Some(plant_state.clone())
        );

        let mut behavior_registry = crate::voxel::BlockBehaviorRegistry::default();
        behavior_registry
            .register(
                crate::voxel::NamespacedId::parse("test:flower").unwrap(),
                crate::voxel::BlockBehaviorDefinition {
                    disposition: crate::voxel::BehaviorDisposition::Implemented,
                    handler: BlockBehaviorHandler::PlantSupport {
                        support: support_rule,
                    },
                    blockers: Vec::new(),
                },
            )
            .unwrap();

        let mut owner_runtime = TerrainVoxelOwnerRuntime::default();
        owner_runtime.by_region.insert([0, 0], owner.clone());
        let scope = BlockBehaviorOwnerScope::new(world_id, [0, 0]).unwrap();
        let (source_epoch, neighborhood) = owner_runtime
            .capture_behavior_neighborhood_snapshot_set(&ledger, &scope)
            .unwrap();
        let mut scheduler = crate::voxel::BlockBehaviorScheduler::default();
        let mut cursor = crate::voxel::BlockBehaviorOwnerEventCursor::default();
        let causal_tick = source_epoch.owner_epoch_sequence();
        let ingested = cursor
            .ingest_owner_epoch(
                &mut scheduler,
                &scope,
                &source_epoch,
                causal_tick,
                |events, current_tick| {
                    derive_neighbor_update_requests_from_snapshots(
                        &scope,
                        events,
                        current_tick,
                        &behavior_registry,
                        &source_epoch,
                        &neighborhood,
                    )
                },
            )
            .unwrap();
        assert_eq!(ingested, 1);
        let due = scheduler.due_batch(&scope, causal_tick, 1).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].position, plant_position);

        let committed = execute_neighbor_block_behavior_event(
            &scope,
            &due,
            owner.as_ref(),
            &source_epoch,
            &neighborhood,
            &behavior_registry,
            &mut scheduler,
            &mut ledger,
        )
        .unwrap()
        .expect("lost farmland support must publish one canonical flower removal");
        assert_eq!(committed.writes.len(), 1);
        assert_eq!(committed.writes[0].previous_state, plant_state);
        assert!(committed.writes[0].state.is_air());
        assert_eq!(committed.edit_ledger_revision, 2);
        assert_eq!(ledger.revision_for_world(world_id), 2);
        assert_eq!(
            owner
                .read_epoch()
                .unwrap()
                .region()
                .get_block_state(plant_position)
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn neighbor_behavior_discovery_rejects_ambiguous_composites() {
        let support = BlockSupportRule::SolidFaceBelow;
        let support_handler = BlockBehaviorHandler::PlantSupport {
            support: support.clone(),
        };
        assert_eq!(
            plant_support_rule(&support_handler).unwrap(),
            Some(&support)
        );
        assert!(
            plant_support_rule(&BlockBehaviorHandler::Composite {
                handlers: vec![support_handler.clone(), support_handler],
            })
            .is_err(),
            "the executor must not silently ignore a second support reducer"
        );

        let leaf_handler = BlockBehaviorHandler::LeafDistanceDecay {
            distance_property: "distance".to_owned(),
            persistent_property: "persistent".to_owned(),
            maximum_distance: 7,
        };
        assert_eq!(
            leaf_distance_parameters(&leaf_handler).unwrap(),
            Some(("distance", "persistent", 7))
        );
        assert!(
            leaf_distance_parameters(&BlockBehaviorHandler::Composite {
                handlers: vec![leaf_handler.clone(), leaf_handler],
            })
            .is_err(),
            "the executor must not silently choose one of multiple leaf reducers"
        );
    }

    #[test]
    fn owner_event_runner_recalculates_leaf_distance_after_log_removal() {
        let world_id = "phase-a-leaf-distance-runtime";
        let log_position = BlockPosition { x: 9, y: 5, z: 8 };
        let near_leaf_position = BlockPosition { x: 8, y: 5, z: 8 };
        let outer_leaf_position = BlockPosition { x: 7, y: 5, z: 8 };
        let log_state = BlockStateKey::simple("minecraft:oak_log").unwrap();
        let near_leaf_state = BlockStateKey::new(
            crate::voxel::NamespacedId::parse("test:leaves").unwrap(),
            [
                ("distance".to_owned(), "1".to_owned()),
                ("persistent".to_owned(), "false".to_owned()),
            ],
        )
        .unwrap();
        let outer_leaf_state = BlockStateKey::new(
            crate::voxel::NamespacedId::parse("test:leaves").unwrap(),
            [
                ("distance".to_owned(), "2".to_owned()),
                ("persistent".to_owned(), "false".to_owned()),
            ],
        )
        .unwrap();
        let leaf_handler = BlockBehaviorHandler::LeafDistanceDecay {
            distance_property: "distance".to_owned(),
            persistent_property: "persistent".to_owned(),
            maximum_distance: 7,
        };

        let mut registry = BlockStateRegistry::new();
        registry
            .register(crate::voxel::BlockStateDefinition::full_cube("minecraft:oak_log").unwrap())
            .unwrap();
        let mut leaves = crate::voxel::BlockStateDefinition::full_cube("test:leaves").unwrap();
        leaves.properties.insert(
            "distance".to_owned(),
            crate::voxel::StatePropertyDefinition::enumeration(
                (1..=7).map(|value| value.to_string()),
                Some("7".to_owned()),
            )
            .unwrap(),
        );
        leaves.properties.insert(
            "persistent".to_owned(),
            crate::voxel::StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        leaves.capabilities.behavior = leaf_handler.clone();
        registry.register(leaves).unwrap();
        registry
            .register_block_tag(
                crate::voxel::NamespacedId::parse("minecraft:logs").unwrap(),
                [crate::voxel::NamespacedId::parse("minecraft:oak_log").unwrap()],
            )
            .unwrap();

        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region = crate::voxel::VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let mut source_chunk = region.source_chunk([0, 0]).unwrap().clone();
        source_chunk
            .set_block_state_registered(log_position, log_state.clone(), &registry)
            .unwrap();
        source_chunk
            .set_block_state_registered(near_leaf_position, near_leaf_state.clone(), &registry)
            .unwrap();
        source_chunk
            .set_block_state_registered(outer_leaf_position, outer_leaf_state.clone(), &registry)
            .unwrap();
        region = region.with_replaced_source_chunk(source_chunk).unwrap();

        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = Arc::new(
            VoxelWorldOwner::new(
                world_id,
                1,
                region,
                registry,
                shape_table,
                BTreeSet::new(),
                BlockPosition { x: 0, y: 0, z: 0 },
            )
            .unwrap(),
        );
        let initial = owner.read_epoch().unwrap();
        let source = initial.region().source_chunk([0, 0]).unwrap();
        let hit = BlockRayHit {
            world_id: initial.world_id().to_owned(),
            world_revision: initial.world_revision(),
            owner_epoch_sequence: initial.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source.chunk_revision(),
            position: log_position,
            state: log_state,
            face: Some(BlockFace::West),
            distance: 1.0,
            point: [9.0, 5.5, 8.5],
            breakable: true,
            placeable: true,
        };

        let mut behavior_registry = crate::voxel::BlockBehaviorRegistry::default();
        behavior_registry
            .register(
                crate::voxel::NamespacedId::parse("test:leaves").unwrap(),
                crate::voxel::BlockBehaviorDefinition {
                    disposition: crate::voxel::BehaviorDisposition::Implemented,
                    handler: leaf_handler.clone(),
                    blockers: Vec::new(),
                },
            )
            .unwrap();
        let mut owner_runtime = TerrainVoxelOwnerRuntime::default();
        owner_runtime.by_region.insert([0, 0], owner.clone());
        let scope = BlockBehaviorOwnerScope::new(world_id, [0, 0]).unwrap();
        let mut ledger = VoxelEditLedger::default();
        let (pre_break_epoch, pre_break_neighborhood) = owner_runtime
            .capture_behavior_neighborhood_snapshot_set(&ledger, &scope)
            .unwrap();
        let logs_tag = crate::voxel::NamespacedId::parse("minecraft:logs").unwrap();
        assert_eq!(
            sample_leaf_neighbor_distance(
                log_position,
                7,
                &pre_break_neighborhood,
                pre_break_epoch.registry(),
                &behavior_registry,
                &logs_tag,
            )
            .unwrap(),
            Some(0),
            "a source-tagged log must contribute distance zero"
        );
        assert_eq!(
            sample_leaf_neighbor_distance(
                near_leaf_position,
                7,
                &pre_break_neighborhood,
                pre_break_epoch.registry(),
                &behavior_registry,
                &logs_tag,
            )
            .unwrap(),
            Some(1),
            "a neighboring leaf must contribute its stored distance"
        );

        let broken = owner.break_target_with_ledger(&hit, &mut ledger).unwrap();
        assert_eq!(broken.edit_ledger_revision, 1);

        let mut scheduler = crate::voxel::BlockBehaviorScheduler::default();
        let mut cursor = crate::voxel::BlockBehaviorOwnerEventCursor::default();

        // Breaking the log schedules the adjacent leaf. Its distance rises from 1 to 3:
        // the nearer leaf is no longer supported by the removed log, and the next leaf is 2 away.
        let (first_epoch, first_neighborhood) = owner_runtime
            .capture_behavior_neighborhood_snapshot_set(&ledger, &scope)
            .unwrap();
        let first_tick = first_epoch.owner_epoch_sequence();
        let first_ingested = cursor
            .ingest_owner_epoch(
                &mut scheduler,
                &scope,
                &first_epoch,
                first_tick,
                |events, current_tick| {
                    derive_neighbor_update_requests_from_snapshots(
                        &scope,
                        events,
                        current_tick,
                        &behavior_registry,
                        &first_epoch,
                        &first_neighborhood,
                    )
                },
            )
            .unwrap();
        assert_eq!(first_ingested, 1);
        let first_due = scheduler.due_batch(&scope, first_tick, 1).unwrap();
        assert_eq!(first_due.len(), 1);
        assert_eq!(first_due[0].position, near_leaf_position);
        let first_commit = execute_neighbor_block_behavior_event(
            &scope,
            &first_due,
            owner.as_ref(),
            &first_epoch,
            &first_neighborhood,
            &behavior_registry,
            &mut scheduler,
            &mut ledger,
        )
        .unwrap()
        .expect("the near leaf must publish its recalculated distance");
        assert_eq!(first_commit.writes.len(), 1);
        assert_eq!(first_commit.writes[0].state.property("distance"), Some("3"));
        assert_eq!(first_commit.edit_ledger_revision, 2);

        // The first leaf's canonical state change is itself a neighbor event. The next leaf
        // consumes the new distance and propagates the increase from 2 to 4.
        let (second_epoch, second_neighborhood) = owner_runtime
            .capture_behavior_neighborhood_snapshot_set(&ledger, &scope)
            .unwrap();
        let second_tick = second_epoch.owner_epoch_sequence();
        let second_ingested = cursor
            .ingest_owner_epoch(
                &mut scheduler,
                &scope,
                &second_epoch,
                second_tick,
                |events, current_tick| {
                    derive_neighbor_update_requests_from_snapshots(
                        &scope,
                        events,
                        current_tick,
                        &behavior_registry,
                        &second_epoch,
                        &second_neighborhood,
                    )
                },
            )
            .unwrap();
        assert_eq!(second_ingested, 1);
        let second_due = scheduler.due_batch(&scope, second_tick, 1).unwrap();
        assert_eq!(second_due.len(), 1);
        assert_eq!(second_due[0].position, outer_leaf_position);
        let second_commit = execute_neighbor_block_behavior_event(
            &scope,
            &second_due,
            owner.as_ref(),
            &second_epoch,
            &second_neighborhood,
            &behavior_registry,
            &mut scheduler,
            &mut ledger,
        )
        .unwrap()
        .expect("the outer leaf must consume the newly increased neighbor distance");
        assert_eq!(second_commit.writes.len(), 1);
        assert_eq!(
            second_commit.writes[0].state.property("distance"),
            Some("4")
        );
        assert_eq!(second_commit.edit_ledger_revision, 3);
        assert_eq!(ledger.revision_for_world(world_id), 3);
        let final_epoch = owner.read_epoch().unwrap();
        assert_eq!(
            final_epoch
                .region()
                .get_block_state(near_leaf_position)
                .unwrap()
                .unwrap()
                .property("distance"),
            Some("3")
        );
        assert_eq!(
            final_epoch
                .region()
                .get_block_state(outer_leaf_position)
                .unwrap()
                .unwrap()
                .property("distance"),
            Some("4")
        );
        assert_eq!(scheduler.pending_count(), 0);
    }

    #[test]
    fn production_rebuild_snapshot_keeps_cardinal_halo_and_excludes_diagonal_owners() {
        let owner = owner_fixture("phase-a-halo-world", [0, 0], true);
        let east_owner = owner_fixture("phase-a-halo-world", [1, 0], false);
        let diagonal_owner = owner_fixture("phase-a-halo-world", [-1, -1], false);

        // Make the loaded east owner newer than its generated halo copy so the snapshot must
        // prefer the authoritative live owner chunk for that cardinal coordinate.
        let east_epoch = east_owner.read_epoch().unwrap();
        let mut east_chunk = east_epoch.region().source_chunk([8, 0]).unwrap().clone();
        east_chunk
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 128, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                east_epoch.registry(),
            )
            .unwrap();
        east_owner
            .publish_chunk(east_chunk, east_epoch.world_revision())
            .unwrap();

        let mut owners = TerrainVoxelOwnerRuntime::default();
        owners.by_region.insert([0, 0], owner.clone());
        owners.by_region.insert([8, 0], east_owner);
        owners.by_region.insert([-8, -8], diagonal_owner);
        let mut ecs_world = World::new();
        let root_entity = ecs_world.spawn_empty().id();

        let snapshot = make_voxel_region_build_snapshot(root_entity, owner, &owners, None, None).unwrap();
        assert_eq!(snapshot.build_region.boundary_chunk_count(), 32);
        assert!(
            snapshot
                .build_region
                .boundary_chunks()
                .any(|chunk| chunk.chunk_coord == [-1, 0])
        );
        assert!(
            snapshot
                .build_region
                .boundary_chunks()
                .any(|chunk| chunk.chunk_coord == [0, -1])
        );
        let east_halo = snapshot
            .build_region
            .boundary_chunks()
            .find(|chunk| chunk.chunk_coord == [8, 0])
            .expect("the loaded east cardinal neighbour must be present");
        assert_eq!(east_halo.chunk_revision(), 1);
        assert!(
            !snapshot
                .build_region
                .boundary_chunks()
                .any(|chunk| chunk.chunk_coord == [-1, -1]),
            "diagonal owners are not face-neighbour culling dependencies"
        );
    }

    #[test]
    fn production_break_and_place_edits_replay_after_region_rebuild() {
        let world_id = "phase-a-break-place-reload-world";
        let owner = owner_fixture(world_id, [0, 0], true);
        let initial = owner.read_epoch().unwrap();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        let broken_position = crate::voxel::BlockPosition { x: 0, y: 0, z: 0 };
        let placement_target_position = crate::voxel::BlockPosition { x: 2, y: 0, z: 0 };

        let mut initial_chunk = initial.region().source_chunk([0, 0]).unwrap().clone();
        initial_chunk
            .set_block_state_registered(broken_position, stone.clone(), initial.registry())
            .unwrap();
        initial_chunk
            .set_block_state_registered(
                placement_target_position,
                stone.clone(),
                initial.registry(),
            )
            .unwrap();
        let seeded = owner
            .publish_chunk(initial_chunk, initial.world_revision())
            .unwrap();

        let make_hit = |epoch: &crate::voxel::VoxelWorldEpoch,
                        position: crate::voxel::BlockPosition| {
            let address = crate::voxel::block_chunk_address(position.x, position.z);
            let chunk_coord = [address.chunk_x, address.chunk_z];
            let chunk = epoch.region().source_chunk(chunk_coord).unwrap();
            BlockRayHit {
                world_id: epoch.world_id().to_owned(),
                world_revision: epoch.world_revision(),
                owner_epoch_sequence: epoch.owner_epoch_sequence(),
                source_chunk_coord: chunk_coord,
                chunk_revision: chunk.chunk_revision(),
                position,
                state: epoch
                    .region()
                    .get_block_state(position)
                    .unwrap()
                    .expect("fixture target block must be occupied"),
                face: Some(BlockFace::Up),
                distance: 1.0,
                point: [
                    position.x as f64 + 0.5,
                    f64::from(position.y) + 1.0,
                    position.z as f64 + 0.5,
                ],
                breakable: true,
                placeable: true,
            }
        };

        // Exercise the same atomic owner-plus-overlay transaction APIs used by mouse input.
        let mut ledger = VoxelEditLedger::default();
        let break_hit = make_hit(&seeded, broken_position);
        let break_commit = owner
            .break_target_with_ledger(&break_hit, &mut ledger)
            .unwrap();
        let broken = break_commit.epoch;
        assert_eq!(break_commit.edit_ledger_revision, 1);
        assert!(
            broken
                .region()
                .get_block_state(broken_position)
                .unwrap()
                .is_some_and(|state| state.is_air())
        );

        let placement_hit = make_hit(&broken, placement_target_position);
        let placed_state = BlockStateKey::simple("test:placed").unwrap();
        let destination = placement_hit.placement_position().unwrap();
        let placement_commit = owner
            .place_target_with_ledger(&placement_hit, placed_state.clone(), &mut ledger, |_, _| {
                true
            })
            .unwrap();
        let placed = placement_commit.epoch;
        assert_eq!(placement_commit.edit_ledger_revision, 2);
        assert_eq!(placed.edit_ledger_revision(), 2);
        assert_eq!(
            placed
                .region()
                .get_block_state(destination)
                .unwrap()
                .unwrap(),
            placed_state
        );
        assert_eq!(ledger.edited_block_count(world_id), 2);

        // Simulate streamed owner unload/rebuild: regenerate the procedural base cells in a
        // fresh production owner, apply the region-bounded ledger snapshot, and republish it.
        let regenerated_owner = owner_fixture(world_id, [0, 0], true);
        let regenerated_base = regenerated_owner.read_epoch().unwrap();
        let mut regenerated_chunk = regenerated_base
            .region()
            .source_chunk([0, 0])
            .unwrap()
            .clone();
        regenerated_chunk
            .set_block_state_registered(broken_position, stone.clone(), regenerated_base.registry())
            .unwrap();
        regenerated_chunk
            .set_block_state_registered(
                placement_target_position,
                stone,
                regenerated_base.registry(),
            )
            .unwrap();
        let regenerated_base = regenerated_owner
            .publish_chunk(regenerated_chunk, regenerated_base.world_revision())
            .unwrap();
        let edit_snapshot = ledger.snapshot_region(world_id, [0, 0]).unwrap();
        let replayed_region = edit_snapshot
            .apply_to_region(regenerated_base.region(), regenerated_base.registry())
            .unwrap();
        let reloaded = regenerated_owner
            .publish_region(replayed_region, regenerated_base.world_revision())
            .unwrap();

        assert!(
            reloaded
                .region()
                .get_block_state(broken_position)
                .unwrap()
                .is_some_and(|state| state.is_air()),
            "the ledger's explicit air state must preserve the production break over regenerated terrain"
        );
        assert_eq!(
            reloaded
                .region()
                .get_block_state(destination)
                .unwrap()
                .unwrap(),
            placed_state,
            "the placed catalogue state must survive production owner/region reconstruction"
        );
    }

    #[test]
    fn chunk_identity_requires_same_source_region_target_and_dimension() {
        let captured = identity();

        let mut current = identity();
        current.terrain_coord[0] += 1;
        assert_ne!(captured, current);

        let mut current = identity();
        current.source_chunk_origin[1] += 8;
        assert_ne!(captured, current);

        let mut current = identity();
        current.target_chunk[0] += 1;
        assert_ne!(captured, current);

        let mut current = identity();
        current.dimension_bounds.max_y_exclusive += 16;
        assert_ne!(captured, current);
    }
}

#[cfg(test)]
mod voxel_hotbar_tests {
    use super::{VOXEL_HOTBAR_SLOT_COUNT, VoxelHotbar, build_voxel_hotbar_slots};
    use crate::voxel::{
        BlockStateDefinition, BlockStateRegistry, CatalogueEntry, MappingStatus, RenderClass,
    };

    fn catalogue_entry(block_id: &str, status: MappingStatus) -> CatalogueEntry {
        CatalogueEntry {
            block_id: block_id.to_owned(),
            status,
            reason: "fixture status".to_owned(),
            canonical_source: "fixture source".to_owned(),
            canonical_evidence: "fixture evidence".to_owned(),
            canonical_state: None,
            source_pack_override: None,
            source_pack_state: None,
            material_handle: Some("fixture_material".to_owned()),
            collision_shape_id: None,
            definition: None,
            source_behavior: None,
            target_semantics: None,
            behavior_definition: None,
        }
    }

    #[test]
    fn hotbar_contains_registered_placeable_blocks_independent_of_status_and_render_class() {
        let mut registry = BlockStateRegistry::new();

        registry
            .register(BlockStateDefinition::full_cube("test:stone").unwrap())
            .unwrap();

        for block_id in ["test:local_only", "test:unresolved"] {
            registry
                .register(BlockStateDefinition::full_cube(block_id).unwrap())
                .unwrap();
        }

        let mut unplaceable = BlockStateDefinition::full_cube("test:unplaceable").unwrap();
        unplaceable.capabilities.interactions.placeable = false;
        registry.register(unplaceable).unwrap();

        let mut translucent = BlockStateDefinition::full_cube("test:glass").unwrap();
        translucent.capabilities.render_class = RenderClass::Translucent;
        registry.register(translucent).unwrap();

        let entries = vec![
            catalogue_entry("test:stone", MappingStatus::Available),
            catalogue_entry("test:local_only", MappingStatus::LocalOnly),
            catalogue_entry("test:unresolved", MappingStatus::Unresolved),
            catalogue_entry("test:unplaceable", MappingStatus::Available),
            catalogue_entry("test:glass", MappingStatus::Available),
        ];

        let slots = build_voxel_hotbar_slots(&entries, &registry);

        assert_eq!(slots.len(), 4);
        assert_eq!(
            slots.iter().map(|state| state.block_id.to_string()).collect::<Vec<_>>(),
            [
                "test:stone",
                "test:local_only",
                "test:unresolved",
                "test:glass",
            ]
        );
    }

    #[test]
    fn hotbar_paginates_every_placeable_identity_without_status_or_render_filters() {
        let mut registry = BlockStateRegistry::new();
        let mut entries = Vec::new();
        for index in 0..(VOXEL_HOTBAR_SLOT_COUNT + 3) {
            let block_id = format!("test:block_{index:02}");
            registry
                .register(BlockStateDefinition::full_cube(&block_id).unwrap())
                .unwrap();
            let status = match index % 4 {
                0 => MappingStatus::Available,
                1 => MappingStatus::Unresolved,
                2 => MappingStatus::Incompatible,
                _ => MappingStatus::Unsupported,
            };
            entries.push(catalogue_entry(&block_id, status));
        }

        let mut hotbar = VoxelHotbar {
            slots: build_voxel_hotbar_slots(&entries, &registry),
            selected_slot: 0,
            page: 0,
        };

        assert_eq!(hotbar.slots.len(), VOXEL_HOTBAR_SLOT_COUNT + 3);
        assert_eq!(hotbar.visible_slots().len(), VOXEL_HOTBAR_SLOT_COUNT);
        assert_eq!(hotbar.visible_slots()[0].block_id.to_string(), "test:block_00");
        assert!(hotbar.next_page());
        assert_eq!(hotbar.visible_slots().len(), 3);
        assert_eq!(hotbar.selected_state().unwrap().block_id.to_string(), "test:block_09");
        assert!(hotbar.select_slot(2));
        assert_eq!(hotbar.selected_state().unwrap().block_id.to_string(), "test:block_11");
        assert!(!hotbar.next_page());
        assert!(hotbar.previous_page());
        assert_eq!(hotbar.selected_state().unwrap().block_id.to_string(), "test:block_00");
    }

    #[test]
    fn hotbar_rejects_out_of_range_selection_without_changing_current_slot() {
        let mut hotbar = VoxelHotbar {
            slots: vec![
                crate::voxel::BlockStateKey::simple("test:stone").unwrap(),
                crate::voxel::BlockStateKey::simple("test:dirt").unwrap(),
            ],
            selected_slot: 0,
            page: 0,
        };

        assert!(hotbar.select_slot(1));
        assert_eq!(hotbar.selected_slot, 1);
        assert!(!hotbar.select_slot(2));
        assert_eq!(hotbar.selected_slot, 1);
    }
}

#[cfg(test)]
mod voxel_generation_snapshot_tests {
    use std::{collections::BTreeSet, sync::Arc};

    use super::{
        TerrainStreamingState, TerrainVoxelOwnerRuntime, VOXEL_GENERATION_MAX_STALE_RETRIES,
        capture_voxel_generation_boundary_overrides, capture_voxel_generation_snapshot_identity,
        merge_voxel_generation_boundary_overrides, record_stale_voxel_generation,
        voxel_generation_snapshot_is_current,
    };
    use crate::voxel::{
        BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry,
        CollisionShapeTable, DimensionBounds, VoxelChunk, VoxelChunkRegion, VoxelEditLedger,
        VoxelWorldOwner,
    };

    #[test]
    fn stale_generation_retries_are_bounded_and_terminal_regions_stay_uninstalled() {
        let mut state = TerrainStreamingState::default();
        let coord = [-3, 2];

        for attempt in 1..=VOXEL_GENERATION_MAX_STALE_RETRIES {
            record_stale_voxel_generation(&mut state, coord, format!("stale snapshot {attempt}"));
            assert_eq!(
                state.generation_retry.get(&coord).unwrap().attempts,
                attempt
            );
            assert!(
                state.generation_retry.get(&coord).unwrap().retry_after > std::time::Instant::now()
            );
            assert_eq!(
                state.failed.contains(&coord),
                attempt == VOXEL_GENERATION_MAX_STALE_RETRIES
            );
        }
        assert!(
            state.failed.contains(&coord),
            "the retry limit must leave the initial region uninstalled until a world reset"
        );
    }

    #[test]
    fn live_cardinal_overrides_replace_generated_halo_without_dropping_unloaded_fallbacks() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("test:dirt").unwrap())
            .unwrap();
        registry
            .register(BlockStateDefinition::full_cube("test:stone").unwrap())
            .unwrap();

        let dirt = BlockStateKey::simple("test:dirt").unwrap();
        let stone = BlockStateKey::simple("test:stone").unwrap();
        let mut east_generated = VoxelChunk::new([0, 0], bounds).unwrap();
        east_generated
            .set_block_state_registered(
                BlockPosition { x: 0, y: -64, z: 0 },
                dirt.clone(),
                &registry,
            )
            .unwrap();
        let mut west_generated = VoxelChunk::new([-9, 0], bounds).unwrap();
        west_generated
            .set_block_state_registered(
                BlockPosition {
                    x: -144,
                    y: -64,
                    z: 0,
                },
                dirt.clone(),
                &registry,
            )
            .unwrap();

        let owned = (0..8)
            .flat_map(|z| (-8..0).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let generated_region = VoxelChunkRegion::new([-1, 0], [-8, 0], owned)
            .unwrap()
            .with_boundary_chunks([east_generated, west_generated])
            .unwrap();

        let mut live_east_owner = VoxelChunk::new([0, 0], bounds).unwrap();
        live_east_owner
            .set_block_state_registered(
                BlockPosition { x: 0, y: -64, z: 0 },
                stone.clone(),
                &registry,
            )
            .unwrap();
        let merged =
            merge_voxel_generation_boundary_overrides(generated_region, [live_east_owner]).unwrap();

        assert_eq!(merged.boundary_chunk_count(), 2);
        assert_eq!(
            merged
                .boundary_chunks()
                .find(|chunk| chunk.chunk_coord == [0, 0])
                .unwrap()
                .get_block_state(BlockPosition { x: 0, y: -64, z: 0 })
                .unwrap(),
            stone,
            "the loaded cardinal owner must supersede its generated fallback halo copy"
        );
        assert_eq!(
            merged
                .boundary_chunks()
                .find(|chunk| chunk.chunk_coord == [-9, 0])
                .unwrap()
                .get_block_state(BlockPosition {
                    x: -144,
                    y: -64,
                    z: 0
                })
                .unwrap(),
            dirt,
            "unloaded cardinal regions retain their generated/ledger-replayed fallback halo"
        );
    }

    #[test]
    fn generation_identity_covers_owned_and_cardinal_chunks_without_diagonals() {
        let owners = TerrainVoxelOwnerRuntime::default();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let identity =
            capture_voxel_generation_snapshot_identity("world", 3, [-1, -1], bounds, 7, &owners)
                .unwrap();

        assert_eq!(identity.source_chunk_origin, [-8, -8]);
        assert_eq!(identity.owner_chunks.len(), 96);
        assert!(
            identity
                .owner_chunks
                .iter()
                .any(|chunk| chunk.source_chunk_coord == [-9, -8])
        );
        assert!(
            identity
                .owner_chunks
                .iter()
                .any(|chunk| chunk.source_chunk_coord == [0, -8])
        );
        assert!(
            identity
                .owner_chunks
                .iter()
                .any(|chunk| chunk.source_chunk_coord == [-8, -9])
        );
        assert!(
            identity
                .owner_chunks
                .iter()
                .any(|chunk| chunk.source_chunk_coord == [-1, 0])
        );
        assert!(
            identity
                .owner_chunks
                .iter()
                .all(|chunk| chunk.source_chunk_coord != [-9, -9]),
            "diagonal chunks must not become culling dependencies"
        );
        assert_eq!(
            identity
                .owner_chunks
                .iter()
                .find(|chunk| chunk.source_chunk_coord == [-9, -8])
                .unwrap()
                .owner_region_origin,
            [-16, -8],
            "negative cardinal owners must use Euclidean region alignment"
        );
    }

    #[test]
    fn world_overlay_revision_invalidates_a_completed_generation_snapshot() {
        let owners = TerrainVoxelOwnerRuntime::default();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut ledger = VoxelEditLedger::default();
        let captured = capture_voxel_generation_snapshot_identity(
            "world",
            1,
            [0, 0],
            bounds,
            ledger.revision_for_world("world"),
            &owners,
        )
        .unwrap();

        assert!(
            voxel_generation_snapshot_is_current(&captured, "world", 1, &ledger, &owners).unwrap()
        );
        ledger
            .record(
                "world",
                BlockPosition {
                    x: -1,
                    y: -64,
                    z: 0,
                },
                BlockStateKey::air(),
            )
            .unwrap();
        assert!(
            !voxel_generation_snapshot_is_current(&captured, "world", 1, &ledger, &owners).unwrap(),
            "an explicit AIR edit at a negative coordinate must stale the target/cardinal snapshot"
        );
    }

    #[test]
    fn changed_cardinal_owner_chunk_invalidates_generation_snapshot_even_without_ledger_change() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("test:stone").unwrap())
            .unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = Arc::new(
            VoxelWorldOwner::new_with_edit_ledger_revision(
                "world",
                1,
                region,
                registry.clone(),
                shape_table,
                BTreeSet::new(),
                BlockPosition { x: 0, y: -64, z: 0 },
                0,
            )
            .unwrap(),
        );
        let mut owners = TerrainVoxelOwnerRuntime::default();
        owners.by_region.insert([0, 0], owner.clone());

        // Region [-1, 0] depends on source chunk [0, 0] as its east cardinal halo.
        let captured =
            capture_voxel_generation_snapshot_identity("world", 1, [-1, 0], bounds, 0, &owners)
                .unwrap();
        let epoch = owner.read_epoch().unwrap();
        let mut changed = epoch.region().source_chunk([0, 0]).unwrap().clone();
        changed
            .set_block_state_registered(
                BlockPosition { x: 0, y: -64, z: 0 },
                BlockStateKey::simple("test:stone").unwrap(),
                &registry,
            )
            .unwrap();
        owner
            .publish_chunk(changed, epoch.world_revision())
            .unwrap();

        let boundary_overrides =
            capture_voxel_generation_boundary_overrides("world", 1, [-1, 0], bounds, &owners)
                .unwrap();
        assert_eq!(boundary_overrides.len(), 8);
        assert!(
            boundary_overrides.iter().any(|chunk| {
                chunk.chunk_coord == [0, 0]
                    && chunk
                        .get_block_state(BlockPosition { x: 0, y: -64, z: 0 })
                        .unwrap()
                        == BlockStateKey::simple("test:stone").unwrap()
            }),
            "initial meshing must use the loaded cardinal owner's current chunk as halo context"
        );

        let current =
            capture_voxel_generation_snapshot_identity("world", 1, [-1, 0], bounds, 0, &owners)
                .unwrap();
        assert_ne!(
            captured, current,
            "a cardinal owner-chunk content revision must stale a pending initial region build"
        );
    }
}
