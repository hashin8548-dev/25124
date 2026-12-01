use super::generation::{CHUNK_CELLS, FACE_EDGE};

pub const WATER_CHUNK_CELL_COUNT: usize = FACE_EDGE * FACE_EDGE;

/// Zero is reserved for dry cells; every generated water body must have a nonzero ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub(crate) struct WaterBodyId(pub u64);

impl WaterBodyId {
    pub const NONE: Self = Self(0);

    pub const fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// Stable serialized values for the surface-water classification channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
// Variant values are stable shared contract data; append new generated kinds without renumbering.
pub(crate) enum WaterBodyKind {
    #[default]
    Dry = 0,
    River = 1,
    Lake = 2,
    Pond = 3,
    Ocean = 4,
    Waterfall = 5,
}

/// Source block emitted by Big Globe's scripted waterfall feature.
/// Carries solver-oriented feature metadata alongside the generated surface-water columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WaterfallSourceCell {
    /// Absolute grid-cell coordinate.
    pub cell: [i64; 2],
    /// Top elevation of the source-water block in absolute metres.
    pub surface_height_m: f32,
    /// Target-side stable identity for cells emitted by one configured-feature invocation.
    pub body_id: WaterBodyId,
    /// Unit front-axis direction after Big Globe's discrete rotation/reflection.
    #[allow(dead_code)]
    pub flow_direction_xz: [i8; 2],
    /// Big Globe Symmetry enum ordinal (identity, 90/180/270 rotations, four flips).
    #[allow(dead_code)]
    pub symmetry: u8,
}

/// Ice replaces source still-water blocks in the lake-surface feature pass. The metadata is
/// deliberately separate from WaterChunkData: rendering may show ice, but generated water
/// volume remains intact for accounting and future solver handoff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LakeIceColumn {
    pub cell: [i64; 2],
    pub surface_y: i32,
    pub body_id: WaterBodyId,
    pub requested_depth: i32,
    pub replaced_water_blocks: i32,
}

/// Successful source 1/64 lily-pad placement after ice has run on this column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LakeLilyPadAttempt {
    pub cell: [i64; 2],
    pub surface_y: i32,
    pub body_id: WaterBodyId,
}

/// A deterministic lake-surface feature attempt emitted from the same terrain worker.
/// The renderer consumes supported, water-adjacent attempts as visual stalks; the target still
/// has no vegetation block-state, per-segment collision, or vertical obstruction system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LakeSurfaceFeatureAttempt {
    pub cell: [i64; 2],
    pub surface_y: i32,
    pub body_id: WaterBodyId,
    pub kind: LakeSurfaceFeatureKind,
    /// The Minecraft sugar-cane placement predicate sees adjacent water at the origin height.
    pub water_adjacent: bool,
    /// Requested sugar-cane height selected by the nested Big Globe script (1..=4).
    pub requested_height: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum LakeSurfaceFeatureKind {
    SugarCane = 0,
}

/// Deterministic surface-water state for one terrain chunk.
///
/// All arrays are structure-of-arrays and use row-major indexing:
/// `index = local_z * FACE_EDGE + local_x`.
///
/// This represents at most one contiguous water interval per XZ terrain cell. Lakes and
/// oceans use terrain-to-surface intervals; waterfall sources use a 1 m source-block
/// interval. It is not a replacement for the original 3D particle solver, SWE grid, fine
/// grid, or arbitrary voxel-water volumes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WaterChunkData {
    /// Same chunk coordinate system as TerrainChunkData.
    pub coord: [i64; 2],
    /// Absolute XZ grid coordinate of local cell [0, 0].
    pub start_cell: [i64; 2],

    /// Stable water-body ID per cell. Zero means dry.
    pub body_ids: Vec<WaterBodyId>,
    /// WaterBodyKind discriminant per cell. Dry cells use zero.
    pub kinds: Vec<WaterBodyKind>,
    /// Fraction of the horizontal cell area covered by water, in (0, 1] for wet cells.
    pub coverage: Vec<f32>,
    /// Bottom elevation of the water column in absolute world metres.
    pub bed_height_m: Vec<f32>,
    /// Free-surface elevation in absolute world metres.
    pub surface_height_m: Vec<f32>,
    /// Positive water depth in metres. Surface minus bed equals depth.
    pub depth_m: Vec<f32>,
    /// Horizontal water velocity [x, z], in metres per second.
    pub flow_velocity_xz_m_s: Vec<[f32; 2]>,
}

