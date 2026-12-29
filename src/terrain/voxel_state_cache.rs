use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use bevy::math::DVec3;

use crate::voxel::{
    BlockFace, BlockModelSelection, BlockModelTransform, BlockPosition, BlockStateDefinition,
    BlockStateKey, BlockStateRegistry, CollisionShape, DimensionBounds, SECTION_EDGE,
    SOURCE_CHUNK_EDGE, VoxelChunk, VoxelChunkRegion, VoxelSection,
};

/// Stable source-region layout shared by every source-chunk product in one terrain tile.
/// The dimensions are explicit rather than inferred from the target coordinate: they bind the
/// 8x8 source-chunk grid, each 16x16 X/Z chunk footprint, the 128x128 region footprint and the
/// vertical dimension used for section clipping and collision generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VoxelSourceRegionLayoutIdentity {
    pub terrain_coord: [i64; 2],
    pub source_chunk_origin: [i64; 2],
    pub source_chunk_grid_dimensions: [u8; 2],
    pub source_chunk_block_dimensions: [u8; 2],
    pub source_region_block_dimensions: [u16; 2],
    pub dimension_bounds: DimensionBounds,
    pub owned_chunk_count: usize,
}

/// Exact source-region layout plus the complete owned-chunk revision fingerprint for validating
/// a captured immutable builder snapshot. This broad fingerprint is deliberately transient: it
/// must not be copied into every installed source-chunk identity or a one-block edit would force
/// all 64 products in a region to rebuild.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VoxelSourceRegionIdentity {
    pub terrain_coord: [i64; 2],
    pub source_chunk_origin: [i64; 2],
    pub source_chunk_grid_dimensions: [u8; 2],
    pub source_chunk_block_dimensions: [u8; 2],
    pub source_region_block_dimensions: [u16; 2],
    pub dimension_bounds: DimensionBounds,
    pub owned_chunk_count: usize,
    pub owned_chunk_content_fingerprint: u64,
}

impl VoxelSourceRegionIdentity {
    fn layout_identity(&self) -> VoxelSourceRegionLayoutIdentity {
        VoxelSourceRegionLayoutIdentity {
            terrain_coord: self.terrain_coord,
            source_chunk_origin: self.source_chunk_origin,
            source_chunk_grid_dimensions: self.source_chunk_grid_dimensions,
            source_chunk_block_dimensions: self.source_chunk_block_dimensions,
            source_region_block_dimensions: self.source_region_block_dimensions,
            dimension_bounds: self.dimension_bounds,
            owned_chunk_count: self.owned_chunk_count,
        }
    }
}

/// Immutable owner/build inputs captured from one published VoxelWorldEpoch.
///
/// The renderer and collider builders never consult the live owner. All revision fields,
/// registry data and source-region identity are read from the same immutable epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VoxelProductOwnerRevision {
    pub world_id: String,
    pub world_revision: u64,
    pub owner_epoch_sequence: u64,
    pub edit_ledger_revision: u64,
    pub shape_table_revision: u64,
    pub registry_fingerprint: u64,
    /// Absolute render origin encoded as f64 bits; origin rebases invalidate relative products.
    pub terrain_origin_absolute_bits: [u64; 3],
    /// Owner-known unloaded coordinates stay explicit even when old chunk bytes remain cached.
    pub unloaded_chunk_coords: Arc<BTreeSet<[i64; 2]>>,
    pub source_region: VoxelSourceRegionIdentity,
}

/// Geometry-relevant owner provenance stored with each installed source-chunk product.
/// Monotonic owner/overlay cursors and whole-region revision fingerprints remain in the build
/// snapshot, not this per-chunk key: local chunk+halo revisions already identify geometry input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VoxelProductGeometryOwnerIdentity {
    pub world_id: String,
    pub world_revision: u64,
    pub shape_table_revision: u64,
    pub registry_fingerprint: u64,
    pub terrain_origin_absolute_bits: [u64; 3],
    pub source_region: VoxelSourceRegionLayoutIdentity,
}

impl From<&VoxelProductOwnerRevision> for VoxelProductGeometryOwnerIdentity {
    fn from(owner: &VoxelProductOwnerRevision) -> Self {
        Self {
            world_id: owner.world_id.clone(),
            world_revision: owner.world_revision,
            shape_table_revision: owner.shape_table_revision,
            registry_fingerprint: owner.registry_fingerprint,
            terrain_origin_absolute_bits: owner.terrain_origin_absolute_bits,
            source_region: owner.source_region.layout_identity(),
        }
    }
}

