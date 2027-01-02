use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    config::schema::{BlockCatalog, BlockDefinition},
    voxel::{
        BehaviorDisposition, BlockBehaviorDefinition, BlockBehaviorHandler, BlockBehaviorRegistry,
        BlockLightProperties, BlockMiningProperties, BlockStateDefinition, BlockStateRegistry,
        BlockSupportRule, CollisionShape, CollisionShapeTable,
        FaceTextureMaps, ModelGeometry,
        NamespacedId, RenderClass, StatePropertyDefinition,
    },
};

pub const VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION: u32 = 4;
pub const TARGET_MINECRAFT_VERSION: &str = "1.19.2";
pub const TARGET_CLIENT_SHA1: &str = "055b30d860ead928cba3849ba920c88b6950b654";
pub const TARGET_CLIENT_SHA256: &str =
    "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db";
pub const SOURCE_ARCHIVE_SHA256: &str =
    "c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119";
pub const TARGET_BEHAVIOR_MATRIX_SHA256: &str =
    "bdfc30d6d0c01a3f4def6aed5f79c7a2f7cc78ec98ce4d29243839f4d2e43496";
pub const BIGGLOBE_BLOCK_SEMANTICS_SHA256: &str =
    "264180353b8397c51570d9f28997151fa389faf8d9c8caef413c89e3dbc0d42a";
pub const SOURCE_OVERRIDE_AUDIT_SHA256: &str =
    "47d449e97274453031f59d8085136c8bcbc296bbdd3677afa4086163e723f5a2";