impl WaterChunkData {
    /// Creates a dry water layer aligned to a generated terrain chunk.
    ///
    /// The caller supplies one bed-height sample per terrain face/cell. Dry cells retain that
    /// bed elevation and have zero coverage, depth, body ID, kind, and flow.
    pub fn empty_for_terrain(
        coord: [i64; 2],
        bed_height_m: Vec<f32>,
    ) -> Result<Self, WaterChunkError> {
        if bed_height_m.len() != WATER_CHUNK_CELL_COUNT {
            return Err(WaterChunkError::WrongLength {
                field: "bed_height_m",
                expected: WATER_CHUNK_CELL_COUNT,
                actual: bed_height_m.len(),
            });
        }

        let start_x = coord[0]
            .checked_mul(CHUNK_CELLS)
            .ok_or(WaterChunkError::ChunkCoordinateOverflow { axis: 0 })?;
        let start_z = coord[1]
            .checked_mul(CHUNK_CELLS)
            .ok_or(WaterChunkError::ChunkCoordinateOverflow { axis: 1 })?;
        let surface_height_m = bed_height_m.clone();
        let result = Self {
            coord,
            start_cell: [start_x, start_z],
            body_ids: vec![WaterBodyId::NONE; WATER_CHUNK_CELL_COUNT],
            kinds: vec![WaterBodyKind::Dry; WATER_CHUNK_CELL_COUNT],
            coverage: vec![0.0; WATER_CHUNK_CELL_COUNT],
            bed_height_m,
            surface_height_m,
            depth_m: vec![0.0; WATER_CHUNK_CELL_COUNT],
            flow_velocity_xz_m_s: vec![[0.0; 2]; WATER_CHUNK_CELL_COUNT],
        };
        result.validate()?;
        Ok(result)
    }

    pub fn index(local_x: usize, local_z: usize) -> Option<usize> {
        if local_x < FACE_EDGE && local_z < FACE_EDGE {
            Some(local_z * FACE_EDGE + local_x)
        } else {
            None
        }
    }

    pub fn global_cell(&self, local_x: usize, local_z: usize) -> Option<[i64; 2]> {
        Self::index(local_x, local_z)?;
        Some([
            self.start_cell[0].checked_add(local_x as i64)?,
            self.start_cell[1].checked_add(local_z as i64)?,
        ])
    }

    /// Returns the represented surface-water volume using the configured square grid cell size.
    ///
    /// volume = coverage * depth * cell_area; all output units are cubic metres.
    pub fn total_volume_m3(&self, cell_size_m: f64) -> Result<f64, WaterChunkError> {
        self.validate()?;
        if !cell_size_m.is_finite() || cell_size_m <= 0.0 {
            return Err(WaterChunkError::InvalidCellSize);
        }
        let cell_area = cell_size_m * cell_size_m;
        let mut total = 0.0_f64;
        for index in 0..WATER_CHUNK_CELL_COUNT {
            total += f64::from(self.coverage[index]) * f64::from(self.depth_m[index]) * cell_area;
        }
        if !total.is_finite() {
            return Err(WaterChunkError::NonFiniteTotalVolume);
        }
        Ok(total)
    }

