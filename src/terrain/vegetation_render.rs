use std::collections::HashMap;

use bevy::prelude::*;

use super::{
    TerrainMeshBuffers,
    generation::vegetation::{
        GroundPlant, LeafCard, LogSegment, TrunkCollider, VegetationChunkData,
    },
};

const CYLINDER_SIDES: usize = 10;

pub(super) fn build_vegetation_meshes(
    data: &VegetationChunkData,
    config: &crate::config::RuntimeConfig,
) -> Vec<(String, Mesh)> {
    let mut log_sides = TerrainMeshBuffers::default();
    let mut log_ends = TerrainMeshBuffers::default();
    for segment in &data.log_segments {
        append_log_cylinder(&mut log_sides, &mut log_ends, *segment);
    }

    let mut grouped = HashMap::<String, TerrainMeshBuffers>::new();
    if !log_sides.positions.is_empty() {
        grouped.insert("oak_log".to_owned(), log_sides);
    }
    if !log_ends.positions.is_empty() {
        grouped.insert(
            super::terrain_face_material_key(config, "oak_log", "top"),
            log_ends,
        );
    }

    let mut leaves = TerrainMeshBuffers::default();
    for leaf in &data.leaves {
        append_leaf_cards(&mut leaves, *leaf);
    }
    if !leaves.positions.is_empty() {
        grouped.insert("oak_leaves".to_owned(), leaves);
    }

    for plant in &data.ground_plants {
        let block_id = plant.kind.block_id();
        let buffers = grouped.entry(block_id.to_owned()).or_default();
        append_ground_plant_cards(buffers, *plant);
    }

    let usage =
        bevy::asset::RenderAssetUsages::MAIN_WORLD | bevy::asset::RenderAssetUsages::RENDER_WORLD;
    let mut meshes = grouped
        .into_iter()
        .map(|(block_id, buffers)| (block_id, buffers.into_mesh(usage)))
        .collect::<Vec<_>>();
    meshes.sort_by(|left, right| left.0.cmp(&right.0));
    meshes
}

pub(super) fn cutout_material(
    block_id: &str,
    alpha_cutoff: f32,
    block_materials: &crate::blocks::BlockMaterials,
    standard_materials: &mut Assets<StandardMaterial>,
    cache: &mut HashMap<String, (Handle<StandardMaterial>, Handle<StandardMaterial>)>,
) -> Option<Handle<StandardMaterial>> {
    let base = block_materials.materials.get(block_id)?;
    if let Some((cached_base, cached_cutout)) = cache.get(block_id) {
        if cached_base == base {
            return Some(cached_cutout.clone());
        }
    }
    let mut material = standard_materials.get(base)?.clone();
    material.alpha_mode = AlphaMode::Mask(alpha_cutoff);
    let cutout = standard_materials.add(material);
    cache.insert(block_id.to_owned(), (base.clone(), cutout.clone()));
    Some(cutout)
}

pub(super) fn append_trunk_colliders(
    colliders: &[TrunkCollider],
    positions: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
) {
    for collider in colliders {
        append_collision_cylinder(collider, positions, indices);
    }
}

fn append_log_cylinder(
    sides: &mut TerrainMeshBuffers,
    ends: &mut TerrainMeshBuffers,
    segment: LogSegment,
) {
    let start = Vec3::from_array(segment.start);
    let end = Vec3::from_array(segment.end);
    let direction = end - start;
    let length = direction.length();
    if !length.is_finite() || length <= 1.0e-4 || !segment.radius.is_finite() {
        return;
    }
    let axis = direction / length;
    let reference = if axis.y.abs() < 0.92 {
        Vec3::Y
    } else {
        Vec3::X
    };
    let tangent_u = axis.cross(reference).normalize_or_zero();
    let tangent_v = axis.cross(tangent_u).normalize_or_zero();
    if tangent_u.length_squared() < 0.9 || tangent_v.length_squared() < 0.9 {
        return;
    }

    for side in 0..CYLINDER_SIDES {
        let a0 = side as f32 * std::f32::consts::TAU / CYLINDER_SIDES as f32;
        let a1 = (side + 1) as f32 * std::f32::consts::TAU / CYLINDER_SIDES as f32;
        let radial0 = tangent_u * a0.cos() + tangent_v * a0.sin();
        let radial1 = tangent_u * a1.cos() + tangent_v * a1.sin();
        let radius = segment.radius.max(0.02);
        let start0 = start + radial0 * radius;
        let start1 = start + radial1 * radius;
        let end0 = end + radial0 * radius;
        let end1 = end + radial1 * radius;
        let normal0 = radial0.normalize_or_zero().to_array();
        let normal1 = radial1.normalize_or_zero().to_array();
        let base_u = side as f32 / CYLINDER_SIDES as f32;
        let next_u = (side + 1) as f32 / CYLINDER_SIDES as f32;
        let tangent0 = tangent_v * a0.cos() - tangent_u * a0.sin();
        let tangent1 = tangent_v * a1.cos() - tangent_u * a1.sin();
        sides.push_quad(
            [
                start0.to_array(),
                start1.to_array(),
                end0.to_array(),
                end1.to_array(),
            ],
            [normal0, normal1, normal0, normal1],
            [
                [tangent0.x, tangent0.y, tangent0.z, 1.0],
                [tangent1.x, tangent1.y, tangent1.z, 1.0],
                [tangent0.x, tangent0.y, tangent0.z, 1.0],
                [tangent1.x, tangent1.y, tangent1.z, 1.0],
            ],
            [
                [base_u, 0.0],
                [next_u, 0.0],
                [base_u, length],
                [next_u, length],
            ],
            super::QuadWinding::Up,
        );
    }

    if segment.cap_start {
        append_log_cap(
            ends,
            start,
            axis,
            -1.0,
            radius_for_cap(segment.radius),
            tangent_u,
            tangent_v,
        );
    }
    if segment.cap_end {
        append_log_cap(
            ends,
            end,
            axis,
            1.0,
            radius_for_cap(segment.radius),
            tangent_u,
            tangent_v,
        );
    }
}

