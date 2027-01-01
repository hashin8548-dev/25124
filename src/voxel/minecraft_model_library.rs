//! In-memory, source-pinned Minecraft 1.19.2 block model and blockstate library.
//!
//! The generated implementation manifest is an intermediate representation produced from the
//! exact client-JAR closure index. This module restores the parsed model inheritance graph and
//! blockstate application selectors without converting visual geometry into gameplay physics.
//! Texture records are provenance only; material ownership and GPU image loading stay separate.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

use serde_json::{Map, Value};

use super::{
    BlockModelTransform, BlockPosition, MinecraftBlockModel, MinecraftModelMaterialBatch,
    MinecraftModelSet, NamespacedId,
    minecraft_block_rendering_seed, minecraft_weighted_choice_index,
    minecraft_weighted_choice_random_after, parse_minecraft_resource_identifier,
};

pub const MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_FORMAT: &str =
    "voxel-block-implementation-manifest";
pub const MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_VERSION: u32 = 1;
pub const MINECRAFT_MODEL_LIBRARY_SCHEMA: &str = "minecraft-model-closure-index/v2";
pub const MINECRAFT_1_19_2_MODEL_COUNT: usize = 1_728;
pub const MINECRAFT_1_19_2_TEXTURE_COUNT: usize = 829;
pub const MINECRAFT_1_19_2_BLOCKSTATE_COUNT: usize = 911;
pub const MAX_MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_BYTES: u64 = 128 * 1024 * 1024;