/// The exact source of a cardinal dependency. Unavailable also covers an owner-marked
/// unloaded coordinate whose old chunk bytes remain in the immutable region snapshot; it is
/// never interpreted as a valid neighbor or as proof that the neighbor is air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VoxelNeighborChunkSource {
    Owned,
    ReadOnlyHalo,
    Unavailable,
}

/// Revision, content fingerprint and provenance of one cardinal neighbor used for
/// exposed-face decisions. The fingerprint protects against an owner replacing chunk bytes
/// without changing a locally scoped revision counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VoxelNeighborChunkRevision {
    pub chunk_coord: [i64; 2],
    pub chunk_revision: Option<u64>,
    pub chunk_content_fingerprint: Option<u64>,
    pub source: VoxelNeighborChunkSource,
}

/// Complete geometry identity of one source-chunk's render/collision products.
///
/// Owner/overlay monotonic cursors and the whole-region revision fingerprint validate the
/// immutable build snapshot before and after work, but are not geometry dependencies of every
/// source chunk. Installed products instead carry stable world/registry/shape/origin/layout
/// provenance plus the target and four cardinal chunk revisions/content fingerprints.
/// Cardinal dependencies are ordered West, East, North, South; a local edit therefore
/// invalidates only its source and the four source chunks whose face culling/collider coverage
/// can observe it. Content fingerprints also distinguish replacement chunks that reuse a local
/// revision counter but contain different block states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VoxelChunkProductIdentity {
    pub owner: Option<VoxelProductGeometryOwnerIdentity>,
    pub source_region: VoxelSourceRegionLayoutIdentity,
    pub source_chunk_coord: [i64; 2],
    pub source_chunk_revision: u64,
    pub source_chunk_content_fingerprint: u64,
    pub cardinal_neighbors: [VoxelNeighborChunkRevision; 4],
}

/// Captures only global geometry provenance for a cheap current-readiness scan. Chunk content,
/// revisions and the full strict owner snapshot are validated by the product scheduler; this key
/// lets the region-ready predicate check whether already accepted products share the same world,
/// registry, shape table, layout and render frame without rehashing every chunk after each install.
pub(super) fn voxel_product_geometry_owner_identity(
    epoch: &crate::voxel::VoxelWorldEpoch,
    terrain_origin_absolute: DVec3,
) -> Result<VoxelProductGeometryOwnerIdentity, String> {
    if !terrain_origin_absolute.is_finite() {
        return Err("voxel product terrain origin must be finite".to_owned());
    }
    if epoch.world_id().trim().is_empty() {
        return Err("voxel product owner epoch has an empty world identity".to_owned());
    }
    Ok(VoxelProductGeometryOwnerIdentity {
        world_id: epoch.world_id().to_owned(),
        world_revision: epoch.world_revision(),
        shape_table_revision: epoch.shape_table_revision(),
        registry_fingerprint: voxel_registry_fingerprint(epoch.registry())?,
        terrain_origin_absolute_bits: [
            terrain_origin_absolute.x.to_bits(),
            terrain_origin_absolute.y.to_bits(),
            terrain_origin_absolute.z.to_bits(),
        ],
        source_region: voxel_source_region_layout_identity(epoch.region())?,
    })
}

/// Captures all owner/build inputs from one immutable epoch plus its absolute render frame.
pub(super) fn voxel_product_owner_revision(
    epoch: &crate::voxel::VoxelWorldEpoch,
    terrain_origin_absolute: DVec3,
) -> Result<VoxelProductOwnerRevision, String> {
    if !terrain_origin_absolute.is_finite() {
        return Err("voxel product terrain origin must be finite".to_owned());
    }
    if epoch.world_id().trim().is_empty() {
        return Err("voxel product owner epoch has an empty world identity".to_owned());
    }
    Ok(VoxelProductOwnerRevision {
        world_id: epoch.world_id().to_owned(),
        world_revision: epoch.world_revision(),
        owner_epoch_sequence: epoch.owner_epoch_sequence(),
        edit_ledger_revision: epoch.edit_ledger_revision(),
        shape_table_revision: epoch.shape_table_revision(),
        registry_fingerprint: voxel_registry_fingerprint(epoch.registry())?,
        terrain_origin_absolute_bits: [
            terrain_origin_absolute.x.to_bits(),
            terrain_origin_absolute.y.to_bits(),
            terrain_origin_absolute.z.to_bits(),
        ],
        unloaded_chunk_coords: Arc::new(epoch.unloaded_chunks().clone()),
        source_region: voxel_source_region_identity(epoch.region())?,
    })
}

