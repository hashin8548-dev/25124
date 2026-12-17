use std::collections::HashMap;

use bevy::prelude::*;

pub const SHAPE_RESOLUTION: usize = 16;
pub const SHAPE_HEIGHT_STEPS: u8 = 32;
pub const SHAPE_COLUMN_COUNT: usize = SHAPE_RESOLUTION * SHAPE_RESOLUTION;
pub const SHAPE_PACKED_WORD_COUNT: usize = SHAPE_COLUMN_COUNT / 2;
pub const SHAPE_ID_SHIFT: u32 = 18;
pub const SHAPE_ID_BIT_COUNT: u32 = u32::BITS - SHAPE_ID_SHIFT;
pub const MAX_SHAPE_ID: u32 = (1_u32 << SHAPE_ID_BIT_COUNT) - 1;
/// The source runtime's `Liquid.SHAPES` registration cap. The voxel field has more representable IDs, but the original registry never allocates them.
pub const MAX_REGISTERED_SHAPES: usize = 4096;

/// A vertical occupied interval within one sub-column of a voxel.
///
/// lower and upper are quantized to 1/32 of a voxel. The interval is
/// lower-inclusive and upper-exclusive, matching the source shader's test.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VerticalInterval {
    pub lower: u8,
    pub upper: u8,
}

impl VerticalInterval {
    pub const EMPTY: Self = Self { lower: 0, upper: 0 };
    pub const FULL: Self = Self {
        lower: 0,
        upper: SHAPE_HEIGHT_STEPS,
    };

    pub fn new(lower: u8, upper: u8) -> Result<Self, ShapeError> {
        if lower > SHAPE_HEIGHT_STEPS || upper > SHAPE_HEIGHT_STEPS || lower > upper {
            return Err(ShapeError::InvalidInterval { lower, upper });
        }

        Ok(Self { lower, upper })
    }

    pub fn contains_height(self, local_y: f32) -> bool {
        if !local_y.is_finite() || !(0.0..1.0).contains(&local_y) {
            return false;
        }

        let y_step = (local_y * f32::from(SHAPE_HEIGHT_STEPS)).floor() as u8;
        y_step >= self.lower && y_step < self.upper
    }

    pub fn is_empty(self) -> bool {
        self.lower == self.upper
    }
}

/// One voxel's 16x16 horizontal occupancy profile.
///
/// Every horizontal sub-column contains one vertical interval. This matches
/// the reference representation: it supports sloped/rounded tops and bottoms,
/// but a single shape cannot encode multiple disconnected intervals in the
/// same horizontal sub-column (for example, a floating overhang).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShapeColumns {
    columns: [VerticalInterval; SHAPE_COLUMN_COUNT],
}

impl Default for ShapeColumns {
    fn default() -> Self {
        Self::empty()
    }
}

impl ShapeColumns {
    pub const fn empty() -> Self {
        Self {
            columns: [VerticalInterval::EMPTY; SHAPE_COLUMN_COUNT],
        }
    }

    pub const fn full() -> Self {
        Self {
            columns: [VerticalInterval::FULL; SHAPE_COLUMN_COUNT],
        }
    }

    /// Builds a shape from row-major (z * 16 + x) columns.
    pub fn from_columns(
        columns: [VerticalInterval; SHAPE_COLUMN_COUNT],
    ) -> Result<Self, ShapeError> {
        for (index, interval) in columns.iter().copied().enumerate() {
            VerticalInterval::new(interval.lower, interval.upper).map_err(|error| {
                ShapeError::InvalidColumn {
                    x: index % SHAPE_RESOLUTION,
                    z: index / SHAPE_RESOLUTION,
                    source: Box::new(error),
                }
            })?;
        }

        Ok(Self { columns })
    }

    /// Imports the reference's 512-byte layout:
    /// [lower_0, upper_0, lower_1, upper_1, ...].
    ///
    /// The source clamps each upper value to 32 before packing. Lower values
    /// are expected to be in [0, 32]; malformed values are rejected here.
    pub fn from_reference_bytes(bytes: &[u8]) -> Result<Self, ShapeError> {
        if bytes.len() != SHAPE_COLUMN_COUNT * 2 {
            return Err(ShapeError::InvalidByteLength {
                expected: SHAPE_COLUMN_COUNT * 2,
                actual: bytes.len(),
            });
        }

        let mut columns = [VerticalInterval::EMPTY; SHAPE_COLUMN_COUNT];
        for (index, interval) in columns.iter_mut().enumerate() {
            let lower = bytes[index * 2];
            let upper = bytes[index * 2 + 1].min(SHAPE_HEIGHT_STEPS);
            *interval =
                VerticalInterval::new(lower, upper).map_err(|error| ShapeError::InvalidColumn {
                    x: index % SHAPE_RESOLUTION,
                    z: index / SHAPE_RESOLUTION,
                    source: Box::new(error),
                })?;
        }

        Ok(Self { columns })
    }

