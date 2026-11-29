use std::fmt;

use bevy::{
    math::{DVec3, Vec3},
    prelude::Resource,
};

use super::{GridCoord, GridCoordinateOverflow, GridRegionCoord};

const I64_MIN_AS_F64: f64 = -9_223_372_036_854_775_808.0;
const I64_MAX_EXCLUSIVE_AS_F64: f64 = 9_223_372_036_854_775_808.0;

/// Validated, uniform grid in absolute world coordinates.
///
/// The configured origin is the minimum-corner lattice point for cell [0, 0, 0].
/// Cell coordinates are calculated from (absolute_position - origin) / cell_size.
#[derive(Clone, Copy, Debug, PartialEq, Resource)]
pub struct GridSpec {
    cell_size_world_units: f64,
    origin_absolute_world_units: DVec3,
}

/// Axis-aligned bounds of a cell. The maximum corner is exclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridCellBounds {
    pub min: DVec3,
    pub max_exclusive: DVec3,
}

/// Errors returned by validated grid-space calculations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GridError {
    InvalidCellSize,
    InvalidRegionSize,
    NonFiniteGridOrigin,
    NonFiniteWorldPosition,
    CoordinateOutOfRange { axis: usize },
    CoordinateOverflow,
    WorldPositionOutOfRange { axis: usize },
    WorldPositionPrecisionExhausted { axis: usize },
}

impl fmt::Display for GridError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCellSize => {
                formatter.write_str("grid cell size must be positive and finite")
            }
            Self::InvalidRegionSize => {
                formatter.write_str("grid region size must be positive and finite")
            }
            Self::NonFiniteGridOrigin => formatter.write_str("absolute grid origin must be finite"),
            Self::NonFiniteWorldPosition => formatter.write_str("world position must be finite"),
            Self::CoordinateOutOfRange { axis } => {
                write!(
                    formatter,
                    "grid coordinate on axis {axis} exceeds the i64 range"
                )
            }
            Self::CoordinateOverflow => {
                formatter.write_str("grid coordinate arithmetic overflowed")
            }
            Self::WorldPositionOutOfRange { axis } => {
                write!(
                    formatter,
                    "world-space cell position on axis {axis} is not finite"
                )
            }
            Self::WorldPositionPrecisionExhausted { axis } => write!(
                formatter,
                "f64 precision cannot represent distinct cell bounds on axis {axis}"
            ),
        }
    }
}

impl std::error::Error for GridError {}

impl From<GridCoordinateOverflow> for GridError {
    fn from(_: GridCoordinateOverflow) -> Self {
        Self::CoordinateOverflow
    }
}

impl GridSpec {
    /// Creates a grid with a positive finite cell size and finite absolute origin.
    pub fn new(
        cell_size_world_units: f64,
        origin_absolute_world_units: DVec3,
    ) -> Result<Self, GridError> {
        if !cell_size_world_units.is_finite() || cell_size_world_units <= 0.0 {
            return Err(GridError::InvalidCellSize);
        }
        if !origin_absolute_world_units.is_finite() {
            return Err(GridError::NonFiniteGridOrigin);
        }

        Ok(Self {
            cell_size_world_units,
            origin_absolute_world_units,
        })
    }

    pub const fn cell_size_world_units(self) -> f64 {
        self.cell_size_world_units
    }

    pub const fn origin_absolute_world_units(self) -> DVec3 {
        self.origin_absolute_world_units
    }

    /// Finds the cell containing an absolute world-space position.
    ///
    /// Mathematical floor is applied independently on each axis. Positions just below
    /// zero therefore belong to cell -1. An exact boundary belongs to the positive-side cell.
    pub fn world_to_cell(self, absolute_world_position: DVec3) -> Result<GridCoord, GridError> {
        if !absolute_world_position.is_finite() {
            return Err(GridError::NonFiniteWorldPosition);
        }

        let relative = absolute_world_position - self.origin_absolute_world_units;
        let mut coordinates = [0_i64; 3];
        for (axis, coordinate) in coordinates.iter_mut().enumerate() {
            let scaled = relative[axis] / self.cell_size_world_units;
            if !scaled.is_finite() {
                return Err(GridError::CoordinateOutOfRange { axis });
            }
            *coordinate = checked_floor_to_i64(scaled, axis)?;
        }

        Ok(GridCoord::from_array(coordinates))
    }

