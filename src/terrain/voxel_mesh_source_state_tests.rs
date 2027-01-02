//! Source-derived validation for the C45 Oak/Sponge blockstate catalog.
//!
//! The local-only C45-C48 tests use disposable registry clones and exercise the revision-aware
//! CPU mesher, owner PBR loading, offscreen rendering and installed Bevy mesh/material products.
//! They do not admit candidates to the canonical catalogue or establish gameplay, collision,
//! selection, support, occlusion, persistence or owner visual acceptance.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

use bevy::{
    math::DVec3,
    mesh::{Mesh, VertexAttributeValues},
    prelude::Resource,
};

use crate::{
    config::RuntimeConfig,
    terrain::voxel_state_cache::{
        voxel_chunk_product_identity_matches_epoch, voxel_product_owner_revision,
    },
    voxel::{
        BlockCapabilities, BlockModel, BlockModelVariant, BlockPosition, BlockStateDefinition,
        BlockStateKey, BlockStateRegistry, CatalogueLoadContext, CollisionShape,
        CollisionShapeTable, DimensionBounds, FaceCullingRule, FaceOcclusion, LoadedBlockCatalogue,
        MappingStatus, MinecraftBlockModelLibrary, MinecraftBlockStateAssetCatalog,
        MinecraftModelAssetCatalog, ModelGeometry, NamespacedId, SelectionShape,
        SourceBlockStateVariant, SourceBlockstateGeometryAdapter, StatePropertyDefinition,
        VoxelChunk, VoxelChunkRegion, VoxelWorldOwner, load_block_catalogue,
        load_placeable_block_catalogue, minecraft_model_material_key,
        MINECRAFT_1_19_2_BLOCKSTATE_COUNT, MINECRAFT_1_19_2_MODEL_COUNT,
        MINECRAFT_1_19_2_TEXTURE_COUNT,
    },
};

use super::voxel_mesh::{
    build_voxel_region_products_with_models,
    build_voxel_region_products_with_source_models,
};

struct SourcePlacement {
    block_id: NamespacedId,
    variant: SourceBlockStateVariant,
    variant_index: usize,
    state: BlockStateKey,
    position: BlockPosition,
    source_chunk: [i64; 2],
}

fn runtime_config() -> RuntimeConfig {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    RuntimeConfig::load(
        root.join("data"),
        root.join("assets"),
        root.join("worlds")
            .join("voxel-overworld-25124")
            .join("world.json"),
    )
    .expect("the project runtime configuration must load")
}

fn load_canonical_catalogue(config: &RuntimeConfig) -> LoadedBlockCatalogue {
    let source = fs::read_to_string(config.paths.data_dir.join("voxel_block_catalogue.json"))
        .expect("the canonical voxel catalogue must exist");
    load_block_catalogue(
        &source,
        CatalogueLoadContext {
            project_root: config.paths.project_root.clone(),
            data_root: config.paths.data_dir.clone(),
            project_materials: &config.blocks,
            assets_root: &config.paths.assets_dir,
        },
    )
    .expect("the canonical production catalogue must load")
}

fn source_model(variant: &SourceBlockStateVariant) -> BlockModel {
    BlockModel {
        geometry: ModelGeometry::Custom {
            model_id: variant.model_id.clone(),
        },
        face_textures: BTreeMap::new(),
        default_texture: None,
        face_uv: BTreeMap::new(),
        culling: FaceCullingRule::OpaqueFullFace,
    }
}

