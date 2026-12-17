use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use super::BlockStateKey;

pub const SECTION_VOLUME: usize = 16 * 16 * 16;

/// A deterministic local palette and tightly packed 4096-entry index array.
///
/// Palette entry zero is always air. Remaining entries are sorted by semantic state key.
/// The integer width and packed word stream are derived solely from the canonical palette.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelSection {
    palette: Vec<BlockStateKey>,
    bits_per_index: u8,
    packed_indices: Vec<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelSectionWire {
    palette: Vec<BlockStateKey>,
    bits_per_index: u8,
    packed_indices: Vec<u64>,
}

impl<'de> Deserialize<'de> for VoxelSection {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = VoxelSectionWire::deserialize(deserializer)?;
        Self::try_from_encoded(wire.palette, wire.bits_per_index, wire.packed_indices)
            .map_err(D::Error::custom)
    }
}

impl VoxelSection {
    pub fn from_states(states: Vec<BlockStateKey>) -> Result<Self, String> {
        if states.len() != SECTION_VOLUME {
            return Err(format!(
                "voxel section requires {SECTION_VOLUME} block states, received {}",
                states.len()
            ));
        }

        let mut canonical_states = Vec::with_capacity(SECTION_VOLUME);
        let mut unique = BTreeSet::new();
        unique.insert(BlockStateKey::air());
        for state in states {
            let state = state.canonicalized()?;
            if state.block_id.namespace() == "minecraft"
                && state.block_id.path() == "air"
                && !state.properties.is_empty()
            {
                return Err("air block state cannot contain properties".to_owned());
            }
            unique.insert(state.clone());
            canonical_states.push(state);
        }
        let states = canonical_states;

        let air = BlockStateKey::air();
        let mut palette = Vec::with_capacity(unique.len());
        palette.push(air.clone());
        palette.extend(unique.into_iter().filter(|state| state != &air));
        if palette.len() > SECTION_VOLUME {
            return Err("voxel section palette exceeds the 4096-entry section volume".to_owned());
        }

        let indices: BTreeMap<_, _> = palette
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, state)| (state, index as u16))
            .collect();
        let bits_per_index = bits_required(palette.len());
        let mut packed_indices = vec![0_u64; word_count(SECTION_VOLUME, bits_per_index)];
        for (index, state) in states.iter().enumerate() {
            let palette_index = *indices
                .get(state)
                .expect("every source state is represented in the palette");
            write_index(
                &mut packed_indices,
                bits_per_index,
                index,
                u64::from(palette_index),
            );
        }

        let section = Self {
            palette,
            bits_per_index,
            packed_indices,
        };
        section.validate()?;
        Ok(section)
    }

    pub fn uniform(state: BlockStateKey) -> Result<Self, String> {
        Self::from_states(vec![state; SECTION_VOLUME])
    }

    /// Builds a section directly from a canonical palette and one palette index per cell.
    /// Generation can use this to avoid cloning 4096 namespaced block states per section.
    pub fn from_palette_indices(
        palette: Vec<BlockStateKey>,
        indices: Vec<u16>,
    ) -> Result<Self, String> {
        if indices.len() != SECTION_VOLUME {
            return Err(format!(
                "voxel section requires {SECTION_VOLUME} palette indices, received {}",
                indices.len()
            ));
        }
        if palette.is_empty() || palette[0] != BlockStateKey::air() {
            return Err("voxel section palette entry zero must be canonical air".to_owned());
        }
        if palette.len() > SECTION_VOLUME
            || palette
                .iter()
                .any(|state| state.canonicalized().as_ref() != Ok(state))
            || palette[1..].iter().any(BlockStateKey::is_air)
            || palette[1..].windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err("voxel section palette is not canonical, unique, and ordered".to_owned());
        }

        let bits_per_index = bits_required(palette.len());
        let mut packed_indices = vec![0_u64; word_count(SECTION_VOLUME, bits_per_index)];
        let mut used_palette_entries = vec![false; palette.len()];
        for (index, &palette_index) in indices.iter().enumerate() {
            let palette_index = usize::from(palette_index);
            if palette_index >= palette.len() {
                return Err(format!(
                    "voxel section cell {index} references missing palette index {palette_index}"
                ));
            }
            used_palette_entries[palette_index] = true;
            write_index(
                &mut packed_indices,
                bits_per_index,
                index,
                palette_index as u64,
            );
        }
        if used_palette_entries.iter().any(|used| !used) {
            return Err("voxel section palette contains an unused entry".to_owned());
        }
        let section = Self {
            palette,
            bits_per_index,
            packed_indices,
        };
        section.validate()?;
        Ok(section)
    }

    pub fn try_from_encoded(
        palette: Vec<BlockStateKey>,
        bits_per_index: u8,
        packed_indices: Vec<u64>,
    ) -> Result<Self, String> {
        let section = Self {
            palette,
            bits_per_index,
            packed_indices,
        };
        section.validate()?;
        Ok(section)
    }

    pub fn get(&self, index: usize) -> Option<&BlockStateKey> {
        self.palette.get(self.palette_index(index)?)
    }

    /// Returns the palette slot for a cell without resolving or cloning its block state.
    /// Hot meshing/collision traversals can resolve each section palette once and then use
    /// this packed index for every voxel in the section.
    pub fn palette_index(&self, index: usize) -> Option<usize> {
        if index >= SECTION_VOLUME {
            return None;
        }
        Some(read_index(&self.packed_indices, self.bits_per_index, index) as usize)
    }

    /// Updates an existing palette entry in place. A full canonical repack is needed only when
    /// adding a new state or removing the last occurrence of an existing non-air state.
    /// Bulk population should use from_states so generation packs once per section.
    pub fn set(&mut self, index: usize, state: BlockStateKey) -> Result<(), String> {
        if index >= SECTION_VOLUME {
            return Err(format!(
                "section index {index} is outside 0..{SECTION_VOLUME}"
            ));
        }
        let state = state.canonicalized()?;
        let old_index = read_index(&self.packed_indices, self.bits_per_index, index) as usize;
        if self.palette[old_index] == state {
            return Ok(());
        }

        let new_index = if state.is_air() {
            Some(0)
        } else {
            self.palette[1..]
                .binary_search(&state)
                .ok()
                .map(|index| index + 1)
        };

        if let Some(new_index) = new_index {
            let old_occurrences = (0..SECTION_VOLUME)
                .filter(|cell| {
                    read_index(&self.packed_indices, self.bits_per_index, *cell) as usize
                        == old_index
                })
                .count();
            if old_occurrences > 1 {
                write_index(
                    &mut self.packed_indices,
                    self.bits_per_index,
                    index,
                    new_index as u64,
                );
                return Ok(());
            }
        }

        let mut states = self.to_states()?;
        states[index] = state;
        *self = Self::from_states(states)?;
        Ok(())
    }

    pub fn to_states(&self) -> Result<Vec<BlockStateKey>, String> {
        self.validate()?;
        (0..SECTION_VOLUME)
            .map(|index| {
                self.get(index)
                    .cloned()
                    .ok_or_else(|| format!("invalid palette index at section cell {index}"))
            })
            .collect()
    }

    pub fn palette(&self) -> &[BlockStateKey] {
        &self.palette
    }

    pub fn bits_per_index(&self) -> u8 {
        self.bits_per_index
    }

    pub fn packed_indices(&self) -> &[u64] {
        &self.packed_indices
    }

    pub fn is_all_air(&self) -> bool {
        self.palette.len() == 1
            && self.palette[0].is_air()
            && self.packed_indices.iter().all(|word| *word == 0)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.palette.is_empty() || self.palette[0] != BlockStateKey::air() {
            return Err(
                "voxel section palette entry zero must be canonical minecraft:air".to_owned(),
            );
        }
        if self.palette.len() > SECTION_VOLUME {
            return Err("voxel section palette contains more entries than cells".to_owned());
        }
        if self.palette.iter().skip(1).any(BlockStateKey::is_air) {
            return Err("voxel section palette may contain air only at index zero".to_owned());
        }
        for state in &self.palette {
            if state.canonicalized().as_ref() != Ok(state) {
                return Err(
                    "voxel section palette contains a non-canonical block-state key".to_owned(),
                );
            }
            if state.block_id.namespace() == "minecraft"
                && state.block_id.path() == "air"
                && !state.is_air()
            {
                return Err("air block state cannot contain properties".to_owned());
            }
        }
        if self.palette[1..].windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(
                "non-air voxel section palette entries must be unique and sorted".to_owned(),
            );
        }

        let expected_bits = bits_required(self.palette.len());
        if self.bits_per_index != expected_bits {
            return Err(format!(
                "voxel section uses {} bits per index but canonical palette requires {expected_bits}",
                self.bits_per_index
            ));
        }
        let expected_words = word_count(SECTION_VOLUME, self.bits_per_index);
        if self.packed_indices.len() != expected_words {
            return Err(format!(
                "voxel section packed stream has {} words; expected {expected_words}",
                self.packed_indices.len()
            ));
        }

        let mut used_palette_entries = vec![false; self.palette.len()];
        for index in 0..SECTION_VOLUME {
            let palette_index =
                read_index(&self.packed_indices, self.bits_per_index, index) as usize;
            if palette_index >= self.palette.len() {
                return Err(format!(
                    "voxel section cell {index} references missing palette index {palette_index}"
                ));
            }
            used_palette_entries[palette_index] = true;
        }
        if used_palette_entries.iter().skip(1).any(|used| !used) {
            return Err("voxel section contains an unused non-air palette entry".to_owned());
        }

        let used_bits = SECTION_VOLUME * usize::from(self.bits_per_index);
        let trailing_bits = used_bits % u64::BITS as usize;
        if trailing_bits != 0 {
            let unused_mask = !((1_u64 << trailing_bits) - 1);
            if self
                .packed_indices
                .last()
                .is_some_and(|word| word & unused_mask != 0)
            {
                return Err(
                    "voxel section has non-zero padding bits in its packed stream".to_owned(),
                );
            }
        }
        Ok(())
    }
}

