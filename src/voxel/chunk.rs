use std::{collections::BTreeMap, fmt, ops::RangeInclusive};

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use super::{BlockStateKey, BlockStateRegistry, VoxelSection};

pub const SOURCE_CHUNK_EDGE: i64 = 16;
pub const SECTION_EDGE: i32 = 16;
pub const VOXEL_CHUNK_SCHEMA_VERSION: u32 = 2;
const SECTION_AREA: usize = (SECTION_EDGE as usize) * (SECTION_EDGE as usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DimensionBounds {
    pub min_y: i32,
    /// Exclusive upper bound, matching Rust range conventions.
    pub max_y_exclusive: i32,
}

impl DimensionBounds {
    pub fn new(min_y: i32, max_y_exclusive: i32) -> Result<Self, String> {
        let bounds = Self {
            min_y,
            max_y_exclusive,
        };
        bounds.validate()?;
        Ok(bounds)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.min_y >= self.max_y_exclusive {
            return Err(format!(
                "dimension vertical bounds must be non-empty: [{}, {})",
                self.min_y, self.max_y_exclusive
            ));
        }
        Ok(())
    }

    pub fn contains(&self, y: i32) -> bool {
        (self.min_y..self.max_y_exclusive).contains(&y)
    }

    pub fn section_y_range(&self) -> RangeInclusive<i32> {
        self.min_y.div_euclid(SECTION_EDGE)
            ..=self
                .max_y_exclusive
                .saturating_sub(1)
                .div_euclid(SECTION_EDGE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockPosition {
    pub x: i64,
    pub y: i32,
    pub z: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkAddress {
    pub chunk_x: i64,
    pub chunk_z: i64,
    pub local_x: u8,
    pub local_z: u8,
}

pub fn block_chunk_address(x: i64, z: i64) -> ChunkAddress {
    ChunkAddress {
        chunk_x: x.div_euclid(SOURCE_CHUNK_EDGE),
        chunk_z: z.div_euclid(SOURCE_CHUNK_EDGE),
        local_x: x.rem_euclid(SOURCE_CHUNK_EDGE) as u8,
        local_z: z.rem_euclid(SOURCE_CHUNK_EDGE) as u8,
    }
}

/// Maps any signed block Y to its floor-divided section and non-negative local Y.
pub fn section_address(y: i32) -> (i32, u8) {
    (y.div_euclid(SECTION_EDGE), y.rem_euclid(SECTION_EDGE) as u8)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoxelAccessError {
    OutsideDimension {
        y: i32,
        min_y: i32,
        max_y_exclusive: i32,
    },
    WrongChunk {
        expected: [i64; 2],
        actual: [i64; 2],
        position: [i64; 2],
    },
    /// A content mutation would exhaust the chunk's monotonic revision.
    RevisionOverflow,
    InvalidSection(String),
}

impl fmt::Display for VoxelAccessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideDimension {
                y,
                min_y,
                max_y_exclusive,
            } => write!(
                formatter,
                "block Y={y} is outside dimension bounds [{min_y}, {max_y_exclusive})"
            ),
            Self::WrongChunk {
                expected,
                actual,
                position,
            } => write!(
                formatter,
                "block position {position:?} belongs to chunk {actual:?}, not {expected:?}"
            ),
            Self::RevisionOverflow => {
                formatter.write_str("voxel chunk revision counter exhausted")
            }
            Self::InvalidSection(message) => write!(formatter, "invalid voxel section: {message}"),
        }
    }
}

impl std::error::Error for VoxelAccessError {}

/// A source-aligned 16×16 XZ chunk with sparse 16³ vertical sections.
///
/// An absent section is air. Vertical section coordinates are signed and are constrained only
/// by the owning dimension's explicit bounds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelChunk {
    pub schema_version: u32,
    pub chunk_coord: [i64; 2],
    pub dimension_bounds: DimensionBounds,
    chunk_revision: u64,
    sections: BTreeMap<i32, VoxelSection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelChunkWire {
    schema_version: u32,
    chunk_coord: [i64; 2],
    dimension_bounds: DimensionBounds,
    chunk_revision: u64,
    sections: BTreeMap<i32, VoxelSection>,
}

impl<'de> Deserialize<'de> for VoxelChunk {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = VoxelChunkWire::deserialize(deserializer)?;
        let chunk = Self {
            schema_version: wire.schema_version,
            chunk_coord: wire.chunk_coord,
            dimension_bounds: wire.dimension_bounds,
            chunk_revision: wire.chunk_revision,
            sections: wire.sections,
        };
        chunk.validate().map_err(D::Error::custom)?;
        Ok(chunk)
    }
}

impl VoxelChunk {
    pub fn new(chunk_coord: [i64; 2], dimension_bounds: DimensionBounds) -> Result<Self, String> {
        dimension_bounds.validate()?;
        Ok(Self {
            schema_version: VOXEL_CHUNK_SCHEMA_VERSION,
            chunk_coord,
            dimension_bounds,
            chunk_revision: 0,
            sections: BTreeMap::new(),
        })
    }

    /// Constructs a complete procedural chunk and validates its sparse section map once.
    /// This avoids repeatedly validating every previously-added section during bulk generation;
    /// incremental gameplay edits must continue to use replace_section/set_block_state.
    pub fn from_sections(
        chunk_coord: [i64; 2],
        dimension_bounds: DimensionBounds,
        sections: BTreeMap<i32, VoxelSection>,
    ) -> Result<Self, String> {
        let chunk = Self {
            schema_version: VOXEL_CHUNK_SCHEMA_VERSION,
            chunk_coord,
            dimension_bounds,
            chunk_revision: 0,
            sections,
        };
        chunk.validate()?;
        Ok(chunk)
    }

    pub fn get_block_state(
        &self,
        position: BlockPosition,
    ) -> Result<BlockStateKey, VoxelAccessError> {
        let (section_y, local_index) = self.resolve_position(position)?;
        let Some(section) = self.sections.get(&section_y) else {
            return Ok(BlockStateKey::air());
        };
        section.get(local_index).cloned().ok_or_else(|| {
            VoxelAccessError::InvalidSection(format!("local cell {local_index} is absent"))
        })
    }

    /// Borrow a canonical stored non-air state without cloning. None means implicit or explicit air.
    pub fn get_block_state_ref(
        &self,
        position: BlockPosition,
    ) -> Result<Option<&BlockStateKey>, VoxelAccessError> {
        let (section_y, local_index) = self.resolve_position(position)?;
        let Some(section) = self.sections.get(&section_y) else {
            return Ok(None);
        };
        let state = section.get(local_index).ok_or_else(|| {
            VoxelAccessError::InvalidSection(format!("local cell {local_index} is absent"))
        })?;
        Ok((!state.is_air()).then_some(state))
    }
    pub fn set_block_state(
        &mut self,
        position: BlockPosition,
        state: BlockStateKey,
    ) -> Result<(), VoxelAccessError> {
        let (section_y, local_index) = self.resolve_position(position)?;
        let state = state
            .canonicalized()
            .map_err(VoxelAccessError::InvalidSection)?;
        let previous = self
            .sections
            .get(&section_y)
            .and_then(|section| section.get(local_index))
            .cloned()
            .unwrap_or_else(BlockStateKey::air);
        if previous == state {
            return Ok(());
        }

        if !self.sections.contains_key(&section_y) && state.is_air() {
            return Ok(());
        }
        let next_revision = self
            .chunk_revision
            .checked_add(1)
            .ok_or(VoxelAccessError::RevisionOverflow)?;
        let section = self.sections.entry(section_y).or_insert_with(|| {
            VoxelSection::uniform(BlockStateKey::air())
                .expect("the canonical empty section is always valid")
        });
        section
            .set(local_index, state)
            .map_err(VoxelAccessError::InvalidSection)?;
        if section.is_all_air() {
            self.sections.remove(&section_y);
        }
        self.chunk_revision = next_revision;
        Ok(())
    }

    /// Validates a state through the semantic registry before storing it.
    pub fn set_block_state_registered(
        &mut self,
        position: BlockPosition,
        state: BlockStateKey,
        registry: &BlockStateRegistry,
    ) -> Result<(), VoxelAccessError> {
        let state = registry
            .canonicalize(&state)
            .map_err(VoxelAccessError::InvalidSection)?;
        self.set_block_state(position, state)
    }

    pub fn validate_with_registry(&self, registry: &BlockStateRegistry) -> Result<(), String> {
        self.validate()?;
        for (&section_y, section) in &self.sections {
            // Registry validity belongs to each semantic palette entry, not to every packed
            // cell. Expanding a 4096-cell section here clones and canonicalizes the same small
            // set of block states thousands of times during region publication.
            for state in section.palette() {
                let canonical = registry.canonicalize(state).map_err(|error| {
                    format!("chunk {:?}, section {section_y}: {error}", self.chunk_coord)
                })?;
                if canonical != *state {
                    return Err(format!(
                        "chunk {:?}, section {section_y} contains non-canonical state {state:?}",
                        self.chunk_coord
                    ));
                }
            }
        }
        Ok(())
    }

    /// Replaces one complete vertical section. Supplying all-air data deallocates the section.
    pub fn replace_section(
        &mut self,
        section_y: i32,
        section: VoxelSection,
    ) -> Result<Option<VoxelSection>, String> {
        section.validate()?;
        let changed = match self.sections.get(&section_y) {
            None => !section.is_all_air(),
            Some(_) if section.is_all_air() => true,
            Some(previous) => previous != &section,
        };
        let next_revision = if changed {
            Some(
                self.chunk_revision
                    .checked_add(1)
                    .ok_or_else(|| "voxel chunk revision counter exhausted".to_owned())?,
            )
        } else {
            None
        };
        let previous = if section.is_all_air() {
            self.sections.remove(&section_y)
        } else {
            self.sections.insert(section_y, section)
        };
        if let Err(error) = self.validate() {
            match previous {
                Some(previous) => {
                    self.sections.insert(section_y, previous);
                }
                None => {
                    self.sections.remove(&section_y);
                }
            }
            return Err(error);
        }
        if let Some(next_revision) = next_revision {
            self.chunk_revision = next_revision;
        }
        Ok(previous)
    }

    pub fn section(&self, section_y: i32) -> Option<&VoxelSection> {
        self.sections.get(&section_y)
    }

    pub fn sections(&self) -> &BTreeMap<i32, VoxelSection> {
        &self.sections
    }

    pub fn allocated_section_count(&self) -> usize {
        self.sections.len()
    }

    /// Monotonic-within-process revision, incremented only when canonical block content changes.
    pub fn chunk_revision(&self) -> u64 {
        self.chunk_revision
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != VOXEL_CHUNK_SCHEMA_VERSION {
            return Err(format!(
                "unsupported voxel chunk schema version {}; expected {}",
                self.schema_version, VOXEL_CHUNK_SCHEMA_VERSION
            ));
        }
        self.dimension_bounds.validate()?;
        for (&section_y, section) in &self.sections {
            section
                .validate()
                .map_err(|error| format!("section {section_y}: {error}"))?;
            if section.is_all_air() {
                return Err(format!("sparse chunk stores all-air section {section_y}"));
            }

            let section_base_y = section_y
                .checked_mul(SECTION_EDGE)
                .ok_or_else(|| format!("section Y coordinate {section_y} overflows block Y"))?;
            for local_y in 0..SECTION_EDGE {
                let block_y = section_base_y
                    .checked_add(local_y)
                    .ok_or_else(|| format!("section {section_y} block Y overflows"))?;
                if self.dimension_bounds.contains(block_y) {
                    continue;
                }
                for local_z in 0..SECTION_EDGE as usize {
                    for local_x in 0..SECTION_EDGE as usize {
                        let index = section_index(local_x, local_y as usize, local_z);
                        if section.get(index).is_some_and(|state| !state.is_air()) {
                            return Err(format!(
                                "section {section_y} stores non-air state outside dimension at Y={block_y}"
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        serde_json::to_vec(self)
            .map_err(|error| format!("could not serialize voxel chunk: {error}"))
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        let chunk: Self = serde_json::from_slice(bytes)
            .map_err(|error| format!("could not deserialize voxel chunk: {error}"))?;
        chunk.validate()?;
        Ok(chunk)
    }

    fn resolve_position(&self, position: BlockPosition) -> Result<(i32, usize), VoxelAccessError> {
        if !self.dimension_bounds.contains(position.y) {
            return Err(VoxelAccessError::OutsideDimension {
                y: position.y,
                min_y: self.dimension_bounds.min_y,
                max_y_exclusive: self.dimension_bounds.max_y_exclusive,
            });
        }
        let address = block_chunk_address(position.x, position.z);
        let actual = [address.chunk_x, address.chunk_z];
        if actual != self.chunk_coord {
            return Err(VoxelAccessError::WrongChunk {
                expected: self.chunk_coord,
                actual,
                position: [position.x, position.z],
            });
        }
        let (section_y, local_y) = section_address(position.y);
        let local_index = section_index(
            usize::from(address.local_x),
            usize::from(local_y),
            usize::from(address.local_z),
        );
        Ok((section_y, local_index))
    }
}

fn section_index(local_x: usize, local_y: usize, local_z: usize) -> usize {
    local_y * SECTION_AREA + local_z * SECTION_EDGE as usize + local_x
}

#[cfg(test)]
mod tests {
    use super::{
        BlockPosition, DimensionBounds, SOURCE_CHUNK_EDGE, VoxelAccessError, VoxelChunk,
        block_chunk_address, section_address,
    };
    use crate::voxel::{BlockStateKey, SECTION_VOLUME, VoxelSection};

    fn bounds() -> DimensionBounds {
        DimensionBounds::new(-96, 288).unwrap()
    }

    #[test]
    fn negative_block_coordinates_use_floor_division_and_non_negative_locals() {
        let address = block_chunk_address(-1, -17);
        assert_eq!([address.chunk_x, address.chunk_z], [-1, -2]);
        assert_eq!([address.local_x, address.local_z], [15, 15]);
        let edge = block_chunk_address(-16, 16);
        assert_eq!([edge.chunk_x, edge.chunk_z], [-1, 1]);
        assert_eq!([edge.local_x, edge.local_z], [0, 0]);
        assert_eq!(SOURCE_CHUNK_EDGE, 16);
    }

    #[test]
    fn negative_section_coordinates_follow_floor_division() {
        assert_eq!(section_address(-1), (-1, 15));
        assert_eq!(section_address(-16), (-1, 0));
        assert_eq!(section_address(-17), (-2, 15));
        assert_eq!(section_address(0), (0, 0));
        assert_eq!(section_address(16), (1, 0));
    }

    #[test]
    fn absent_sections_are_air_and_allocate_only_when_written() {
        let mut chunk = VoxelChunk::new([-1, 2], bounds()).unwrap();
        let position = BlockPosition {
            x: -1,
            y: -17,
            z: 32,
        };
        assert_eq!(
            chunk.get_block_state(position).unwrap(),
            BlockStateKey::air()
        );
        assert_eq!(chunk.allocated_section_count(), 0);

        chunk
            .set_block_state(position, BlockStateKey::simple("minecraft:stone").unwrap())
            .unwrap();
        assert_eq!(chunk.allocated_section_count(), 1);
        assert_eq!(
            chunk.get_block_state(position).unwrap(),
            BlockStateKey::simple("minecraft:stone").unwrap()
        );

        chunk
            .set_block_state(position, BlockStateKey::air())
            .unwrap();
        assert_eq!(chunk.allocated_section_count(), 0);
    }

    #[test]
    fn dimension_bounds_are_supplied_per_chunk_and_enforced() {
        let dimension = DimensionBounds::new(-32, 48).unwrap();
        let mut chunk = VoxelChunk::new([0, 0], dimension).unwrap();
        assert!(
            chunk
                .set_block_state(
                    BlockPosition { x: 0, y: -33, z: 0 },
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                )
                .is_err()
        );
        assert!(
            chunk
                .set_block_state(
                    BlockPosition { x: 0, y: 48, z: 0 },
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                )
                .is_err()
        );
        chunk
            .set_block_state(
                BlockPosition { x: 0, y: 47, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();
        assert_eq!(chunk.allocated_section_count(), 1);
    }

    #[test]
    fn chunks_reject_foreign_world_coordinates() {
        let mut chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
        let error = chunk
            .set_block_state(
                BlockPosition { x: -1, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap_err();
        assert!(matches!(error, VoxelAccessError::WrongChunk { .. }));
    }

    #[test]
    fn chunk_round_trip_is_deterministic_and_validated() {
        let mut chunk = VoxelChunk::new([-3, 7], bounds()).unwrap();
        for (position, block) in [
            (
                BlockPosition {
                    x: -48,
                    y: -17,
                    z: 112,
                },
                "minecraft:oak_log",
            ),
            (
                BlockPosition {
                    x: -47,
                    y: 16,
                    z: 113,
                },
                "minecraft:stone",
            ),
        ] {
            chunk
                .set_block_state(position, BlockStateKey::simple(block).unwrap())
                .unwrap();
        }
        let encoded = chunk.to_json_bytes().unwrap();
        let decoded = VoxelChunk::from_json_bytes(&encoded).unwrap();
        assert_eq!(chunk, decoded);
        assert_eq!(encoded, decoded.to_json_bytes().unwrap());
    }

    #[test]
    fn voxel_chunk_schema_version_is_checked_during_json_deserialization() {
        let chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
        let mut value = serde_json::to_value(&chunk).unwrap();
        assert_eq!(
            value["schema_version"].as_u64(),
            Some(u64::from(super::VOXEL_CHUNK_SCHEMA_VERSION))
        );
        value["schema_version"] = serde_json::json!(999);
        let bytes = serde_json::to_vec(&value).unwrap();
        assert!(serde_json::from_slice::<VoxelChunk>(&bytes).is_err());
    }

    #[test]
    fn complete_section_insertion_checks_dimension_and_sparse_air_rules() {
        let mut chunk = VoxelChunk::new([0, 0], DimensionBounds::new(0, 16).unwrap()).unwrap();
        let outside = VoxelSection::from_states(vec![
            BlockStateKey::simple("minecraft:stone")
                .unwrap();
            SECTION_VOLUME
        ])
        .unwrap();
        assert!(chunk.replace_section(1, outside).is_err());
        assert_eq!(chunk.allocated_section_count(), 0);

        let filled = VoxelSection::from_states(vec![
            BlockStateKey::simple("minecraft:stone")
                .unwrap();
            SECTION_VOLUME
        ])
        .unwrap();
        chunk.replace_section(0, filled).unwrap();
        assert_eq!(chunk.allocated_section_count(), 1);
        chunk
            .replace_section(0, VoxelSection::uniform(BlockStateKey::air()).unwrap())
            .unwrap();
        assert_eq!(chunk.allocated_section_count(), 0);
    }

    #[test]
    fn block_state_mutation_rejects_revision_overflow_without_changing_chunk() {
        let mut chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
        chunk.chunk_revision = u64::MAX;
        let before = chunk.clone();
        let position = BlockPosition { x: 0, y: 0, z: 0 };

        let error = chunk
            .set_block_state(
                position,
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap_err();

        assert!(matches!(error, VoxelAccessError::RevisionOverflow));
        assert_eq!(chunk, before);
    }

    #[test]
    fn section_replacement_rejects_revision_overflow_without_changing_chunk() {
        let mut chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
        chunk
            .set_block_state(
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();
        chunk.chunk_revision = u64::MAX;
        let before = chunk.clone();
        let replacement = VoxelSection::uniform(
            BlockStateKey::simple("minecraft:dirt").unwrap(),
        )
        .unwrap();

        let error = chunk.replace_section(0, replacement).unwrap_err();

        assert!(error.contains("revision counter exhausted"));
        assert_eq!(chunk, before);
    }

    #[test]
    fn no_op_chunk_mutations_remain_valid_at_maximum_revision() {
        let mut chunk = VoxelChunk::new([0, 0], bounds()).unwrap();
        let position = BlockPosition { x: 0, y: 0, z: 0 };
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        chunk.set_block_state(position, stone.clone()).unwrap();
        let existing_section = chunk.section(0).unwrap().clone();
        chunk.chunk_revision = u64::MAX;
        let before = chunk.clone();

        chunk.set_block_state(position, stone).unwrap();
        chunk
            .set_block_state(
                BlockPosition { x: 0, y: 32, z: 0 },
                BlockStateKey::air(),
            )
            .unwrap();
        chunk.replace_section(0, existing_section).unwrap();
        chunk
            .replace_section(1, VoxelSection::uniform(BlockStateKey::air()).unwrap())
            .unwrap();

        assert_eq!(chunk, before);
    }

    #[test]
    fn invalid_vertical_dimension_bounds_are_rejected() {
        assert!(DimensionBounds::new(0, 0).is_err());
        assert!(DimensionBounds::new(1, -1).is_err());
        assert_eq!(bounds().section_y_range(), -6..=17);
    }
}