    /// Finds the coarse absolute-world region containing a position.
    ///
    /// Region coordinates use the configured absolute grid origin and an independent
    /// positive region width. This supports spatial hierarchies without conflating their
    /// scale with the base cell size.
    pub fn world_to_region(
        self,
        absolute_world_position: DVec3,
        region_size_world_units: f64,
    ) -> Result<GridRegionCoord, GridError> {
        if !region_size_world_units.is_finite() || region_size_world_units <= 0.0 {
            return Err(GridError::InvalidRegionSize);
        }
        if !absolute_world_position.is_finite() {
            return Err(GridError::NonFiniteWorldPosition);
        }

        let relative = absolute_world_position - self.origin_absolute_world_units;
        let mut coordinates = [0_i64; 3];
        for (axis, coordinate) in coordinates.iter_mut().enumerate() {
            let scaled = relative[axis] / region_size_world_units;
            if !scaled.is_finite() {
                return Err(GridError::CoordinateOutOfRange { axis });
            }
            *coordinate = checked_floor_to_i64(scaled, axis)?;
        }

        Ok(GridRegionCoord::new(
            coordinates[0],
            coordinates[1],
            coordinates[2],
        ))
    }

    /// Converts a rebased local simulation position into an absolute grid coordinate.
    ///
    /// This follows the existing project convention:
    /// absolute_position = WorldOrigin.0 + local_transform.translation.
    /// Callers must provide the current absolute WorldOrigin; a local Transform alone
    /// is not stable across a rebase.
    pub fn world_to_cell_from_local(
        self,
        local_position: Vec3,
        world_origin_absolute: DVec3,
    ) -> Result<GridCoord, GridError> {
        if !local_position.is_finite() || !world_origin_absolute.is_finite() {
            return Err(GridError::NonFiniteWorldPosition);
        }

        self.world_to_cell(world_origin_absolute + local_position.as_dvec3())
    }

    /// Returns the absolute minimum corner of a cell.
    ///
    /// This also verifies that f64 can represent a distinct upper boundary for the cell.
    pub fn cell_min_corner(self, cell: GridCoord) -> Result<DVec3, GridError> {
        self.cell_bounds(cell).map(|bounds| bounds.min)
    }

    /// Returns the absolute center of a cell.
    ///
    /// An error is returned when f64 cannot represent a point strictly inside the cell.
    pub fn cell_center(self, cell: GridCoord) -> Result<DVec3, GridError> {
        let bounds = self.cell_bounds(cell)?;
        let center = bounds.min + DVec3::splat(self.cell_size_world_units * 0.5);

        for axis in 0..3 {
            if center[axis] <= bounds.min[axis] || center[axis] >= bounds.max_exclusive[axis] {
                return Err(GridError::WorldPositionPrecisionExhausted { axis });
            }
        }

        Ok(center)
    }

    /// Returns a cell's absolute world-space bounds with a half-open upper boundary.
    pub fn cell_bounds(self, cell: GridCoord) -> Result<GridCellBounds, GridError> {
        let min = self.cell_position(cell, 0.0)?;
        let max_exclusive = self.cell_position(cell, self.cell_size_world_units)?;

        for axis in 0..3 {
            if max_exclusive[axis] <= min[axis] {
                return Err(GridError::WorldPositionPrecisionExhausted { axis });
            }
        }

        Ok(GridCellBounds { min, max_exclusive })
    }

    /// Snaps an absolute world-space position to the nearest grid lattice point.
    ///
    /// Half-way ties are rounded away from zero relative to the configured grid origin.
    /// This is intentionally distinct from world_to_cell, which uses floor and returns
    /// the cell containing the position.
    pub fn snap_world_position(self, absolute_world_position: DVec3) -> Result<DVec3, GridError> {
        if !absolute_world_position.is_finite() {
            return Err(GridError::NonFiniteWorldPosition);
        }

        let relative = absolute_world_position - self.origin_absolute_world_units;
        let mut coordinates = [0_i64; 3];
        for (axis, coordinate) in coordinates.iter_mut().enumerate() {
            let scaled = relative[axis] / self.cell_size_world_units;
            if !scaled.is_finite() {
                return Err(GridError::CoordinateOutOfRange { axis });
            }
            *coordinate = checked_round_to_i64(scaled, axis)?;
        }

        self.cell_min_corner(GridCoord::from_array(coordinates))
    }

    fn cell_position(self, cell: GridCoord, offset: f64) -> Result<DVec3, GridError> {
        let coordinates = cell.to_array();
        let mut position = [0.0_f64; 3];

        for axis in 0..3 {
            let coordinate_as_f64 = coordinates[axis] as f64;
            if coordinate_as_f64 as i128 != i128::from(coordinates[axis]) {
                return Err(GridError::WorldPositionPrecisionExhausted { axis });
            }

            let value = self.origin_absolute_world_units[axis]
                + coordinate_as_f64 * self.cell_size_world_units
                + offset;
            if !value.is_finite() {
                return Err(GridError::WorldPositionOutOfRange { axis });
            }
            position[axis] = value;
        }

        Ok(DVec3::from_array(position))
    }
}