pub const TARGET_PRISMARINE_SHA256: &str =
    "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MappingStatus {
    Available,
    LocalOnly,
    Unresolved,
    Incompatible,
    Unsupported,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogueDocument {
    schema_version: u32,
    catalogue_id: String,
    target: TargetReference,
    source_archive_sha256: String,
    identity_inventory: IdentityInventory,
    shapes: Vec<ShapeDefinition>,
    entries: Vec<CatalogueEntry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityInventory {
    pub minecraft_1_19_2_block_ids: Vec<String>,
    pub bigglobe_3_12_0_registered_block_ids: Vec<String>,
    pub incompatible_source_block_ids: Vec<String>,
    pub evidence: Value,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalStateProperty {
    #[serde(rename = "type")]
    pub property_type: String,
    pub allowed_values: Vec<String>,
    pub default_value: Option<String>,
    pub state_id_value_order: Vec<String>,
    pub property_index: u32,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalBlockState {
    pub numeric_id: u32,
    pub default_state_id: u32,
    pub state_id_range: [u32; 2],
    pub properties: BTreeMap<String, CanonicalStateProperty>,
    pub default_properties: BTreeMap<String, String>,
    pub defaults_status: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetReference {
    minecraft_version: String,
    client_jar_sha1: String,
    client_jar_sha256: String,
    prismarine_blocks_sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeDefinition {
    pub shape_id: String,
    pub geometry: CollisionShape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceBehaviorClassification {
    Static,
    Dynamic,
    Unresolved,
    Incompatible,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceBehaviorEvidence {
    pub classification: SourceBehaviorClassification,
    #[serde(default)]
    pub handler_families: Vec<String>,
    #[serde(default)]
    pub source_class_capability_families: Vec<String>,
    #[serde(default)]
    pub source_interface_capability_families: Vec<String>,
    #[serde(default)]
    pub lifecycle_method_names: Vec<String>,
    pub lifecycle_method_count: u32,
    pub unresolved_method_candidate_count: u32,
    pub source_class_name: Option<String>,
    pub review_status: String,
    pub evidence_path: String,
    pub evidence_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetBlockSemanticsEvidence {
    pub emitted_block_light: u8,
    pub block_light_filter: u8,
    pub hardness: f32,
    pub blast_resistance: f32,
    pub diggable: bool,
    pub harvest_tool_item_ids: Option<Vec<u32>>,
    pub drop_item_numeric_ids: Vec<u32>,
    pub material: String,
    pub collision_selection_status: String,
    pub physical_properties_status: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogueEntry {
    pub block_id: String,
    pub status: MappingStatus,
    pub reason: String,
    pub canonical_source: String,
    pub canonical_evidence: String,
    pub material_handle: Option<String>,
    pub collision_shape_id: Option<String>,
    pub definition: Option<BlockStateDefinition>,
    pub canonical_state: Option<CanonicalBlockState>,
    pub source_pack_override: Option<Value>,
    pub source_pack_state: Option<Value>,
    pub source_behavior: Option<SourceBehaviorEvidence>,
    pub target_semantics: Option<TargetBlockSemanticsEvidence>,
    /// Explicit source-backed behavior disposition, handler, and named blockers.
    pub behavior_definition: Option<BlockBehaviorDefinition>,
}

#[derive(Clone, Debug)]
pub struct LoadedBlockCatalogue {
    pub catalogue_id: String,
    pub source_archive_sha256: String,
    pub registry: BlockStateRegistry,
    /// Full per-identity behavior dispositions, including blocked/unresolved records.
    pub behavior_registry: BlockBehaviorRegistry,
    pub shape_table: CollisionShapeTable,
    pub ordered_entries: Vec<CatalogueEntry>,
    pub statuses: BTreeMap<NamespacedId, MappingStatus>,
    pub shape_definitions: BTreeMap<NamespacedId, CollisionShape>,
}

#[derive(Clone)]
pub struct CatalogueLoadContext<'a> {
    /// Resolved project root; independent of any asset/data directory overrides.
    pub project_root: PathBuf,
    /// Active data directory from RuntimeConfig, including --data overrides.
    pub data_root: PathBuf,
    pub project_materials: &'a BlockCatalog,
    /// Active assets directory from RuntimeConfig, including --assets overrides.
    pub assets_root: &'a Path,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelBlockTagManifest {
    schema_version: u32,
    target: VoxelBlockTagTarget,
    tags: Vec<VoxelBlockTagEntry>,
}

/// Optional, strictly pinned descriptor overlays for canonical identities whose source
/// identity is already present in the main catalogue but whose runtime mapping is still unresolved.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelBlockCandidateSupplement {
    schema_version: u32,
    target: TargetReference,
    entries: Vec<CatalogueEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelBlockTagTarget {
    minecraft_version: String,
    client_jar_sha1: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelBlockTagEntry {
    tag_id: String,
    members: Vec<String>,
    source: VoxelBlockTagSource,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelBlockTagSource {
    repository: String,
    #[serde(rename = "ref")]
    git_ref: String,
    path: String,
    git_blob_sha1: String,
    #[serde(default)]
    dependencies: Vec<VoxelBlockTagDependency>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelBlockTagDependency {
    path: String,
    git_blob_sha1: String,
}

fn load_pinned_block_tags(
    data_root: &Path,
    registry: &mut BlockStateRegistry,
) -> Result<(), String> {
    const MANIFEST_NAME: &str = "voxel_block_tags.json";
    const PINNED_DIRT_MEMBERS: &[&str] = &[
        "minecraft:dirt",
        "minecraft:grass_block",
        "minecraft:podzol",
        "minecraft:coarse_dirt",
        "minecraft:mycelium",
        "minecraft:rooted_dirt",
        "minecraft:moss_block",
        "minecraft:mud",
        "minecraft:muddy_mangrove_roots",
    ];
    const PINNED_LOG_MEMBERS: &[&str] = &[
        "minecraft:acacia_log",
        "minecraft:acacia_wood",
        "minecraft:birch_log",
        "minecraft:birch_wood",
        "minecraft:crimson_hyphae",
        "minecraft:crimson_stem",
        "minecraft:dark_oak_log",
        "minecraft:dark_oak_wood",
        "minecraft:jungle_log",
        "minecraft:jungle_wood",
        "minecraft:mangrove_log",
        "minecraft:mangrove_wood",
        "minecraft:oak_log",
        "minecraft:oak_wood",
        "minecraft:spruce_log",
        "minecraft:spruce_wood",
        "minecraft:stripped_acacia_log",
        "minecraft:stripped_acacia_wood",
        "minecraft:stripped_birch_log",
        "minecraft:stripped_birch_wood",
        "minecraft:stripped_crimson_hyphae",
        "minecraft:stripped_crimson_stem",
        "minecraft:stripped_dark_oak_log",
        "minecraft:stripped_dark_oak_wood",
        "minecraft:stripped_jungle_log",
        "minecraft:stripped_jungle_wood",
        "minecraft:stripped_mangrove_log",
        "minecraft:stripped_mangrove_wood",
        "minecraft:stripped_oak_log",
        "minecraft:stripped_oak_wood",
        "minecraft:stripped_spruce_log",
        "minecraft:stripped_spruce_wood",
        "minecraft:stripped_warped_hyphae",
        "minecraft:stripped_warped_stem",
        "minecraft:warped_hyphae",
        "minecraft:warped_stem",
    ];
    const PINNED_LOG_DEPENDENCIES: &[(&str, &str)] = &[
        (
            "data/minecraft/tags/blocks/acacia_logs.json",
            "84a0bc4c69e81e1a6ae4a09e4d959e396845823f",
        ),
        (
            "data/minecraft/tags/blocks/birch_logs.json",
            "9203a57bff1f1fe511ef28463f2db3b961907ffc",
        ),
        (
            "data/minecraft/tags/blocks/crimson_stems.json",
            "f78c7a3ca2cf29999c039bd9287773c32b41c056",
        ),
        (
            "data/minecraft/tags/blocks/dark_oak_logs.json",
            "f7f5a28e2df107d0819598c4a604a698c9f8cc43",
        ),
        (
            "data/minecraft/tags/blocks/jungle_logs.json",
            "437efbffa0f570603cd191c1c73aca0a64f0a930",
        ),
        (
            "data/minecraft/tags/blocks/logs_that_burn.json",
            "61d21004239f87049795b4b119685f2e326dea79",
        ),
        (
            "data/minecraft/tags/blocks/mangrove_logs.json",
            "d69fadff577943b3cb09659de27aae8dd8fa3a93",
        ),
        (
            "data/minecraft/tags/blocks/oak_logs.json",
            "d4bae2a20a7b5fef147bc50c8cfe843be5c10e36",
        ),
        (
            "data/minecraft/tags/blocks/spruce_logs.json",
            "a800842078ed82d0c9451be4266b3810dbec5599",
        ),
        (
            "data/minecraft/tags/blocks/warped_stems.json",
            "4da638696c9f3f0085328c693dd321f3332f025a",
        ),
    ];

    let path = data_root.join(MANIFEST_NAME);
    let source = std::fs::read_to_string(&path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    let manifest: VoxelBlockTagManifest = serde_json::from_str(&source)
        .map_err(|error| format!("invalid {}: {error}", path.display()))?;

    if manifest.schema_version != 1 {
        return Err(format!(
            "{} schema version {} is unsupported",
            path.display(),
            manifest.schema_version
        ));
    }
    if manifest.target.minecraft_version != "1.19.2"
        || !manifest
            .target
            .client_jar_sha1
            .eq_ignore_ascii_case("055b30d860ead928cba3849ba920c88b6950b654")
    {
        return Err(format!(
            "{} does not target the pinned Minecraft 1.19.2 client",
            path.display()
        ));
    }
    if manifest.tags.len() != 2 {
        return Err(format!(
            "{} must contain exactly the currently reconciled minecraft:dirt and minecraft:logs tags",
            path.display()
        ));
    }

    let mut seen_tags = BTreeSet::new();
    for entry in manifest.tags {
        let tag_id = NamespacedId::parse(&entry.tag_id)?;
        if tag_id.to_string() != entry.tag_id || !seen_tags.insert(entry.tag_id.clone()) {
            return Err(format!(
                "{} contains an unsupported, duplicate, or non-canonical tag ID '{}'",
                path.display(),
                entry.tag_id
            ));
        }

        let (expected_members, expected_path, expected_sha, expected_dependencies): (
            &[&str],
            &str,
            &str,
            &[(&str, &str)],
        ) = match entry.tag_id.as_str() {
            "minecraft:dirt" => (
                PINNED_DIRT_MEMBERS,
                "data/minecraft/tags/blocks/dirt.json",
                "a75db4a093fb1a08e190c879218a74a451707851",
                &[],
            ),
            "minecraft:logs" => (
                PINNED_LOG_MEMBERS,
                "data/minecraft/tags/blocks/logs.json",
                "234e4fee28b2496da8ee9349881a5899718d32ae",
                PINNED_LOG_DEPENDENCIES,
            ),
            _ => {
                return Err(format!(
                    "{} contains an unsupported tag ID '{}'",
                    path.display(),
                    entry.tag_id
                ));
            }
        };

        if entry.source.repository != "InventivetalentDev/minecraft-assets"
            || entry.source.git_ref != "1.19.2"
            || entry.source.path != expected_path
            || !entry
                .source
                .git_blob_sha1
                .eq_ignore_ascii_case(expected_sha)
        {
            return Err(format!(
                "{} tag '{}' source does not match its pinned 1.19.2 block-tag asset",
                path.display(),
                entry.tag_id
            ));
        }
        validate_digest(
            &entry.source.git_blob_sha1,
            40,
            "block tag source git_blob_sha1",
        )?;

        let mut actual_dependencies = BTreeMap::new();
        for dependency in &entry.source.dependencies {
            validate_digest(
                &dependency.git_blob_sha1,
                40,
                "block tag dependency git_blob_sha1",
            )?;
            if actual_dependencies
                .insert(dependency.path.as_str(), dependency.git_blob_sha1.as_str())
                .is_some()
            {
                return Err(format!(
                    "{} tag '{}' repeats dependency source '{}'",
                    path.display(),
                    entry.tag_id,
                    dependency.path
                ));
            }
        }
        let expected_dependencies = expected_dependencies
            .iter()
            .copied()
            .collect::<BTreeMap<_, _>>();
        if actual_dependencies != expected_dependencies {
            return Err(format!(
                "{} tag '{}' dependency provenance differs from the pinned 1.19.2 tag closure",
                path.display(),
                entry.tag_id
            ));
        }

        let mut members = Vec::with_capacity(entry.members.len());
        let mut unique = BTreeSet::new();
        for member in entry.members {
            let block_id = NamespacedId::parse(&member)?;
            if block_id.to_string() != member || !unique.insert(block_id.clone()) {
                return Err(format!(
                    "{} tag '{}' contains a non-canonical or duplicate member '{}'",
                    path.display(),
                    entry.tag_id,
                    member
                ));
            }
            members.push(block_id);
        }
        let expected_members = expected_members
            .iter()
            .map(|member| NamespacedId::parse(member))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if unique != expected_members {
            return Err(format!(
                "{} tag '{}' membership differs from the pinned Minecraft 1.19.2 source tag closure",
                path.display(),
                entry.tag_id
            ));
        }
        registry.register_block_tag(tag_id, members)?;
    }

    if seen_tags != BTreeSet::from(["minecraft:dirt".to_owned(), "minecraft:logs".to_owned()]) {
        return Err(format!(
            "{} is missing a required pinned block tag",
            path.display()
        ));
    }
    Ok(())
}


/// Builds a narrowly scoped placement-only PillarBlock fallback from the decoded canonical
/// Minecraft state schema. Any missing or non-exact source schema deliberately falls back to
/// the generic Unclassified placeability path.
fn pinned_pillar_axis_placement_fallback(
    entry: &CatalogueEntry,
) -> Result<Option<BlockStateDefinition>, String> {
    if entry.status != MappingStatus::Unresolved {
        return Ok(None);
    }
    let block_id = NamespacedId::parse(&entry.block_id)?;
    if !super::behavior::is_pinned_pillar_identity(&block_id) {
        return Ok(None);
    }
    let Some(canonical) = entry.canonical_state.as_ref() else {
        return Ok(None);
    };
    if canonical.defaults_status != "decoded"
        || canonical.properties.len() != 1
        || canonical.default_properties.len() != 1
        || canonical.default_properties.get("axis").map(String::as_str) != Some("y")
        || canonical.state_id_range[1].checked_sub(canonical.state_id_range[0]) != Some(2)
        || canonical.state_id_range[0].checked_add(1) != Some(canonical.default_state_id)
    {
        return Ok(None);
    }
    let Some(axis) = canonical.properties.get("axis") else {
        return Ok(None);
    };
    let expected_values = vec!["x".to_owned(), "y".to_owned(), "z".to_owned()];
    if axis.property_type != "enum"
        || axis.allowed_values != expected_values
        || axis.default_value.as_deref() != Some("y")
        || axis.state_id_value_order != expected_values
        || axis.property_index != 0
    {
        return Ok(None);
    }

    let expected_axes = BTreeSet::from([
        "x".to_owned(),
        "y".to_owned(),
        "z".to_owned(),
    ]);
    let mut fallback = BlockStateDefinition::full_cube(&entry.block_id)?;
    fallback.properties.insert(
        "axis".to_owned(),
        StatePropertyDefinition::enumeration(
            expected_axes.iter().cloned(),
            Some("y".to_owned()),
        )?,
    );
    fallback.capabilities.behavior = BlockBehaviorHandler::AxisOrientedPlacement {
        axis_property: "axis".to_owned(),
        allowed_axes: expected_axes,
    };
    fallback.capabilities.model.default_texture = Some(FaceTextureMaps {
        albedo: Some("builtin://unresolved-voxel-block".to_owned()),
        ..FaceTextureMaps::default()
    });
    Ok(Some(fallback))
}


/// Builds the exact source-pinned GlazedTerracottaBlock placement-only fallback.
///
/// Only unresolved identities from the 16-registration cms cohort are eligible.
/// The decoded canonical state must contain the exact four facing values, state
/// ID order, property index, default and four-state range. Missing or drifted
/// evidence deliberately returns None so the caller installs the generic
/// empty-property Unclassified FullCube fallback.
fn pinned_glazed_terracotta_facing_placement_fallback(
    entry: &CatalogueEntry,
) -> Result<Option<BlockStateDefinition>, String> {
    if entry.status != MappingStatus::Unresolved {
        return Ok(None);
    }
    let block_id = NamespacedId::parse(&entry.block_id)?;
    if !super::behavior::is_pinned_glazed_terracotta_identity(&block_id) {
        return Ok(None);
    }
    let Some(canonical) = entry.canonical_state.as_ref() else {
        return Ok(None);
    };
    if canonical.defaults_status != "decoded"
        || canonical.properties.len() != 1
        || canonical.default_properties.len() != 1
        || canonical.default_properties.get("facing").map(String::as_str) != Some("north")
        || canonical.state_id_range[1].checked_sub(canonical.state_id_range[0]) != Some(3)
        || canonical.state_id_range[0] != canonical.default_state_id
    {
        return Ok(None);
    }

    let Some(facing) = canonical.properties.get("facing") else {
        return Ok(None);
    };
    let expected_values = vec![
        "north".to_owned(),
        "south".to_owned(),
        "west".to_owned(),
        "east".to_owned(),
    ];
    if facing.property_type != "enum"
        || facing.allowed_values != expected_values
        || facing.default_value.as_deref() != Some("north")
        || facing.state_id_value_order != expected_values
        || facing.property_index != 0
    {
        return Ok(None);
    }

    let expected_facings = BTreeSet::from([
        "east".to_owned(),
        "north".to_owned(),
        "south".to_owned(),
        "west".to_owned(),
    ]);
    let mut fallback = BlockStateDefinition::full_cube(&entry.block_id)?;
    fallback.properties.insert(
        "facing".to_owned(),
        StatePropertyDefinition::enumeration(
            expected_facings,
            Some("north".to_owned()),
        )?,
    );
    fallback.capabilities.behavior = BlockBehaviorHandler::Unclassified;
    fallback.capabilities.model.default_texture = Some(FaceTextureMaps {
        albedo: Some("builtin://unresolved-voxel-block".to_owned()),
        ..FaceTextureMaps::default()
    });
    Ok(Some(fallback))
}

pub fn load_block_catalogue(
    source: &str,
    context: CatalogueLoadContext<'_>,
) -> Result<LoadedBlockCatalogue, String> {
    load_block_catalogue_with_placement(source, context, false)
}

/// Loads the same canonical source catalogue with an additional placement-only runtime registry.
///
/// Source status, provenance, behavior dispositions, and behavior registration remain unchanged.
/// The extra registry definitions are used only by the playable world so every non-air identity
/// can be placed while source review and preview-only consumers retain the strict canonical loader.
pub fn load_placeable_block_catalogue(
    source: &str,
    context: CatalogueLoadContext<'_>,
) -> Result<LoadedBlockCatalogue, String> {
    load_block_catalogue_with_placement(source, context, true)
}

fn load_block_catalogue_with_placement(
    source: &str,
    context: CatalogueLoadContext<'_>,
    include_placement_fallbacks: bool,
) -> Result<LoadedBlockCatalogue, String> {
    let mut document: CatalogueDocument = serde_json::from_str(source)
        .map_err(|error| format!("block catalogue JSON is invalid: {error}"))?;

    if document.schema_version != VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION {
        return Err(format!(
            "unsupported voxel block catalogue schema_version {}; supported version is {}",
            document.schema_version, VOXEL_BLOCK_CATALOGUE_SCHEMA_VERSION
        ));
    }
    validate_digest(&document.source_archive_sha256, 64, "source_archive_sha256")?;
    if !document
        .source_archive_sha256
        .eq_ignore_ascii_case(SOURCE_ARCHIVE_SHA256)
    {
        return Err(
            "catalogue source archive SHA-256 does not match the audited local source pack"
                .to_owned(),
        );
    }
    let catalogue_id = NamespacedId::parse(&document.catalogue_id)?;
    if catalogue_id.to_string() != document.catalogue_id {
        return Err("catalogue_id must be a canonical namespaced identifier".to_owned());
    }
    if document.catalogue_id.trim().is_empty()
        || document.catalogue_id.trim() != document.catalogue_id
    {
        return Err("catalogue_id must be a non-empty canonical identifier".to_owned());
    }
    validate_target_reference(&document.target)?;
    let identity_inventory = validate_identity_inventory(&document.identity_inventory)?;
    apply_voxel_block_candidate_supplement(
        &context.data_root,
        &document.target,
        &mut document.entries,
    )?;

    let mut shapes = BTreeMap::new();
    for mut shape in document.shapes {
        let shape_id = NamespacedId::parse(&shape.shape_id)?;
        shape.shape_id = shape_id.to_string();
        shape.geometry.validate()?;
        if shapes.insert(shape_id.clone(), shape.geometry).is_some() {
            return Err(format!("duplicate collision shape ID '{}'", shape_id));
        }
    }

    let mut registry = BlockStateRegistry::new();
    let mut behavior_registry = BlockBehaviorRegistry::default();
    let mut statuses = BTreeMap::new();
    let mut entries = Vec::with_capacity(document.entries.len());
    for mut entry in document.entries {
        let block_id = NamespacedId::parse(&entry.block_id)?;
        entry.block_id = block_id.to_string();
        if !identity_inventory.contains(&entry.block_id) {
            return Err(format!(
                "{} is absent from the pinned target and project-source identity inventory",
                block_id
            ));
        }
        // Detect canonical aliases before validating or registering per-entry behavior. A
        // duplicate identity must not be reported as a secondary duplicate behavior handler.
        if statuses.insert(block_id.clone(), entry.status).is_some() {
            return Err(format!(
                "duplicate canonical block catalogue entry '{}'",
                block_id
            ));
        }
        validate_entry_identity_metadata(&entry, &block_id, &document.identity_inventory)?;
        let behavior_definition = entry
            .behavior_definition
            .clone()
            .ok_or_else(|| format!("{block_id} is missing its explicit behavior definition"))?;
        behavior_registry.register(block_id.clone(), behavior_definition.clone())?;
        if entry.reason.trim().is_empty()
            || entry.canonical_source.trim().is_empty()
            || entry.canonical_evidence.trim().is_empty()
        {
            return Err(format!(
                "{} requires a reason and explicit canonical source/evidence",
                block_id
            ));
        }

        if let Some(definition) = &entry.definition {
            if definition.block_id != block_id {
                return Err(format!(
                    "{} definition carries mismatched block ID {}",
                    block_id, definition.block_id
                ));
            }
            definition.validate()?;
            if definition.capabilities.behavior != behavior_definition.handler {
                return Err(format!(
                    "{block_id} runtime capability behavior handler disagrees with its catalogue behavior definition"
                ));
            }
        }

        let referenced_shape = match &entry.collision_shape_id {
            Some(shape_ref) => {
                let shape_id = NamespacedId::parse(shape_ref)?;
                if shape_id.to_string() != *shape_ref {
                    return Err(format!(
                        "{} has non-canonical collision shape reference '{}'",
                        block_id, shape_ref
                    ));
                }
                Some(shapes.get(&shape_id).ok_or_else(|| {
                    format!(
                        "{} references missing collision shape '{}'",
                        block_id, shape_id
                    )
                })?)
            }
            None => None,
        };
        if let (Some(definition), Some(shape)) = (&entry.definition, referenced_shape)
            && &definition.capabilities.collision != shape
        {
            return Err(format!(
                "{} collision metadata differs from referenced shape '{}'",
                block_id,
                entry.collision_shape_id.as_ref().expect("matched Some")
            ));
        }
        if entry
            .definition
            .as_ref()
            .is_some_and(|definition| definition.capabilities.collision != CollisionShape::None)
            && referenced_shape.is_none()
        {
            return Err(format!(
                "{} has collision geometry but no collision_shape_id",
                block_id
            ));
        }

        if let Some(handle) = &entry.material_handle {
            validate_material_reference(&block_id, handle, entry.definition.as_ref(), &context)?;
        }

        match entry.status {
            MappingStatus::Available => {
                let definition = entry.definition.clone().ok_or_else(|| {
                    format!(
                        "available mapping {} has no block-state definition",
                        block_id
                    )
                })?;
                let has_rendered_model = definition.capabilities.model.geometry.is_rendered()
                    || definition
                        .capabilities
                        .model_variants
                        .iter()
                        .any(|variant| variant.model.geometry.is_rendered());
                if has_rendered_model && entry.material_handle.is_none() {
                    return Err(format!(
                        "available rendered block {} has no required material_handle",
                        block_id
                    ));
                }
                validate_available_admission(
                    &block_id,
                    &entry,
                    &definition,
                    referenced_shape,
                    &context,
                )?;
                if behavior_registry
                    .registerable_definition(&block_id)
                    .is_none()
                {
                    return Err(format!(
                        "available mapping {} has a blocked or incomplete behavior definition",
                        block_id
                    ));
                }
                registry.register(definition)?;
            }
            MappingStatus::LocalOnly => {
                if entry.definition.is_none() || entry.material_handle.is_none() {
                    return Err(format!(
                        "local_only mapping {} must retain its definition and material provenance",
                        block_id
                    ));
                }
            }
            MappingStatus::Unresolved
            | MappingStatus::Incompatible
            | MappingStatus::Unsupported => {
                if entry.definition.is_some()
                    && entry.material_handle.is_none()
                    && entry.definition.as_ref().is_some_and(|definition| {
                        definition.capabilities.model.geometry.is_rendered()
                    })
                {
                    // Incomplete candidates may retain semantics while explicitly lacking a material.
                }
            }
        }

        // Placement-only definitions are requested by the playable runtime, never by source
        // inspection or render-preview consumers. Source status and behavior admission remain
        // independent from basic placement availability.
        if include_placement_fallbacks {
            let air_id = NamespacedId::parse("minecraft:air")?;
            if block_id != air_id && registry.definition(&block_id).is_none() {
            // Only explicitly LocalOnly mappings may contribute their source-backed definition
            // to the playable registry. Unresolved/incompatible/unsupported candidates always
            // use the generic placement fallback, even if they retain partial source descriptors.
            let source_definition = (entry.status == MappingStatus::LocalOnly)
                .then_some(entry.definition.as_ref())
                .flatten()
                .filter(|definition| {
                    definition.capabilities.interactions.placeable
                        && matches!(
                            &definition.capabilities.behavior,
                            BlockBehaviorHandler::Static
                        )
                        && entry.material_handle.is_some()
                        && behavior_registry.registerable_definition(&block_id).is_some()
                });
            if let Some(definition) = source_definition {
                registry.register(definition.clone())?;
            } else if let Some(fallback) = pinned_pillar_axis_placement_fallback(&entry)? {
                // This registry entry gains only the source-proven placement-state transform.
                // The original behavior disposition was already registered above and remains
                // untouched, so ticks and lifecycle events are not admitted by this fallback.
                registry.register_placeable_pillar_axis_fallback(fallback)?;
            } else if let Some(fallback) =
                pinned_glazed_terracotta_facing_placement_fallback(&entry)?
            {
                // Keep the original behavior descriptor and mapping status separate. This
                // fallback adds only the source-proven facing property to the placement registry.
                registry.register_placeable_glazed_terracotta_facing_fallback(fallback)?;
            } else {
                let mut fallback = BlockStateDefinition::full_cube(&entry.block_id)?;
                fallback.capabilities.behavior = BlockBehaviorHandler::Unclassified;
                fallback.capabilities.model.default_texture = Some(FaceTextureMaps {
                    albedo: Some("builtin://unresolved-voxel-block".to_owned()),
                    ..FaceTextureMaps::default()
                });
                registry.register_placeable_unclassified(fallback)?;
            }
            }
        }
        entries.push(entry);
    }

    if include_placement_fallbacks {
        let air_id = NamespacedId::parse("minecraft:air")?;
        let expected_placeable = entries
            .iter()
            .filter(|entry| entry.block_id != air_id.to_string())
            .count();
        let registered_placeable = entries
            .iter()
            .filter(|entry| {
                entry.block_id != air_id.to_string()
                    && NamespacedId::parse(&entry.block_id)
                        .ok()
                        .and_then(|id| registry.definition(&id))
                        .is_some_and(|definition| definition.capabilities.interactions.placeable)
            })
            .count();
        if registered_placeable != expected_placeable {
            return Err(format!(
                "voxel placement admission covers {registered_placeable}/{expected_placeable} non-air catalogue identities"
            ));
        }
    }

    let present_ids: BTreeSet<_> = statuses.keys().map(ToString::to_string).collect();
    let missing_ids: Vec<_> = identity_inventory
        .difference(&present_ids)
        .cloned()
        .collect();
    if !missing_ids.is_empty() {
        return Err(format!(
            "catalogue is missing {} canonical identity entries (first missing: {})",
            missing_ids.len(),
            missing_ids[0]
        ));
    }

    entries.sort_by(|left, right| left.block_id.cmp(&right.block_id));
    // Data and asset roots are independently configurable. The tag manifest belongs
    // to the active data root and must not follow an overridden texture/assets directory.
    load_pinned_block_tags(&context.data_root, &mut registry)?;
    let shape_table = CollisionShapeTable::from_registry(&registry)?;
    Ok(LoadedBlockCatalogue {
        catalogue_id: document.catalogue_id,
        source_archive_sha256: document.source_archive_sha256,
        registry,
        behavior_registry,
        shape_table,
        ordered_entries: entries,
        statuses,
        shape_definitions: shapes,
    })
}

fn apply_voxel_block_candidate_supplement(
    data_root: &Path,
    catalogue_target: &TargetReference,
    entries: &mut [CatalogueEntry],
) -> Result<(), String> {
    const SUPPLEMENT_NAME: &str = "voxel_block_candidates.json";
    let path = data_root.join(SUPPLEMENT_NAME);
    let source = match std::fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "could not read optional candidate supplement {}: {error}",
                path.display()
            ));
        }
    };
    let supplement: VoxelBlockCandidateSupplement = serde_json::from_str(&source)
        .map_err(|error| format!("invalid {}: {error}", path.display()))?;
    if supplement.schema_version != 1 {
        return Err(format!(
            "{} schema version {} is unsupported",
            path.display(),
            supplement.schema_version
        ));
    }
    validate_target_reference(&supplement.target)?;
    if supplement.target.minecraft_version != catalogue_target.minecraft_version
        || !supplement
            .target
            .client_jar_sha1
            .eq_ignore_ascii_case(&catalogue_target.client_jar_sha1)
        || !supplement
            .target
            .client_jar_sha256
            .eq_ignore_ascii_case(&catalogue_target.client_jar_sha256)
        || !supplement
            .target
            .prismarine_blocks_sha256
            .eq_ignore_ascii_case(&catalogue_target.prismarine_blocks_sha256)
    {
        return Err(format!(
            "{} target does not match the main canonical block catalogue",
            path.display()
        ));
    }
    if supplement.entries.is_empty() {
        return Err(format!(
            "{} must contain at least one candidate descriptor",
            path.display()
        ));
    }

    let mut seen = BTreeSet::new();
    for candidate in supplement.entries {
        let parsed = NamespacedId::parse(&candidate.block_id)?;
        if parsed.to_string() != candidate.block_id || !seen.insert(candidate.block_id.clone()) {
            return Err(format!(
                "{} contains a duplicate or non-canonical candidate ID '{}'",
                path.display(),
                candidate.block_id
            ));
        }
        if candidate.status != MappingStatus::Unresolved {
            return Err(format!(
                "{} candidate '{}' must remain unresolved until full admission evidence exists",
                path.display(),
                candidate.block_id
            ));
        }
        let Some(base) = entries
            .iter_mut()
            .find(|entry| entry.block_id == candidate.block_id)
        else {
            return Err(format!(
                "{} candidate '{}' is absent from the main identity inventory",
                path.display(),
                candidate.block_id
            ));
        };
        if base.status != MappingStatus::Unresolved
            || candidate.canonical_source != base.canonical_source
            || candidate.canonical_evidence != base.canonical_evidence
            || candidate.canonical_state != base.canonical_state
            || candidate.source_behavior != base.source_behavior
            || candidate.target_semantics != base.target_semantics
            || candidate.source_pack_override != base.source_pack_override
            || candidate.source_pack_state != base.source_pack_state
        {
            return Err(format!(
                "{} candidate '{}' attempts to override canonical source identity or target semantics",
                path.display(),
                candidate.block_id
            ));
        }
        if candidate.definition.is_none() || candidate.material_handle.is_none() {
            return Err(format!(
                "{} candidate '{}' must provide a bounded runtime descriptor and project material handle",
                path.display(),
                candidate.block_id
            ));
        }
        *base = candidate;
    }
    Ok(())
}

fn validate_identity_inventory(inventory: &IdentityInventory) -> Result<BTreeSet<String>, String> {
    let mut ids = BTreeSet::new();
    for (label, values, expected_namespace) in [
        (
            "minecraft_1_19_2_block_ids",
            &inventory.minecraft_1_19_2_block_ids,
            "minecraft",
        ),
        (
            "bigglobe_3_12_0_registered_block_ids",
            &inventory.bigglobe_3_12_0_registered_block_ids,
            "bigglobe",
        ),
        (
            "incompatible_source_block_ids",
            &inventory.incompatible_source_block_ids,
            "minecraft",
        ),
    ] {
        for value in values {
            let parsed = NamespacedId::parse(value)
                .map_err(|error| format!("{label} contains invalid ID '{value}': {error}"))?;
            if parsed.to_string() != *value
                || value.split_once(':').map(|(namespace, _)| namespace) != Some(expected_namespace)
            {
                return Err(format!(
                    "{label} contains non-canonical or wrongly namespaced ID '{value}'"
                ));
            }
            if !ids.insert(value.clone()) {
                return Err(format!(
                    "identity inventory contains duplicate or overlapping block ID '{value}'"
                ));
            }
        }
    }

    let evidence = &inventory.evidence;
    for (field, expected) in [
        ("target_inventory_sha256", TARGET_PRISMARINE_SHA256),
        ("target_client_sha1", TARGET_CLIENT_SHA1),
        ("target_client_sha256", TARGET_CLIENT_SHA256),
        ("source_archive_sha256", SOURCE_ARCHIVE_SHA256),
    ] {
        let actual = evidence
            .get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("identity inventory evidence is missing {field}"))?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "identity inventory evidence {field} does not match the pinned source"
            ));
        }
    }
    if evidence.get("bigglobe_version").and_then(Value::as_str) != Some("3.12.0") {
        return Err("identity inventory must pin Big Globe 3.12.0".to_owned());
    }
    let registered_count = evidence
        .get("bigglobe_registration_count")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            "identity inventory evidence is missing Big Globe registration count".to_owned()
        })?;
    if registered_count != inventory.bigglobe_3_12_0_registered_block_ids.len() as u64 {
        return Err(
            "Big Globe registration count differs from the registered custom ID inventory"
                .to_owned(),
        );
    }
    if !evidence
        .get("reconciliation_inputs")
        .and_then(Value::as_array)
        .is_some_and(|inputs| !inputs.is_empty())
    {
        return Err("identity inventory has no pinned reconciliation input hashes".to_owned());
    }
    Ok(ids)
}

fn validate_entry_identity_metadata(
    entry: &CatalogueEntry,
    block_id: &NamespacedId,
    inventory: &IdentityInventory,
) -> Result<(), String> {
    let id = block_id.to_string();
    let is_vanilla = inventory.minecraft_1_19_2_block_ids.contains(&id);
    let is_bigglobe = inventory.bigglobe_3_12_0_registered_block_ids.contains(&id);
    let is_incompatible_source = inventory.incompatible_source_block_ids.contains(&id);

    validate_catalogue_source_evidence(
        entry,
        &id,
        is_vanilla,
        is_bigglobe,
        is_incompatible_source,
    )?;

    if is_vanilla {
        let canonical = entry
            .canonical_state
            .as_ref()
            .ok_or_else(|| format!("{id} is missing its complete pinned canonical state domain"))?;
        validate_canonical_state(block_id, canonical)?;
        if entry.source_pack_state.is_some() {
            return Err(format!(
                "{id} is a vanilla target block and cannot carry Big Globe custom state metadata"
            ));
        }
        if let Some(definition) = &entry.definition {
            if definition.properties.len() != canonical.properties.len() {
                return Err(format!(
                    "{id} runtime definition property names differ from its canonical target domain"
                ));
            }
            for (name, property) in &canonical.properties {
                let runtime = definition.properties.get(name).ok_or_else(|| {
                    format!("{id} runtime definition is missing canonical property '{name}'")
                })?;
                let allowed_values: BTreeSet<_> = property.allowed_values.iter().cloned().collect();
                if runtime.allowed_values != allowed_values
                    || runtime.default_value != property.default_value
                {
                    return Err(format!(
                        "{id} runtime definition domain/default differs from canonical property '{name}'"
                    ));
                }
            }
        }
    } else if is_bigglobe {
        if entry.canonical_state.is_some() {
            return Err(format!(
                "{id} is a custom Big Globe block and cannot claim a vanilla canonical state record"
            ));
        }
        let source_state = entry
            .source_pack_state
            .as_ref()
            .ok_or_else(|| format!("{id} is missing verified Big Globe registration provenance"))?;
        if entry.status != MappingStatus::Unresolved
            || entry.definition.is_some()
            || entry.material_handle.is_some()
            || entry.collision_shape_id.is_some()
        {
            return Err(format!(
                "{id} custom source block must remain unresolved until its full state and runtime descriptors are verified"
            ));
        }
        if source_state.get("kind").and_then(Value::as_str)
            != Some("registered_bigglobe_3_12_0_block")
            || source_state
                .get("default_state_status")
                .and_then(Value::as_str)
                != Some("not_verified")
            || source_state
                .get("registration_status")
                .and_then(Value::as_str)
                != Some("verified_register_call_and_field_binding")
        {
            return Err(format!(
                "{id} custom source registration/default-state evidence is incomplete"
            ));
        }
        if entry.source_pack_override.is_some() {
            return Err(format!(
                "{id} custom block cannot carry a vanilla source override"
            ));
        }
    } else if is_incompatible_source {
        if entry.status != MappingStatus::Incompatible
            || entry.canonical_state.is_some()
            || entry.source_pack_state.is_some()
            || entry.source_pack_override.is_none()
        {
            return Err(format!(
                "{id} incompatible source-only ID must remain explicitly incompatible without a target state alias"
            ));
        }
    } else {
        return Err(format!(
            "{id} is not present in any canonical identity inventory partition"
        ));
    }

    if entry.canonical_state.is_some() && !is_vanilla {
        return Err(format!(
            "{id} has canonical vanilla state metadata outside the vanilla inventory"
        ));
    }
    Ok(())
}

fn validate_catalogue_source_evidence(
    entry: &CatalogueEntry,
    block_id: &str,
    is_vanilla: bool,
    is_bigglobe: bool,
    is_incompatible_source: bool,
) -> Result<(), String> {
    let evidence = entry.source_behavior.as_ref().ok_or_else(|| {
        format!("{block_id} is missing its structured source behavior disposition")
    })?;
    validate_digest(
        &evidence.evidence_sha256,
        64,
        "source_behavior.evidence_sha256",
    )?;
    for (label, values) in [
        ("handler_families", &evidence.handler_families),
        (
            "source_class_capability_families",
            &evidence.source_class_capability_families,
        ),
        (
            "source_interface_capability_families",
            &evidence.source_interface_capability_families,
        ),
        ("lifecycle_method_names", &evidence.lifecycle_method_names),
    ] {
        let unique: BTreeSet<_> = values.iter().collect();
        if unique.len() != values.len() || values.iter().any(|value| value.trim().is_empty()) {
            return Err(format!(
                "{block_id} source behavior {label} contains empty or duplicate entries"
            ));
        }
    }
    if evidence.review_status.trim().is_empty() {
        return Err(format!(
            "{block_id} source behavior evidence has no review status"
        ));
    }

    let behavior = entry
        .behavior_definition
        .as_ref()
        .ok_or_else(|| format!("{block_id} is missing its explicit target behavior definition"))?;
    behavior.validate()?;

    if is_vanilla {
        let state_properties = entry
            .canonical_state
            .as_ref()
            .map(|canonical| {
                canonical
                    .properties
                    .iter()
                    .map(|(name, property)| {
                        (
                            name.clone(),
                            StatePropertyDefinition {
                                allowed_values: property.allowed_values.iter().cloned().collect(),
                                default_value: property.default_value.clone(),
                            },
                        )
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let id = NamespacedId::parse(block_id)?;
        let support = entry
            .definition
            .as_ref()
            .map(|definition| definition.capabilities.support.clone())
            .unwrap_or_else(|| behavior_support_rule(&behavior.handler));
        behavior
            .handler
            .validate(&id, &state_properties, &support)?;

        match evidence.classification {
            SourceBehaviorClassification::Static => {
                if behavior.disposition != BehaviorDisposition::Static
                    || !matches!(behavior.handler, BlockBehaviorHandler::Static)
                    || !behavior.blockers.is_empty()
                {
                    return Err(format!(
                        "{block_id} static source behavior must be explicitly static"
                    ));
                }
            }
            SourceBehaviorClassification::Dynamic => {
                match behavior.disposition {
                    BehaviorDisposition::Blocked => {
                        if behavior.is_registerable()
                            || !behavior.handler.has_blocker()
                            || behavior.blockers.is_empty()
                        {
                            return Err(format!(
                                "{block_id} blocked dynamic behavior requires named lifecycle dependencies"
                            ));
                        }
                    }
                    BehaviorDisposition::Implemented => {
                        validate_dynamic_flower_behavior_implementation(
                            entry, block_id, evidence, behavior,
                        )?;
                    }
                    _ => {
                        return Err(format!(
                            "{block_id} dynamic source behavior must be implemented or explicitly blocked"
                        ));
                    }
                }

                let source_families: BTreeSet<_> = evidence
                    .handler_families
                    .iter()
                    .chain(evidence.source_class_capability_families.iter())
                    .chain(evidence.source_interface_capability_families.iter())
                    .map(String::as_str)
                    .collect();
                for family in [
                    "gravity_falling_block",
                    "axis_oriented_placement",
                    "leaf_distance_and_decay",
                    "living_surface_spread",
                    "crop_growth",
                    "support_attached_light_emitter",
                ] {
                    let source_requires_handler = source_families.contains(family);
                    let catalogue_has_handler =
                        behavior_has_typed_family_handler(&behavior.handler, family);
                    if source_requires_handler != catalogue_has_handler {
                        return Err(format!(
                            "{block_id} behavior handler mapping for source family '{family}' is incomplete or unsupported"
                        ));
                    }
                }
            }
            _ => {
                return Err(format!(
                    "{block_id} has an invalid vanilla source behavior classification"
                ));
            }
        }

        if evidence.evidence_path
            != "target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json"
            || !evidence
                .evidence_sha256
                .eq_ignore_ascii_case(TARGET_BEHAVIOR_MATRIX_SHA256)
        {
            return Err(format!(
                "{block_id} behavior evidence does not match the pinned 1.19.2 matrix"
            ));
        }
        if evidence
            .source_class_name
            .as_deref()
            .is_none_or(str::is_empty)
        {
            return Err(format!(
                "{block_id} source behavior class mapping is incomplete"
            ));
        }
        if evidence.classification == SourceBehaviorClassification::Dynamic
            && evidence.handler_families.is_empty()
            && evidence.source_class_capability_families.is_empty()
            && evidence.source_interface_capability_families.is_empty()
        {
            return Err(format!(
                "{block_id} dynamic behavior has no source handler/capability family"
            ));
        }

        let target = entry
            .target_semantics
            .as_ref()
            .ok_or_else(|| format!("{block_id} is missing pinned light/mining/drop semantics"))?;
        validate_target_semantics(block_id, target)?;
        if let Some(definition) = &entry.definition {
            let expected_tools = target
                .harvest_tool_item_ids
                .as_ref()
                .map(|ids| ids.iter().map(|id| (*id, true)).collect::<BTreeMap<_, _>>())
                .unwrap_or_default();
            let expected_mining = BlockMiningProperties {
                hardness: Some(target.hardness),
                blast_resistance: Some(target.blast_resistance),
                diggable: Some(target.diggable),
                harvest_tools: expected_tools,
                drop_item_numeric_ids: target.drop_item_numeric_ids.clone(),
                material: Some(target.material.clone()),
            };
            if definition.capabilities.light
                != (BlockLightProperties {
                    emitted: target.emitted_block_light,
                    filter: target.block_light_filter,
                })
                || definition.capabilities.mining != expected_mining
                || definition.capabilities.behavior != behavior.handler
            {
                return Err(format!(
                    "{block_id} runtime definition light/mining/behavior disagrees with pinned target semantics"
                ));
            }
        }
    } else if is_bigglobe {
        behavior.handler.validate(
            &NamespacedId::parse(block_id)?,
            &BTreeMap::new(),
            &BlockSupportRule::None,
        )?;
        if behavior.disposition != BehaviorDisposition::Blocked
            || (!behavior_has_blocker(&behavior.handler) && behavior.blockers.is_empty())
        {
            return Err(format!(
                "{block_id} custom Big Globe behavior must be blocked by unresolved class/state evidence"
            ));
        }
        if evidence.classification != SourceBehaviorClassification::Unresolved
            || evidence.evidence_path
                != "target/voxel-catalogue-reference/bigglobe-block-semantics.json"
            || !evidence
                .evidence_sha256
                .eq_ignore_ascii_case(BIGGLOBE_BLOCK_SEMANTICS_SHA256)
            || entry.target_semantics.is_some()
        {
            return Err(format!(
                "{block_id} Big Globe behavior must remain explicitly unresolved"
            ));
        }
    } else if is_incompatible_source {
        behavior.handler.validate(
            &NamespacedId::parse(block_id)?,
            &BTreeMap::new(),
            &BlockSupportRule::None,
        )?;
        if behavior.disposition != BehaviorDisposition::Unsupported
            || !matches!(behavior.handler, BlockBehaviorHandler::Unsupported { .. })
            || !behavior.blockers.is_empty()
        {
            return Err(format!(
                "{block_id} incompatible source behavior must be explicitly unsupported"
            ));
        }
        if evidence.classification != SourceBehaviorClassification::Incompatible
            || evidence.evidence_path
                != "target/voxel-catalogue-reference/miejojo-source-pack-audit-v2.json"
            || !evidence
                .evidence_sha256
                .eq_ignore_ascii_case(SOURCE_OVERRIDE_AUDIT_SHA256)
            || entry.target_semantics.is_some()
        {
            return Err(format!(
                "{block_id} incompatible source identity has an invalid behavior disposition"
            ));
        }
    } else {
        return Err(format!("{block_id} has no source evidence partition"));
    }
    Ok(())
}

/// The pinned 1.19.2 FlowerBlock lifecycle is covered by two existing canonical paths:
/// canPlaceAt is enforced by the owner's atomic placement support check, while
/// getStateForNeighborUpdate is handled by the owner-event PlantSupport reducer.
/// Keep this allowlist narrow; other dynamic classes require their own source/method mapping.
fn validate_dynamic_flower_behavior_implementation(
    entry: &CatalogueEntry,
    block_id: &str,
    evidence: &SourceBehaviorEvidence,
    behavior: &BlockBehaviorDefinition,
) -> Result<(), String> {
    if evidence.source_class_name.as_deref() != Some("net.minecraft.block.FlowerBlock") {
        return Err(format!(
            "{block_id} has no implemented target mapping for dynamic source class {:?}",
            evidence.source_class_name
        ));
    }

    let expected_families = BTreeSet::from(["neighbor_updates", "placement_and_support"]);
    let actual_families: BTreeSet<_> = evidence
        .handler_families
        .iter()
        .map(String::as_str)
        .collect();
    let actual_methods: BTreeSet<_> = evidence
        .lifecycle_method_names
        .iter()
        .map(String::as_str)
        .collect();
    let expected_methods = BTreeSet::from(["canPlaceAt", "getStateForNeighborUpdate"]);
    if actual_families != expected_families
        || !evidence.source_class_capability_families.is_empty()
        || !evidence.source_interface_capability_families.is_empty()
        || actual_methods != expected_methods
    {
        return Err(format!(
            "{block_id} FlowerBlock lifecycle evidence differs from the implemented support contract"
        ));
    }

    let expected_support = BlockSupportRule::AnyOf {
        rules: vec![
            BlockSupportRule::BlockTag {
                tag: NamespacedId::parse("minecraft:dirt")?,
            },
            BlockSupportRule::BlockIds {
                ids: vec![NamespacedId::parse("minecraft:farmland")?],
            },
        ],
    };
    let definition = entry.definition.as_ref().ok_or_else(|| {
        format!("{block_id} FlowerBlock implementation requires a canonical block definition")
    })?;
    if definition.capabilities.support != expected_support {
        return Err(format!(
            "{block_id} FlowerBlock definition must declare the pinned dirt-tag OR farmland support rule"
        ));
    }
    match &behavior.handler {
        BlockBehaviorHandler::PlantSupport { support } if *support == expected_support => Ok(()),
        _ => Err(format!(
            "{block_id} FlowerBlock implementation requires exactly one matching PlantSupport handler"
        )),
    }
}

fn behavior_has_blocker(handler: &BlockBehaviorHandler) -> bool {
    handler.has_blocker()
}

fn behavior_has_typed_family_handler(handler: &BlockBehaviorHandler, family: &str) -> bool {
    let direct_match = match (family, handler) {
        ("gravity_falling_block", BlockBehaviorHandler::Gravity { .. }) => true,
        ("axis_oriented_placement", BlockBehaviorHandler::AxisOrientedPlacement { .. }) => true,
        ("leaf_distance_and_decay", BlockBehaviorHandler::LeafDistanceDecay { .. }) => true,
        ("living_surface_spread", BlockBehaviorHandler::SpreadableSurface { .. }) => true,
        ("crop_growth", BlockBehaviorHandler::CropGrowth { .. }) => true,
        (
            "support_attached_light_emitter",
            BlockBehaviorHandler::PlantSupport {
                support: BlockSupportRule::AttachedFace,
            },
        ) => true,
        _ => false,
    };
    direct_match
        || match handler {
            BlockBehaviorHandler::Composite { handlers } => handlers
                .iter()
                .any(|handler| behavior_has_typed_family_handler(handler, family)),
            _ => false,
        }
}

fn behavior_support_rule(handler: &BlockBehaviorHandler) -> BlockSupportRule {
    match handler {
        BlockBehaviorHandler::PlantSupport { support } => support.clone(),
        BlockBehaviorHandler::Composite { handlers } => handlers
            .iter()
            .find_map(|handler| match handler {
                BlockBehaviorHandler::PlantSupport { support } => Some(support.clone()),
                BlockBehaviorHandler::Composite { .. } => None,
                _ => None,
            })
            .unwrap_or(BlockSupportRule::None),
        _ => BlockSupportRule::None,
    }
}

fn validate_target_semantics(
    block_id: &str,
    target: &TargetBlockSemanticsEvidence,
) -> Result<(), String> {
    if target.emitted_block_light > 15 || target.block_light_filter > 15 {
        return Err(format!(
            "{block_id} pinned light values must be in the range 0..=15"
        ));
    }
    if !target.hardness.is_finite()
        || (target.hardness < 0.0 && target.diggable)
        || !target.blast_resistance.is_finite()
        || target.blast_resistance < 0.0
    {
        return Err(format!(
            "{block_id} pinned mining values are invalid or contradict diggability"
        ));
    }
    if target.material.trim().is_empty()
        || target.collision_selection_status.trim().is_empty()
        || target.physical_properties_status.trim().is_empty()
    {
        return Err(format!(
            "{block_id} pinned target capability evidence is incomplete"
        ));
    }
    for (label, values) in [
        (
            "harvest_tool_item_ids",
            target.harvest_tool_item_ids.as_ref(),
        ),
        ("drop_item_numeric_ids", Some(&target.drop_item_numeric_ids)),
    ] {
        if let Some(values) = values {
            if values.contains(&0) || values.iter().collect::<BTreeSet<_>>().len() != values.len() {
                return Err(format!(
                    "{block_id} {label} contains zero or duplicate item IDs"
                ));
            }
        }
    }
    Ok(())
}

fn validate_canonical_state(
    block_id: &NamespacedId,
    canonical: &CanonicalBlockState,
) -> Result<(), String> {
    let [min_state, max_state] = canonical.state_id_range;
    if min_state > max_state
        || canonical.default_state_id < min_state
        || canonical.default_state_id > max_state
    {
        return Err(format!(
            "{block_id} canonical default state ID is outside its declared state range"
        ));
    }
    if canonical.defaults_status != "decoded" {
        return Err(format!(
            "{block_id} canonical default state is not independently decoded"
        ));
    }

    let mut cardinality = 1_u64;
    let mut property_indices = BTreeSet::new();
    let mut decoded_defaults = BTreeMap::new();
    for (name, property) in &canonical.properties {
        if name.trim().is_empty()
            || property.property_type.trim().is_empty()
            || name.bytes().any(|byte| {
                !(byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'_' | b'.' | b'-' | b'/'))
            })
        {
            return Err(format!(
                "{block_id} has an empty or malformed canonical property name/type"
            ));
        }
        if !matches!(property.property_type.as_str(), "bool" | "enum" | "int") {
            return Err(format!(
                "{block_id} canonical property '{name}' has unknown type '{}'",
                property.property_type
            ));
        }
        if property.allowed_values.is_empty() {
            return Err(format!(
                "{block_id} canonical property '{name}' has no allowed values"
            ));
        }
        let allowed: BTreeSet<_> = property.allowed_values.iter().cloned().collect();
        if allowed.len() != property.allowed_values.len()
            || property.allowed_values.iter().any(|value| {
                value.trim().is_empty()
                    || value.trim() != value
                    || value.bytes().any(|byte| {
                        !(byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'_' | b'.' | b'-' | b'/'))
                    })
            })
        {
            return Err(format!(
                "{block_id} canonical property '{name}' has duplicate or malformed allowed values"
            ));
        }
        if property.property_type == "bool"
            && allowed != BTreeSet::from(["false".to_owned(), "true".to_owned()])
        {
            return Err(format!(
                "{block_id} boolean property '{name}' must allow exactly false and true"
            ));
        }
        if property.state_id_value_order.len() != allowed.len()
            || property
                .state_id_value_order
                .iter()
                .collect::<BTreeSet<_>>()
                != allowed.iter().collect::<BTreeSet<_>>()
        {
            return Err(format!(
                "{block_id} canonical property '{name}' state-ID order is not a permutation of its allowed values"
            ));
        }
        let default = property.default_value.as_ref().ok_or_else(|| {
            format!("{block_id} canonical property '{name}' has no decoded default value")
        })?;
        if !allowed.contains(default) {
            return Err(format!(
                "{block_id} canonical property '{name}' default is outside its allowed values"
            ));
        }
        cardinality = cardinality
            .checked_mul(allowed.len() as u64)
            .ok_or_else(|| format!("{block_id} canonical state cardinality overflows"))?;
        if !property_indices.insert(property.property_index) {
            return Err(format!(
                "{block_id} has duplicate canonical property index {}",
                property.property_index
            ));
        }
        decoded_defaults.insert(name.clone(), default.clone());
    }
    let expected_indices: BTreeSet<_> = (0..canonical.properties.len() as u32).collect();
    if property_indices != expected_indices {
        return Err(format!(
            "{block_id} canonical property indices are not contiguous from zero"
        ));
    }
    let state_span = u64::from(max_state) - u64::from(min_state) + 1;
    if cardinality != state_span {
        return Err(format!(
            "{block_id} canonical property cardinality {cardinality} differs from state-ID span {state_span}"
        ));
    }
    if decoded_defaults != canonical.default_properties {
        return Err(format!(
            "{block_id} default_properties do not exactly match its per-property defaults"
        ));
    }

    let mut state_offset = canonical.default_state_id - min_state;
    let mut properties_by_state_index: Vec<_> = canonical.properties.iter().collect();
    properties_by_state_index
        .sort_by_key(|(_, property)| std::cmp::Reverse(property.property_index));
    for (name, property) in properties_by_state_index {
        let value_index = state_offset as usize % property.state_id_value_order.len();
        state_offset /= property.state_id_value_order.len() as u32;
        if property.default_value.as_deref()
            != Some(property.state_id_value_order[value_index].as_str())
        {
            return Err(format!(
                "{block_id} property '{name}' default does not decode from its pinned default state ID"
            ));
        }
    }
    if state_offset != 0 {
        return Err(format!(
            "{block_id} default state ID leaves a non-zero mixed-radix remainder"
        ));
    }
    Ok(())
}

fn validate_target_reference(target: &TargetReference) -> Result<(), String> {
    if target.minecraft_version != TARGET_MINECRAFT_VERSION {
        return Err(format!(
            "catalogue targets Minecraft {}, expected pinned target {}",
            target.minecraft_version, TARGET_MINECRAFT_VERSION
        ));
    }
    if !target
        .client_jar_sha1
        .eq_ignore_ascii_case(TARGET_CLIENT_SHA1)
    {
        return Err(
            "catalogue Minecraft client SHA-1 does not match the pinned 1.19.2 client".to_owned(),
        );
    }
    if !target
        .client_jar_sha256
        .eq_ignore_ascii_case(TARGET_CLIENT_SHA256)
    {
        return Err(
            "catalogue Minecraft client SHA-256 does not match the pinned client".to_owned(),
        );
    }
    if !target
        .prismarine_blocks_sha256
        .eq_ignore_ascii_case(TARGET_PRISMARINE_SHA256)
    {
        return Err(
            "catalogue supplementary block-data SHA-256 does not match the pinned file".to_owned(),
        );
    }
    Ok(())
}

fn validate_digest(value: &str, length: usize, field: &str) -> Result<(), String> {
    if value.len() != length || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!(
            "{field} must be exactly {length} hexadecimal characters"
        ));
    }
    Ok(())
}

fn evidence_field<'a>(evidence: &'a str, field: &str) -> Option<&'a str> {
    let mut matching_values = evidence.split(';').filter_map(|part| {
        let (name, value) = part.trim().split_once('=')?;
        (name.trim() == field).then_some(value.trim().trim_end_matches('.'))
    });
    let value = matching_values.next()?;
    matching_values.next().is_none().then_some(value)
}

