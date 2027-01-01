//! Standalone, source-pinned block render previews.
//!
//! This module is a read-only visual data plane. It deliberately does not add fields to
//! CatalogueEntry, create BlockStateDefinitions, populate gameplay capabilities, register
//! behavior, or change canonical mapping status. A preview is keyed by one exact canonical
//! Unresolved identity and may be consumed only by preview/editor/offscreen tooling.
//!
//! The manifest is data/voxel_block_render_previews.json (schema version 1). It declares:
//! - a target pin tuple and a preview-only policy with admission_effect "none";
//! - exact identity-bound entries with Unresolved status, canonical source/class evidence,
//!   a visual render class, a blockstate BLAKE3 pin, exact variants/transforms, the complete
//!   per-profile model parent closure, and one owner material handle;
//! - owner maps keyed by the source albedo texture ID, optional face group (for example
//!   Oak Log side/top), explicit albedo/normal/specular role, safe asset path, and BLAKE3.
//!
//! The model/blockstate parsers and the complete four-block source allowlist already exist in
//! MinecraftBlockStateAssetCatalog and MinecraftModelSet. This module reuses them. It does not
//! guess a source dependency, synthesize an owner map, or read vanilla textures as owner art.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue};

use super::{
    BlockBehaviorRegistry, BlockStateRegistry, CatalogueEntry, CollisionShapeTable,
    LoadedBlockCatalogue, MappingStatus, MinecraftBlockStateAssetCatalog,
    MinecraftElementRotationAxis, MinecraftModelFace, MinecraftModelSet,
    MinecraftResourcePackStack, NamespacedId, ResolvedMinecraftBlockModel,
    SourceBehaviorClassification, SourceBlockStateDefinition, TextureReferenceResolution,
    parse_minecraft_resource_identifier,
};
use super::catalogue::{
    SOURCE_ARCHIVE_SHA256, TARGET_CLIENT_SHA1, TARGET_CLIENT_SHA256,
    TARGET_MINECRAFT_VERSION, TARGET_PRISMARINE_SHA256,
};

pub const VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION: u32 = 1;
pub const VOXEL_RENDER_PREVIEW_CATALOGUE_RELATIVE_PATH: &str =
    "voxel_block_render_previews.json";

const SOURCE_PIN_MANIFEST_RELATIVE_PATH: &str = "voxel_blockstate_sources.json";
const PROJECT_MATERIALS_RELATIVE_PATH: &str = "blocks.json";
const MAX_PREVIEW_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SOURCE_PIN_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_PROJECT_MATERIALS_BYTES: u64 = 4 * 1024 * 1024;
const MAX_OWNER_MAP_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PREVIEW_ENTRIES: usize = 3;
const MAX_PREVIEW_VARIANTS: usize = 256;
const MAX_PREVIEW_MODEL_RESOURCES: usize = 10;
const MAX_PREVIEW_OWNER_MAPS: usize = 15;
const MAX_PREVIEW_MODEL_ELEMENTS: usize = 512;

const SOURCE_BLOCK_IDS: [&str; 4] = [
    "minecraft:oak_log",
    "minecraft:oak_planks",
    "minecraft:sponge",
    "minecraft:wet_sponge",
];
const OWNER_VISUALLY_APPROVED_BLOCK_IDS: [&str; 3] = [
    "minecraft:oak_log",
    "minecraft:oak_planks",
    "minecraft:sponge",
];
const SOURCE_MODEL_IDS: [&str; 10] = [
    "minecraft:block/block",
    "minecraft:block/cube",
    "minecraft:block/cube_all",
    "minecraft:block/cube_column",
    "minecraft:block/cube_column_horizontal",
    "minecraft:block/oak_log",
    "minecraft:block/oak_log_horizontal",
    "minecraft:block/oak_planks",
    "minecraft:block/sponge",
    "minecraft:block/wet_sponge",
];
const SOURCE_OWNER_MAP_PATHS: [&str; 15] = [
    "textures/block/oak_log.png",
    "textures/block/oak_log_n.png",
    "textures/block/oak_log_s.png",
    "textures/block/oak_log_top.png",
    "textures/block/oak_log_top_n.png",
    "textures/block/oak_log_top_s.png",
    "textures/block/oak_planks.png",
    "textures/block/oak_planks_n.png",
    "textures/block/oak_planks_s.png",
    "textures/block/sponge.png",
    "textures/block/sponge_n.png",
    "textures/block/sponge_s.png",
    "textures/block/wet_sponge.png",
    "textures/block/wet_sponge_n.png",
    "textures/block/wet_sponge_s.png",
];

/// An owner texture binding that is available only to the render-preview data plane.
/// This is intentionally not a CatalogueEntry or BlockStateRegistry material binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreviewOwnerTextureBinding {
    texture_resource_id: &'static str,
    face_group: Option<&'static str>,
    role: VoxelRenderPreviewTextureRole,
    asset_path: &'static str,
}

#[derive(Clone, Copy, Debug)]
struct PreviewOwnerMaterialBinding {
    block_id: &'static str,
    material_handle: &'static str,
    maps: &'static [PreviewOwnerTextureBinding],
}

const OAK_LOG_PREVIEW_OWNER_MAPS: &[PreviewOwnerTextureBinding] = &[
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_log",
        face_group: Some("side"),
        role: VoxelRenderPreviewTextureRole::Albedo,
        asset_path: "textures/block/oak_log.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_log",
        face_group: Some("side"),
        role: VoxelRenderPreviewTextureRole::Normal,
        asset_path: "textures/block/oak_log_n.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_log",
        face_group: Some("side"),
        role: VoxelRenderPreviewTextureRole::Specular,
        asset_path: "textures/block/oak_log_s.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_log_top",
        face_group: Some("top"),
        role: VoxelRenderPreviewTextureRole::Albedo,
        asset_path: "textures/block/oak_log_top.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_log_top",
        face_group: Some("top"),
        role: VoxelRenderPreviewTextureRole::Normal,
        asset_path: "textures/block/oak_log_top_n.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_log_top",
        face_group: Some("top"),
        role: VoxelRenderPreviewTextureRole::Specular,
        asset_path: "textures/block/oak_log_top_s.png",
    },
];

const OAK_PLANKS_PREVIEW_OWNER_MAPS: &[PreviewOwnerTextureBinding] = &[
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_planks",
        face_group: None,
        role: VoxelRenderPreviewTextureRole::Albedo,
        asset_path: "textures/block/oak_planks.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_planks",
        face_group: None,
        role: VoxelRenderPreviewTextureRole::Normal,
        asset_path: "textures/block/oak_planks_n.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/oak_planks",
        face_group: None,
        role: VoxelRenderPreviewTextureRole::Specular,
        asset_path: "textures/block/oak_planks_s.png",
    },
];

const SPONGE_PREVIEW_OWNER_MAPS: &[PreviewOwnerTextureBinding] = &[
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/sponge",
        face_group: None,
        role: VoxelRenderPreviewTextureRole::Albedo,
        asset_path: "textures/block/sponge.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/sponge",
        face_group: None,
        role: VoxelRenderPreviewTextureRole::Normal,
        asset_path: "textures/block/sponge_n.png",
    },
    PreviewOwnerTextureBinding {
        texture_resource_id: "minecraft:block/sponge",
        face_group: None,
        role: VoxelRenderPreviewTextureRole::Specular,
        asset_path: "textures/block/sponge_s.png",
    },
];

/// Closed render-preview-only material map. Never consult this from canonical catalogue,
/// registry, or production material registration code.
const PREVIEW_OWNER_MATERIAL_BINDINGS: &[PreviewOwnerMaterialBinding] = &[
    PreviewOwnerMaterialBinding {
        block_id: "minecraft:oak_log",
        material_handle: "oak_log",
        maps: OAK_LOG_PREVIEW_OWNER_MAPS,
    },
    PreviewOwnerMaterialBinding {
        block_id: "minecraft:oak_planks",
        material_handle: "oak_planks",
        maps: OAK_PLANKS_PREVIEW_OWNER_MAPS,
    },
    PreviewOwnerMaterialBinding {
        block_id: "minecraft:sponge",
        material_handle: "sponge",
        maps: SPONGE_PREVIEW_OWNER_MAPS,
    },
];

fn preview_owner_material_binding(
    block_id: &str,
) -> Option<&'static PreviewOwnerMaterialBinding> {
    PREVIEW_OWNER_MATERIAL_BINDINGS
        .iter()
        .find(|binding| binding.block_id == block_id)
}

fn preview_owner_map_matches(
    map: &VoxelRenderPreviewOwnerMap,
    binding: &PreviewOwnerTextureBinding,
) -> bool {
    map.texture_resource_id == binding.texture_resource_id
        && map.face_group.as_deref() == binding.face_group
        && map.role == binding.role
        && map.asset_path == binding.asset_path
}

fn preview_owner_material_matches_canonical(
    profile: &PreviewProfileDocument,
    canonical: &CatalogueEntry,
) -> bool {
    match canonical.material_handle.as_deref() {
        Some(canonical_handle) => {
            canonical_handle == profile.owner_material.material_handle
        }
        None => preview_owner_material_binding(&profile.block_id).is_some_and(|binding| {
            binding.material_handle == profile.owner_material.material_handle
        }),
    }
}


