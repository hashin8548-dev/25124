//! Explicit, dormant-by-default fixed-step execution for settled block-space fluids.
//!
//! This module is a liquid-side orchestration layer. It does not register a Bevy system or infer
//! block semantics. A caller must supply a complete reversible profile set and an owner-local
//! active-donor frontier on every step. The captured owner epoch and world fluid-ledger view are
//! immutable inputs; the owner transaction is the only publication path.

use std::collections::{BTreeMap, BTreeSet};

use crate::voxel::{
    BlockPosition, BlockStateKey, VoxelEditLedger, VoxelFluidCellWrite, VoxelFluidCommitReceipt,
    VoxelFluidLedger, VoxelFluidRecord, VoxelWorldEpoch, VoxelWorldOwner, block_chunk_address,
};

use super::{
    FluidBlockStateMap, FluidCellSnapshot, FluidCellSurface, FluidDonorCursor,
    FluidStepAccounting, FluidStepPlan, FluidStepRules, FluidWorldEpochToken, FluidWorldSnapshot,
    MAX_FLUID_CELLS_PER_STEP, MAX_FLUID_DONORS_PER_STEP, SettledFluidCell,
    plan_block_fluid_step_with_cursor,
};

type PositionKey = (i64, i32, i64);

fn position_key(position: BlockPosition) -> PositionKey {
    (position.x, position.y, position.z)
}

fn position_from_key(key: PositionKey) -> BlockPosition {
    BlockPosition { x: key.0, y: key.1, z: key.2 }
}

/// One exact canonical block-state/surface pairing admitted by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FluidRuntimeBlockProfile {
    pub block_state: BlockStateKey,
    pub surface: FluidCellSurface,
}

/// A complete immutable set of explicitly admitted surfaces for the states sampled by one
/// runtime driver. Construction rejects partial reversible codecs: every mapped fluid state and
/// its dry replaceable state must be present, and waterloggable dry/wet state pairs must both be
/// present with the same descriptor.
#[derive(Clone, Debug)]
pub struct FluidRuntimeProfileSet {
    by_state: BTreeMap<BlockStateKey, FluidCellSurface>,
}

impl FluidRuntimeProfileSet {
    pub fn new(
        profiles: impl IntoIterator<Item = FluidRuntimeBlockProfile>,
    ) -> Result<Self, String> {
        let mut by_state = BTreeMap::new();
        for profile in profiles {
            let canonical = profile.block_state.canonicalized()?;
            if canonical != profile.block_state {
                return Err(format!(
                    "fluid runtime profile state {:?} is not canonical",
                    profile.block_state
                ));
            }
            super::block_fluid::validate_fluid_profile_surface(
                &profile.block_state,
                &profile.surface,
            )?;
            if by_state.insert(profile.block_state.clone(), profile.surface).is_some() {
                return Err(format!(
                    "fluid runtime profile set repeats canonical state {:?}",
                    profile.block_state
                ));
            }
        }
        if by_state.is_empty() {
            return Err("fluid runtime requires a non-empty admitted profile set".to_owned());
        }

        for (state, surface) in &by_state {
            match surface {
                FluidCellSurface::Replaceable { fluids } => {
                    for mapping in fluids {
                        validate_complete_fluid_mapping(&by_state, mapping, state)?;
                    }
                }
                FluidCellSurface::Fluid { mapping } => {
                    if !mapping.states.iter().any(|entry| entry.state == *state) {
                        return Err(format!(
                            "fluid block profile for {state:?} is not an exact state in its codec"
                        ));
                    }
                    validate_complete_fluid_mapping(&by_state, mapping, &mapping.dry_state)?;
                }
                FluidCellSurface::Waterloggable {
                    accepted_kind,
                    capacity,
                    dry_state,
                    wet_state,
                } => {
                    let expected = FluidCellSurface::Waterloggable {
                        accepted_kind: *accepted_kind,
                        capacity: *capacity,
                        dry_state: dry_state.clone(),
                        wet_state: wet_state.clone(),
                    };
                    if by_state.get(dry_state) != Some(&expected)
                        || by_state.get(wet_state) != Some(&expected)
                    {
                        return Err(format!(
                            "waterloggable profile pair {:?}/{:?} is incomplete or inconsistent",
                            dry_state, wet_state
                        ));
                    }
                }
                FluidCellSurface::Sink { .. } | FluidCellSurface::Solid => {}
            }
        }

        Ok(Self { by_state })
    }

