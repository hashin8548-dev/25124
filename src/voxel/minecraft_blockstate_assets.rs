//! Pinned source blockstate ingestion for owner-backed Oak and Sponge materials.
//!
//! This catalog is deliberately separate from BlockStateRegistry. It records only the approved
//! structural blockstate/model graph and verifies owner texture provenance; it does not admit
//! blocks, invent runtime capabilities, create GPU materials or produce terrain mesh products.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    marker::PhantomData,
    path::{Component, Path, PathBuf},
};

use serde::{
    Deserialize,
    de::{self, MapAccess, Visitor},
};

use super::{
    BlockModelTransform, LoadedBlockCatalogue, MappingStatus, MinecraftModelSet,
    MinecraftResourcePackStack, NamespacedId,
    minecraft_model_assets::load_minecraft_resource_pack_stack,
};

const SOURCE_MANIFEST_NAME: &str = "voxel_blockstate_sources.json";
const SOURCE_MANIFEST_SCHEMA_VERSION: u32 = 1;
const MAX_SOURCE_MANIFEST_BYTES: u64 = 64 * 1024;
/// Anchor for the approved source IDs and every per-resource BLAKE3 digest below.
const EXPECTED_SOURCE_MANIFEST_BLAKE3: &str =
    "153ba9c50453a57b57732bc92af72776faefa603e49bc739b2c68a061dc43c7d";
const MAX_OWNER_MAP_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SOURCE_VARIANTS: usize = 256;

const TARGET_MINECRAFT_VERSION: &str = "1.19.2";
const TARGET_CLIENT_SHA1: &str = "055b30d860ead928cba3849ba920c88b6950b654";
const TARGET_CLIENT_SHA256: &str =
    "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db";
const TARGET_PRISMARINE_SHA256: &str =
    "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f";

const EXPECTED_BLOCK_IDS: [&str; 4] = [
    "minecraft:oak_log",
    "minecraft:oak_planks",
    "minecraft:sponge",
    "minecraft:wet_sponge",
];

