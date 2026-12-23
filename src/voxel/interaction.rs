//! Player interaction targeting and the request contract shared with the voxel owner.
//!
//! A successful raycast returns a [BlockRayHit] snapshot token. Production break/place callers
//! submit that exact token to VoxelWorldOwner::break_target_with_ledger or
//! VoxelWorldOwner::place_target_with_ledger; they must not reconstruct it from coordinates.
//! The owner revalidates world/owner/chunk revisions and canonical state under its write lock.
//! Place additionally submits the selected canonical [BlockStateKey] and a short, pure player
//! collision-volume guard. Success is the returned VoxelEditCommitResult, not the ray hit or a
//! locally predicted edit. That result carries the committed epoch, canonical before/after states,
//! edited absolute XYZ, source chunk and chunk revision, owner/event/feed sequences, and ledger
//! revision. The breakable/placeable fields on a hit are display/input snapshots, never
//! authorization; the owner's current registered capabilities are authoritative.

use super::{
    BlockCapabilities, BlockFace, BlockPosition, BlockStateKey, CollisionShape, SelectionShape,
    UnitBox, VoxelWorldEpoch, block_chunk_address,
};

const RAY_EPSILON: f64 = 1.0e-9;
const FULL_BLOCK_SELECTION: UnitBox = UnitBox {
    min: [0.0, 0.0, 0.0],
    max: [1.0, 1.0, 1.0],
};

/// A normalized world-space ray through the one-metre block grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockRay {
    origin: [f64; 3],
    direction: [f64; 3],
    max_distance: f64,
}

impl BlockRay {
    pub fn new(
        origin: [f64; 3],
        direction: [f64; 3],
        max_distance: f64,
    ) -> Result<Self, BlockRaycastError> {
        if origin.iter().any(|component| !component.is_finite()) {
            return Err(BlockRaycastError::NonFiniteOrigin);
        }
        if direction.iter().any(|component| !component.is_finite()) {
            return Err(BlockRaycastError::NonFiniteDirection);
        }
        if !max_distance.is_finite() || max_distance <= 0.0 {
            return Err(BlockRaycastError::InvalidMaximumDistance);
        }

        // Scale before squaring to avoid intermediate overflow or underflow.
        let max_component = direction
            .iter()
            .map(|component| component.abs())
            .fold(0.0_f64, f64::max);
        if max_component == 0.0 {
            return Err(BlockRaycastError::ZeroDirection);
        }
        let scaled = direction.map(|component| component / max_component);
        let scaled_length = scaled.iter().map(|value| value * value).sum::<f64>().sqrt();
        if !scaled_length.is_finite() || scaled_length == 0.0 {
            return Err(BlockRaycastError::ZeroDirection);
        }
        let direction = scaled.map(|component| component / scaled_length);

        Ok(Self {
            origin,
            direction,
            max_distance,
        })
    }

    pub fn origin(&self) -> [f64; 3] {
        self.origin
    }

    pub fn direction(&self) -> [f64; 3] {
        self.direction
    }

    pub fn max_distance(&self) -> f64 {
        self.max_distance
    }
}

/// Version-stamped interaction request token produced from one immutable owner epoch.
///
/// Preserve this snapshot when submitting a break/place request. The owner must revalidate its
/// world, epoch, chunk and state fields; the copied permission flags are not an authorization.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockRayHit {
    pub world_id: String,
    pub world_revision: u64,
    pub owner_epoch_sequence: u64,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
    pub position: BlockPosition,
    pub state: BlockStateKey,
    /// None means the ray began inside the selection volume or entered at an edge/corner.
    /// Such a hit can be highlighted, but cannot provide an unambiguous placement face.
    pub face: Option<BlockFace>,
    pub distance: f64,
    pub point: [f64; 3],
    pub breakable: bool,
    pub placeable: bool,
}

impl BlockRayHit {
    /// Returns the adjacent block cell on the outside of the hit face.
    pub fn placement_position(&self) -> Option<BlockPosition> {
        let mut position = self.position;
        match self.face? {
            BlockFace::Down => position.y = position.y.checked_sub(1)?,
            BlockFace::Up => position.y = position.y.checked_add(1)?,
            BlockFace::North => position.z = position.z.checked_sub(1)?,
            BlockFace::South => position.z = position.z.checked_add(1)?,
            BlockFace::West => position.x = position.x.checked_sub(1)?,
            BlockFace::East => position.x = position.x.checked_add(1)?,
        }
        Some(position)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockRayUnavailableReason {
    OutsidePublishedRegion,
    ChunkUnloaded,
}

/// A ray never treats an absent/unloaded source chunk as empty air.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockRaycastResult {
    Hit(BlockRayHit),
    Miss,
    Unavailable {
        position: BlockPosition,
        source_chunk_coord: [i64; 2],
        reason: BlockRayUnavailableReason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockRaycastError {
    NonFiniteOrigin,
    NonFiniteDirection,
    ZeroDirection,
    InvalidMaximumDistance,
    ZeroStepLimit,
    CoordinateOutOfRange,
    CoordinateOverflow,
    InvalidWorldState {
        position: BlockPosition,
        message: String,
    },
    StepLimitExceeded {
        max_steps: usize,
    },
}

impl std::fmt::Display for BlockRaycastError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFiniteOrigin => write!(formatter, "block ray origin must be finite"),
            Self::NonFiniteDirection => write!(formatter, "block ray direction must be finite"),
            Self::ZeroDirection => write!(formatter, "block ray direction must be non-zero"),
            Self::InvalidMaximumDistance => {
                write!(
                    formatter,
                    "block ray maximum distance must be positive and finite"
                )
            }
            Self::ZeroStepLimit => write!(formatter, "block ray step limit must be positive"),
            Self::CoordinateOutOfRange => {
                write!(
                    formatter,
                    "block ray origin is outside representable block coordinates"
                )
            }
            Self::CoordinateOverflow => {
                write!(
                    formatter,
                    "block ray crossed a representable coordinate boundary"
                )
            }
            Self::InvalidWorldState { position, message } => {
                write!(formatter, "invalid block state at {position:?}: {message}")
            }
            Self::StepLimitExceeded { max_steps } => write!(
                formatter,
                "block ray exceeded its bounded traversal limit of {max_steps} cells"
            ),
        }
    }
}

impl std::error::Error for BlockRaycastError {}