fn fingerprint_bytes(mut fingerprint: u64, bytes: impl IntoIterator<Item = u8>) -> u64 {
    for byte in bytes {
        fingerprint ^= u64::from(byte);
        fingerprint = fingerprint.wrapping_mul(0x0000_0100_0000_01b3);
    }
    fingerprint
}

/// Deterministic fingerprint of all serialized chunk bytes. VoxelChunk serializes its
/// canonical section/palette contents in stable order, so this detects same-revision content
/// replacement as well as ordinary revision increments.
pub(super) fn voxel_chunk_content_fingerprint(chunk: &VoxelChunk) -> Result<u64, String> {
    let encoded = serde_json::to_vec(chunk).map_err(|error| {
        format!(
            "could not fingerprint voxel chunk {:?}: {error}",
            chunk.chunk_coord
        )
    })?;
    let fingerprint = fingerprint_bytes(
        0xcbf2_9ce4_8422_2325_u64,
        (encoded.len() as u64).to_le_bytes(),
    );
    Ok(fingerprint_bytes(fingerprint, encoded))
}

fn voxel_registry_fingerprint(registry: &BlockStateRegistry) -> Result<u64, String> {
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    for definition in registry.definitions() {
        let encoded = serde_json::to_vec(definition)
            .map_err(|error| format!("could not fingerprint voxel product registry: {error}"))?;
        fingerprint = fingerprint_bytes(fingerprint, (encoded.len() as u64).to_le_bytes());
        fingerprint = fingerprint_bytes(fingerprint, encoded);
    }
    Ok(fingerprint)
}

fn voxel_source_region_layout_identity(
    region: &VoxelChunkRegion,
) -> Result<VoxelSourceRegionLayoutIdentity, String> {
    region.validate()?;
    voxel_source_region_layout_identity_unchecked(region)
}

/// Fast layout projection for a snapshot that has already passed owner/region validation. This
/// reads only the region frame and count; it does not rescan or serialize all owned chunks.
fn voxel_source_region_layout_identity_unchecked(
    region: &VoxelChunkRegion,
) -> Result<VoxelSourceRegionLayoutIdentity, String> {
    let chunk_grid_edge = crate::voxel::SOURCE_CHUNKS_PER_TERRAIN_REGION;
    let block_chunk_edge = SOURCE_CHUNK_EDGE;
    let region_block_edge = chunk_grid_edge
        .checked_mul(block_chunk_edge)
        .ok_or_else(|| "voxel product region dimensions overflow".to_owned())?;
    Ok(VoxelSourceRegionLayoutIdentity {
        terrain_coord: region.terrain_coord,
        source_chunk_origin: region.source_chunk_origin,
        source_chunk_grid_dimensions: [chunk_grid_edge as u8; 2],
        source_chunk_block_dimensions: [block_chunk_edge as u8; 2],
        source_region_block_dimensions: [region_block_edge as u16; 2],
        dimension_bounds: region.dimension_bounds,
        owned_chunk_count: region.source_chunk_count(),
    })
}

fn voxel_source_region_identity(
    region: &VoxelChunkRegion,
) -> Result<VoxelSourceRegionIdentity, String> {
    let layout = voxel_source_region_layout_identity(region)?;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    for chunk in region.source_chunks() {
        fingerprint = fingerprint_bytes(fingerprint, chunk.chunk_coord[0].to_le_bytes());
        fingerprint = fingerprint_bytes(fingerprint, chunk.chunk_coord[1].to_le_bytes());
        fingerprint = fingerprint_bytes(fingerprint, chunk.chunk_revision().to_le_bytes());
        fingerprint = fingerprint_bytes(
            fingerprint,
            voxel_chunk_content_fingerprint(chunk)?.to_le_bytes(),
        );
    }
    Ok(VoxelSourceRegionIdentity {
        terrain_coord: layout.terrain_coord,
        source_chunk_origin: layout.source_chunk_origin,
        source_chunk_grid_dimensions: layout.source_chunk_grid_dimensions,
        source_chunk_block_dimensions: layout.source_chunk_block_dimensions,
        source_region_block_dimensions: layout.source_region_block_dimensions,
        dimension_bounds: layout.dimension_bounds,
        owned_chunk_count: layout.owned_chunk_count,
        owned_chunk_content_fingerprint: fingerprint,
    })
}

