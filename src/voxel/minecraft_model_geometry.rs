//! CPU expansion of Minecraft block-model elements into model-local quads.
//!
//! Positions remain normalized block-local model coordinates. Element rotations,
//! source UV rectangles and quarter-turn UV rotations are applied here. Block-state
//! orientation, asset loading, GPU material binding and chunk mesh ownership are later stages.

use std::f32::consts::PI;

use super::NamespacedId;
use super::minecraft_model::{
    MinecraftElementRotation, MinecraftElementRotationAxis, MinecraftModelFace,
    ResolvedMinecraftBlockModel, TextureReferenceResolution, parse_minecraft_resource_identifier,
};

const MODEL_UNITS: f32 = 16.0;
const DEGENERATE_NORMAL_EPSILON_SQUARED: f32 = 1.0e-20;

/// One model-local vertex emitted from a Minecraft block-model face.
///
/// Position is normalized by 16 model units and is not clamped to the unit cube.
/// UV coordinates are normalized from the model's 0..16 texture coordinate domain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinecraftModelVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
}

/// One original model face expanded to four ordered vertices.
///
/// Unresolved texture references remain attached to their geometry. They are not converted
/// to a fallback image and the face is never silently dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct MinecraftModelQuad {
    pub element_index: usize,
    pub face: MinecraftModelFace,
    pub vertices: [MinecraftModelVertex; 4],
    /// Geometric normal after the element-local transform; None denotes a zero-area face.
    pub normal: Option<[f32; 3]>,
    pub cullface: Option<MinecraftModelFace>,
    pub tint_index: Option<i32>,
    pub shade: bool,
    pub texture: TextureReferenceResolution,
}

/// CPU-side material grouping for all model faces that resolve to the same albedo resource.
///
/// Batches are returned in namespaced-resource sort order; quad order within a batch preserves
/// source element/face traversal. No image handle or material parameters are inferred here.
#[derive(Clone, Debug, PartialEq)]
pub struct MinecraftModelMaterialBatch {
    pub albedo_texture: NamespacedId,
    pub quads: Vec<MinecraftModelQuad>,
}

impl ResolvedMinecraftBlockModel {
    /// Expand faces and group them by their resolved albedo resource identifier.
    ///
    /// A model containing any unresolved face texture is rejected as a whole; this avoids
    /// returning a partial model that would make missing source bindings visually disappear.
    pub fn emit_material_batches(&self) -> Result<Vec<MinecraftModelMaterialBatch>, String> {
        let mut grouped =
            std::collections::BTreeMap::<NamespacedId, Vec<MinecraftModelQuad>>::new();

        for quad in self.emit_quads()? {
            let texture_id = match &quad.texture {
                TextureReferenceResolution::Resolved { texture_path, .. } => {
                    parse_minecraft_resource_identifier(texture_path).map_err(|error| {
                        format!(
                            "Minecraft model element {} {:?} face has invalid texture resource '{}': {error}",
                            quad.element_index, quad.face, texture_path
                        )
                    })?
                }
                TextureReferenceResolution::Unresolved {
                    original_reference,
                    variable_chain,
                    reason,
                } => {
                    return Err(format!(
                        "Minecraft model element {} {:?} face texture '{}' is unresolved after [{}]: {reason:?}",
                        quad.element_index,
                        quad.face,
                        original_reference,
                        variable_chain.join(" -> ")
                    ));
                }
            };
            grouped.entry(texture_id).or_default().push(quad);
        }

        Ok(grouped
            .into_iter()
            .map(|(albedo_texture, quads)| MinecraftModelMaterialBatch {
                albedo_texture,
                quads,
            })
            .collect())
    }