#[derive(Clone, Copy)]
struct AxisTraversal {
    cell: i64,
    step: i64,
    next_boundary_distance: f64,
    distance_per_cell: f64,
}

#[derive(Clone, Copy)]
struct BoxIntersection {
    distance: f64,
    face: Option<BlockFace>,
}

fn axis_traversal(
    origin: f64,
    direction: f64,
) -> Result<AxisTraversal, BlockRaycastError> {
    let floor = origin.floor();
    if floor < i64::MIN as f64 || floor >= i64::MAX as f64 {
        return Err(BlockRaycastError::CoordinateOutOfRange);
    }
    let mut cell = floor as i64;
    let step = if direction > 0.0 {
        1
    } else if direction < 0.0 {
        -1
    } else {
        0
    };

    if step < 0 && origin == floor {
        cell = cell
            .checked_sub(1)
            .ok_or(BlockRaycastError::CoordinateOverflow)?;
    }
    const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;
    let next_cell = cell
        .checked_add(1)
        .ok_or(BlockRaycastError::CoordinateOutOfRange)?;
    if cell < -MAX_EXACT_INTEGER_COORDINATE || next_cell > MAX_EXACT_INTEGER_COORDINATE {
        return Err(BlockRaycastError::CoordinateOutOfRange);
    }

    if step == 0 {
        return Ok(AxisTraversal {
            cell,
            step,
            next_boundary_distance: f64::INFINITY,
            distance_per_cell: f64::INFINITY,
        });
    }

    let boundary = if step > 0 {
        cell.checked_add(1)
            .ok_or(BlockRaycastError::CoordinateOverflow)?
    } else {
        cell
    };
    let next_boundary_distance = ((boundary as f64) - origin) / direction;
    Ok(AxisTraversal {
        cell,
        step,
        next_boundary_distance: next_boundary_distance.max(0.0),
        distance_per_cell: direction.abs().recip(),
    })
}

/// Traverses one pinned immutable voxel epoch using 3D DDA and registered selection shapes.
///
/// max_steps is an independent work bound. Callers should choose it from the interaction
/// distance and expected ray direction. A missing region or unloaded source chunk returns
/// Unavailable rather than allowing the ray to pass through unknown world state.
pub fn raycast_blocks(
    epoch: &VoxelWorldEpoch,
    ray: BlockRay,
    max_steps: usize,
) -> Result<BlockRaycastResult, BlockRaycastError> {
    if max_steps == 0 {
        return Err(BlockRaycastError::ZeroStepLimit);
    }

    let mut x = axis_traversal(ray.origin[0], ray.direction[0])?;
    let mut y = axis_traversal(ray.origin[1], ray.direction[1])?;
    let mut z = axis_traversal(ray.origin[2], ray.direction[2])?;
    let mut cell_y = i32::try_from(y.cell).map_err(|_| BlockRaycastError::CoordinateOutOfRange)?;
    let mut cell_entry_distance = 0.0;

    for _ in 0..max_steps {
        if cell_entry_distance > ray.max_distance + RAY_EPSILON {
            return Ok(BlockRaycastResult::Miss);
        }

        let position = BlockPosition {
            x: x.cell,
            y: cell_y,
            z: z.cell,
        };
        let address = block_chunk_address(position.x, position.z);
        let source_chunk_coord = [address.chunk_x, address.chunk_z];
        if !epoch.region().contains_source_chunk(source_chunk_coord) {
            return Ok(BlockRaycastResult::Unavailable {
                position,
                source_chunk_coord,
                reason: BlockRayUnavailableReason::OutsidePublishedRegion,
            });
        }
        if !epoch.is_chunk_loaded(source_chunk_coord) {
            return Ok(BlockRaycastResult::Unavailable {
                position,
                source_chunk_coord,
                reason: BlockRayUnavailableReason::ChunkUnloaded,
            });
        }

        let state = epoch
            .region()
            .get_block_state(position)
            .map_err(|error| BlockRaycastError::InvalidWorldState {
                position,
                message: error.to_string(),
            })?
            .unwrap_or_else(BlockStateKey::air);
        let state = epoch
            .registry()
            .canonicalize(&state)
            .map_err(|message| BlockRaycastError::InvalidWorldState { position, message })?;

        let cell_exit_distance = x
            .next_boundary_distance
            .min(y.next_boundary_distance)
            .min(z.next_boundary_distance);

        if !state.is_air() {
            let definition = epoch
                .registry()
                .definition(&state.block_id)
                .expect("canonicalized voxel state must have a registry definition");
            let selection_intersection = nearest_selection_intersection(
                &ray,
                position,
                &definition.capabilities,
                cell_entry_distance,
                cell_exit_distance,
            )
            .map_err(|message| BlockRaycastError::InvalidWorldState { position, message })?;
            if let Some(intersection) = selection_intersection {
                if intersection.distance <= ray.max_distance + RAY_EPSILON {
                    let distance = intersection.distance.clamp(0.0, ray.max_distance);
                    let chunk_revision = epoch
                        .region()
                        .source_chunk(source_chunk_coord)
                        .expect("published owned chunk must exist")
                        .chunk_revision();
                    return Ok(BlockRaycastResult::Hit(BlockRayHit {
                        world_id: epoch.world_id().to_owned(),
                        world_revision: epoch.world_revision(),
                        owner_epoch_sequence: epoch.owner_epoch_sequence(),
                        source_chunk_coord,
                        chunk_revision,
                        position,
                        state,
                        face: intersection.face,
                        distance,
                        point: [
                            ray.origin[0] + ray.direction[0] * distance,
                            ray.origin[1] + ray.direction[1] * distance,
                            ray.origin[2] + ray.direction[2] * distance,
                        ],
                        breakable: definition.capabilities.interactions.breakable,
                        placeable: definition.capabilities.interactions.placeable,
                    }));
                }
            }
        }

        let next_distance = cell_exit_distance;
        if !next_distance.is_finite() || next_distance > ray.max_distance + RAY_EPSILON {
            return Ok(BlockRaycastResult::Miss);
        }

        let tolerance = RAY_EPSILON * next_distance.abs().max(1.0);
        if (x.next_boundary_distance - next_distance).abs() <= tolerance {
            x.cell = x
                .cell
                .checked_add(x.step)
                .ok_or(BlockRaycastError::CoordinateOverflow)?;
            x.next_boundary_distance += x.distance_per_cell;
        }
        if (y.next_boundary_distance - next_distance).abs() <= tolerance {
            let next_y = i64::from(cell_y)
                .checked_add(y.step)
                .ok_or(BlockRaycastError::CoordinateOverflow)?;
            cell_y = i32::try_from(next_y).map_err(|_| BlockRaycastError::CoordinateOverflow)?;
            y.next_boundary_distance += y.distance_per_cell;
        }
        if (z.next_boundary_distance - next_distance).abs() <= tolerance {
            z.cell = z
                .cell
                .checked_add(z.step)
                .ok_or(BlockRaycastError::CoordinateOverflow)?;
            z.next_boundary_distance += z.distance_per_cell;
        }
        cell_entry_distance = next_distance;
    }

    Err(BlockRaycastError::StepLimitExceeded { max_steps })
}