/// Add source-driven definitions only to a disposable clone of the canonical registry.
/// Every property domain comes from canonical_state; every model selector, model ID, weight
/// and transform comes directly from the parsed SourceBlockStateVariant.
fn register_source_variants_in_clone(
    canonical: &LoadedBlockCatalogue,
    source: &MinecraftBlockStateAssetCatalog,
) -> Result<BlockStateRegistry, String> {
    let mut registry = canonical.registry.clone();

    for (block_id, source_definition) in source.blockstates() {
        if registry.definition(block_id).is_some() {
            return Err(format!(
                "test candidate '{block_id}' was already registered before cloning"
            ));
        }
        let entry = canonical
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == block_id.to_string())
            .ok_or_else(|| format!("canonical catalogue entry '{block_id}' is missing"))?;
        if entry.status != MappingStatus::Unresolved
            || entry.definition.is_some()
            || entry.material_handle.is_some()
            || entry.collision_shape_id.is_some()
        {
            return Err(format!(
                "test candidate '{block_id}' no longer satisfies the unresolved source-only boundary"
            ));
        }
        let canonical_state = entry
            .canonical_state
            .as_ref()
            .ok_or_else(|| format!("canonical state domain for '{block_id}' is missing"))?;
        let properties = canonical_state
            .properties
            .iter()
            .map(|(name, property)| {
                let default = canonical_state
                    .default_properties
                    .get(name)
                    .cloned()
                    .or_else(|| property.default_value.clone());
                StatePropertyDefinition::enumeration(property.allowed_values.clone(), default)
                    .map(|definition| (name.clone(), definition))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;

        let first_variant = source_definition
            .variants
            .first()
            .ok_or_else(|| format!("source blockstate '{block_id}' has no variants"))?;
        let mut capabilities = BlockCapabilities::full_cube();
        // This is an explicitly non-physical visual fixture. The mesher is called with
        // collision generation disabled, and no production capability claim follows.
        capabilities.collision = CollisionShape::None;
        capabilities.selection = SelectionShape::None;
        capabilities.occlusion = FaceOcclusion::default();
        capabilities.support_faces = Default::default();
        capabilities.model = source_model(first_variant);
        capabilities.model_variants = source_definition
            .variants
            .iter()
            .map(|variant| BlockModelVariant {
                when: variant.when.clone(),
                weight: variant.weight,
                transform: variant.transform,
                model: source_model(variant),
            })
            .collect();

        registry.register(BlockStateDefinition {
            block_id: block_id.clone(),
            properties,
            capabilities,
        })?;
    }

    Ok(registry)
}

fn source_state_for_variant(
    block_id: &NamespacedId,
    variant: &SourceBlockStateVariant,
) -> BlockStateKey {
    BlockStateKey::new(block_id.clone(), variant.when.clone())
        .expect("parser-produced source selector must be a canonical state key")
}

fn normal_set(mesh: &Mesh) -> BTreeSet<[i32; 3]> {
    let Some(VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
    else {
        panic!("CPU source-model mesh must contain Float32x3 normals");
    };
    normals
        .iter()
        .map(|normal| {
            assert!(
                normal.iter().all(|component| component.is_finite()),
                "source model normals must be finite"
            );
            let rounded = normal.map(|component| component.round() as i32);
            assert!(
                normal
                    .iter()
                    .zip(rounded)
                    .all(|(value, expected)| (*value - expected as f32).abs() < 1.0e-5),
                "the pinned cube-column fixture should emit discrete axis-aligned normals: {normal:?}"
            );
            assert_eq!(
                rounded.iter().map(|component| component * component).sum::<i32>(),
                1,
                "each source face normal must be one cardinal unit vector"
            );
            rounded
        })
        .collect()
}

fn assert_vertices_stay_in_cell(mesh: &Mesh, position: BlockPosition) {
    let Some(VertexAttributeValues::Float32x3(vertices)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("CPU source-model mesh must contain Float32x3 positions");
    };
    for vertex in vertices {
        let origins = [position.x as f32, position.y as f32, position.z as f32];
        for (axis, origin) in origins.into_iter().enumerate() {
            let minimum = origin - 1.0e-5;
            let maximum = origin + 1.0 + 1.0e-5;
            assert!(
                vertex[axis] >= minimum && vertex[axis] <= maximum,
                "transformed source vertex {:?} escaped block cell {:?}",
                vertex,
                position
            );
        }
    }
}

fn cardinal_normals_for_axis(axis: &str, end_faces: bool) -> BTreeSet<[i32; 3]> {
    let axis_index = match axis {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        other => panic!("unexpected Oak Log axis {other}"),
    };
    let all = [
        [1, 0, 0],
        [-1, 0, 0],
        [0, 1, 0],
        [0, -1, 0],
        [0, 0, 1],
        [0, 0, -1],
    ];
    all.into_iter()
        .filter(|normal| {
            if end_faces {
                normal[axis_index] != 0
            } else {
                normal[axis_index] == 0
            }
        })
        .collect()
}

fn make_region(placements: &[SourcePlacement], registry: &BlockStateRegistry) -> VoxelChunkRegion {
    let bounds = DimensionBounds::new(-64, 320).expect("valid Minecraft dimension bounds");
    let mut chunks = (0..8)
        .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
        .collect::<Vec<_>>();

    for placement in placements {
        let chunk_x = placement.position.x.div_euclid(16);
        let chunk_z = placement.position.z.div_euclid(16);
        assert_eq!(placement.source_chunk, [chunk_x, chunk_z]);
        let index = (chunk_x + chunk_z * 8) as usize;
        chunks[index]
            .set_block_state_registered(placement.position, placement.state.clone(), registry)
            .expect("every fixture state must be registered in the disposable clone");
    }

    VoxelChunkRegion::new([0, 0], [0, 0], chunks)
        .expect("the 8x8 source-chunk region must be valid")
}

fn placements_from_source(
    source: &MinecraftBlockStateAssetCatalog,
    canonical: &LoadedBlockCatalogue,
) -> Vec<SourcePlacement> {
    let oak_log = NamespacedId::parse("minecraft:oak_log").unwrap();
    let expected_candidates = BTreeSet::from([
        oak_log.clone(),
        NamespacedId::parse("minecraft:oak_planks").unwrap(),
        NamespacedId::parse("minecraft:sponge").unwrap(),
        NamespacedId::parse("minecraft:wet_sponge").unwrap(),
    ]);
    let actual_candidates = source
        .blockstates()
        .map(|(block_id, _)| block_id.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        actual_candidates, expected_candidates,
        "the pinned source catalog must contain exactly the four scoped identities"
    );

    let mut placements = Vec::new();
    for (block_id, definition) in source.blockstates() {
        if block_id == &oak_log {
            let entry = canonical
                .ordered_entries
                .iter()
                .find(|entry| entry.block_id == block_id.to_string())
                .expect("Oak Log must have a canonical catalogue entry");
            let axis_domain = &entry
                .canonical_state
                .as_ref()
                .expect("Oak Log canonical state metadata must exist")
                .properties
                .get("axis")
                .expect("Oak Log canonical axis property must exist")
                .allowed_values;
            let expected_axes = axis_domain.iter().cloned().collect::<BTreeSet<_>>();
            let parsed_axes = definition
                .variants
                .iter()
                .map(|variant| {
                    variant
                        .when
                        .get("axis")
                        .cloned()
                        .expect("every parsed Oak Log variant must retain its axis selector")
                })
                .collect::<BTreeSet<_>>();
            assert_eq!(
                parsed_axes, expected_axes,
                "Oak Log parser output must cover the complete canonical axis domain"
            );
        } else {
            assert_eq!(
                definition.variants.len(),
                1,
                "{block_id} must expose one parsed unconditional source selector"
            );
            assert!(
                definition.variants[0].when.is_empty(),
                "{block_id} source selector must remain unconditional"
            );
        }

        // Iterate the parsed variants themselves. Do not reconstruct or look up selector
        // strings to manufacture target descriptors or test states.
        for (variant_index, variant) in definition.variants.iter().enumerate() {
            let position = BlockPosition {
                x: 8 + placements.len() as i64 * 16,
                y: 24,
                z: 8,
            };
            placements.push(SourcePlacement {
                block_id: block_id.clone(),
                state: source_state_for_variant(block_id, variant),
                variant: variant.clone(),
                variant_index,
                position,
                source_chunk: [position.x.div_euclid(16), position.z.div_euclid(16)],
            });
        }
    }

    placements
}

#[test]
#[ignore = "local-only: requires the C45 private structural JSON and owner PBR fixture; run with --ignored on provisioned ACER"]
fn c46_parsed_source_variants_drive_revision_aware_cpu_voxel_mesher() {
    let config = runtime_config();
    assert!(
        config
            .paths
            .assets_dir
            .join("minecraft-1.19.2-models/blockstates/oak_log.json")
            .is_file(),
        "the private C45 14-document structural root must be provisioned"
    );
    assert!(
        config
            .paths
            .assets_dir
            .join("textures/block/oak_log.png")
            .is_file(),
        "the owner Oak Log PBR texture root must be provisioned"
    );
    assert!(
        !config.blocks.blocks.contains_key("wet_sponge"),
        "Wet Sponge must remain absent from production data/blocks.json"
    );

    let canonical = load_canonical_catalogue(&config);
    let source = MinecraftBlockStateAssetCatalog::load(
        &config.paths.data_dir,
        &config.paths.assets_dir,
        &canonical,
    )
    .expect("the pinned source-state catalog must load from owner-first/model-only roots");

    let candidate_ids = [
        "minecraft:oak_log",
        "minecraft:oak_planks",
        "minecraft:sponge",
        "minecraft:wet_sponge",
    ];
    for id in candidate_ids {
        let block_id = NamespacedId::parse(id).unwrap();
        assert!(
            canonical.registry.definition(&block_id).is_none(),
            "the canonical registry must not contain {id}"
        );
        let entry = canonical
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == id)
            .expect("every source candidate must have a canonical catalogue row");
        assert_eq!(entry.status, MappingStatus::Unresolved, "{id}");
        assert!(entry.definition.is_none(), "{id}");
        assert!(entry.material_handle.is_none(), "{id}");
        assert!(entry.collision_shape_id.is_none(), "{id}");
    }

    // The only registration in this test is in a disposable clone. The production-loaded
    // canonical registry and its unresolved candidate entries remain unchanged.
    let registry = register_source_variants_in_clone(&canonical, &source)
        .expect("parsed source variants must form valid test-only model descriptors");
    for id in candidate_ids {
        assert!(
            canonical
                .registry
                .definition(&NamespacedId::parse(id).unwrap())
                .is_none(),
            "test-only model registration must not leak into the canonical registry"
        );
    }

    let placements = placements_from_source(&source, &canonical);
    assert_eq!(
        placements.len(),
        6,
        "all parsed source variants across the four pinned identities must be placed"
    );
    for placement in &placements {
        let definition = registry
            .definition(&placement.block_id)
            .expect("the disposable registry must contain the test-only block descriptor");
        let selected = definition
            .capabilities
            .resolve_model_for_state(&placement.state, placement.position)
            .expect("the parser-derived variant must be selectable");
        assert_eq!(selected.variant_index, Some(placement.variant_index));
        assert_eq!(selected.transform, placement.variant.transform);
        assert_eq!(
            selected.model.geometry,
            ModelGeometry::Custom {
                model_id: placement.variant.model_id.clone()
            }
        );
        assert_eq!(placement.variant.weight, 1);
    }

    let model_assets = MinecraftModelAssetCatalog::load(
        &config.paths.data_dir,
        &config.paths.assets_dir,
        &registry,
    )
    .expect("all five source model roots must resolve through the shared owner-first stack");
    assert_eq!(model_assets.errors().count(), 0);
    assert_eq!(model_assets.models().count(), 5);
    let expected_root_models = source
        .blockstates()
        .flat_map(|(_, definition)| definition.variants.iter())
        .map(|variant| variant.model_id.clone())
        .collect::<BTreeSet<_>>();
    let loaded_root_models = model_assets
        .models()
        .map(|(model_id, _)| model_id.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        loaded_root_models, expected_root_models,
        "the loaded model catalog must exactly cover parser-selected root models"
    );
    let owner_albedo_paths = source
        .owner_texture_paths()
        .map(|(_, path)| path.to_owned())
        .collect::<BTreeSet<_>>();
    for (model_id, model) in model_assets.models() {
        for batch in &model.material_batches {
            assert!(
                owner_albedo_paths.contains(&batch.asset_path),
                "model {model_id} material {} must resolve to a pinned owner albedo path, got {}",
                batch.texture_id,
                batch.asset_path
            );
        }
    }

    let region = make_region(&placements, &registry);
    let shape_table = CollisionShapeTable::from_registry(&registry)
        .expect("the test-only registry shape table must be internally consistent");
    let owner = VoxelWorldOwner::new_with_edit_ledger_revision(
        "c46-source-variant-mesher",
        1,
        region.clone(),
        registry.clone(),
        shape_table,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
        0,
    )
    .expect("the disposable source fixture must publish one coherent owner epoch");
    let epoch = owner
        .read_epoch()
        .expect("the owner epoch must be readable");
    let revision = voxel_product_owner_revision(epoch.as_ref(), DVec3::ZERO)
        .expect("the CPU mesher must use a revision derived from the captured epoch");

    let output = build_voxel_region_products_with_models(
        &region,
        &registry,
        DVec3::ZERO,
        None,
        false,
        &revision,
        Some(&model_assets),
        |_state, _face, _maps| {
            Err("unexpected block-material fallback for a source custom model".to_owned())
        },
    )
    .expect("the revision-aware CPU VoxelTerrain mesher must emit source-model products");

    assert_eq!(output.block_count, 6);
    assert_eq!(output.visible_face_count, 36);
    assert_eq!(
        output.meshes.len(),
        9,
        "Oak Log uses side/end batches per state; each other block uses one batch"
    );
    assert!(
        output.collider_shapes.is_empty(),
        "collision generation is explicitly disabled"
    );
    assert_eq!(
        output.product_identities.len(),
        64,
        "all 64 owned source chunks retain identities"
    );

    let region_chunks = region
        .source_chunks()
        .map(|chunk| chunk.chunk_coord)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        region_chunks.len(),
        64,
        "the test owner epoch contains a full 8x8 source-chunk region"
    );
    let identity_chunks = output
        .product_identities
        .keys()
        .copied()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        identity_chunks, region_chunks,
        "every loaded region source chunk, including empty chunks, has exactly one product identity"
    );

    let actual_chunks = output
        .meshes
        .iter()
        .map(|(source_chunk, _, _)| *source_chunk)
        .collect::<BTreeSet<_>>();
    let expected_chunks = placements
        .iter()
        .map(|placement| placement.source_chunk)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        expected_chunks.len(),
        6,
        "six source chunks contain the six test states"
    );
    assert_eq!(
        actual_chunks, expected_chunks,
        "only occupied source chunks emit mesh batches, each retaining its owner"
    );

    for (source_chunk, identity) in &output.product_identities {
        assert!(
            voxel_chunk_product_identity_matches_epoch(
                identity,
                epoch.as_ref(),
                &region,
                &registry,
                DVec3::ZERO,
            )
            .expect("the captured product identity must compare against the same owner epoch"),
            "the CPU product for source chunk {source_chunk:?} must retain the captured owner revision"
        );
    }

    let cube_normals = BTreeSet::from([
        [1, 0, 0],
        [-1, 0, 0],
        [0, 1, 0],
        [0, -1, 0],
        [0, 0, 1],
        [0, 0, -1],
    ]);
    for placement in &placements {
        let block_meshes = output
            .meshes
            .iter()
            .filter(|(chunk, _, _)| *chunk == placement.source_chunk)
            .collect::<Vec<_>>();
        assert_eq!(
            block_meshes.len(),
            if placement.block_id == NamespacedId::parse("minecraft:oak_log").unwrap() {
                2
            } else {
                1
            },
            "{} must produce its expected per-texture source batches",
            placement.block_id
        );

        if placement.block_id == NamespacedId::parse("minecraft:oak_log").unwrap() {
            let axis = placement.variant.when["axis"].as_str();
            let side_key = minecraft_model_material_key(
                &placement.block_id,
                &placement.variant.model_id,
                &NamespacedId::parse("minecraft:block/oak_log").unwrap(),
            );
            let end_key = minecraft_model_material_key(
                &placement.block_id,
                &placement.variant.model_id,
                &NamespacedId::parse("minecraft:block/oak_log_top").unwrap(),
            );
            let side_mesh = output
                .meshes
                .iter()
                .find(|(chunk, key, _)| *chunk == placement.source_chunk && key == &side_key)
                .map(|(_, _, mesh)| mesh)
                .expect("Oak Log side texture batch must be emitted");
            let end_mesh = output
                .meshes
                .iter()
                .find(|(chunk, key, _)| *chunk == placement.source_chunk && key == &end_key)
                .map(|(_, _, mesh)| mesh)
                .expect("Oak Log end texture batch must be emitted");
            let Some(VertexAttributeValues::Float32x3(side_positions)) =
                side_mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("Oak Log side batch must retain vertex positions");
            };
            let Some(VertexAttributeValues::Float32x3(end_positions)) =
                end_mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("Oak Log end batch must retain vertex positions");
            };
            assert_eq!(side_positions.len(), 16, "four side quads must be emitted");
            assert_eq!(end_positions.len(), 8, "two end quads must be emitted");
            assert_eq!(
                normal_set(side_mesh),
                cardinal_normals_for_axis(axis, false),
                "the parsed Oak Log axis selector must orient four side faces correctly"
            );
            assert_eq!(
                normal_set(end_mesh),
                cardinal_normals_for_axis(axis, true),
                "the parsed Oak Log axis selector must orient two end faces along its axis"
            );
            assert_vertices_stay_in_cell(side_mesh, placement.position);
            assert_vertices_stay_in_cell(end_mesh, placement.position);
        } else {
            let texture_path = placement.block_id.path();
            let key = minecraft_model_material_key(
                &placement.block_id,
                &placement.variant.model_id,
                &NamespacedId::parse(&format!("minecraft:block/{texture_path}")).unwrap(),
            );
            let mesh = output
                .meshes
                .iter()
                .find(|(chunk, material, _)| *chunk == placement.source_chunk && material == &key)
                .map(|(_, _, mesh)| mesh)
                .expect("single-texture source block must emit its own owner-map batch");
            let Some(VertexAttributeValues::Float32x3(positions)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("source cube batch must retain vertex positions");
            };
            assert_eq!(positions.len(), 24, "six source quads must be emitted");
            assert_eq!(normal_set(mesh), cube_normals);
            assert_vertices_stay_in_cell(mesh, placement.position);
        }
    }

    // The source catalog is evidence only: the original canonical registry still has no
    // definitions for these IDs, and the production Wet Sponge material entry remains absent.
    assert!(candidate_ids.iter().all(|id| {
        canonical
            .registry
            .definition(&NamespacedId::parse(id).unwrap())
            .is_none()
    }));
}

#[derive(Resource)]
struct C47ModelMeshFixtures {
    batches: Vec<(String, String, Mesh)>,
    expected_pbr_keys: BTreeSet<String>,
    expected_relief: BTreeMap<String, (u32, f32)>,
}

fn assert_c47_tangent_frame(mesh: &Mesh, model_material_key: &str) {
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("C47 model mesh '{model_material_key}' has no Float32x3 positions");
    };
    let Some(VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
    else {
        panic!("C47 model mesh '{model_material_key}' has no Float32x3 normals");
    };
    let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {
        panic!("C47 model mesh '{model_material_key}' has no Float32x2 UVs");
    };
    let Some(VertexAttributeValues::Float32x4(tangents)) = mesh.attribute(Mesh::ATTRIBUTE_TANGENT)
    else {
        panic!("C47 model mesh '{model_material_key}' has no Float32x4 tangents");
    };
    assert_eq!(normals.len(), positions.len(), "{model_material_key}");
    assert_eq!(uvs.len(), positions.len(), "{model_material_key}");
    assert_eq!(tangents.len(), positions.len(), "{model_material_key}");

    for (index, (normal, tangent)) in normals.iter().zip(tangents).enumerate() {
        assert!(
            normal
                .iter()
                .chain(tangent.iter())
                .all(|value| value.is_finite()),
            "{model_material_key} vertex {index} has a non-finite tangent frame"
        );
        let normal = bevy::math::Vec3::from_array(*normal);
        let tangent_xyz = bevy::math::Vec3::new(tangent[0], tangent[1], tangent[2]);
        assert!(
            (normal.length() - 1.0).abs() < 1.0e-4,
            "{model_material_key} vertex {index} normal must be unit length"
        );
        assert!(
            (tangent_xyz.length() - 1.0).abs() < 1.0e-4,
            "{model_material_key} vertex {index} tangent must be unit length"
        );
        assert!(
            normal.dot(tangent_xyz).abs() < 1.0e-4,
            "{model_material_key} vertex {index} tangent must be orthogonal to its normal"
        );
        assert!(
            (tangent[3].abs() - 1.0).abs() < 1.0e-5,
            "{model_material_key} vertex {index} tangent handedness must be +/-1"
        );
    }
}