fn validate_available_admission(
    block_id: &NamespacedId,
    entry: &CatalogueEntry,
    definition: &BlockStateDefinition,
    collision_shape: Option<&CollisionShape>,
    context: &CatalogueLoadContext<'_>,
) -> Result<(), String> {
    if entry.canonical_source != "pinned_minecraft_1_19_2_block_index" {
        return Err(format!(
            "available mapping {block_id} requires pinned Minecraft 1.19.2 canonical provenance"
        ));
    }
    let collision_shape = collision_shape.ok_or_else(|| {
        format!(
            "available mapping {block_id} requires an explicit collision_shape_id (including an explicit none-shape record)"
        )
    })?;

    let evidence = entry.canonical_evidence.as_str();
    for (field, expected) in [
        (
            "canonical_identity_status",
            "verified_against_pinned_prismarine_data_and_mojang_client_jar",
        ),
        ("target_blockstate_present", "true"),
    ] {
        if evidence_field(evidence, field) != Some(expected) {
            return Err(format!(
                "available mapping {block_id} requires canonical_evidence {field}={expected}"
            ));
        }
    }
    let target_behavior_classification = evidence_field(evidence, "target_behavior_classification");
    if target_behavior_classification != Some("static") {
        return Err(format!(
            "available mapping {block_id} requires target_behavior_classification=static because runtime lifecycle handlers are not represented (found {target_behavior_classification:?})"
        ));
    }
    if !matches!(
        evidence_field(evidence, "model_dependency_status"),
        Some("official_blockstate_models_resolved" | "source_pack_override_models_resolved")
    ) {
        return Err(format!(
            "available mapping {block_id} requires resolved target model dependencies in canonical_evidence"
        ));
    }
    if evidence_field(evidence, "target_texture_dependency_status")
        != Some("project_material_sources_and_compiled_manifest_verified")
    {
        return Err(format!(
            "available mapping {block_id} requires verified target texture dependencies and compiled manifest evidence"
        ));
    }
    if evidence_field(evidence, "target_visual_state_coverage") != Some("complete") {
        return Err(format!(
            "available mapping {block_id} requires complete target visual state coverage evidence"
        ));
    }
    if evidence_field(evidence, "target_render_acceptance_status")
        != Some("offscreen_gpu_readback_verified")
    {
        return Err(format!(
            "available mapping {block_id} requires target_render_acceptance_status=offscreen_gpu_readback_verified"
        ));
    }
    let expected_render_candidate_id = block_id.to_string();
    if evidence_field(evidence, "target_render_acceptance_candidate_id")
        != Some(expected_render_candidate_id.as_str())
    {
        return Err(format!(
            "available mapping {block_id} requires target_render_acceptance_candidate_id={expected_render_candidate_id} matching the admitted block identity"
        ));
    }
    let target_model_root_count = evidence_field(evidence, "target_model_root_count")
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|count| *count > 0)
        .ok_or_else(|| {
            format!("available mapping {block_id} requires a positive target_model_root_count")
        })?;
    let runtime_model_variant_count = definition.capabilities.model_variants.len().max(1);
    if target_model_root_count != runtime_model_variant_count {
        return Err(format!(
            "available mapping {block_id} target model root count {target_model_root_count} differs from runtime variant count {runtime_model_variant_count}"
        ));
    }

    let evidenced_source_application_count = evidence_field(
        evidence,
        "source_model_application_count",
    )
    .and_then(|value| value.parse::<usize>().ok())
    .filter(|count| *count > 0)
    .ok_or_else(|| {
        format!("available mapping {block_id} requires a positive source_model_application_count")
    })?;
    let source_model_application_count = match &entry.source_pack_override {
        Some(source_override) => source_override
            .get("model_applications")
            .and_then(Value::as_array)
            .map(Vec::len)
            .ok_or_else(|| {
                format!("available mapping {block_id} source override has no resolved model_applications array")
            })?,
        None => 1,
    };
    if evidenced_source_application_count != source_model_application_count {
        return Err(format!(
            "available mapping {block_id} source blockstate application count {source_model_application_count} differs from source_model_application_count evidence {evidenced_source_application_count}"
        ));
    }

    let canonical_property_count = entry
        .canonical_state
        .as_ref()
        .map(|state| state.properties.len())
        .ok_or_else(|| {
            format!("available mapping {block_id} has no verified canonical state domain")
        })?;
    let evidenced_property_count = evidence_field(evidence, "canonical_property_count")
        .and_then(|value| value.parse::<usize>().ok());
    if evidenced_property_count != Some(canonical_property_count) {
        return Err(format!(
            "available mapping {block_id} canonical property count evidence does not match its verified state domain (expected {canonical_property_count})"
        ));
    }

    let capabilities = &definition.capabilities;
    if matches!(collision_shape, CollisionShape::Boxes { .. })
        || matches!(
            &capabilities.selection,
            crate::voxel::SelectionShape::Boxes { .. }
        )
    {
        return Err(format!(
            "available mapping {block_id} uses an AABB-list shape whose exact serialized source geometry is not represented by schema v2 admission evidence"
        ));
    }
    for (field, expected) in [
        (
            "target_collision_shape",
            match collision_shape {
                CollisionShape::None => "none",
                CollisionShape::FullCube => "full_cube",
                CollisionShape::Boxes { .. } => unreachable!(),
            },
        ),
        (
            "target_selection_shape",
            match &capabilities.selection {
                crate::voxel::SelectionShape::None => "none",
                crate::voxel::SelectionShape::FullCube => "full_cube",
                crate::voxel::SelectionShape::Boxes { .. } => unreachable!(),
                crate::voxel::SelectionShape::SameAsCollision => "same_as_collision",
            },
        ),
    ] {
        let actual = evidence_field(evidence, field);
        if actual != Some(expected) {
            return Err(format!(
                "available mapping {block_id} requires {field}={expected} evidence matching its runtime descriptor"
            ));
        }
    }
    for field in [
        "target_behavior_source",
        "target_render_acceptance_source",
        "target_collision_shape_source",
        "target_selection_shape_source",
        "target_breakability_source",
        "target_placeability_source",
        "target_replaceability_source",
        "target_render_class_source",
        "target_occlusion_source",
    ] {
        if evidence_field(evidence, field).is_none_or(str::is_empty) {
            return Err(format!(
                "available mapping {block_id} requires a non-empty {field} provenance reference"
            ));
        }
    }

    for (field, runtime_value) in [
        ("target_breakable", capabilities.interactions.breakable),
        ("target_placeable", capabilities.interactions.placeable),
        ("target_replaceable", capabilities.interactions.replaceable),
    ] {
        let evidenced = evidence_field(evidence, field)
            .and_then(|value| value.parse::<bool>().ok())
            .ok_or_else(|| format!("available mapping {block_id} requires {field} evidence"))?;
        if runtime_value != evidenced {
            return Err(format!(
                "available mapping {block_id} {} capability disagrees with pinned {field}={evidenced}",
                field.strip_prefix("target_").unwrap_or(field)
            ));
        }
    }

    let rendered = capabilities.model.geometry.is_rendered();
    if rendered == (capabilities.render_class == crate::voxel::RenderClass::NonRendered) {
        return Err(format!(
            "available mapping {block_id} render_class disagrees with its model geometry"
        ));
    }
    for (index, variant) in capabilities.model_variants.iter().enumerate() {
        if variant.model.geometry.is_rendered() != rendered {
            return Err(format!(
                "available mapping {block_id} model variant {index} geometry disagrees with its block render class"
            ));
        }
    }
    let target_render_class = evidence_field(evidence, "target_render_class");
    let runtime_render_class = serde_json::to_value(capabilities.render_class)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned));
    if runtime_render_class.as_deref() != target_render_class {
        return Err(format!(
            "available mapping {block_id} target_render_class evidence must match the runtime render class"
        ));
    }

    let evidenced_faces = evidence_field(evidence, "target_occlusion_full_faces")
        .ok_or_else(|| {
            format!("available mapping {block_id} requires target_occlusion_full_faces evidence")
        })?
        .split(',')
        .map(str::trim)
        .collect::<BTreeSet<_>>();
    if evidenced_faces.len()
        != evidence_field(evidence, "target_occlusion_full_faces")
            .unwrap()
            .split(',')
            .count()
    {
        return Err(format!(
            "available mapping {block_id} has duplicate target occlusion face evidence"
        ));
    }
    let runtime_faces = capabilities
        .occlusion
        .full_faces
        .iter()
        .filter_map(|face| {
            serde_json::to_value(face)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
        })
        .collect::<BTreeSet<_>>();
    let evidenced_faces = evidenced_faces
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    if runtime_faces != evidenced_faces {
        return Err(format!(
            "available mapping {block_id} occlusion faces disagree with target_occlusion_full_faces evidence"
        ));
    }

    let evidence_record_digest = evidence_field(
        evidence,
        "target_render_acceptance_evidence_blake3_256",
    )
    .filter(|value| !value.is_empty())
    .ok_or_else(|| format!(
        "available mapping {block_id} requires a candidate-pinned target_render_acceptance_evidence_blake3_256"
    ))?;
    let model_dependency_digest = evidence_field(
        evidence,
        "target_model_dependency_closure_blake3_256",
    )
    .filter(|value| !value.is_empty())
    .ok_or_else(|| format!(
        "available mapping {block_id} requires target_model_dependency_closure_blake3_256 evidence"
    ))?;
    let material_handle = entry.material_handle.as_deref().ok_or_else(|| {
        format!("available mapping {block_id} has no material handle for render evidence")
    })?;
    let canonical_state = entry.canonical_state.as_ref().ok_or_else(|| {
        format!("available mapping {block_id} has no canonical state domain for render evidence")
    })?;
    let canonical_state_descriptor = serde_json::to_value(canonical_state).map_err(|error| {
        format!("available mapping {block_id} canonical state descriptor is invalid: {error}")
    })?;
    let project_root = context.project_root.as_path();
    let candidate_descriptor = serde_json::json!({
        "block_id": block_id.to_string(),
        "canonical_source": &entry.canonical_source,
        "definition": &entry.definition,
        "canonical_state": &entry.canonical_state,
        "material_handle": &entry.material_handle,
        "source_pack_override": &entry.source_pack_override,
        "source_pack_state": &entry.source_pack_state
    });
    crate::voxel::load_current_indexed_render_acceptance_evidence_record(
        project_root,
        context.data_root.as_path(),
        context.assets_root,
        &block_id.to_string(),
        evidence_record_digest,
        &candidate_descriptor,
        material_handle,
        model_dependency_digest,
        &canonical_state_descriptor,
    )?;

    Ok(())
}

