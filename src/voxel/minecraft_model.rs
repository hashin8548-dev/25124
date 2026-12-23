//! Parser and source-faithful data model for Minecraft block-model JSON.
//!
//! This module stops before mesh generation and asset loading. It preserves model-space
//! coordinates (including values outside 0..=16 and zero-thickness planes), per-element
//! transforms, per-face UV metadata, and unresolved texture variables. Parent inheritance
//! and target-renderer material binding remain separate, explicit stages.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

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
    fn validate(&self, element_index: usize) -> Result<(), String> {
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
            if self.from[axis] > self.to[axis] {
                return Err(format!(
                    "Minecraft model element {element_index} has inverted bounds on axis {axis}: {} > {}",
                    self.from[axis], self.to[axis]
                ));
            }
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
    #[serde(default)]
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
                    original_reference,
                    variable_chain,
                    reason: TextureReferenceFailure::Cycle {
                        repeated_variable: variable,
                    },
                };
            }
            variable_chain.push(variable.clone());

            let Some(value) = self.textures.get(&variable) else {
                return TextureReferenceResolution::Unresolved {
                    original_reference,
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

#[cfg(test)]
mod tests {
    use super::{
        MinecraftBlockModel, MinecraftElementRotationAxis, MinecraftModelFace,
        TextureReferenceFailure, TextureReferenceResolution,
    };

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