#[derive(Resource, Clone, Default)]
struct C47ReadbackState {
    entity: Option<bevy::prelude::Entity>,
    pixels: std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    scene_ready: bool,
}

#[derive(Resource, Clone)]
struct C47AdapterCapture(
    std::sync::Arc<std::sync::Mutex<Option<bevy::render::renderer::RenderAdapterInfo>>>,
);

fn c47_capture_readback(
    event: bevy::ecs::observer::On<bevy::render::gpu_readback::ReadbackComplete>,
    state: bevy::prelude::Res<C47ReadbackState>,
) {
    if state.entity == Some(event.entity) {
        *state.pixels.lock().expect("C47 readback mutex poisoned") = Some(event.data.clone());
    }
}

fn c47_capture_adapter(
    adapter: Option<bevy::prelude::Res<bevy::render::renderer::RenderAdapterInfo>>,
    capture: bevy::prelude::Res<C47AdapterCapture>,
) {
    if let Some(adapter) = adapter {
        *capture.0.lock().expect("C47 adapter mutex poisoned") = Some(adapter.clone());
    }
}

fn c47_finish_readback(
    state: bevy::prelude::Res<C47ReadbackState>,
    mut exit: bevy::ecs::message::MessageWriter<bevy::app::AppExit>,
    mut frames: bevy::ecs::system::Local<u32>,
) {
    *frames += 1;
    let ready = state.scene_ready
        && state
            .pixels
            .lock()
            .expect("C47 readback mutex poisoned")
            .is_some();
    if ready || *frames >= 240 {
        exit.write(bevy::app::AppExit::Success);
    }
}

fn c47_setup_model_batch_scene(
    mut commands: bevy::ecs::system::Commands,
    fixtures: bevy::prelude::Res<C47ModelMeshFixtures>,
    block_materials: bevy::prelude::Res<crate::blocks::BlockMaterials>,
    standard_materials: bevy::prelude::Res<bevy::prelude::Assets<bevy::prelude::StandardMaterial>>,
    mut meshes: bevy::prelude::ResMut<bevy::prelude::Assets<Mesh>>,
    mut images: bevy::prelude::ResMut<bevy::prelude::Assets<bevy::image::Image>>,
    mut readback: bevy::prelude::ResMut<C47ReadbackState>,
) {
    if readback.scene_ready || !block_materials.is_ready() {
        return;
    }

    assert!(
        block_materials.failures.is_empty(),
        "C47 source-PBR loader reported failures: {:?}",
        block_materials.failures
    );
    let expected_keys = BTreeSet::from([
        "oak_log::side".to_owned(),
        "oak_log::top".to_owned(),
        "oak_planks".to_owned(),
        "sponge".to_owned(),
        "wet_sponge".to_owned(),
    ]);
    assert_eq!(fixtures.expected_pbr_keys, expected_keys);
    for key in &expected_keys {
        assert!(
            block_materials.materials.contains_key(key),
            "production owner PBR loader omitted '{key}'"
        );
    }

    // Verify the actual production KTX2 StandardMaterial handles for compiled block/face sets,
    // plus the intentionally test-only Wet Sponge PNG fallback, including independent maps and height.
    for key in &expected_keys {
        let compiled_product = key != "wet_sponge";
        let handle = block_materials
            .materials
            .get(key)
            .expect("required source PBR material handle must exist");
        let material = standard_materials
            .get(handle)
            .unwrap_or_else(|| panic!("StandardMaterial '{key}' is not resident"));
        let albedo_handle = material
            .base_color_texture
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' has no owner albedo"));
        let normal_handle = material
            .normal_map_texture
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' has no owner normal"));
        let height_handle = material
            .depth_map
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' has no owner height/depth map"));
        let metallic_handle = material
            .metallic_roughness_texture
            .as_ref()
            .unwrap_or_else(|| panic!("'{key}' has no owner specular R/G map"));

        let assert_source_dimensions = |image: &bevy::image::Image, role: &str| {
            assert_eq!(
                (
                    image.texture_descriptor.size.width,
                    image.texture_descriptor.size.height
                ),
                (1024, 1024),
                "{key} {role} image must preserve the owner source dimensions"
            );
        };
        let albedo = images
            .get(albedo_handle)
            .expect("owner albedo Image must be resident");
        assert_source_dimensions(albedo, "albedo");
        assert_eq!(
            albedo.texture_descriptor.format,
            if compiled_product {
                bevy::render::render_resource::TextureFormat::Bc7RgbaUnormSrgb
            } else {
                bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb
            },
            "{key} must use the compiled BC7 sRGB albedo or its explicit PNG compatibility path"
        );
        assert_eq!(
            (
                albedo.texture_descriptor.size.width,
                albedo.texture_descriptor.size.height
            ),
            (1024, 1024)
        );
        assert_eq!(albedo.texture_descriptor.mip_level_count, 11);

        let normal = images
            .get(normal_handle)
            .expect("owner normal Image must be resident");
        assert_source_dimensions(normal, "normal");
        assert_eq!(
            normal.texture_descriptor.format,
            if compiled_product {
                bevy::render::render_resource::TextureFormat::Bc5RgUnorm
            } else {
                bevy::render::render_resource::TextureFormat::Rgba8Unorm
            },
            "{key} must use compiled BC5 normal data or the explicit PNG compatibility path"
        );
        assert_eq!(normal.texture_descriptor.mip_level_count, 11);

        let height = images
            .get(height_handle)
            .expect("owner height Image must be resident");
        assert_source_dimensions(height, "height");
        assert_eq!(
            height.texture_descriptor.format,
            if compiled_product {
                bevy::render::render_resource::TextureFormat::Bc4RUnorm
            } else {
                bevy::render::render_resource::TextureFormat::R8Unorm
            },
            "{key} must use compiled BC4 depth or the explicit PNG compatibility path"
        );
        assert_eq!(height.texture_descriptor.mip_level_count, 1);

        let metallic = images
            .get(metallic_handle)
            .expect("owner specular Image must be resident");
        assert_source_dimensions(metallic, "specular");
        assert_eq!(
            metallic.texture_descriptor.format,
            if compiled_product {
                bevy::render::render_resource::TextureFormat::Bc5RgUnorm
            } else {
                bevy::render::render_resource::TextureFormat::Rgba8Unorm
            },
            "{key} must use compiled BC5 metallic/roughness or the explicit PNG compatibility path"
        );
        assert_eq!(metallic.texture_descriptor.mip_level_count, 11);

        let emission = material.emissive_texture.as_ref();
        assert_eq!(
            emission.is_some(),
            key == "wet_sponge",
            "{key} must preserve the source specular-blue emission contract"
        );
        if let Some(emission) = emission {
            let image = images
                .get(emission)
                .expect("Wet Sponge emission Image must be resident");
            assert_source_dimensions(image, "emission");
            assert_eq!(
                image.texture_descriptor.format,
                bevy::render::render_resource::TextureFormat::Rgba8Unorm
            );
            assert_eq!(image.texture_descriptor.mip_level_count, 11);
        }
        assert!(
            material.parallax_depth_scale.is_finite() && material.parallax_depth_scale > 0.0,
            "{key} must retain the configured Relief depth scale"
        );
        let (expected_relief_steps, expected_layers) = fixtures
            .expected_relief
            .get(key)
            .unwrap_or_else(|| panic!("no pinned Relief configuration for '{key}'"));
        match &material.parallax_mapping_method {
            bevy::pbr::ParallaxMappingMethod::Relief { max_steps } => {
                assert_eq!(
                    max_steps, expected_relief_steps,
                    "{key} must preserve the configured Relief iteration count"
                );
            }
            other => panic!("{key} must be configured for Relief parallax, got {other:?}"),
        }
        assert_eq!(
            material.max_parallax_layer_count, *expected_layers,
            "{key} must preserve the configured maximum Relief layer count"
        );
    }

    assert_eq!(
        fixtures.batches.len(),
        7,
        "two same-chunk horizontal Oak Log placements merge their repeated side/end model batches"
    );
    let mut used_materials = BTreeSet::new();
    for (model_material_key, pbr_key, mesh) in &fixtures.batches {
        assert_c47_tangent_frame(mesh, model_material_key);
        let material = block_materials
            .materials
            .get(pbr_key)
            .unwrap_or_else(|| panic!("owner material '{pbr_key}' is absent"));
        used_materials.insert(pbr_key.clone());
        let mesh_handle = meshes.add(mesh.clone());
        commands.spawn((
            bevy::prelude::Name::new(format!("c47-parsed-model-{model_material_key}")),
            bevy::mesh::Mesh3d(mesh_handle),
            bevy::pbr::MeshMaterial3d(material.clone()),
            bevy::prelude::Transform::IDENTITY,
            bevy::prelude::Visibility::Visible,
        ));
    }
    assert_eq!(
        used_materials, expected_keys,
        "all five owner PBR material variants must be used by the parsed model batches"
    );

    commands.spawn((
        bevy::prelude::DirectionalLight {
            illuminance: 64_000.0,
            shadow_maps_enabled: false,
            ..Default::default()
        },
        bevy::prelude::Transform::from_xyz(2.0, 30.0, 15.0).looking_at(
            bevy::prelude::Vec3::new(7.0, 24.5, 8.5),
            bevy::prelude::Vec3::Y,
        ),
    ));
    let mut target = bevy::image::Image::new_target_texture(
        C47_OWNER_EDGE,
        C47_OWNER_EDGE,
        bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
        None,
    );
    target.texture_descriptor.usage |= bevy::render::render_resource::TextureUsages::COPY_SRC;
    let target_handle = images.add(target);
    commands.spawn((
        bevy::camera::Camera3d::default(),
        bevy::prelude::AmbientLight {
            color: bevy::prelude::Color::WHITE,
            brightness: 100.0,
            ..Default::default()
        },
        bevy::camera::Exposure { ev100: 14.0 },
        bevy::prelude::Camera {
            clear_color: bevy::camera::ClearColorConfig::Custom(bevy::prelude::Color::srgb(
                0.02, 0.025, 0.04,
            )),
            ..Default::default()
        },
        bevy::camera::RenderTarget::Image(target_handle.clone().into()),
        bevy::prelude::Projection::Orthographic(bevy::camera::OrthographicProjection {
            scale: 14.0 / C47_OWNER_EDGE as f32,
            ..bevy::camera::OrthographicProjection::default_3d()
        }),
        bevy::prelude::Msaa::Off,
        bevy::core_pipeline::tonemapping::Tonemapping::KhronosPbrNeutral,
        bevy::core_pipeline::tonemapping::DebandDither::Disabled,
        bevy::prelude::Transform::from_translation(bevy::prelude::Vec3::new(7.0, 29.0, 20.0))
            .looking_at(
                bevy::prelude::Vec3::new(7.0, 24.5, 8.5),
                bevy::prelude::Vec3::Y,
            ),
    ));
    let readback_entity = commands
        .spawn(bevy::render::gpu_readback::Readback::texture(target_handle))
        .id();
    readback.entity = Some(readback_entity);
    readback.scene_ready = true;
}

const C47_OWNER_EDGE: u32 = 512;