fn bits_required(palette_len: usize) -> u8 {
    (usize::BITS - (palette_len.saturating_sub(1)).leading_zeros()).max(1) as u8
}

fn word_count(index_count: usize, bits_per_index: u8) -> usize {
    (index_count * usize::from(bits_per_index)).div_ceil(u64::BITS as usize)
}

fn read_index(words: &[u64], bits_per_index: u8, index: usize) -> u64 {
    let bits = usize::from(bits_per_index);
    let bit_offset = index * bits;
    let word_index = bit_offset / u64::BITS as usize;
    let shift = bit_offset % u64::BITS as usize;
    let mask = (1_u64 << bits) - 1;
    let low = words[word_index] >> shift;
    if shift + bits <= u64::BITS as usize {
        low & mask
    } else {
        let low_bits = u64::BITS as usize - shift;
        let high_bits = bits - low_bits;
        let high_mask = (1_u64 << high_bits) - 1;
        (low | ((words[word_index + 1] & high_mask) << low_bits)) & mask
    }
}

fn write_index(words: &mut [u64], bits_per_index: u8, index: usize, value: u64) {
    let bits = usize::from(bits_per_index);
    let bit_offset = index * bits;
    let word_index = bit_offset / u64::BITS as usize;
    let shift = bit_offset % u64::BITS as usize;
    let mask = (1_u64 << bits) - 1;
    let value = value & mask;

    if shift + bits <= u64::BITS as usize {
        let shifted_mask = mask << shift;
        words[word_index] = (words[word_index] & !shifted_mask) | (value << shift);
    } else {
        let low_bits = u64::BITS as usize - shift;
        let high_bits = bits - low_bits;
        let low_mask = (1_u64 << low_bits) - 1;
        let high_mask = (1_u64 << high_bits) - 1;
        let low_value = value & low_mask;
        let high_value = value >> low_bits;
        words[word_index] = (words[word_index] & !(low_mask << shift)) | (low_value << shift);
        words[word_index + 1] = (words[word_index + 1] & !high_mask) | (high_value & high_mask);
    }
}