    /// Validate the shared terrain/water data contract before meshing, persistence, or upload.
    pub fn validate(&self) -> Result<(), WaterChunkError> {
        let expected_start = [
            self.coord[0]
                .checked_mul(CHUNK_CELLS)
                .ok_or(WaterChunkError::ChunkCoordinateOverflow { axis: 0 })?,
            self.coord[1]
                .checked_mul(CHUNK_CELLS)
                .ok_or(WaterChunkError::ChunkCoordinateOverflow { axis: 1 })?,
        ];
        if self.start_cell != expected_start {
            return Err(WaterChunkError::StartCellMismatch {
                expected: expected_start,
                actual: self.start_cell,
            });
        }

        check_length("body_ids", self.body_ids.len())?;
        check_length("kinds", self.kinds.len())?;
        check_length("coverage", self.coverage.len())?;
        check_length("bed_height_m", self.bed_height_m.len())?;
        check_length("surface_height_m", self.surface_height_m.len())?;
        check_length("depth_m", self.depth_m.len())?;
        check_length("flow_velocity_xz_m_s", self.flow_velocity_xz_m_s.len())?;

        for index in 0..WATER_CHUNK_CELL_COUNT {
            let body_id = self.body_ids[index];
            let kind = self.kinds[index];
            let coverage = self.coverage[index];
            let bed = self.bed_height_m[index];
            let surface = self.surface_height_m[index];
            let depth = self.depth_m[index];
            let flow = self.flow_velocity_xz_m_s[index];

            for (field, value) in [
                ("coverage", coverage),
                ("bed_height_m", bed),
                ("surface_height_m", surface),
                ("depth_m", depth),
                ("flow_velocity_x_m_s", flow[0]),
                ("flow_velocity_z_m_s", flow[1]),
            ] {
                if !value.is_finite() {
                    return Err(WaterChunkError::NonFiniteValue { field, index });
                }
            }

            if body_id.is_none() || kind == WaterBodyKind::Dry {
                if !body_id.is_none() || kind != WaterBodyKind::Dry {
                    return Err(WaterChunkError::WaterBodyIdentityMismatch { index });
                }
                if coverage != 0.0
                    || depth != 0.0
                    || flow != [0.0, 0.0]
                    || !approximately_equal(surface, bed)
                {
                    return Err(WaterChunkError::DryCellHasWaterState { index });
                }
                continue;
            }

            if !(0.0 < coverage && coverage <= 1.0) {
                return Err(WaterChunkError::InvalidCoverage {
                    index,
                    value: coverage,
                });
            }
            if depth <= 0.0 {
                return Err(WaterChunkError::InvalidDepth {
                    index,
                    value: depth,
                });
            }
            if surface < bed || !approximately_equal(surface - bed, depth) {
                return Err(WaterChunkError::SurfaceDepthMismatch { index });
            }
        }
        Ok(())
    }
}

fn check_length(field: &'static str, actual: usize) -> Result<(), WaterChunkError> {
    if actual == WATER_CHUNK_CELL_COUNT {
        Ok(())
    } else {
        Err(WaterChunkError::WrongLength {
            field,
            expected: WATER_CHUNK_CELL_COUNT,
            actual,
        })
    }
}

fn approximately_equal(left: f32, right: f32) -> bool {
    let tolerance = 1.0e-4_f32.max(left.abs().max(right.abs()) * 1.0e-5);
    (left - right).abs() <= tolerance
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WaterChunkError {
    WrongLength {
        field: &'static str,
        expected: usize,
        actual: usize,
    },
    ChunkCoordinateOverflow {
        axis: usize,
    },
    StartCellMismatch {
        expected: [i64; 2],
        actual: [i64; 2],
    },
    NonFiniteValue {
        field: &'static str,
        index: usize,
    },
    WaterBodyIdentityMismatch {
        index: usize,
    },
    DryCellHasWaterState {
        index: usize,
    },

    InvalidCoverage {
        index: usize,
        value: f32,
    },
    InvalidDepth {
        index: usize,
        value: f32,
    },
    SurfaceDepthMismatch {
        index: usize,
    },
    InvalidCellSize,
    NonFiniteTotalVolume,
}

impl std::fmt::Display for WaterChunkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongLength {
                field,
                expected,
                actual,
            } => {
                write!(formatter, "{field} requires {expected} cells, got {actual}")
            }
            Self::ChunkCoordinateOverflow { axis } => {
                write!(
                    formatter,
                    "water chunk coordinate overflowed on axis {axis}"
                )
            }
            Self::StartCellMismatch { expected, actual } => {
                write!(
                    formatter,
                    "water chunk start cell {actual:?} does not match {expected:?}"
                )
            }
            Self::NonFiniteValue { field, index } => {
                write!(formatter, "water {field} at cell {index} must be finite")
            }
            Self::WaterBodyIdentityMismatch { index } => {
                write!(formatter, "water body ID and kind disagree at cell {index}")
            }
            Self::DryCellHasWaterState { index } => {
                write!(
                    formatter,
                    "dry water cell {index} contains coverage, depth, flow, or surface offset"
                )
            }

            Self::InvalidCoverage { index, value } => {
                write!(
                    formatter,
                    "water coverage at cell {index} must be in (0, 1], got {value}"
                )
            }
            Self::InvalidDepth { index, value } => {
                write!(
                    formatter,
                    "water depth at cell {index} must be positive, got {value}"
                )
            }
            Self::SurfaceDepthMismatch { index } => {
                write!(
                    formatter,
                    "water surface, bed, and depth disagree at cell {index}"
                )
            }
            Self::InvalidCellSize => {
                formatter.write_str("water volume requires a positive finite cell size")
            }
            Self::NonFiniteTotalVolume => formatter.write_str("water chunk volume overflowed"),
        }
    }
}