#[test]
#[ignore = "local-only: requires C45 private model/owner source fixtures and a working Bevy WGPU adapter; run on provisioned ACER"]
fn c47_parsed_cpu_model_batches_use_owner_pbr_materials_and_render_offscreen() {
    use bevy::{
        app::{AppExit, ScheduleRunnerPlugin},
        asset::{AssetMode, AssetPlugin},
        prelude::*,
        window::{ExitCondition, WindowPlugin},
    };
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    let mut source_config = runtime_config();
    let canonical = load_canonical_catalogue(&source_config);
    let source = MinecraftBlockStateAssetCatalog::load(
        &source_config.paths.data_dir,
        &source_config.paths.assets_dir,
        &canonical,
    )
    .expect("C45 parsed source catalog must load before C47 material/render integration");
    let registry = register_source_variants_in_clone(&canonical, &source)
        .expect("C47 must use only a disposable clone of the canonical registry");
    let model_assets = MinecraftModelAssetCatalog::load(
        &source_config.paths.data_dir,
        &source_config.paths.assets_dir,
        &registry,
    )
    .expect("C47 custom model catalog must load");
    assert_eq!(model_assets.errors().count(), 0);

    let mut placements = placements_from_source(&source, &canonical);
    for (index, placement) in placements.iter_mut().enumerate() {
        placement.position = BlockPosition {
            x: 1 + index as i64 * 2,
            y: 24,
            z: 8,
        };
        placement.source_chunk = [0, 0];
    }
    let region = make_region(&placements, &registry);
    let shape_table = CollisionShapeTable::from_registry(&registry)
        .expect("C47 test-only source registry shape table must be consistent");
    let owner = VoxelWorldOwner::new_with_edit_ledger_revision(
        "c47-owner-model-pbr",
        1,
        region.clone(),
        registry.clone(),
        shape_table,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
        0,
    )
    .expect("C47 compact model fixture owner must initialize");
    let epoch = owner
        .read_epoch()
        .expect("C47 owner epoch must be readable");
    let revision = voxel_product_owner_revision(epoch.as_ref(), DVec3::ZERO)
        .expect("C47 owner revision must derive from captured epoch");
    let output = build_voxel_region_products_with_models(
        &region,
        &registry,
        DVec3::ZERO,
        None,
        false,
        &revision,
        Some(&model_assets),
        |_state, _face, _maps| Err("unexpected generic block material fallback".to_owned()),
    )
    .expect("C47 must use the actual revision-aware VoxelTerrain CPU model mesher");
    assert_eq!(output.block_count, 6);
    assert_eq!(output.visible_face_count, 36);
    assert_eq!(
        output.meshes.len(),
        7,
        "compact same-chunk fixture merges repeated horizontal Oak Log material buffers"
    );
    for (chunk, identity) in &output.product_identities {
        assert!(
            voxel_chunk_product_identity_matches_epoch(
                identity,
                epoch.as_ref(),
                &region,
                &registry,
                DVec3::ZERO
            )
            .unwrap(),
            "C47 source chunk {chunk:?} product must match its owner epoch"
        );
    }

    let mut fixture_blocks = BTreeMap::new();
    for key in ["oak_log", "oak_planks", "sponge"] {
        fixture_blocks.insert(
            key.to_owned(),
            source_config
                .blocks
                .blocks
                .get(key)
                .expect("owner PBR definition must exist")
                .clone(),
        );
    }
    let mut wet_sponge = fixture_blocks["sponge"].clone();
    wet_sponge.textures.albedo = "textures/block/wet_sponge.png".to_owned();
    wet_sponge.textures.normal = Some("textures/block/wet_sponge_n.png".to_owned());
    wet_sponge.textures.specular = Some("textures/block/wet_sponge_s.png".to_owned());
    wet_sponge.textures.face_variants.clear();
    fixture_blocks.insert("wet_sponge".to_owned(), wet_sponge);
    source_config.blocks.blocks = fixture_blocks;
    source_config.blocks.selection_order = vec![
        "oak_log".to_owned(),
        "oak_planks".to_owned(),
        "sponge".to_owned(),
        "wet_sponge".to_owned(),
    ];

    // Bind each emitted model texture batch to the production owner material selected by the
    // same owner albedo path. The parser-resolved batch asset path is the join key; no names
    // or per-block texture aliases are hand-entered.
    let mut owner_path_to_material_key = BTreeMap::<String, String>::new();
    for block_id in ["oak_log", "oak_planks", "sponge", "wet_sponge"] {
        let definition = source_config
            .blocks
            .blocks
            .get(block_id)
            .expect("the three owner block PBR definitions must exist");
        // Face-specific paths are the exact PBR variants used by Oak Log's source model.
        // Ignore unrelated project materials, which may legally share generic albedos.
        for (face, variant) in &definition.textures.face_variants {
            let previous = owner_path_to_material_key
                .insert(variant.albedo.clone(), format!("{block_id}::{face}"));
            assert!(
                previous.is_none(),
                "ambiguous owner face albedo path for {block_id}::{face}"
            );
        }
        match owner_path_to_material_key.get(&definition.textures.albedo) {
            Some(existing) if existing.starts_with(&format!("{block_id}::")) => {}
            Some(existing) => panic!(
                "scoped owner base albedo for '{block_id}' collides with material key '{existing}'"
            ),
            None => {
                owner_path_to_material_key
                    .insert(definition.textures.albedo.clone(), block_id.to_owned());
            }
        }
    }
    let owner_paths = source
        .owner_texture_paths()
        .map(|(_, path)| path.to_owned())
        .collect::<BTreeSet<_>>();
    let mut batch_to_owner_material = BTreeMap::<String, String>::new();
    for (block_id, definition) in source.blockstates() {
        for variant in &definition.variants {
            let model = model_assets
                .model(&variant.model_id)
                .expect("every parsed model root must resolve to a CPU model");
            for batch in &model.material_batches {
                assert!(owner_paths.contains(&batch.asset_path));
                let pbr_key = owner_path_to_material_key
                    .get(&batch.asset_path)
                    .unwrap_or_else(|| {
                        panic!("owner config has no material for {}", batch.asset_path)
                    });
                let model_key =
                    minecraft_model_material_key(block_id, &variant.model_id, &batch.texture_id);
                match batch_to_owner_material.insert(model_key.clone(), pbr_key.clone()) {
                    Some(previous) => {
                        assert_eq!(previous, *pbr_key, "model material owner path changed")
                    }
                    None => {}
                }
            }
        }
    }

    assert_eq!(
        batch_to_owner_material.len(),
        7,
        "the compact fixture has seven unique model/material keys"
    );
    let mesh_material_keys = output
        .meshes
        .iter()
        .map(|(_, key, _)| key.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        mesh_material_keys,
        batch_to_owner_material.keys().cloned().collect(),
        "all CPU model material batches must resolve to owner-map StandardMaterial sources"
    );
    let expected_pbr_keys = batch_to_owner_material
        .values()
        .cloned()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        expected_pbr_keys,
        BTreeSet::from([
            "oak_log::side".to_owned(),
            "oak_log::top".to_owned(),
            "oak_planks".to_owned(),
            "sponge".to_owned(),
            "wet_sponge".to_owned(),
        ])
    );
    let relief_parameters = |block_id: &str| {
        let textures = &source_config.blocks.blocks[block_id].textures;
        (textures.parallax_relief_steps, textures.parallax_layers)
    };
    let expected_relief = BTreeMap::from([
        ("oak_log::side".to_owned(), relief_parameters("oak_log")),
        ("oak_log::top".to_owned(), relief_parameters("oak_log")),
        ("oak_planks".to_owned(), relief_parameters("oak_planks")),
        ("sponge".to_owned(), relief_parameters("sponge")),
        ("wet_sponge".to_owned(), relief_parameters("wet_sponge")),
    ]);
    let mapped_batches = output
        .meshes
        .into_iter()
        .map(|(_, model_key, mesh)| {
            let pbr_key = batch_to_owner_material
                .get(&model_key)
                .expect("each actual CPU model batch must have one owner PBR mapping")
                .clone();
            (model_key, pbr_key, mesh)
        })
        .collect::<Vec<_>>();

    let output_materials = expected_pbr_keys;
    let fixtures = C47ModelMeshFixtures {
        batches: mapped_batches,
        expected_pbr_keys: output_materials,
        expected_relief,
    };
    let pixels = Arc::new(Mutex::new(None));
    let adapter = Arc::new(Mutex::new(None));
    let readback = C47ReadbackState {
        pixels: pixels.clone(),
        ..default()
    };
    let adapter_capture = C47AdapterCapture(adapter.clone());

    let assets_root = source_config.paths.assets_dir.clone();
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
                debug_flags: bevy::render::RenderDebugFlags::ALLOW_COPIES_FROM_INDIRECT_PARAMETERS,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>(),
    );
    app.add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16)));
    app.insert_resource(source_config)
        .insert_resource(fixtures)
        .insert_resource(readback)
        .add_observer(c47_capture_readback)
        .add_systems(
            Update,
            (
                crate::blocks::complete_texture_loads,
                c47_setup_model_batch_scene,
                c47_finish_readback,
            )
                .chain(),
        );

    let render_app = app
        .get_sub_app_mut(bevy::render::RenderApp)
        .expect("DefaultPlugins must install Bevy RenderApp");
    render_app
        .insert_resource(adapter_capture)
        .add_systems(bevy::render::Render, c47_capture_adapter);
    crate::blocks::register_block_material_texture_loading(&mut app);

    assert!(
        matches!(app.run(), AppExit::Success),
        "C47 source-model/PBR GPU preview must terminate through readback watchdog"
    );
    let capture = pixels
        .lock()
        .expect("C47 pixel mutex poisoned")
        .clone()
        .expect("C47 parsed-model GPU readback must complete");
    assert_eq!(
        capture.len(),
        C47_OWNER_EDGE as usize * C47_OWNER_EDGE as usize * 4
    );
    let adapter = adapter
        .lock()
        .expect("C47 adapter mutex poisoned")
        .clone()
        .expect("C47 must record the active WGPU adapter");
    let background: [u8; 4] = capture[..4].try_into().unwrap();
    let mut covered_pixels = 0usize;
    let mut colors = BTreeSet::new();
    for px in capture.chunks_exact(4) {
        let rgba: [u8; 4] = px.try_into().unwrap();
        if rgba != background && rgba[3] != 0 {
            covered_pixels += 1;
            if colors.len() < 4096 {
                colors.insert(rgba);
            }
        }
    }
    assert!(
        covered_pixels > 2500,
        "C47 model preview has too few covered pixels: {covered_pixels}"
    );
    assert!(
        colors.len() > 48,
        "C47 owner PBR render has too few distinct colors: {}",
        colors.len()
    );

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("owner-model-pbr-c47-{}", std::process::id()));
    fs::create_dir_all(&root).expect("C47 ignored target preview directory must be created");
    fs::write(root.join("model-pbr.rgba"), &capture).expect("C47 raw GPU pixels must persist");
    image::RgbaImage::from_raw(C47_OWNER_EDGE, C47_OWNER_EDGE, capture.clone())
        .expect("C47 readback must be tightly packed RGBA")
        .save(root.join("model-pbr.png"))
        .expect("C47 preview PNG must be saved");
    fs::write(
        root.join("legend.txt"),
        "Actual C46 parser-derived Minecraft model CPU mesh batches rendered with owner PBR StandardMaterial handles through the production AssetServer source-PBR loader and offscreen Bevy/WGPU readback. Compact test-only placement; no production registration or candidate admission.\n",
    )
    .expect("C47 preview legend must be saved");

    println!(
        "C47_OWNER_MODEL_PBR_GPU_PASS adapter={:?} backend={:?} driver={} covered_pixels={} distinct_colors={} output={}",
        adapter.name,
        adapter.backend,
        adapter.driver_info,
        covered_pixels,
        colors.len(),
        root.display()
    );
}

#[derive(bevy::prelude::Resource)]
struct C48WorkerProducts {
    terrain_coord: [i64; 2],
    source_chunk: [i64; 2],
    region: VoxelChunkRegion,
    registry: BlockStateRegistry,
    render_meshes: Vec<(String, Mesh)>,
    full_collider: Option<avian3d::prelude::Collider>,
    partial_collider: Option<avian3d::prelude::Collider>,
    spawn_columns: Vec<super::voxel_state_cache::VoxelSpawnColumn>,
    product_identity: super::voxel_state_cache::VoxelChunkProductIdentity,
    model_to_owner_pbr: BTreeMap<String, String>,
    owner_pbr_keys: BTreeSet<String>,
}