    pub fn column(&self, x: usize, z: usize) -> Option<VerticalInterval> {
        if x >= SHAPE_RESOLUTION || z >= SHAPE_RESOLUTION {
            return None;
        }

        Some(self.columns[z * SHAPE_RESOLUTION + x])
    }

    pub fn contains_local(&self, local_position: Vec3) -> bool {
        if !local_position.is_finite()
            || !(0.0..1.0).contains(&local_position.x)
            || !(0.0..1.0).contains(&local_position.y)
            || !(0.0..1.0).contains(&local_position.z)
        {
            return false;
        }

        let x = (local_position.x * SHAPE_RESOLUTION as f32).floor() as usize;
        let z = (local_position.z * SHAPE_RESOLUTION as f32).floor() as usize;
        self.columns[z * SHAPE_RESOLUTION + x].contains_height(local_position.y)
    }

    /// Packs this shape exactly like the reference's shapeId table.
    ///
    /// Two columns are packed into each u32; each 16-bit half contains
    /// lower | (upper << 8). The resulting 128 words can be appended after
    /// the voxel buffer and addressed by a 1-based shape ID.
    pub fn packed_words(&self) -> [u32; SHAPE_PACKED_WORD_COUNT] {
        let mut words = [0_u32; SHAPE_PACKED_WORD_COUNT];

        for (index, interval) in self.columns.iter().copied().enumerate() {
            let packed = u16::from(interval.lower) | (u16::from(interval.upper) << 8);
            let word_index = index >> 1;
            let shift = (index & 1) * 16;
            words[word_index] |= u32::from(packed) << shift;
        }

        words
    }

    pub fn reference_bytes(&self) -> [u8; SHAPE_COLUMN_COUNT * 2] {
        let mut bytes = [0_u8; SHAPE_COLUMN_COUNT * 2];
        for (index, interval) in self.columns.iter().copied().enumerate() {
            bytes[index * 2] = interval.lower;
            bytes[index * 2 + 1] = interval.upper;
        }
        bytes
    }
}

/// The reference stores shape IDs as 1-based indices; zero means no custom shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ShapeId(pub u16);

impl ShapeId {
    pub const NONE: Self = Self(0);

    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

#[derive(Resource, Default)]
pub struct ShapeRegistry {
    ids: HashMap<ShapeColumns, ShapeId>,
    shapes: Vec<ShapeColumns>,
}

impl ShapeRegistry {
    pub fn intern(&mut self, shape: ShapeColumns) -> Result<ShapeId, ShapeError> {
        if let Some(id) = self.ids.get(&shape) {
            return Ok(*id);
        }

        if self.shapes.len() >= MAX_REGISTERED_SHAPES {
            return Err(ShapeError::RegistryFull {
                capacity: MAX_REGISTERED_SHAPES,
            });
        }

        let id = ShapeId((self.shapes.len() + 1) as u16);
        self.shapes.push(shape.clone());
        self.ids.insert(shape, id);
        Ok(id)
    }

    pub fn get(&self, id: ShapeId) -> Option<&ShapeColumns> {
        if id.is_none() {
            return None;
        }

        self.shapes.get(usize::from(id.0 - 1))
    }

    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// Returns only shapes not yet uploaded by the caller.
    ///
    /// The caller owns the upload cursor, mirroring the reference's
    /// shapesBeyond(have) behavior.
    pub fn packed_since(&self, uploaded: usize) -> Option<Vec<u32>> {
        if uploaded >= self.shapes.len() {
            return None;
        }

        let mut output =
            Vec::with_capacity((self.shapes.len() - uploaded) * SHAPE_PACKED_WORD_COUNT);
        for shape in &self.shapes[uploaded..] {
            output.extend_from_slice(&shape.packed_words());
        }

        Some(output)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShapeError {
    InvalidByteLength {
        expected: usize,
        actual: usize,
    },
    InvalidInterval {
        lower: u8,
        upper: u8,
    },
    InvalidColumn {
        x: usize,
        z: usize,
        source: Box<ShapeError>,
    },
    RegistryFull {
        capacity: usize,
    },
}

impl std::fmt::Display for ShapeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidByteLength { expected, actual } => {
                write!(formatter, "shape requires {expected} bytes, got {actual}")
            }
            Self::InvalidInterval { lower, upper } => write!(
                formatter,
                "shape interval [{lower}, {upper}) must fit within 0..={SHAPE_HEIGHT_STEPS}"
            ),
            Self::InvalidColumn { x, z, source } => {
                write!(formatter, "invalid shape column ({x}, {z}): {source}")
            }
            Self::RegistryFull { capacity } => {
                write!(
                    formatter,
                    "shape registry reached its {capacity}-shape limit"
                )
            }
        }
    }
}

