use std::collections::{BTreeMap, HashMap};

use avian3d::prelude::Collider;
use bevy::{
    asset::RenderAssetUsages,
    math::{DVec3, Quat, Vec3},
    mesh::{Indices, Mesh, PrimitiveTopology},
};

use crate::voxel::{
    BlockFace, BlockModelTransform, BlockPosition, BlockStateKey, BlockStateRegistry,
    CollisionShape, FaceCullingRule, FaceTextureMaps, FaceUvTransform, MappingStatus,
    MinecraftModelAssetCatalog, MinecraftBlockModelLibrary, MinecraftModelFace,
    ModelGeometry, NamespacedId, RenderClass, SourceBlockstateGeometryAdapter,
    SECTION_EDGE, SECTION_VOLUME, UnitBox, VoxelChunkRegion, minecraft_model_material_key,
};

use super::voxel_state_cache::{
    CachedVoxelState, VoxelChunkProductIdentity, VoxelProductOwnerRevision,
    build_region_state_cache, build_voxel_product_identities, face_neighbor_state_at_index,
    validate_voxel_product_owner_revision,
};

const PINNED_VANILLA_BLOCKSTATE_SOURCE: &str = "pinned_minecraft_1_19_2_block_index";

#[derive(Clone, Copy)]
struct SourceModelRenderContext<'a> {
    library: &'a MinecraftBlockModelLibrary,
    adapter: &'a SourceBlockstateGeometryAdapter,
    owner_material_key: &'a dyn Fn(&NamespacedId) -> Result<Option<String>, String>,
}

#[derive(Default)]
struct MeshBuffers {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    /// Custom Minecraft model textures are albedo-only. A stable geometric tangent basis avoids
    /// rejecting valid zero-thickness source quads whose UV derivative is undefined.
    tangents: Option<Vec<[f32; 4]>>,
}

fn stable_quad_tangent(points: [[f32; 3]; 4], normal: [f32; 3]) -> [f32; 4] {
    let normal = Vec3::from_array(normal).normalize_or_zero();
    let edge = Vec3::from_array(points[1]) - Vec3::from_array(points[0]);
    let projected = edge - normal * edge.dot(normal);
    let tangent = projected.try_normalize().unwrap_or_else(|| {
        let reference = if normal.x.abs() < 0.8 {
            Vec3::X
        } else {
            Vec3::Y
        };
        (reference - normal * reference.dot(normal))
            .try_normalize()
            .unwrap_or(Vec3::Z)
    });
    [tangent.x, tangent.y, tangent.z, 1.0]
}

impl MeshBuffers {
    fn push_quad(&mut self, points: [[f32; 3]; 4], normal: [f32; 3], uvs: [[f32; 2]; 4]) {
        let start = self.positions.len() as u32;
        self.positions.extend(points);
        self.normals.extend([normal; 4]);
        self.uvs.extend(uvs);
        self.indices
            .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
        if let Some(tangents) = &mut self.tangents {
            let tangent = stable_quad_tangent(points, normal);
            tangents.extend([tangent; 4]);
        }
    }

    fn push_custom_model_quad(
        &mut self,
        points: [[f32; 3]; 4],
        normal: [f32; 3],
        uvs: [[f32; 2]; 4],
    ) {
        if self.tangents.is_none() {
            let existing = self
                .positions
                .iter()
                .enumerate()
                .map(|(index, _)| {
                    stable_quad_tangent(
                        [
                            self.positions[index],
                            self.positions[index],
                            self.positions[index],
                            self.positions[index],
                        ],
                        self.normals[index],
                    )
                })
                .collect();
            self.tangents = Some(existing);
        }
        let start = self.positions.len() as u32;
        self.positions.extend(points);
        self.normals.extend([normal; 4]);
        self.uvs.extend(uvs);
        self.indices
            .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
        self.tangents
            .as_mut()
            .expect("custom model tangent buffer was initialized")
            .extend([stable_quad_tangent(points, normal); 4]);
    }

    fn into_mesh(self) -> Result<Mesh, String> {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_indices(Indices::U32(self.indices));
        if let Some(tangents) = self.tangents {
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
            Ok(mesh)
        } else {
            // Bevy StandardMaterial normal mapping requires the tangent frame as well as UVs
            // and normals. Keep standard voxel materials compatible with oldPBR normal maps.
            mesh.with_generated_tangents().map_err(|error| {
                format!("could not generate tangent frame for a voxel PBR mesh: {error:?}")
            })
        }
    }
}

/// Emit the two vertical diagonal planes used by crossed-plane plants. The material owns
/// alpha masking and two-sided rasterization; geometry remains canonical block-local data.
fn append_crossed_planes(buffers: &mut MeshBuffers, block_origin: [f32; 3], rotation: Quat) {
    const DIAGONAL: f32 = 0.707_106_77;
    const UVS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    // Mirrors Minecraft 1.19.2 assets/minecraft/models/block/cross.json:
    // from/to [0.8, 0, 8]..[15.2, 16, 8] and its perpendicular counterpart,
    // rotated 45 degrees around [8, 8, 8] with rescale=true. After conversion
    // to normalized block coordinates, both diagonal planes are inset by 0.05.
    const EDGE_INSET: f32 = 0.05;
    let far = 1.0 - EDGE_INSET;
    let planes = [
        (
            [
                [EDGE_INSET, 0.0, EDGE_INSET],
                [far, 0.0, far],
                [far, 1.0, far],
                [EDGE_INSET, 1.0, EDGE_INSET],
            ],
            [-DIAGONAL, 0.0, DIAGONAL],
        ),
        (
            [
                [far, 0.0, EDGE_INSET],
                [EDGE_INSET, 0.0, far],
                [EDGE_INSET, 1.0, far],
                [far, 1.0, EDGE_INSET],
            ],
            [-DIAGONAL, 0.0, -DIAGONAL],
        ),
    ];
    for (points, normal) in planes {
        // Plane vertices are stored in [0, 1] block-local coordinates. Translate them
        // to the absolute streamed block origin before rotating around the block centre.
        let translated = points.map(|point| {
            [
                point[0] + block_origin[0],
                point[1] + block_origin[1],
                point[2] + block_origin[2],
            ]
        });
        buffers.push_quad(
            rotate_model_points(translated, block_origin, rotation),
            (rotation * Vec3::from_array(normal)).to_array(),
            UVS,
        );
    }
}

/// Geometry produced by the same registered voxel states for the active terrain stream.
/// Render meshes and Avian collider shapes are constructed independently from their respective
/// BlockModel and CollisionShape descriptors.
pub(super) struct VoxelRenderOutput {
    /// Render products remain owned by the source chunk that produced their faces.
    pub meshes: Vec<([i64; 2], String, Mesh)>,
    pub collider_shapes: Vec<(Vec3, Quat, Collider)>,
    /// The exact owner/chunk/cardinal-neighbor identity captured for each source-chunk product.
    /// Legacy callers carry local chunk identity with owner=None until Agent 4 supplies an epoch.
    pub product_identities: BTreeMap<[i64; 2], VoxelChunkProductIdentity>,
    pub block_count: usize,
    pub visible_face_count: usize,
}

pub(super) fn build_voxel_region(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
) -> Result<VoxelRenderOutput, String> {
    build_voxel_region_internal(
        region,
        registry,
        terrain_origin_absolute,
        material_key,
        None,
        true,
        None,
        None,
        None,
    )
}

pub(super) fn build_voxel_region_render_only(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
) -> Result<VoxelRenderOutput, String> {
    build_voxel_region_internal(
        region,
        registry,
        terrain_origin_absolute,
        material_key,
        None,
        false,
        None,
        None,
        None,
    )
}

pub(super) fn build_voxel_source_chunk_render_only(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: [i64; 2],
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
) -> Result<VoxelRenderOutput, String> {
    build_voxel_region_internal(
        region,
        registry,
        terrain_origin_absolute,
        material_key,
        None,
        false,
        Some(target_chunk),
        None,
        None,
    )
}

/// Revision-aware production entry point for Agent 4's single captured owner epoch.
pub(super) fn build_voxel_region_products(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    include_collision_shapes: bool,
    owner_revision: &VoxelProductOwnerRevision,
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
) -> Result<VoxelRenderOutput, String> {
    if target_chunk.is_some_and(|target| owner_revision.unloaded_chunk_coords.contains(&target)) {
        return Err(
            "requested voxel render source chunk is unloaded in the captured owner epoch"
                .to_owned(),
        );
    }
    if include_collision_shapes {
        return Err(
            "revision-aware render products require embedded collision shapes to be disabled; use the independent full-cube and partial-collider builders"
                .to_owned(),
        );
    }
    validate_voxel_product_owner_revision(
        owner_revision,
        region,
        registry,
        terrain_origin_absolute,
    )?;
    build_voxel_region_products_with_models(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        include_collision_shapes,
        owner_revision,
        None,
        material_key,
    )
}

/// Revision-aware production entry point with the pinned vanilla blockstate/model library.
/// Admitted source textures require exact project-owned PBR bindings. Unresolved render-only
/// geometry uses an exact owner binding when available, and the existing Dirt sentinel only
/// when the caller explicitly reports that no exact owner mapping exists.
pub(super) fn build_voxel_region_products_with_source_models(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    include_collision_shapes: bool,
    owner_revision: &VoxelProductOwnerRevision,
    model_assets: Option<&MinecraftModelAssetCatalog>,
    source_library: &MinecraftBlockModelLibrary,
    source_adapter: &SourceBlockstateGeometryAdapter,
    owner_material_key: impl Fn(&NamespacedId) -> Result<Option<String>, String>,
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
) -> Result<VoxelRenderOutput, String> {
    if target_chunk.is_some_and(|target| owner_revision.unloaded_chunk_coords.contains(&target)) {
        return Err("requested voxel render source chunk is unloaded in the captured owner epoch".to_owned());
    }
    if include_collision_shapes {
        return Err("revision-aware render products require embedded collision shapes to be disabled; use the independent full-cube and partial-collider builders".to_owned());
    }
    validate_voxel_product_owner_revision(owner_revision, region, registry, terrain_origin_absolute)?;
    let source_context = SourceModelRenderContext {
        library: source_library,
        adapter: source_adapter,
        owner_material_key: &owner_material_key,
    };
    build_voxel_region_internal(
        region,
        registry,
        terrain_origin_absolute,
        material_key,
        model_assets,
        false,
        target_chunk,
        Some(owner_revision),
        Some(source_context),
    )
}

pub(super) fn build_voxel_region_products_with_models(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    include_collision_shapes: bool,
    owner_revision: &VoxelProductOwnerRevision,
    model_assets: Option<&MinecraftModelAssetCatalog>,
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
) -> Result<VoxelRenderOutput, String> {
    if target_chunk.is_some_and(|target| owner_revision.unloaded_chunk_coords.contains(&target)) {
        return Err(
            "requested voxel render source chunk is unloaded in the captured owner epoch"
                .to_owned(),
        );
    }
    if include_collision_shapes {
        return Err(
            "revision-aware render products require embedded collision shapes to be disabled; use the independent full-cube and partial-collider builders"
                .to_owned(),
        );
    }
    validate_voxel_product_owner_revision(
        owner_revision,
        region,
        registry,
        terrain_origin_absolute,
    )?;
    build_voxel_region_internal(
        region,
        registry,
        terrain_origin_absolute,
        material_key,
        model_assets,
        false,
        target_chunk,
        Some(owner_revision),
        None,
    )
}

fn build_voxel_region_internal(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    material_key: impl Fn(&BlockStateKey, BlockFace, &FaceTextureMaps) -> Result<String, String>,
    model_assets: Option<&MinecraftModelAssetCatalog>,
    include_collision_shapes: bool,
    target_chunk: Option<[i64; 2]>,
    owner_revision: Option<&VoxelProductOwnerRevision>,
    source_models: Option<SourceModelRenderContext<'_>>,
) -> Result<VoxelRenderOutput, String> {
    region.validate()?;
    let state_cache = build_region_state_cache(region, registry)?;
    let air_state = BlockStateKey::air();
    let cached_air = state_cache
        .get(&air_state)
        .ok_or_else(|| "voxel state cache is missing canonical air".to_owned())?;
    let mut meshes = BTreeMap::<([i64; 2], String), MeshBuffers>::new();
    // Asset-path checks belong to model/face admission, not to every visible block face.
    // Canonical state, selected variant index, and face identify the exact model mapping.
    // Borrowing state-cache keys avoids cloning property maps for each visible face.
    let mut resolved_materials =
        HashMap::<(&BlockStateKey, Option<usize>, u8), String>::with_capacity(
            state_cache.len().saturating_mul(BlockFace::ALL.len()),
        );
    let mut source_materials = HashMap::<NamespacedId, String>::new();
    // Internal partial-box interfaces depend only on canonical state and selected variant.
    // Compute them once per model selection, not once per block instance.
    let mut hidden_internal_faces =
        HashMap::<(&BlockStateKey, Option<usize>), Vec<[bool; 6]>>::with_capacity(
            state_cache.len(),
        );
    let mut collider_shapes = Vec::new();
    let mut block_count = 0;
    let mut visible_face_count = 0;

    for chunk in region.source_chunks() {
        if target_chunk.is_some_and(|target| target != chunk.chunk_coord)
            || owner_revision
                .is_some_and(|owner| owner.unloaded_chunk_coords.contains(&chunk.chunk_coord))
        {
            continue;
        }
        let chunk_origin_x = chunk.chunk_coord[0]
            .checked_mul(16)
            .ok_or_else(|| "voxel source chunk X origin overflows".to_owned())?;
        let chunk_origin_z = chunk.chunk_coord[1]
            .checked_mul(16)
            .ok_or_else(|| "voxel source chunk Z origin overflows".to_owned())?;

        for (&section_y, section) in chunk.sections() {
            let palette = section.palette();
            let cached_palette = palette
                .iter()
                .map(|state| {
                    state_cache.get(state).ok_or_else(|| {
                        format!(
                            "voxel state '{}' is missing from the region palette cache",
                            state.block_id
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            for index in 0..SECTION_VOLUME {
                let palette_index = section
                    .palette_index(index)
                    .ok_or_else(|| format!("missing palette index at voxel cell {index}"))?;
                let state = palette.get(palette_index).ok_or_else(|| {
                    format!("missing palette entry {palette_index} at voxel cell {index}")
                })?;
                if state.is_air() {
                    continue;
                }

                let local_x = (index % 16) as i64;
                let local_z = ((index / 16) % 16) as i64;
                let local_y = (index / 256) as i32;
                let block_y = section_y
                    .checked_mul(SECTION_EDGE)
                    .and_then(|base| base.checked_add(local_y))
                    .ok_or_else(|| "voxel world Y coordinate overflows".to_owned())?;
                let position = BlockPosition {
                    x: chunk_origin_x + local_x,
                    y: block_y,
                    z: chunk_origin_z + local_z,
                };
                let cached_state = *cached_palette
                    .get(palette_index)
                    .ok_or_else(|| format!("missing cached voxel palette entry {palette_index}"))?;
                let canonical = &cached_state.canonical;
                let capabilities = &cached_state.definition.capabilities;
                block_count += 1;

                let block_local = [
                    (position.x as f64 - terrain_origin_absolute.x) as f32,
                    (f64::from(position.y) - terrain_origin_absolute.y) as f32,
                    (position.z as f64 - terrain_origin_absolute.z) as f32,
                ];
                if block_local.iter().any(|value| !value.is_finite()) {
                    return Err(format!(
                        "voxel block {:?} cannot be represented relative to its streamed terrain origin",
                        position
                    ));
                }
                let position_offset = capabilities.position_offset.resolve(position)?;
                let block_model_origin = [
                    block_local[0] + position_offset[0],
                    block_local[1],
                    block_local[2] + position_offset[1],
                ];
                if block_model_origin.iter().any(|value| !value.is_finite()) {
                    return Err(format!(
                        "voxel block {:?} position offset cannot be represented in its streamed terrain origin",
                        position
                    ));
                }

                if include_collision_shapes {
                    append_collision_shapes(
                        &mut collider_shapes,
                        capabilities.collision_for_state(canonical),
                        block_local,
                    )?;
                }

                if !matches!(
                    capabilities.render_class,
                    RenderClass::Opaque | RenderClass::Cutout | RenderClass::DoubleSidedCutout
                ) {
                    return Err(format!(
                        "voxel renderer does not yet implement {:?} materials for {}",
                        capabilities.render_class, canonical.block_id
                    ));
                }

                // Admitted source models keep the exact project-owner material route.
                // Unresolved rows may use only source geometry with complete pins and supported
                // quad semantics; their source texture IDs remain provenance, never material keys.
                if let Some(source_models) = source_models
                    && let Some(descriptor) = source_models.adapter.descriptor(&canonical.block_id)
                    && (matches!(descriptor.mapping_status, MappingStatus::Available | MappingStatus::LocalOnly)
                        || (descriptor.mapping_status == MappingStatus::Unresolved
                            && descriptor.source_render_geometry_ready()))
                {
                    let render_only_unresolved = descriptor.mapping_status == MappingStatus::Unresolved;
                    if descriptor.canonical_source != PINNED_VANILLA_BLOCKSTATE_SOURCE {
                        return Err(format!(
                            "source geometry for '{}' is not bound to the pinned vanilla 1.19.2 partition",
                            canonical.block_id
                        ));
                    }
                    let resolved_models = source_models.adapter.resolve_source_geometry(
                        state, position, source_models.library
                    )?;
                    for resolved in resolved_models {
                        // The unresolved lane's descriptor has already inspected every root
                        // model and parent pin for tintindex/shade=false and unsupported geometry.
                        // Preserve the admitted path's stricter legacy diagnostic unchanged.
                        if !render_only_unresolved && !resolved.unsupported_constructs.is_empty() {
                            return Err(format!(
                                "source model '{}' for '{}' uses unsupported render constructs: {:?}",
                                resolved.application.model_id,
                                canonical.block_id,
                                resolved.unsupported_constructs
                            ));
                        }
                        let transform = resolved.application.transform;
                        let identity_source_rotation = transform.x_rotation_degrees == 0
                            && transform.y_rotation_degrees == 0;
                        let source_rotation = if identity_source_rotation {
                            Quat::IDENTITY
                        } else {
                            block_model_rotation(transform)
                        };
                        for batch in &resolved.material_batches {
                            let material = match source_materials.get(&batch.albedo_texture) {
                                Some(material) => material.clone(),
                                None => {
                                    // The owner callback distinguishes an exact binding from
                                    // genuine absence. Ambiguity, invalid namespace and missing
                                    // configured assets remain errors; only Ok(None) can fall
                                    // back for unresolved render-only rows.
                                    let owner_material = (source_models.owner_material_key)(
                                        &batch.albedo_texture
                                    )
                                    .map_err(|error| {
                                        format!(
                                            "source texture '{}' owner PBR resolution failed: {error}",
                                            batch.albedo_texture
                                        )
                                    })?;
                                    let material = match owner_material {
                                        Some(material) => {
                                            if material.trim().is_empty() {
                                                return Err(format!(
                                                    "owner PBR resolver returned an empty key for '{}'",
                                                    batch.albedo_texture
                                                ));
                                            }
                                            material
                                        }
                                        None if render_only_unresolved => {
                                            let fallback_maps = FaceTextureMaps {
                                                albedo: Some("builtin://unresolved-voxel-block".to_owned()),
                                                ..FaceTextureMaps::default()
                                            };
                                            let fallback = material_key(
                                                state,
                                                BlockFace::Up,
                                                &fallback_maps,
                                            )?;
                                            if fallback.trim().is_empty() {
                                                return Err(format!(
                                                    "generic unresolved material resolver returned an empty key for '{}'",
                                                    canonical.block_id
                                                ));
                                            }
                                            fallback
                                        }
                                        None => {
                                            return Err(format!(
                                                "admitted source texture '{}' has no exact owner PBR binding",
                                                batch.albedo_texture
                                            ));
                                        }
                                    };
                                    source_materials.insert(
                                        batch.albedo_texture.clone(),
                                        material.clone(),
                                    );
                                    material
                                }
                            };
                            for quad in &batch.quads {
                                if !render_only_unresolved {
                                    if let Some(tint_index) = quad.tint_index {
                                        return Err(format!(
                                            "source model '{}' for '{}' requires unsupported tint index {tint_index}",
                                            resolved.application.model_id, canonical.block_id
                                        ));
                                    }
                                    if !quad.shade {
                                        return Err(format!(
                                            "source model '{}' for '{}' requires unsupported shade=false lighting",
                                            resolved.application.model_id, canonical.block_id
                                        ));
                                    }
                                }
                                // Unresolved source cullface metadata is not target occlusion
                                // evidence. Keep all quads; the admitted path retains its existing
                                // canonical-neighbor culling behavior.
                                if !render_only_unresolved
                                    && let Some(cullface) = quad.cullface
                                    && minecraft_quad_touches_cullface_boundary(quad, cullface)
                                {
                                    let local_face = block_face_from_minecraft(cullface);
                                    let world_face = if identity_source_rotation {
                                        local_face
                                    } else {
                                        rotate_model_face(local_face, source_rotation)
                                    };
                                    let neighbor_state = face_neighbor_state_at_index(
                                        region, chunk, section, section_y, position, index,
                                        world_face,
                                        owner_revision.map(|owner| owner.unloaded_chunk_coords.as_ref()),
                                    )?;
                                    let cached_neighbor = match neighbor_state {
                                        Some(neighbor) if std::ptr::eq(neighbor, state) => cached_state,
                                        Some(neighbor) => state_cache.get(neighbor).ok_or_else(|| {
                                            format!("voxel neighbor state '{}' is missing from the region palette cache", neighbor.block_id)
                                        })?,
                                        None => cached_air,
                                    };
                                    if !should_render_selected_face(
                                        cached_state, cached_neighbor, world_face,
                                        FaceCullingRule::OpaqueFullFace,
                                    ) {
                                        continue;
                                    }
                                }
                                let local_points = quad.vertices.map(|vertex| [
                                    vertex.position[0] + block_model_origin[0],
                                    vertex.position[1] + block_model_origin[1],
                                    vertex.position[2] + block_model_origin[2],
                                ]);
                                let points = if identity_source_rotation {
                                    local_points
                                } else {
                                    rotate_model_points(local_points, block_model_origin, source_rotation)
                                };
                                let normal = quad.normal.unwrap_or_else(|| {
                                    face_normal(block_face_from_minecraft(quad.face)).to_array()
                                });
                                let normal = if identity_source_rotation {
                                    normal
                                } else {
                                    (source_rotation * Vec3::from_array(normal)).to_array()
                                };
                                let uvs = resolve_minecraft_model_quad_uvs(quad, transform, source_rotation)?;
                                meshes.entry((chunk.chunk_coord, material.clone())).or_default()
                                    .push_custom_model_quad(points, normal, uvs);
                                visible_face_count += 1;
                            }
                        }
                    }
                    // A source blockstate is authoritative when admitted; an unresolved source
                    // model is a render-only override. Neither path affects capability builders.
                    continue;
                }

                let selection = match cached_state.static_model {
                    Some(selection) => selection,
                    None => capabilities.resolve_model_for_state(canonical, position)?,
                };
                let model = selection.model;
                let identity_rotation = selection.transform.x_rotation_degrees == 0
                    && selection.transform.y_rotation_degrees == 0;
                let rotation = if identity_rotation {
                    Quat::IDENTITY
                } else {
                    block_model_rotation(selection.transform)
                };

                if matches!(&model.geometry, ModelGeometry::CrossedPlanes) {
                    if capabilities.render_class != RenderClass::DoubleSidedCutout {
                        return Err(format!(
                            "CrossedPlanes geometry for {} requires DoubleSidedCutout rendering",
                            canonical.block_id
                        ));
                    }
                    let face = BlockFace::Up;
                    let texture = model.texture_for_face(face).ok_or_else(|| {
                        format!(
                            "voxel model for {} has no {:?} face texture mapping",
                            canonical.block_id, face
                        )
                    })?;
                    let material_cache_key = (canonical, selection.variant_index, face as u8);
                    let material = match resolved_materials.get(&material_cache_key) {
                        Some(material) => material.clone(),
                        None => {
                            let material = material_key(canonical, face, texture)?;
                            resolved_materials.insert(material_cache_key, material.clone());
                            material
                        }
                    };
                    append_crossed_planes(
                        meshes.entry((chunk.chunk_coord, material)).or_default(),
                        block_model_origin,
                        rotation,
                    );
                    visible_face_count += 2;
                    continue;
                }

                if let ModelGeometry::Custom { model_id } = &model.geometry {
                    let model_catalog = model_assets.ok_or_else(|| {
                        format!(
                            "voxel custom model '{}' for {} has no captured immutable model asset catalog",
                            model_id, canonical.block_id
                        )
                    })?;
                    let cached_model = model_catalog.model(model_id).ok_or_else(|| {
                        let cause = model_catalog.error(model_id).unwrap_or(
                            "model is not present in the captured custom-model asset catalog",
                        );
                        format!(
                            "voxel custom model '{}' for {} is unavailable: {cause}",
                            model_id, canonical.block_id
                        )
                    })?;

                    for batch in &cached_model.material_batches {
                        let material = minecraft_model_material_key(
                            &canonical.block_id,
                            model_id,
                            &batch.texture_id,
                        );

                        for quad in &batch.quads {
                            if model.culling != FaceCullingRule::Never
                                && let Some(cullface) = quad.cullface
                                && minecraft_quad_touches_cullface_boundary(quad, cullface)
                            {
                                let local_cullface = block_face_from_minecraft(cullface);
                                let world_cullface = if identity_rotation {
                                    local_cullface
                                } else {
                                    rotate_model_face(local_cullface, rotation)
                                };
                                let neighbor_state = face_neighbor_state_at_index(
                                    region,
                                    chunk,
                                    section,
                                    section_y,
                                    position,
                                    index,
                                    world_cullface,
                                    owner_revision
                                        .map(|owner| owner.unloaded_chunk_coords.as_ref()),
                                )?;
                                let cached_neighbor = match neighbor_state {
                                    Some(neighbor) if std::ptr::eq(neighbor, state) => cached_state,
                                    Some(neighbor) => state_cache.get(neighbor).ok_or_else(|| {
                                        format!(
                                            "voxel neighbor state '{}' is missing from the region palette cache",
                                            neighbor.block_id
                                        )
                                    })?,
                                    None => cached_air,
                                };
                                if !should_render_selected_face(
                                    cached_state,
                                    cached_neighbor,
                                    world_cullface,
                                    model.culling,
                                ) {
                                    continue;
                                }
                            }

                            let local_points = quad.vertices.map(|vertex| {
                                [
                                    vertex.position[0] + block_model_origin[0],
                                    vertex.position[1] + block_model_origin[1],
                                    vertex.position[2] + block_model_origin[2],
                                ]
                            });
                            let points = if identity_rotation {
                                local_points
                            } else {
                                rotate_model_points(local_points, block_model_origin, rotation)
                            };
                            let source_normal = quad.normal.unwrap_or_else(|| {
                                face_normal(block_face_from_minecraft(quad.face)).to_array()
                            });
                            let normal = if identity_rotation {
                                source_normal
                            } else {
                                (rotation * Vec3::from_array(source_normal)).to_array()
                            };
                            let uvs = resolve_minecraft_model_quad_uvs(
                                quad,
                                selection.transform,
                                rotation,
                            )?;
                            meshes
                                .entry((chunk.chunk_coord, material.clone()))
                                .or_default()
                                .push_custom_model_quad(points, normal, uvs);
                            visible_face_count += 1;
                        }
                    }
                    continue;
                }

                let full_cube_box = UnitBox {
                    min: [0.0; 3],
                    max: [1.0; 3],
                };
                let boxes: &[UnitBox] = match &model.geometry {
                    ModelGeometry::FullCube => std::slice::from_ref(&full_cube_box),
                    ModelGeometry::Partial { boxes } => boxes.as_slice(),
                    ModelGeometry::Invisible => continue,
                    unsupported => {
                        return Err(format!(
                            "voxel renderer does not yet implement {:?} geometry for {}",
                            unsupported, canonical.block_id
                        ));
                    }
                };
                let hidden_faces_for_model: Option<&[[bool; 6]]> = match &model.geometry {
                    ModelGeometry::Partial { boxes } => {
                        let faces = hidden_internal_faces
                            .entry((canonical, selection.variant_index))
                            .or_insert_with(|| {
                                boxes
                                    .iter()
                                    .enumerate()
                                    .map(|(shape_index, shape)| {
                                        BlockFace::ALL.map(|face| {
                                            shape_face_is_covered_by_sibling(
                                                shape,
                                                shape_index,
                                                boxes,
                                                face,
                                            )
                                        })
                                    })
                                    .collect()
                            });
                        Some(faces.as_slice())
                    }
                    _ => None,
                };

                for (shape_index, &shape) in boxes.iter().enumerate() {
                    for (face_index, face) in BlockFace::ALL.into_iter().enumerate() {
                        if hidden_faces_for_model
                            .is_some_and(|hidden| hidden[shape_index][face_index])
                        {
                            continue;
                        }
                        let world_face = if identity_rotation {
                            face
                        } else {
                            rotate_model_face(face, rotation)
                        };
                        if shape_touches_block_boundary(&shape, face)
                            && model.culling != FaceCullingRule::Never
                        {
                            let neighbor_state = face_neighbor_state_at_index(
                                region,
                                chunk,
                                section,
                                section_y,
                                position,
                                index,
                                world_face,
                                owner_revision.map(|owner| owner.unloaded_chunk_coords.as_ref()),
                            )?;
                            let cached_neighbor = match neighbor_state {
                                Some(neighbor) if std::ptr::eq(neighbor, state) => cached_state,
                                Some(neighbor) => state_cache.get(neighbor).ok_or_else(|| {
                                    format!("voxel neighbor state '{}' is missing from the region palette cache", neighbor.block_id)
                                })?,
                                None => cached_air,
                            };
                            if !should_render_selected_face(
                                cached_state,
                                cached_neighbor,
                                world_face,
                                model.culling,
                            ) {
                                continue;
                            }
                        }

                        let Some(texture) = model.texture_for_face(face) else {
                            return Err(format!(
                                "voxel model for {} has no {:?} face texture mapping",
                                canonical.block_id, face
                            ));
                        };
                        // A static model is shared by every property state of its definition. Include the
                        // canonical state and selected variant index so a state-dependent resolver
                        // cannot leak its first material key into another state or weighted choice.
                        let material_cache_key = (canonical, selection.variant_index, face as u8);
                        let material = match resolved_materials.get(&material_cache_key) {
                            Some(material) => material.clone(),
                            None => {
                                let material = material_key(canonical, face, texture)?;
                                resolved_materials.insert(material_cache_key, material.clone());
                                material
                            }
                        };
                        let (local_points, local_normal) =
                            face_quad(block_model_origin, shape, face);
                        let points = if identity_rotation {
                            local_points
                        } else {
                            rotate_model_points(local_points, block_model_origin, rotation)
                        };
                        let normal = if identity_rotation {
                            local_normal
                        } else {
                            (rotation * Vec3::from_array(local_normal)).to_array()
                        };
                        let uvs = resolve_model_face_uvs(
                            face,
                            model.uv_for_face(face),
                            selection.transform,
                            rotation,
                        )?;
                        meshes
                            .entry((chunk.chunk_coord, material))
                            .or_default()
                            .push_quad(points, normal, uvs);
                        visible_face_count += 1;
                    }
                }
            }
        }
    }

    let product_identities = build_voxel_product_identities(region, target_chunk, owner_revision)?;

    Ok(VoxelRenderOutput {
        meshes: meshes
            .into_iter()
            .map(|((chunk_coord, material), buffers)| {
                Ok((chunk_coord, material, buffers.into_mesh()?))
            })
            .collect::<Result<Vec<_>, String>>()?,
        collider_shapes,
        product_identities,
        block_count,
        visible_face_count,
    })
}

/// Source provenance retained for every quad emitted by the render-only preview builder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MinecraftSourcePreviewQuadProvenance {
    pub model_id: NamespacedId,
    pub texture_id: NamespacedId,
    pub apply_index: u32,
    pub tint_index: Option<i32>,
    pub shade: bool,
}

/// One CPU mesh bound to a caller-supplied, exact owner-material key.
/// Unsupported model metadata is retained so a consumer can keep the preview fail-closed.
pub(super) struct MinecraftSourcePreviewMesh {
    pub material_key: String,
    pub mesh: Mesh,
    pub quads: Vec<MinecraftSourcePreviewQuadProvenance>,
    pub unsupported_constructs: Vec<serde_json::Value>,
}

/// Resolve and mesh one catalogue block through the batch state-to-source-geometry adapter.
/// This remains a render-only path: caller-provided owner materials are mandatory and no
/// collision/selection/gameplay state is synthesized.
pub(super) fn build_catalogue_source_block_meshes(
    adapter: &crate::voxel::SourceBlockstateGeometryAdapter,
    library: &MinecraftBlockModelLibrary,
    state: &BlockStateKey,
    position: BlockPosition,
    block_origin_local: [f32; 3],
    owner_material_key: impl Fn(&NamespacedId) -> Result<String, String>,
) -> Result<Vec<MinecraftSourcePreviewMesh>, String> {
    let descriptor = adapter.descriptor(&state.block_id).ok_or_else(|| {
        format!("'{}' is outside the source model geometry index", state.block_id)
    })?;
    if !descriptor.model_indexed || !descriptor.closure_complete || !descriptor.blockers.is_empty() {
        return Err(format!(
            "source geometry for '{}' is blocked: {}",
            state.block_id,
            descriptor.blockers.join("; ")
        ));
    }
    let blockstate = library.blockstate(&descriptor.block_id).ok_or_else(|| {
        format!("pinned source model library lost blockstate '{}'", descriptor.block_id)
    })?;
    if descriptor.blockstate_sha256.as_deref() != Some(blockstate.sha256.as_str()) {
        return Err(format!(
            "source blockstate '{}' changed after geometry adapter construction",
            descriptor.block_id
        ));
    }
    if descriptor.resource_path.as_deref() != Some(blockstate.resource_path.as_str()) {
        return Err(format!(
            "source blockstate '{}' resource path changed after geometry adapter construction",
            descriptor.block_id
        ));
    }
    let properties = descriptor.resolve_properties(state)?;
    build_minecraft_source_preview_meshes(
        library,
        &state.block_id,
        &properties,
        position,
        block_origin_local,
        owner_material_key,
    )
}

/// Build a single block's source-derived model mesh without consulting or mutating the
/// production BlockStateRegistry. This is a render-only data path: it creates no collision,
/// selection, occlusion, physics, lifecycle or admission data.
///
/// The material resolver is deliberately supplied by the caller. A missing owner binding is
/// an error; this function never loads a vanilla texture or substitutes another block's map.
pub(super) fn build_minecraft_source_preview_meshes(
    library: &MinecraftBlockModelLibrary,
    block_id: &NamespacedId,
    properties: &BTreeMap<String, String>,
    position: BlockPosition,
    block_origin_local: [f32; 3],
    owner_material_key: impl Fn(&NamespacedId) -> Result<String, String>,
) -> Result<Vec<MinecraftSourcePreviewMesh>, String> {
    if block_origin_local.iter().any(|value| !value.is_finite()) {
        return Err("source preview block origin must contain only finite coordinates".to_owned());
    }

    let resolved_models = library.resolve_material_batches(block_id, properties, position)?;
    let mut grouped = BTreeMap::<
        String,
        (MeshBuffers, Vec<MinecraftSourcePreviewQuadProvenance>, Vec<serde_json::Value>),
    >::new();

    for resolved in resolved_models {
        let transform = resolved.application.transform;
        let identity_rotation =
            transform.x_rotation_degrees == 0 && transform.y_rotation_degrees == 0;
        let rotation = if identity_rotation {
            Quat::IDENTITY
        } else {
            block_model_rotation(transform)
        };

        for batch in resolved.material_batches {
            let material_key = owner_material_key(&batch.albedo_texture).map_err(|error| {
                format!(
                    "source preview for '{block_id}' has no exact owner material for texture '{}': {error}",
                    batch.albedo_texture
                )
            })?;
            if material_key.trim().is_empty() {
                return Err(format!(
                    "source preview for '{block_id}' resolved texture '{}' to an empty owner material key",
                    batch.albedo_texture
                ));
            }

            let (buffers, provenance, unsupported) = grouped
                .entry(material_key)
                .or_insert_with(|| (MeshBuffers::default(), Vec::new(), Vec::new()));
            unsupported.extend(resolved.unsupported_constructs.iter().cloned());

            for quad in batch.quads {
                let local_points = quad.vertices.map(|vertex| {
                    [
                        vertex.position[0] + block_origin_local[0],
                        vertex.position[1] + block_origin_local[1],
                        vertex.position[2] + block_origin_local[2],
                    ]
                });
                let points = if identity_rotation {
                    local_points
                } else {
                    rotate_model_points(local_points, block_origin_local, rotation)
                };
                let source_normal = quad.normal.unwrap_or_else(|| {
                    face_normal(block_face_from_minecraft(quad.face)).to_array()
                });
                let normal = if identity_rotation {
                    source_normal
                } else {
                    (rotation * Vec3::from_array(source_normal)).to_array()
                };
                let uvs = resolve_minecraft_model_quad_uvs(&quad, transform, rotation)?;
                buffers.push_custom_model_quad(points, normal, uvs);
                provenance.push(MinecraftSourcePreviewQuadProvenance {
                    model_id: resolved.application.model_id.clone(),
                    texture_id: batch.albedo_texture.clone(),
                    apply_index: resolved.application.apply_index,
                    tint_index: quad.tint_index,
                    shade: quad.shade,
                });
            }
        }
    }

    grouped
        .into_iter()
        .map(|(material_key, (buffers, quads, unsupported_constructs))| {
            Ok(MinecraftSourcePreviewMesh {
                material_key,
                mesh: buffers.into_mesh()?,
                quads,
                unsupported_constructs,
            })
        })
        .collect()
}

fn block_face_from_minecraft(face: MinecraftModelFace) -> BlockFace {
    match face {
        MinecraftModelFace::Down => BlockFace::Down,
        MinecraftModelFace::Up => BlockFace::Up,
        MinecraftModelFace::North => BlockFace::North,
        MinecraftModelFace::South => BlockFace::South,
        MinecraftModelFace::West => BlockFace::West,
        MinecraftModelFace::East => BlockFace::East,
    }
}

fn minecraft_quad_touches_cullface_boundary(
    quad: &crate::voxel::MinecraftModelQuad,
    face: MinecraftModelFace,
) -> bool {
    let (axis, boundary) = match face {
        MinecraftModelFace::Down => (1, 0.0),
        MinecraftModelFace::Up => (1, 1.0),
        MinecraftModelFace::North => (2, 0.0),
        MinecraftModelFace::South => (2, 1.0),
        MinecraftModelFace::West => (0, 0.0),
        MinecraftModelFace::East => (0, 1.0),
    };
    quad.vertices
        .iter()
        .all(|vertex| (vertex.position[axis] - boundary).abs() <= 1.0e-5)
}

fn resolve_minecraft_model_quad_uvs(
    quad: &crate::voxel::MinecraftModelQuad,
    transform: BlockModelTransform,
    rotation: Quat,
) -> Result<[[f32; 2]; 4], String> {
    let mut uvs = quad.vertices.map(|vertex| vertex.uv);
    if transform.mirror_u {
        for uv in &mut uvs {
            uv[0] = 1.0 - uv[0];
        }
    }
    if transform.uv_lock {
        let face = block_face_from_minecraft(quad.face);
        let turns = uv_lock_quarter_turns(face, rotation)?;
        let correction = FaceUvTransform {
            quarter_turns_clockwise: turns,
            mirror_u: false,
            mirror_v: false,
        };
        for uv in &mut uvs {
            *uv = transform_uv(*uv, correction);
        }
    }
    if uvs
        .iter()
        .flatten()
        .any(|coordinate| !coordinate.is_finite())
    {
        return Err("custom Minecraft model produced a non-finite transformed UV".to_owned());
    }
    Ok(uvs)
}

fn block_model_rotation(transform: BlockModelTransform) -> Quat {
    // BlockModelRotation.<init> multiplies negative-Y quarter turns, then negative-X
    // quarter turns. Quaternion multiplication therefore yields Ry(-y) * Rx(-x).
    let yaw = Quat::from_rotation_y(-(transform.y_rotation_degrees as f32).to_radians());
    let pitch = Quat::from_rotation_x(-(transform.x_rotation_degrees as f32).to_radians());
    yaw * pitch
}

fn face_normal(face: BlockFace) -> Vec3 {
    match face {
        BlockFace::Down => Vec3::NEG_Y,
        BlockFace::Up => Vec3::Y,
        BlockFace::North => Vec3::NEG_Z,
        BlockFace::South => Vec3::Z,
        BlockFace::West => Vec3::NEG_X,
        BlockFace::East => Vec3::X,
    }
}

fn face_from_normal(normal: Vec3) -> Result<BlockFace, String> {
    let axes = [
        (normal.x.abs(), normal.x, BlockFace::East, BlockFace::West),
        (normal.y.abs(), normal.y, BlockFace::Up, BlockFace::Down),
        (normal.z.abs(), normal.z, BlockFace::South, BlockFace::North),
    ];
    let (magnitude, signed, positive, negative) = axes
        .into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .ok_or_else(|| "model rotation produced an invalid face normal".to_owned())?;
    if !magnitude.is_finite() || (magnitude - 1.0).abs() > 1.0e-4 {
        return Err(format!(
            "model rotation did not preserve an axis-aligned face normal: {normal:?}"
        ));
    }
    Ok(if signed >= 0.0 { positive } else { negative })
}

fn rotate_model_face(face: BlockFace, rotation: Quat) -> BlockFace {
    // Only Minecraft's validated 90-degree X/Y variants reach the mesh builder.
    face_from_normal(rotation * face_normal(face))
        .expect("validated block model rotation must preserve cube face axes")
}

fn rotate_model_points(
    points: [[f32; 3]; 4],
    block_origin: [f32; 3],
    rotation: Quat,
) -> [[f32; 3]; 4] {
    let center = Vec3::from_array(block_origin) + Vec3::splat(0.5);
    points.map(|point| (center + rotation * (Vec3::from_array(point) - center)).to_array())
}

fn uv_lock_quarter_turns(face: BlockFace, rotation: Quat) -> Result<u8, String> {
    let cube = UnitBox {
        min: [0.0; 3],
        max: [1.0; 3],
    };
    let (local_points, _) = face_quad([0.0; 3], cube, face);
    let rotated_points = rotate_model_points(local_points, [0.0; 3], rotation);
    let world_face = face_from_normal(rotation * face_normal(face))?;
    let (world_points, _) = face_quad([0.0; 3], cube, world_face);
    let canonical_uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

    let mut world_uv = [[0.0; 2]; 4];
    for (index, point) in rotated_points.iter().enumerate() {
        let Some(world_index) = world_points.iter().position(|candidate| {
            (Vec3::from_array(*point) - Vec3::from_array(*candidate)).length_squared() <= 1.0e-8
        }) else {
            return Err(format!(
                "UV-lock transform failed to map {face:?} model vertex to {world_face:?}"
            ));
        };
        world_uv[index] = canonical_uv[world_index];
    }

    for turns in 0..=3 {
        let correction = FaceUvTransform {
            quarter_turns_clockwise: turns,
            mirror_u: false,
            mirror_v: false,
        };
        if canonical_uv
            .iter()
            .zip(world_uv.iter())
            .all(|(source, expected)| {
                let actual = transform_uv(*source, correction);
                (actual[0] - expected[0]).abs() <= 1.0e-5
                    && (actual[1] - expected[1]).abs() <= 1.0e-5
            })
        {
            return Ok(turns);
        }
    }

    Err(format!(
        "Minecraft cube UV-lock orientation for {face:?} is not a quarter-turn"
    ))
}

fn resolve_model_face_uvs(
    face: BlockFace,
    base: FaceUvTransform,
    transform: BlockModelTransform,
    rotation: Quat,
) -> Result<[[f32; 2]; 4], String> {
    let mut uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|uv| transform_uv(uv, base));

    // cube_mirrored's six faces all use [16, 0, 0, 16], i.e. reverse U in
    // model-face space. It does not reflect model vertices or collision geometry.
    if transform.mirror_u {
        for uv in &mut uvs {
            uv[0] = 1.0 - uv[0];
        }
    }

    if transform.uv_lock {
        let turns = uv_lock_quarter_turns(face, rotation)?;
        let correction = FaceUvTransform {
            quarter_turns_clockwise: turns,
            mirror_u: false,
            mirror_v: false,
        };
        for uv in &mut uvs {
            *uv = transform_uv(*uv, correction);
        }
    }
    Ok(uvs)
}

fn should_render_selected_face(
    current: &CachedVoxelState<'_>,
    neighbor: &CachedVoxelState<'_>,
    face: BlockFace,
    culling: FaceCullingRule,
) -> bool {
    if current.canonical.is_air() {
        return false;
    }
    if neighbor.canonical.is_air() {
        return true;
    }

    let hides_face = neighbor
        .definition
        .capabilities
        .occlusion_for_state(&neighbor.canonical)
        .occludes(face.opposite())
        && neighbor.definition.capabilities.render_class == RenderClass::Opaque;
    match culling {
        FaceCullingRule::Never => true,
        FaceCullingRule::OpaqueFullFace => !hides_face,
        FaceCullingRule::SameStateOrOpaqueFullFace => {
            current.canonical != neighbor.canonical && !hides_face
        }
    }
}

fn append_collision_shapes(
    output: &mut Vec<(Vec3, Quat, Collider)>,
    shape: &CollisionShape,
    block_origin: [f32; 3],
) -> Result<(), String> {
    let boxes: Vec<UnitBox> = match shape {
        CollisionShape::None => return Ok(()),
        CollisionShape::FullCube => vec![UnitBox {
            min: [0.0; 3],
            max: [1.0; 3],
        }],
        CollisionShape::Boxes { boxes } => boxes.clone(),
    };

    for unit_box in boxes {
        unit_box.validate()?;
        let size = [
            unit_box.max[0] - unit_box.min[0],
            unit_box.max[1] - unit_box.min[1],
            unit_box.max[2] - unit_box.min[2],
        ];
        let center = [
            block_origin[0] + (unit_box.min[0] + unit_box.max[0]) * 0.5,
            block_origin[1] + (unit_box.min[1] + unit_box.max[1]) * 0.5,
            block_origin[2] + (unit_box.min[2] + unit_box.max[2]) * 0.5,
        ];
        output.push((
            Vec3::from_array(center),
            Quat::IDENTITY,
            Collider::cuboid(size[0], size[1], size[2]),
        ));
    }
    Ok(())
}

fn shape_touches_block_boundary(shape: &UnitBox, face: BlockFace) -> bool {
    match face {
        BlockFace::Down => shape.min[1] == 0.0,
        BlockFace::Up => shape.max[1] == 1.0,
        BlockFace::North => shape.min[2] == 0.0,
        BlockFace::South => shape.max[2] == 1.0,
        BlockFace::West => shape.min[0] == 0.0,
        BlockFace::East => shape.max[0] == 1.0,
    }
}

/// Rejects a whole box face only when one sibling box occupies the opposite side of the
/// plane and fully covers both tangent intervals. Partial overlaps remain visible rather than
/// dropping geometry outside the covering box.
fn shape_face_is_covered_by_sibling(
    shape: &UnitBox,
    shape_index: usize,
    boxes: &[UnitBox],
    face: BlockFace,
) -> bool {
    boxes.iter().enumerate().any(|(other_index, other)| {
        if other_index == shape_index {
            return false;
        }
        let covers_x = other.min[0] <= shape.min[0] && other.max[0] >= shape.max[0];
        let covers_y = other.min[1] <= shape.min[1] && other.max[1] >= shape.max[1];
        let covers_z = other.min[2] <= shape.min[2] && other.max[2] >= shape.max[2];
        match face {
            BlockFace::Down => {
                other.min[1] < shape.min[1] && other.max[1] >= shape.min[1] && covers_x && covers_z
            }
            BlockFace::Up => {
                other.min[1] <= shape.max[1] && other.max[1] > shape.max[1] && covers_x && covers_z
            }
            BlockFace::North => {
                other.min[2] < shape.min[2] && other.max[2] >= shape.min[2] && covers_x && covers_y
            }
            BlockFace::South => {
                other.min[2] <= shape.max[2] && other.max[2] > shape.max[2] && covers_x && covers_y
            }
            BlockFace::West => {
                other.min[0] < shape.min[0] && other.max[0] >= shape.min[0] && covers_y && covers_z
            }
            BlockFace::East => {
                other.min[0] <= shape.max[0] && other.max[0] > shape.max[0] && covers_y && covers_z
            }
        }
    })
}

fn face_quad(block_origin: [f32; 3], shape: UnitBox, face: BlockFace) -> ([[f32; 3]; 4], [f32; 3]) {
    let min = [
        block_origin[0] + shape.min[0],
        block_origin[1] + shape.min[1],
        block_origin[2] + shape.min[2],
    ];
    let max = [
        block_origin[0] + shape.max[0],
        block_origin[1] + shape.max[1],
        block_origin[2] + shape.max[2],
    ];
    match face {
        BlockFace::Down => (
            [
                [min[0], min[1], min[2]],
                [max[0], min[1], min[2]],
                [max[0], min[1], max[2]],
                [min[0], min[1], max[2]],
            ],
            [0.0, -1.0, 0.0],
        ),
        BlockFace::Up => (
            [
                [min[0], max[1], min[2]],
                [min[0], max[1], max[2]],
                [max[0], max[1], max[2]],
                [max[0], max[1], min[2]],
            ],
            [0.0, 1.0, 0.0],
        ),
        BlockFace::North => (
            [
                [min[0], min[1], min[2]],
                [min[0], max[1], min[2]],
                [max[0], max[1], min[2]],
                [max[0], min[1], min[2]],
            ],
            [0.0, 0.0, -1.0],
        ),
        BlockFace::South => (
            [
                [min[0], min[1], max[2]],
                [max[0], min[1], max[2]],
                [max[0], max[1], max[2]],
                [min[0], max[1], max[2]],
            ],
            [0.0, 0.0, 1.0],
        ),
        BlockFace::West => (
            [
                [min[0], min[1], min[2]],
                [min[0], min[1], max[2]],
                [min[0], max[1], max[2]],
                [min[0], max[1], min[2]],
            ],
            [-1.0, 0.0, 0.0],
        ),
        BlockFace::East => (
            [
                [max[0], min[1], min[2]],
                [max[0], max[1], min[2]],
                [max[0], max[1], max[2]],
                [max[0], min[1], max[2]],
            ],
            [1.0, 0.0, 0.0],
        ),
    }
}

fn transform_uv(uv: [f32; 2], transform: FaceUvTransform) -> [f32; 2] {
    let mut uv = uv;
    for _ in 0..transform.quarter_turns_clockwise {
        uv = [uv[1], 1.0 - uv[0]];
    }
    if transform.mirror_u {
        uv[0] = 1.0 - uv[0];
    }
    if transform.mirror_v {
        uv[1] = 1.0 - uv[1];
    }
    uv
}

#[cfg(test)]
pub(super) mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use std::cell::Cell;

    use avian3d::prelude::{
        Collider, Gravity, LinearVelocity, Mass, PhysicsPlugins, Position, RigidBody, SubstepCount,
    };
    use bevy::{
        app::{AppExit, ScheduleRunnerPlugin},
        camera::{ClearColorConfig, RenderTarget},
        image::Image,
        math::DVec3,
        prelude::*,
        render::{
            gpu_readback::Readback,
            render_resource::{TextureFormat, TextureUsages},
        },
        time::TimeUpdateStrategy,
    };

    use crate::voxel::{
        BlockCapabilities, BlockFace, BlockModel, BlockModelTransform, BlockModelVariant,
        BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry, CollisionShape,
        DimensionBounds, FaceCullingRule, FaceTextureMaps, FaceUvTransform,
        MinecraftModelAssetCatalog, ModelGeometry, NamespacedId, VoxelChunk, VoxelChunkRegion,
    };

    use super::{
        Mesh, build_voxel_region, build_voxel_region_products_with_models,
        build_voxel_region_render_only, build_voxel_source_chunk_render_only, transform_uv,
    };

    const TARGET_EDGE: u32 = 512;

    #[derive(Component)]
    struct VoxelCollisionProbe;

    fn fixture_registry() -> BlockStateRegistry {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.model = BlockModel {
            geometry: ModelGeometry::FullCube,
            face_textures: BTreeMap::new(),
            default_texture: Some(FaceTextureMaps {
                albedo: Some("textures/block/stone.png".to_owned()),
                normal: Some("textures/block/stone_n.png".to_owned()),
                specular: Some("textures/block/stone_s.png".to_owned()),
                ..Default::default()
            }),
            face_uv: BTreeMap::new(),
            culling: crate::voxel::FaceCullingRule::OpaqueFullFace,
        };
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:stone").unwrap(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();
        registry
    }

    fn registry_with_variants(
        block_id: &str,
        transforms: &[BlockModelTransform],
    ) -> BlockStateRegistry {
        let model = BlockModel {
            geometry: ModelGeometry::FullCube,
            face_textures: BTreeMap::new(),
            default_texture: Some(FaceTextureMaps {
                albedo: Some("textures/block/fixture.png".to_owned()),
                normal: Some("textures/block/fixture_n.png".to_owned()),
                specular: Some("textures/block/fixture_s.png".to_owned()),
                ..Default::default()
            }),
            face_uv: BTreeMap::new(),
            culling: crate::voxel::FaceCullingRule::OpaqueFullFace,
        };
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.model = model.clone();
        capabilities.model_variants = transforms
            .iter()
            .copied()
            .map(|transform| BlockModelVariant {
                when: BTreeMap::new(),
                weight: 1,
                transform,
                model: model.clone(),
            })
            .collect();

        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse(block_id).unwrap(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();
        registry
    }

    fn registry_from_catalogue(block_id: &str) -> BlockStateRegistry {
        let catalogue: serde_json::Value =
            serde_json::from_str(include_str!("../../data/voxel_block_catalogue.json")).unwrap();
        let entry = catalogue["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["block_id"].as_str() == Some(block_id))
            .expect("the pinned model fixture must exist in the checked-in catalogue");
        let definition: BlockStateDefinition =
            serde_json::from_value(entry["definition"].clone()).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        registry
    }

    fn render_catalogue_variant(
        block_id: &str,
        target_variant: usize,
    ) -> (super::VoxelRenderOutput, BlockPosition, BlockModelTransform) {
        let registry = registry_from_catalogue(block_id);
        let state = BlockStateKey::simple(block_id).unwrap();
        let definition = registry
            .definition(&NamespacedId::parse(block_id).unwrap())
            .unwrap();
        let transform = definition.capabilities.model_variants[target_variant].transform;
        let position = (0..128_i64)
            .map(|x| BlockPosition { x, y: 24, z: 8 })
            .find(|position| {
                definition
                    .capabilities
                    .resolve_model_for_state(&state, *position)
                    .unwrap()
                    .variant_index
                    == Some(target_variant)
            })
            .expect("each pinned source model alternative must be selectable");
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let chunk_index = (position.x.div_euclid(16) + position.z.div_euclid(16) * 8) as usize;
        chunks[chunk_index]
            .set_block_state_registered(position, state, &registry)
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output =
            build_voxel_region(&region, &registry, DVec3::ZERO, |_state, face, _texture| {
                Ok(format!("{block_id}/{face:?}"))
            })
            .unwrap();
        (output, position, transform)
    }

    fn render_one_variant(
        block_id: &str,
        transforms: &[BlockModelTransform],
        target_variant: usize,
    ) -> (super::VoxelRenderOutput, BlockPosition) {
        let registry = registry_with_variants(block_id, transforms);
        let state = BlockStateKey::simple(block_id).unwrap();
        let definition = registry
            .definition(&NamespacedId::parse(block_id).unwrap())
            .unwrap();
        let position = (0..128_i64)
            .map(|x| BlockPosition { x, y: 24, z: 8 })
            .find(|position| {
                definition
                    .capabilities
                    .resolve_model_for_state(&state, *position)
                    .unwrap()
                    .variant_index
                    == Some(target_variant)
            })
            .expect("each equal-weight fixture alternative must be selectable");
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let chunk_index = (position.x.div_euclid(16) + position.z.div_euclid(16) * 8) as usize;
        chunks[chunk_index]
            .set_block_state_registered(position, state, &registry)
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output =
            build_voxel_region(&region, &registry, DVec3::ZERO, |_state, face, _texture| {
                Ok(format!("{block_id}/{face:?}"))
            })
            .unwrap();
        (output, position)
    }

    fn expected_model_face(face: BlockFace, transform: BlockModelTransform) -> BlockFace {
        let mut normal = match face {
            BlockFace::Down => [0, -1, 0],
            BlockFace::Up => [0, 1, 0],
            BlockFace::North => [0, 0, -1],
            BlockFace::South => [0, 0, 1],
            BlockFace::West => [-1, 0, 0],
            BlockFace::East => [1, 0, 0],
        };
        // Independent integer-axis reference for Ry(-y) * Rx(-x).
        for _ in 0..(transform.x_rotation_degrees / 90) {
            normal = [normal[0], normal[2], -normal[1]];
        }
        for _ in 0..(transform.y_rotation_degrees / 90) {
            normal = [-normal[2], normal[1], normal[0]];
        }
        match normal {
            [0, -1, 0] => BlockFace::Down,
            [0, 1, 0] => BlockFace::Up,
            [0, 0, -1] => BlockFace::North,
            [0, 0, 1] => BlockFace::South,
            [-1, 0, 0] => BlockFace::West,
            [1, 0, 0] => BlockFace::East,
            _ => panic!("discrete model rotation must preserve an axis-aligned face"),
        }
    }

    fn normal_for_face(face: BlockFace) -> [f32; 3] {
        match face {
            BlockFace::Down => [0.0, -1.0, 0.0],
            BlockFace::Up => [0.0, 1.0, 0.0],
            BlockFace::North => [0.0, 0.0, -1.0],
            BlockFace::South => [0.0, 0.0, 1.0],
            BlockFace::West => [-1.0, 0.0, 0.0],
            BlockFace::East => [1.0, 0.0, 0.0],
        }
    }

    fn face_from_mesh_material(block_id: &str, material: &str) -> BlockFace {
        match material.strip_prefix(&format!("{block_id}/")).unwrap() {
            "Down" => BlockFace::Down,
            "Up" => BlockFace::Up,
            "North" => BlockFace::North,
            "South" => BlockFace::South,
            "West" => BlockFace::West,
            "East" => BlockFace::East,
            other => panic!("unexpected face material {other}"),
        }
    }

    fn assert_mesh_faces_and_uv(
        output: &super::super::voxel_mesh::VoxelRenderOutput,
        block_id: &str,
        position: BlockPosition,
        transform: BlockModelTransform,
        uv_lock_turns: Option<&[(BlockFace, u8)]>,
    ) {
        assert_eq!(output.block_count, 1);
        assert_eq!(output.visible_face_count, 6);
        assert_eq!(output.meshes.len(), 6);
        for (_chunk_coord, material, mesh) in &output.meshes {
            let local_face = face_from_mesh_material(block_id, material);
            let expected_face = expected_model_face(local_face, transform);
            let expected_normal = normal_for_face(expected_face);
            let bevy::mesh::VertexAttributeValues::Float32x3(normals) =
                mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap()
            else {
                panic!("render mesh normal attribute must be Float32x3");
            };
            assert_eq!(normals.len(), 4);
            for normal in normals {
                for axis in 0..3 {
                    assert!(
                        (normal[axis] - expected_normal[axis]).abs() < 1.0e-5,
                        "wrong face normal for {block_id} {local_face:?}: {normal:?}"
                    );
                }
            }

            let bevy::mesh::VertexAttributeValues::Float32x3(positions) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
            else {
                panic!("render mesh position attribute must be Float32x3");
            };
            for point in positions {
                assert!(point[0] >= position.x as f32 - 1.0e-5);
                assert!(point[0] <= position.x as f32 + 1.0 + 1.0e-5);
                assert!(point[1] >= position.y as f32 - 1.0e-5);
                assert!(point[1] <= position.y as f32 + 1.0 + 1.0e-5);
                assert!(point[2] >= position.z as f32 - 1.0e-5);
                assert!(point[2] <= position.z as f32 + 1.0 + 1.0e-5);
            }
            let normal_axis = expected_normal
                .iter()
                .position(|component| component.abs() > 0.5)
                .expect("cube face normal must have one axis");
            let block_origin = [position.x as f32, position.y as f32, position.z as f32];
            let expected_plane = block_origin[normal_axis]
                + if expected_normal[normal_axis] > 0.0 {
                    1.0
                } else {
                    0.0
                };
            for point in positions {
                assert!(
                    (point[normal_axis] - expected_plane).abs() < 1.0e-5,
                    "rotated {local_face:?} vertices do not lie on the expected {expected_face:?} plane: {point:?}"
                );
            }

            let bevy::mesh::Indices::U32(indices) = mesh.indices().unwrap() else {
                panic!("render mesh indices must be U32");
            };
            let expected_normal = Vec3::from_array(expected_normal);
            for triangle in indices.chunks_exact(3) {
                let a = Vec3::from_array(positions[triangle[0] as usize]);
                let b = Vec3::from_array(positions[triangle[1] as usize]);
                let c = Vec3::from_array(positions[triangle[2] as usize]);
                let winding = (b - a).cross(c - a).dot(expected_normal);
                assert!(
                    winding > 0.0,
                    "triangle winding must face outward for {block_id} {local_face:?}: {winding}"
                );
            }

            let bevy::mesh::VertexAttributeValues::Float32x2(uvs) =
                mesh.attribute(Mesh::ATTRIBUTE_UV_0).unwrap()
            else {
                panic!("render mesh UV attribute must be Float32x2");
            };
            assert_eq!(uvs.len(), 4);
            let mut expected = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            if transform.mirror_u {
                for uv in &mut expected {
                    uv[0] = 1.0 - uv[0];
                }
            }
            if let Some(turns) = uv_lock_turns {
                let count = turns
                    .iter()
                    .find(|(face, _)| *face == local_face)
                    .map(|(_, turns)| *turns)
                    .unwrap_or(0);
                let correction = FaceUvTransform {
                    quarter_turns_clockwise: count,
                    mirror_u: false,
                    mirror_v: false,
                };
                expected = expected.map(|uv| transform_uv(uv, correction));
            }
            for (actual, expected) in uvs.iter().zip(expected) {
                assert!((actual[0] - expected[0]).abs() < 1.0e-5);
                assert!((actual[1] - expected[1]).abs() < 1.0e-5);
            }
        }
    }

    fn full_tile_with_boundary_pair() -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let registry = fixture_registry();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 15, y: 24, z: 8 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        chunks[1]
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 16, y: 24, z: 8 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap()
    }

    #[test]
    fn repeated_model_faces_resolve_each_material_mapping_only_once() {
        let registry = fixture_registry();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let state = BlockStateKey::simple("minecraft:stone").unwrap();
        for y in 0..2_i32 {
            for z in 0..2_i64 {
                for x in 0..2_i64 {
                    chunks[0]
                        .set_block_state_registered(
                            BlockPosition { x, y, z },
                            state.clone(),
                            &registry,
                        )
                        .unwrap();
                }
            }
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let material_resolution_count = Cell::new(0_usize);
        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |_state, face, _maps| {
                material_resolution_count.set(material_resolution_count.get() + 1);
                Ok(format!("stone/{face:?}"))
            },
        )
        .unwrap();

        assert_eq!(output.block_count, 8);
        assert_eq!(output.visible_face_count, 24);
        assert_eq!(output.meshes.len(), 6);
        assert_eq!(material_resolution_count.get(), 6);
    }

    #[test]
    fn material_key_cache_is_scoped_to_canonical_state_and_selected_variant() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.model.default_texture = Some(FaceTextureMaps {
            albedo: Some("textures/block/stateful.png".to_owned()),
            ..Default::default()
        });
        let block_id = NamespacedId::parse("test:stateful").unwrap();
        let property = crate::voxel::StatePropertyDefinition::enumeration(
            ["cool".to_owned(), "warm".to_owned()],
            Some("cool".to_owned()),
        )
        .unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::from([("variant".to_owned(), property)]),
                capabilities,
            })
            .unwrap();

        let cool = BlockStateKey::new(
            block_id.clone(),
            [("variant".to_owned(), "cool".to_owned())],
        )
        .unwrap();
        let warm =
            BlockStateKey::new(block_id, [("variant".to_owned(), "warm".to_owned())]).unwrap();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(BlockPosition { x: 1, y: 1, z: 1 }, cool, &registry)
            .unwrap();
        chunks[0]
            .set_block_state_registered(BlockPosition { x: 4, y: 1, z: 1 }, warm, &registry)
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let material_resolution_count = Cell::new(0_usize);

        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |state, face, _maps| {
                material_resolution_count.set(material_resolution_count.get() + 1);
                Ok(format!(
                    "{}/{face:?}",
                    state.property("variant").expect("fixture state variant")
                ))
            },
        )
        .unwrap();

        assert_eq!(output.block_count, 2);
        assert_eq!(output.visible_face_count, 12);
        assert_eq!(output.meshes.len(), 12);
        assert_eq!(material_resolution_count.get(), 12);
        let materials = output
            .meshes
            .iter()
            .map(|(_, material, _)| material.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(materials.len(), 12);
        assert!(
            materials
                .iter()
                .any(|material| material.starts_with("cool/"))
        );
        assert!(
            materials
                .iter()
                .any(|material| material.starts_with("warm/"))
        );
    }

    #[test]
    fn weighted_model_material_keys_follow_position_seeded_variant_across_rebuilds() {
        let model_with_texture = |path: &str| BlockModel {
            geometry: ModelGeometry::FullCube,
            face_textures: BTreeMap::new(),
            default_texture: Some(FaceTextureMaps {
                albedo: Some(path.to_owned()),
                ..Default::default()
            }),
            face_uv: BTreeMap::new(),
            culling: crate::voxel::FaceCullingRule::OpaqueFullFace,
        };
        let block_id = NamespacedId::parse("test:weighted_materials").unwrap();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.model = model_with_texture("textures/block/base.png");
        capabilities.model_variants = vec![
            BlockModelVariant {
                when: BTreeMap::new(),
                weight: 1,
                transform: BlockModelTransform::default(),
                model: model_with_texture("textures/block/variant_a.png"),
            },
            BlockModelVariant {
                when: BTreeMap::new(),
                weight: 1,
                transform: BlockModelTransform::default(),
                model: model_with_texture("textures/block/variant_b.png"),
            },
        ];
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();

        let state = BlockStateKey::simple("test:weighted_materials").unwrap();
        let definition = registry.definition(&block_id).unwrap();
        let mut positions = [None::<BlockPosition>; 2];
        for x in 0..128_i64 {
            let position = BlockPosition { x, y: 24, z: 8 };
            let selected = definition
                .capabilities
                .resolve_model_for_state(&state, position)
                .unwrap()
                .variant_index
                .expect("weighted alternatives must produce a selected index");
            let repeated = definition
                .capabilities
                .resolve_model_for_state(&state, position)
                .unwrap()
                .variant_index;
            assert_eq!(Some(selected), repeated);
            if positions[selected].is_none() {
                positions[selected] = Some(position);
            }
        }
        let positions = positions.map(|position| {
            position.expect("both weighted fixture alternatives must be position-selectable")
        });

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        for position in positions {
            let chunk_index = (position.x.div_euclid(16) + position.z.div_euclid(16) * 8) as usize;
            chunks[chunk_index]
                .set_block_state_registered(position, state.clone(), &registry)
                .unwrap();
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let build = || {
            build_voxel_region_render_only(
                &region,
                &registry,
                DVec3::ZERO,
                |_state, _face, maps| {
                    maps.albedo
                        .clone()
                        .ok_or_else(|| "weighted variant requires an explicit albedo".to_owned())
                },
            )
        };

        let first = build().unwrap();
        assert_eq!(first.block_count, 2);
        assert_eq!(first.visible_face_count, 12);
        let materials = first
            .meshes
            .iter()
            .map(|(_, material, _)| material.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            materials,
            std::collections::BTreeSet::from([
                "textures/block/variant_a.png",
                "textures/block/variant_b.png",
            ])
        );
        let signature = |output: &super::VoxelRenderOutput| {
            output
                .meshes
                .iter()
                .map(|(chunk, material, mesh)| {
                    (
                        *chunk,
                        material.clone(),
                        mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len(),
                        mesh.indices().unwrap().len(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let first_signature = signature(&first);
        let second = build().unwrap();
        assert_eq!(first_signature, signature(&second));
    }

    #[test]
    fn partial_geometry_culls_only_complete_block_boundary_faces() {
        let mut registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let mut slab = registry.definition(&stone_id).unwrap().capabilities.clone();
        slab.model.geometry = ModelGeometry::Partial {
            boxes: vec![crate::voxel::UnitBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]).unwrap()],
        };
        // The slab's bottom face spans the complete block footprint and may occlude a block below.
        slab.occlusion.full_faces.clear();
        slab.occlusion.full_faces.insert(BlockFace::Down);
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:lower_slab").unwrap(),
                properties: BTreeMap::new(),
                capabilities: slab.clone(),
            })
            .unwrap();

        let mut clipped = slab;
        clipped.model.geometry = ModelGeometry::Partial {
            boxes: vec![crate::voxel::UnitBox::new([0.5, 0.0, 0.0], [1.0, 0.5, 1.0]).unwrap()],
        };
        // A half-width bottom face cannot occlude the full face of its neighbor.
        clipped.occlusion.full_faces.clear();
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:clipped_footprint").unwrap(),
                properties: BTreeMap::new(),
                capabilities: clipped,
            })
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        for (position, block_id) in [
            (BlockPosition { x: 1, y: 1, z: 1 }, "minecraft:stone"),
            (BlockPosition { x: 1, y: 2, z: 1 }, "test:lower_slab"),
            (BlockPosition { x: 4, y: 1, z: 1 }, "minecraft:stone"),
            (BlockPosition { x: 4, y: 2, z: 1 }, "test:clipped_footprint"),
        ] {
            chunks[0]
                .set_block_state_registered(
                    position,
                    BlockStateKey::simple(block_id).unwrap(),
                    &registry,
                )
                .unwrap();
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |state, face, _maps| Ok(format!("{}/{face:?}", state.block_id.path())),
        )
        .unwrap();

        assert_eq!(output.block_count, 4);
        // The full-footprint slab hides both touching faces (10 faces total for that pair).
        // The stone hides the clipped slab's underside patch; the slab does not hide the stone's full top face.
        assert_eq!(output.visible_face_count, 21);
    }

    #[test]
    fn adjacent_partial_boxes_do_not_emit_internal_interface_faces() {
        let mut registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let mut capabilities = registry.definition(&stone_id).unwrap().capabilities.clone();
        capabilities.model.geometry = ModelGeometry::Partial {
            boxes: vec![
                crate::voxel::UnitBox::new([0.0, 0.0, 0.0], [1.0, 1.0, 0.5]).unwrap(),
                crate::voxel::UnitBox::new([0.0, 0.0, 0.5], [1.0, 1.0, 1.0]).unwrap(),
            ],
        };
        capabilities.occlusion.full_faces.clear();
        let block_id = NamespacedId::parse("test:joined_boxes").unwrap();
        registry
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 1, y: 1, z: 1 },
                BlockStateKey::new(block_id, std::iter::empty::<(String, String)>()).unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |_state, face, _maps| Ok(format!("{face:?}")),
        )
        .unwrap();

        assert_eq!(output.block_count, 1);
        // Each half contributes five exterior faces; the two faces at their shared plane are internal.
        assert_eq!(output.visible_face_count, 10);
    }

    #[test]
    fn mesh_materials_use_face_overrides_and_only_explicit_default_texture_mappings() {
        let mut registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let mut capabilities = registry.definition(&stone_id).unwrap().capabilities.clone();
        capabilities.model.default_texture = Some(FaceTextureMaps {
            albedo: Some("textures/block/explicit_default.png".to_owned()),
            ..Default::default()
        });
        capabilities.model.face_textures.insert(
            BlockFace::Up,
            FaceTextureMaps {
                albedo: Some("textures/block/up_override.png".to_owned()),
                ..Default::default()
            },
        );
        let block_id = NamespacedId::parse("test:explicit_textures").unwrap();
        registry
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 1, y: 1, z: 1 },
                BlockStateKey::new(block_id, std::iter::empty::<(String, String)>()).unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |_state, _face, maps| {
                maps.albedo
                    .clone()
                    .ok_or_else(|| "fixture albedo map must be explicit".to_owned())
            },
        )
        .unwrap();

        assert_eq!(output.visible_face_count, 6);
        assert_eq!(output.meshes.len(), 2);
        assert!(output.meshes.iter().any(|(_, material, mesh)| {
            material == "textures/block/up_override.png"
                && mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len() == 4
        }));
        assert!(output.meshes.iter().any(|(_, material, mesh)| {
            material == "textures/block/explicit_default.png"
                && mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len() == 20
        }));

        let mut missing_registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let mut missing_default = missing_registry
            .definition(&stone_id)
            .unwrap()
            .capabilities
            .clone();
        missing_default.model.default_texture = None;
        missing_default.model.face_textures = BTreeMap::from([(
            BlockFace::Up,
            FaceTextureMaps {
                albedo: Some("textures/block/only_up.png".to_owned()),
                ..Default::default()
            },
        )]);
        let missing_id = NamespacedId::parse("test:missing_default").unwrap();
        missing_registry
            .register(BlockStateDefinition {
                block_id: missing_id.clone(),
                properties: BTreeMap::new(),
                capabilities: missing_default,
            })
            .unwrap();
        let mut missing_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        missing_chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 1, y: 1, z: 1 },
                BlockStateKey::new(missing_id, std::iter::empty::<(String, String)>()).unwrap(),
                &missing_registry,
            )
            .unwrap();
        let missing_region = VoxelChunkRegion::new([0, 0], [0, 0], missing_chunks).unwrap();
        let error = match build_voxel_region_render_only(
            &missing_region,
            &missing_registry,
            DVec3::ZERO,
            |_state, _face, _maps| Ok("must-not-be-called".to_owned()),
        ) {
            Ok(_) => panic!("an unmapped face must not inherit an unrelated texture alias"),
            Err(error) => error,
        };
        assert!(error.contains("has no Down face texture mapping"));
    }

    #[test]
    fn crossed_plane_foliage_builds_two_chunk_owned_double_sided_surfaces() {
        use bevy::mesh::VertexAttributeValues;

        use crate::voxel::{
            BlockCapabilities, BlockPositionOffset, BlockStateDefinition, CollisionShape,
            FaceCullingRule, FaceOcclusion, ModelGeometry, RenderClass, SelectionShape,
        };

        let block_id = NamespacedId::parse("test:foliage").unwrap();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.render_class = RenderClass::DoubleSidedCutout;
        capabilities.model.geometry = ModelGeometry::CrossedPlanes;
        capabilities.model.default_texture = Some(FaceTextureMaps {
            albedo: Some("textures/block/foliage.png".to_owned()),
            ..Default::default()
        });
        capabilities.collision = CollisionShape::None;
        capabilities.selection = SelectionShape::None;
        capabilities.occlusion = FaceOcclusion::default();
        capabilities.support_faces = crate::voxel::BlockSupportFaces::default();
        capabilities.model.culling = FaceCullingRule::Never;
        capabilities.position_offset = BlockPositionOffset::MinecraftXz {
            max_horizontal_offset: 0.25,
        };
        let position_offset = capabilities.position_offset;

        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let position = BlockPosition { x: 1, y: 1, z: 1 };
        chunks[0]
            .set_block_state_registered(
                position,
                BlockStateKey::new(block_id, std::iter::empty::<(String, String)>()).unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();

        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |_state, _face, _maps| Ok("foliage".to_owned()),
        )
        .unwrap();

        assert_eq!(output.block_count, 1);
        assert_eq!(output.visible_face_count, 2);
        assert_eq!(output.meshes.len(), 1);
        assert!(output.collider_shapes.is_empty());
        let (owner, material, mesh) = &output.meshes[0];
        assert_eq!(*owner, [0, 0]);
        assert_eq!(material, "foliage");
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .expect("crossed planes must include positions");
        assert_eq!(positions.len(), 8, "two quads own eight vertices");
        let uvs = mesh
            .attribute(Mesh::ATTRIBUTE_UV_0)
            .expect("crossed planes must include texture coordinates");
        assert_eq!(uvs.len(), 8);
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .expect("crossed planes must include normals");
        assert_eq!(normals.len(), 8);

        let VertexAttributeValues::Float32x3(vertices) = positions else {
            panic!("crossed-plane positions must be float3 values");
        };
        let shift = position_offset.resolve(position).unwrap();
        for vertex in vertices {
            assert!(vertex[0] >= 1.05 + shift[0] - 1.0e-6);
            assert!(vertex[0] <= 1.95 + shift[0] + 1.0e-6);
            assert!(vertex[1] >= 1.0 - 1.0e-6);
            assert!(vertex[1] <= 2.0 + 1.0e-6);
            assert!(vertex[2] >= 1.05 + shift[1] - 1.0e-6);
            assert!(vertex[2] <= 1.95 + shift[1] + 1.0e-6);
        }
    }

    #[test]
    fn cutout_full_cube_geometry_uses_the_production_voxel_mesh_path() {
        use crate::voxel::{BlockCapabilities, BlockStateDefinition, RenderClass};

        let block_id = NamespacedId::parse("test:cutout_cube").unwrap();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.render_class = RenderClass::Cutout;
        capabilities.model.default_texture = Some(FaceTextureMaps {
            albedo: Some("textures/block/cutout.png".to_owned()),
            ..Default::default()
        });
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition {
                block_id: block_id.clone(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 1, y: 1, z: 1 },
                BlockStateKey::new(block_id, std::iter::empty::<(String, String)>()).unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |_state, _face, _maps| Ok("cutout".to_owned()),
        )
        .unwrap();
        assert_eq!(output.block_count, 1);
        assert_eq!(output.meshes.len(), 1);
        assert_eq!(output.meshes[0].1, "cutout");
        assert_eq!(
            output.meshes[0]
                .2
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .len(),
            24
        );
    }

    #[test]
    fn unsupported_render_classes_fail_closed_instead_of_using_opaque_meshes() {
        let classes = [
            crate::voxel::RenderClass::Translucent,
            crate::voxel::RenderClass::Emissive,
            crate::voxel::RenderClass::Animated,
            crate::voxel::RenderClass::Fluid,
        ];
        for (index, render_class) in classes.into_iter().enumerate() {
            let mut registry = fixture_registry();
            let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
            let mut capabilities = registry.definition(&stone_id).unwrap().capabilities.clone();
            capabilities.render_class = render_class;
            if render_class == crate::voxel::RenderClass::Fluid {
                capabilities.fluid = Some(crate::voxel::FluidProperties {
                    kind: crate::voxel::FluidKind::Water,
                    replaceable: true,
                    displaces_other_fluids: false,
                    collision: crate::voxel::FluidCollisionPolicy::SurfaceOnly,
                });
            }
            let block_id = NamespacedId::parse(&format!("test:render_class_{index}")).unwrap();
            registry
                .register(BlockStateDefinition {
                    block_id: block_id.clone(),
                    properties: BTreeMap::new(),
                    capabilities,
                })
                .unwrap();

            let bounds = DimensionBounds::new(-64, 320).unwrap();
            let mut chunks = (0..8)
                .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
                .collect::<Vec<_>>();
            chunks[0]
                .set_block_state_registered(
                    BlockPosition { x: 1, y: 1, z: 1 },
                    BlockStateKey::new(block_id, std::iter::empty::<(String, String)>()).unwrap(),
                    &registry,
                )
                .unwrap();
            let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
            let result = build_voxel_region_render_only(
                &region,
                &registry,
                DVec3::ZERO,
                |_state, face, _maps| Ok(format!("{face:?}")),
            );
            let Err(error) = result else {
                panic!("{render_class:?} must not silently fall through to opaque rendering");
            };
            assert!(
                error.contains(&format!("{render_class:?} materials")),
                "unsupported render class must identify its missing material pipeline: {error}"
            );
        }
    }

    #[test]
    fn pinned_1_19_2_bedrock_and_dirt_variants_render_from_catalogue_data() {
        let cases = [
            (
                "minecraft:bedrock",
                vec![
                    BlockModelTransform::default(),
                    BlockModelTransform {
                        mirror_u: true,
                        ..Default::default()
                    },
                    BlockModelTransform {
                        y_rotation_degrees: 180,
                        ..Default::default()
                    },
                    BlockModelTransform {
                        y_rotation_degrees: 180,
                        mirror_u: true,
                        ..Default::default()
                    },
                ],
            ),
            (
                "minecraft:dirt",
                [0, 90, 180, 270]
                    .map(|y_rotation_degrees| BlockModelTransform {
                        y_rotation_degrees,
                        ..Default::default()
                    })
                    .to_vec(),
            ),
        ];

        for (block_id, expected_transforms) in cases {
            for (variant_index, expected_transform) in expected_transforms.into_iter().enumerate() {
                let (output, position, actual_transform) =
                    render_catalogue_variant(block_id, variant_index);
                assert_eq!(actual_transform, expected_transform);
                assert_mesh_faces_and_uv(&output, block_id, position, actual_transform, None);
            }
        }
    }

    #[test]
    fn pinned_1_19_2_sand_variants_remain_unresolved_and_not_registerable() {
        let catalogue: serde_json::Value =
            serde_json::from_str(include_str!("../../data/voxel_block_catalogue.json"))
                .expect("pinned 1.19.2 voxel catalogue must parse");

        for block_id in ["minecraft:sand", "minecraft:red_sand"] {
            let entry = catalogue["entries"]
                .as_array()
                .expect("voxel catalogue entries must be an array")
                .iter()
                .find(|entry| entry["block_id"].as_str() == Some(block_id))
                .unwrap_or_else(|| panic!("pinned catalogue entry missing for {block_id}"));
            assert_eq!(
                entry["status"].as_str(),
                Some("unresolved"),
                "{block_id} must remain outside runtime candidate admission"
            );

            let definition: BlockStateDefinition =
                serde_json::from_value(entry["definition"].clone()).unwrap_or_else(|error| {
                    panic!("{block_id} definition must deserialize: {error}")
                });
            assert!(
                !definition.capabilities.behavior.is_registerable(),
                "{block_id} gravity/falling behavior must remain blocked until its owner lifecycle exists"
            );

            let mut registry = BlockStateRegistry::new();
            let error = registry
                .register(definition)
                .expect_err("unresolved sand identities must not enter the runtime state registry");
            assert!(
                error.contains("not admitted for runtime registration"),
                "{block_id} must preserve the explicit runtime admission guard: {error}"
            );
        }
    }

    #[test]
    fn model_x_y_composition_and_uv_lock_match_discrete_cube_face_frames() {
        // Exercise all 16 vanilla quarter-turn compositions against an independent integer-axis
        // reference, including transformed face planes and outward triangle winding.
        for x_rotation_degrees in [0, 90, 180, 270] {
            for y_rotation_degrees in [0, 90, 180, 270] {
                let transform = BlockModelTransform {
                    x_rotation_degrees,
                    y_rotation_degrees,
                    ..Default::default()
                };
                let (output, position) = render_one_variant("test:xy_transform", &[transform], 0);
                assert_mesh_faces_and_uv(&output, "test:xy_transform", position, transform, None);
            }
        }

        // Derived against FaceBakery's pinned BlockMath UV-lock transform for Ry(-90).
        let uv_lock_turns = [
            (BlockFace::Down, 3),
            (BlockFace::Up, 1),
            (BlockFace::North, 0),
            (BlockFace::South, 0),
            (BlockFace::West, 1),
            (BlockFace::East, 3),
        ];
        let uv_lock_transform = BlockModelTransform {
            y_rotation_degrees: 90,
            uv_lock: true,
            ..Default::default()
        };
        let (uv_output, uv_position) = render_one_variant("test:uv_lock", &[uv_lock_transform], 0);
        assert_mesh_faces_and_uv(
            &uv_output,
            "test:uv_lock",
            uv_position,
            uv_lock_transform,
            Some(&uv_lock_turns),
        );

        // X=90 then Y=90 leaves each model-face UV frame aligned with its world face frame.
        let xy_uv_lock_turns = [
            (BlockFace::Down, 0),
            (BlockFace::Up, 0),
            (BlockFace::North, 0),
            (BlockFace::South, 0),
            (BlockFace::West, 0),
            (BlockFace::East, 0),
        ];
        let xy_uv_lock_transform = BlockModelTransform {
            x_rotation_degrees: 90,
            y_rotation_degrees: 90,
            uv_lock: true,
            ..Default::default()
        };
        let (xy_uv_output, xy_uv_position) =
            render_one_variant("test:xy_uv_lock", &[xy_uv_lock_transform], 0);
        assert_mesh_faces_and_uv(
            &xy_uv_output,
            "test:xy_uv_lock",
            xy_uv_position,
            xy_uv_lock_transform,
            Some(&xy_uv_lock_turns),
        );
    }

    #[test]
    fn actual_mesh_builder_hides_both_faces_across_source_chunk_boundary() {
        let registry = fixture_registry();
        let region = full_tile_with_boundary_pair();
        let output =
            build_voxel_region(&region, &registry, DVec3::ZERO, |state, _face, _texture| {
                Ok(state.block_id.path().to_owned())
            })
            .unwrap();

        assert_eq!(output.block_count, 2);
        assert_eq!(output.visible_face_count, 10);
        assert_eq!(output.collider_shapes.len(), 2);
        assert_eq!(output.meshes.len(), 2);
        assert_eq!(output.meshes[0].0, [0, 0]);
        assert_eq!(output.meshes[1].0, [1, 0]);
        for (_, _, mesh) in &output.meshes {
            let positions = mesh
                .attribute(bevy::mesh::Mesh::ATTRIBUTE_POSITION)
                .unwrap();
            assert_eq!(positions.len(), 20);
            assert_eq!(mesh.indices().unwrap().len(), 30);
        }
    }

    #[test]
    fn render_only_outputs_are_chunk_local_but_keep_cross_chunk_occlusion() {
        let registry = fixture_registry();
        let region = full_tile_with_boundary_pair();
        for target_chunk in [[0, 0], [1, 0]] {
            let output = build_voxel_source_chunk_render_only(
                &region,
                &registry,
                DVec3::ZERO,
                target_chunk,
                |_state, _face, _texture| Ok("stone".to_owned()),
            )
            .unwrap();

            assert_eq!(output.block_count, 1);
            assert_eq!(output.visible_face_count, 5);
            assert_eq!(output.meshes.len(), 1);
            assert_eq!(output.meshes[0].0, target_chunk);
            let positions = output.meshes[0]
                .2
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap();
            assert_eq!(positions.len(), 20);
            assert_eq!(output.meshes[0].2.indices().unwrap().len(), 30);
        }
    }

    #[test]
    fn avian_physics_stops_a_dynamic_body_on_the_registered_voxel_collider() {
        let registry = fixture_registry();
        let region = full_tile_with_boundary_pair();
        let output =
            build_voxel_region(&region, &registry, DVec3::ZERO, |state, _face, _texture| {
                Ok(state.block_id.path().to_owned())
            })
            .unwrap();
        assert_eq!(output.collider_shapes.len(), 2);

        let voxel_shapes = output.collider_shapes;
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            PhysicsPlugins::default(),
            bevy::asset::AssetPlugin::default(),
            bevy::mesh::MeshPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 120.0,
        )))
        .insert_resource(Time::<Fixed>::from_hz(120.0))
        .insert_resource(SubstepCount(16))
        .insert_resource(Gravity(Vec3::ZERO))
        .add_systems(Startup, move |mut commands: Commands| {
            let body = commands
                .spawn((RigidBody::Static, Transform::default()))
                .id();
            for (position, rotation, collider) in voxel_shapes.iter().cloned() {
                commands.spawn((
                    collider,
                    Transform::from_translation(position).with_rotation(rotation),
                    ChildOf(body),
                ));
            }
            commands.spawn((
                VoxelCollisionProbe,
                RigidBody::Dynamic,
                Transform::from_xyz(15.5, 27.0, 8.5),
                Collider::sphere(0.25),
                Mass(1.0),
                LinearVelocity(Vec3::NEG_Y * 4.0),
            ));
        });
        app.finish();
        app.update();

        let mut child_colliders = app
            .world_mut()
            .query_filtered::<
                (&avian3d::prelude::ColliderOf, &ChildOf),
                (With<Collider>, With<ChildOf>),
            >();
        assert_eq!(
            child_colliders.iter(app.world()).count(),
            2,
            "Avian should attach each voxel collider child to its parent rigid body"
        );

        for _ in 0..90 {
            app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
                1.0 / 120.0,
            )));
            app.update();
        }

        let mut query = app
            .world_mut()
            .query_filtered::<(&Position, &LinearVelocity), With<VoxelCollisionProbe>>();
        let (position, velocity) = query
            .iter(app.world())
            .next()
            .expect("the dynamic collision probe must remain in the Avian world");
        assert!(
            position.0.y >= 25.20,
            "dynamic body penetrated the top of the voxel collider: position={:?}",
            position.0
        );
        assert!(
            velocity.0.y.abs() < 0.25,
            "dynamic body was not stopped by the voxel collider: velocity={:?}",
            velocity.0
        );
    }

    #[test]
    fn adjacent_128_metre_regions_cull_shared_faces_without_sharing_collision_ownership() {
        let registry = fixture_registry();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut left_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let mut right_chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([8 + x, z], bounds).unwrap()))
            .collect::<Vec<_>>();

        let left_position = crate::voxel::BlockPosition {
            x: 127,
            y: 24,
            z: 8,
        };
        let right_position = crate::voxel::BlockPosition {
            x: 128,
            y: 24,
            z: 8,
        };
        left_chunks[7]
            .set_block_state_registered(
                left_position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        right_chunks[0]
            .set_block_state_registered(
                right_position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();

        let left_halo = right_chunks
            .iter()
            .filter(|chunk| chunk.chunk_coord[0] == 8)
            .cloned()
            .collect::<Vec<_>>();
        let right_halo = left_chunks
            .iter()
            .filter(|chunk| chunk.chunk_coord[0] == 7)
            .cloned()
            .collect::<Vec<_>>();
        let left_region = VoxelChunkRegion::new([0, 0], [0, 0], left_chunks)
            .unwrap()
            .with_boundary_chunks(left_halo)
            .unwrap();
        let right_region = VoxelChunkRegion::new([1, 0], [8, 0], right_chunks)
            .unwrap()
            .with_boundary_chunks(right_halo)
            .unwrap();

        assert_eq!(left_region.source_chunk_count(), 64);
        assert_eq!(right_region.source_chunk_count(), 64);
        assert_eq!(left_region.boundary_chunk_count(), 8);
        assert_eq!(right_region.boundary_chunk_count(), 8);
        assert_eq!(left_region.source_chunk([8, 0]), None);
        assert_eq!(right_region.source_chunk([7, 0]), None);

        let left = build_voxel_region(&left_region, &registry, DVec3::ZERO, |state, _, _| {
            Ok(state.block_id.path().to_owned())
        })
        .unwrap();
        let right = build_voxel_region(
            &right_region,
            &registry,
            DVec3::new(128.0, 0.0, 0.0),
            |state, _, _| Ok(state.block_id.path().to_owned()),
        )
        .unwrap();

        assert_eq!(left.block_count, 1);
        assert_eq!(right.block_count, 1);
        assert_eq!(left.visible_face_count, 5);
        assert_eq!(right.visible_face_count, 5);
        assert_eq!(left.collider_shapes.len(), 1);
        assert_eq!(right.collider_shapes.len(), 1);
    }

    #[test]
    fn collision_shape_build_is_independent_from_render_model_geometry() {
        let mut registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let mut capabilities = registry.definition(&stone_id).unwrap().capabilities.clone();
        // A visible full-cube render model with no collision proves the two outputs are independent.
        capabilities.collision = CollisionShape::None;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:flower").unwrap(),
                properties: Default::default(),
                capabilities,
            })
            .unwrap();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 1, y: 1, z: 1 },
                BlockStateKey::simple("test:flower").unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let output = build_voxel_region(&region, &registry, DVec3::ZERO, |state, _, _| {
            Ok(state.block_id.path().to_owned())
        })
        .unwrap();
        assert_eq!(output.block_count, 1);
        assert_eq!(output.visible_face_count, 6);
        assert_eq!(output.collider_shapes.len(), 0);
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuReadbackCapture {
        entity: Option<Entity>,
        data: Arc<Mutex<Option<Vec<u8>>>>,
    }

    fn capture_voxel_gpu_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        capture: Res<VoxelGpuReadbackCapture>,
    ) {
        if capture.entity == Some(event.entity) {
            *capture
                .data
                .lock()
                .expect("voxel GPU readback capture mutex poisoned") = Some(event.data.clone());
        }
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuIndirectReadbackTargets {
        indexed: bevy::asset::Handle<bevy::render::storage::ShaderBuffer>,
        batch_sets: bevy::asset::Handle<bevy::render::storage::ShaderBuffer>,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuIndirectReadbackCapture {
        indexed_entity: Entity,
        batch_sets_entity: Entity,
        indexed_data: Arc<Mutex<Option<Vec<u8>>>>,
        batch_sets_data: Arc<Mutex<Option<Vec<u8>>>>,
    }

    #[derive(Clone, Copy, Debug, Default)]
    struct VoxelGpuIndirectCopyFrame {
        indexed_source_bytes: usize,
        indexed_copy_bytes: usize,
        batch_sets_source_bytes: usize,
        batch_sets_copy_bytes: usize,
        copies_issued: usize,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuIndirectCopyDiagnostics(Arc<Mutex<VoxelGpuIndirectCopyFrame>>);

    fn capture_voxel_indirect_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        capture: Res<VoxelGpuIndirectReadbackCapture>,
    ) {
        if event.entity == capture.indexed_entity {
            *capture
                .indexed_data
                .lock()
                .expect("voxel indexed indirect readback mutex poisoned") =
                Some(event.data.clone());
        } else if event.entity == capture.batch_sets_entity {
            *capture
                .batch_sets_data
                .lock()
                .expect("voxel batch-set readback mutex poisoned") = Some(event.data.clone());
        }
    }

    fn copy_voxel_indirect_parameters_to_readback(
        indirect_parameters: Res<
            bevy::render::batching::gpu_preprocessing::IndirectParametersBuffers,
        >,
        targets: Res<VoxelGpuIndirectReadbackTargets>,
        gpu_buffers: Res<
            bevy::render::render_asset::RenderAssets<bevy::render::storage::GpuShaderBuffer>,
        >,
        diagnostics: Res<VoxelGpuIndirectCopyDiagnostics>,
        mut context: bevy::render::renderer::RenderContext,
    ) {
        let mut frame = VoxelGpuIndirectCopyFrame::default();
        if let Some(phase) = indirect_parameters.get(&std::any::TypeId::of::<
            bevy::core_pipeline::core_3d::Opaque3d,
        >()) {
            if let (Some(source), Some(destination)) = (
                phase.indexed.data_buffer(),
                gpu_buffers.get(&targets.indexed),
            ) {
                frame.indexed_source_bytes = source.size() as usize;
                frame.indexed_copy_bytes = source
                    .size()
                    .min(destination.buffer.size())
                    .next_multiple_of(4) as usize;
                if frame.indexed_copy_bytes > 0 {
                    context.command_encoder().copy_buffer_to_buffer(
                        source,
                        0,
                        &destination.buffer,
                        0,
                        frame.indexed_copy_bytes as u64,
                    );
                    frame.copies_issued += 1;
                }
            }
            if let (Some(source), Some(destination)) = (
                phase.indexed.batch_sets_buffer(),
                gpu_buffers.get(&targets.batch_sets),
            ) {
                frame.batch_sets_source_bytes = source.size() as usize;
                frame.batch_sets_copy_bytes = source
                    .size()
                    .min(destination.buffer.size())
                    .next_multiple_of(4) as usize;
                if frame.batch_sets_copy_bytes > 0 {
                    context.command_encoder().copy_buffer_to_buffer(
                        source,
                        0,
                        &destination.buffer,
                        0,
                        frame.batch_sets_copy_bytes as u64,
                    );
                    frame.copies_issued += 1;
                }
            }
        }
        *diagnostics
            .0
            .lock()
            .expect("voxel indirect copy diagnostics mutex poisoned") = frame;
    }

    const VOXEL_MESH_UNIFORM_PROBE_BYTES: u64 = 16 * 1024;

    const VOXEL_MESH_UNIFORM_PROBE_SHADER: &str = r#"
struct WordBuffer {
    words: array<u32>,
};

@group(0) @binding(0)
var<storage, read> source_buffer: WordBuffer;

@group(0) @binding(1)
var<storage, read_write> destination_buffer: WordBuffer;

@compute @workgroup_size(64)
fn copy_mesh_uniform_words(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    if (index < arrayLength(&source_buffer.words)
        && index < arrayLength(&destination_buffer.words)) {
        destination_buffer.words[index] = source_buffer.words[index];
    }
}
"#;

    #[derive(Resource, Clone)]
    struct VoxelGpuMeshUniformProbeTarget {
        buffer: bevy::asset::Handle<bevy::render::storage::ShaderBuffer>,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuMeshUniformProbeCapture {
        entity: Entity,
        data: Arc<Mutex<Option<Vec<u8>>>>,
    }

    fn capture_voxel_mesh_uniform_probe_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        capture: Res<VoxelGpuMeshUniformProbeCapture>,
    ) {
        if event.entity == capture.entity {
            *capture
                .data
                .lock()
                .expect("voxel MeshUniform probe readback mutex poisoned") =
                Some(event.data.clone());
        }
    }

    #[derive(Resource)]
    struct VoxelGpuMeshUniformProbePipeline {
        bind_group_layout: bevy::render::render_resource::BindGroupLayout,
        pipeline: bevy::render::render_resource::ComputePipeline,
    }

    fn initialize_voxel_mesh_uniform_probe_pipeline(
        mut commands: Commands,
        render_device: Res<bevy::render::renderer::RenderDevice>,
    ) {
        let bind_group_layout = render_device.create_bind_group_layout(
            "voxel MeshUniform probe bind group layout",
            &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        );
        let shader =
            render_device.create_and_validate_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("voxel MeshUniform probe copy shader"),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                    VOXEL_MESH_UNIFORM_PROBE_SHADER,
                )),
            });
        let pipeline_layout =
            render_device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("voxel MeshUniform probe pipeline layout"),
                bind_group_layouts: &[Some(&bind_group_layout)],
                immediate_size: 0,
            });
        let pipeline = render_device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("voxel MeshUniform probe compute pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("copy_mesh_uniform_words"),
            compilation_options: Default::default(),
            cache: None,
        });
        commands.insert_resource(VoxelGpuMeshUniformProbePipeline {
            bind_group_layout,
            pipeline,
        });
    }

    fn copy_voxel_mesh_uniforms_to_readback(
        preprocess_diagnostics: VoxelGpuPreprocessDiagnosticParams,
        targets: Res<VoxelGpuMeshUniformProbeTarget>,
        gpu_buffers: Res<
            bevy::render::render_asset::RenderAssets<bevy::render::storage::GpuShaderBuffer>,
        >,
        pipeline: Res<VoxelGpuMeshUniformProbePipeline>,
        render_device: Res<bevy::render::renderer::RenderDevice>,
        mut context: bevy::render::renderer::RenderContext,
    ) {
        let Some(instance_buffers) = preprocess_diagnostics.instance_buffers.as_deref() else {
            return;
        };
        let Some(phase_buffers) =
            instance_buffers
                .phase_instance_buffers
                .get(&std::any::TypeId::of::<
                    bevy::core_pipeline::core_3d::Opaque3d,
                >())
        else {
            return;
        };
        let Some(source) = phase_buffers.data_buffer.buffer() else {
            return;
        };
        let Some(destination) = gpu_buffers.get(&targets.buffer) else {
            return;
        };
        let copy_bytes = source.size().min(destination.buffer.size());
        if copy_bytes < 4 {
            return;
        }

        let bind_group = render_device.create_bind_group(
            "voxel MeshUniform probe copy bind group",
            &pipeline.bind_group_layout,
            &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: source.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: destination.buffer.as_entire_binding(),
                },
            ],
        );
        let mut pass = context
            .command_encoder()
            .begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("voxel MeshUniform probe copy pass"),
                timestamp_writes: None,
            });
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(((copy_bytes / 4).div_ceil(64)) as u32, 1, 1);
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuViewUniformProbeTarget {
        buffer: bevy::asset::Handle<bevy::render::storage::ShaderBuffer>,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuViewUniformProbeCapture {
        entity: Entity,
        data: Arc<Mutex<Option<Vec<u8>>>>,
    }

    fn capture_voxel_view_uniform_probe_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        capture: Res<VoxelGpuViewUniformProbeCapture>,
    ) {
        if event.entity == capture.entity {
            *capture
                .data
                .lock()
                .expect("voxel view-uniform probe readback mutex poisoned") =
                Some(event.data.clone());
        }
    }

    fn enable_voxel_view_uniform_copy(mut view_uniforms: ResMut<bevy::render::view::ViewUniforms>) {
        view_uniforms
            .uniforms
            .add_usages(bevy::render::render_resource::BufferUsages::COPY_SRC);
    }

    fn copy_voxel_view_uniform_to_readback(
        views: Query<
            &bevy::render::view::ViewUniformOffset,
            With<bevy::render::camera::ExtractedCamera>,
        >,
        view_uniforms: Res<bevy::render::view::ViewUniforms>,
        targets: Res<VoxelGpuViewUniformProbeTarget>,
        gpu_buffers: Res<
            bevy::render::render_asset::RenderAssets<bevy::render::storage::GpuShaderBuffer>,
        >,
        mut context: bevy::render::renderer::RenderContext,
    ) {
        let Some(view_offset) = views.iter().next() else {
            return;
        };
        let Some(source) = view_uniforms.uniforms.buffer() else {
            return;
        };
        let Some(destination) = gpu_buffers.get(&targets.buffer) else {
            return;
        };
        let copy_bytes =
            <bevy::render::view::ViewUniform as bevy::render::render_resource::ShaderType>::min_size()
                .get();
        let source_offset = u64::from(view_offset.offset);
        if source_offset.saturating_add(copy_bytes) > source.size()
            || copy_bytes > destination.buffer.size()
        {
            return;
        }
        context.command_encoder().copy_buffer_to_buffer(
            source,
            source_offset,
            &destination.buffer,
            0,
            copy_bytes,
        );
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuDepthSampleProbeTarget {
        buffer: bevy::asset::Handle<bevy::render::storage::ShaderBuffer>,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuDepthSampleProbeCapture {
        entity: Entity,
        data: Arc<Mutex<Option<Vec<u8>>>>,
    }

    fn capture_voxel_depth_sample_probe_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        capture: Res<VoxelGpuDepthSampleProbeCapture>,
    ) {
        if event.entity == capture.entity {
            *capture
                .data
                .lock()
                .expect("voxel depth-sample probe readback mutex poisoned") =
                Some(event.data.clone());
        }
    }

    fn copy_voxel_depth_sample_to_readback(
        views: Query<
            (
                &bevy::render::view::ExtractedView,
                &bevy::render::view::ViewDepthStencilTexture,
            ),
            With<bevy::render::camera::ExtractedCamera>,
        >,
        targets: Res<VoxelGpuDepthSampleProbeTarget>,
        gpu_buffers: Res<
            bevy::render::render_asset::RenderAssets<bevy::render::storage::GpuShaderBuffer>,
        >,
        mut context: bevy::render::renderer::RenderContext,
        mut logged: Local<bool>,
    ) {
        let Some((view, depth)) = views.iter().next() else {
            return;
        };
        let destination = match gpu_buffers.get(&targets.buffer) {
            Some(destination) => destination,
            None => return,
        };
        let clip_from_world = view
            .clip_from_world
            .unwrap_or_else(|| view.clip_from_view * view.world_from_view.to_matrix().inverse());
        let clip = clip_from_world * Vec3::new(6.0, 0.375, 2.25).extend(1.0);
        if !clip.w.is_finite() || clip.w <= 0.0 {
            return;
        }
        let ndc = clip.truncate() / clip.w;
        let viewport = view.viewport;
        let x = (viewport.x as f32 + (ndc.x * 0.5 + 0.5) * viewport.z as f32)
            .floor()
            .clamp(0.0, depth.texture().width().saturating_sub(1) as f32) as u32;
        let y = (viewport.y as f32 + (0.5 - ndc.y * 0.5) * viewport.w as f32)
            .floor()
            .clamp(0.0, depth.texture().height().saturating_sub(1) as f32) as u32;
        if !*logged {
            eprintln!(
                "[VOXEL DEPTH ATTACHMENT] format={:?} size={}x{} viewport={viewport:?} sample_pixel=({x},{y}) sample_ndc={ndc:?} clear=0.0 reverse_z=true pipeline_compare=GreaterEqual opaque_depth_write=true",
                depth.texture().format(),
                depth.texture().width(),
                depth.texture().height(),
            );
            *logged = true;
        }
        let mut source = depth.texture().as_image_copy();
        source.origin = wgpu::Origin3d { x: 0, y: 0, z: 0 };
        source.aspect = wgpu::TextureAspect::DepthOnly;
        context.command_encoder().copy_texture_to_buffer(
            source,
            wgpu::TexelCopyBufferInfo {
                buffer: &destination.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(TARGET_EDGE * 4),
                    rows_per_image: Some(TARGET_EDGE),
                },
            },
            wgpu::Extent3d {
                width: TARGET_EDGE,
                height: TARGET_EDGE,
                depth_or_array_layers: 1,
            },
        );
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuMainTextureProbeTarget {
        image: bevy::asset::Handle<bevy::image::Image>,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuMainTextureProbeCapture {
        entity: Entity,
        data: Arc<Mutex<Option<Vec<u8>>>>,
    }

    fn capture_voxel_main_texture_probe_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        capture: Res<VoxelGpuMainTextureProbeCapture>,
    ) {
        if event.entity == capture.entity {
            *capture
                .data
                .lock()
                .expect("voxel main-texture probe readback mutex poisoned") =
                Some(event.data.clone());
        }
    }

    fn copy_voxel_main_texture_to_probe(
        view_targets: Query<
            &bevy::render::view::ViewTarget,
            With<bevy::render::camera::ExtractedCamera>,
        >,
        target: Res<VoxelGpuMainTextureProbeTarget>,
        gpu_images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
        mut context: bevy::render::renderer::RenderContext,
    ) {
        let Some(view_target) = view_targets.iter().next() else {
            return;
        };
        let Some(destination) = gpu_images.get(&target.image) else {
            return;
        };
        let source = view_target.main_texture();
        if source.format() != destination.texture.format()
            || source.width() != destination.texture.width()
            || source.height() != destination.texture.height()
        {
            return;
        }

        context.command_encoder().copy_texture_to_texture(
            source.as_image_copy(),
            destination.texture.as_image_copy(),
            wgpu::Extent3d {
                width: source.width(),
                height: source.height(),
                depth_or_array_layers: 1,
            },
        );
    }

    #[derive(Clone, Debug, Default)]
    struct VoxelGpuDrawCommandCount {
        stage: &'static str,
        calls: usize,
        successes: usize,
        skips: usize,
        failures: usize,
        last_failure: Option<&'static str>,
    }

    #[derive(Resource, Clone, Default)]
    struct VoxelGpuDrawCommandDiagnostics(Arc<Mutex<Vec<VoxelGpuDrawCommandCount>>>);

    struct ObserveVoxelRenderCommand<C>(std::marker::PhantomData<C>);

    impl<P, C> bevy::render::render_phase::RenderCommand<P> for ObserveVoxelRenderCommand<C>
    where
        P: bevy::render::render_phase::PhaseItem,
        C: bevy::render::render_phase::RenderCommand<P>,
        C::Param: bevy::ecs::system::ReadOnlySystemParam,
    {
        type Param = (
            C::Param,
            bevy::ecs::system::lifetimeless::SRes<VoxelGpuDrawCommandDiagnostics>,
        );
        type ViewQuery = C::ViewQuery;
        type ItemQuery = C::ItemQuery;

        fn render<'w>(
            item: &P,
            view: bevy::ecs::query::ROQueryItem<'w, '_, Self::ViewQuery>,
            entity: Option<bevy::ecs::query::ROQueryItem<'w, '_, Self::ItemQuery>>,
            (param, diagnostics): bevy::ecs::system::SystemParamItem<'w, '_, Self::Param>,
            pass: &mut bevy::render::render_phase::TrackedRenderPass<'w>,
        ) -> bevy::render::render_phase::RenderCommandResult {
            let result = C::render(item, view, entity, param, pass);
            let mut records = diagnostics
                .into_inner()
                .0
                .lock()
                .expect("voxel draw-command diagnostics mutex poisoned");
            let stage = std::any::type_name::<C>();
            let record =
                if let Some(record) = records.iter_mut().find(|record| record.stage == stage) {
                    record
                } else {
                    records.push(VoxelGpuDrawCommandCount {
                        stage,
                        ..Default::default()
                    });
                    records
                        .last_mut()
                        .expect("just inserted draw-command record")
                };
            record.calls += 1;
            match &result {
                bevy::render::render_phase::RenderCommandResult::Success => {
                    record.successes += 1;
                }
                bevy::render::render_phase::RenderCommandResult::Skip => {
                    record.skips += 1;
                }
                bevy::render::render_phase::RenderCommandResult::Failure(reason) => {
                    record.failures += 1;
                    record.last_failure = Some(reason);
                }
            }
            result
        }
    }

    type VoxelObservedDrawMaterial = (
        ObserveVoxelRenderCommand<bevy::render::render_phase::SetItemPipeline>,
        ObserveVoxelRenderCommand<bevy::pbr::SetMeshViewBindGroup<0>>,
        ObserveVoxelRenderCommand<bevy::pbr::SetMeshViewBindingArrayBindGroup<1>>,
        ObserveVoxelRenderCommand<bevy::pbr::SetMeshBindGroup<2>>,
        ObserveVoxelRenderCommand<
            bevy::pbr::SetMaterialBindGroup<{ bevy::pbr::MATERIAL_BIND_GROUP_INDEX }>,
        >,
        ObserveVoxelRenderCommand<bevy::pbr::DrawMesh>,
    );

    #[derive(Clone, Copy, Debug, Default)]
    pub(super) struct VoxelGpuOpaquePhaseFrame {
        views: usize,
        view_targets: usize,
        multidrawable_batch_sets: usize,
        batchable_bins: usize,
        unbatchable_bins: usize,
        non_empty_opaque_phases: usize,
        gpu_mesh_input_count: usize,
        finite_input_transforms: usize,
        red_control_input_matches: usize,
        red_control_input_index: u32,
        red_control_input_draw: [u32; 4],
        bevy_control_input_draw: [u32; 4],
        first_mesh_input_draws: [[[u32; 4]; 32]; 2],
        first_input_translation: [f32; 3],
        gpu_mesh_output_count: usize,
        direct_preprocess_work_items: usize,
        indexed_preprocess_work_items: usize,
        non_indexed_preprocess_work_items: usize,
        indexed_indirect_build_batches: usize,
        non_indexed_indirect_build_batches: usize,
        camera_world_position: [f32; 3],
        camera_world_forward: [f32; 3],
        red_control_clip: [f32; 4],
        pub(super) ready_pipelines: usize,
        pub(super) queued_pipelines: usize,
        pub(super) creating_pipelines: usize,
        pub(super) failed_pipelines: usize,
        opaque_phase_views: usize,
        alpha_mask_phase_views: usize,
        extracted_camera_views: usize,
        depth_texture_views: usize,
        view_uniform_offset_views: usize,
        view_preprocess_bind_groups: usize,
        view_mesh_bind_groups: usize,
        no_indirect_drawing_views: usize,
        entities_with_metadata_slab: usize,
        entities_using_fallback_metadata_slab: usize,
        draw_functions_total: usize,
        draw_functions_resolved: usize,
        draw_functions_missing: usize,
        views_with_preprocess_bind_groups: usize,
        preprocess_pipeline_resource_present: bool,
        mesh_bind_groups_resource_present: bool,
        opaque_mesh_bind_group_phase_present: bool,
        mesh_view_bind_group_views: usize,
        // Bevy 0.20's GPU multidrawable entities are not stored in
        // batchable_meshes. These counts are sourced from RenderVisibleEntities,
        // so they cover both GPU multidrawable and CPU-batch paths.
        visible_mesh_candidates: usize,
        visible_mesh_assets: usize,
        visible_render_meshes: usize,
        visible_vertex_slices: usize,
        visible_index_slices: usize,
        pub(super) visible_material_instances: usize,
        pub(super) visible_prepared_materials: usize,
        pub(super) visible_material_bind_groups: usize,
        queued_entities: usize,
        entities_with_mesh_asset: usize,
        entities_with_render_mesh: usize,
        entities_with_vertex_slice: usize,
        entities_with_index_slice: usize,
        indexed_mesh_count: usize,
        total_mesh_indices: usize,
        max_mesh_indices: usize,
        entities_with_mesh_material_instance: usize,
        prepared_material_assets: usize,
        material_bind_group_allocators: usize,
        entities_with_prepared_material: usize,
        entities_with_material_allocator: usize,
        entities_with_material_slab: usize,
        entities_with_material_bind_group_ready: usize,
        entities_with_mesh_bind_group: usize,
        preprocess_compute_total: usize,
        preprocess_compute_ready: usize,
        preprocess_compute_queued: usize,
        preprocess_compute_creating: usize,
        preprocess_compute_failed: usize,
        preprocess_compute_unregistered: usize,
    }

    #[derive(Resource, Clone)]
    pub(super) struct VoxelGpuOpaquePhaseDiagnostics(
        pub(super) Arc<Mutex<Vec<VoxelGpuOpaquePhaseFrame>>>,
    );

    #[derive(bevy::ecs::system::SystemParam)]
    pub(super) struct VoxelGpuMaterialDiagnosticParams<'w> {
        instances: Res<'w, bevy::pbr::RenderMaterialInstances>,
        prepared: Res<
            'w,
            bevy::render::erased_render_asset::ErasedRenderAssets<bevy::pbr::PreparedMaterial>,
        >,
        allocators: Res<'w, bevy::render::material_bind_groups::MaterialBindGroupAllocators>,
    }

    #[derive(bevy::ecs::system::SystemParam)]
    pub(super) struct VoxelGpuMeshDiagnosticParams<'w> {
        instances: Res<'w, bevy::pbr::RenderMeshInstances>,
        assets: Res<'w, bevy::render::render_asset::RenderAssets<bevy::render::mesh::RenderMesh>>,
        allocator: Res<'w, bevy::render::mesh::allocator::MeshAllocator>,
        metadata_fallback: Res<'w, bevy::render::mesh::MeshMetadataFallbackBuffer>,
    }

    #[derive(bevy::ecs::system::SystemParam)]
    pub(super) struct VoxelGpuPreprocessDiagnosticParams<'w> {
        instance_buffers: Option<
            Res<
                'w,
                bevy::render::batching::gpu_preprocessing::BatchedInstanceBuffers<
                    bevy::pbr::MeshUniform,
                    bevy::pbr::MeshInputUniform,
                >,
            >,
        >,
        indirect_metadata:
            Res<'w, bevy::render::batching::gpu_preprocessing::BuildIndirectParametersMetadata>,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuCore3dScheduleRuns(Arc<Mutex<usize>>);

    #[derive(Resource, Clone)]
    struct VoxelGpuOpaquePassRuns(Arc<Mutex<usize>>);

    #[derive(Clone, Copy, Debug, Default)]
    struct VoxelGpuUpscalingFrame {
        view_targets: usize,
        output_attachments: usize,
        upscaling_pipelines: usize,
        actual_camera_position: [f32; 3],
        actual_viewport: [u32; 4],
        actual_red_control_clip: [f32; 4],
        blit_pipeline_matches: usize,
        blit_pipeline_ready: usize,
        blit_pipeline_queued: usize,
        blit_pipeline_creating: usize,
        blit_pipeline_failed: usize,
    }

    #[derive(Resource, Clone)]
    struct VoxelGpuUpscalingDiagnostics(Arc<Mutex<VoxelGpuUpscalingFrame>>);

    fn capture_voxel_upscaling_state(
        views: Query<(
            &bevy::render::view::ViewTarget,
            &bevy::render::view::ExtractedView,
            Option<&bevy::core_pipeline::upscaling::ViewUpscalingPipeline>,
        )>,
        pipelines: Res<bevy::render::render_resource::PipelineCache>,
        diagnostics: Res<VoxelGpuUpscalingDiagnostics>,
    ) {
        use bevy::render::render_resource::{CachedPipelineState, PipelineDescriptor};

        let mut frame = VoxelGpuUpscalingFrame::default();
        for (target, extracted_view, pipeline) in &views {
            frame.view_targets += 1;
            frame.output_attachments += usize::from(target.out_texture().is_some());
            frame.upscaling_pipelines += usize::from(pipeline.is_some());
            frame.actual_camera_position = extracted_view.world_from_view.translation().to_array();
            frame.actual_viewport = extracted_view.viewport.to_array();
            let clip_from_world = extracted_view.clip_from_world.unwrap_or_else(|| {
                extracted_view.clip_from_view
                    * bevy::math::Mat4::from(extracted_view.world_from_view.affine().inverse())
            });
            frame.actual_red_control_clip =
                (clip_from_world * bevy::math::Vec4::new(3.0, 0.25, 2.25, 1.0)).to_array();
        }
        for pipeline in pipelines.pipelines() {
            let is_blit = matches!(
                &pipeline.descriptor,
                PipelineDescriptor::RenderPipelineDescriptor(descriptor)
                    if descriptor.label.as_deref() == Some("blit pipeline")
            );
            if !is_blit {
                continue;
            }
            frame.blit_pipeline_matches += 1;
            match &pipeline.state {
                CachedPipelineState::Queued => frame.blit_pipeline_queued += 1,
                CachedPipelineState::Creating(_) => frame.blit_pipeline_creating += 1,
                CachedPipelineState::Ok(_) => frame.blit_pipeline_ready += 1,
                CachedPipelineState::Err(_) => frame.blit_pipeline_failed += 1,
            }
        }
        *diagnostics
            .0
            .lock()
            .expect("voxel GPU upscaling diagnostics mutex poisoned") = frame;
    }

    fn count_voxel_opaque_pass_runs(runs: Res<VoxelGpuOpaquePassRuns>) {
        *runs
            .0
            .lock()
            .expect("voxel opaque pass counter mutex poisoned") += 1;
    }

    fn count_voxel_core3d_schedule_runs(runs: Res<VoxelGpuCore3dScheduleRuns>) {
        *runs
            .0
            .lock()
            .expect("voxel Core3D schedule counter mutex poisoned") += 1;
    }

    fn record_voxel_opaque_pipeline_state(
        pipeline_id: bevy::render::render_resource::CachedRenderPipelineId,
        pipelines: &bevy::render::render_resource::PipelineCache,
        frame: &mut VoxelGpuOpaquePhaseFrame,
    ) {
        use bevy::render::render_resource::CachedPipelineState;

        match pipelines.get_render_pipeline_state(pipeline_id) {
            CachedPipelineState::Queued => frame.queued_pipelines += 1,
            CachedPipelineState::Creating(_) => frame.creating_pipelines += 1,
            CachedPipelineState::Ok(_) => frame.ready_pipelines += 1,
            CachedPipelineState::Err(_) => frame.failed_pipelines += 1,
        }
    }

    fn record_voxel_preprocess_pipeline_state(
        pipeline_id: Option<bevy::render::render_resource::CachedComputePipelineId>,
        pipelines: &bevy::render::render_resource::PipelineCache,
        frame: &mut VoxelGpuOpaquePhaseFrame,
    ) {
        use bevy::render::render_resource::CachedPipelineState;

        frame.preprocess_compute_total += 1;
        let Some(pipeline_id) = pipeline_id else {
            frame.preprocess_compute_unregistered += 1;
            return;
        };
        match pipelines.get_compute_pipeline_state(pipeline_id) {
            CachedPipelineState::Queued => frame.preprocess_compute_queued += 1,
            CachedPipelineState::Creating(_) => frame.preprocess_compute_creating += 1,
            CachedPipelineState::Ok(_) => frame.preprocess_compute_ready += 1,
            CachedPipelineState::Err(_) => frame.preprocess_compute_failed += 1,
        }
    }

    fn record_voxel_preprocess_phase_pipelines(
        phase: &bevy::pbr::PreprocessPhasePipelines,
        pipelines: &bevy::render::render_resource::PipelineCache,
        frame: &mut VoxelGpuOpaquePhaseFrame,
    ) {
        record_voxel_preprocess_pipeline_state(
            phase.reset_indirect_batch_sets.pipeline_id.clone(),
            pipelines,
            frame,
        );
        record_voxel_preprocess_pipeline_state(
            phase
                .gpu_occlusion_culling_build_indexed_indirect_params
                .pipeline_id
                .clone(),
            pipelines,
            frame,
        );
        record_voxel_preprocess_pipeline_state(
            phase
                .gpu_occlusion_culling_build_non_indexed_indirect_params
                .pipeline_id
                .clone(),
            pipelines,
            frame,
        );
    }

    pub(super) fn capture_voxel_opaque_phase_diagnostics(
        phases: Res<
            bevy::render::render_phase::ViewBinnedRenderPhases<
                bevy::core_pipeline::core_3d::Opaque3d,
            >,
        >,
        pipelines: Res<bevy::render::render_resource::PipelineCache>,
        targets: Query<&bevy::render::view::ViewTarget>,
        view_requirements: Query<(
            &bevy::render::view::ExtractedView,
            Option<&bevy::render::camera::ExtractedCamera>,
            Option<&bevy::render::view::ViewDepthStencilTexture>,
            Option<&bevy::render::view::ViewUniformOffset>,
            Option<&bevy::pbr::PreprocessBindGroups>,
            Option<&bevy::pbr::MeshViewBindGroup>,
            Option<&bevy::render::view::NoIndirectDrawing>,
            Option<&bevy::render::view::RenderVisibleEntities>,
        )>,
        alpha_mask_phases: Res<
            bevy::render::render_phase::ViewBinnedRenderPhases<
                bevy::core_pipeline::core_3d::AlphaMask3d,
            >,
        >,
        draw_functions: Res<
            bevy::render::render_phase::DrawFunctions<bevy::core_pipeline::core_3d::Opaque3d>,
        >,
        preprocess_views: Query<
            Has<bevy::pbr::PreprocessBindGroups>,
            With<bevy::render::view::ExtractedView>,
        >,
        preprocess_pipelines: Option<Res<bevy::pbr::PreprocessPipelines>>,
        mesh_bind_groups: Option<Res<bevy::pbr::MeshBindGroups>>,
        mesh_view_bind_groups: Query<
            Has<bevy::pbr::MeshViewBindGroup>,
            With<bevy::render::view::ExtractedView>,
        >,
        mesh_diagnostics: VoxelGpuMeshDiagnosticParams,
        material_diagnostics: VoxelGpuMaterialDiagnosticParams,
        preprocess_diagnostics: VoxelGpuPreprocessDiagnosticParams,
        diagnostics: Res<VoxelGpuOpaquePhaseDiagnostics>,
        adapter_info: Option<Res<bevy::render::renderer::RenderAdapterInfo>>,
        adapter_capture: Option<Res<CandidatePbrAdapterInfo>>,
    ) {
        if let (Some(adapter_info), Some(adapter_capture)) = (adapter_info, adapter_capture) {
            *adapter_capture
                .0
                .lock()
                .expect("flower adapter metadata mutex poisoned") = Some(adapter_info.clone());
        }
        let mut frame = VoxelGpuOpaquePhaseFrame {
            views: phases.len(),
            view_targets: targets.iter().count(),
            prepared_material_assets: material_diagnostics.prepared.iter().count(),
            material_bind_group_allocators: material_diagnostics.allocators.len(),
            ..Default::default()
        };
        for (
            view,
            camera,
            depth,
            uniform_offset,
            preprocess,
            mesh_view,
            no_indirect,
            visible_entities,
        ) in &view_requirements
        {
            let is_opaque_phase_view = phases.contains_key(&view.retained_view_entity);
            frame.opaque_phase_views += usize::from(is_opaque_phase_view);
            frame.alpha_mask_phase_views +=
                usize::from(alpha_mask_phases.contains_key(&view.retained_view_entity));
            frame.extracted_camera_views += usize::from(camera.is_some());
            frame.depth_texture_views += usize::from(depth.is_some());
            frame.view_uniform_offset_views += usize::from(uniform_offset.is_some());
            if is_opaque_phase_view {
                frame.view_preprocess_bind_groups += usize::from(preprocess.is_some());
                frame.view_mesh_bind_groups += usize::from(mesh_view.is_some());
                frame.no_indirect_drawing_views += usize::from(no_indirect.is_some());

                // Bevy 0.20's GPU multidrawable bins keep their entity maps private.
                // Count mesh candidates from the public visibility projection instead
                // of only traversing phase.batchable_meshes.
                if let Some(visible_entities) = visible_entities {
                    for visible_class in visible_entities.classes.values() {
                        for (_, main_entity) in visible_class.iter_visible() {
                            let Some(mesh_asset_id) =
                                mesh_diagnostics.instances.mesh_asset_id(*main_entity)
                            else {
                                continue;
                            };
                            frame.visible_mesh_candidates += 1;
                            frame.visible_mesh_assets += 1;

                            if let Some(render_mesh) = mesh_diagnostics.assets.get(mesh_asset_id) {
                                frame.visible_render_meshes += 1;
                                frame.visible_vertex_slices += usize::from(
                                    mesh_diagnostics
                                        .allocator
                                        .mesh_vertex_slice(&mesh_asset_id)
                                        .is_some(),
                                );
                                if matches!(
                                    render_mesh.buffer_info,
                                    bevy::render::mesh::RenderMeshBufferInfo::Indexed { .. }
                                ) {
                                    frame.visible_index_slices += usize::from(
                                        mesh_diagnostics
                                            .allocator
                                            .mesh_index_slice(&mesh_asset_id)
                                            .is_some(),
                                    );
                                }
                            }

                            if let Some(material_instance) =
                                material_diagnostics.instances.instances.get(main_entity)
                            {
                                frame.visible_material_instances += 1;
                                if let Some(prepared_material) = material_diagnostics
                                    .prepared
                                    .get(material_instance.asset_id)
                                {
                                    frame.visible_prepared_materials += 1;
                                    if material_diagnostics
                                        .allocators
                                        .get(&material_instance.asset_id.type_id())
                                        .and_then(|allocator| {
                                            allocator.get(prepared_material.binding.group)
                                        })
                                        .is_some_and(|slab| slab.bind_group().is_some())
                                    {
                                        frame.visible_material_bind_groups += 1;
                                    }
                                }
                            }
                        }
                    }
                }
                let camera_position = view.world_from_view.translation();
                let camera_forward = view.world_from_view.forward().as_vec3();
                let world_to_view = view.world_from_view.affine().inverse();
                let red_control_view = world_to_view.transform_point3(Vec3::new(3.0, 0.25, 2.25));
                let red_control_clip = view.clip_from_view * red_control_view.extend(1.0);
                frame.camera_world_position = camera_position.to_array();
                frame.camera_world_forward = camera_forward.to_array();
                frame.red_control_clip = red_control_clip.to_array();

                let phase_type_id =
                    std::any::TypeId::of::<bevy::core_pipeline::core_3d::Opaque3d>();
                if let Some(instance_buffers) = preprocess_diagnostics.instance_buffers.as_deref()
                    && let Some(phase_buffers) =
                        instance_buffers.phase_instance_buffers.get(&phase_type_id)
                {
                    frame.gpu_mesh_output_count = phase_buffers.data_buffer.len();
                    if let Some(work_items) = phase_buffers
                        .work_item_buffers
                        .get(&view.retained_view_entity)
                    {
                        use bevy::render::batching::gpu_preprocessing::PreprocessWorkItemBuffers;
                        match work_items {
                            PreprocessWorkItemBuffers::Direct(buffer) => {
                                frame.direct_preprocess_work_items = buffer.len();
                            }
                            PreprocessWorkItemBuffers::Indirect {
                                indexed,
                                non_indexed,
                                ..
                            } => {
                                frame.indexed_preprocess_work_items = indexed.len();
                                frame.non_indexed_preprocess_work_items = non_indexed.len();
                            }
                        }
                    }
                }
                if let Some(view_metadata) = preprocess_diagnostics
                    .indirect_metadata
                    .0
                    .get(&view.retained_view_entity)
                    && let Some(phase_metadata) = view_metadata.get(&phase_type_id)
                {
                    frame.indexed_indirect_build_batches = phase_metadata
                        .indexed
                        .iter()
                        .map(|meta| meta.batch_count as usize)
                        .sum();
                    frame.non_indexed_indirect_build_batches = phase_metadata
                        .non_indexed
                        .iter()
                        .map(|meta| meta.batch_count as usize)
                        .sum();
                }
            }
        }
        if let Some(instance_buffers) = preprocess_diagnostics.instance_buffers.as_deref() {
            let input_buffer = &instance_buffers.current_input_buffer;
            frame.gpu_mesh_input_count = input_buffer.buffer().len() as usize;
            for index in 0..frame.gpu_mesh_input_count {
                let Some(input) = input_buffer.get(index as u32) else {
                    continue;
                };
                let [axis_x, axis_y, axis_z] = input.world_from_local;
                let translation = Vec3::new(axis_x.w, axis_y.w, axis_z.w);
                if translation.is_finite() {
                    frame.finite_input_transforms += 1;
                }
                let draw_data = [
                    input.first_vertex_index,
                    input.first_index_index,
                    input.index_count,
                    input.current_skin_index,
                ];
                if index < 64 {
                    frame.first_mesh_input_draws[index / 32][index % 32] = draw_data;
                }
                if translation.abs_diff_eq(Vec3::new(3.0, 0.25, 2.25), 0.0001) {
                    frame.red_control_input_matches += 1;
                    frame.red_control_input_index = index as u32;
                    frame.red_control_input_draw = draw_data;
                }
                if translation.abs_diff_eq(Vec3::new(6.0, 0.375, 2.25), 0.0001) {
                    frame.bevy_control_input_draw = draw_data;
                }
                if index == 0 {
                    frame.first_input_translation = translation.to_array();
                }
            }
        }
        {
            let mut registered_draw_functions = draw_functions.write();
            frame.draw_functions_total = registered_draw_functions.draw_functions.len();
            for phase in phases.values() {
                for key in phase
                    .multidrawable_meshes
                    .keys()
                    .chain(phase.batchable_meshes.keys().map(|(key, _)| key))
                    .chain(phase.unbatchable_meshes.keys().map(|(key, _)| key))
                {
                    if registered_draw_functions
                        .get_mut(key.draw_function)
                        .is_some()
                    {
                        frame.draw_functions_resolved += 1;
                    } else {
                        frame.draw_functions_missing += 1;
                    }
                }
            }
        }
        frame.views_with_preprocess_bind_groups =
            preprocess_views.iter().filter(|has| *has).count();
        frame.preprocess_pipeline_resource_present = preprocess_pipelines.is_some();
        frame.mesh_bind_groups_resource_present = mesh_bind_groups.is_some();
        frame.opaque_mesh_bind_group_phase_present =
            mesh_bind_groups
                .as_deref()
                .is_some_and(|groups| match groups {
                    bevy::pbr::MeshBindGroups::CpuPreprocessing(_) => true,
                    bevy::pbr::MeshBindGroups::GpuPreprocessing(phases) => {
                        phases.contains_key(&std::any::TypeId::of::<
                            bevy::core_pipeline::core_3d::Opaque3d,
                        >())
                    }
                });
        frame.mesh_view_bind_group_views = mesh_view_bind_groups.iter().filter(|has| *has).count();
        if let Some(preprocess) = preprocess_pipelines.as_deref() {
            record_voxel_preprocess_pipeline_state(
                preprocess.direct_preprocess.pipeline_id.clone(),
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_pipeline_state(
                preprocess
                    .gpu_frustum_culling_preprocess
                    .pipeline_id
                    .clone(),
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_pipeline_state(
                preprocess
                    .early_gpu_occlusion_culling_preprocess
                    .pipeline_id
                    .clone(),
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_pipeline_state(
                preprocess
                    .late_gpu_occlusion_culling_preprocess
                    .pipeline_id
                    .clone(),
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_pipeline_state(
                preprocess
                    .gpu_frustum_culling_build_indexed_indirect_params
                    .pipeline_id
                    .clone(),
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_pipeline_state(
                preprocess
                    .gpu_frustum_culling_build_non_indexed_indirect_params
                    .pipeline_id
                    .clone(),
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_phase_pipelines(
                &preprocess.early_phase,
                &pipelines,
                &mut frame,
            );
            record_voxel_preprocess_phase_pipelines(&preprocess.late_phase, &pipelines, &mut frame);
            record_voxel_preprocess_phase_pipelines(&preprocess.main_phase, &pipelines, &mut frame);
        }
        for phase in phases.values() {
            frame.non_empty_opaque_phases += usize::from(!phase.is_empty());
            frame.multidrawable_batch_sets += phase.multidrawable_meshes.len();
            frame.batchable_bins += phase.batchable_meshes.len();
            frame.unbatchable_bins += phase.unbatchable_meshes.len();

            for batch_set_key in phase.multidrawable_meshes.keys() {
                record_voxel_opaque_pipeline_state(batch_set_key.pipeline, &pipelines, &mut frame);
            }
            for (batch_set_key, _) in phase.batchable_meshes.keys() {
                record_voxel_opaque_pipeline_state(batch_set_key.pipeline, &pipelines, &mut frame);
            }
            for bin in phase.batchable_meshes.values() {
                for main_entity in bin.entities().keys() {
                    frame.queued_entities += 1;
                    let Some(mesh_asset_id) =
                        mesh_diagnostics.instances.mesh_asset_id(*main_entity)
                    else {
                        continue;
                    };
                    frame.entities_with_mesh_asset += 1;
                    let Some(render_mesh) = mesh_diagnostics.assets.get(mesh_asset_id) else {
                        continue;
                    };
                    frame.entities_with_render_mesh += 1;
                    if mesh_diagnostics
                        .allocator
                        .mesh_vertex_slice(&mesh_asset_id)
                        .is_some()
                    {
                        frame.entities_with_vertex_slice += 1;
                    }
                    if let bevy::render::mesh::RenderMeshBufferInfo::Indexed { count, .. } =
                        render_mesh.buffer_info
                    {
                        frame.indexed_mesh_count += 1;
                        frame.total_mesh_indices += count as usize;
                        frame.max_mesh_indices = frame.max_mesh_indices.max(count as usize);
                        if mesh_diagnostics
                            .allocator
                            .mesh_index_slice(&mesh_asset_id)
                            .is_some()
                        {
                            frame.entities_with_index_slice += 1;
                        }
                    }
                    if let Some(material_instance) =
                        material_diagnostics.instances.instances.get(main_entity)
                    {
                        frame.entities_with_mesh_material_instance += 1;
                        if let Some(prepared_material) = material_diagnostics
                            .prepared
                            .get(material_instance.asset_id)
                        {
                            frame.entities_with_prepared_material += 1;
                            if let Some(allocator) = material_diagnostics
                                .allocators
                                .get(&material_instance.asset_id.type_id())
                            {
                                frame.entities_with_material_allocator += 1;
                                if let Some(material_slab) =
                                    allocator.get(prepared_material.binding.group)
                                {
                                    frame.entities_with_material_slab += 1;
                                    if material_slab.bind_group().is_some() {
                                        frame.entities_with_material_bind_group_ready += 1;
                                    }
                                }
                            }
                        }
                    }
                    let mesh_phase_bind_groups =
                        mesh_bind_groups.as_deref().and_then(|groups| match groups {
                            bevy::pbr::MeshBindGroups::CpuPreprocessing(phase) => Some(phase),
                            bevy::pbr::MeshBindGroups::GpuPreprocessing(phases) => {
                                phases.get(&std::any::TypeId::of::<
                                    bevy::core_pipeline::core_3d::Opaque3d,
                                >())
                            }
                        });
                    let metadata_slab_id = mesh_diagnostics
                        .allocator
                        .mesh_slabs(&mesh_asset_id)
                        .and_then(|slabs| slabs.metadata_slab_id);
                    if metadata_slab_id.is_some() {
                        frame.entities_with_metadata_slab += 1;
                    } else {
                        frame.entities_using_fallback_metadata_slab += 1;
                    }
                    let metadata_slab_id =
                        metadata_slab_id.unwrap_or(mesh_diagnostics.metadata_fallback.slab_id);
                    if mesh_phase_bind_groups.is_some_and(|phase| {
                        phase
                            .get(
                                metadata_slab_id,
                                None,
                                false,
                                bevy::pbr::MeshMorphBindGroupKey::NoMorphTargets,
                                false,
                            )
                            .is_some()
                    }) {
                        frame.entities_with_mesh_bind_group += 1;
                    }
                }
            }
            for (batch_set_key, _) in phase.unbatchable_meshes.keys() {
                record_voxel_opaque_pipeline_state(batch_set_key.pipeline, &pipelines, &mut frame);
            }
        }
        // Alpha-masked foliage is queued in Bevy's separate AlphaMask3d phase, not
        // Opaque3d. Count its render pipelines explicitly so cutout acceptance cannot
        // accidentally pass/fail based only on opaque-world pipelines.
        for phase in alpha_mask_phases.values() {
            for batch_set_key in phase.multidrawable_meshes.keys() {
                record_voxel_opaque_pipeline_state(batch_set_key.pipeline, &pipelines, &mut frame);
            }
            for (batch_set_key, _) in phase.batchable_meshes.keys() {
                record_voxel_opaque_pipeline_state(batch_set_key.pipeline, &pipelines, &mut frame);
            }
            for (batch_set_key, _) in phase.unbatchable_meshes.keys() {
                record_voxel_opaque_pipeline_state(batch_set_key.pipeline, &pipelines, &mut frame);
            }
        }
        diagnostics
            .0
            .lock()
            .expect("voxel GPU phase diagnostics mutex poisoned")
            .push(frame);
    }

    fn stop_after_voxel_gpu_capture(
        capture: Res<VoxelGpuReadbackCapture>,
        indirect_capture: Res<VoxelGpuIndirectReadbackCapture>,
        mesh_uniform_probe: Res<VoxelGpuMeshUniformProbeCapture>,
        view_uniform_probe: Res<VoxelGpuViewUniformProbeCapture>,
        depth_sample_probe: Res<VoxelGpuDepthSampleProbeCapture>,
        main_texture_probe: Res<VoxelGpuMainTextureProbeCapture>,
        mut exit: MessageWriter<AppExit>,
        mut frames: Local<u32>,
    ) {
        *frames += 1;
        let has_rendered_pixels = capture
            .data
            .lock()
            .expect("voxel GPU readback mutex poisoned")
            .as_deref()
            .is_some_and(readback_has_non_clear_pixels);
        let indexed_ready = indirect_capture
            .indexed_data
            .lock()
            .expect("voxel indexed indirect readback mutex poisoned")
            .is_some();
        let batch_sets_ready = indirect_capture
            .batch_sets_data
            .lock()
            .expect("voxel batch-set readback mutex poisoned")
            .is_some();
        let mesh_uniform_probe_ready = mesh_uniform_probe
            .data
            .lock()
            .expect("voxel MeshUniform probe readback mutex poisoned")
            .is_some();
        let view_uniform_probe_ready = view_uniform_probe
            .data
            .lock()
            .expect("voxel view-uniform probe readback mutex poisoned")
            .is_some();
        let depth_sample_probe_ready = depth_sample_probe
            .data
            .lock()
            .expect("voxel depth-sample probe readback mutex poisoned")
            .is_some();
        let main_texture_probe_ready = main_texture_probe
            .data
            .lock()
            .expect("voxel main-texture probe readback mutex poisoned")
            .is_some();
        if (has_rendered_pixels
            && indexed_ready
            && batch_sets_ready
            && mesh_uniform_probe_ready
            && view_uniform_probe_ready
            && depth_sample_probe_ready
            && main_texture_probe_ready)
            || *frames >= 180
        {
            exit.write(AppExit::Success);
        }
    }

    fn readback_has_non_clear_pixels(data: &[u8]) -> bool {
        data.chunks_exact(4)
            .any(|pixel| pixel[3] != 0 && pixel[..3] != [255, 0, 255])
    }

    fn crop_rgba(data: &[u8], width: usize, center: [usize; 2], edge: usize) -> Vec<[u8; 4]> {
        let half = edge / 2;
        let mut crop = Vec::with_capacity(edge * edge);
        for y in center[1] - half..center[1] + half {
            for x in center[0] - half..center[0] + half {
                let offset = (y * width + x) * 4;
                crop.push(data[offset..offset + 4].try_into().unwrap());
            }
        }
        crop
    }

    fn rotate_crop_clockwise(source: &[[u8; 4]], edge: usize) -> Vec<[u8; 4]> {
        let mut result = vec![[0; 4]; source.len()];
        for y in 0..edge {
            for x in 0..edge {
                result[x * edge + (edge - 1 - y)] = source[y * edge + x];
            }
        }
        result
    }

    fn rotate_crop_counterclockwise(source: &[[u8; 4]], edge: usize) -> Vec<[u8; 4]> {
        let mut result = vec![[0; 4]; source.len()];
        for y in 0..edge {
            for x in 0..edge {
                result[(edge - 1 - x) * edge + y] = source[y * edge + x];
            }
        }
        result
    }

    fn rotate_crop_180(source: &[[u8; 4]], edge: usize) -> Vec<[u8; 4]> {
        let mut result = vec![[0; 4]; source.len()];
        for y in 0..edge {
            for x in 0..edge {
                result[(edge - 1 - y) * edge + (edge - 1 - x)] = source[y * edge + x];
            }
        }
        result
    }

    fn mirror_crop_u(source: &[[u8; 4]], edge: usize) -> Vec<[u8; 4]> {
        let mut result = vec![[0; 4]; source.len()];
        for y in 0..edge {
            for x in 0..edge {
                result[y * edge + (edge - 1 - x)] = source[y * edge + x];
            }
        }
        result
    }

    #[test]
    fn weighted_model_uv_transforms_reach_offscreen_bevy_gpu_pixels() {
        use bevy::{
            asset::RenderAssetUsages,
            camera::{ClearColorConfig, RenderTarget},
            image::{Image, ImageSampler},
            render::{
                gpu_readback::Readback,
                render_resource::{TextureDimension, TextureFormat, TextureUsages},
            },
            window::{ExitCondition, WindowPlugin},
        };

        const CROP_EDGE: usize = 48;
        const PITCH: f32 = 1.5;
        const ORTHO_SCALE: f32 = 8.0;

        let bedrock = (0..4)
            .map(|index| render_catalogue_variant("minecraft:bedrock", index))
            .collect::<Vec<_>>();
        let dirt = (0..4)
            .map(|index| render_catalogue_variant("minecraft:dirt", index))
            .collect::<Vec<_>>();
        let uv_transforms = [
            BlockModelTransform {
                y_rotation_degrees: 90,
                ..Default::default()
            },
            BlockModelTransform {
                y_rotation_degrees: 90,
                uv_lock: true,
                ..Default::default()
            },
        ];
        let uv_lock = (0..2)
            .map(|index| render_one_variant("test:gpu_uv_lock", &uv_transforms, index))
            .collect::<Vec<_>>();

        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(bevy::render::RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    debug_flags:
                        bevy::render::RenderDebugFlags::ALLOW_COPIES_FROM_INDIRECT_PARAMETERS,
                    ..default()
                })
                .disable::<bevy::winit::WinitPlugin>(),
        );
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
        const INDIRECT_READBACK_BYTES: u64 = 4096;
        let capture_handle = Arc::new(Mutex::new(None));
        let indexed_indirect_data = Arc::new(Mutex::new(None));
        let batch_set_indirect_data = Arc::new(Mutex::new(None));
        let mesh_uniform_probe_data = Arc::new(Mutex::new(None));
        let view_uniform_probe_data = Arc::new(Mutex::new(None));
        let depth_sample_probe_data = Arc::new(Mutex::new(None));
        let main_texture_probe_data = Arc::new(Mutex::new(None));
        let view_uniform_probe_bytes =
            <bevy::render::view::ViewUniform as bevy::render::render_resource::ShaderType>::min_size()
                .get();
        let view_uniform_probe_handle = app
            .world_mut()
            .resource_mut::<Assets<bevy::render::storage::ShaderBuffer>>()
            .add(bevy::render::storage::ShaderBuffer::with_size(
                view_uniform_probe_bytes,
                RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
            ));
        const DEPTH_SAMPLE_PROBE_BYTES: u64 = TARGET_EDGE as u64 * TARGET_EDGE as u64 * 4;
        let depth_sample_probe_handle = app
            .world_mut()
            .resource_mut::<Assets<bevy::render::storage::ShaderBuffer>>()
            .add(bevy::render::storage::ShaderBuffer::with_size(
                DEPTH_SAMPLE_PROBE_BYTES,
                RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
            ));
        let mut main_texture_probe_image = Image::new_target_texture(
            TARGET_EDGE,
            TARGET_EDGE,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        main_texture_probe_image.texture_descriptor.usage |=
            TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
        let main_texture_probe_handle = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(main_texture_probe_image);
        let indexed_indirect_handle = app
            .world_mut()
            .resource_mut::<Assets<bevy::render::storage::ShaderBuffer>>()
            .add(bevy::render::storage::ShaderBuffer::with_size(
                INDIRECT_READBACK_BYTES,
                RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
            ));
        let batch_set_indirect_handle = app
            .world_mut()
            .resource_mut::<Assets<bevy::render::storage::ShaderBuffer>>()
            .add(bevy::render::storage::ShaderBuffer::with_size(
                INDIRECT_READBACK_BYTES,
                RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
            ));
        let mesh_uniform_probe_buffer = bevy::render::storage::ShaderBuffer::with_size(
            VOXEL_MESH_UNIFORM_PROBE_BYTES,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        let mesh_uniform_probe_handle = app
            .world_mut()
            .resource_mut::<Assets<bevy::render::storage::ShaderBuffer>>()
            .add(mesh_uniform_probe_buffer);
        let indexed_indirect_entity = app
            .world_mut()
            .spawn(Readback::buffer_range(
                indexed_indirect_handle.clone(),
                0,
                INDIRECT_READBACK_BYTES,
            ))
            .id();
        let batch_set_indirect_entity = app
            .world_mut()
            .spawn(Readback::buffer_range(
                batch_set_indirect_handle.clone(),
                0,
                INDIRECT_READBACK_BYTES,
            ))
            .id();
        let mesh_uniform_probe_entity = app
            .world_mut()
            .spawn(Readback::buffer_range(
                mesh_uniform_probe_handle.clone(),
                0,
                VOXEL_MESH_UNIFORM_PROBE_BYTES,
            ))
            .id();
        let view_uniform_probe_entity = app
            .world_mut()
            .spawn(Readback::buffer_range(
                view_uniform_probe_handle.clone(),
                0,
                view_uniform_probe_bytes,
            ))
            .id();
        let depth_sample_probe_entity = app
            .world_mut()
            .spawn(Readback::buffer_range(
                depth_sample_probe_handle.clone(),
                0,
                DEPTH_SAMPLE_PROBE_BYTES,
            ))
            .id();
        let main_texture_probe_entity = app
            .world_mut()
            .spawn(Readback::texture(main_texture_probe_handle.clone()))
            .id();
        app.insert_resource(VoxelGpuReadbackCapture {
            entity: None,
            data: capture_handle.clone(),
        })
        .insert_resource(VoxelGpuIndirectReadbackCapture {
            indexed_entity: indexed_indirect_entity,
            batch_sets_entity: batch_set_indirect_entity,
            indexed_data: indexed_indirect_data.clone(),
            batch_sets_data: batch_set_indirect_data.clone(),
        })
        .insert_resource(VoxelGpuMeshUniformProbeCapture {
            entity: mesh_uniform_probe_entity,
            data: mesh_uniform_probe_data.clone(),
        })
        .insert_resource(VoxelGpuViewUniformProbeCapture {
            entity: view_uniform_probe_entity,
            data: view_uniform_probe_data.clone(),
        })
        .insert_resource(VoxelGpuDepthSampleProbeCapture {
            entity: depth_sample_probe_entity,
            data: depth_sample_probe_data.clone(),
        })
        .insert_resource(VoxelGpuMainTextureProbeCapture {
            entity: main_texture_probe_entity,
            data: main_texture_probe_data.clone(),
        })
        .add_observer(capture_voxel_gpu_readback)
        .add_observer(capture_voxel_indirect_readback)
        .add_observer(capture_voxel_mesh_uniform_probe_readback)
        .add_observer(capture_voxel_view_uniform_probe_readback)
        .add_observer(capture_voxel_depth_sample_probe_readback)
        .add_observer(capture_voxel_main_texture_probe_readback)
        .add_systems(Update, stop_after_voxel_gpu_capture);

        let phase_diagnostics = Arc::new(Mutex::new(Vec::new()));
        let core3d_schedule_runs = Arc::new(Mutex::new(0_usize));
        let opaque_pass_runs = Arc::new(Mutex::new(0_usize));
        let upscaling_diagnostics = Arc::new(Mutex::new(VoxelGpuUpscalingFrame::default()));
        let indirect_copy_diagnostics = Arc::new(Mutex::new(VoxelGpuIndirectCopyFrame::default()));
        let draw_command_diagnostics = Arc::new(Mutex::new(Vec::<VoxelGpuDrawCommandCount>::new()));

        let render_app = app
            .get_sub_app_mut(bevy::render::RenderApp)
            .expect("DefaultPlugins must install the Bevy RenderApp");
        render_app
            .insert_resource(VoxelGpuOpaquePhaseDiagnostics(phase_diagnostics.clone()))
            .insert_resource(VoxelGpuCore3dScheduleRuns(core3d_schedule_runs.clone()))
            .insert_resource(VoxelGpuOpaquePassRuns(opaque_pass_runs.clone()))
            .insert_resource(VoxelGpuUpscalingDiagnostics(upscaling_diagnostics.clone()))
            .insert_resource(VoxelGpuIndirectReadbackTargets {
                indexed: indexed_indirect_handle.clone(),
                batch_sets: batch_set_indirect_handle.clone(),
            })
            .insert_resource(VoxelGpuIndirectCopyDiagnostics(
                indirect_copy_diagnostics.clone(),
            ))
            .insert_resource(VoxelGpuMeshUniformProbeTarget {
                buffer: mesh_uniform_probe_handle.clone(),
            })
            .insert_resource(VoxelGpuViewUniformProbeTarget {
                buffer: view_uniform_probe_handle.clone(),
            })
            .insert_resource(VoxelGpuDepthSampleProbeTarget {
                buffer: depth_sample_probe_handle.clone(),
            })
            .insert_resource(VoxelGpuMainTextureProbeTarget {
                image: main_texture_probe_handle.clone(),
            })
            .insert_resource(VoxelGpuDrawCommandDiagnostics(
                draw_command_diagnostics.clone(),
            ));
        let observed_draw_state = bevy::render::render_phase::RenderCommandState::<
            bevy::core_pipeline::core_3d::Opaque3d,
            VoxelObservedDrawMaterial,
        >::new(render_app.world_mut());
        render_app
            .world()
            .resource::<bevy::render::render_phase::DrawFunctions<
                bevy::core_pipeline::core_3d::Opaque3d,
            >>()
            .write()
            .add_with::<bevy::pbr::DrawMaterial, _>(observed_draw_state);
        render_app
            .add_systems(
                bevy::render::RenderStartup,
                (
                    initialize_voxel_mesh_uniform_probe_pipeline,
                    // ViewPlugin creates ViewUniforms in this same startup schedule.
                    // Require its initializer before this resource access.
                    enable_voxel_view_uniform_copy
                        .after(bevy::render::init_gpu_resource::<bevy::render::view::ViewUniforms>),
                ),
            )
            .add_systems(
                bevy::render::Render,
                (
                    capture_voxel_opaque_phase_diagnostics,
                    copy_voxel_view_uniform_to_readback,
                )
                    .after(bevy::render::RenderSystems::Prepare)
                    .before(bevy::render::RenderSystems::Render),
            )
            .add_systems(
                bevy::core_pipeline::Core3d,
                (
                    copy_voxel_main_texture_to_probe
                        .after(bevy::core_pipeline::core_3d::main_opaque_pass_3d)
                        .before(bevy::core_pipeline::core_3d::main_transparent_pass_3d),
                    copy_voxel_depth_sample_to_readback
                        .after(bevy::core_pipeline::core_3d::main_opaque_pass_3d)
                        .before(bevy::core_pipeline::core_3d::main_transparent_pass_3d),
                    count_voxel_opaque_pass_runs
                        .after(bevy::core_pipeline::core_3d::main_opaque_pass_3d),
                    count_voxel_core3d_schedule_runs
                        .after(bevy::core_pipeline::Core3dSystems::MainPass),
                    capture_voxel_upscaling_state.after(bevy::core_pipeline::upscaling::upscaling),
                    copy_voxel_indirect_parameters_to_readback.after(capture_voxel_upscaling_state),
                    copy_voxel_mesh_uniforms_to_readback
                        .after(copy_voxel_indirect_parameters_to_readback),
                ),
            );

        // Every texel is distinct and the image has no rotational or reflection symmetry.
        // Nearest filtering keeps the expected pixel permutations exact across GPU backends.
        let mut texture_pixels = Vec::with_capacity(16 * 16 * 4);
        for y in 0..16_u8 {
            for x in 0..16_u8 {
                texture_pixels.extend_from_slice(&[
                    x.wrapping_mul(17).wrapping_add(y.wrapping_mul(3)),
                    y.wrapping_mul(19).wrapping_add(x.wrapping_mul(5)),
                    x.wrapping_mul(7).wrapping_add(y.wrapping_mul(11)),
                    255,
                ]);
            }
        }
        let mut texture = Image::new_fill(
            bevy::render::render_resource::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &texture_pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        texture.sampler = ImageSampler::nearest();
        let texture_handle = app.world_mut().resource_mut::<Assets<Image>>().add(texture);
        let material_handle = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::WHITE,
                base_color_texture: Some(texture_handle),
                unlit: true,
                cull_mode: None,
                ..default()
            });
        let diagnostic_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.5, 0.5, 0.5)));
        let diagnostic_material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.0, 0.0),
                unlit: true,
                cull_mode: None,
                ..default()
            });
        app.world_mut().spawn((
            Mesh3d(diagnostic_mesh),
            MeshMaterial3d(diagnostic_material),
            Transform::from_xyz(3.0, 0.25, 2.25),
            Visibility::Visible,
        ));

        // Independent Bevy-owned control: a built-in primitive and plain unlit material,
        // spatially outside the voxel layout but inside this exact camera and render target.
        // Its green readback signature discriminates a shared view/target/depth failure from
        // a voxel-geometry or weighted-material failure.
        let bevy_control_mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::new(0.75, 0.75, 0.75)));
        let bevy_control_material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial {
                base_color: Color::srgb(0.0, 1.0, 0.0),
                unlit: true,
                cull_mode: None,
                ..default()
            });
        app.world_mut().spawn((
            Mesh3d(bevy_control_mesh),
            MeshMaterial3d(bevy_control_material),
            Transform::from_xyz(6.0, 0.375, 2.25),
            Visibility::Visible,
        ));

        let mut cases = Vec::with_capacity(10);
        for (output, position, transform) in bedrock {
            cases.push((output, position, transform));
        }
        for (output, position, transform) in dirt {
            cases.push((output, position, transform));
        }
        for (output, position) in uv_lock {
            cases.push((
                output,
                position,
                BlockModelTransform {
                    y_rotation_degrees: 90,
                    uv_lock: cases.len() == 9,
                    ..Default::default()
                },
            ));
        }
        assert_eq!(cases.len(), 10);

        for (index, (output, position, _transform)) in cases.into_iter().enumerate() {
            let tile_x = (index % 4) as f32 * PITCH;
            let tile_z = (index / 4) as f32 * PITCH;
            let translation = Vec3::new(
                tile_x - position.x as f32,
                -(position.y as f32),
                tile_z - position.z as f32,
            );
            for (_chunk_coord, _material_key, mesh) in output.meshes {
                let mesh_handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
                app.world_mut().spawn((
                    Mesh3d(mesh_handle),
                    MeshMaterial3d(material_handle.clone()),
                    Transform::from_translation(translation),
                    Visibility::Visible,
                ));
            }
        }

        let mut target = Image::new_target_texture(
            TARGET_EDGE,
            TARGET_EDGE,
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target_handle = app.world_mut().resource_mut::<Assets<Image>>().add(target);
        let camera_center = Vec3::new(3.0, 0.0, 2.25);
        // The visible +Y face maps model U to world +Z. Roll the view so that
        // this face-local U axis is screen-right, matching the pixel-space U mirror.
        let camera_transform = Transform::from_translation(camera_center + Vec3::Y * 12.0)
            .looking_at(camera_center, Vec3::X);
        let camera_right = camera_transform.rotation * Vec3::X;
        let camera_up = camera_transform.rotation * Vec3::Y;
        let camera_entity = app
            .world_mut()
            .spawn((
                Camera3d {
                    depth_texture_usages: (TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::COPY_SRC)
                        .into(),
                    ..default()
                },
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(1.0, 0.0, 1.0)),
                    ..default()
                },
                RenderTarget::Image(target_handle.clone().into()),
                Projection::Orthographic(OrthographicProjection {
                    // WindowSize first sets the logical area to 512×512; scale is a
                    // multiplier on that area, not the desired world-space frustum span.
                    // Convert the intended 8-world-unit span into the projection scale.
                    scale: ORTHO_SCALE / TARGET_EDGE as f32,
                    ..OrthographicProjection::default_3d()
                }),
                Msaa::Off,
                bevy::core_pipeline::tonemapping::Tonemapping::Linear,
                bevy::core_pipeline::tonemapping::DebandDither::Disabled,
                camera_transform,
                Readback::texture(target_handle),
            ))
            .id();
        app.world_mut()
            .resource_mut::<VoxelGpuReadbackCapture>()
            .entity = Some(camera_entity);

        assert!(
            matches!(app.run(), AppExit::Success),
            "headless Bevy schedule runner must exit through the capture watchdog"
        );

        let capture = capture_handle
            .lock()
            .expect("voxel GPU readback capture mutex poisoned")
            .clone()
            .expect("Bevy offscreen camera must produce a GPU texture readback");
        let main_texture_probe_capture = main_texture_probe_data
            .lock()
            .expect("voxel main-texture probe readback mutex poisoned")
            .clone()
            .expect("Bevy internal main texture must produce a GPU readback");
        let main_texture_probe_colors = main_texture_probe_capture
            .chunks_exact(4)
            .map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]])
            .collect::<std::collections::BTreeSet<_>>();
        let main_texture_probe_non_clear_pixels = main_texture_probe_capture
            .chunks_exact(4)
            .filter(|pixel| pixel[3] != 0 && pixel[..3] != [255, 0, 255])
            .count();
        eprintln!(
            "[VOXEL INTERNAL MAIN TEXTURE] bytes={} colors={} non_clear_pixels={} samples={:?}",
            main_texture_probe_capture.len(),
            main_texture_probe_colors.len(),
            main_texture_probe_non_clear_pixels,
            main_texture_probe_colors
                .iter()
                .take(12)
                .collect::<Vec<_>>(),
        );
        let indexed_indirect_capture = indexed_indirect_data
            .lock()
            .expect("voxel indexed indirect readback mutex poisoned")
            .clone()
            .expect("Bevy indexed indirect parameter buffer must produce a GPU readback");
        let batch_set_indirect_capture = batch_set_indirect_data
            .lock()
            .expect("voxel batch-set readback mutex poisoned")
            .clone()
            .expect("Bevy indirect batch-set buffer must produce a GPU readback");
        let decode_u32_records = |data: &[u8], word_count: usize| {
            data.chunks_exact(word_count * 4)
                .take(64)
                .map(|record| {
                    (0..word_count)
                        .map(|word| {
                            u32::from_le_bytes(record[word * 4..word * 4 + 4].try_into().unwrap())
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let indexed_indirect_records = decode_u32_records(&indexed_indirect_capture, 5);
        let batch_set_indirect_records = decode_u32_records(&batch_set_indirect_capture, 2);
        let non_zero_indexed_draws = indexed_indirect_records
            .iter()
            .filter(|record| record[0] > 0 && record[1] > 0)
            .count();
        let indirect_copy_frame = *indirect_copy_diagnostics
            .lock()
            .expect("voxel indirect copy diagnostics mutex poisoned");
        eprintln!(
            "[VOXEL GPU INDIRECT] copies={indirect_copy_frame:?} indexed_nonzero_draws={} indexed_records={:?} batch_sets={:?}",
            non_zero_indexed_draws, indexed_indirect_records, batch_set_indirect_records,
        );
        assert_eq!(
            capture.len(),
            TARGET_EDGE as usize * TARGET_EDGE as usize * 4,
            "RGBA8 target must be read back in tightly packed rows"
        );
        let view_uniform_probe_capture = view_uniform_probe_data
            .lock()
            .expect("voxel view-uniform probe mutex poisoned")
            .clone()
            .expect("prepared Bevy ViewUniform must produce a GPU buffer readback");
        assert!(
            view_uniform_probe_capture.len() >= 64,
            "prepared ViewUniform readback must contain its clip_from_world matrix"
        );
        let mut clip_from_world_words = [0.0_f32; 16];
        for (index, bytes) in view_uniform_probe_capture
            .chunks_exact(4)
            .take(16)
            .enumerate()
        {
            clip_from_world_words[index] = f32::from_le_bytes(bytes.try_into().unwrap());
        }
        let clip_from_world = bevy::math::Mat4::from_cols_array(&clip_from_world_words);
        let bevy_control_world_center = Vec3::new(6.0, 0.375, 2.25);
        let bevy_control_center_clip = clip_from_world * bevy_control_world_center.extend(1.0);
        let bevy_control_center_ndc =
            bevy_control_center_clip.truncate() / bevy_control_center_clip.w;
        let bevy_control_screen_center = [
            ((bevy_control_center_ndc.x * 0.5 + 0.5) * TARGET_EDGE as f32).round() as usize,
            ((0.5 - bevy_control_center_ndc.y * 0.5) * TARGET_EDGE as f32).round() as usize,
        ];
        let global_colors = capture
            .chunks_exact(4)
            .filter(|pixel| pixel[3] != 0)
            .map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]])
            .collect::<std::collections::BTreeSet<_>>();
        let bevy_control_crop = crop_rgba(
            &capture,
            TARGET_EDGE as usize,
            bevy_control_screen_center,
            CROP_EDGE,
        );
        let bevy_control_green_pixel_count = bevy_control_crop
            .iter()
            .filter(|pixel| {
                pixel[3] != 0
                    && pixel[1] > pixel[0].saturating_add(96)
                    && pixel[1] > pixel[2].saturating_add(96)
            })
            .count();
        let bevy_control_colors = bevy_control_crop
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        eprintln!(
            "[VOXEL BEVY PRIMITIVE CONTROL] screen_center={bevy_control_screen_center:?} crop_unique_colors={} green_dominant_pixels={} samples={:?}",
            bevy_control_colors.len(),
            bevy_control_green_pixel_count,
            bevy_control_colors.iter().take(8).collect::<Vec<_>>(),
        );
        let mut rendered_bounds = [TARGET_EDGE as usize, TARGET_EDGE as usize, 0, 0];
        let mut rendered_pixel_count = 0_usize;
        for (index, pixel) in capture.chunks_exact(4).enumerate() {
            if pixel[3] != 0 && pixel[..3] != [255, 0, 255] {
                let x = index % TARGET_EDGE as usize;
                let y = index / TARGET_EDGE as usize;
                rendered_bounds[0] = rendered_bounds[0].min(x);
                rendered_bounds[1] = rendered_bounds[1].min(y);
                rendered_bounds[2] = rendered_bounds[2].max(x);
                rendered_bounds[3] = rendered_bounds[3].max(y);
                rendered_pixel_count += 1;
            }
        }
        let phase_frames = phase_diagnostics
            .lock()
            .expect("voxel GPU phase diagnostics mutex poisoned")
            .clone();
        let max_phase_frame = phase_frames
            .iter()
            .max_by_key(|frame| {
                frame.multidrawable_batch_sets + frame.batchable_bins + frame.unbatchable_bins
            })
            .copied()
            .unwrap_or_default();
        let input_draws = max_phase_frame
            .first_mesh_input_draws
            .iter()
            .flat_map(|row| row.iter())
            .take(max_phase_frame.gpu_mesh_input_count.min(64))
            .copied()
            .collect::<Vec<_>>();
        let matching_indirect_draws = indexed_indirect_records
            .iter()
            .filter(|record| {
                input_draws.iter().any(|input| {
                    input[0] == record[3] && input[1] == record[2] && input[2] == record[0]
                })
            })
            .count();
        let unmatched_indirect_draws = indexed_indirect_records
            .iter()
            .filter(|record| record[0] > 0 && record[1] > 0)
            .filter(|record| {
                !input_draws.iter().any(|input| {
                    input[0] == record[3] && input[1] == record[2] && input[2] == record[0]
                })
            })
            .collect::<Vec<_>>();
        let red_control_indirect_draws = indexed_indirect_records
            .iter()
            .filter(|record| {
                record[0] == max_phase_frame.red_control_input_draw[2]
                    && record[2] == max_phase_frame.red_control_input_draw[1]
                    && record[3] == max_phase_frame.red_control_input_draw[0]
            })
            .collect::<Vec<_>>();
        let mesh_uniform_probe_capture = mesh_uniform_probe_data
            .lock()
            .expect("voxel MeshUniform probe readback mutex poisoned")
            .clone()
            .expect("GPU MeshUniform probe must produce a readback");
        let mesh_uniform_stride =
            <bevy::pbr::MeshUniform as bevy::render::render_resource::ShaderType>::min_size().get()
                as usize;
        let red_control_draw = red_control_indirect_draws
            .first()
            .copied()
            .expect("red control cube must have a matching indexed indirect draw");
        let red_control_output_index = red_control_draw[4] as usize;
        let red_control_uniform_offset = red_control_output_index
            .checked_mul(mesh_uniform_stride)
            .expect("red control MeshUniform offset must not overflow");
        let red_control_uniform_end = red_control_uniform_offset
            .checked_add(mesh_uniform_stride)
            .expect("red control MeshUniform end must not overflow");
        assert!(
            red_control_uniform_end <= mesh_uniform_probe_capture.len(),
            "MeshUniform probe readback {} bytes does not cover slot {} at stride {}",
            mesh_uniform_probe_capture.len(),
            red_control_output_index,
            mesh_uniform_stride,
        );
        let red_control_uniform_words = mesh_uniform_probe_capture
            [red_control_uniform_offset..red_control_uniform_end]
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
            .collect::<Vec<_>>();
        let red_control_uniform_world_from_local = red_control_uniform_words
            .iter()
            .take(12)
            .map(|word| f32::from_bits(*word))
            .collect::<Vec<_>>();
        let bevy_control_indirect_draws = indexed_indirect_records
            .iter()
            .filter(|record| {
                record[0] == max_phase_frame.bevy_control_input_draw[2]
                    && record[2] == max_phase_frame.bevy_control_input_draw[1]
                    && record[3] == max_phase_frame.bevy_control_input_draw[0]
            })
            .collect::<Vec<_>>();
        let bevy_control_draw = bevy_control_indirect_draws
            .first()
            .copied()
            .expect("green Bevy Cuboid must have a matching indexed indirect draw");
        let bevy_control_output_index = bevy_control_draw[4] as usize;
        let bevy_control_uniform_offset = bevy_control_output_index
            .checked_mul(mesh_uniform_stride)
            .expect("green Bevy Cuboid MeshUniform offset must not overflow");
        let bevy_control_uniform_end = bevy_control_uniform_offset
            .checked_add(mesh_uniform_stride)
            .expect("green Bevy Cuboid MeshUniform end must not overflow");
        assert!(
            bevy_control_uniform_end <= mesh_uniform_probe_capture.len(),
            "MeshUniform probe readback {} bytes does not cover green control slot {} at stride {}",
            mesh_uniform_probe_capture.len(),
            bevy_control_output_index,
            mesh_uniform_stride,
        );
        let bevy_control_uniform_words = mesh_uniform_probe_capture
            [bevy_control_uniform_offset..bevy_control_uniform_end]
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
            .collect::<Vec<_>>();
        let bevy_control_world_from_local = bevy_control_uniform_words
            .iter()
            .take(12)
            .map(|word| f32::from_bits(*word))
            .collect::<Vec<_>>();
        let mut bevy_control_clip_w_bounds = [f32::INFINITY, f32::NEG_INFINITY];
        let mut bevy_control_ndc_min = Vec3::splat(f32::INFINITY);
        let mut bevy_control_ndc_max = Vec3::splat(f32::NEG_INFINITY);
        let mut bevy_control_inside_clip_vertices = 0_usize;
        let mut bevy_control_vertex_clip = Vec::with_capacity(8);
        for x in [-0.375_f32, 0.375] {
            for y in [-0.375_f32, 0.375] {
                for z in [-0.375_f32, 0.375] {
                    let world = Vec3::new(
                        bevy_control_world_from_local[0] * x
                            + bevy_control_world_from_local[1] * y
                            + bevy_control_world_from_local[2] * z
                            + bevy_control_world_from_local[3],
                        bevy_control_world_from_local[4] * x
                            + bevy_control_world_from_local[5] * y
                            + bevy_control_world_from_local[6] * z
                            + bevy_control_world_from_local[7],
                        bevy_control_world_from_local[8] * x
                            + bevy_control_world_from_local[9] * y
                            + bevy_control_world_from_local[10] * z
                            + bevy_control_world_from_local[11],
                    );
                    let clip = clip_from_world * world.extend(1.0);
                    let ndc = clip.truncate() / clip.w;
                    bevy_control_clip_w_bounds[0] = bevy_control_clip_w_bounds[0].min(clip.w);
                    bevy_control_clip_w_bounds[1] = bevy_control_clip_w_bounds[1].max(clip.w);
                    bevy_control_ndc_min = bevy_control_ndc_min.min(ndc);
                    bevy_control_ndc_max = bevy_control_ndc_max.max(ndc);
                    let inside = clip.w > 0.0
                        && clip.x >= -clip.w
                        && clip.x <= clip.w
                        && clip.y >= -clip.w
                        && clip.y <= clip.w
                        && clip.z >= 0.0
                        && clip.z <= clip.w;
                    bevy_control_inside_clip_vertices += usize::from(inside);
                    bevy_control_vertex_clip.push((world, clip, ndc, inside));
                }
            }
        }
        let bevy_control_pixel_bounds = [
            (
                (bevy_control_ndc_min.x * 0.5 + 0.5) * TARGET_EDGE as f32,
                (0.5 - bevy_control_ndc_max.y * 0.5) * TARGET_EDGE as f32,
            ),
            (
                (bevy_control_ndc_max.x * 0.5 + 0.5) * TARGET_EDGE as f32,
                (0.5 - bevy_control_ndc_min.y * 0.5) * TARGET_EDGE as f32,
            ),
        ];
        let depth_sample_probe_capture = depth_sample_probe_data
            .lock()
            .expect("voxel depth-sample probe mutex poisoned")
            .clone();
        let bevy_control_depth_sample_pixel = [
            ((bevy_control_center_ndc.x * 0.5 + 0.5) * TARGET_EDGE as f32)
                .floor()
                .clamp(0.0, TARGET_EDGE.saturating_sub(1) as f32) as usize,
            ((0.5 - bevy_control_center_ndc.y * 0.5) * TARGET_EDGE as f32)
                .floor()
                .clamp(0.0, TARGET_EDGE.saturating_sub(1) as f32) as usize,
        ];
        let bevy_control_depth_sample = depth_sample_probe_capture.as_deref().map(|bytes| {
            assert_eq!(
                bytes.len(),
                DEPTH_SAMPLE_PROBE_BYTES as usize,
                "full Depth32Float probe readback must contain the complete 512x512 attachment",
            );
            let [sample_x, sample_y] = bevy_control_depth_sample_pixel;
            assert!(
                sample_x < TARGET_EDGE as usize && sample_y < TARGET_EDGE as usize,
                "prepared green-control depth sample {bevy_control_depth_sample_pixel:?} is outside the depth attachment",
            );
            let texel_index = sample_y
                .checked_mul(TARGET_EDGE as usize)
                .and_then(|row| row.checked_add(sample_x))
                .expect("depth sample texel index must not overflow");
            let byte_offset = texel_index
                .checked_mul(4)
                .expect("depth sample byte offset must not overflow");
            let byte_end = byte_offset
                .checked_add(4)
                .expect("depth sample byte range must not overflow");
            let sample_bytes = bytes
                .get(byte_offset..byte_end)
                .expect("full Depth32Float readback must contain the selected texel");
            f32::from_le_bytes(sample_bytes.try_into().unwrap())
        });
        let bevy_control_prepared_center = Vec3::new(
            bevy_control_world_from_local[3],
            bevy_control_world_from_local[7],
            bevy_control_world_from_local[11],
        );
        let bevy_control_pixel_extent = [
            (bevy_control_ndc_max.x - bevy_control_ndc_min.x) * TARGET_EDGE as f32 * 0.5,
            (bevy_control_ndc_max.y - bevy_control_ndc_min.y) * TARGET_EDGE as f32 * 0.5,
        ];
        eprintln!(
            "[VOXEL PREPARED VIEW UNIFORM] bytes={} clip_from_world_columns={clip_from_world_words:?} control_center_clip={:?} control_center_ndc={:?} crop_center={bevy_control_screen_center:?}",
            view_uniform_probe_capture.len(),
            bevy_control_center_clip,
            bevy_control_center_ndc,
        );
        eprintln!(
            "[VOXEL GREEN CONTROL CLIP] output_slot={} world_from_local={bevy_control_world_from_local:?} prepared_center={bevy_control_prepared_center:?} clip_w_bounds={bevy_control_clip_w_bounds:?} ndc_min={bevy_control_ndc_min:?} ndc_max={bevy_control_ndc_max:?} pixel_bounds={bevy_control_pixel_bounds:?} pixel_extent={bevy_control_pixel_extent:?} vertices_inside_webgpu_clip={}/8 vertex_clip={bevy_control_vertex_clip:?}",
            bevy_control_output_index, bevy_control_inside_clip_vertices,
        );
        eprintln!(
            "[VOXEL DEPTH SAMPLE] sample_pixel={bevy_control_depth_sample_pixel:?} control_center_depth={bevy_control_depth_sample:?} clear=0.0 reverse_z=true format=Depth32Float compare=GreaterEqual"
        );
        let draw_command_counts = draw_command_diagnostics
            .lock()
            .expect("voxel draw-command diagnostics mutex poisoned")
            .clone();
        eprintln!("[VOXEL DRAW COMMAND RESULTS] {draw_command_counts:#?}",);
        eprintln!(
            "[VOXEL MESH UNIFORM PROBE] bytes={} stride={} output_slot={} world_from_local={:?} inverse_matrix_words={:?} flags={} lightmap_uv={:?} first_vertex={} skin={} material_slot={} tag={} morph={} metadata={} raw_words={:?}",
            mesh_uniform_probe_capture.len(),
            mesh_uniform_stride,
            red_control_output_index,
            red_control_uniform_world_from_local,
            &red_control_uniform_words[24..33],
            red_control_uniform_words[33],
            &red_control_uniform_words[34..36],
            red_control_uniform_words[36],
            red_control_uniform_words[37],
            red_control_uniform_words[38],
            red_control_uniform_words[39],
            red_control_uniform_words[40],
            red_control_uniform_words[41],
            red_control_uniform_words,
        );
        eprintln!(
            "[VOXEL GPU INDIRECT MATCH] input_records={} indirect_records={} matching={} unmatched={:?} red_control_input_index={} red_control_input_draw={:?} red_control_indirect={:?}",
            input_draws.len(),
            indexed_indirect_records.len(),
            matching_indirect_draws,
            unmatched_indirect_draws,
            max_phase_frame.red_control_input_index,
            max_phase_frame.red_control_input_draw,
            red_control_indirect_draws,
        );
        let core3d_schedule_runs = *core3d_schedule_runs
            .lock()
            .expect("voxel Core3D schedule counter mutex poisoned");
        let opaque_pass_runs = *opaque_pass_runs
            .lock()
            .expect("voxel opaque pass counter mutex poisoned");
        let upscaling_frame = *upscaling_diagnostics
            .lock()
            .expect("voxel GPU upscaling diagnostics mutex poisoned");
        eprintln!(
            "[VOXEL RENDER-ASSET VISIBILITY] meshes={} render_meshes={} vertex_slices={} index_slices={} material_instances={} prepared_materials={} ready_material_bind_groups={}",
            max_phase_frame.visible_mesh_candidates,
            max_phase_frame.visible_render_meshes,
            max_phase_frame.visible_vertex_slices,
            max_phase_frame.visible_index_slices,
            max_phase_frame.visible_material_instances,
            max_phase_frame.visible_prepared_materials,
            max_phase_frame.visible_material_bind_groups,
        );
        eprintln!(
            "[VOXEL GPU PHASES] upscaling={upscaling_frame:?} frames={} core3d_schedule_runs={} opaque_pass_runs={} views={} view_targets={} opaque_phase_views={} alpha_mask_phase_views={} cameras={} depth_textures={} view_uniforms={} view_preprocess_bind_groups={} view_mesh_bind_groups={} no_indirect_views={} draw_functions[registered={} resolved={} missing={}] preprocess_views={} preprocess_pipelines={} mesh_bind_groups={} opaque_mesh_phase={} mesh_view_bind_groups={} queue_entities={} mesh_ids={} render_meshes={} vertex_slices={} index_slices={} indexed_meshes={} total_indices={} max_indices={} metadata_slabs={} fallback_metadata_meshes={} material_instances={} prepared_material_assets={} material_allocators={} prepared_for_queue={} allocator_for_queue={} material_slabs={} material_bind_groups_ready={} mesh_bind_groups={} preprocess_compute[ready={}/{} queued={} creating={} failed={} unregistered={}] multi_sets={} batchable_bins={} unbatchable_bins={} non_empty_opaque_phases={} gpu_mesh_input={} finite_input_transforms={} red_control_input_matches={} red_control_input_index={} red_control_input_draw={:?} first_mesh_input_draws={:?} first_input_translation={:?} gpu_mesh_output={} work_items[direct={} indexed={} non_indexed={}] indirect_build_batches[indexed={} non_indexed={}] camera[pos={:?} forward={:?} red_clip={:?}] render_pipelines[ready={} queued={} creating={} failed={}] sampled_colors={:?}",
            phase_frames.len(),
            core3d_schedule_runs,
            opaque_pass_runs,
            max_phase_frame.views,
            max_phase_frame.view_targets,
            max_phase_frame.opaque_phase_views,
            max_phase_frame.alpha_mask_phase_views,
            max_phase_frame.extracted_camera_views,
            max_phase_frame.depth_texture_views,
            max_phase_frame.view_uniform_offset_views,
            max_phase_frame.view_preprocess_bind_groups,
            max_phase_frame.view_mesh_bind_groups,
            max_phase_frame.no_indirect_drawing_views,
            max_phase_frame.draw_functions_total,
            max_phase_frame.draw_functions_resolved,
            max_phase_frame.draw_functions_missing,
            max_phase_frame.views_with_preprocess_bind_groups,
            max_phase_frame.preprocess_pipeline_resource_present,
            max_phase_frame.mesh_bind_groups_resource_present,
            max_phase_frame.opaque_mesh_bind_group_phase_present,
            max_phase_frame.mesh_view_bind_group_views,
            max_phase_frame.queued_entities,
            max_phase_frame.entities_with_mesh_asset,
            max_phase_frame.entities_with_render_mesh,
            max_phase_frame.entities_with_vertex_slice,
            max_phase_frame.entities_with_index_slice,
            max_phase_frame.indexed_mesh_count,
            max_phase_frame.total_mesh_indices,
            max_phase_frame.max_mesh_indices,
            max_phase_frame.entities_with_metadata_slab,
            max_phase_frame.entities_using_fallback_metadata_slab,
            max_phase_frame.entities_with_mesh_material_instance,
            max_phase_frame.prepared_material_assets,
            max_phase_frame.material_bind_group_allocators,
            max_phase_frame.entities_with_prepared_material,
            max_phase_frame.entities_with_material_allocator,
            max_phase_frame.entities_with_material_slab,
            max_phase_frame.entities_with_material_bind_group_ready,
            max_phase_frame.entities_with_mesh_bind_group,
            max_phase_frame.preprocess_compute_ready,
            max_phase_frame.preprocess_compute_total,
            max_phase_frame.preprocess_compute_queued,
            max_phase_frame.preprocess_compute_creating,
            max_phase_frame.preprocess_compute_failed,
            max_phase_frame.preprocess_compute_unregistered,
            max_phase_frame.multidrawable_batch_sets,
            max_phase_frame.batchable_bins,
            max_phase_frame.unbatchable_bins,
            max_phase_frame.non_empty_opaque_phases,
            max_phase_frame.gpu_mesh_input_count,
            max_phase_frame.finite_input_transforms,
            max_phase_frame.red_control_input_matches,
            max_phase_frame.red_control_input_index,
            max_phase_frame.red_control_input_draw,
            max_phase_frame.first_mesh_input_draws,
            max_phase_frame.first_input_translation,
            max_phase_frame.gpu_mesh_output_count,
            max_phase_frame.direct_preprocess_work_items,
            max_phase_frame.indexed_preprocess_work_items,
            max_phase_frame.non_indexed_preprocess_work_items,
            max_phase_frame.indexed_indirect_build_batches,
            max_phase_frame.non_indexed_indirect_build_batches,
            max_phase_frame.camera_world_position,
            max_phase_frame.camera_world_forward,
            max_phase_frame.red_control_clip,
            max_phase_frame.ready_pipelines,
            max_phase_frame.queued_pipelines,
            max_phase_frame.creating_pipelines,
            max_phase_frame.failed_pipelines,
            global_colors.iter().take(12).collect::<Vec<_>>(),
        );
        assert!(
            global_colors.len() > 8 && rendered_pixel_count > 0,
            "offscreen target must contain rendered material texels, colors={}, non-clear pixels={}, bounds={rendered_bounds:?}, bevy_control_screen_center={bevy_control_screen_center:?}, bevy_control_green_pixels={}, camera_right={camera_right:?}, camera_up={camera_up:?}, phase_frames={}, max_phase_frame={max_phase_frame:?}",
            global_colors.len(),
            rendered_pixel_count,
            bevy_control_green_pixel_count,
            phase_frames.len(),
        );

        let crop_centers = (0..10)
            .map(|index| {
                let tile_x = (index % 4) as f32 * PITCH + 0.5;
                let tile_z = (index / 4) as f32 * PITCH + 0.5;
                let tile_center_clip = clip_from_world * Vec3::new(tile_x, 0.5, tile_z).extend(1.0);
                assert!(
                    tile_center_clip.w.is_finite() && tile_center_clip.w > 0.0,
                    "UV fixture tile center must project in front of the captured camera"
                );
                let tile_center_ndc = tile_center_clip.truncate() / tile_center_clip.w;
                let tile_center_pixels = [
                    (tile_center_ndc.x * 0.5 + 0.5) * TARGET_EDGE as f32,
                    (0.5 - tile_center_ndc.y * 0.5) * TARGET_EDGE as f32,
                ];
                let rounded_tile_center_pixels = tile_center_pixels.map(f32::round);
                let alignment_epsilon = 8.0 * f32::EPSILON * TARGET_EDGE as f32;
                assert!(
                    tile_center_pixels
                        .iter()
                        .zip(rounded_tile_center_pixels)
                        .all(|(pixel, rounded)| (*pixel - rounded).abs() <= alignment_epsilon),
                    "UV fixture tile center must align with the integer crop sample grid; projected={tile_center_pixels:?}"
                );
                [
                    rounded_tile_center_pixels[0] as usize,
                    rounded_tile_center_pixels[1] as usize,
                ]
            })
            .collect::<Vec<_>>();
        let crops = crop_centers
            .into_iter()
            .map(|center| crop_rgba(&capture, TARGET_EDGE as usize, center, CROP_EDGE))
            .collect::<Vec<_>>();

        // Readback must contain actual material texels, not merely a cleared render target.
        let unique_pixels = crops[0]
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        assert!(
            unique_pixels.len() > 8,
            "expected asymmetric texture data in crop; got {} colors: {:?}",
            unique_pixels.len(),
            unique_pixels.iter().take(16).collect::<Vec<_>>()
        );

        let mirror = mirror_crop_u(&crops[0], CROP_EDGE);
        let first_mirror_mismatch =
            crops[1]
                .iter()
                .zip(&mirror)
                .enumerate()
                .find_map(|(index, (actual, expected))| {
                    (actual != expected).then_some((
                        index % CROP_EDGE,
                        index / CROP_EDGE,
                        *actual,
                        *expected,
                    ))
                });
        if let Some((x, y, actual, expected)) = first_mirror_mismatch {
            eprintln!(
                "[VOXEL MIRROR FIRST MISMATCH] crop=({x},{y}) actual={actual:?} expected={expected:?}"
            );
        }
        assert_eq!(
            crops[1], mirror,
            "cube_mirrored_all must reverse rendered U"
        );
        assert_eq!(
            crops[2],
            rotate_crop_180(&crops[0], CROP_EDGE),
            "Y=180 must rotate the rendered face texture by 180 degrees"
        );
        assert_eq!(
            crops[3],
            mirror_crop_u(&crops[2], CROP_EDGE),
            "combined Y=180 and mirror-U must compose in rendered output"
        );

        let dirt_90_clockwise = rotate_crop_clockwise(&crops[4], CROP_EDGE);
        let dirt_90_counterclockwise = rotate_crop_counterclockwise(&crops[4], CROP_EDGE);
        assert!(
            crops[5] == dirt_90_clockwise || crops[5] == dirt_90_counterclockwise,
            "Y=90 must rotate the rendered UV field by a quarter turn"
        );
        assert_eq!(
            crops[6],
            rotate_crop_180(&crops[4], CROP_EDGE),
            "Y=180 must rotate the rendered UV field by a half turn"
        );
        assert!(
            crops[7] == dirt_90_clockwise || crops[7] == dirt_90_counterclockwise,
            "Y=270 must rotate the rendered UV field by a quarter turn"
        );
        assert_eq!(
            crops[9], crops[4],
            "uvlock=true must preserve the world-facing UV orientation after Y rotation"
        );
    }

    #[derive(Resource, Clone, Default)]
    struct CandidatePbrReadbackState {
        entities: Option<[Entity; 2]>,
        data: Arc<Mutex<[Option<Vec<u8>>; 2]>>,
        scene_ready: bool,
    }

    #[derive(Resource, Clone)]
    struct CandidatePbrPhaseFrames(Arc<Mutex<Vec<VoxelGpuOpaquePhaseFrame>>>);

    #[derive(Resource, Clone)]
    pub(super) struct CandidatePbrAdapterInfo(
        pub(super) Arc<Mutex<Option<bevy::render::renderer::RenderAdapterInfo>>>,
    );

    fn capture_candidate_pbr_readback(
        event: On<bevy::render::gpu_readback::ReadbackComplete>,
        state: Res<CandidatePbrReadbackState>,
    ) {
        let Some(entities) = state.entities else {
            return;
        };
        if let Some(index) = entities.iter().position(|entity| *entity == event.entity) {
            state
                .data
                .lock()
                .expect("candidate PBR readback mutex poisoned")[index] = Some(event.data.clone());
        }
    }

    fn setup_candidate_pbr_scene(
        mut commands: Commands,
        config: Res<crate::config::RuntimeConfig>,
        asset_server: Res<AssetServer>,
        block_materials: Res<crate::blocks::BlockMaterials>,
        mut standard_materials: ResMut<Assets<StandardMaterial>>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut images: ResMut<Assets<Image>>,
        mut readbacks: ResMut<CandidatePbrReadbackState>,
    ) {
        if readbacks.scene_ready || !block_materials.is_ready() {
            return;
        }

        const CANDIDATES: [&str; 4] = ["dirt", "coarse_dirt", "granite", "bedrock"];
        assert!(
            block_materials.failures.is_empty(),
            "production compiled material loading reported failures: {:?}",
            block_materials.failures
        );
        assert_eq!(
            config.blocks.blocks.len(),
            CANDIDATES.len(),
            "fixture config must be restricted to the four candidate material definitions"
        );
        assert_eq!(
            block_materials.materials.len(),
            CANDIDATES.len(),
            "production loader must produce exactly four candidate material handles"
        );

        for block_id in CANDIDATES {
            let definition = config.blocks.blocks.get(block_id).unwrap_or_else(|| {
                panic!("candidate '{block_id}' is absent from data/blocks.json")
            });
            assert_eq!(
                definition.textures.pbr_format,
                crate::config::PbrTextureFormat::OldPbr,
                "{block_id} compiled maps must use the configured oldPBR decoder"
            );
            assert!(
                definition.textures.normal.is_some() && definition.textures.specular.is_some(),
                "{block_id} must configure both normal/height and specular source dependencies"
            );
            let expected_albedo_path = format!("textures/block/{block_id}.png");
            let expected_normal_path = format!("textures/block/{block_id}_n.png");
            let expected_specular_path = format!("textures/block/{block_id}_s.png");
            assert_eq!(
                definition.textures.albedo, expected_albedo_path,
                "{block_id} production albedo dependency changed"
            );
            assert_eq!(
                definition.textures.normal.as_deref(),
                Some(expected_normal_path.as_str()),
                "{block_id} production normal dependency changed"
            );
            assert_eq!(
                definition.textures.specular.as_deref(),
                Some(expected_specular_path.as_str()),
                "{block_id} production specular dependency changed"
            );
            assert!(
                !definition.textures.normal_map_y_flip,
                "{block_id} expected source-configured normal-map Y orientation changed"
            );

            let material_handle = block_materials
                .materials
                .get(block_id)
                .unwrap_or_else(|| panic!("production material handle missing for '{block_id}'"));
            let material = standard_materials
                .get(material_handle)
                .unwrap_or_else(|| panic!("production StandardMaterial missing for '{block_id}'"));

            let load_and_check = |filename: &str,
                                  expected_format: TextureFormat,
                                  expected_mips: u32|
             -> Handle<Image> {
                let path = format!("textures/compiled/{block_id}/{filename}");
                let handle = asset_server.load::<Image>(path.clone());
                assert!(
                    asset_server.is_loaded_with_dependencies(handle.id()),
                    "{block_id}/{filename} dependencies did not reach Loaded"
                );
                let image = images.get(&handle).unwrap_or_else(|| {
                    panic!("{block_id}/{filename} is absent from Assets<Image>")
                });
                let descriptor = &image.texture_descriptor;
                assert_eq!(
                    descriptor.size.width, 1024,
                    "{block_id}/{filename} width changed"
                );
                assert_eq!(
                    descriptor.size.height, 1024,
                    "{block_id}/{filename} height changed"
                );
                assert_eq!(
                    descriptor.size.depth_or_array_layers, 1,
                    "{block_id}/{filename} must be a 2D image"
                );
                assert_eq!(
                    descriptor.format, expected_format,
                    "{block_id}/{filename} GPU texture format changed"
                );
                assert_eq!(
                    descriptor.mip_level_count, expected_mips,
                    "{block_id}/{filename} mip contract changed"
                );
                handle
            };

            let albedo = load_and_check("albedo.ktx2", TextureFormat::Bc7RgbaUnormSrgb, 11);
            let normal = load_and_check("normal_rg.ktx2", TextureFormat::Bc5RgUnorm, 11);
            let depth = load_and_check("depth.ktx2", TextureFormat::Bc4RUnorm, 1);
            let metallic_roughness =
                load_and_check("metallic_roughness_rg.ktx2", TextureFormat::Bc5RgUnorm, 11);

            assert_eq!(
                material.base_color_texture.as_ref().map(Handle::id),
                Some(albedo.id()),
                "{block_id} StandardMaterial must retain its actual compiled albedo handle"
            );
            assert_eq!(
                material.normal_map_texture.as_ref().map(Handle::id),
                Some(normal.id()),
                "{block_id} StandardMaterial must retain its actual compiled normal handle"
            );
            assert_eq!(
                material.depth_map.as_ref().map(Handle::id),
                Some(depth.id()),
                "{block_id} StandardMaterial must retain its actual compiled depth handle"
            );
            assert_eq!(
                material.metallic_roughness_texture.as_ref().map(Handle::id),
                Some(metallic_roughness.id()),
                "{block_id} StandardMaterial must retain its actual compiled metallic/roughness handle"
            );
            assert!(
                material.emissive_texture.is_none(),
                "{block_id} manifest does not declare an emissive KTX2 output"
            );
            assert!(
                material.occlusion_texture.is_none(),
                "{block_id} does not declare an independent AO map"
            );
            assert!(!material.flip_normal_map_y);
            assert!((material.metallic - 1.0).abs() <= f32::EPSILON);
            assert!((material.perceptual_roughness - 1.0).abs() <= f32::EPSILON);
            assert!((material.reflectance - 0.5).abs() <= f32::EPSILON);
            assert!(
                (material.parallax_depth_scale - definition.textures.parallax_depth_scale * 1.15)
                    .abs()
                    <= 1.0e-6,
                "{block_id} effective Relief depth scale differs from production config"
            );
            assert_eq!(
                material.max_parallax_layer_count, definition.textures.parallax_layers,
                "{block_id} Relief layer count differs from production config"
            );
            assert!(
                matches!(
                    &material.parallax_mapping_method,
                    bevy::pbr::ParallaxMappingMethod::Relief { max_steps }
                        if *max_steps == definition.textures.parallax_relief_steps
                ),
                "{block_id} Relief refinement count differs from production config"
            );
        }

        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        // Granite uses the pinned official vanilla blockstate/model graph resolved above.
        // Dirt is loaded from its exact unresolved canonical descriptor; the other controls
        // remain test-only full-cube mappings.
        let mut registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let template = registry
            .definition(&stone_id)
            .expect("test full-cube template must exist")
            .capabilities
            .clone();
        let catalogue_source = std::fs::read(project_root.join("data/voxel_block_catalogue.json"))
            .expect("pinned block catalogue must be readable for canonical Dirt rendering");
        let catalogue: serde_json::Value = serde_json::from_slice(&catalogue_source)
            .expect("pinned block catalogue must remain valid JSON");
        for block_id in CANDIDATES {
            if block_id == "dirt" {
                let entry = catalogue["entries"]
                    .as_array()
                    .expect("canonical block catalogue must contain entries")
                    .iter()
                    .find(|entry| entry["block_id"] == "minecraft:dirt")
                    .expect("canonical Dirt identity must exist");
                assert_eq!(
                    entry["status"], "unresolved",
                    "Dirt remains unresolved until candidate-specific review and admission"
                );
                let definition: BlockStateDefinition =
                    serde_json::from_value(entry["definition"].clone())
                        .expect("canonical Dirt descriptor must deserialize");
                assert_eq!(definition.block_id.to_string(), "minecraft:dirt");
                assert_eq!(
                    definition.capabilities.model.geometry,
                    ModelGeometry::FullCube
                );
                assert_eq!(
                    definition.capabilities.model_variants.len(),
                    4,
                    "the pinned Dirt blockstate has four model applications"
                );
                assert_eq!(definition.capabilities.collision, CollisionShape::FullCube);
                assert_eq!(
                    definition.capabilities.selection,
                    crate::voxel::SelectionShape::SameAsCollision
                );
                assert_eq!(definition.capabilities.occlusion.full_faces.len(), 6);
                assert_eq!(
                    definition.capabilities.mining.drop_item_numeric_ids,
                    vec![15]
                );
                registry
                    .register(definition)
                    .expect("canonical unresolved Dirt descriptor must satisfy runtime schema");
                continue;
            }

            let definition = config.blocks.blocks.get(block_id).unwrap();
            let mut capabilities = template.clone();
            let project_maps = FaceTextureMaps {
                albedo: Some(definition.textures.albedo.clone()),
                normal: definition.textures.normal.clone(),
                specular: definition.textures.specular.clone(),
                ..default()
            };
            if block_id == "granite" {
                // Granite is sourced from the pinned vanilla selector and cube_all → cube
                // parent graph; only its texture bytes are adapted to the project's Miejojo PBR
                // family. This is not a test-only cube substituted for the official model.
                let official = super::build_official_granite_fixture_model(project_maps.clone())
                    .expect("pinned official Granite model graph must resolve");
                assert_eq!(official.model_id, "minecraft:block/granite");
                assert_eq!(official.texture_id, "minecraft:block/granite");
                capabilities.model = official.model;
            } else {
                capabilities.model.default_texture = Some(project_maps);
            }
            registry
                .register(BlockStateDefinition {
                    block_id: NamespacedId::parse(&format!("minecraft:{block_id}")).unwrap(),
                    properties: BTreeMap::new(),
                    capabilities,
                })
                .unwrap();
        }

        let dimension = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], dimension).unwrap()))
            .collect::<Vec<_>>();
        let candidate_xs = [2_i64, 6, 10, 14];
        for (block_id, block_x) in CANDIDATES.into_iter().zip(candidate_xs) {
            chunks[0]
                .set_block_state_registered(
                    BlockPosition {
                        x: block_x,
                        y: 0,
                        z: 4,
                    },
                    BlockStateKey::simple(&format!("minecraft:{block_id}")).unwrap(),
                    &registry,
                )
                .unwrap();
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let render = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |state, face, maps| {
                crate::terrain::resolve_voxel_material_key(state, face, maps, &config)
            },
        )
        .expect("official Granite plus the remaining candidate controls must mesh through the production material and voxel builders");
        assert_eq!(render.block_count, CANDIDATES.len());
        assert_eq!(render.visible_face_count, CANDIDATES.len() * 6);
        assert_eq!(render.meshes.len(), CANDIDATES.len());
        for (_chunk_coordinate, material_key, mesh) in render.meshes {
            assert!(
                mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(),
                "production voxel mesh for '{material_key}' must provide the tangent frame required by StandardMaterial normal mapping"
            );
            let material = block_materials
                .materials
                .get(&material_key)
                .unwrap_or_else(|| panic!("no production PBR material for '{material_key}'"));
            commands.spawn((
                Name::new(format!("p1-05a-candidate-pbr-{material_key}")),
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::Visible,
            ));
        }

        // An unlit control diagnoses target/view visibility only. It is excluded from every
        // candidate crop and never substitutes for a candidate's production PBR material.
        assert!(
            standard_materials
                .get(&block_materials.materials["dirt"])
                .is_some(),
            "Dirt production material must exist before creating the diagnostic control"
        );
        let control_material = standard_materials.add(StandardMaterial {
            base_color: Color::srgb(0.0, 1.0, 0.0),
            unlit: true,
            cull_mode: None,
            ..default()
        });
        let control_mesh = meshes.add(Mesh::from(Cuboid::new(0.4, 0.4, 0.4)));
        commands.spawn((
            Name::new("p1-05a-unlit-view-control"),
            Mesh3d(control_mesh),
            MeshMaterial3d(control_material),
            Transform::from_xyz(8.0, 2.5, 4.5),
            Visibility::Visible,
        ));

        commands.spawn((
            DirectionalLight {
                illuminance: 32_000.0,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(-5.0, 10.0, 16.0).looking_at(Vec3::new(8.0, 0.5, 4.5), Vec3::Y),
        ));

        let mut targets = Vec::with_capacity(2);
        for _ in 0..2 {
            let mut target = Image::new_target_texture(
                TARGET_EDGE,
                TARGET_EDGE,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            targets.push(images.add(target));
        }

        let oblique_transform = Transform::from_translation(Vec3::new(8.0, 7.0, 18.0))
            .looking_at(Vec3::new(8.0, 0.5, 4.5), Vec3::Y);
        let grazing_transform = Transform::from_translation(Vec3::new(8.0, 1.5, 18.0))
            .looking_at(Vec3::new(8.0, 0.5, 4.5), Vec3::Y);
        let mut readback_entities = Vec::with_capacity(2);
        for (target, transform) in targets
            .into_iter()
            .zip([oblique_transform, grazing_transform])
        {
            commands.spawn((
                Camera3d::default(),
                bevy::camera::Exposure::SUNLIGHT,
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.025, 0.04)),
                    ..default()
                },
                RenderTarget::Image(target.clone().into()),
                Projection::Orthographic(OrthographicProjection {
                    scale: 16.0 / TARGET_EDGE as f32,
                    ..OrthographicProjection::default_3d()
                }),
                Msaa::Off,
                bevy::core_pipeline::tonemapping::Tonemapping::KhronosPbrNeutral,
                bevy::core_pipeline::tonemapping::DebandDither::Disabled,
                transform,
            ));
            readback_entities.push(commands.spawn(Readback::texture(target)).id());
        }
        readbacks.entities = Some([readback_entities[0], readback_entities[1]]);
        readbacks.scene_ready = true;
    }

    fn finish_candidate_pbr_readback(
        readbacks: Res<CandidatePbrReadbackState>,
        phase_frames: Res<CandidatePbrPhaseFrames>,
        mut exit: MessageWriter<AppExit>,
        mut frames: Local<u32>,
    ) {
        *frames += 1;
        let readback_ready = readbacks.scene_ready
            && readbacks
                .data
                .lock()
                .expect("candidate PBR readback mutex poisoned")
                .iter()
                .all(Option::is_some);
        let phase_ready = phase_frames
            .0
            .lock()
            .expect("candidate PBR render diagnostics mutex poisoned")
            .iter()
            .any(|frame| {
                frame.visible_material_instances >= 4
                    && frame.visible_prepared_materials >= 4
                    && frame.visible_material_bind_groups >= 4
                    && frame.ready_pipelines > 0
                    && frame.failed_pipelines == 0
                    && frame.queued_pipelines == 0
                    && frame.creating_pipelines == 0
            });
        if (readback_ready && phase_ready) || *frames >= 240 {
            exit.write(AppExit::Success);
        }
    }

    fn candidate_pbr_crop_statistics(capture: &[u8], center: [usize; 2]) -> (usize, usize) {
        const EDGE: usize = 24;
        assert_eq!(
            capture.len(),
            TARGET_EDGE as usize * TARGET_EDGE as usize * 4
        );
        let background: [u8; 4] = capture[..4].try_into().unwrap();
        let mut unique = std::collections::BTreeSet::new();
        let mut covered = 0;
        for y in center[1] - EDGE / 2..center[1] + EDGE / 2 {
            for x in center[0] - EDGE / 2..center[0] + EDGE / 2 {
                let offset = (y * TARGET_EDGE as usize + x) * 4;
                let pixel: [u8; 4] = capture[offset..offset + 4].try_into().unwrap();
                unique.insert(pixel);
                covered += usize::from(pixel != background && pixel[3] != 0);
            }
        }
        (covered, unique.len())
    }

    fn finish_candidate_flower_readback(
        readbacks: Res<CandidatePbrReadbackState>,
        phase_frames: Res<CandidatePbrPhaseFrames>,
        mut exit: MessageWriter<AppExit>,
        mut frames: Local<u32>,
    ) {
        *frames += 1;
        let readback_ready = readbacks.scene_ready
            && readbacks
                .data
                .lock()
                .expect("flower readback mutex poisoned")
                .iter()
                .all(Option::is_some);
        let phase_ready = phase_frames
            .0
            .lock()
            .expect("flower render diagnostics mutex poisoned")
            .iter()
            .any(|frame| {
                frame.visible_material_instances >= 2
                    && frame.visible_prepared_materials >= 2
                    && frame.visible_material_bind_groups >= 2
                    && frame.ready_pipelines > 0
                    && frame.failed_pipelines == 0
                    && frame.queued_pipelines == 0
                    && frame.creating_pipelines == 0
            });
        if *frames == 240 {
            let capture_lengths = readbacks
                .data
                .lock()
                .expect("flower readback mutex poisoned")
                .each_ref()
                .map(|capture| capture.as_ref().map(Vec::len));
            let phase = phase_frames
                .0
                .lock()
                .expect("flower render diagnostics mutex poisoned")
                .iter()
                .copied()
                .max_by_key(|frame| frame.visible_prepared_materials)
                .map(|frame| {
                    (
                        frame.visible_material_instances,
                        frame.visible_prepared_materials,
                        frame.visible_material_bind_groups,
                        frame.ready_pipelines,
                        frame.failed_pipelines,
                        frame.queued_pipelines,
                        frame.creating_pipelines,
                    )
                });
            info!(
                "Flower readback watchdog: scene_ready={} expected_entities={:?} capture_bytes={:?} phase={:?}",
                readbacks.scene_ready, readbacks.entities, capture_lengths, phase
            );
        }
        if (readback_ready && phase_ready) || *frames >= 240 {
            exit.write(AppExit::Success);
        }
    }

    fn wait_for_candidate_flower_readback_device(
        render_device: Res<bevy::render::renderer::RenderDevice>,
        readbacks: Query<(), With<Readback>>,
        mut waited: Local<bool>,
    ) {
        if *waited || readbacks.is_empty() {
            return;
        }
        *waited = true;
        let extracted_count = readbacks.iter().count();
        let wait_result = render_device.poll(bevy::render::render_resource::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        });
        info!(
            "Candidate-flower readback device wait: extracted_readbacks={} result={:?}",
            extracted_count, wait_result
        );
        if let Err(error) = wait_result {
            warn!("Candidate-flower readback device wait failed: {error}");
        }
    }

    fn setup_candidate_flower_scene(
        mut commands: Commands,
        config: Res<crate::config::RuntimeConfig>,
        block_materials: Res<crate::blocks::BlockMaterials>,
        mut standard_materials: ResMut<Assets<StandardMaterial>>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut images: ResMut<Assets<Image>>,
        mut readbacks: ResMut<CandidatePbrReadbackState>,
    ) {
        if readbacks.scene_ready || !block_materials.is_ready() {
            return;
        }

        const CANDIDATES: [&str; 2] = ["dandelion", "poppy"];
        assert!(
            block_materials.failures.is_empty(),
            "flower procedural fallback material loading reported failures: {:?}",
            block_materials.failures
        );
        assert_eq!(
            config.blocks.blocks.len(),
            CANDIDATES.len(),
            "flower render fixture must load only Dandelion and Poppy material definitions"
        );
        assert_eq!(
            block_materials.materials.len(),
            CANDIDATES.len(),
            "production material loading must produce exactly two flower fallback handles"
        );

        for (block_id, expected_shape) in [
            (
                "dandelion",
                crate::config::schema::ProceduralAlphaShape::Dandelion,
            ),
            ("poppy", crate::config::schema::ProceduralAlphaShape::Poppy),
        ] {
            let definition = config.blocks.blocks.get(block_id).unwrap();
            assert_eq!(
                definition.textures.procedural_alpha_shape,
                Some(expected_shape),
                "{block_id} must use its species-specific procedural flower silhouette"
            );
            assert_eq!(
                definition.textures.alpha_cutoff,
                Some(0.45),
                "{block_id} alpha-mask threshold must match the material contract"
            );
            assert!(
                !config
                    .paths
                    .assets_dir
                    .join(&definition.textures.albedo)
                    .is_file(),
                "{block_id} fixture must exercise the procedural alpha fallback, not an authored PNG"
            );

            let material_handle = block_materials
                .materials
                .get(block_id)
                .unwrap_or_else(|| panic!("flower StandardMaterial missing for '{block_id}'"));
            let material = standard_materials.get(material_handle).unwrap_or_else(|| {
                panic!("flower StandardMaterial asset missing for '{block_id}'")
            });
            assert!(
                matches!(material.alpha_mode, bevy::prelude::AlphaMode::Mask(_)),
                "{block_id} must render as alpha-masked cutout"
            );
            assert!(material.double_sided && material.cull_mode.is_none());
            let albedo_handle = material
                .base_color_texture
                .as_ref()
                .expect("procedural flower StandardMaterial must bind its generated albedo");
            assert!(material.normal_map_texture.is_some());
            assert!(material.depth_map.is_some());
            let image = images
                .get(albedo_handle)
                .expect("procedural flower albedo must remain available for GPU upload");
            assert_eq!(image.texture_descriptor.size.width, 128);
            assert_eq!(image.texture_descriptor.size.height, 128);
            let bytes = image
                .data
                .as_deref()
                .expect("procedural flower albedo must retain its CPU image payload");
            let base_level_bytes = 128 * 128 * 4;
            assert!(bytes.len() >= base_level_bytes);
            let mut opaque = 0_usize;
            let mut transparent = 0_usize;
            for pixel in bytes[..base_level_bytes].chunks_exact(4) {
                match pixel[3] {
                    0 => transparent += 1,
                    255 => opaque += 1,
                    alpha => {
                        panic!("{block_id} flower alpha mask must be binary, found alpha={alpha}")
                    }
                }
            }
            assert!(opaque > 0 && transparent > 0);
        }

        // Load the exact unresolved candidate descriptors. Registering them in this local
        // render-fixture registry does not alter RuntimeConfig, the canonical world registry,
        // or the supplement's Unresolved admission status.
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let supplement_path = project_root.join("data/voxel_block_candidates.json");
        let supplement_bytes = std::fs::read(&supplement_path)
            .expect("pinned flower candidate supplement must be present");
        let supplement: serde_json::Value = serde_json::from_slice(&supplement_bytes)
            .expect("flower candidate supplement must remain valid JSON");
        assert_eq!(supplement["schema_version"], 1);
        let entries = supplement["entries"]
            .as_array()
            .expect("candidate supplement must contain an entries array");
        let mut registry = BlockStateRegistry::new();
        for block_id in CANDIDATES {
            let canonical_id = format!("minecraft:{block_id}");
            let entry = entries
                .iter()
                .find(|entry| entry["block_id"] == canonical_id)
                .unwrap_or_else(|| panic!("candidate descriptor missing for {canonical_id}"));
            assert_eq!(entry["status"], "unresolved");
            let definition: BlockStateDefinition =
                serde_json::from_value(entry["definition"].clone())
                    .expect("unresolved flower render descriptor must deserialize");
            assert_eq!(definition.block_id.to_string(), canonical_id);
            assert_eq!(
                definition.capabilities.model.geometry,
                ModelGeometry::CrossedPlanes
            );
            assert_eq!(
                definition.capabilities.render_class,
                crate::voxel::RenderClass::DoubleSidedCutout
            );
            assert_eq!(definition.capabilities.collision, CollisionShape::None);
            assert!(matches!(
                definition.capabilities.position_offset,
                crate::voxel::BlockPositionOffset::MinecraftXz { .. }
            ));
            registry
                .register(definition)
                .expect("candidate render definitions must be internally canonical");
        }

        let dimension = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], dimension).unwrap()))
            .collect::<Vec<_>>();
        for (block_id, x) in CANDIDATES.into_iter().zip([4_i64, 12_i64]) {
            chunks[0]
                .set_block_state_registered(
                    BlockPosition { x, y: 0, z: 4 },
                    BlockStateKey::simple(&format!("minecraft:{block_id}")).unwrap(),
                    &registry,
                )
                .unwrap();
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let render = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |state, face, maps| {
                crate::terrain::resolve_voxel_material_key(state, face, maps, &config)
            },
        )
        .expect(
            "unresolved flower descriptors must build through the production crossed-plane mesher",
        );
        assert_eq!(render.block_count, CANDIDATES.len());
        assert_eq!(render.meshes.len(), CANDIDATES.len());
        for (_chunk_coordinate, material_key, mesh) in render.meshes {
            assert!(
                CANDIDATES.contains(&material_key.as_str()),
                "crossed-plane flower mesh resolved an unexpected material '{material_key}'"
            );
            assert!(mesh.attribute(Mesh::ATTRIBUTE_POSITION).is_some());
            assert!(mesh.attribute(Mesh::ATTRIBUTE_NORMAL).is_some());
            assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
            let material = block_materials
                .materials
                .get(&material_key)
                .unwrap_or_else(|| {
                    panic!("no procedural flower PBR material for '{material_key}'")
                });
            commands.spawn((
                Name::new(format!("unresolved-flower-render-{material_key}")),
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material.clone()),
                Transform::default(),
                Visibility::Visible,
            ));
        }

        commands.spawn((
            DirectionalLight {
                illuminance: 32_000.0,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(-5.0, 10.0, 16.0).looking_at(Vec3::new(8.0, 0.5, 4.5), Vec3::Y),
        ));

        let mut targets = Vec::with_capacity(2);
        for _ in 0..2 {
            let mut target = Image::new_target_texture(
                TARGET_EDGE,
                TARGET_EDGE,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            targets.push(images.add(target));
        }
        let oblique = Transform::from_translation(Vec3::new(8.0, 7.0, 18.0))
            .looking_at(Vec3::new(8.0, 0.5, 4.5), Vec3::Y);
        let grazing = Transform::from_translation(Vec3::new(8.0, 1.5, 18.0))
            .looking_at(Vec3::new(8.0, 0.5, 4.5), Vec3::Y);
        let mut readback_entities = Vec::with_capacity(2);
        for (target, transform) in targets.into_iter().zip([oblique, grazing]) {
            commands.spawn((
                Camera3d::default(),
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.025, 0.04)),
                    ..default()
                },
                RenderTarget::Image(target.clone().into()),
                Projection::Orthographic(OrthographicProjection {
                    scale: 16.0 / TARGET_EDGE as f32,
                    ..OrthographicProjection::default_3d()
                }),
                Msaa::Off,
                bevy::core_pipeline::tonemapping::Tonemapping::Linear,
                bevy::core_pipeline::tonemapping::DebandDither::Disabled,
                transform,
            ));
            readback_entities.push(commands.spawn(Readback::texture(target)).id());
        }
        readbacks.entities = Some([readback_entities[0], readback_entities[1]]);
        readbacks.scene_ready = true;
    }

    struct FlowerFixtureAssetRoot(std::path::PathBuf);

    impl Drop for FlowerFixtureAssetRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    static NEXT_FLOWER_FIXTURE_ASSET_ROOT: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    #[test]
    fn unresolved_flower_candidates_render_offscreen_with_procedural_alpha_pbr() {
        use std::path::PathBuf;

        use bevy::{
            app::ScheduleRunnerPlugin,
            asset::{AssetMode, AssetPlugin},
            window::{ExitCondition, WindowPlugin},
        };

        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let asset_root_id =
            NEXT_FLOWER_FIXTURE_ASSET_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let assets_root = std::env::temp_dir().join(format!(
            "25124-flower-render-assets-{}-{asset_root_id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&assets_root)
            .expect("isolated empty flower asset root must be creatable");
        let _assets_root_cleanup = FlowerFixtureAssetRoot(assets_root.clone());
        let config = crate::config::RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("project runtime config must load before the flower material fixture");
        let mut candidate_config = config;
        candidate_config
            .blocks
            .blocks
            .retain(|block_id, _| ["dandelion", "poppy"].contains(&block_id.as_str()));
        assert_eq!(candidate_config.blocks.blocks.len(), 2);

        let readback_data = Arc::new(Mutex::new([None, None]));
        let phase_frames = Arc::new(Mutex::new(Vec::new()));
        let adapter_capture = Arc::new(Mutex::new(None));
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_root.to_string_lossy().into_owned(),
                    mode: AssetMode::Unprocessed,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(bevy::render::RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    debug_flags:
                        bevy::render::RenderDebugFlags::ALLOW_COPIES_FROM_INDIRECT_PARAMETERS,
                    ..default()
                })
                .disable::<bevy::winit::WinitPlugin>(),
        );
        crate::blocks::register_block_material_texture_loading(&mut app);
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
        app.insert_resource(candidate_config)
            .insert_resource(CandidatePbrReadbackState {
                data: readback_data.clone(),
                ..default()
            })
            .insert_resource(CandidatePbrPhaseFrames(phase_frames.clone()))
            .add_observer(capture_candidate_pbr_readback)
            .add_systems(
                Update,
                (
                    crate::blocks::complete_texture_loads,
                    setup_candidate_flower_scene,
                    finish_candidate_flower_readback,
                )
                    .chain(),
            );

        let render_app = app
            .get_sub_app_mut(bevy::render::RenderApp)
            .expect("DefaultPlugins must install Bevy RenderApp");
        render_app
            .insert_resource(VoxelGpuOpaquePhaseDiagnostics(phase_frames.clone()))
            .insert_resource(CandidatePbrAdapterInfo(adapter_capture.clone()))
            .add_systems(
                bevy::render::Render,
                capture_voxel_opaque_phase_diagnostics
                    .after(bevy::render::RenderSystems::Prepare)
                    .before(bevy::render::RenderSystems::Render),
            );
        render_app.add_systems(
            bevy::render::Render,
            wait_for_candidate_flower_readback_device
                .in_set(bevy::render::RenderSystems::PostCleanup),
        );

        assert!(
            matches!(app.run(), AppExit::Success),
            "flower offscreen app must exit through its readback watchdog"
        );

        let captures = readback_data
            .lock()
            .expect("flower readback mutex poisoned")
            .clone();
        let oblique = captures[0]
            .as_ref()
            .expect("oblique flower camera must return a WGPU readback");
        let grazing = captures[1]
            .as_ref()
            .expect("grazing flower camera must return a WGPU readback");
        let phase_capture = phase_frames
            .lock()
            .expect("flower render diagnostics mutex poisoned")
            .iter()
            .copied()
            .max_by_key(|frame| frame.visible_prepared_materials)
            .expect("flower PBR render diagnostics must be captured");
        assert!(phase_capture.visible_material_instances >= 2);
        assert!(phase_capture.visible_prepared_materials >= 2);
        assert!(phase_capture.visible_material_bind_groups >= 2);
        assert!(
            phase_capture.failed_pipelines == 0
                && phase_capture.queued_pipelines == 0
                && phase_capture.creating_pipelines == 0
                && phase_capture.ready_pipelines > 0,
            "flower alpha-mask render pipelines must be ready: {phase_capture:?}"
        );

        let centers = [("dandelion", 4.5_f32), ("poppy", 12.5_f32)];
        let mut view_metrics = Vec::with_capacity(4);
        for (view_id, capture) in [("oblique", oblique), ("grazing", grazing)] {
            for (block_id, world_x) in centers {
                let center_x = ((world_x - 8.0) / 16.0 * TARGET_EDGE as f32
                    + TARGET_EDGE as f32 * 0.5)
                    .round() as usize;
                let center_y = TARGET_EDGE as usize / 2;
                let (covered_pixels, unique_colors) =
                    candidate_pbr_crop_statistics(capture, [center_x, center_y]);
                assert!(
                    covered_pixels > 12,
                    "{view_id} view did not show enough pixels for {block_id}: {covered_pixels}"
                );
                assert!(
                    unique_colors > 3,
                    "{view_id} view did not preserve procedural PBR variation for {block_id}: {unique_colors}"
                );
                eprintln!(
                    "[UNRESOLVED FLOWER GPU REVIEW] view={view_id} candidate={block_id} covered_pixels={covered_pixels} unique_colors={unique_colors} rgba_blake3={}",
                    crate::voxel::blake3_digest_hex(capture)
                );
                view_metrics.push(serde_json::json!({
                    "view_id": view_id,
                    "candidate_block_id": format!("minecraft:{block_id}"),
                    "candidate_crop": [
                        (center_x - 12) as u32,
                        (center_y - 12) as u32,
                        24_u32,
                        24_u32
                    ],
                    "covered_pixels": covered_pixels,
                    "unique_colors": unique_colors
                }));
            }
        }

        // Persist pending-review bytes under target/ so CI can attach them as an artifact.
        // The generated capture is not an admission receipt and does not change catalogue status.
        let evidence_root = project_root
            .join("target")
            .join("voxel-render-acceptance")
            .join("flower-candidates");
        std::fs::create_dir_all(&evidence_root)
            .expect("ignored flower GPU review directory must be creatable");
        let oblique_path = evidence_root.join("oblique.rgba");
        let grazing_path = evidence_root.join("grazing.rgba");
        std::fs::write(&oblique_path, oblique).expect("oblique flower GPU readback must persist");
        std::fs::write(&grazing_path, grazing).expect("grazing flower GPU readback must persist");
        let supplement_bytes = std::fs::read(project_root.join("data/voxel_block_candidates.json"))
            .expect("flower supplement bytes must remain readable");
        let material_bytes = std::fs::read(project_root.join("data/blocks.json"))
            .expect("project material definitions must remain readable");
        let renderer_source = std::fs::read(project_root.join("src/terrain/voxel_mesh.rs"))
            .expect("flower renderer test source must remain readable");
        // The main app drops its RenderApp at shutdown, so adapter metadata is copied
        // into shared test state from the live render world before the renderer exits.
        let adapter_info = adapter_capture
            .lock()
            .expect("flower adapter metadata mutex poisoned")
            .clone()
            .expect("flower render adapter metadata must be captured before shutdown");
        let manifest = serde_json::json!({
            "schema_version": 1,
            "status": "pending_review",
            "candidate_ids": ["minecraft:dandelion", "minecraft:poppy"],
            "candidate_catalogue_status": "unresolved",
            "candidate_supplement_blake3_256": crate::voxel::blake3_digest_hex(&supplement_bytes),
            "material_config_blake3_256": crate::voxel::blake3_digest_hex(&material_bytes),
            "renderer_source_blake3_256": crate::voxel::blake3_digest_hex(&renderer_source),
            "renderer": {
                "test_name": "unresolved_flower_candidates_render_offscreen_with_procedural_alpha_pbr",
                "bevy_version": "0.20.1",
                "target_width": TARGET_EDGE,
                "target_height": TARGET_EDGE,
                "pixel_format": "Rgba8UnormSrgb",
                "sample_count": 1,
                "tonemapping": "Linear",
                "deband_dither": "Disabled"
            },
            "adapter": {
                "name": adapter_info.name,
                "vendor": adapter_info.vendor,
                "device": adapter_info.device,
                "device_type": format!("{:?}", adapter_info.device_type),
                "driver": adapter_info.driver,
                "driver_info": adapter_info.driver_info,
                "backend": format!("{:?}", adapter_info.backend)
            },
            "pipeline": {
                "visible_material_instances": phase_capture.visible_material_instances,
                "visible_prepared_materials": phase_capture.visible_prepared_materials,
                "visible_material_bind_groups": phase_capture.visible_material_bind_groups,
                "ready_pipelines": phase_capture.ready_pipelines,
                "failed_pipelines": phase_capture.failed_pipelines,
                "queued_pipelines": phase_capture.queued_pipelines,
                "creating_pipelines": phase_capture.creating_pipelines
            },
            "readbacks": [
                {
                    "view_id": "oblique",
                    "relative_path": "oblique.rgba",
                    "byte_length": oblique.len(),
                    "blake3_256": crate::voxel::blake3_digest_hex(oblique)
                },
                {
                    "view_id": "grazing",
                    "relative_path": "grazing.rgba",
                    "byte_length": grazing.len(),
                    "blake3_256": crate::voxel::blake3_digest_hex(grazing)
                }
            ],
            "candidate_views": view_metrics
        });
        std::fs::write(
            evidence_root.join("pending-review.json"),
            serde_json::to_vec_pretty(&manifest)
                .expect("flower GPU review manifest must serialize"),
        )
        .expect("flower GPU review manifest must persist");
    }

    fn setup_rgba16_source_pbr_scene(
        mut commands: Commands,
        config: Res<crate::config::RuntimeConfig>,
        block_materials: Res<crate::blocks::BlockMaterials>,
        mut standard_materials: ResMut<Assets<StandardMaterial>>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut images: ResMut<Assets<Image>>,
        mut readbacks: ResMut<CandidatePbrReadbackState>,
    ) {
        if readbacks.scene_ready || !block_materials.is_ready() {
            return;
        }

        const FIXTURE_ID: &str = "rgba16_fixture";
        assert!(
            block_materials.failures.is_empty(),
            "RGBA16 source material load failures: {:?}",
            block_materials.failures
        );
        assert_eq!(config.blocks.blocks.len(), 1);
        assert_eq!(block_materials.materials.len(), 1);

        let material_handle = block_materials
            .materials
            .get(FIXTURE_ID)
            .expect("production source loader must create the RGBA16 fixture StandardMaterial");
        let material = standard_materials
            .get(material_handle)
            .expect("RGBA16 fixture StandardMaterial must be available");

        let albedo_handle = material
            .base_color_texture
            .as_ref()
            .expect("RGBA16 albedo must remain bound to StandardMaterial");
        let albedo = images
            .get(albedo_handle)
            .expect("quantized RGBA16 albedo image must be resident");
        assert_eq!(
            albedo.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(albedo.texture_descriptor.size.width, 64);
        assert_eq!(albedo.texture_descriptor.size.height, 64);
        assert_eq!(albedo.texture_descriptor.mip_level_count, 7);
        let albedo_data = albedo
            .data
            .as_deref()
            .expect("albedo mip chain must retain CPU data");
        assert!(albedo_data.len() > 64 * 64 * 4);

        let normal_handle = material
            .normal_map_texture
            .as_ref()
            .expect("RGBA16 normal source must produce a normal texture");
        let normal = images
            .get(normal_handle)
            .expect("decoded normal image must be resident");
        assert_eq!(normal.texture_descriptor.format, TextureFormat::Rgba8Unorm);
        assert_eq!(normal.texture_descriptor.mip_level_count, 7);

        let depth_handle = material
            .depth_map
            .as_ref()
            .expect("normal-alpha height must produce a depth texture");
        let depth = images
            .get(depth_handle)
            .expect("decoded depth image must be resident");
        assert_eq!(depth.texture_descriptor.format, TextureFormat::R8Unorm);
        assert_eq!(depth.texture_descriptor.mip_level_count, 1);

        let metal_handle = material
            .metallic_roughness_texture
            .as_ref()
            .expect("RGBA16 specular source must produce metallic/roughness");
        let metal = images
            .get(metal_handle)
            .expect("decoded metallic/roughness image must be resident");
        assert_eq!(metal.texture_descriptor.format, TextureFormat::Rgba8Unorm);
        assert_eq!(metal.texture_descriptor.mip_level_count, 7);
        assert!(
            material.emissive_texture.is_some(),
            "non-zero specular blue must preserve emissive data"
        );

        let mut registry = fixture_registry();
        let stone_id = NamespacedId::parse("minecraft:stone").unwrap();
        let mut capabilities = registry
            .definition(&stone_id)
            .expect("full-cube fixture template must exist")
            .capabilities
            .clone();
        capabilities.model.default_texture = Some(FaceTextureMaps {
            albedo: Some("textures/block/rgba16_fixture_albedo.png".to_owned()),
            normal: Some("textures/block/rgba16_fixture_normal.png".to_owned()),
            specular: Some("textures/block/rgba16_fixture_specular.png".to_owned()),
            ..default()
        });
        registry.register(BlockStateDefinition {
            block_id: NamespacedId::parse("test:rgba16_fixture").unwrap(),
            properties: BTreeMap::new(),
            capabilities,
        }).expect("test-only RGBA16 render descriptor must register in its disposable fixture registry");

        let dimension = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], dimension).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 8, y: 0, z: 8 },
                BlockStateKey::simple("test:rgba16_fixture").unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let render = build_voxel_region_render_only(
            &region,
            &registry,
            DVec3::ZERO,
            |_state, _face, _maps| Ok(FIXTURE_ID.to_owned()),
        )
        .expect("synthetic RGBA16 fixture must pass production voxel mesh construction");
        assert_eq!(render.block_count, 1);
        assert_eq!(render.visible_face_count, 6);
        assert_eq!(render.meshes.len(), 1);
        for (_chunk, material_key, mesh) in render.meshes {
            assert_eq!(material_key, FIXTURE_ID);
            assert!(mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
            commands.spawn((
                Name::new("rgba16-source-pbr-offscreen-fixture"),
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material_handle.clone()),
                Transform::default(),
                Visibility::Visible,
            ));
        }

        commands.spawn((
            DirectionalLight {
                illuminance: 32_000.0,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(-5.0, 8.0, 15.0).looking_at(Vec3::new(8.5, 0.5, 8.5), Vec3::Y),
        ));

        let mut targets = Vec::with_capacity(2);
        for _ in 0..2 {
            let mut target = Image::new_target_texture(
                TARGET_EDGE,
                TARGET_EDGE,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            targets.push(images.add(target));
        }
        let transforms = [
            Transform::from_translation(Vec3::new(11.0, 7.0, 16.0))
                .looking_at(Vec3::new(8.5, 0.5, 8.5), Vec3::Y),
            Transform::from_translation(Vec3::new(8.0, 1.5, 15.0))
                .looking_at(Vec3::new(8.5, 0.5, 8.5), Vec3::Y),
        ];
        let mut entities = Vec::with_capacity(2);
        for (target, transform) in targets.into_iter().zip(transforms) {
            commands.spawn((
                Camera3d::default(),
                bevy::camera::Exposure::SUNLIGHT,
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.025, 0.04)),
                    ..default()
                },
                RenderTarget::Image(target.clone().into()),
                Projection::Orthographic(OrthographicProjection {
                    scale: 4.0 / TARGET_EDGE as f32,
                    ..OrthographicProjection::default_3d()
                }),
                Msaa::Off,
                bevy::core_pipeline::tonemapping::Tonemapping::KhronosPbrNeutral,
                bevy::core_pipeline::tonemapping::DebandDither::Disabled,
                transform,
            ));
            entities.push(commands.spawn(Readback::texture(target)).id());
        }
        readbacks.entities = Some([entities[0], entities[1]]);
        readbacks.scene_ready = true;
    }

    fn finish_rgba16_source_pbr_readback(
        readbacks: Res<CandidatePbrReadbackState>,
        phase_frames: Res<CandidatePbrPhaseFrames>,
        mut exit: MessageWriter<AppExit>,
        mut frames: Local<u32>,
    ) {
        *frames += 1;
        let readback_ready = readbacks.scene_ready
            && readbacks
                .data
                .lock()
                .expect("RGBA16 readback mutex poisoned")
                .iter()
                .all(Option::is_some);
        let phase_ready = phase_frames
            .0
            .lock()
            .expect("RGBA16 phase diagnostics mutex poisoned")
            .iter()
            .any(|frame| {
                frame.visible_material_instances >= 1
                    && frame.visible_prepared_materials >= 1
                    && frame.visible_material_bind_groups >= 1
                    && frame.ready_pipelines > 0
                    && frame.failed_pipelines == 0
                    && frame.queued_pipelines == 0
                    && frame.creating_pipelines == 0
            });
        if (readback_ready && phase_ready) || *frames >= 240 {
            exit.write(AppExit::Success);
        }
    }

    #[test]
    fn rgba16_source_pbr_material_renders_offscreen_after_production_ingestion() {
        use std::path::PathBuf;

        use bevy::{
            app::ScheduleRunnerPlugin,
            asset::{AssetMode, AssetPlugin},
            window::{ExitCondition, WindowPlugin},
        };

        const EDGE: u32 = 64;
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = project_root
            .join("target")
            .join(format!("rgba16-source-pbr-{}", std::process::id()));
        let block_root = assets_root.join("textures").join("block");
        std::fs::create_dir_all(&block_root)
            .expect("ignored RGBA16 fixture directory must be creatable");

        let albedo =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(EDGE, EDGE, |x, y| {
                let r = (x * u32::from(u16::MAX) / (EDGE - 1)) as u16;
                let g = (y * u32::from(u16::MAX) / (EDGE - 1)) as u16;
                let b = ((x + y) * u32::from(u16::MAX) / (2 * (EDGE - 1))) as u16;
                image::Rgba([r, g, b, u16::MAX])
            });
        let normal =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(EDGE, EDGE, |x, y| {
                let height = ((x + y) * u32::from(u16::MAX) / (2 * (EDGE - 1))) as u16;
                image::Rgba([32_768, 32_768, u16::MAX, height])
            });
        let specular =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(EDGE, EDGE, |x, y| {
                let smoothness = (x * u32::from(u16::MAX) / (EDGE - 1)) as u16;
                let metalness = (y * u32::from(u16::MAX) / (EDGE - 1)) as u16;
                let emission = ((x + y) * u32::from(u16::MAX) / (2 * (EDGE - 1))) as u16;
                image::Rgba([smoothness, metalness, emission, u16::MAX])
            });
        image::DynamicImage::ImageRgba16(albedo)
            .save(block_root.join("rgba16_fixture_albedo.png"))
            .expect("synthetic RGBA16 albedo PNG must save");
        image::DynamicImage::ImageRgba16(normal)
            .save(block_root.join("rgba16_fixture_normal.png"))
            .expect("synthetic RGBA16 normal PNG must save");
        image::DynamicImage::ImageRgba16(specular)
            .save(block_root.join("rgba16_fixture_specular.png"))
            .expect("synthetic RGBA16 specular PNG must save");

        let mut config = crate::config::RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("project runtime config must load before RGBA16 source material fixture");
        let mut definition = config
            .blocks
            .blocks
            .get("dirt")
            .expect("Dirt texture settings provide a source-backed oldPBR template")
            .clone();
        definition.textures.albedo = "textures/block/rgba16_fixture_albedo.png".to_owned();
        definition.textures.normal = Some("textures/block/rgba16_fixture_normal.png".to_owned());
        definition.textures.specular =
            Some("textures/block/rgba16_fixture_specular.png".to_owned());
        definition.textures.occlusion = None;
        definition.textures.face_variants.clear();
        definition.textures.alpha_cutoff = None;
        definition.textures.procedural_alpha_shape = None;
        definition.textures.pbr_format = crate::config::PbrTextureFormat::OldPbr;
        config.blocks.blocks.clear();
        config
            .blocks
            .blocks
            .insert("rgba16_fixture".to_owned(), definition);
        config.blocks.selection_order = vec!["rgba16_fixture".to_owned()];

        let readback_data = Arc::new(Mutex::new([None, None]));
        let phase_frames = Arc::new(Mutex::new(Vec::new()));
        let adapter_capture = Arc::new(Mutex::new(None));
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_root.to_string_lossy().into_owned(),
                    mode: AssetMode::Unprocessed,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(bevy::render::RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    debug_flags:
                        bevy::render::RenderDebugFlags::ALLOW_COPIES_FROM_INDIRECT_PARAMETERS,
                    ..default()
                })
                .disable::<bevy::winit::WinitPlugin>(),
        );
        crate::blocks::register_block_material_texture_loading(&mut app);
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
        app.insert_resource(config)
            .insert_resource(CandidatePbrReadbackState {
                data: readback_data.clone(),
                ..default()
            })
            .insert_resource(CandidatePbrPhaseFrames(phase_frames.clone()))
            .add_observer(capture_candidate_pbr_readback)
            .add_systems(
                Update,
                (
                    crate::blocks::complete_texture_loads,
                    setup_rgba16_source_pbr_scene,
                    finish_rgba16_source_pbr_readback,
                )
                    .chain(),
            );

        let render_app = app
            .get_sub_app_mut(bevy::render::RenderApp)
            .expect("DefaultPlugins must install Bevy RenderApp");
        render_app
            .insert_resource(VoxelGpuOpaquePhaseDiagnostics(phase_frames.clone()))
            .insert_resource(CandidatePbrAdapterInfo(adapter_capture.clone()))
            .add_systems(
                bevy::render::Render,
                capture_voxel_opaque_phase_diagnostics
                    .after(bevy::render::RenderSystems::Prepare)
                    .before(bevy::render::RenderSystems::Render),
            );
        crate::blocks::register_block_material_texture_loading(&mut app);
        assert!(
            matches!(app.run(), AppExit::Success),
            "RGBA16 PBR offscreen app must exit through its readback watchdog"
        );

        let captures = readback_data
            .lock()
            .expect("RGBA16 readback mutex poisoned")
            .clone();
        let oblique = captures[0]
            .as_ref()
            .expect("oblique RGBA16 PBR view must read back");
        let grazing = captures[1]
            .as_ref()
            .expect("grazing RGBA16 PBR view must read back");
        let phase = phase_frames
            .lock()
            .expect("RGBA16 phase diagnostics mutex poisoned")
            .iter()
            .copied()
            .max_by_key(|frame| frame.visible_prepared_materials)
            .expect("RGBA16 source material must reach the GPU opaque phase");
        assert!(phase.visible_material_instances >= 1);
        assert!(phase.visible_prepared_materials >= 1);
        assert!(phase.visible_material_bind_groups >= 1);
        assert!(phase.ready_pipelines > 0);
        assert_eq!(phase.failed_pipelines, 0);
        assert_eq!(phase.queued_pipelines, 0);
        assert_eq!(phase.creating_pipelines, 0);
        assert!(
            adapter_capture
                .lock()
                .expect("RGBA16 adapter mutex poisoned")
                .is_some()
        );

        for (view, capture) in [("oblique", oblique), ("grazing", grazing)] {
            let (covered, colors) = candidate_pbr_crop_statistics(
                capture,
                [TARGET_EDGE as usize / 2, TARGET_EDGE as usize / 2],
            );
            assert!(
                covered > 24,
                "{view} RGBA16 material view should cover the center crop, found {covered} pixels"
            );
            assert!(
                colors > 4,
                "{view} RGBA16 material view should preserve authored variation, found {colors} colors"
            );
        }

        std::fs::write(assets_root.join("oblique.rgba"), oblique)
            .expect("oblique GPU evidence must persist under ignored target/");
        std::fs::write(assets_root.join("grazing.rgba"), grazing)
            .expect("grazing GPU evidence must persist under ignored target/");
    }
    #[test]
    fn candidate_production_pbr_materials_render_offscreen_with_compiled_textures() {
        use std::path::PathBuf;

        use bevy::{
            app::ScheduleRunnerPlugin,
            asset::{AssetMode, AssetPlugin},
            window::{ExitCondition, WindowPlugin},
        };

        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = project_root.join("assets");
        let config = crate::config::RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("project runtime config must load before the material fixture");
        let candidate_ids = ["dirt", "coarse_dirt", "granite", "bedrock"];
        let mut candidate_config = config;
        candidate_config
            .blocks
            .blocks
            .retain(|block_id, _| candidate_ids.contains(&block_id.as_str()));
        assert_eq!(candidate_config.blocks.blocks.len(), candidate_ids.len());

        let readback_data = Arc::new(Mutex::new([None, None]));
        let phase_frames = Arc::new(Mutex::new(Vec::new()));
        let adapter_capture = Arc::new(Mutex::new(None));
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_root.to_string_lossy().into_owned(),
                    mode: AssetMode::Unprocessed,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(bevy::render::RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    debug_flags:
                        bevy::render::RenderDebugFlags::ALLOW_COPIES_FROM_INDIRECT_PARAMETERS,
                    ..default()
                })
                .disable::<bevy::winit::WinitPlugin>(),
        );
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
        app.insert_resource(candidate_config)
            .insert_resource(CandidatePbrReadbackState {
                data: readback_data.clone(),
                ..default()
            })
            .insert_resource(CandidatePbrPhaseFrames(phase_frames.clone()))
            .add_observer(capture_candidate_pbr_readback)
            .add_systems(
                Update,
                (
                    crate::blocks::complete_texture_loads,
                    setup_candidate_pbr_scene,
                    finish_candidate_pbr_readback,
                )
                    .chain(),
            );

        let render_app = app
            .get_sub_app_mut(bevy::render::RenderApp)
            .expect("DefaultPlugins must install Bevy RenderApp");
        render_app
            .insert_resource(VoxelGpuOpaquePhaseDiagnostics(phase_frames.clone()))
            .insert_resource(CandidatePbrAdapterInfo(adapter_capture.clone()))
            .add_systems(
                bevy::render::Render,
                capture_voxel_opaque_phase_diagnostics
                    .after(bevy::render::RenderSystems::Prepare)
                    .before(bevy::render::RenderSystems::Render),
            );

        crate::blocks::register_block_material_texture_loading(&mut app);
        assert!(
            matches!(app.run(), AppExit::Success),
            "candidate PBR offscreen app must exit through its readback watchdog"
        );

        let captures = readback_data
            .lock()
            .expect("candidate PBR readback mutex poisoned")
            .clone();
        let oblique = captures[0]
            .as_ref()
            .expect("oblique candidate PBR camera must return a GPU readback");
        let grazing = captures[1]
            .as_ref()
            .expect("grazing candidate PBR camera must return a GPU readback");
        let phase_capture = phase_frames
            .lock()
            .expect("candidate PBR render diagnostics mutex poisoned")
            .iter()
            .copied()
            .max_by_key(|frame| frame.visible_prepared_materials)
            .expect("candidate PBR opaque phase diagnostics must be captured");
        assert!(phase_capture.visible_material_instances >= 4);
        assert!(
            phase_capture.visible_prepared_materials >= 4,
            "all four candidate StandardMaterials must reach Bevy's prepared material assets"
        );
        assert!(
            phase_capture.visible_material_bind_groups >= 4,
            "all four candidate StandardMaterials must have ready GPU bind groups"
        );
        assert!(
            phase_capture.failed_pipelines == 0
                && phase_capture.queued_pipelines == 0
                && phase_capture.creating_pipelines == 0
                && phase_capture.ready_pipelines > 0,
            "candidate PBR render pipelines must be ready without failures: {phase_capture:?}"
        );

        use std::{fs, path::Path};

        let block_xs = [2.5_f32, 6.5, 10.5, 14.5];
        let mut granite_view_metrics = Vec::with_capacity(2);
        let mut dirt_view_metrics = Vec::with_capacity(2);
        for (camera_name, capture) in [("oblique", oblique), ("grazing", grazing)] {
            for (block_id, world_x) in ["dirt", "coarse_dirt", "granite", "bedrock"]
                .into_iter()
                .zip(block_xs)
            {
                let center_x = ((world_x - 8.0) / 16.0 * TARGET_EDGE as f32 * 1.0
                    + TARGET_EDGE as f32 * 0.5)
                    .round() as usize;
                let center_y = TARGET_EDGE as usize / 2;
                let (covered_pixels, unique_colors) =
                    candidate_pbr_crop_statistics(capture, [center_x, center_y]);
                assert!(
                    covered_pixels > 100,
                    "{camera_name} view did not render enough pixels for {block_id}: {covered_pixels}"
                );
                assert!(
                    unique_colors > 8,
                    "{camera_name} view did not retain authored texture/PBR variation for {block_id}: {unique_colors}"
                );
                eprintln!(
                    "[P1-05A CANDIDATE PBR] camera={camera_name} block={block_id} covered_pixels={covered_pixels} unique_colors={unique_colors}"
                );
                if block_id == "granite" || block_id == "dirt" {
                    let metrics = (
                        camera_name,
                        [
                            (center_x - 12) as u32,
                            (center_y - 12) as u32,
                            24_u32,
                            24_u32,
                        ],
                        covered_pixels as u64,
                        unique_colors as u64,
                    );
                    if block_id == "granite" {
                        granite_view_metrics.push(metrics);
                    } else {
                        dirt_view_metrics.push(metrics);
                    }
                }
            }
        }

        assert_eq!(
            granite_view_metrics.len(),
            2,
            "only the two official-Granite candidate crops qualify for an admission receipt"
        );

        // Capture adapter metadata from the live RenderApp before shutdown, because
        // Bevy removes the render sub-app when App::run exits.
        let adapter_info = adapter_capture
            .lock()
            .expect("candidate PBR adapter metadata mutex poisoned")
            .clone()
            .expect("candidate PBR render adapter metadata must be captured before shutdown");
        let adapter = crate::voxel::VoxelRenderAcceptanceAdapter {
            name: adapter_info.name.clone(),
            vendor: adapter_info.vendor,
            device: adapter_info.device,
            device_type: format!("{:?}", adapter_info.device_type),
            driver: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
            backend: format!("{:?}", adapter_info.backend),
        };

        assert_eq!(
            dirt_view_metrics.len(),
            2,
            "canonical Dirt must be visible in both compiled-PBR review views"
        );
        let catalogue_source = fs::read(project_root.join("data/voxel_block_catalogue.json"))
            .expect("production voxel catalogue must be readable for Dirt review evidence");
        let material_bytes = fs::read(project_root.join("data/blocks.json"))
            .expect("project material definitions must be readable for Dirt review evidence");
        let catalogue_value: serde_json::Value = serde_json::from_slice(&catalogue_source)
            .expect("pinned block catalogue must remain valid JSON");
        let dirt_entry = catalogue_value["entries"]
            .as_array()
            .expect("canonical block catalogue must contain entries")
            .iter()
            .find(|entry| entry["block_id"] == "minecraft:dirt")
            .expect("canonical Dirt identity must remain present");
        assert_eq!(
            dirt_entry["status"], "unresolved",
            "Dirt remains unresolved until independent candidate review and admission"
        );
        let dirt_manifest_bytes =
            fs::read(assets_root.join("textures/compiled/dirt/manifest.json"))
                .expect("compiled Dirt material manifest must be readable");
        let dirt_descriptor_bytes =
            serde_json::to_vec(dirt_entry).expect("Dirt candidate descriptor must serialize");
        let dirt_evidence_root = project_root
            .join("target")
            .join("voxel-render-acceptance")
            .join("dirt-substrate");
        fs::create_dir_all(&dirt_evidence_root)
            .expect("Dirt pending-review evidence directory must be creatable");
        let mut dirt_candidate_views = Vec::with_capacity(2);
        for ((view_id, candidate_crop, covered_pixels, unique_colors), capture) in dirt_view_metrics
            .iter()
            .zip([oblique.as_slice(), grazing.as_slice()])
        {
            let filename = format!("{view_id}.rgba");
            let artifact_path = dirt_evidence_root.join(&filename);
            fs::write(&artifact_path, capture).unwrap_or_else(|error| {
                panic!("could not persist Dirt {view_id} readback: {error}")
            });
            assert_eq!(
                artifact_path.metadata().unwrap().len(),
                capture.len() as u64,
                "persisted Dirt {view_id} readback size must match the captured bytes"
            );
            dirt_candidate_views.push(serde_json::json!({
                "view_id": view_id,
                "candidate_block_id": "minecraft:dirt",
                "candidate_crop": candidate_crop,
                "covered_pixels": covered_pixels,
                "unique_colors": unique_colors
            }));
        }
        let dirt_review_manifest = serde_json::json!({
            "schema_version": 1,
            "status": "pending_review",
            "candidate_id": "minecraft:dirt",
            "candidate_catalogue_status": "unresolved",
            "canonical_candidate_descriptor_blake3_256":
                crate::voxel::blake3_digest_hex(&dirt_descriptor_bytes),
            "catalogue_source_blake3_256":
                crate::voxel::blake3_digest_hex(&catalogue_source),
            "material_config_blake3_256":
                crate::voxel::blake3_digest_hex(&material_bytes),
            "compiled_material_manifest_blake3_256":
                crate::voxel::blake3_digest_hex(&dirt_manifest_bytes),
            "renderer_source_blake3_256":
                crate::voxel::blake3_digest_hex(
                    &fs::read(project_root.join("src/terrain/voxel_mesh.rs"))
                        .expect("Dirt renderer source must remain readable")
                ),
            "renderer": {
                "test_name": "candidate_production_pbr_materials_render_offscreen_with_compiled_textures",
                "bevy_version": "0.20.1",
                "target_width": TARGET_EDGE,
                "target_height": TARGET_EDGE,
                "pixel_format": "Rgba8UnormSrgb",
                "sample_count": 1,
                "exposure_ev100": 15.0,
                "tonemapping": "KhronosPbrNeutral",
                "deband_dither": "Disabled"
            },
            "adapter": {
                "name": adapter.name,
                "vendor": adapter.vendor,
                "device": adapter.device,
                "device_type": adapter.device_type,
                "driver": adapter.driver,
                "driver_info": adapter.driver_info,
                "backend": adapter.backend
            },
            "pipeline": {
                "visible_material_instances": phase_capture.visible_material_instances,
                "visible_prepared_materials": phase_capture.visible_prepared_materials,
                "visible_material_bind_groups": phase_capture.visible_material_bind_groups,
                "ready_pipelines": phase_capture.ready_pipelines,
                "failed_pipelines": phase_capture.failed_pipelines,
                "queued_pipelines": phase_capture.queued_pipelines,
                "creating_pipelines": phase_capture.creating_pipelines
            },
            "readbacks": [
                {
                    "view_id": "oblique",
                    "relative_path": "oblique.rgba",
                    "byte_length": oblique.len(),
                    "blake3_256": crate::voxel::blake3_digest_hex(oblique)
                },
                {
                    "view_id": "grazing",
                    "relative_path": "grazing.rgba",
                    "byte_length": grazing.len(),
                    "blake3_256": crate::voxel::blake3_digest_hex(grazing)
                }
            ],
            "candidate_views": dirt_candidate_views
        });
        fs::write(
            dirt_evidence_root.join("pending-review.json"),
            serde_json::to_vec_pretty(&dirt_review_manifest)
                .expect("Dirt pending-review manifest must serialize"),
        )
        .expect("Dirt pending-review manifest must persist");
    }
}

/// Builds exact per-box colliders for registered partial collision shapes only.
///
/// Full cubes stay in the greedily merged static trimesh. Keeping partial boxes separate lets
/// Avian represent non-cubic shapes without replacing the efficient full-cube representation
/// or allocating an ECS entity per box.
pub(super) fn build_voxel_partial_collision_shapes(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
) -> Result<BTreeMap<[i64; 2], Vec<(Vec3, Quat, Collider)>>, String> {
    build_voxel_partial_collision_shapes_internal(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        None,
    )
}

fn build_voxel_partial_collision_shapes_internal(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    unavailable_chunk_coords: Option<&std::collections::BTreeSet<[i64; 2]>>,
) -> Result<BTreeMap<[i64; 2], Vec<(Vec3, Quat, Collider)>>, String> {
    region.validate()?;
    let mut output = BTreeMap::<[i64; 2], Vec<(Vec3, Quat, Collider)>>::new();
    for chunk in region.source_chunks() {
        if target_chunk.is_some_and(|target| target != chunk.chunk_coord)
            || unavailable_chunk_coords
                .is_some_and(|unavailable| unavailable.contains(&chunk.chunk_coord))
        {
            continue;
        }
        let chunk_origin_x = chunk.chunk_coord[0]
            .checked_mul(16)
            .ok_or_else(|| "voxel source chunk X origin overflows".to_owned())?;
        let chunk_origin_z = chunk.chunk_coord[1]
            .checked_mul(16)
            .ok_or_else(|| "voxel source chunk Z origin overflows".to_owned())?;
        for (&section_y, section) in chunk.sections() {
            for index in 0..SECTION_VOLUME {
                let state = section
                    .get(index)
                    .ok_or_else(|| format!("missing palette entry at voxel cell {index}"))?;
                if state.is_air() {
                    continue;
                }
                let canonical = registry.canonicalize(state)?;
                let definition = registry
                    .definition(&canonical.block_id)
                    .expect("canonicalization guarantees a registered definition");
                if !matches!(
                    &definition.capabilities.collision,
                    CollisionShape::Boxes { .. }
                ) {
                    continue;
                }
                let local_x = (index % 16) as i64;
                let local_z = ((index / 16) % 16) as i64;
                let local_y = (index / 256) as i32;
                let block_y = section_y
                    .checked_mul(SECTION_EDGE)
                    .and_then(|base| base.checked_add(local_y))
                    .ok_or_else(|| "voxel world Y coordinate overflows".to_owned())?;
                let world_x = chunk_origin_x
                    .checked_add(local_x)
                    .ok_or_else(|| "voxel world X coordinate overflows".to_owned())?;
                let world_z = chunk_origin_z
                    .checked_add(local_z)
                    .ok_or_else(|| "voxel world Z coordinate overflows".to_owned())?;
                let block_local = [
                    (world_x as f64 - terrain_origin_absolute.x) as f32,
                    (f64::from(block_y) - terrain_origin_absolute.y) as f32,
                    (world_z as f64 - terrain_origin_absolute.z) as f32,
                ];
                if block_local.iter().any(|value| !value.is_finite()) {
                    return Err(format!(
                        "voxel block ({world_x}, {block_y}, {world_z}) cannot be represented relative to its terrain origin"
                    ));
                }
                append_collision_shapes(
                    output.entry(chunk.chunk_coord).or_default(),
                    &definition.capabilities.collision,
                    block_local,
                )?;
            }
        }
    }
    Ok(output)
}

/// Per-source-chunk partial Avian colliders with the same captured dependency identity as
/// their full-cube mesh and render products.
pub(super) struct VoxelPartialCollisionProducts {
    pub shapes: BTreeMap<[i64; 2], Vec<(Vec3, Quat, Collider)>>,
    pub product_identities: BTreeMap<[i64; 2], VoxelChunkProductIdentity>,
}

pub(super) fn build_voxel_partial_collision_products(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    owner_revision: &VoxelProductOwnerRevision,
) -> Result<VoxelPartialCollisionProducts, String> {
    validate_voxel_product_owner_revision(
        owner_revision,
        region,
        registry,
        terrain_origin_absolute,
    )?;
    if target_chunk.is_some_and(|target| owner_revision.unloaded_chunk_coords.contains(&target)) {
        return Err(
            "requested partial-collider source chunk is unloaded in the captured owner epoch"
                .to_owned(),
        );
    }
    let shapes = build_voxel_partial_collision_shapes_internal(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        Some(owner_revision.unloaded_chunk_coords.as_ref()),
    )?;
    let product_identities =
        build_voxel_product_identities(region, target_chunk, Some(owner_revision))?;
    Ok(VoxelPartialCollisionProducts {
        shapes,
        product_identities,
    })
}

#[cfg(test)]
mod partial_collision_shape_tests {
    use super::*;

    #[test]
    fn partial_collision_boxes_keep_exact_unit_box_coverage_in_compound_collider() {
        let registered_box = UnitBox::new([0.25, 0.0, 0.25], [0.75, 0.5, 0.75]).unwrap();
        let mut shapes = Vec::new();
        append_collision_shapes(
            &mut shapes,
            &CollisionShape::Boxes {
                boxes: vec![registered_box],
            },
            [0.0; 3],
        )
        .unwrap();

        assert_eq!(shapes.len(), 1);
        let (position, rotation, box_collider) = shapes.pop().unwrap();
        assert_eq!(position, Vec3::new(0.5, 0.25, 0.5));
        assert_eq!(rotation, Quat::IDENTITY);

        let compound = Collider::compound(vec![(position, rotation, box_collider)]);
        assert!(
            compound.intersects_ray(
                Vec3::ZERO,
                Quat::IDENTITY,
                Vec3::new(0.5, 2.0, 0.5),
                Vec3::NEG_Y,
                2.0,
            ),
            "ray through the registered partial box must hit"
        );
        assert!(
            !compound.intersects_ray(
                Vec3::ZERO,
                Quat::IDENTITY,
                Vec3::new(0.1, 2.0, 0.5),
                Vec3::NEG_Y,
                2.0,
            ),
            "ray outside the registered partial box must miss"
        );
    }
}

#[cfg(test)]
struct OfficialGraniteFixtureModel {
    model_id: String,
    texture_id: String,
    parent_chain: Vec<String>,
    source_resource_sha256: [&'static str; 5],
    vanilla_texture_sha256: &'static str,
    model: crate::voxel::BlockModel,
}

/// Resolves the pinned Minecraft 1.19.2 Granite blockstate/model resources into the production
/// BlockModel descriptor. The JSON bytes below were read directly from the pinned client JAR:
/// SHA-256 blockstate=f0565cc44c3b15b560051ba668fa2738636ee3d936be4a95416ac1c3adfc24c4,
/// granite=f72ea815449f4bd7b0e87b7bc1cfdcf6f84e99534971df6cb612670adbd2735a,
/// cube_all=be3205d629ffb9e03834c3d1d083f8a2c62e9f9ae80820755129408634e9144a,
/// cube=3e4aacd02e816aeba38f83076596e18ded4cf49c01e17c62d1fce79850ffb84e,
/// block=3ef6c442f1ab55d2a57fa58e28bb831268159052659f12b453b637b31ded1da8.
#[cfg(test)]
fn build_official_granite_fixture_model(
    project_maps: FaceTextureMaps,
) -> Result<OfficialGraniteFixtureModel, String> {
    const SOURCE_RESOURCE_SHA256: [&str; 5] = [
        "f0565cc44c3b15b560051ba668fa2738636ee3d936be4a95416ac1c3adfc24c4",
        "f72ea815449f4bd7b0e87b7bc1cfdcf6f84e99534971df6cb612670adbd2735a",
        "be3205d629ffb9e03834c3d1d083f8a2c62e9f9ae80820755129408634e9144a",
        "3e4aacd02e816aeba38f83076596e18ded4cf49c01e17c62d1fce79850ffb84e",
        "3ef6c442f1ab55d2a57fa58e28bb831268159052659f12b453b637b31ded1da8",
    ];
    const VANILLA_TEXTURE_SHA256: &str =
        "1fe22cbe9883b7a27738e1c00bd43b0ca735d2882e1cb941ac9f4316afee7b69";
    const BLOCKSTATE: &str = r#"{
  "variants": {
    "": {
      "model": "minecraft:block/granite"
    }
  }
}"#;
    const GRANITE: &str = r#"{
  "parent": "minecraft:block/cube_all",
  "textures": {
    "all": "minecraft:block/granite"
  }
}"#;
    const CUBE_ALL: &str = r##"{
    "parent": "block/cube",
    "textures": {
        "particle": "#all",
        "down": "#all",
        "up": "#all",
        "north": "#all",
        "east": "#all",
        "south": "#all",
        "west": "#all"
    }
}"##;
    const CUBE: &str = r##"{
    "parent": "block/block",
    "elements": [
        { "from": [ 0, 0, 0 ],
          "to": [ 16, 16, 16 ],
          "faces": {
            "down":  { "texture": "#down", "cullface": "down" },
            "up":    { "texture": "#up", "cullface": "up" },
            "north": { "texture": "#north", "cullface": "north" },
            "south": { "texture": "#south", "cullface": "south" },
            "west":  { "texture": "#west", "cullface": "west" },
            "east":  { "texture": "#east", "cullface": "east" }
          }
        }
    ]
}"##;
    const BLOCK: &str = r#"{
    "gui_light": "side",
    "display": {
        "gui": {
            "rotation": [ 30, 225, 0 ],
            "translation": [ 0, 0, 0],
            "scale":[ 0.625, 0.625, 0.625 ]
        },
        "ground": {
            "rotation": [ 0, 0, 0 ],
            "translation": [ 0, 3, 0],
            "scale":[ 0.25, 0.25, 0.25 ]
        },
        "fixed": {
            "rotation": [ 0, 0, 0 ],
            "translation": [ 0, 0, 0],
            "scale":[ 0.5, 0.5, 0.5 ]
        },
        "thirdperson_righthand": {
            "rotation": [ 75, 45, 0 ],
            "translation": [ 0, 2.5, 0],
            "scale": [ 0.375, 0.375, 0.375 ]
        },
        "firstperson_righthand": {
            "rotation": [ 0, 45, 0 ],
            "translation": [ 0, 0, 0 ],
            "scale": [ 0.40, 0.40, 0.40 ]
        },
        "firstperson_lefthand": {
            "rotation": [ 0, 225, 0 ],
            "translation": [ 0, 0, 0 ],
            "scale": [ 0.40, 0.40, 0.40 ]
        }
    }
}"#;

    let blockstate: serde_json::Value = serde_json::from_str(BLOCKSTATE)
        .map_err(|error| format!("official Granite blockstate JSON is invalid: {error}"))?;
    let variants = blockstate
        .get("variants")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "official Granite blockstate has no variants object".to_owned())?;
    if variants.len() != 1 {
        return Err("official Granite must have exactly one empty-state selector".to_owned());
    }
    let selector = variants
        .get("")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "official Granite empty-state selector is missing".to_owned())?;
    if selector.len() != 1 {
        return Err("official Granite selector must contain only the model reference".to_owned());
    }
    let model_id = selector
        .get("model")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "official Granite selector has no model ID".to_owned())?
        .to_owned();
    if model_id != "minecraft:block/granite" {
        return Err(format!("unexpected official Granite model ID {model_id}"));
    }

    let resources = BTreeMap::from([
        ("minecraft:block/granite", GRANITE),
        ("minecraft:block/cube_all", CUBE_ALL),
        ("minecraft:block/cube", CUBE),
        ("minecraft:block/block", BLOCK),
    ]);
    let mut current = model_id.clone();
    let mut visited = std::collections::BTreeSet::new();
    let mut parent_chain = Vec::new();
    let mut textures = BTreeMap::<String, String>::new();
    let mut elements = None;

    for _ in 0..8 {
        if !visited.insert(current.clone()) {
            return Err(format!(
                "official Granite model graph contains a parent cycle at {current}"
            ));
        }
        let source = resources
            .get(current.as_str())
            .ok_or_else(|| format!("official Granite model parent {current} is unavailable"))?;
        let document: serde_json::Value = serde_json::from_str(source)
            .map_err(|error| format!("official Granite model {current} is invalid: {error}"))?;
        parent_chain.push(current.clone());

        if let Some(texture_map) = document
            .get("textures")
            .and_then(serde_json::Value::as_object)
        {
            for (role, value) in texture_map {
                let value = value.as_str().ok_or_else(|| {
                    format!("official Granite texture role {role} is not a string")
                })?;
                textures
                    .entry(role.clone())
                    .or_insert_with(|| value.to_owned());
            }
        }
        if elements.is_none() {
            elements = document.get("elements").cloned();
        }

        let Some(parent) = document.get("parent").and_then(serde_json::Value::as_str) else {
            break;
        };
        current = if parent.contains(':') {
            parent.to_owned()
        } else {
            format!("minecraft:{parent}")
        };
    }

    let expected_chain = [
        "minecraft:block/granite",
        "minecraft:block/cube_all",
        "minecraft:block/cube",
        "minecraft:block/block",
    ];
    if parent_chain.len() != expected_chain.len()
        || parent_chain
            .iter()
            .zip(expected_chain)
            .any(|(actual, expected)| actual.as_str() != expected)
    {
        return Err(format!(
            "official Granite parent closure differs: {parent_chain:?}"
        ));
    }

    let resolve_texture = |reference: &str| -> Result<String, String> {
        let mut value = reference.to_owned();
        for _ in 0..16 {
            let Some(alias) = value.strip_prefix('#') else {
                return Ok(value);
            };
            value = textures
                .get(alias)
                .cloned()
                .ok_or_else(|| format!("official Granite texture alias #{alias} is unresolved"))?;
        }
        Err(format!(
            "official Granite texture alias cycle begins at {reference}"
        ))
    };

    let texture_id = resolve_texture(
        textures
            .get("all")
            .ok_or_else(|| "official Granite cube_all parent has no #all texture".to_owned())?,
    )?;
    if texture_id != "minecraft:block/granite" {
        return Err(format!(
            "official Granite leaf resolved unexpected texture {texture_id}"
        ));
    }
    for role in ["particle", "down", "up", "north", "east", "south", "west"] {
        let resolved = resolve_texture(
            textures
                .get(role)
                .ok_or_else(|| format!("official Granite cube_all parent has no {role} role"))?,
        )?;
        if resolved != texture_id {
            return Err(format!(
                "official Granite {role} texture resolves to {resolved}"
            ));
        }
    }

    let elements = elements
        .and_then(|value| value.as_array().cloned())
        .ok_or_else(|| "official Granite cube parent has no elements array".to_owned())?;
    if elements.len() != 1 {
        return Err("official Granite cube parent must have exactly one element".to_owned());
    }
    let element = &elements[0];
    let from = element.get("from").and_then(serde_json::Value::as_array);
    let to = element.get("to").and_then(serde_json::Value::as_array);
    let is_cube = |coordinates: Option<&Vec<serde_json::Value>>, expected: [f64; 3]| {
        coordinates.is_some_and(|values| {
            values.len() == 3
                && values
                    .iter()
                    .zip(expected)
                    .all(|(value, expected)| value.as_f64() == Some(expected))
        })
    };
    if !is_cube(from, [0.0, 0.0, 0.0]) || !is_cube(to, [16.0, 16.0, 16.0]) {
        return Err("official Granite cube element is not the exact 0..16 full cube".to_owned());
    }
    let faces = element
        .get("faces")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "official Granite cube element has no face map".to_owned())?;
    if faces.len() != 6 {
        return Err("official Granite cube must declare exactly six directional faces".to_owned());
    }
    for face in ["down", "up", "north", "south", "west", "east"] {
        let descriptor = faces
            .get(face)
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| format!("official Granite {face} face descriptor is missing"))?;
        let face_texture = descriptor
            .get("texture")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("official Granite {face} face has no texture alias"))?;
        if resolve_texture(face_texture)? != texture_id {
            return Err(format!(
                "official Granite {face} face does not resolve to #all"
            ));
        }
        if descriptor
            .get("cullface")
            .and_then(serde_json::Value::as_str)
            != Some(face)
        {
            return Err(format!(
                "official Granite {face} face has an unexpected cullface"
            ));
        }
        if descriptor.contains_key("uv") {
            return Err(format!(
                "official Granite {face} face unexpectedly overrides default UVs"
            ));
        }
    }

    Ok(OfficialGraniteFixtureModel {
        model_id,
        texture_id,
        parent_chain,
        source_resource_sha256: SOURCE_RESOURCE_SHA256,
        vanilla_texture_sha256: VANILLA_TEXTURE_SHA256,
        model: crate::voxel::BlockModel {
            geometry: ModelGeometry::FullCube,
            face_textures: BTreeMap::new(),
            default_texture: Some(project_maps),
            face_uv: BTreeMap::new(),
            culling: FaceCullingRule::OpaqueFullFace,
        },
    })
}

#[cfg(test)]
mod official_granite_fixture_tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    use bevy::{math::DVec3, mesh::Mesh};

    use super::{
        build_minecraft_source_preview_meshes, build_official_granite_fixture_model,
        build_voxel_partial_collision_products, build_voxel_region_products,
        build_voxel_region_products_with_models,
    };
    use crate::{
        config::RuntimeConfig,
        terrain::voxel_collision::build_voxel_collision_products,
        voxel::{
            BlockFace, BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry,
            CollisionShapeTable, DimensionBounds, FaceCullingRule, MinecraftModelAssetCatalog,
            ModelGeometry, NamespacedId, VoxelChunk, VoxelChunkRegion, VoxelWorldOwner,
        },
    };

    #[test]
    fn source_preview_builder_emits_geometry_for_all_911_pinned_vanilla_default_states() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
        );
        if !path.exists() {
            return;
        }
        let library =
            crate::voxel::MinecraftBlockModelLibrary::load_implementation_manifest(&path).unwrap();
        assert_eq!(library.blockstate_count(), 911);

        let mut blocks_with_meshes = 0usize;
        let mut material_meshes = 0usize;
        let mut total_quads = 0usize;
        let mut unique_models = std::collections::BTreeSet::new();
        let mut unique_textures = std::collections::BTreeSet::new();
        let mut retained_tint_quads = 0usize;
        let mut retained_unshaded_quads = 0usize;

        for (index, block_id) in library.blockstate_ids().enumerate() {
            let blockstate = library.blockstate(block_id).expect("pinned blockstate");
            let properties = blockstate.default_properties.as_ref().unwrap_or_else(|| {
                panic!(
                    "{block_id} has no canonical default state: {:?}",
                    blockstate.default_state_blockers
                )
            });
            let position = BlockPosition {
                x: index as i64 * 17 - 7735,
                y: 64,
                z: 7735 - index as i64 * 11,
            };
            let previews = build_minecraft_source_preview_meshes(
                &library,
                block_id,
                properties,
                position,
                [0.0, 0.0, 0.0],
                |texture_id| Ok(format!("test-owner-material::{texture_id}")),
            )
            .unwrap_or_else(|error| panic!("{block_id} source preview failed: {error}"));

            if !previews.is_empty() {
                blocks_with_meshes += 1;
            }
            material_meshes += previews.len();
            for preview in previews {
                assert!(!preview.material_key.is_empty());
                assert!(!preview.quads.is_empty());
                total_quads += preview.quads.len();
                for quad in &preview.quads {
                    unique_models.insert(quad.model_id.clone());
                    unique_textures.insert(quad.texture_id.clone());
                    retained_tint_quads += usize::from(quad.tint_index.is_some());
                    retained_unshaded_quads += usize::from(!quad.shade);
                }
                // Unsupported source metadata remains attached to the CPU result rather than
                // being silently dropped by the preview adapter.
                let _unsupported_constructs = preview.unsupported_constructs;
                let _mesh = preview.mesh;
            }
        }

        assert!(blocks_with_meshes > 800, "too few pinned blocks emitted mesh geometry");
        assert!(material_meshes >= blocks_with_meshes);
        assert!(total_quads > 10_000, "source mesh output is unexpectedly sparse");
        assert!(unique_models.len() > 100);
        assert!(unique_textures.len() > 100);
        // The pinned library includes both tint-indexed faces and shade=false model elements.
        assert!(retained_tint_quads > 0);
        assert!(retained_unshaded_quads > 0);
    }

    fn runtime_config() -> RuntimeConfig {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("the project's current Granite material configuration must load")
    }

    fn granite_project_maps(config: &RuntimeConfig) -> crate::voxel::FaceTextureMaps {
        let textures = &config
            .blocks
            .blocks
            .get("granite")
            .expect("project Granite material definition must exist")
            .textures;
        crate::voxel::FaceTextureMaps {
            albedo: Some(textures.albedo.clone()),
            normal: textures.normal.clone(),
            specular: textures.specular.clone(),
            ..Default::default()
        }
    }

    fn granite_catalogue_definition() -> BlockStateDefinition {
        let catalogue: serde_json::Value =
            serde_json::from_str(include_str!("../../data/voxel_block_catalogue.json"))
                .expect("schema-v4 production catalogue JSON must parse");
        assert_eq!(catalogue["schema_version"].as_u64(), Some(4));
        let entry = catalogue["entries"]
            .as_array()
            .expect("production catalogue must contain entries")
            .iter()
            .find(|entry| entry["block_id"].as_str() == Some("minecraft:granite"))
            .expect("canonical Granite entry must exist");
        assert_eq!(entry["status"].as_str(), Some("unresolved"));
        assert_eq!(
            entry["canonical_source"].as_str(),
            Some("pinned_minecraft_1_19_2_block_index")
        );
        let evidence = entry["canonical_evidence"]
            .as_str()
            .expect("Granite canonical selector and material evidence must be retained");
        for required in [
            "blockstates/granite.json",
            "models/block/granite.json",
            "target_texture_dependency_status=project_material_sources_and_compiled_manifest_verified",
            "target_render_acceptance_status=unverified_offscreen_gpu_readback",
            "source_model_application_count=1",
        ] {
            assert!(
                evidence.contains(required),
                "Granite catalogue evidence is missing {required}"
            );
        }
        serde_json::from_value(entry["definition"].clone())
            .expect("Granite target definition must deserialize")
    }

    fn granite_boundary_region(registry: &BlockStateRegistry) -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let granite = BlockStateKey::simple("minecraft:granite").unwrap();
        for position in [
            crate::voxel::BlockPosition { x: 15, y: 0, z: 8 },
            crate::voxel::BlockPosition { x: 16, y: 0, z: 8 },
            crate::voxel::BlockPosition { x: 34, y: 0, z: 8 },
        ] {
            let coord = [position.x.div_euclid(16), position.z.div_euclid(16)];
            let index = (coord[0] + coord[1] * 8) as usize;
            chunks[index]
                .set_block_state_registered(position, granite.clone(), registry)
                .unwrap();
        }
        VoxelChunkRegion::new([0, 0], [0, 0], chunks)
            .unwrap()
            .with_boundary_chunks([VoxelChunk::new([-1, 0], bounds).unwrap()])
            .unwrap()
    }

    fn captured_owner(
        region: &VoxelChunkRegion,
        registry: &BlockStateRegistry,
        world_revision: u64,
        edit_ledger_revision: u64,
        unloaded_chunks: BTreeSet<[i64; 2]>,
    ) -> VoxelWorldOwner {
        let shape_table = CollisionShapeTable::from_registry(registry).unwrap();
        VoxelWorldOwner::new_with_edit_ledger_revision(
            "granite-fixture-world",
            world_revision,
            region.clone(),
            registry.clone(),
            shape_table,
            unloaded_chunks,
            BlockPosition { x: 0, y: 0, z: 0 },
            edit_ledger_revision,
        )
        .unwrap()
    }

    fn captured_owner_epoch_with_unloaded(
        region: &VoxelChunkRegion,
        registry: &BlockStateRegistry,
        world_revision: u64,
        edit_ledger_revision: u64,
        unloaded_chunks: BTreeSet<[i64; 2]>,
    ) -> crate::voxel::VoxelWorldEpoch {
        captured_owner(
            region,
            registry,
            world_revision,
            edit_ledger_revision,
            unloaded_chunks,
        )
        .read_epoch()
        .unwrap()
        .as_ref()
        .clone()
    }

    static MODEL_ASSET_FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct MinecraftModelFixtureDirectory(PathBuf);

    impl MinecraftModelFixtureDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock must be after UNIX epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "voxel-model-mesher-{}-{nonce}-{}",
                std::process::id(),
                MODEL_ASSET_FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).expect("model fixture directory must be created");
            Self(root)
        }
    }

    impl Drop for MinecraftModelFixtureDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn registered_custom_model_fixture() -> (
        BlockStateRegistry,
        MinecraftModelAssetCatalog,
        MinecraftModelFixtureDirectory,
    ) {
        let directory = MinecraftModelFixtureDirectory::new();
        let assets = directory.0.join("assets");
        let data = directory.0.join("data");
        fs::create_dir_all(assets.join("models/block")).unwrap();
        fs::create_dir_all(assets.join("textures/block")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("minecraft_resource_packs.json"),
            r#"{"schema_version":1,"namespace_roots":[{"namespace":"test","path":"."}]}"#,
        )
        .unwrap();
        fs::write(
            assets.join("models/block/test.json"),
            r##"{
                "textures": {
                    "top": "test:block/leaf",
                    "edge": "test:block/stem"
                },
                "elements": [{
                    "from": [0, 0, 0],
                    "to": [16, 16, 16],
                    "faces": {
                        "up": {"texture": "#top"},
                        "east": {"texture": "#edge", "cullface": "east"}
                    }
                }]
            }"##,
        )
        .unwrap();
        fs::write(assets.join("textures/block/leaf.png"), b"").unwrap();
        fs::write(assets.join("textures/block/stem.png"), b"").unwrap();

        let mut definition = BlockStateDefinition::full_cube("test:plant").unwrap();
        definition.capabilities.model.geometry = ModelGeometry::Custom {
            model_id: NamespacedId::parse("test:block/test").unwrap(),
        };
        definition.capabilities.model.culling = FaceCullingRule::OpaqueFullFace;
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        let catalog = MinecraftModelAssetCatalog::load(&data, &assets, &registry).unwrap();
        (registry, catalog, directory)
    }

    #[test]
    fn custom_model_zero_thickness_faces_keep_mesh_tangent_attributes() {
        let directory = MinecraftModelFixtureDirectory::new();
        let assets = directory.0.join("assets");
        let data = directory.0.join("data");
        fs::create_dir_all(assets.join("models/block")).unwrap();
        fs::create_dir_all(assets.join("textures/block")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("minecraft_resource_packs.json"),
            r#"{"schema_version":1,"namespace_roots":[{"namespace":"test","path":"."}]}"#,
        )
        .unwrap();
        fs::write(
            assets.join("models/block/thin.json"),
            r##"{
                "textures": {"all": "test:block/leaf"},
                "elements": [{
                    "from": [8, 0, 0],
                    "to": [8, 16, 16],
                    "faces": {
                        "down": {"texture": "#all"},
                        "up": {"texture": "#all"},
                        "north": {"texture": "#all"},
                        "south": {"texture": "#all"},
                        "west": {"texture": "#all"},
                        "east": {"texture": "#all"}
                    }
                }]
            }"##,
        )
        .unwrap();
        fs::write(assets.join("textures/block/leaf.png"), b"").unwrap();

        let mut definition = BlockStateDefinition::full_cube("test:thin_plant").unwrap();
        definition.capabilities.model.geometry = ModelGeometry::Custom {
            model_id: NamespacedId::parse("test:block/thin").unwrap(),
        };
        definition.capabilities.model.culling = FaceCullingRule::Never;
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        let catalog = MinecraftModelAssetCatalog::load(&data, &assets, &registry).unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 1, y: 24, z: 1 },
                BlockStateKey::simple("test:thin_plant").unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let owner = captured_owner(&region, &registry, 21, 0, BTreeSet::new());
        let epoch = owner.read_epoch().unwrap();
        let revision =
            super::super::voxel_state_cache::voxel_product_owner_revision(&epoch, DVec3::ZERO)
                .unwrap();
        let render = build_voxel_region_products_with_models(
            &region,
            &registry,
            DVec3::ZERO,
            Some([0, 0]),
            false,
            &revision,
            Some(&catalog),
            |_state, _face, _maps| Ok("unexpected-block-material".to_owned()),
        )
        .unwrap();

        assert_eq!(render.visible_face_count, 6);
        assert_eq!(render.meshes.len(), 1);
        let mesh = &render.meshes[0].2;
        assert_eq!(mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len(), 24);
        let tangents = mesh
            .attribute(Mesh::ATTRIBUTE_TANGENT)
            .expect("custom model meshes retain a stable tangent attribute");
        let bevy::mesh::VertexAttributeValues::Float32x4(tangents) = tangents else {
            panic!("custom model tangent attribute must use Float32x4 storage");
        };
        assert_eq!(tangents.len(), 24);
        assert!(
            tangents
                .iter()
                .all(|tangent| tangent.iter().all(|component| component.is_finite())),
            "degenerate source faces must not produce non-finite tangent values"
        );
    }

    #[test]
    fn custom_model_material_batches_keep_source_chunk_ownership_and_owner_unload_invalidation() {
        let (registry, catalog, _directory) = registered_custom_model_fixture();
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let plant = BlockStateKey::simple("test:plant").unwrap();
        for position in [
            BlockPosition { x: 15, y: 24, z: 8 },
            BlockPosition { x: 16, y: 24, z: 8 },
        ] {
            let chunk_index = (position.x.div_euclid(16) + position.z.div_euclid(16) * 8) as usize;
            chunks[chunk_index]
                .set_block_state_registered(position, plant.clone(), &registry)
                .unwrap();
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let owner = captured_owner(&region, &registry, 19, 3, BTreeSet::new());
        let epoch = owner.read_epoch().unwrap();
        let revision =
            super::super::voxel_state_cache::voxel_product_owner_revision(&epoch, DVec3::ZERO)
                .unwrap();

        let render = build_voxel_region_products_with_models(
            &region,
            &registry,
            DVec3::ZERO,
            None,
            false,
            &revision,
            Some(&catalog),
            |_state, _face, _maps| Ok("unexpected-block-material".to_owned()),
        )
        .unwrap();

        let top_key = "minecraft_model|test:plant|test:block/test|test:block/leaf";
        let edge_key = "minecraft_model|test:plant|test:block/test|test:block/stem";
        let source_owners = render
            .meshes
            .iter()
            .map(|(chunk, key, mesh)| {
                assert_eq!(
                    mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len(),
                    4,
                    "one original source quad is emitted per chunk/material pair"
                );
                (key.as_str(), *chunk)
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            source_owners,
            BTreeSet::from([(top_key, [0, 0]), (top_key, [1, 0]), (edge_key, [1, 0]),]),
            "custom face batches must remain partitioned by source chunk and namespaced texture"
        );
        assert_eq!(render.visible_face_count, 3);
        assert!(render.collider_shapes.is_empty());
        assert_eq!(render.product_identities.len(), 64);

        let unloaded_epoch =
            captured_owner_epoch_with_unloaded(&region, &registry, 19, 3, BTreeSet::from([[1, 0]]));
        let unloaded_revision = super::super::voxel_state_cache::voxel_product_owner_revision(
            &unloaded_epoch,
            DVec3::ZERO,
        )
        .unwrap();
        let rebuilt = build_voxel_region_products_with_models(
            &region,
            &registry,
            DVec3::ZERO,
            Some([0, 0]),
            false,
            &unloaded_revision,
            Some(&catalog),
            |_state, _face, _maps| Ok("unexpected-block-material".to_owned()),
        )
        .unwrap();
        assert_eq!(rebuilt.visible_face_count, 2);
        assert_eq!(rebuilt.meshes.len(), 2);
        assert!(
            rebuilt.meshes.iter().all(|(chunk, _, _)| *chunk == [0, 0]),
            "the rebuilt product must remain owned only by its requested source chunk"
        );
        assert_eq!(
            rebuilt.product_identities[&[0, 0]].cardinal_neighbors[1].source,
            super::super::voxel_state_cache::VoxelNeighborChunkSource::Unavailable
        );
        assert!(
            !super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                &render.product_identities[&[0, 0]],
                &unloaded_epoch,
                &region,
                &registry,
                DVec3::ZERO,
            )
            .unwrap(),
            "an installed source product must be invalidated when its cardinal owner becomes unloaded"
        );
    }

    #[test]
    fn official_granite_graph_and_catalogue_descriptor_build_real_production_products() {
        const VANILLA_GRANITE_TEXTURE: &str = "minecraft:block/granite";

        let config = runtime_config();
        let project_maps = granite_project_maps(&config);
        let source = build_official_granite_fixture_model(project_maps.clone()).unwrap();
        assert_eq!(source.model_id, "minecraft:block/granite");
        assert_eq!(source.texture_id, VANILLA_GRANITE_TEXTURE);
        assert_eq!(
            source.source_resource_sha256,
            [
                "f0565cc44c3b15b560051ba668fa2738636ee3d936be4a95416ac1c3adfc24c4",
                "f72ea815449f4bd7b0e87b7bc1cfdcf6f84e99534971df6cb612670adbd2735a",
                "be3205d629ffb9e03834c3d1d083f8a2c62e9f9ae80820755129408634e9144a",
                "3e4aacd02e816aeba38f83076596e18ded4cf49c01e17c62d1fce79850ffb84e",
                "3ef6c442f1ab55d2a57fa58e28bb831268159052659f12b453b637b31ded1da8",
            ]
        );
        assert_eq!(
            source.vanilla_texture_sha256,
            "1fe22cbe9883b7a27738e1c00bd43b0ca735d2882e1cb941ac9f4316afee7b69"
        );
        assert_eq!(source.parent_chain.len(), 4);
        assert_eq!(source.parent_chain[0], "minecraft:block/granite");
        assert_eq!(source.parent_chain[1], "minecraft:block/cube_all");
        assert_eq!(source.parent_chain[2], "minecraft:block/cube");
        assert_eq!(source.parent_chain[3], "minecraft:block/block");
        let definition = granite_catalogue_definition();
        assert!(definition.properties.is_empty());
        assert!(definition.capabilities.model_variants.is_empty());
        assert!(matches!(
            &definition.capabilities.model.geometry,
            crate::voxel::ModelGeometry::FullCube
        ));
        assert_eq!(
            definition.capabilities.model.culling,
            crate::voxel::FaceCullingRule::OpaqueFullFace
        );
        assert!(definition.capabilities.model.face_textures.is_empty());
        assert!(definition.capabilities.model.face_uv.is_empty());
        assert_eq!(
            definition.capabilities.render_class,
            crate::voxel::RenderClass::Opaque
        );
        assert!(matches!(
            &definition.capabilities.collision,
            crate::voxel::CollisionShape::FullCube
        ));
        assert!(matches!(
            &definition.capabilities.selection,
            crate::voxel::SelectionShape::SameAsCollision
        ));
        assert!(
            BlockFace::ALL
                .into_iter()
                .all(|face| definition.capabilities.occlusion.occludes(face))
        );
        assert_eq!(
            definition.capabilities.model.default_texture.as_ref(),
            Some(&project_maps),
            "the runtime's configured project/Miejojo PBR maps remain distinct from the vanilla texture ID"
        );
        assert_eq!(
            definition.capabilities.model.geometry,
            source.model.geometry
        );
        assert_eq!(definition.capabilities.model.culling, source.model.culling);

        let granite = BlockStateKey::simple("minecraft:granite").unwrap();
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        for position in [
            crate::voxel::BlockPosition { x: 15, y: 0, z: 8 },
            crate::voxel::BlockPosition { x: 16, y: 0, z: 8 },
            crate::voxel::BlockPosition { x: 34, y: 0, z: 8 },
        ] {
            let selected = registry
                .definition(&granite.block_id)
                .unwrap()
                .capabilities
                .resolve_model_for_state(&granite, position)
                .unwrap();
            assert_eq!(selected.variant_index, None);
            assert_eq!(selected.transform, Default::default());
        }

        let region = granite_boundary_region(&registry);
        let origin = DVec3::ZERO;
        let owner = captured_owner(&region, &registry, 19, 3, BTreeSet::new());
        let owner_epoch = owner.read_epoch().unwrap();
        let owner_revision =
            super::super::voxel_state_cache::voxel_product_owner_revision(&owner_epoch, origin)
                .unwrap();
        let render = build_voxel_region_products(
            &region,
            &registry,
            origin,
            None,
            false,
            &owner_revision,
            |state, face, maps| {
                crate::terrain::resolve_voxel_material_key(state, face, maps, &config)
            },
        )
        .expect("official Granite target model must pass the production render/material builder");
        let collision = build_voxel_collision_products(
            &region,
            &registry,
            origin,
            None,
            &owner_revision,
        )
        .expect("registered Granite collision shape must pass the independent production collider builder");
        let partial = build_voxel_partial_collision_products(
            &region,
            &registry,
            origin,
            None,
            &owner_revision,
        )
        .expect("the production partial-collider path must consume the same registered collision snapshot");

        assert_eq!(render.block_count, 3);
        assert_eq!(render.visible_face_count, 16);
        assert_eq!(render.meshes.len(), 3);
        assert!(
            render.collider_shapes.is_empty(),
            "revision-aware production render output must not duplicate the separate collision products"
        );
        assert_eq!(collision.meshes.len(), 3);
        assert_eq!(render.product_identities, collision.product_identities);
        assert_eq!(render.product_identities, partial.product_identities);
        assert!(
            partial.shapes.is_empty(),
            "Granite has no partial collision boxes"
        );
        assert_eq!(render.product_identities.len(), 64);

        let render_vertices = render
            .meshes
            .iter()
            .map(|(coord, material, mesh)| {
                assert_eq!(material, "granite");
                assert!(
                    mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(),
                    "the official Granite PBR mesh must include the tangent frame consumed by StandardMaterial"
                );
                (
                    *coord,
                    mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            render_vertices,
            BTreeMap::from([([0, 0], 20), ([1, 0], 20), ([2, 0], 24)])
        );
        assert_eq!(
            collision
                .meshes
                .iter()
                .map(|(coord, mesh)| (*coord, mesh.count_vertices()))
                .collect::<BTreeMap<_, _>>(),
            BTreeMap::from([([0, 0], 20), ([1, 0], 20), ([2, 0], 24)]),
            "collision faces are generated from CollisionShape, not the model geometry buffer"
        );

        let first = &render.product_identities[&[0, 0]];
        let geometry_owner = first.owner.as_ref().unwrap();
        assert_eq!(first.source_chunk_revision, 1);
        assert_eq!(geometry_owner.world_id, "granite-fixture-world");
        assert_eq!(geometry_owner.world_revision, 19);
        // Monotonic owner/overlay cursors remain bound to the immutable build snapshot,
        // while the installed per-chunk key contains only geometry-relevant owner inputs.
        assert_eq!(owner_revision.owner_epoch_sequence, 0);
        assert_eq!(owner_revision.edit_ledger_revision, 3);
        assert_eq!(
            geometry_owner.shape_table_revision,
            owner_revision.shape_table_revision
        );
        assert_eq!(
            geometry_owner.registry_fingerprint,
            owner_revision.registry_fingerprint
        );
        assert_eq!(
            geometry_owner.terrain_origin_absolute_bits,
            [0.0_f64.to_bits(); 3]
        );
        assert_eq!(first.source_region.terrain_coord, [0, 0]);
        assert_eq!(first.source_region.source_chunk_origin, [0, 0]);
        assert_eq!(first.source_region.source_chunk_grid_dimensions, [8, 8]);
        assert_eq!(first.source_region.source_chunk_block_dimensions, [16, 16]);
        assert_eq!(
            first.source_region.source_region_block_dimensions,
            [128, 128]
        );
        assert_eq!(
            first.source_region.dimension_bounds,
            DimensionBounds::new(-64, 320).unwrap()
        );
        assert_eq!(first.source_region.owned_chunk_count, 64);
        assert_eq!(first.cardinal_neighbors[0].chunk_coord, [-1, 0]);
        assert_eq!(
            first.cardinal_neighbors[0].source,
            super::super::voxel_state_cache::VoxelNeighborChunkSource::ReadOnlyHalo
        );
        assert_eq!(first.cardinal_neighbors[0].chunk_revision, Some(0));
        assert_eq!(first.cardinal_neighbors[1].chunk_coord, [1, 0]);
        assert_eq!(first.cardinal_neighbors[1].chunk_revision, Some(1));
        assert_eq!(
            first.cardinal_neighbors[1].source,
            super::super::voxel_state_cache::VoxelNeighborChunkSource::Owned
        );
        assert_eq!(
            first.cardinal_neighbors[2].source,
            super::super::voxel_state_cache::VoxelNeighborChunkSource::Unavailable
        );
        assert_eq!(first.cardinal_neighbors[2].chunk_revision, None);

        let wrong_origin = build_voxel_region_products(
            &region,
            &registry,
            DVec3::X,
            None,
            false,
            &owner_revision,
            |_state, _face, _maps| Ok("granite".to_owned()),
        );
        assert!(matches!(wrong_origin, Err(error) if error.contains("origin")));

        let mut wrong_registry = registry.clone();
        wrong_registry
            .register(BlockStateDefinition::full_cube("test:other").unwrap())
            .unwrap();
        let stale_registry = build_voxel_region_products(
            &region,
            &wrong_registry,
            origin,
            None,
            false,
            &owner_revision,
            |_state, _face, _maps| Ok("granite".to_owned()),
        );
        assert!(matches!(stale_registry, Err(error) if error.contains("registry")));

        let duplicated_collision = build_voxel_region_products(
            &region,
            &registry,
            origin,
            None,
            true,
            &owner_revision,
            |_state, _face, _maps| Ok("granite".to_owned()),
        );
        assert!(
            matches!(duplicated_collision, Err(error) if error.contains("embedded collision")),
            "the revision-aware render product API must keep full and partial colliders independent"
        );

        for identity in render.product_identities.values() {
            assert!(
                super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                    identity,
                    &owner_epoch,
                    &region,
                    &registry,
                    origin,
                )
                .unwrap(),
                "each render identity must revalidate against the same immutable owner epoch before install"
            );
        }

        // Owner availability overrides stale bytes still present in the region: the loaded
        // left chunk must expose its east face until the neighbour is republished as loaded.
        let unloaded_owner_epoch =
            captured_owner_epoch_with_unloaded(&region, &registry, 19, 3, BTreeSet::from([[1, 0]]));
        let unloaded_owner_revision =
            super::super::voxel_state_cache::voxel_product_owner_revision(
                &unloaded_owner_epoch,
                origin,
            )
            .unwrap();
        let unloaded_render = build_voxel_region_products(
            &region,
            &registry,
            origin,
            Some([0, 0]),
            false,
            &unloaded_owner_revision,
            |_state, _face, _maps| Ok("granite".to_owned()),
        )
        .unwrap();
        let unloaded_collision = build_voxel_collision_products(
            &region,
            &registry,
            origin,
            Some([0, 0]),
            &unloaded_owner_revision,
        )
        .unwrap();
        let unloaded_partial = build_voxel_partial_collision_products(
            &region,
            &registry,
            origin,
            Some([0, 0]),
            &unloaded_owner_revision,
        )
        .unwrap();
        assert_eq!(unloaded_render.block_count, 1);
        assert_eq!(unloaded_render.visible_face_count, 6);
        assert_eq!(unloaded_render.meshes.len(), 1);
        assert_eq!(
            unloaded_render.meshes[0]
                .2
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .len(),
            24
        );
        assert_eq!(unloaded_collision.meshes[&[0, 0]].count_vertices(), 24);
        assert!(unloaded_partial.shapes.is_empty());
        assert_eq!(
            unloaded_render.product_identities,
            unloaded_collision.product_identities
        );
        assert_eq!(
            unloaded_render.product_identities,
            unloaded_partial.product_identities
        );
        let unloaded_identity = &unloaded_render.product_identities[&[0, 0]];
        assert_eq!(
            unloaded_identity.cardinal_neighbors[1].source,
            super::super::voxel_state_cache::VoxelNeighborChunkSource::Unavailable
        );
        assert_eq!(unloaded_identity.cardinal_neighbors[1].chunk_revision, None);
        assert!(
            super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                unloaded_identity,
                &unloaded_owner_epoch,
                &region,
                &registry,
                origin,
            )
            .unwrap()
        );

        let unloaded_target_render = build_voxel_region_products(
            &region,
            &registry,
            origin,
            Some([1, 0]),
            false,
            &unloaded_owner_revision,
            |_state, _face, _maps| Ok("granite".to_owned()),
        );
        assert!(matches!(unloaded_target_render, Err(error) if error.contains("unloaded")));
        let unloaded_target_collision = build_voxel_collision_products(
            &region,
            &registry,
            origin,
            Some([1, 0]),
            &unloaded_owner_revision,
        );
        assert!(matches!(unloaded_target_collision, Err(error) if error.contains("unloaded")));
        let unloaded_target_partial = build_voxel_partial_collision_products(
            &region,
            &registry,
            origin,
            Some([1, 0]),
            &unloaded_owner_revision,
        );
        assert!(matches!(unloaded_target_partial, Err(error) if error.contains("unloaded")));

        let second = &render.product_identities[&[1, 0]];
        assert_eq!(second.cardinal_neighbors[0].chunk_coord, [0, 0]);
        assert_eq!(second.cardinal_neighbors[0].chunk_revision, Some(1));
        assert_eq!(
            render.product_identities[&[0, 0]].owner,
            collision.product_identities[&[0, 0]].owner
        );

        for face in BlockFace::ALL {
            let maps = registry
                .definition(&granite.block_id)
                .unwrap()
                .capabilities
                .model
                .texture_for_face(face)
                .unwrap();
            assert_eq!(maps.albedo.as_deref(), project_maps.albedo.as_deref());
        }

        // A cardinal neighbor edit changes the left chunk's product identity even when its
        // own content revision is unchanged. Agent 4 can therefore reject the installed pair.
        let mut changed_neighbor = owner_epoch.region().source_chunk([1, 0]).unwrap().clone();
        changed_neighbor
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 17, y: 0, z: 8 },
                granite.clone(),
                &registry,
            )
            .unwrap();
        let changed_neighbor_revision = changed_neighbor.chunk_revision();
        let changed_owner_epoch = owner.publish_chunk(changed_neighbor, 20).unwrap();
        assert_eq!(changed_owner_epoch.owner_epoch_sequence(), 1);
        assert_eq!(changed_owner_epoch.edit_ledger_revision(), 3);
        let changed_region = changed_owner_epoch.region().clone();
        let changed_owner_revision = super::super::voxel_state_cache::voxel_product_owner_revision(
            &changed_owner_epoch,
            origin,
        )
        .unwrap();
        let changed_identities = super::super::voxel_state_cache::build_voxel_product_identities(
            &changed_region,
            None,
            Some(&changed_owner_revision),
        )
        .unwrap();
        let changed_first = &changed_identities[&[0, 0]];
        assert_eq!(
            changed_first.source_chunk_revision,
            first.source_chunk_revision
        );
        assert_eq!(changed_first.cardinal_neighbors[1].chunk_revision, Some(2));
        assert_ne!(changed_first, first);
        assert!(
            !super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                first,
                &changed_owner_epoch,
                &changed_region,
                &registry,
                origin,
            )
            .unwrap(),
            "an old worker identity must fail the current-epoch install gate after a cardinal edit"
        );
        assert!(
            super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                changed_first,
                &changed_owner_epoch,
                &changed_region,
                &registry,
                origin,
            )
            .unwrap()
        );

        // A replacement may legally reuse a chunk-local revision counter while its canonical
        // contents differ. The geometry key must still change because it fingerprints bytes.
        let mut same_revision_neighbor = changed_region.source_chunk([1, 0]).unwrap().clone();
        same_revision_neighbor
            .set_block_state_registered(
                crate::voxel::BlockPosition { x: 17, y: 0, z: 9 },
                granite.clone(),
                &registry,
            )
            .unwrap();
        let mut same_revision_wire = serde_json::to_value(same_revision_neighbor).unwrap();
        // Model a same-revision replacement from a freshly reloaded/authoritative source.
        // The owner allows equal revisions, so the content fingerprint must detect the new
        // payload even though the local revision counter is unchanged.
        same_revision_wire["chunk_revision"] = serde_json::json!(changed_neighbor_revision);
        let same_revision_neighbor = serde_json::from_value(same_revision_wire).unwrap();
        let same_revision_epoch = owner.publish_chunk(same_revision_neighbor, 20).unwrap();
        let same_revision_region = same_revision_epoch.region().clone();
        let same_revision_owner_revision =
            super::super::voxel_state_cache::voxel_product_owner_revision(
                &same_revision_epoch,
                origin,
            )
            .unwrap();
        let same_revision_identities =
            super::super::voxel_state_cache::build_voxel_product_identities(
                &same_revision_region,
                Some([0, 0]),
                Some(&same_revision_owner_revision),
            )
            .unwrap();
        let same_revision_first = &same_revision_identities[&[0, 0]];
        assert_eq!(
            same_revision_first.cardinal_neighbors[1].chunk_revision,
            changed_first.cardinal_neighbors[1].chunk_revision
        );
        assert_ne!(same_revision_first, changed_first);
        assert!(
            !super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                changed_first,
                &same_revision_epoch,
                &same_revision_region,
                &registry,
                origin,
            )
            .unwrap(),
            "same-revision replacement bytes must invalidate an installed dependent product"
        );
        assert!(
            super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                same_revision_first,
                &same_revision_epoch,
                &same_revision_region,
                &registry,
                origin,
            )
            .unwrap()
        );

        // An unrelated owned-chunk edit advances the owner epoch and whole-region fingerprint,
        // but it is not a geometry dependency of source chunk [0, 0]. Only the edited source and
        // its cardinal neighbors require new products; do not fan one local edit out to 64 builds.
        let mut unrelated_chunk = changed_region.source_chunk([7, 7]).unwrap().clone();
        unrelated_chunk
            .set_block_state_registered(
                crate::voxel::BlockPosition {
                    x: 113,
                    y: 0,
                    z: 113,
                },
                granite.clone(),
                &registry,
            )
            .unwrap();
        let unrelated_owner_epoch = owner.publish_chunk(unrelated_chunk, 20).unwrap();
        assert_eq!(unrelated_owner_epoch.owner_epoch_sequence(), 3);
        let unrelated_region = unrelated_owner_epoch.region().clone();
        let unrelated_owner_revision =
            super::super::voxel_state_cache::voxel_product_owner_revision(
                &unrelated_owner_epoch,
                origin,
            )
            .unwrap();
        assert_ne!(
            unrelated_owner_revision
                .source_region
                .owned_chunk_content_fingerprint,
            same_revision_owner_revision
                .source_region
                .owned_chunk_content_fingerprint,
            "the strict builder snapshot fingerprint still detects the unrelated owned edit"
        );
        let unrelated_identities = super::super::voxel_state_cache::build_voxel_product_identities(
            &unrelated_region,
            Some([0, 0]),
            Some(&unrelated_owner_revision),
        )
        .unwrap();
        let unchanged_first = &unrelated_identities[&[0, 0]];
        assert_eq!(unchanged_first, same_revision_first);
        assert!(
            super::super::voxel_state_cache::voxel_chunk_product_identity_matches_epoch(
                same_revision_first,
                &unrelated_owner_epoch,
                &unrelated_region,
                &registry,
                origin,
            )
            .unwrap(),
            "an unrelated owned-chunk edit must not invalidate a still-current source/cardinal product"
        );

        let stale_region = build_voxel_region_products(
            &changed_region,
            &registry,
            origin,
            None,
            false,
            &owner_revision,
            |_state, _face, _maps| Ok("granite".to_owned()),
        );
        assert!(
            matches!(stale_region, Err(error) if error.contains("region")),
            "a builder must reject an owned source-region revision that differs from its captured owner epoch"
        );
    }
}

#[cfg(test)]
mod owner_map_source_pbr_gpu_tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::PathBuf,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use bevy::image::TextureFormatPixelInfo;
    use bevy::{
        app::{AppExit, ScheduleRunnerPlugin},
        asset::{AssetMode, AssetPlugin},
        camera::{ClearColorConfig, RenderTarget},
        prelude::*,
        render::{
            gpu_readback::{Readback, ReadbackComplete},
            render_resource::{TextureFormat, TextureUsages},
        },
        window::{ExitCondition, WindowPlugin},
    };

    use super::tests::{
        CandidatePbrAdapterInfo, VoxelGpuOpaquePhaseDiagnostics, VoxelGpuOpaquePhaseFrame,
        capture_voxel_opaque_phase_diagnostics,
    };

    const OWNER_EDGE: u32 = 512;
    const OWNER_MATERIAL_KEYS: [&str; 5] = [
        "oak_log::side",
        "oak_log::top",
        "oak_planks",
        "sponge",
        "wet_sponge",
    ];

    #[derive(Resource, Clone, Default)]
    struct OwnerMapReadbackState {
        entity: Option<Entity>,
        data: Arc<Mutex<Option<Vec<u8>>>>,
        scene_ready: bool,
    }

    #[derive(Resource, Clone)]
    struct OwnerMapPhaseFrames(Arc<Mutex<Vec<VoxelGpuOpaquePhaseFrame>>>);
    fn capture_owner_map_readback(
        event: On<ReadbackComplete>,
        readbacks: Res<OwnerMapReadbackState>,
        mut logged_events: Local<u8>,
    ) {
        if *logged_events < 8 {
            info!(
                "Owner-map readback callback: event_entity={:?}, expected_entity={:?}, bytes={}",
                event.entity,
                readbacks.entity,
                event.data.len()
            );
            *logged_events += 1;
        }
        if readbacks.entity == Some(event.entity) {
            *readbacks
                .data
                .lock()
                .expect("owner-map readback mutex poisoned") = Some(event.data.clone());
        }
    }

    fn wait_for_owner_map_readback_device(
        render_device: Res<bevy::render::renderer::RenderDevice>,
        readbacks: Query<(), With<Readback>>,
        mut waited: Local<bool>,
    ) {
        if *waited || readbacks.is_empty() {
            return;
        }
        *waited = true;
        let wait_result = render_device.poll(bevy::render::render_resource::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        });
        info!(
            "Owner-map readback device wait: extracted_readbacks={} result={:?}",
            readbacks.iter().count(),
            wait_result
        );
        if let Err(error) = wait_result {
            warn!("Owner-map readback device wait failed: {error}");
        }
    }

    fn trace_owner_map_readback_source(
        handles: Query<(&bevy::render::sync_world::MainEntity, &Readback)>,
        gpu_images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
        mut frames: Local<u8>,
    ) {
        if *frames >= 8 {
            return;
        }
        *frames += 1;
        let mut sources = Vec::new();
        for (main_entity, readback) in &handles {
            match readback {
                Readback::Texture(image) => {
                    if let Some(gpu_image) = gpu_images.get(image) {
                        let descriptor = &gpu_image.texture_descriptor;
                        sources.push(format!(
                            "entity={:?} image={:?} gpu=true format={:?} size={:?} usage={:?} copy_src={} pixel_size={:?}",
                            main_entity.id(),
                            image.id(),
                            descriptor.format,
                            descriptor.size,
                            descriptor.usage,
                            descriptor.usage.contains(TextureUsages::COPY_SRC),
                            descriptor.format.pixel_size()
                        ));
                    } else {
                        sources.push(format!(
                            "entity={:?} image={:?} gpu=false",
                            main_entity.id(),
                            image.id()
                        ));
                    }
                }
                Readback::Buffer { buffer, .. } => sources.push(format!(
                    "entity={:?} buffer={:?}",
                    main_entity.id(),
                    buffer.id()
                )),
            }
        }
        info!(
            "Owner-map readback render-world trace frame={} extracted={} sources={:?}",
            *frames,
            handles.iter().len(),
            sources
        );
    }

    fn owner_map_material_images(
        key: &str,
        materials: &BTreeMap<String, Handle<StandardMaterial>>,
        standard_materials: &Assets<StandardMaterial>,
        images: &Assets<Image>,
    ) -> (
        Handle<Image>,
        Handle<Image>,
        Handle<Image>,
        Handle<Image>,
        Option<Handle<Image>>,
    ) {
        let material_handle = materials
            .get(key)
            .unwrap_or_else(|| panic!("production source-PBR loader omitted material '{key}'"));
        let material = standard_materials
            .get(material_handle)
            .unwrap_or_else(|| panic!("StandardMaterial '{key}' is not resident"));
        let albedo = material
            .base_color_texture
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' did not bind its owner albedo"));
        let normal = material
            .normal_map_texture
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' did not bind owner normal RGB"));
        let depth = material
            .depth_map
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' did not bind owner normal-alpha height"));
        let metallic_roughness = material
            .metallic_roughness_texture
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' did not bind owner specular R/G"));
        for (role, handle) in [
            ("albedo", albedo),
            ("normal", normal),
            ("height", depth),
            ("metallic/roughness", metallic_roughness),
        ] {
            assert!(
                images.get(handle).is_some(),
                "production {role} image for '{key}' must be resident"
            );
        }
        (
            albedo.clone(),
            normal.clone(),
            depth.clone(),
            metallic_roughness.clone(),
            material.emissive_texture.clone(),
        )
    }

    #[derive(Clone, Copy, Debug)]
    enum OwnerMapTexturePipeline {
        CompiledKtx2,
        SourcePng,
    }

    fn owner_source_fingerprint(path: &std::path::Path) -> String {
        const FNV1A64_OFFSET: u64 = 0xcbf29ce484222325;
        const FNV1A64_PRIME: u64 = 0x00000100000001b3;

        let bytes = fs::read(path).unwrap_or_else(|error| {
            panic!("could not read owner source {}: {error}", path.display())
        });
        let mut hash = FNV1A64_OFFSET;
        for byte in &bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV1A64_PRIME);
        }
        format!("{hash:016x}:{}", bytes.len())
    }

    fn assert_owner_compiled_manifest_sources(
        key: &str,
        assets_root: &std::path::Path,
        albedo_filename: &str,
        normal_filename: &str,
        specular_filename: &str,
    ) {
        let (block_id, face) = key.split_once("::").unwrap_or((key, ""));
        let mut manifest_path = assets_root.join("textures/compiled").join(block_id);
        if !face.is_empty() {
            manifest_path.push("faces");
            manifest_path.push(face);
        }
        manifest_path.push("manifest.json");
        let manifest_bytes = fs::read(&manifest_path).unwrap_or_else(|error| {
            panic!(
                "{key} compiled owner manifest {} must be readable: {error}",
                manifest_path.display()
            )
        });
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)
            .unwrap_or_else(|error| panic!("{key} compiled owner manifest must parse: {error}"));
        assert_eq!(manifest["schema_version"].as_u64(), Some(1));
        assert_eq!(manifest["block_id"].as_str(), Some(block_id));
        assert_eq!(
            manifest["face"].as_str(),
            if face.is_empty() { None } else { Some(face) }
        );

        for (role, filename) in [
            ("albedo", albedo_filename),
            ("normal", normal_filename),
            ("specular", specular_filename),
        ] {
            let relative_path = format!("textures/block/{filename}");
            assert_eq!(
                manifest["source"][role].as_str(),
                Some(relative_path.as_str()),
                "{key} compiled manifest must preserve the exact owner {role} source path"
            );
            let fingerprint = owner_source_fingerprint(&assets_root.join(&relative_path));
            assert_eq!(
                manifest["source_fingerprints"][role].as_str(),
                Some(fingerprint.as_str()),
                "{key} compiled manifest {role} fingerprint must match the owner source bytes"
            );
        }

        let outputs = &manifest["outputs"];
        for (role, filename) in [
            ("albedo", "albedo.ktx2"),
            ("normal", "normal_rg.ktx2"),
            ("depth", "depth.ktx2"),
            ("metallic_roughness", "metallic_roughness_rg.ktx2"),
        ] {
            assert_eq!(
                outputs[role].as_str(),
                Some(filename),
                "{key} compiled manifest must preserve the {role} KTX2 output"
            );
        }
        assert!(
            outputs.get("emissive").is_none(),
            "{key} manifest must not claim an emissive output absent from the owner inventory"
        );
    }

    fn assert_owner_material_formats(
        key: &str,
        handles: (
            Handle<Image>,
            Handle<Image>,
            Handle<Image>,
            Handle<Image>,
            Option<Handle<Image>>,
        ),
        images: &Assets<Image>,
        pipeline: OwnerMapTexturePipeline,
        expects_emission: bool,
    ) {
        let (albedo_handle, normal_handle, depth_handle, metallic_handle, emissive_handle) =
            handles;
        let (
            albedo_format,
            albedo_mips,
            normal_format,
            normal_mips,
            depth_format,
            depth_mips,
            metallic_format,
            metallic_mips,
            emissive_format,
            emissive_mips,
        ) = match pipeline {
            OwnerMapTexturePipeline::CompiledKtx2 => (
                TextureFormat::Bc7RgbaUnormSrgb,
                11,
                TextureFormat::Bc5RgUnorm,
                11,
                TextureFormat::Bc4RUnorm,
                1,
                TextureFormat::Bc5RgUnorm,
                11,
                TextureFormat::Bc7RgbaUnorm,
                11,
            ),
            OwnerMapTexturePipeline::SourcePng => (
                TextureFormat::Rgba8UnormSrgb,
                11,
                TextureFormat::Rgba8Unorm,
                11,
                TextureFormat::R8Unorm,
                1,
                TextureFormat::Rgba8Unorm,
                11,
                TextureFormat::Rgba8Unorm,
                11,
            ),
        };

        let albedo = images.get(&albedo_handle).unwrap();
        assert_eq!(
            albedo.texture_descriptor.format, albedo_format,
            "{key} owner albedo format does not match its {:?} source pipeline",
            pipeline
        );
        assert_eq!(
            albedo.texture_descriptor.size.width, 1024,
            "{key} owner albedo width changed"
        );
        assert_eq!(albedo.texture_descriptor.size.height, 1024);
        assert_eq!(albedo.texture_descriptor.mip_level_count, albedo_mips);

        let normal = images.get(&normal_handle).unwrap();
        assert_eq!(
            normal.texture_descriptor.format, normal_format,
            "{key} owner normal format does not match its {:?} source pipeline",
            pipeline
        );
        assert_eq!(normal.texture_descriptor.mip_level_count, normal_mips);

        let depth = images.get(&depth_handle).unwrap();
        assert_eq!(depth.texture_descriptor.format, depth_format);
        assert_eq!(depth.texture_descriptor.mip_level_count, depth_mips);

        let metallic = images.get(&metallic_handle).unwrap();
        assert_eq!(
            metallic.texture_descriptor.format, metallic_format,
            "{key} owner metallic/roughness format does not match its {:?} source pipeline",
            pipeline
        );
        assert_eq!(metallic.texture_descriptor.mip_level_count, metallic_mips);

        assert_eq!(
            emissive_handle.is_some(),
            expects_emission,
            "{key} emission binding must reflect authored specular blue"
        );
        if let Some(emissive_handle) = emissive_handle {
            let emissive = images.get(&emissive_handle).unwrap();
            assert_eq!(emissive.texture_descriptor.format, emissive_format);
            assert_eq!(emissive.texture_descriptor.mip_level_count, emissive_mips);
        }
    }

    fn assert_owner_albedo_codes(
        key: &str,
        source_path: &std::path::Path,
        albedo_handle: &Handle<Image>,
        images: &Assets<Image>,
    ) {
        let source = image::open(source_path)
            .unwrap_or_else(|error| panic!("could not decode {key} source albedo: {error}"))
            .to_rgba8()
            .into_raw();
        let derived = images
            .get(albedo_handle)
            .and_then(|image| image.data.as_deref())
            .unwrap_or_else(|| panic!("{key} prepared albedo must retain CPU-readable mip data"));
        assert_eq!(
            &derived[..source.len()],
            source.as_slice(),
            "{key} encoded owner albedo bytes must be quantized without an extra gamma transform"
        );
    }

    fn assert_owner_normal_rgb_and_height(
        key: &str,
        source_path: &std::path::Path,
        normal_handle: &Handle<Image>,
        depth_handle: &Handle<Image>,
        images: &Assets<Image>,
    ) -> usize {
        let source = image::open(source_path)
            .unwrap_or_else(|error| panic!("could not decode {key} source normal: {error}"))
            .to_rgba8()
            .into_raw();
        let derived = images
            .get(normal_handle)
            .and_then(|image| image.data.as_deref())
            .unwrap_or_else(|| panic!("{key} derived normal must retain CPU-readable pixels"));
        let depth = images
            .get(depth_handle)
            .and_then(|image| image.data.as_deref())
            .unwrap_or_else(|| panic!("{key} derived height must retain CPU-readable pixels"));
        let pixel_count = 1024_usize * 1024;
        let pixel_bytes = pixel_count * 4;
        assert!(source.len() == pixel_bytes && derived.len() >= pixel_bytes);
        assert!(depth.len() >= pixel_count);
        let mut outside_xy_unit_disk = 0_usize;
        for (index, (source_pixel, derived_pixel)) in source
            .chunks_exact(4)
            .zip(derived[..pixel_bytes].chunks_exact(4))
            .enumerate()
        {
            assert_eq!(
                &derived_pixel[..3],
                &source_pixel[..3],
                "{key} normal RGB must not be force-normalized or channel-rewritten"
            );
            assert_eq!(
                derived_pixel[3], 255,
                "{key} derived tangent normal alpha must be opaque"
            );
            assert_eq!(
                depth[index],
                255_u8.saturating_sub(source_pixel[3]),
                "{key} oldPBR normal alpha must remain the inverted relief-height sample"
            );
            let x = f32::from(source_pixel[0]) / 127.5 - 1.0;
            let y = f32::from(source_pixel[1]) / 127.5 - 1.0;
            outside_xy_unit_disk += usize::from(x * x + y * y > 1.0);
        }
        outside_xy_unit_disk
    }

    fn assert_owner_specular_channels(
        key: &str,
        source_path: &std::path::Path,
        metallic_handle: &Handle<Image>,
        emissive_handle: Option<&Handle<Image>>,
        images: &Assets<Image>,
        expected_paired_emission_samples: usize,
    ) {
        let source = image::open(source_path)
            .unwrap_or_else(|error| panic!("could not decode {key} source specular: {error}"))
            .to_rgba8()
            .into_raw();
        let metallic = images
            .get(metallic_handle)
            .and_then(|image| image.data.as_deref())
            .unwrap_or_else(|| {
                panic!("{key} metallic/roughness image must retain CPU-readable pixels")
            });
        let emissive = emissive_handle.map(|handle| {
            images
                .get(handle)
                .and_then(|image| image.data.as_deref())
                .unwrap_or_else(|| panic!("{key} emissive image must retain CPU-readable pixels"))
        });
        let pixel_bytes = 1024_usize * 1024 * 4;
        assert_eq!(source.len(), pixel_bytes);
        assert!(metallic.len() >= pixel_bytes);
        if let Some(emissive) = emissive {
            assert!(emissive.len() >= pixel_bytes);
        }
        let mut nonzero_emission_samples = 0_usize;
        let mut paired_gb_samples = 0_usize;
        for (index, source_pixel) in source.chunks_exact(4).enumerate() {
            let offset = index * 4;
            assert_eq!(
                metallic[offset + 1],
                255_u8.saturating_sub(source_pixel[0]),
                "{key} oldPBR specular red must become inverse perceptual roughness"
            );
            assert_eq!(
                metallic[offset + 2],
                source_pixel[1],
                "{key} oldPBR specular green must remain metalness"
            );
            assert_eq!(metallic[offset], 255);
            assert_eq!(metallic[offset + 3], 255);
            if source_pixel[1] != 0 || source_pixel[2] != 0 {
                assert_eq!(
                    source_pixel[1] != 0,
                    source_pixel[2] != 0,
                    "{key} paired source metalness/emission samples changed"
                );
                paired_gb_samples += 1;
            }
            if source_pixel[2] != 0 {
                nonzero_emission_samples += 1;
            }
            if let Some(emissive) = emissive {
                assert_eq!(
                    &emissive[offset..offset + 3],
                    &[source_pixel[2]; 3],
                    "{key} oldPBR specular blue must remain linear emissive intensity"
                );
                assert_eq!(emissive[offset + 3], 255);
            } else {
                assert_eq!(
                    source_pixel[2], 0,
                    "{key} has authored specular blue but no production emissive image"
                );
            }
        }
        assert_eq!(
            paired_gb_samples, expected_paired_emission_samples,
            "{key} paired green/blue samples differ from the owner-reviewed inventory"
        );
        assert_eq!(
            nonzero_emission_samples, expected_paired_emission_samples,
            "{key} emission samples differ from the owner-reviewed inventory"
        );
    }
    fn setup_owner_map_pbr_scene(
        mut commands: Commands,
        config: Res<crate::config::RuntimeConfig>,
        block_materials: Res<crate::blocks::BlockMaterials>,
        standard_materials: Res<Assets<StandardMaterial>>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut images: ResMut<Assets<Image>>,
        mut readbacks: ResMut<OwnerMapReadbackState>,
    ) {
        if readbacks.scene_ready || !block_materials.is_ready() {
            return;
        }

        assert!(
            block_materials.failures.is_empty(),
            "owner-map production material failures: {:?}",
            block_materials.failures
        );
        assert_eq!(
            config.blocks.blocks.len(),
            4,
            "owner-map fixture must contain only Oak Log, Oak Planks, Sponge and its test-only Wet Sponge entry"
        );
        for key in OWNER_MATERIAL_KEYS {
            assert!(
                block_materials.materials.contains_key(key),
                "production loader did not create required owner-map material '{key}'"
            );
        }

        let side_handles = owner_map_material_images(
            "oak_log::side",
            &block_materials.materials,
            &standard_materials,
            &images,
        );
        let top_handles = owner_map_material_images(
            "oak_log::top",
            &block_materials.materials,
            &standard_materials,
            &images,
        );
        let planks_handles = owner_map_material_images(
            "oak_planks",
            &block_materials.materials,
            &standard_materials,
            &images,
        );
        let sponge_handles = owner_map_material_images(
            "sponge",
            &block_materials.materials,
            &standard_materials,
            &images,
        );
        let wet_handles = owner_map_material_images(
            "wet_sponge",
            &block_materials.materials,
            &standard_materials,
            &images,
        );

        assert_owner_material_formats(
            "oak_log::side",
            side_handles.clone(),
            &images,
            OwnerMapTexturePipeline::CompiledKtx2,
            false,
        );
        assert_owner_material_formats(
            "oak_log::top",
            top_handles.clone(),
            &images,
            OwnerMapTexturePipeline::CompiledKtx2,
            false,
        );
        assert_owner_material_formats(
            "oak_planks",
            planks_handles.clone(),
            &images,
            OwnerMapTexturePipeline::CompiledKtx2,
            false,
        );
        assert_owner_material_formats(
            "sponge",
            sponge_handles.clone(),
            &images,
            OwnerMapTexturePipeline::CompiledKtx2,
            false,
        );
        assert_owner_material_formats(
            "wet_sponge",
            wet_handles.clone(),
            &images,
            OwnerMapTexturePipeline::SourcePng,
            true,
        );

        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = project_root.join("assets");
        let owner_map_inputs = [
            (
                "oak_log::side",
                "oak_log.png",
                "oak_log_n.png",
                "oak_log_s.png",
                &side_handles,
                0_usize,
                OwnerMapTexturePipeline::CompiledKtx2,
            ),
            (
                "oak_log::top",
                "oak_log_top.png",
                "oak_log_top_n.png",
                "oak_log_top_s.png",
                &top_handles,
                0_usize,
                OwnerMapTexturePipeline::CompiledKtx2,
            ),
            (
                "oak_planks",
                "oak_planks.png",
                "oak_planks_n.png",
                "oak_planks_s.png",
                &planks_handles,
                0_usize,
                OwnerMapTexturePipeline::CompiledKtx2,
            ),
            (
                "sponge",
                "sponge.png",
                "sponge_n.png",
                "sponge_s.png",
                &sponge_handles,
                0_usize,
                OwnerMapTexturePipeline::CompiledKtx2,
            ),
            (
                "wet_sponge",
                "wet_sponge.png",
                "wet_sponge_n.png",
                "wet_sponge_s.png",
                &wet_handles,
                161_usize,
                OwnerMapTexturePipeline::SourcePng,
            ),
        ];
        for (key, albedo, normal, specular, handles, expected_sparse_emission, pipeline) in
            owner_map_inputs
        {
            match pipeline {
                OwnerMapTexturePipeline::CompiledKtx2 => {
                    assert_owner_compiled_manifest_sources(
                        key,
                        &assets_root,
                        albedo,
                        normal,
                        specular,
                    );
                }
                OwnerMapTexturePipeline::SourcePng => {
                    assert_owner_albedo_codes(
                        key,
                        &assets_root.join("textures/block").join(albedo),
                        &handles.0,
                        &images,
                    );
                    assert_owner_normal_rgb_and_height(
                        key,
                        &assets_root.join("textures/block").join(normal),
                        &handles.1,
                        &handles.2,
                        &images,
                    );
                    assert_owner_specular_channels(
                        key,
                        &assets_root.join("textures/block").join(specular),
                        &handles.3,
                        handles.4.as_ref(),
                        &images,
                        expected_sparse_emission,
                    );
                }
            }
        }

        let oak_log_side_outliers = {
            let source = image::open(assets_root.join("textures/block/oak_log_n.png"))
                .expect("Oak Log Side source normal must decode")
                .to_rgba8()
                .into_raw();
            let mut outliers = 0_usize;
            for pixel in source.chunks_exact(4) {
                let x = f32::from(pixel[0]) / 127.5 - 1.0;
                let y = f32::from(pixel[1]) / 127.5 - 1.0;
                outliers += usize::from(x * x + y * y > 1.0);
            }
            outliers
        };
        let oak_log_side_outlier_ratio = oak_log_side_outliers as f64 / (1024.0_f64 * 1024.0);
        assert!(
            (0.16..0.17).contains(&oak_log_side_outlier_ratio),
            "Oak Log Side source XY anomaly changed: {oak_log_side_outlier_ratio:.6}"
        );
        info!(
            "Owner-map fixture preserved {oak_log_side_outliers} Oak Log Side source XY samples outside the unit disk ({:.3}%)",
            oak_log_side_outlier_ratio * 100.0
        );

        assert_ne!(
            sponge_handles.1.id(),
            wet_handles.1.id(),
            "Sponge and Wet Sponge are distinct owner source files and must not alias"
        );
        let sponge_source_normal = image::open(assets_root.join("textures/block/sponge_n.png"))
            .expect("Sponge source normal must decode")
            .to_rgba8()
            .into_raw();
        let wet_source_normal = image::open(assets_root.join("textures/block/wet_sponge_n.png"))
            .expect("Wet Sponge source normal must decode")
            .to_rgba8()
            .into_raw();
        assert_eq!(
            sponge_source_normal, wet_source_normal,
            "Sponge and Wet Sponge source normal PNG pixels are expected to decode identically"
        );
        info!(
            "Owner-map fixture preserved distinct runtime normal handles and identical decoded source PNG pixels"
        );
        let camera_materials = [
            (
                "oak_log::side",
                block_materials
                    .materials
                    .get("oak_log::side")
                    .unwrap()
                    .clone(),
                Vec3::new(-1.4, 0.95, 0.0),
            ),
            (
                "oak_log::top",
                block_materials
                    .materials
                    .get("oak_log::top")
                    .unwrap()
                    .clone(),
                Vec3::new(0.0, 0.95, 0.0),
            ),
            (
                "oak_planks",
                block_materials.materials.get("oak_planks").unwrap().clone(),
                Vec3::new(1.4, 0.95, 0.0),
            ),
            (
                "sponge",
                block_materials.materials.get("sponge").unwrap().clone(),
                Vec3::new(-0.7, -0.95, 0.0),
            ),
            (
                "wet_sponge",
                block_materials.materials.get("wet_sponge").unwrap().clone(),
                Vec3::new(0.7, -0.95, 0.0),
            ),
        ];
        let cube = meshes.add(Mesh::from(Cuboid::new(0.86, 0.86, 0.86)));
        for (key, material, position) in camera_materials {
            commands.spawn((
                Name::new(format!("owner-map-pbr-{key}")),
                Mesh3d(cube.clone()),
                MeshMaterial3d(material),
                Transform::from_translation(position),
                Visibility::Visible,
            ));
        }

        commands.spawn((
            DirectionalLight {
                illuminance: 64_000.0,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(-5.0, 8.0, 15.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));

        let mut target =
            Image::new_target_texture(OWNER_EDGE, OWNER_EDGE, TextureFormat::Rgba8UnormSrgb, None);
        target.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let target_handle = images.add(target);
        let camera_entity = commands
            .spawn((
                Camera3d {
                    depth_texture_usages: (TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::COPY_SRC)
                        .into(),
                    ..default()
                },
                AmbientLight {
                    color: Color::WHITE,
                    brightness: 100.0,
                    ..default()
                },
                bevy::camera::Exposure { ev100: 14.0 },
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.025, 0.04)),
                    ..default()
                },
                RenderTarget::Image(target_handle.clone().into()),
                Projection::Orthographic(OrthographicProjection {
                    scale: 5.0 / OWNER_EDGE as f32,
                    ..OrthographicProjection::default_3d()
                }),
                Msaa::Off,
                bevy::core_pipeline::tonemapping::Tonemapping::KhronosPbrNeutral,
                bevy::core_pipeline::tonemapping::DebandDither::Disabled,
                Transform::from_translation(Vec3::new(3.5, 2.3, 10.0))
                    .looking_at(Vec3::ZERO, Vec3::Y),
                Readback::texture(target_handle),
            ))
            .id();
        readbacks.entity = Some(camera_entity);
        readbacks.scene_ready = true;
    }

    fn finish_owner_map_readback(
        readbacks: Res<OwnerMapReadbackState>,
        phase_frames: Res<OwnerMapPhaseFrames>,
        mut exit: MessageWriter<AppExit>,
        mut frames: Local<u32>,
    ) {
        *frames += 1;
        let readback_ready = readbacks.scene_ready
            && readbacks
                .data
                .lock()
                .expect("owner-map readback mutex poisoned")
                .is_some();
        let phase_ready = phase_frames
            .0
            .lock()
            .expect("owner-map phase mutex poisoned")
            .iter()
            .any(|frame| {
                frame.visible_material_instances >= OWNER_MATERIAL_KEYS.len()
                    && frame.visible_prepared_materials >= OWNER_MATERIAL_KEYS.len()
                    && frame.visible_material_bind_groups >= OWNER_MATERIAL_KEYS.len()
                    && frame.ready_pipelines > 0
                    && frame.failed_pipelines == 0
                    && frame.queued_pipelines == 0
                    && frame.creating_pipelines == 0
            });
        if *frames == 240 {
            let phase = phase_frames
                .0
                .lock()
                .expect("owner-map phase mutex poisoned")
                .iter()
                .copied()
                .max_by_key(|frame| frame.visible_prepared_materials);
            match phase {
                Some(frame) => info!(
                    "Owner-map readback watchdog: scene_ready={} data_ready={} expected_entity={:?} phase_instances={} prepared={} bind_groups={} ready={} failed={} queued={} creating={}",
                    readbacks.scene_ready,
                    readback_ready,
                    readbacks.entity,
                    frame.visible_material_instances,
                    frame.visible_prepared_materials,
                    frame.visible_material_bind_groups,
                    frame.ready_pipelines,
                    frame.failed_pipelines,
                    frame.queued_pipelines,
                    frame.creating_pipelines
                ),
                None => info!(
                    "Owner-map readback watchdog: scene_ready={} data_ready={} expected_entity={:?} phase_frames=0",
                    readbacks.scene_ready, readback_ready, readbacks.entity
                ),
            }
        }
        if (readback_ready && phase_ready) || *frames >= 240 {
            exit.write(AppExit::Success);
        }
    }

    #[test]
    fn owner_oak_sponge_maps_load_bind_and_render_through_production_source_pbr_path() {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = project_root.join("assets");
        let mut config = crate::config::RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("project runtime config must load before owner-map PBR fixture");

        let mut fixture_blocks = BTreeMap::new();
        for key in ["oak_log", "oak_planks", "sponge"] {
            fixture_blocks.insert(
                key.to_owned(),
                config
                    .blocks
                    .blocks
                    .get(key)
                    .unwrap_or_else(|| panic!("project config is missing owner block '{key}'"))
                    .clone(),
            );
        }
        let mut wet_sponge = fixture_blocks
            .get("sponge")
            .expect("Sponge material settings must exist")
            .clone();
        wet_sponge.textures.albedo = "textures/block/wet_sponge.png".to_owned();
        wet_sponge.textures.normal = Some("textures/block/wet_sponge_n.png".to_owned());
        wet_sponge.textures.specular = Some("textures/block/wet_sponge_s.png".to_owned());
        wet_sponge.textures.face_variants.clear();
        fixture_blocks.insert("wet_sponge".to_owned(), wet_sponge);
        config.blocks.blocks = fixture_blocks;
        config.blocks.selection_order = vec![
            "oak_log".to_owned(),
            "oak_planks".to_owned(),
            "sponge".to_owned(),
            "wet_sponge".to_owned(),
        ];

        let readback_data = Arc::new(Mutex::new(None));
        let phase_frames = Arc::new(Mutex::new(Vec::new()));
        let adapter_capture = Arc::new(Mutex::new(None));
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_root.to_string_lossy().into_owned(),
                    mode: AssetMode::Unprocessed,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(bevy::render::RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    debug_flags:
                        bevy::render::RenderDebugFlags::ALLOW_COPIES_FROM_INDIRECT_PARAMETERS,
                    ..default()
                })
                .disable::<bevy::winit::WinitPlugin>(),
        );
        crate::blocks::register_block_material_texture_loading(&mut app);
        app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
        app.insert_resource(config)
            .insert_resource(OwnerMapReadbackState {
                data: readback_data.clone(),
                ..default()
            })
            .insert_resource(OwnerMapPhaseFrames(phase_frames.clone()))
            .add_observer(capture_owner_map_readback)
            .add_systems(
                Update,
                (
                    crate::blocks::complete_texture_loads,
                    setup_owner_map_pbr_scene,
                    finish_owner_map_readback,
                )
                    .chain(),
            );

        let render_app = app
            .get_sub_app_mut(bevy::render::RenderApp)
            .expect("DefaultPlugins must install Bevy RenderApp");
        render_app
            .insert_resource(VoxelGpuOpaquePhaseDiagnostics(phase_frames.clone()))
            .insert_resource(CandidatePbrAdapterInfo(adapter_capture.clone()))
            .add_systems(
                bevy::render::Render,
                capture_voxel_opaque_phase_diagnostics
                    .after(bevy::render::RenderSystems::Prepare)
                    .before(bevy::render::RenderSystems::Render),
            );
        render_app.add_systems(
            bevy::render::Render,
            trace_owner_map_readback_source.after(bevy::render::RenderSystems::PrepareResources),
        );
        render_app.add_systems(
            bevy::render::Render,
            wait_for_owner_map_readback_device.in_set(bevy::render::RenderSystems::PostCleanup),
        );

        assert!(
            matches!(app.run(), AppExit::Success),
            "owner-map PBR preview app must exit through its readback watchdog"
        );

        let capture = readback_data
            .lock()
            .expect("owner-map readback mutex poisoned")
            .clone()
            .expect("owner-map PBR preview must complete its offscreen readback");
        assert_eq!(capture.len(), OWNER_EDGE as usize * OWNER_EDGE as usize * 4);
        let phase = phase_frames
            .lock()
            .expect("owner-map phase mutex poisoned")
            .iter()
            .copied()
            .max_by_key(|frame| frame.visible_prepared_materials)
            .expect("owner-map materials must reach the GPU opaque phase");
        assert!(phase.visible_material_instances >= OWNER_MATERIAL_KEYS.len());
        assert!(phase.visible_prepared_materials >= OWNER_MATERIAL_KEYS.len());
        assert!(phase.visible_material_bind_groups >= OWNER_MATERIAL_KEYS.len());
        assert!(phase.ready_pipelines > 0);
        assert_eq!(phase.failed_pipelines, 0);
        assert_eq!(phase.queued_pipelines, 0);
        assert_eq!(phase.creating_pipelines, 0);
        let adapter = adapter_capture
            .lock()
            .expect("owner-map adapter mutex poisoned")
            .clone()
            .expect("owner-map preview must capture the active WGPU adapter");
        info!(
            "Owner-map preview adapter: {:?}, backend={:?}, driver={}",
            adapter.name, adapter.backend, adapter.driver_info
        );

        let background: [u8; 4] = capture[..4].try_into().unwrap();
        let mut covered_pixels = 0_usize;
        let mut distinct_colors = BTreeSet::new();
        for pixel in capture.chunks_exact(4) {
            let rgba: [u8; 4] = pixel.try_into().unwrap();
            if rgba != background && rgba[3] != 0 {
                covered_pixels += 1;
                if distinct_colors.len() < 4096 {
                    distinct_colors.insert(rgba);
                }
            }
        }
        assert!(
            covered_pixels > 12_000,
            "owner map preview should render visible materials, found {covered_pixels} pixels"
        );
        assert!(
            distinct_colors.len() > 64,
            "owner map preview should retain material detail, found {} colors",
            distinct_colors.len()
        );

        let output_root = project_root
            .join("target")
            .join(format!("owner-map-source-pbr-{}", std::process::id()));
        std::fs::create_dir_all(&output_root)
            .expect("ignored owner-map preview output directory must be creatable");
        std::fs::write(output_root.join("owner-maps.rgba"), &capture)
            .expect("owner-map GPU readback bytes must persist under ignored target/");
        image::RgbaImage::from_raw(OWNER_EDGE, OWNER_EDGE, capture.clone())
            .expect("owner-map readback must have tightly packed RGBA pixels")
            .save(output_root.join("owner-maps.png"))
            .expect("owner-map visual preview must save under ignored target/");
        std::fs::write(
            output_root.join("legend.txt"),
            "Top row left-to-right: Oak Log side, Oak Log top, Oak Planks. Bottom row left-to-right: Sponge, Wet Sponge.\nSynthetic full-cube display geometry only; production AssetServer source-PBR loader and StandardMaterial handles. No candidate registration or source modification.\n",
        )
        .expect("owner-map preview legend must persist under ignored target/");
        info!(
            "Owner-map PBR offscreen preview passed: {covered_pixels} covered pixels, {} distinct colors, output={}",
            distinct_colors.len(),
            output_root.display()
        );
    }
}