#[derive(bevy::prelude::Resource, Default)]
struct C48InstalledResult {
    complete: bool,
    root: Option<bevy::prelude::Entity>,
    rejected_probe_root: Option<bevy::prelude::Entity>,
    installed_vertices: usize,
}

fn c48_install_production_products(
    mut commands: bevy::prelude::Commands,
    mut meshes: bevy::prelude::ResMut<bevy::prelude::Assets<Mesh>>,
    block_materials: bevy::prelude::Res<crate::blocks::BlockMaterials>,
    standard_materials: bevy::prelude::Res<bevy::prelude::Assets<bevy::pbr::StandardMaterial>>,
    model_runtime: bevy::prelude::Res<super::MinecraftModelAssetRuntime>,
    products: bevy::prelude::Res<C48WorkerProducts>,
    mut product_registry: bevy::prelude::ResMut<super::VoxelChunkProductRegistry>,
    mut result: bevy::prelude::ResMut<C48InstalledResult>,
) {
    if result.complete || !block_materials.is_ready() || !model_runtime.ready {
        return;
    }

    assert!(
        model_runtime.errors.is_empty(),
        "C48 production custom-model material preparation failed: {:?}",
        model_runtime.errors
    );
    assert!(
        block_materials.failures.is_empty(),
        "C48 production owner PBR loader failed: {:?}",
        block_materials.failures
    );

    for owner_key in &products.owner_pbr_keys {
        let handle = block_materials
            .materials
            .get(owner_key)
            .unwrap_or_else(|| panic!("C48 owner PBR handle '{owner_key}' is missing"));
        let material = standard_materials.get(handle).unwrap_or_else(|| {
            panic!("C48 owner PBR StandardMaterial '{owner_key}' is not resident")
        });
        assert!(
            material.base_color_texture.is_some(),
            "{owner_key} albedo missing"
        );
        assert!(
            material.normal_map_texture.is_some(),
            "{owner_key} normal missing"
        );
        assert!(
            material.depth_map.is_some(),
            "{owner_key} height/depth missing"
        );
        assert!(
            material.metallic_roughness_texture.is_some(),
            "{owner_key} specular-derived metallic/roughness map missing"
        );
        assert_eq!(
            material.emissive_texture.is_some(),
            owner_key == "wet_sponge",
            "{owner_key} emissive must remain test-only Wet Sponge"
        );
    }

    for (model_key, owner_key) in &products.model_to_owner_pbr {
        let model_handle = block_materials
            .materials
            .get(model_key)
            .unwrap_or_else(|| panic!("C48 model material alias '{model_key}' is missing"));
        let owner_handle = block_materials
            .materials
            .get(owner_key)
            .unwrap_or_else(|| panic!("C48 owner PBR handle '{owner_key}' is missing"));
        assert_eq!(
            model_handle.id(),
            owner_handle.id(),
            "installed model key '{model_key}' must alias the same owner PBR StandardMaterial '{owner_key}'"
        );
    }

    let probe_root = commands.spawn_empty().id();
    let before_missing_install = meshes.len();
    let mut rejected_install = super::VoxelChunkInstalledChildren::default();
    let missing_result = super::install_voxel_chunk_render_meshes(
        &mut commands,
        &mut meshes,
        &block_materials,
        probe_root,
        products.terrain_coord,
        products.source_chunk,
        vec![(
            "missing-c48-owner-pbr-material".to_owned(),
            products
                .render_meshes
                .first()
                .expect("C48 worker must contain a source mesh")
                .1
                .clone(),
        )],
        &mut rejected_install,
    );
    assert!(
        missing_result
            .as_ref()
            .err()
            .is_some_and(|message| message.contains("missing-c48-owner-pbr-material")),
        "C48 installer must reject an absent material key before queueing a child"
    );
    assert_eq!(
        meshes.len(),
        before_missing_install,
        "C48 missing-material preflight must not add any Assets<Mesh>"
    );
    assert!(rejected_install.render_entities.is_empty());
    assert!(rejected_install.render_meshes.is_empty());

    let root = commands.spawn_empty().id();
    let mut installed = super::VoxelChunkInstalledChildren::default();
    if let Some(collider) = products.full_collider.clone() {
        let entity = commands
            .spawn((
                bevy::prelude::Name::new("c48-worker-full-collider"),
                collider,
                bevy::prelude::Transform::default(),
                bevy::prelude::ChildOf(root),
            ))
            .id();
        installed.collision_entities.push(entity);
    }
    if let Some(collider) = products.partial_collider.clone() {
        let entity = commands
            .spawn((
                bevy::prelude::Name::new("c48-worker-partial-collider"),
                collider,
                bevy::prelude::Transform::default(),
                bevy::prelude::ChildOf(root),
            ))
            .id();
        installed.collision_entities.push(entity);
    }

    let vertices = super::install_voxel_chunk_render_meshes(
        &mut commands,
        &mut meshes,
        &block_materials,
        root,
        products.terrain_coord,
        products.source_chunk,
        products.render_meshes.clone(),
        &mut installed,
    )
    .expect("C48 actual worker model batches must install through the shared production helper");
    let identity =
        super::VoxelChunkBuildIdentity::from_product_identity(products.product_identity.clone())
            .expect("C48 production worker identity must be owner-bound");
    let mut installed_chunks = BTreeMap::new();
    super::publish_voxel_chunk_installed_product(
        &mut installed_chunks,
        &mut product_registry,
        products.terrain_coord,
        products.source_chunk,
        installed,
        identity,
    );
    commands.entity(root).insert(super::TerrainChunkRoot {
        coord: products.terrain_coord,
        data: super::TerrainChunkData {
            coord: products.terrain_coord,
            start_cell: [0, 0],
            voxel_region: Some(products.region.clone()),
        },
        voxel_chunks: installed_chunks,
        voxel_collision_ready: true,
        voxel_registry: Some(products.registry.clone()),
        voxel_spawn_bounds: Some(products.region.dimension_bounds),
        voxel_spawn_columns: products.spawn_columns.clone(),
    });

    result.root = Some(root);
    result.rejected_probe_root = Some(probe_root);
    result.installed_vertices = vertices;
    result.complete = true;
}