    pub fn get(&self, state: &BlockStateKey) -> Option<&FluidCellSurface> {
        self.by_state.get(state)
    }

    pub fn len(&self) -> usize {
        self.by_state.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_state.is_empty()
    }
}

fn validate_complete_fluid_mapping(
    profiles: &BTreeMap<BlockStateKey, FluidCellSurface>,
    mapping: &FluidBlockStateMap,
    dry_state: &BlockStateKey,
) -> Result<(), String> {
    mapping.validate()?;
    if &mapping.dry_state != dry_state {
        return Err(format!(
            "fluid mapping dry state {:?} differs from its registered replaceable state {:?}",
            mapping.dry_state, dry_state
        ));
    }
    match profiles.get(&mapping.dry_state) {
        Some(FluidCellSurface::Replaceable { fluids }) if fluids.contains(mapping) => {}
        _ => {
            return Err(format!(
                "fluid mapping dry state {:?} lacks the exact replaceable profile",
                mapping.dry_state
            ));
        }
    }
    for state in &mapping.states {
        if profiles.get(&state.state)
            != Some(&FluidCellSurface::Fluid { mapping: mapping.clone() })
        {
            return Err(format!(
                "fluid mapping state {:?} lacks its exact reversible fluid profile",
                state.state
            ));
        }
    }
    Ok(())
}

/// Prepared, immutable output of one planner pass. It can only be published against the exact
/// owner/ledger cursors from which it was captured.
#[derive(Clone, Debug)]
pub struct PreparedFluidRuntimeStep {
    plan: FluidStepPlan,
    writes: Vec<VoxelFluidCellWrite>,
    input_cursor: FluidDonorCursor,
    next_active_donor_positions: Vec<BlockPosition>,
    _captured_epoch: std::sync::Arc<VoxelWorldEpoch>,
}

impl PreparedFluidRuntimeStep {
    pub fn plan(&self) -> &FluidStepPlan {
        &self.plan
    }

    pub fn writes(&self) -> &[VoxelFluidCellWrite] {
        &self.writes
    }

    pub fn next_active_donor_positions(&self) -> &[BlockPosition] {
        &self.next_active_donor_positions
    }
}

