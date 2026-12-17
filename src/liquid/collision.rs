use std::sync::Arc;

use bevy::{
    prelude::*,
    render::{RenderApp, extract_resource::ExtractResource},
};

#[cfg(test)]
use super::VerticalInterval;
use super::{
    MAX_REGISTERED_SHAPES, SHAPE_ID_SHIFT, SHAPE_PACKED_WORD_COUNT, SHAPE_RESOLUTION, ShapeRegistry,
};

pub const REFERENCE_COLLISION_RADIUS_M: f32 = 0.03125;
pub const REFERENCE_COLLISION_EPSILON_M: f32 = 0.0005;
pub const REFERENCE_MAX_DYNAMIC_BODIES: usize = 32;
pub const REFERENCE_SHAPE_SHIFT: u32 = SHAPE_ID_SHIFT;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PbfBodyAabb {
    pub min: Vec3,
    pub max: Vec3,
    pub velocity: Vec3,
}

impl PbfBodyAabb {
    pub fn new(min: Vec3, max: Vec3, velocity: Vec3) -> Result<Self, CollisionError> {
        if !min.is_finite() || !max.is_finite() || !velocity.is_finite() {
            return Err(CollisionError::NonFiniteBody);
        }
        if !min.cmple(max).all() {
            return Err(CollisionError::InvertedBodyBounds);
        }

        Ok(Self { min, max, velocity })
    }
}

/// Collision region in the particle solver local world coordinates.
///
/// voxel_words contains the dense voxel words first, followed immediately by
/// 128-u32 shape records in the reference layout. origin_cells is the integer
/// cell origin relative to the active PBF anchor, not an absolute world point.
#[derive(Resource, Clone, ExtractResource)]
#[extract_app(RenderApp)]
pub struct PbfCollisionWorld {
    origin_cells: IVec3,
    dimensions: UVec3,
    voxel_words: Arc<Vec<u32>>,
    bodies: Arc<Vec<PbfBodyAabb>>,
    revision: u64,
}

impl Default for PbfCollisionWorld {
    fn default() -> Self {
        Self {
            origin_cells: IVec3::ZERO,
            dimensions: UVec3::ZERO,
            voxel_words: Arc::new(Vec::new()),
            bodies: Arc::new(Vec::new()),
            revision: 0,
        }
    }
}

