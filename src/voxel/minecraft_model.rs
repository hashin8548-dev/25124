//! Parser and source-faithful data model for Minecraft block-model JSON.
//!
//! This module parses and resolves Minecraft block-model documents without loading assets.
//! It preserves model-space coordinates (including valid out-of-range and zero-thickness
//! geometry), per-element transforms, per-face UV metadata and unresolved texture variables.
//! Parent inheritance is resolved over already-loaded documents; file loading and renderer
//! material binding remain separate stages.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::NamespacedId;

/// A face name in Minecraft block-model JSON.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum MinecraftModelFace {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

/// Rotation axis for an element-local model transform.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum MinecraftElementRotationAxis {
    X,
    Y,
    Z,
}

/// One Minecraft element rotation, retaining source model-space units.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MinecraftElementRotation {
    pub origin: [f32; 3],
    pub axis: MinecraftElementRotationAxis,
    pub angle: f32,
    #[serde(default)]
    pub rescale: bool,
}

impl MinecraftElementRotation {
    fn validate(&self, element_index: usize) -> Result<(), String> {
        if self.origin.iter().any(|value| !value.is_finite()) {
            return Err(format!(
                "Minecraft model element {element_index} rotation origin must contain only finite coordinates"
            ));
        }
        const ALLOWED_ANGLES: [f32; 5] = [-45.0, -22.5, 0.0, 22.5, 45.0];
        if !ALLOWED_ANGLES
            .iter()
            .any(|allowed| (self.angle - allowed).abs() <= 1.0e-4)
        {
            return Err(format!(
                "Minecraft model element {element_index} rotation angle {} is not one of -45, -22.5, 0, 22.5 or 45 degrees",
                self.angle
            ));
        }
        Ok(())
    }
}

/// Texture binding and UV/culling metadata for one source-model face.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MinecraftModelFaceData {
    pub texture: String,
    #[serde(default)]
    pub uv: Option<[f32; 4]>,
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub cullface: Option<MinecraftModelFace>,
    #[serde(default, rename = "tintindex")]
    pub tint_index: Option<i32>,
}

impl MinecraftModelFaceData {
    fn validate(
        &self,
        element_index: usize,
        face: MinecraftModelFace,
    ) -> Result<(), String> {
        if self.texture.trim().is_empty() {
            return Err(format!(
                "Minecraft model element {element_index} {face:?} face has an empty texture reference"
            ));
        }
        if let Some(uv) = self.uv
            && uv.iter().any(|value| !value.is_finite())
        {
            return Err(format!(
                "Minecraft model element {element_index} {face:?} face UV must contain only finite coordinates"
            ));
        }
        if ![0, 90, 180, 270].contains(&self.rotation) {
            return Err(format!(
                "Minecraft model element {element_index} {face:?} face rotation must be 0, 90, 180 or 270 degrees"
            ));
        }
        Ok(())
    }
}

/// A cuboid or plane in Minecraft's 0..16 model coordinate system.
///
/// Bounds are intentionally not normalized or clamped to a unit box.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MinecraftModelElement {
    #[serde(rename = "from")]
    pub from: [f32; 3],
    #[serde(rename = "to")]
    pub to: [f32; 3],
    #[serde(default)]
    pub rotation: Option<MinecraftElementRotation>,
    #[serde(default = "default_shade")]
    pub shade: bool,
    #[serde(default)]
    pub faces: BTreeMap<MinecraftModelFace, MinecraftModelFaceData>,
}

fn default_shade() -> bool {
    true
}