fn validate_material_reference(
    block_id: &NamespacedId,
    material_handle: &str,
    definition: Option<&BlockStateDefinition>,
    context: &CatalogueLoadContext<'_>,
) -> Result<(), String> {
    let material = context
        .project_materials
        .blocks
        .get(material_handle)
        .ok_or_else(|| {
            format!(
                "{} references missing project material handle '{}'",
                block_id, material_handle
            )
        })?;
    let definition = definition.ok_or_else(|| {
        format!(
            "{} references material '{}' without a block-state/material descriptor",
            block_id, material_handle
        )
    })?;

    validate_render_material_contract(block_id, material_handle, material, definition)?;
    validate_model_material_reference(
        block_id,
        material_handle,
        material,
        &definition.capabilities.model,
        "base model",
        context.assets_root,
    )?;
    for (index, variant) in definition.capabilities.model_variants.iter().enumerate() {
        validate_model_material_reference(
            block_id,
            material_handle,
            material,
            &variant.model,
            &format!("model variant {index}"),
            context.assets_root,
        )?;
    }
    Ok(())
}

fn validate_render_material_contract(
    block_id: &NamespacedId,
    material_handle: &str,
    material: &BlockDefinition,
    definition: &BlockStateDefinition,
) -> Result<(), String> {
    let render_class = definition.capabilities.render_class;
    if matches!(
        render_class,
        RenderClass::Cutout | RenderClass::DoubleSidedCutout
    ) && material.textures.alpha_cutoff.is_none()
    {
        return Err(format!(
            "{block_id} material '{material_handle}' uses {render_class:?} rendering but has no alpha_cutoff"
        ));
    }

    let requires_two_sided =
        |geometry: &ModelGeometry| matches!(geometry, ModelGeometry::CrossedPlanes);
    if requires_two_sided(&definition.capabilities.model.geometry)
        && render_class != RenderClass::DoubleSidedCutout
    {
        return Err(format!(
            "{block_id} material '{material_handle}' uses CrossedPlanes geometry without DoubleSidedCutout rendering"
        ));
    }
    for (index, variant) in definition.capabilities.model_variants.iter().enumerate() {
        if requires_two_sided(&variant.model.geometry)
            && render_class != RenderClass::DoubleSidedCutout
        {
            return Err(format!(
                "{block_id} material '{material_handle}' model variant {index} uses CrossedPlanes geometry without DoubleSidedCutout rendering"
            ));
        }
    }
    Ok(())
}

fn validate_model_material_reference(
    block_id: &NamespacedId,
    handle: &str,
    material: &crate::config::schema::BlockDefinition,
    model: &crate::voxel::BlockModel,
    descriptor: &str,
    assets_root: &Path,
) -> Result<(), String> {
    for (face, maps) in &model.face_textures {
        validate_face_maps(block_id, handle, material, face, maps, assets_root)
            .map_err(|error| format!("{block_id} {descriptor}: {error}"))?;
    }
    if let Some(maps) = &model.default_texture {
        validate_base_maps(block_id, handle, material, maps, assets_root)
            .map_err(|error| format!("{block_id} {descriptor}: {error}"))?;
    }
    if model.face_textures.is_empty()
        && model.default_texture.is_none()
        && model.geometry.is_rendered()
    {
        return Err(format!(
            "{block_id} {descriptor} has rendered geometry but no material texture references"
        ));
    }
    Ok(())
}

fn validate_face_maps(
    block_id: &NamespacedId,
    handle: &str,
    material: &crate::config::schema::BlockDefinition,
    face: &crate::voxel::BlockFace,
    maps: &crate::voxel::FaceTextureMaps,
    assets_root: &Path,
) -> Result<(), String> {
    let key = match face {
        crate::voxel::BlockFace::Up | crate::voxel::BlockFace::Down => "top",
        _ => "side",
    };
    if let Some(variant) = material.textures.face_variants.get(key) {
        validate_exact_paths(
            block_id,
            handle,
            maps,
            &variant.albedo,
            variant.normal.as_deref(),
            variant.specular.as_deref(),
            assets_root,
            material.textures.procedural_alpha_shape.is_some(),
        )
    } else {
        validate_base_maps(block_id, handle, material, maps, assets_root)
    }
}

fn validate_base_maps(
    block_id: &NamespacedId,
    handle: &str,
    material: &crate::config::schema::BlockDefinition,
    maps: &crate::voxel::FaceTextureMaps,
    assets_root: &Path,
) -> Result<(), String> {
    validate_exact_paths(
        block_id,
        handle,
        maps,
        &material.textures.albedo,
        material.textures.normal.as_deref(),
        material.textures.specular.as_deref(),
        assets_root,
        material.textures.procedural_alpha_shape.is_some(),
    )
}

