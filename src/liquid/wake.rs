//! Bounded owner-event intake for settled-fluid donor wake candidates.
//!
//! This module consumes only actual immutable voxel-owner edited-cell events. It never enumerates
//! the settled-fluid sidecar to create work. Promoted donors must still have an exact current
//! sidecar record and an explicitly admitted reversible fluid profile.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use crate::voxel::{
    BlockPosition, VoxelFluidLedger, VoxelWorldEpoch, VoxelWorldOwner, block_chunk_address,
};
use super::{
    FluidCellSnapshot, FluidCellSurface, FluidRuntimeProfileSet, FluidWorldEpochToken,
    FluidPersistentPosition, MAX_FLUID_CELLS_PER_STEP, SettledFluidCell,
};

pub const FLUID_OWNER_WAKE_SCHEMA_VERSION: u32 = 1;
pub const MAX_FLUID_WAKE_CANDIDATES: usize = MAX_FLUID_CELLS_PER_STEP;
pub const MAX_FLUID_WAKE_EVENTS_PER_INGEST: usize = 128;
pub const MAX_FLUID_WAKE_EVENT_CELLS_PER_INGEST: usize = 1_024;

type PositionKey = (i64, i32, i64);

fn position_key(position: BlockPosition) -> PositionKey {
    (position.x, position.y, position.z)
}

fn token_for_epoch(epoch: &VoxelWorldEpoch) -> FluidWorldEpochToken {
    FluidWorldEpochToken {
        world_id: epoch.world_id().to_owned(),
        world_revision: epoch.world_revision(),
        owner_epoch_sequence: epoch.owner_epoch_sequence(),
        shape_table_revision: epoch.shape_table_revision(),
        event_feed_sequence: epoch.event_feed_sequence(),
        edit_ledger_revision: epoch.edit_ledger_revision(),
        fluid_ledger_revision: epoch.fluid_ledger_revision(),
    }
}

/// Stable across owner-epoch changes and process restarts. It deliberately excludes transient
/// revisions and absolute rebase origin; the world identity and canonical terrain tile are stable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidOwnerIdentity {
    pub world_id: String,
    pub terrain_coord: [i64; 2],
    pub source_chunk_origin: [i64; 2],
}

impl FluidOwnerIdentity {
    pub fn from_epoch(epoch: &VoxelWorldEpoch) -> Result<Self, String> {
        let identity = Self {
            world_id: epoch.world_id().to_owned(),
            terrain_coord: epoch.region().terrain_coord,
            source_chunk_origin: epoch.region().source_chunk_origin,
        };
        identity.validate()?;
        Ok(identity)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.world_id.trim().is_empty() || self.world_id.trim() != self.world_id {
            return Err("fluid wake owner identity has a non-canonical world ID".to_owned());
        }
        if self.source_chunk_origin[0].rem_euclid(8) != 0
            || self.source_chunk_origin[1].rem_euclid(8) != 0
        {
            return Err("fluid wake owner identity has an unaligned source-chunk origin".to_owned());
        }
        Ok(())
    }
}

/// One deduplicated wake target and the owner-event sequence range that caused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidWakeCandidate {
    pub position: FluidPersistentPosition,
    pub first_event_sequence: u64,
    pub last_event_sequence: u64,
}