impl MinecraftModelElement {
    pub(super) fn validate(&self, element_index: usize) -> Result<(), String> {
        if self
            .from
            .iter()
            .chain(self.to.iter())
            .any(|value| !value.is_finite())
        {
            return Err(format!(
                "Minecraft model element {element_index} bounds must contain only finite coordinates"
            ));
        }
        for axis in 0..3 {
            if self.from[axis] < -16.0 || self.from[axis] > 32.0 {
                return Err(format!(
                    "Minecraft model element {element_index} 'from' coordinate on axis {axis} is outside the allowed [-16, 32] range: {}",
                    self.from[axis]
                ));
            }
            if self.to[axis] < -16.0 || self.to[axis] > 32.0 {
                return Err(format!(
                    "Minecraft model element {element_index} 'to' coordinate on axis {axis} is outside the allowed [-16, 32] range: {}",
                    self.to[axis]
                ));
            }
            if self.from[axis] > self.to[axis] {
                return Err(format!(
                    "Minecraft model element {element_index} has inverted bounds on axis {axis}: {} > {}",
                    self.from[axis], self.to[axis]
                ));
            }
        }
        if self.faces.is_empty() {
            return Err(format!(
                "Minecraft model element {element_index} must contain at least one face"
            ));
        }
        if let Some(rotation) = &self.rotation {
            rotation.validate(element_index)?;
        }
        for (face, data) in &self.faces {
            data.validate(element_index, *face)?;
        }
        Ok(())
    }
}

/// Parsed Minecraft block-model JSON.
///
/// Unknown extension fields are ignored by Serde; fields relevant to block geometry, face
/// binding, source inheritance and common display metadata are retained.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct MinecraftBlockModel {
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub textures: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_present_elements")]
    pub elements: Option<Vec<MinecraftModelElement>>,
    #[serde(default, rename = "ambientocclusion")]
    pub ambient_occlusion: Option<bool>,
    #[serde(default, rename = "gui_light")]
    pub gui_light: Option<String>,
    #[serde(default)]
    pub display: Option<serde_json::Value>,
    #[serde(default)]
    pub overrides: Vec<serde_json::Value>,
}

fn deserialize_present_elements<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<MinecraftModelElement>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // Serde's Option<T> accepts explicit JSON null as None. Minecraft's model schema
    // expects an array when the member is present, so reject null rather than treating it
    // as an omitted/inherited member.
    Vec::<MinecraftModelElement>::deserialize(deserializer).map(Some)
}

impl MinecraftBlockModel {
    /// Parse and validate a Minecraft block-model JSON document without rewriting its values.
    pub fn parse(source: &str) -> Result<Self, String> {
        let model: Self = serde_json::from_str(source)
            .map_err(|error| format!("Minecraft block-model JSON is invalid: {error}"))?;
        model.validate()?;
        Ok(model)
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(elements) = &self.elements {
            for (index, element) in elements.iter().enumerate() {
                element.validate(index)?;
            }
        }
        for (name, value) in &self.textures {
            if name.trim().is_empty() || value.trim().is_empty() {
                return Err(format!(
                    "Minecraft block-model texture variable '{name}' has an empty name or value"
                ));
            }
        }
        Ok(())
    }

    /// Resolve a face texture token through this document's texture-variable table.
    ///
    /// An unresolved variable is returned as structured data, never replaced with another
    /// texture and never silently removed from the model.
    pub fn resolve_texture_reference(
        &self,
        reference: &str,
    ) -> TextureReferenceResolution {
        resolve_texture_reference_in_map(&self.textures, reference)
    }
}

/// The outcome of resolving one face's source texture token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextureReferenceResolution {
    Resolved {
        texture_path: String,
        variable_chain: Vec<String>,
    },
    Unresolved {
        original_reference: String,
        variable_chain: Vec<String>,
        reason: TextureReferenceFailure,
    },
}

/// Why an original texture-variable reference could not be resolved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextureReferenceFailure {
    MissingVariable { variable: String },
    Cycle { repeated_variable: String },
    EmptyValue { variable: String },
}

/// Maximum number of model documents accepted in one parent chain.
pub const MAX_MINECRAFT_MODEL_PARENT_DEPTH: usize = 64;

/// A model after its parent chain has been resolved.
///
/// The chain is ordered from the requested child model to its oldest parent.
/// Geometry uses the nearest descendant with a non-empty `elements` list, matching the
/// parent fallback in Minecraft's model baker; texture variables merge parent-to-child.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedMinecraftBlockModel {
    pub root_id: NamespacedId,
    pub parent_chain: Vec<NamespacedId>,
    pub elements: Vec<MinecraftModelElement>,
    pub texture_variables: BTreeMap<String, String>,
}

impl ResolvedMinecraftBlockModel {
    pub fn resolve_texture_reference(
        &self,
        reference: &str,
    ) -> TextureReferenceResolution {
        resolve_texture_reference_in_map(&self.texture_variables, reference)
    }
}