fn radius_for_cap(radius: f32) -> f32 {
    radius.max(0.02)
}

fn append_log_cap(
    buffers: &mut TerrainMeshBuffers,
    center: Vec3,
    axis: Vec3,
    direction: f32,
    radius: f32,
    tangent_u: Vec3,
    tangent_v: Vec3,
) {
    let normal = axis * direction;
    for side in 0..CYLINDER_SIDES {
        let a0 = side as f32 * std::f32::consts::TAU / CYLINDER_SIDES as f32;
        let a1 = (side + 1) as f32 * std::f32::consts::TAU / CYLINDER_SIDES as f32;
        let radial0 = tangent_u * a0.cos() + tangent_v * a0.sin();
        let radial1 = tangent_u * a1.cos() + tangent_v * a1.sin();
        let rim0 = center + radial0 * radius;
        let rim1 = center + radial1 * radius;
        let uv0 = [
            0.5 + radial0.dot(tangent_u) * 0.5,
            0.5 + radial0.dot(tangent_v) * 0.5,
        ];
        let uv1 = [
            0.5 + radial1.dot(tangent_u) * 0.5,
            0.5 + radial1.dot(tangent_v) * 0.5,
        ];
        let center_uv = [0.5, 0.5];
        if direction > 0.0 {
            push_triangle(
                buffers,
                center,
                rim0,
                rim1,
                normal,
                tangent_u,
                [center_uv, uv0, uv1],
            );
        } else {
            push_triangle(
                buffers,
                center,
                rim1,
                rim0,
                normal,
                tangent_u,
                [center_uv, uv1, uv0],
            );
        }
    }
}

fn push_triangle(
    buffers: &mut TerrainMeshBuffers,
    a: Vec3,
    b: Vec3,
    c: Vec3,
    normal: Vec3,
    tangent: Vec3,
    uvs: [[f32; 2]; 3],
) {
    let base = buffers.positions.len() as u32;
    buffers
        .positions
        .extend([a.to_array(), b.to_array(), c.to_array()]);
    buffers.normals.extend([normal.to_array(); 3]);
    buffers
        .tangents
        .extend([[tangent.x, tangent.y, tangent.z, 1.0]; 3]);
    buffers.uvs.extend(uvs);
    buffers.indices.extend([base, base + 1, base + 2]);
}

fn append_leaf_cards(buffers: &mut TerrainMeshBuffers, leaf: LeafCard) {
    let center = Vec3::new(leaf.center[0], leaf.center[1], leaf.center[2]);
    let yaw = leaf.yaw_radians;
    append_billboard(buffers, center, leaf.width, leaf.height, Vec3::Y, yaw, true);
    append_billboard(
        buffers,
        center,
        leaf.width,
        leaf.height,
        Vec3::Y,
        yaw + std::f32::consts::FRAC_PI_2,
        true,
    );
}

fn append_ground_plant_cards(buffers: &mut TerrainMeshBuffers, plant: GroundPlant) {
    let base = Vec3::from_array(plant.center);
    let up = Vec3::from_array(plant.normal).normalize_or_zero();
    if up.length_squared() < 0.9 {
        return;
    }
    append_billboard(
        buffers,
        base,
        plant.width,
        plant.height,
        up,
        plant.yaw_radians,
        false,
    );
    append_billboard(
        buffers,
        base,
        plant.width,
        plant.height,
        up,
        plant.yaw_radians + std::f32::consts::FRAC_PI_2,
        false,
    );
}