#[cfg(test)]
mod tests {
    use super::{SECTION_VOLUME, VoxelSection};
    use crate::voxel::BlockStateKey;

    fn state(index: usize) -> BlockStateKey {
        BlockStateKey::simple(&format!("test:block_{index:03}")).unwrap()
    }

    #[test]
    fn empty_section_is_canonical_air_and_uses_no_vertical_allocation() {
        let section = VoxelSection::uniform(BlockStateKey::air()).unwrap();
        assert_eq!(section.palette(), &[BlockStateKey::air()]);
        assert!(section.is_all_air());
        assert_eq!(section.bits_per_index(), 1);
        assert_eq!(section.packed_indices().len(), SECTION_VOLUME / 64);
    }

    #[test]
    fn packed_indices_round_trip_across_u64_word_boundaries() {
        let states: Vec<_> = (0..SECTION_VOLUME).map(|index| state(index % 70)).collect();
        let section = VoxelSection::from_states(states.clone()).unwrap();
        assert_eq!(section.palette().len(), 71);
        assert_eq!(section.bits_per_index(), 7);
        for (index, expected) in states.iter().enumerate() {
            assert_eq!(section.get(index), Some(expected));
        }
        assert_eq!(section.to_states().unwrap(), states);
    }

    #[test]
    fn palette_encoding_is_independent_of_input_discovery_order() {
        let a = state(2);
        let b = state(1);
        let mut states_a = vec![BlockStateKey::air(); SECTION_VOLUME];
        let mut states_b = states_a.clone();
        states_a[1] = a.clone();
        states_a[2] = b.clone();
        states_b[2] = b;
        states_b[1] = a;
        let first = VoxelSection::from_states(states_a).unwrap();
        let second = VoxelSection::from_states(states_b).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn repeated_palette_edits_use_existing_entries_without_growing_the_palette() {
        let mut section = VoxelSection::uniform(state(1)).unwrap();
        section.set(0, state(2)).unwrap();
        let palette_len = section.palette().len();
        section.set(1, state(2)).unwrap();
        assert_eq!(section.palette().len(), palette_len);
        assert_eq!(section.get(0), Some(&state(2)));
        assert_eq!(section.get(1), Some(&state(2)));
    }

    #[test]
    fn palette_width_transitions_are_exact_at_power_of_two_boundaries() {
        let mut states = vec![BlockStateKey::air(); SECTION_VOLUME];
        for index in 0..127 {
            states[index] = state(index);
        }
        let section = VoxelSection::from_states(states).unwrap();
        assert_eq!(section.palette().len(), 128);
        assert_eq!(section.bits_per_index(), 7);
    }

    #[test]
    fn edits_recanonicalize_palette_and_air_only_sections_can_be_removed() {
        let mut section = VoxelSection::uniform(BlockStateKey::air()).unwrap();
        section.set(2047, state(1)).unwrap();
        section.set(2048, state(2)).unwrap();
        assert_eq!(section.get(2047), Some(&state(1)));
        section.set(2047, BlockStateKey::air()).unwrap();
        assert_eq!(section.palette(), &[BlockStateKey::air(), state(2)]);
        section.set(2048, BlockStateKey::air()).unwrap();
        assert!(section.is_all_air());
    }

    #[test]
    fn encoded_section_validation_rejects_bad_width_and_palette_references() {
        let section = VoxelSection::uniform(state(3)).unwrap();
        assert!(
            VoxelSection::try_from_encoded(
                section.palette().to_vec(),
                section.bits_per_index() + 1,
                section.packed_indices().to_vec(),
            )
            .is_err()
        );

        let mut states = vec![BlockStateKey::air(); SECTION_VOLUME];
        states[1] = state(3);
        states[2] = state(4);
        let section = VoxelSection::from_states(states).unwrap();
        let mut packed = section.packed_indices().to_vec();
        packed[0] |= 0b11;
        assert!(
            VoxelSection::try_from_encoded(
                section.palette().to_vec(),
                section.bits_per_index(),
                packed,
            )
            .is_err()
        );
    }

    #[test]
    fn deterministic_serialization_round_trips() {
        let mut states = vec![BlockStateKey::air(); SECTION_VOLUME];
        states[0] = state(11);
        states[63] = state(5);
        states[64] = state(8);
        let section = VoxelSection::from_states(states).unwrap();
        let bytes = serde_json::to_vec(&section).unwrap();
        let loaded: VoxelSection = serde_json::from_slice(&bytes).unwrap();
        loaded.validate().unwrap();
        assert_eq!(section, loaded);
        assert_eq!(bytes, serde_json::to_vec(&loaded).unwrap());
    }
}
