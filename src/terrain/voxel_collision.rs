use std::collections::{BTreeMap, BTreeSet};

use bevy::{
    asset::RenderAssetUsages,
    math::DVec3,
    mesh::{Indices, Mesh, PrimitiveTopology},
};

use crate::voxel::{
    BlockFace, BlockPosition, BlockStateRegistry, CollisionShape, SECTION_EDGE, SECTION_VOLUME,
    VoxelChunkRegion,
};

use super::voxel_state_cache::{
    VoxelChunkProductIdentity, VoxelProductOwnerRevision, build_region_state_cache,
    build_voxel_product_identities, face_neighbor_state_at_index,
    validate_voxel_product_owner_revision,
};

type CollisionFaceMasks = BTreeMap<[i64; 2], BTreeMap<(u8, i64, bool), BTreeSet<(i64, i64)>>>;

/// Upper bound for the child cuboids in one per-source-chunk Avian compound collider.
/// This keeps physics installation bounded independently of a world's vertical section count.
pub(super) const MAX_PARTIAL_COLLIDER_BOXES_PER_SOURCE_CHUNK: usize = 8_192;

/// Builds one static trimesh from the registered full-cube voxel occupancy.
///
/// Coplanar exposed faces are greedily merged, keeping full-cube collision sourced from canonical
/// voxel occupancy without allocating one Avian entity per block. Registered partial Boxes are
/// emitted separately as one bounded compound Avian collider per source chunk.
pub(super) fn build_voxel_collision_meshes(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
) -> Result<BTreeMap<[i64; 2], Mesh>, String> {
    build_voxel_collision_meshes_internal(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        None,
    )
}