#[test]
#[ignore = "local-only: requires the C45 private structural JSON and owner PBR fixture; runs the production worker and ECS installer without WGPU"]
fn c48_parsed_source_owner_pbr_products_install_through_voxelterrain_lifecycle() {
    use bevy::{
        app::App,
        asset::{AssetMode, AssetPlugin},
        image::ImagePlugin,
        prelude::*,
    };
    use std::time::{Duration, Instant};

    let mut source_config = runtime_config();
    let production_config = source_config.clone();
    assert!(
        !production_config.blocks.blocks.contains_key("wet_sponge"),
        "Wet Sponge must remain absent from production data/blocks.json"
    );

    let canonical = load_canonical_catalogue(&source_config);
    let source = MinecraftBlockStateAssetCatalog::load(
        &source_config.paths.data_dir,
        &source_config.paths.assets_dir,
        &canonical,
    )
    .expect("C48 must consume the same owner-approved C45 parsed source blockstates");
    let candidate_ids = [
        "minecraft:oak_log",
        "minecraft:oak_planks",
        "minecraft:sponge",
        "minecraft:wet_sponge",
    ];
    for id in candidate_ids {
        let block_id = NamespacedId::parse(id).unwrap();
        assert!(canonical.registry.definition(&block_id).is_none(), "{id}");
        let entry = canonical
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == id)
            .expect("C48 candidate must retain a canonical catalogue row");
        assert_eq!(entry.status, MappingStatus::Unresolved, "{id}");
        assert!(entry.definition.is_none(), "{id}");
        assert!(entry.material_handle.is_none(), "{id}");
        assert!(entry.collision_shape_id.is_none(), "{id}");
    }

    let registry = register_source_variants_in_clone(&canonical, &source)
        .expect("C48 source variants must be registered only in a disposable cloned registry");
    let model_assets = MinecraftModelAssetCatalog::load(
        &source_config.paths.data_dir,
        &source_config.paths.assets_dir,
        &registry,
    )
    .expect("C48 private model catalogue must resolve the parsed source model chain");
    assert_eq!(model_assets.errors().count(), 0);

    let mut placements = placements_from_source(&source, &canonical);
    assert_eq!(placements.len(), 6);
    for (index, placement) in placements.iter_mut().enumerate() {
        placement.position = BlockPosition {
            x: 1 + index as i64 * 2,
            y: 24,
            z: 8,
        };
        placement.source_chunk = [0, 0];
    }
    let region = make_region(&placements, &registry);
    let shape_table = CollisionShapeTable::from_registry(&registry)
        .expect("C48 disposable registry shape table must be coherent");
    let owner = VoxelWorldOwner::new_with_edit_ledger_revision(
        "c48-installed-source-pbr",
        1,
        region.clone(),
        registry.clone(),
        shape_table,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
        0,
    )
    .expect("C48 disposable source owner must initialize");
    let epoch = owner
        .read_epoch()
        .expect("C48 owner epoch must be readable");
    let mut build = super::build_voxel_region_output(
        &region,
        &registry,
        &source_config,
        epoch.as_ref(),
        DVec3::ZERO,
        None,
        Some(&model_assets),
        None,
    )
    .expect("C48 must use the actual production VoxelTerrain region worker");
    assert_eq!(build.block_count, 6);
    assert_eq!(build.visible_face_count, 36);
    let mut worker_chunk = build
        .chunks
        .remove(&[0, 0])
        .expect("C48 worker must return the owned source chunk");
    assert_eq!(worker_chunk.render_meshes.len(), 7);

    let mut fixture_blocks = BTreeMap::new();
    for key in ["oak_log", "oak_planks", "sponge"] {
        fixture_blocks.insert(
            key.to_owned(),
            source_config
                .blocks
                .blocks
                .get(key)
                .expect("C48 owner PBR source config must contain the three dry block definitions")
                .clone(),
        );
    }
    let mut wet_sponge = fixture_blocks["sponge"].clone();
    wet_sponge.textures.albedo = "textures/block/wet_sponge.png".to_owned();
    wet_sponge.textures.normal = Some("textures/block/wet_sponge_n.png".to_owned());
    wet_sponge.textures.specular = Some("textures/block/wet_sponge_s.png".to_owned());
    wet_sponge.textures.face_variants.clear();
    fixture_blocks.insert("wet_sponge".to_owned(), wet_sponge);
    source_config.blocks.blocks = fixture_blocks;
    source_config.blocks.selection_order = vec![
        "oak_log".to_owned(),
        "oak_planks".to_owned(),
        "sponge".to_owned(),
        "wet_sponge".to_owned(),
    ];
    assert_eq!(source_config.blocks.blocks.len(), 4);

    let mut model_to_owner_pbr = BTreeMap::<String, String>::new();
    for (block_id, definition) in source.blockstates() {
        for variant in &definition.variants {
            let cached = model_assets
                .model(&variant.model_id)
                .expect("every parsed source model must resolve");
            for batch in &cached.material_batches {
                let owner_key = super::resolve_model_owner_pbr_material_key(
                    block_id,
                    &batch.asset_path,
                    &source_config,
                )
                .expect("same-block owner PBR matching must be unambiguous")
                .unwrap_or_else(|| {
                    panic!(
                        "source model path '{}' has no owner PBR binding",
                        batch.asset_path
                    )
                });
                let model_key =
                    minecraft_model_material_key(block_id, &variant.model_id, &batch.texture_id);
                match model_to_owner_pbr.insert(model_key.clone(), owner_key.clone()) {
                    Some(previous) => assert_eq!(previous, owner_key, "{model_key}"),
                    None => {}
                }
            }
        }
    }
    assert_eq!(model_to_owner_pbr.len(), 7);
    assert_eq!(
        model_to_owner_pbr
            .values()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "oak_log::side".to_owned(),
            "oak_log::top".to_owned(),
            "oak_planks".to_owned(),
            "sponge".to_owned(),
            "wet_sponge".to_owned(),
        ])
    );
    assert_eq!(
        worker_chunk
            .render_meshes
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<BTreeSet<_>>(),
        model_to_owner_pbr.keys().cloned().collect()
    );

    let oak_log_id = NamespacedId::parse("minecraft:oak_log").unwrap();
    let oak_log_base = source_config.blocks.blocks["oak_log"]
        .textures
        .albedo
        .clone();
    assert_eq!(
        super::resolve_model_owner_pbr_material_key(&oak_log_id, &oak_log_base, &source_config)
            .unwrap(),
        Some("oak_log::side".to_owned()),
        "C48 explicit face PBR takes precedence when its albedo intentionally aliases the block base"
    );
    let mut ambiguous_config = source_config.clone();
    let duplicate_face = ambiguous_config
        .blocks
        .blocks
        .get_mut("oak_log")
        .unwrap()
        .textures
        .face_variants
        .values_mut()
        .next_back()
        .expect("Oak Log fixture must have face PBR variants");
    duplicate_face.albedo = oak_log_base.clone();
    assert!(
        super::resolve_model_owner_pbr_material_key(&oak_log_id, &oak_log_base, &ambiguous_config)
            .is_err(),
        "C48 two distinct face slots sharing one model path must be rejected as ambiguous"
    );
    assert_eq!(
        super::resolve_model_owner_pbr_material_key(
            &oak_log_id,
            "textures/block/not_an_owner_source.png",
            &source_config
        )
        .unwrap(),
        None,
        "unmapped non-owner model paths retain the legacy custom-model fallback"
    );
    assert!(
        super::validate_model_owner_pbr_material_available(
            &crate::blocks::BlockMaterials::default(),
            "oak_log::side",
            &oak_log_base
        )
        .is_err(),
        "a configured owner path with no loaded PBR handle must fail closed"
    );

    let mut test_catalogue = canonical.clone();
    test_catalogue.registry = registry.clone();

    let source_chunk = [0, 0];
    let terrain_coord = region.terrain_coord;
    let worker_fixture = C48WorkerProducts {
        terrain_coord,
        source_chunk,
        region: region.clone(),
        registry: registry.clone(),
        render_meshes: worker_chunk.render_meshes.clone(),
        full_collider: worker_chunk.collider.take(),
        partial_collider: worker_chunk.partial_collider.take(),
        spawn_columns: worker_chunk.spawn_columns.clone(),
        product_identity: worker_chunk.product_identity.clone(),
        model_to_owner_pbr,
        owner_pbr_keys: BTreeSet::from([
            "oak_log::side".to_owned(),
            "oak_log::top".to_owned(),
            "oak_planks".to_owned(),
            "sponge".to_owned(),
            "wet_sponge".to_owned(),
        ]),
    };

    let assets_root = source_config.paths.assets_dir.clone();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin {
            file_path: assets_root.to_string_lossy().into_owned(),
            mode: AssetMode::Unprocessed,
            ..default()
        })
        .add_plugins(ImagePlugin::default())
        // RenderPlugin normally installs ImageLoader after resolving GPU compression support.
        // This fixture remains GPU-free, but its AssetServer must parse the production BCn KTX2
        // products; declaring BC support lets the loader retain the compiler's compressed format.
        .register_asset_loader(bevy::image::ImageLoader::new(
            bevy::image::CompressedImageFormats::BC,
        ))
        .init_asset::<bevy::pbr::StandardMaterial>()
        .init_asset::<Mesh>()
        .insert_resource(source_config)
        .insert_resource(super::VoxelCatalogueRuntime {
            loaded: true,
            catalogue: Some(test_catalogue),
            ..Default::default()
        })
        .insert_resource(worker_fixture)
        .init_resource::<super::MinecraftModelAssetRuntime>()
        .init_resource::<super::VoxelChunkProductRegistry>()
        .init_resource::<C48InstalledResult>();
    crate::blocks::register_block_material_texture_loading(&mut app);
    app.add_systems(
        Update,
        (
            crate::blocks::complete_texture_loads,
            super::prepare_minecraft_model_assets,
            super::complete_minecraft_model_material_loads,
            c48_install_production_products,
        )
            .chain(),
    );

    let deadline = Instant::now() + Duration::from_secs(20);
    while !app.world().resource::<C48InstalledResult>().complete && Instant::now() < deadline {
        app.update();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        app.world().resource::<C48InstalledResult>().complete,
        "C48 production AssetServer/PBR/mesh installation did not become ready before timeout; model runtime started={} ready={} pending={} errors={:?}; block materials ready={} failures={:?}",
        app.world()
            .resource::<super::MinecraftModelAssetRuntime>()
            .started,
        app.world()
            .resource::<super::MinecraftModelAssetRuntime>()
            .ready,
        app.world()
            .resource::<super::MinecraftModelAssetRuntime>()
            .pending
            .len(),
        app.world()
            .resource::<super::MinecraftModelAssetRuntime>()
            .errors,
        app.world()
            .resource::<crate::blocks::BlockMaterials>()
            .is_ready(),
        app.world()
            .resource::<crate::blocks::BlockMaterials>()
            .failures
    );

    let world = app.world_mut();
    let (root_entity, probe_root, result_vertices) = {
        let result = world.resource::<C48InstalledResult>();
        (
            result
                .root
                .expect("C48 installed terrain parent must be retained"),
            result
                .rejected_probe_root
                .expect("C48 missing-material probe parent must be retained"),
            result.installed_vertices,
        )
    };
    let probe_children = {
        let mut child_query = world.query::<&bevy::prelude::ChildOf>();
        child_query
            .iter(world)
            .filter(|parent| parent.parent() == probe_root)
            .count()
    };
    assert_eq!(
        probe_children, 0,
        "C48 missing-material preflight must queue no child entities"
    );

    let worker_fixture = world.resource::<C48WorkerProducts>();
    let root = world
        .get::<super::TerrainChunkRoot>(root_entity)
        .expect("C48 real TerrainChunkRoot component must be installed");
    let installed = root
        .voxel_chunks
        .get(&source_chunk)
        .expect("C48 parent must retain the installed source-chunk product");
    assert_eq!(installed.render_meshes.len(), 7);
    assert_eq!(installed.render_entities.len(), 7);
    assert_eq!(
        installed.render_identity.as_ref(),
        installed.collision_identity.as_ref(),
        "C48 installed render and worker collision product identity must agree"
    );
    let expected_identity = super::VoxelChunkBuildIdentity::from_product_identity(
        worker_fixture.product_identity.clone(),
    )
    .expect("C48 worker identity remains owner-bound");
    assert_eq!(installed.render_identity.as_ref(), Some(&expected_identity));

    let mesh_assets = world.resource::<bevy::prelude::Assets<Mesh>>();
    let materials = world.resource::<crate::blocks::BlockMaterials>();
    let mut installed_vertices = 0usize;
    for (index, ((model_key, expected_mesh), child_entity)) in worker_fixture
        .render_meshes
        .iter()
        .zip(installed.render_entities.iter())
        .enumerate()
    {
        let stored_handle = &installed.render_meshes[index];
        let actual_component = world
            .get::<bevy::prelude::Mesh3d>(*child_entity)
            .expect("C48 child must carry the actual Mesh3d handle");
        assert_eq!(actual_component.0.id(), stored_handle.id());
        let actual_mesh = mesh_assets
            .get(stored_handle)
            .expect("C48 installed mesh handle must resolve to Assets<Mesh>");
        assert_eq!(
            actual_mesh.attribute(Mesh::ATTRIBUTE_POSITION),
            expected_mesh.attribute(Mesh::ATTRIBUTE_POSITION),
            "{model_key} installed positions must equal worker output"
        );
        assert_eq!(
            actual_mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
            expected_mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
            "{model_key} installed normals must equal worker output"
        );
        assert_eq!(
            actual_mesh.attribute(Mesh::ATTRIBUTE_UV_0),
            expected_mesh.attribute(Mesh::ATTRIBUTE_UV_0),
            "{model_key} installed UV0 must equal worker output"
        );
        assert_eq!(
            actual_mesh.attribute(Mesh::ATTRIBUTE_TANGENT),
            expected_mesh.attribute(Mesh::ATTRIBUTE_TANGENT),
            "{model_key} installed tangents must equal worker output"
        );
        assert_eq!(
            actual_mesh.indices(),
            expected_mesh.indices(),
            "{model_key}"
        );
        assert_eq!(actual_mesh.count_vertices(), expected_mesh.count_vertices());
        installed_vertices += actual_mesh.count_vertices();

        let material_component = world
            .get::<bevy::pbr::MeshMaterial3d<bevy::pbr::StandardMaterial>>(*child_entity)
            .expect("C48 child must carry the actual StandardMaterial handle");
        let owner_key = worker_fixture
            .model_to_owner_pbr
            .get(model_key)
            .expect("C48 model key must retain its source owner material mapping");
        let expected_material = materials
            .materials
            .get(owner_key)
            .expect("C48 owner PBR handle must be installed");
        assert_eq!(material_component.0.id(), expected_material.id());
        assert_eq!(
            world
                .get::<bevy::prelude::ChildOf>(*child_entity)
                .unwrap()
                .parent(),
            root_entity
        );
        assert_eq!(
            *world
                .get::<bevy::prelude::Visibility>(*child_entity)
                .unwrap(),
            bevy::prelude::Visibility::Inherited
        );
        assert_eq!(
            *world
                .get::<bevy::prelude::Transform>(*child_entity)
                .unwrap(),
            bevy::prelude::Transform::default()
        );
    }
    assert_eq!(
        installed_vertices, result_vertices,
        "C48 install helper vertex accounting must match installed buffers"
    );

    let product_registry = world.resource::<super::VoxelChunkProductRegistry>();
    match product_registry
        .status_for(terrain_coord, source_chunk)
        .expect("C48 source-chunk product status must be retained")
    {
        super::VoxelChunkProductStatus::Current { identity } => {
            assert_eq!(identity, &expected_identity);
        }
        other => panic!("C48 source-chunk product must be Current, got {other:?}"),
    }

    assert!(
        !production_config.blocks.blocks.contains_key("wet_sponge"),
        "C48 in-memory Wet Sponge PBR fixture must not change production RuntimeConfig"
    );
    for id in candidate_ids {
        let block_id = NamespacedId::parse(id).unwrap();
        assert!(
            canonical.registry.definition(&block_id).is_none(),
            "C48 must not mutate the canonical registry for {id}"
        );
        let entry = canonical
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == id)
            .unwrap();
        assert_eq!(entry.status, MappingStatus::Unresolved, "{id}");
        assert!(entry.definition.is_none(), "{id}");
        assert!(entry.material_handle.is_none(), "{id}");
        assert!(entry.collision_shape_id.is_none(), "{id}");
    }
}