/// Serializable, bounded event intake state. The cursor advances only after a complete event has
/// been consumed. A large batch may pause inside one event via pending_event_sequence and
/// pending_cell_offset, so no event payload is silently truncated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidOwnerEventWakeFrontier {
    pub schema_version: u32,
    pub owner_identity: FluidOwnerIdentity,
    /// Last fully consumed owner-epoch event sequence.
    pub event_cursor: u64,
    /// Set only when a bounded ingest paused part-way through this next event.
    #[serde(default)]
    pub pending_event_sequence: Option<u64>,
    #[serde(default)]
    pub pending_cell_offset: u32,
    /// Unique, absolute-XYZ-sorted owner-local wake candidates.
    pub pending_wakes: Vec<FluidWakeCandidate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidOwnerEventWakeIngestReceipt {
    pub owner_epoch_sequence: u64,
    pub event_cursor: u64,
    pub completed_events: usize,
    pub processed_event_cells: usize,
    pub queued_candidates: usize,
    pub has_more_events: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidWakePromotionReceipt {
    pub owner_epoch_sequence: u64,
    pub event_cursor: u64,
    /// Exact active fluid donors transferred to the coordinator's next-tick donor frontier.
    pub active_donor_positions: Vec<BlockPosition>,
    /// Candidates retained because their owner-local source chunk is currently unloaded.
    pub retained_unloaded_candidates: usize,
    /// Loaded candidates that were not current, finite fluid donors under the explicit profiles.
    pub discarded_non_donor_candidates: usize,
}

impl FluidOwnerEventWakeFrontier {
    /// Starts intake at the current owner sequence. Existing sidecar records are intentionally not
    /// scanned or seeded; restored frontiers must be supplied from a validated checkpoint.
    pub fn new(epoch: &VoxelWorldEpoch) -> Result<Self, String> {
        let state = Self {
            schema_version: FLUID_OWNER_WAKE_SCHEMA_VERSION,
            owner_identity: FluidOwnerIdentity::from_epoch(epoch)?,
            event_cursor: epoch.owner_epoch_sequence(),
            pending_event_sequence: None,
            pending_cell_offset: 0,
            pending_wakes: Vec::new(),
        };
        state.validate_for_epoch(epoch)?;
        Ok(state)
    }

    pub fn validate_structure(&self) -> Result<(), String> {
        if self.schema_version != FLUID_OWNER_WAKE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported fluid owner wake schema {}; expected {}",
                self.schema_version, FLUID_OWNER_WAKE_SCHEMA_VERSION
            ));
        }
        self.owner_identity.validate()?;
        match self.pending_event_sequence {
            Some(sequence) => {
                let expected = self.event_cursor.checked_add(1)
                    .ok_or_else(|| "fluid owner wake event cursor overflowed".to_owned())?;
                if sequence != expected || self.pending_cell_offset == 0 {
                    return Err("fluid owner wake partial-event cursor is inconsistent".to_owned());
                }
            }
            None if self.pending_cell_offset != 0 => {
                return Err("fluid owner wake cell offset has no pending event".to_owned());
            }
            None => {}
        }
        if self.pending_wakes.len() > MAX_FLUID_WAKE_CANDIDATES {
            return Err(format!(
                "fluid owner wake queue has {} candidates; limit is {MAX_FLUID_WAKE_CANDIDATES}",
                self.pending_wakes.len()
            ));
        }
        let sequence_ceiling = self.pending_event_sequence.unwrap_or(self.event_cursor);
        let mut previous = None;
        for candidate in &self.pending_wakes {
            let key = (
                candidate.position.x,
                candidate.position.y,
                candidate.position.z,
            );
            if previous.is_some_and(|prior| prior >= key) {
                return Err("fluid owner wake candidates must be unique and sorted by absolute XYZ".to_owned());
            }
            previous = Some(key);
            if candidate.first_event_sequence == 0
                || candidate.first_event_sequence > candidate.last_event_sequence
                || candidate.last_event_sequence > sequence_ceiling
            {
                return Err("fluid owner wake candidate event provenance is inconsistent".to_owned());
            }
        }
        Ok(())
    }

    /// Rebind validation uses stable owner identity, not transient epoch equality. The event
    /// cursor must still be representable by the current owner's bounded event history.
    pub fn validate_for_epoch(&self, epoch: &VoxelWorldEpoch) -> Result<(), String> {
        self.validate_structure()?;
        let current = FluidOwnerIdentity::from_epoch(epoch)?;
        if self.owner_identity != current {
            return Err("fluid owner wake checkpoint belongs to a different stable owner identity".to_owned());
        }
        if self.event_cursor > epoch.owner_epoch_sequence()
            || self.pending_event_sequence.is_some_and(|sequence| sequence > epoch.owner_epoch_sequence())
        {
            return Err("fluid owner wake cursor is newer than the current owner epoch".to_owned());
        }
        for candidate in &self.pending_wakes {
            let address = block_chunk_address(candidate.position.x, candidate.position.z);
            if !epoch.region().contains_source_chunk([address.chunk_x, address.chunk_z]) {
                return Err(format!(
                    "fluid owner wake candidate {:?} is outside its stable owner region",
                    BlockPosition::from(candidate.position)
                ));
            }
        }
        Ok(())
    }

    /// Consume a bounded prefix of immutable owner events. Every edited cell wakes itself and its
    /// downward/four-horizontal neighborhood, restricted to this owner tile. History gaps,
    /// stale epochs, malformed events and queue overflow reject the complete mutation.
    pub fn ingest_owner_events(
        &mut self,
        owner: &VoxelWorldOwner,
        max_events: usize,
    ) -> Result<FluidOwnerEventWakeIngestReceipt, String> {
        if max_events == 0 || max_events > MAX_FLUID_WAKE_EVENTS_PER_INGEST {
            return Err(format!(
                "fluid owner wake event budget must be in 1..={MAX_FLUID_WAKE_EVENTS_PER_INGEST}"
            ));
        }
        let epoch = owner.read_epoch()?;
        self.validate_for_epoch(&epoch)?;
        let token = token_for_epoch(&epoch);
        let events = epoch.events_after(self.event_cursor)?;
        if events.is_empty() {
            if self.pending_event_sequence.is_some()
                || self.event_cursor != epoch.owner_epoch_sequence()
            {
                return Err("fluid owner event history is incomplete or has been evicted".to_owned());
            }
            return Ok(FluidOwnerEventWakeIngestReceipt {
                owner_epoch_sequence: epoch.owner_epoch_sequence(),
                event_cursor: self.event_cursor,
                completed_events: 0,
                processed_event_cells: 0,
                queued_candidates: self.pending_wakes.len(),
                has_more_events: false,
            });
        }

        let mut staged = self.clone();
        let mut queued = staged.pending_wakes.iter().copied()
            .map(|candidate| (
                (candidate.position.x, candidate.position.y, candidate.position.z),
                candidate,
            ))
            .collect::<BTreeMap<_, _>>();
        let mut completed_events = 0usize;
        let mut processed_event_cells = 0usize;
        let mut partial_event = false;

        for event in events.iter().take(max_events) {
            let expected_sequence = staged.pending_event_sequence.unwrap_or(
                staged.event_cursor.checked_add(1)
                    .ok_or_else(|| "fluid owner wake event cursor overflowed".to_owned())?
            );
            if event.sequence != expected_sequence
                || event.owner_epoch_sequence != event.sequence
                || event.world_id != staged.owner_identity.world_id
            {
                return Err(format!(
                    "fluid owner event stream is discontinuous or belongs to another world at sequence {}",
                    event.sequence
                ));
            }
            let mut cell_index = if staged.pending_event_sequence.is_some() {
                staged.pending_cell_offset as usize
            } else {
                0
            };
            if cell_index > event.edited_cells.len() {
                return Err("fluid owner wake partial-event offset exceeds its event payload".to_owned());
            }

            while cell_index < event.edited_cells.len() {
                if processed_event_cells >= MAX_FLUID_WAKE_EVENT_CELLS_PER_INGEST {
                    staged.pending_event_sequence = Some(event.sequence);
                    staged.pending_cell_offset = u32::try_from(cell_index)
                        .map_err(|_| "fluid owner wake event-cell offset overflowed".to_owned())?;
                    partial_event = true;
                    break;
                }
                let edited = &event.edited_cells[cell_index];
                let edited_address = block_chunk_address(edited.position.x, edited.position.z);
                if [edited_address.chunk_x, edited_address.chunk_z] != edited.source_chunk_coord
                    || !epoch.region().contains_source_chunk(edited.source_chunk_coord)
                {
                    return Err(format!(
                        "fluid owner event sequence {} contains an edited cell outside its source owner",
                        event.sequence
                    ));
                }

                let mut neighborhood = Vec::with_capacity(6);
                neighborhood.push(edited.position);
                if let Some(y) = edited.position.y.checked_sub(1) {
                    neighborhood.push(BlockPosition { y, ..edited.position });
                }
                for (dx, dz) in [(-1_i64, 0_i64), (1, 0), (0, -1), (0, 1)] {
                    if let (Some(x), Some(z)) = (
                        edited.position.x.checked_add(dx),
                        edited.position.z.checked_add(dz),
                    ) {
                        neighborhood.push(BlockPosition { x, z, ..edited.position });
                    }
                }

                for position in neighborhood {
                    let address = block_chunk_address(position.x, position.z);
                    if !epoch.region().contains_source_chunk([address.chunk_x, address.chunk_z]) {
                        continue;
                    }
                    let key = position_key(position);
                    if let Some(candidate) = queued.get_mut(&key) {
                        candidate.last_event_sequence = event.sequence;
                    } else {
                        if queued.len() >= MAX_FLUID_WAKE_CANDIDATES {
                            return Err(format!(
                                "fluid owner wake queue overflowed its {MAX_FLUID_WAKE_CANDIDATES}-candidate bound"
                            ));
                        }
                        queued.insert(key, FluidWakeCandidate {
                            position: position.into(),
                            first_event_sequence: event.sequence,
                            last_event_sequence: event.sequence,
                        });
                    }
                }
                cell_index += 1;
                processed_event_cells += 1;
            }

            if partial_event {
                break;
            }
            staged.event_cursor = event.sequence;
            staged.pending_event_sequence = None;
            staged.pending_cell_offset = 0;
            completed_events += 1;
        }

        if !partial_event && completed_events == events.len()
            && staged.event_cursor != epoch.owner_epoch_sequence()
        {
            return Err("fluid owner event history ended before the captured owner epoch".to_owned());
        }
        staged.pending_wakes = queued.into_values().collect();
        staged.validate_for_epoch(&epoch)?;

        let current = owner.read_epoch()?;
        if token_for_epoch(&current) != token {
            return Err("voxel owner epoch changed during fluid wake intake".to_owned());
        }

        let has_more_events = partial_event || completed_events < events.len();
        *self = staged;
        Ok(FluidOwnerEventWakeIngestReceipt {
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            event_cursor: self.event_cursor,
            completed_events,
            processed_event_cells,
            queued_candidates: self.pending_wakes.len(),
            has_more_events,
        })
    }

    /// Promote only queued candidates that still have an exact current sidecar record and an
    /// explicit finite-fluid profile. Loaded non-donors are retired; unloaded owner-local
    /// candidates remain queued. The mutation is committed only after a second epoch/revision
    /// check. No sidecar-wide scan or fabricated donor seed is performed.
    pub fn promote_active_donor_wakes(
        &mut self,
        owner: &VoxelWorldOwner,
        fluid_ledger: &VoxelFluidLedger,
        profiles: &FluidRuntimeProfileSet,
    ) -> Result<FluidWakePromotionReceipt, String> {
        if profiles.is_empty() {
            return Err("fluid wake promotion requires a complete explicit profile set".to_owned());
        }
        let epoch = owner.read_epoch()?;
        self.validate_for_epoch(&epoch)?;
        let token = token_for_epoch(&epoch);
        if fluid_ledger.revision_for_world(&token.world_id) != token.fluid_ledger_revision {
            return Err("fluid wake promotion rejected a stale world fluid-ledger revision".to_owned());
        }

        let mut retained = Vec::new();
        let mut active = Vec::new();
        let mut discarded = 0usize;
        for candidate in &self.pending_wakes {
            let position = BlockPosition::from(candidate.position);
            let address = block_chunk_address(position.x, position.z);
            if !epoch.is_chunk_loaded([address.chunk_x, address.chunk_z]) {
                retained.push(*candidate);
                continue;
            }
            let Some(block_state) = epoch.region().get_block_state(position)
                .map_err(|error| format!("could not inspect fluid wake candidate {position:?}: {error}"))?
            else {
                discarded += 1;
                continue;
            };
            let canonical_state = epoch.registry().canonicalize(&block_state)
                .map_err(|error| format!("fluid wake candidate {position:?} has an invalid canonical state: {error}"))?;
            let Some(record) = fluid_ledger.get(&token.world_id, position) else {
                discarded += 1;
                continue;
            };
            record.validate()?;
            if record.block_state != canonical_state {
                return Err(format!(
                    "fluid wake candidate {position:?} has a sidecar state pin that differs from the current owner"
                ));
            }
            let surface = profiles.get(&canonical_state).ok_or_else(|| {
                format!("fluid wake candidate state {canonical_state:?} has no explicit admitted profile")
            })?.clone();
            let fluid = SettledFluidCell {
                kind: record.value.kind,
                level: record.value.level,
                source: record.value.source,
            };
            let sample = FluidCellSnapshot {
                position,
                block_state: canonical_state.clone(),
                fluid: Some(fluid),
                surface: surface.clone(),
            };
            super::block_fluid::validate_fluid_cell_snapshot(&sample)?;

            match surface {
                FluidCellSurface::Fluid { ref mapping }
                    if !fluid.source && mapping.state_for(&fluid) == Some(&canonical_state) =>
                {
                    active.push(position);
                }
                _ => discarded += 1,
            }
        }

        let current = owner.read_epoch()?;
        if token_for_epoch(&current) != token
            || fluid_ledger.revision_for_world(&token.world_id) != token.fluid_ledger_revision
        {
            return Err("fluid owner or sidecar revision changed during wake promotion".to_owned());
        }

        active.sort_unstable_by_key(|position| position_key(*position));
        active.dedup_by_key(|position| position_key(*position));
        self.pending_wakes = retained;
        Ok(FluidWakePromotionReceipt {
            owner_epoch_sequence: token.owner_epoch_sequence,
            event_cursor: self.event_cursor,
            active_donor_positions: active,
            retained_unloaded_candidates: self.pending_wakes.len(),
            discarded_non_donor_candidates: discarded,
        })
    }
}