/// Rejects owner inputs captured from a different registry, region snapshot or render frame.
pub(super) fn validate_voxel_product_owner_revision(
    owner: &VoxelProductOwnerRevision,
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
) -> Result<(), String> {
    if !terrain_origin_absolute.is_finite() {
        return Err("voxel product terrain origin must be finite".to_owned());
    }
    let expected_origin = [
        terrain_origin_absolute.x.to_bits(),
        terrain_origin_absolute.y.to_bits(),
        terrain_origin_absolute.z.to_bits(),
    ];
    if owner.terrain_origin_absolute_bits != expected_origin {
        return Err("voxel product origin differs from the captured owner revision".to_owned());
    }
    if owner.registry_fingerprint != voxel_registry_fingerprint(registry)? {
        return Err("voxel product registry differs from the captured owner revision".to_owned());
    }
    if owner.source_region != voxel_source_region_identity(region)? {
        return Err(
            "voxel product region or owned source-chunk revisions differ from the captured owner epoch"
                .to_owned(),
        );
    }
    Ok(())
}

/// Computes product identities from one immutable region snapshot. This includes absent
/// neighbor dependencies so a later halo arrival cannot be mistaken for the same product.
pub(super) fn build_voxel_product_identities(
    region: &VoxelChunkRegion,
    target_chunk: Option<[i64; 2]>,
    owner: Option<&VoxelProductOwnerRevision>,
) -> Result<BTreeMap<[i64; 2], VoxelChunkProductIdentity>, String> {
    let strict_source_region = voxel_source_region_identity(region)?;
    if owner.is_some_and(|owner| owner.source_region != strict_source_region) {
        return Err(
            "voxel product identities do not match the owner epoch source-region snapshot"
                .to_owned(),
        );
    }
    build_voxel_product_identities_from_layout(
        region,
        target_chunk,
        owner,
        strict_source_region.layout_identity(),
    )
}

/// Fast product identity derivation for a region whose complete source-chunk contents were
/// already validated once against this owner revision in the current immutable snapshot pass.
/// Only the stable layout is checked here; target/cardinal content fingerprints are then
/// computed locally without reserializing all 64 owned chunks per target.
pub(super) fn build_voxel_product_identities_for_validated_owner_revision(
    region: &VoxelChunkRegion,
    target_chunk: Option<[i64; 2]>,
    owner: &VoxelProductOwnerRevision,
) -> Result<BTreeMap<[i64; 2], VoxelChunkProductIdentity>, String> {
    let layout = voxel_source_region_layout_identity_unchecked(region)?;
    if owner.source_region.layout_identity() != layout {
        return Err(
            "validated voxel product owner revision has a different source-region layout"
                .to_owned(),
        );
    }
    build_voxel_product_identities_from_layout(region, target_chunk, Some(owner), layout)
}

