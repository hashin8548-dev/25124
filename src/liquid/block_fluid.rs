//! Deterministic CPU reference for settled, block-space fluid transitions.
//!
//! This is separate from the PBF particle owner. It consumes a revision-tagged view of
//! canonical block states and explicit state encodings supplied by a voxel registry adapter.
//! It produces a sorted intent only; it never mutates a voxel owner, edit ledger, terrain
//! stream, or GPU particle queue.
//!
//! These are target-runtime rules, not Minecraft parity. Exact game flow, source regeneration,
//! displacement and waterlogging must be supplied by source-backed profiles. Missing cells are
//! unavailable, never implicit air.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::voxel::{BlockPosition, BlockStateKey, FluidKind, VoxelWorldEpoch};

pub const MAX_FLUID_CELLS_PER_STEP: usize = 16_384;
pub const MAX_FLUID_DONORS_PER_STEP: usize = 4_096;
pub const MAX_FLUID_WRITES_PER_STEP: usize = 8_192;
pub const MAX_FLUID_PROFILE_STATES: usize = 256;
pub const FLUID_PERSISTENCE_SCHEMA_VERSION: u32 = 3;
pub const LEGACY_FLUID_PERSISTENCE_SCHEMA_VERSION: u32 = 2;

/// Exact canonical voxel epoch used to derive a fluid intent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidWorldEpochToken {
    pub world_id: String,
    pub world_revision: u64,
    pub owner_epoch_sequence: u64,
    pub shape_table_revision: u64,
    pub event_feed_sequence: u64,
    pub edit_ledger_revision: u64,
    /// World-level settled-fluid sidecar cursor captured with the canonical owner epoch.
    #[serde(default)]
    pub fluid_ledger_revision: u64,
}

/// One explicitly declared canonical block state for a fluid amount/source pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidStateMapping {
    pub level: u8,
    pub source: bool,
    pub state: BlockStateKey,
}

/// Reversible mapping between settled fluid data and canonical fluid-block states.
///
/// Every non-source level and one source state at max_level must be explicitly encoded.
/// No property name, level convention, source convention, or dry block identity is inferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidBlockStateMap {
    pub kind: FluidKind,
    pub max_level: u8,
    pub dry_state: BlockStateKey,
    pub states: Vec<FluidStateMapping>,
}

impl FluidBlockStateMap {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_level == 0 {
            return Err("fluid block profile max_level must be non-zero".to_owned());
        }
        if self.states.is_empty() || self.states.len() > MAX_FLUID_PROFILE_STATES {
            return Err(format!(
                "fluid block profile must contain 1..={MAX_FLUID_PROFILE_STATES} state mappings"
            ));
        }
        require_canonical_state(&self.dry_state, "fluid profile dry state")?;

        let mut seen_codes = BTreeSet::new();
        let mut seen_states = BTreeSet::new();
        let mut non_source_levels = BTreeSet::new();
        let mut source_count = 0usize;
        for mapping in &self.states {
            if mapping.level == 0 || mapping.level > self.max_level {
                return Err(format!(
                    "fluid profile state level {} is outside 1..={}",
                    mapping.level, self.max_level
                ));
            }
            if mapping.source && mapping.level != self.max_level {
                return Err("source fluid state must use max_level".to_owned());
            }
            if !seen_codes.insert((mapping.level, mapping.source)) {
                return Err(format!(
                    "fluid profile repeats state mapping ({}, source={})",
                    mapping.level, mapping.source
                ));
            }
            require_canonical_state(&mapping.state, "fluid profile state")?;
            if !seen_states.insert(mapping.state.clone()) {
                return Err("fluid profile state encodings must be reversible".to_owned());
            }
            if mapping.state == self.dry_state {
                return Err("fluid state encoding must differ from its dry state".to_owned());
            }
            if mapping.source {
                source_count += 1;
            } else {
                non_source_levels.insert(mapping.level);
            }
        }

        if source_count != 1 {
            return Err("fluid profile must encode exactly one source state".to_owned());
        }
        if non_source_levels.len() != usize::from(self.max_level)
            || (1..=self.max_level).any(|level| !non_source_levels.contains(&level))
        {
            return Err("fluid profile must encode every non-source level".to_owned());
        }
        if !seen_codes.contains(&(self.max_level, true)) {
            return Err("fluid profile is missing its source state encoding".to_owned());
        }
        Ok(())
    }

    pub fn state_for(&self, fluid: &SettledFluidCell) -> Option<&BlockStateKey> {
        if fluid.kind != self.kind || fluid.level == 0 || fluid.level > self.max_level {
            return None;
        }
        self.states
            .iter()
            .find(|mapping| mapping.level == fluid.level && mapping.source == fluid.source)
            .map(|mapping| &mapping.state)
    }
}

/// Settled block-space fluid state. It is not a PBF particle or a GPU buffer index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettledFluidCell {
    pub kind: FluidKind,
    pub level: u8,
    pub source: bool,
}

/// Absolute block position stored by the liquid persistence sidecar.
///
/// This uses explicit scalar coordinates because the shared `BlockPosition` intentionally
/// has no serialization contract. It is not a chunk-local or GPU coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidPersistentPosition {
    pub x: i64,
    pub y: i32,
    pub z: i64,
}

impl From<BlockPosition> for FluidPersistentPosition {
    fn from(position: BlockPosition) -> Self {
        Self { x: position.x, y: position.y, z: position.z }
    }
}

impl From<FluidPersistentPosition> for BlockPosition {
    fn from(position: FluidPersistentPosition) -> Self {
        Self { x: position.x, y: position.y, z: position.z }
    }
}

/// One durable settled-fluid sidecar entry pinned to its canonical voxel state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidPersistentCell {
    pub position: FluidPersistentPosition,
    pub block_state: BlockStateKey,
    pub fluid: SettledFluidCell,
}

/// Deterministic sidecar checkpoint captured from one exact voxel owner epoch.
///
/// The voxel owner remains authoritative for block states. The checkpoint is stored beside the
/// owner's durable snapshot and may only be restored against the same world/revision/ledger token.
/// The caller must persist/replace both artifacts atomically; this type does not write storage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidPersistenceCheckpoint {
    pub schema_version: u32,
    pub token: FluidWorldEpochToken,
    pub tick: u64,
    #[serde(default)]
    pub donor_cursor: FluidDonorCursor,
    /// None means the fixed-step frontier has never been initialized; Some(empty) means it
    /// was initialized but currently contains no active donors. Positions are absolute XYZ.
    #[serde(default)]
    pub active_donor_frontier: Option<Vec<FluidPersistentPosition>>,
    /// Persisted event-driven wake intake, including stable owner identity, dedupe queue and
    /// owner-event sequence cursor. The coordinator must save it atomically with this checkpoint.
    #[serde(default)]
    pub owner_event_wake_frontier: Option<super::wake::FluidOwnerEventWakeFrontier>,
    pub cells: Vec<FluidPersistentCell>,
}

impl FluidPersistenceCheckpoint {
    /// Capture only fluid-bearing cells in canonical absolute-position order. The legacy
    /// API leaves the runtime frontier uninitialized for sidecar-only callers.
    pub fn capture(snapshot: &FluidWorldSnapshot) -> Result<Self, String> {
        Self::capture_with_cursor(snapshot, FluidDonorCursor::default())
    }

    /// Capture the canonical sidecar and round-robin cursor without asserting that the
    /// fixed-step runtime frontier has been initialized.
    pub fn capture_with_cursor(
        snapshot: &FluidWorldSnapshot,
        donor_cursor: FluidDonorCursor,
    ) -> Result<Self, String> {
        Self::capture_with_runtime_state(snapshot, None, donor_cursor)
    }

    /// Capture the exact runtime scheduling state beside the settled-fluid sidecar.
    ///
    /// None means no fixed-step frontier has ever been initialized. Some(empty) is an
    /// initialized but currently empty frontier. Every listed donor must have a persisted
    /// settled-fluid sidecar cell in this same snapshot. Input order is normalized to absolute
    /// XYZ order; duplicate donors and frontiers larger than the bounded runtime limit fail.
    /// The cursor is independent of current frontier membership: it may point at the last
    /// donor from a prior tick that no longer remains active after a save.
    pub fn capture_with_runtime_state(
        snapshot: &FluidWorldSnapshot,
        active_donor_frontier: Option<&[BlockPosition]>,
        donor_cursor: FluidDonorCursor,
    ) -> Result<Self, String> {
        Self::capture_with_runtime_state_and_wakes(snapshot, active_donor_frontier, donor_cursor, None)
    }

    /// Capture settled cells, the caller's active donor frontier/cursor and the bounded owner-event
    /// wake intake in one serializable liquid checkpoint.
    pub fn capture_with_runtime_state_and_wakes(
        snapshot: &FluidWorldSnapshot,
        active_donor_frontier: Option<&[BlockPosition]>,
        donor_cursor: FluidDonorCursor,
        owner_event_wake_frontier: Option<&super::wake::FluidOwnerEventWakeFrontier>,
    ) -> Result<Self, String> {
        let mut ordered = BTreeMap::<PositionKey, FluidPersistentCell>::new();
        let mut seen = BTreeSet::new();
        for sample in &snapshot.cells {
            validate_cell(sample)?;
            let key = position_key(sample.position);
            if !seen.insert(key) {
                return Err(format!("fluid persistence snapshot repeats cell {:?}", sample.position));
            }
            if let Some(fluid) = sample.fluid {
                ordered.insert(key, FluidPersistentCell {
                    position: sample.position.into(),
                    block_state: sample.block_state.clone(),
                    fluid,
                });
            }
        }

        let active_donor_frontier = if let Some(frontier) = active_donor_frontier {
            if frontier.len() > MAX_FLUID_CELLS_PER_STEP {
                return Err(format!(
                    "fluid persistence donor frontier has {} entries; limit is {MAX_FLUID_CELLS_PER_STEP}",
                    frontier.len()
                ));
            }
            let mut positions = frontier.iter().copied()
                .map(FluidPersistentPosition::from)
                .collect::<Vec<_>>();
            positions.sort_unstable();
            if positions.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err("fluid persistence donor frontier contains duplicate absolute positions".to_owned());
            }
            for position in &positions {
                if !ordered.contains_key(&(position.x, position.y, position.z)) {
                    return Err(format!(
                        "active fluid donor {:?} is missing from the persisted fluid sidecar",
                        BlockPosition::from(*position)
                    ));
                }
            }
            Some(positions)
        } else {
            None
        };

        let checkpoint = Self {
            schema_version: FLUID_PERSISTENCE_SCHEMA_VERSION,
            token: snapshot.token.clone(),
            tick: snapshot.tick,
            donor_cursor,
            active_donor_frontier,
            owner_event_wake_frontier: owner_event_wake_frontier.cloned(),
            cells: ordered.into_values().collect(),
        };
        checkpoint.validate_structure()?;
        Ok(checkpoint)
    }

    pub fn validate_structure(&self) -> Result<(), String> {
        if self.schema_version != FLUID_PERSISTENCE_SCHEMA_VERSION
            && self.schema_version != LEGACY_FLUID_PERSISTENCE_SCHEMA_VERSION
        {
            return Err(format!(
                "unsupported fluid persistence schema {}; expected {} or legacy {}",
                self.schema_version, FLUID_PERSISTENCE_SCHEMA_VERSION,
                LEGACY_FLUID_PERSISTENCE_SCHEMA_VERSION
            ));
        }
        if self.schema_version == LEGACY_FLUID_PERSISTENCE_SCHEMA_VERSION
            && self.owner_event_wake_frontier.is_some()
        {
            return Err("legacy fluid persistence schema cannot contain an owner-event wake frontier".to_owned());
        }
        if self.token.world_id.trim().is_empty()
            || self.token.world_id.trim() != self.token.world_id
        {
            return Err("fluid persistence checkpoint has a non-canonical world ID".to_owned());
        }
        let mut previous = None;
        let mut stored_positions = BTreeSet::new();
        for entry in &self.cells {
            let key = (entry.position.x, entry.position.y, entry.position.z);
            if previous.is_some_and(|prior| prior >= key) {
                return Err("fluid persistence cells must be unique and sorted by absolute XYZ".to_owned());
            }
            previous = Some(key);
            stored_positions.insert(entry.position);
            require_canonical_state(&entry.block_state, "fluid persistence block state")?;
            if entry.fluid.level == 0 {
                return Err("persisted settled fluid level must be non-zero".to_owned());
            }
        }
        if let Some(frontier) = &self.active_donor_frontier {
            if frontier.len() > MAX_FLUID_CELLS_PER_STEP {
                return Err(format!(
                    "fluid persistence donor frontier has {} entries; limit is {MAX_FLUID_CELLS_PER_STEP}",
                    frontier.len()
                ));
            }
            let mut previous_frontier = None;
            for position in frontier {
                if previous_frontier.is_some_and(|prior| prior >= *position) {
                    return Err(
                        "fluid persistence donor frontier must be unique and sorted by absolute XYZ".to_owned()
                    );
                }
                previous_frontier = Some(*position);
                if !stored_positions.contains(position) {
                    return Err(format!(
                        "active fluid donor {:?} is missing from the persisted fluid sidecar",
                        BlockPosition::from(*position)
                    ));
                }
            }
        }
        if let Some(wakes) = &self.owner_event_wake_frontier {
            wakes.validate_structure()?;
            if wakes.owner_identity.world_id != self.token.world_id
                || wakes.event_cursor > self.token.owner_epoch_sequence
                || wakes.pending_event_sequence.is_some_and(|sequence| sequence > self.token.owner_epoch_sequence)
            {
                return Err("fluid persistence owner-event wake frontier does not match its captured world epoch".to_owned());
            }
        }
        Ok(())
    }

    /// Refuse restore when the voxel owner or edit ledger has moved since capture.
    pub fn validate_current_epoch(&self, current: &FluidWorldEpochToken) -> Result<(), String> {
        self.validate_structure()?;
        if &self.token != current {
            return Err("fluid persistence checkpoint belongs to a stale voxel owner epoch".to_owned());
        }
        Ok(())
    }

    /// Validate both the full captured revision token and the stable identity of the embedded
    /// owner-event wake frontier before restoring or acknowledging scheduler state.
    pub fn validate_for_owner_epoch(&self, epoch: &VoxelWorldEpoch) -> Result<(), String> {
        let current = FluidWorldEpochToken {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            shape_table_revision: epoch.shape_table_revision(),
            event_feed_sequence: epoch.event_feed_sequence(),
            edit_ledger_revision: epoch.edit_ledger_revision(),
            fluid_ledger_revision: epoch.fluid_ledger_revision(),
        };
        self.validate_current_epoch(&current)?;
        if let Some(wakes) = &self.owner_event_wake_frontier {
            wakes.validate_for_epoch(epoch)?;
        }
        Ok(())
    }

    /// Restore the exact fixed-step scheduler state only against the same owner and ledger epoch.
    ///
    /// This validates the schema, frontier ordering/sidecar coverage and the complete owner
    /// revision token before returning state to the coordinator. The caller remains responsible
    /// for atomically persisting this checkpoint beside the canonical owner snapshot.
    pub fn restore_runtime_state(
        &self,
        current: &FluidWorldEpochToken,
    ) -> Result<FluidRuntimeCheckpointState, String> {
        self.validate_current_epoch(current)?;
        if self.owner_event_wake_frontier.is_some() {
            return Err("restoring an owner-event wake frontier requires stable owner-epoch validation".to_owned());
        }
        Ok(self.restored_runtime_state())
    }

    /// Restore scheduler state only after both transient epoch tokens and stable owner identity
    /// have been checked against the current immutable owner epoch.
    pub fn restore_runtime_state_for_owner_epoch(
        &self,
        epoch: &VoxelWorldEpoch,
    ) -> Result<FluidRuntimeCheckpointState, String> {
        self.validate_for_owner_epoch(epoch)?;
        Ok(self.restored_runtime_state())
    }

    fn restored_runtime_state(&self) -> FluidRuntimeCheckpointState {
        FluidRuntimeCheckpointState {
            tick: self.tick,
            active_donor_frontier: self.active_donor_frontier.as_ref().map(|positions| {
                positions.iter().copied().map(BlockPosition::from).collect()
            }),
            donor_cursor: self.donor_cursor,
            owner_event_wake_frontier: self.owner_event_wake_frontier.clone(),
        }
    }

    /// Ensure the sidecar covers every fluid-bearing cell resolved from one owner snapshot.
    ///
    /// `required_positions` must be enumerated from canonical owner states and the exact
    /// registry adapters; this catches omitted wet-block entries as well as stale extras.
    pub fn validate_required_positions<I>(
        &self,
        current: &FluidWorldEpochToken,
        required_positions: I,
    ) -> Result<(), String>
    where
        I: IntoIterator<Item = BlockPosition>,
    {
        self.validate_current_epoch(current)?;
        let stored = self.cells.iter()
            .map(|entry| (entry.position.x, entry.position.y, entry.position.z))
            .collect::<BTreeSet<_>>();
        let mut required = BTreeSet::new();
        for position in required_positions {
            if !required.insert(position_key(position)) {
                return Err(format!("owner fluid snapshot repeats required position {position:?}"));
            }
        }
        if stored != required {
            let missing = required.difference(&stored).next().copied();
            let stale = stored.difference(&required).next().copied();
            return Err(format!(
                "fluid persistence coverage mismatch: missing {missing:?}, stale {stale:?}"
            ));
        }
        Ok(())
    }

    /// Verify every sidecar entry still refers to the exact canonical block state in the owner.
    ///
    /// The callback must read from one immutable owner snapshot. The coordinator must separately
    /// verify that all owner cells requiring fluid sidecars are represented, then commit both
    /// owner state and checkpoint through one durable transaction.
    pub fn validate_owner_states<F, V>(
        &self,
        current: &FluidWorldEpochToken,
        mut state_at: F,
        mut validate_fluid_state: V,
    ) -> Result<(), String>
    where
        F: FnMut(BlockPosition) -> Result<Option<BlockStateKey>, String>,
        V: FnMut(BlockPosition, &BlockStateKey, SettledFluidCell) -> Result<(), String>,
    {
        self.validate_current_epoch(current)?;
        for entry in &self.cells {
            let position: BlockPosition = entry.position.into();
            let actual = state_at(position)?
                .ok_or_else(|| format!("persisted fluid cell {position:?} is no longer loaded"))?;
            if actual != entry.block_state {
                return Err(format!(
                    "persisted fluid cell {position:?} no longer matches its canonical block state"
                ));
            }
            // Resolve through the caller's exact registry profile/adapter. A matching owner
            // block-state key alone is insufficient to trust a tampered level/source sidecar.
            validate_fluid_state(position, &actual, entry.fluid)?;
        }
        Ok(())
    }
}