const EXPECTED_MODEL_IDS: [&str; 10] = [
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

const EXPECTED_OWNER_MAPS: [&str; 15] = [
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceManifest {
    schema_version: u32,
    target: SourceTarget,
    blockstates: Vec<PinnedResource>,
    model_resources: Vec<PinnedResource>,
    owner_maps: Vec<PinnedOwnerMap>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceTarget {
    minecraft_version: String,
    client_jar_sha1: String,
    client_jar_sha256: String,
    prismarine_blocks_sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinnedResource {
    block_id: Option<String>,
    resource_id: String,
    blake3: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinnedOwnerMap {
    asset_path: String,
    blake3: String,
}

/// One source selector and its structurally selected model. These are source facts only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceBlockStateVariant {
    pub when: BTreeMap<String, String>,
    pub model_id: NamespacedId,
    pub transform: BlockModelTransform,
    pub weight: u32,
}

/// Source blockstate variants for one canonical identity. No runtime capabilities are implied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceBlockStateDefinition {
    pub block_id: NamespacedId,
    pub variants: Vec<SourceBlockStateVariant>,
}

/// Read-only source model/state evidence loaded at startup. It is not a runtime block registry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MinecraftBlockStateAssetCatalog {
    blockstates: BTreeMap<NamespacedId, SourceBlockStateDefinition>,
    model_dependencies: BTreeSet<NamespacedId>,
    owner_texture_paths: BTreeMap<NamespacedId, String>,
    owner_map_paths: BTreeSet<String>,
}

impl MinecraftBlockStateAssetCatalog {
    pub fn load(
        data_root: &Path,
        assets_root: &Path,
        catalogue: &LoadedBlockCatalogue,
    ) -> Result<Self, String> {
        let manifest_path = data_root.join(SOURCE_MANIFEST_NAME);
        let manifest_source = read_bounded_utf8_file(
            &manifest_path,
            MAX_SOURCE_MANIFEST_BYTES,
            "source blockstate manifest",
        )?;
        // Normalize Windows checkout line endings before the fixed manifest pin so a
        // core.autocrlf checkout does not invalidate the same approved JSON content.
        let normalized_manifest_source = manifest_source.replace("\r\n", "\n");
        if normalized_manifest_source.contains('\r') {
            return Err(
                "source blockstate manifest contains unsupported bare carriage returns".to_owned(),
            );
        }
        let manifest_digest = blake3::hash(normalized_manifest_source.as_bytes())
            .to_hex()
            .to_string();
        if !manifest_digest.eq_ignore_ascii_case(EXPECTED_SOURCE_MANIFEST_BLAKE3) {
            return Err(format!(
                "source blockstate manifest BLAKE3 mismatch: expected {}, found {}",
                EXPECTED_SOURCE_MANIFEST_BLAKE3, manifest_digest
            ));
        }
        let manifest: SourceManifest =
            serde_json::from_str(&normalized_manifest_source).map_err(|error| {
                format!(
                    "source blockstate manifest '{}' is invalid: {error}",
                    manifest_path.display()
                )
            })?;
        validate_manifest(&manifest)?;

        let loaded_roots = load_minecraft_resource_pack_stack(data_root, assets_root)?;
        validate_owner_first_root_stack(&loaded_roots.roots)?;
        let owner_root = &loaded_roots.roots[0].canonical_path;
        let model_root = &loaded_roots.roots[1].canonical_path;
        let canonical_assets_root = &loaded_roots.canonical_assets_root;
        let stack = &loaded_roots.stack;

        if model_root.join("textures").exists() {
            return Err(format!(
                "structural Minecraft model-only root '{}' contains a textures directory; vanilla texture fallback is forbidden",
                model_root.display()
            ));
        }

        let expected_model_files = manifest
            .model_resources
            .iter()
            .map(|resource| {
                resource_file_relative(
                    &NamespacedId::parse(&resource.resource_id)?,
                    "models",
                    "json",
                )
            })
            .collect::<Result<BTreeSet<_>, String>>()?;
        let expected_blockstate_files = manifest
            .blockstates
            .iter()
            .map(|resource| {
                resource_file_relative(
                    &NamespacedId::parse(&resource.resource_id)?,
                    "blockstates",
                    "json",
                )
            })
            .collect::<Result<BTreeSet<_>, String>>()?;
        let expected_files = expected_model_files
            .union(&expected_blockstate_files)
            .cloned()
            .collect::<BTreeSet<_>>();
        let actual_files = enumerate_regular_files(model_root)?;
        if actual_files != expected_files {
            return Err(format!(
                "model-only root file set differs from the pinned 14-resource closure (expected {}, found {})",
                expected_files.len(),
                actual_files.len()
            ));
        }

        let mut catalog = Self::default();
        for owner_map in &manifest.owner_maps {
            let canonical = resolve_contained_regular_file(
                canonical_assets_root,
                &owner_map.asset_path,
                MAX_OWNER_MAP_BYTES,
                "owner PBR map",
            )?;
            verify_blake3_file(&canonical, &owner_map.blake3, "owner PBR map")?;
            if !catalog.owner_map_paths.insert(owner_map.asset_path.clone()) {
                return Err(format!(
                    "source blockstate manifest repeats owner map '{}'",
                    owner_map.asset_path
                ));
            }
        }

        let mut model_specs = BTreeMap::new();
        for model in &manifest.model_resources {
            let id = NamespacedId::parse(&model.resource_id)?;
            let source = read_source_model(stack, owner_root, model_root, &id)?;
            verify_blake3_bytes(source.as_bytes(), &model.blake3, &format!("model '{id}'"))?;
            if model_specs
                .insert(id.clone(), model.blake3.clone())
                .is_some()
            {
                return Err(format!("source blockstate manifest repeats model '{id}'"));
            }
        }

        let mut source_model_roots = BTreeSet::new();
        for blockstate in &manifest.blockstates {
            let block_id_text = blockstate
                .block_id
                .as_deref()
                .ok_or_else(|| "source blockstate manifest entry is missing block_id".to_owned())?;
            let block_id = NamespacedId::parse(block_id_text)?;
            if block_id.to_string() != block_id_text {
                return Err(format!(
                    "source blockstate ID '{block_id_text}' is not canonical"
                ));
            }
            // A blockstate resource location is the block ID itself. The ordered resource
            // stack adds the "blockstates/" directory while reading its JSON document.
            let expected_resource = block_id.clone();
            let resource_id = NamespacedId::parse(&blockstate.resource_id)?;
            if resource_id != expected_resource {
                return Err(format!(
                    "source blockstate '{block_id}' must use its canonical resource ID '{}', not '{}'",
                    expected_resource, resource_id
                ));
            }

            let entry = catalogue
                .ordered_entries
                .iter()
                .find(|entry| entry.block_id == block_id.to_string())
                .ok_or_else(|| format!("canonical catalogue is missing '{block_id}'"))?;
            if entry.status != MappingStatus::Unresolved
                || entry.definition.is_some()
                || entry.material_handle.is_some()
                || entry.collision_shape_id.is_some()
            {
                return Err(format!(
                    "source state '{block_id}' must remain an unresolved, unregistered candidate with no runtime definition, material or collision shape"
                ));
            }
            if catalogue.registry.definition(&block_id).is_some() {
                return Err(format!(
                    "source state '{block_id}' unexpectedly appears in BlockStateRegistry"
                ));
            }
            let canonical = entry
                .canonical_state
                .as_ref()
                .ok_or_else(|| format!("'{block_id}' has no pinned canonical state domain"))?;
            if canonical.defaults_status != "decoded" {
                return Err(format!(
                    "'{block_id}' canonical state defaults are not decoded"
                ));
            }
            let domains = canonical
                .properties
                .iter()
                .map(|(name, property)| (name.clone(), property.allowed_values.clone()))
                .collect::<BTreeMap<_, _>>();

            let source = read_source_blockstate(stack, owner_root, model_root, &resource_id)?;
            verify_blake3_bytes(
                source.as_bytes(),
                &blockstate.blake3,
                &format!("blockstate '{block_id}'"),
            )?;
            let definition = parse_source_blockstate(&block_id, &source, &domains)?;
            for variant in &definition.variants {
                if !model_specs.contains_key(&variant.model_id) {
                    return Err(format!(
                        "source blockstate '{block_id}' references model '{}' outside the pinned model allowlist",
                        variant.model_id
                    ));
                }
                source_model_roots.insert(variant.model_id.clone());
            }
            if catalog
                .blockstates
                .insert(block_id.clone(), definition)
                .is_some()
            {
                return Err(format!("source blockstate manifest repeats '{block_id}'"));
            }
        }

        let expected_blocks = EXPECTED_BLOCK_IDS
            .iter()
            .map(|id| NamespacedId::parse(id))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let actual_blocks = catalog.blockstates.keys().cloned().collect::<BTreeSet<_>>();
        if actual_blocks != expected_blocks {
            return Err("source blockstate catalog does not contain exactly the four owner-approved block identities".to_owned());
        }

        for model_root_id in &source_model_roots {
            let model_set: MinecraftModelSet = stack.load_model_set(model_root_id)?;
            let resolved = model_set.resolve(model_root_id)?;
            for dependency in &resolved.parent_chain {
                catalog.model_dependencies.insert(dependency.clone());
            }
            validate_model_texture_closure(
                stack,
                &resolved,
                owner_root,
                model_root,
                canonical_assets_root,
                &catalog.owner_map_paths,
                &mut catalog.owner_texture_paths,
            )?;
            let _ = resolved.emit_material_batches()?;
        }

        let expected_models = EXPECTED_MODEL_IDS
            .iter()
            .map(|id| NamespacedId::parse(id))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if catalog.model_dependencies != expected_models {
            let missing = expected_models
                .difference(&catalog.model_dependencies)
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            let extra = catalog
                .model_dependencies
                .difference(&expected_models)
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            return Err(format!(
                "transitive model dependency closure differs from the pinned ten resources (missing [{}], extra [{}])",
                missing.join(", "),
                extra.join(", ")
            ));
        }

        if catalog.owner_texture_paths.is_empty() {
            return Err("source model closure resolved no owner PBR albedo textures".to_owned());
        }

        Ok(catalog)
    }

    pub fn definition(&self, block_id: &NamespacedId) -> Option<&SourceBlockStateDefinition> {
        self.blockstates.get(block_id)
    }

    pub fn blockstates(
        &self,
    ) -> impl Iterator<Item = (&NamespacedId, &SourceBlockStateDefinition)> {
        self.blockstates.iter()
    }

    pub fn model_dependencies(&self) -> impl Iterator<Item = &NamespacedId> {
        self.model_dependencies.iter()
    }

    pub fn owner_texture_paths(&self) -> impl Iterator<Item = (&NamespacedId, &str)> {
        self.owner_texture_paths
            .iter()
            .map(|(id, path)| (id, path.as_str()))
    }

    pub fn owner_map_paths(&self) -> impl Iterator<Item = &str> {
        self.owner_map_paths.iter().map(String::as_str)
    }
}

fn validate_manifest(manifest: &SourceManifest) -> Result<(), String> {
    if manifest.schema_version != SOURCE_MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "unsupported source blockstate manifest schema_version {}; expected {}",
            manifest.schema_version, SOURCE_MANIFEST_SCHEMA_VERSION
        ));
    }
    if manifest.target.minecraft_version != TARGET_MINECRAFT_VERSION
        || !manifest
            .target
            .client_jar_sha1
            .eq_ignore_ascii_case(TARGET_CLIENT_SHA1)
        || !manifest
            .target
            .client_jar_sha256
            .eq_ignore_ascii_case(TARGET_CLIENT_SHA256)
        || !manifest
            .target
            .prismarine_blocks_sha256
            .eq_ignore_ascii_case(TARGET_PRISMARINE_SHA256)
    {
        return Err(
            "source blockstate manifest target does not match the pinned Minecraft 1.19.2 identity"
                .to_owned(),
        );
    }
    if manifest.blockstates.len() != EXPECTED_BLOCK_IDS.len() {
        return Err(format!(
            "source blockstate manifest requires exactly {} blockstates",
            EXPECTED_BLOCK_IDS.len()
        ));
    }
    if manifest.model_resources.len() != EXPECTED_MODEL_IDS.len() {
        return Err(format!(
            "source blockstate manifest requires exactly {} model resources",
            EXPECTED_MODEL_IDS.len()
        ));
    }
    if manifest.owner_maps.len() != EXPECTED_OWNER_MAPS.len() {
        return Err(format!(
            "source blockstate manifest requires exactly {} owner PBR maps",
            EXPECTED_OWNER_MAPS.len()
        ));
    }

    let blocks = manifest
        .blockstates
        .iter()
        .map(|resource| resource.block_id.as_deref().unwrap_or_default().to_owned())
        .collect::<BTreeSet<_>>();
    let expected_blocks = EXPECTED_BLOCK_IDS
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<BTreeSet<_>>();
    if blocks != expected_blocks {
        return Err(
            "source blockstate manifest block IDs differ from the four approved identities"
                .to_owned(),
        );
    }

    let models = manifest
        .model_resources
        .iter()
        .map(|resource| resource.resource_id.clone())
        .collect::<BTreeSet<_>>();
    let expected_models = EXPECTED_MODEL_IDS
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<BTreeSet<_>>();
    if models != expected_models {
        return Err(
            "source blockstate manifest model IDs differ from the pinned ten-resource allowlist"
                .to_owned(),
        );
    }

    let owner_maps = manifest
        .owner_maps
        .iter()
        .map(|resource| resource.asset_path.clone())
        .collect::<BTreeSet<_>>();
    let expected_owner_maps = EXPECTED_OWNER_MAPS
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<BTreeSet<_>>();
    if owner_maps != expected_owner_maps {
        return Err("source blockstate manifest owner map paths differ from the exact fifteen-file allowlist".to_owned());
    }

    for resource in manifest
        .blockstates
        .iter()
        .chain(manifest.model_resources.iter())
    {
        validate_blake3_hex(&resource.blake3)?;
        let id = NamespacedId::parse(&resource.resource_id)?;
        if id.namespace() != "minecraft" {
            return Err(format!(
                "pinned source resource '{}' must use the minecraft namespace",
                id
            ));
        }
    }
    for owner_map in &manifest.owner_maps {
        validate_blake3_hex(&owner_map.blake3)?;
        validate_asset_relative_file(&owner_map.asset_path)?;
    }
    Ok(())
}