fn build_voxel_product_identities_from_layout(
    region: &VoxelChunkRegion,
    target_chunk: Option<[i64; 2]>,
    owner: Option<&VoxelProductOwnerRevision>,
    source_region: VoxelSourceRegionLayoutIdentity,
) -> Result<BTreeMap<[i64; 2], VoxelChunkProductIdentity>, String> {
    const OFFSETS: [(i64, i64); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    let mut identities = BTreeMap::new();

    for chunk in region.source_chunks() {
        let coord = chunk.chunk_coord;
        if target_chunk.is_some_and(|target| target != coord) {
            continue;
        }
        if owner.is_some_and(|owner| owner.unloaded_chunk_coords.contains(&coord)) {
            if target_chunk == Some(coord) {
                return Err(format!(
                    "requested voxel product source chunk {coord:?} is unloaded in the captured owner epoch"
                ));
            }
            continue;
        }
        let mut neighbors = [VoxelNeighborChunkRevision {
            chunk_coord: [0, 0],
            chunk_revision: None,
            chunk_content_fingerprint: None,
            source: VoxelNeighborChunkSource::Unavailable,
        }; 4];
        for (index, (dx, dz)) in OFFSETS.into_iter().enumerate() {
            let neighbor_coord = [
                coord[0]
                    .checked_add(dx)
                    .ok_or_else(|| "voxel product neighbor X coordinate overflows".to_owned())?,
                coord[1]
                    .checked_add(dz)
                    .ok_or_else(|| "voxel product neighbor Z coordinate overflows".to_owned())?,
            ];
            let owner_marks_unloaded =
                owner.is_some_and(|owner| owner.unloaded_chunk_coords.contains(&neighbor_coord));
            let owned = (!owner_marks_unloaded)
                .then(|| region.source_chunk(neighbor_coord))
                .flatten();
            let halo = if owned.is_none() && !owner_marks_unloaded {
                region
                    .boundary_chunks()
                    .find(|candidate| candidate.chunk_coord == neighbor_coord)
            } else {
                None
            };
            let neighbor = owned.or(halo);
            neighbors[index] = VoxelNeighborChunkRevision {
                chunk_coord: neighbor_coord,
                chunk_revision: neighbor.map(VoxelChunk::chunk_revision),
                chunk_content_fingerprint: neighbor
                    .map(voxel_chunk_content_fingerprint)
                    .transpose()?,
                source: if owner_marks_unloaded {
                    VoxelNeighborChunkSource::Unavailable
                } else if owned.is_some() {
                    VoxelNeighborChunkSource::Owned
                } else if halo.is_some() {
                    VoxelNeighborChunkSource::ReadOnlyHalo
                } else {
                    VoxelNeighborChunkSource::Unavailable
                },
            };
        }
        let identity = VoxelChunkProductIdentity {
            owner: owner.map(VoxelProductGeometryOwnerIdentity::from),
            source_region: source_region.clone(),
            source_chunk_coord: coord,
            source_chunk_revision: chunk.chunk_revision(),
            source_chunk_content_fingerprint: voxel_chunk_content_fingerprint(chunk)?,
            cardinal_neighbors: neighbors,
        };
        if identities.insert(coord, identity).is_some() {
            return Err(format!(
                "duplicate voxel product identity for source chunk {coord:?}"
            ));
        }
    }

    Ok(identities)
}

/// Revalidates one completed chunk product against the exact immutable epoch and build-region
/// snapshot that the production terrain installer is about to publish.
///
/// The terrain installer retains the captured VoxelChunkProductIdentity with the source chunk's
/// render/collider pair and calls this against a freshly assembled current owner/halo snapshot
/// immediately before replacement. False means the target is no longer loaded or the freshly
/// derived identity differs. Err means the supplied registry, build region or coordinate frame
/// cannot be validated against the epoch.
pub(super) fn voxel_chunk_product_identity_matches_owner_revision(
    captured: &VoxelChunkProductIdentity,
    current_owner: &VoxelProductOwnerRevision,
    build_region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
) -> Result<bool, String> {
    validate_voxel_product_owner_revision(
        current_owner,
        build_region,
        registry,
        terrain_origin_absolute,
    )?;
    let current = build_voxel_product_identities(
        build_region,
        Some(captured.source_chunk_coord),
        Some(current_owner),
    )?;
    Ok(current
        .get(&captured.source_chunk_coord)
        .is_some_and(|identity| identity == captured))
}

pub(super) fn voxel_chunk_product_identity_matches_epoch(
    captured: &VoxelChunkProductIdentity,
    epoch: &crate::voxel::VoxelWorldEpoch,
    build_region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
) -> Result<bool, String> {
    if !epoch.is_chunk_loaded(captured.source_chunk_coord) {
        return Ok(false);
    }
    let current_owner = voxel_product_owner_revision(epoch, terrain_origin_absolute)?;
    voxel_chunk_product_identity_matches_owner_revision(
        captured,
        &current_owner,
        build_region,
        registry,
        terrain_origin_absolute,
    )
}

/// Registry resolution performed once per distinct palette state, not once per voxel.
pub(super) struct CachedVoxelState<'a> {
    pub canonical: BlockStateKey,
    pub definition: &'a BlockStateDefinition,
    /// The no-variant model is position-independent, so resolve it once per palette state.
    /// Weighted alternatives intentionally remain position-resolved by the Minecraft seed.
    pub static_model: Option<BlockModelSelection<'a>>,
}