/// Explicit behavior available at one canonical voxel cell.
///
/// State keys are provided by a source-backed registry adapter. Replaceable does not infer Air
/// or a fluid block ID; Waterloggable receives exact dry/wet states; Sink consumes only its
/// declared kind. An omitted sample is an unavailable streaming boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FluidCellSurface {
    Replaceable {
        fluids: Vec<FluidBlockStateMap>,
    },
    Fluid {
        mapping: FluidBlockStateMap,
    },
    Waterloggable {
        accepted_kind: FluidKind,
        capacity: u8,
        dry_state: BlockStateKey,
        wet_state: BlockStateKey,
    },
    Sink {
        accepted_kind: FluidKind,
    },
    Solid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidCellSnapshot {
    pub position: BlockPosition,
    pub block_state: BlockStateKey,
    pub fluid: Option<SettledFluidCell>,
    pub surface: FluidCellSurface,
}

/// Immutable input to one fixed fluid step.
///
/// `cells` contains all loaded donor and receiver samples in the bounded neighborhood.
/// `donor_positions` is the explicit active frontier; receiver-only halo samples never become
/// donors merely because they already contain fluid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidWorldSnapshot {
    pub token: FluidWorldEpochToken,
    pub tick: u64,
    pub donor_positions: Vec<BlockPosition>,
    pub cells: Vec<FluidCellSnapshot>,
}

/// Bounded target flow policy, not a source-game default.
///
/// Downward transfer is preferred. Otherwise at most one horizontal neighbor receives fluid;
/// candidates are ordered by lowest current fill, then absolute XYZ position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluidStepRules {
    pub max_processed_cells: usize,
    pub max_horizontal_transfer: u8,
}