const SHA256_HEX_LENGTH: usize = 64;
const SOURCE_TEXTURE_POLICY: &str = "reference_only_owner_material_required";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinecraftSourceModelPin {
    pub resource_path: String,
    pub sha256: String,
    pub parent_model_id: Option<NamespacedId>,
    pub has_elements: bool,
    pub unsupported_constructs: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinecraftSourceTexturePin {
    pub resource_path: String,
    pub sha256: String,
    pub byte_length: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MinecraftSourceModelPredicate {
    Always,
    All(BTreeMap<String, BTreeSet<String>>),
    Any(Vec<Self>),
}

impl MinecraftSourceModelPredicate {
    pub fn matches(&self, properties: &BTreeMap<String, String>) -> bool {
        match self {
            Self::Always => true,
            Self::All(required) => required
                .iter()
                .all(|(name, values)| properties.get(name).is_some_and(|value| values.contains(value))),
            Self::Any(alternatives) => alternatives
                .iter()
                .any(|alternative| alternative.matches(properties)),
        }
    }

    fn validate_domains(
        &self,
        block_id: &NamespacedId,
        domains: &BTreeMap<String, BTreeSet<String>>,
    ) -> Result<(), String> {
        match self {
            Self::Always => Ok(()),
            Self::All(required) => {
                for (name, values) in required {
                    let allowed = domains.get(name).ok_or_else(|| {
                        format!(
                            "source blockstate '{block_id}' selector references undeclared property '{name}'"
                        )
                    })?;
                    if values.is_empty() || !values.iter().all(|value| allowed.contains(value)) {
                        return Err(format!(
                            "source blockstate '{block_id}' selector uses unsupported {name} value set [{}]",
                            values.iter().cloned().collect::<Vec<_>>().join("|")
                        ));
                    }
                }
                Ok(())
            }
            Self::Any(alternatives) => {
                if alternatives.is_empty() {
                    return Err(format!(
                        "source blockstate '{block_id}' contains an empty OR selector"
                    ));
                }
                for alternative in alternatives {
                    alternative.validate_domains(block_id, domains)?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MinecraftSourceBlockstateSelector {
    Variant {
        when: BTreeMap<String, BTreeSet<String>>,
    },
    Multipart {
        part_index: usize,
        when: MinecraftSourceModelPredicate,
    },
}

impl MinecraftSourceBlockstateSelector {
    fn matches(&self, properties: &BTreeMap<String, String>) -> bool {
        match self {
            Self::Variant { when } => when
                .iter()
                .all(|(name, values)| properties.get(name).is_some_and(|value| values.contains(value))),
            Self::Multipart { when, .. } => when.matches(properties),
        }
    }

    fn specificity(&self) -> usize {
        match self {
            Self::Variant { when } => when.len(),
            Self::Multipart { when, .. } => match when {
                MinecraftSourceModelPredicate::Always => 0,
                MinecraftSourceModelPredicate::All(required) => required.len(),
                // The OR tree can contain different numbers of conditions. It is additive
                // multipart logic, not a competing variant selector, so it is not ranked.
                MinecraftSourceModelPredicate::Any(_) => 0,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinecraftSourceBlockModelApplication {
    pub model_id: NamespacedId,
    pub root_model_closure: NamespacedId,
    pub selector: MinecraftSourceBlockstateSelector,
    pub transform: BlockModelTransform,
    pub weight: u32,
    /// Original deterministic order within one blockstate alternative group.
    pub apply_index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinecraftSourceBlockstate {
    pub block_id: NamespacedId,
    pub resource_path: String,
    pub sha256: String,
    /// Complete allowed value domains from the canonical Minecraft block identity.
    pub state_domains: BTreeMap<String, BTreeSet<String>>,
    /// Canonical default property values from the compiled identity record.
    /// None means the source record could not be safely interpreted.
    pub default_properties: Option<BTreeMap<String, String>>,
    /// Fail-closed diagnostics for an unavailable canonical default property map.
    pub default_state_blockers: Vec<String>,
    pub closure_complete: bool,
    pub applications: Vec<MinecraftSourceBlockModelApplication>,
    pub blockers: Vec<String>,
}

/// CPU-resolved source model output for one selected blockstate application.
/// Unsupported constructs remain explicit alongside the generated geometry batches.
#[derive(Clone, Debug, PartialEq)]
pub struct MinecraftSourceResolvedModel {
    pub application: MinecraftSourceBlockModelApplication,
    pub parent_chain: Vec<NamespacedId>,
    pub unsupported_constructs: Vec<Value>,
    pub material_batches: Vec<MinecraftModelMaterialBatch>,
}

/// Complete source-backed model AST and blockstate selector library for the pinned 1.19.2
/// vanilla identity partition. No source texture is silently used as a project material.
#[derive(Clone, Debug)]
pub struct MinecraftBlockModelLibrary {
    models: MinecraftModelSet,
    model_pins: BTreeMap<NamespacedId, MinecraftSourceModelPin>,
    texture_pins: BTreeMap<NamespacedId, MinecraftSourceTexturePin>,
    blockstates: BTreeMap<NamespacedId, MinecraftSourceBlockstate>,
    closure_sha256: String,
}

impl MinecraftBlockModelLibrary {
    /// Load the deterministic compiler artifact produced by
    /// scripts/generate_voxel_block_implementations.mjs.
    pub fn load_implementation_manifest(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|error| {
            format!(
                "could not open generated block implementation manifest '{}': {error}",
                path.display()
            )
        })?;
        let mut bytes = Vec::new();
        file.take(MAX_MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                format!(
                    "could not read generated block implementation manifest '{}': {error}",
                    path.display()
                )
            })?;
        if bytes.len() as u64 > MAX_MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_BYTES {
            return Err(format!(
                "generated block implementation manifest '{}' exceeds {} bytes",
                path.display(),
                MAX_MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_BYTES
            ));
        }
        let source = std::str::from_utf8(&bytes).map_err(|error| {
            format!(
                "generated block implementation manifest '{}' is not valid UTF-8: {error}",
                path.display()
            )
        })?;
        Self::from_implementation_manifest_json(source)
    }

    pub fn from_implementation_manifest_json(source: &str) -> Result<Self, String> {
        let document: Value = serde_json::from_str(source)
            .map_err(|error| format!("generated block implementation manifest is invalid JSON: {error}"))?;
        let root = require_object(&document, "implementation manifest")?;
        if root.get("format").and_then(Value::as_str)
            != Some(MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_FORMAT)
            || root.get("format_version").and_then(Value::as_u64)
                != Some(u64::from(MINECRAFT_BLOCK_IMPLEMENTATION_MANIFEST_VERSION))
        {
            return Err("unsupported generated block implementation manifest format/version".to_owned());
        }

        let provenance = require_object(field(root, "provenance")?, "manifest provenance")?;
        let closure_pin = require_object(field(provenance, "model_closure_index")?, "model closure provenance")?;
        let closure_sha256 = require_digest(
            field(closure_pin, "sha256")?,
            "model closure index SHA-256",
        )?;

        let coverage = require_object(field(root, "coverage")?, "manifest coverage")?;
        let source_stats = require_object(field(coverage, "source_model_library")?, "source model library coverage")?;
        let library = require_object(field(root, "source_model_library")?, "source model library")?;
        if library.get("schema").and_then(Value::as_str) != Some(MINECRAFT_MODEL_LIBRARY_SCHEMA) {
            return Err("unsupported source model library schema".to_owned());
        }
        let raw_models = require_array(field(library, "models")?, "source model library models")?;
        let raw_textures = require_array(field(library, "textures")?, "source model library textures")?;
        if raw_models.len() != MINECRAFT_1_19_2_MODEL_COUNT
            || raw_textures.len() != MINECRAFT_1_19_2_TEXTURE_COUNT
            || source_stats.get("model_count").and_then(Value::as_u64)
                != Some(MINECRAFT_1_19_2_MODEL_COUNT as u64)
            || source_stats.get("texture_count").and_then(Value::as_u64)
                != Some(MINECRAFT_1_19_2_TEXTURE_COUNT as u64)
        {
            return Err(format!(
                "pinned Minecraft 1.19.2 source model library must contain {} models and {} textures",
                MINECRAFT_1_19_2_MODEL_COUNT,
                MINECRAFT_1_19_2_TEXTURE_COUNT
            ));
        }

        let mut model_documents = Vec::with_capacity(raw_models.len());
        let mut model_pins = BTreeMap::new();
        for (index, raw) in raw_models.iter().enumerate() {
            let model = require_object(raw, &format!("source models[{index}]"))?;
            let model_id = parse_canonical_id(field(model, "model_id")?, "source model ID")?;
            let resource_path = require_resource_path(
                field(model, "resource_path")?,
                "models",
                "json",
                &model_id,
            )?;
            let sha256 = require_digest(field(model, "sha256")?, "source model SHA-256")?;
            let has_elements = field(model, "has_elements")?
                .as_bool()
                .ok_or_else(|| format!("source model '{model_id}' has no boolean has_elements flag"))?;
            let raw_elements = model.get("elements").unwrap_or(&Value::Null);
            let unsupported_constructs = require_array(
                field(model, "unsupported_constructs")?,
                &format!("source model '{model_id}' unsupported_constructs"),
            )?
            .clone();
            let mut elements = if has_elements {
                Some(require_array(raw_elements, &format!("source model '{model_id}' elements"))?.clone())
            } else {
                if !raw_elements.is_null() {
                    return Err(format!(
                        "source model '{model_id}' contains elements while has_elements is false"
                    ));
                }
                None
            };

            // Worker15 records malformed vanilla cullface values explicitly. Preserve the
            // exact unsupported source record, but remove only that invalid cull hint from
            // the parsed AST; silently mapping "bottom" to "down" would invent semantics.
            if let Some(elements) = elements.as_mut() {
                const VALID_CULL_FACES: [&str; 6] =
                    ["down", "up", "north", "south", "west", "east"];
                for (element_index, element) in elements.iter_mut().enumerate() {
                    let Some(faces) = element.get_mut("faces").and_then(Value::as_object_mut) else {
                        continue;
                    };
                    for (face_name, face) in faces.iter_mut() {
                        let Some(face_object) = face.as_object_mut() else {
                            return Err(format!(
                                "source model '{model_id}' element {element_index} face '{face_name}' must be an object"
                            ));
                        };
                        let Some(cullface) = face_object.get("cullface").and_then(Value::as_str) else {
                            continue;
                        };
                        if VALID_CULL_FACES.contains(&cullface) {
                            continue;
                        }
                        let pinned_unsupported = unsupported_constructs.iter().any(|item| {
                            item.get("construct").and_then(Value::as_str)
                                == Some("face.invalid_cullface")
                                && item.get("element_index").and_then(Value::as_u64)
                                    == Some(element_index as u64)
                                && item.get("face").and_then(Value::as_str) == Some(face_name)
                        });
                        if !pinned_unsupported {
                            return Err(format!(
                                "source model '{model_id}' has invalid cullface '{cullface}' without a matching pinned unsupported-construct record"
                            ));
                        }
                        face_object.remove("cullface");
                    }
                }
            }
            let raw_parent = model.get("parent_model_id").unwrap_or(&Value::Null);
            let parent_model_id = if raw_parent.is_null() {
                None
            } else {
                Some(parse_canonical_id(raw_parent, "source model parent ID")?)
            };
            let textures = require_object(field(model, "textures")?, &format!("source model '{model_id}' textures"))?;
            let model_metadata = require_object(
                field(model, "model_metadata")?,
                &format!("source model '{model_id}' metadata"),
            )?;

            let mut json = Map::new();
            if let Some(parent) = &parent_model_id {
                json.insert("parent".to_owned(), Value::String(parent.to_string()));
            }
            json.insert("textures".to_owned(), Value::Object(textures.clone()));
            if let Some(elements) = elements {
                json.insert("elements".to_owned(), Value::Array(elements));
            }
            for (key, value) in model_metadata {
                json.insert(key.clone(), value.clone());
            }
            let parsed = MinecraftBlockModel::parse(&Value::Object(json).to_string())
                .map_err(|error| format!("source model '{model_id}' failed AST validation: {error}"))?;
            model_documents.push((model_id.clone(), parsed));
            if model_pins.insert(
                model_id.clone(),
                MinecraftSourceModelPin {
                    resource_path,
                    sha256,
                    parent_model_id,
                    has_elements,
                    unsupported_constructs,
                },
            ).is_some() {
                return Err(format!("source model library repeats '{model_id}'"));
            }
        }

        for (model_id, pin) in &model_pins {
            if let Some(parent) = &pin.parent_model_id {
                if !model_pins.contains_key(parent) {
                    return Err(format!(
                        "source model '{model_id}' references missing pinned parent '{parent}'"
                    ));
                }
            }
        }

        let mut texture_pins = BTreeMap::new();
        for (index, raw) in raw_textures.iter().enumerate() {
            let texture = require_object(raw, &format!("source textures[{index}]"))?;
            let texture_id = parse_canonical_id(field(texture, "texture_id")?, "source texture ID")?;
            let resource_path = require_resource_path(
                field(texture, "resource_path")?,
                "textures",
                "png",
                &texture_id,
            )?;
            let sha256 = require_digest(field(texture, "sha256")?, "source texture SHA-256")?;
            let byte_length = field(texture, "byte_length")?
                .as_u64()
                .filter(|value| *value > 0)
                .ok_or_else(|| format!("source texture '{texture_id}' has invalid byte_length"))?;
            if field(texture, "png_signature_valid")?.as_bool() != Some(true) {
                return Err(format!("source texture '{texture_id}' has no validated PNG signature"));
            }
            if field(texture, "material_usage_policy")?.as_str()
                != Some(SOURCE_TEXTURE_POLICY)
            {
                return Err(format!("source texture '{texture_id}' has an unexpected material usage policy"));
            }
            if texture_pins.insert(
                texture_id.clone(),
                MinecraftSourceTexturePin {
                    resource_path,
                    sha256,
                    byte_length,
                },
            ).is_some() {
                return Err(format!("source texture library repeats '{texture_id}'"));
            }
        }

        // Direct resource references must resolve inside this pinned texture table. Texture
        // variables beginning with '#' are resolved later through MinecraftModelSet inheritance.
        for (model_id, parsed) in &model_documents {
            for (name, reference) in &parsed.textures {
                if reference.starts_with('#') {
                    continue;
                }
                let texture_id = parse_minecraft_resource_identifier(reference).map_err(|error| {
                    format!("model '{model_id}' texture variable '{name}' is invalid: {error}")
                })?;
                if !texture_pins.contains_key(&texture_id) {
                    return Err(format!(
                        "model '{model_id}' texture variable '{name}' references missing pinned texture '{texture_id}'"
                    ));
                }
            }
        }

        let models = MinecraftModelSet::from_documents(model_documents)?;
        let rows = require_array(field(root, "blocks")?, "implementation manifest blocks")?;
        if rows.len() != 995 {
            return Err(format!(
                "implementation manifest must contain all 995 canonical identities, found {}",
                rows.len()
            ));
        }
        let mut blockstates = BTreeMap::new();
        for (index, raw) in rows.iter().enumerate() {
            let block = require_object(raw, &format!("implementation blocks[{index}]"))?;
            let block_id = parse_canonical_id(field(block, "block_id")?, "canonical block ID")?;
            let state_properties = block.get("state_properties");
            let domains = parse_state_domains(block_id.clone(), state_properties)?;
            let (default_properties, default_state_blockers) =
                match parse_state_defaults(block_id.clone(), state_properties, &domains) {
                    Ok(properties) => (Some(properties), Vec::new()),
                    Err(error) => (None, vec![error]),
                };
            let source = block.get("model_source").unwrap_or(&Value::Null);
            if source.is_null() {
                continue;
            }
            let source = require_object(source, &format!("'{block_id}' model_source"))?;
            let closure_status = field(source, "closure_status")?
                .as_str()
                .ok_or_else(|| format!("'{block_id}' has no model closure status"))?;
            if closure_status != "complete" && closure_status != "incomplete" {
                return Err(format!("'{block_id}' has invalid model closure status"));
            }
            let blockstate = require_object(field(source, "blockstate")?, &format!("'{block_id}' blockstate pin"))?;
            let resource_path = require_resource_path(
                field(blockstate, "resource_path")?,
                "blockstates",
                "json",
                &block_id,
            )?;
            let sha256 = require_digest(field(blockstate, "sha256")?, &format!("'{block_id}' blockstate SHA-256"))?;
            let raw_applications = require_array(
                field(source, "model_applications")?,
                &format!("'{block_id}' model applications"),
            )?;
            let mut applications = Vec::with_capacity(raw_applications.len());
            let mut groups = BTreeSet::new();

            for (application_index, raw_application) in raw_applications.iter().enumerate() {
                let raw_application = require_object(
                    raw_application,
                    &format!("'{block_id}' model applications[{application_index}]"),
                )?;
                let model_id = parse_canonical_id(
                    field(raw_application, "model_id")?,
                    &format!("'{block_id}' model application ID"),
                )?;
                if models.get(&model_id).is_none() {
                    return Err(format!(
                        "blockstate '{block_id}' references missing model '{model_id}'"
                    ));
                }
                let root_raw = raw_application.get("root_model_closure").unwrap_or(&Value::Null);
                if root_raw.is_null() {
                    return Err(format!(
                        "blockstate '{block_id}' model '{model_id}' has no completed root closure"
                    ));
                }
                let root_model_closure =
                    parse_canonical_id(root_raw, "model application root closure ID")?;
                if models.get(&root_model_closure).is_none() {
                    return Err(format!(
                        "blockstate '{block_id}' references missing root model '{root_model_closure}'"
                    ));
                }
                let app = require_object(
                    field(raw_application, "application")?,
                    &format!("'{block_id}' model application body"),
                )?;
                let app_model = parse_canonical_id(field(app, "model")?, "application model ID")?;
                if app_model != model_id {
                    return Err(format!(
                        "blockstate '{block_id}' application model '{app_model}' disagrees with indexed model '{model_id}'"
                    ));
                }
                let x_rotation_degrees = parse_rotation(app.get("x"), "block model X rotation")?;
                let y_rotation_degrees = parse_rotation(app.get("y"), "block model Y rotation")?;
                let uv_lock = app.get("uvlock").and_then(Value::as_bool).unwrap_or(false);
                let weight = app.get("weight").map_or(Ok(1), |value| {
                    value.as_u64()
                        .and_then(|number| u32::try_from(number).ok())
                        .filter(|number| *number > 0)
                        .ok_or_else(|| {
                            format!("blockstate '{block_id}' model '{model_id}' has invalid weight")
                        })
                })?;
                let transform = BlockModelTransform {
                    x_rotation_degrees,
                    y_rotation_degrees,
                    mirror_u: false,
                    uv_lock,
                };
                transform.validate()?;
                let apply_index = field(raw_application, "apply_index")?
                    .as_u64()
                    .and_then(|number| u32::try_from(number).ok())
                    .ok_or_else(|| format!("blockstate '{block_id}' has invalid apply_index"))?;
                let selector_type = field(raw_application, "selector_type")?
                    .as_str()
                    .ok_or_else(|| format!("blockstate '{block_id}' has no selector_type"))?;
                let selector_raw = field(raw_application, "selector")?;
                let selector = match selector_type {
                    "variant" => {
                        let selector_text = selector_raw.as_str().ok_or_else(|| {
                            format!("blockstate '{block_id}' variant selector must be a string")
                        })?;
                        let when = parse_variant_selector(selector_text, &block_id)?;
                        validate_selector_domains(&block_id, &when, &domains)?;
                        MinecraftSourceBlockstateSelector::Variant { when }
                    }
                    "multipart" => {
                        let selector = require_object(
                            selector_raw,
                            &format!("blockstate '{block_id}' multipart selector"),
                        )?;
                        let part_index = field(selector, "part_index")?
                            .as_u64()
                            .and_then(|number| usize::try_from(number).ok())
                            .ok_or_else(|| format!("blockstate '{block_id}' has invalid multipart part_index"))?;
                        let when = parse_predicate(selector.get("when").unwrap_or(&Value::Null), &block_id)?;
                        when.validate_domains(&block_id, &domains)?;
                        MinecraftSourceBlockstateSelector::Multipart { part_index, when }
                    }
                    other => return Err(format!("blockstate '{block_id}' uses unsupported selector type '{other}'")),
                };
                let group_key = selector_group_key(&selector);
                if !groups.insert((group_key, apply_index)) {
                    return Err(format!(
                        "blockstate '{block_id}' repeats a model application index within one selector group"
                    ));
                }
                applications.push(MinecraftSourceBlockModelApplication {
                    model_id,
                    root_model_closure,
                    selector,
                    transform,
                    weight,
                    apply_index,
                });
            }

            let blockers = require_array(field(source, "blockers")?, &format!("'{block_id}' model blockers"))?
                .iter()
                .map(|value| value.as_str().map(str::to_owned).ok_or_else(|| {
                    format!("'{block_id}' model blocker must be a string")
                }))
                .collect::<Result<Vec<_>, _>>()?;
            if blockstates.insert(block_id.clone(), MinecraftSourceBlockstate {
                block_id: block_id.clone(),
                resource_path,
                sha256,
                state_domains: domains,
                default_properties,
                default_state_blockers,
                closure_complete: closure_status == "complete",
                applications,
                blockers,
            }).is_some() {
                return Err(format!("implementation manifest repeats blockstate '{block_id}'"));
            }
        }
        if blockstates.len() != MINECRAFT_1_19_2_BLOCKSTATE_COUNT {
            return Err(format!(
                "pinned Minecraft 1.19.2 model library must cover {} blockstate identities, found {}",
                MINECRAFT_1_19_2_BLOCKSTATE_COUNT,
                blockstates.len()
            ));
        }

        Ok(Self {
            models,
            model_pins,
            texture_pins,
            blockstates,
            closure_sha256,
        })
    }

    pub fn model(&self, id: &NamespacedId) -> Option<&MinecraftBlockModel> {
        self.models.get(id)
    }

    pub fn resolve_model(
        &self,
        root_id: &NamespacedId,
    ) -> Result<super::ResolvedMinecraftBlockModel, String> {
        self.models.resolve(root_id)
    }

    pub fn model_pin(&self, id: &NamespacedId) -> Option<&MinecraftSourceModelPin> {
        self.model_pins.get(id)
    }

    pub fn texture_pin(&self, id: &NamespacedId) -> Option<&MinecraftSourceTexturePin> {
        self.texture_pins.get(id)
    }

    pub fn blockstate(&self, id: &NamespacedId) -> Option<&MinecraftSourceBlockstate> {
        self.blockstates.get(id)
    }

    pub fn model_count(&self) -> usize {
        self.model_pins.len()
    }

    pub fn texture_count(&self) -> usize {
        self.texture_pins.len()
    }

    pub fn blockstate_count(&self) -> usize {
        self.blockstates.len()
    }

    pub fn closure_sha256(&self) -> &str {
        &self.closure_sha256
    }

    /// Return the blockstate model alternatives that match one canonical property map.
    ///
    /// Variant blockstates select the most-specific matching selector; all weighted choices
    /// within that selector group are returned in source order. Multipart blockstates apply
    /// every matching part and preserve the original alternatives within each part.
    pub fn matching_applications<'a>(
        &'a self,
        block_id: &NamespacedId,
        properties: &BTreeMap<String, String>,
    ) -> Result<Vec<&'a MinecraftSourceBlockModelApplication>, String> {
        let Some(blockstate) = self.blockstates.get(block_id) else {
            return Ok(Vec::new());
        };
        if !blockstate.closure_complete {
            return Err(format!(
                "blockstate '{block_id}' model closure is incomplete: {}",
                blockstate.blockers.join("; ")
            ));
        }
        let has_variants = blockstate.applications.iter().any(|application| {
            matches!(application.selector, MinecraftSourceBlockstateSelector::Variant { .. })
        });
        let has_multipart = blockstate.applications.iter().any(|application| {
            matches!(application.selector, MinecraftSourceBlockstateSelector::Multipart { .. })
        });
        if has_variants && has_multipart {
            return Err(format!(
                "blockstate '{block_id}' mixes variant and multipart model applications"
            ));
        }

        let mut selected = Vec::new();
        if has_variants {
            let winning_specificity = blockstate
                .applications
                .iter()
                .filter(|application| application.selector.matches(properties))
                .map(|application| application.selector.specificity())
                .max();
            let Some(winning_specificity) = winning_specificity else {
                return Ok(selected);
            };
            selected.extend(blockstate.applications.iter().filter(|application| {
                application.selector.matches(properties)
                    && application.selector.specificity() == winning_specificity
            }));
            selected.sort_by_key(|application| application.apply_index);
            return Ok(selected);
        }

        let mut selected_parts = BTreeSet::new();
        for application in &blockstate.applications {
            if let MinecraftSourceBlockstateSelector::Multipart { part_index, .. } =
                &application.selector
            {
                if application.selector.matches(properties) {
                    selected_parts.insert(*part_index);
                }
            }
        }
        for part_index in selected_parts {
            let mut alternatives = blockstate.applications.iter().filter(|application| {
                matches!(
                    &application.selector,
                    MinecraftSourceBlockstateSelector::Multipart { part_index: candidate, .. }
                    if *candidate == part_index
                ) && application.selector.matches(properties)
            }).collect::<Vec<_>>();
            alternatives.sort_by_key(|application| application.apply_index);
            selected.extend(alternatives);
        }
        Ok(selected)
    }

    /// Resolve source blockstate applications for one canonical state and world position.
    ///
    /// Variant selectors choose one weighted model. Multipart selectors apply every matching
    /// part, selecting one weighted alternative within each part using the same sequential
    /// position-seeded LegacyRandomSource stream as Minecraft 1.19.2.
    pub fn resolve_applications<'a>(
        &'a self,
        block_id: &NamespacedId,
        properties: &BTreeMap<String, String>,
        position: BlockPosition,
    ) -> Result<Vec<&'a MinecraftSourceBlockModelApplication>, String> {
        let matching = self.matching_applications(block_id, properties)?;
        if matching.is_empty() {
            return Ok(Vec::new());
        }

        let seed = minecraft_block_rendering_seed(position);
        let is_variant = matches!(
            &matching[0].selector,
            MinecraftSourceBlockstateSelector::Variant { .. }
        );
        if is_variant {
            let selected = select_weighted_application(&matching, seed, 0)?;
            return Ok(vec![selected]);
        }

        let mut parts = BTreeMap::<usize, Vec<&MinecraftSourceBlockModelApplication>>::new();
        for application in matching {
            let MinecraftSourceBlockstateSelector::Multipart { part_index, .. } =
                &application.selector
            else {
                return Err(format!(
                    "blockstate '{block_id}' mixes multipart and variant applications"
                ));
            };
            parts.entry(*part_index).or_default().push(application);
        }

        let mut selected = Vec::with_capacity(parts.len());
        for (draw_index, alternatives) in parts.into_values().enumerate() {
            selected.push(select_weighted_application(
                &alternatives,
                seed,
                draw_index,
            )?);
        }
        Ok(selected)
    }

    /// Resolve, expand and texture-group every selected model application for a canonical
    /// block state. Geometry is source-derived; returned texture IDs are provenance, not
    /// project material handles or GPU image assets.
    pub fn resolve_material_batches(
        &self,
        block_id: &NamespacedId,
        properties: &BTreeMap<String, String>,
        position: BlockPosition,
    ) -> Result<Vec<MinecraftSourceResolvedModel>, String> {
        let applications = self.resolve_applications(block_id, properties, position)?;
        let mut output = Vec::with_capacity(applications.len());
        for application in applications {
            let resolved = self.resolve_model(&application.root_model_closure)?;
            let material_batches = resolved.emit_material_batches()?;
            let mut unsupported_constructs = Vec::new();
            for parent_id in &resolved.parent_chain {
                if let Some(pin) = self.model_pin(parent_id) {
                    for item in &pin.unsupported_constructs {
                        unsupported_constructs.push(item.clone());
                    }
                }
            }
            output.push(MinecraftSourceResolvedModel {
                application: application.clone(),
                parent_chain: resolved.parent_chain,
                unsupported_constructs,
                material_batches,
            });
        }
        Ok(output)
    }

    /// Resolve the pinned model applications for a block's canonical default state.
    ///
    /// The default properties are read from the same compiler manifest that pins the
    /// blockstate/model closure. This is a source-model utility only: returned model and
    /// texture data do not imply a project material binding or runtime admission.
    pub fn resolve_default_state_material_batches(
        &self,
        block_id: &NamespacedId,
        position: BlockPosition,
    ) -> Result<Vec<MinecraftSourceResolvedModel>, String> {
        let blockstate = self.blockstates.get(block_id).ok_or_else(|| {
            format!("block '{block_id}' has no pinned Minecraft 1.19.2 blockstate")
        })?;
        let properties = blockstate.default_properties.as_ref().ok_or_else(|| {
            format!(
                "block '{block_id}' has no verified canonical default state: {}",
                blockstate.default_state_blockers.join("; ")
            )
        })?;
        self.resolve_material_batches(block_id, properties, position)
    }

    pub fn model_ids(&self) -> impl Iterator<Item = &NamespacedId> {
        self.model_pins.keys()
    }

    pub fn texture_ids(&self) -> impl Iterator<Item = &NamespacedId> {
        self.texture_pins.keys()
    }

    pub fn blockstate_ids(&self) -> impl Iterator<Item = &NamespacedId> {
        self.blockstates.keys()
    }
}

fn select_weighted_application<'a>(
    alternatives: &[&'a MinecraftSourceBlockModelApplication],
    seed: i64,
    consumed_draws: usize,
) -> Result<&'a MinecraftSourceBlockModelApplication, String> {
    if alternatives.is_empty() {
        return Err("cannot select a weighted model from an empty alternative group".to_owned());
    }
    let total_weight = alternatives.iter().try_fold(0_i32, |total, application| {
        let weight = i32::try_from(application.weight)
            .map_err(|_| "source model weight exceeds Minecraft's signed-int range".to_owned())?;
        total.checked_add(weight).filter(|sum| *sum > 0).ok_or_else(|| {
            "source model alternative weights exceed Minecraft's signed-int range".to_owned()
        })
    })?;
    let random = minecraft_weighted_choice_random_after(seed, consumed_draws);
    let selected = minecraft_weighted_choice_index(
        random,
        total_weight,
        alternatives.iter().map(|application| application.weight as i32),
    )
    .ok_or_else(|| "Minecraft 1.19.2 source model resolver selected no weighted alternative".to_owned())?;
    Ok(alternatives[selected])
}

fn parse_state_domains(
    block_id: NamespacedId,
    raw: Option<&Value>,
) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let values = raw.ok_or_else(|| format!("'{block_id}' is missing canonical state properties"))?;
    let values = require_array(values, &format!("'{block_id}' state_properties"))?;
    let mut domains = BTreeMap::new();
    for (index, raw_property) in values.iter().enumerate() {
        let property = require_object(raw_property, &format!("'{block_id}' state_properties[{index}]"))?;
        let name = require_string(field(property, "name")?, "state property name")?.to_owned();
        let allowed = require_array(field(property, "allowed_values")?, "state property allowed_values")?;
        let allowed = allowed.iter().map(|value| {
            value.as_str().map(str::to_owned).ok_or_else(|| {
                format!("'{block_id}' state property '{name}' contains a non-string value")
            })
        }).collect::<Result<BTreeSet<_>, _>>()?;
        if allowed.is_empty() || domains.insert(name.clone(), allowed).is_some() {
            return Err(format!("'{block_id}' has an empty or duplicate state property '{name}'"));
        }
    }
    Ok(domains)
}

/// Parse canonical default values and ensure every value belongs to the declared state domain.
fn parse_state_defaults(
    block_id: NamespacedId,
    raw: Option<&Value>,
    domains: &BTreeMap<String, BTreeSet<String>>,
) -> Result<BTreeMap<String, String>, String> {
    let values = raw.ok_or_else(|| format!("'{block_id}' is missing canonical state properties"))?;
    let values = require_array(values, &format!("'{block_id}' state_properties"))?;
    let mut defaults = BTreeMap::new();
    for (index, raw_property) in values.iter().enumerate() {
        let property = require_object(raw_property, &format!("'{block_id}' state_properties[{index}]"))?;
        let name = require_string(field(property, "name")?, "state property name")?.to_owned();
        let default_value = require_string(
            field(property, "default_value")?,
            &format!("'{block_id}' state property '{name}' default_value"),
        )?.to_owned();
        let allowed = domains.get(&name).ok_or_else(|| {
            format!("'{block_id}' default state references undeclared property '{name}'")
        })?;
        if !allowed.contains(&default_value) {
            return Err(format!(
                "'{block_id}' default state value '{default_value}' is outside the declared domain for '{name}'"
            ));
        }
        if defaults.insert(name.clone(), default_value).is_some() {
            return Err(format!("'{block_id}' repeats default state property '{name}'"));
        }
    }
    Ok(defaults)
}

fn parse_pipe_values(source: &str, block_id: &NamespacedId) -> Result<BTreeSet<String>, String> {
    let items = source.split('|').map(str::to_owned).collect::<Vec<_>>();
    let values = items.iter().cloned().collect::<BTreeSet<_>>();
    if values.is_empty() || values.iter().any(|value| value.is_empty()) {
        return Err(format!("blockstate '{block_id}' has an empty pipe-separated selector value"));
    }
    if values.len() != items.len() {
        return Err(format!("blockstate '{block_id}' repeats a pipe-separated selector value"));
    }
    Ok(values)
}

fn parse_variant_selector(
    source: &str,
    block_id: &NamespacedId,
) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let mut selector = BTreeMap::new();
    if source.is_empty() {
        return Ok(selector);
    }
    for clause in source.split(',') {
        let (name, value) = clause.split_once('=').ok_or_else(|| {
            format!("blockstate '{block_id}' has malformed variant selector '{source}'")
        })?;
        let values = parse_pipe_values(value, block_id)?;
        if name.is_empty() || selector.insert(name.to_owned(), values).is_some() {
            return Err(format!("blockstate '{block_id}' has an empty or duplicate variant selector property"));
        }
    }
    Ok(selector)
}

fn parse_predicate(source: &Value, block_id: &NamespacedId) -> Result<MinecraftSourceModelPredicate, String> {
    if source.is_null() {
        return Ok(MinecraftSourceModelPredicate::Always);
    }
    let object = require_object(source, &format!("blockstate '{block_id}' multipart predicate"))?;
    if let Some(or) = object.get("OR") {
        if object.len() != 1 {
            return Err(format!("blockstate '{block_id}' OR predicate cannot include sibling conditions"));
        }
        let alternatives = require_array(or, &format!("blockstate '{block_id}' OR predicate"))?;
        let alternatives = alternatives.iter()
            .map(|value| parse_predicate(value, block_id))
            .collect::<Result<Vec<_>, _>>()?;
        if alternatives.iter().any(|value| matches!(value, MinecraftSourceModelPredicate::Any(_))) {
            return Err(format!("blockstate '{block_id}' contains nested OR selectors not supported by the 1.19.2 source grammar"));
        }
        return Ok(MinecraftSourceModelPredicate::Any(alternatives));
    }
    let mut when = BTreeMap::new();
    for (name, value) in object {
        let value = value.as_str().ok_or_else(|| {
            format!("blockstate '{block_id}' multipart predicate '{name}' must be a string")
        })?;
        let values = parse_pipe_values(value, block_id)?;
        if name.is_empty() || when.insert(name.clone(), values).is_some() {
            return Err(format!("blockstate '{block_id}' multipart predicate has empty or duplicate conditions"));
        }
    }
    if when.is_empty() {
        return Err(format!("blockstate '{block_id}' multipart predicate is empty"));
    }
    Ok(MinecraftSourceModelPredicate::All(when))
}

fn validate_selector_domains(
    block_id: &NamespacedId,
    selector: &BTreeMap<String, BTreeSet<String>>,
    domains: &BTreeMap<String, BTreeSet<String>>,
) -> Result<(), String> {
    for (name, values) in selector {
        let allowed = domains.get(name).ok_or_else(|| {
            format!("blockstate '{block_id}' selector references undeclared property '{name}'")
        })?;
        if values.is_empty() || !values.iter().all(|value| allowed.contains(value)) {
            return Err(format!(
                "blockstate '{block_id}' selector uses unsupported {name} value set [{}]",
                values.iter().cloned().collect::<Vec<_>>().join("|")
            ));
        }
    }
    Ok(())
}

fn predicate_key(predicate: &MinecraftSourceModelPredicate) -> String {
    match predicate {
        MinecraftSourceModelPredicate::Always => "always".to_owned(),
        MinecraftSourceModelPredicate::All(required) => required
            .iter()
            .map(|(name, values)| format!("{name}={}", values.iter().cloned().collect::<Vec<_>>().join("|")))
            .collect::<Vec<_>>()
            .join(","),
        MinecraftSourceModelPredicate::Any(alternatives) => format!(
            "OR({})",
            alternatives.iter().map(predicate_key).collect::<Vec<_>>().join("|")
        ),
    }
}

fn selector_group_key(selector: &MinecraftSourceBlockstateSelector) -> String {
    match selector {
        MinecraftSourceBlockstateSelector::Variant { when } => format!(
            "variant:{}",
            when.iter()
                .map(|(name, values)| format!("{name}={}", values.iter().cloned().collect::<Vec<_>>().join("|")))
                .collect::<Vec<_>>()
                .join(",")
        ),
        MinecraftSourceBlockstateSelector::Multipart { part_index, when } => {
            format!("multipart:{part_index}:{}", predicate_key(when))
        }
    }
}

fn parse_rotation(raw: Option<&Value>, label: &str) -> Result<u16, String> {
    let Some(raw) = raw else {
        return Ok(0);
    };
    let value = raw.as_u64()
        .and_then(|number| u16::try_from(number).ok())
        .ok_or_else(|| format!("{label} must be an unsigned integer"))?;
    if ![0, 90, 180, 270].contains(&value) {
        return Err(format!("{label} must be 0, 90, 180 or 270 degrees"));
    }
    Ok(value)
}

fn require_object<'a>(value: &'a Value, label: &str) -> Result<&'a Map<String, Value>, String> {
    value.as_object().ok_or_else(|| format!("{label} must be an object"))
}
fn require_array<'a>(value: &'a Value, label: &str) -> Result<&'a Vec<Value>, String> {
    value.as_array().ok_or_else(|| format!("{label} must be an array"))
}
fn field<'a>(object: &'a Map<String, Value>, name: &str) -> Result<&'a Value, String> {
    object.get(name).ok_or_else(|| format!("required field '{name}' is missing"))
}
fn require_string<'a>(value: &'a Value, label: &str) -> Result<&'a str, String> {
    value.as_str().filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{label} must be a non-empty string"))
}
fn parse_canonical_id(value: &Value, label: &str) -> Result<NamespacedId, String> {
    let raw = require_string(value, label)?;
    let id = NamespacedId::parse(raw)?;
    if id.to_string() != raw {
        return Err(format!("{label} '{raw}' is not canonical"));
    }
    Ok(id)
}
fn require_digest(value: &Value, label: &str) -> Result<String, String> {
    let raw = require_string(value, label)?;
    if raw.len() != SHA256_HEX_LENGTH || !raw.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()) {
        return Err(format!("{label} must be a lowercase SHA-256 digest"));
    }
    Ok(raw.to_owned())
}
fn require_resource_path(value: &Value, directory: &str, extension: &str, id: &NamespacedId) -> Result<String, String> {
    let raw = require_string(value, "source resource path")?;
    let expected = format!("assets/{}/{}/{}.{}", id.namespace(), directory, id.path(), extension);
    if raw != expected || raw.split('/').any(|part| part == "." || part == ".." || part.is_empty()) {
        return Err(format!("source resource path for '{id}' must be '{expected}', not '{raw}'"));
    }
    Ok(raw.to_owned())
}
#[cfg(test)]
mod tests {
    use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf};

    use super::*;

    #[test]
    fn generated_manifest_loads_the_complete_pinned_vanilla_model_library() {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let path = project_root.join(
            "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
        );
        // CI generates this exact artifact before Cargo tests. Ordinary source-only test runs
        // remain usable without the external client-JAR extraction step.
        if !path.exists() {
            return;
        }
        let library = MinecraftBlockModelLibrary::load_implementation_manifest(&path).unwrap();
        assert_eq!(library.model_count(), MINECRAFT_1_19_2_MODEL_COUNT);
        assert_eq!(library.texture_count(), MINECRAFT_1_19_2_TEXTURE_COUNT);
        assert_eq!(library.blockstate_count(), MINECRAFT_1_19_2_BLOCKSTATE_COUNT);
        assert_eq!(library.closure_sha256().len(), 64);

        let stairs = NamespacedId::parse("minecraft:oak_stairs").unwrap();
        let stairs_state = BTreeMap::from([
            ("facing".to_owned(), "east".to_owned()),
            ("half".to_owned(), "bottom".to_owned()),
            ("shape".to_owned(), "inner_right".to_owned()),
            ("waterlogged".to_owned(), "false".to_owned()),
        ]);
        let stairs_applications = library.matching_applications(&stairs, &stairs_state).unwrap();
        assert_eq!(stairs_applications.len(), 1);
        assert_eq!(
            stairs_applications[0].model_id,
            NamespacedId::parse("minecraft:block/oak_stairs_inner").unwrap()
        );
        assert_eq!(stairs_applications[0].transform.x_rotation_degrees, 0);
        assert_eq!(stairs_applications[0].transform.y_rotation_degrees, 0);

        let fence = NamespacedId::parse("minecraft:oak_fence").unwrap();
        let fence_state = BTreeMap::from([
            ("north".to_owned(), "true".to_owned()),
            ("east".to_owned(), "false".to_owned()),
            ("south".to_owned(), "false".to_owned()),
            ("west".to_owned(), "false".to_owned()),
            ("waterlogged".to_owned(), "false".to_owned()),
        ]);
        let fence_applications = library.matching_applications(&fence, &fence_state).unwrap();
        assert_eq!(fence_applications.len(), 2, "the post and north multipart parts both apply");
        assert!(fence_applications.iter().any(|app| {
            app.model_id == NamespacedId::parse("minecraft:block/oak_fence_post").unwrap()
        }));
        assert!(fence_applications.iter().any(|app| {
            app.model_id == NamespacedId::parse("minecraft:block/oak_fence_side").unwrap()
        }));
        let resolved_fence = library.resolve_applications(
            &fence,
            &fence_state,
            BlockPosition { x: 11, y: 64, z: -7 },
        ).unwrap();
        assert_eq!(resolved_fence.len(), 2);
        assert!(resolved_fence.iter().any(|app| {
            app.model_id == NamespacedId::parse("minecraft:block/oak_fence_post").unwrap()
        }));
        assert!(resolved_fence.iter().any(|app| {
            app.model_id == NamespacedId::parse("minecraft:block/oak_fence_side").unwrap()
        }));

        let scaffolding = NamespacedId::parse("minecraft:block/scaffolding_unstable").unwrap();
        let scaffolding_pin = library.model_pin(&scaffolding).unwrap();
        assert!(scaffolding_pin.unsupported_constructs.iter().any(|item| {
            item.get("construct").and_then(Value::as_str) == Some("face.invalid_cullface")
        }));
        let scaffolding_model = library.model(&scaffolding).unwrap();
        let scaffolding_elements = scaffolding_model
            .elements
            .as_ref()
            .expect("pinned scaffolding model must carry its own source elements");
        assert!(scaffolding_elements.len() >= 14);
        for element_index in 10..14 {
            let down_face = scaffolding_elements[element_index]
                .faces
                .get(&super::super::MinecraftModelFace::Down)
                .expect("source scaffolding face is present");
            assert_eq!(
                down_face.cullface,
                None,
                "invalid source cullface must be stripped from the parsed AST but retained in the pin record"
            );
        }
        let planks = NamespacedId::parse("minecraft:oak_planks").unwrap();
        let applications = library.matching_applications(&planks, &BTreeMap::new()).unwrap();
        assert_eq!(applications.len(), 1);
        let resolved = library.resolve_model(&applications[0].model_id).unwrap();
        assert_eq!(resolved.root_id, applications[0].model_id);
        assert!(!resolved.parent_chain.is_empty());
        assert!(!resolved.emit_quads().unwrap().is_empty());

        assert!(
            library.model_ids().any(|id| {
                library.model_pin(id).is_some_and(|pin| !pin.unsupported_constructs.is_empty())
            }),
            "source unsupported constructs must remain represented in the model library"
        );
    }

    #[test]
    fn actual_variant_resolution_returns_one_position_stable_weighted_model() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
        );
        if !path.exists() {
            return;
        }
        let library = MinecraftBlockModelLibrary::load_implementation_manifest(&path).unwrap();
        let id = NamespacedId::parse("minecraft:deepslate").unwrap();
        let properties = BTreeMap::from([("axis".to_owned(), "x".to_owned())]);
        let position = BlockPosition { x: -17, y: 31, z: 83 };
        let first = library.resolve_applications(&id, &properties, position).unwrap();
        let second = library.resolve_applications(&id, &properties, position).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].model_id, second[0].model_id);
        assert_eq!(first[0].apply_index, second[0].apply_index);
        assert_eq!(first[0].weight, 1);
    }

    #[test]
    fn multipart_or_predicates_match_any_source_condition() {
        let predicate = MinecraftSourceModelPredicate::Any(vec![
            MinecraftSourceModelPredicate::All(BTreeMap::from([
                ("north".to_owned(), BTreeSet::from(["true".to_owned()])),
            ])),
            MinecraftSourceModelPredicate::All(BTreeMap::from([
                ("east".to_owned(), BTreeSet::from(["true".to_owned()])),
                ("south".to_owned(), BTreeSet::from(["false".to_owned()])),
            ])),
        ]);
        assert!(predicate.matches(&BTreeMap::from([
            ("north".to_owned(), "true".to_owned()),
            ("east".to_owned(), "false".to_owned()),
        ])));
        assert!(predicate.matches(&BTreeMap::from([
            ("north".to_owned(), "false".to_owned()),
            ("east".to_owned(), "true".to_owned()),
            ("south".to_owned(), "false".to_owned()),
        ])));
        assert!(!predicate.matches(&BTreeMap::from([
            ("north".to_owned(), "false".to_owned()),
            ("east".to_owned(), "false".to_owned()),
            ("south".to_owned(), "true".to_owned()),
        ])));
    }

    #[test]
    fn source_blockstates_resolve_to_complete_cpu_material_batches() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
        );
        if !path.exists() {
            return;
        }
        let library = MinecraftBlockModelLibrary::load_implementation_manifest(&path).unwrap();
        let oak_planks = NamespacedId::parse("minecraft:oak_planks").unwrap();
        let planks = library.resolve_material_batches(
            &oak_planks,
            &BTreeMap::new(),
            BlockPosition { x: -12, y: 64, z: 27 },
        ).unwrap();
        assert_eq!(planks.len(), 1);
        assert!(!planks[0].parent_chain.is_empty());
        assert!(!planks[0].material_batches.is_empty());
        assert!(planks[0].material_batches.iter().all(|batch| {
            batch.albedo_texture == NamespacedId::parse("minecraft:block/oak_planks").unwrap()
        }));

        let fence = NamespacedId::parse("minecraft:oak_fence").unwrap();
        let fence_state = BTreeMap::from([
            ("north".to_owned(), "true".to_owned()),
            ("east".to_owned(), "false".to_owned()),
            ("south".to_owned(), "false".to_owned()),
            ("west".to_owned(), "false".to_owned()),
            ("waterlogged".to_owned(), "false".to_owned()),
        ]);
        let fence_models = library.resolve_material_batches(
            &fence,
            &fence_state,
            BlockPosition { x: 11, y: 64, z: -7 },
        ).unwrap();
        assert_eq!(fence_models.len(), 2);
        assert!(fence_models.iter().all(|model| !model.material_batches.is_empty()));
    }

    #[test]
    fn generated_model_library_resolves_default_state_for_all_911_pinned_vanilla_blockstates() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
        );
        if !path.exists() {
            return;
        }
        let library = MinecraftBlockModelLibrary::load_implementation_manifest(&path).unwrap();
        assert_eq!(library.blockstate_count(), MINECRAFT_1_19_2_BLOCKSTATE_COUNT);

        let mut resolved_blocks = 0usize;
        let mut resolved_applications = 0usize;
        for (index, block_id) in library.blockstate_ids().enumerate() {
            let blockstate = library.blockstate(block_id).expect("indexed blockstate");
            assert!(
                blockstate.default_state_blockers.is_empty(),
                "{block_id} default-state blockers: {:?}",
                blockstate.default_state_blockers
            );
            let defaults = blockstate.default_properties.as_ref().expect("canonical default state");
            assert_eq!(defaults.len(), blockstate.default_properties.as_ref().unwrap().len());

            let resolved = library.resolve_default_state_material_batches(
                block_id,
                BlockPosition {
                    x: index as i64 - 455,
                    y: 64,
                    z: 455 - index as i64,
                },
            ).unwrap_or_else(|error| panic!("{block_id} default-state model resolution failed: {error}"));
            assert!(
                !resolved.is_empty(),
                "{block_id} canonical default state selected no source model applications"
            );
            resolved_applications += resolved.len();
            resolved_blocks += 1;
        }
        assert_eq!(resolved_blocks, MINECRAFT_1_19_2_BLOCKSTATE_COUNT);
        assert!(resolved_applications >= resolved_blocks);
    }

    fn enumerate_state_combinations(
        domains: &BTreeMap<String, BTreeSet<String>>,
    ) -> Vec<BTreeMap<String, String>> {
        let mut states = vec![BTreeMap::new()];
        for (property, allowed_values) in domains {
            assert!(!allowed_values.is_empty(), "state property '{property}' has no values");
            let mut expanded = Vec::with_capacity(states.len().saturating_mul(allowed_values.len()));
            for state in states {
                for value in allowed_values {
                    let mut next = state.clone();
                    next.insert(property.clone(), value.clone());
                    expanded.push(next);
                }
            }
            states = expanded;
        }
        states
    }

    #[test]
    fn minecraft_model_library_resolves_all_20438_declared_state_combinations() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "target/voxel-catalogue-reference/voxel_block_implementation_manifest.json",
        );
        if !path.exists() {
            return;
        }
        let library = MinecraftBlockModelLibrary::load_implementation_manifest(&path).unwrap();
        assert_eq!(library.blockstate_count(), MINECRAFT_1_19_2_BLOCKSTATE_COUNT);

        let mut total_states = 0usize;
        let mut largest_block_domain = 0usize;
        let mut states_with_models = 0usize;
        let mut states_without_models = Vec::new();
        for (block_index, block_id) in library.blockstate_ids().enumerate() {
            let blockstate = library.blockstate(block_id).expect("indexed blockstate");
            let states = enumerate_state_combinations(&blockstate.state_domains);
            largest_block_domain = largest_block_domain.max(states.len());
            for (state_index, properties) in states.iter().enumerate() {
                let applications = library.resolve_applications(
                    block_id,
                    properties,
                    BlockPosition {
                        x: block_index as i64 * 131 + state_index as i64,
                        y: 64,
                        z: state_index as i64 * -17,
                    },
                ).unwrap_or_else(|error| {
                    panic!("{block_id} state {properties:?} failed source selector resolution: {error}")
                });
                if applications.is_empty() {
                    states_without_models.push((block_id.clone(), properties.clone()));
                } else {
                    states_with_models += 1;
                }
            }
            total_states += states.len();
        }

        assert_eq!(total_states, 20_438, "pinned 1.19.2 state-domain coverage changed");
        assert_eq!(largest_block_domain, 1_296, "largest pinned state domain changed");
        assert_eq!(states_with_models + states_without_models.len(), total_states);
    }

    #[test]
    fn variant_selector_pipe_values_match_each_allowed_state() {
        let block_id = NamespacedId::parse("minecraft:test_block").unwrap();
        let selector = parse_variant_selector("facing=east|west", &block_id).unwrap();
        let values = selector.get("facing").unwrap();
        assert_eq!(
            values,
            &BTreeSet::from(["east".to_owned(), "west".to_owned()])
        );
        assert!(values.contains("east"));
        assert!(values.contains("west"));
        assert!(!values.contains("north"));
        assert!(parse_variant_selector("facing=east|east", &block_id).is_err());
        assert!(parse_variant_selector("facing=east|", &block_id).is_err());
    }

    #[test]
    fn malformed_source_selector_and_resource_path_are_rejected() {
        let block_id = NamespacedId::parse("minecraft:test_block").unwrap();
        assert!(parse_variant_selector("north=true,north=false", &block_id).is_err());
        assert!(require_resource_path(
            &Value::String("assets/minecraft/models/../evil.json".to_owned()),
            "models",
            "json",
            &NamespacedId::parse("minecraft:test").unwrap(),
        ).is_err());
    }
}