/// A bounded collection of parsed model documents keyed by canonical resource identifier.
///
/// This is deliberately filesystem-agnostic: the asset loader owns path mapping, resource-pack
/// precedence and file I/O; this type owns dependency validation and inheritance semantics.
#[derive(Clone, Debug, Default)]
pub struct MinecraftModelSet {
    models: BTreeMap<NamespacedId, MinecraftBlockModel>,
}

impl MinecraftModelSet {
    /// Load a model and its complete parent chain through a caller-owned resource source.
    ///
    /// The callback defines namespace/resource-pack precedence and returns the exact JSON
    /// document for a canonical model identifier. This keeps archive layout and filesystem
    /// access outside the parser while still enforcing a bounded dependency walk.
    pub fn load_with<F>(
        root_id: &NamespacedId,
        mut read_model_json: F,
    ) -> Result<Self, String>
    where
        F: FnMut(&NamespacedId) -> Result<Option<String>, String>,
    {
        let mut models = BTreeMap::new();
        let mut chain = Vec::<NamespacedId>::new();
        let mut visited = BTreeMap::<NamespacedId, usize>::new();
        let mut cursor = root_id.clone();

        loop {
            if let Some(first_seen) = visited.get(&cursor).copied() {
                let mut cycle = chain[first_seen..]
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                cycle.push(cursor.to_string());
                return Err(format!(
                    "Minecraft model parent cycle while loading: {}",
                    cycle.join(" -> ")
                ));
            }
            if chain.len() >= MAX_MINECRAFT_MODEL_PARENT_DEPTH {
                return Err(format!(
                    "Minecraft model parent chain from '{root_id}' exceeds the maximum depth of {MAX_MINECRAFT_MODEL_PARENT_DEPTH}"
                ));
            }

            let requested_by = chain
                .last()
                .map(ToString::to_string)
                .unwrap_or_else(|| root_id.to_string());
            let source = read_model_json(&cursor)
                .map_err(|error| format!("could not read Minecraft model '{cursor}': {error}"))?
                .ok_or_else(|| {
                    format!(
                        "Minecraft model '{requested_by}' references missing parent/model '{cursor}'"
                    )
                })?;
            let model = MinecraftBlockModel::parse(&source)
                .map_err(|error| format!("invalid Minecraft model '{cursor}': {error}"))?;
            let parent = model
                .parent
                .as_deref()
                .map(parse_minecraft_model_identifier)
                .transpose()
                .map_err(|error| {
                    format!("Minecraft model '{cursor}' has an invalid parent identifier: {error}")
                })?;

            visited.insert(cursor.clone(), chain.len());
            chain.push(cursor.clone());
            models.insert(cursor, model);

            let Some(parent) = parent else {
                break;
            };
            cursor = parent;
        }

        Ok(Self { models })
    }

    pub fn insert(
        &mut self,
        id: NamespacedId,
        model: MinecraftBlockModel,
    ) -> Option<MinecraftBlockModel> {
        self.models.insert(id, model)
    }

    pub fn get(&self, id: &NamespacedId) -> Option<&MinecraftBlockModel> {
        self.models.get(id)
    }