    /// Expand all declared element faces without loading textures or applying block-state
    /// orientation. Degenerate faces remain represented rather than being discarded.
    pub fn emit_quads(&self) -> Result<Vec<MinecraftModelQuad>, String> {
        let mut quads = Vec::new();

        for (element_index, element) in self.elements.iter().enumerate() {
            element.validate(element_index)?;

            for (face, face_data) in &element.faces {
                let uv_rect = face_data
                    .uv
                    .unwrap_or_else(|| default_uv_rect(*face, element.from, element.to));
                let corners = face_corner_flags(*face);

                let vertices = std::array::from_fn(|corner_index| {
                    let [use_to_x, use_to_y, use_to_z] = corners[corner_index];
                    let position = [
                        coordinate(element.from[0], element.to[0], use_to_x) / MODEL_UNITS,
                        coordinate(element.from[1], element.to[1], use_to_y) / MODEL_UNITS,
                        coordinate(element.from[2], element.to[2], use_to_z) / MODEL_UNITS,
                    ];
                    let position = transform_element_position(position, element.rotation.as_ref());
                    let uv = uv_for_corner(uv_rect, face_data.rotation, corner_index);
                    MinecraftModelVertex { position, uv }
                });

                quads.push(MinecraftModelQuad {
                    element_index,
                    face: *face,
                    normal: face_normal(&vertices),
                    vertices,
                    cullface: face_data.cullface,
                    tint_index: face_data.tint_index,
                    shade: element.shade,
                    texture: self.resolve_texture_reference(&face_data.texture),
                });
            }
        }

        Ok(quads)
    }
}

fn coordinate(from: f32, to: f32, use_to: bool) -> f32 {
    if use_to { to } else { from }
}

/// Corner order follows the six Minecraft CubeFace definitions.
fn face_corner_flags(face: MinecraftModelFace) -> [[bool; 3]; 4] {
    match face {
        MinecraftModelFace::Down => [
            [false, false, true],
            [false, false, false],
            [true, false, false],
            [true, false, true],
        ],
        MinecraftModelFace::Up => [
            [false, true, false],
            [false, true, true],
            [true, true, true],
            [true, true, false],
        ],
        MinecraftModelFace::North => [
            [true, true, false],
            [true, false, false],
            [false, false, false],
            [false, true, false],
        ],
        MinecraftModelFace::South => [
            [false, true, true],
            [false, false, true],
            [true, false, true],
            [true, true, true],
        ],
        MinecraftModelFace::West => [
            [false, true, false],
            [false, false, false],
            [false, false, true],
            [false, true, true],
        ],
        MinecraftModelFace::East => [
            [true, true, true],
            [true, false, true],
            [true, false, false],
            [true, true, false],
        ],
    }
}

fn default_uv_rect(face: MinecraftModelFace, from: [f32; 3], to: [f32; 3]) -> [f32; 4] {
    let [from_x, from_y, from_z] = from;
    let [to_x, to_y, to_z] = to;

    match face {
        MinecraftModelFace::Down => [from_x, MODEL_UNITS - to_z, to_x, MODEL_UNITS - from_z],
        MinecraftModelFace::Up => [from_x, from_z, to_x, to_z],
        MinecraftModelFace::North => [
            MODEL_UNITS - to_x,
            MODEL_UNITS - to_y,
            MODEL_UNITS - from_x,
            MODEL_UNITS - from_y,
        ],
        MinecraftModelFace::South => [from_x, MODEL_UNITS - to_y, to_x, MODEL_UNITS - from_y],
        MinecraftModelFace::West => [from_z, MODEL_UNITS - to_y, to_z, MODEL_UNITS - from_y],
        MinecraftModelFace::East => [
            MODEL_UNITS - to_z,
            MODEL_UNITS - to_y,
            MODEL_UNITS - from_z,
            MODEL_UNITS - from_y,
        ],
    }
}

/// Vanilla's ModelElementTexture corner mapping for quarter-turn face UV rotations.
fn uv_for_corner(uv_rect: [f32; 4], rotation: u16, corner_index: usize) -> [f32; 2] {
    let rotated_index = (corner_index + usize::from(rotation / 90)) % 4;
    let u = if rotated_index <= 1 {
        uv_rect[0]
    } else {
        uv_rect[2]
    };
    let v = if rotated_index == 0 || rotated_index == 3 {
        uv_rect[1]
    } else {
        uv_rect[3]
    };

    [u / MODEL_UNITS, v / MODEL_UNITS]
}