fn checked_floor_to_i64(value: f64, axis: usize) -> Result<i64, GridError> {
    checked_integral_to_i64(value.floor(), axis)
}

fn checked_round_to_i64(value: f64, axis: usize) -> Result<i64, GridError> {
    checked_integral_to_i64(value.round(), axis)
}

fn checked_integral_to_i64(value: f64, axis: usize) -> Result<i64, GridError> {
    if !value.is_finite() || !(I64_MIN_AS_F64..I64_MAX_EXCLUSIVE_AS_F64).contains(&value) {
        return Err(GridError::CoordinateOutOfRange { axis });
    }

    Ok(value as i64)
}

#[cfg(test)]
mod tests {
    use bevy::math::{DVec3, Vec3};

    use super::{GridCellBounds, GridError, GridSpec};
    use crate::grid::{GridCoord, GridRegionCoord};

    fn grid() -> GridSpec {
        GridSpec::new(0.25, DVec3::ZERO).unwrap()
    }

    fn assert_vec3_close(actual: DVec3, expected: DVec3) {
        let tolerance = 1.0e-12;
        for axis in 0..3 {
            assert!(
                (actual[axis] - expected[axis]).abs() <= tolerance,
                "axis {axis}: expected {}, got {}",
                expected[axis],
                actual[axis]
            );
        }
    }

    #[test]
    fn world_regions_use_signed_absolute_coordinates_and_independent_scale() {
        let spec = GridSpec::new(0.25, DVec3::new(10.0, -2.0, 4.0)).unwrap();
        assert_eq!(
            spec.world_to_region(DVec3::new(9.9, 30.0, 3.9), 32.0)
                .unwrap(),
            GridRegionCoord::new(-1, 1, -1)
        );
        assert_eq!(
            spec.world_to_region(DVec3::new(42.0, -2.0, 36.0), 32.0)
                .unwrap(),
            GridRegionCoord::new(1, 0, 1)
        );
    }