    pub fn resolve(
        &self,
        root_id: &NamespacedId,
    ) -> Result<ResolvedMinecraftBlockModel, String> {
        let mut cursor = root_id.clone();
        let mut chain: Vec<(NamespacedId, &MinecraftBlockModel)> = Vec::new();
        let mut visited = BTreeMap::<NamespacedId, usize>::new();

        loop {
            if let Some(first_seen) = visited.get(&cursor).copied() {
                let mut cycle = chain[first_seen..]
                    .iter()
                    .map(|(id, _)| id.to_string())
                    .collect::<Vec<_>>();
                cycle.push(cursor.to_string());
                return Err(format!(
                    "Minecraft model parent cycle detected: {}",
                    cycle.join(" -> ")
                ));
            }
            if chain.len() >= MAX_MINECRAFT_MODEL_PARENT_DEPTH {
                return Err(format!(
                    "Minecraft model parent chain from '{root_id}' exceeds the maximum depth of {MAX_MINECRAFT_MODEL_PARENT_DEPTH}"
                ));
            }

            let model = self.models.get(&cursor).ok_or_else(|| {
                let requested_by = chain
                    .last()
                    .map(|(id, _)| id.to_string())
                    .unwrap_or_else(|| root_id.to_string());
                format!(
                    "Minecraft model '{requested_by}' references missing parent/model '{cursor}'"
                )
            })?;
            visited.insert(cursor.clone(), chain.len());
            chain.push((cursor.clone(), model));

            let Some(parent) = model.parent.as_deref() else {
                break;
            };
            cursor = parse_minecraft_model_identifier(parent)?;
        }

        let mut elements = Vec::new();
        let mut texture_variables = BTreeMap::new();
        for (_, model) in chain.iter().rev() {
            // Minecraft's JsonUnbakedModel.getElements() inherits from the parent when
            // the current model's element list is empty. Keep Option in the parsed AST
            // for source diagnostics, but preserve the runtime fallback semantics here.
            if let Some(source_elements) = model.elements.as_ref().filter(|items| !items.is_empty()) {
                elements.clone_from(source_elements);
            }
            for (name, value) in &model.textures {
                texture_variables.insert(name.clone(), value.clone());
            }
        }

        Ok(ResolvedMinecraftBlockModel {
            root_id: root_id.clone(),
            parent_chain: chain.into_iter().map(|(id, _)| id).collect(),
            elements,
            texture_variables,
        })
    }
}

fn parse_minecraft_model_identifier(value: &str) -> Result<NamespacedId, String> {
    if value.contains(':') {
        NamespacedId::parse(value)
    } else {
        NamespacedId::new("minecraft", value)
    }
}