fn validate_owner_first_root_stack(
    roots: &[super::minecraft_model_assets::ResolvedMinecraftNamespaceRoot],
) -> Result<(), String> {
    if roots.len() != 2
        || roots[0].namespace != "minecraft"
        || roots[0].relative_path != Path::new(".")
        || roots[1].namespace != "minecraft"
        || roots[1].relative_path != Path::new("minecraft-1.19.2-models")
    {
        return Err(
            "Minecraft source roots must be ordered owner assets '.' first, pinned 1.19.2 model-only root second"
                .to_owned(),
        );
    }
    Ok(())
}

fn parse_source_blockstate(
    block_id: &NamespacedId,
    source: &str,
    property_domains: &BTreeMap<String, Vec<String>>,
) -> Result<SourceBlockStateDefinition, String> {
    let document: RawBlockStateDocument = serde_json::from_str(source)
        .map_err(|error| format!("blockstate '{block_id}' JSON is invalid: {error}"))?;
    let expected = expected_selector_domain(property_domains)?;
    if document.variants.0.is_empty() || document.variants.0.len() > MAX_SOURCE_VARIANTS {
        return Err(format!(
            "blockstate '{block_id}' must contain 1..={MAX_SOURCE_VARIANTS} variants"
        ));
    }

    let mut parsed = Vec::with_capacity(document.variants.0.len());
    let mut selectors = BTreeSet::new();
    for (raw_selector, choice) in document.variants.0 {
        let selector = parse_selector(block_id, &raw_selector, property_domains)?;
        if !selectors.insert(selector.clone()) {
            return Err(format!(
                "blockstate '{block_id}' repeats an equivalent selector '{raw_selector}'"
            ));
        }
        if choice.weight == 0 {
            return Err(format!(
                "blockstate '{block_id}' selector '{raw_selector}' has zero model weight"
            ));
        }
        if ![0, 90, 180, 270].contains(&choice.x) || ![0, 90, 180, 270].contains(&choice.y) {
            return Err(format!(
                "blockstate '{block_id}' selector '{raw_selector}' has an unsupported X/Y rotation"
            ));
        }
        let model_id = NamespacedId::parse(&choice.model).map_err(|error| {
            format!(
                "blockstate '{block_id}' selector '{raw_selector}' has invalid model ID '{}': {error}",
                choice.model
            )
        })?;
        if model_id.to_string() != choice.model || model_id.namespace() != "minecraft" {
            return Err(format!(
                "blockstate '{block_id}' selector '{raw_selector}' model '{}' must be a canonical minecraft resource ID",
                choice.model
            ));
        }

        parsed.push(SourceBlockStateVariant {
            when: selector,
            model_id,
            transform: BlockModelTransform {
                x_rotation_degrees: choice.x,
                y_rotation_degrees: choice.y,
                mirror_u: false,
                uv_lock: choice.uv_lock,
            },
            weight: choice.weight,
        });
    }
    if selectors != expected {
        let missing = expected
            .difference(&selectors)
            .map(format_selector)
            .collect::<Vec<_>>();
        let extra = selectors
            .difference(&expected)
            .map(format_selector)
            .collect::<Vec<_>>();
        return Err(format!(
            "blockstate '{block_id}' selector domain is incomplete or overbroad (missing [{}], extra [{}])",
            missing.join(", "),
            extra.join(", ")
        ));
    }
    parsed.sort_by(|left, right| left.when.cmp(&right.when));
    Ok(SourceBlockStateDefinition {
        block_id: block_id.clone(),
        variants: parsed,
    })
}