impl std::error::Error for WaterChunkError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn bed_heights() -> Vec<f32> {
        vec![12.0; WATER_CHUNK_CELL_COUNT]
    }

    #[test]
    fn dry_chunk_matches_the_terrain_face_grid_and_has_zero_volume() {
        let chunk = WaterChunkData::empty_for_terrain([2, -3], bed_heights()).unwrap();

        assert_eq!(chunk.start_cell, [256, -384]);
        assert_eq!(WaterChunkData::index(0, 0), Some(0));
        assert_eq!(
            WaterChunkData::index(FACE_EDGE - 1, FACE_EDGE - 1),
            Some(16_383)
        );
        assert_eq!(WaterChunkData::index(FACE_EDGE, 0), None);
        assert_eq!(chunk.global_cell(127, 127), Some([383, -257]));
        assert_eq!(chunk.total_volume_m3(1.0).unwrap(), 0.0);
    }

    #[test]
    fn water_volume_uses_fractional_coverage_depth_and_physical_cell_area() {
        let mut chunk = WaterChunkData::empty_for_terrain([0, 0], bed_heights()).unwrap();
        let index = WaterChunkData::index(4, 7).unwrap();
        chunk.body_ids[index] = WaterBodyId(42);
        chunk.kinds[index] = WaterBodyKind::River;
        chunk.coverage[index] = 0.5;
        chunk.surface_height_m[index] = 12.75;
        chunk.depth_m[index] = 0.75;
        chunk.flow_velocity_xz_m_s[index] = [1.5, -0.25];

        chunk.validate().unwrap();
        assert!((chunk.total_volume_m3(1.0).unwrap() - 0.375).abs() < 1.0e-9);
    }

    #[test]
    fn validation_rejects_wet_cells_without_body_ids_and_dry_cells_with_residual_flow() {
        let mut chunk = WaterChunkData::empty_for_terrain([0, 0], bed_heights()).unwrap();
        let index = WaterChunkData::index(0, 0).unwrap();
        chunk.kinds[index] = WaterBodyKind::Lake;
        chunk.coverage[index] = 1.0;
        chunk.surface_height_m[index] = 12.5;
        chunk.depth_m[index] = 0.5;
        assert!(matches!(
            chunk.validate(),
            Err(WaterChunkError::WaterBodyIdentityMismatch { index: 0 })
        ));

        chunk.kinds[index] = WaterBodyKind::Dry;
        chunk.coverage[index] = 0.0;
        chunk.surface_height_m[index] = 12.0;
        chunk.depth_m[index] = 0.0;
        chunk.flow_velocity_xz_m_s[index] = [0.1, 0.0];
        assert!(matches!(
            chunk.validate(),
            Err(WaterChunkError::DryCellHasWaterState { index: 0 })
        ));
    }

    #[test]
    fn validation_rejects_surface_depth_disagreement_and_non_finite_values() {
        let mut chunk = WaterChunkData::empty_for_terrain([0, 0], bed_heights()).unwrap();
        let index = 0;
        chunk.body_ids[index] = WaterBodyId(7);
        chunk.kinds[index] = WaterBodyKind::Pond;
        chunk.coverage[index] = 1.0;
        chunk.surface_height_m[index] = 13.0;
        chunk.depth_m[index] = 0.5;
        assert!(matches!(
            chunk.validate(),
            Err(WaterChunkError::SurfaceDepthMismatch { index: 0 })
        ));

        chunk.depth_m[index] = 1.0;
        chunk.bed_height_m[index] = f32::NAN;
        assert!(matches!(
            chunk.validate(),
            Err(WaterChunkError::NonFiniteValue {
                field: "bed_height_m",
                index: 0
            })
        ));
    }

    #[test]
    fn empty_chunk_rejects_incorrect_bed_array_length_and_coordinate_overflow() {
        assert!(matches!(
            WaterChunkData::empty_for_terrain([0, 0], vec![0.0]),
            Err(WaterChunkError::WrongLength {
                field: "bed_height_m",
                ..
            })
        ));
        assert!(matches!(
            WaterChunkData::empty_for_terrain([i64::MAX, 0], bed_heights()),
            Err(WaterChunkError::ChunkCoordinateOverflow { axis: 0 })
        ));
    }

    #[test]
    fn volume_rejects_invalid_grid_sizes() {
        let chunk = WaterChunkData::empty_for_terrain([0, 0], bed_heights()).unwrap();
        for size in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                chunk.total_volume_m3(size),
                Err(WaterChunkError::InvalidCellSize)
            );
        }
    }
}