fn transform_element_position(
    position: [f32; 3],
    rotation: Option<&MinecraftElementRotation>,
) -> [f32; 3] {
    let Some(rotation) = rotation else {
        return position;
    };

    let axis = match rotation.axis {
        MinecraftElementRotationAxis::X => [1.0, 0.0, 0.0],
        MinecraftElementRotationAxis::Y => [0.0, 1.0, 0.0],
        MinecraftElementRotationAxis::Z => [0.0, 0.0, 1.0],
    };
    let origin = [
        rotation.origin[0] / MODEL_UNITS,
        rotation.origin[1] / MODEL_UNITS,
        rotation.origin[2] / MODEL_UNITS,
    ];
    let relative = [
        position[0] - origin[0],
        position[1] - origin[1],
        position[2] - origin[2],
    ];

    let radians = rotation.angle * PI / 180.0;
    let (sin_angle, cos_angle) = radians.sin_cos();
    let axis_cross_relative = cross(axis, relative);
    let axis_dot_relative = dot(axis, relative);
    let one_minus_cos = 1.0 - cos_angle;

    // Rodrigues rotation matches the axis-angle quaternion used by the source model baker.
    let mut rotated: [f32; 3] = std::array::from_fn(|index| {
        relative[index] * cos_angle
            + axis_cross_relative[index] * sin_angle
            + axis[index] * axis_dot_relative * one_minus_cos
    });

    if rotation.rescale {
        // The source baker uses the 22.5-degree scale branch only for that exact angle;
        // other allowed angles use the 45-degree branch, including a zero-degree rotation.
        let scale = if rotation.angle.abs() == 22.5 {
            1.0 / (PI / 8.0).cos()
        } else {
            1.0 / (PI / 4.0).cos()
        };
        let scale_vector = match rotation.axis {
            MinecraftElementRotationAxis::X => [1.0, scale, scale],
            MinecraftElementRotationAxis::Y => [scale, 1.0, scale],
            MinecraftElementRotationAxis::Z => [scale, scale, 1.0],
        };
        for index in 0..3 {
            rotated[index] *= scale_vector[index];
        }
    }

    [
        rotated[0] + origin[0],
        rotated[1] + origin[1],
        rotated[2] + origin[2],
    ]
}

fn face_normal(vertices: &[MinecraftModelVertex; 4]) -> Option<[f32; 3]> {
    let first = vertices[0].position;
    let second = vertices[1].position;
    let third = vertices[2].position;
    let first_edge = subtract(first, second);
    let second_edge = subtract(third, second);
    let normal = cross(second_edge, first_edge);
    let length_squared = dot(normal, normal);

    if !length_squared.is_finite() || length_squared <= DEGENERATE_NORMAL_EPSILON_SQUARED {
        return None;
    }

    let inverse_length = 1.0 / length_squared.sqrt();
    Some([
        normal[0] * inverse_length,
        normal[1] * inverse_length,
        normal[2] * inverse_length,
    ])
}

fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::MinecraftModelFace;
    use crate::voxel::{
        MinecraftBlockModel, MinecraftElementRotation, MinecraftElementRotationAxis,
        MinecraftModelElement, MinecraftModelFaceData, MinecraftModelSet, NamespacedId,
        TextureReferenceFailure, TextureReferenceResolution,
    };

    fn face(texture: &str) -> MinecraftModelFaceData {
        MinecraftModelFaceData {
            texture: texture.to_owned(),
            uv: None,
            rotation: 0,
            cullface: None,
            tint_index: None,
        }
    }

    fn resolved(
        elements: Vec<MinecraftModelElement>,
        textures: BTreeMap<String, String>,
    ) -> crate::voxel::ResolvedMinecraftBlockModel {
        let mut set = MinecraftModelSet::default();
        let id = NamespacedId::parse("test:block/model").unwrap();
        set.insert(
            id.clone(),
            MinecraftBlockModel {
                elements: Some(elements),
                textures,
                ..Default::default()
            },
        );
        set.resolve(&id).unwrap()
    }

    fn cube_element() -> MinecraftModelElement {
        MinecraftModelElement {
            from: [0.0, 0.0, 0.0],
            to: [16.0, 16.0, 16.0],
            rotation: None,
            shade: true,
            faces: [
                (MinecraftModelFace::Down, face("test:block/down")),
                (MinecraftModelFace::Up, face("test:block/up")),
                (MinecraftModelFace::North, face("test:block/north")),
                (MinecraftModelFace::South, face("test:block/south")),
                (MinecraftModelFace::West, face("test:block/west")),
                (MinecraftModelFace::East, face("test:block/east")),
            ]
            .into_iter()
            .collect(),
        }
    }

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() <= 1.0e-5, "expected {a} to be close to {b}");
    }

    #[test]
    fn emits_six_outward_wound_unit_cube_faces() {
        let model = resolved(vec![cube_element()], BTreeMap::new());
        let quads = model.emit_quads().unwrap();
        assert_eq!(quads.len(), 6);

        let expected = [
            (MinecraftModelFace::Down, [0.0, -1.0, 0.0]),
            (MinecraftModelFace::Up, [0.0, 1.0, 0.0]),
            (MinecraftModelFace::North, [0.0, 0.0, -1.0]),
            (MinecraftModelFace::South, [0.0, 0.0, 1.0]),
            (MinecraftModelFace::West, [-1.0, 0.0, 0.0]),
            (MinecraftModelFace::East, [1.0, 0.0, 0.0]),
        ];
        for (quad, (face, normal)) in quads.iter().zip(expected) {
            assert_eq!(quad.face, face);
            assert_eq!(quad.normal, Some(normal));
        }
    }

    #[test]
    fn emits_source_default_uv_rectangles_for_all_six_directions() {
        let element = MinecraftModelElement {
            from: [1.0, 2.0, 3.0],
            to: [5.0, 7.0, 11.0],
            ..cube_element()
        };
        let quads = resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap();
        let expected = [
            [1.0, 5.0, 5.0, 13.0],
            [1.0, 3.0, 5.0, 11.0],
            [11.0, 9.0, 15.0, 14.0],
            [1.0, 9.0, 5.0, 14.0],
            [3.0, 9.0, 11.0, 14.0],
            [5.0, 9.0, 13.0, 14.0],
        ];
        for (quad, rect) in quads.iter().zip(expected) {
            let expected_vertices = [
                [rect[0] / 16.0, rect[1] / 16.0],
                [rect[0] / 16.0, rect[3] / 16.0],
                [rect[2] / 16.0, rect[3] / 16.0],
                [rect[2] / 16.0, rect[1] / 16.0],
            ];
            for (vertex, uv) in quad.vertices.iter().zip(expected_vertices) {
                close(vertex.uv[0], uv[0]);
                close(vertex.uv[1], uv[1]);
            }
        }
    }

    #[test]
    fn face_uv_rotation_reorders_uv_corners_without_mutating_source_rect() {
        let mut element = cube_element();
        let north = element.faces.get_mut(&MinecraftModelFace::North).unwrap();
        north.uv = Some([0.0, 0.0, 16.0, 16.0]);
        north.rotation = 90;
        let quad = resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap()
            .into_iter()
            .find(|quad| quad.face == MinecraftModelFace::North)
            .unwrap();
        let expected = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        for (vertex, uv) in quad.vertices.iter().zip(expected) {
            close(vertex.uv[0], uv[0]);
            close(vertex.uv[1], uv[1]);
        }
    }

    #[test]
    fn element_rotation_applies_origin_angle_and_vanilla_rescale() {
        let element = MinecraftModelElement {
            from: [8.0, 8.0, 8.0],
            to: [12.0, 12.0, 8.0],
            rotation: Some(MinecraftElementRotation {
                origin: [8.0, 8.0, 8.0],
                axis: MinecraftElementRotationAxis::Z,
                angle: 45.0,
                rescale: true,
            }),
            shade: false,
            faces: [(MinecraftModelFace::North, face("test:block/rotated"))]
                .into_iter()
                .collect(),
        };
        let quad = &resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap()[0];
        assert!(!quad.shade);
        close(quad.vertices[1].position[0], 0.75);
        close(quad.vertices[1].position[1], 0.75);
        close(quad.vertices[1].position[2], 0.5);
    }

    #[test]
    fn zero_thickness_planes_keep_their_face_and_texture_binding() {
        let element = MinecraftModelElement {
            from: [0.0, 0.0, 8.0],
            to: [16.0, 16.0, 8.0],
            rotation: None,
            shade: true,
            faces: [(MinecraftModelFace::North, face("#missing"))]
                .into_iter()
                .collect(),
        };
        let quad = &resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap()[0];
        assert_eq!(quad.normal, Some([0.0, 0.0, -1.0]));
        assert_eq!(
            quad.texture,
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
    fn degenerate_face_is_emitted_without_inventing_a_normal() {
        let element = MinecraftModelElement {
            from: [0.0, 0.0, 0.0],
            to: [0.0, 16.0, 0.0],
            rotation: None,
            shade: true,
            faces: [(MinecraftModelFace::North, face("test:block/degenerated"))]
                .into_iter()
                .collect(),
        };
        let quad = &resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap()[0];
        assert_eq!(quad.normal, None);
    }

    #[test]
    fn empty_element_list_emits_no_quads() {
        let model = resolved(Vec::new(), BTreeMap::new());
        assert!(model.emit_quads().unwrap().is_empty());
    }

    #[test]
    fn out_of_range_coordinates_are_preserved_without_clamping() {
        let element = MinecraftModelElement {
            from: [-1.0, 0.0, 0.0],
            to: [17.0, 16.0, 16.0],
            ..cube_element()
        };
        let quads = resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap();
        assert!(
            quads
                .iter()
                .flat_map(|quad| quad.vertices)
                .any(|v| v.position[0] < 0.0)
        );
        assert!(
            quads
                .iter()
                .flat_map(|quad| quad.vertices)
                .any(|v| v.position[0] > 1.0)
        );
    }

    #[test]
    fn material_batches_group_same_albedo_and_keep_deterministic_resource_order() {
        let mut element = cube_element();
        for face in [
            MinecraftModelFace::Down,
            MinecraftModelFace::Up,
            MinecraftModelFace::South,
        ] {
            element.faces.get_mut(&face).unwrap().texture = "base:block/stem".to_owned();
        }
        for face in [
            MinecraftModelFace::North,
            MinecraftModelFace::West,
            MinecraftModelFace::East,
        ] {
            element.faces.get_mut(&face).unwrap().texture = "owner:block/petal".to_owned();
        }

        let batches = resolved(vec![element], BTreeMap::new())
            .emit_material_batches()
            .unwrap();
        assert_eq!(batches.len(), 2);
        assert_eq!(
            batches[0].albedo_texture,
            NamespacedId::parse("base:block/stem").unwrap()
        );
        assert_eq!(batches[0].quads.len(), 3);
        assert_eq!(
            batches[1].albedo_texture,
            NamespacedId::parse("owner:block/petal").unwrap()
        );
        assert_eq!(batches[1].quads.len(), 3);
        assert_eq!(
            batches[1]
                .quads
                .iter()
                .map(|quad| quad.face)
                .collect::<Vec<_>>(),
            vec![
                MinecraftModelFace::North,
                MinecraftModelFace::West,
                MinecraftModelFace::East
            ]
        );
    }

    #[test]
    fn material_batching_fails_closed_for_unresolved_face_textures() {
        let element = MinecraftModelElement {
            from: [0.0, 0.0, 8.0],
            to: [16.0, 16.0, 8.0],
            rotation: None,
            shade: true,
            faces: [(MinecraftModelFace::North, face("#missing"))]
                .into_iter()
                .collect(),
        };
        let error = resolved(vec![element], BTreeMap::new())
            .emit_material_batches()
            .unwrap_err();
        assert!(error.contains("element 0 North face texture '#missing' is unresolved"));
    }

    #[test]
    fn material_batching_rejects_invalid_resolved_resource_identifiers() {
        let element = MinecraftModelElement {
            from: [0.0, 0.0, 8.0],
            to: [16.0, 16.0, 8.0],
            rotation: None,
            shade: true,
            faces: [(MinecraftModelFace::North, face("../private/petal"))]
                .into_iter()
                .collect(),
        };
        let error = resolved(vec![element], BTreeMap::new())
            .emit_material_batches()
            .unwrap_err();
        assert!(error.contains("invalid texture resource '../private/petal'"));
    }

    #[test]
    fn zero_degree_rescale_uses_source_baker_forty_five_degree_branch() {
        let element = MinecraftModelElement {
            from: [8.0, 8.0, 8.0],
            to: [12.0, 8.0, 8.0],
            rotation: Some(MinecraftElementRotation {
                origin: [8.0, 8.0, 8.0],
                axis: MinecraftElementRotationAxis::Z,
                angle: 0.0,
                rescale: true,
            }),
            shade: true,
            faces: [(MinecraftModelFace::North, face("test:block/scale"))]
                .into_iter()
                .collect(),
        };
        let quad = &resolved(vec![element], BTreeMap::new())
            .emit_quads()
            .unwrap()[0];
        close(quad.vertices[0].position[0], 0.5 + 0.25 * 2.0_f32.sqrt());
        close(quad.vertices[0].position[1], 0.5);
    }
}