impl<'a> CachedVoxelState<'a> {
    fn new(canonical: BlockStateKey, definition: &'a BlockStateDefinition) -> Self {
        let static_model =
            definition
                .capabilities
                .model_variants
                .is_empty()
                .then_some(BlockModelSelection {
                    model: &definition.capabilities.model,
                    transform: BlockModelTransform::default(),
                    variant_index: None,
                });
        Self {
            canonical,
            definition,
            static_model,
        }
    }
}

pub(super) fn build_region_state_cache<'a>(
    region: &VoxelChunkRegion,
    registry: &'a BlockStateRegistry,
) -> Result<HashMap<BlockStateKey, CachedVoxelState<'a>>, String> {
    let mut cache = HashMap::new();
    let air = BlockStateKey::air();
    let canonical_air = registry.canonicalize(&air)?;
    let air_definition = registry
        .definition(&canonical_air.block_id)
        .ok_or_else(|| "canonical air state has no registered definition".to_owned())?;
    cache.insert(
        air.clone(),
        CachedVoxelState::new(canonical_air, air_definition),
    );

    for chunk in region.source_chunks().chain(region.boundary_chunks()) {
        for section in chunk.sections().values() {
            for state in section.palette() {
                if cache.contains_key(state) {
                    continue;
                }
                let canonical = registry.canonicalize(state)?;
                let definition = registry.definition(&canonical.block_id).ok_or_else(|| {
                    format!(
                        "canonical voxel state '{}' has no registered definition",
                        canonical.block_id
                    )
                })?;
                cache.insert(state.clone(), CachedVoxelState::new(canonical, definition));
            }
        }
    }
    Ok(cache)
}

/// Reads a face neighbour without a region/chunk/section map lookup for the common
/// same-section case. Negative coordinates are resolved with Euclidean division.
pub(super) fn face_neighbor_state_at_index<'a>(
    region: &'a VoxelChunkRegion,
    chunk: &'a VoxelChunk,
    section: &'a VoxelSection,
    section_y: i32,
    position: BlockPosition,
    index: usize,
    face: BlockFace,
    unavailable_chunk_coords: Option<&BTreeSet<[i64; 2]>>,
) -> Result<Option<&'a BlockStateKey>, String> {
    let local_x = index % 16;
    let local_z = (index / 16) % 16;
    let local_y = index / 256;
    let local_neighbor = match face {
        BlockFace::Down if local_y > 0 => Some(index - 256),
        BlockFace::Up if local_y < 15 => Some(index + 256),
        BlockFace::North if local_z > 0 => Some(index - 16),
        BlockFace::South if local_z < 15 => Some(index + 16),
        BlockFace::West if local_x > 0 => Some(index - 1),
        BlockFace::East if local_x < 15 => Some(index + 1),
        _ => None,
    };

    if let Some(neighbor_index) = local_neighbor {
        let neighbor_y = match face {
            BlockFace::Down => position.y.checked_sub(1),
            BlockFace::Up => position.y.checked_add(1),
            _ => Some(position.y),
        }
        .ok_or_else(|| "voxel neighbor Y coordinate overflows".to_owned())?;
        if !region.dimension_bounds.contains(neighbor_y) {
            return Ok(None);
        }
        return section
            .get(neighbor_index)
            .map(Some)
            .ok_or_else(|| format!("voxel neighbor section cell {neighbor_index} is absent"));
    }

    let neighbour_chunk_coord = match face {
        BlockFace::North => Some([
            chunk.chunk_coord[0],
            chunk.chunk_coord[1]
                .checked_sub(1)
                .ok_or_else(|| "voxel neighbour chunk Z coordinate overflows".to_owned())?,
        ]),
        BlockFace::South => Some([
            chunk.chunk_coord[0],
            chunk.chunk_coord[1]
                .checked_add(1)
                .ok_or_else(|| "voxel neighbour chunk Z coordinate overflows".to_owned())?,
        ]),
        BlockFace::West => Some([
            chunk.chunk_coord[0]
                .checked_sub(1)
                .ok_or_else(|| "voxel neighbour chunk X coordinate overflows".to_owned())?,
            chunk.chunk_coord[1],
        ]),
        BlockFace::East => Some([
            chunk.chunk_coord[0]
                .checked_add(1)
                .ok_or_else(|| "voxel neighbour chunk X coordinate overflows".to_owned())?,
            chunk.chunk_coord[1],
        ]),
        BlockFace::Down | BlockFace::Up => None,
    };
    if neighbour_chunk_coord.is_some_and(|coord| {
        unavailable_chunk_coords.is_some_and(|unavailable| unavailable.contains(&coord))
    }) {
        return Ok(None);
    }
    face_neighbor_state(region, chunk, section, section_y, position, face)
}

