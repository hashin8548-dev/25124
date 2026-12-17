use bevy::math::DVec3;

use super::{BlockPosition, CollisionShape, UnitBox};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CapsuleOverlapError {
    NonFinitePlayerCenter,
    InvalidRadius,
    InvalidHeight,
    InvalidCollisionBounds,
    InvalidCollisionShape(String),
}

impl std::fmt::Display for CapsuleOverlapError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFinitePlayerCenter => {
                formatter.write_str("player capsule center must be finite")
            }
            Self::InvalidRadius => {
                formatter.write_str("player capsule radius must be positive and finite")
            }
            Self::InvalidHeight => formatter
                .write_str("player capsule total height must be finite and at least its diameter"),
            Self::InvalidCollisionBounds => formatter.write_str(
                "block collision bounds overflow or cannot preserve one-metre coordinate precision",
            ),
            Self::InvalidCollisionShape(message) => {
                write!(formatter, "invalid block collision shape: {message}")
            }
        }
    }
}

impl std::error::Error for CapsuleOverlapError {}

/// Tests a vertical player capsule against the registered collision geometry of one block.
///
/// center_absolute and the configured capsule dimensions are in metres. Block positions use
/// the canonical one-metre voxel lattice and UnitBox coordinates are normalized to that cell.
/// A tangential contact is treated as overlap so placement cannot insert a collider directly
/// against the player's current collision boundary.
pub fn capsule_overlaps_collision_shape(
    center_absolute: DVec3,
    radius_m: f64,
    height_m: f64,
    block_position: BlockPosition,
    shape: &CollisionShape,
) -> Result<bool, CapsuleOverlapError> {
    if !center_absolute.is_finite() {
        return Err(CapsuleOverlapError::NonFinitePlayerCenter);
    }
    if !radius_m.is_finite() || radius_m <= 0.0 {
        return Err(CapsuleOverlapError::InvalidRadius);
    }
    // Halving avoids overflowing `2 * radius` for otherwise finite dimensions.
    if !height_m.is_finite() || height_m * 0.5 < radius_m {
        return Err(CapsuleOverlapError::InvalidHeight);
    }

    shape
        .validate()
        .map_err(CapsuleOverlapError::InvalidCollisionShape)?;

    let full_cube = UnitBox {
        min: [0.0; 3],
        max: [1.0; 3],
    };
    match shape {
        CollisionShape::None => Ok(false),
        CollisionShape::FullCube => unit_box_intersects_capsule(
            center_absolute,
            radius_m,
            height_m,
            block_position,
            &full_cube,
        ),
        CollisionShape::Boxes { boxes } => {
            for shape in boxes {
                if unit_box_intersects_capsule(
                    center_absolute,
                    radius_m,
                    height_m,
                    block_position,
                    shape,
                )? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

fn unit_box_intersects_capsule(
    center: DVec3,
    radius: f64,
    height: f64,
    position: BlockPosition,
    shape: &UnitBox,
) -> Result<bool, CapsuleOverlapError> {
    // A vertical capsule is the Minkowski sum of this line segment and a sphere of radius r.
    // This reduces exact capsule/AABB intersection to the Euclidean distance from the
    // segment to the AABB, without approximating the capsule as a box or sphere.
    let half_segment = (height * 0.5 - radius).max(0.0);
    let segment_min_y = center.y - half_segment;
    let segment_max_y = center.y + half_segment;
    if !segment_min_y.is_finite() || !segment_max_y.is_finite() {
        return Err(CapsuleOverlapError::InvalidHeight);
    }

    let (min_x, max_x) = block_axis_bounds(position.x, shape.min[0], shape.max[0])?;
    let (min_y, max_y) = block_axis_bounds(i64::from(position.y), shape.min[1], shape.max[1])?;
    let (min_z, max_z) = block_axis_bounds(position.z, shape.min[2], shape.max[2])?;

    let gap_x = axis_gap(center.x, min_x, max_x);
    let gap_y = if segment_max_y < min_y {
        min_y - segment_max_y
    } else if segment_min_y > max_y {
        segment_min_y - max_y
    } else {
        0.0
    };
    let gap_z = axis_gap(center.z, min_z, max_z);

    const TOUCH_TOLERANCE_M: f64 = 1.0e-9;
    let allowed_distance = radius + TOUCH_TOLERANCE_M;
    // hypot is scaled internally, unlike squaring each gap (which can overflow to inf and
    // accidentally turn `inf <= inf` into a false positive for extreme finite inputs).
    let distance = gap_x.hypot(gap_y).hypot(gap_z);
    Ok(distance <= allowed_distance)
}

fn block_axis_bounds(
    origin: i64,
    local_min: f32,
    local_max: f32,
) -> Result<(f64, f64), CapsuleOverlapError> {
    const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;

    let next = origin
        .checked_add(1)
        .ok_or(CapsuleOverlapError::InvalidCollisionBounds)?;

    // Validate the raw integer cell before casting: beyond 2^53, adjacent integer
    // coordinates can round to a two-metre interval instead of a one-metre cell.
    if origin < -MAX_EXACT_INTEGER_COORDINATE
        || origin > MAX_EXACT_INTEGER_COORDINATE
        || next < -MAX_EXACT_INTEGER_COORDINATE
        || next > MAX_EXACT_INTEGER_COORDINATE
    {
        return Err(CapsuleOverlapError::InvalidCollisionBounds);
    }

    let origin_f64 = origin as f64;
    let next_f64 = next as f64;
    if !origin_f64.is_finite() || next_f64 <= origin_f64 {
        return Err(CapsuleOverlapError::InvalidCollisionBounds);
    }

    let local_min_f64 = f64::from(local_min);
    let local_max_f64 = f64::from(local_max);
    let minimum = origin_f64 + local_min_f64;
    let maximum = origin_f64 + local_max_f64;
    if !minimum.is_finite()
        || !maximum.is_finite()
        || minimum >= maximum
        || minimum - origin_f64 != local_min_f64
        || maximum - origin_f64 != local_max_f64
    {
        return Err(CapsuleOverlapError::InvalidCollisionBounds);
    }
    Ok((minimum, maximum))
}

fn axis_gap(point: f64, minimum: f64, maximum: f64) -> f64 {
    if point < minimum {
        minimum - point
    } else if point > maximum {
        point - maximum
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use bevy::math::DVec3;

    use crate::voxel::{BlockPosition, CollisionShape, UnitBox};

    use super::{CapsuleOverlapError, capsule_overlaps_collision_shape};

    const BLOCK: BlockPosition = BlockPosition { x: 0, y: 0, z: 0 };

    #[test]
    fn full_cube_overlap_uses_the_configured_vertical_capsule() {
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(0.5, 1.0, 0.5),
                0.32,
                2.0,
                BLOCK,
                &CollisionShape::FullCube,
            )
            .unwrap()
        );

        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(0.5, 2.01, 0.5),
                0.32,
                2.0,
                BLOCK,
                &CollisionShape::FullCube,
            )
            .unwrap()
        );
    }

    #[test]
    fn partial_boxes_use_their_exact_registered_extents() {
        let partial = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.25, 0.0, 0.25], [0.75, 0.5, 0.75]).unwrap()],
        };

        assert!(
            capsule_overlaps_collision_shape(DVec3::new(0.5, 0.9, 0.5), 0.2, 1.8, BLOCK, &partial,)
                .unwrap()
        );

        // The capsule is outside the box by 0.25 m, greater than its 0.2 m radius.
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(0.0, 0.9, 0.5),
                0.2,
                1.8,
                BLOCK,
                &partial,
            )
            .unwrap()
        );
    }

    #[test]
    fn separated_partial_collision_boxes_do_not_create_false_placement_blocks() {
        let separated = CollisionShape::Boxes {
            boxes: vec![
                UnitBox::new([0.0, 0.0, 0.0], [0.2, 0.4, 0.2]).unwrap(),
                UnitBox::new([0.8, 0.0, 0.8], [1.0, 0.4, 1.0]).unwrap(),
            ],
        };

        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(0.5, 0.9, 0.5),
                0.2,
                1.8,
                BLOCK,
                &separated,
            )
            .unwrap()
        );
    }

    #[test]
    fn collision_none_is_always_placeable_at_the_same_cell() {
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(0.5, 0.5, 0.5),
                0.32,
                2.0,
                BLOCK,
                &CollisionShape::None,
            )
            .unwrap()
        );
    }

    #[test]
    fn touching_the_capsule_boundary_is_rejected_as_overlap() {
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(0.5, 2.0, 0.5),
                0.32,
                2.0,
                BLOCK,
                &CollisionShape::FullCube,
            )
            .unwrap()
        );
    }

    #[test]
    fn negative_block_coordinates_preserve_the_same_overlap_geometry() {
        let block = BlockPosition {
            x: -17,
            y: -4,
            z: -33,
        };
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(-16.5, -3.0, -32.5),
                0.32,
                2.0,
                block,
                &CollisionShape::FullCube,
            )
            .unwrap()
        );
    }

    #[test]
    fn touching_adjacent_partial_boxes_at_face_edge_and_corner_is_overlap() {
        let adjacent = CollisionShape::Boxes {
            boxes: vec![
                UnitBox::new([0.0, 0.0, 0.0], [0.5, 1.0, 1.0]).unwrap(),
                UnitBox::new([0.5, 0.0, 0.0], [1.0, 1.0, 1.0]).unwrap(),
            ],
        };
        assert!(capsule_overlaps_collision_shape(
            DVec3::new(1.5, 0.5, 0.5),
            0.5,
            1.0,
            BLOCK,
            &adjacent,
        ).unwrap());

        let corner = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.0, 0.0, 0.0], [0.5, 0.5, 0.5]).unwrap()],
        };
        // sqrt(0.3² + 0.4²) == 0.5: tangential edge/corner contact is blocked.
        assert!(
            capsule_overlaps_collision_shape(DVec3::new(0.8, 0.9, 0.25), 0.5, 1.0, BLOCK, &corner,)
                .unwrap()
        );
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(0.81, 0.9, 0.25),
                0.5,
                1.0,
                BLOCK,
                &corner,
            )
            .unwrap()
        );
    }

    #[test]
    fn touching_partial_boxes_across_negative_block_boundary_is_consistent() {
        let block = BlockPosition { x: -1, y: 0, z: 0 };
        let partial = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.5, 0.0, 0.0], [1.0, 1.0, 1.0]).unwrap()],
        };
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(0.25, 0.5, 0.5),
                0.25,
                1.0,
                block,
                &partial,
            )
            .unwrap()
        );
    }

    #[test]
    fn positive_partial_boxes_touch_exactly_across_source_chunk_seam() {
        // X=15 and X=16 belong to adjacent positive source chunks.
        let left_block = BlockPosition { x: 15, y: 24, z: 8 };
        let right_block = BlockPosition { x: 16, y: 24, z: 8 };
        assert_eq!(left_block.x.div_euclid(16), 0);
        assert_eq!(right_block.x.div_euclid(16), 1);

        let left = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.5, 0.0, 0.0], [1.0, 1.0, 1.0]).unwrap()],
        };
        let right = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.0, 0.0, 0.0], [0.5, 1.0, 1.0]).unwrap()],
        };

        // The partial boxes meet at X=16. A capsule tangent to that plane overlaps
        // either registered child, but a capsule beyond the right child's far face does not.
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(16.25, 24.5, 8.5),
                0.25,
                1.0,
                left_block,
                &left,
            )
            .unwrap()
        );
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(16.25, 24.5, 8.5),
                0.25,
                1.0,
                right_block,
                &right,
            )
            .unwrap()
        );
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(16.7501, 24.5, 8.5),
                0.25,
                1.0,
                right_block,
                &right,
            )
            .unwrap()
        );
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(16.7501, 24.5, 8.5),
                0.25,
                1.0,
                left_block,
                &left,
            )
            .unwrap()
        );
    }

    #[test]
    fn negative_compound_boxes_touch_at_face_edge_and_corner_across_source_chunk_seam() {
        // X=-17 belongs to source chunk -2 and X=-16 belongs to source chunk -1.
        // Both boxes meet at the exact negative-coordinate chunk plane X=-16.
        let left_block = BlockPosition {
            x: -17,
            y: -4,
            z: -33,
        };
        let right_block = BlockPosition {
            x: -16,
            y: -4,
            z: -33,
        };
        assert_eq!(left_block.x.div_euclid(16), -2);
        assert_eq!(right_block.x.div_euclid(16), -1);

        let left_compound = CollisionShape::Boxes {
            boxes: vec![
                // An unrelated disconnected child verifies that the compound remains a set,
                // not an enclosing block-sized hull.
                UnitBox::new([0.0, 0.0, 0.0], [0.25, 0.25, 0.25]).unwrap(),
                UnitBox::new([0.5, 0.5, 0.5], [1.0, 1.0, 1.0]).unwrap(),
            ],
        };
        let right_compound = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.0, 0.5, 0.5], [0.5, 1.0, 1.0]).unwrap()],
        };

        // Face tangency to the left chunk's final cell and the right chunk's first cell.
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(-15.75, -3.25, -32.25),
                0.25,
                0.5,
                left_block,
                &left_compound,
            )
            .unwrap()
        );
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(-16.25, -3.25, -32.25),
                0.25,
                0.5,
                right_block,
                &right_compound,
            )
            .unwrap()
        );

        // Edge tangency has orthogonal X/Y gaps of 0.4 m and 0.3 m.
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(-15.6, -2.7, -32.25),
                0.5,
                1.0,
                left_block,
                &left_compound,
            )
            .unwrap()
        );

        // Three-axis corner tangency: (2/3)^2 + (2/3)^2 + (1/3)^2 = 1.
        assert!(
            capsule_overlaps_collision_shape(
                DVec3::new(-16.0 + 2.0 / 3.0, -3.0 + 2.0 / 3.0, -32.0 + 1.0 / 3.0,),
                1.0,
                2.0,
                left_block,
                &left_compound,
            )
            .unwrap()
        );
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(
                    -16.0 + 2.0 / 3.0 + 1.0e-5,
                    -3.0 + 2.0 / 3.0,
                    -32.0 + 1.0 / 3.0,
                ),
                1.0,
                2.0,
                left_block,
                &left_compound,
            )
            .unwrap()
        );
    }

    #[test]
    fn extreme_finite_separation_does_not_overflow_into_a_false_overlap() {
        assert!(
            !capsule_overlaps_collision_shape(
                DVec3::new(f64::MAX, 0.5, 0.5),
                f64::MAX * 0.5,
                f64::MAX,
                BLOCK,
                &CollisionShape::FullCube,
            )
            .unwrap()
        );
    }

    #[test]
    fn unrepresentable_block_bounds_fail_closed() {
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::new(i64::MAX as f64, 0.5, 0.5),
                0.32,
                2.0,
                BlockPosition {
                    x: i64::MAX,
                    y: 0,
                    z: 0
                },
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::InvalidCollisionBounds)
        );
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::new((1_i64 << 54) as f64, 0.5, 0.5),
                0.32,
                2.0,
                BlockPosition {
                    x: 1_i64 << 54,
                    y: 0,
                    z: 0
                },
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::InvalidCollisionBounds)
        );
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::new(i64::MIN as f64, 0.5, 0.5),
                0.32,
                2.0,
                BlockPosition {
                    x: i64::MIN,
                    y: 0,
                    z: 0
                },
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::InvalidCollisionBounds)
        );
    }

    #[test]
    fn two_to_the_53_plus_two_bounds_fail_closed_on_both_sides() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;
        let cases = [
            (
                MAX_EXACT_INTEGER_COORDINATE + 2,
                (MAX_EXACT_INTEGER_COORDINATE + 4) as f64,
            ),
            (
                -MAX_EXACT_INTEGER_COORDINATE - 2,
                -(MAX_EXACT_INTEGER_COORDINATE as f64),
            ),
        ];

        for (block_x, center_x) in cases {
            // The capsule is one metre beyond the true cell, but the prior f64 conversion
            // widened that cell to two metres and reported a false overlap.
            assert_eq!(
                capsule_overlaps_collision_shape(
                    DVec3::new(center_x, 0.5, 0.5),
                    0.32,
                    2.0,
                    BlockPosition {
                        x: block_x,
                        y: 0,
                        z: 0,
                    },
                    &CollisionShape::FullCube,
                ),
                Err(CapsuleOverlapError::InvalidCollisionBounds)
            );
        }
    }

    #[test]
    fn partial_bounds_that_round_to_a_full_metre_fail_closed() {
        const MAX_EXACT_INTEGER_COORDINATE: i64 = 1_i64 << 53;
        let partial = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.0, 0.0, 0.0], [0.5, 1.0, 1.0]).unwrap()],
        };

        // At this origin, the 0.5 m upper bound rounds up to 1.0 m. It remains
        // distinct from the lower bound, so a min < max check alone misses the widening.
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::new(MAX_EXACT_INTEGER_COORDINATE as f64, 0.5, 0.5),
                0.32,
                2.0,
                BlockPosition {
                    x: MAX_EXACT_INTEGER_COORDINATE - 1,
                    y: 0,
                    z: 0,
                },
                &partial,
            ),
            Err(CapsuleOverlapError::InvalidCollisionBounds)
        );
    }

    #[test]
    fn invalid_capsule_or_collision_dimensions_fail_closed() {
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::ZERO,
                0.0,
                2.0,
                BLOCK,
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::InvalidRadius)
        );
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::ZERO,
                0.32,
                0.5,
                BLOCK,
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::InvalidHeight)
        );
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::new(f64::NAN, 0.0, 0.0),
                0.32,
                2.0,
                BLOCK,
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::NonFinitePlayerCenter)
        );
        assert_eq!(
            capsule_overlaps_collision_shape(
                DVec3::new(0.5, f64::MAX, 0.5),
                0.25,
                f64::MAX,
                BLOCK,
                &CollisionShape::FullCube,
            ),
            Err(CapsuleOverlapError::InvalidHeight)
        );
    }
}