/// Full-catalogue render-only integration: source geometry is permitted for an unresolved
/// canonical identity, preferring exact owner PBR bindings and using the Dirt sentinel only
/// when no exact mapping exists. Adjacent Oak Logs prove source cullface hints do not become
/// target occlusion rules.
#[test]
fn minecraft_model_unresolved_source_lane_uses_dirt_only_for_unmapped_owner_textures() {
    let config = runtime_config();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let catalogue_source =
        fs::read_to_string(config.paths.data_dir.join("voxel_block_catalogue.json"))
            .expect("canonical block catalogue must exist");
    let catalogue = load_placeable_block_catalogue(
        &catalogue_source,
        CatalogueLoadContext {
            project_root: config.paths.project_root.clone(),
            data_root: config.paths.data_dir.clone(),
            project_materials: &config.blocks,
            assets_root: &config.paths.assets_dir,
        },
    )
    .expect("generic placement catalogue must load without changing source status");
    let library = MinecraftBlockModelLibrary::load_implementation_manifest(
        &root.join("target/voxel-catalogue-reference/voxel_block_implementation_manifest.json"),
    )
    .expect("the CI workflow must generate the exact pinned 1.19.2 model closure manifest");
    let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library)
        .expect("all 995 canonical identities must have explicit source-geometry descriptors");

    let oak_log = NamespacedId::parse("minecraft:oak_log").unwrap();
    let descriptor = adapter
        .descriptor(&oak_log)
        .expect("Oak Log must have a canonical source descriptor");
    assert_eq!(descriptor.mapping_status, MappingStatus::Unresolved);
    assert!(descriptor.source_render_geometry_ready());
    assert!(descriptor.resource_path.is_some());
    assert!(descriptor.blockstate_sha256.is_some());
    assert!(catalogue.registry.definition(&oak_log).is_some());

    let bounds = DimensionBounds::new(-64, 320).expect("valid Minecraft dimension bounds");
    let mut chunks = (0..8)
        .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
        .collect::<Vec<_>>();
    let positions = [
        BlockPosition { x: 1, y: 32, z: 1 },
        BlockPosition { x: 2, y: 32, z: 1 },
    ];
    for position in positions {
        chunks[0]
            .set_block_state_registered(
                position,
                BlockStateKey::simple("minecraft:oak_log").unwrap(),
                &catalogue.registry,
            )
            .expect("generic placeability must remain functional for unresolved Oak Log");
    }
    let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks)
        .expect("the source-chunk region must be valid");
    let shape_table = CollisionShapeTable::from_registry(&catalogue.registry)
        .expect("the placeable registry shape table must remain internally consistent");
    let owner = VoxelWorldOwner::new_with_edit_ledger_revision(
        "c95-unresolved-source-model-render",
        1,
        region.clone(),
        catalogue.registry.clone(),
        shape_table,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
        0,
    )
    .expect("the disposable owner must publish one coherent epoch");
    let epoch = owner.read_epoch().expect("the owner epoch must be readable");
    let revision = voxel_product_owner_revision(epoch.as_ref(), DVec3::ZERO)
        .expect("render products must bind to the captured owner epoch");

    let owner_material_calls = std::cell::Cell::new(0usize);
    let generic_material_calls = std::cell::Cell::new(0usize);
    let output = build_voxel_region_products_with_source_models(
        &region,
        &catalogue.registry,
        DVec3::ZERO,
        None,
        false,
        &revision,
        None,
        &library,
        &adapter,
        |_texture_id| {
            owner_material_calls.set(owner_material_calls.get() + 1);
            Ok(None)
        },
        |_state, _face, maps| {
            assert_eq!(
                maps.albedo.as_deref(),
                Some("builtin://unresolved-voxel-block"),
                "every source batch must use the existing generic placement sentinel"
            );
            assert!(maps.normal.is_none());
            assert!(maps.specular.is_none());
            generic_material_calls.set(generic_material_calls.get() + 1);
            Ok("dirt".to_owned())
        },
    )
    .expect("the production revision-aware VoxelTerrain mesher must emit the render-only model");

    assert_eq!(owner_material_calls.get(), 2, "each distinct source texture must be checked for an exact owner binding");
    assert_eq!(generic_material_calls.get(), 2, "only explicit no-mapping results may use the Dirt sentinel");
    assert_eq!(output.block_count, 2);
    assert_eq!(output.visible_face_count, 12, "both adjacent cubes retain all six source faces");
    assert!(output.collider_shapes.is_empty());
    assert_eq!(output.meshes.len(), 1, "all model batches reuse one existing Dirt material key");
    assert_eq!(output.meshes[0].0, [0, 0]);
    assert_eq!(output.meshes[0].1, "dirt");
    let Some(VertexAttributeValues::Float32x3(vertices)) =
        output.meshes[0].2.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("the source geometry mesh must contain Float32x3 positions");
    };
    assert_eq!(vertices.len(), 48, "12 source quads must remain unculled by neighbor hints");

    let exact_owner_calls = std::cell::Cell::new(0usize);
    let exact_generic_calls = std::cell::Cell::new(0usize);
    let exact_output = build_voxel_region_products_with_source_models(
        &region,
        &catalogue.registry,
        DVec3::ZERO,
        None,
        false,
        &revision,
        None,
        &library,
        &adapter,
        |texture_id| {
            exact_owner_calls.set(exact_owner_calls.get() + 1);
            Ok(Some(format!("owner::{}", texture_id)))
        },
        |_state, _face, _maps| {
            exact_generic_calls.set(exact_generic_calls.get() + 1);
            Err("exact owner bindings must bypass the generic Dirt fallback".to_owned())
        },
    )
    .expect("exact owner material mappings must feed the existing mesh material-key pipeline");
    assert!(exact_owner_calls.get() >= 1);
    assert_eq!(exact_generic_calls.get(), 0);
    assert!(!exact_output.meshes.is_empty());
    assert!(
        exact_output.meshes.iter().all(|(_, key, _)| key.starts_with("owner::")),
        "every source material batch must use its exact owner material key"
    );

    let ambiguous_calls = std::cell::Cell::new(0usize);
    let ambiguous = match build_voxel_region_products_with_source_models(
        &region,
        &catalogue.registry,
        DVec3::ZERO,
        None,
        false,
        &revision,
        None,
        &library,
        &adapter,
        |_texture_id| {
            ambiguous_calls.set(ambiguous_calls.get() + 1);
            Err("ambiguous owner PBR bindings".to_owned())
        },
        |_state, _face, _maps| {
            panic!("ambiguous owner mappings must not fall back to Dirt")
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("ambiguous owner PBR bindings must fail closed"),
    };
    assert!(ambiguous.contains("ambiguous owner PBR bindings"));
    assert!(ambiguous_calls.get() >= 1);
}




/// C79 acceptance: the populated strict preview loader and revision-aware production
/// mesher must resolve all three approved render-only identities through exact owner PBR
/// mappings. Supplemental candidate descriptors may remain on Unresolved rows, but they
/// must not register canonical runtime definitions.
#[test]
fn minecraft_model_c79_strict_three_entry_preview_loads_and_resolves_production_mesh_materials() {
    let config = runtime_config();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let strict_catalogue = load_canonical_catalogue(&config);
    let previews = crate::voxel::load_voxel_render_previews(
        &root,
        &config.paths.data_dir,
        &config.paths.assets_dir,
        &strict_catalogue,
    )
    .expect("the populated strict preview loader must resolve pinned owner assets");

    let expected_ids = [
        "minecraft:oak_log",
        "minecraft:oak_planks",
        "minecraft:sponge",
    ];
    assert_eq!(previews.len(), 3);
    assert_eq!(
        previews.iter().map(|entry| entry.block_id.as_str()).collect::<Vec<_>>(),
        expected_ids
    );
    assert!(previews.policy.preview_only);
    assert_eq!(
        previews.policy.admission_effect,
        crate::voxel::VoxelRenderPreviewAdmissionEffect::None
    );
    assert!(previews.iter().all(|entry| {
        entry.status == crate::voxel::VoxelRenderPreviewStatus::Unresolved
            && !entry.variants.is_empty()
            && !entry.models.is_empty()
            && entry.models.values().any(|model| !model.elements.is_empty())
    }));
    let wet_sponge = NamespacedId::parse("minecraft:wet_sponge").unwrap();
    assert!(previews.get(&wet_sponge).is_none(), "Wet Sponge must remain excluded");

    let catalogue_source =
        fs::read_to_string(config.paths.data_dir.join("voxel_block_catalogue.json"))
            .expect("canonical voxel catalogue must exist");
    let catalogue = load_placeable_block_catalogue(
        &catalogue_source,
        CatalogueLoadContext {
            project_root: config.paths.project_root.clone(),
            data_root: config.paths.data_dir.clone(),
            project_materials: &config.blocks,
            assets_root: &config.paths.assets_dir,
        },
    )
    .expect("generic placeability must remain available independently of source status");
    let library = MinecraftBlockModelLibrary::load_implementation_manifest(
        &root.join("target/voxel-catalogue-reference/voxel_block_implementation_manifest.json"),
    )
    .expect("the renderer workflow must build the pinned Minecraft 1.19.2 implementation artifact");
    let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library)
        .expect("all 995 canonical identities must retain their source geometry descriptors");

    let mut expected_material_keys = BTreeSet::new();
    for block_id in expected_ids {
        let id = NamespacedId::parse(block_id).expect("canonical preview ID");
        let preview = previews.get(&id).expect("strictly loaded preview entry");

        let canonical = strict_catalogue
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == block_id)
            .expect("strict canonical catalogue identity");
        assert_eq!(canonical.status, MappingStatus::Unresolved, "{block_id}");
        let candidate_definition = canonical
            .definition
            .as_ref()
            .unwrap_or_else(|| panic!("{block_id} must retain its unresolved preview candidate descriptor"));
        assert_eq!(candidate_definition.block_id, id, "{block_id} candidate identity");

        let expected_material_handle = match block_id {
            "minecraft:oak_log" => "oak_log",
            "minecraft:oak_planks" => "oak_planks",
            "minecraft:sponge" => "sponge",
            _ => unreachable!("C79 preview allowlist is fixed"),
        };
        assert_eq!(
            canonical.material_handle.as_deref(),
            Some(expected_material_handle),
            "{block_id} preview candidate owner-material handle"
        );
        assert_eq!(
            canonical.collision_shape_id.as_deref(),
            Some("physics_sandbox:full_cube"),
            "{block_id} preview candidate retains its provisional full-cube descriptor"
        );
        // Admission is defined by the strict registry, not by whether an unresolved
        // candidate row retains preview/material/capability evidence.
        assert!(
            strict_catalogue.registry.definition(&id).is_none(),
            "{block_id} must remain absent from the strict runtime registry"
        );

        let placeable = catalogue
            .ordered_entries
            .iter()
            .find(|entry| entry.block_id == block_id)
            .expect("generic placement catalogue identity");
        assert_eq!(placeable.status, MappingStatus::Unresolved, "{block_id}");
        assert!(
            catalogue.registry.definition(&id).is_some(),
            "{block_id} must remain generically placeable"
        );

        let descriptor = adapter
            .descriptor(&id)
            .expect("canonical source geometry descriptor");
        assert_eq!(descriptor.mapping_status, MappingStatus::Unresolved, "{block_id}");
        assert!(
            descriptor.source_render_geometry_ready(),
            "{block_id} must be render-ready without changing canonical status"
        );

        for model in preview.models.values() {
            for element in &model.elements {
                for face in &element.faces {
                    assert_eq!(
                        face.owner_material_handle,
                        preview.owner_material.material_handle,
                        "{block_id} resolved face owner handle"
                    );
                    let key = match face.owner_face_group.as_deref() {
                        Some(group) => format!("{}::{group}", preview.owner_material.material_handle),
                        None => preview.owner_material.material_handle.clone(),
                    };
                    expected_material_keys.insert(key);
                }
            }
        }
    }

    assert_eq!(
        expected_material_keys,
        BTreeSet::from([
            "oak_log::side".to_owned(),
            "oak_log::top".to_owned(),
            "oak_planks".to_owned(),
            "sponge".to_owned(),
        ])
    );

    let bounds = DimensionBounds::new(-64, 320).expect("valid Minecraft dimension bounds");
    let mut chunks = (0..8)
        .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
        .collect::<Vec<_>>();
    for (block_id, x) in [
        ("minecraft:oak_log", 1_i64),
        ("minecraft:oak_planks", 4_i64),
        ("minecraft:sponge", 7_i64),
    ] {
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x, y: 32, z: 1 },
                BlockStateKey::simple(block_id).expect("default generic placement state"),
                &catalogue.registry,
            )
            .unwrap_or_else(|error| panic!("{block_id} must remain generically placeable: {error}"));
    }
    let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks)
        .expect("C79 8x8 source region must be valid");
    let shape_table = CollisionShapeTable::from_registry(&catalogue.registry)
        .expect("C79 generic placement collision table must remain coherent");
    let owner = VoxelWorldOwner::new_with_edit_ledger_revision(
        "c79-three-preview-production-mesh",
        1,
        region.clone(),
        catalogue.registry.clone(),
        shape_table,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
        0,
    )
    .expect("C79 disposable source owner must publish one coherent epoch");
    let epoch = owner.read_epoch().expect("C79 owner epoch must be readable");
    let source_models = super::SourceModelBuildAssets {
        library: std::sync::Arc::new(library),
        adapter: std::sync::Arc::new(adapter),
    };
    // Exercise the exact production terrain builder: it wires the strict owner-PBR resolver,
    // the existing generic Dirt fallback, and the separate canonical collider builders.
    let output = super::build_voxel_region_output(
        &region,
        &catalogue.registry,
        &config,
        epoch.as_ref(),
        DVec3::ZERO,
        Some([0, 0]),
        None,
        Some(&source_models),
    )
    .expect("C79 production terrain builder must resolve exact owner PBR mappings without Dirt fallback");

    assert_eq!(output.block_count, 3);
    assert_eq!(output.visible_face_count, 18);
    let source_chunk = output
        .chunks
        .get(&[0, 0])
        .expect("the loaded production source chunk must return render products");
    assert_eq!(source_chunk.block_count, 3);
    assert_eq!(source_chunk.visible_face_count, 18);

    let actual_material_keys: BTreeSet<String> = source_chunk
        .render_meshes
        .iter()
        .map(|(material_key, _)| material_key.clone())
        .collect();
    assert_eq!(actual_material_keys, expected_material_keys);
    assert_eq!(source_chunk.render_meshes.len(), expected_material_keys.len());
    assert!(
        !actual_material_keys.contains("dirt"),
        "the real production resolver must not fall back to Dirt for exact owner mappings"
    );

    for key in &actual_material_keys {
        let is_existing_owner_handle = match key.split_once("::") {
            Some((material, face)) => config
                .blocks
                .blocks
                .get(material)
                .is_some_and(|definition| definition.textures.face_variants.contains_key(face)),
            None => config.blocks.blocks.contains_key(key),
        };
        assert!(
            is_existing_owner_handle,
            "production mesh key '{key}' must reuse an existing configured owner material/face handle"
        );
    }
}

