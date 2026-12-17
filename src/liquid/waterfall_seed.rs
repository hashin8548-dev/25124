//! Candidate CPU-side particle initialization for generated waterfall source blocks.
//!
//! This module deliberately does not enqueue particles or change runtime ownership. The
//! 16³ lattice is a geometric mapping candidate; density calibration and solver stability
//! must be demonstrated before a caller connects it to the live PBF spawn queue.

use bevy::prelude::*;

use super::{PbfParticleSeed, PbfPhase, REFERENCE_PARTICLE_SPACING_M};

/// Number of cell-centred particle samples along each source-block axis.
pub const WATERFALL_LATTICE_EDGE: usize = 16;

/// Candidate particle count for one 1 m³ source block.
pub const WATERFALL_SEEDS_PER_SOURCE_BLOCK: usize =
    WATERFALL_LATTICE_EDGE * WATERFALL_LATTICE_EDGE * WATERFALL_LATTICE_EDGE;

/// Geometric volume represented by one sample in the candidate 16³ lattice.
pub const WATERFALL_PARTICLE_VOLUME_M3: f64 = 1.0 / WATERFALL_SEEDS_PER_SOURCE_BLOCK as f64;

/// Largest solver-local integer coordinate for which every 1/32 m lattice coordinate remains
/// exactly representable in f32. A solver region should be rebased near its active volume.
const MAX_EXACT_LOCAL_COORDINATE: i64 = 524_287;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterfallSeedError {
    CoordinateDifferenceOverflow {
        axis: usize,
    },
    LocalCoordinateOutsidePrecisionWindow {
        axis: usize,
        coordinate: i64,
        maximum_absolute_coordinate: i64,
    },
}

impl std::fmt::Display for WaterfallSeedError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CoordinateDifferenceOverflow { axis } => {
                write!(
                    formatter,
                    "waterfall solver-local coordinate overflowed on axis {axis}"
                )
            }
            Self::LocalCoordinateOutsidePrecisionWindow {
                axis,
                coordinate,
                maximum_absolute_coordinate,
            } => write!(
                formatter,
                "waterfall solver-local coordinate {coordinate} on axis {axis} exceeds the exact f32 lattice range ±{maximum_absolute_coordinate}"
            ),
        }
    }
}

impl std::error::Error for WaterfallSeedError {}

