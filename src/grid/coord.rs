use std::fmt;

/// Integer address of one logical grid cell.
///
/// Coordinates identify cells, not floating-point positions. They are expressed in
/// absolute-world grid space and are independent of loaded chunks and ECS entities.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GridCoord {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

impl GridCoord {
    pub const ZERO: Self = Self::new(0, 0, 0);

    pub const fn new(x: i64, y: i64, z: i64) -> Self {
        Self { x, y, z }
    }

    pub const fn from_array(coordinates: [i64; 3]) -> Self {
        Self::new(coordinates[0], coordinates[1], coordinates[2])
    }

    pub const fn to_array(self) -> [i64; 3] {
        [self.x, self.y, self.z]
    }

    /// Adds a cell-space displacement without allowing integer wraparound.
    pub fn checked_add(self, displacement: Self) -> Result<Self, GridCoordinateOverflow> {
        Ok(Self::new(
            self.x
                .checked_add(displacement.x)
                .ok_or(GridCoordinateOverflow)?,
            self.y
                .checked_add(displacement.y)
                .ok_or(GridCoordinateOverflow)?,
            self.z
                .checked_add(displacement.z)
                .ok_or(GridCoordinateOverflow)?,
        ))
    }

    /// Returns the cell directly across one axis-aligned face.
    pub fn adjacent(self, face: FaceDirection) -> Result<Self, GridCoordinateOverflow> {
        self.checked_add(face.offset())
    }
}

/// Integer address of one coarse spatial region in absolute-world grid space.
///
/// Region coordinates are separate from GridCoord: their scale is selected by the
/// spatial system (for example, LOD region width), not the base grid cell size.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GridRegionCoord {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

impl GridRegionCoord {
    pub const ZERO: Self = Self::new(0, 0, 0);

    pub const fn new(x: i64, y: i64, z: i64) -> Self {
        Self { x, y, z }
    }

    pub const fn to_array(self) -> [i64; 3] {
        [self.x, self.y, self.z]
    }

    pub fn checked_add(self, displacement: [i64; 3]) -> Option<Self> {
        Some(Self::new(
            self.x.checked_add(displacement[0])?,
            self.y.checked_add(displacement[1])?,
            self.z.checked_add(displacement[2])?,
        ))
    }
}

/// One of the six axis-aligned faces of a cell.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FaceDirection {
    NegativeX,
    PositiveX,
    NegativeY,
    PositiveY,
    NegativeZ,
    PositiveZ,
}

impl FaceDirection {
    pub const fn offset(self) -> GridCoord {
        match self {
            Self::NegativeX => GridCoord::new(-1, 0, 0),
            Self::PositiveX => GridCoord::new(1, 0, 0),
            Self::NegativeY => GridCoord::new(0, -1, 0),
            Self::PositiveY => GridCoord::new(0, 1, 0),
            Self::NegativeZ => GridCoord::new(0, 0, -1),
            Self::PositiveZ => GridCoord::new(0, 0, 1),
        }
    }
}

/// Checked cell-coordinate arithmetic exceeded the signed 64-bit range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GridCoordinateOverflow;

impl fmt::Display for GridCoordinateOverflow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("grid coordinate arithmetic overflowed")
    }
}

impl std::error::Error for GridCoordinateOverflow {}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{FaceDirection, GridCoord, GridRegionCoord};

    #[test]
    fn grid_coordinates_have_stable_integer_identity_and_hashing() {
        let first = GridCoord::new(-1, 2, 3);
        let same = GridCoord::from_array([-1, 2, 3]);
        let different = GridCoord::new(0, 2, 3);

        assert_eq!(first, same);
        assert_ne!(first, different);

        let mut cells = HashSet::new();
        cells.insert(first);
        cells.insert(same);
        cells.insert(different);
        assert_eq!(cells.len(), 2);
    }

    #[test]
    fn adjacent_cells_cover_all_six_axis_aligned_faces() {
        let origin = GridCoord::ZERO;

        assert_eq!(
            origin.adjacent(FaceDirection::NegativeX).unwrap(),
            GridCoord::new(-1, 0, 0)
        );
        assert_eq!(
            origin.adjacent(FaceDirection::PositiveX).unwrap(),
            GridCoord::new(1, 0, 0)
        );
        assert_eq!(
            origin.adjacent(FaceDirection::NegativeY).unwrap(),
            GridCoord::new(0, -1, 0)
        );
        assert_eq!(
            origin.adjacent(FaceDirection::PositiveY).unwrap(),
            GridCoord::new(0, 1, 0)
        );
        assert_eq!(
            origin.adjacent(FaceDirection::NegativeZ).unwrap(),
            GridCoord::new(0, 0, -1)
        );
        assert_eq!(
            origin.adjacent(FaceDirection::PositiveZ).unwrap(),
            GridCoord::new(0, 0, 1)
        );
    }

    #[test]
    fn region_coordinates_have_checked_integer_neighbour_arithmetic() {
        let region = GridRegionCoord::new(-1, 2, 3);
        assert_eq!(
            region.checked_add([1, -1, 0]),
            Some(GridRegionCoord::new(0, 1, 3))
        );
        assert_eq!(
            GridRegionCoord::new(i64::MAX, 0, 0).checked_add([1, 0, 0]),
            None
        );
    }

    #[test]
    fn coordinate_arithmetic_rejects_signed_integer_overflow() {
        assert!(
            GridCoord::new(i64::MAX, 0, 0)
                .adjacent(FaceDirection::PositiveX)
                .is_err()
        );
        assert!(
            GridCoord::new(i64::MIN, 0, 0)
                .adjacent(FaceDirection::NegativeX)
                .is_err()
        );
    }
}