fn build_voxel_collision_meshes_internal(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    unavailable_chunk_coords: Option<&BTreeSet<[i64; 2]>>,
) -> Result<BTreeMap<[i64; 2], Mesh>, String> {
    region.validate()?;
    let state_cache = build_region_state_cache(region, registry)?;
    let mut masks = CollisionFaceMasks::new();
    let mut partial_collider_box_counts = BTreeMap::<[i64; 2], usize>::new();

    for chunk in region.source_chunks() {
        if target_chunk.is_some_and(|target| target != chunk.chunk_coord)
            || unavailable_chunk_coords
                .is_some_and(|unavailable| unavailable.contains(&chunk.chunk_coord))
        {
            continue;
        }
        let chunk_origin_x = chunk.chunk_coord[0]
            .checked_mul(16)
            .ok_or_else(|| "voxel collision source chunk X origin overflows".to_owned())?;
        let chunk_origin_z = chunk.chunk_coord[1]
            .checked_mul(16)
            .ok_or_else(|| "voxel collision source chunk Z origin overflows".to_owned())?;

        for (&section_y, section) in chunk.sections() {
            let section_base_y = section_y
                .checked_mul(SECTION_EDGE)
                .ok_or_else(|| "voxel collision section Y coordinate overflows".to_owned())?;
            let palette = section.palette();
            let cached_palette = palette
                .iter()
                .map(|state| {
                    state_cache.get(state).ok_or_else(|| {
                        format!(
                            "voxel collision state '{}' is missing from the region palette cache",
                            state.block_id
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            for index in 0..SECTION_VOLUME {
                let palette_index = section.palette_index(index).ok_or_else(|| {
                    format!("missing voxel collision palette index at cell {index}")
                })?;
                let state = palette.get(palette_index).ok_or_else(|| {
                    format!("missing voxel collision palette entry {palette_index} at cell {index}")
                })?;
                if state.is_air() {
                    continue;
                }
                let cached_state = *cached_palette.get(palette_index).ok_or_else(|| {
                    format!("missing cached voxel collision palette entry {palette_index}")
                })?;
                match &cached_state.definition.capabilities.collision {
                    CollisionShape::None => continue,
                    CollisionShape::Boxes { boxes } => {
                        let block_position = BlockPosition {
                            x: chunk_origin_x.checked_add((index % 16) as i64).ok_or_else(
                                || {
                                    "partial voxel collision block X coordinate overflows"
                                        .to_owned()
                                },
                            )?,
                            y: section_base_y
                                .checked_add((index / 256) as i32)
                                .ok_or_else(|| {
                                    "partial voxel collision block Y coordinate overflows"
                                        .to_owned()
                                })?,
                            z: chunk_origin_z
                                .checked_add(((index / 16) % 16) as i64)
                                .ok_or_else(|| {
                                    "partial voxel collision block Z coordinate overflows"
                                        .to_owned()
                                })?,
                        };
                        validate_partial_collider_origin(block_position, terrain_origin_absolute)?;
                        let count = partial_collider_box_counts
                            .entry(chunk.chunk_coord)
                            .or_default();
                        add_partial_collider_box_count(count, boxes.len()).map_err(|_| {
                            format!(
                                "source chunk {:?} exceeds the bounded Avian compound-collider limit of {} boxes",
                                chunk.chunk_coord,
                                MAX_PARTIAL_COLLIDER_BOXES_PER_SOURCE_CHUNK
                            )
                        })?;
                        continue;
                    }
                    CollisionShape::FullCube => {}
                }

                let position = BlockPosition {
                    x: chunk_origin_x
                        .checked_add((index % 16) as i64)
                        .ok_or_else(|| "voxel collision block X coordinate overflows".to_owned())?,
                    y: section_base_y
                        .checked_add((index / 256) as i32)
                        .ok_or_else(|| "voxel collision block Y coordinate overflows".to_owned())?,
                    z: chunk_origin_z
                        .checked_add(((index / 16) % 16) as i64)
                        .ok_or_else(|| "voxel collision block Z coordinate overflows".to_owned())?,
                };
                for face in BlockFace::ALL {
                    let neighbor = face_neighbor_state_at_index(
                        region,
                        chunk,
                        section,
                        section_y,
                        position,
                        index,
                        face,
                        unavailable_chunk_coords,
                    )?;
                    if let Some(neighbor_state) = neighbor {
                        let cached_neighbor = if std::ptr::eq(neighbor_state, state) {
                            cached_state
                        } else {
                            state_cache.get(neighbor_state).ok_or_else(|| {
                                format!("voxel collision neighbor state '{}' is missing from the region palette cache", neighbor_state.block_id)
                            })?
                        };
                        if collision_shape_covers_full_face(
                            &cached_neighbor.definition.capabilities.collision,
                            face.opposite(),
                        ) {
                            continue;
                        }
                    }
                    let (axis, plane, positive, u, v) = face_mask_address(position, face)?;
                    masks
                        .entry(chunk.chunk_coord)
                        .or_default()
                        .entry((axis, plane, positive))
                        .or_default()
                        .insert((u, v));
                }
            }
        }
    }

    let mut output = BTreeMap::new();
    for (chunk_coord, chunk_masks) in masks {
        let mut positions = Vec::<[f32; 3]>::new();
        let mut indices = Vec::<u32>::new();
        for ((axis, plane, positive), mut cells) in chunk_masks {
            while let Some(&(u0, v0)) = cells.iter().next() {
                let mut width = 1_i64;
                while cells.contains(&(u0 + width, v0)) {
                    width += 1;
                }

                let mut height = 1_i64;
                'extend_height: loop {
                    for du in 0..width {
                        if !cells.contains(&(u0 + du, v0 + height)) {
                            break 'extend_height;
                        }
                    }
                    height += 1;
                }

                for dv in 0..height {
                    for du in 0..width {
                        cells.remove(&(u0 + du, v0 + dv));
                    }
                }

                let quad = collision_quad(
                    axis,
                    plane,
                    positive,
                    u0,
                    v0,
                    width,
                    height,
                    terrain_origin_absolute,
                )?;
                let first = u32::try_from(positions.len()).map_err(|_| {
                    "voxel collision mesh exceeds 32-bit vertex indexing".to_owned()
                })?;
                positions.extend(quad);
                indices.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
            }
        }

        if positions.is_empty() {
            continue;
        }

        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
        mesh.insert_indices(Indices::U32(indices));
        output.insert(chunk_coord, mesh);
    }
    Ok(output)
}

/// Full-cube collision meshes paired with the exact source-chunk dependencies used to cull them.
pub(super) struct VoxelCollisionProducts {
    pub meshes: BTreeMap<[i64; 2], Mesh>,
    pub product_identities: BTreeMap<[i64; 2], VoxelChunkProductIdentity>,
}

/// Revision-aware collision builder for the same captured owner epoch used by the renderer.
pub(super) fn build_voxel_collision_products(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    terrain_origin_absolute: DVec3,
    target_chunk: Option<[i64; 2]>,
    owner_revision: &VoxelProductOwnerRevision,
) -> Result<VoxelCollisionProducts, String> {
    if target_chunk.is_some_and(|target| owner_revision.unloaded_chunk_coords.contains(&target)) {
        return Err(
            "requested full-collider source chunk is unloaded in the captured owner epoch"
                .to_owned(),
        );
    }
    validate_voxel_product_owner_revision(
        owner_revision,
        region,
        registry,
        terrain_origin_absolute,
    )?;
    let meshes = build_voxel_collision_meshes_internal(
        region,
        registry,
        terrain_origin_absolute,
        target_chunk,
        Some(owner_revision.unloaded_chunk_coords.as_ref()),
    )?;
    let product_identities =
        build_voxel_product_identities(region, target_chunk, Some(owner_revision))?;
    Ok(VoxelCollisionProducts {
        meshes,
        product_identities,
    })
}

fn validate_partial_collider_origin(position: BlockPosition, origin: DVec3) -> Result<(), String> {
    if !origin.is_finite() {
        return Err("partial voxel collision terrain origin must be finite".to_owned());
    }
    const MAX_EXACT_INTEGER_COORDINATE_I64: i64 = 1_i64 << 53;
    const MAX_EXACT_INTEGER_COORDINATE_F64: f64 = 9_007_199_254_740_992.0; // 2^53
    const MAX_FLOAT_UNIT_PRECISION_COORDINATE: f64 = 16_777_216.0; // 2^24
    for coordinate in [position.x, position.z] {
        if coordinate < -MAX_EXACT_INTEGER_COORDINATE_I64
            || coordinate > MAX_EXACT_INTEGER_COORDINATE_I64
        {
            return Err(
                "partial voxel collision absolute coordinates exceed exact f64 integer precision"
                    .to_owned(),
            );
        }
    }

    for (coordinate, axis_origin) in [
        (position.x as f64, origin.x),
        (f64::from(position.y), origin.y),
        (position.z as f64, origin.z),
    ] {
        if coordinate.abs() > MAX_EXACT_INTEGER_COORDINATE_F64 {
            return Err(
                "partial voxel collision absolute coordinates exceed exact f64 integer precision"
                    .to_owned(),
            );
        }
        let relative = coordinate - axis_origin;
        if !relative.is_finite()
            || relative.abs() > MAX_FLOAT_UNIT_PRECISION_COORDINATE
            || (relative as f32).is_infinite()
        {
            return Err("partial voxel collision vertices exceed finite, one-metre f32 precision in the terrain-local frame".to_owned());
        }
    }
    Ok(())
}

fn add_partial_collider_box_count(count: &mut usize, additional: usize) -> Result<(), String> {
    let next = count
        .checked_add(additional)
        .ok_or_else(|| "partial voxel collider box count overflows".to_owned())?;
    if next > MAX_PARTIAL_COLLIDER_BOXES_PER_SOURCE_CHUNK {
        return Err(format!(
            "partial voxel collider exceeds the {}-box per-source-chunk limit",
            MAX_PARTIAL_COLLIDER_BOXES_PER_SOURCE_CHUNK
        ));
    }
    *count = next;
    Ok(())
}

/// Whether this collision shape covers the complete opposing unit face.
/// A partial box may be less than one block deep while still covering an entire shared face.
fn collision_shape_covers_full_face(shape: &CollisionShape, face: BlockFace) -> bool {
    match shape {
        CollisionShape::None => false,
        CollisionShape::FullCube => true,
        CollisionShape::Boxes { boxes } => boxes.iter().any(|bounds| {
            let spans_unit_axis = |axis: usize| bounds.min[axis] == 0.0 && bounds.max[axis] == 1.0;
            match face {
                BlockFace::West => bounds.min[0] == 0.0 && spans_unit_axis(1) && spans_unit_axis(2),
                BlockFace::East => bounds.max[0] == 1.0 && spans_unit_axis(1) && spans_unit_axis(2),
                BlockFace::Down => bounds.min[1] == 0.0 && spans_unit_axis(0) && spans_unit_axis(2),
                BlockFace::Up => bounds.max[1] == 1.0 && spans_unit_axis(0) && spans_unit_axis(2),
                BlockFace::North => {
                    bounds.min[2] == 0.0 && spans_unit_axis(0) && spans_unit_axis(1)
                }
                BlockFace::South => {
                    bounds.max[2] == 1.0 && spans_unit_axis(0) && spans_unit_axis(1)
                }
            }
        }),
    }
}

/// Returns (axis, integer plane, positive normal, horizontal U, vertical/second V).
fn face_mask_address(
    position: BlockPosition,
    face: BlockFace,
) -> Result<(u8, i64, bool, i64, i64), String> {
    let address = match face {
        BlockFace::West => (0, position.x, false, position.z, i64::from(position.y)),
        BlockFace::East => (
            0,
            position
                .x
                .checked_add(1)
                .ok_or_else(|| "voxel collision east face overflows X".to_owned())?,
            true,
            position.z,
            i64::from(position.y),
        ),
        BlockFace::Down => (1, i64::from(position.y), false, position.x, position.z),
        BlockFace::Up => (
            1,
            i64::from(
                position
                    .y
                    .checked_add(1)
                    .ok_or_else(|| "voxel collision upper face overflows Y".to_owned())?,
            ),
            true,
            position.x,
            position.z,
        ),
        BlockFace::North => (2, position.z, false, position.x, i64::from(position.y)),
        BlockFace::South => (
            2,
            position
                .z
                .checked_add(1)
                .ok_or_else(|| "voxel collision south face overflows Z".to_owned())?,
            true,
            position.x,
            i64::from(position.y),
        ),
    };
    Ok(address)
}

#[allow(clippy::too_many_arguments)]
fn collision_quad(
    axis: u8,
    plane: i64,
    positive: bool,
    u0: i64,
    v0: i64,
    width: i64,
    height: i64,
    origin: DVec3,
) -> Result<[[f32; 3]; 4], String> {
    if !origin.is_finite() {
        return Err("voxel collision terrain origin must be finite".to_owned());
    }
    let u1 = u0
        .checked_add(width)
        .ok_or_else(|| "voxel collision quad U extent overflows".to_owned())?;
    let v1 = v0
        .checked_add(height)
        .ok_or_else(|| "voxel collision quad V extent overflows".to_owned())?;
    let raw_coordinates = match (axis, positive) {
        // X faces: U=Z, V=Y.
        (0, true) => [
            [plane, v0, u0],
            [plane, v1, u0],
            [plane, v1, u1],
            [plane, v0, u1],
        ],
        (0, false) => [
            [plane, v0, u0],
            [plane, v0, u1],
            [plane, v1, u1],
            [plane, v1, u0],
        ],
        // Y faces: U=X, V=Z.
        (1, true) => [
            [u0, plane, v0],
            [u0, plane, v1],
            [u1, plane, v1],
            [u1, plane, v0],
        ],
        (1, false) => [
            [u0, plane, v0],
            [u1, plane, v0],
            [u1, plane, v1],
            [u0, plane, v1],
        ],
        // Z faces: U=X, V=Y.
        (2, true) => [
            [u0, v0, plane],
            [u1, v0, plane],
            [u1, v1, plane],
            [u0, v1, plane],
        ],
        (2, false) => [
            [u0, v0, plane],
            [u0, v1, plane],
            [u1, v1, plane],
            [u1, v0, plane],
        ],
        _ => unreachable!("collision face axis is one of X, Y or Z"),
    };
    const MAX_EXACT_INTEGER_COORDINATE_I64: i64 = 1_i64 << 53;
    if raw_coordinates.iter().flatten().any(|coordinate| {
        *coordinate < -MAX_EXACT_INTEGER_COORDINATE_I64
            || *coordinate > MAX_EXACT_INTEGER_COORDINATE_I64
    }) {
        return Err(
            "voxel collision absolute coordinates exceed exact f64 integer precision".to_owned(),
        );
    }
    let coordinates = raw_coordinates.map(|point| point.map(|coordinate| coordinate as f64));
    const MAX_EXACT_INTEGER_COORDINATE: f64 = 9_007_199_254_740_992.0; // 2^53
    const MAX_FLOAT_UNIT_PRECISION_COORDINATE: f64 = 16_777_216.0; // 2^24
    let mut output = [[0.0; 3]; 4];
    for (index, point) in coordinates.into_iter().enumerate() {
        for axis in 0..3 {
            if point[axis].abs() > MAX_EXACT_INTEGER_COORDINATE {
                return Err(
                    "voxel collision absolute coordinates exceed exact f64 integer precision"
                        .to_owned(),
                );
            }
            let relative = point[axis] - origin.to_array()[axis];
            if !relative.is_finite()
                || relative.abs() > MAX_FLOAT_UNIT_PRECISION_COORDINATE
                || (relative as f32).is_infinite()
            {
                return Err("voxel collision vertices exceed finite, one-metre f32 precision in the terrain-local frame".to_owned());
            }
            output[index][axis] = relative as f32;
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use avian3d::prelude::Collider;
    use bevy::math::{Quat, Vec3};

    use super::*;
    use crate::voxel::{
        BlockCapabilities, BlockPosition, BlockStateDefinition, BlockStateKey, CollisionShape,
        DimensionBounds, NamespacedId, UnitBox, VoxelChunk,
    };

    fn partial_compound_region(
        include_overflow_box: bool,
    ) -> (VoxelChunkRegion, BlockStateRegistry) {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let full_cell = UnitBox::new([0.0; 3], [1.0; 3]).unwrap();
        let many_boxes = vec![full_cell; CollisionShape::MAX_BOXES_PER_BLOCK];
        let one_box = vec![full_cell];

        let mut registry = BlockStateRegistry::new();
        let mut many_capabilities = BlockCapabilities::full_cube();
        many_capabilities.collision = CollisionShape::Boxes { boxes: many_boxes };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:compound_128").unwrap(),
                properties: Default::default(),
                capabilities: many_capabilities,
            })
            .unwrap();

        let mut one_capabilities = BlockCapabilities::full_cube();
        one_capabilities.collision = CollisionShape::Boxes { boxes: one_box };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:compound_1").unwrap(),
                properties: Default::default(),
                capabilities: one_capabilities,
            })
            .unwrap();

        let many_state = BlockStateKey::simple("test:compound_128").unwrap();
        let one_state = BlockStateKey::simple("test:compound_1").unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();

        // Sixty-four distinct occupied cells in one source chunk contribute exactly
        // 64 * 128 = 8,192 real child cuboids to the production compound builder.
        for index in 0..64 {
            chunks[0]
                .set_block_state_registered(
                    BlockPosition {
                        x: (index % 16) as i64,
                        y: 0,
                        z: (index / 16) as i64,
                    },
                    many_state.clone(),
                    &registry,
                )
                .unwrap();
        }
        if include_overflow_box {
            chunks[0]
                .set_block_state_registered(
                    BlockPosition { x: 0, y: 0, z: 4 },
                    one_state,
                    &registry,
                )
                .unwrap();
        }

        (
            VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap(),
            registry,
        )
    }

    /// Mirrors the production order in terrain::build_voxel_region_output:
    /// first run the source-chunk collision preflight/builder, then materialize the
    /// registered partial child colliders, then combine them into one Avian compound
    /// collider per source chunk.
    fn build_production_partial_compounds(
        region: &VoxelChunkRegion,
        registry: &BlockStateRegistry,
    ) -> Result<BTreeMap<[i64; 2], (usize, Collider)>, String> {
        let _full_cube_meshes = build_voxel_collision_meshes(region, registry, DVec3::ZERO, None)?;
        let partial_shapes = super::super::voxel_mesh::build_voxel_partial_collision_shapes(
            region,
            registry,
            DVec3::ZERO,
            None,
        )?;
        Ok(partial_shapes
            .into_iter()
            .map(|(chunk_coord, children)| {
                let child_count = children.len();
                (chunk_coord, (child_count, Collider::compound(children)))
            })
            .collect())
    }

    fn region_with_collision_states(
        region_coord: [i64; 2],
        positioned_states: &[(BlockPosition, BlockStateKey)],
        registry: &BlockStateRegistry,
    ) -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| {
                    VoxelChunk::new([region_coord[0] * 8 + x, region_coord[1] * 8 + z], bounds)
                        .unwrap()
                })
            })
            .collect::<Vec<_>>();
        for (position, state) in positioned_states {
            let chunk_coord = [position.x.div_euclid(16), position.z.div_euclid(16)];
            let chunk = chunks
                .iter_mut()
                .find(|chunk| chunk.chunk_coord == chunk_coord)
                .expect("test position belongs to one of the fixture's 64 source chunks");
            chunk
                .set_block_state_registered(*position, state.clone(), registry)
                .unwrap();
        }

        VoxelChunkRegion::new(
            region_coord,
            [region_coord[0] * 8, region_coord[1] * 8],
            chunks,
        )
        .unwrap()
    }

    fn full_cube_region(
        region_coord: [i64; 2],
        positions: &[BlockPosition],
    ) -> (VoxelChunkRegion, BlockStateRegistry) {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        let positioned_states = positions
            .iter()
            .copied()
            .map(|position| (position, stone.clone()))
            .collect::<Vec<_>>();

        (
            region_with_collision_states(region_coord, &positioned_states, &registry),
            registry,
        )
    }

    fn adjacent_full_cube_region() -> (VoxelChunkRegion, BlockStateRegistry) {
        full_cube_region(
            [0, 0],
            &[
                BlockPosition { x: 15, y: 24, z: 8 },
                BlockPosition { x: 16, y: 24, z: 8 },
            ],
        )
    }

    #[test]
    fn production_partial_compound_builder_accepts_exactly_8192_children_per_source_chunk() {
        let (region, registry) = partial_compound_region(false);
        let compounds = build_production_partial_compounds(&region, &registry).unwrap();

        assert_eq!(compounds.len(), 1);
        let (child_count, collider) = &compounds[&[0, 0]];
        assert_eq!(*child_count, MAX_PARTIAL_COLLIDER_BOXES_PER_SOURCE_CHUNK);
        assert!(
            collider.intersects_ray(
                Vec3::ZERO,
                Quat::IDENTITY,
                Vec3::new(0.5, 2.0, 0.5),
                Vec3::NEG_Y,
                2.0,
            ),
            "the accepted 8,192-child compound must retain its real Avian box geometry"
        );
    }

    #[test]
    fn production_partial_compound_builder_rejects_8193_children_fail_closed() {
        let (region, registry) = partial_compound_region(true);
        let result = build_production_partial_compounds(&region, &registry);

        assert!(
            matches!(result, Err(error) if error.contains("8,192") || error.contains("8192")),
            "8,193 children in one source chunk must fail at the production preflight boundary"
        );
    }

    #[test]
    fn face_mask_addresses_use_exact_planes_at_negative_coordinates() {
        let position = BlockPosition {
            x: -17,
            y: -4,
            z: -33,
        };
        assert_eq!(
            face_mask_address(position, BlockFace::West).unwrap(),
            (0, -17, false, -33, -4)
        );
        assert_eq!(
            face_mask_address(position, BlockFace::East).unwrap(),
            (0, -16, true, -33, -4)
        );
        assert_eq!(
            face_mask_address(position, BlockFace::Down).unwrap(),
            (1, -4, false, -17, -33)
        );
        assert_eq!(
            face_mask_address(position, BlockFace::Up).unwrap(),
            (1, -3, true, -17, -33)
        );
        assert_eq!(
            face_mask_address(position, BlockFace::North).unwrap(),
            (2, -33, false, -17, -4)
        );
        assert_eq!(
            face_mask_address(position, BlockFace::South).unwrap(),
            (2, -32, true, -17, -4)
        );
    }

    #[test]
    fn partial_collider_origins_reject_non_finite_and_low_precision_frames() {
        let negative = BlockPosition {
            x: -17,
            y: -4,
            z: -33,
        };
        assert!(validate_partial_collider_origin(negative, DVec3::new(-17.0, -4.0, -33.0)).is_ok());
        assert!(validate_partial_collider_origin(negative, DVec3::splat(f64::INFINITY)).is_err());
        assert!(
            validate_partial_collider_origin(
                BlockPosition {
                    x: 20_000_000,
                    y: 0,
                    z: 0
                },
                DVec3::ZERO
            )
            .is_err()
        );
        assert!(
            validate_partial_collider_origin(
                BlockPosition {
                    x: 1_i64 << 54,
                    y: 0,
                    z: 0
                },
                DVec3::ZERO
            )
            .is_err()
        );
    }

    #[test]
    fn partial_collider_origins_reject_raw_horizontal_coordinates_outside_f64_range() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;
        let cases = [
            (
                BlockPosition {
                    x: MAX_EXACT_INTEGER_COORDINATE + 1,
                    y: 0,
                    z: 0,
                },
                DVec3::new(MAX_EXACT_INTEGER_COORDINATE as f64, 0.0, 0.0),
            ),
            (
                BlockPosition {
                    x: -MAX_EXACT_INTEGER_COORDINATE - 1,
                    y: 0,
                    z: 0,
                },
                DVec3::new(-(MAX_EXACT_INTEGER_COORDINATE as f64), 0.0, 0.0),
            ),
            (
                BlockPosition {
                    x: 0,
                    y: 0,
                    z: MAX_EXACT_INTEGER_COORDINATE + 1,
                },
                DVec3::new(0.0, 0.0, MAX_EXACT_INTEGER_COORDINATE as f64),
            ),
            (
                BlockPosition {
                    x: 0,
                    y: 0,
                    z: -MAX_EXACT_INTEGER_COORDINATE - 1,
                },
                DVec3::new(0.0, 0.0, -(MAX_EXACT_INTEGER_COORDINATE as f64)),
            ),
        ];

        for (position, origin) in cases {
            assert!(
                validate_partial_collider_origin(position, origin).is_err(),
                "unrepresentable horizontal block origin must fail closed: {position:?}"
            );
        }
    }

    #[test]
    fn face_mask_addresses_reject_coordinate_overflow() {
        assert!(
            face_mask_address(
                BlockPosition {
                    x: i64::MAX,
                    y: 0,
                    z: 0
                },
                BlockFace::East
            )
            .is_err()
        );
        assert!(
            face_mask_address(
                BlockPosition {
                    x: 0,
                    y: i32::MAX,
                    z: 0
                },
                BlockFace::Up
            )
            .is_err()
        );
        assert!(
            face_mask_address(
                BlockPosition {
                    x: 0,
                    y: 0,
                    z: i64::MAX
                },
                BlockFace::South
            )
            .is_err()
        );
    }

    #[test]
    fn collision_quad_keeps_negative_local_coordinates_and_rejects_unrepresentable_frames() {
        let quad =
            collision_quad(0, -17, false, -33, -4, 1, 1, DVec3::new(-17.0, -4.0, -33.0)).unwrap();
        assert_eq!(
            quad,
            [
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
                [0.0, 1.0, 0.0]
            ]
        );
        assert!(collision_quad(0, 1, true, 0, 0, 1, 1, DVec3::splat(f64::NAN)).is_err());
        assert!(collision_quad(0, 1_i64 << 54, true, 0, 0, 1, 1, DVec3::ZERO).is_err());
        assert!(
            collision_quad(0, 1, true, 0, 0, 1, 1, DVec3::new(-20_000_000.0, 0.0, 0.0)).is_err()
        );
    }

    #[test]
    fn collision_quad_rejects_unrepresentable_raw_planes_and_extents() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;

        assert!(
            collision_quad(
                0,
                MAX_EXACT_INTEGER_COORDINATE + 1,
                true,
                0,
                0,
                1,
                1,
                DVec3::new(MAX_EXACT_INTEGER_COORDINATE as f64, 0.0, 0.0),
            )
            .is_err(),
            "an unrepresentable face plane must be rejected before conversion"
        );
        assert!(
            collision_quad(
                0,
                0,
                true,
                MAX_EXACT_INTEGER_COORDINATE,
                0,
                1,
                1,
                DVec3::new(0.0, 0.0, MAX_EXACT_INTEGER_COORDINATE as f64),
            )
            .is_err(),
            "an unrepresentable U endpoint must be rejected before conversion"
        );
        assert!(
            collision_quad(
                0,
                0,
                true,
                0,
                -MAX_EXACT_INTEGER_COORDINATE - 1,
                1,
                1,
                DVec3::new(0.0, -(MAX_EXACT_INTEGER_COORDINATE as f64), 0.0),
            )
            .is_err(),
            "an unrepresentable negative V endpoint must be rejected before conversion"
        );
    }

    #[test]
    fn collision_quad_winding_and_plane_placement_cover_all_six_block_faces() {
        let position = BlockPosition { x: 3, y: 5, z: 7 };
        let origin = DVec3::new(3.0, 5.0, 7.0);
        let cases = [
            (
                BlockFace::West,
                [
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.0, 1.0, 1.0],
                    [0.0, 1.0, 0.0],
                ],
                Vec3::new(-1.0, 0.0, 0.0),
            ),
            (
                BlockFace::East,
                [
                    [1.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 1.0, 1.0],
                    [1.0, 0.0, 1.0],
                ],
                Vec3::X,
            ),
            (
                BlockFace::Down,
                [
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [1.0, 0.0, 1.0],
                    [0.0, 0.0, 1.0],
                ],
                Vec3::NEG_Y,
            ),
            (
                BlockFace::Up,
                [
                    [0.0, 1.0, 0.0],
                    [0.0, 1.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [1.0, 1.0, 0.0],
                ],
                Vec3::Y,
            ),
            (
                BlockFace::North,
                [
                    [0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 0.0, 0.0],
                ],
                Vec3::new(0.0, 0.0, -1.0),
            ),
            (
                BlockFace::South,
                [
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [0.0, 1.0, 1.0],
                ],
                Vec3::Z,
            ),
        ];

        for (face, expected_quad, expected_normal) in cases {
            let (axis, plane, positive, u, v) = face_mask_address(position, face).unwrap();
            let quad = collision_quad(axis, plane, positive, u, v, 1, 1, origin).unwrap();
            assert_eq!(quad, expected_quad, "{face:?} face corners and plane");
            let first = Vec3::from_array(quad[0]);
            let normal =
                (Vec3::from_array(quad[1]) - first).cross(Vec3::from_array(quad[2]) - first);
            assert_eq!(normal, expected_normal, "{face:?} outward winding");
        }
    }

    #[test]
    fn collision_mesh_culls_faces_covered_by_partial_unit_boxes_in_all_six_directions() {
        let block = BlockPosition { x: 8, y: 24, z: 8 };

        for face in BlockFace::ALL {
            let (neighbor, bounds) = match face {
                BlockFace::West => (
                    BlockPosition { x: 7, ..block },
                    UnitBox::new([0.5, 0.0, 0.0], [1.0, 1.0, 1.0]).unwrap(),
                ),
                BlockFace::East => (
                    BlockPosition { x: 9, ..block },
                    UnitBox::new([0.0, 0.0, 0.0], [0.5, 1.0, 1.0]).unwrap(),
                ),
                BlockFace::Down => (
                    BlockPosition { y: 23, ..block },
                    UnitBox::new([0.0, 0.5, 0.0], [1.0, 1.0, 1.0]).unwrap(),
                ),
                BlockFace::Up => (
                    BlockPosition { y: 25, ..block },
                    UnitBox::new([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]).unwrap(),
                ),
                BlockFace::North => (
                    BlockPosition { z: 7, ..block },
                    UnitBox::new([0.0, 0.0, 0.5], [1.0, 1.0, 1.0]).unwrap(),
                ),
                BlockFace::South => (
                    BlockPosition { z: 9, ..block },
                    UnitBox::new([0.0, 0.0, 0.0], [1.0, 1.0, 0.5]).unwrap(),
                ),
            };

            let mut registry = BlockStateRegistry::new();
            registry
                .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
                .unwrap();
            let mut partial_capabilities = BlockCapabilities::full_cube();
            partial_capabilities.collision = CollisionShape::Boxes {
                boxes: vec![bounds],
            };
            registry
                .register(BlockStateDefinition {
                    block_id: NamespacedId::parse("test:partial_face_occluder").unwrap(),
                    properties: Default::default(),
                    capabilities: partial_capabilities,
                })
                .unwrap();

            let stone = BlockStateKey::simple("minecraft:stone").unwrap();
            let partial = BlockStateKey::simple("test:partial_face_occluder").unwrap();
            let region = region_with_collision_states(
                [0, 0],
                &[(block, stone), (neighbor, partial)],
                &registry,
            );
            let meshes =
                build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, None).unwrap();

            assert_eq!(meshes.len(), 1);
            assert_eq!(
                meshes[&[0, 0]].count_vertices(),
                20,
                "{face:?} must be hidden when a neighbouring partial box covers its complete face"
            );
        }
    }

    #[test]
    fn collision_mesh_keeps_exposed_face_when_partial_neighbor_covers_only_a_subrectangle() {
        let block = BlockPosition { x: 8, y: 24, z: 8 };
        let neighbor = BlockPosition { x: 9, y: 24, z: 8 };
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let mut partial_capabilities = BlockCapabilities::full_cube();
        partial_capabilities.collision = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.0, 0.25, 0.25], [0.5, 0.75, 0.75]).unwrap()],
        };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:partial_face_occluder").unwrap(),
                properties: Default::default(),
                capabilities: partial_capabilities,
            })
            .unwrap();

        let region = region_with_collision_states(
            [0, 0],
            &[
                (block, BlockStateKey::simple("minecraft:stone").unwrap()),
                (
                    neighbor,
                    BlockStateKey::simple("test:partial_face_occluder").unwrap(),
                ),
            ],
            &registry,
        );
        let meshes = build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, None).unwrap();

        assert_eq!(meshes.len(), 1);
        assert_eq!(
            meshes[&[0, 0]].count_vertices(),
            24,
            "a partial opposing face must not erase the neighbouring cube's exposed remainder"
        );
    }

    #[test]
    fn collision_mesh_culls_shared_faces_for_all_six_neighbor_directions() {
        let block = BlockPosition { x: 8, y: 24, z: 8 };

        for face in BlockFace::ALL {
            let neighbor = match face {
                BlockFace::West => BlockPosition { x: 7, ..block },
                BlockFace::East => BlockPosition { x: 9, ..block },
                BlockFace::Down => BlockPosition { y: 23, ..block },
                BlockFace::Up => BlockPosition { y: 25, ..block },
                BlockFace::North => BlockPosition { z: 7, ..block },
                BlockFace::South => BlockPosition { z: 9, ..block },
            };
            let (region, registry) = full_cube_region([0, 0], &[block, neighbor]);
            let meshes =
                build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, None).unwrap();

            assert_eq!(meshes.len(), 1);
            assert_eq!(
                meshes[&[0, 0]].count_vertices(),
                24,
                "{face:?} adjacency must remove both shared faces and retain the exposed shell"
            );
        }
    }

    #[test]
    fn collision_mesh_keeps_all_six_faces_at_an_isolated_exposed_boundary() {
        let (region, registry) = full_cube_region([0, 0], &[BlockPosition { x: 8, y: 24, z: 8 }]);
        let meshes = build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, None).unwrap();

        assert_eq!(meshes.len(), 1);
        assert_eq!(
            meshes[&[0, 0]].count_vertices(),
            24,
            "an isolated full cube must keep all six exposed collision faces"
        );
    }

    #[test]
    fn collision_mesh_culls_both_sides_of_positive_and_negative_chunk_seams() {
        let cases = [
            (
                [0, 0],
                BlockPosition { x: 15, y: 24, z: 8 },
                BlockPosition { x: 16, y: 24, z: 8 },
            ),
            (
                [-1, 0],
                BlockPosition {
                    x: -17,
                    y: 24,
                    z: 8,
                },
                BlockPosition {
                    x: -16,
                    y: 24,
                    z: 8,
                },
            ),
            (
                [0, 0],
                BlockPosition { x: 8, y: 24, z: 15 },
                BlockPosition { x: 8, y: 24, z: 16 },
            ),
            (
                [0, -1],
                BlockPosition {
                    x: 8,
                    y: 24,
                    z: -17,
                },
                BlockPosition {
                    x: 8,
                    y: 24,
                    z: -16,
                },
            ),
        ];

        for (region_coord, first, second) in cases {
            let (region, registry) = full_cube_region(region_coord, &[first, second]);
            let meshes =
                build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, None).unwrap();
            let first_chunk = [first.x.div_euclid(16), first.z.div_euclid(16)];
            let second_chunk = [second.x.div_euclid(16), second.z.div_euclid(16)];

            assert_eq!(meshes.len(), 2, "both seam-owner chunks must emit geometry");
            assert_eq!(
                meshes[&first_chunk].count_vertices(),
                20,
                "first cube at {first:?} must omit only its shared face"
            );
            assert_eq!(
                meshes[&second_chunk].count_vertices(),
                20,
                "second cube at {second:?} must omit only its shared face"
            );
        }
    }

    #[test]
    fn collision_meshes_are_partitioned_by_owner_chunk_and_keep_boundary_occlusion() {
        let (region, registry) = adjacent_full_cube_region();

        let all = build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, None).unwrap();
        assert_eq!(all.len(), 2);
        for (chunk_coord, mesh) in &all {
            assert!([[0, 0], [1, 0]].contains(chunk_coord));
            assert_eq!(mesh.count_vertices(), 20);
        }

        let first =
            build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, Some([0, 0])).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[&[0, 0]].count_vertices(), 20);

        let empty =
            build_voxel_collision_meshes(&region, &registry, DVec3::ZERO, Some([3, 3])).unwrap();
        assert!(empty.is_empty());
    }
}