impl Default for FluidStepRules {
    fn default() -> Self {
        Self {
            max_processed_cells: 512,
            max_horizontal_transfer: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidBlockStateWrite {
    pub position: BlockPosition,
    pub expected_state: BlockStateKey,
    pub next_state: BlockStateKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidCellStateWrite {
    pub position: BlockPosition,
    pub expected: Option<SettledFluidCell>,
    pub next: Option<SettledFluidCell>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FluidStepAccounting {
    pub initial_volume: u64,
    pub final_volume: u64,
    pub source_generated: u64,
    pub sink_consumed: u64,
    pub transferred_volume: u64,
    pub processed_donors: usize,
    pub fluid_cell_writes: usize,
    pub block_state_writes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidStepPlan {
    pub token: FluidWorldEpochToken,
    pub tick: u64,
    pub block_state_writes: Vec<FluidBlockStateWrite>,
    pub fluid_cell_writes: Vec<FluidCellStateWrite>,
    /// Exact donor positions selected in deterministic cursor order for this bounded step.
    pub processed_donor_positions: Vec<BlockPosition>,
    /// Caller checkpoint state for the next bounded step.
    pub next_donor_cursor: FluidDonorCursor,
    pub accounting: FluidStepAccounting,
}

impl FluidStepPlan {
    pub fn is_noop(&self) -> bool {
        self.block_state_writes.is_empty() && self.fluid_cell_writes.is_empty()
    }

    /// Recheck immediately before owner commit. Any older voxel/ledger epoch is stale.
    pub fn validate_current_epoch(&self, current: &FluidWorldEpochToken) -> Result<(), String> {
        if &self.token != current {
            return Err(format!(
                "stale fluid step {}: captured world '{}' revision {} owner epoch {} edit ledger {} fluid ledger {}, current world '{}' revision {} owner epoch {} edit ledger {} fluid ledger {}",
                self.tick,
                self.token.world_id,
                self.token.world_revision,
                self.token.owner_epoch_sequence,
                self.token.edit_ledger_revision,
                self.token.fluid_ledger_revision,
                current.world_id,
                current.world_revision,
                current.owner_epoch_sequence,
                current.edit_ledger_revision,
                current.fluid_ledger_revision
            ));
        }
        Ok(())
    }
}

/// Checkpointable absolute-position round-robin cursor for the bounded donor frontier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidDonorCursor {
    pub last_processed_position: Option<FluidPersistentPosition>,
}

/// Restored state required to resume the dormant settled-fluid fixed-step scheduler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidRuntimeCheckpointState {
    pub tick: u64,
    pub active_donor_frontier: Option<Vec<BlockPosition>>,
    pub donor_cursor: FluidDonorCursor,
    pub owner_event_wake_frontier: Option<super::wake::FluidOwnerEventWakeFrontier>,
}

#[derive(Clone, Debug)]
struct MutableFluidCell {
    original_block_state: BlockStateKey,
    block_state: BlockStateKey,
    original_fluid: Option<SettledFluidCell>,
    fluid: Option<SettledFluidCell>,
    surface: FluidCellSurface,
}

type PositionKey = (i64, i32, i64);

fn position_key(position: BlockPosition) -> PositionKey {
    (position.x, position.y, position.z)
}

fn position_from_key(key: PositionKey) -> BlockPosition {
    BlockPosition { x: key.0, y: key.1, z: key.2 }
}

fn require_canonical_state(state: &BlockStateKey, label: &str) -> Result<(), String> {
    if state.canonicalized()? != *state {
        return Err(format!("{label} is not a canonical block state"));
    }
    Ok(())
}

fn validate_cell(cell: &FluidCellSnapshot) -> Result<(), String> {
    require_canonical_state(&cell.block_state, "fluid snapshot block state")?;
    match (&cell.surface, cell.fluid) {
        (FluidCellSurface::Replaceable { fluids }, None) => {
            if fluids.is_empty() {
                return Err("replaceable fluid cell has no explicit fluid profiles".to_owned());
            }
            let mut kinds = Vec::new();
            for mapping in fluids {
                mapping.validate()?;
                if mapping.dry_state != cell.block_state {
                    return Err("replaceable fluid profile dry state differs from canonical cell state".to_owned());
                }
                if kinds.contains(&mapping.kind) {
                    return Err("replaceable fluid cell repeats a fluid kind profile".to_owned());
                }
                kinds.push(mapping.kind);
            }
        }
        (FluidCellSurface::Fluid { mapping }, Some(fluid)) => {
            mapping.validate()?;
            if mapping.kind != fluid.kind || mapping.state_for(&fluid) != Some(&cell.block_state) {
                return Err("canonical fluid block state does not match its settled-fluid codec".to_owned());
            }
        }
        (
            FluidCellSurface::Waterloggable { accepted_kind, capacity, dry_state, wet_state },
            fluid,
        ) => {
            if *capacity == 0 {
                return Err("waterloggable fluid capacity must be non-zero".to_owned());
            }
            require_canonical_state(dry_state, "waterloggable dry state")?;
            require_canonical_state(wet_state, "waterloggable wet state")?;
            if dry_state == wet_state {
                return Err("waterloggable dry and wet states must differ".to_owned());
            }
            match fluid {
                Some(fluid)
                    if fluid.kind == *accepted_kind
                        && !fluid.source
                        && fluid.level > 0
                        && fluid.level <= *capacity
                        && cell.block_state == *wet_state => {}
                None if cell.block_state == *dry_state => {}
                _ => return Err("waterlogged canonical state and settled-fluid state disagree".to_owned()),
            }
        }
        (FluidCellSurface::Sink { .. } | FluidCellSurface::Solid, None) => {}
        _ => return Err("fluid snapshot cell has an incompatible surface/fluid combination".to_owned()),
    }

    if let Some(fluid) = cell.fluid {
        if fluid.level == 0 {
            return Err("settled fluid level must be non-zero".to_owned());
        }
        if let FluidCellSurface::Fluid { mapping } = &cell.surface {
            if fluid.level > mapping.max_level || (fluid.source && fluid.level != mapping.max_level) {
                return Err("settled fluid level/source flag is outside its explicit profile".to_owned());
            }
        }
    }
    Ok(())
}

/// Validates one captured sample using the exact reversible surface codec.
pub(crate) fn validate_fluid_cell_snapshot(cell: &FluidCellSnapshot) -> Result<(), String> {
    validate_cell(cell)
}

/// Validates a profile's exact canonical key without inferring a state from a block identity.
pub(crate) fn validate_fluid_profile_surface(
    block_state: &BlockStateKey,
    surface: &FluidCellSurface,
) -> Result<(), String> {
    require_canonical_state(block_state, "fluid runtime profile block state")?;
    let fluid = match surface {
        FluidCellSurface::Fluid { mapping } => {
            mapping.validate()?;
            let state = mapping
                .states
                .iter()
                .find(|entry| entry.state == *block_state)
                .ok_or_else(|| {
                    format!(
                        "fluid runtime profile key {block_state:?} is not an exact state in its reversible codec"
                    )
                })?;
            Some(SettledFluidCell {
                kind: mapping.kind,
                level: state.level,
                source: state.source,
            })
        }
        FluidCellSurface::Waterloggable {
            accepted_kind,
            dry_state,
            wet_state,
            ..
        } => {
            if block_state == dry_state {
                None
            } else if block_state == wet_state {
                Some(SettledFluidCell {
                    kind: *accepted_kind,
                    level: 1,
                    source: false,
                })
            } else {
                return Err(format!(
                    "waterloggable runtime profile key {block_state:?} is neither its exact dry nor wet state"
                ));
            }
        }
        FluidCellSurface::Replaceable { .. }
        | FluidCellSurface::Sink { .. }
        | FluidCellSurface::Solid => None,
    };
    validate_cell(&FluidCellSnapshot {
        position: BlockPosition { x: 0, y: 0, z: 0 },
        block_state: block_state.clone(),
        fluid,
        surface: surface.clone(),
    })
}

fn mapping_for_kind(fluids: &[FluidBlockStateMap], kind: FluidKind) -> Option<&FluidBlockStateMap> {
    fluids.iter().find(|mapping| mapping.kind == kind)
}

fn surface_fill(cell: &MutableFluidCell, kind: FluidKind) -> u8 {
    match &cell.surface {
        FluidCellSurface::Replaceable { fluids } => {
            if cell.fluid.is_some() { return 0; }
            mapping_for_kind(fluids, kind).map_or(0, |mapping| mapping.max_level)
        }
        FluidCellSurface::Fluid { mapping } => {
            if mapping.kind != kind { return 0; }
            match cell.fluid {
                Some(fluid) if fluid.kind == kind && !fluid.source => {
                    mapping.max_level.saturating_sub(fluid.level)
                }
                None => mapping.max_level,
                _ => 0,
            }
        }
        FluidCellSurface::Waterloggable { accepted_kind, capacity, .. } => {
            if *accepted_kind != kind { return 0; }
            match cell.fluid {
                Some(fluid) if fluid.kind == kind && !fluid.source => capacity.saturating_sub(fluid.level),
                None => *capacity,
                _ => 0,
            }
        }
        FluidCellSurface::Sink { accepted_kind } => {
            if *accepted_kind == kind { u8::MAX } else { 0 }
        }
        FluidCellSurface::Solid => 0,
    }
}

fn target_fill_level(cell: &MutableFluidCell) -> u8 {
    cell.fluid.map_or(0, |fluid| fluid.level)
}

fn max_source_level(cell: &MutableFluidCell) -> Option<u8> {
    if !cell.fluid.is_some_and(|fluid| fluid.source) { return None; }
    match &cell.surface {
        FluidCellSurface::Fluid { mapping } => Some(mapping.max_level),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct MutableAccounting {
    source_generated: u64,
    sink_consumed: u64,
    transferred_volume: u64,
    processed_donors: usize,
}

fn add_volume(target: &mut u64, value: u8, label: &str) -> Result<(), String> {
    *target = target.checked_add(u64::from(value))
        .ok_or_else(|| format!("fluid {label} counter overflowed"))?;
    Ok(())
}

fn try_transfer(
    cells: &mut BTreeMap<PositionKey, MutableFluidCell>,
    source_key: PositionKey,
    target_key: PositionKey,
    requested: u8,
    donor_budget: u8,
    accounting: &mut MutableAccounting,
) -> Result<u8, String> {
    if source_key == target_key || requested == 0 || donor_budget == 0 { return Ok(0); }
    let Some(source_before) = cells.get(&source_key).cloned() else { return Ok(0) };
    let Some(target_before) = cells.get(&target_key).cloned() else {
        // An omitted cell is an unavailable streaming boundary, not air.
        return Ok(0);
    };
    let Some(donor) = source_before.fluid else { return Ok(0) };
    let target_capacity = surface_fill(&target_before, donor.kind);
    let accepted = requested.min(donor_budget).min(donor.level).min(target_capacity);
    if accepted == 0 { return Ok(0); }

    let mut source_after = source_before;
    let mut target_after = target_before;
    let mut generated = false;
    let mut consumed = false;

    match target_after.surface.clone() {
        FluidCellSurface::Sink { .. } => consumed = true,
        FluidCellSurface::Replaceable { fluids } => {
            let mapping = mapping_for_kind(&fluids, donor.kind)
                .cloned()
                .ok_or_else(|| "fluid destination lost its explicit kind profile".to_owned())?;
            let next = SettledFluidCell { kind: donor.kind, level: accepted, source: false };
            target_after.block_state = mapping.state_for(&next)
                .ok_or_else(|| "fluid destination profile omits the accepted level".to_owned())?.clone();
            target_after.fluid = Some(next);
            target_after.surface = FluidCellSurface::Fluid { mapping };
        }
        FluidCellSurface::Fluid { mapping } => {
            let existing_level = target_after.fluid.map_or(0, |fluid| fluid.level);
            let level = existing_level.checked_add(accepted)
                .ok_or_else(|| "fluid destination level overflowed".to_owned())?;
            let next = SettledFluidCell { kind: donor.kind, level, source: false };
            target_after.block_state = mapping.state_for(&next)
                .ok_or_else(|| "fluid destination profile omits the merged level".to_owned())?.clone();
            target_after.fluid = Some(next);
        }
        FluidCellSurface::Waterloggable { wet_state, .. } => {
            let existing_level = target_after.fluid.map_or(0, |fluid| fluid.level);
            let level = existing_level.checked_add(accepted)
                .ok_or_else(|| "waterlogged fluid level overflowed".to_owned())?;
            target_after.block_state = wet_state;
            target_after.fluid = Some(SettledFluidCell { kind: donor.kind, level, source: false });
        }
        FluidCellSurface::Solid => return Err("fluid reducer attempted to enter a solid cell".to_owned()),
    }

    if donor.source {
        // Explicit infinite sources account emitted volume rather than silently duplicating it.
        generated = true;
    } else {
        let remaining = donor.level - accepted;
        match &source_after.surface {
            FluidCellSurface::Fluid { mapping } => {
                if remaining == 0 {
                    source_after.fluid = None;
                    source_after.block_state = mapping.dry_state.clone();
                } else {
                    let next = SettledFluidCell { level: remaining, ..donor };
                    source_after.block_state = mapping.state_for(&next)
                        .ok_or_else(|| "fluid source profile omits its remaining level".to_owned())?.clone();
                    source_after.fluid = Some(next);
                }
            }
            FluidCellSurface::Waterloggable { dry_state, wet_state, .. } => {
                if remaining == 0 {
                    source_after.fluid = None;
                    source_after.block_state = dry_state.clone();
                } else {
                    source_after.block_state = wet_state.clone();
                    source_after.fluid = Some(SettledFluidCell { level: remaining, ..donor });
                }
            }
            _ => return Err("settled fluid donor has no reversible state adapter".to_owned()),
        }
    }

    if generated { add_volume(&mut accounting.source_generated, accepted, "source generation")?; }
    if consumed { add_volume(&mut accounting.sink_consumed, accepted, "sink consumption")?; }
    add_volume(&mut accounting.transferred_volume, accepted, "transferred volume")?;
    cells.insert(source_key, source_after);
    cells.insert(target_key, target_after);
    Ok(accepted)
}

fn cell_volume(cells: &BTreeMap<PositionKey, MutableFluidCell>) -> Result<u64, String> {
    cells.values().try_fold(0_u64, |sum, cell| {
        sum.checked_add(cell.fluid.map_or(0, |fluid| u64::from(fluid.level)))
            .ok_or_else(|| "fluid snapshot volume counter overflowed".to_owned())
    })
}

/// Evaluate one bounded block-space fluid tick using a fresh deterministic donor frontier.
pub fn plan_block_fluid_step(
    snapshot: &FluidWorldSnapshot,
    rules: FluidStepRules,
) -> Result<FluidStepPlan, String> {
    plan_block_fluid_step_with_cursor(snapshot, rules, FluidDonorCursor::default())
}

/// Evaluate one bounded block-space fluid tick from an explicit donor frontier and caller-owned
/// round-robin cursor. Selection is sorted by absolute XYZ, begins strictly after the previous
/// cursor (wrapping at the end), and processes no more than the existing donor budget.
pub fn plan_block_fluid_step_with_cursor(
    snapshot: &FluidWorldSnapshot,
    rules: FluidStepRules,
    cursor: FluidDonorCursor,
) -> Result<FluidStepPlan, String> {
    if snapshot.token.world_id.trim().is_empty() || snapshot.token.world_id.trim() != snapshot.token.world_id {
        return Err("fluid step requires a canonical non-empty world ID".to_owned());
    }
    if snapshot.cells.len() > MAX_FLUID_CELLS_PER_STEP {
        return Err(format!(
            "fluid snapshot has {} cells; limit is {MAX_FLUID_CELLS_PER_STEP}",
            snapshot.cells.len()
        ));
    }
    if snapshot.donor_positions.len() > MAX_FLUID_CELLS_PER_STEP {
        return Err(format!(
            "fluid donor frontier has {} cells; limit is {MAX_FLUID_CELLS_PER_STEP}",
            snapshot.donor_positions.len()
        ));
    }
    if rules.max_processed_cells == 0
        || rules.max_processed_cells > MAX_FLUID_DONORS_PER_STEP
        || rules.max_horizontal_transfer == 0
    {
        return Err(format!(
            "fluid step rules require 1..={MAX_FLUID_DONORS_PER_STEP} donors and non-zero horizontal transfer"
        ));
    }

    let mut cells = BTreeMap::<PositionKey, MutableFluidCell>::new();
    for sample in &snapshot.cells {
        validate_cell(sample)?;
        let key = position_key(sample.position);
        let cell = MutableFluidCell {
            original_block_state: sample.block_state.clone(),
            block_state: sample.block_state.clone(),
            original_fluid: sample.fluid,
            fluid: sample.fluid,
            surface: sample.surface.clone(),
        };
        if cells.insert(key, cell).is_some() {
            return Err(format!("fluid snapshot repeats absolute cell {:?}", sample.position));
        }
    }

    let initial_volume = cell_volume(&cells)?;
    // Resolve only the caller's explicit active frontier. Receiver samples remain available
    // for transfer/merge but never become donors unless the next scheduler snapshot opts them in.
    let mut donor_keys = BTreeSet::<PositionKey>::new();
    for position in &snapshot.donor_positions {
        let key = position_key(*position);
        if !donor_keys.insert(key) {
            return Err(format!("fluid donor frontier repeats absolute cell {position:?}"));
        }
        let Some(cell) = cells.get(&key) else {
            return Err(format!("fluid donor {position:?} is absent from the snapshot"));
        };
        if cell.original_fluid.is_none() {
            return Err(format!("fluid donor {position:?} has no fluid in the captured snapshot"));
        }
    }

    let donors = donor_keys.into_iter().collect::<Vec<_>>();
    let start_index = cursor.last_processed_position.map_or(0, |last| {
        let last_key = (last.x, last.y, last.z);
        donors.partition_point(|key| *key <= last_key)
    });
    let selected_count = rules.max_processed_cells.min(donors.len());
    let mut selected_donors = Vec::with_capacity(selected_count);
    for offset in 0..selected_count {
        selected_donors.push(donors[(start_index + offset) % donors.len()]);
    }
    let mut next_donor_cursor = cursor;
    let processed_donor_positions = selected_donors
        .iter()
        .map(|key| position_from_key(*key))
        .collect::<Vec<_>>();
    if let Some(last) = processed_donor_positions.last().copied() {
        next_donor_cursor.last_processed_position = Some(last.into());
    }

    let mut accounting = MutableAccounting::default();
    for source_key in selected_donors {
        let donor_budget = cells
            .get(&source_key)
            .and_then(|cell| cell.original_fluid)
            .map(|initial| {
                if initial.source {
                    max_source_level(cells.get(&source_key).expect("selected donor exists"))
                        .unwrap_or(initial.level)
                } else {
                    initial.level
                }
            })
            .ok_or_else(|| "selected fluid donor lost its snapshot value".to_owned())?;
        accounting.processed_donors += 1;
        let Some(donor) = cells.get(&source_key).and_then(|cell| cell.fluid) else { continue };

        let mut moved = 0;
        if let Some(below_y) = source_key.1.checked_sub(1) {
            moved = try_transfer(
                &mut cells,
                source_key,
                (source_key.0, below_y, source_key.2),
                donor_budget,
                donor_budget,
                &mut accounting,
            )?;
        }
        if moved > 0 { continue; }

        let mut candidates = Vec::<(u8, PositionKey, bool)>::new();
        for (dx, dz) in [(-1_i64, 0_i64), (1, 0), (0, -1), (0, 1)] {
            let Some(x) = source_key.0.checked_add(dx) else { continue };
            let Some(z) = source_key.2.checked_add(dz) else { continue };
            let target_key = (x, source_key.1, z);
            let Some(target) = cells.get(&target_key) else { continue };
            if surface_fill(target, donor.kind) == 0 { continue; }
            let sink = matches!(target.surface, FluidCellSurface::Sink { .. });
            let target_level = target_fill_level(target);
            if sink || target_level.saturating_add(1) < donor.level {
                candidates.push((target_level, target_key, sink));
            }
        }
        candidates.sort_by_key(|(level, key, _)| (*level, *key));
        if let Some((target_level, target_key, sink)) = candidates.first().copied() {
            let requested = if sink {
                donor_budget
            } else {
                (donor.level.saturating_sub(target_level) / 2)
                    .max(1)
                    .min(rules.max_horizontal_transfer)
            };
            let _ = try_transfer(
                &mut cells,
                source_key,
                target_key,
                requested,
                donor_budget,
                &mut accounting,
            )?;
        }
    }

    let final_volume = cell_volume(&cells)?;
    let expected_volume = initial_volume.checked_add(accounting.source_generated)
        .ok_or_else(|| "fluid conservation expectation overflowed".to_owned())?;
    let accounted_volume = final_volume.checked_add(accounting.sink_consumed)
        .ok_or_else(|| "fluid conservation result overflowed".to_owned())?;
    if expected_volume != accounted_volume {
        return Err(format!(
            "fluid volume accounting mismatch: initial {initial_volume} + generated {} != final {final_volume} + consumed {}",
            accounting.source_generated, accounting.sink_consumed
        ));
    }

    let mut block_state_writes = Vec::new();
    let mut fluid_cell_writes = Vec::new();
    for (key, cell) in &cells {
        if cell.original_block_state != cell.block_state {
            block_state_writes.push(FluidBlockStateWrite {
                position: position_from_key(*key),
                expected_state: cell.original_block_state.clone(),
                next_state: cell.block_state.clone(),
            });
        }
        if cell.original_fluid != cell.fluid {
            fluid_cell_writes.push(FluidCellStateWrite {
                position: position_from_key(*key),
                expected: cell.original_fluid,
                next: cell.fluid,
            });
        }
    }
    if block_state_writes.len() > MAX_FLUID_WRITES_PER_STEP
        || fluid_cell_writes.len() > MAX_FLUID_WRITES_PER_STEP
    {
        return Err(format!("fluid step write set exceeds {MAX_FLUID_WRITES_PER_STEP} entries"));
    }
    let block_state_write_count = block_state_writes.len();
    let fluid_cell_write_count = fluid_cell_writes.len();

    Ok(FluidStepPlan {
        token: snapshot.token.clone(),
        tick: snapshot.tick,
        block_state_writes,
        fluid_cell_writes,
        processed_donor_positions,
        next_donor_cursor,
        accounting: FluidStepAccounting {
            initial_volume,
            final_volume,
            source_generated: accounting.source_generated,
            sink_consumed: accounting.sink_consumed,
            transferred_volume: accounting.transferred_volume,
            processed_donors: accounting.processed_donors,
            fluid_cell_writes: fluid_cell_write_count,
            block_state_writes: block_state_write_count,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::NamespacedId;

    fn pos(x: i64, y: i32, z: i64) -> BlockPosition { BlockPosition { x, y, z } }
    fn state(id: &str) -> BlockStateKey { BlockStateKey::simple(id).unwrap() }

    fn encoded_state(id: &str, level: u8, source: bool) -> BlockStateKey {
        BlockStateKey::new(
            NamespacedId::parse(id).unwrap(),
            [
                ("level".to_owned(), level.to_string()),
                ("source".to_owned(), source.to_string()),
            ],
        ).unwrap()
    }

    fn profile(kind: FluidKind, id: &str, dry_state: BlockStateKey) -> FluidBlockStateMap {
        let max_level = 8;
        let mut states = (1..=max_level).map(|level| FluidStateMapping {
            level,
            source: false,
            state: encoded_state(id, level, false),
        }).collect::<Vec<_>>();
        states.push(FluidStateMapping {
            level: max_level,
            source: true,
            state: encoded_state(id, max_level, true),
        });
        FluidBlockStateMap { kind, max_level, dry_state, states }
    }

    fn token() -> FluidWorldEpochToken {
        FluidWorldEpochToken {
            world_id: "fluid-fixture".to_owned(),
            world_revision: 3,
            owner_epoch_sequence: 11,
            shape_table_revision: 5,
            event_feed_sequence: 29,
            edit_ledger_revision: 17,
            fluid_ledger_revision: 4,
        }
    }

    fn fluid_sample(position: BlockPosition, fluid: SettledFluidCell, mapping: FluidBlockStateMap) -> FluidCellSnapshot {
        let block_state = mapping.state_for(&fluid).unwrap().clone();
        FluidCellSnapshot {
            position,
            block_state,
            fluid: Some(fluid),
            surface: FluidCellSurface::Fluid { mapping },
        }
    }

    fn replaceable_sample(position: BlockPosition, mapping: FluidBlockStateMap) -> FluidCellSnapshot {
        let block_state = mapping.dry_state.clone();
        FluidCellSnapshot {
            position,
            block_state,
            fluid: None,
            surface: FluidCellSurface::Replaceable { fluids: vec![mapping] },
        }
    }

    fn snapshot(cells: Vec<FluidCellSnapshot>) -> FluidWorldSnapshot {
        let donor_positions = cells
            .iter()
            .filter(|cell| cell.fluid.is_some())
            .map(|cell| cell.position)
            .collect();
        FluidWorldSnapshot { token: token(), tick: 42, donor_positions, cells }
    }

    fn snapshot_with_donors(
        cells: Vec<FluidCellSnapshot>,
        donor_positions: Vec<BlockPosition>,
    ) -> FluidWorldSnapshot {
        FluidWorldSnapshot { token: token(), tick: 42, donor_positions, cells }
    }

    #[test]
    fn finite_fluid_falls_into_loaded_replaceable_cell_without_losing_volume() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor = fluid_sample(
            pos(4, 8, -2),
            SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            water.clone(),
        );
        let below = replaceable_sample(pos(4, 7, -2), water);
        let plan = plan_block_fluid_step(&snapshot(vec![below, donor]), FluidStepRules::default()).unwrap();

        assert_eq!(plan.accounting.initial_volume, 3);
        assert_eq!(plan.accounting.final_volume, 3);
        assert_eq!(plan.accounting.source_generated, 0);
        assert_eq!(plan.accounting.sink_consumed, 0);
        assert_eq!(plan.fluid_cell_writes.len(), 2);
        assert_eq!(plan.block_state_writes.len(), 2);
        assert_eq!(plan.fluid_cell_writes[0].position, pos(4, 7, -2));
        assert_eq!(plan.fluid_cell_writes[0].next,
            Some(SettledFluidCell { kind: FluidKind::Water, level: 3, source: false }));
        assert_eq!(plan.fluid_cell_writes[1].next, None);
    }

    #[test]
    fn explicit_source_generates_accounted_volume_without_debiting_source_state() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let source = fluid_sample(
            pos(0, 5, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: true },
            water.clone(),
        );
        let below = replaceable_sample(pos(0, 4, 0), water);
        let plan = plan_block_fluid_step(&snapshot(vec![source, below]), FluidStepRules::default()).unwrap();

        assert_eq!(plan.accounting.initial_volume, 8);
        assert_eq!(plan.accounting.final_volume, 16);
        assert_eq!(plan.accounting.source_generated, 8);
        assert_eq!(plan.accounting.sink_consumed, 0);
        assert_eq!(
            plan.fluid_cell_writes.iter()
                .find(|write| write.position == pos(0, 4, 0)).unwrap().next,
            Some(SettledFluidCell { kind: FluidKind::Water, level: 8, source: false })
        );
        // The infinite source is unchanged, so the canonical write set omits it.
        assert!(!plan.fluid_cell_writes.iter().any(|write| write.position == pos(0, 5, 0)));
    }

    #[test]
    fn sink_consumes_only_its_declared_kind_and_accounts_the_loss() {
        let lava = profile(FluidKind::Lava, "minecraft:lava", state("minecraft:air"));
        let donor = fluid_sample(
            pos(2, 3, 2),
            SettledFluidCell { kind: FluidKind::Lava, level: 5, source: false },
            lava,
        );
        let sink = FluidCellSnapshot {
            position: pos(2, 2, 2),
            block_state: state("minecraft:drain"),
            fluid: None,
            surface: FluidCellSurface::Sink { accepted_kind: FluidKind::Lava },
        };
        let plan = plan_block_fluid_step(&snapshot(vec![sink, donor]), FluidStepRules::default()).unwrap();

        assert_eq!(plan.accounting.initial_volume, 5);
        assert_eq!(plan.accounting.final_volume, 0);
        assert_eq!(plan.accounting.sink_consumed, 5);
        assert_eq!(plan.accounting.source_generated, 0);
        assert!(plan.fluid_cell_writes.iter().all(|write| write.next.is_none()));
        assert_eq!(plan.block_state_writes[0].next_state, state("minecraft:air"));
    }

    #[test]
    fn waterloggable_cell_retains_settled_fluid_and_changes_explicit_block_state() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor = fluid_sample(
            pos(-3, 9, 6),
            SettledFluidCell { kind: FluidKind::Water, level: 4, source: false },
            water,
        );
        let dry = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_fence").unwrap(),
            [("waterlogged".to_owned(), "false".to_owned())],
        ).unwrap();
        let wet = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_fence").unwrap(),
            [("waterlogged".to_owned(), "true".to_owned())],
        ).unwrap();
        let receiver = FluidCellSnapshot {
            position: pos(-3, 8, 6),
            block_state: dry.clone(),
            fluid: None,
            surface: FluidCellSurface::Waterloggable {
                accepted_kind: FluidKind::Water,
                capacity: 8,
                dry_state: dry,
                wet_state: wet.clone(),
            },
        };
        let plan = plan_block_fluid_step(&snapshot(vec![receiver, donor]), FluidStepRules::default()).unwrap();

        assert_eq!(
            plan.fluid_cell_writes.iter().find(|write| write.position == pos(-3, 8, 6)).unwrap().next,
            Some(SettledFluidCell { kind: FluidKind::Water, level: 4, source: false })
        );
        assert_eq!(
            plan.block_state_writes.iter().find(|write| write.position == pos(-3, 8, 6)).unwrap().next_state,
            wet
        );
        assert_eq!(plan.accounting.initial_volume, plan.accounting.final_volume);
    }

    #[test]
    fn horizontal_flow_is_bounded_and_conserves_volume() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor_position = pos(0, 10, 0);
        let donor = fluid_sample(
            donor_position,
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: false },
            water.clone(),
        );
        let floor = FluidCellSnapshot {
            position: pos(0, 9, 0),
            block_state: state("minecraft:stone"),
            fluid: None,
            surface: FluidCellSurface::Solid,
        };
        let east = replaceable_sample(pos(1, 10, 0), water);
        let plan = plan_block_fluid_step(&snapshot(vec![east, floor, donor]), FluidStepRules::default()).unwrap();

        assert_eq!(plan.accounting.transferred_volume, 1);
        assert_eq!(
            plan.fluid_cell_writes.iter().find(|write| write.position == donor_position).unwrap().next.unwrap().level,
            7
        );
        assert_eq!(
            plan.fluid_cell_writes.iter().find(|write| write.position == pos(1, 10, 0)).unwrap().next.unwrap().level,
            1
        );
        assert_eq!(plan.accounting.initial_volume, plan.accounting.final_volume);
    }

    #[test]
    fn multiple_donors_merge_into_a_newly_filled_cell_without_cascading() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let left = fluid_sample(
            pos(-1, 10, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: false },
            water.clone(),
        );
        let right = fluid_sample(
            pos(1, 10, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: false },
            water.clone(),
        );
        let left_floor = FluidCellSnapshot {
            position: pos(-1, 9, 0),
            block_state: state("minecraft:stone"),
            fluid: None,
            surface: FluidCellSurface::Solid,
        };
        let right_floor = FluidCellSnapshot {
            position: pos(1, 9, 0),
            block_state: state("minecraft:stone"),
            fluid: None,
            surface: FluidCellSurface::Solid,
        };
        let center = replaceable_sample(pos(0, 10, 0), water);
        let plan = plan_block_fluid_step(
            &snapshot(vec![right, center, left_floor, left, right_floor]),
            FluidStepRules::default(),
        ).unwrap();

        let center_write = plan.fluid_cell_writes.iter()
            .find(|write| write.position == pos(0, 10, 0)).unwrap();
        assert_eq!(
            center_write.next,
            Some(SettledFluidCell { kind: FluidKind::Water, level: 2, source: false })
        );
        assert_eq!(plan.accounting.initial_volume, 16);
        assert_eq!(plan.accounting.final_volume, 16);
        assert_eq!(plan.accounting.transferred_volume, 2);
    }

    #[test]
    fn persistence_checkpoint_round_trips_and_rejects_stale_owner_or_block_state() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let first = fluid_sample(
            pos(7, 3, -2),
            SettledFluidCell { kind: FluidKind::Water, level: 4, source: false },
            water.clone(),
        );
        let second = fluid_sample(
            pos(-1, 8, 5),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: true },
            water,
        );
        let world_snapshot = snapshot(vec![first, second]);
        let checkpoint = FluidPersistenceCheckpoint::capture(&world_snapshot).unwrap();
        let encoded = serde_json::to_vec(&checkpoint).unwrap();
        let decoded: FluidPersistenceCheckpoint = serde_json::from_slice(&encoded).unwrap();