fn parse_selector(
    block_id: &NamespacedId,
    source: &str,
    property_domains: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, String>, String> {
    if source.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut selector = BTreeMap::new();
    for item in source.split(',') {
        if item.trim() != item {
            return Err(format!(
                "blockstate '{block_id}' selector '{source}' contains unexpected whitespace"
            ));
        }
        let Some((name, value)) = item.split_once('=') else {
            return Err(format!(
                "blockstate '{block_id}' selector '{source}' contains an invalid property assignment"
            ));
        };
        if name.is_empty() || value.is_empty() || value.contains('=') {
            return Err(format!(
                "blockstate '{block_id}' selector '{source}' contains an empty or malformed property assignment"
            ));
        }
        let allowed = property_domains.get(name).ok_or_else(|| {
            format!("blockstate '{block_id}' selector '{source}' names unknown property '{name}'")
        })?;
        if !allowed.iter().any(|candidate| candidate == value) {
            return Err(format!(
                "blockstate '{block_id}' selector '{source}' uses unsupported value '{value}' for property '{name}'"
            ));
        }
        if selector.insert(name.to_owned(), value.to_owned()).is_some() {
            return Err(format!(
                "blockstate '{block_id}' selector '{source}' repeats property '{name}'"
            ));
        }
    }
    Ok(selector)
}

fn expected_selector_domain(
    property_domains: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeSet<BTreeMap<String, String>>, String> {
    let mut combinations = vec![BTreeMap::new()];
    for (name, values) in property_domains {
        let unique_values = values.iter().collect::<BTreeSet<_>>();
        if values.is_empty() || unique_values.len() != values.len() {
            return Err(format!(
                "canonical state property '{name}' has no values or duplicate values"
            ));
        }
        let next_count = combinations
            .len()
            .checked_mul(values.len())
            .filter(|count| *count <= MAX_SOURCE_VARIANTS)
            .ok_or_else(|| {
                format!("canonical state selector product exceeds {MAX_SOURCE_VARIANTS} variants")
            })?;
        let mut next = Vec::with_capacity(next_count);
        for combination in combinations {
            for value in values {
                let mut expanded = combination.clone();
                expanded.insert(name.clone(), value.clone());
                next.push(expanded);
            }
        }
        combinations = next;
    }
    Ok(combinations.into_iter().collect())
}

fn format_selector(selector: &BTreeMap<String, String>) -> String {
    selector
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn read_source_blockstate(
    stack: &MinecraftResourcePackStack,
    owner_root: &Path,
    model_root: &Path,
    id: &NamespacedId,
) -> Result<String, String> {
    verify_source_document_location(owner_root, model_root, id, "blockstates")?;
    stack
        .read_blockstate_json(id)?
        .ok_or_else(|| format!("pinned source blockstate '{id}' is missing"))
}

fn read_source_model(
    stack: &MinecraftResourcePackStack,
    owner_root: &Path,
    model_root: &Path,
    id: &NamespacedId,
) -> Result<String, String> {
    verify_source_document_location(owner_root, model_root, id, "models")?;
    stack
        .read_model_json(id)?
        .ok_or_else(|| format!("pinned source model '{id}' is missing"))
}

fn verify_source_document_location(
    owner_root: &Path,
    model_root: &Path,
    id: &NamespacedId,
    directory: &str,
) -> Result<(), String> {
    let relative = resource_file_relative(id, directory, "json")?;
    let owner_path = owner_root.join(&relative);
    if owner_path.exists() {
        return Err(format!(
            "owner texture root unexpectedly shadows pinned structural resource '{}'",
            owner_path.display()
        ));
    }
    let lower_path = model_root.join(&relative);
    let metadata = fs::symlink_metadata(&lower_path).map_err(|error| {
        format!(
            "pinned structural resource '{}' is unavailable in the model-only root: {error}",
            lower_path.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "pinned structural resource '{}' must be a regular non-symlink file",
            lower_path.display()
        ));
    }
    let canonical = fs::canonicalize(&lower_path).map_err(|error| {
        format!(
            "could not canonicalize pinned structural resource '{}': {error}",
            lower_path.display()
        )
    })?;
    if !canonical.starts_with(model_root) {
        return Err(format!(
            "pinned structural resource '{}' escapes model-only root '{}'",
            canonical.display(),
            model_root.display()
        ));
    }
    Ok(())
}

fn validate_model_texture_closure(
    stack: &MinecraftResourcePackStack,
    model: &super::ResolvedMinecraftBlockModel,
    owner_root: &Path,
    model_root: &Path,
    assets_root: &Path,
    owner_map_allowlist: &BTreeSet<String>,
    resolved_textures: &mut BTreeMap<NamespacedId, String>,
) -> Result<(), String> {
    for variable in model.texture_variables.keys() {
        let texture_id = model.resolve_texture_id(&format!("#{variable}"))?;
        if texture_id.namespace() != "minecraft" {
            return Err(format!(
                "model '{}' texture variable '{variable}' resolves outside minecraft namespace: '{}'",
                model.root_id, texture_id
            ));
        }
        let path = stack.resolve_texture_file(&texture_id)?.ok_or_else(|| {
            format!(
                "model '{}' requires missing owner texture '{}'; vanilla fallback is disabled",
                model.root_id, texture_id
            )
        })?;
        let canonical = fs::canonicalize(&path).map_err(|error| {
            format!(
                "could not canonicalize resolved owner texture '{}': {error}",
                path.display()
            )
        })?;
        if !canonical.starts_with(owner_root) || canonical.starts_with(model_root) {
            return Err(format!(
                "model '{}' texture '{}' resolved outside the highest-priority owner root",
                model.root_id, texture_id
            ));
        }
        let relative = canonical.strip_prefix(assets_root).map_err(|_| {
            format!(
                "owner texture '{}' cannot be represented beneath AssetServer root '{}'",
                canonical.display(),
                assets_root.display()
            )
        })?;
        let asset_path = normalized_relative_path(relative)?;
        if !owner_map_allowlist.contains(&asset_path) {
            return Err(format!(
                "model '{}' resolves texture '{}' to unapproved owner path '{}'",
                model.root_id, texture_id, asset_path
            ));
        }
        resolved_textures.insert(texture_id, asset_path);
    }

    for batch in model.emit_material_batches()? {
        let path = stack
            .resolve_texture_file(&batch.albedo_texture)?
            .ok_or_else(|| {
                format!(
                    "model '{}' face batch references missing owner texture '{}'",
                    model.root_id, batch.albedo_texture
                )
            })?;
        let canonical = fs::canonicalize(&path).map_err(|error| {
            format!(
                "could not canonicalize face texture '{}': {error}",
                path.display()
            )
        })?;
        if !canonical.starts_with(owner_root) || canonical.starts_with(model_root) {
            return Err(format!(
                "model '{}' face texture '{}' did not resolve from the owner root",
                model.root_id, batch.albedo_texture
            ));
        }
        let relative = canonical.strip_prefix(assets_root).map_err(|_| {
            format!(
                "face texture '{}' escapes active AssetServer root",
                canonical.display()
            )
        })?;
        let asset_path = normalized_relative_path(relative)?;
        if !owner_map_allowlist.contains(&asset_path) {
            return Err(format!(
                "model '{}' face texture '{}' resolved to unapproved owner map '{}'",
                model.root_id, batch.albedo_texture, asset_path
            ));
        }
        resolved_textures.insert(batch.albedo_texture, asset_path);
    }
    Ok(())
}

fn resource_file_relative(
    id: &NamespacedId,
    directory: &str,
    extension: &str,
) -> Result<PathBuf, String> {
    if id.namespace() != "minecraft" {
        return Err(format!(
            "pinned resource '{}' must use minecraft namespace",
            id
        ));
    }
    let relative = PathBuf::from(directory).join(format!("{}.{}", id.path(), extension));
    validate_relative_path(&relative)?;
    Ok(relative)
}

fn resolve_contained_regular_file(
    root: &Path,
    relative: &str,
    maximum_bytes: u64,
    kind: &str,
) -> Result<PathBuf, String> {
    validate_asset_relative_file(relative)?;
    let unresolved = root.join(relative);
    let metadata = fs::symlink_metadata(&unresolved)
        .map_err(|error| format!("{kind} '{}' is unavailable: {error}", unresolved.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{kind} '{}' must be a regular non-symlink file",
            unresolved.display()
        ));
    }
    if metadata.len() > maximum_bytes {
        return Err(format!(
            "{kind} '{}' is {} bytes; maximum is {}",
            unresolved.display(),
            metadata.len(),
            maximum_bytes
        ));
    }
    let canonical = fs::canonicalize(&unresolved).map_err(|error| {
        format!(
            "could not canonicalize {kind} '{}': {error}",
            unresolved.display()
        )
    })?;
    if !canonical.starts_with(root) {
        return Err(format!(
            "{kind} '{}' escapes configured root '{}'",
            canonical.display(),
            root.display()
        ));
    }
    Ok(canonical)
}

fn verify_blake3_file(path: &Path, expected: &str, kind: &str) -> Result<(), String> {
    let file = fs::File::open(path)
        .map_err(|error| format!("could not open {kind} '{}': {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_OWNER_MAP_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read {kind} '{}': {error}", path.display()))?;
    if bytes.len() as u64 > MAX_OWNER_MAP_BYTES {
        return Err(format!(
            "{kind} '{}' exceeds the {MAX_OWNER_MAP_BYTES}-byte read limit",
            path.display()
        ));
    }
    verify_blake3_bytes(&bytes, expected, kind)
}

fn verify_blake3_bytes(bytes: &[u8], expected: &str, kind: &str) -> Result<(), String> {
    validate_blake3_hex(expected)?;
    let actual = blake3::hash(bytes).to_hex().to_string();
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "{kind} BLAKE3 mismatch: expected {expected}, found {actual}"
        ));
    }
    Ok(())
}