impl std::error::Error for ShapeError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_shape_contains_all_interior_points() {
        let shape = ShapeColumns::full();

        assert!(shape.contains_local(Vec3::splat(0.5)));
        assert!(shape.contains_local(Vec3::new(0.001, 0.001, 0.999)));
        assert!(!shape.contains_local(Vec3::new(0.5, 1.0, 0.5)));
        assert!(!shape.contains_local(Vec3::new(-0.01, 0.5, 0.5)));
    }

    #[test]
    fn interval_uses_lower_inclusive_upper_exclusive_semantics() {
        let interval = VerticalInterval::new(8, 16).expect("valid interval");

        assert!(!interval.contains_height(7.999 / 32.0));
        assert!(interval.contains_height(8.0 / 32.0));
        assert!(interval.contains_height(15.999 / 32.0));
        assert!(!interval.contains_height(16.0 / 32.0));
    }

    #[test]
    fn packing_matches_reference_word_order() {
        let mut columns = [VerticalInterval::EMPTY; SHAPE_COLUMN_COUNT];
        columns[0] = VerticalInterval::new(1, 2).expect("valid interval");
        columns[1] = VerticalInterval::new(3, 4).expect("valid interval");
        columns[2] = VerticalInterval::new(5, 6).expect("valid interval");

        let shape = ShapeColumns::from_columns(columns).expect("valid shape");
        let packed = shape.packed_words();

        assert_eq!(packed[0], 0x0403_0201);
        assert_eq!(packed[1], 0x0000_0605);
    }

    #[test]
    fn byte_import_clamps_upper_values_like_reference() {
        let mut bytes = [0_u8; SHAPE_COLUMN_COUNT * 2];
        bytes[0] = 4;
        bytes[1] = 255;

        let shape = ShapeColumns::from_reference_bytes(&bytes).expect("valid source shape");

        assert_eq!(
            shape.column(0, 0),
            Some(VerticalInterval {
                lower: 4,
                upper: 32
            })
        );
        assert_eq!(shape.reference_bytes()[1], 32);
    }

    #[test]
    fn registry_deduplicates_identical_shapes_and_appends_new_packed_data() {
        let mut registry = ShapeRegistry::default();
        let full = ShapeColumns::full();

        let a = registry.intern(full.clone()).expect("first shape");
        let b = registry.intern(full).expect("duplicate shape");

        assert_eq!(a, ShapeId(1));
        assert_eq!(a, b);
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry.packed_since(0).expect("pending upload").len(),
            SHAPE_PACKED_WORD_COUNT
        );
        assert!(registry.packed_since(1).is_none());
    }

    #[test]
    fn voxel_shape_id_field_is_wider_than_the_original_registry() {
        assert_eq!(SHAPE_ID_SHIFT, 18);
        assert_eq!(SHAPE_ID_BIT_COUNT, 14);
        assert_eq!(MAX_SHAPE_ID, 0x3fff);
        assert_eq!(MAX_SHAPE_ID, 16_383);
        assert_eq!(MAX_REGISTERED_SHAPES, 4_096);
        assert!(MAX_REGISTERED_SHAPES as u32 <= MAX_SHAPE_ID);
    }
    fn unique_shape(index: usize) -> ShapeColumns {
        let mut columns = [VerticalInterval::EMPTY; SHAPE_COLUMN_COUNT];
        let digits = [index % 33, (index / 33) % 33, (index / (33 * 33)) % 33];
        for (column, upper) in digits.into_iter().enumerate() {
            columns[column] =
                VerticalInterval::new(0, upper as u8).expect("valid generated interval");
        }
        ShapeColumns::from_columns(columns).expect("valid generated shape")
    }

    #[test]
    fn registry_enforces_shape_table_capacity_and_one_based_id_bounds() {
        let mut registry = ShapeRegistry::default();
        for index in 0..MAX_REGISTERED_SHAPES {
            let id = registry
                .intern(unique_shape(index))
                .expect("shape fits registry capacity");
            assert_eq!(id, ShapeId((index + 1) as u16));
        }

        assert_eq!(registry.len(), MAX_REGISTERED_SHAPES);
        assert!(registry.get(ShapeId(4_096)).is_some());
        assert!(registry.get(ShapeId(4_097)).is_none());

        // The original registry checks for a duplicate before checking its cap.
        assert_eq!(registry.intern(unique_shape(0)), Ok(ShapeId(1)));
        assert_eq!(registry.len(), MAX_REGISTERED_SHAPES);

        assert!(matches!(
            registry.intern(unique_shape(MAX_REGISTERED_SHAPES)),
            Err(ShapeError::RegistryFull { capacity: 4_096 })
        ));
    }
}
