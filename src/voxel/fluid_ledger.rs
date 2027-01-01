//! World-scoped settled-fluid sidecar state for canonical voxel owners.
//!
//! Records use absolute block coordinates and pin every fluid value to the exact canonical
//! block state stored by the voxel owner. This module deliberately does not depend on the liquid
//! planner, PBF particles, chunk-local palette indices, GPU addresses or inferred state codecs.

use std::{
    collections::BTreeMap,
    sync::Arc,
};

use bevy::prelude::Resource;
use serde::{Deserialize, Serialize};

use super::{BlockPosition, BlockStateKey, FluidKind};

type AbsolutePositionKey = [i64; 3];

fn position_key(position: BlockPosition) -> AbsolutePositionKey {
    [position.x, i64::from(position.y), position.z]
}

fn position_from_key(position: AbsolutePositionKey) -> BlockPosition {
    BlockPosition {
        x: position[0],
        y: i32::try_from(position[1]).expect("fluid sidecar keys originate from BlockPosition"),
        z: position[2],
    }
}

/// Target-side settled fluid amount. No maximum level, property name or source convention is
/// inferred here; those rules belong to a caller-supplied explicit codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelFluidValue {
    pub kind: FluidKind,
    pub level: u8,
    pub source: bool,
}

impl VoxelFluidValue {
    pub fn validate(&self) -> Result<(), String> {
        if self.level == 0 {
            return Err("settled voxel fluid level must be non-zero".to_owned());
        }
        Ok(())
    }
}

/// One world-level fluid sidecar value, pinned to the exact canonical block state it represents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelFluidRecord {
    pub block_state: BlockStateKey,
    pub value: VoxelFluidValue,
}

impl VoxelFluidRecord {
    pub fn validate(&self) -> Result<(), String> {
        let canonical = self.block_state.canonicalized()?;
        if canonical != self.block_state {
            return Err("voxel fluid record block state is not canonical".to_owned());
        }
        self.value.validate()
    }
}

/// Complete expected/next write for one absolute block position.
///
/// Both fluid records include their canonical block-state pin. A caller cannot update the
/// sidecar independently from the corresponding owner state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelFluidCellWrite {
    pub position: BlockPosition,
    pub expected_block_state: BlockStateKey,
    pub next_block_state: BlockStateKey,
    pub expected_fluid: Option<VoxelFluidRecord>,
    pub next_fluid: Option<VoxelFluidRecord>,
}

/// One exact cell transition included in an atomic single-owner fluid commit receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelFluidCommittedCellWrite {
    pub position: BlockPosition,
    pub previous_block_state: BlockStateKey,
    pub block_state: BlockStateKey,
    pub previous_fluid: Option<VoxelFluidRecord>,
    pub fluid: Option<VoxelFluidRecord>,
    pub source_chunk_coord: [i64; 2],
    pub chunk_revision: u64,
    pub edit_ledger_revision: u64,
    pub fluid_ledger_revision: u64,
}

/// Receipt for one atomic owner + edit-ledger + fluid-ledger publication.
#[derive(Clone, Debug)]
pub struct VoxelFluidCommitReceipt {
    pub epoch: Arc<super::VoxelWorldEpoch>,
    pub world_id: String,
    pub world_revision: u64,
    pub owner_epoch_sequence: u64,
    pub edit_ledger_revision: u64,
    pub fluid_ledger_revision: u64,
    pub event_feed_sequence: u64,
    pub chunk_event_sequences: Vec<([i64; 2], u64)>,
    pub writes: Vec<VoxelFluidCommittedCellWrite>,
}

/// Per-world settled fluid storage. Entries survive owner-region unloads and are indexed by
/// absolute XYZ rather than chunk-local or GPU coordinates.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct VoxelFluidLedger {
    by_world: BTreeMap<String, BTreeMap<AbsolutePositionKey, VoxelFluidRecord>>,
    world_revisions: BTreeMap<String, u64>,
}

impl VoxelFluidLedger {
    /// Returns the monotonic settled-fluid revision for a world, or zero when not initialized.
    pub fn revision_for_world(&self, world_id: &str) -> u64 {
        self.world_revisions.get(world_id).copied().unwrap_or_default()
    }

    /// Reads the current absolute-position record without cloning it.
    pub fn get(&self, world_id: &str, position: BlockPosition) -> Option<&VoxelFluidRecord> {
        self.by_world
            .get(world_id)
            .and_then(|records| records.get(&position_key(position)))
    }

    /// Returns stable absolute-XYZ records for a world, independent of current streaming state.
    pub fn entries_for_world(&self, world_id: &str) -> Vec<(BlockPosition, VoxelFluidRecord)> {
        self.by_world
            .get(world_id)
            .into_iter()
            .flat_map(|records| records.iter())
            .map(|(position, record)| (position_from_key(*position), record.clone()))
            .collect()
    }