fn validate_blake3_hex(value: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("BLAKE3 digest must contain exactly 64 hexadecimal characters".to_owned());
    }
    Ok(())
}

fn validate_asset_relative_file(value: &str) -> Result<(), String> {
    let path = Path::new(value);
    validate_relative_path(path)
}

fn validate_relative_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(format!(
            "asset path '{}' must be a non-empty relative path",
            path.display()
        ));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(format!(
                    "asset path '{}' contains an unsafe path component",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn normalized_relative_path(path: &Path) -> Result<String, String> {
    let mut components = Vec::new();
    for component in path.components() {
        let Component::Normal(value) = component else {
            return Err(format!(
                "asset path '{}' contains an unsafe path component",
                path.display()
            ));
        };
        components.push(value.to_str().ok_or_else(|| {
            format!(
                "asset path '{}' contains a non-UTF-8 component",
                path.display()
            )
        })?);
    }
    if components.is_empty() {
        return Err("asset path cannot refer to the asset root".to_owned());
    }
    Ok(components.join("/"))
}

fn read_bounded_utf8_file(path: &Path, maximum_bytes: u64, kind: &str) -> Result<String, String> {
    let file = fs::File::open(path)
        .map_err(|error| format!("could not open {kind} '{}': {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read {kind} '{}': {error}", path.display()))?;
    if bytes.len() as u64 > maximum_bytes {
        return Err(format!(
            "{kind} '{}' exceeds the {maximum_bytes}-byte limit",
            path.display()
        ));
    }
    String::from_utf8(bytes)
        .map_err(|error| format!("{kind} '{}' is not UTF-8: {error}", path.display()))
}

fn enumerate_regular_files(root: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let mut pending = vec![root.to_path_buf()];
    let mut files = BTreeSet::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|error| {
            format!(
                "could not enumerate source directory '{}': {error}",
                directory.display()
            )
        })? {
            let entry = entry.map_err(|error| format!("source directory entry failed: {error}"))?;
            let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
                format!(
                    "could not inspect source entry '{}': {error}",
                    entry.path().display()
                )
            })?;
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "source model-only root contains symlink '{}'",
                    entry.path().display()
                ));
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                let relative = entry
                    .path()
                    .strip_prefix(root)
                    .map_err(|_| {
                        format!(
                            "source entry '{}' escaped model-only root",
                            entry.path().display()
                        )
                    })?
                    .to_path_buf();
                if relative
                    .extension()
                    .and_then(|extension| extension.to_str())
                    != Some("json")
                {
                    return Err(format!(
                        "model-only root contains non-JSON file '{}'",
                        relative.display()
                    ));
                }
                files.insert(relative);
            } else {
                return Err(format!(
                    "model-only root contains a non-regular entry '{}'",
                    entry.path().display()
                ));
            }
        }
    }
    Ok(files)
}