pub(super) fn face_neighbor_state<'a>(
    region: &'a VoxelChunkRegion,
    chunk: &'a VoxelChunk,
    section: &'a VoxelSection,
    section_y: i32,
    position: BlockPosition,
    face: BlockFace,
) -> Result<Option<&'a BlockStateKey>, String> {
    let (dx, dy, dz) = match face {
        BlockFace::Down => (0_i64, -1_i32, 0_i64),
        BlockFace::Up => (0, 1, 0),
        BlockFace::North => (0, 0, -1),
        BlockFace::South => (0, 0, 1),
        BlockFace::West => (-1, 0, 0),
        BlockFace::East => (1, 0, 0),
    };
    let neighbor = BlockPosition {
        x: position
            .x
            .checked_add(dx)
            .ok_or_else(|| "voxel neighbor X coordinate overflows".to_owned())?,
        y: position
            .y
            .checked_add(dy)
            .ok_or_else(|| "voxel neighbor Y coordinate overflows".to_owned())?,
        z: position
            .z
            .checked_add(dz)
            .ok_or_else(|| "voxel neighbor Z coordinate overflows".to_owned())?,
    };
    if !region.dimension_bounds.contains(neighbor.y) {
        return Ok(None);
    }

    let neighbor_chunk = [
        neighbor.x.div_euclid(SOURCE_CHUNK_EDGE),
        neighbor.z.div_euclid(SOURCE_CHUNK_EDGE),
    ];
    if neighbor_chunk == chunk.chunk_coord {
        let neighbor_section_y = neighbor.y.div_euclid(SECTION_EDGE);
        if neighbor_section_y == section_y {
            let local_x = neighbor.x.rem_euclid(SOURCE_CHUNK_EDGE) as usize;
            let local_y = neighbor.y.rem_euclid(SECTION_EDGE) as usize;
            let local_z = neighbor.z.rem_euclid(SOURCE_CHUNK_EDGE) as usize;
            let index = local_y * 256 + local_z * 16 + local_x;
            return section
                .get(index)
                .map(Some)
                .ok_or_else(|| format!("voxel neighbor section cell {index} is absent"));
        }
        return chunk
            .get_block_state_ref(neighbor)
            .map_err(|error| error.to_string());
    }

    region
        .get_block_state_ref(neighbor)
        .map_err(|error| error.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VoxelSpawnColumn {
    pub block_x: i64,
    pub block_z: i64,
    pub top_solid_y: i32,
}

/// Finds the highest occupied, full-cube collision voxel in every owned X/Z column.
/// A non-collidable occupied block at the column top deliberately disqualifies that column.
pub(super) fn build_voxel_spawn_columns(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
) -> Result<Vec<VoxelSpawnColumn>, String> {
    build_voxel_spawn_columns_for_chunk(region, registry, None)
}

pub(super) fn build_voxel_spawn_columns_for_chunk(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    target_chunk: Option<[i64; 2]>,
) -> Result<Vec<VoxelSpawnColumn>, String> {
    let state_cache = build_region_state_cache(region, registry)?;
    let mut result = Vec::new();

    for chunk in region.source_chunks() {
        if target_chunk.is_some_and(|target| target != chunk.chunk_coord) {
            continue;
        }
        let chunk_origin_x = chunk.chunk_coord[0]
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "voxel spawn-column X origin overflows".to_owned())?;
        let chunk_origin_z = chunk.chunk_coord[1]
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "voxel spawn-column Z origin overflows".to_owned())?;
        let mut resolved = [false; 16 * 16];
        let mut top_solid_y = [None; 16 * 16];

        for (&section_y, section) in chunk.sections().iter().rev() {
            if section.is_all_air() {
                continue;
            }
            let section_base_y = section_y
                .checked_mul(SECTION_EDGE)
                .ok_or_else(|| "voxel spawn-column section Y overflows".to_owned())?;

            for local_z in 0..16_usize {
                for local_x in 0..16_usize {
                    let column = local_z * 16 + local_x;
                    if resolved[column] {
                        continue;
                    }
                    for local_y in (0..16_usize).rev() {
                        let index = local_y * 256 + column;
                        let state = section
                            .get(index)
                            .ok_or_else(|| format!("voxel spawn-column cell {index} is absent"))?;
                        if state.is_air() {
                            continue;
                        }

                        resolved[column] = true;
                        let cached = state_cache.get(state).ok_or_else(|| {
                            format!(
                                "voxel spawn state '{}' is missing from the palette cache",
                                state.block_id
                            )
                        })?;
                        if matches!(
                            &cached.definition.capabilities.collision,
                            CollisionShape::FullCube
                        ) {
                            let y = section_base_y
                                .checked_add(local_y as i32)
                                .ok_or_else(|| "voxel spawn-column top Y overflows".to_owned())?;
                            if region.dimension_bounds.contains(y) {
                                top_solid_y[column] = Some(y);
                            }
                        }
                        break;
                    }
                }
            }

            if resolved.iter().all(|value| *value) {
                break;
            }
        }

        for (column, top_y) in top_solid_y.into_iter().enumerate() {
            let Some(top_solid_y) = top_y else {
                continue;
            };
            result.push(VoxelSpawnColumn {
                block_x: chunk_origin_x + (column % 16) as i64,
                block_z: chunk_origin_z + (column / 16) as i64,
                top_solid_y,
            });
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::build_voxel_spawn_columns;
    use crate::voxel::{
        BlockStateDefinition, BlockStateKey, BlockStateRegistry, DimensionBounds, NamespacedId,
        VoxelChunk, VoxelChunkRegion, VoxelSection,
    };

    fn registry() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:granite").unwrap())
            .unwrap();
        registry
    }

    fn region_with_optional_solid_chunk(
        terrain_coord: [i64; 2],
        source_chunk_origin: [i64; 2],
        bounds: DimensionBounds,
        solid_chunk: bool,
    ) -> VoxelChunkRegion {
        let granite =
            BlockStateKey::new(NamespacedId::parse("minecraft:granite").unwrap(), []).unwrap();
        let mut chunks = Vec::with_capacity(64);
        for z in 0..8_i64 {
            for x in 0..8_i64 {
                let coord = [source_chunk_origin[0] + x, source_chunk_origin[1] + z];
                let sections = if solid_chunk && x == 0 && z == 0 {
                    BTreeMap::from([(0, VoxelSection::uniform(granite.clone()).unwrap())])
                } else {
                    BTreeMap::new()
                };
                chunks.push(VoxelChunk::from_sections(coord, bounds, sections).unwrap());
            }
        }
        VoxelChunkRegion::new(terrain_coord, source_chunk_origin, chunks).unwrap()
    }

    #[test]
    fn spawn_columns_are_derived_from_canonical_owned_voxel_occupancy() {
        let bounds = DimensionBounds::new(-64, 192).unwrap();
        let region = region_with_optional_solid_chunk([0, 0], [0, 0], bounds, true);
        let columns = build_voxel_spawn_columns(&region, &registry()).unwrap();

        assert_eq!(region.source_chunk_count(), 64);
        assert_eq!(columns.len(), 16 * 16);
        assert!(columns.iter().all(|column| column.top_solid_y == 15));
        assert!(
            columns
                .iter()
                .any(|column| column.block_x == 0 && column.block_z == 0)
        );
        assert!(
            columns
                .iter()
                .any(|column| column.block_x == 15 && column.block_z == 15)
        );
    }

    #[test]
    fn empty_owned_voxel_region_produces_no_spawn_columns() {
        let bounds = DimensionBounds::new(-64, 192).unwrap();
        let region = region_with_optional_solid_chunk([0, 0], [0, 0], bounds, false);

        let columns = build_voxel_spawn_columns(&region, &registry()).unwrap();

        assert_eq!(region.source_chunk_count(), 64);
        assert!(columns.is_empty());
    }

    #[test]
    fn negative_region_spawn_columns_keep_signed_source_block_coordinates() {
        let bounds = DimensionBounds::new(-64, 192).unwrap();
        let region = region_with_optional_solid_chunk([-1, -1], [-8, -8], bounds, true);

        let columns = build_voxel_spawn_columns(&region, &registry()).unwrap();

        assert_eq!(columns.len(), 16 * 16);
        assert!(
            columns
                .iter()
                .any(|column| column.block_x == -128 && column.block_z == -128)
        );
        assert!(
            columns
                .iter()
                .any(|column| column.block_x == -113 && column.block_z == -113)
        );
        assert!(columns.iter().all(|column| column.top_solid_y == 15));
    }
}