fn resolve_texture_reference_in_map(
    textures: &BTreeMap<String, String>,
    reference: &str,
) -> TextureReferenceResolution {
    let original_reference = reference.to_owned();
    let Some(first_variable) = reference.strip_prefix('#') else {
        return TextureReferenceResolution::Resolved {
            texture_path: reference.to_owned(),
            variable_chain: Vec::new(),
        };
    };

    let mut variable = first_variable.to_owned();
    let mut variable_chain = Vec::new();
    let mut visited = BTreeSet::new();

    loop {
        if !visited.insert(variable.clone()) {
            return TextureReferenceResolution::Unresolved {
                original_reference: original_reference.clone(),
                variable_chain,
                reason: TextureReferenceFailure::Cycle {
                    repeated_variable: variable,
                },
            };
        }
        variable_chain.push(variable.clone());

        let Some(value) = textures.get(&variable) else {
            return TextureReferenceResolution::Unresolved {
                original_reference: original_reference.clone(),
                variable_chain,
                reason: TextureReferenceFailure::MissingVariable { variable },
            };
        };
        if value.trim().is_empty() {
            return TextureReferenceResolution::Unresolved {
                original_reference,
                variable_chain,
                reason: TextureReferenceFailure::EmptyValue { variable },
            };
        }

        if let Some(next_variable) = value.strip_prefix('#') {
            variable = next_variable.to_owned();
            continue;
        }

        return TextureReferenceResolution::Resolved {
            texture_path: value.clone(),
            variable_chain,
        };
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        MinecraftBlockModel, MinecraftElementRotationAxis, MinecraftModelFace,
        MinecraftModelElement, MinecraftModelFaceData, MinecraftModelSet,
        ResolvedMinecraftBlockModel, TextureReferenceFailure, TextureReferenceResolution,
    };
    use crate::voxel::NamespacedId;

    fn model_id(value: &str) -> NamespacedId {
        NamespacedId::parse(value).unwrap()
    }

    fn simple_element(texture: &str) -> MinecraftModelElement {
        MinecraftModelElement {
            from: [0.0, 0.0, 0.0],
            to: [16.0, 16.0, 0.0],
            rotation: None,
            shade: true,
            faces: [(
                MinecraftModelFace::North,
                MinecraftModelFaceData {
                    texture: texture.to_owned(),
                    uv: None,
                    rotation: 0,
                    cullface: None,
                    tint_index: None,
                },
            )]
            .into_iter()
            .collect(),
        }
    }

    #[test]
    fn parses_thin_out_of_range_elements_and_preserves_face_metadata() {
        let source = r##"{
            "textures": {
                "petal": "#flower",
                "flower": "test:block/petal",
                "stem": "test:block/stem"
            },
            "elements": [{
                "from": [-1, 0, 8],
                "to": [17, 16, 8],
                "rotation": {
                    "origin": [8, 8, 8],
                    "axis": "z",
                    "angle": 22.5,
                    "rescale": true
                },
                "shade": false,
                "faces": {
                    "north": {
                        "uv": [-2, 0, 18, 16],
                        "texture": "#petal",
                        "rotation": 90,
                        "cullface": "north",
                        "tintindex": 2
                    },
                    "south": { "texture": "#stem" }
                }
            }]
        }"##;
        let model = MinecraftBlockModel::parse(source).unwrap();
        let element = &model.elements.as_ref().unwrap()[0];
        assert_eq!(element.from, [-1.0, 0.0, 8.0]);
        assert_eq!(element.to, [17.0, 16.0, 8.0]);
        assert!(!element.shade);
        let rotation = element.rotation.as_ref().unwrap();
        assert_eq!(rotation.axis, MinecraftElementRotationAxis::Z);
        assert_eq!(rotation.angle, 22.5);
        assert!(rotation.rescale);

        let north = &element.faces[&MinecraftModelFace::North];
        assert_eq!(north.uv, Some([-2.0, 0.0, 18.0, 16.0]));
        assert_eq!(north.rotation, 90);
        assert_eq!(north.cullface, Some(MinecraftModelFace::North));
        assert_eq!(north.tint_index, Some(2));
        assert_eq!(
            model.resolve_texture_reference(&north.texture),
            TextureReferenceResolution::Resolved {
                texture_path: "test:block/petal".to_owned(),
                variable_chain: vec!["petal".to_owned(), "flower".to_owned()]
            }
        );
    }

    #[test]
    fn unresolved_texture_variables_are_preserved_explicitly() {
        let model = MinecraftBlockModel::parse(
            r##"{"elements":[{"from":[0,0,0],"to":[16,16,0],"faces":{"north":{"texture":"#missing"}}}]}"##,
        )
        .unwrap();
        let face = &model.elements.as_ref().unwrap()[0].faces[&MinecraftModelFace::North];
        assert_eq!(
            model.resolve_texture_reference(&face.texture),
            TextureReferenceResolution::Unresolved {
                original_reference: "#missing".to_owned(),
                variable_chain: vec!["missing".to_owned()],
                reason: TextureReferenceFailure::MissingVariable {
                    variable: "missing".to_owned()
                }
            }
        );
        assert_eq!(model.elements.as_ref().unwrap()[0].faces.len(), 1);
    }

    #[test]
    fn texture_variable_cycles_fail_without_substitution() {
        let model = MinecraftBlockModel::parse(
            r##"{"textures":{"first":"#second","second":"#first"}}"##,
        )
        .unwrap();
        assert_eq!(
            model.resolve_texture_reference("#first"),
            TextureReferenceResolution::Unresolved {
                original_reference: "#first".to_owned(),
                variable_chain: vec!["first".to_owned(), "second".to_owned()],
                reason: TextureReferenceFailure::Cycle {
                    repeated_variable: "first".to_owned()
                }
            }
        );
    }

    #[test]
    fn parent_only_models_are_valid_and_keep_the_parent_reference() {
        let model = MinecraftBlockModel::parse(
            r##"{"parent":"minecraft:block/cross","ambientocclusion":false,"gui_light":"front"}"##,
        )
        .unwrap();
        assert_eq!(model.parent.as_deref(), Some("minecraft:block/cross"));
        assert!(model.elements.is_none());
        assert_eq!(model.ambient_occlusion, Some(false));
        assert_eq!(model.gui_light.as_deref(), Some("front"));
    }

    #[test]
    fn rejects_null_elements_member_instead_of_treating_it_as_omitted() {
        assert!(
            MinecraftBlockModel::parse(r#"{"parent":"minecraft:block/cross","elements":null}"#)
                .unwrap_err()
                .contains("invalid type: null")
        );
    }

    #[test]
    fn distinguishes_inherited_elements_from_an_explicitly_empty_element_list() {
        let inherited = MinecraftBlockModel::parse(
            r##"{"parent":"minecraft:block/cross"}"##,
        )
        .unwrap();
        let explicitly_empty = MinecraftBlockModel::parse(
            r##"{"parent":"minecraft:block/cross","elements":[]}"##,
        )
        .unwrap();

        assert!(inherited.elements.is_none());
        assert_eq!(explicitly_empty.elements, Some(Vec::new()));
    }

    #[test]
    fn load_with_reads_the_complete_parent_chain_from_the_supplied_source() {
        let documents = BTreeMap::from([
            (
                "owner:block/flower".to_owned(),
                r##"{"parent":"base:block/plant","textures":{"petal":"owner:block/petal"}}"##.to_owned(),
            ),
            (
                "base:block/plant".to_owned(),
                r##"{"elements":[{"from":[0,0,8],"to":[16,16,8],"faces":{"north":{"texture":"#petal"}}}],"textures":{"petal":"base:block/petal"}}"##.to_owned(),
            ),
        ]);
        let mut reads = Vec::new();
        let models = MinecraftModelSet::load_with(
            &model_id("owner:block/flower"),
            |id| {
                reads.push(id.to_string());
                Ok(documents.get(&id.to_string()).cloned())
            },
        )
        .unwrap();

        assert_eq!(
            reads,
            vec!["owner:block/flower".to_owned(), "base:block/plant".to_owned()]
        );
        let resolved = models.resolve(&model_id("owner:block/flower")).unwrap();
        assert_eq!(resolved.elements.len(), 1);
        assert_eq!(
            resolved.resolve_texture_reference("#petal"),
            TextureReferenceResolution::Resolved {
                texture_path: "owner:block/petal".to_owned(),
                variable_chain: vec!["petal".to_owned()]
            }
        );
    }

    #[test]
    fn load_with_fails_when_a_parent_document_is_missing() {
        let documents = BTreeMap::from([(
            "owner:block/flower".to_owned(),
            r##"{"parent":"base:block/missing"}"##.to_owned(),
        )]);
        let error = MinecraftModelSet::load_with(
            &model_id("owner:block/flower"),
            |id| Ok(documents.get(&id.to_string()).cloned()),
        )
        .unwrap_err();

        assert!(error.contains("missing parent/model 'base:block/missing'"));
    }

    #[test]
    fn load_with_rejects_parent_cycles_and_reports_the_dependency_path() {
        let documents = BTreeMap::from([
            (
                "owner:block/first".to_owned(),
                r##"{"parent":"owner:block/second"}"##.to_owned(),
            ),
            (
                "owner:block/second".to_owned(),
                r##"{"parent":"owner:block/first"}"##.to_owned(),
            ),
        ]);
        let error = MinecraftModelSet::load_with(
            &model_id("owner:block/first"),
            |id| Ok(documents.get(&id.to_string()).cloned()),
        )
        .unwrap_err();

        assert!(error.contains(
            "owner:block/first -> owner:block/second -> owner:block/first"
        ));
    }

    #[test]
    fn load_with_enforces_the_parent_depth_limit_before_reading_an_extra_document() {
        let mut documents = BTreeMap::new();
        for index in 0..=super::MAX_MINECRAFT_MODEL_PARENT_DEPTH {
            let source = if index == super::MAX_MINECRAFT_MODEL_PARENT_DEPTH {
                r#"{"elements":[]}"#.to_owned()
            } else {
                format!(
                    r#"{{"parent":"test:block/model_{}"}}"#,
                    index + 1
                )
            };
            documents.insert(format!("test:block/model_{index}"), source);
        }
        let mut reads = 0_usize;
        let error = MinecraftModelSet::load_with(
            &model_id("test:block/model_0"),
            |id| {
                reads += 1;
                Ok(documents.get(&id.to_string()).cloned())
            },
        )
        .unwrap_err();

        assert!(error.contains("exceeds the maximum depth of 64"));
        assert_eq!(reads, super::MAX_MINECRAFT_MODEL_PARENT_DEPTH);
    }

    #[test]
    fn child_model_inherits_parent_elements_and_texture_variables() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("base:block/flower"),
            MinecraftBlockModel {
                elements: Some(vec![simple_element("#petal")]),
                textures: [
                    ("petal".to_owned(), "#colour".to_owned()),
                    ("colour".to_owned(), "base:block/yellow".to_owned()),
                    ("stem".to_owned(), "base:block/stem".to_owned()),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            },
        );
        models.insert(
            model_id("owner:block/dandelion"),
            MinecraftBlockModel {
                parent: Some("base:block/flower".to_owned()),
                textures: [("colour".to_owned(), "owner:block/dandelion".to_owned())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );

        let resolved = models.resolve(&model_id("owner:block/dandelion")).unwrap();
        assert_eq!(resolved.elements.len(), 1);
        assert_eq!(
            resolved.parent_chain,
            vec![
                model_id("owner:block/dandelion"),
                model_id("base:block/flower")
            ]
        );
        assert_eq!(
            resolved.resolve_texture_reference("#petal"),
            TextureReferenceResolution::Resolved {
                texture_path: "owner:block/dandelion".to_owned(),
                variable_chain: vec!["petal".to_owned(), "colour".to_owned()]
            }
        );
        assert_eq!(
            resolved.texture_variables.get("stem").map(String::as_str),
            Some("base:block/stem")
        );
    }

    #[test]
    fn empty_child_elements_inherit_parent_geometry_like_vanilla() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("base:block/plant"),
            MinecraftBlockModel {
                elements: Some(vec![simple_element("base:block/plant")]),
                ..Default::default()
            },
        );
        models.insert(
            model_id("owner:block/empty"),
            MinecraftBlockModel {
                parent: Some("base:block/plant".to_owned()),
                elements: Some(Vec::new()),
                ..Default::default()
            },
        );

        let resolved = models.resolve(&model_id("owner:block/empty")).unwrap();
        assert_eq!(resolved.elements.len(), 1);
    }

    #[test]
    fn omitted_child_elements_inherit_from_the_parent() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("minecraft:block/cross"),
            MinecraftBlockModel {
                elements: Some(vec![simple_element("minecraft:block/cross")]),
                ..Default::default()
            },
        );
        models.insert(
            model_id("owner:block/flower"),
            MinecraftBlockModel {
                parent: Some("block/cross".to_owned()),
                elements: None,
                ..Default::default()
            },
        );

        let resolved = models.resolve(&model_id("owner:block/flower")).unwrap();
        assert_eq!(resolved.elements.len(), 1);
        assert_eq!(
            resolved.parent_chain[1],
            model_id("minecraft:block/cross")
        );
    }

    #[test]
    fn non_empty_child_elements_replace_parent_geometry_instead_of_appending() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("base:block/plant"),
            MinecraftBlockModel {
                elements: Some(vec![
                    simple_element("base:block/parent_a"),
                    simple_element("base:block/parent_b"),
                ]),
                ..Default::default()
            },
        );
        models.insert(
            model_id("owner:block/plant"),
            MinecraftBlockModel {
                parent: Some("base:block/plant".to_owned()),
                elements: Some(vec![simple_element("owner:block/child")]),
                ..Default::default()
            },
        );

        let resolved = models.resolve(&model_id("owner:block/plant")).unwrap();
        assert_eq!(resolved.elements.len(), 1);
        assert_eq!(
            resolved.elements[0].faces[&MinecraftModelFace::North].texture,
            "owner:block/child"
        );
    }

    #[test]
    fn missing_parent_models_fail_closed() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("owner:block/flower"),
            MinecraftBlockModel {
                parent: Some("missing:block/parent".to_owned()),
                ..Default::default()
            },
        );

        assert!(
            models
                .resolve(&model_id("owner:block/flower"))
                .unwrap_err()
                .contains("missing parent/model 'missing:block/parent'")
        );
    }

    #[test]
    fn parent_model_cycles_fail_with_a_dependency_path() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("owner:block/first"),
            MinecraftBlockModel {
                parent: Some("owner:block/second".to_owned()),
                ..Default::default()
            },
        );
        models.insert(
            model_id("owner:block/second"),
            MinecraftBlockModel {
                parent: Some("owner:block/first".to_owned()),
                ..Default::default()
            },
        );

        let error = models
            .resolve(&model_id("owner:block/first"))
            .unwrap_err();
        assert!(error.contains("owner:block/first -> owner:block/second -> owner:block/first"));
    }

    #[test]
    fn unresolved_child_texture_variables_remain_unresolved_after_parent_merge() {
        let mut models = MinecraftModelSet::default();
        models.insert(
            model_id("base:block/plant"),
            MinecraftBlockModel {
                textures: [("stem".to_owned(), "base:block/stem".to_owned())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );
        models.insert(
            model_id("owner:block/poppy"),
            MinecraftBlockModel {
                parent: Some("base:block/plant".to_owned()),
                elements: Some(vec![simple_element("#missing")]),
                ..Default::default()
            },
        );

        let resolved = models.resolve(&model_id("owner:block/poppy")).unwrap();
        let face = &resolved.elements[0].faces[&MinecraftModelFace::North];
        assert_eq!(
            resolved.resolve_texture_reference(&face.texture),
            TextureReferenceResolution::Unresolved {
                original_reference: "#missing".to_owned(),
                variable_chain: vec!["missing".to_owned()],
                reason: TextureReferenceFailure::MissingVariable {
                    variable: "missing".to_owned()
                }
            }
        );
    }

    #[test]
    fn rejects_unsupported_element_and_face_rotations() {
        let bad_element_rotation = r##"{
            "elements":[{
                "from":[0,0,0],"to":[16,16,0],
                "rotation":{"origin":[8,8,8],"axis":"y","angle":30},
                "faces":{"north":{"texture":"test:block/a"}}
            }]
        }"##;
        assert!(
            MinecraftBlockModel::parse(bad_element_rotation)
                .unwrap_err()
                .contains("rotation angle")
        );

        let bad_face_rotation = r##"{
            "elements":[{
                "from":[0,0,0],"to":[16,16,0],
                "faces":{"north":{"texture":"test:block/a","rotation":45}}
            }]
        }"##;
        assert!(
            MinecraftBlockModel::parse(bad_face_rotation)
                .unwrap_err()
                .contains("face rotation")
        );
    }

    #[test]
    fn rejects_non_finite_or_inverted_model_geometry() {
        let inverted = r##"{
            "elements":[{
                "from":[8,0,0],"to":[7,16,0],
                "faces":{"north":{"texture":"test:block/a"}}
            }]
        }"##;
        assert!(
            MinecraftBlockModel::parse(inverted)
                .unwrap_err()
                .contains("inverted bounds")
        );

        let outside_vanilla_bounds = r##"{
            "elements":[{
                "from":[-16.01,0,0],"to":[16,16,16],
                "faces":{"north":{"texture":"test:block/a"}}
            }]
        }"##;
        assert!(
            MinecraftBlockModel::parse(outside_vanilla_bounds)
                .unwrap_err()
                .contains("outside the allowed [-16, 32] range")
        );

        let empty_faces = r##"{
            "elements":[{
                "from":[0,0,0],"to":[16,16,16],
                "faces":{}
            }]
        }"##;
        assert!(
            MinecraftBlockModel::parse(empty_faces)
                .unwrap_err()
                .contains("must contain at least one face")
        );

        let non_finite_uv = r##"{
            "elements":[{
                "from":[0,0,0],"to":[16,16,0],
                "faces":{"north":{"texture":"test:block/a","uv":[0,0,1e999,16]}}
            }]
        }"##;
        assert!(MinecraftBlockModel::parse(non_finite_uv).is_err());
    }

    #[test]
    fn empty_texture_variable_values_are_reported_as_unresolved() {
        let model = MinecraftBlockModel {
            textures: std::collections::BTreeMap::from([(
                "flower".to_owned(),
                " ".to_owned(),
            )]),
            ..Default::default()
        };
        assert_eq!(
            model.resolve_texture_reference("#flower"),
            TextureReferenceResolution::Unresolved {
                original_reference: "#flower".to_owned(),
                variable_chain: vec!["flower".to_owned()],
                reason: TextureReferenceFailure::EmptyValue {
                    variable: "flower".to_owned()
                }
            }
        );
    }
}