fn nearest_selection_intersection(
    ray: &BlockRay,
    position: BlockPosition,
    capabilities: &BlockCapabilities,
    cell_entry_distance: f64,
    cell_exit_distance: f64,
) -> Result<Option<BoxIntersection>, String> {
    let position_offset = capabilities.position_offset.resolve(position)?;
    let mut nearest = None;
    let mut consider = |shape: &UnitBox| {
        let Some(intersection) =
            intersect_unit_box_with_offset(ray, position, shape, position_offset)
        else {
            return;
        };
        if intersection.distance + RAY_EPSILON < cell_entry_distance
            || intersection.distance > cell_exit_distance + RAY_EPSILON
        {
            return;
        }
        match nearest {
            None => nearest = Some(intersection),
            Some(current) if intersection.distance + RAY_EPSILON < current.distance => {
                nearest = Some(intersection);
            }
            Some(current) if current.distance + RAY_EPSILON < intersection.distance => {}
            Some(current) => {
                // Several registered boxes can meet at the same nearest point. Preserve a
                // placement face only when every nearest box reports the same face.
                let face = (current.face == intersection.face)
                    .then_some(current.face)
                    .flatten();
                nearest = Some(BoxIntersection {
                    distance: current.distance.min(intersection.distance),
                    face,
                });
            }
        }
    };

    match &capabilities.selection {
        SelectionShape::None => {}
        SelectionShape::FullCube => consider(&FULL_BLOCK_SELECTION),
        SelectionShape::Boxes { boxes } => {
            for shape in boxes {
                consider(shape);
            }
        }
        SelectionShape::SameAsCollision => match &capabilities.collision {
            CollisionShape::None => {}
            CollisionShape::FullCube => consider(&FULL_BLOCK_SELECTION),
            CollisionShape::Boxes { boxes } => {
                for shape in boxes {
                    consider(shape);
                }
            }
        },
    }
    Ok(nearest)
}

fn intersect_unit_box(
    ray: &BlockRay,
    position: BlockPosition,
    shape: &UnitBox,
) -> Option<BoxIntersection> {
    intersect_unit_box_with_offset(ray, position, shape, [0.0, 0.0])
}

fn exact_unit_box_axis_bounds(
    position: i64,
    local_min: f32,
    local_max: f32,
    position_offset: f64,
) -> Option<(f64, f64)> {
    const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;

    let next = position.checked_add(1)?;
    if position < -MAX_EXACT_INTEGER_COORDINATE
        || position > MAX_EXACT_INTEGER_COORDINATE
        || next < -MAX_EXACT_INTEGER_COORDINATE
        || next > MAX_EXACT_INTEGER_COORDINATE
    {
        return None;
    }

    let integer_origin = position as f64;
    let local_min = f64::from(local_min);
    let local_max = f64::from(local_max);
    let origin = integer_origin + position_offset;
    let minimum = origin + local_min;
    let maximum = origin + local_max;
    if !integer_origin.is_finite()
        || !position_offset.is_finite()
        || !origin.is_finite()
        || !local_min.is_finite()
        || !local_max.is_finite()
        || !minimum.is_finite()
        || !maximum.is_finite()
        || local_min < 0.0
        || local_max > 1.0
        || minimum >= maximum
        || origin - integer_origin != position_offset
        || minimum - origin != local_min
        || maximum - origin != local_max
    {
        return None;
    }

    Some((minimum, maximum))
}

fn intersect_unit_box(
    ray: &BlockRay,
    position: BlockPosition,
    shape: &UnitBox,
) -> Option<BoxIntersection> {
    intersect_unit_box_with_offset(ray, position, shape, [0.0, 0.0])
}