        assert_eq!(decoded, checkpoint);
        assert_eq!(decoded.cells.len(), 2);
        assert!(decoded.cells.windows(2).all(|pair| pair[0].position < pair[1].position));
        assert!(decoded.validate_current_epoch(&world_snapshot.token).is_ok());
        assert!(decoded.validate_required_positions(
            &world_snapshot.token,
            [pos(-1, 8, 5), pos(7, 3, -2)],
        ).is_ok());
        assert!(decoded.validate_required_positions(
            &world_snapshot.token,
            [pos(7, 3, -2)],
        ).unwrap_err().contains("coverage mismatch"));

        let mut stale = world_snapshot.token.clone();
        stale.edit_ledger_revision += 1;
        assert!(decoded.validate_current_epoch(&stale).is_err());

        let error = decoded.validate_owner_states(&world_snapshot.token, |position| {
            if position == pos(-1, 8, 5) {
                Ok(Some(state("minecraft:air")))
            } else {
                Ok(decoded.cells.iter()
                    .find(|entry| BlockPosition::from(entry.position) == position)
                    .map(|entry| entry.block_state.clone()))
            }
        }, |_, _, _| Ok(())).unwrap_err();
        assert!(error.contains("canonical block state"));

        let mapping = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let valid = decoded.validate_owner_states(
            &world_snapshot.token,
            |position| {
                Ok(decoded.cells.iter()
                    .find(|entry| BlockPosition::from(entry.position) == position)
                    .map(|entry| entry.block_state.clone()))
            },
            |_, canonical_state, fluid| {
                if mapping.state_for(&fluid) == Some(canonical_state) {
                    Ok(())
                } else {
                    Err("fluid sidecar does not match its canonical block codec".to_owned())
                }
            },
        );
        assert!(valid.is_ok());