    #[test]
    fn world_region_lookup_rejects_invalid_sizes_and_positions() {
        let spec = grid();
        for size in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                spec.world_to_region(DVec3::ZERO, size).unwrap_err(),
                GridError::InvalidRegionSize
            );
        }
        assert_eq!(
            spec.world_to_region(DVec3::splat(f64::NAN), 32.0)
                .unwrap_err(),
            GridError::NonFiniteWorldPosition
        );
    }

    #[test]
    fn positive_and_negative_positions_map_to_integer_cells() {
        assert_eq!(
            grid().world_to_cell(DVec3::new(0.25, 0.5, 0.75)).unwrap(),
            GridCoord::new(1, 2, 3)
        );
        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(-0.25, -0.5, -0.75))
                .unwrap(),
            GridCoord::new(-1, -2, -3)
        );
        assert_eq!(grid().world_to_cell(DVec3::ZERO).unwrap(), GridCoord::ZERO);
    }

    #[test]
    fn exact_boundaries_belong_to_the_cell_on_the_positive_side() {
        assert_eq!(
            grid().world_to_cell(DVec3::new(0.25, -0.25, 0.0)).unwrap(),
            GridCoord::new(1, -1, 0)
        );
        assert_eq!(
            grid().world_to_cell(DVec3::new(-0.5, 0.5, 1.0)).unwrap(),
            GridCoord::new(-2, 2, 4)
        );
    }

    #[test]
    fn positions_immediately_before_and_after_boundaries_are_deterministic() {
        let epsilon = f64::EPSILON;

        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(0.25 - epsilon, 0.25 + epsilon, 0.0))
                .unwrap(),
            GridCoord::new(0, 1, 0)
        );
        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(-0.25 - epsilon, -0.25 + epsilon, 0.0))
                .unwrap(),
            GridCoord::new(-2, -1, 0)
        );
        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(-epsilon, epsilon, 0.0))
                .unwrap(),
            GridCoord::new(-1, 0, 0)
        );
    }

    #[test]
    fn cell_corners_centers_and_half_open_bounds_have_explicit_semantics() {
        let cell = GridCoord::new(-1, 2, 0);
        let spec = grid();

        assert_vec3_close(
            spec.cell_min_corner(cell).unwrap(),
            DVec3::new(-0.25, 0.5, 0.0),
        );
        assert_vec3_close(
            spec.cell_center(cell).unwrap(),
            DVec3::new(-0.125, 0.625, 0.125),
        );
        assert_eq!(
            spec.cell_bounds(cell).unwrap(),
            GridCellBounds {
                min: DVec3::new(-0.25, 0.5, 0.0),
                max_exclusive: DVec3::new(0.0, 0.75, 0.25),
            }
        );
    }

    #[test]
    fn snapping_uses_nearest_lattice_point_and_ties_round_away_from_zero() {
        let snapped = grid()
            .snap_world_position(DVec3::new(0.12, 0.13, -0.12))
            .unwrap();
        assert_vec3_close(snapped, DVec3::new(0.0, 0.25, 0.0));

        assert_vec3_close(
            grid()
                .snap_world_position(DVec3::new(0.125, -0.125, 0.375))
                .unwrap(),
            DVec3::new(0.25, -0.25, 0.5),
        );
    }

    #[test]
    fn configured_absolute_origin_offsets_all_three_axes() {
        let spec = GridSpec::new(0.25, DVec3::new(10.0, -2.0, 4.0)).unwrap();

        assert_eq!(
            spec.world_to_cell(DVec3::new(10.25, -2.25, 4.5)).unwrap(),
            GridCoord::new(1, -1, 2)
        );
        assert_vec3_close(
            spec.cell_center(GridCoord::ZERO).unwrap(),
            DVec3::new(10.125, -1.875, 4.125),
        );
    }

    #[test]
    fn invalid_cell_sizes_and_grid_origins_are_rejected() {
        for size in [0.0, -0.25, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                GridSpec::new(size, DVec3::ZERO).unwrap_err(),
                GridError::InvalidCellSize
            );
        }
        assert_eq!(
            GridSpec::new(0.25, DVec3::new(f64::NAN, 0.0, 0.0)).unwrap_err(),
            GridError::NonFiniteGridOrigin
        );
    }

    #[test]
    fn non_finite_world_positions_are_rejected() {
        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(f64::NAN, 0.0, 0.0))
                .unwrap_err(),
            GridError::NonFiniteWorldPosition
        );
        assert_eq!(
            grid()
                .snap_world_position(DVec3::new(0.0, f64::INFINITY, 0.0))
                .unwrap_err(),
            GridError::NonFiniteWorldPosition
        );
        assert!(
            grid()
                .world_to_cell_from_local(Vec3::new(f32::NAN, 0.0, 0.0), DVec3::ZERO)
                .is_err()
        );
    }

    #[test]
    fn large_positions_are_supported_until_the_i64_cell_range_is_exceeded() {
        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(1.0e12, -1.0e12, 0.0))
                .unwrap(),
            GridCoord::new(4_000_000_000_000, -4_000_000_000_000, 0)
        );
        assert_eq!(
            grid()
                .world_to_cell(DVec3::new(3.0e18, 0.0, 0.0))
                .unwrap_err(),
            GridError::CoordinateOutOfRange { axis: 0 }
        );
    }

    #[test]
    fn cell_bounds_and_corners_report_when_f64_cannot_represent_a_cell_width() {
        let spec = grid();
        assert!(matches!(
            spec.cell_bounds(GridCoord::new(i64::MAX, 0, 0)),
            Err(GridError::WorldPositionPrecisionExhausted { axis: 0 })
        ));
        assert!(matches!(
            spec.cell_min_corner(GridCoord::new(i64::MAX, 0, 0)),
            Err(GridError::WorldPositionPrecisionExhausted { axis: 0 })
        ));

        let wider_grid = GridSpec::new(512.0, DVec3::ZERO).unwrap();
        assert!(matches!(
            wider_grid.cell_bounds(GridCoord::new(9_007_199_254_740_993, 0, 0)),
            Err(GridError::WorldPositionPrecisionExhausted { axis: 0 })
        ));
    }

    #[test]
    fn cell_identity_is_unchanged_by_floating_origin_rebasing() {
        let spec = grid();
        let absolute_position = DVec3::new(1234.375, -98.625, 4.125);
        let original_origin = DVec3::ZERO;
        let local_before = absolute_position.as_vec3();
        let before = spec
            .world_to_cell_from_local(local_before, original_origin)
            .unwrap();

        let rebase_shift = Vec3::new(8192.0, -4096.0, 2048.0);
        let local_after = local_before - rebase_shift;
        let origin_after = original_origin + rebase_shift.as_dvec3();
        let after = spec
            .world_to_cell_from_local(local_after, origin_after)
            .unwrap();

        assert_eq!(before, after);
        assert_eq!(spec.world_to_cell(absolute_position).unwrap(), before);
    }
}