fn default_weight() -> u32 {
    1
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBlockStateDocument {
    variants: UniqueStringMap<RawBlockStateChoice>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBlockStateChoice {
    model: String,
    #[serde(default)]
    x: u16,
    #[serde(default)]
    y: u16,
    #[serde(default, rename = "uvlock")]
    uv_lock: bool,
    #[serde(default = "default_weight")]
    weight: u32,
}

#[derive(Debug)]
struct UniqueStringMap<T>(BTreeMap<String, T>);

impl<'de, T> Deserialize<'de> for UniqueStringMap<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct UniqueMapVisitor<T>(PhantomData<T>);

        impl<'de, T> Visitor<'de> for UniqueMapVisitor<T>
        where
            T: Deserialize<'de>,
        {
            type Value = UniqueStringMap<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object with unique string keys")
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut values = BTreeMap::new();
                while let Some(key) = access.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom(format!("duplicate object key '{key}'")));
                    }
                    values.insert(key, access.next_value::<T>()?);
                }
                Ok(UniqueStringMap(values))
            }
        }

        deserializer.deserialize_map(UniqueMapVisitor(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::schema::BlockCatalog,
        voxel::{CatalogueLoadContext, load_block_catalogue},
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock must be after UNIX epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "minecraft-source-blockstates-{}-{nonce}-{}",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).expect("temporary test directory must exist");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn canonical_properties_axis() -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([(
            "axis".to_owned(),
            vec!["x".to_owned(), "y".to_owned(), "z".to_owned()],
        )])
    }

    fn load_project_catalogue(root: &Path) -> LoadedBlockCatalogue {
        let source = fs::read_to_string(root.join("data/voxel_block_catalogue.json"))
            .expect("canonical block catalogue must exist");
        let blocks: BlockCatalog = serde_json::from_slice(
            &fs::read(root.join("data/blocks.json")).expect("project block catalogue must exist"),
        )
        .expect("project block catalogue must parse");
        let assets_root = root.join("assets");
        load_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: root.to_path_buf(),
                data_root: root.join("data"),
                project_materials: &blocks,
                assets_root: &assets_root,
            },
        )
        .expect("pinned main voxel catalogue must load")
    }

    fn copy_source_fixture(root: &Path, temp: &TestDirectory) -> PathBuf {
        let assets_root = temp.path().join("assets");
        let model_only_root = assets_root.join("minecraft-1.19.2-models");
        let source_model_root = root.join("assets/minecraft-1.19.2-models");
        copy_directory(&source_model_root, &model_only_root);

        for relative in EXPECTED_OWNER_MAPS {
            let source = root.join("assets").join(relative);
            let destination = assets_root.join(relative);
            fs::create_dir_all(destination.parent().unwrap())
                .expect("owner texture directory must be created");
            fs::copy(source, destination).expect("owner PBR map must be copied");
        }
        fs::copy(
            root.join("data/voxel_blockstate_sources.json"),
            temp.path().join(SOURCE_MANIFEST_NAME),
        )
        .expect("pinned source manifest must be copied");
        fs::copy(
            root.join("data/minecraft_resource_packs.json"),
            temp.path().join("minecraft_resource_packs.json"),
        )
        .expect("ordered resource-root manifest must be copied");
        assets_root
    }

    fn copy_directory(source: &Path, destination: &Path) {
        fs::create_dir_all(destination).expect("destination directory must be created");
        for entry in fs::read_dir(source).expect("source directory must be readable") {
            let entry = entry.expect("source directory entry must be readable");
            let source_path = entry.path();
            let destination_path = destination.join(entry.file_name());
            let file_type = entry
                .file_type()
                .expect("source file type must be readable");
            if file_type.is_dir() {
                copy_directory(&source_path, &destination_path);
            } else {
                assert!(
                    file_type.is_file(),
                    "source fixture must not contain links or special files"
                );
                fs::copy(source_path, destination_path).expect("source fixture file must copy");
            }
        }
    }

    #[test]
    fn parses_pinned_oak_log_axis_variants_and_transforms() {
        let source = r#"{
            "variants": {
                "axis=x": {"model":"minecraft:block/oak_log_horizontal","x":90,"y":90},
                "axis=y": {"model":"minecraft:block/oak_log"},
                "axis=z": {"model":"minecraft:block/oak_log_horizontal","x":90}
            }
        }"#;
        let id = NamespacedId::parse("minecraft:oak_log").unwrap();
        let parsed = parse_source_blockstate(&id, source, &canonical_properties_axis()).unwrap();
        assert_eq!(parsed.variants.len(), 3);
        assert_eq!(parsed.variants[0].when["axis"], "x");
        assert_eq!(parsed.variants[0].transform.x_rotation_degrees, 90);
        assert_eq!(parsed.variants[0].transform.y_rotation_degrees, 90);
        assert_eq!(parsed.variants[1].when["axis"], "y");
        assert_eq!(parsed.variants[1].transform, BlockModelTransform::default());
        assert_eq!(parsed.variants[2].when["axis"], "z");
        assert_eq!(parsed.variants[2].transform.x_rotation_degrees, 90);
        assert_eq!(parsed.variants[2].transform.y_rotation_degrees, 0);
    }

    #[test]
    fn rejects_incomplete_or_unknown_state_selector_domains() {
        let id = NamespacedId::parse("minecraft:oak_log").unwrap();
        let missing = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(
            parse_source_blockstate(&id, missing, &canonical_properties_axis())
                .unwrap_err()
                .contains("selector domain")
        );
        let unknown = r#"{"variants":{"axis=sideways":{"model":"minecraft:block/oak_log"},"axis=x":{"model":"minecraft:block/oak_log"},"axis=y":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(
            parse_source_blockstate(&id, unknown, &canonical_properties_axis())
                .unwrap_err()
                .contains("unsupported value")
        );
        let extra = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log"},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"},"axis=diagonal":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(parse_source_blockstate(&id, extra, &canonical_properties_axis()).is_err());
    }

    #[test]
    fn rejects_multipart_duplicate_selectors_and_unsupported_variant_fields() {
        let id = NamespacedId::parse("minecraft:oak_log").unwrap();
        let multipart = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log"},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}},"multipart":[]}"#;
        assert!(serde_json::from_str::<RawBlockStateDocument>(multipart).is_err());
        let duplicate = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log"},"axis=x":{"model":"minecraft:block/oak_log"},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(parse_source_blockstate(&id, duplicate, &canonical_properties_axis()).is_err());
        let extra = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log","uvlock":false,"forge_marker":1},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(parse_source_blockstate(&id, extra, &canonical_properties_axis()).is_err());
    }

    #[test]
    fn rejects_invalid_rotation_weight_model_namespace_and_property_repetition() {
        let id = NamespacedId::parse("minecraft:oak_log").unwrap();
        let rotation = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log","x":45},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(
            parse_source_blockstate(&id, rotation, &canonical_properties_axis())
                .unwrap_err()
                .contains("rotation")
        );
        let weight = r#"{"variants":{"axis=x":{"model":"minecraft:block/oak_log","weight":0},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(
            parse_source_blockstate(&id, weight, &canonical_properties_axis())
                .unwrap_err()
                .contains("zero model weight")
        );
        let namespace = r#"{"variants":{"axis=x":{"model":"other:block/oak_log"},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(parse_source_blockstate(&id, namespace, &canonical_properties_axis()).is_err());
        let repeated_property = r#"{"variants":{"axis=x,axis=y":{"model":"minecraft:block/oak_log"},"axis=y":{"model":"minecraft:block/oak_log"},"axis=z":{"model":"minecraft:block/oak_log"}}}"#;
        assert!(
            parse_source_blockstate(&id, repeated_property, &canonical_properties_axis())
                .unwrap_err()
                .contains("repeats property")
        );
    }

    #[test]
    fn parses_unconditional_single_model_variants() {
        let id = NamespacedId::parse("minecraft:sponge").unwrap();
        let source = r#"{"variants":{"":{"model":"minecraft:block/sponge"}}}"#;
        let parsed = parse_source_blockstate(&id, source, &BTreeMap::new()).unwrap();
        assert_eq!(parsed.variants.len(), 1);
        assert!(parsed.variants[0].when.is_empty());
        assert_eq!(
            parsed.variants[0].model_id,
            NamespacedId::parse("minecraft:block/sponge").unwrap()
        );
        assert_eq!(parsed.variants[0].transform, BlockModelTransform::default());
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn owner_source_catalog_loads_without_registering_unresolved_candidates() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let source = MinecraftBlockStateAssetCatalog::load(
            &root.join("data"),
            &root.join("assets"),
            &catalogue,
        )
        .unwrap();

        assert_eq!(source.blockstates.len(), 4);
        assert_eq!(source.model_dependencies.len(), 10);
        assert_eq!(source.owner_map_paths.len(), 15);
        let oak = source
            .definition(&NamespacedId::parse("minecraft:oak_log").unwrap())
            .unwrap();
        assert_eq!(oak.variants.len(), 3);
        let expected = [
            ("x", "minecraft:block/oak_log_horizontal", 90, 90),
            ("y", "minecraft:block/oak_log", 0, 0),
            ("z", "minecraft:block/oak_log_horizontal", 90, 0),
        ];
        for (variant, (axis, model, x, y)) in oak.variants.iter().zip(expected) {
            assert_eq!(variant.when["axis"], axis);
            assert_eq!(variant.model_id.to_string(), model);
            assert_eq!(variant.transform.x_rotation_degrees, x);
            assert_eq!(variant.transform.y_rotation_degrees, y);
        }
        for id in ["oak_planks", "sponge", "wet_sponge"] {
            let definition = source
                .definition(&NamespacedId::parse(&format!("minecraft:{id}")).unwrap())
                .unwrap();
            assert_eq!(definition.variants.len(), 1);
            assert!(definition.variants[0].when.is_empty());
        }
        for id in EXPECTED_BLOCK_IDS {
            let id = NamespacedId::parse(id).unwrap();
            assert!(catalogue.registry.definition(&id).is_none());
            let entry = catalogue
                .ordered_entries
                .iter()
                .find(|entry| entry.block_id == id.to_string())
                .unwrap();
            assert_eq!(entry.status, MappingStatus::Unresolved);
            assert!(entry.definition.is_none());
            assert!(entry.material_handle.is_none());
            assert!(entry.collision_shape_id.is_none());
        }
        assert_eq!(
            source.owner_texture_paths.len(),
            5,
            "all referenced model albedos should resolve through the owner root"
        );
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn tampered_source_manifest_digest_fails_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        let mut source: serde_json::Value = serde_json::from_slice(
            &fs::read(root.join("data/voxel_blockstate_sources.json")).unwrap(),
        )
        .unwrap();
        source["blockstates"][0]["blake3"] = serde_json::json!("0".repeat(64));
        fs::write(
            temp.path().join(SOURCE_MANIFEST_NAME),
            serde_json::to_vec_pretty(&source).unwrap(),
        )
        .unwrap();
        fs::copy(
            root.join("data/minecraft_resource_packs.json"),
            temp.path().join("minecraft_resource_packs.json"),
        )
        .unwrap();

        let error =
            MinecraftBlockStateAssetCatalog::load(temp.path(), &root.join("assets"), &catalogue)
                .unwrap_err();
        assert!(
            error.contains("source blockstate manifest BLAKE3 mismatch"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn changed_pinned_blockstate_resource_bytes_fail_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        let assets_root = copy_source_fixture(&root, &temp);
        let path = assets_root.join("minecraft-1.19.2-models/blockstates/oak_log.json");
        let mut bytes = fs::read(&path).expect("pinned source blockstate must be readable");
        bytes.push(b'\n');
        fs::write(&path, bytes).expect("tampered source blockstate must be written");

        let error = MinecraftBlockStateAssetCatalog::load(temp.path(), &assets_root, &catalogue)
            .unwrap_err();
        assert!(
            error.contains("blockstate 'minecraft:oak_log' BLAKE3 mismatch"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn missing_owner_albedo_fails_closed_without_vanilla_texture_fallback() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        let assets_root = copy_source_fixture(&root, &temp);
        fs::remove_file(assets_root.join("textures/block/wet_sponge.png"))
            .expect("test owner albedo must be removed");

        let error = MinecraftBlockStateAssetCatalog::load(temp.path(), &assets_root, &catalogue)
            .unwrap_err();
        assert!(
            error.contains("owner PBR map") && error.contains("unavailable"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn structural_root_with_textures_fails_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        let assets_root = copy_source_fixture(&root, &temp);
        let texture_dir = assets_root.join("minecraft-1.19.2-models/textures");
        fs::create_dir_all(&texture_dir).expect("structural texture directory must be created");
        fs::write(texture_dir.join("vanilla-decoy.png"), b"decoy")
            .expect("structural decoy must be written");

        let error = MinecraftBlockStateAssetCatalog::load(temp.path(), &assets_root, &catalogue)
            .unwrap_err();
        assert!(error.contains("contains a textures directory"), "{error}");
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn incorrect_root_order_fails_closed_before_source_read() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        fs::copy(
            root.join("data/voxel_blockstate_sources.json"),
            temp.path().join(SOURCE_MANIFEST_NAME),
        )
        .unwrap();
        let mut roots: serde_json::Value = serde_json::from_slice(
            &fs::read(root.join("data/minecraft_resource_packs.json")).unwrap(),
        )
        .unwrap();
        roots["namespace_roots"].as_array_mut().unwrap().swap(0, 1);
        fs::write(
            temp.path().join("minecraft_resource_packs.json"),
            serde_json::to_vec_pretty(&roots).unwrap(),
        )
        .unwrap();

        let error =
            MinecraftBlockStateAssetCatalog::load(temp.path(), &root.join("assets"), &catalogue)
                .unwrap_err();
        assert!(error.contains("must be ordered owner assets"), "{error}");
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn changed_pinned_model_resource_bytes_fail_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        let assets_root = copy_source_fixture(&root, &temp);
        let path = assets_root.join("minecraft-1.19.2-models/models/block/oak_log.json");
        let mut bytes = fs::read(&path).expect("pinned model must be readable");
        bytes.push(b'\n');
        fs::write(&path, bytes).expect("tampered model must be written");

        let error = MinecraftBlockStateAssetCatalog::load(temp.path(), &assets_root, &catalogue)
            .unwrap_err();
        assert!(
            error.contains("model 'minecraft:block/oak_log' BLAKE3 mismatch"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn incomplete_pinned_model_dependency_file_set_fails_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        let assets_root = copy_source_fixture(&root, &temp);
        fs::remove_file(assets_root.join("minecraft-1.19.2-models/models/block/block.json"))
            .expect("one required parent-model resource must be removed");

        let error = MinecraftBlockStateAssetCatalog::load(temp.path(), &assets_root, &catalogue)
            .unwrap_err();
        assert!(
            error.contains("file set differs from the pinned 14-resource closure"),
            "{error}"
        );
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn duplicate_source_root_declaration_fails_closed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        fs::copy(
            root.join("data/voxel_blockstate_sources.json"),
            temp.path().join(SOURCE_MANIFEST_NAME),
        )
        .unwrap();
        let mut roots: serde_json::Value = serde_json::from_slice(
            &fs::read(root.join("data/minecraft_resource_packs.json")).unwrap(),
        )
        .unwrap();
        let duplicate = roots["namespace_roots"][0].clone();
        roots["namespace_roots"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        fs::write(
            temp.path().join("minecraft_resource_packs.json"),
            serde_json::to_vec_pretty(&roots).unwrap(),
        )
        .unwrap();

        let error =
            MinecraftBlockStateAssetCatalog::load(temp.path(), &root.join("assets"), &catalogue)
                .unwrap_err();
        assert!(error.contains("repeats namespace root"), "{error}");
    }

    #[test]
    #[ignore = "local-only: requires private C45 structural JSON and owner maps; run with --ignored on provisioned ACER"]
    fn malformed_source_manifest_fails_closed_before_resource_loading() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            root.join("assets/minecraft-1.19.2-models/blockstates/oak_log.json")
                .is_file(),
            "private C45 structural JSON and owner-map fixture is required; run with --ignored on provisioned ACER"
        );
        let catalogue = load_project_catalogue(&root);
        let temp = TestDirectory::new();
        fs::write(
            temp.path().join(SOURCE_MANIFEST_NAME),
            br#"{ "schema_version": 1, "blockstates": [ "#,
        )
        .unwrap();
        fs::copy(
            root.join("data/minecraft_resource_packs.json"),
            temp.path().join("minecraft_resource_packs.json"),
        )
        .unwrap();

        let error =
            MinecraftBlockStateAssetCatalog::load(temp.path(), &root.join("assets"), &catalogue)
                .unwrap_err();
        assert!(
            error.contains("source blockstate manifest BLAKE3 mismatch"),
            "{error}"
        );
    }
}