fn pinned_source_model_fixture() -> (LoadedBlockCatalogue, MinecraftBlockModelLibrary) {
    let config = runtime_config();
    let catalogue = load_canonical_catalogue(&config);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let library = MinecraftBlockModelLibrary::load_implementation_manifest(
        &root.join("target/voxel-catalogue-reference/voxel_block_implementation_manifest.json"),
    )
    .expect("the CI workflow must generate the exact pinned Minecraft 1.19.2 model manifest");
    (catalogue, library)
}

#[test]
fn minecraft_model_source_geometry_describes_all_995_rows_and_preserves_the_911_84_partition() {
    let (catalogue, library) = pinned_source_model_fixture();
    assert_eq!(library.blockstate_count(), MINECRAFT_1_19_2_BLOCKSTATE_COUNT);
    assert_eq!(library.model_count(), MINECRAFT_1_19_2_MODEL_COUNT);
    assert_eq!(library.texture_count(), MINECRAFT_1_19_2_TEXTURE_COUNT);

    let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library)
        .expect("every canonical catalogue identity must receive an explicit source disposition");
    let coverage = adapter.coverage();
    assert_eq!(coverage.described_identities, 995);
    assert_eq!(coverage.indexed_identities, 911);
    assert_eq!(coverage.outside_model_index, 84);
    assert_eq!(coverage.indexed_identities + coverage.outside_model_index, 995);
    assert_eq!(coverage.complete_model_closures, 911);
    assert_eq!(coverage.incomplete_model_closures, 0);
    assert_eq!(coverage.render_ready_identities, 782);
    assert_eq!(coverage.render_warning_identities, 46);
    assert_eq!(coverage.render_blocked_identities, 213);
    assert_eq!(adapter.descriptors().count(), 995);
    assert_eq!(adapter.outside_model_index().len(), 84);
    assert!(coverage.render_blocked_identities >= 84);

    let mut unresolved = 0usize;
    let mut incompatible = 0usize;
    let mut unsupported = 0usize;
    let mut available = 0usize;
    let mut local_only = 0usize;
    let mut warning_identities = 0usize;
    let mut shade_false_blocked = 0usize;
    let mut tint_index_blocked = 0usize;
    for entry in &catalogue.ordered_entries {
        match entry.status {
            MappingStatus::Unresolved => unresolved += 1,
            MappingStatus::Incompatible => incompatible += 1,
            MappingStatus::Unsupported => unsupported += 1,
            MappingStatus::Available => available += 1,
            MappingStatus::LocalOnly => local_only += 1,
        }
        let block_id = NamespacedId::parse(&entry.block_id).unwrap();
        let descriptor = adapter
            .descriptor(&block_id)
            .expect("all canonical identities must have one descriptor");
        assert_eq!(descriptor.mapping_status, entry.status, "{}", entry.block_id);
        assert_eq!(descriptor.canonical_source, entry.canonical_source, "{}", entry.block_id);
        if descriptor.model_indexed {
            assert!(descriptor.blockstate_sha256.as_ref().is_some_and(|sha| sha.len() == 64));
            assert!(descriptor.resource_path.as_deref().is_some_and(|path| {
                path.starts_with("assets/") && path.ends_with(".json")
            }));
        } else {
            assert!(!descriptor.closure_complete, "{}", entry.block_id);
            assert!(descriptor.blockstate_sha256.is_none(), "{}", entry.block_id);
            assert!(descriptor.resource_path.is_none(), "{}", entry.block_id);
            assert!(!descriptor.blockers.is_empty(), "{}", entry.block_id);
            assert!(!descriptor.render_blockers.is_empty(), "{}", entry.block_id);
        }
        if !descriptor.render_warnings.is_empty() {
            warning_identities += 1;
            assert!(descriptor.source_render_geometry_ready(), "{}", entry.block_id);
            assert!(descriptor.render_blockers.is_empty(), "{}", entry.block_id);
        }
        if descriptor
            .render_blockers
            .iter()
            .any(|value| value.contains("element.shade_false"))
        {
            shade_false_blocked += 1;
        }
        if descriptor
            .render_blockers
            .iter()
            .any(|value| value.contains("face.tintindex"))
        {
            tint_index_blocked += 1;
        }
        if !descriptor.render_blockers.is_empty() {
            assert!(!descriptor.source_render_geometry_ready(), "{}", entry.block_id);
        }
    }
    assert_eq!(unresolved, 991);
    assert_eq!(incompatible, 3);
    assert_eq!(unsupported, 1);
    assert_eq!(available, 0);
    assert_eq!(local_only, 0);
    assert_eq!(warning_identities, 46);
    assert_eq!(shade_false_blocked, 113);
    assert_eq!(tint_index_blocked, 28);
}

#[test]
fn minecraft_model_source_geometry_resolves_the_render_ready_unresolved_default_state_cohort() {
    let (catalogue, library) = pinned_source_model_fixture();
    let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library)
        .expect("canonical source-geometry descriptors must reconcile");
    let position = BlockPosition { x: 7, y: 64, z: 11 };
    let mut resolved_ids = 0usize;
    let mut total_quads = 0usize;

    for (block_id, descriptor) in adapter.descriptors() {
        if descriptor.mapping_status != MappingStatus::Unresolved
            || !descriptor.source_render_geometry_ready()
        {
            continue;
        }
        let state = BlockStateKey::simple(&block_id.to_string()).unwrap();
        let resolved = adapter
            .resolve_source_geometry(&state, position, &library)
            .unwrap_or_else(|error| panic!("{block_id} default-state geometry failed: {error}"));
        total_quads += resolved
            .iter()
            .flat_map(|model| &model.material_batches)
            .map(|batch| batch.quads.len())
            .sum::<usize>();
        resolved_ids += 1;
    }

    assert_eq!(resolved_ids, 782, "all and only the supported source cohort must resolve");
    assert!(total_quads > 0, "render-ready source geometry emitted no quads");
}



/// A model's __comment/name metadata must not mask pinned geometry or route the block to
/// generic cube fallback. This exercises the revision-aware production VoxelTerrain mesher.
#[test]
fn minecraft_model_metadata_only_acacia_fence_reaches_production_source_mesher() {
    let config = runtime_config();
    let catalogue_source =
        fs::read_to_string(config.paths.data_dir.join("voxel_block_catalogue.json"))
            .expect("the canonical voxel catalogue must exist");
    let catalogue = load_placeable_block_catalogue(
        &catalogue_source,
        CatalogueLoadContext {
            project_root: config.paths.project_root.clone(),
            data_root: config.paths.data_dir.clone(),
            project_materials: &config.blocks,
            assets_root: &config.paths.assets_dir,
        },
    )
    .expect("generic placement must remain available for unresolved source identities");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let library = MinecraftBlockModelLibrary::load_implementation_manifest(
        &root.join("target/voxel-catalogue-reference/voxel_block_implementation_manifest.json"),
    )
    .expect("the exact pinned Minecraft 1.19.2 manifest must be generated by CI");
    let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library)
        .expect("all canonical source geometry dispositions must reconcile");

    let fence_id = NamespacedId::parse("minecraft:acacia_fence").unwrap();
    let descriptor = adapter
        .descriptor(&fence_id)
        .expect("Acacia Fence must retain an identity-specific source descriptor");
    assert_eq!(descriptor.mapping_status, MappingStatus::Unresolved);
    assert!(descriptor.source_render_geometry_ready());
    assert!(descriptor.render_blockers.is_empty());
    assert!(
        descriptor
            .render_warnings
            .iter()
            .any(|warning| warning.contains("element.__comment")),
        "the source metadata warning must stay visible on Acacia Fence"
    );

    let bounds = DimensionBounds::new(-64, 320).expect("valid Minecraft dimension bounds");
    let mut chunks = (0..8)
        .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
        .collect::<Vec<_>>();
    let position = BlockPosition { x: 4, y: 64, z: 4 };
    chunks[0]
        .set_block_state_registered(
            position,
            BlockStateKey::simple("minecraft:acacia_fence").unwrap(),
            &catalogue.registry,
        )
        .expect("unresolved identities remain generically placeable");
    let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks)
        .expect("8x8 source-chunk region must be valid");
    let shape_table = CollisionShapeTable::from_registry(&catalogue.registry)
        .expect("the generic placement registry has a valid shape table");
    let owner = VoxelWorldOwner::new_with_edit_ledger_revision(
        "c109-acacia-fence-source-render",
        1,
        region.clone(),
        catalogue.registry.clone(),
        shape_table,
        BTreeSet::new(),
        BlockPosition { x: 0, y: 0, z: 0 },
        0,
    )
    .expect("disposable owner epoch");
    let epoch = owner.read_epoch().expect("the owner epoch must be readable");
    let revision = voxel_product_owner_revision(epoch.as_ref(), DVec3::ZERO)
        .expect("mesh products must bind to the captured owner revision");

    let owner_lookups = std::cell::Cell::new(0usize);
    let dirt_fallbacks = std::cell::Cell::new(0usize);
    let output = build_voxel_region_products_with_source_models(
        &region,
        &catalogue.registry,
        DVec3::ZERO,
        None,
        false,
        &revision,
        None,
        &library,
        &adapter,
        |_texture_id| {
            owner_lookups.set(owner_lookups.get() + 1);
            Ok(None)
        },
        |_state, _face, maps| {
            assert_eq!(
                maps.albedo.as_deref(),
                Some("builtin://unresolved-voxel-block"),
                "only the existing unresolved sentinel may feed the Dirt fallback"
            );
            assert!(maps.normal.is_none());
            assert!(maps.specular.is_none());
            dirt_fallbacks.set(dirt_fallbacks.get() + 1);
            Ok("dirt".to_owned())
        },
    )
    .expect("metadata-only vanilla geometry must reach the production mesher");

    assert_eq!(output.block_count, 1);
    assert!(output.visible_face_count > 0);
    assert!(!output.meshes.is_empty());
    assert!(owner_lookups.get() > 0, "source textures must use the existing owner lookup");
    assert!(dirt_fallbacks.get() > 0, "only explicit no-owner results may use Dirt");
    assert!(output.meshes.iter().all(|(_, material, _)| material == "dirt"));
    assert!(output.collider_shapes.is_empty());
}