#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewContext {
    Preview,
    Editor,
    Offscreen,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewAdmissionEffect {
    None,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewStatus {
    Unresolved,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewRenderClass {
    Opaque,
    Cutout,
    DoubleSidedCutout,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewTextureRole {
    Albedo,
    Normal,
    Specular,
}

impl VoxelRenderPreviewTextureRole {
    fn config_key(self) -> &'static str {
        match self {
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Specular => "specular",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewFaceDirection {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl From<MinecraftModelFace> for VoxelRenderPreviewFaceDirection {
    fn from(face: MinecraftModelFace) -> Self {
        match face {
            MinecraftModelFace::Down => Self::Down,
            MinecraftModelFace::Up => Self::Up,
            MinecraftModelFace::North => Self::North,
            MinecraftModelFace::South => Self::South,
            MinecraftModelFace::West => Self::West,
            MinecraftModelFace::East => Self::East,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRenderPreviewRotationAxis {
    X,
    Y,
    Z,
}

impl From<MinecraftElementRotationAxis> for VoxelRenderPreviewRotationAxis {
    fn from(axis: MinecraftElementRotationAxis) -> Self {
        match axis {
            MinecraftElementRotationAxis::X => Self::X,
            MinecraftElementRotationAxis::Y => Self::Y,
            MinecraftElementRotationAxis::Z => Self::Z,
        }
    }
}

/// Policy marker. The only representable effect is no runtime admission.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewPolicy {
    pub preview_only: bool,
    pub admission_effect: VoxelRenderPreviewAdmissionEffect,
    /// Must equal [preview, editor, offscreen] in that order, with no duplicates.
    pub contexts: Vec<VoxelRenderPreviewContext>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewTarget {
    pub minecraft_version: String,
    pub client_jar_sha1: String,
    pub client_jar_sha256: String,
    pub prismarine_blocks_sha256: String,
    pub source_archive_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewResource {
    pub resource_id: String,
    pub blake3: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewTransform {
    pub x_rotation_degrees: u16,
    pub y_rotation_degrees: u16,
    pub mirror_u: bool,
    pub uv_lock: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewVariant {
    pub selector: BTreeMap<String, String>,
    pub model_resource_id: String,
    pub weight: u32,
    pub transform: VoxelRenderPreviewTransform,
}

/// Resource digest plus the source model's exact parent edge.
/// parent_resource_id is null only for the oldest model in a chain.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewModelResource {
    pub resource_id: String,
    pub blake3: String,
    pub parent_resource_id: Option<String>,
}

/// A map belongs to one source albedo texture ID and one optional owner face group.
/// Normal/specular bindings never borrow from another texture ID or another block.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewOwnerMap {
    pub texture_resource_id: String,
    pub face_group: Option<String>,
    pub role: VoxelRenderPreviewTextureRole,
    pub asset_path: String,
    pub blake3: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewOwnerMaterial {
    pub material_handle: String,
    pub maps: Vec<VoxelRenderPreviewOwnerMap>,
}

/// One resolved face, including source token/inheritance and exact owner map bindings.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewFace {
    pub direction: VoxelRenderPreviewFaceDirection,
    pub texture_reference: String,
    pub texture_resource_id: String,
    pub texture_variable_chain: Vec<String>,
    pub uv: Option<[f32; 4]>,
    pub rotation_degrees: u16,
    pub cull_face: Option<VoxelRenderPreviewFaceDirection>,
    pub tint_index: Option<i32>,
    pub owner_material_handle: String,
    pub owner_face_group: Option<String>,
    pub owner_maps: Vec<VoxelRenderPreviewOwnerMap>,
}

/// Source coordinates remain in Minecraft's 0..16 model space.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewElement {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub rotation: Option<VoxelRenderPreviewElementRotation>,
    pub shade: bool,
    pub faces: Vec<VoxelRenderPreviewFace>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewElementRotation {
    pub origin: [f32; 3],
    pub axis: VoxelRenderPreviewRotationAxis,
    pub angle_degrees: f32,
    pub rescale: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewModel {
    pub resource_id: String,
    pub blake3: String,
    /// Ordered from the requested child model through its oldest parent, including the child.
    pub parent_chain: Vec<VoxelRenderPreviewModelResource>,
    pub texture_variables: BTreeMap<String, String>,
    pub elements: Vec<VoxelRenderPreviewElement>,
}

/// Render-only data for one exact canonical identity. This type intentionally has no gameplay
/// capabilities, collision/selection/occlusion/support, physical, mining, interaction, light,
/// persistence, tick, placement, or behavior fields.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VoxelRenderPreviewEntry {
    pub block_id: String,
    pub status: VoxelRenderPreviewStatus,
    pub render_class: VoxelRenderPreviewRenderClass,
    pub blockstate: VoxelRenderPreviewResource,
    pub variants: Vec<VoxelRenderPreviewVariant>,
    pub models: BTreeMap<String, VoxelRenderPreviewModel>,
    pub owner_material: VoxelRenderPreviewOwnerMaterial,
}

/// Deterministically ordered, immutable preview catalogue. It has no registry conversion.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct VoxelRenderPreviewCatalogue {
    pub schema_version: u32,
    pub target: VoxelRenderPreviewTarget,
    pub policy: VoxelRenderPreviewPolicy,
    entries: Vec<VoxelRenderPreviewEntry>,
}

impl VoxelRenderPreviewCatalogue {
    pub fn get(&self, block_id: &NamespacedId) -> Option<&VoxelRenderPreviewEntry> {
        let key = block_id.to_string();
        self.entries
            .binary_search_by(|entry| entry.block_id.cmp(&key))
            .ok()
            .map(|index| &self.entries[index])
    }

    pub fn iter(&self) -> impl Iterator<Item = &VoxelRenderPreviewEntry> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewDocument {
    schema_version: u32,
    target: VoxelRenderPreviewTarget,
    policy: VoxelRenderPreviewPolicy,
    entries: Vec<PreviewProfileDocument>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewProfileDocument {
    block_id: String,
    status: VoxelRenderPreviewStatus,
    canonical_source: String,
    source_behavior_classification: SourceBehaviorClassification,
    source_class_name: String,
    render_class: VoxelRenderPreviewRenderClass,
    blockstate: VoxelRenderPreviewResource,
    variants: Vec<VoxelRenderPreviewVariant>,
    model_resources: Vec<VoxelRenderPreviewModelResource>,
    owner_material: VoxelRenderPreviewOwnerMaterial,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourcePinDocument {
    schema_version: u32,
    target: SourcePinTarget,
    blockstates: Vec<SourcePinResource>,
    model_resources: Vec<SourcePinResource>,
    owner_maps: Vec<SourcePinOwnerMap>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourcePinTarget {
    minecraft_version: String,
    client_jar_sha1: String,
    client_jar_sha256: String,
    prismarine_blocks_sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourcePinResource {
    block_id: Option<String>,
    resource_id: String,
    blake3: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourcePinOwnerMap {
    asset_path: String,
    blake3: String,
}

/// Load data/voxel_block_render_previews.json. The project root is canonicalized independently
/// from data/assets overrides. The source-only projection is temporary and never mutates the
/// supplied catalogue or any registry.
///
/// Profiles are currently limited to the owner visually approved Oak Log, Oak Planks and
/// Sponge identities. Wet Sponge remains in the pinned structural source closure but lacks
/// owner visual approval and therefore cannot be emitted as a preview.
pub fn load_voxel_render_previews(
    project_root: &Path,
    data_root: &Path,
    assets_root: &Path,
    catalogue: &LoadedBlockCatalogue,
) -> Result<VoxelRenderPreviewCatalogue, String> {
    let _project_root = canonical_directory(project_root, "project root")?;
    let data_root = canonical_directory(data_root, "preview data root")?;
    let assets_root = canonical_directory(assets_root, "preview assets root")?;

    let manifest_bytes = read_file_under_root(
        &data_root,
        VOXEL_RENDER_PREVIEW_CATALOGUE_RELATIVE_PATH,
        MAX_PREVIEW_MANIFEST_BYTES,
        "voxel render-preview manifest",
    )?;
    reject_lfs_pointer(&manifest_bytes, "voxel render-preview manifest")?;
    let document: PreviewDocument = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("voxel render-preview manifest is invalid: {error}"))?;
    validate_document_header(&document, catalogue)?;

    let canonical_entries = index_canonical_catalogue(catalogue)?;
    if document.entries.len() > MAX_PREVIEW_ENTRIES {
        return Err(format!(
            "render-preview manifest contains {} entries; owner visual approval permits at most {}",
            document.entries.len(),
            MAX_PREVIEW_ENTRIES
        ));
    }

    let mut profiles = BTreeMap::new();
    for profile in document.entries {
        let id = parse_canonical_block_id(&profile.block_id, "preview profile")?;
        if profiles.contains_key(&id) {
            return Err(format!("render-preview manifest repeats profile '{id}'"));
        }
        let canonical = canonical_entries.get(&id).ok_or_else(|| {
            format!("render-preview profile '{id}' is absent from the canonical catalogue")
        })?;
        validate_profile_identity(&profile, canonical, catalogue)?;
        validate_profile_descriptors(&profile)?;
        profiles.insert(id, profile);
    }

    let target = document.target;
    let policy = document.policy;
    if profiles.is_empty() {
        return Ok(VoxelRenderPreviewCatalogue {
            schema_version: VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION,
            target,
            policy,
            entries: Vec::new(),
        });
    }

    let source_pins = load_source_pin_document(&data_root, &target)?;
    let pack_manifest = read_file_under_root(
        &data_root,
        "minecraft_resource_packs.json",
        64 * 1024,
        "Minecraft resource-pack manifest",
    )?;
    reject_lfs_pointer(&pack_manifest, "Minecraft resource-pack manifest")?;
    let resource_stack = super::minecraft_model_assets::load_minecraft_resource_pack_stack(
        &data_root,
        &assets_root,
    )?;
    verify_source_pin_files(&source_pins, &resource_stack)?;

    let source_only_catalogue = make_source_only_catalogue_projection(catalogue)?;
    let source_catalogue =
        MinecraftBlockStateAssetCatalog::load(&data_root, &assets_root, &source_only_catalogue)?;
    let project_materials = load_project_material_descriptors(&data_root)?;

    let mut loaded_entries = Vec::with_capacity(profiles.len());
    for (id, profile) in profiles {
        let source_blockstate = source_catalogue.definition(&id).ok_or_else(|| {
            format!("preview profile '{id}' has no parsed pinned blockstate")
        })?;
        let blockstate_pin = source_pins.blockstates.iter()
            .find(|pin| pin.block_id.as_deref() == Some(profile.block_id.as_str()))
            .ok_or_else(|| format!("preview profile '{id}' has no pinned blockstate resource"))?;
        if profile.blockstate.resource_id != blockstate_pin.resource_id
            || !profile.blockstate.blake3.eq_ignore_ascii_case(&blockstate_pin.blake3)
        {
            return Err(format!(
                "preview profile '{id}' blockstate resource/digest differs from the source pin"
            ));
        }

        verify_profile_variants(&profile, source_blockstate)?;
        validate_owner_material(
            &profile,
            &project_materials,
            &source_pins,
            &source_catalogue,
        )?;

        let owner_albedo_paths = source_catalogue
            .owner_texture_paths()
            .map(|(resource, path)| (resource.clone(), path.to_owned()))
            .collect::<BTreeMap<_, _>>();
        let entry = resolve_profile_models(
            &profile,
            &source_pins,
            &owner_albedo_paths,
            &resource_stack.stack,
        )?;
        loaded_entries.push(entry);
    }

    loaded_entries.sort_by(|left, right| left.block_id.cmp(&right.block_id));
    Ok(VoxelRenderPreviewCatalogue {
        schema_version: VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION,
        target,
        policy,
        entries: loaded_entries,
    })
}

/// Compatibility spelling for consumers that prefer an explicit catalogue-oriented name.
pub fn load_voxel_render_preview_catalogue(
    project_root: &Path,
    data_root: &Path,
    assets_root: &Path,
    catalogue: &LoadedBlockCatalogue,
) -> Result<VoxelRenderPreviewCatalogue, String> {
    load_voxel_render_previews(project_root, data_root, assets_root, catalogue)
}

fn validate_document_header(
    document: &PreviewDocument,
    catalogue: &LoadedBlockCatalogue,
) -> Result<(), String> {
    if document.schema_version != VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION {
        return Err(format!(
            "unsupported render-preview schema_version {}; supported version is {}",
            document.schema_version, VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION
        ));
    }
    for (name, actual, expected) in [
        ("minecraft_version", document.target.minecraft_version.as_str(), TARGET_MINECRAFT_VERSION),
        ("client_jar_sha1", document.target.client_jar_sha1.as_str(), TARGET_CLIENT_SHA1),
        ("client_jar_sha256", document.target.client_jar_sha256.as_str(), TARGET_CLIENT_SHA256),
        ("prismarine_blocks_sha256", document.target.prismarine_blocks_sha256.as_str(), TARGET_PRISMARINE_SHA256),
        ("source_archive_sha256", document.target.source_archive_sha256.as_str(), SOURCE_ARCHIVE_SHA256),
    ] {
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "render-preview target {name} does not match pinned source"
            ));
        }
    }
    if !catalogue.source_archive_sha256.eq_ignore_ascii_case(&document.target.source_archive_sha256) {
        return Err("render-preview source archive digest differs from the loaded canonical catalogue".to_owned());
    }
    validate_preview_policy(&document.policy)
}

fn validate_preview_policy(policy: &VoxelRenderPreviewPolicy) -> Result<(), String> {
    if !policy.preview_only
        || policy.admission_effect != VoxelRenderPreviewAdmissionEffect::None
        || policy.contexts != [
            VoxelRenderPreviewContext::Preview,
            VoxelRenderPreviewContext::Editor,
            VoxelRenderPreviewContext::Offscreen,
        ]
    {
        return Err(
            "render-preview policy must be preview_only, admission_effect none, with exactly preview/editor/offscreen contexts"
                .to_owned(),
        );
    }
    Ok(())
}

fn index_canonical_catalogue<'a>(
    catalogue: &'a LoadedBlockCatalogue,
) -> Result<BTreeMap<NamespacedId, &'a CatalogueEntry>, String> {
    if catalogue.statuses.len() != catalogue.ordered_entries.len() {
        return Err(
            "canonical catalogue status index length differs from ordered identity rows"
                .to_owned(),
        );
    }
    let mut entries = BTreeMap::new();
    for entry in &catalogue.ordered_entries {
        let id = parse_canonical_block_id(&entry.block_id, "canonical catalogue")?;
        if entries.insert(id.clone(), entry).is_some() {
            return Err(format!("canonical catalogue repeats identity '{id}'"));
        }
        if catalogue.statuses.get(&id) != Some(&entry.status) {
            return Err(format!(
                "canonical catalogue status index disagrees with identity '{id}'"
            ));
        }
    }
    for (id, status) in &catalogue.statuses {
        if entries.get(id).is_none_or(|entry| entry.status != *status) {
            return Err(format!(
                "canonical catalogue status index contains unmatched identity '{id}'"
            ));
        }
    }
    Ok(entries)
}

fn validate_profile_identity(
    profile: &PreviewProfileDocument,
    canonical: &CatalogueEntry,
    catalogue: &LoadedBlockCatalogue,
) -> Result<(), String> {
    let id = parse_canonical_block_id(&profile.block_id, "preview profile")?;
    if !OWNER_VISUALLY_APPROVED_BLOCK_IDS.contains(&profile.block_id.as_str()) {
        return Err(format!(
            "preview profile '{id}' has no current owner visual-source approval"
        ));
    }
    if profile.status != VoxelRenderPreviewStatus::Unresolved
        || canonical.status != MappingStatus::Unresolved
    {
        return Err(format!(
            "preview profile '{id}' and canonical mapping must both remain Unresolved"
        ));
    }
    if profile.canonical_source != canonical.canonical_source {
        return Err(format!(
            "preview profile '{id}' canonical_source differs from canonical catalogue evidence"
        ));
    }
    let source_behavior = canonical.source_behavior.as_ref().ok_or_else(|| {
        format!("canonical entry '{id}' has no source behavior evidence")
    })?;
    if !matches!(
        source_behavior.classification,
        SourceBehaviorClassification::Static | SourceBehaviorClassification::Dynamic
    ) || source_behavior.source_class_name.as_deref() != Some(profile.source_class_name.as_str())
        || source_behavior.classification != profile.source_behavior_classification
    {
        return Err(format!(
            "preview profile '{id}' source class/classification differs from canonical source behavior"
        ));
    }
    if profile.source_class_name.trim().is_empty()
        || !preview_owner_material_matches_canonical(profile, canonical)
    {
        return Err(format!(
            "preview profile '{id}' owner material/source class binding differs from canonical catalogue or the exact preview-only owner allowlist"
        ));
    }
    if catalogue.registry.definition(&id).is_some() {
        return Err(format!(
            "preview profile '{id}' unexpectedly has a registered BlockStateDefinition"
        ));
    }
    Ok(())
}

fn validate_profile_descriptors(profile: &PreviewProfileDocument) -> Result<(), String> {
    let id = parse_canonical_block_id(&profile.block_id, "preview profile")?;
    validate_blake3_hex(&profile.blockstate.blake3, "blockstate BLAKE3")?;
    let blockstate_id =
        parse_canonical_resource_id(&profile.blockstate.resource_id, "blockstate resource")?;
    if blockstate_id.to_string() != profile.block_id {
        return Err(format!(
            "preview profile '{id}' blockstate resource ID must equal its canonical block ID"
        ));
    }
    if profile.variants.is_empty() || profile.variants.len() > MAX_PREVIEW_VARIANTS {
        return Err(format!(
            "preview profile '{id}' must contain 1..={MAX_PREVIEW_VARIANTS} variants"
        ));
    }

    let mut selectors = BTreeSet::new();
    for variant in &profile.variants {
        if variant.weight == 0
            || ![0, 90, 180, 270].contains(&variant.transform.x_rotation_degrees)
            || ![0, 90, 180, 270].contains(&variant.transform.y_rotation_degrees)
            || variant.transform.mirror_u
        {
            return Err(format!(
                "preview profile '{id}' contains unsupported transform or zero-weight variant"
            ));
        }
        if !selectors.insert(variant.selector.clone()) {
            return Err(format!(
                "preview profile '{id}' contains duplicate state selectors"
            ));
        }
        if variant.selector.iter().any(|(name, value)| {
            name.trim().is_empty() || value.trim().is_empty()
        }) {
            return Err(format!(
                "preview profile '{id}' contains empty selector property/value"
            ));
        }
        parse_canonical_resource_id(&variant.model_resource_id, "variant model resource")?;
    }

    if profile.model_resources.is_empty()
        || profile.model_resources.len() > MAX_PREVIEW_MODEL_RESOURCES
    {
        return Err(format!(
            "preview profile '{id}' must pin 1..={MAX_PREVIEW_MODEL_RESOURCES} model resources"
        ));
    }
    let mut model_ids = BTreeSet::new();
    for model in &profile.model_resources {
        let model_id = parse_canonical_resource_id(&model.resource_id, "model resource")?;
        validate_blake3_hex(&model.blake3, "model BLAKE3")?;
        if let Some(parent) = &model.parent_resource_id {
            parse_canonical_resource_id(parent, "model parent resource")?;
        }
        if !model_ids.insert(model_id) {
            return Err(format!(
                "preview profile '{id}' repeats a model resource pin"
            ));
        }
    }
    for variant in &profile.variants {
        let variant_model =
            parse_canonical_resource_id(&variant.model_resource_id, "variant model")?;
        if !model_ids.contains(&variant_model) {
            return Err(format!(
                "preview profile '{id}' variant references unpinned model '{variant_model}'"
            ));
        }
    }

    if profile.canonical_source.trim().is_empty()
        || profile.source_class_name.trim().is_empty()
        || profile.owner_material.material_handle.trim().is_empty()
    {
        return Err(format!("preview profile '{id}' contains empty identity metadata"));
    }
    if profile.owner_material.maps.is_empty()
        || profile.owner_material.maps.len() > MAX_PREVIEW_OWNER_MAPS
    {
        return Err(format!(
            "preview profile '{id}' must contain 1..={MAX_PREVIEW_OWNER_MAPS} owner maps"
        ));
    }

    let mut map_keys = BTreeSet::new();
    for map in &profile.owner_material.maps {
        let texture_id =
            parse_canonical_resource_id(&map.texture_resource_id, "owner texture resource")?;
        if texture_id.namespace() != "minecraft" {
            return Err(format!(
                "preview profile '{id}' owner texture '{texture_id}' must use minecraft namespace"
            ));
        }
        validate_asset_relative_path(&map.asset_path)?;
        validate_blake3_hex(&map.blake3, "owner map BLAKE3")?;
        if let Some(group) = &map.face_group
            && (group.trim().is_empty()
                || group.len() > 32
                || !group.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
        {
            return Err(format!(
                "preview profile '{id}' has an invalid owner face group"
            ));
        }
        if !map_keys.insert((texture_id, map.face_group.clone(), map.role)) {
            return Err(format!(
                "preview profile '{id}' repeats an owner texture role binding"
            ));
        }
    }
    if !profile.owner_material.maps.iter().any(|map| {
        map.role == VoxelRenderPreviewTextureRole::Albedo
    }) {
        return Err(format!("preview profile '{id}' has no owner albedo map"));
    }
    Ok(())
}

fn load_source_pin_document(
    data_root: &Path,
    target: &VoxelRenderPreviewTarget,
) -> Result<SourcePinDocument, String> {
    let bytes = read_file_under_root(
        data_root,
        SOURCE_PIN_MANIFEST_RELATIVE_PATH,
        MAX_SOURCE_PIN_MANIFEST_BYTES,
        "source blockstate pin manifest",
    )?;
    reject_lfs_pointer(&bytes, "source blockstate pin manifest")?;
    let document: SourcePinDocument = serde_json::from_slice(&bytes)
        .map_err(|error| format!("source blockstate pin manifest is invalid: {error}"))?;
    validate_source_pin_document(&document, target)?;
    Ok(document)
}

fn validate_source_pin_document(
    document: &SourcePinDocument,
    target: &VoxelRenderPreviewTarget,
) -> Result<(), String> {
    if document.schema_version != 1 {
        return Err(format!(
            "unsupported source blockstate pin manifest schema_version {}",
            document.schema_version
        ));
    }
    for (name, actual, expected) in [
        ("minecraft_version", document.target.minecraft_version.as_str(), target.minecraft_version.as_str()),
        ("client_jar_sha1", document.target.client_jar_sha1.as_str(), target.client_jar_sha1.as_str()),
        ("client_jar_sha256", document.target.client_jar_sha256.as_str(), target.client_jar_sha256.as_str()),
        ("prismarine_blocks_sha256", document.target.prismarine_blocks_sha256.as_str(), target.prismarine_blocks_sha256.as_str()),
    ] {
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "source blockstate pin manifest {name} differs from preview target"
            ));
        }
    }

    let mut block_ids = BTreeSet::new();
    for pin in &document.blockstates {
        let block_id = pin.block_id.as_deref().ok_or_else(|| {
            "source blockstate pin is missing block_id".to_owned()
        })?;
        let canonical_id = parse_canonical_block_id(block_id, "source blockstate pin")?;
        let resource_id =
            parse_canonical_resource_id(&pin.resource_id, "source blockstate resource")?;
        if canonical_id != resource_id || !block_ids.insert(canonical_id) {
            return Err(format!(
                "source blockstate pin '{block_id}' has a duplicate or mismatched resource ID"
            ));
        }
        validate_blake3_hex(&pin.blake3, "source blockstate BLAKE3")?;
    }
    let expected_blocks = SOURCE_BLOCK_IDS
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<BTreeSet<_>>();
    if block_ids.iter().map(ToString::to_string).collect::<BTreeSet<_>>() != expected_blocks {
        return Err("source blockstate pin IDs differ from the four approved source identities".to_owned());
    }

    let mut model_ids = BTreeSet::new();
    for pin in &document.model_resources {
        let model_id = parse_canonical_resource_id(&pin.resource_id, "source model pin")?;
        validate_blake3_hex(&pin.blake3, "source model BLAKE3")?;
        if !model_ids.insert(model_id) {
            return Err(format!(
                "source model pin manifest repeats '{}'",
                pin.resource_id
            ));
        }
    }
    let expected_models = SOURCE_MODEL_IDS
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<BTreeSet<_>>();
    if model_ids.iter().map(ToString::to_string).collect::<BTreeSet<_>>() != expected_models {
        return Err("source model pin IDs differ from the exact ten-model allowlist".to_owned());
    }

    let mut owner_paths = BTreeSet::new();
    for pin in &document.owner_maps {
        validate_asset_relative_path(&pin.asset_path)?;
        validate_blake3_hex(&pin.blake3, "source owner-map BLAKE3")?;
        if !owner_paths.insert(pin.asset_path.as_str()) {
            return Err(format!(
                "source owner-map pins repeat '{}'",
                pin.asset_path
            ));
        }
    }
    let expected_owner_paths = SOURCE_OWNER_MAP_PATHS
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if owner_paths != expected_owner_paths {
        return Err("source owner-map pins differ from the exact fifteen-map allowlist".to_owned());
    }
    Ok(())
}

fn verify_source_pin_files(
    pins: &SourcePinDocument,
    resource_stack: &super::minecraft_model_assets::LoadedMinecraftResourcePackStack,
) -> Result<(), String> {
    for pin in &pins.blockstates {
        let id = parse_canonical_resource_id(&pin.resource_id, "source blockstate")?;
        let path = find_resource_file(
            &resource_stack.roots,
            &id,
            "blockstates",
            "json",
        )?;
        let bytes = read_file_path_bounded(
            &path,
            super::MAX_MINECRAFT_BLOCKSTATE_JSON_BYTES,
            "source blockstate",
        )?;
        reject_lfs_pointer(&bytes, "source blockstate")?;
        verify_blake3_bytes(&bytes, &pin.blake3, &format!("blockstate '{id}'"))?;
    }
    for pin in &pins.model_resources {
        let id = parse_canonical_resource_id(&pin.resource_id, "source model")?;
        let path = find_resource_file(&resource_stack.roots, &id, "models", "json")?;
        let bytes = read_file_path_bounded(
            &path,
            super::MAX_MINECRAFT_MODEL_JSON_BYTES,
            "source model",
        )?;
        reject_lfs_pointer(&bytes, "source model")?;
        verify_blake3_bytes(&bytes, &pin.blake3, &format!("model '{id}'"))?;
    }

    let owner_root = &resource_stack.canonical_assets_root;
    for pin in &pins.owner_maps {
        let path = resolve_safe_file(
            owner_root,
            &pin.asset_path,
            MAX_OWNER_MAP_BYTES,
            "owner texture map",
        )?;
        let bytes = read_file_path_bounded(&path, MAX_OWNER_MAP_BYTES, "owner texture map")?;
        reject_lfs_pointer(&bytes, "owner texture map")?;
        verify_blake3_bytes(&bytes, &pin.blake3, &format!("owner map '{}'", pin.asset_path))?;
    }
    Ok(())
}

fn make_source_only_catalogue_projection(
    catalogue: &LoadedBlockCatalogue,
) -> Result<LoadedBlockCatalogue, String> {
    let mut entries = Vec::with_capacity(catalogue.ordered_entries.len());
    for entry in &catalogue.ordered_entries {
        entries.push(CatalogueEntry {
            block_id: entry.block_id.clone(),
            status: entry.status,
            reason: entry.reason.clone(),
            canonical_source: entry.canonical_source.clone(),
            canonical_evidence: entry.canonical_evidence.clone(),
            material_handle: None,
            collision_shape_id: None,
            definition: None,
            canonical_state: entry.canonical_state.clone(),
            source_pack_override: None,
            source_pack_state: None,
            source_behavior: None,
            target_semantics: None,
            behavior_definition: None,
        });
    }
    let registry = BlockStateRegistry::new();
    let shape_table = CollisionShapeTable::from_registry(&registry)?;
    Ok(LoadedBlockCatalogue {
        catalogue_id: catalogue.catalogue_id.clone(),
        source_archive_sha256: catalogue.source_archive_sha256.clone(),
        registry,
        behavior_registry: BlockBehaviorRegistry::default(),
        shape_table,
        ordered_entries: entries,
        statuses: catalogue.statuses.clone(),
        shape_definitions: BTreeMap::new(),
    })
}

fn verify_profile_variants(
    profile: &PreviewProfileDocument,
    source: &SourceBlockStateDefinition,
) -> Result<(), String> {
    let mut supplied = profile.variants.clone();
    supplied.sort_by(|left, right| {
        left.selector.cmp(&right.selector)
            .then_with(|| left.model_resource_id.cmp(&right.model_resource_id))
            .then_with(|| left.weight.cmp(&right.weight))
    });
    let mut expected = source.variants.iter()
        .map(|variant| VoxelRenderPreviewVariant {
            selector: variant.when.clone(),
            model_resource_id: variant.model_id.to_string(),
            weight: variant.weight,
            transform: VoxelRenderPreviewTransform {
                x_rotation_degrees: variant.transform.x_rotation_degrees,
                y_rotation_degrees: variant.transform.y_rotation_degrees,
                mirror_u: variant.transform.mirror_u,
                uv_lock: variant.transform.uv_lock,
            },
        })
        .collect::<Vec<_>>();
    expected.sort_by(|left, right| {
        left.selector.cmp(&right.selector)
            .then_with(|| left.model_resource_id.cmp(&right.model_resource_id))
            .then_with(|| left.weight.cmp(&right.weight))
    });
    if supplied != expected {
        return Err(format!(
            "preview profile '{}' selectors, model roots, weights or transforms differ from parsed blockstate",
            profile.block_id
        ));
    }
    Ok(())
}

fn validate_owner_material(
    profile: &PreviewProfileDocument,
    materials: &JsonValue,
    pins: &SourcePinDocument,
    source_catalogue: &MinecraftBlockStateAssetCatalog,
) -> Result<(), String> {
    let source_owner_paths = source_catalogue
        .owner_map_paths()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    let source_albedo_paths = source_catalogue
        .owner_texture_paths()
        .map(|(resource, path)| (resource.clone(), path.to_owned()))
        .collect::<BTreeMap<_, _>>();
    validate_owner_material_with_sources(
        profile,
        materials,
        pins,
        &source_owner_paths,
        &source_albedo_paths,
    )
}

fn validate_owner_material_with_sources(
    profile: &PreviewProfileDocument,
    materials: &JsonValue,
    pins: &SourcePinDocument,
    source_owner_paths: &BTreeSet<String>,
    source_albedo_paths: &BTreeMap<NamespacedId, String>,
) -> Result<(), String> {
    let id = &profile.block_id;
    let binding = preview_owner_material_binding(id).ok_or_else(|| {
        format!("preview profile '{id}' has no explicit preview-only owner material binding")
    })?;
    if binding.material_handle != profile.owner_material.material_handle {
        return Err(format!(
            "preview profile '{id}' owner material '{}' differs from its exact preview-only binding '{}'",
            profile.owner_material.material_handle,
            binding.material_handle
        ));
    }
    if profile.owner_material.maps.len() != binding.maps.len()
        || binding.maps.iter().any(|expected| {
            profile.owner_material.maps.iter()
                .filter(|map| preview_owner_map_matches(map, expected))
                .count() != 1
        })
    {
        return Err(format!(
            "preview profile '{id}' owner maps do not equal the exact per-block texture/resource/face-group/role/path binding set"
        ));
    }

    let textures = materials
        .get("blocks")
        .and_then(|blocks| blocks.get(&profile.owner_material.material_handle))
        .and_then(|block| block.get("textures"))
        .and_then(JsonValue::as_object)
        .ok_or_else(|| format!(
            "preview profile '{id}' material '{}' has no project texture object",
            profile.owner_material.material_handle
        ))?;

    let source_pin_maps = pins.owner_maps.iter()
        .map(|pin| (pin.asset_path.as_str(), pin.blake3.as_str()))
        .collect::<BTreeMap<_, _>>();

    let mut seen_roles = BTreeSet::new();
    let mut texture_groups = BTreeSet::new();
    for map in &profile.owner_material.maps {
        let texture_id =
            parse_canonical_resource_id(&map.texture_resource_id, "owner map texture ID")?;
        let source_digest = source_pin_maps.get(map.asset_path.as_str()).ok_or_else(|| {
            format!(
                "preview profile '{id}' owner map '{}' is outside the pinned owner-map set",
                map.asset_path
            )
        })?;
        if !source_owner_paths.contains(&map.asset_path)
            || !(*source_digest).eq_ignore_ascii_case(&map.blake3)
        {
            return Err(format!(
                "preview profile '{id}' owner map '{}' is absent from parsed owner closure or differs from its digest pin",
                map.asset_path
            ));
        }

        let expected_path = material_texture_path(
            textures,
            map.face_group.as_deref(),
            map.role,
        ).ok_or_else(|| format!(
            "preview profile '{id}' material '{}' has no {} map for face group {:?}",
            profile.owner_material.material_handle,
            map.role.config_key(),
            map.face_group
        ))?;
        if expected_path != map.asset_path {
            return Err(format!(
                "preview profile '{id}' map '{}' differs from material '{}' {} binding '{}'",
                map.asset_path,
                profile.owner_material.material_handle,
                map.role.config_key(),
                expected_path
            ));
        }

        if map.role == VoxelRenderPreviewTextureRole::Albedo {
            if source_albedo_paths.get(&texture_id).is_none_or(|path| path != &map.asset_path) {
                return Err(format!(
                    "preview profile '{id}' albedo '{}' is not the exact owner texture for '{texture_id}'",
                    map.asset_path
                ));
            }
        }
        if !seen_roles.insert((
            texture_id.clone(),
            map.face_group.clone(),
            map.role,
        )) {
            return Err(format!(
                "preview profile '{id}' repeats an owner texture role binding"
            ));
        }
        texture_groups.insert((texture_id, map.face_group.clone()));
    }

    for (texture_id, face_group) in texture_groups {
        let roles = profile.owner_material.maps.iter()
            .filter(|map| {
                map.texture_resource_id == texture_id.to_string()
                    && map.face_group == face_group
            })
            .map(|map| map.role)
            .collect::<BTreeSet<_>>();
        if !roles.contains(&VoxelRenderPreviewTextureRole::Albedo) {
            return Err(format!(
                "preview profile '{id}' texture '{texture_id}' group {face_group:?} has no owner albedo"
            ));
        }
        for role in [
            VoxelRenderPreviewTextureRole::Normal,
            VoxelRenderPreviewTextureRole::Specular,
        ] {
            match material_texture_path(textures, face_group.as_deref(), role) {
                Some(_) if !roles.contains(&role) => {
                    return Err(format!(
                        "preview profile '{id}' omits configured {} map for '{texture_id}' group {face_group:?}",
                        role.config_key()
                    ));
                }
                None if roles.contains(&role) => {
                    return Err(format!(
                        "preview profile '{id}' supplies unconfigured {} map for '{texture_id}' group {face_group:?}",
                        role.config_key()
                    ));
                }
                _ => {}
            }
        }
    }

    for map in &profile.owner_material.maps {
        if map.role == VoxelRenderPreviewTextureRole::Normal
            || map.role == VoxelRenderPreviewTextureRole::Specular
        {
            let has_albedo = profile.owner_material.maps.iter().any(|candidate| {
                candidate.texture_resource_id == map.texture_resource_id
                    && candidate.face_group == map.face_group
                    && candidate.role == VoxelRenderPreviewTextureRole::Albedo
            });
            if !has_albedo {
                return Err(format!(
                    "preview profile '{id}' {} map '{}' has no matching albedo binding",
                    map.role.config_key(),
                    map.asset_path
                ));
            }
        }
    }

    if profile.render_class != VoxelRenderPreviewRenderClass::Opaque {
        let cutoff = textures.get("alpha_cutoff").and_then(JsonValue::as_f64);
        if !cutoff.is_some_and(|value| value.is_finite() && value > 0.0 && value <= 1.0) {
            return Err(format!(
                "preview profile '{id}' cutout render class requires an explicit owner alpha_cutoff in (0, 1]"
            ));
        }
    }
    Ok(())
}

fn material_texture_path<'a>(
    textures: &'a JsonMap<String, JsonValue>,
    face_group: Option<&str>,
    role: VoxelRenderPreviewTextureRole,
) -> Option<&'a str> {
    let group = match face_group {
        Some(group) => textures
            .get("face_variants")?
            .get(group)?
            .as_object()?,
        None => textures,
    };
    group.get(role.config_key())?.as_str()
}

fn load_project_material_descriptors(data_root: &Path) -> Result<JsonValue, String> {
    let bytes = read_file_under_root(
        data_root,
        PROJECT_MATERIALS_RELATIVE_PATH,
        MAX_PROJECT_MATERIALS_BYTES,
        "project block material configuration",
    )?;
    reject_lfs_pointer(&bytes, "project block material configuration")?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("project block material configuration is invalid: {error}"))
}

fn resolve_profile_models(
    profile: &PreviewProfileDocument,
    source_pins: &SourcePinDocument,
    source_albedo_paths: &BTreeMap<NamespacedId, String>,
    resource_stack: &MinecraftResourcePackStack,
) -> Result<VoxelRenderPreviewEntry, String> {
    let id = parse_canonical_block_id(&profile.block_id, "preview profile")?;
    let profile_model_pins = profile.model_resources.iter()
        .map(|pin| (pin.resource_id.as_str(), pin))
        .collect::<BTreeMap<_, _>>();
    let source_model_pins = source_pins.model_resources.iter()
        .map(|pin| (pin.resource_id.as_str(), pin))
        .collect::<BTreeMap<_, _>>();

    let owner_maps = profile.owner_material.maps.clone();
    let mut models = BTreeMap::new();
    let mut actual_closure = BTreeSet::new();
    let mut variants = profile.variants.clone();
    variants.sort_by(|left, right| {
        left.selector.cmp(&right.selector)
            .then_with(|| left.model_resource_id.cmp(&right.model_resource_id))
            .then_with(|| left.weight.cmp(&right.weight))
    });

    for variant in &variants {
        let root_id =
            parse_canonical_resource_id(&variant.model_resource_id, "variant model resource")?;
        let model_set = resource_stack.load_model_set(&root_id)?;
        let resolved = model_set.resolve(&root_id)?;
        let mut parent_chain = Vec::with_capacity(resolved.parent_chain.len());
        for dependency in &resolved.parent_chain {
            actual_closure.insert(dependency.clone());
            let dependency_text = dependency.to_string();
            let profile_pin = profile_model_pins.get(dependency_text.as_str()).ok_or_else(|| {
                format!("preview profile '{id}' omits model dependency '{dependency}'")
            })?;
            let source_pin = source_model_pins.get(dependency_text.as_str()).ok_or_else(|| {
                format!("preview model '{dependency}' is outside the pinned source model set")
            })?;
            if !profile_pin.blake3.eq_ignore_ascii_case(&source_pin.blake3) {
                return Err(format!(
                    "preview model '{dependency}' digest differs from its source BLAKE3 pin"
                ));
            }
            let source_model = model_set.get(dependency).ok_or_else(|| {
                format!("parsed model set omitted dependency '{dependency}'")
            })?;
            let actual_parent = source_model.parent.as_deref()
                .map(parse_minecraft_resource_identifier)
                .transpose()?
                .map(|parent| parent.to_string());
            if actual_parent != profile_pin.parent_resource_id {
                return Err(format!(
                    "preview model '{dependency}' parent edge differs from parsed source model"
                ));
            }
            parent_chain.push(VoxelRenderPreviewModelResource {
                resource_id: dependency.to_string(),
                blake3: profile_pin.blake3.clone(),
                parent_resource_id: actual_parent,
            });
        }

        let root_text = root_id.to_string();
        let root_pin = profile_model_pins.get(root_text.as_str()).ok_or_else(|| {
            format!("preview profile '{id}' has no model pin for variant root '{root_id}'")
        })?;
        let model = build_preview_model(
            profile,
            &root_id,
            &resolved,
            root_pin,
            parent_chain,
            &owner_maps,
            source_albedo_paths,
        )?;
        models.entry(root_text).or_insert(model);
    }

    let expected_closure = profile_model_pins.keys()
        .map(|value| value.to_string())
        .collect::<BTreeSet<_>>();
    let actual_closure_text = actual_closure.iter()
        .map(ToString::to_string)
        .collect::<BTreeSet<_>>();
    if expected_closure != actual_closure_text {
        let missing = actual_closure_text
            .difference(&expected_closure)
            .cloned()
            .collect::<Vec<_>>();
        let extra = expected_closure
            .difference(&actual_closure_text)
            .cloned()
            .collect::<Vec<_>>();
        return Err(format!(
            "preview profile '{id}' model closure is not exact (missing [{}], extra [{}])",
            missing.join(", "),
            extra.join(", ")
        ));
    }

    Ok(VoxelRenderPreviewEntry {
        block_id: id.to_string(),
        status: VoxelRenderPreviewStatus::Unresolved,
        render_class: profile.render_class,
        blockstate: profile.blockstate.clone(),
        variants,
        models,
        owner_material: VoxelRenderPreviewOwnerMaterial {
            material_handle: profile.owner_material.material_handle.clone(),
            maps: owner_maps,
        },
    })
}

fn build_preview_model(
    profile: &PreviewProfileDocument,
    root_id: &NamespacedId,
    resolved: &ResolvedMinecraftBlockModel,
    root_pin: &VoxelRenderPreviewModelResource,
    parent_chain: Vec<VoxelRenderPreviewModelResource>,
    owner_maps: &[VoxelRenderPreviewOwnerMap],
    source_albedo_paths: &BTreeMap<NamespacedId, String>,
) -> Result<VoxelRenderPreviewModel, String> {
    if resolved.elements.is_empty() || resolved.elements.len() > MAX_PREVIEW_MODEL_ELEMENTS {
        return Err(format!(
            "preview profile '{}' model '{root_id}' must contain 1..={MAX_PREVIEW_MODEL_ELEMENTS} resolved elements",
            profile.block_id
        ));
    }
    let mut elements = Vec::with_capacity(resolved.elements.len());
    let mut face_count = 0usize;
    for (element_index, element) in resolved.elements.iter().enumerate() {
        let rotation = element.rotation.as_ref().map(|rotation| {
            VoxelRenderPreviewElementRotation {
                origin: rotation.origin,
                axis: rotation.axis.into(),
                angle_degrees: rotation.angle,
                rescale: rotation.rescale,
            }
        });
        let mut faces = Vec::with_capacity(element.faces.len());
        for (face, face_data) in &element.faces {
            if face_data.tint_index.is_some() {
                return Err(format!(
                    "preview profile '{}' model '{root_id}' element {element_index} uses unsupported tintindex",
                    profile.block_id
                ));
            }
            let (texture_resource_id, variable_chain) =
                match resolved.resolve_texture_reference(&face_data.texture) {
                    TextureReferenceResolution::Resolved {
                        texture_path,
                        variable_chain,
                    } => (
                        parse_minecraft_resource_identifier(&texture_path)?,
                        variable_chain,
                    ),
                    TextureReferenceResolution::Unresolved {
                        original_reference,
                        variable_chain,
                        reason,
                    } => {
                        return Err(format!(
                            "preview profile '{}' model '{root_id}' element {element_index} {face:?} texture '{original_reference}' is unresolved through [{}]: {reason:?}",
                            profile.block_id,
                            variable_chain.join(" -> ")
                        ));
                    }
                };
            let albedo_path = source_albedo_paths.get(&texture_resource_id).ok_or_else(|| {
                format!(
                    "preview profile '{}' texture '{texture_resource_id}' has no verified owner albedo path",
                    profile.block_id
                )
            })?;
            let face_group = resolve_face_group(owner_maps, &texture_resource_id)?;
            let maps = owner_maps.iter()
                .filter(|map| {
                    map.texture_resource_id == texture_resource_id.to_string()
                        && map.face_group == face_group
                })
                .cloned()
                .collect::<Vec<_>>();
            if !maps.iter().any(|map| {
                map.role == VoxelRenderPreviewTextureRole::Albedo
                    && map.asset_path == *albedo_path
            }) {
                return Err(format!(
                    "preview profile '{}' model face '{texture_resource_id}' is not bound to its exact owner albedo path",
                    profile.block_id
                ));
            }
            faces.push(VoxelRenderPreviewFace {
                direction: (*face).into(),
                texture_reference: face_data.texture.clone(),
                texture_resource_id: texture_resource_id.to_string(),
                texture_variable_chain: variable_chain,
                uv: face_data.uv,
                rotation_degrees: face_data.rotation,
                cull_face: face_data.cullface.map(Into::into),
                tint_index: face_data.tint_index,
                owner_material_handle: profile.owner_material.material_handle.clone(),
                owner_face_group: face_group,
                owner_maps: maps,
            });
            face_count += 1;
        }
        elements.push(VoxelRenderPreviewElement {
            from: element.from,
            to: element.to,
            rotation,
            shade: element.shade,
            faces,
        });
    }
    if face_count == 0 {
        return Err(format!(
            "preview profile '{}' model '{root_id}' resolves no render faces",
            profile.block_id
        ));
    }

    Ok(VoxelRenderPreviewModel {
        resource_id: root_id.to_string(),
        blake3: root_pin.blake3.clone(),
        parent_chain,
        texture_variables: resolved.texture_variables.clone(),
        elements,
    })
}

fn resolve_face_group(
    owner_maps: &[VoxelRenderPreviewOwnerMap],
    texture_id: &NamespacedId,
) -> Result<Option<String>, String> {
    let groups = owner_maps.iter()
        .filter(|map| {
            map.texture_resource_id == texture_id.to_string()
                && map.role == VoxelRenderPreviewTextureRole::Albedo
        })
        .map(|map| map.face_group.clone())
        .collect::<BTreeSet<_>>();
    if groups.len() != 1 {
        return Err(format!(
            "source texture '{texture_id}' must have exactly one owner albedo face-group binding"
        ));
    }
    Ok(groups.into_iter().next().flatten())
}

fn canonical_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(path)
        .map_err(|error| format!("could not resolve {label} '{}': {error}", path.display()))?;
    if !canonical.is_dir() {
        return Err(format!("{label} '{}' is not a directory", canonical.display()));
    }
    Ok(canonical)
}

fn read_file_under_root(
    root: &Path,
    relative: &str,
    maximum_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    let path = resolve_safe_file(root, relative, maximum_bytes, label)?;
    read_file_path_bounded(&path, maximum_bytes, label)
}

fn resolve_safe_file(
    root: &Path,
    relative: &str,
    maximum_bytes: u64,
    label: &str,
) -> Result<PathBuf, String> {
    validate_asset_relative_path(relative)?;
    let canonical_root = fs::canonicalize(root)
        .map_err(|error| format!("could not canonicalize {label} root '{}': {error}", root.display()))?;
    let mut current = canonical_root.clone();
    for component in Path::new(relative).components() {
        let Component::Normal(part) = component else {
            return Err(format!("unsafe relative path '{relative}'"));
        };
        current.push(part);
        let metadata = fs::symlink_metadata(&current)
            .map_err(|error| format!("{label} '{relative}' is unavailable: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("{label} '{relative}' traverses a symlink"));
        }
        if current == canonical_root.join(relative) && metadata.len() > maximum_bytes {
            return Err(format!(
                "{label} '{relative}' exceeds the {maximum_bytes}-byte limit"
            ));
        }
    }
    let canonical = fs::canonicalize(&current)
        .map_err(|error| format!("could not canonicalize {label} '{relative}': {error}"))?;
    if !canonical.starts_with(&canonical_root) || !canonical.is_file() {
        return Err(format!(
            "{label} '{relative}' is not a contained regular file"
        ));
    }
    Ok(canonical)
}

fn find_resource_file(
    roots: &[super::minecraft_model_assets::ResolvedMinecraftNamespaceRoot],
    id: &NamespacedId,
    directory: &str,
    extension: &str,
) -> Result<PathBuf, String> {
    let relative = PathBuf::from(directory).join(format!("{}.{}", id.path(), extension));
    for root in roots.iter().filter(|root| root.namespace == id.namespace()) {
        if let Some(path) = resolve_optional_safe_file(&root.canonical_path, &relative)? {
            return Ok(path);
        }
    }
    Err(format!(
        "pinned Minecraft {directory} resource '{id}' is missing from the ordered namespace roots"
    ))
}

fn resolve_optional_safe_file(
    root: &Path,
    relative: &Path,
) -> Result<Option<PathBuf>, String> {
    if relative.is_absolute() || relative.as_os_str().is_empty() {
        return Err(format!("unsafe resource path '{}'", relative.display()));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(format!("unsafe resource path '{}'", relative.display()));
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "pinned resource '{}' traverses a symlink",
                    relative.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(format!(
                    "could not inspect pinned resource '{}': {error}",
                    relative.display()
                ));
            }
        }
    }
    let canonical = fs::canonicalize(&current)
        .map_err(|error| format!("could not canonicalize pinned resource '{}': {error}", current.display()))?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return Err(format!(
            "pinned resource '{}' is not a contained regular file",
            relative.display()
        ));
    }
    Ok(Some(canonical))
}

fn read_file_path_bounded(
    path: &Path,
    maximum_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    let file = File::open(path)
        .map_err(|error| format!("could not open {label} '{}': {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read {label} '{}': {error}", path.display()))?;
    if bytes.len() as u64 > maximum_bytes {
        return Err(format!(
            "{label} '{}' exceeds the {maximum_bytes}-byte limit",
            path.display()
        ));
    }
    Ok(bytes)
}

fn reject_lfs_pointer(bytes: &[u8], label: &str) -> Result<(), String> {
    const LFS_HEADER: &[u8] = b"version https://git-lfs.github.com/spec/v1";
    if bytes.starts_with(LFS_HEADER) {
        return Err(format!(
            "{label} is a Git LFS pointer stub, not the pinned source bytes"
        ));
    }
    Ok(())
}

fn validate_asset_relative_path(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.contains('\\')
        || value.contains('\0')
        || value.starts_with('/')
        || value.split('/').any(|part| {
            part.is_empty() || part == "." || part == ".."
        })
        || Path::new(value).is_absolute()
    {
        return Err(format!("unsafe asset-relative path '{value}'"));
    }
    for component in Path::new(value).components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(format!("unsafe asset-relative path '{value}'"));
        }
    }
    Ok(())
}