    pub fn record_count(&self, world_id: &str) -> usize {
        self.by_world.get(world_id).map_or(0, BTreeMap::len)
    }

    /// Restores one persisted world once. The owner must subsequently validate each record
    /// against its canonical registry/region before this ledger is used for commits.
    ///
    /// The supplied revision is the persisted world cursor, not a recomputed count: updates and
    /// removals can make the revision greater than the number of currently live records.
    pub fn restore_world_if_absent(
        &mut self,
        world_id: &str,
        persisted_revision: u64,
        entries: impl IntoIterator<Item = (BlockPosition, VoxelFluidRecord)>,
    ) -> Result<(), String> {
        if world_id.trim().is_empty() {
            return Err("voxel fluid restoration requires a non-empty world identity".to_owned());
        }
        if self.by_world.contains_key(world_id) || self.world_revisions.contains_key(world_id) {
            return Ok(());
        }

        let mut staged = BTreeMap::new();
        for (position, record) in entries {
            record.validate()?;
            if staged.insert(position_key(position), record).is_some() {
                return Err(format!("persisted voxel fluid ledger repeats {position:?}"));
            }
        }
        if persisted_revision < staged.len() as u64 {
            return Err(format!(
                "persisted voxel fluid revision {persisted_revision} is below its {} live records",
                staged.len()
            ));
        }

        self.by_world.insert(world_id.to_owned(), staged);
        self.world_revisions.insert(world_id.to_owned(), persisted_revision);
        Ok(())
    }

    /// Apply one already-validated transaction delta. This is intentionally crate-private so
    /// normal runtime mutation can only occur through VoxelWorldOwner's atomic commit boundary.
    pub(crate) fn set_record(
        &mut self,
        world_id: &str,
        position: BlockPosition,
        record: Option<VoxelFluidRecord>,
    ) -> Result<u64, String> {
        if world_id.trim().is_empty() {
            return Err("voxel fluid records require a non-empty world identity".to_owned());
        }
        if let Some(record) = &record {
            record.validate()?;
        }
        let key = position_key(position);
        let current = self.get(world_id, position).cloned();
        if current == record {
            return Ok(self.revision_for_world(world_id));
        }

        let revision = self
            .revision_for_world(world_id)
            .checked_add(1)
            .ok_or_else(|| format!("voxel fluid revision overflowed for world '{world_id}'"))?;
        let records = self.by_world.entry(world_id.to_owned()).or_default();
        match record {
            Some(record) => {
                records.insert(key, record);
            }
            None => {
                records.remove(&key);
            }
        }
        self.world_revisions.insert(world_id.to_owned(), revision);
        Ok(revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(x: i64, y: i32, z: i64) -> BlockPosition {
        BlockPosition { x, y, z }
    }

    fn record(block_state: &str, level: u8) -> VoxelFluidRecord {
        VoxelFluidRecord {
            block_state: BlockStateKey::simple(block_state).unwrap(),
            value: VoxelFluidValue {
                kind: FluidKind::Water,
                level,
                source: false,
            },
        }
    }

    #[test]
    fn restore_is_world_scoped_sorted_and_preserves_persisted_revision() {
        let mut ledger = VoxelFluidLedger::default();
        ledger
            .restore_world_if_absent(
                "world-a",
                9,
                [
                    (position(2, 4, -1), record("test:water", 2)),
                    (position(-3, 4, 8), record("test:water", 4)),
                ],
            )
            .unwrap();

        assert_eq!(ledger.revision_for_world("world-a"), 9);
        assert_eq!(ledger.revision_for_world("world-b"), 0);
        assert_eq!(ledger.record_count("world-a"), 2);
        let entries = ledger.entries_for_world("world-a");
        assert_eq!(entries[0].0, position(-3, 4, 8));
        assert_eq!(entries[1].0, position(2, 4, -1));
        assert_eq!(ledger.get("world-a", position(2, 4, -1)), Some(&record("test:water", 2)));
        assert_eq!(ledger.get("world-b", position(2, 4, -1)), None);
    }

    #[test]
    fn restore_rejects_duplicate_positions_invalid_values_and_bad_revisions() {
        let mut ledger = VoxelFluidLedger::default();
        let duplicate = ledger
            .restore_world_if_absent(
                "world-a",
                2,
                [
                    (position(1, 1, 1), record("test:water", 1)),
                    (position(1, 1, 1), record("test:water", 2)),
                ],
            )
            .unwrap_err();
        assert!(duplicate.contains("repeats"));

        let invalid = VoxelFluidLedger::default().restore_world_if_absent(
            "world-b",
            1,
            [(position(0, 0, 0), record("test:water", 0))],
        );
        assert!(invalid.is_err());

        let bad_revision = VoxelFluidLedger::default().restore_world_if_absent(
            "world-c",
            0,
            [(position(0, 0, 0), record("test:water", 1))],
        );
        assert!(bad_revision.is_err());
    }
}