impl PbfCollisionWorld {
    /// Replaces the active collision region. Shape words, if present, must be
    /// appended after the dense voxel words using 128 words per shape.
    pub fn replace_region(
        &mut self,
        origin_cells: IVec3,
        dimensions: UVec3,
        voxel_words: Vec<u32>,
    ) -> Result<(), CollisionError> {
        let voxel_count = checked_voxel_count(dimensions)?;
        if voxel_words.len() < voxel_count {
            return Err(CollisionError::VoxelDataTooShort {
                required: voxel_count,
                actual: voxel_words.len(),
            });
        }

        let shape_word_count = voxel_words.len() - voxel_count;
        if shape_word_count % SHAPE_PACKED_WORD_COUNT != 0 {
            return Err(CollisionError::ShapeTableMisaligned {
                words: shape_word_count,
                words_per_shape: SHAPE_PACKED_WORD_COUNT,
            });
        }
        let shape_count = shape_word_count / SHAPE_PACKED_WORD_COUNT;
        if shape_count > MAX_REGISTERED_SHAPES {
            return Err(CollisionError::TooManyShapes {
                maximum: MAX_REGISTERED_SHAPES,
                actual: shape_count,
            });
        }
        for (voxel_index, voxel) in voxel_words[..voxel_count].iter().copied().enumerate() {
            let shape_id = voxel >> REFERENCE_SHAPE_SHIFT;
            if shape_id != 0 && shape_id as usize > shape_count {
                return Err(CollisionError::ShapeIdOutOfBounds {
                    voxel_index,
                    shape_id,
                    shape_count,
                });
            }
        }

        self.origin_cells = origin_cells;
        self.dimensions = dimensions;
        self.voxel_words = Arc::new(voxel_words);
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub fn clear_region(&mut self) {
        self.origin_cells = IVec3::ZERO;
        self.dimensions = UVec3::ZERO;
        self.voxel_words = Arc::new(Vec::new());
        self.revision = self.revision.wrapping_add(1);
    }

    /// Replaces moving-body proxies. Bounds and positions use solver-anchor
    /// local coordinates, the same coordinate space as the particle positions.
    pub fn set_bodies(&mut self, bodies: Vec<PbfBodyAabb>) -> Result<(), CollisionError> {
        if bodies.len() > REFERENCE_MAX_DYNAMIC_BODIES {
            return Err(CollisionError::TooManyBodies {
                maximum: REFERENCE_MAX_DYNAMIC_BODIES,
                actual: bodies.len(),
            });
        }
        if bodies.iter().any(|body| {
            !body.min.is_finite()
                || !body.max.is_finite()
                || !body.velocity.is_finite()
                || !body.min.cmple(body.max).all()
        }) {
            return Err(CollisionError::InvalidBody);
        }

        self.bodies = Arc::new(bodies);
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub fn origin_cells(&self) -> IVec3 {
        self.origin_cells
    }

    pub fn dimensions(&self) -> UVec3 {
        self.dimensions
    }

    pub fn voxel_words(&self) -> &[u32] {
        self.voxel_words.as_slice()
    }

    pub fn bodies(&self) -> &[PbfBodyAabb] {
        self.bodies.as_slice()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn voxel_count(&self) -> usize {
        checked_voxel_count(self.dimensions).unwrap_or(0)
    }

    pub fn shape_count(&self) -> usize {
        self.voxel_words.len().saturating_sub(self.voxel_count()) / SHAPE_PACKED_WORD_COUNT
    }

    pub fn shape_words_from_registry(voxel_words: Vec<u32>, registry: &ShapeRegistry) -> Vec<u32> {
        let mut words = voxel_words;
        if let Some(shapes) = registry.packed_since(0) {
            words.extend(shapes);
        }
        words
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollisionError {
    EmptyDimensions,
    DimensionOverflow,
    VoxelDataTooShort {
        required: usize,
        actual: usize,
    },
    ShapeTableMisaligned {
        words: usize,
        words_per_shape: usize,
    },
    ShapeIdOutOfBounds {
        voxel_index: usize,
        shape_id: u32,
        shape_count: usize,
    },
    TooManyShapes {
        maximum: usize,
        actual: usize,
    },
    TooManyBodies {
        maximum: usize,
        actual: usize,
    },
    NonFiniteBody,
    InvertedBodyBounds,
    InvalidBody,
}

impl std::fmt::Display for CollisionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyDimensions => {
                write!(formatter, "collision region dimensions must be nonzero")
            }
            Self::DimensionOverflow => {
                write!(formatter, "collision region dimensions overflow usize")
            }
            Self::VoxelDataTooShort { required, actual } => write!(
                formatter,
                "collision region needs at least {required} voxel words, got {actual}"
            ),
            Self::ShapeTableMisaligned {
                words,
                words_per_shape,
            } => write!(
                formatter,
                "shape table contains {words} words; its length must be a multiple of {words_per_shape}"
            ),
            Self::ShapeIdOutOfBounds {
                voxel_index,
                shape_id,
                shape_count,
            } => write!(
                formatter,
                "voxel {voxel_index} references shape ID {shape_id}, but the active table has {shape_count} shapes"
            ),
            Self::TooManyShapes { maximum, actual } => write!(
                formatter,
                "collision region supports at most {maximum} registered shapes, got {actual}"
            ),
            Self::TooManyBodies { maximum, actual } => write!(
                formatter,
                "collision region supports at most {maximum} dynamic bodies, got {actual}"
            ),
            Self::NonFiniteBody => {
                write!(formatter, "dynamic body bounds and velocity must be finite")
            }
            Self::InvertedBodyBounds => {
                write!(formatter, "dynamic body minimum must not exceed maximum")
            }
            Self::InvalidBody => write!(formatter, "dynamic body AABB is invalid"),
        }
    }
}

impl std::error::Error for CollisionError {}

fn checked_voxel_count(dimensions: UVec3) -> Result<usize, CollisionError> {
    if dimensions.min_element() == 0 {
        return Err(CollisionError::EmptyDimensions);
    }

    (dimensions.x as usize)
        .checked_mul(dimensions.y as usize)
        .and_then(|area| area.checked_mul(dimensions.z as usize))
        .ok_or(CollisionError::DimensionOverflow)
}

fn voxel_index(world: &PbfCollisionWorld, position: Vec3) -> Option<usize> {
    if !position.is_finite() || world.dimensions.min_element() == 0 {
        return None;
    }

    let cell = position.floor().as_ivec3() - world.origin_cells;
    if cell.min_element() < 0 || cell.as_uvec3().cmpge(world.dimensions).any() {
        return None;
    }

    Some(
        ((cell.y as usize * world.dimensions.z as usize + cell.z as usize)
            * world.dimensions.x as usize)
            + cell.x as usize,
    )
}

fn voxel_at(world: &PbfCollisionWorld, position: Vec3) -> u32 {
    voxel_index(world, position)
        .and_then(|index| world.voxel_words.get(index).copied())
        .unwrap_or(0)
}

fn solid_top(voxel: u32) -> f32 {
    let kind = voxel & 0xff;
    let height = ((voxel >> 8) & 0xff) as f32;

    match kind {
        1 => {
            if height == 0.0 {
                1.0
            } else {
                height / 255.0
            }
        }
        2 => 0.89,
        3 => {
            if height == 0.0 {
                0.89
            } else {
                height / 255.0
            }
        }
        _ => 0.0,
    }
}

fn shape_interval(world: &PbfCollisionWorld, voxel: u32, position: Vec3) -> Option<(u8, u8)> {
    let shape_id = voxel >> REFERENCE_SHAPE_SHIFT;
    if shape_id == 0 {
        return None;
    }

    let column_x =
        ((position.x.fract() * SHAPE_RESOLUTION as f32).floor() as usize).min(SHAPE_RESOLUTION - 1);
    let column_z =
        ((position.z.fract() * SHAPE_RESOLUTION as f32).floor() as usize).min(SHAPE_RESOLUTION - 1);
    let column = column_z * SHAPE_RESOLUTION + column_x;
    let word_index = world
        .voxel_count()
        .checked_add((shape_id as usize - 1).checked_mul(SHAPE_PACKED_WORD_COUNT)?)?
        .checked_add(column >> 1)?;
    let word = *world.voxel_words.get(word_index)?;
    let packed = ((word >> ((column & 1) * 16)) & 0xffff) as u16;

    Some((packed as u8, (packed >> 8) as u8))
}

pub fn is_solid(world: &PbfCollisionWorld, position: Vec3) -> bool {
    let voxel = voxel_at(world, position);
    if voxel >> REFERENCE_SHAPE_SHIFT != 0 {
        let Some((lower, upper)) = shape_interval(world, voxel, position) else {
            return false;
        };
        let y_step = (position.y.fract() * 32.0).floor() as u8;
        return y_step >= lower && y_step < upper;
    }

    position.y.fract() < solid_top(voxel)
}

/// Projects a point inside a reference-shaped voxel to the nearest available
/// vertical or horizontal sub-column boundary.
pub fn shape_out(world: &PbfCollisionWorld, position: Vec3) -> Vec3 {
    let voxel = voxel_at(world, position);
    let Some((lower, upper)) = shape_interval(world, voxel, position) else {
        return position;
    };

    let radius = REFERENCE_COLLISION_RADIUS_M;
    let mut output = position;
    let top = position.y.floor() + upper as f32 / 32.0 + radius;
    let mut best = top - position.y;
    output.y = top;

    let below = position.y.floor() + lower as f32 / 32.0 - radius;
    if lower > 0
        && position.y - below < best
        && !is_solid(world, Vec3::new(position.x, below, position.z))
    {
        best = position.y - below;
        output.y = below;
    }

    let cell = (Vec2::new(position.x, position.z) * 16.0).floor();
    let directions = [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y];

    for direction in directions {
        for step in 1..=4 {
            let mid = (cell + Vec2::splat(0.5) + direction * step as f32) / 16.0;
            if is_solid(world, Vec3::new(mid.x, position.y, mid.y)) {
                continue;
            }

            let side = (cell + Vec2::splat(0.5) + direction * (step as f32 - 0.5)) / 16.0
                + direction * (radius + REFERENCE_COLLISION_EPSILON_M);
            let candidate = Vec3::new(
                if direction.x != 0.0 {
                    side.x
                } else {
                    position.x
                },
                position.y,
                if direction.y != 0.0 {
                    side.y
                } else {
                    position.z
                },
            );
            let distance = (candidate.x - position.x).abs() + (candidate.z - position.z).abs();

            if distance < best {
                best = distance;
                output = candidate;
            }
            break;
        }
    }

    output
}

/// Sweeps a sphere proxy along one axis at a time, matching the reference's
/// radius-offset probes and sub-column stepping for shaped voxels.
pub fn sweep(world: &PbfCollisionWorld, from: Vec3, to: Vec3) -> Vec3 {
    let radius = REFERENCE_COLLISION_RADIUS_M;
    let mut position = from;

    if is_solid(world, position) {
        let voxel = voxel_at(world, position);
        if voxel >> REFERENCE_SHAPE_SHIFT != 0 {
            position = shape_out(world, position);
        } else {
            position.y = position.y.floor() + solid_top(voxel) + radius;
        }
    }

    for axis in 0..3 {
        let mut candidate = position;
        candidate[axis] = to[axis];
        let delta = to[axis] - position[axis];
        if delta == 0.0 {
            continue;
        }

        let mut probe = candidate;
        probe[axis] += delta.signum() * radius;

        let start_voxel = voxel_at(world, position);
        let probe_voxel = voxel_at(world, probe);
        let shaped_segment =
            (start_voxel | probe_voxel) >> REFERENCE_SHAPE_SHIFT != 0 && delta.abs() > 0.0625;

        if shaped_segment {
            let steps = ((delta.abs() * 16.0).ceil() as usize).min(8);
            for step in 1..steps {
                let mut mid = position;
                mid[axis] =
                    position[axis] + delta.signum() * radius + delta * (step as f32 / steps as f32);
                if is_solid(world, mid) {
                    probe = mid;
                    break;
                }
            }
        }

        if is_solid(world, probe) {
            let voxel = voxel_at(world, probe);
            let cell = probe[axis].floor();
            if voxel >> REFERENCE_SHAPE_SHIFT != 0 {
                if axis == 1 {
                    if let Some((lower, upper)) = shape_interval(world, voxel, probe) {
                        candidate[axis] = if delta > 0.0 {
                            cell + lower as f32 / 32.0 - radius - REFERENCE_COLLISION_EPSILON_M
                        } else {
                            cell + upper as f32 / 32.0 + radius + REFERENCE_COLLISION_EPSILON_M
                        };
                    }
                } else {
                    let sub_column = (probe[axis] * 16.0).floor() / 16.0;
                    candidate[axis] = if delta > 0.0 {
                        sub_column - radius - REFERENCE_COLLISION_EPSILON_M
                    } else {
                        sub_column + 0.0625 + radius + REFERENCE_COLLISION_EPSILON_M
                    };
                }
            } else if delta > 0.0 {
                candidate[axis] = cell - radius - REFERENCE_COLLISION_EPSILON_M;
            } else if axis == 1 {
                candidate[axis] = cell + solid_top(voxel) + radius + REFERENCE_COLLISION_EPSILON_M;
            } else {
                candidate[axis] = cell + 1.0 + radius + REFERENCE_COLLISION_EPSILON_M;
            }
        }

        position = candidate;
    }

    position
}

/// Resolves overlaps with moving-body AABBs by selecting the nearest expanded
/// face and sweeping back to it against the static voxel field.
pub fn push_bodies(world: &PbfCollisionWorld, from: Vec3, position: Vec3) -> Vec3 {
    let radius = REFERENCE_COLLISION_RADIUS_M;
    let mut output = position;

    for body in world.bodies() {
        let min = body.min - Vec3::splat(radius);
        let max = body.max + Vec3::splat(radius);
        if output.cmpgt(min).all() && output.cmplt(max).all() {
            let distance_to_min = output - min;
            let distance_to_max = max - output;
            let mut nearest = distance_to_min.x;
            let mut face = Vec3::new(min.x, output.y, output.z);

            if distance_to_max.x < nearest {
                nearest = distance_to_max.x;
                face = Vec3::new(max.x, output.y, output.z);
            }
            if distance_to_min.z < nearest {
                nearest = distance_to_min.z;
                face = Vec3::new(output.x, output.y, min.z);
            }
            if distance_to_max.z < nearest {
                nearest = distance_to_max.z;
                face = Vec3::new(output.x, output.y, max.z);
            }
            if distance_to_max.y < nearest {
                nearest = distance_to_max.y;
                face = Vec3::new(output.x, max.y, output.z);
            }
            if distance_to_min.y < nearest {
                face = Vec3::new(output.x, min.y, output.z);
            }

            output = sweep(world, from, face);
        }
    }

    output
}

/// Applies the same static-voxel and dynamic-body collision sequence used by
/// the reference PBF delta pass.
pub fn project_particle_delta(
    world: &PbfCollisionWorld,
    previous_position: Vec3,
    predicted_position: Vec3,
    density_delta: Vec3,
) -> Vec3 {
    let swept = sweep(world, previous_position, predicted_position + density_delta);
    push_bodies(world, previous_position, swept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_with_voxels(dimensions: UVec3, voxels: Vec<u32>) -> PbfCollisionWorld {
        let mut world = PbfCollisionWorld::default();
        world
            .replace_region(IVec3::ZERO, dimensions, voxels)
            .expect("valid region");
        world
    }

    #[test]
    fn full_cube_sweep_stops_at_top_with_reference_radius_and_epsilon() {
        let world = world_with_voxels(UVec3::ONE, vec![1]);

        let result = sweep(&world, Vec3::new(0.5, 1.5, 0.5), Vec3::new(0.5, 0.2, 0.5));

        assert!(
            (result.y - (1.0 + REFERENCE_COLLISION_RADIUS_M + REFERENCE_COLLISION_EPSILON_M)).abs()
                < 1.0e-6
        );
        assert!(!is_solid(&world, result));
    }

    #[test]
    fn packed_shape_limits_collision_to_its_vertical_interval() {
        let voxel = 2 | (1_u32 << REFERENCE_SHAPE_SHIFT);
        let mut words = vec![voxel];
        let mut columns = [VerticalInterval::EMPTY; SHAPE_RESOLUTION * SHAPE_RESOLUTION];
        for column in &mut columns {
            *column = VerticalInterval::new(0, 16).expect("valid half-height interval");
        }
        let shape = super::super::ShapeColumns::from_columns(columns).expect("valid shape");
        words.extend(shape.packed_words());

        let world = world_with_voxels(UVec3::ONE, words);
        assert!(is_solid(&world, Vec3::new(0.5, 0.25, 0.5)));
        assert!(!is_solid(&world, Vec3::new(0.5, 0.75, 0.5)));

        let result = sweep(&world, Vec3::new(0.5, 1.5, 0.5), Vec3::new(0.5, 0.2, 0.5));
        assert!(
            (result.y - (0.5 + REFERENCE_COLLISION_RADIUS_M + REFERENCE_COLLISION_EPSILON_M)).abs()
                < 1.0e-6
        );
        assert!(!is_solid(&world, result));
    }

    #[test]
    fn moving_body_aabb_pushes_particle_to_nearest_expanded_face() {
        let mut world = PbfCollisionWorld::default();
        world
            .set_bodies(vec![
                PbfBodyAabb::new(
                    Vec3::new(0.0, 0.0, 0.0),
                    Vec3::new(1.0, 1.0, 1.0),
                    Vec3::ZERO,
                )
                .expect("valid body"),
            ])
            .expect("valid body list");

        let result = push_bodies(&world, Vec3::new(-1.0, 0.5, 0.5), Vec3::new(0.5, 0.5, 0.5));

        assert!((result.x - (-REFERENCE_COLLISION_RADIUS_M)).abs() < 1.0e-6);
    }

    #[test]
    fn missing_packed_shape_record_is_rejected_at_region_ingestion() {
        let shaped_voxel = 1_u32 << REFERENCE_SHAPE_SHIFT;
        let mut world = PbfCollisionWorld::default();

        assert_eq!(
            world.replace_region(IVec3::ZERO, UVec3::ONE, vec![shaped_voxel]),
            Err(CollisionError::ShapeIdOutOfBounds {
                voxel_index: 0,
                shape_id: 1,
                shape_count: 0,
            })
        );
    }

    #[test]
    fn partial_shape_record_is_rejected_at_region_ingestion() {
        let mut world = PbfCollisionWorld::default();
        let mut words = vec![0_u32];
        words.push(0_u32);

        assert_eq!(
            world.replace_region(IVec3::ZERO, UVec3::ONE, words),
            Err(CollisionError::ShapeTableMisaligned {
                words: 1,
                words_per_shape: SHAPE_PACKED_WORD_COUNT,
            })
        );
    }

    #[test]
    fn collision_region_rejects_shape_tables_beyond_original_registry_capacity() {
        let mut world = PbfCollisionWorld::default();
        let mut words =
            Vec::with_capacity(1 + (MAX_REGISTERED_SHAPES + 1) * SHAPE_PACKED_WORD_COUNT);
        words.push((MAX_REGISTERED_SHAPES as u32 + 1) << REFERENCE_SHAPE_SHIFT);
        words.resize(1 + (MAX_REGISTERED_SHAPES + 1) * SHAPE_PACKED_WORD_COUNT, 0);

        assert_eq!(
            world.replace_region(IVec3::ZERO, UVec3::ONE, words),
            Err(CollisionError::TooManyShapes {
                maximum: MAX_REGISTERED_SHAPES,
                actual: MAX_REGISTERED_SHAPES + 1,
            })
        );
    }

    #[test]
    fn collision_region_validates_voxel_word_count_and_body_limit() {
        let mut world = PbfCollisionWorld::default();
        assert_eq!(
            world.replace_region(IVec3::ZERO, UVec3::ONE, Vec::new()),
            Err(CollisionError::VoxelDataTooShort {
                required: 1,
                actual: 0
            })
        );

        let bodies = (0..=REFERENCE_MAX_DYNAMIC_BODIES)
            .map(|_| PbfBodyAabb::new(Vec3::ZERO, Vec3::ONE, Vec3::ZERO).expect("valid body"))
            .collect();
        assert_eq!(
            world.set_bodies(bodies),
            Err(CollisionError::TooManyBodies {
                maximum: REFERENCE_MAX_DYNAMIC_BODIES,
                actual: REFERENCE_MAX_DYNAMIC_BODIES + 1
            })
        );
    }
}