fn validate_exact_paths(
    block_id: &NamespacedId,
    handle: &str,
    maps: &crate::voxel::FaceTextureMaps,
    albedo: &str,
    normal: Option<&str>,
    specular: Option<&str>,
    assets_root: &Path,
    allow_procedural_alpha_fallback: bool,
) -> Result<(), String> {
    if maps.albedo.as_deref() != Some(albedo)
        || maps.normal.as_deref() != normal
        || maps.specular.as_deref() != specular
    {
        return Err(format!(
            "{} material '{}' texture references do not exactly match project material data",
            block_id, handle
        ));
    }
    // Missing authored albedo is permitted only when the project material explicitly
    // declares a procedural alpha silhouette; named auxiliary maps remain mandatory.
    for (map_name, path) in [
        ("albedo", Some(albedo)),
        ("normal", normal),
        ("specular", specular),
    ] {
        let Some(path) = path else {
            continue;
        };
        let normalized = path.replace('\\', "/");
        let relative = Path::new(&normalized);
        if relative.is_absolute()
            || relative.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(format!(
                "{} material path '{}' escapes the project asset root",
                block_id, path
            ));
        }
        if !assets_root.join(relative).is_file()
            && !(map_name == "albedo" && allow_procedural_alpha_fallback)
        {
            return Err(format!(
                "{} material '{}' references missing {map_name} asset '{}'",
                block_id, handle, path
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct IsolatedCatalogueDataRoot(PathBuf);

    impl IsolatedCatalogueDataRoot {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let path = std::env::temp_dir().join(format!(
                "25124-voxel-catalogue-fixture-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).expect("isolated catalogue data root must be creatable");
            fs::copy(
                root.join("data/voxel_block_tags.json"),
                path.join("voxel_block_tags.json"),
            )
            .expect("isolated catalogue data root must include the pinned tag manifest");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for IsolatedCatalogueDataRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn source_family_metadata_does_not_inject_unverified_state_geometry() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };

        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["definition"]["properties"]["type"] = serde_json::json!({
            "allowed_values": ["bottom", "top", "double"],
            "default_value": "bottom"
        });
        value["entries"][0]["canonical_state"]["state_id_range"] = serde_json::json!([2, 4]);
        value["entries"][0]["canonical_state"]["properties"]["type"] = serde_json::json!({
            "type": "enum",
            "allowed_values": ["bottom", "top", "double"],
            "default_value": "bottom",
            "state_id_value_order": ["bottom", "top", "double"],
            "property_index": 0
        });
        value["entries"][0]["canonical_state"]["default_properties"]["type"] =
            serde_json::json!("bottom");
        value["entries"][0]["source_behavior"]["source_class_capability_families"] =
            serde_json::json!(["stateful_slab_geometry"]);
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_behavior_classification=static; target_behavior_source=",
                    "target_behavior_classification=static; target_behavior_families=stateful_slab_geometry; target_behavior_source="
                )
                .replace("canonical_property_count=0", "canonical_property_count=1")
        );

        let loaded = load_placeable_block_catalogue(&value.to_string(), context).unwrap();
        let entry = loaded.ordered_entries.iter()
            .find(|entry| entry.block_id == "minecraft:granite")
            .unwrap();
        assert_eq!(entry.status, MappingStatus::LocalOnly);
        assert_eq!(
            entry.source_behavior.as_ref().unwrap().source_class_capability_families,
            vec!["stateful_slab_geometry".to_owned()]
        );
        let definition = entry.definition.as_ref().unwrap();
        assert!(definition.properties.contains_key("type"));
        assert!(
            definition.capabilities.state_shape_variants.is_empty(),
            "class-family metadata must not invent collision/selection/occlusion/support variants"
        );
        let granite = NamespacedId::parse("minecraft:granite").unwrap();
        assert!(
            loaded.registry.definition(&granite).is_some_and(|definition| {
                definition.capabilities.interactions.placeable
            }),
            "local-only source status remains unchanged while its placeability is registered"
        );
    }

    fn project_context() -> (BlockCatalog, PathBuf) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let blocks: BlockCatalog =
            serde_json::from_str(&fs::read_to_string(root.join("data/blocks.json")).unwrap())
                .unwrap();
        (blocks, root.join("assets"))
    }

    fn valid_document() -> String {
        let definition = serde_json::json!({
            "block_id":{"namespace":"minecraft","path":"granite"},
            "properties":{},
            "capabilities":{
                "model":{
                    "geometry":{"kind":"full_cube"},
                    "face_textures":{},
                    "default_texture":{
                        "albedo":"textures/block/granite.png",
                        "normal":"textures/block/granite_n.png",
                        "specular":"textures/block/granite_s.png"
                    },
                    "face_uv":{},
                    "culling":"opaque_full_face"
                },
                "model_variants":[],
                "render_class":"opaque",
                "collision":{"kind":"full_cube"},
                "selection":{"kind":"same_as_collision"},
                "occlusion":{"full_faces":["down","up","north","south","west","east"]},
                "physical":{"friction":0.6,"restitution":0.0,"density_kg_m3":null},
                "interactions":{"breakable":true,"placeable":true},
                "fluid":null,
                "light":{"emitted":0,"filter":15},
                "mining":{
                    "hardness":1.5,
                    "blast_resistance":6.0,
                    "diggable":true,
                    "harvest_tools":{"737":true,"742":true,"747":true,"752":true,"757":true,"762":true},
                    "drop_item_numeric_ids":[22],
                    "material":"mineable/pickaxe"
                },
                "behavior":{"kind":"static"}
            }
        });
        serde_json::json!({
            "schema_version":4,
            "catalogue_id":"physics_sandbox:voxel_blocks",
            "target":{
                "minecraft_version":"1.19.2",
                "client_jar_sha1":TARGET_CLIENT_SHA1,
                "client_jar_sha256":TARGET_CLIENT_SHA256,
                "prismarine_blocks_sha256":TARGET_PRISMARINE_SHA256
            },
            "source_archive_sha256":SOURCE_ARCHIVE_SHA256,
            "identity_inventory":{
                "minecraft_1_19_2_block_ids":["minecraft:granite"],
                "bigglobe_3_12_0_registered_block_ids":[],
                "incompatible_source_block_ids":[],
                "evidence":{
                    "target_inventory_sha256":TARGET_PRISMARINE_SHA256,
                    "target_client_sha1":TARGET_CLIENT_SHA1,
                    "target_client_sha256":TARGET_CLIENT_SHA256,
                    "source_archive_sha256":SOURCE_ARCHIVE_SHA256,
                    "bigglobe_version":"3.12.0",
                    "bigglobe_registration_count":0,
                    "reconciliation_inputs":[{"sha256":"fixture"}]
                }
            },
            "shapes":[{"shape_id":"physics_sandbox:full_cube","geometry":{"kind":"full_cube"}}],
            "entries":[{
                "block_id":"minecraft:granite",
                "status":"local_only",
                "reason":"fixture represents a candidate that remains non-registerable pending technical mapping",
                "canonical_source":"pinned_minecraft_1_19_2_block_index",
                "canonical_evidence":"pinned supplementary block record id=2 defaultState=2 states=[]; canonical_identity_status=verified_against_pinned_prismarine_data_and_mojang_client_jar; target_blockstate_present=true; target_behavior_classification=static; target_behavior_source=fixture:pinned-block-behavior-matrix; model_dependency_status=official_blockstate_models_resolved; target_texture_dependency_status=project_material_sources_and_compiled_manifest_verified; target_visual_state_coverage=complete; target_render_acceptance_status=offscreen_gpu_readback_verified; target_render_acceptance_candidate_id=minecraft:granite; target_render_acceptance_source=fixture:offscreen-gpu-readback; target_model_root_count=1; source_model_application_count=1; canonical_property_count=0; target_collision_shape=full_cube; target_selection_shape=same_as_collision; target_collision_shape_source=fixture:pinned-client-class; target_selection_shape_source=fixture:pinned-client-class; target_breakable=true; target_breakability_source=fixture:pinned-block-settings; target_placeable=true; target_placeability_source=fixture:pinned-item-registry; target_replaceable=false; target_replaceability_source=fixture:pinned-block-settings; target_render_class=opaque; target_render_class_source=fixture:pinned-model; target_occlusion_full_faces=down,up,north,south,west,east; target_occlusion_source=fixture:pinned-model-face-coverage",
                "material_handle":"granite",
                "collision_shape_id":"physics_sandbox:full_cube",
                "definition":definition,
                "canonical_state":{
                    "numeric_id":2,
                    "default_state_id":2,
                    "state_id_range":[2,2],
                    "properties":{},
                    "default_properties":{},
                    "defaults_status":"decoded"
                },
                "source_pack_override":null,
                "source_pack_state":null,
                "source_behavior":{
                    "classification":"static",
                    "handler_families":[],
                    "source_class_capability_families":[],
                    "source_interface_capability_families":[],
                    "lifecycle_method_names":[],
                    "lifecycle_method_count":0,
                    "unresolved_method_candidate_count":0,
                    "source_class_name":"net.minecraft.block.Block",
                    "review_status":"fixture_verified_static",
                    "evidence_path":"target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json",
                    "evidence_sha256":TARGET_BEHAVIOR_MATRIX_SHA256
                },
                "target_semantics":{
                    "emitted_block_light":0,
                    "block_light_filter":15,
                    "hardness":1.5,
                    "blast_resistance":6.0,
                    "diggable":true,
                    "harvest_tool_item_ids":[737,742,747,752,757,762],
                    "drop_item_numeric_ids":[22],
                    "material":"mineable/pickaxe",
                    "collision_selection_status":"not_resolved_from_coarse_boundingBox_value",
                    "physical_properties_status":"not_available_from_this_registry_and_prismarine_block_identity_record"
                },
                "behavior_definition":{
                    "disposition":"static",
                    "handler":{"kind":"static"},
                    "blockers":[]
                }
            }]
        }).to_string()
    }

    #[test]
    fn pinned_dirt_block_tag_manifest_loads_from_versioned_data() {
        let data_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
        let mut registry = BlockStateRegistry::new();
        load_pinned_block_tags(&data_root, &mut registry).unwrap();

        let dirt = NamespacedId::parse("minecraft:dirt").unwrap();
        for member in [
            "minecraft:dirt",
            "minecraft:grass_block",
            "minecraft:podzol",
            "minecraft:coarse_dirt",
            "minecraft:mycelium",
            "minecraft:rooted_dirt",
            "minecraft:moss_block",
            "minecraft:mud",
            "minecraft:muddy_mangrove_roots",
        ] {
            assert!(
                registry
                    .block_tag_contains(&dirt, &NamespacedId::parse(member).unwrap())
                    .unwrap(),
                "pinned dirt tag is missing {member}"
            );
        }
        assert!(
            !registry
                .block_tag_contains(&dirt, &NamespacedId::parse("minecraft:granite").unwrap())
                .unwrap()
        );

        let logs = NamespacedId::parse("minecraft:logs").unwrap();
        for member in [
            "minecraft:acacia_log",
            "minecraft:acacia_wood",
            "minecraft:birch_log",
            "minecraft:birch_wood",
            "minecraft:crimson_hyphae",
            "minecraft:crimson_stem",
            "minecraft:dark_oak_log",
            "minecraft:dark_oak_wood",
            "minecraft:jungle_log",
            "minecraft:jungle_wood",
            "minecraft:mangrove_log",
            "minecraft:mangrove_wood",
            "minecraft:oak_log",
            "minecraft:oak_wood",
            "minecraft:spruce_log",
            "minecraft:spruce_wood",
            "minecraft:stripped_acacia_log",
            "minecraft:stripped_acacia_wood",
            "minecraft:stripped_birch_log",
            "minecraft:stripped_birch_wood",
            "minecraft:stripped_crimson_hyphae",
            "minecraft:stripped_crimson_stem",
            "minecraft:stripped_dark_oak_log",
            "minecraft:stripped_dark_oak_wood",
            "minecraft:stripped_jungle_log",
            "minecraft:stripped_jungle_wood",
            "minecraft:stripped_mangrove_log",
            "minecraft:stripped_mangrove_wood",
            "minecraft:stripped_oak_log",
            "minecraft:stripped_oak_wood",
            "minecraft:stripped_spruce_log",
            "minecraft:stripped_spruce_wood",
            "minecraft:stripped_warped_hyphae",
            "minecraft:stripped_warped_stem",
            "minecraft:warped_hyphae",
            "minecraft:warped_stem",
        ] {
            assert!(
                registry
                    .block_tag_contains(&logs, &NamespacedId::parse(member).unwrap())
                    .unwrap(),
                "pinned logs tag is missing {member}"
            );
        }
        assert!(
            !registry
                .block_tag_contains(&logs, &NamespacedId::parse("minecraft:granite").unwrap())
                .unwrap(),
            "non-log blocks must not enter the pinned logs tag"
        );
        assert!(
            registry
                .block_tag_contains(
                    &NamespacedId::parse("minecraft:unknown_tag").unwrap(),
                    &dirt
                )
                .is_err(),
            "unknown block tags must fail closed"
        );
    }

    #[test]
    fn pinned_logs_tag_manifest_rejects_tampered_source_closure() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let source: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("data/voxel_block_tags.json")).unwrap())
                .unwrap();
        let temp_root = std::env::temp_dir().join(format!(
            "25124-voxel-pinned-logs-closure-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_root);
        fs::create_dir_all(&temp_root).unwrap();

        let load_mutated = |document: &serde_json::Value| {
            fs::write(
                temp_root.join("voxel_block_tags.json"),
                serde_json::to_vec_pretty(document).unwrap(),
            )
            .unwrap();
            let mut registry = BlockStateRegistry::new();
            load_pinned_block_tags(&temp_root, &mut registry)
        };

        let mut changed_dependency_hash = source.clone();
        changed_dependency_hash["tags"][1]["source"]["dependencies"][0]["git_blob_sha1"] =
            serde_json::json!("0000000000000000000000000000000000000000");
        assert!(
            load_mutated(&changed_dependency_hash)
                .unwrap_err()
                .contains("dependency provenance differs"),
            "a changed upstream nested-tag blob must not silently alter the trusted closure"
        );

        let mut missing_dependency = source.clone();
        missing_dependency["tags"][1]["source"]["dependencies"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(
            load_mutated(&missing_dependency)
                .unwrap_err()
                .contains("dependency provenance differs"),
            "an omitted nested-tag source must reject the flattened membership snapshot"
        );

        let mut duplicate_dependency = source.clone();
        let first_dependency = duplicate_dependency["tags"][1]["source"]["dependencies"][0].clone();
        duplicate_dependency["tags"][1]["source"]["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(first_dependency);
        assert!(
            load_mutated(&duplicate_dependency)
                .unwrap_err()
                .contains("repeats dependency source"),
            "duplicate nested-tag source paths must be rejected"
        );

        let mut missing_member = source.clone();
        missing_member["tags"][1]["members"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(
            load_mutated(&missing_member)
                .unwrap_err()
                .contains("membership differs"),
            "a missing flattened block member must be rejected"
        );

        fs::remove_dir_all(temp_root).unwrap();
    }

    #[test]
    fn catalogue_tag_manifest_uses_configured_data_root_not_assets_parent() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let data_root =
            std::env::temp_dir().join(format!("25124-voxel-tag-data-root-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data_root);
        fs::create_dir_all(&data_root).unwrap();
        fs::copy(
            root.join("data/voxel_block_tags.json"),
            data_root.join("voxel_block_tags.json"),
        )
        .unwrap();

        let (materials, assets) = project_context();
        let loaded = load_block_catalogue(
            &valid_document(),
            CatalogueLoadContext {
                project_root: root,
                data_root: data_root.clone(),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap();

        let dirt = NamespacedId::parse("minecraft:dirt").unwrap();
        assert!(
            loaded
                .registry
                .block_tag_contains(
                    &dirt,
                    &NamespacedId::parse("minecraft:grass_block").unwrap()
                )
                .unwrap(),
            "the active data-root manifest must populate the loaded canonical registry"
        );
        fs::remove_dir_all(data_root).unwrap();
    }

    #[test]
    fn loader_rejects_capability_behavior_drift_from_catalogue_descriptor() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["definition"]["capabilities"]["behavior"] = serde_json::json!({
            "kind": "gravity",
            "maximum_fall_distance": 512
        });

        let error = load_block_catalogue(
            &value.to_string(),
            CatalogueLoadContext {
                project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                data_root: isolated_data.path().to_path_buf(),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap_err();
        assert!(
            error.contains(
                "runtime definition light/mining/behavior disagrees with pinned target semantics"
            ),
            "the loader must reject behavior descriptors that disagree with pinned target semantics: {error}"
        );
    }

    fn compiler_fingerprint(bytes: &[u8]) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}:{}", bytes.len())
    }

    #[test]
    fn dirt_target_outline_collision_selection_evidence_matches_pinned_client() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let catalogue: serde_json::Value = serde_json::from_slice(
            &fs::read(root.join("data/voxel_block_catalogue.json")).unwrap(),
        )
        .unwrap();
        let dirt = catalogue["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["block_id"] == "minecraft:dirt")
            .expect("the pinned target catalogue must retain its Dirt row");

        assert_eq!(dirt["status"], "unresolved");
        assert_eq!(
            dirt["definition"]["capabilities"]["collision"]["kind"],
            "full_cube"
        );
        assert_eq!(
            dirt["definition"]["capabilities"]["selection"]["kind"],
            "same_as_collision"
        );
        assert_eq!(
            dirt["target_semantics"]["collision_selection_status"],
            "full_cube_outline_and_collision_verified_selection_same_as_collision"
        );
        assert_eq!(
            dirt["target_semantics"]["physical_properties_status"],
            "not_available_from_this_registry_and_prismarine_block_identity_record"
        );

        let evidence = dirt["canonical_evidence"].as_str().unwrap();
        assert_eq!(
            evidence_field(evidence, "target_outline_shape"),
            Some("full_cube")
        );
        assert_eq!(
            evidence_field(evidence, "target_outline_shape_source"),
            Some(
                "client:e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db#BlockBehaviour.getShape"
            )
        );
        assert_eq!(
            evidence_field(evidence, "target_collision_shape"),
            Some("full_cube")
        );
        assert_eq!(
            evidence_field(evidence, "target_collision_shape_source"),
            Some(
                "client:e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db#BlockBehaviour.getCollisionShape->BlockStateBase.getShape"
            )
        );
        assert_eq!(
            evidence_field(evidence, "target_selection_shape"),
            Some("same_as_collision")
        );
        assert_eq!(
            evidence_field(evidence, "target_selection_shape_source"),
            Some(
                "client:e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db#BlockStateBase.getShape"
            )
        );
    }

    #[test]
    fn checked_in_target_identity_inventory_has_933_sorted_canonical_ids() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json"))
            .expect("checked-in voxel catalogue must be readable");
        let catalogue: CatalogueDocument =
            serde_json::from_str(&source).expect("checked-in voxel catalogue must parse");
        let ids = &catalogue.identity_inventory.minecraft_1_19_2_block_ids;
        assert_eq!(ids.len(), 933);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        for id in ids {
            let parsed = NamespacedId::parse(id)
                .unwrap_or_else(|error| panic!("{id} is not a canonical namespaced ID: {error}"));
            assert_eq!(parsed.to_string(), *id);
        }
        assert_eq!(
            catalogue
                .identity_inventory
                .bigglobe_3_12_0_registered_block_ids
                .len(),
            61
        );
    }

    #[test]
    #[ignore = "requires owner-provisioned Minecraft 1.19.2 client/source reconciliation artifacts under ignored target/; source provenance and licensing are not yet established"]
    fn pinned_target_inventory_matches_all_933_ids_and_complete_state_domains() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let catalogue_source =
            fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let catalogue: CatalogueDocument = serde_json::from_str(&catalogue_source).unwrap();
        let pinned_source: serde_json::Value = serde_json::from_slice(
            &fs::read(
                root.join("target/voxel-catalogue-reference/minecraft-data-1.19.2-blocks.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let pinned_blocks = pinned_source.as_array().unwrap();
        let reconciliation: serde_json::Value =
            serde_json::from_slice(
                &fs::read(root.join(
                    "target/voxel-catalogue-reference/block-system-source-reconciliation.json",
                ))
                .unwrap(),
            )
            .unwrap();

        assert_eq!(pinned_blocks.len(), 933);
        assert_eq!(
            catalogue.target.client_jar_sha1,
            reconciliation["target"]["minecraft_client_jar_sha1"]
                .as_str()
                .unwrap()
        );
        assert_eq!(
            catalogue.target.client_jar_sha256,
            reconciliation["target"]["minecraft_client_jar_sha256"]
                .as_str()
                .unwrap()
        );
        assert_eq!(
            catalogue.target.prismarine_blocks_sha256,
            reconciliation["target"]["prismarine_blocks_sha256"]
                .as_str()
                .unwrap()
        );
        assert_eq!(
            catalogue.identity_inventory.evidence["reconciliation_inputs"],
            reconciliation["inputs"]
        );
        assert_eq!(
            catalogue.identity_inventory.evidence["bigglobe_registration_count"],
            reconciliation["summary"]["bigglobe_3_12_0"]["custom_registered_blocks"]
        );
        assert_eq!(
            catalogue.identity_inventory.evidence["source_archive_sha256"],
            catalogue.source_archive_sha256
        );
        assert_eq!(
            catalogue
                .identity_inventory
                .minecraft_1_19_2_block_ids
                .len(),
            933
        );
        assert_eq!(
            catalogue
                .identity_inventory
                .bigglobe_3_12_0_registered_block_ids
                .len(),
            61
        );
        assert_eq!(catalogue.entries.len(), 995);
        assert!(catalogue.entries.iter().all(|entry| {
            entry.source_behavior.is_some() && entry.behavior_definition.is_some()
        }));
        for entry in &catalogue.entries {
            if let Some(definition) = &entry.definition {
                let behavior = entry.behavior_definition.as_ref().unwrap();
                assert_eq!(
                    definition.capabilities.behavior, behavior.handler,
                    "{} runtime capability handler must match its per-identity catalogue handler",
                    entry.block_id
                );
            }
        }
        let count_behavior = |disposition| {
            catalogue
                .entries
                .iter()
                .filter(|entry| {
                    entry.behavior_definition.as_ref().unwrap().disposition == disposition
                })
                .count()
        };
        assert_eq!(count_behavior(BehaviorDisposition::Static), 194);
        assert_eq!(count_behavior(BehaviorDisposition::Blocked), 800);
        assert_eq!(count_behavior(BehaviorDisposition::Unsupported), 1);
        assert_eq!(count_behavior(BehaviorDisposition::Implemented), 0);
        assert_eq!(count_behavior(BehaviorDisposition::Unclassified), 0);
        for entry in &catalogue.entries {
            let behavior = entry.behavior_definition.as_ref().unwrap();
            behavior
                .validate()
                .unwrap_or_else(|error| panic!("{}: {error}", entry.block_id));
            match entry.source_behavior.as_ref().unwrap().classification {
                SourceBehaviorClassification::Static => {
                    assert_eq!(
                        behavior.disposition,
                        BehaviorDisposition::Static,
                        "{}",
                        entry.block_id
                    );
                }
                SourceBehaviorClassification::Dynamic
                | SourceBehaviorClassification::Unresolved => {
                    assert_eq!(
                        behavior.disposition,
                        BehaviorDisposition::Blocked,
                        "{}",
                        entry.block_id
                    );
                }
                SourceBehaviorClassification::Incompatible => {
                    assert_eq!(
                        behavior.disposition,
                        BehaviorDisposition::Unsupported,
                        "{}",
                        entry.block_id
                    );
                }
            }
            if entry.status == MappingStatus::Available {
                assert!(behavior.is_registerable(), "{}", entry.block_id);
            }
        }
        fn contains_kind(handler: &BlockBehaviorHandler, expected: &str) -> bool {
            let direct = match (handler, expected) {
                (BlockBehaviorHandler::Gravity { .. }, "gravity") => true,
                (BlockBehaviorHandler::SpreadableSurface { .. }, "spreadable_surface") => true,
                (BlockBehaviorHandler::AxisOrientedPlacement { .. }, "axis_oriented_placement") => {
                    true
                }
                (BlockBehaviorHandler::LeafDistanceDecay { .. }, "leaf_distance_decay") => true,
                (BlockBehaviorHandler::PlantSupport { .. }, "plant_support") => true,
                (BlockBehaviorHandler::CropGrowth { .. }, "crop_growth") => true,
                _ => false,
            };
            direct
                || match handler {
                    BlockBehaviorHandler::Composite { handlers } => {
                        handlers.iter().any(|child| contains_kind(child, expected))
                    }
                    _ => false,
                }
        }
        let composite_count = catalogue
            .entries
            .iter()
            .filter(|entry| {
                matches!(
                    &entry.behavior_definition.as_ref().unwrap().handler,
                    BlockBehaviorHandler::Composite { .. }
                )
            })
            .count();
        assert_eq!(composite_count, 92);
        for (block_id, kind) in [
            ("minecraft:sand", "gravity"),
            ("minecraft:grass_block", "spreadable_surface"),
            ("minecraft:oak_log", "axis_oriented_placement"),
            ("minecraft:oak_leaves", "leaf_distance_decay"),
            ("minecraft:torch", "plant_support"),
            ("minecraft:wheat", "crop_growth"),
        ] {
            let entry = catalogue
                .entries
                .iter()
                .find(|entry| entry.block_id == block_id)
                .unwrap();
            let behavior = entry.behavior_definition.as_ref().unwrap();
            assert_eq!(
                behavior.disposition,
                BehaviorDisposition::Blocked,
                "{block_id}"
            );
            assert!(
                contains_kind(&behavior.handler, kind),
                "{block_id} missing {kind}"
            );
            assert!(
                behavior.handler.has_blocker(),
                "{block_id} must retain its lifecycle blocker"
            );
            assert!(
                !behavior.is_registerable(),
                "{block_id} must not be admitted"
            );
        }
        let count_source_family = |family: &str| {
            catalogue
                .entries
                .iter()
                .filter(|entry| {
                    entry.source_behavior.as_ref().is_some_and(|evidence| {
                        evidence
                            .handler_families
                            .iter()
                            .any(|value| value == family)
                            || evidence
                                .source_class_capability_families
                                .iter()
                                .any(|value| value == family)
                            || evidence
                                .source_interface_capability_families
                                .iter()
                                .any(|value| value == family)
                    })
                })
                .count()
        };
        assert_eq!(count_source_family("gravity_falling_block"), 23);
        assert_eq!(count_source_family("axis_oriented_placement"), 44);
        assert_eq!(count_source_family("leaf_distance_and_decay"), 9);
        assert_eq!(count_source_family("living_surface_spread"), 2);
        assert_eq!(count_source_family("crop_growth"), 6);
        assert_eq!(count_source_family("support_attached_light_emitter"), 8);

        let vanilla_semantics: Vec<_> = catalogue
            .entries
            .iter()
            .filter_map(|entry| entry.target_semantics.as_ref())
            .collect();
        assert_eq!(vanilla_semantics.len(), 933);
        assert_eq!(
            vanilla_semantics
                .iter()
                .filter(|entry| entry.emitted_block_light > 0)
                .count(),
            43
        );
        assert_eq!(
            vanilla_semantics
                .iter()
                .filter(|entry| entry.block_light_filter > 0)
                .count(),
            410
        );

        let count_status = |status| {
            catalogue
                .entries
                .iter()
                .filter(|entry| entry.status == status)
                .count()
        };
        assert_eq!(count_status(MappingStatus::Available), 0);
        assert_eq!(count_status(MappingStatus::LocalOnly), 0);
        assert_eq!(count_status(MappingStatus::Unresolved), 991);
        assert_eq!(count_status(MappingStatus::Incompatible), 3);
        assert_eq!(count_status(MappingStatus::Unsupported), 1);

        let inventory_ids: BTreeSet<_> = catalogue
            .identity_inventory
            .minecraft_1_19_2_block_ids
            .iter()
            .cloned()
            .collect();
        assert_eq!(inventory_ids.len(), 933);

        let mut pinned_ids = BTreeSet::new();
        let mut numeric_ids = BTreeSet::new();
        for block in pinned_blocks {
            let name = block["name"].as_str().unwrap();
            let block_id = format!("minecraft:{name}");
            assert!(
                pinned_ids.insert(block_id.clone()),
                "duplicate pinned ID {block_id}"
            );
            assert!(numeric_ids.insert(block["id"].as_u64().unwrap()));
            let entry = catalogue
                .entries
                .iter()
                .find(|entry| entry.block_id == block_id)
                .unwrap_or_else(|| panic!("missing exactly one catalogue entry for {block_id}"));
            let canonical = entry.canonical_state.as_ref().unwrap();
            assert_eq!(canonical.numeric_id, block["id"].as_u64().unwrap() as u32);
            assert_eq!(
                canonical.default_state_id,
                block["defaultState"].as_u64().unwrap() as u32
            );
            assert_eq!(
                canonical.state_id_range,
                [
                    block["minStateId"].as_u64().unwrap() as u32,
                    block["maxStateId"].as_u64().unwrap() as u32
                ]
            );

            let states = block["states"].as_array().unwrap();
            assert_eq!(canonical.properties.len(), states.len(), "{block_id}");
            for (index, state) in states.iter().enumerate() {
                let property_name = state["name"].as_str().unwrap();
                let property_type = state["type"].as_str().unwrap();
                let (allowed_values, state_id_value_order) = if property_type == "bool" {
                    (
                        vec!["false".to_owned(), "true".to_owned()],
                        vec!["true".to_owned(), "false".to_owned()],
                    )
                } else {
                    let values: Vec<String> = state["values"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|value| {
                            value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| value.to_string())
                        })
                        .collect();
                    (values.clone(), values)
                };
                let property = canonical.properties.get(property_name).unwrap_or_else(|| {
                    panic!("{block_id} missing canonical property {property_name}")
                });
                assert_eq!(
                    property.property_type, property_type,
                    "{block_id}.{property_name}"
                );
                assert_eq!(
                    property.allowed_values, allowed_values,
                    "{block_id}.{property_name}"
                );
                assert_eq!(
                    property.state_id_value_order, state_id_value_order,
                    "{block_id}.{property_name}"
                );
                assert_eq!(property.property_index, index as u32);
            }

            // State IDs use mixed-radix order with the last declared property as the
            // least-significant digit, matching the pinned 1.19.2 audit decoder.
            let mut offset = canonical.default_state_id - canonical.state_id_range[0];
            let mut decoded_defaults = BTreeMap::new();
            for state in states.iter().rev() {
                let property_name = state["name"].as_str().unwrap();
                let property = &canonical.properties[property_name];
                let ordered_values = &property.state_id_value_order;
                let default_index = offset as usize % ordered_values.len();
                offset /= ordered_values.len() as u32;
                let default_value = ordered_values[default_index].clone();
                assert_eq!(
                    property.default_value.as_deref(),
                    Some(default_value.as_str()),
                    "{block_id}.{property_name}"
                );
                decoded_defaults.insert(property_name.to_owned(), default_value);
            }
            assert_eq!(offset, 0, "{block_id} default state mixed-radix remainder");
            assert_eq!(canonical.default_properties, decoded_defaults, "{block_id}");
            assert_eq!(canonical.defaults_status, "decoded");
        }
        assert_eq!(pinned_ids, inventory_ids);

        let custom_ids: BTreeSet<_> = catalogue
            .identity_inventory
            .bigglobe_3_12_0_registered_block_ids
            .iter()
            .cloned()
            .collect();
        assert_eq!(custom_ids.len(), 61);
        let registered_source_ids: BTreeSet<_> = reconciliation["bigglobe_registered_blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|block| block["block_id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(custom_ids, registered_source_ids);
        for custom_id in &custom_ids {
            let entry = catalogue
                .entries
                .iter()
                .find(|entry| &entry.block_id == custom_id)
                .unwrap();
            assert_eq!(entry.status, MappingStatus::Unresolved, "{custom_id}");
            assert!(entry.canonical_state.is_none(), "{custom_id}");
            let source_state = entry.source_pack_state.as_ref().unwrap();
            assert_eq!(
                source_state["registration_status"],
                "verified_register_call_and_field_binding"
            );
            assert_eq!(source_state["default_state_status"], "not_verified");

            let registration = reconciliation["bigglobe_registered_blocks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|block| block["block_id"].as_str() == Some(custom_id.as_str()))
                .unwrap();
            let registration_evidence = &registration["registration_evidence"];
            assert_eq!(
                source_state["registry_field_owner"],
                registration_evidence["registry_field_owner"]
            );
            assert_eq!(
                source_state["registry_field_name"],
                registration_evidence["registry_field_name"]
            );

            let expected_variants: BTreeSet<_> =
                reconciliation["bigglobe_worldgen_manifest_identifiers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|record| record["source_block_id"].as_str() == Some(custom_id.as_str()))
                    .flat_map(|record| {
                        record["source_state_property_variants"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(serde_json::Value::to_string)
                    })
                    .collect();
            let actual_variants: BTreeSet<_> = source_state["state_variants_observed"]
                .as_array()
                .unwrap()
                .iter()
                .map(serde_json::Value::to_string)
                .collect();
            assert_eq!(
                actual_variants, expected_variants,
                "{custom_id} observed states"
            );
        }

        let source_override_ids: BTreeSet<_> =
            reconciliation["supplied_source_blockstate_overrides"]
                .as_array()
                .unwrap()
                .iter()
                .map(|record| record["block_id"].as_str().unwrap().to_owned())
                .collect();
        let catalogue_override_ids: BTreeSet<_> = catalogue
            .entries
            .iter()
            .filter(|entry| entry.source_pack_override.is_some())
            .map(|entry| entry.block_id.clone())
            .collect();
        assert_eq!(catalogue_override_ids, source_override_ids);
        for source_id in &source_override_ids {
            let expected = reconciliation["supplied_source_blockstate_overrides"]
                .as_array()
                .unwrap()
                .iter()
                .find(|record| record["block_id"] == *source_id)
                .unwrap();
            let actual = catalogue
                .entries
                .iter()
                .find(|entry| &entry.block_id == source_id)
                .unwrap()
                .source_pack_override
                .as_ref()
                .unwrap();
            assert_eq!(
                actual["source_blockstate_path"],
                expected["source_blockstate_path"]
            );
            assert_eq!(
                actual["canonical_definition"],
                expected["canonical_definition"]
            );
            assert_eq!(actual["variants_count"], expected["variants_count"]);
            assert_eq!(actual["multipart_count"], expected["multipart_count"]);
        }
        assert!(
            catalogue
                .entries
                .iter()
                .any(|entry| entry.block_id == "minecraft:grass_path"
                    && entry.status == MappingStatus::Incompatible)
        );
        let target_candidates = [
            (
                "minecraft:dirt",
                "0.5",
                "none",
                "shovel",
                "15",
                "Items.DIRT",
            ),
            (
                "minecraft:coarse_dirt",
                "0.5",
                "none",
                "shovel",
                "16",
                "Items.COARSE_DIRT",
            ),
            (
                "minecraft:granite",
                "1.5",
                "pickaxe",
                "pickaxe",
                "2",
                "Items.GRANITE",
            ),
        ];
        for (block_id, hardness, harvest_tool, effective_tool, drop_id, item_field) in
            target_candidates
        {
            let candidate = catalogue
                .entries
                .iter()
                .find(|entry| entry.block_id == block_id)
                .unwrap_or_else(|| panic!("missing canonical candidate {block_id}"));
            assert_eq!(
                candidate.status,
                MappingStatus::Unresolved,
                "{block_id} must remain fail-closed pending independent render/material admission"
            );
            for (field, expected) in [
                ("target_outline_shape", "full_cube"),
                ("target_collision_shape", "full_cube"),
                ("target_selection_shape", "same_as_collision"),
                ("target_breakable", "true"),
                ("target_placeable", "true"),
                ("target_replaceable", "false"),
                ("target_hardness", hardness),
                ("target_required_harvest_tool", harvest_tool),
                ("target_effective_tool", effective_tool),
                ("target_drop_item_numeric_id", drop_id),
                ("target_drop_item_registry_field", item_field),
                ("target_block_item_registry_field", item_field),
            ] {
                assert_eq!(
                    evidence_field(&candidate.canonical_evidence, field),
                    Some(expected),
                    "{block_id} must preserve pinned {field} semantics"
                );
            }
            assert_eq!(
                evidence_field(
                    &candidate.canonical_evidence,
                    "target_render_acceptance_status"
                ),
                Some("unverified_offscreen_gpu_readback"),
                "{block_id} must not inherit the synthetic UV fixture as candidate render acceptance"
            );
        }

        // Candidate rejection details are asserted via stable canonical_evidence tokens above.
    }

    #[test]
    fn identity_inventory_unknown_ids_missing_ids_and_malformed_domains_fail_closed() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };

        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        let mut unknown = value["entries"][0].clone();
        unknown["block_id"] = serde_json::json!("minecraft:not_in_inventory");
        value["entries"].as_array_mut().unwrap().push(unknown);
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("absent from the pinned target")
        );

        value = serde_json::from_str(&valid_document()).unwrap();
        value["identity_inventory"]["minecraft_1_19_2_block_ids"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("minecraft:unrepresented"));
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("missing 1 canonical identity entries")
        );

        value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["canonical_state"]["properties"]["axis"] = serde_json::json!({
            "type":"enum",
            "allowed_values":[],
            "default_value":"y",
            "state_id_value_order":[],
            "property_index":0
        });
        value["entries"][0]["canonical_state"]["default_properties"]["axis"] =
            serde_json::json!("y");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("has no allowed values")
        );

        value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["canonical_state"]["properties"]["axis"] = serde_json::json!({
            "type":"enum",
            "allowed_values":["x","y","z"],
            "default_value":"y",
            "state_id_value_order":["x","y","z"],
            "property_index":0
        });
        value["entries"][0]["canonical_state"]["default_properties"]["axis"] =
            serde_json::json!("y");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("cardinality")
        );

        value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["canonical_state"]["state_id_range"] = serde_json::json!([2, 3]);
        value["entries"][0]["canonical_state"]["properties"]["axis"] = serde_json::json!({
            "type":"enum",
            "allowed_values":["x","y"],
            "default_value":"y",
            "state_id_value_order":["x","y"],
            "property_index":0
        });
        value["entries"][0]["canonical_state"]["default_properties"]["axis"] =
            serde_json::json!("y");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("does not decode from its pinned default state ID")
        );

        value = serde_json::from_str(&valid_document()).unwrap();
        value["identity_inventory"]["minecraft_1_19_2_block_ids"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("minecraft:granite"));
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("duplicate or overlapping")
        );
    }

    #[test]
    fn cutout_render_classes_require_alpha_cutoff_and_crossed_planes_require_two_sided_cutout() {
        let (project, _root) = project_context();
        let mut material = project.blocks["dirt"].clone();
        let id = NamespacedId::parse("minecraft:foliage_fixture").unwrap();

        let mut definition = BlockStateDefinition::full_cube("minecraft:foliage_fixture").unwrap();
        definition.capabilities.render_class = RenderClass::Cutout;
        assert!(
            validate_render_material_contract(&id, "dirt", &material, &definition)
                .is_err_and(|error| error.contains("no alpha_cutoff")),
            "a cutout candidate without an alpha threshold must remain rejected"
        );

        material.textures.alpha_cutoff = Some(0.45);
        assert!(validate_render_material_contract(&id, "dirt", &material, &definition).is_ok());

        definition.capabilities.model.geometry = ModelGeometry::CrossedPlanes;
        assert!(
            validate_render_material_contract(&id, "dirt", &material, &definition)
                .is_err_and(|error| error.contains("without DoubleSidedCutout")),
            "crossed planes must not use a one-sided cutout material"
        );
        definition.capabilities.render_class = RenderClass::DoubleSidedCutout;
        assert!(validate_render_material_contract(&id, "dirt", &material, &definition).is_ok());
    }

    #[test]
    fn procedural_alpha_fallback_allows_only_the_missing_authored_albedo() {
        let id = NamespacedId::parse("minecraft:dandelion").unwrap();
        let root = std::env::temp_dir().join(format!(
            "25124-catalogue-alpha-fallback-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let maps = FaceTextureMaps {
            albedo: Some("textures/block/dandelion.png".to_owned()),
            ..Default::default()
        };
        assert!(
            validate_exact_paths(
                &id,
                "dandelion",
                &maps,
                "textures/block/dandelion.png",
                None,
                None,
                &root,
                true,
            )
            .is_ok(),
            "an explicitly configured procedural alpha silhouette must cover a missing authored albedo"
        );
        assert!(
            validate_exact_paths(
                &id,
                "dandelion",
                &maps,
                "textures/block/dandelion.png",
                None,
                None,
                &root,
                false,
            )
            .is_err(),
            "materials without a procedural alpha fallback must still require their authored albedo"
        );

        let maps_with_missing_normal = FaceTextureMaps {
            albedo: Some("textures/block/dandelion.png".to_owned()),
            normal: Some("textures/block/dandelion_n.png".to_owned()),
            ..Default::default()
        };
        assert!(
            validate_exact_paths(
                &id,
                "dandelion",
                &maps_with_missing_normal,
                "textures/block/dandelion.png",
                Some("textures/block/dandelion_n.png"),
                None,
                &root,
                true,
            )
            .is_err_and(|error| error.contains("missing normal asset")),
            "procedural alpha fallback must not silently waive an explicitly referenced normal map"
        );

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn five_cube_texture_inputs_match_project_and_compiler_manifests() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let catalogue: CatalogueDocument = serde_json::from_str(
            &fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap(),
        )
        .unwrap();

        for block_id in ["bedrock", "dirt", "granite", "red_sand", "sand"] {
            let entry = catalogue
                .entries
                .iter()
                .find(|entry| entry.block_id == format!("minecraft:{block_id}"))
                .unwrap_or_else(|| panic!("missing catalogue entry for {block_id}"));
            assert_eq!(entry.material_handle.as_deref(), Some(block_id));
            let project = materials.blocks.get(block_id).unwrap();
            let definition = entry.definition.as_ref().unwrap();
            let maps = definition
                .capabilities
                .model
                .default_texture
                .as_ref()
                .unwrap();
            let manifest_path = assets
                .join("textures")
                .join("compiled")
                .join(block_id)
                .join("manifest.json");
            let manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();

            assert_eq!(manifest["block_id"], block_id);
            assert_eq!(manifest["schema_version"], 1);
            assert_eq!(manifest["compiler_version"], 10);

            let source_maps = [
                (
                    "albedo",
                    project.textures.albedo.as_str(),
                    maps.albedo.as_deref().unwrap(),
                ),
                (
                    "normal",
                    project.textures.normal.as_deref().unwrap(),
                    maps.normal.as_deref().unwrap(),
                ),
                (
                    "specular",
                    project.textures.specular.as_deref().unwrap(),
                    maps.specular.as_deref().unwrap(),
                ),
            ];
            for (map_name, project_path, catalogue_path) in source_maps {
                assert_eq!(
                    catalogue_path, project_path,
                    "{block_id} {map_name} mapping"
                );
                assert_eq!(
                    manifest["source"][map_name].as_str(),
                    Some(project_path),
                    "{block_id} {map_name} manifest path"
                );
                let bytes = fs::read(assets.join(project_path)).unwrap();
                assert_eq!(
                    compiler_fingerprint(&bytes),
                    manifest["source_fingerprints"][map_name].as_str().unwrap(),
                    "{block_id} {map_name} compiler fingerprint"
                );
                assert_eq!(&bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
                assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), 1024);
                assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), 1024);
            }

            let outputs = manifest["outputs"].as_object().unwrap();
            assert_eq!(outputs.len(), 4, "{block_id} compiled output set");
            for output in outputs.values() {
                let output_path = assets
                    .join("textures")
                    .join("compiled")
                    .join(block_id)
                    .join(output.as_str().unwrap());
                let header = fs::read(output_path).unwrap();
                assert!(header.len() >= 48);
                assert_eq!(
                    &header[..12],
                    &[
                        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A
                    ]
                );
                assert_eq!(u32::from_le_bytes(header[20..24].try_into().unwrap()), 1024);
                assert_eq!(u32::from_le_bytes(header[24..28].try_into().unwrap()), 1024);
            }
        }
    }

    #[test]
    fn available_mapping_without_indexed_render_evidence_fails_closed() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut available: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        available["entries"][0]["status"] = serde_json::json!("available");
        let error = load_block_catalogue(&available.to_string(), context.clone()).unwrap_err();
        assert!(
            error.contains(
                "requires a candidate-pinned target_render_acceptance_evidence_blake3_256"
            ),
            "textual render status must not bypass the indexed reviewed-evidence gate: {error}"
        );
    }

    #[test]
    fn granite_candidate_without_candidate_render_acceptance_cannot_be_promoted() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&source).unwrap();
        let typed_document: CatalogueDocument = serde_json::from_value(value.clone()).unwrap();
        let typed_granite = typed_document
            .entries
            .iter()
            .find(|entry| entry.block_id == "minecraft:granite")
            .unwrap();
        assert_eq!(
            evidence_field(
                &typed_granite.canonical_evidence,
                "canonical_identity_status"
            ),
            Some("verified_against_pinned_prismarine_data_and_mojang_client_jar"),
            "the first structured evidence field must parse after the prose prefix"
        );
        assert_eq!(
            evidence_field(&typed_granite.canonical_evidence, "target_collision_shape"),
            Some("full_cube"),
            "Granite's inherited full-cube collision must be source-evidenced"
        );
        assert_eq!(
            typed_granite
                .target_semantics
                .as_ref()
                .map(|target| target.collision_selection_status.as_str()),
            Some("not_resolved_from_coarse_boundingBox_value"),
            "the Prismarine coarse-box disposition must remain distinct from Mojang's canonical full-cube shape evidence"
        );
        assert_eq!(
            evidence_field(&typed_granite.canonical_evidence, "target_replaceable"),
            Some("false"),
            "Granite's non-replaceable STONE material semantics must be source-evidenced"
        );
        assert_eq!(
            evidence_field(
                &typed_granite.canonical_evidence,
                "target_placeability_source"
            ),
            Some(
                "client:e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db#Items.GRANITE-BlockItem"
            ),
            "placement must be grounded in the registered BlockItem path"
        );
        assert_eq!(
            evidence_field(
                &typed_granite.canonical_evidence,
                "target_behavior_classification"
            ),
            Some("static"),
            "Granite must carry its pinned static behavior classification before promotion"
        );
        assert_eq!(
            evidence_field(&typed_granite.canonical_evidence, "target_behavior_source"),
            Some("target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json"),
            "Granite static behavior classification must retain its pinned matrix provenance"
        );
        assert_eq!(
            evidence_field(
                &typed_granite.canonical_evidence,
                "target_behavior_families"
            ),
            Some("none"),
            "Granite must retain its empty target lifecycle-family evidence"
        );

        value["entries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["block_id"] == "minecraft:granite")
            .unwrap()["status"] = serde_json::json!("available");

        let error = load_block_catalogue(
            &value.to_string(),
            CatalogueLoadContext {
                project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                data_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap_err();
        assert!(
            error.contains(
                "requires target_render_acceptance_status=offscreen_gpu_readback_verified"
            ),
            "Granite should be rejected at the first unmet candidate-render gate: {error}"
        );
    }

    #[test]
    fn candidate_render_acceptance_must_match_entry_identity() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut base: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        base["entries"][0]["status"] = serde_json::json!("available");
        let original_evidence = base["entries"][0]["canonical_evidence"]
            .as_str()
            .unwrap()
            .to_owned();

        for replacement in [
            (
                "target_render_acceptance_candidate_id=minecraft:granite",
                "target_render_acceptance_candidate_id=minecraft:dirt",
            ),
            (
                "target_render_acceptance_candidate_id=minecraft:granite",
                "",
            ),
        ] {
            let mut value = base.clone();
            value["entries"][0]["canonical_evidence"] =
                serde_json::json!(original_evidence.replace(replacement.0, replacement.1));
            let error = load_block_catalogue(&value.to_string(), context.clone()).unwrap_err();
            assert!(
                error.contains("requires target_render_acceptance_candidate_id=minecraft:granite"),
                "render evidence for another candidate or no candidate must be rejected: {error}"
            );
        }
    }

    #[test]
    fn granite_candidate_with_render_acceptance_rejects_collision_shape_mismatch() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["status"] = serde_json::json!("available");
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_collision_shape=full_cube",
                    "target_collision_shape=none"
                )
        );

        let error = load_block_catalogue(&value.to_string(), context.clone()).unwrap_err();
        assert!(
            error.contains("target_collision_shape=full_cube evidence"),
            "a candidate with all earlier admission evidence must reach the collision gate: {error}"
        );
    }

    #[test]
    fn dynamic_falling_block_candidates_cannot_be_promoted_without_runtime_lifecycle_support() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&source).unwrap();

        for block_id in ["minecraft:sand", "minecraft:red_sand"] {
            {
                let entry = value["entries"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|entry| entry["block_id"] == block_id)
                    .unwrap();
                let evidence = entry["canonical_evidence"].as_str().unwrap();
                assert_eq!(
                    evidence_field(evidence, "target_behavior_classification"),
                    Some("dynamic"),
                    "{block_id} must carry its pinned dynamic classification before promotion"
                );
                assert_eq!(
                    evidence_field(evidence, "target_behavior_source"),
                    Some(
                        "target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json"
                    ),
                    "{block_id} dynamic classification must retain behavior-matrix provenance"
                );
                assert_eq!(
                    evidence_field(evidence, "target_behavior_families"),
                    Some(
                        "gravity_falling_block,landing_behavior,neighbor_updates,scheduled_tick,stainable_color"
                    ),
                    "{block_id} must retain its target dynamic lifecycle-family evidence"
                );
                entry["status"] = serde_json::json!("available");
            }

            let error = load_block_catalogue(
                &value.to_string(),
                CatalogueLoadContext {
                    project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                    data_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"),
                    project_materials: &materials,
                    assets_root: &assets,
                },
            )
            .unwrap_err();
            assert!(
                error.contains("found Some(\"dynamic\")"),
                "{block_id} must be rejected specifically as dynamic, not as missing evidence: {error}"
            );
            assert!(
                error.contains("requires target_behavior_classification=static"),
                "{block_id} must fail closed without the FallingBlock lifecycle: {error}"
            );

            value["entries"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|entry| entry["block_id"] == block_id)
                .unwrap()["status"] = serde_json::json!("unresolved");
        }
    }

    #[test]
    fn static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&source).unwrap();

        for block_id in ["minecraft:bedrock", "minecraft:dirt"] {
            {
                let entry = value["entries"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|entry| entry["block_id"] == block_id)
                    .unwrap();
                let evidence = entry["canonical_evidence"].as_str().unwrap();
                assert_eq!(
                    evidence_field(evidence, "target_behavior_classification"),
                    Some("static"),
                    "{block_id} must carry its pinned static classification before promotion"
                );
                assert_eq!(
                    evidence_field(evidence, "target_behavior_source"),
                    Some(
                        "target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json"
                    ),
                    "{block_id} static classification must retain behavior-matrix provenance"
                );
                assert_eq!(
                    evidence_field(evidence, "target_behavior_families"),
                    Some("none"),
                    "{block_id} must retain its empty target lifecycle-family evidence"
                );
                entry["status"] = serde_json::json!("available");
            }

            let error = load_block_catalogue(
                &value.to_string(),
                CatalogueLoadContext {
                    project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                    data_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"),
                    project_materials: &materials,
                    assets_root: &assets,
                },
            )
            .unwrap_err();
            assert!(
                error.contains(
                    "requires target_render_acceptance_status=offscreen_gpu_readback_verified"
                ),
                "{block_id} must remain blocked pending offscreen visual acceptance: {error}"
            );

            value["entries"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|entry| entry["block_id"] == block_id)
                .unwrap()["status"] = serde_json::json!("unresolved");
        }
    }

    #[test]
    fn checked_in_manifest_registers_only_validated_cube_mappings() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let loaded = load_placeable_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                data_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap();
        assert_eq!(
            loaded
                .ordered_entries
                .iter()
                .filter(|entry| entry.status == MappingStatus::LocalOnly)
                .count(),
            0
        );
        assert_eq!(
            loaded
                .ordered_entries
                .iter()
                .filter(|entry| entry.status == MappingStatus::Available)
                .count(),
            0
        );
        assert_eq!(loaded.ordered_entries.len(), 995);
        assert_eq!(
            loaded
                .ordered_entries
                .iter()
                .filter(|entry| {
                    NamespacedId::parse(&entry.block_id)
                        .ok()
                        .is_some_and(|id| super::super::behavior::is_pinned_pillar_identity(&id))
                })
                .count(),
            46,
            "the exact source-pinned PillarBlock cohort receives placement-only axis state"
        );
        assert_eq!(
            loaded
                .ordered_entries
                .iter()
                .filter(|entry| entry.status == MappingStatus::Unresolved)
                .count(),
            991
        );
        assert_eq!(
            loaded
                .ordered_entries
                .iter()
                .filter(|entry| entry.status == MappingStatus::Incompatible)
                .count(),
            3
        );
        assert_eq!(
            loaded
                .ordered_entries
                .iter()
                .filter(|entry| entry.status == MappingStatus::Unsupported)
                .count(),
            1
        );
        let inventory: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(
            inventory["identity_inventory"]["minecraft_1_19_2_block_ids"]
                .as_array()
                .unwrap()
                .len(),
            933
        );
        assert_eq!(
            inventory["identity_inventory"]["bigglobe_3_12_0_registered_block_ids"]
                .as_array()
                .unwrap()
                .len(),
            61
        );
        assert_eq!(
            inventory["identity_inventory"]["incompatible_source_block_ids"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            loaded.registry.definitions().count(),
            995,
            "the runtime registry contains Air plus all 994 placeable catalogue identities"
        );
        let air = NamespacedId::parse("minecraft:air").unwrap();
        assert!(
            loaded.registry.definition(&air).is_some_and(|definition| {
                !definition.capabilities.interactions.placeable
            }),
            "Air remains the empty-state sentinel"
        );
        for entry in &loaded.ordered_entries {
            if entry.block_id == "minecraft:air" {
                continue;
            }
            let id = NamespacedId::parse(&entry.block_id).unwrap();
            let definition = loaded.registry.definition(&id).unwrap_or_else(|| {
                panic!("{} must have a registered placement definition", entry.block_id)
            });
            assert!(
                definition.capabilities.interactions.placeable,
                "{} must be placeable regardless of source mapping status",
                entry.block_id
            );
            if !matches!(entry.status, MappingStatus::Available | MappingStatus::LocalOnly) {
                if super::super::behavior::is_pinned_pillar_identity(&id) {
                    assert_eq!(entry.status, MappingStatus::Unresolved);
                    assert_eq!(definition.properties.len(), 1);
                    let axis = definition.properties.get("axis").expect("pinned axis property");
                    assert_eq!(
                        axis.allowed_values,
                        BTreeSet::from(["x".to_owned(), "y".to_owned(), "z".to_owned()])
                    );
                    assert_eq!(axis.default_value.as_deref(), Some("y"));
                    assert!(matches!(
                        &definition.capabilities.behavior,
                        BlockBehaviorHandler::AxisOrientedPlacement {
                            axis_property,
                            allowed_axes,
                        } if axis_property == "axis"
                            && allowed_axes == &BTreeSet::from([
                                "x".to_owned(),
                                "y".to_owned(),
                                "z".to_owned(),
                            ])
                    ));
                    let source_behavior = loaded
                        .behavior_registry
                        .definition(&id)
                        .expect("original source behavior disposition remains registered");
                    assert_eq!(
                        Some(source_behavior),
                        entry.behavior_definition.as_ref(),
                        "{} source behavior disposition must not be replaced by placement support",
                        entry.block_id
                    );
                } else {
                    assert!(
                        matches!(
                            &definition.capabilities.behavior,
                            BlockBehaviorHandler::Unclassified
                        ),
                        "{} must remain behavior-unclassified until source admission",
                        entry.block_id
                    );
                }
                assert_eq!(
                    definition.capabilities.model.geometry,
                    ModelGeometry::FullCube,
                    "{} must use generic placement geometry until source admission",
                    entry.block_id
                );
                assert_eq!(
                    definition.capabilities.model.default_texture.as_ref()
                        .and_then(|maps| maps.albedo.as_deref()),
                    Some("builtin://unresolved-voxel-block"),
                    "{} must use the Dirt-backed generic material sentinel until source admission",
                    entry.block_id
                );
            }
        }
        let granite = NamespacedId::parse("minecraft:granite").unwrap();
        assert!(loaded.registry.definition(&granite).is_some_and(|definition| {
            definition.capabilities.interactions.placeable
        }));
        for block in [
            "minecraft:bedrock",
            "minecraft:dirt",
            "minecraft:red_sand",
            "minecraft:sand",
        ] {
            let id = NamespacedId::parse(block).unwrap();
            assert!(
                loaded.registry.definition(&id).is_some_and(|definition| {
                    definition.capabilities.interactions.placeable
                }),
                "{id} remains source-unresolved but receives a placeability definition"
            );
            let entry = loaded
                .ordered_entries
                .iter()
                .find(|entry| entry.block_id == id.to_string())
                .unwrap();
            assert_eq!(
                entry
                    .definition
                    .as_ref()
                    .unwrap()
                    .capabilities
                    .model_variants
                    .len(),
                4
            );
            assert_eq!(
                entry
                    .source_pack_override
                    .as_ref()
                    .unwrap()
                    .get("model_applications")
                    .and_then(serde_json::Value::as_array)
                    .map(Vec::len),
                Some(1),
                "{id} has one source blockstate application"
            );
            assert_eq!(
                evidence_field(&entry.canonical_evidence, "target_model_root_count"),
                Some("4"),
                "{id} target model root count"
            );
            assert_eq!(
                evidence_field(&entry.canonical_evidence, "source_model_application_count"),
                Some("1"),
                "{id} source blockstate application count"
            );
        }
        assert_eq!(
            loaded
                .statuses
                .get(&NamespacedId::parse("minecraft:mud").unwrap()),
            Some(&MappingStatus::Unsupported)
        );
    }

    #[test]
    fn plant_support_family_mapping_distinguishes_attached_face_from_floor_support() {
        let floor_support = BlockBehaviorHandler::PlantSupport {
            support: BlockSupportRule::AnyBlockBelow,
        };
        let flower_support = BlockBehaviorHandler::PlantSupport {
            support: BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::BlockTag {
                        tag: NamespacedId::parse("minecraft:dirt").unwrap(),
                    },
                    BlockSupportRule::BlockIds {
                        ids: vec![NamespacedId::parse("minecraft:farmland").unwrap()],
                    },
                ],
            },
        };
        let attached_support = BlockBehaviorHandler::PlantSupport {
            support: BlockSupportRule::AttachedFace,
        };

        assert!(!behavior_has_typed_family_handler(
            &floor_support,
            "support_attached_light_emitter"
        ));
        assert!(!behavior_has_typed_family_handler(
            &flower_support,
            "support_attached_light_emitter"
        ));
        assert!(behavior_has_typed_family_handler(
            &attached_support,
            "support_attached_light_emitter"
        ));
        assert!(!behavior_has_typed_family_handler(
            &flower_support,
            "placement_and_support"
        ));
    }


    #[test]
    fn source_family_metadata_does_not_inject_unverified_state_geometry_glazed_terracotta_loader_schema_fail_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let mut loaded = load_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: root.clone(),
                data_root: root.join("data"),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap();
        let entry = loaded
            .ordered_entries
            .iter_mut()
            .find(|entry| entry.block_id == "minecraft:red_glazed_terracotta")
            .unwrap();
        let original = entry.canonical_state.clone().unwrap();

        entry.canonical_state.as_mut().unwrap().defaults_status = "partial".to_owned();
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().properties.get_mut("facing").unwrap()
            .allowed_values.pop();
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().properties.get_mut("facing").unwrap()
            .default_value = Some("east".to_owned());
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().properties.get_mut("facing").unwrap()
            .state_id_value_order.swap(0, 1);
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().properties.get_mut("facing").unwrap()
            .property_index = 1;
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().default_properties
            .insert("facing".to_owned(), "east".to_owned());
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().state_id_range[1] += 1;
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original.clone());

        entry.canonical_state.as_mut().unwrap().default_state_id += 1;
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
        entry.canonical_state = Some(original);

        entry.status = MappingStatus::LocalOnly;
        assert!(pinned_glazed_terracotta_facing_placement_fallback(entry)
            .unwrap()
            .is_none());
    }

    #[test]
    fn source_family_metadata_does_not_inject_unverified_state_geometry_glazed_terracotta_restricted_registry_contract() {
        fn valid_definition(block_id: &str) -> BlockStateDefinition {
            let mut definition = BlockStateDefinition::full_cube(block_id).unwrap();
            definition.properties.insert(
                "facing".to_owned(),
                StatePropertyDefinition::enumeration(
                    ["north", "east", "south", "west"].map(str::to_owned),
                    Some("north".to_owned()),
                )
                .unwrap(),
            );
            definition.capabilities.behavior = BlockBehaviorHandler::Unclassified;
            definition.capabilities.model.default_texture = Some(FaceTextureMaps {
                albedo: Some("builtin://unresolved-voxel-block".to_owned()),
                ..FaceTextureMaps::default()
            });
            definition
        }

        let mut registry = BlockStateRegistry::new();
        registry
            .register_placeable_glazed_terracotta_facing_fallback(valid_definition(
                "minecraft:red_glazed_terracotta",
            ))
            .unwrap();

        let mut wrong_identity = valid_definition("test:red_glazed_terracotta");
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(wrong_identity)
            .is_err());

        let mut wrong_domain = valid_definition("minecraft:blue_glazed_terracotta");
        wrong_domain.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["north", "south", "west"].map(str::to_owned),
                Some("north".to_owned()),
            )
            .unwrap(),
        );
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(wrong_domain)
            .is_err());

        let mut wrong_default = valid_definition("minecraft:yellow_glazed_terracotta");
        wrong_default.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["north", "east", "south", "west"].map(str::to_owned),
                Some("east".to_owned()),
            )
            .unwrap(),
        );
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(wrong_default)
            .is_err());

        let mut extra_property = valid_definition("minecraft:white_glazed_terracotta");
        extra_property.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false", "true"].map(str::to_owned),
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(extra_property)
            .is_err());

        let mut wrong_handler = valid_definition("minecraft:black_glazed_terracotta");
        wrong_handler.capabilities.behavior = BlockBehaviorHandler::Static;
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(wrong_handler)
            .is_err());

        let mut wrong_geometry = valid_definition("minecraft:gray_glazed_terracotta");
        wrong_geometry.capabilities.model.geometry = crate::voxel::ModelGeometry::CrossedPlanes;
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(wrong_geometry)
            .is_err());

        let mut wrong_material = valid_definition("minecraft:green_glazed_terracotta");
        wrong_material.capabilities.model.default_texture = Some(FaceTextureMaps::default());
        let mut registry = BlockStateRegistry::new();
        assert!(registry
            .register_placeable_glazed_terracotta_facing_fallback(wrong_material)
            .is_err());
    }

    #[test]
    fn source_family_metadata_does_not_inject_unverified_state_geometry_glazed_terracotta_loader_owner_ledger_transaction() {
        const EXPECTED_GLAZED: [&str; 16] = [
            "minecraft:black_glazed_terracotta",
            "minecraft:blue_glazed_terracotta",
            "minecraft:brown_glazed_terracotta",
            "minecraft:cyan_glazed_terracotta",
            "minecraft:gray_glazed_terracotta",
            "minecraft:green_glazed_terracotta",
            "minecraft:light_blue_glazed_terracotta",
            "minecraft:light_gray_glazed_terracotta",
            "minecraft:lime_glazed_terracotta",
            "minecraft:magenta_glazed_terracotta",
            "minecraft:orange_glazed_terracotta",
            "minecraft:pink_glazed_terracotta",
            "minecraft:purple_glazed_terracotta",
            "minecraft:red_glazed_terracotta",
            "minecraft:white_glazed_terracotta",
            "minecraft:yellow_glazed_terracotta",
        ];

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let loaded = load_placeable_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: root.clone(),
                data_root: root.join("data"),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap();

        let actual_glazed = loaded
            .ordered_entries
            .iter()
            .filter(|entry| {
                crate::voxel::behavior::is_pinned_glazed_terracotta_identity(
                    &NamespacedId::parse(&entry.block_id).unwrap()
                )
            })
            .map(|entry| entry.block_id.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(actual_glazed, EXPECTED_GLAZED.into_iter().collect::<BTreeSet<_>>());
        assert_eq!(
            loaded.ordered_entries.iter().filter(|entry| entry.status == MappingStatus::Unresolved).count(),
            991
        );
        assert_eq!(
            loaded.ordered_entries.iter().filter(|entry| entry.status == MappingStatus::Incompatible).count(),
            3
        );
        assert_eq!(
            loaded.ordered_entries.iter().filter(|entry| entry.status == MappingStatus::Unsupported).count(),
            1
        );
        assert_eq!(
            loaded.ordered_entries.iter().filter(|entry| {
                matches!(entry.status, MappingStatus::Available | MappingStatus::LocalOnly)
            }).count(),
            0
        );

        let expected_material = FaceTextureMaps {
            albedo: Some("builtin://unresolved-voxel-block".to_owned()),
            ..FaceTextureMaps::default()
        };
        for block_id in EXPECTED_GLAZED {
            let entry = loaded.ordered_entries.iter()
                .find(|entry| entry.block_id == block_id)
                .expect("all 16 pinned identities remain in the full catalogue");
            assert_eq!(entry.status, MappingStatus::Unresolved);
            assert!(entry.definition.is_none());
            assert!(entry.material_handle.is_none());
            assert!(entry.collision_shape_id.is_none());
            let id = NamespacedId::parse(block_id).unwrap();
            let definition = loaded.registry.definition(&id).unwrap();
            assert_eq!(definition.properties.len(), 1);
            let facing = definition.properties.get("facing").unwrap();
            assert_eq!(
                facing.allowed_values,
                BTreeSet::from([
                    "east".to_owned(),
                    "north".to_owned(),
                    "south".to_owned(),
                    "west".to_owned()
                ])
            );
            assert_eq!(facing.default_value.as_deref(), Some("north"));
            assert!(matches!(
                &definition.capabilities.behavior,
                BlockBehaviorHandler::Unclassified
            ));
            assert!(definition.capabilities.interactions.placeable);
            assert_eq!(
                definition.capabilities.model.geometry,
                crate::voxel::ModelGeometry::FullCube
            );
            assert_eq!(
                definition.capabilities.collision,
                crate::voxel::CollisionShape::FullCube
            );
            assert_eq!(
                definition.capabilities.selection,
                crate::voxel::SelectionShape::SameAsCollision
            );
            assert_eq!(
                definition.capabilities.physical,
                crate::voxel::PhysicalProperties::default()
            );
            assert_eq!(
                definition.capabilities.model.default_texture.as_ref(),
                Some(&expected_material)
            );
            assert!(
                loaded.behavior_registry.registerable_definition(&id).is_none(),
                "{block_id} placement-only fallback must not admit a lifecycle behavior definition"
            );
        }

        // No non-cohort unresolved row receives the new facing property. The
        // separate C110 Pillar bridge keeps its existing axis-only path.
        for entry in loaded.ordered_entries.iter().filter(|entry| entry.status == MappingStatus::Unresolved) {
            let id = NamespacedId::parse(&entry.block_id).unwrap();
            if crate::voxel::behavior::is_pinned_glazed_terracotta_identity(&id)
                || crate::voxel::behavior::is_pinned_pillar_identity(&id)
            {
                continue;
            }
            let definition = loaded.registry.definition(&id).unwrap();
            assert!(
                definition.properties.is_empty(),
                "non-cohort unresolved identity {} must keep its generic empty-property fallback",
                entry.block_id
            );
        }

        let registry = loaded.registry.clone();
        let shape_table = loaded.shape_table;
        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region =
            crate::voxel::VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let target_position = crate::voxel::BlockPosition { x: 8, y: 0, z: 8 };
        let stone_state = crate::voxel::BlockStateKey::simple("minecraft:stone").unwrap();
        let mut source_chunk = region.source_chunk([0, 0]).unwrap().clone();
        source_chunk
            .set_block_state_registered(target_position, stone_state.clone(), &registry)
            .unwrap();
        region = region.with_replaced_source_chunk(source_chunk).unwrap();

        let world_id = "catalogue-backed-glazed-terracotta-placement";
        let owner = crate::voxel::VoxelWorldOwner::new(
            world_id,
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            crate::voxel::BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap();
        let before = owner.read_epoch().unwrap();
        let source_chunk = before.region().source_chunk([0, 0]).unwrap();
        let hit = crate::voxel::BlockRayHit {
            world_id: before.world_id().to_owned(),
            world_revision: before.world_revision(),
            owner_epoch_sequence: before.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source_chunk.chunk_revision(),
            position: target_position,
            state: stone_state,
            // The clicked face determines the placement cell only. The source
            // reducer receives explicit player facing below, not this face.
            face: Some(crate::voxel::BlockFace::North),
            distance: 1.0,
            point: [8.5, 0.5, 8.0],
            breakable: true,
            placeable: true,
        };

        let selected = crate::voxel::BlockStateKey::simple("minecraft:red_glazed_terracotta").unwrap();
        let resolved = crate::voxel::resolve_glazed_terracotta_placement_state(
            &selected,
            crate::voxel::BlockPlacementFacing::East,
            before.registry(),
        )
        .unwrap();
        assert_eq!(resolved.property("facing"), Some("west"));

        let mut ledger = crate::voxel::VoxelEditLedger::default();
        let committed = crate::voxel::VoxelWorldOwner::place_target_across_owners_with_ledger(
            &owner,
            &owner,
            &hit,
            resolved,
            &mut ledger,
            |_, _| true,
        )
        .unwrap();
        let destination = hit.placement_position().unwrap();
        assert_eq!(committed.position, destination);
        assert_eq!(committed.state.property("facing"), Some("west"));
        assert_eq!(committed.edit_ledger_revision, 1);

        let after = owner.read_epoch().unwrap();
        assert_eq!(
            after.owner_epoch_sequence(),
            before.owner_epoch_sequence() + 1,
            "same-owner placement must publish exactly one owner epoch"
        );
        assert_eq!(
            after.world_revision(),
            before.world_revision(),
            "a block edit advances the owner epoch and edit ledger, not the world revision"
        );
        assert_eq!(after.edit_ledger_revision(), 1);
        assert_eq!(
            after.region().get_block_state(destination).unwrap().unwrap().property("facing"),
            Some("west")
        );
        assert_eq!(ledger.revision_for_world(world_id), 1);
    }

    #[test]
    fn pinned_pillar_axis_placement_uses_loaded_catalogue_and_owner_edit_transaction() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let loaded = load_placeable_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: root.clone(),
                data_root: root.join("data"),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap();

        let registry = loaded.registry.clone();
        let shape_table = loaded.shape_table;
        let bounds = crate::voxel::DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| crate::voxel::VoxelChunk::new([x, z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        let mut region =
            crate::voxel::VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let target_position = crate::voxel::BlockPosition { x: 8, y: 0, z: 8 };
        let stone_state = crate::voxel::BlockStateKey::simple("minecraft:stone").unwrap();
        let mut source_chunk = region.source_chunk([0, 0]).unwrap().clone();
        source_chunk
            .set_block_state_registered(target_position, stone_state.clone(), &registry)
            .unwrap();
        region = region.with_replaced_source_chunk(source_chunk).unwrap();

        let world_id = "catalogue-backed-pillar-placement";
        let owner = crate::voxel::VoxelWorldOwner::new(
            world_id,
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            crate::voxel::BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap();
        let epoch = owner.read_epoch().unwrap();
        let source_chunk = epoch.region().source_chunk([0, 0]).unwrap();
        let hit = crate::voxel::BlockRayHit {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            source_chunk_coord: [0, 0],
            chunk_revision: source_chunk.chunk_revision(),
            position: target_position,
            state: stone_state,
            face: Some(crate::voxel::BlockFace::West),
            distance: 1.0,
            point: [8.0, 0.5, 8.5],
            breakable: true,
            placeable: true,
        };

        let selected = crate::voxel::BlockStateKey::simple("minecraft:oak_log").unwrap();
        let face_resolved = crate::voxel::resolve_block_placement_state(
            &selected,
            hit.face.unwrap(),
            epoch.registry(),
        )
        .unwrap();
        assert_eq!(face_resolved.property("axis"), Some("x"));

        let mut ledger = crate::voxel::VoxelEditLedger::default();
        let committed = crate::voxel::VoxelWorldOwner::place_target_across_owners_with_ledger(
            &owner,
            &owner,
            &hit,
            face_resolved,
            &mut ledger,
            |_, _| true,
        )
        .unwrap();
        let destination = hit.placement_position().unwrap();
        assert_eq!(committed.position, destination);
        assert_eq!(committed.state.property("axis"), Some("x"));
        assert_eq!(committed.edit_ledger_revision, 1);
        let after = owner.read_epoch().unwrap();
        assert_eq!(
            after.region().get_block_state(destination).unwrap().unwrap().property("axis"),
            Some("x")
        );
        assert_eq!(after.edit_ledger_revision(), 1);
        assert_eq!(ledger.revision_for_world(world_id), 1);
    }

    #[test]
    fn unresolved_flower_supplement_keeps_source_behavior_separate_from_placeability() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let loaded = load_placeable_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: root.clone(),
                data_root: root.join("data"),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap();

        let expected_support = BlockSupportRule::AnyOf {
            rules: vec![
                BlockSupportRule::BlockTag {
                    tag: NamespacedId::parse("minecraft:dirt").unwrap(),
                },
                BlockSupportRule::BlockIds {
                    ids: vec![NamespacedId::parse("minecraft:farmland").unwrap()],
                },
            ],
        };
        for (block_id, material_handle) in [
            ("minecraft:dandelion", "dandelion"),
            ("minecraft:poppy", "poppy"),
        ] {
            let id = NamespacedId::parse(block_id).unwrap();
            let entry = loaded
                .ordered_entries
                .iter()
                .find(|entry| entry.block_id == block_id)
                .expect("candidate identity remains in the canonical manifest");
            assert_eq!(entry.status, MappingStatus::Unresolved);
            assert_eq!(entry.material_handle.as_deref(), Some(material_handle));
            let definition = entry.definition.as_ref().unwrap();
            let capabilities = &definition.capabilities;
            assert!(
                entry
                    .reason
                    .contains("pinned 1.19.2 FlowerBlock descriptor")
                    && entry
                        .reason
                        .contains("outline is 5/16..11/16 in X/Z and 0..10/16 in Y")
                    && entry.reason.contains("noCollission()")
                    && entry.reason.contains("Material.PLANT (non-replaceable)")
                    && entry.reason.contains("instabreak()")
                    && entry.reason.contains("GRASS sound and XZ offset"),
                "{block_id} supplement must retain the complete pinned FlowerBlock source reconciliation"
            );
            let target = entry
                .target_semantics
                .as_ref()
                .expect("pinned flower target semantics");
            assert_eq!(target.material, "plant");
            assert_eq!(target.hardness, 0.0);
            assert!(target.diggable);
            assert_eq!(
                target.collision_selection_status, "not_resolved_from_coarse_boundingBox_value",
                "the optional supplement must not override the base catalogue's coarse-source status"
            );
            assert_eq!(capabilities.render_class, RenderClass::DoubleSidedCutout);
            assert_eq!(capabilities.model.geometry, ModelGeometry::CrossedPlanes);
            assert_eq!(
                capabilities.model.culling,
                crate::voxel::FaceCullingRule::Never
            );
            assert_eq!(capabilities.collision, CollisionShape::None);
            assert!(capabilities.interactions.breakable);
            assert!(!capabilities.interactions.replaceable);
            assert_eq!(capabilities.mining.hardness, Some(0.0));
            assert_eq!(
                capabilities.selection,
                crate::voxel::SelectionShape::Boxes {
                    boxes: vec![
                        crate::voxel::UnitBox::new([0.3125, 0.0, 0.3125], [0.6875, 0.625, 0.6875],)
                            .unwrap()
                    ],
                }
            );
            assert_eq!(
                capabilities.position_offset,
                crate::voxel::BlockPositionOffset::MinecraftXz {
                    max_horizontal_offset: 0.25,
                }
            );
            assert_eq!(capabilities.support, expected_support);
            assert_eq!(
                capabilities.behavior,
                BlockBehaviorHandler::PlantSupport {
                    support: expected_support.clone(),
                }
            );
            let placement_definition = loaded
                .registry
                .definition(&id)
                .expect("unresolved flower receives a placement-only runtime definition");
            assert!(placement_definition.capabilities.interactions.placeable);
            assert_eq!(
                placement_definition.capabilities.behavior,
                BlockBehaviorHandler::Unclassified,
                "source PlantSupport behavior must not be runtime-admitted by the placement fallback"
            );
            assert_eq!(
                placement_definition.capabilities.model.geometry,
                ModelGeometry::FullCube,
                "the placement fallback is explicit generic geometry, not an unapproved source silhouette"
            );
            let registered_behavior = loaded
                .behavior_registry
                .registerable_definition(&id)
                .expect("the verified support behavior itself is reusable");
            assert_eq!(
                registered_behavior.disposition,
                BehaviorDisposition::Implemented
            );
        }
    }

    #[test]
    fn candidate_supplement_cannot_promote_an_unresolved_flora_identity() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (materials, assets) = project_context();
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json")).unwrap();
        let source_overlay =
            fs::read_to_string(root.join("data/voxel_block_candidates.json")).unwrap();
        let mut overlay: serde_json::Value = serde_json::from_str(&source_overlay).unwrap();
        overlay["entries"][0]["status"] = serde_json::json!("available");

        let data_root = std::env::temp_dir().join(format!(
            "physics-sandbox-candidate-supplement-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&data_root);
        fs::create_dir_all(&data_root).unwrap();
        fs::write(
            data_root.join("voxel_block_candidates.json"),
            serde_json::to_vec_pretty(&overlay).unwrap(),
        )
        .unwrap();

        let error = load_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: root,
                data_root: data_root.clone(),
                project_materials: &materials,
                assets_root: &assets,
            },
        )
        .unwrap_err();
        fs::remove_dir_all(&data_root).unwrap();
        assert!(
            error.contains("must remain unresolved"),
            "candidate overlays cannot bypass the full admission gate: {error}"
        );
    }

    #[test]
    fn schema_version_target_and_provenance_are_strict() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let loaded = load_block_catalogue(&valid_document(), context.clone()).unwrap();
        assert_eq!(loaded.registry.definitions().count(), 1); // Canonical loader retains only Air for LocalOnly Granite.
        assert_eq!(loaded.behavior_registry.definitions().count(), 1);
        assert!(
            loaded
                .behavior_registry
                .registerable_definition(&NamespacedId::parse("minecraft:granite").unwrap())
                .is_some()
        );
        assert_eq!(loaded.ordered_entries[0].status, MappingStatus::LocalOnly);

        let bad_version = valid_document().replace("\"schema_version\":4", "\"schema_version\":9");
        assert!(
            load_block_catalogue(&bad_version, context.clone())
                .unwrap_err()
                .contains("unsupported")
        );
        let bad_target = valid_document().replace("1.19.2", "1.20.1");
        assert!(
            load_block_catalogue(&bad_target, context.clone())
                .unwrap_err()
                .contains("expected pinned")
        );
    }

    #[test]
    fn duplicate_canonical_ids_are_rejected_even_when_entries_differ_in_case() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        let mut duplicate = value["entries"][0].clone();
        duplicate["block_id"] = serde_json::json!("Minecraft:Granite");
        value["entries"].as_array_mut().unwrap().push(duplicate);
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("duplicate canonical")
        );
    }

    #[test]
    fn invalid_property_domains_defaults_and_model_conditions_are_rejected() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["definition"]["properties"] = serde_json::json!({
            "axis":{"allowed_values":["x","y"],"default_value":"z"}
        });
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("runtime definition property names differ")
        );

        value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["definition"]["properties"] = serde_json::json!({
            "axis":{"allowed_values":[],"default_value":null}
        });
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("runtime definition property names differ")
        );
    }

    #[test]
    fn missing_materials_assets_and_shape_references_fail_closed() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["material_handle"] = serde_json::json!("made_up");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("missing project material")
        );
        value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["collision_shape_id"] = serde_json::json!("physics_sandbox:missing");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("missing collision shape")
        );
        value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["definition"]["capabilities"]["model"]["default_texture"]["albedo"] =
            serde_json::json!("textures/block/not_present.png");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("do not exactly match")
        );
    }

    #[test]
    fn available_admission_rejects_missing_evidence_shapes_and_capability_mismatches() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut available: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        available["entries"][0]["status"] = serde_json::json!("available");
        let available = available.to_string();
        let missing_evidence = load_block_catalogue(&available, context.clone()).unwrap_err();
        assert!(
            missing_evidence.contains(
                "requires a candidate-pinned target_render_acceptance_evidence_blake3_256"
            ),
            "an Available row must resolve a reviewed, digest-pinned evidence record: {missing_evidence}"
        );

        let mut value: serde_json::Value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["collision_shape_id"] = serde_json::Value::Null;
        value["entries"][0]["definition"]["capabilities"]["collision"] =
            serde_json::json!({"kind":"none"});
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("requires an explicit collision_shape_id")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_blockstate_present=true",
                    "target_blockstate_present=false"
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_blockstate_present=true")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace("target_breakable=true", "target_breakable=false")
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("breakable capability disagrees")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace("target_placeable=true", "target_placeable=false")
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("placeable capability disagrees")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace("target_replaceable=false", "target_replaceable=true")
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("replaceable capability disagrees")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace("target_replaceable=false; ", "")
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("requires target_replaceable evidence")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_replaceability_source=fixture:pinned-block-settings",
                    "target_replaceability_source="
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_replaceability_source provenance")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_behavior_source=fixture:pinned-block-behavior-matrix",
                    "target_behavior_source="
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_behavior_source provenance")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "offscreen_gpu_readback_verified",
                    "unverified_offscreen_gpu_readback"
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains(
                    "requires target_render_acceptance_status=offscreen_gpu_readback_verified"
                )
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_render_acceptance_status=offscreen_gpu_readback_verified",
                    "target_render_acceptance_status=offscreen_gpu_readback_verified; target_render_acceptance_status=unverified_offscreen_gpu_readback"
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains(
                    "requires target_render_acceptance_status=offscreen_gpu_readback_verified"
                ),
            "duplicate contradictory render status must be rejected rather than accepting the first token"
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_render_acceptance_source=fixture:offscreen-gpu-readback",
                    "target_render_acceptance_source="
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_render_acceptance_source provenance")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace("target_model_root_count=1", "target_model_root_count=2")
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target model root count 2 differs from runtime variant count 1")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "source_model_application_count=1",
                    "source_model_application_count=2"
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("source blockstate application count 1 differs from source_model_application_count evidence 2")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_visual_state_coverage=complete",
                    "target_visual_state_coverage=incomplete"
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("requires complete target visual state coverage")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["source_pack_override"] = serde_json::json!({
            "model_applications": [{}, {}]
        });
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("source blockstate application count 2 differs")
        );

        value = serde_json::from_str(&available).unwrap();
        let mut variant_model = value["entries"][0]["definition"]["capabilities"]["model"].clone();
        variant_model["geometry"] = serde_json::json!({"kind":"invisible"});
        value["entries"][0]["definition"]["capabilities"]["model_variants"] = serde_json::json!([{
            "when": {},
            "weight": 1,
            "transform": {
                "x_rotation_degrees": 0,
                "y_rotation_degrees": 0,
                "mirror_u": false,
                "uv_lock": false
            },
            "model": variant_model
        }]);
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("model variant 0 geometry disagrees")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_collision_shape=full_cube",
                    "target_collision_shape=none"
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_collision_shape=full_cube evidence")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["definition"]["capabilities"]["render_class"] =
            serde_json::json!("cutout");
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_render_class evidence must match")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["canonical_evidence"] = serde_json::json!(
            value["entries"][0]["canonical_evidence"]
                .as_str()
                .unwrap()
                .replace(
                    "target_selection_shape_source=fixture:pinned-client-class",
                    "target_selection_shape_source="
                )
        );
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_selection_shape_source provenance")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["definition"]["capabilities"]["selection"] =
            serde_json::json!({"kind":"full_cube"});
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("target_selection_shape=full_cube evidence")
        );

        value = serde_json::from_str(&available).unwrap();
        value["entries"][0]["definition"]["capabilities"]["occlusion"]["full_faces"] =
            serde_json::json!(["down", "up", "north", "south", "west"]);
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("occlusion faces disagree with target_occlusion_full_faces evidence")
        );
    }

    #[test]
    fn oak_log_end_faces_use_the_owner_top_texture_variant() {
        let (materials, assets) = project_context();
        let material = materials.blocks.get("oak_log").unwrap();
        let block_id = NamespacedId::parse("minecraft:oak_log").unwrap();
        let top = material.textures.face_variants.get("top").unwrap();
        let side = material.textures.face_variants.get("side").unwrap();
        let top_maps = crate::voxel::FaceTextureMaps {
            albedo: Some(top.albedo.clone()),
            normal: top.normal.clone(),
            specular: top.specular.clone(),
            ..Default::default()
        };
        let side_maps = crate::voxel::FaceTextureMaps {
            albedo: Some(side.albedo.clone()),
            normal: side.normal.clone(),
            specular: side.specular.clone(),
            ..Default::default()
        };

        for face in [crate::voxel::BlockFace::Down, crate::voxel::BlockFace::Up] {
            validate_face_maps(&block_id, "oak_log", material, &face, &top_maps, &assets).unwrap();
            assert!(
                validate_face_maps(&block_id, "oak_log", material, &face, &side_maps, &assets)
                    .is_err()
            );
        }
        for face in [
            crate::voxel::BlockFace::North,
            crate::voxel::BlockFace::South,
            crate::voxel::BlockFace::West,
            crate::voxel::BlockFace::East,
        ] {
            validate_face_maps(&block_id, "oak_log", material, &face, &side_maps, &assets).unwrap();
            assert!(
                validate_face_maps(&block_id, "oak_log", material, &face, &top_maps, &assets)
                    .is_err()
            );
        }
    }

    #[test]
    fn material_dependencies_are_checked_for_every_model_variant() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        value["entries"][0]["definition"]["capabilities"]["model_variants"] = serde_json::json!([{
            "when": {},
            "weight": 1,
            "transform": {
                "x_rotation_degrees": 0,
                "y_rotation_degrees": 90,
                "mirror_u": false,
                "uv_lock": false
            },
            "model": {
                "geometry": {"kind":"full_cube"},
                "face_textures": {},
                "default_texture": {
                    "albedo":"textures/block/not_the_granite_albedo.png",
                    "normal":"textures/block/granite_n.png",
                    "specular":"textures/block/granite_s.png"
                },
                "face_uv": {},
                "culling":"opaque_full_face"
            }
        }]);
        assert!(
            load_block_catalogue(&value.to_string(), context.clone())
                .unwrap_err()
                .contains("model variant 0")
        );
    }

    #[test]
    fn stable_ordering_and_local_only_status_keep_placement_registration_deterministic() {
        let (materials, assets) = project_context();
        let isolated_data = IsolatedCatalogueDataRoot::new();
        let context = CatalogueLoadContext {
            project_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            data_root: isolated_data.path().to_path_buf(),
            project_materials: &materials,
            assets_root: &assets,
        };
        let mut value: serde_json::Value = serde_json::from_str(&valid_document()).unwrap();
        let mut second = value["entries"][0].clone();
        second["block_id"] = serde_json::json!("minecraft:dirt");
        second["material_handle"] = serde_json::json!("dirt");
        second["definition"]["block_id"] =
            serde_json::json!({"namespace":"minecraft","path":"dirt"});
        second["definition"]["capabilities"]["model"]["default_texture"]["albedo"] =
            serde_json::json!("textures/block/dirt.png");
        second["definition"]["capabilities"]["model"]["default_texture"]["normal"] =
            serde_json::json!("textures/block/dirt_n.png");
        second["definition"]["capabilities"]["model"]["default_texture"]["specular"] =
            serde_json::json!("textures/block/dirt_s.png");
        value["identity_inventory"]["minecraft_1_19_2_block_ids"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!("minecraft:dirt"));
        second["canonical_state"] = serde_json::json!({
            "numeric_id":3,
            "default_state_id":3,
            "state_id_range":[3,3],
            "properties":{},
            "default_properties":{},
            "defaults_status":"decoded"
        });
        value["entries"].as_array_mut().unwrap().insert(0, second);
        let loaded = load_placeable_block_catalogue(&value.to_string(), context.clone()).unwrap();
        let ids = loaded
            .ordered_entries
            .iter()
            .map(|entry| entry.block_id.to_string())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["minecraft:dirt", "minecraft:granite"]);
        assert_eq!(loaded.registry.definitions().count(), 3); // Air, Dirt and Granite.
        assert!(
            loaded
                .registry
                .canonicalize(&crate::voxel::BlockStateKey::simple("minecraft:dirt").unwrap())
                .is_ok()
        );
    }
}