fn intersect_unit_box_with_offset(
    ray: &BlockRay,
    position: BlockPosition,
    shape: &UnitBox,
    position_offset: [f32; 2],
) -> Option<BoxIntersection> {
    let bounds = [
        exact_unit_box_axis_bounds(
            position.x,
            shape.min[0],
            shape.max[0],
            f64::from(position_offset[0]),
        )?,
        exact_unit_box_axis_bounds(
            i64::from(position.y),
            shape.min[1],
            shape.max[1],
            0.0,
        )?,
        exact_unit_box_axis_bounds(
            position.z,
            shape.min[2],
            shape.max[2],
            f64::from(position_offset[1]),
        )?,
    ];
    let minimum = bounds.map(|(minimum, _)| minimum);
    let maximum = bounds.map(|(_, maximum)| maximum);

    let mut entry_distance = f64::NEG_INFINITY;
    let mut exit_distance = f64::INFINITY;
    let mut entry_face = None;
    let mut ambiguous_entry = false;

    for axis in 0..3 {
        let origin = ray.origin[axis];
        let direction = ray.direction[axis];
        if direction.abs() <= f64::EPSILON {
            if origin < minimum[axis] - RAY_EPSILON || origin > maximum[axis] + RAY_EPSILON {
                return None;
            }
            continue;
        }

        let minimum_distance = (minimum[axis] - origin) / direction;
        let maximum_distance = (maximum[axis] - origin) / direction;
        let (near_distance, far_distance, near_face) = if minimum_distance <= maximum_distance {
            (
                minimum_distance,
                maximum_distance,
                match axis {
                    0 => BlockFace::West,
                    1 => BlockFace::Down,
                    _ => BlockFace::North,
                },
            )
        } else {
            (
                maximum_distance,
                minimum_distance,
                match axis {
                    0 => BlockFace::East,
                    1 => BlockFace::Up,
                    _ => BlockFace::South,
                },
            )
        };

        if near_distance > entry_distance + RAY_EPSILON {
            entry_distance = near_distance;
            entry_face = Some(near_face);
            ambiguous_entry = false;
        } else if (near_distance - entry_distance).abs() <= RAY_EPSILON {
            ambiguous_entry = true;
        }
        exit_distance = exit_distance.min(far_distance);
        if entry_distance > exit_distance + RAY_EPSILON {
            return None;
        }
    }

    if exit_distance < 0.0 {
        return None;
    }
    let distance = entry_distance.max(0.0);
    Some(BoxIntersection {
        distance,
        face: (entry_distance >= 0.0 && !ambiguous_entry)
            .then_some(entry_face)
            .flatten(),
    })
}
#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        BlockRay, BlockRayHit, BlockRayUnavailableReason, BlockRaycastError, BlockRaycastResult,
        FULL_BLOCK_SELECTION, axis_traversal, intersect_unit_box, raycast_blocks,
    };
    use crate::voxel::{
        BlockCapabilities, BlockInteractions, BlockPosition, BlockStateDefinition, BlockStateKey,
        BlockStateRegistry, CollisionShapeTable, DimensionBounds, FluidCollisionPolicy, FluidKind,
        FluidProperties, ModelGeometry, NamespacedId, RenderClass, SelectionShape, UnitBox,
        VoxelChunk, VoxelChunkRegion, VoxelWorldOwner,
    };

    fn full_cube_definition(id: &str) -> BlockStateDefinition {
        BlockStateDefinition::full_cube(id).unwrap()
    }

    fn test_owner(
        terrain_coord: [i64; 2],
        registry: BlockStateRegistry,
        placements: &[(BlockPosition, &str)],
    ) -> VoxelWorldOwner {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let origin = [terrain_coord[0] * 8, terrain_coord[1] * 8];
        let mut chunks = (0..8)
            .flat_map(|z| {
                (0..8)
                    .map(move |x| VoxelChunk::new([origin[0] + x, origin[1] + z], bounds).unwrap())
            })
            .collect::<Vec<_>>();

        for (position, block_id) in placements {
            let address = crate::voxel::block_chunk_address(position.x, position.z);
            let chunk = chunks
                .iter_mut()
                .find(|candidate| candidate.chunk_coord == [address.chunk_x, address.chunk_z])
                .expect("test placement belongs to its source region");
            chunk
                .set_block_state_registered(
                    *position,
                    BlockStateKey::simple(*block_id).unwrap(),
                    &registry,
                )
                .unwrap();
        }

        let region = VoxelChunkRegion::new(terrain_coord, origin, chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        VoxelWorldOwner::new(
            "block-ray-test-world",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition {
                x: origin[0] * 16,
                y: bounds.min_y,
                z: origin[1] * 16,
            },
        )
        .unwrap()
    }

    #[test]
    fn axis_aligned_ray_hits_full_cube_and_reports_face_and_placement_cell() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [-1, 0],
            registry,
            &[(BlockPosition { x: -1, y: 0, z: 0 }, "minecraft:stone")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([-3.5, 0.5, 0.5], [4.0, 0.0, 0.0], 8.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected full-cube selection hit");
        };
        assert_eq!(hit.world_id, "block-ray-test-world");
        assert_eq!(hit.world_revision, 1);
        assert_eq!(hit.owner_epoch_sequence, 0);
        assert_eq!(hit.source_chunk_coord, [-1, 0]);
        assert_eq!(hit.chunk_revision, 1);
        assert_eq!(hit.position, BlockPosition { x: -1, y: 0, z: 0 });
        assert_eq!(hit.face, Some(crate::voxel::BlockFace::West));
        assert!((hit.distance - 2.5).abs() < 1.0e-9);
        assert_eq!(hit.point, [-1.0, 0.5, 0.5]);
        assert_eq!(
            hit.placement_position(),
            Some(BlockPosition { x: -2, y: 0, z: 0 })
        );
        assert!(hit.breakable);
        assert!(hit.placeable);
    }

    #[test]
    fn vertical_and_depth_axis_rays_report_the_entered_face() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (BlockPosition { x: 0, y: 1, z: 0 }, "minecraft:stone"),
                (BlockPosition { x: 1, y: 1, z: 0 }, "minecraft:stone"),
                (BlockPosition { x: 2, y: 0, z: 1 }, "minecraft:stone"),
                (BlockPosition { x: 3, y: 0, z: 1 }, "minecraft:stone"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();
        let cases = [
            (
                [0.5, -1.0, 0.5],
                [0.0, 1.0, 0.0],
                BlockPosition { x: 0, y: 1, z: 0 },
                crate::voxel::BlockFace::Down,
            ),
            (
                [1.5, 3.0, 0.5],
                [0.0, -1.0, 0.0],
                BlockPosition { x: 1, y: 1, z: 0 },
                crate::voxel::BlockFace::Up,
            ),
            (
                [2.5, 0.5, 0.0],
                [0.0, 0.0, 1.0],
                BlockPosition { x: 2, y: 0, z: 1 },
                crate::voxel::BlockFace::North,
            ),
            (
                [3.5, 0.5, 3.0],
                [0.0, 0.0, -1.0],
                BlockPosition { x: 3, y: 0, z: 1 },
                crate::voxel::BlockFace::South,
            ),
        ];
        for (origin, direction, position, face) in cases {
            let ray = BlockRay::new(origin, direction, 8.0).unwrap();
            let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
                panic!("expected axis-aligned block selection hit");
            };
            assert_eq!(hit.position, position);
            assert_eq!(hit.face, Some(face));
        }
    }

    #[test]
    fn owner_break_publishes_one_atomic_revision_and_invalidates_the_hit() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:stone")],
        );
        let first = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(hit) = raycast_blocks(&first, ray, 32).unwrap() else {
            panic!("expected block before break");
        };

        let revised = owner.break_target(&hit).unwrap();
        assert_eq!(first.owner_epoch_sequence(), 0);
        assert_eq!(revised.owner_epoch_sequence(), 1);
        assert_eq!(revised.event_feed_sequence(), 1);
        assert_eq!(
            revised.chunk_event_feed().events_after(0).notices[0].kind,
            crate::voxel::VoxelChunkLifecycleKind::Revised
        );
        assert!(
            revised
                .region()
                .get_block_state(hit.position)
                .unwrap()
                .unwrap_or_else(BlockStateKey::air)
                .is_air()
        );
        assert_eq!(
            first
                .region()
                .get_block_state(hit.position)
                .unwrap()
                .unwrap()
                .block_id
                .to_string(),
            "minecraft:stone"
        );
        assert!(
            owner.break_target(&hit).is_err(),
            "the old target must be stale"
        );
    }

    #[test]
    fn owner_place_replaces_only_explicitly_replaceable_cells() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        registry
            .register(full_cube_definition("minecraft:granite"))
            .unwrap();
        let mut replaceable_plant = BlockCapabilities::full_cube();
        replaceable_plant.selection = SelectionShape::None;
        replaceable_plant.interactions.replaceable = true;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:replaceable_plant").unwrap(),
                properties: Default::default(),
                capabilities: replaceable_plant,
            })
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (BlockPosition { x: 1, y: 0, z: 0 }, "test:replaceable_plant"),
                (BlockPosition { x: 2, y: 0, z: 0 }, "minecraft:stone"),
            ],
        );
        let before = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(hit) = raycast_blocks(&before, ray, 32).unwrap() else {
            panic!("expected stone target behind replaceable plant");
        };
        assert_eq!(hit.position, BlockPosition { x: 2, y: 0, z: 0 });
        assert_eq!(
            hit.placement_position(),
            Some(BlockPosition { x: 1, y: 0, z: 0 })
        );

        let after = owner
            .place_target(
                &hit,
                BlockStateKey::simple("minecraft:granite").unwrap(),
                |_, _| true,
            )
            .unwrap();
        assert_eq!(after.owner_epoch_sequence(), 1);
        assert_eq!(after.event_feed_sequence(), 1);
        assert_eq!(
            after
                .region()
                .get_block_state(BlockPosition { x: 1, y: 0, z: 0 })
                .unwrap()
                .unwrap()
                .block_id
                .to_string(),
            "minecraft:granite"
        );
    }

    #[test]
    fn owner_place_accepts_a_fluid_marked_replaceable_by_its_fluid_capability() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        registry
            .register(full_cube_definition("minecraft:granite"))
            .unwrap();
        let mut water = BlockCapabilities::full_cube();
        water.model.geometry = ModelGeometry::FluidSurface;
        water.render_class = RenderClass::Fluid;
        water.collision = crate::voxel::CollisionShape::None;
        water.selection = SelectionShape::None;
        water.occlusion.full_faces.clear();
        water.interactions = BlockInteractions {
            breakable: false,
            placeable: false,
            replaceable: false,
        };
        water.fluid = Some(FluidProperties {
            kind: FluidKind::Water,
            replaceable: true,
            displaces_other_fluids: false,
            collision: FluidCollisionPolicy::None,
        });
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:water").unwrap(),
                properties: Default::default(),
                capabilities: water,
            })
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:water"),
                (BlockPosition { x: 2, y: 0, z: 0 }, "minecraft:stone"),
            ],
        );
        let before = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(hit) = raycast_blocks(&before, ray, 32).unwrap() else {
            panic!("expected stone target behind non-selectable water");
        };
        assert_eq!(hit.position, BlockPosition { x: 2, y: 0, z: 0 });
        assert_eq!(
            hit.placement_position(),
            Some(BlockPosition { x: 1, y: 0, z: 0 })
        );

        let after = owner
            .place_target(
                &hit,
                BlockStateKey::simple("minecraft:granite").unwrap(),
                |_, _| true,
            )
            .unwrap();
        assert_eq!(
            after
                .region()
                .get_block_state(BlockPosition { x: 1, y: 0, z: 0 })
                .unwrap()
                .unwrap()
                .block_id
                .to_string(),
            "minecraft:granite"
        );
    }

    #[test]
    fn placement_position_fails_closed_on_integer_coordinate_overflow() {
        let horizontal = BlockRayHit {
            world_id: "placement-overflow-test".to_owned(),
            world_revision: 0,
            owner_epoch_sequence: 0,
            source_chunk_coord: [0, 0],
            chunk_revision: 0,
            position: BlockPosition {
                x: i64::MAX,
                y: 0,
                z: 0,
            },
            state: BlockStateKey::air(),
            face: Some(crate::voxel::BlockFace::East),
            distance: 0.0,
            point: [0.0; 3],
            breakable: false,
            placeable: false,
        };
        assert_eq!(horizontal.placement_position(), None);

        let vertical = BlockRayHit {
            position: BlockPosition {
                x: 0,
                y: i32::MAX,
                z: 0,
            },
            face: Some(crate::voxel::BlockFace::Up),
            ..horizontal
        };
        assert_eq!(vertical.placement_position(), None);
    }

    #[test]
    fn legacy_interaction_json_defaults_the_new_replaceable_flag_to_false() {
        let interactions: BlockInteractions =
            serde_json::from_str(r#"{"breakable":true,"placeable":true}"#).unwrap();
        assert_eq!(
            interactions,
            BlockInteractions {
                breakable: true,
                placeable: true,
                replaceable: false,
            }
        );
    }

    #[test]
    fn owner_place_rejects_player_overlap_without_publishing() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        registry
            .register(full_cube_definition("minecraft:granite"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:stone")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected stone target");
        };
        assert!(
            owner
                .place_target(
                    &hit,
                    BlockStateKey::simple("minecraft:granite").unwrap(),
                    |_, _| false,
                )
                .unwrap_err()
                .contains("overlap the player")
        );
        let unchanged = owner.read_epoch().unwrap();
        assert_eq!(
            unchanged.owner_epoch_sequence(),
            epoch.owner_epoch_sequence()
        );
        assert_eq!(unchanged.event_feed_sequence(), epoch.event_feed_sequence());
        assert!(
            unchanged
                .region()
                .get_block_state(BlockPosition { x: 0, y: 0, z: 0 })
                .unwrap()
                .unwrap_or_else(BlockStateKey::air)
                .is_air()
        );
    }

    #[test]
    fn owner_place_rejects_non_replaceable_destination_cells() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        registry
            .register(full_cube_definition("minecraft:granite"))
            .unwrap();
        let mut fixed_cover = BlockCapabilities::full_cube();
        fixed_cover.selection = SelectionShape::None;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:fixed_cover").unwrap(),
                properties: Default::default(),
                capabilities: fixed_cover,
            })
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (BlockPosition { x: 1, y: 0, z: 0 }, "test:fixed_cover"),
                (BlockPosition { x: 2, y: 0, z: 0 }, "minecraft:stone"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected stone target beyond non-selectable cover");
        };
        assert_eq!(hit.position, BlockPosition { x: 2, y: 0, z: 0 });
        assert!(
            owner
                .place_target(
                    &hit,
                    BlockStateKey::simple("minecraft:granite").unwrap(),
                    |_, _| true,
                )
                .unwrap_err()
                .contains("non-replaceable")
        );
        let unchanged = owner.read_epoch().unwrap();
        assert_eq!(unchanged.owner_epoch_sequence(), 0);
        assert_eq!(
            unchanged
                .region()
                .get_block_state(BlockPosition { x: 1, y: 0, z: 0 })
                .unwrap()
                .unwrap()
                .block_id
                .to_string(),
            "test:fixed_cover"
        );
    }

    #[test]
    fn stale_owner_epoch_rejects_a_previously_valid_break_target() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:stone")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected initial block target");
        };
        owner
            .publish_rebase(BlockPosition { x: 8, y: 0, z: 0 })
            .unwrap();
        assert!(
            owner
                .break_target(&hit)
                .unwrap_err()
                .contains("owner epoch is stale")
        );
        let current = owner.read_epoch().unwrap();
        assert_eq!(current.owner_epoch_sequence(), 1);
        assert!(
            current
                .region()
                .get_block_state(hit.position)
                .unwrap()
                .unwrap()
                .block_id
                .to_string()
                == "minecraft:stone"
        );
    }

    #[test]
    fn selection_shape_is_independent_from_collision_shape() {
        let mut registry = BlockStateRegistry::new();
        let mut partial = BlockCapabilities::full_cube();
        partial.selection = SelectionShape::Boxes {
            boxes: vec![UnitBox::new([0.25, 0.25, 0.25], [0.75, 0.75, 0.75]).unwrap()],
        };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:partial").unwrap(),
                properties: Default::default(),
                capabilities: partial,
            })
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(BlockPosition { x: 2, y: 0, z: 0 }, "minecraft:partial")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected partial selection hit");
        };
        assert!((hit.distance - 2.25).abs() < 1.0e-9);
        assert_eq!(hit.face, Some(crate::voxel::BlockFace::West));
    }

    #[test]
    fn compound_selection_tie_with_different_faces_is_not_placeable() {
        let mut registry = BlockStateRegistry::new();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.selection = SelectionShape::Boxes {
            boxes: vec![
                UnitBox::new([0.25, 0.1, 0.25], [0.5, 0.9, 0.75]).unwrap(),
                UnitBox::new([0.1, 0.25, 0.25], [0.9, 0.5, 0.75]).unwrap(),
            ],
        };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:compound_selection").unwrap(),
                properties: Default::default(),
                capabilities,
            })
            .unwrap();
        let position = BlockPosition { x: 2, y: 0, z: 0 };
        let owner = test_owner(
            [0, 0],
            registry,
            &[(position, "minecraft:compound_selection")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([2.0, 0.0, 0.5], [1.0, 1.0, 0.0], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected the shared nearest point of both selection boxes");
        };
        assert_eq!(hit.position, position);
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
        assert!((hit.distance - 0.25 * 2.0_f64.sqrt()).abs() < 1.0e-9);
    }

    #[test]
    fn same_as_collision_selection_intersects_registered_collision_boxes() {
        let mut registry = BlockStateRegistry::new();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.collision = crate::voxel::CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.25; 3], [0.75; 3]).unwrap()],
        };
        capabilities.selection = SelectionShape::SameAsCollision;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:collision_selected").unwrap(),
                properties: Default::default(),
                capabilities,
            })
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(
                BlockPosition { x: 2, y: 0, z: 0 },
                "minecraft:collision_selected",
            )],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected SameAsCollision to reuse the registered collision boxes");
        };
        assert!((hit.distance - 2.25).abs() < 1.0e-9);
        assert_eq!(hit.face, Some(crate::voxel::BlockFace::West));
    }

    #[test]
    fn ray_started_inside_selection_shape_is_selectable_but_not_placeable() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let position = BlockPosition { x: 1, y: 0, z: 0 };
        let owner = test_owner([0, 0], registry, &[(position, "minecraft:stone")]);
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([1.5, 0.5, 0.5], [-1.0, 0.0, 0.0], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected the containing block to remain selectable");
        };
        assert_eq!(hit.position, position);
        assert_eq!(hit.distance, 0.0);
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
    }

    #[test]
    fn dda_selection_uses_the_pinned_absolute_xz_position_offset() {
        let mut registry = BlockStateRegistry::new();
        let mut plant = BlockCapabilities::full_cube();
        plant.collision = CollisionShape::None;
        plant.selection = SelectionShape::Boxes {
            boxes: vec![UnitBox::new([0.3125, 0.0, 0.3125], [0.6875, 0.625, 0.6875]).unwrap()],
        };
        plant.occlusion.full_faces.clear();
        plant.support_faces.full_faces.clear();
        plant.model.culling = crate::voxel::FaceCullingRule::Never;
        plant.position_offset = crate::voxel::BlockPositionOffset::MinecraftXz {
            max_horizontal_offset: 0.25,
        };
        let position_offset = plant.position_offset;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:offset_plant").unwrap(),
                properties: Default::default(),
                capabilities: plant,
            })
            .unwrap();

        let position = BlockPosition { x: 10, y: 0, z: 10 };
        let owner = test_owner([0, 0], registry, &[(position, "test:offset_plant")]);
        let epoch = owner.read_epoch().unwrap();
        let [offset_x, offset_z] = position_offset.resolve(position).unwrap();
        let ray = BlockRay::new(
            [
                position.x as f64 + f64::from(offset_x) - 1.0,
                0.3,
                position.z as f64 + f64::from(offset_z) + 0.5,
            ],
            [1.0, 0.0, 0.0],
            4.0,
        )
        .unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected the offset selection volume to be hittable");
        };
        assert_eq!(hit.position, position);
        assert_eq!(hit.face, Some(crate::voxel::BlockFace::West));
        assert!((hit.distance - 1.3125).abs() < 1.0e-8);
        assert!((hit.point[0] - (position.x as f64 + f64::from(offset_x) + 0.3125)).abs() < 1.0e-8);
    }

    #[test]
    fn ambiguous_partial_selection_corner_has_no_placement_face() {
        let mut registry = BlockStateRegistry::new();
        let mut partial = BlockCapabilities::full_cube();
        partial.selection = SelectionShape::Boxes {
            boxes: vec![UnitBox::new([0.25; 3], [0.75; 3]).unwrap()],
        };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:partial").unwrap(),
                properties: Default::default(),
                capabilities: partial,
            })
            .unwrap();
        let position = BlockPosition { x: 10, y: 0, z: 10 };
        let owner = test_owner([0, 0], registry, &[(position, "minecraft:partial")]);
        let epoch = owner.read_epoch().unwrap();
        // The ray enters the voxel through its north side, then reaches the
        // selection box at the simultaneous west/north lower corner.
        let ray = BlockRay::new([9.0, 0.5, 7.75], [1.0, 0.0, 2.0], 8.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected the partial selection corner to be hittable");
        };
        assert_eq!(hit.position, position);
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
    }

    #[test]
    fn blocks_without_selection_shapes_are_skipped_without_hiding_later_targets() {
        let mut registry = BlockStateRegistry::new();
        let mut non_selectable = BlockCapabilities::full_cube();
        non_selectable.selection = SelectionShape::None;
        non_selectable.interactions.breakable = false;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:non_selectable").unwrap(),
                properties: Default::default(),
                capabilities: non_selectable,
            })
            .unwrap();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (
                    BlockPosition { x: 1, y: 0, z: 0 },
                    "minecraft:non_selectable",
                ),
                (BlockPosition { x: 3, y: 0, z: 0 }, "minecraft:stone"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected later selectable block");
        };
        assert_eq!(hit.position, BlockPosition { x: 3, y: 0, z: 0 });
    }

    #[test]
    fn negative_integer_origin_selects_the_block_immediately_in_the_ray_direction() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [-1, 0],
            registry,
            &[(BlockPosition { x: -1, y: 0, z: 0 }, "minecraft:stone")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [-1.0, 0.0, 0.0], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected block immediately west of the integer boundary");
        };
        assert_eq!(hit.distance, 0.0);
        assert_eq!(hit.position.x, -1);
        assert_eq!(hit.face, Some(crate::voxel::BlockFace::East));
    }

    #[test]
    fn simultaneous_axis_crossings_do_not_visit_zero_volume_side_cells() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:stone")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.5, 0.5, 0.5], [1.0, 1.0, 0.0], 1.0).unwrap();

        assert_eq!(
            raycast_blocks(&epoch, ray, 8).unwrap(),
            BlockRaycastResult::Miss
        );
    }

    #[test]
    fn two_axis_tie_hits_diagonal_cell_and_skips_zero_volume_side_cells() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let target = BlockPosition { x: 1, y: 0, z: 1 };
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:stone"),
                (BlockPosition { x: 0, y: 0, z: 1 }, "minecraft:stone"),
                (target, "minecraft:stone"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.5, 0.5, 0.5], [1.0, 0.0, 1.0], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected the diagonal target after a tied X/Z crossing");
        };
        assert_eq!(hit.position, target);
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
        assert!((hit.distance - 0.5_f64.sqrt()).abs() < 1.0e-9);
    }

    #[test]
    fn three_axis_tie_advances_directly_to_the_diagonal_cell() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let target = BlockPosition { x: 1, y: 1, z: 1 };
        let owner = test_owner(
            [0, 0],
            registry,
            &[
                (BlockPosition { x: 1, y: 0, z: 0 }, "minecraft:stone"),
                (BlockPosition { x: 1, y: 1, z: 0 }, "minecraft:stone"),
                (target, "minecraft:stone"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.5; 3], [1.0; 3], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected the diagonal target after a tied X/Y/Z crossing");
        };
        assert_eq!(hit.position, target);
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
        assert!((hit.distance - 0.75_f64.sqrt()).abs() < 1.0e-9);
    }

    #[test]
    fn negative_two_axis_tie_hits_the_negative_diagonal_cell() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let target = BlockPosition { x: -2, y: 0, z: -2 };
        let owner = test_owner(
            [-1, -1],
            registry,
            &[
                (BlockPosition { x: -2, y: 0, z: -1 }, "minecraft:stone"),
                (BlockPosition { x: -1, y: 0, z: -2 }, "minecraft:stone"),
                (target, "minecraft:stone"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([-0.5, 0.5, -0.5], [-1.0, 0.0, -1.0], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected the negative diagonal target after a tied X/Z crossing");
        };
        assert_eq!(hit.position, target);
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
        assert!((hit.distance - 0.5_f64.sqrt()).abs() < 1.0e-9);
    }

    #[test]
    fn corner_entry_reports_hit_but_no_ambiguous_placement_face() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        registry
            .register(full_cube_definition("minecraft:granite"))
            .unwrap();
        let owner = test_owner(
            [0, 0],
            registry,
            &[(BlockPosition { x: 1, y: 1, z: 0 }, "minecraft:stone")],
        );
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.5, 0.5, 0.5], [1.0, 1.0, 0.0], 2.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 8).unwrap() else {
            panic!("expected diagonal corner hit");
        };
        assert!(hit.face.is_none());
        assert!(hit.placement_position().is_none());
        assert!((hit.distance - 0.5_f64.sqrt()).abs() < 1.0e-9);
        assert!(
            owner
                .place_target(
                    &hit,
                    BlockStateKey::simple("minecraft:granite").unwrap(),
                    |_, _| true,
                )
                .unwrap_err()
                .contains("no unambiguous placement face")
        );
        let unchanged = owner.read_epoch().unwrap();
        assert_eq!(unchanged.owner_epoch_sequence(), epoch.owner_epoch_sequence());
        assert_eq!(unchanged.event_feed_sequence(), epoch.event_feed_sequence());
    }

    #[test]
    fn unloaded_and_outside_chunks_stop_the_ray_as_unavailable() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner([0, 0], registry, &[]);
        owner.mark_chunk_unloaded([1, 0]).unwrap();
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([15.5, 0.5, 0.5], [1.0, 0.0, 0.0], 4.0).unwrap();
        assert_eq!(
            raycast_blocks(&epoch, ray, 8).unwrap(),
            BlockRaycastResult::Unavailable {
                position: BlockPosition { x: 16, y: 0, z: 0 },
                source_chunk_coord: [1, 0],
                reason: BlockRayUnavailableReason::ChunkUnloaded,
            }
        );

        owner.mark_chunk_loaded([1, 0]).unwrap();
        let loaded_epoch = owner.read_epoch().unwrap();
        let edge_ray = BlockRay::new([127.5, 0.5, 0.5], [1.0, 0.0, 0.0], 4.0).unwrap();
        assert_eq!(
            raycast_blocks(&loaded_epoch, edge_ray, 8).unwrap(),
            BlockRaycastResult::Unavailable {
                position: BlockPosition { x: 128, y: 0, z: 0 },
                source_chunk_coord: [8, 0],
                reason: BlockRayUnavailableReason::OutsidePublishedRegion,
            }
        );
    }

    #[test]
    fn invalid_rays_and_unbounded_traversals_are_rejected() {
        assert_eq!(
            BlockRay::new([0.0; 3], [0.0; 3], 4.0),
            Err(BlockRaycastError::ZeroDirection)
        );
        assert_eq!(
            BlockRay::new([0.0; 3], [1.0, 0.0, 0.0], f64::INFINITY),
            Err(BlockRaycastError::InvalidMaximumDistance)
        );
        let huge = BlockRay::new([0.0; 3], [f64::MAX, f64::MAX, 0.0], 8.0).unwrap();
        assert!((huge.direction()[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1.0e-12);
        let tiny = BlockRay::new([0.0; 3], [f64::MIN_POSITIVE, 0.0, 0.0], 8.0).unwrap();
        assert_eq!(tiny.direction(), [1.0, 0.0, 0.0]);

        let mut registry = BlockStateRegistry::new();
        registry
            .register(full_cube_definition("minecraft:stone"))
            .unwrap();
        let owner = test_owner([0, 0], registry, &[]);
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 10.0).unwrap();
        assert_eq!(
            raycast_blocks(&epoch, ray, 1),
            Err(BlockRaycastError::StepLimitExceeded { max_steps: 1 })
        );
        assert_eq!(
            raycast_blocks(&epoch, ray, 0),
            Err(BlockRaycastError::ZeroStepLimit)
        );
    }
    #[test]
    fn selection_bounds_fail_closed_when_integer_planes_exceed_exact_f64_range() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;

        let positive_ray = BlockRay::new(
            [MAX_EXACT_INTEGER_COORDINATE as f64, 0.5, 0.5],
            [1.0, 0.0, 0.0],
            2.0,
        )
        .unwrap();
        let positive_position = BlockPosition {
            x: MAX_EXACT_INTEGER_COORDINATE + 1,
            y: 0,
            z: 0,
        };
        assert!(
            intersect_unit_box(&positive_ray, positive_position, &FULL_BLOCK_SELECTION).is_none()
        );

        let negative_ray = BlockRay::new(
            [-(MAX_EXACT_INTEGER_COORDINATE as f64), 0.5, 0.5],
            [-1.0, 0.0, 0.0],
            2.0,
        )
        .unwrap();
        let negative_position = BlockPosition {
            x: -MAX_EXACT_INTEGER_COORDINATE - 1,
            y: 0,
            z: 0,
        };
        assert!(
            intersect_unit_box(&negative_ray, negative_position, &FULL_BLOCK_SELECTION).is_none()
        );
    }

    #[test]
    fn selection_bounds_remain_exact_at_the_supported_integer_limit() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;

        let positive_ray = BlockRay::new(
            [(MAX_EXACT_INTEGER_COORDINATE - 2) as f64, 0.5, 0.5],
            [1.0, 0.0, 0.0],
            2.0,
        )
        .unwrap();
        let positive_hit = intersect_unit_box(
            &positive_ray,
            BlockPosition {
                x: MAX_EXACT_INTEGER_COORDINATE - 1,
                y: 0,
                z: 0,
            },
            &FULL_BLOCK_SELECTION,
        )
        .expect("the final exactly representable positive metre remains selectable");
        assert!((positive_hit.distance - 1.0).abs() < 1.0e-9);

        let negative_ray = BlockRay::new(
            [-(MAX_EXACT_INTEGER_COORDINATE as f64) + 2.0, 0.5, 0.5],
            [-1.0, 0.0, 0.0],
            2.0,
        )
        .unwrap();
        let negative_hit = intersect_unit_box(
            &negative_ray,
            BlockPosition {
                x: -MAX_EXACT_INTEGER_COORDINATE,
                y: 0,
                z: 0,
            },
            &FULL_BLOCK_SELECTION,
        )
        .expect("the final exactly representable negative metre remains selectable");
        assert!((negative_hit.distance - 1.0).abs() < 1.0e-9);
    }
    #[test]
    fn dda_rejects_cells_without_exact_upper_integer_planes() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;

        assert!(matches!(
            axis_traversal(MAX_EXACT_INTEGER_COORDINATE as f64, 1.0),
            Err(BlockRaycastError::CoordinateOutOfRange)
        ));
        assert!(matches!(
            axis_traversal(-(MAX_EXACT_INTEGER_COORDINATE as f64), -1.0),
            Err(BlockRaycastError::CoordinateOutOfRange)
        ));

        let positive_limit = axis_traversal((MAX_EXACT_INTEGER_COORDINATE - 1) as f64, 1.0)
            .expect("the final representable positive cell remains traversable");
        assert_eq!(positive_limit.cell, MAX_EXACT_INTEGER_COORDINATE - 1);

        let negative_limit = axis_traversal(-(MAX_EXACT_INTEGER_COORDINATE as f64), 1.0)
            .expect("the final representable negative cell remains traversable");
        assert_eq!(negative_limit.cell, -MAX_EXACT_INTEGER_COORDINATE);
    }
    #[test]
    fn partial_selection_bounds_fail_closed_when_fractional_offsets_round_away() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;
        let partial = UnitBox::new([0.25; 3], [0.75; 3]).unwrap();

        let positive_ray = BlockRay::new(
            [(MAX_EXACT_INTEGER_COORDINATE - 1) as f64, 0.5, 0.5],
            [1.0, 0.0, 0.0],
            2.0,
        )
        .unwrap();
        assert!(
            intersect_unit_box(
                &positive_ray,
                BlockPosition {
                    x: MAX_EXACT_INTEGER_COORDINATE - 1,
                    y: 0,
                    z: 0,
                },
                &partial,
            )
            .is_none()
        );

        let negative_ray = BlockRay::new(
            [-(MAX_EXACT_INTEGER_COORDINATE as f64), 0.5, 0.5],
            [-1.0, 0.0, 0.0],
            2.0,
        )
        .unwrap();
        assert!(
            intersect_unit_box(
                &negative_ray,
                BlockPosition {
                    x: -MAX_EXACT_INTEGER_COORDINATE,
                    y: 0,
                    z: 0,
                },
                &partial,
            )
            .is_none()
        );
    }
}