        let mut tampered = decoded.clone();
        tampered.cells[0].fluid.level += 1;
        let mismatch = tampered.validate_owner_states(
            &world_snapshot.token,
            |position| {
                Ok(decoded.cells.iter()
                    .find(|entry| BlockPosition::from(entry.position) == position)
                    .map(|entry| entry.block_state.clone()))
            },
            |_, canonical_state, fluid| {
                if mapping.state_for(&fluid) == Some(canonical_state) {
                    Ok(())
                } else {
                    Err("fluid sidecar does not match its canonical block codec".to_owned())
                }
            },
        ).unwrap_err();
        assert!(mismatch.contains("canonical block codec"));
    }

    #[test]
    fn drained_fluid_cell_can_be_refilled_later_in_the_same_ordered_step() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let first_donor = fluid_sample(
            pos(-1, 10, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 1, source: false },
            water.clone(),
        );
        let drain = FluidCellSnapshot {
            position: pos(-1, 9, 0),
            block_state: state("minecraft:drain"),
            fluid: None,
            surface: FluidCellSurface::Sink { accepted_kind: FluidKind::Water },
        };
        let second_donor = fluid_sample(
            pos(0, 10, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: false },
            water,
        );
        let floor = FluidCellSnapshot {
            position: pos(0, 9, 0),
            block_state: state("minecraft:stone"),
            fluid: None,
            surface: FluidCellSurface::Solid,
        };

        let plan = plan_block_fluid_step(
            &snapshot(vec![second_donor, drain, floor, first_donor]),
            FluidStepRules::default(),
        ).unwrap();

        assert_eq!(plan.accounting.initial_volume, 9);
        assert_eq!(plan.accounting.sink_consumed, 1);
        assert_eq!(plan.accounting.final_volume, 8);
        // The first donor was drained and then refilled to its exact starting state.
        // The final write-set is coalesced, so no redundant write is emitted for that cell.
        assert!(!plan.fluid_cell_writes.iter().any(|write| write.position == pos(-1, 10, 0)));
        assert!(!plan.block_state_writes.iter().any(|write| write.position == pos(-1, 10, 0)));
        assert_eq!(
            plan.fluid_cell_writes.iter()
                .find(|write| write.position == pos(0, 10, 0)).unwrap().next,
            Some(SettledFluidCell { kind: FluidKind::Water, level: 7, source: false })
        );
    }

    #[test]
    fn missing_neighbor_is_unavailable_not_implicit_air() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor = fluid_sample(
            pos(0, 0, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: true },
            water,
        );
        let plan = plan_block_fluid_step(&snapshot(vec![donor]), FluidStepRules::default()).unwrap();
        assert!(plan.is_noop());
        assert_eq!(plan.accounting.initial_volume, plan.accounting.final_volume);
        assert_eq!(plan.accounting.processed_donors, 1);
    }

    #[test]
    fn input_order_does_not_change_sorted_plan_or_accounting() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor = fluid_sample(
            pos(5, 2, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 6, source: false },
            water.clone(),
        );
        let receiver = replaceable_sample(pos(5, 1, 0), water);
        let wall = FluidCellSnapshot {
            position: pos(5, 0, 0),
            block_state: state("minecraft:stone"),
            fluid: None,
            surface: FluidCellSurface::Solid,
        };
        let forward = plan_block_fluid_step(
            &snapshot(vec![donor.clone(), receiver.clone(), wall.clone()]),
            FluidStepRules::default(),
        ).unwrap();
        let reverse = plan_block_fluid_step(
            &snapshot(vec![wall, receiver, donor]),
            FluidStepRules::default(),
        ).unwrap();

        assert_eq!(forward, reverse);
        assert!(forward.block_state_writes.windows(2)
            .all(|pair| position_key(pair[0].position) < position_key(pair[1].position)));
        assert!(forward.fluid_cell_writes.windows(2)
            .all(|pair| position_key(pair[0].position) < position_key(pair[1].position)));
    }

    #[test]
    fn donor_budget_is_applied_in_absolute_position_order() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let left = fluid_sample(
            pos(-1, 4, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
            water.clone(),
        );
        let right = fluid_sample(
            pos(1, 4, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
            water.clone(),
        );
        let left_below = replaceable_sample(pos(-1, 3, 0), water.clone());
        let right_below = replaceable_sample(pos(1, 3, 0), water);
        let plan = plan_block_fluid_step(
            &snapshot(vec![right, right_below, left_below, left]),
            FluidStepRules { max_processed_cells: 1, max_horizontal_transfer: 1 },
        ).unwrap();

        assert_eq!(plan.accounting.processed_donors, 1);
        assert_eq!(plan.fluid_cell_writes.len(), 2);
        assert!(plan.fluid_cell_writes.iter().any(|write| write.position == pos(-1, 3, 0)));
        assert!(!plan.fluid_cell_writes.iter().any(|write| write.position == pos(1, 3, 0)));
    }

    #[test]
    fn stale_owner_or_ledger_epoch_rejects_plan_before_commit() {
        let snapshot = snapshot(Vec::new());
        let plan = plan_block_fluid_step(&snapshot, FluidStepRules::default()).unwrap();
        let mut stale_owner = snapshot.token.clone();
        stale_owner.owner_epoch_sequence += 1;
        assert!(plan.validate_current_epoch(&stale_owner).is_err());
        let mut stale_ledger = snapshot.token.clone();
        stale_ledger.edit_ledger_revision += 1;
        assert!(plan.validate_current_epoch(&stale_ledger).is_err());
        assert!(plan.validate_current_epoch(&snapshot.token).is_ok());
    }

    #[test]
    fn duplicate_cells_and_unreversible_profiles_are_rejected() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let cell = replaceable_sample(pos(0, 0, 0), water.clone());
        assert!(plan_block_fluid_step(
            &snapshot(vec![cell.clone(), cell]),
            FluidStepRules::default()
        ).is_err());

        let mut incomplete = water;
        incomplete.states.pop();
        assert!(incomplete.validate().is_err());
    }

    #[test]
    fn receiver_halo_fluid_is_not_promoted_to_a_same_step_donor() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor = fluid_sample(
            pos(4, 2, -2),
            SettledFluidCell { kind: FluidKind::Water, level: 4, source: false },
            water.clone(),
        );
        let receiver = fluid_sample(
            pos(4, 1, -2),
            SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
            water.clone(),
        );
        let lower = replaceable_sample(pos(4, 0, -2), water);
        let snapshot = snapshot_with_donors(
            vec![donor, receiver.clone(), lower],
            vec![pos(4, 2, -2)],
        );

        let plan = plan_block_fluid_step(&snapshot, FluidStepRules::default()).unwrap();
        assert_eq!(plan.accounting.processed_donors, 1);
        assert_eq!(plan.processed_donor_positions, vec![pos(4, 2, -2)]);
        assert_eq!(
            plan.fluid_cell_writes.iter().find(|write| write.position == receiver.position).unwrap().next,
            Some(SettledFluidCell { kind: FluidKind::Water, level: 6, source: false })
        );
        assert!(!plan.fluid_cell_writes.iter().any(|write| write.position == pos(4, 0, -2)));
    }

    #[test]
    fn round_robin_cursor_prevents_sorted_prefix_starvation() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donors = [pos(-4, 5, 0), pos(-2, 5, 0), pos(0, 5, 0)];
        let mut cells = Vec::new();
        for donor_position in donors {
            cells.push(fluid_sample(
                donor_position,
                SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
                water.clone(),
            ));
            cells.push(replaceable_sample(
                pos(donor_position.x, donor_position.y - 1, donor_position.z),
                water.clone(),
            ));
        }
        let snapshot = snapshot_with_donors(cells, donors.to_vec());
        let rules = FluidStepRules { max_processed_cells: 1, max_horizontal_transfer: 1 };
        let mut cursor = FluidDonorCursor::default();
        let mut visited = Vec::new();
        for _ in 0..4 {
            let plan = plan_block_fluid_step_with_cursor(&snapshot, rules, cursor).unwrap();
            assert_eq!(plan.accounting.processed_donors, 1);
            visited.extend(plan.processed_donor_positions.iter().copied());
            cursor = plan.next_donor_cursor;
        }
        assert_eq!(visited, vec![donors[0], donors[1], donors[2], donors[0]]);
    }

    #[test]
    fn persistence_checkpoint_round_trips_the_donor_cursor() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let sample = fluid_sample(
            pos(-7, 12, 3),
            SettledFluidCell { kind: FluidKind::Water, level: 5, source: false },
            water,
        );
        let snapshot = snapshot(vec![sample]);
        let cursor = FluidDonorCursor {
            last_processed_position: Some(pos(18, -4, 92).into()),
        };
        let checkpoint = FluidPersistenceCheckpoint::capture_with_cursor(&snapshot, cursor).unwrap();
        let serialized = serde_json::to_string(&checkpoint).unwrap();
        let restored: FluidPersistenceCheckpoint = serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored, checkpoint);
        assert_eq!(restored.donor_cursor, cursor);
    }

    #[test]
    fn runtime_checkpoint_round_trips_frontier_cursor_tick_and_exact_epoch() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let first = fluid_sample(
            pos(7, 3, -2),
            SettledFluidCell { kind: FluidKind::Water, level: 4, source: false },
            water.clone(),
        );
        let second = fluid_sample(
            pos(-1, 8, 5),
            SettledFluidCell { kind: FluidKind::Water, level: 8, source: true },
            water,
        );
        let world = snapshot(vec![first, second]);
        let frontier = [pos(7, 3, -2), pos(-1, 8, 5)];
        let cursor = FluidDonorCursor {
            last_processed_position: Some(pos(99, 4, -99).into()),
        };

        let checkpoint = FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&frontier), cursor,
        ).unwrap();
        assert_eq!(checkpoint.schema_version, 3);
        assert_eq!(checkpoint.tick, world.tick);
        assert_eq!(
            checkpoint.active_donor_frontier,
            Some(vec![pos(-1, 8, 5).into(), pos(7, 3, -2).into()])
        );
        assert_eq!(checkpoint.donor_cursor, cursor);

        let encoded = serde_json::to_vec(&checkpoint).unwrap();
        let equivalent = FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&[pos(-1, 8, 5), pos(7, 3, -2)]), cursor,
        ).unwrap();
        assert_eq!(encoded, serde_json::to_vec(&equivalent).unwrap());

        let decoded: FluidPersistenceCheckpoint = serde_json::from_slice(&encoded).unwrap();
        let restored = decoded.restore_runtime_state(&world.token).unwrap();
        assert_eq!(restored.tick, world.tick);
        assert_eq!(
            restored.active_donor_frontier,
            Some(vec![pos(-1, 8, 5), pos(7, 3, -2)])
        );
        assert_eq!(restored.donor_cursor, cursor);

        let mut stale_owner = world.token.clone();
        stale_owner.owner_epoch_sequence += 1;
        assert!(decoded.restore_runtime_state(&stale_owner).is_err());
        let mut stale_ledger = world.token.clone();
        stale_ledger.fluid_ledger_revision += 1;
        assert!(decoded.restore_runtime_state(&stale_ledger).is_err());
    }

    #[test]
    fn runtime_checkpoint_resume_matches_uninterrupted_donor_fairness() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donors = [pos(-4, 5, 0), pos(-2, 5, 0), pos(0, 5, 0)];
        let cells = donors.iter().copied().map(|position| {
            fluid_sample(
                position,
                SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
                water.clone(),
            )
        }).collect::<Vec<_>>();
        let initial = snapshot_with_donors(cells, donors.to_vec());
        let rules = FluidStepRules { max_processed_cells: 1, max_horizontal_transfer: 1 };

        let first_tick = plan_block_fluid_step_with_cursor(
            &initial, rules, FluidDonorCursor::default(),
        ).unwrap();
        assert_eq!(first_tick.processed_donor_positions, vec![donors[0]]);
        assert!(first_tick.is_noop());

        // A runtime with no writes removes the processed donor from the next frontier; the
        // cursor intentionally remains at that donor so selection resumes strictly after it.
        let next_frontier = donors[1..].to_vec();
        let next_snapshot = FluidWorldSnapshot {
            token: initial.token.clone(),
            tick: initial.tick + 1,
            donor_positions: next_frontier.clone(),
            cells: initial.cells.clone(),
        };
        let cursor = first_tick.next_donor_cursor;
        let uninterrupted = plan_block_fluid_step_with_cursor(&next_snapshot, rules, cursor).unwrap();

        let checkpoint = FluidPersistenceCheckpoint::capture_with_runtime_state(
            &next_snapshot, Some(&next_frontier), cursor,
        ).unwrap();
        let serialized = serde_json::to_vec(&checkpoint).unwrap();
        let decoded: FluidPersistenceCheckpoint = serde_json::from_slice(&serialized).unwrap();
        let restored = decoded.restore_runtime_state(&next_snapshot.token).unwrap();
        let resumed_snapshot = FluidWorldSnapshot {
            token: next_snapshot.token.clone(),
            tick: restored.tick,
            donor_positions: restored.active_donor_frontier.clone().unwrap(),
            cells: next_snapshot.cells.clone(),
        };
        let resumed = plan_block_fluid_step_with_cursor(
            &resumed_snapshot, rules, restored.donor_cursor,
        ).unwrap();

        assert_eq!(resumed, uninterrupted);
        assert_eq!(resumed.processed_donor_positions, vec![donors[1]]);
        assert_eq!(resumed.next_donor_cursor, uninterrupted.next_donor_cursor);
    }

    #[test]
    fn runtime_checkpoint_distinguishes_uninitialized_from_initialized_empty_frontier() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let sample = fluid_sample(
            pos(4, 7, -3),
            SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            water,
        );
        let world = snapshot(vec![sample]);

        let legacy = FluidPersistenceCheckpoint::capture(&world).unwrap();
        assert_eq!(legacy.active_donor_frontier, None);
        let initialized = FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&[]), FluidDonorCursor::default(),
        ).unwrap();
        assert_eq!(initialized.active_donor_frontier, Some(Vec::new()));

        let legacy_round_trip: FluidPersistenceCheckpoint = serde_json::from_slice(
            &serde_json::to_vec(&legacy).unwrap()
        ).unwrap();
        let initialized_round_trip: FluidPersistenceCheckpoint = serde_json::from_slice(
            &serde_json::to_vec(&initialized).unwrap()
        ).unwrap();
        assert_eq!(legacy_round_trip.restore_runtime_state(&world.token).unwrap()
            .active_donor_frontier, None);
        assert_eq!(initialized_round_trip.restore_runtime_state(&world.token).unwrap()
            .active_donor_frontier, Some(Vec::new()));
    }

    #[test]
    fn runtime_checkpoint_rejects_duplicate_oversized_and_missing_sidecar_donors() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let first = fluid_sample(
            pos(0, 0, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 1, source: false },
            water.clone(),
        );
        let second = fluid_sample(
            pos(1, 0, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
            water,
        );
        let world = snapshot(vec![first, second]);

        assert!(FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&[pos(0, 0, 0), pos(0, 0, 0)]), FluidDonorCursor::default(),
        ).unwrap_err().contains("duplicate absolute positions"));
        assert!(FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&[pos(99, 0, 99)]), FluidDonorCursor::default(),
        ).unwrap_err().contains("missing from the persisted fluid sidecar"));

        let oversized = (0..=MAX_FLUID_CELLS_PER_STEP)
            .map(|x| pos(x as i64, 0, 0))
            .collect::<Vec<_>>();
        assert!(FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&oversized), FluidDonorCursor::default(),
        ).unwrap_err().contains("limit"));

        let valid = FluidPersistenceCheckpoint::capture_with_runtime_state(
            &world, Some(&[pos(0, 0, 0), pos(1, 0, 0)]), FluidDonorCursor::default(),
        ).unwrap();
        let mut invalid_order = valid.clone();
        invalid_order.active_donor_frontier = Some(vec![pos(1, 0, 0).into(), pos(0, 0, 0).into()]);
        assert!(invalid_order.validate_structure().unwrap_err().contains("unique and sorted"));
        let mut duplicate = valid.clone();
        duplicate.active_donor_frontier = Some(vec![pos(0, 0, 0).into(), pos(0, 0, 0).into()]);
        assert!(duplicate.validate_structure().unwrap_err().contains("unique and sorted"));
        let mut unsupported = valid;
        unsupported.schema_version = 1;
        assert!(unsupported.validate_structure().unwrap_err().contains("unsupported fluid persistence schema"));
    }

    fn owner_fluid_fixture(
        unloaded_chunks: std::collections::BTreeSet<[i64; 2]>,
    ) -> (
        crate::voxel::VoxelWorldOwner,
        crate::voxel::VoxelEditLedger,
        crate::voxel::VoxelFluidLedger,
        [BlockPosition; 2],
        [crate::voxel::VoxelFluidCellWrite; 2],
    ) {
        use crate::voxel::{
            BlockStateDefinition, BlockStateRegistry, CollisionShapeTable, DimensionBounds,
            VoxelChunk, VoxelChunkRegion, VoxelEditLedger, VoxelFluidCellWrite,
            VoxelFluidLedger, VoxelFluidRecord, VoxelFluidValue, VoxelWorldOwner,
        };

        let mut registry = BlockStateRegistry::new();
        registry.register(BlockStateDefinition::full_cube("test:water").unwrap()).unwrap();
        let water = state("test:water");
        let air = state("minecraft:air");
        let donor_position = pos(1, 10, 1);
        let receiver_position = pos(20, 10, 1);
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = Vec::new();
        for z in 0..8_i64 {
            for x in 0..8_i64 {
                let mut chunk = VoxelChunk::new([x, z], bounds).unwrap();
                if [x, z] == [0, 0] {
                    chunk.set_block_state_registered(donor_position, water.clone(), &registry).unwrap();
                }
                chunks.push(chunk);
            }
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new_with_ledgers_revisions(
            "world-fluid-test",
            3,
            region,
            registry,
            shape_table,
            unloaded_chunks,
            pos(0, 0, 0),
            0,
            1,
        ).unwrap();

        let donor_record = VoxelFluidRecord {
            block_state: water.clone(),
            value: VoxelFluidValue {
                kind: FluidKind::Water,
                level: 3,
                source: false,
            },
        };
        let mut fluid_ledger = VoxelFluidLedger::default();
        fluid_ledger.restore_world_if_absent(
            "world-fluid-test",
            1,
            [(donor_position, donor_record.clone())],
        ).unwrap();

        let writes = [
            VoxelFluidCellWrite {
                position: donor_position,
                expected_block_state: water.clone(),
                next_block_state: air.clone(),
                expected_fluid: Some(donor_record),
                next_fluid: None,
            },
            VoxelFluidCellWrite {
                position: receiver_position,
                expected_block_state: air,
                next_block_state: water.clone(),
                expected_fluid: None,
                next_fluid: Some(VoxelFluidRecord {
                    block_state: water,
                    value: VoxelFluidValue {
                        kind: FluidKind::Water,
                        level: 3,
                        source: false,
                    },
                }),
            },
        ];
        (owner, VoxelEditLedger::default(), fluid_ledger, [donor_position, receiver_position], writes)
    }

    fn commit_fixture(
        owner: &crate::voxel::VoxelWorldOwner,
        edit_ledger: &mut crate::voxel::VoxelEditLedger,
        fluid_ledger: &mut crate::voxel::VoxelFluidLedger,
        writes: &[crate::voxel::VoxelFluidCellWrite],
    ) -> Result<crate::voxel::VoxelFluidCommitReceipt, String> {
        let epoch = owner.read_epoch()?;
        owner.commit_fluid_step_with_ledgers(
            epoch.world_id(),
            epoch.world_revision(),
            epoch.owner_epoch_sequence(),
            epoch.shape_table_revision(),
            epoch.event_feed_sequence(),
            epoch.edit_ledger_revision(),
            epoch.fluid_ledger_revision(),
            writes,
            edit_ledger,
            fluid_ledger,
        )
    }

    #[test]
    fn owner_fluid_commit_atomically_publishes_block_states_both_ledgers_and_event() {
        use crate::voxel::BlockBehaviorTrigger;

        let (owner, mut edit_ledger, mut fluid_ledger, positions, writes) =
            owner_fluid_fixture(Default::default());
        let before = owner.read_epoch().unwrap();
        let receipt = commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).unwrap();

        assert_eq!(receipt.owner_epoch_sequence, before.owner_epoch_sequence() + 1);
        assert_eq!(receipt.edit_ledger_revision, 2);
        assert_eq!(receipt.fluid_ledger_revision, 3);
        assert_eq!(receipt.writes.len(), 2);
        assert_eq!(receipt.epoch.region().get_block_state(positions[0]).unwrap(), Some(state("minecraft:air")));
        assert_eq!(receipt.epoch.region().get_block_state(positions[1]).unwrap(), Some(state("test:water")));
        assert_eq!(fluid_ledger.get("world-fluid-test", positions[0]), None);
        assert_eq!(fluid_ledger.get("world-fluid-test", positions[1]), writes[1].next_fluid.as_ref());
        assert_eq!(edit_ledger.revision_for_world("world-fluid-test"), 2);
        assert_eq!(fluid_ledger.revision_for_world("world-fluid-test"), 3);
        let events = receipt.epoch.events_after(before.owner_epoch_sequence()).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].edited_cells.len(), 2);
        assert!(events[0].edited_cells.iter().all(|cell| cell.trigger == Some(BlockBehaviorTrigger::FluidUpdate)));
        owner.validate_fluid_ledger(&fluid_ledger).unwrap();
    }

    #[test]
    fn owner_fluid_commit_rejects_every_stale_epoch_token() {
        for stale_field in 0..7 {
            let (owner, mut edit_ledger, mut fluid_ledger, positions, writes) =
                owner_fluid_fixture(Default::default());
            let epoch = owner.read_epoch().unwrap();
            let mut world_id = epoch.world_id().to_owned();
            let mut world_revision = epoch.world_revision();
            let mut owner_sequence = epoch.owner_epoch_sequence();
            let mut shape_revision = epoch.shape_table_revision();
            let mut event_sequence = epoch.event_feed_sequence();
            let mut edit_revision = epoch.edit_ledger_revision();
            let mut fluid_revision = epoch.fluid_ledger_revision();
            match stale_field {
                0 => world_id.push_str("-stale"),
                1 => world_revision += 1,
                2 => owner_sequence += 1,
                3 => shape_revision += 1,
                4 => event_sequence += 1,
                5 => edit_revision += 1,
                6 => fluid_revision += 1,
                _ => unreachable!(),
            }
            assert!(owner.commit_fluid_step_with_ledgers(
                &world_id,
                world_revision,
                owner_sequence,
                shape_revision,
                event_sequence,
                edit_revision,
                fluid_revision,
                &writes,
                &mut edit_ledger,
                &mut fluid_ledger,
            ).is_err());
            assert_eq!(owner.read_epoch().unwrap().owner_epoch_sequence(), epoch.owner_epoch_sequence());
            assert_eq!(owner.read_epoch().unwrap().region().get_block_state(positions[0]).unwrap(), Some(state("test:water")));
            assert_eq!(edit_ledger.revision_for_world("world-fluid-test"), 0);
            assert_eq!(fluid_ledger.revision_for_world("world-fluid-test"), 1);
        }
    }

    #[test]
    fn owner_fluid_commit_rejects_diverged_ledger_resource_cursors() {
        let (owner, mut edit_ledger, mut fluid_ledger, _, writes) =
            owner_fluid_fixture(Default::default());
        edit_ledger.record("world-fluid-test", pos(8, 5, 8), state("minecraft:air")).unwrap();
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());

        let (owner, mut edit_ledger, _correct_fluid_ledger, _, writes) =
            owner_fluid_fixture(Default::default());
        let mut wrong_fluid_ledger = crate::voxel::VoxelFluidLedger::default();
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut wrong_fluid_ledger, &writes).is_err());
    }

    #[test]
    fn owner_fluid_commit_rejects_expected_block_state_and_fluid_record_mismatches() {
        let (owner, mut edit_ledger, mut fluid_ledger, _, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[0].expected_block_state = state("minecraft:air");
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());

        let (owner, mut edit_ledger, mut fluid_ledger, _, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[0].expected_fluid = None;
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());
    }

    #[test]
    fn owner_fluid_commit_rejects_bad_next_sidecar_block_state_pin() {
        let (owner, mut edit_ledger, mut fluid_ledger, _, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[1].next_fluid.as_mut().unwrap().block_state = state("minecraft:stone");
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());
    }

    #[test]
    fn owner_fluid_commit_rejects_duplicate_and_unordered_writes() {
        let (owner, mut edit_ledger, mut fluid_ledger, _, writes) =
            owner_fluid_fixture(Default::default());
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &[writes[0].clone(), writes[0].clone()]).is_err());

        let (owner, mut edit_ledger, mut fluid_ledger, _, writes) =
            owner_fluid_fixture(Default::default());
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &[writes[1].clone(), writes[0].clone()]).is_err());
    }

    #[test]
    fn owner_fluid_commit_rejects_cross_owner_and_unloaded_targets() {
        let (owner, mut edit_ledger, mut fluid_ledger, _, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[1].position = pos(128, 10, 1);
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());

        let (owner, mut edit_ledger, mut fluid_ledger, _, writes) =
            owner_fluid_fixture(std::collections::BTreeSet::from([[1, 0]]));
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());

        let (owner, mut edit_ledger, mut fluid_ledger, _, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[1].position = pos(20, 400, 1);
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).is_err());
    }

    #[test]
    fn owner_fluid_commit_rejects_missing_counterparty_and_source_sink_creation() {
        let (owner, mut edit_ledger, mut fluid_ledger, _, writes) =
            owner_fluid_fixture(Default::default());
        let mut debit_only = writes.to_vec();
        debit_only[0].next_fluid = Some(crate::voxel::VoxelFluidRecord {
            block_state: state("test:water"),
            value: crate::voxel::VoxelFluidValue {
                kind: FluidKind::Water,
                level: 2,
                source: false,
            },
        });
        debit_only[0].next_block_state = state("test:water");
        debit_only.truncate(1);
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &debit_only).is_err());

        let (owner, mut edit_ledger, mut fluid_ledger, _, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[0].next_block_state = state("minecraft:air");
        writes[0].next_fluid = Some(crate::voxel::VoxelFluidRecord {
            block_state: state("minecraft:air"),
            value: crate::voxel::VoxelFluidValue {
                kind: FluidKind::Water,
                level: 3,
                source: true,
            },
        });
        assert!(commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &[writes[0].clone()]).is_err());
    }


    #[test]
    fn owner_fluid_commit_rejects_source_debit_even_when_an_unrelated_credit_balances_volume() {
        let (owner, mut edit_ledger, _fluid_ledger, positions, mut writes) =
            owner_fluid_fixture(Default::default());
        let source_record = crate::voxel::VoxelFluidRecord {
            block_state: state("test:water"),
            value: crate::voxel::VoxelFluidValue {
                kind: FluidKind::Water,
                level: 3,
                source: true,
            },
        };
        let mut fluid_ledger = crate::voxel::VoxelFluidLedger::default();
        fluid_ledger.restore_world_if_absent(
            "world-fluid-test",
            1,
            [(positions[0], source_record.clone())],
        ).unwrap();
        writes[0].expected_fluid = Some(source_record);

        let before = owner.read_epoch().unwrap();
        let error = commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).unwrap_err();
        assert!(error.contains("infinite source fluid cannot be removed"));
        let after = owner.read_epoch().unwrap();
        assert_eq!(after.owner_epoch_sequence(), before.owner_epoch_sequence());
        assert_eq!(after.region().get_block_state(positions[0]).unwrap(), Some(state("test:water")));
        assert_eq!(fluid_ledger.get("world-fluid-test", positions[0]), writes[0].expected_fluid.as_ref());
        assert_eq!(fluid_ledger.revision_for_world("world-fluid-test"), 1);
        assert_eq!(edit_ledger.revision_for_world("world-fluid-test"), 0);
    }

    #[test]
    fn sidecar_only_fluid_writes_do_not_publish_unchanged_chunk_revisions() {
        let (owner, mut edit_ledger, mut fluid_ledger, positions, mut writes) =
            owner_fluid_fixture(Default::default());
        writes[0].next_block_state = state("test:water");
        writes[0].next_fluid = Some(crate::voxel::VoxelFluidRecord {
            block_state: state("test:water"),
            value: crate::voxel::VoxelFluidValue {
                kind: FluidKind::Water,
                level: 2,
                source: false,
            },
        });
        writes[1].next_fluid.as_mut().unwrap().value.level = 1;

        let before = owner.read_epoch().unwrap();
        let receipt = commit_fixture(&owner, &mut edit_ledger, &mut fluid_ledger, &writes).unwrap();
        assert_eq!(receipt.edit_ledger_revision, 1);
        assert_eq!(receipt.fluid_ledger_revision, 3);
        assert_eq!(receipt.chunk_event_sequences.len(), 1);
        assert_eq!(receipt.chunk_event_sequences[0].0, [1, 0]);
        assert_eq!(receipt.writes[0].source_chunk_coord, [0, 0]);
        assert_eq!(receipt.writes[0].chunk_revision, 1);
        assert_eq!(receipt.writes[1].source_chunk_coord, [1, 0]);
        assert_eq!(receipt.writes[1].chunk_revision, 1);
        assert_eq!(receipt.epoch.event_feed_sequence(), before.event_feed_sequence() + 1);
        owner.validate_fluid_ledger(&fluid_ledger).unwrap();
    }

    #[test]
    fn owner_fluid_sidecar_invariant_rejects_a_record_pinned_to_another_state() {
        use crate::voxel::{
            BlockStateDefinition, BlockStateRegistry, CollisionShapeTable, DimensionBounds,
            VoxelChunk, VoxelChunkRegion, VoxelFluidLedger, VoxelFluidRecord,
            VoxelFluidValue, VoxelWorldOwner,
        };
        let mut registry = BlockStateRegistry::new();
        registry.register(BlockStateDefinition::full_cube("test:water").unwrap()).unwrap();
        let water = state("test:water");
        let position = pos(1, 10, 1);
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = Vec::new();
        for z in 0..8_i64 {
            for x in 0..8_i64 {
                let mut chunk = VoxelChunk::new([x, z], bounds).unwrap();
                if [x, z] == [0, 0] {
                    chunk.set_block_state_registered(position, water.clone(), &registry).unwrap();
                }
                chunks.push(chunk);
            }
        }
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new_with_ledgers_revisions(
            "world-fluid-test", 3, region, registry, shape_table, Default::default(),
            pos(0, 0, 0), 0, 1,
        ).unwrap();
        let mut ledger = VoxelFluidLedger::default();
        ledger.restore_world_if_absent(
            "world-fluid-test",
            1,
            [(position, VoxelFluidRecord {
                block_state: state("minecraft:air"),
                value: VoxelFluidValue { kind: FluidKind::Water, level: 3, source: false },
            })],
        ).unwrap();
        assert!(owner.validate_fluid_ledger(&ledger).is_err());
    }

    #[test]
    fn different_kind_cannot_enter_a_sink_or_existing_fluid_cell() {
        let water = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let donor = fluid_sample(
            pos(0, 1, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 5, source: false },
            water,
        );
        let lava_sink = FluidCellSnapshot {
            position: pos(0, 0, 0),
            block_state: state("minecraft:lava_drain"),
            fluid: None,
            surface: FluidCellSurface::Sink { accepted_kind: FluidKind::Lava },
        };
        let plan = plan_block_fluid_step(&snapshot(vec![donor, lava_sink]), FluidStepRules::default()).unwrap();
        assert!(plan.is_noop());
        assert_eq!(plan.accounting.initial_volume, 5);
        assert_eq!(plan.accounting.final_volume, 5);

        let lava_map = profile(FluidKind::Lava, "minecraft:lava", state("minecraft:air"));
        let lava_cell = fluid_sample(
            pos(0, 0, 0),
            SettledFluidCell { kind: FluidKind::Lava, level: 1, source: false },
            lava_map,
        );
        let water_map = profile(FluidKind::Water, "minecraft:water", state("minecraft:air"));
        let water_donor = fluid_sample(
            pos(0, 1, 0),
            SettledFluidCell { kind: FluidKind::Water, level: 5, source: false },
            water_map,
        );
        let blocked_mix = plan_block_fluid_step(
            &snapshot(vec![water_donor, lava_cell]),
            FluidStepRules::default(),
        ).unwrap();
        assert!(blocked_mix.is_noop());
    }

    use crate::liquid::runtime::{
        FluidRuntimeBlockProfile, FluidRuntimeProfileSet,
        commit_prepared_same_owner_fluid_fixed_step, prepare_same_owner_fluid_fixed_step,
        run_same_owner_fluid_fixed_step,
    };
    use crate::voxel::{
        BlockStateDefinition, BlockStateRegistry, CollisionShapeTable, DimensionBounds,
        VoxelChunk, VoxelChunkRegion, VoxelEditLedger, VoxelFluidLedger, VoxelFluidRecord,
        VoxelFluidValue, VoxelWorldOwner, block_chunk_address,
    };
    use std::collections::{BTreeMap, BTreeSet};

    struct RuntimeFixture {
        owner: VoxelWorldOwner,
        edit_ledger: VoxelEditLedger,
        fluid_ledger: VoxelFluidLedger,
        mapping: FluidBlockStateMap,
        profiles: FluidRuntimeProfileSet,
    }

    fn runtime_mapping() -> FluidBlockStateMap {
        let max_level = 4;
        let mut states = (1..=max_level)
            .map(|level| FluidStateMapping {
                level,
                source: false,
                state: state(&format!("test:water_{level}")),
            })
            .collect::<Vec<_>>();
        states.push(FluidStateMapping {
            level: max_level,
            source: true,
            state: state("test:water_source"),
        });
        FluidBlockStateMap {
            kind: FluidKind::Water,
            max_level,
            dry_state: state("minecraft:air"),
            states,
        }
    }

    fn runtime_fixture(
        initial: Vec<(BlockPosition, SettledFluidCell)>,
        solid_positions: Vec<BlockPosition>,
    ) -> RuntimeFixture {
        let mapping = runtime_mapping();
        let mut registry = BlockStateRegistry::new();
        for mapping_state in &mapping.states {
            let id = mapping_state.state.block_id.to_string();
            registry.register(BlockStateDefinition::full_cube(&id).unwrap()).unwrap();
        }
        registry
            .register(BlockStateDefinition::full_cube("test:stone").unwrap())
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = BTreeMap::<[i64; 2], VoxelChunk>::new();
        for z in 0..8_i64 {
            for x in 0..8_i64 {
                chunks.insert([x, z], VoxelChunk::new([x, z], bounds).unwrap());
            }
        }
        for (position, fluid) in &initial {
            let block_state = mapping.state_for(fluid).unwrap().clone();
            let address = block_chunk_address(position.x, position.z);
            chunks
                .get_mut(&[address.chunk_x, address.chunk_z])
                .unwrap()
                .set_block_state_registered(*position, block_state, &registry)
                .unwrap();
        }
        for position in solid_positions {
            let address = block_chunk_address(position.x, position.z);
            chunks
                .get_mut(&[address.chunk_x, address.chunk_z])
                .unwrap()
                .set_block_state_registered(position, state("test:stone"), &registry)
                .unwrap();
        }

        let region = VoxelChunkRegion::new(
            [0, 0],
            [0, 0],
            chunks.into_values().collect::<Vec<VoxelChunk>>(),
        ).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let fluid_revision = initial.len() as u64;
        let owner = VoxelWorldOwner::new_with_ledgers_revisions(
            "fluid-runtime-world",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            pos(0, -64, 0),
            0,
            fluid_revision,
        ).unwrap();

        let records = initial.iter().map(|(position, fluid)| {
            (
                *position,
                VoxelFluidRecord {
                    block_state: mapping.state_for(fluid).unwrap().clone(),
                    value: VoxelFluidValue {
                        kind: fluid.kind,
                        level: fluid.level,
                        source: fluid.source,
                    },
                },
            )
        }).collect::<Vec<_>>();
        let mut fluid_ledger = VoxelFluidLedger::default();
        fluid_ledger
            .restore_world_if_absent("fluid-runtime-world", fluid_revision, records)
            .unwrap();

        let mut profiles = Vec::new();
        for mapping_state in &mapping.states {
            profiles.push(FluidRuntimeBlockProfile {
                block_state: mapping_state.state.clone(),
                surface: FluidCellSurface::Fluid { mapping: mapping.clone() },
            });
        }
        profiles.push(FluidRuntimeBlockProfile {
            block_state: mapping.dry_state.clone(),
            surface: FluidCellSurface::Replaceable {
                fluids: vec![mapping.clone()],
            },
        });
        profiles.push(FluidRuntimeBlockProfile {
            block_state: state("test:stone"),
            surface: FluidCellSurface::Solid,
        });
        RuntimeFixture {
            owner,
            edit_ledger: VoxelEditLedger::default(),
            fluid_ledger,
            mapping,
            profiles: FluidRuntimeProfileSet::new(profiles).unwrap(),
        }
    }

    fn runtime_rules(max_processed_cells: usize) -> FluidStepRules {
        FluidStepRules {
            max_processed_cells,
            max_horizontal_transfer: 1,
        }
    }

    #[test]
    fn fixed_step_runtime_plans_and_atomically_commits_a_complete_finite_transfer() {
        let donor = pos(4, 8, 4);
        let receiver = pos(4, 7, 4);
        let mut fixture = runtime_fixture(
            vec![(
                donor,
                SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            )],
            Vec::new(),
        );
        let mut cursor = FluidDonorCursor::default();
        let result = run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            &mut cursor,
            1,
            runtime_rules(8),
        ).unwrap();

        let commit = result.owner_commit.expect("finite transfer must publish through owner");
        assert_eq!(result.tick, 1);
        assert_eq!(result.processed_donor_positions, vec![donor]);
        assert_eq!(result.accounting.source_generated, 0);
        assert_eq!(result.accounting.sink_consumed, 0);
        assert_eq!(result.accounting.initial_volume, 3);
        assert_eq!(result.accounting.final_volume, 3);
        assert_eq!(commit.writes.len(), 2);
        assert_eq!(commit.epoch.region().get_block_state(donor).unwrap(), Some(state("minecraft:air")));
        let receiver_fluid = SettledFluidCell {
            kind: FluidKind::Water,
            level: 3,
            source: false,
        };
        assert_eq!(
            commit.epoch.region().get_block_state(receiver).unwrap(),
            Some(fixture.mapping.state_for(&receiver_fluid).unwrap().clone())
        );
        assert_eq!(fixture.fluid_ledger.get("fluid-runtime-world", donor), None);
        assert_eq!(
            fixture.fluid_ledger.get("fluid-runtime-world", receiver)
                .map(|record| record.value.level),
            Some(3)
        );
        assert_eq!(fixture.edit_ledger.revision_for_world("fluid-runtime-world"), 2);
        assert_eq!(fixture.fluid_ledger.revision_for_world("fluid-runtime-world"), 3);
        assert_eq!(commit.epoch.fluid_ledger_revision(), 3);
        fixture.owner.validate_fluid_ledger(&fixture.fluid_ledger).unwrap();
        assert!(result.next_active_donor_positions.contains(&receiver));
    }

    #[test]
    fn prepared_step_rejects_a_stale_owner_token_without_advancing_cursor_or_ledgers() {
        let donor = pos(4, 8, 4);
        let mut fixture = runtime_fixture(
            vec![(
                donor,
                SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            )],
            Vec::new(),
        );
        let mut cursor = FluidDonorCursor::default();
        let prepared = prepare_same_owner_fluid_fixed_step(
            &fixture.owner,
            &fixture.edit_ledger,
            &fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            cursor,
            7,
            runtime_rules(8),
        ).unwrap();

        let before = fixture.owner.read_epoch().unwrap();
        let replacement_shapes = CollisionShapeTable::from_registry(before.registry()).unwrap();
        fixture.owner
            .replace_shape_table(replacement_shapes, before.world_revision())
            .unwrap();
        let current = fixture.owner.read_epoch().unwrap();
        assert_ne!(current.owner_epoch_sequence(), prepared.plan().token.owner_epoch_sequence);

        let error = commit_prepared_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &mut cursor,
            prepared,
        ).unwrap_err();
        assert!(error.contains("stale fluid step"));
        assert_eq!(cursor, FluidDonorCursor::default());
        assert_eq!(fixture.edit_ledger.revision_for_world("fluid-runtime-world"), 0);
        assert_eq!(fixture.fluid_ledger.revision_for_world("fluid-runtime-world"), 1);
        assert_eq!(fixture.owner.read_epoch().unwrap().fluid_ledger_revision(), 1);
        assert_eq!(
            fixture.fluid_ledger.get("fluid-runtime-world", donor)
                .map(|record| record.value.level),
            Some(3)
        );
    }

    #[test]
    fn fluid_receiver_halo_is_woken_for_next_tick_but_not_promoted_this_tick() {
        let donor = pos(8, 8, 8);
        let receiver = pos(8, 7, 8);
        let lower_receiver = pos(8, 6, 8);
        let mut fixture = runtime_fixture(
            vec![
                (donor, SettledFluidCell { kind: FluidKind::Water, level: 4, source: false }),
                (receiver, SettledFluidCell { kind: FluidKind::Water, level: 1, source: false }),
            ],
            Vec::new(),
        );
        let mut cursor = FluidDonorCursor::default();
        let prepared = prepare_same_owner_fluid_fixed_step(
            &fixture.owner,
            &fixture.edit_ledger,
            &fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            cursor,
            12,
            runtime_rules(8),
        ).unwrap();

        assert_eq!(prepared.plan().processed_donor_positions, vec![donor]);
        assert!(!prepared.plan().processed_donor_positions.contains(&receiver));
        assert!(!prepared.writes().iter().any(|write| write.position == lower_receiver));
        assert!(prepared.next_active_donor_positions().contains(&receiver));

        let result = commit_prepared_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &mut cursor,
            prepared,
        ).unwrap();
        assert_eq!(result.processed_donor_positions, vec![donor]);
        assert!(result.next_active_donor_positions.contains(&receiver));
        assert_eq!(fixture.fluid_ledger.get("fluid-runtime-world", lower_receiver), None);
        assert_eq!(
            fixture.owner.read_epoch().unwrap().region().get_block_state(lower_receiver).unwrap(),
            Some(state("minecraft:air"))
        );
    }

    #[test]
    fn fixed_step_cursor_rotates_over_the_caller_frontier_across_ticks() {
        let donors = [pos(2, 8, 2), pos(6, 8, 2), pos(10, 8, 2)];
        let mut solids = Vec::new();
        for donor in donors {
            solids.push(pos(donor.x, donor.y - 1, donor.z));
            for (dx, dz) in [(-1_i64, 0_i64), (1, 0), (0, -1), (0, 1)] {
                solids.push(pos(donor.x + dx, donor.y, donor.z + dz));
            }
        }
        let initial = donors.into_iter()
            .map(|donor| (
                donor,
                SettledFluidCell { kind: FluidKind::Water, level: 2, source: false },
            ))
            .collect();
        let mut fixture = runtime_fixture(initial, solids);
        let mut cursor = FluidDonorCursor::default();
        let rules = runtime_rules(2);

        let first = run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &donors,
            &mut cursor,
            20,
            rules,
        ).unwrap();
        assert!(first.owner_commit.is_none(), "solid neighborhood should produce a no-op");
        assert_eq!(first.processed_donor_positions, vec![donors[0], donors[1]]);
        assert_eq!(cursor.last_processed_position, Some(donors[1].into()));
        assert_eq!(first.next_active_donor_positions, donors.to_vec());

        let second = run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &first.next_active_donor_positions,
            &mut cursor,
            21,
            rules,
        ).unwrap();
        assert!(second.owner_commit.is_none());
        assert_eq!(second.processed_donor_positions, vec![donors[2], donors[0]]);
        assert_eq!(cursor.last_processed_position, Some(donors[0].into()));
        assert_eq!(fixture.fluid_ledger.revision_for_world("fluid-runtime-world"), 3);
        assert_eq!(fixture.edit_ledger.revision_for_world("fluid-runtime-world"), 0);
    }


    #[test]
    fn runtime_rejects_source_generation_without_advancing_state_or_cursor() {
        let donor = pos(4, 8, 4);
        let mut fixture = runtime_fixture(
            vec![(
                donor,
                SettledFluidCell { kind: FluidKind::Water, level: 4, source: true },
            )],
            Vec::new(),
        );
        let before = fixture.owner.read_epoch().unwrap();
        let mut cursor = FluidDonorCursor::default();
        let error = run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            &mut cursor,
            29,
            runtime_rules(8),
        ).unwrap_err();
        assert!(error.contains("disables source generation and sink consumption"));
        assert_eq!(cursor, FluidDonorCursor::default());
        assert_eq!(fixture.owner.read_epoch().unwrap().owner_epoch_sequence(), before.owner_epoch_sequence());
        assert_eq!(fixture.fluid_ledger.revision_for_world("fluid-runtime-world"), 1);
        assert_eq!(fixture.edit_ledger.revision_for_world("fluid-runtime-world"), 0);
    }

    #[test]
    fn runtime_keeps_cross_owner_boundary_samples_unavailable() {
        let donor = pos(127, 8, 8);
        let mut solids = vec![
            pos(127, 7, 8),
            pos(126, 8, 8),
            pos(127, 8, 7),
            pos(127, 8, 9),
        ];
        let mut fixture = runtime_fixture(
            vec![(
                donor,
                SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            )],
            std::mem::take(&mut solids),
        );
        let before = fixture.owner.read_epoch().unwrap();
        let mut cursor = FluidDonorCursor::default();
        let result = run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            &mut cursor,
            30,
            runtime_rules(8),
        ).unwrap();
        assert!(result.owner_commit.is_none());
        assert_eq!(result.accounting.initial_volume, 3);
        assert_eq!(result.accounting.final_volume, 3);
        assert_eq!(result.processed_donor_positions, vec![donor]);
        assert!(result.next_active_donor_positions.contains(&donor));
        assert_eq!(fixture.owner.read_epoch().unwrap().owner_epoch_sequence(), before.owner_epoch_sequence());
        assert_eq!(fixture.fluid_ledger.get("fluid-runtime-world", pos(128, 8, 8)), None);
    }

    #[test]
    fn runtime_fails_closed_for_an_incomplete_neighbor_profile_set() {
        let donor = pos(4, 8, 4);
        let mut fixture = runtime_fixture(
            vec![(
                donor,
                SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            )],
            Vec::new(),
        );
        let incomplete = FluidRuntimeProfileSet::new(
            fixture.mapping.states.iter().map(|entry| FluidRuntimeBlockProfile {
                block_state: entry.state.clone(),
                surface: FluidCellSurface::Fluid { mapping: fixture.mapping.clone() },
            }).collect::<Vec<_>>()
        );
        assert!(incomplete.is_err());

        // The complete set admits air as replaceable; replacing it with a partial profile set
        // cannot be used by the driver because the exact dry state and receiver mapping are absent.
        let _ = (&mut fixture, incomplete);
    }




    #[test]
    fn owner_event_wake_acknowledgement_rejects_newer_event_for_same_candidate() {
        use super::super::wake::FluidOwnerEventWakeFrontier;
        use crate::voxel::{BlockBehaviorTrigger, BlockBehaviorWrite};

        let opened_receiver = pos(4, 8, 4);
        let donor_above = pos(4, 9, 4);
        let mut fixture = runtime_fixture(
            vec![(
                donor_above,
                SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            )],
            vec![opened_receiver],
        );

        let initial = fixture.owner.read_epoch().unwrap();
        let mut wakes = FluidOwnerEventWakeFrontier::new(&initial).unwrap();
        fixture.owner.commit_behavior_writes(
            initial.world_id(),
            initial.world_revision(),
            initial.owner_epoch_sequence(),
            &[BlockBehaviorWrite {
                position: opened_receiver,
                expected_state: state("test:stone"),
                next_state: fixture.mapping.dry_state.clone(),
                trigger: BlockBehaviorTrigger::Interaction,
            }],
            &mut fixture.edit_ledger,
        ).unwrap();

        wakes.ingest_owner_events(&fixture.owner, 8).unwrap();
        let promoted = wakes.promote_active_donor_wakes(
            &fixture.owner, &fixture.fluid_ledger, &fixture.profiles,
        ).unwrap();
        assert_eq!(promoted.active_donor_positions, vec![donor_above]);
        let old_ack = promoted.resolved_candidates.iter()
            .find(|candidate| BlockPosition::from(candidate.position) == donor_above)
            .copied()
            .unwrap();

        // A later owner event touches the same candidate before the coordinator acknowledges
        // the earlier promotion. The old receipt must not erase the newer wake provenance.
        let current = fixture.owner.read_epoch().unwrap();
        fixture.owner.commit_behavior_writes(
            current.world_id(),
            current.world_revision(),
            current.owner_epoch_sequence(),
            &[BlockBehaviorWrite {
                position: opened_receiver,
                expected_state: fixture.mapping.dry_state.clone(),
                next_state: state("test:stone"),
                trigger: BlockBehaviorTrigger::Interaction,
            }],
            &mut fixture.edit_ledger,
        ).unwrap();
        wakes.ingest_owner_events(&fixture.owner, 8).unwrap();

        let latest = wakes.pending_wakes.iter()
            .find(|candidate| BlockPosition::from(candidate.position) == donor_above)
            .copied()
            .unwrap();
        assert!(latest.last_event_sequence > old_ack.last_event_sequence);
        assert!(wakes.acknowledge_resolved_wakes(&promoted).is_err());
        assert!(wakes.pending_wakes.iter().any(|candidate| {
            BlockPosition::from(candidate.position) == donor_above
        }));
    }

    #[test]
    fn owner_event_wake_intake_promotes_donor_above_newly_opened_receiver() {
        use super::super::wake::FluidOwnerEventWakeFrontier;
        use crate::voxel::{BlockBehaviorTrigger, BlockBehaviorWrite};

        let opened_receiver = pos(4, 8, 4);
        let donor_above = pos(4, 9, 4);
        let mut fixture = runtime_fixture(
            vec![(
                donor_above,
                SettledFluidCell { kind: FluidKind::Water, level: 3, source: false },
            )],
            vec![opened_receiver],
        );

        let before = fixture.owner.read_epoch().unwrap();
        let mut wakes = FluidOwnerEventWakeFrontier::new(&before).unwrap();
        let opened = fixture.owner.commit_behavior_writes(
            before.world_id(),
            before.world_revision(),
            before.owner_epoch_sequence(),
            &[BlockBehaviorWrite {
                position: opened_receiver,
                expected_state: state("test:stone"),
                next_state: fixture.mapping.dry_state.clone(),
                trigger: BlockBehaviorTrigger::Interaction,
            }],
            &mut fixture.edit_ledger,
        ).unwrap();
        assert_eq!(opened.writes.len(), 1);

        let ingested = wakes.ingest_owner_events(&fixture.owner, 8).unwrap();
        assert_eq!(ingested.completed_events, 1);
        assert!(wakes.pending_wakes.iter().any(|candidate| {
            BlockPosition::from(candidate.position) == donor_above
        }));

        let promoted = wakes.promote_active_donor_wakes(
            &fixture.owner,
            &fixture.fluid_ledger,
            &fixture.profiles,
        ).unwrap();
        assert_eq!(promoted.active_donor_positions, vec![donor_above]);
    }

    #[test]
    fn owner_event_wake_intake_promotes_only_event_backed_finite_donors() {
        use super::super::wake::FluidOwnerEventWakeFrontier;

        let donor = pos(4, 8, 4);
        let receiver = pos(4, 7, 4);
        let mut fixture = runtime_fixture(
            vec![(donor, SettledFluidCell { kind: FluidKind::Water, level: 3, source: false })],
            Vec::new(),
        );
        let initial_epoch = fixture.owner.read_epoch().unwrap();
        let mut wakes = FluidOwnerEventWakeFrontier::new(&initial_epoch).unwrap();

        // The pre-existing sidecar cell is not automatically a donor seed.
        let no_events = wakes.ingest_owner_events(&fixture.owner, 8).unwrap();
        assert_eq!(no_events.completed_events, 0);
        let no_seed = wakes.promote_active_donor_wakes(
            &fixture.owner, &fixture.fluid_ledger, &fixture.profiles,
        ).unwrap();
        assert!(no_seed.active_donor_positions.is_empty());

        let mut donor_cursor = FluidDonorCursor::default();
        run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            &mut donor_cursor,
            1,
            runtime_rules(8),
        ).unwrap();

        let ingested = wakes.ingest_owner_events(&fixture.owner, 8).unwrap();
        assert!(ingested.completed_events > 0);
        assert!(ingested.queued_candidates >= 2);
        let queue_after_first = wakes.pending_wakes.clone();

        // Replaying the same owner epoch is idempotent: the sequence cursor prevents duplicates.
        let replay = wakes.ingest_owner_events(&fixture.owner, 8).unwrap();
        assert_eq!(replay.completed_events, 0);
        assert_eq!(wakes.pending_wakes, queue_after_first);

        let promoted = wakes.promote_active_donor_wakes(
            &fixture.owner, &fixture.fluid_ledger, &fixture.profiles,
        ).unwrap();
        assert_eq!(promoted.active_donor_positions, vec![receiver]);
        assert!(!wakes.pending_wakes.is_empty());
        let acknowledged = wakes.acknowledge_resolved_wakes(&promoted).unwrap();
        assert!(acknowledged > 0);
        assert!(wakes.pending_wakes.is_empty());
    }

    #[test]
    fn owner_event_wake_rejection_preserves_cursor_and_pending_queue() {
        use super::super::wake::{FluidOwnerEventWakeFrontier, FluidWakeCandidate};

        let donor = pos(4, 8, 4);
        let receiver = pos(4, 7, 4);
        let mut fixture = runtime_fixture(
            vec![(donor, SettledFluidCell { kind: FluidKind::Water, level: 3, source: false })],
            Vec::new(),
        );
        let mut wakes = FluidOwnerEventWakeFrontier::new(&fixture.owner.read_epoch().unwrap()).unwrap();
        let mut cursor = FluidDonorCursor::default();
        run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            &mut cursor,
            2,
            runtime_rules(8),
        ).unwrap();

        // A foreign stable identity rejects without consuming the owner-event cursor.
        let before = wakes.clone();
        wakes.owner_identity.source_chunk_origin[0] += 8;
        let rejected = wakes.ingest_owner_events(&fixture.owner, 8);
        assert!(rejected.is_err());
        assert_eq!(wakes.event_cursor, before.event_cursor);
        assert_eq!(wakes.pending_wakes, before.pending_wakes);
        wakes.owner_identity = before.owner_identity.clone();

        // Fill the bounded dedupe queue with unrelated, valid owner-local keys. The next event
        // cannot be admitted partially, and its sequence cursor must remain unchanged.
        let epoch = fixture.owner.read_epoch().unwrap();
        wakes.event_cursor = epoch.owner_epoch_sequence();
        let provenance_sequence = wakes.event_cursor;
        wakes.pending_wakes = (0..128_i64).flat_map(|x| {
            (0..128_i64).map(move |z| FluidWakeCandidate {
                position: pos(x, 100, z).into(),
                first_event_sequence: provenance_sequence,
                last_event_sequence: provenance_sequence,
            })
        }).collect();
        // A second finite transfer publishes a fresh owner event whose wake positions are outside
        // the synthetic high-Y dedupe keys.
        run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[receiver],
            &mut cursor,
            3,
            runtime_rules(8),
        ).unwrap();
        let before_overflow = wakes.clone();
        let overflow = wakes.ingest_owner_events(&fixture.owner, 8);
        assert!(overflow.unwrap_err().contains("overflowed"));
        assert_eq!(wakes.event_cursor, before_overflow.event_cursor);
        assert_eq!(wakes.pending_wakes, before_overflow.pending_wakes);
        assert_eq!(wakes.pending_wakes.len(), super::super::wake::MAX_FLUID_WAKE_CANDIDATES);
    }

    #[test]
    fn owner_event_wake_checkpoint_round_trips_and_rejects_wrong_owner_epoch() {
        use super::super::wake::FluidOwnerEventWakeFrontier;

        let donor = pos(4, 8, 4);
        let mut fixture = runtime_fixture(
            vec![(donor, SettledFluidCell { kind: FluidKind::Water, level: 3, source: false })],
            Vec::new(),
        );
        let mut wakes = FluidOwnerEventWakeFrontier::new(&fixture.owner.read_epoch().unwrap()).unwrap();
        let mut cursor = FluidDonorCursor::default();
        run_same_owner_fluid_fixed_step(
            &fixture.owner,
            &mut fixture.edit_ledger,
            &mut fixture.fluid_ledger,
            &fixture.profiles,
            &[donor],
            &mut cursor,
            4,
            runtime_rules(8),
        ).unwrap();
        wakes.ingest_owner_events(&fixture.owner, 8).unwrap();

        let epoch = fixture.owner.read_epoch().unwrap();
        let token = FluidWorldEpochToken {
            world_id: epoch.world_id().to_owned(),
            world_revision: epoch.world_revision(),
            owner_epoch_sequence: epoch.owner_epoch_sequence(),
            shape_table_revision: epoch.shape_table_revision(),
            event_feed_sequence: epoch.event_feed_sequence(),
            edit_ledger_revision: epoch.edit_ledger_revision(),
            fluid_ledger_revision: epoch.fluid_ledger_revision(),
        };
        let mut cells = Vec::new();
        for position in [donor, pos(4, 7, 4)] {
            if let Some(record) = fixture.fluid_ledger.get(epoch.world_id(), position) {
                let block_state = epoch.region().get_block_state(position).unwrap().unwrap();
                let canonical = epoch.registry().canonicalize(&block_state).unwrap();
                cells.push(FluidCellSnapshot {
                    position,
                    block_state: canonical.clone(),
                    fluid: Some(SettledFluidCell {
                        kind: record.value.kind,
                        level: record.value.level,
                        source: record.value.source,
                    }),
                    surface: fixture.profiles.get(&canonical).unwrap().clone(),
                });
            }
        }
        cells.sort_unstable_by_key(|cell| (cell.position.x, cell.position.y, cell.position.z));
        let world = FluidWorldSnapshot {
            token,
            tick: 4,
            donor_positions: vec![pos(4, 7, 4)],
            cells,
        };
        let checkpoint = FluidPersistenceCheckpoint::capture_with_runtime_state_and_wakes(
            &world,
            Some(&[pos(4, 7, 4)]),
            cursor,
            Some(&wakes),
        ).unwrap();
        assert_eq!(checkpoint.schema_version, 3);
        checkpoint.validate_structure().unwrap();
        let bytes = serde_json::to_vec(&checkpoint).unwrap();
        let restored: FluidPersistenceCheckpoint = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, checkpoint);
        restored.validate_for_owner_epoch(&epoch).unwrap();
        assert!(restored.restore_runtime_state(&restored.token).is_err());
        assert_eq!(
            restored.restore_runtime_state_for_owner_epoch(&epoch).unwrap().owner_event_wake_frontier,
            restored.owner_event_wake_frontier
        );

        let mut wrong_owner = restored;
        wrong_owner.owner_event_wake_frontier.as_mut().unwrap()
            .owner_identity.terrain_coord[0] += 1;
        assert!(wrong_owner.validate_structure().is_ok());
        assert!(wrong_owner.validate_for_owner_epoch(&epoch).is_err());
    }


    #[test]
    fn owner_event_wake_intake_processes_event_budget_without_skipping_cursor_ranges() {
        use super::super::wake::FluidOwnerEventWakeFrontier;

        let mut fixture = runtime_fixture(Vec::new(), Vec::new());
        let mut wakes = FluidOwnerEventWakeFrontier::new(&fixture.owner.read_epoch().unwrap()).unwrap();
        for ordinal in 1..=3_i64 {
            fixture.owner.publish_rebase(pos(ordinal, 0, 0)).unwrap();
        }
        let first = wakes.ingest_owner_events(&fixture.owner, 1).unwrap();
        assert_eq!(first.completed_events, 1);
        assert_eq!(first.event_cursor, 1);
        assert!(first.has_more_events);
        let second = wakes.ingest_owner_events(&fixture.owner, 1).unwrap();
        assert_eq!(second.completed_events, 1);
        assert_eq!(second.event_cursor, 2);
        assert!(second.has_more_events);
        let third = wakes.ingest_owner_events(&fixture.owner, 1).unwrap();
        assert_eq!(third.completed_events, 1);
        assert_eq!(third.event_cursor, 3);
        assert!(!third.has_more_events);
    }

    #[test]
    fn owner_event_wake_history_eviction_rejects_without_consuming_cursor() {
        use super::super::wake::FluidOwnerEventWakeFrontier;

        let mut fixture = runtime_fixture(Vec::new(), Vec::new());
        let mut wakes = FluidOwnerEventWakeFrontier::new(&fixture.owner.read_epoch().unwrap()).unwrap();
        for ordinal in 1..=crate::voxel::VOXEL_OWNER_EPOCH_EVENT_HISTORY_LIMIT as i64 + 1 {
            fixture.owner.publish_rebase(pos(ordinal, 0, 0)).unwrap();
        }
        let before = wakes.clone();
        let error = wakes.ingest_owner_events(&fixture.owner, 1).unwrap_err();
        assert!(error.contains("evicted"));
        assert_eq!(wakes, before);
    }

}