fn validate_blake3_hex(value: &str, label: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!(
            "{label} must be exactly 64 hexadecimal characters"
        ));
    }
    Ok(())
}

fn verify_blake3_bytes(bytes: &[u8], expected: &str, label: &str) -> Result<(), String> {
    validate_blake3_hex(expected, &format!("{label} pin"))?;
    let actual = blake3::hash(bytes).to_hex().to_string();
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "{label} BLAKE3 mismatch: expected {expected}, found {actual}"
        ));
    }
    Ok(())
}

fn parse_canonical_block_id(value: &str, label: &str) -> Result<NamespacedId, String> {
    let parsed = NamespacedId::parse(value)
        .map_err(|error| format!("{label} contains invalid block ID '{value}': {error}"))?;
    if parsed.to_string() != value {
        return Err(format!("{label} block ID '{value}' is not canonical"));
    }
    Ok(parsed)
}

fn parse_canonical_resource_id(value: &str, label: &str) -> Result<NamespacedId, String> {
    let parsed = parse_minecraft_resource_identifier(value)
        .map_err(|error| format!("{label} '{value}' is invalid: {error}"))?;
    if parsed.to_string() != value {
        return Err(format!("{label} '{value}' is not canonical"));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static NEXT_TEST_ID: AtomicUsize = AtomicUsize::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "voxel-render-preview-{}-{}-{}",
                std::process::id(),
                nonce,
                NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).expect("create preview fixture");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn minimal_catalogue() -> LoadedBlockCatalogue {
        let registry = BlockStateRegistry::new();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        LoadedBlockCatalogue {
            catalogue_id: "physics_sandbox:voxel_blocks".to_owned(),
            source_archive_sha256: SOURCE_ARCHIVE_SHA256.to_owned(),
            registry,
            behavior_registry: BlockBehaviorRegistry::default(),
            shape_table,
            ordered_entries: Vec::new(),
            statuses: BTreeMap::new(),
            shape_definitions: BTreeMap::new(),
        }
    }

    fn empty_preview_manifest() -> JsonValue {
        serde_json::json!({
            "schema_version": VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION,
            "target": {
                "minecraft_version": TARGET_MINECRAFT_VERSION,
                "client_jar_sha1": TARGET_CLIENT_SHA1,
                "client_jar_sha256": TARGET_CLIENT_SHA256,
                "prismarine_blocks_sha256": TARGET_PRISMARINE_SHA256,
                "source_archive_sha256": SOURCE_ARCHIVE_SHA256
            },
            "policy": {
                "preview_only": true,
                "admission_effect": "none",
                "contexts": ["preview", "editor", "offscreen"]
            },
            "entries": []
        })
    }

    fn valid_profile_value() -> JsonValue {
        serde_json::json!({
            "block_id": "minecraft:oak_planks",
            "status": "unresolved",
            "canonical_source": "pinned_minecraft_1_19_2_block_index",
            "source_behavior_classification": "static",
            "source_class_name": "net.minecraft.block.Block",
            "render_class": "opaque",
            "blockstate": {
                "resource_id": "minecraft:oak_planks",
                "blake3": "a".repeat(64)
            },
            "variants": [{
                "selector": {},
                "model_resource_id": "minecraft:block/oak_planks",
                "weight": 1,
                "transform": {
                    "x_rotation_degrees": 0,
                    "y_rotation_degrees": 0,
                    "mirror_u": false,
                    "uv_lock": false
                }
            }],
            "model_resources": [{
                "resource_id": "minecraft:block/oak_planks",
                "blake3": "b".repeat(64),
                "parent_resource_id": "minecraft:block/cube_all"
            }, {
                "resource_id": "minecraft:block/cube_all",
                "blake3": "c".repeat(64),
                "parent_resource_id": "minecraft:block/cube"
            }, {
                "resource_id": "minecraft:block/cube",
                "blake3": "d".repeat(64),
                "parent_resource_id": "minecraft:block/block"
            }, {
                "resource_id": "minecraft:block/block",
                "blake3": "e".repeat(64),
                "parent_resource_id": null
            }],
            "owner_material": {
                "material_handle": "oak_planks",
                "maps": [{
                    "texture_resource_id": "minecraft:block/oak_planks",
                    "face_group": null,
                    "role": "albedo",
                    "asset_path": "textures/block/oak_planks.png",
                    "blake3": "1".repeat(64)
                }, {
                    "texture_resource_id": "minecraft:block/oak_planks",
                    "face_group": null,
                    "role": "normal",
                    "asset_path": "textures/block/oak_planks_n.png",
                    "blake3": "2".repeat(64)
                }, {
                    "texture_resource_id": "minecraft:block/oak_planks",
                    "face_group": null,
                    "role": "specular",
                    "asset_path": "textures/block/oak_planks_s.png",
                    "blake3": "3".repeat(64)
                }]
            }
        })
    }

    fn preview_test_source_pins() -> SourcePinDocument {
        serde_json::from_str(include_str!("../../data/voxel_blockstate_sources.json"))
            .expect("load exact source owner-map pins")
    }

    fn preview_test_profile_with_owner_maps(block_id: &str) -> PreviewProfileDocument {
        let binding = preview_owner_material_binding(block_id)
            .expect("test identity has an explicit preview owner binding");
        let pins = preview_test_source_pins();
        let mut value = valid_profile_value();
        value["block_id"] = serde_json::json!(block_id);
        value["owner_material"]["material_handle"] =
            serde_json::json!(binding.material_handle);
        let maps = binding.maps.iter().map(|expected| {
            let pin = pins.owner_maps.iter()
                .find(|pin| pin.asset_path == expected.asset_path)
                .expect("allowlisted map has an exact source pin");
            serde_json::json!({
                "texture_resource_id": expected.texture_resource_id,
                "face_group": expected.face_group,
                "role": expected.role,
                "asset_path": expected.asset_path,
                "blake3": pin.blake3,
            })
        }).collect::<Vec<_>>();
        value["owner_material"]["maps"] = JsonValue::Array(maps);
        let canonical = canonical_preview_entry_from_catalogue(block_id);
        let source_behavior = canonical.source_behavior.as_ref()
            .expect("exact canonical entry has source behavior evidence");
        value["source_behavior_classification"] =
            serde_json::json!(source_behavior.classification);
        value["source_class_name"] =
            serde_json::json!(source_behavior.source_class_name.clone());
        serde_json::from_value(value).expect("deserialize strict exact owner preview profile")
    }

    fn preview_test_owner_material_inputs() -> (
        JsonValue,
        SourcePinDocument,
        BTreeSet<String>,
        BTreeMap<NamespacedId, String>,
    ) {
        let materials: JsonValue =
            serde_json::from_str(include_str!("../../data/blocks.json"))
                .expect("load exact project owner material descriptors");
        let pins = preview_test_source_pins();
        let source_owner_paths = pins.owner_maps.iter()
            .map(|pin| pin.asset_path.clone())
            .collect::<BTreeSet<_>>();
        let source_albedo_paths = PREVIEW_OWNER_MATERIAL_BINDINGS.iter()
            .flat_map(|binding| binding.maps.iter())
            .filter(|map| map.role == VoxelRenderPreviewTextureRole::Albedo)
            .map(|map| (
                NamespacedId::parse(map.texture_resource_id)
                    .expect("allowlisted source texture ID is canonical"),
                map.asset_path.to_owned(),
            ))
            .collect::<BTreeMap<_, _>>();
        (materials, pins, source_owner_paths, source_albedo_paths)
    }

    fn validate_preview_test_owner_material(
        profile: &PreviewProfileDocument,
    ) -> Result<(), String> {
        let (materials, pins, source_owner_paths, source_albedo_paths) =
            preview_test_owner_material_inputs();
        validate_owner_material_with_sources(
            profile,
            &materials,
            &pins,
            &source_owner_paths,
            &source_albedo_paths,
        )
    }

    fn canonical_preview_entry_from_catalogue(block_id: &str) -> CatalogueEntry {
        let catalogue: JsonValue =
            serde_json::from_str(include_str!("../../data/voxel_block_catalogue.json"))
                .expect("load the exact canonical block catalogue");
        let mut entry = catalogue["entries"].as_array()
            .expect("canonical catalogue has an entries array")
            .iter()
            .find(|entry| entry["block_id"].as_str() == Some(block_id))
            .cloned()
            .unwrap_or_else(|| panic!("canonical catalogue is missing '{block_id}'"));
        let object = entry.as_object_mut()
            .expect("canonical catalogue entry is an object");
        for optional_field in ["source_pack_override", "source_pack_state"] {
            object.entry(optional_field.to_owned()).or_insert(JsonValue::Null);
        }
        serde_json::from_value(entry)
            .expect("deserialize the exact canonical catalogue entry with absent optional overlays normalized to None")
    }

    fn valid_document_value() -> JsonValue {
        let mut document = empty_preview_manifest();
        document["entries"] = JsonValue::Array(vec![valid_profile_value()]);
        document
    }

    #[test]
    fn minecraft_model_render_preview_empty_manifest_loads_without_source_assets() {
        let directory = TestDirectory::new();
        let data_root = directory.path.join("data");
        let assets_root = directory.path.join("assets");
        fs::create_dir_all(&data_root).unwrap();
        fs::create_dir_all(&assets_root).unwrap();
        fs::write(
            data_root.join(VOXEL_RENDER_PREVIEW_CATALOGUE_RELATIVE_PATH),
            serde_json::to_vec_pretty(&empty_preview_manifest()).unwrap(),
        ).unwrap();

        let catalogue = minimal_catalogue();
        let loaded = load_voxel_render_previews(
            &directory.path,
            &data_root,
            &assets_root,
            &catalogue,
        ).unwrap();

        assert!(loaded.is_empty());
        assert_eq!(loaded.len(), 0);
        assert_eq!(loaded.schema_version, VOXEL_RENDER_PREVIEW_CATALOGUE_SCHEMA_VERSION);
        assert_eq!(loaded.policy.admission_effect, VoxelRenderPreviewAdmissionEffect::None);
    }

    #[test]
    fn minecraft_model_render_preview_schema_rejects_unknown_and_gameplay_fields() {
        let valid: PreviewDocument =
            serde_json::from_value(valid_document_value()).expect("strict preview schema accepts the documented fields");
        assert_eq!(valid.entries.len(), 1);

        for field in ["collision", "selection", "occlusion", "support", "physical", "hardness", "mining", "interaction", "light", "persistence", "behavior_definition"] {
            let mut invalid = valid_document_value();
            invalid["entries"][0][field] = serde_json::json!({});
            assert!(
                serde_json::from_value::<PreviewDocument>(invalid).is_err(),
                "unexpectedly accepted forbidden field '{field}'"
            );
        }

        let mut invalid = valid_document_value();
        invalid["entries"][0]["owner_material"]["maps"][0]["runtime_capability"] = serde_json::json!(true);
        assert!(serde_json::from_value::<PreviewDocument>(invalid).is_err());

        let mut invalid = valid_document_value();
        invalid["entries"][0]["status"] = serde_json::json!("available");
        assert!(serde_json::from_value::<PreviewDocument>(invalid).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_policy_rejects_admission_and_context_drift() {
        let mut document: PreviewDocument =
            serde_json::from_value(empty_preview_manifest()).unwrap();
        validate_preview_policy(&document.policy).unwrap();

        document.policy.admission_effect = VoxelRenderPreviewAdmissionEffect::None;
        document.policy.preview_only = false;
        assert!(validate_preview_policy(&document.policy).is_err());

        document.policy.preview_only = true;
        document.policy.contexts.pop();
        assert!(validate_preview_policy(&document.policy).is_err());

        let mut invalid = empty_preview_manifest();
        invalid["policy"]["contexts"] = serde_json::json!(["preview", "preview", "offscreen"]);
        let parsed: PreviewDocument = serde_json::from_value(invalid).unwrap();
        assert!(validate_preview_policy(&parsed.policy).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_schema_rejects_unsupported_version_and_target_pin() {
        let mut invalid = empty_preview_manifest();
        invalid["schema_version"] = serde_json::json!(2);
        let parsed: PreviewDocument = serde_json::from_value(invalid).unwrap();
        assert!(validate_document_header(&parsed, &minimal_catalogue()).is_err());

        let mut invalid = empty_preview_manifest();
        invalid["target"]["client_jar_sha256"] = serde_json::json!("0".repeat(64));
        let parsed: PreviewDocument = serde_json::from_value(invalid).unwrap();
        assert!(
            validate_document_header(&parsed, &minimal_catalogue())
                .unwrap_err()
                .contains("client_jar_sha256")
        );
    }

    #[test]
    fn minecraft_model_render_preview_descriptors_reject_path_and_digest_tampering() {
        let valid: PreviewProfileDocument =
            serde_json::from_value(valid_profile_value()).unwrap();
        validate_profile_descriptors(&valid).unwrap();

        let mut invalid = valid_profile_value();
        invalid["owner_material"]["maps"][0]["asset_path"] =
            serde_json::json!("../../private/texture.png");
        let parsed: PreviewProfileDocument = serde_json::from_value(invalid).unwrap();
        assert!(validate_profile_descriptors(&parsed).unwrap_err().contains("unsafe asset-relative path"));

        let mut invalid = valid_profile_value();
        invalid["blockstate"]["blake3"] = serde_json::json!("deadbeef");
        let parsed: PreviewProfileDocument = serde_json::from_value(invalid).unwrap();
        assert!(validate_profile_descriptors(&parsed).unwrap_err().contains("64 hexadecimal"));
    }

    #[test]
    fn minecraft_model_render_preview_source_pins_are_strict_and_exact() {
        let pins = serde_json::json!({
            "schema_version": 1,
            "target": {
                "minecraft_version": TARGET_MINECRAFT_VERSION,
                "client_jar_sha1": TARGET_CLIENT_SHA1,
                "client_jar_sha256": TARGET_CLIENT_SHA256,
                "prismarine_blocks_sha256": TARGET_PRISMARINE_SHA256
            },
            "blockstates": SOURCE_BLOCK_IDS.iter().map(|id| serde_json::json!({
                "block_id": id, "resource_id": id, "blake3": "a".repeat(64)
            })).collect::<Vec<_>>(),
            "model_resources": SOURCE_MODEL_IDS.iter().map(|id| serde_json::json!({
                "resource_id": id, "blake3": "b".repeat(64)
            })).collect::<Vec<_>>(),
            "owner_maps": SOURCE_OWNER_MAP_PATHS.iter().map(|path| serde_json::json!({
                "asset_path": path, "blake3": "c".repeat(64)
            })).collect::<Vec<_>>()
        });
        let parsed: SourcePinDocument = serde_json::from_value(pins.clone()).unwrap();
        validate_source_pin_document(
            &parsed,
            &serde_json::from_value(empty_preview_manifest()["target"].clone()).unwrap(),
        ).unwrap();

        let mut invalid = pins;
        invalid["model_resources"][0]["runtime"] = serde_json::json!(true);
        assert!(serde_json::from_value::<SourcePinDocument>(invalid).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_resource_paths_are_bounded_and_reject_symlinks() {
        let directory = TestDirectory::new();
        let root = directory.path.join("root");
        fs::create_dir_all(root.join("textures")).unwrap();
        let oversized = root.join("textures/oversized.bin");
        fs::write(&oversized, b"12345").unwrap();
        assert!(
            resolve_safe_file(&root, "textures/oversized.bin", 4, "fixture")
                .unwrap_err()
                .contains("byte limit")
        );

        #[cfg(unix)]
        {
            let outside = directory.path.join("outside.bin");
            fs::write(&outside, b"outside").unwrap();
            let link = root.join("textures/alias.bin");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(
                resolve_safe_file(&root, "textures/alias.bin", 64, "fixture")
                    .unwrap_err()
                    .contains("symlink")
            );
        }
    }

    #[test]
    fn minecraft_model_render_preview_rejects_lfs_pointer_and_blake3_mismatch() {
        let pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:deadbeef\nsize 1\n";
        assert!(reject_lfs_pointer(pointer, "fixture").is_err());

        let bytes = b"exact owner image bytes";
        let digest = blake3::hash(bytes).to_hex().to_string();
        verify_blake3_bytes(bytes, &digest, "fixture").unwrap();
        assert!(verify_blake3_bytes(bytes, &"0".repeat(64), "fixture").is_err());
    }

    #[test]
    fn minecraft_model_render_preview_uses_face_group_specific_material_roles() {
        let material: JsonValue = serde_json::json!({
            "albedo": "textures/block/oak_log.png",
            "normal": "textures/block/oak_log_n.png",
            "specular": "textures/block/oak_log_s.png",
            "face_variants": {
                "side": {
                    "albedo": "textures/block/oak_log.png",
                    "normal": "textures/block/oak_log_n.png",
                    "specular": "textures/block/oak_log_s.png"
                },
                "top": {
                    "albedo": "textures/block/oak_log_top.png",
                    "normal": "textures/block/oak_log_top_n.png",
                    "specular": "textures/block/oak_log_top_s.png"
                }
            }
        });
        let textures = material.as_object().unwrap();
        assert_eq!(
            material_texture_path(textures, Some("side"), VoxelRenderPreviewTextureRole::Albedo),
            Some("textures/block/oak_log.png")
        );
        assert_eq!(
            material_texture_path(textures, Some("top"), VoxelRenderPreviewTextureRole::Normal),
            Some("textures/block/oak_log_top_n.png")
        );
        assert_eq!(
            material_texture_path(textures, None, VoxelRenderPreviewTextureRole::Specular),
            Some("textures/block/oak_log_s.png")
        );
        assert_eq!(
            material_texture_path(textures, Some("side"), VoxelRenderPreviewTextureRole::Specular),
            Some("textures/block/oak_log_s.png")
        );
        assert_eq!(
            material_texture_path(textures, Some("top"), VoxelRenderPreviewTextureRole::Specular),
            Some("textures/block/oak_log_top_s.png")
        );
    }

    #[test]
    fn minecraft_model_render_preview_reuses_parent_and_texture_inheritance_parser() {
        let root = NamespacedId::parse("minecraft:block/oak_planks").unwrap();
        let mut documents = BTreeMap::new();
        documents.insert(
            root.to_string(),
            r##"{
                "parent": "minecraft:block/cube_all",
                "textures": {"all": "#oak"}
            }"##.to_owned(),
        );
        documents.insert(
            "minecraft:block/cube_all".to_owned(),
            r##"{
                "parent": "minecraft:block/cube",
                "textures": {"oak": "#planks"}
            }"##.to_owned(),
        );
        documents.insert(
            "minecraft:block/cube".to_owned(),
            r##"{"parent": "minecraft:block/block"}"##.to_owned(),
        );
        documents.insert(
            "minecraft:block/block".to_owned(),
            r##"{
                "textures": {"planks": "minecraft:block/oak_planks"},
                "elements": [{
                    "from": [0, 0, 0],
                    "to": [16, 16, 16],
                    "faces": {
                        "north": {"texture": "#all"},
                        "south": {"texture": "#all"}
                    }
                }]
            }"##.to_owned(),
        );
        let model_set = MinecraftModelSet::load_with(&root, |id| {
            Ok(documents.get(&id.to_string()).cloned())
        }).unwrap();
        let resolved = model_set.resolve(&root).unwrap();
        assert_eq!(resolved.parent_chain.len(), 4);
        assert_eq!(resolved.elements.len(), 1);
        assert_eq!(resolved.texture_variables["all"], "#oak");
        assert_eq!(resolved.texture_variables["oak"], "#planks");
        assert_eq!(
            resolved.resolve_texture_id("#all").unwrap(),
            NamespacedId::parse("minecraft:block/oak_planks").unwrap()
        );
        assert_eq!(
            resolved.resolve_texture_reference("#all"),
            TextureReferenceResolution::Resolved {
                texture_path: "minecraft:block/oak_planks".to_owned(),
                variable_chain: vec!["all".to_owned(), "oak".to_owned(), "planks".to_owned()]
            }
        );
    }

    #[test]
    fn minecraft_model_render_preview_variant_contract_matches_exact_parsed_selectors() {
        let profile: PreviewProfileDocument =
            serde_json::from_value(valid_profile_value()).unwrap();
        let block_id = NamespacedId::parse("minecraft:oak_planks").unwrap();
        let source = SourceBlockStateDefinition {
            block_id: block_id.clone(),
            variants: vec![super::super::SourceBlockStateVariant {
                when: BTreeMap::new(),
                model_id: NamespacedId::parse("minecraft:block/oak_planks").unwrap(),
                transform: Default::default(),
                weight: 1,
            }],
        };
        verify_profile_variants(&profile, &source).unwrap();

        let mut invalid = profile;
        invalid.variants[0].weight = 2;
        assert!(verify_profile_variants(&invalid, &source).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_source_projection_strips_runtime_overlay_without_mutation() {
        let mut catalogue = minimal_catalogue();
        let id = NamespacedId::parse("minecraft:oak_planks").unwrap();
        let entry = CatalogueEntry {
            block_id: id.to_string(),
            status: MappingStatus::Unresolved,
            reason: "fixture".to_owned(),
            canonical_source: "pinned_minecraft_1_19_2_block_index".to_owned(),
            canonical_evidence: "fixture".to_owned(),
            material_handle: Some("oak_planks".to_owned()),
            collision_shape_id: Some("physics_sandbox:full_cube".to_owned()),
            definition: None,
            canonical_state: None,
            source_pack_override: None,
            source_pack_state: None,
            source_behavior: None,
            target_semantics: None,
            behavior_definition: None,
        };
        catalogue.ordered_entries.push(entry);
        catalogue.statuses.insert(id.clone(), MappingStatus::Unresolved);

        let projection = make_source_only_catalogue_projection(&catalogue).unwrap();
        let projected = projection.ordered_entries.iter()
            .find(|entry| entry.block_id == id.to_string()).unwrap();
        assert_eq!(projected.status, MappingStatus::Unresolved);
        assert!(projected.material_handle.is_none());
        assert!(projected.collision_shape_id.is_none());
        assert!(projected.definition.is_none());
        assert!(projection.registry.definition(&id).is_none());

        let original = catalogue.ordered_entries.iter()
            .find(|entry| entry.block_id == id.to_string()).unwrap();
        assert_eq!(original.material_handle.as_deref(), Some("oak_planks"));
        assert_eq!(original.collision_shape_id.as_deref(), Some("physics_sandbox:full_cube"));
        assert_eq!(catalogue.statuses.get(&id), Some(&MappingStatus::Unresolved));
        assert!(catalogue.registry.definition(&id).is_none());
    }

    #[test]
    fn minecraft_model_render_preview_catalogue_index_rejects_duplicate_identity_and_status_drift() {
        let mut catalogue = minimal_catalogue();
        let id = NamespacedId::parse("minecraft:oak_planks").unwrap();
        catalogue.statuses.insert(id.clone(), MappingStatus::Unresolved);
        catalogue.ordered_entries.push(CatalogueEntry {
            block_id: id.to_string(),
            status: MappingStatus::Unresolved,
            reason: "fixture".to_owned(),
            canonical_source: "source".to_owned(),
            canonical_evidence: "evidence".to_owned(),
            material_handle: None,
            collision_shape_id: None,
            definition: None,
            canonical_state: None,
            source_pack_override: None,
            source_pack_state: None,
            source_behavior: None,
            target_semantics: None,
            behavior_definition: None,
        });
        index_canonical_catalogue(&catalogue).unwrap();

        let duplicate = CatalogueEntry {
            block_id: id.to_string(),
            status: MappingStatus::Unresolved,
            reason: "fixture".to_owned(),
            canonical_source: "source".to_owned(),
            canonical_evidence: "evidence".to_owned(),
            material_handle: None,
            collision_shape_id: None,
            definition: None,
            canonical_state: None,
            source_pack_override: None,
            source_pack_state: None,
            source_behavior: None,
            target_semantics: None,
            behavior_definition: None,
        };
        catalogue.ordered_entries.push(duplicate);
        assert!(index_canonical_catalogue(&catalogue).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_face_group_requires_one_exact_owner_albedo() {
        let maps = vec![
            VoxelRenderPreviewOwnerMap {
                texture_resource_id: "minecraft:block/oak_log".to_owned(),
                face_group: Some("side".to_owned()),
                role: VoxelRenderPreviewTextureRole::Albedo,
                asset_path: "textures/block/oak_log.png".to_owned(),
                blake3: "a".repeat(64),
            },
            VoxelRenderPreviewOwnerMap {
                texture_resource_id: "minecraft:block/oak_log".to_owned(),
                face_group: Some("top".to_owned()),
                role: VoxelRenderPreviewTextureRole::Albedo,
                asset_path: "textures/block/oak_log_top.png".to_owned(),
                blake3: "b".repeat(64),
            },
        ];
        assert!(
            resolve_face_group(&maps, &NamespacedId::parse("minecraft:block/oak_log").unwrap())
                .unwrap_err()
                .contains("exactly one")
        );
        let side = maps.into_iter().filter(|map| map.face_group.as_deref() == Some("side")).collect::<Vec<_>>();
        assert_eq!(
            resolve_face_group(&side, &NamespacedId::parse("minecraft:block/oak_log").unwrap()).unwrap(),
            Some("side".to_owned())
        );
    }
    #[test]
    fn minecraft_model_render_preview_null_canonical_material_uses_exact_owner_allowlist() {
        let catalogue = minimal_catalogue();
        for (block_id, material_handle) in [
            ("minecraft:oak_log", "oak_log"),
            ("minecraft:oak_planks", "oak_planks"),
            ("minecraft:sponge", "sponge"),
        ] {
            let profile = preview_test_profile_with_owner_maps(block_id);
            let canonical = canonical_preview_entry_from_catalogue(block_id);
            assert!(canonical.material_handle.is_none());
            assert_eq!(canonical.status, MappingStatus::Unresolved);
            assert_eq!(
                profile.owner_material.material_handle,
                material_handle
            );
            validate_profile_identity(&profile, &canonical, &catalogue)
                .unwrap_or_else(|error| panic!("{block_id} exact preview binding rejected: {error}"));
            let id = NamespacedId::parse(block_id).unwrap();
            assert!(catalogue.registry.definition(&id).is_none());
            assert_eq!(canonical.status, MappingStatus::Unresolved);
            assert!(canonical.material_handle.is_none());
        }
    }

    #[test]
    fn minecraft_model_render_preview_null_canonical_material_rejects_swaps_and_unapproved_ids() {
        let catalogue = minimal_catalogue();

        let mut swapped = preview_test_profile_with_owner_maps("minecraft:oak_log");
        swapped.owner_material.material_handle = "oak_planks".to_owned();
        let canonical = canonical_preview_entry_from_catalogue("minecraft:oak_log");
        assert!(canonical.material_handle.is_none());
        assert!(validate_profile_identity(&swapped, &canonical, &catalogue).is_err());

        let mut wet_sponge = preview_test_profile_with_owner_maps("minecraft:sponge");
        wet_sponge.block_id = "minecraft:wet_sponge".to_owned();
        wet_sponge.owner_material.material_handle = "wet_sponge".to_owned();
        let wet_canonical =
            canonical_preview_entry_from_catalogue("minecraft:wet_sponge");
        let wet_behavior = wet_canonical.source_behavior.as_ref().unwrap();
        wet_sponge.source_behavior_classification =
            wet_behavior.classification;
        wet_sponge.source_class_name =
            wet_behavior.source_class_name.clone().unwrap();
        assert!(wet_canonical.material_handle.is_none());
        assert!(validate_profile_identity(&wet_sponge, &wet_canonical, &catalogue)
            .unwrap_err()
            .contains("no current owner visual-source approval"));
        assert!(!preview_owner_material_matches_canonical(
            &wet_sponge,
            &wet_canonical
        ));
        assert!(preview_owner_material_binding("minecraft:wet_sponge").is_none());

        let mut unapproved = preview_test_profile_with_owner_maps("minecraft:oak_planks");
        unapproved.block_id = "minecraft:dirt".to_owned();
        let dirt_canonical = canonical_preview_entry_from_catalogue("minecraft:dirt");
        let dirt_behavior = dirt_canonical.source_behavior.as_ref().unwrap();
        unapproved.source_behavior_classification =
            dirt_behavior.classification;
        unapproved.source_class_name =
            dirt_behavior.source_class_name.clone().unwrap();
        assert!(validate_profile_identity(&unapproved, &dirt_canonical, &catalogue)
            .unwrap_err()
            .contains("no current owner visual-source approval"));
        assert!(!preview_owner_material_matches_canonical(
            &unapproved,
            &dirt_canonical
        ));
        assert!(preview_owner_material_binding("minecraft:dirt").is_none());
    }

    #[test]
    fn minecraft_model_render_preview_non_null_canonical_material_keeps_exact_equality() {
        let catalogue = minimal_catalogue();
        let profile = preview_test_profile_with_owner_maps("minecraft:oak_planks");
        let mut matching = canonical_preview_entry_from_catalogue("minecraft:oak_planks");
        assert!(matching.material_handle.is_none());
        matching.material_handle = Some("oak_planks".to_owned());
        validate_profile_identity(&profile, &matching, &catalogue).unwrap();

        let mut mismatching = canonical_preview_entry_from_catalogue("minecraft:oak_planks");
        mismatching.material_handle = Some("oak_log".to_owned());
        assert!(validate_profile_identity(&profile, &mismatching, &catalogue).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_accepts_exact_owner_maps_for_all_approved_blocks() {
        for block_id in [
            "minecraft:oak_log",
            "minecraft:oak_planks",
            "minecraft:sponge",
        ] {
            let profile = preview_test_profile_with_owner_maps(block_id);
            validate_preview_test_owner_material(&profile)
                .unwrap_or_else(|error| panic!("{block_id} exact owner map rejected: {error}"));
        }
    }

    #[test]
    fn minecraft_model_render_preview_rejects_missing_each_owner_pbr_role() {
        for role in [
            VoxelRenderPreviewTextureRole::Albedo,
            VoxelRenderPreviewTextureRole::Normal,
            VoxelRenderPreviewTextureRole::Specular,
        ] {
            let mut profile = preview_test_profile_with_owner_maps("minecraft:oak_planks");
            profile.owner_material.maps.retain(|map| map.role != role);
            assert!(
                validate_preview_test_owner_material(&profile).is_err(),
                "missing {role:?} map unexpectedly accepted"
            );
        }
    }

    #[test]
    fn minecraft_model_render_preview_rejects_owner_digest_path_face_group_and_cross_block_aliases() {
        let mut bad_digest = preview_test_profile_with_owner_maps("minecraft:oak_planks");
        bad_digest.owner_material.maps[0].blake3 = "0".repeat(64);
        assert!(validate_preview_test_owner_material(&bad_digest).is_err());

        let mut wrong_path = preview_test_profile_with_owner_maps("minecraft:oak_planks");
        wrong_path.owner_material.maps[0].asset_path =
            "textures/block/sponge.png".to_owned();
        assert!(validate_preview_test_owner_material(&wrong_path).is_err());

        let mut wrong_face_group = preview_test_profile_with_owner_maps("minecraft:oak_log");
        wrong_face_group.owner_material.maps[0].face_group = Some("top".to_owned());
        assert!(validate_preview_test_owner_material(&wrong_face_group).is_err());

        let mut cross_block_alias = preview_test_profile_with_owner_maps("minecraft:oak_planks");
        cross_block_alias.owner_material.maps[0].texture_resource_id =
            "minecraft:block/sponge".to_owned();
        assert!(validate_preview_test_owner_material(&cross_block_alias).is_err());
    }

    #[test]
    fn minecraft_model_render_preview_committed_manifest_loads_real_sources_and_owner_maps() {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let data_root = project_root.join("data");
        let assets_root = project_root.join("assets");

        let materials_bytes = fs::read(data_root.join("blocks.json"))
            .expect("read committed project material configuration");
        let project_materials: crate::config::schema::BlockCatalog =
            serde_json::from_slice(&materials_bytes)
                .expect("parse committed project material configuration");
        let catalogue_source = fs::read_to_string(data_root.join("voxel_block_catalogue.json"))
            .expect("read committed canonical voxel catalogue");
        let source_catalogue: serde_json::Value = serde_json::from_str(&catalogue_source)
            .expect("parse raw canonical catalogue before runtime supplement overlays");
        let catalogue = super::super::catalogue::load_block_catalogue(
            &catalogue_source,
            super::super::catalogue::CatalogueLoadContext {
                project_root: project_root.clone(),
                data_root: data_root.clone(),
                project_materials: &project_materials,
                assets_root: &assets_root,
            },
        )
        .expect("load canonical catalogue without promoting preview-only identities");

        let previews = load_voxel_render_previews(
            &project_root,
            &data_root,
            &assets_root,
            &catalogue,
        )
        .expect("load committed preview manifest from real pinned blockstate/model/owner assets");

        let expected_ids = [
            "minecraft:oak_log",
            "minecraft:oak_planks",
            "minecraft:sponge",
        ];
        assert_eq!(previews.len(), expected_ids.len());
        assert_eq!(
            previews.iter().map(|entry| entry.block_id.as_str()).collect::<Vec<_>>(),
            expected_ids
        );
        assert!(previews.policy.preview_only);
        assert_eq!(
            previews.policy.admission_effect,
            VoxelRenderPreviewAdmissionEffect::None
        );

        for block_id in expected_ids {
            let preview = previews
                .iter()
                .find(|entry| entry.block_id == block_id)
                .expect("approved preview entry");
            assert_eq!(preview.status, VoxelRenderPreviewStatus::Unresolved);
            assert!(!preview.variants.is_empty(), "{block_id} has no resolved variants");
            assert!(!preview.models.is_empty(), "{block_id} has no resolved source models");
            assert!(
                preview.models.values().all(|model| !model.parent_chain.is_empty()),
                "{block_id} contains a model without its pinned parent chain"
            );
            assert!(
                preview.models.values().any(|model| !model.elements.is_empty()),
                "{block_id} has no resolved source model geometry"
            );

            let mut resolved_face_count = 0usize;
            for model in preview.models.values() {
                for element in &model.elements {
                    assert!(!element.faces.is_empty(), "{block_id} model element has no faces");
                    for face in &element.faces {
                        resolved_face_count += 1;
                        assert_eq!(
                            face.owner_material_handle,
                            preview.owner_material.material_handle,
                            "{block_id} face resolved to a different owner material"
                        );
                        let matching_maps = face
                            .owner_maps
                            .iter()
                            .filter(|map| {
                                map.texture_resource_id == face.texture_resource_id
                                    && map.face_group == face.owner_face_group
                            })
                            .collect::<Vec<_>>();
                        let roles = matching_maps
                            .iter()
                            .map(|map| map.role)
                            .collect::<BTreeSet<_>>();
                        assert!(
                            roles.contains(&VoxelRenderPreviewTextureRole::Albedo),
                            "{block_id} face {} has no owner albedo binding",
                            face.texture_resource_id
                        );
                        assert!(
                            roles.contains(&VoxelRenderPreviewTextureRole::Normal),
                            "{block_id} face {} has no owner normal binding",
                            face.texture_resource_id
                        );
                        assert!(
                            roles.contains(&VoxelRenderPreviewTextureRole::Specular),
                            "{block_id} face {} has no owner specular binding",
                            face.texture_resource_id
                        );
                    }
                }
            }
            assert!(resolved_face_count > 0, "{block_id} has no resolved owner-mapped faces");

            // The raw canonical document must remain unmodified. The normal loader
            // applies the separately pinned candidate supplement to its runtime view,
            // but unresolved supplemental descriptors must never enter BlockStateRegistry.
            let source_entry = source_catalogue["entries"]
                .as_array()
                .expect("raw canonical catalogue entries")
                .iter()
                .find(|entry| entry["block_id"].as_str() == Some(block_id))
                .expect("raw canonical catalogue identity");
            assert_eq!(source_entry["status"], "unresolved");
            assert!(source_entry["material_handle"].is_null());
            assert!(source_entry["definition"].is_null());

            let canonical = catalogue
                .ordered_entries
                .iter()
                .find(|entry| entry.block_id == block_id)
                .expect("loaded canonical catalogue identity");
            assert_eq!(canonical.status, MappingStatus::Unresolved);
            let canonical_id = NamespacedId::parse(block_id).expect("canonical ID");
            assert_eq!(
                catalogue.statuses.get(&canonical_id),
                Some(&MappingStatus::Unresolved)
            );
            assert!(
                catalogue.registry.definition(&canonical_id).is_none(),
                "{block_id} must remain absent from the production BlockStateRegistry"
            );
        }

        let oak_log = previews
            .iter()
            .find(|entry| entry.block_id == "minecraft:oak_log")
            .expect("Oak Log preview");
        assert_eq!(oak_log.variants.len(), 3);
        let axes = oak_log
            .variants
            .iter()
            .filter_map(|variant| variant.selector.get("axis").map(String::as_str))
            .collect::<BTreeSet<_>>();
        assert_eq!(axes, BTreeSet::from(["x", "y", "z"]));
        let oak_log_groups = oak_log
            .owner_material
            .maps
            .iter()
            .filter_map(|map| map.face_group.as_deref())
            .collect::<BTreeSet<_>>();
        assert_eq!(oak_log_groups, BTreeSet::from(["side", "top"]));
    }

}