/// Result of a no-op or successfully committed fixed step.
///
/// `next_active_donor_positions` is the complete sorted frontier for the following tick: it
/// preserves unprocessed donors and merges processed donors that remain fluid with receiver wake
/// candidates. None of these cells is reprocessed in the current tick.
#[derive(Debug)]
pub struct FluidRuntimeStepReceipt {
    pub tick: u64,
    pub accounting: FluidStepAccounting,
    pub processed_donor_positions: Vec<BlockPosition>,
    pub next_donor_cursor: FluidDonorCursor,
    pub next_active_donor_positions: Vec<BlockPosition>,
    pub owner_commit: Option<VoxelFluidCommitReceipt>,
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

fn owner_chunk_is_available(epoch: &VoxelWorldEpoch, position: BlockPosition) -> bool {
    let address = block_chunk_address(position.x, position.z);
    epoch.is_chunk_loaded([address.chunk_x, address.chunk_z])
}

fn capture_cell(
    epoch: &VoxelWorldEpoch,
    record: Option<&VoxelFluidRecord>,
    profiles: &FluidRuntimeProfileSet,
    position: BlockPosition,
) -> Result<Option<FluidCellSnapshot>, String> {
    if !owner_chunk_is_available(epoch, position) {
        return Ok(None);
    }
    let Some(block_state) = epoch
        .region()
        .get_block_state(position)
        .map_err(|error| format!("could not sample fluid neighborhood at {position:?}: {error}"))?
    else {
        // Outside the owner's vertical dimension is an unavailable boundary, not implicit air.
        return Ok(None);
    };
    let block_state = epoch
        .registry()
        .canonicalize(&block_state)
        .map_err(|error| format!("owner block state at {position:?} is not canonical: {error}"))?;
    let surface = profiles.get(&block_state).ok_or_else(|| {
        format!(
            "loaded neighborhood state {block_state:?} at {position:?} is absent from the explicit fluid profile set"
        )
    })?.clone();
    let fluid = match record {
        Some(record) => {
            record.validate()?;
            if record.block_state != block_state {
                return Err(format!(
                    "fluid sidecar record at {position:?} is pinned to {:?}, but the immutable owner epoch contains {:?}",
                    record.block_state, block_state
                ));
            }
            Some(SettledFluidCell {
                kind: record.value.kind,
                level: record.value.level,
                source: record.value.source,
            })
        }
        None => None,
    };
    let sample = FluidCellSnapshot {
        position,
        block_state,
        fluid,
        surface,
    };
    super::block_fluid::validate_fluid_cell_snapshot(&sample)?;
    Ok(Some(sample))
}

fn snapshot_positions(donors: &[BlockPosition]) -> BTreeSet<PositionKey> {
    let mut positions = BTreeSet::new();
    for donor in donors {
        positions.insert(position_key(*donor));
        if let Some(y) = donor.y.checked_sub(1) {
            positions.insert((donor.x, y, donor.z));
        }
        for (dx, dz) in [(-1_i64, 0_i64), (1, 0), (0, -1), (0, 1)] {
            if let (Some(x), Some(z)) = (donor.x.checked_add(dx), donor.z.checked_add(dz)) {
                positions.insert((x, donor.y, z));
            }
        }
    }
    positions
}

fn sidecar_snapshot(
    ledger: &VoxelFluidLedger,
    world_id: &str,
    positions: &BTreeSet<PositionKey>,
) -> Result<BTreeMap<PositionKey, VoxelFluidRecord>, String> {
    let mut records = BTreeMap::new();
    for key in positions {
        let position = position_from_key(*key);
        if let Some(record) = ledger.get(world_id, position) {
            record.validate()?;
            records.insert(*key, record.clone());
        }
    }
    Ok(records)
}

fn select_donor_window(
    frontier: &[BlockPosition],
    cursor: FluidDonorCursor,
    max_donors: usize,
) -> Result<Vec<BlockPosition>, String> {
    if frontier.len() > MAX_FLUID_CELLS_PER_STEP {
        return Err(format!(
            "active fluid donor frontier has {} entries; limit is {MAX_FLUID_CELLS_PER_STEP}",
            frontier.len()
        ));
    }
    let mut ordered = BTreeSet::new();
    for position in frontier {
        if !ordered.insert(position_key(*position)) {
            return Err(format!("active fluid donor frontier repeats {position:?}"));
        }
    }
    let donors = ordered.into_iter().collect::<Vec<_>>();
    let start = cursor.last_processed_position.map_or(0, |last| {
        let key = (last.x, last.y, last.z);
        donors.partition_point(|candidate| *candidate <= key)
    });
    let count = max_donors.min(donors.len());
    if count == 0 {
        return Ok(Vec::new());
    }
    Ok((0..count)
        .map(|offset| position_from_key(donors[(start + offset) % donors.len()]))
        .collect())
}

fn build_owner_writes(
    snapshot: &FluidWorldSnapshot,
    records: &BTreeMap<PositionKey, VoxelFluidRecord>,
    profiles: &FluidRuntimeProfileSet,
    plan: &FluidStepPlan,
) -> Result<(Vec<VoxelFluidCellWrite>, Vec<BlockPosition>), String> {
    let samples = snapshot
        .cells
        .iter()
        .map(|sample| (position_key(sample.position), sample))
        .collect::<BTreeMap<_, _>>();
    let block_writes = plan
        .block_state_writes
        .iter()
        .map(|write| (position_key(write.position), write))
        .collect::<BTreeMap<_, _>>();
    let fluid_writes = plan
        .fluid_cell_writes
        .iter()
        .map(|write| (position_key(write.position), write))
        .collect::<BTreeMap<_, _>>();
    let mut positions = BTreeSet::new();
    positions.extend(block_writes.keys().copied());
    positions.extend(fluid_writes.keys().copied());

    let mut writes = Vec::with_capacity(positions.len());
    for key in positions {
        let sample = samples
            .get(&key)
            .ok_or_else(|| format!("fluid plan write {:?} is outside its captured snapshot", position_from_key(key)))?;
        let position = sample.position;
        let block_write = block_writes.get(&key).copied();
        let fluid_write = fluid_writes.get(&key).copied();
        let expected_block_state = block_write
            .map(|write| write.expected_state.clone())
            .unwrap_or_else(|| sample.block_state.clone());
        let next_block_state = block_write
            .map(|write| write.next_state.clone())
            .unwrap_or_else(|| sample.block_state.clone());
        if expected_block_state != sample.block_state {
            return Err(format!(
                "fluid plan expected block state at {position:?} differs from its immutable sample"
            ));
        }

        let expected_fluid = records.get(&key).cloned();
        let expected_value = expected_fluid.as_ref().map(|record| SettledFluidCell {
            kind: record.value.kind,
            level: record.value.level,
            source: record.value.source,
        });
        let next_value = match fluid_write {
            Some(write) => {
                if write.expected != expected_value {
                    return Err(format!(
                        "fluid plan expected sidecar value at {position:?} differs from its immutable snapshot"
                    ));
                }
                write.next
            }
            None => expected_value,
        };

        let next_fluid = next_value.map(|value| {
            VoxelFluidRecord {
                block_state: next_block_state.clone(),
                value: crate::voxel::VoxelFluidValue {
                    kind: value.kind,
                    level: value.level,
                    source: value.source,
                },
            }
        });
        let next_surface = profiles.get(&next_block_state).ok_or_else(|| {
            format!(
                "next canonical state {next_block_state:?} at {position:?} is absent from the explicit fluid profile set"
            )
        })?.clone();
        let next_sample = FluidCellSnapshot {
            position,
            block_state: next_block_state.clone(),
            fluid: next_value,
            surface: next_surface,
        };
        super::block_fluid::validate_fluid_cell_snapshot(&next_sample)?;
        writes.push(VoxelFluidCellWrite {
            position,
            expected_block_state,
            next_block_state,
            expected_fluid,
            next_fluid,
        });
    }

    let write_by_position = writes
        .iter()
        .map(|write| (position_key(write.position), write))
        .collect::<BTreeMap<_, _>>();
    let mut next_active = BTreeSet::new();
    for position in &plan.processed_donor_positions {
        let key = position_key(*position);
        let value = write_by_position
            .get(&key)
            .map(|write| write.next_fluid.is_some())
            .unwrap_or_else(|| records.contains_key(&key));
        if value {
            next_active.insert(key);
        }
    }
    for write in &writes {
        if write.next_fluid.is_some() {
            next_active.insert(position_key(write.position));
        }
    }

    Ok((
        writes,
        next_active.into_iter().map(position_from_key).collect(),
    ))
}

/// Captures one immutable owner epoch and one same-world fluid-ledger snapshot, then runs the
/// deterministic planner. The active donor frontier is explicit and independent from the
/// receiver halo. The function never reads neighboring owner regions and never infers profiles.
pub fn prepare_same_owner_fluid_fixed_step(
    owner: &VoxelWorldOwner,
    edit_ledger: &VoxelEditLedger,
    fluid_ledger: &VoxelFluidLedger,
    profiles: &FluidRuntimeProfileSet,
    active_donor_frontier: &[BlockPosition],
    cursor: FluidDonorCursor,
    tick: u64,
    rules: FluidStepRules,
) -> Result<PreparedFluidRuntimeStep, String> {
    if profiles.is_empty() {
        return Err("settled-fluid runtime is dormant without a complete admitted profile set".to_owned());
    }
    if rules.max_processed_cells == 0 || rules.max_processed_cells > MAX_FLUID_DONORS_PER_STEP {
        return Err(format!(
            "fluid runtime donor budget must be in 1..={MAX_FLUID_DONORS_PER_STEP}"
        ));
    }

    let epoch = owner.read_epoch()?;
    let token = token_for_epoch(&epoch);
    if edit_ledger.revision_for_world(&token.world_id) != token.edit_ledger_revision {
        return Err(format!(
            "stale fluid runtime edit-ledger cursor: owner {}, ledger {}",
            token.edit_ledger_revision,
            edit_ledger.revision_for_world(&token.world_id)
        ));
    }
    if fluid_ledger.revision_for_world(&token.world_id) != token.fluid_ledger_revision {
        return Err(format!(
            "stale fluid runtime sidecar cursor: owner {}, ledger {}",
            token.fluid_ledger_revision,
            fluid_ledger.revision_for_world(&token.world_id)
        ));
    }
    let selected_donors = select_donor_window(
        active_donor_frontier,
        cursor,
        rules.max_processed_cells,
    )?;
    let sampled_positions = snapshot_positions(&selected_donors);
    if sampled_positions.len() > MAX_FLUID_CELLS_PER_STEP {
        return Err(format!(
            "fluid runtime neighborhood has {} samples; limit is {MAX_FLUID_CELLS_PER_STEP}",
            sampled_positions.len()
        ));
    }
    let records = sidecar_snapshot(fluid_ledger, &token.world_id, &sampled_positions)?;

    // Validate the complete caller frontier, not only this tick's bounded window. This keeps
    // stale, unloaded or cross-owner candidates from being silently carried to a later tick.
    for position in active_donor_frontier {
        if !owner_chunk_is_available(&epoch, *position) {
            return Err(format!(
                "active donor {position:?} is outside this owner or its source chunk is unavailable"
            ));
        }
        let record = fluid_ledger.get(&token.world_id, *position);
        let sample = capture_cell(&epoch, record, profiles, *position)?
            .ok_or_else(|| format!("active donor {position:?} is outside the loaded owner dimension"))?;
        if sample.fluid.is_none() {
            return Err(format!(
                "active donor {position:?} has no settled-fluid sidecar record"
            ));
        }
    }
    if fluid_ledger.revision_for_world(&token.world_id) != token.fluid_ledger_revision
        || edit_ledger.revision_for_world(&token.world_id) != token.edit_ledger_revision
    {
        return Err("fluid runtime sidecar or edit ledger changed while the immutable snapshot was captured".to_owned());
    }

    let mut cells = Vec::with_capacity(sampled_positions.len());
    for key in sampled_positions {
        if let Some(sample) = capture_cell(
            &epoch,
            records.get(&key),
            profiles,
            position_from_key(key),
        )? {
            cells.push(sample);
        }
    }
    let snapshot = FluidWorldSnapshot {
        token,
        tick,
        donor_positions: selected_donors,
        cells,
    };
    let plan = plan_block_fluid_step_with_cursor(&snapshot, rules, cursor)?;
    if plan.accounting.source_generated != 0 || plan.accounting.sink_consumed != 0 {
        return Err(
            "fixed-step fluid runtime disables source generation and sink consumption".to_owned(),
        );
    }
    if plan.accounting.initial_volume != plan.accounting.final_volume {
        return Err(format!(
            "fixed-step fluid runtime requires finite volume conservation: {} != {}",
            plan.accounting.initial_volume, plan.accounting.final_volume
        ));
    }
    let (writes, wake_positions) =
        build_owner_writes(&snapshot, &records, profiles, &plan)?;
    let selected_keys = plan
        .processed_donor_positions
        .iter()
        .map(|position| position_key(*position))
        .collect::<BTreeSet<_>>();
    let mut next_frontier = BTreeSet::new();
    for unprocessed in active_donor_frontier {
        if !selected_keys.contains(&position_key(*unprocessed)) {
            next_frontier.insert(position_key(*unprocessed));
        }
    }
    next_frontier.extend(
        wake_positions
            .into_iter()
            .map(position_key)
    );
    let next_active_donor_positions = next_frontier
        .into_iter()
        .map(position_from_key)
        .collect();

    Ok(PreparedFluidRuntimeStep {
        plan,
        writes,
        input_cursor: cursor,
        next_active_donor_positions,
        _captured_epoch: epoch,
    })
}

/// Validates a prepared step again immediately before publication. A no-op may advance fairness
/// only against fresh owner/ledger tokens; a changed plan delegates atomic publication to the
/// existing single-owner commit. A stale token or failed commit never advances the cursor.
pub fn commit_prepared_same_owner_fluid_fixed_step(
    owner: &VoxelWorldOwner,
    edit_ledger: &mut VoxelEditLedger,
    fluid_ledger: &mut VoxelFluidLedger,
    cursor: &mut FluidDonorCursor,
    prepared: PreparedFluidRuntimeStep,
) -> Result<FluidRuntimeStepReceipt, String> {
    if *cursor != prepared.input_cursor {
        return Err("stale fluid runtime donor cursor changed after planning".to_owned());
    }

    let owner_commit = if prepared.writes.is_empty() {
        // A no-op has no owner write transaction to perform the final freshness check. Hold the
        // owner read lock through cursor advancement so a concurrent epoch publication cannot
        // slip between validation and consuming this fairness window.
        owner.with_current_epoch(|epoch| {
            let current_token = token_for_epoch(epoch);
            prepared.plan.validate_current_epoch(&current_token)?;
            if edit_ledger.revision_for_world(&current_token.world_id)
                != current_token.edit_ledger_revision
            {
                return Err("fluid runtime edit ledger changed after planning".to_owned());
            }
            if fluid_ledger.revision_for_world(&current_token.world_id)
                != current_token.fluid_ledger_revision
            {
                return Err("fluid runtime sidecar changed after planning".to_owned());
            }
            *cursor = prepared.plan.next_donor_cursor;
            Ok(())
        })??;
        None
    } else {
        let current_epoch = owner.read_epoch()?;
        let current_token = token_for_epoch(&current_epoch);
        prepared.plan.validate_current_epoch(&current_token)?;
        if edit_ledger.revision_for_world(&current_token.world_id)
            != current_token.edit_ledger_revision
        {
            return Err("fluid runtime edit ledger changed after planning".to_owned());
        }
        if fluid_ledger.revision_for_world(&current_token.world_id)
            != current_token.fluid_ledger_revision
        {
            return Err("fluid runtime sidecar changed after planning".to_owned());
        }

        let receipt = owner.commit_fluid_step_with_ledgers(
            &current_token.world_id,
            current_token.world_revision,
            current_token.owner_epoch_sequence,
            current_token.shape_table_revision,
            current_token.event_feed_sequence,
            current_token.edit_ledger_revision,
            current_token.fluid_ledger_revision,
            &prepared.writes,
            edit_ledger,
            fluid_ledger,
        )?;
        *cursor = prepared.plan.next_donor_cursor;
        Some(receipt)
    };

    Ok(FluidRuntimeStepReceipt {
        tick: prepared.plan.tick,
        accounting: prepared.plan.accounting,
        processed_donor_positions: prepared.plan.processed_donor_positions,
        next_donor_cursor: prepared.plan.next_donor_cursor,
        next_active_donor_positions: prepared.next_active_donor_positions,
        owner_commit,
    })
}

/// Convenience wrapper for a caller's FixedUpdate system. It is intentionally not registered by
/// LiquidPlugin: without explicit profiles and a donor frontier, no settled-fluid simulation runs.
#[allow(clippy::too_many_arguments)]
pub fn run_same_owner_fluid_fixed_step(
    owner: &VoxelWorldOwner,
    edit_ledger: &mut VoxelEditLedger,
    fluid_ledger: &mut VoxelFluidLedger,
    profiles: &FluidRuntimeProfileSet,
    active_donor_frontier: &[BlockPosition],
    cursor: &mut FluidDonorCursor,
    tick: u64,
    rules: FluidStepRules,
) -> Result<FluidRuntimeStepReceipt, String> {
    let prepared = prepare_same_owner_fluid_fixed_step(
        owner,
        edit_ledger,
        fluid_ledger,
        profiles,
        active_donor_frontier,
        *cursor,
        tick,
        rules,
    )?;
    commit_prepared_same_owner_fluid_fixed_step(
        owner,
        edit_ledger,
        fluid_ledger,
        cursor,
        prepared,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_set_must_be_non_empty() {
        assert!(FluidRuntimeProfileSet::new([]).is_err());
    }
}