fn append_billboard(
    buffers: &mut TerrainMeshBuffers,
    center: Vec3,
    width: f32,
    height: f32,
    up: Vec3,
    yaw: f32,
    centered: bool,
) {
    let up = up.normalize_or_zero();
    let candidate = Vec3::new(yaw.cos(), 0.0, yaw.sin());
    let right = (candidate - up * candidate.dot(up)).normalize_or_zero();
    if right.length_squared() < 0.9 {
        return;
    }
    let half_width = width.max(0.02) * 0.5;
    let vertical = up * height.max(0.02);
    let base = if centered {
        center - vertical * 0.5
    } else {
        center
    };
    let p0 = base - right * half_width;
    let p1 = base + right * half_width;
    let p2 = p0 + vertical;
    let p3 = p1 + vertical;
    let normal = right.cross(up).normalize_or_zero();
    let tangent = [right.x, right.y, right.z, 1.0];
    buffers.push_quad(
        [p0.to_array(), p1.to_array(), p2.to_array(), p3.to_array()],
        [normal.to_array(); 4],
        [tangent; 4],
        [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
        super::QuadWinding::Up,
    );
    let back_tangent = [-right.x, -right.y, -right.z, -1.0];
    buffers.push_quad(
        [p0.to_array(), p2.to_array(), p1.to_array(), p3.to_array()],
        [[-normal.x, -normal.y, -normal.z]; 4],
        [back_tangent; 4],
        [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0], [1.0, 1.0]],
        super::QuadWinding::Up,
    );
}

fn append_collision_cylinder(
    collider: &TrunkCollider,
    positions: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
) {
    let center = collider.center;
    let radius = collider.radius.max(0.1);
    let bottom = collider.base_y;
    let top = bottom + collider.height.max(0.1);
    for side in 0..CYLINDER_SIDES {
        let a0 = side as f32 * std::f32::consts::TAU / CYLINDER_SIDES as f32;
        let a1 = (side + 1) as f32 * std::f32::consts::TAU / CYLINDER_SIDES as f32;
        let x0 = center[0] + a0.cos() * radius;
        let z0 = center[2] + a0.sin() * radius;
        let x1 = center[0] + a1.cos() * radius;
        let z1 = center[2] + a1.sin() * radius;
        let base = positions.len() as u32;
        positions.extend([
            [x0, bottom, z0],
            [x1, bottom, z1],
            [x0, top, z0],
            [x1, top, z1],
        ]);
        indices.extend([base, base + 1, base + 2, base + 2, base + 1, base + 3]);
        append_collider_triangle(
            positions,
            indices,
            [center[0], bottom, center[2]],
            [x1, bottom, z1],
            [x0, bottom, z0],
        );
        append_collider_triangle(
            positions,
            indices,
            [center[0], top, center[2]],
            [x0, top, z0],
            [x1, top, z1],
        );
    }
}

fn append_collider_triangle(
    positions: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
) {
    let base = positions.len() as u32;
    positions.extend([a, b, c]);
    indices.extend([base, base + 1, base + 2]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_geometry_separates_bark_sides_from_end_grain_caps() {
        let segment = LogSegment {
            start: [0.5, 0.0, 0.5],
            end: [0.5, 4.0, 0.5],
            radius: 0.28,
            cap_start: false,
            cap_end: true,
        };
        let mut bark = TerrainMeshBuffers::default();
        let mut end_grain = TerrainMeshBuffers::default();
        append_log_cylinder(&mut bark, &mut end_grain, segment);
        assert!(!bark.positions.is_empty());
        assert!(!bark.indices.is_empty());
        assert!(!end_grain.positions.is_empty());
        assert!(!end_grain.indices.is_empty());
        assert_eq!(bark.positions.len(), bark.normals.len());
        assert_eq!(end_grain.positions.len(), end_grain.normals.len());
    }

    #[test]
    fn leaves_and_ground_plants_use_two_double_sided_crossed_cards() {
        let mut leaves = TerrainMeshBuffers::default();
        append_leaf_cards(
            &mut leaves,
            LeafCard {
                center: [0.5, 5.0, 0.5],
                width: 0.92,
                height: 0.88,
                yaw_radians: 0.7,
            },
        );
        assert_eq!(leaves.positions.len(), 16);
        assert_eq!(leaves.indices.len(), 24);

        let mut plants = TerrainMeshBuffers::default();
        append_ground_plant_cards(
            &mut plants,
            GroundPlant {
                center: [0.5, 0.0, 0.5],
                normal: [0.0, 1.0, 0.0],
                width: 0.42,
                height: 0.86,
                yaw_radians: 0.3,
                kind: crate::terrain::generation::vegetation::GroundPlantKind::Dandelion,
            },
        );
        assert_eq!(plants.positions.len(), 16);
        assert_eq!(plants.indices.len(), 24);
    }

    #[test]
    fn trunk_collision_is_a_bounded_cylinder_without_leaf_or_plant_shapes() {
        let collider = TrunkCollider {
            center: [0.5, 0.0, 0.5],
            base_y: 0.0,
            height: 7.0,
            radius: 0.24,
        };
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        append_trunk_colliders(&[collider], &mut positions, &mut indices);
        assert!(!positions.is_empty());
        assert!(!indices.is_empty());
        assert!(positions.iter().all(|point| {
            point.iter().all(|component| component.is_finite()) && (0.0..=7.0).contains(&point[1])
        }));
    }
}