/// Build the candidate 16³ cell-centred PBF seed lattice for one generated 1 m³ water block.
///
/// Both coordinates use absolute integer world-block units. The result is rebased into the
/// solver anchor's local coordinate space before conversion to f32; converting large absolute
/// world coordinates directly to f32 would lose the 0.0625 m particle spacing.
///
/// Seed order is deterministic with X varying fastest, then Z, then Y. Initial velocity is zero:
/// source-feature orientation is pattern metadata, not a measured fluid velocity.
///
/// This is a CPU reference mapping only. It does not prove rest-density calibration, startup
/// pressure, collision readiness, GPU upload, or persistent solver ownership.
pub fn waterfall_source_block_seeds(
    source_block_min_world: [i64; 3],
    solver_anchor_world: [i64; 3],
) -> Result<Vec<PbfParticleSeed>, WaterfallSeedError> {
    let mut local_min = [0_i64; 3];
    for axis in 0..3 {
        let coordinate = source_block_min_world[axis]
            .checked_sub(solver_anchor_world[axis])
            .ok_or(WaterfallSeedError::CoordinateDifferenceOverflow { axis })?;
        if coordinate.unsigned_abs() > MAX_EXACT_LOCAL_COORDINATE as u64 {
            return Err(WaterfallSeedError::LocalCoordinateOutsidePrecisionWindow {
                axis,
                coordinate,
                maximum_absolute_coordinate: MAX_EXACT_LOCAL_COORDINATE,
            });
        }
        local_min[axis] = coordinate;
    }

    let spacing = REFERENCE_PARTICLE_SPACING_M;
    let base = Vec3::new(
        local_min[0] as f32,
        local_min[1] as f32,
        local_min[2] as f32,
    );
    let mut seeds = Vec::with_capacity(WATERFALL_SEEDS_PER_SOURCE_BLOCK);

    for y in 0..WATERFALL_LATTICE_EDGE {
        for z in 0..WATERFALL_LATTICE_EDGE {
            for x in 0..WATERFALL_LATTICE_EDGE {
                let offset = Vec3::new(
                    (x as f32 + 0.5) * spacing,
                    (y as f32 + 0.5) * spacing,
                    (z as f32 + 0.5) * spacing,
                );
                seeds.push(PbfParticleSeed::new(
                    base + offset,
                    Vec3::ZERO,
                    PbfPhase::Water,
                ));
            }
        }
    }

    Ok(seeds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_block_maps_to_cell_centred_16_cube_and_one_cubic_metre() {
        let seeds =
            waterfall_source_block_seeds([1_000_000, -40, -1_000_000], [999_950, -64, -1_000_080])
                .expect("source block is inside the local precision window");

        assert_eq!(seeds.len(), WATERFALL_SEEDS_PER_SOURCE_BLOCK);
        assert_eq!(
            seeds.first().expect("first seed").position,
            Vec3::new(50.03125, 24.03125, 80.03125)
        );
        assert_eq!(
            seeds.last().expect("last seed").position,
            Vec3::new(50.96875, 24.96875, 80.96875)
        );
        assert!(
            seeds
                .iter()
                .all(|seed| { seed.phase == PbfPhase::Water && seed.velocity == Vec3::ZERO })
        );
        assert!(seeds.iter().all(|seed| {
            seed.position.cmple(Vec3::new(51.0, 25.0, 81.0)).all()
                && seed.position.cmpgt(Vec3::new(50.0, 24.0, 80.0)).all()
        }));
        assert_eq!(WATERFALL_PARTICLE_VOLUME_M3 * seeds.len() as f64, 1.0);
    }

    #[test]
    fn source_block_seed_order_is_stable_with_x_as_the_fastest_axis() {
        let first = waterfall_source_block_seeds([0, 0, 0], [0, 0, 0]).unwrap();
        let second = waterfall_source_block_seeds([0, 0, 0], [0, 0, 0]).unwrap();

        assert_eq!(first, second);
        assert_eq!(first[0].position, Vec3::splat(0.03125));
        assert_eq!(first[1].position, Vec3::new(0.09375, 0.03125, 0.03125));
        assert_eq!(
            first[WATERFALL_LATTICE_EDGE].position,
            Vec3::new(0.03125, 0.03125, 0.09375)
        );
        assert_eq!(
            first[WATERFALL_LATTICE_EDGE * WATERFALL_LATTICE_EDGE].position,
            Vec3::new(0.03125, 0.09375, 0.03125)
        );
    }

    #[test]
    fn adjacent_source_blocks_produce_disjoint_particle_lattices() {
        let left = waterfall_source_block_seeds([10, 4, -2], [10, 4, -2]).unwrap();
        let right = waterfall_source_block_seeds([11, 4, -2], [10, 4, -2]).unwrap();

        assert_eq!(
            left.last().expect("left block last sample").position.x,
            0.96875
        );
        assert_eq!(
            right.first().expect("right block first sample").position.x,
            1.03125
        );
        assert_eq!(
            left.len() + right.len(),
            2 * WATERFALL_SEEDS_PER_SOURCE_BLOCK
        );
    }

    #[test]
    fn large_absolute_coordinates_are_rebased_before_f32_conversion() {
        let translated = waterfall_source_block_seeds(
            [
                9_000_000_000_000_008,
                -8_000_000_000_000_004,
                7_000_000_000_000_012,
            ],
            [
                9_000_000_000_000_000,
                -8_000_000_000_000_000,
                7_000_000_000_000_000,
            ],
        )
        .unwrap();
        let local = waterfall_source_block_seeds([8, -4, 12], [0, 0, 0]).unwrap();

        assert_eq!(translated, local);
    }

    #[test]
    fn source_block_rejects_coordinate_overflow_and_lossy_local_precision() {
        assert_eq!(
            waterfall_source_block_seeds([i64::MAX, 0, 0], [i64::MIN, 0, 0]),
            Err(WaterfallSeedError::CoordinateDifferenceOverflow { axis: 0 })
        );
        assert_eq!(
            waterfall_source_block_seeds([524_288, 0, 0], [0, 0, 0]),
            Err(WaterfallSeedError::LocalCoordinateOutsidePrecisionWindow {
                axis: 0,
                coordinate: 524_288,
                maximum_absolute_coordinate: MAX_EXACT_LOCAL_COORDINATE,
            })
        );
    }

    #[test]
    fn precision_window_boundary_keeps_the_full_lattice_step_exact() {
        let seeds = waterfall_source_block_seeds([524_287, 0, 0], [0, 0, 0]).unwrap();
        assert_eq!(seeds.first().expect("first seed").position.x, 524_287.03125);
        assert_eq!(seeds.last().expect("last seed").position.x, 524_287.96875);
    }
}
