use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use bevy::prelude::Resource;
use serde::{Deserialize, Serialize};

use crate::{
    liquid::{
        FluidDonorCursor, FluidOwnerEventWakeFrontier, FluidOwnerIdentity,
        FluidPersistentPosition, FluidWorldEpochToken, MAX_FLUID_CELLS_PER_STEP,
        MAX_FLUID_WAKE_CANDIDATES,
    },
    voxel::{
        BlockPosition, BlockStateKey, VoxelEditLedger, VoxelFluidLedger, VoxelFluidRecord,
        VoxelWorldEpoch, SOURCE_CHUNK_EDGE, SOURCE_CHUNKS_PER_TERRAIN_REGION,
        VOXEL_ITEM_CATALOGUE_TARGET_VERSION, VoxelInventory, VoxelItemRegistry,
    },
};

pub const CURRENT_WORLD_STATE_FORMAT_VERSION: u32 = 9;
pub const LEGACY_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION: u32 = 1;
pub const CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION: u32 = 2;
pub const CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION: u32 = 2;
pub const CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION: u32 = 1;
pub const LEGACY_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION: u32 = 0;
pub const CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION: u32 = 1;

fn default_fluid_runtime_checkpoint_schema_version() -> u32 {
    LEGACY_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION
}

fn default_voxel_edit_overlay_schema_version() -> u32 {
    LEGACY_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
}

fn default_voxel_inventory_schema_version() -> u32 {
    CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION
}

fn default_voxel_fluid_ledger_schema_version() -> u32 {
    CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION
}

#[derive(Resource, Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorldStateFile {
    pub format_version: u32,
    pub world_id: String,
    /// Absolute double-precision origin corresponding to local f32 coordinates in this save.
    #[serde(default)]
    pub origin_m: [f64; 3],
    /// Horizontal terrain-cell size used by persisted block/excavation coordinates.
    #[serde(default = "legacy_grid_cell_size_m")]
    pub grid_cell_size_m: f64,
    pub bodies: BTreeMap<String, PersistedBodyState>,
    #[serde(default)]
    pub fractured: BTreeSet<String>,
    #[serde(default)]
    pub broken_bonds: BTreeSet<String>,
    #[serde(default)]
    pub damaged_bonds: BTreeMap<String, f32>,
    #[serde(default)]
    pub fragments: BTreeMap<String, PersistedFragmentState>,
    /// Grid-addressed terrain placements. Older save versions deserialize this as empty.
    #[serde(default)]
    pub block_cells: Vec<PersistedBlockCell>,
    /// Excavation depth below the generated terrain surface for each absolute grid column.
    /// Older saves have no excavations and deserialize this as empty.
    #[serde(default)]
    pub block_excavations: Vec<PersistedTerrainExcavation>,
    /// Material returned by player removals and available for later placement.
    #[serde(default)]
    pub block_inventory: BTreeMap<String, f64>,
    /// Schema for the canonical player-authored XYZ edit overlay. This is versioned
    /// independently from the enclosing world-state format so the edit payload can evolve
    /// without reinterpreting the legacy parcel, inventory or excavation ledgers.
    #[serde(default = "default_voxel_edit_overlay_schema_version")]
    pub voxel_edit_overlay_schema_version: u32,
    /// Canonical player-authored block states at absolute integer XYZ positions. This is
    /// intentionally separate from legacy XZ material parcels and terrain excavations.
    /// Missing fields in format-1–7 saves deserialize as an empty overlay.
    #[serde(default)]
    pub voxel_edits: Vec<PersistedVoxelBlockEdit>,
    /// Monotonic per-world edit cursor. It may exceed the number of unique saved positions
    /// because repeated edits replace a position's latest value without erasing history.
    #[serde(default)]
    pub voxel_edit_ledger_revision: u64,
    /// Independent schema for player-owned item stacks; never aliases the legacy XZ mass ledger.
    #[serde(default = "default_voxel_inventory_schema_version")]
    pub voxel_inventory_schema_version: u32,
    /// Canonical namespaced player inventory. Absent in earlier saves and therefore empty.
    #[serde(default)]
    pub voxel_inventory: VoxelInventory,
    /// Independent schema for settled voxel-fluid sidecar records.
    #[serde(default = "default_voxel_fluid_ledger_schema_version")]
    pub voxel_fluid_ledger_schema_version: u32,
    /// Monotonic world-level sidecar cursor; may exceed the live record count after removals.
    #[serde(default)]
    pub voxel_fluid_ledger_revision: u64,
    /// Absolute XYZ records pinned to canonical block states, independent of streaming residency.
    #[serde(default)]
    pub settled_fluids: Vec<PersistedVoxelFluidCell>,
    /// Independently versioned owner-local fixed-step scheduling checkpoint contract.
    /// Missing legacy fields migrate to schema v1 with no initialized frontier or fabricated donors.
    #[serde(default = "default_fluid_runtime_checkpoint_schema_version")]
    pub fluid_runtime_checkpoint_schema_version: u32,
    #[serde(default)]
    pub fluid_runtime_checkpoints: Vec<PersistedFluidRuntimeCheckpoint>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedBlockCell {
    pub coordinate_xz: [i64; 2],
    pub block_id: String,
    pub mass_units: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedTerrainExcavation {
    pub coordinate_xz: [i64; 2],
    pub depth_m: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedVoxelBlockEdit {
    /// Absolute block coordinate [X, Y, Z], each measured in 1 m block cells.
    pub position: [i64; 3],
    /// Latest canonical semantic block state. Palette indices are never persisted.
    pub state: BlockStateKey,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedVoxelFluidCell {
    /// Absolute block coordinate [X, Y, Z]; Y is range-checked against the runtime i32 domain.
    pub position: [i64; 3],
    pub record: VoxelFluidRecord,
}

/// One owner-local settled-fluid scheduling checkpoint. The sidecar remains separately
/// persisted in WorldStateFile::settled_fluids; this DTO stores only the event queue,
/// explicit active-donor frontier, fairness cursor and monotonic fixed tick.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedFluidRuntimeCheckpoint {
    pub owner_identity: FluidOwnerIdentity,
    pub dimension_min_y: i32,
    pub dimension_max_y_exclusive: i32,
    pub token: FluidWorldEpochToken,
    pub tick: u64,
    pub donor_cursor: FluidDonorCursor,
    /// None is not initialized; Some(empty) is initialized and currently idle.
    pub active_donor_frontier: Option<Vec<FluidPersistentPosition>>,
    pub owner_event_wake_frontier: FluidOwnerEventWakeFrontier,
}

impl PersistedFluidRuntimeCheckpoint {
    fn owner_bounds(&self) -> Result<(i64, i64, i64, i64), String> {
        self.owner_identity.validate()?;
        if self.dimension_min_y >= self.dimension_max_y_exclusive {
            return Err("fluid runtime checkpoint has empty vertical dimension bounds".to_owned());
        }
        let region_chunks = i64::try_from(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .map_err(|_| "terrain source-region width does not fit i64".to_owned())?;
        let width = region_chunks
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "fluid runtime owner width overflowed".to_owned())?;
        let min_x = self.owner_identity.source_chunk_origin[0]
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "fluid runtime owner minimum X coordinate overflowed".to_owned())?;
        let min_z = self.owner_identity.source_chunk_origin[1]
            .checked_mul(SOURCE_CHUNK_EDGE)
            .ok_or_else(|| "fluid runtime owner minimum Z coordinate overflowed".to_owned())?;
        let max_x = min_x.checked_add(width)
            .ok_or_else(|| "fluid runtime owner maximum X coordinate overflowed".to_owned())?;
        let max_z = min_z.checked_add(width)
            .ok_or_else(|| "fluid runtime owner maximum Z coordinate overflowed".to_owned())?;
        Ok((min_x, max_x, min_z, max_z))
    }

    fn validate_position(
        &self,
        position: FluidPersistentPosition,
        require_dimension: bool,
        label: &str,
    ) -> Result<(), String> {
        let (min_x, max_x, min_z, max_z) = self.owner_bounds()?;
        if position.x < min_x || position.x >= max_x
            || position.z < min_z || position.z >= max_z
        {
            return Err(format!(
                "{label} position {:?} is outside stable owner region {:?}",
                BlockPosition::from(position),
                self.owner_identity.source_chunk_origin
            ));
        }
        if require_dimension
            && (position.y < self.dimension_min_y || position.y >= self.dimension_max_y_exclusive)
        {
            return Err(format!(
                "{label} position {:?} is outside vertical dimension [{}, {})",
                BlockPosition::from(position),
                self.dimension_min_y,
                self.dimension_max_y_exclusive
            ));
        }
        Ok(())
    }

    pub fn validate_structure(
        &self,
        world_id: &str,
        settled_positions: &BTreeSet<[i64; 3]>,
    ) -> Result<(), String> {
        self.owner_identity.validate()?;
        if self.owner_identity.world_id != world_id
            || self.token.world_id != self.owner_identity.world_id
        {
            return Err("fluid runtime checkpoint world or stable owner identity does not match its save".to_owned());
        }
        if self.dimension_min_y >= self.dimension_max_y_exclusive {
            return Err("fluid runtime checkpoint has empty vertical dimension bounds".to_owned());
        }
        if self.token.owner_epoch_sequence < self.owner_event_wake_frontier.event_cursor
            || self.owner_event_wake_frontier.pending_event_sequence
                .is_some_and(|sequence| sequence > self.token.owner_epoch_sequence)
        {
            return Err("fluid runtime checkpoint wake cursor is newer than its captured owner epoch".to_owned());
        }
        if self.owner_event_wake_frontier.owner_identity != self.owner_identity {
            return Err("fluid runtime checkpoint wake queue belongs to a different stable owner identity".to_owned());
        }
        self.owner_event_wake_frontier.validate_structure()?;
        if self.owner_event_wake_frontier.schema_version != crate::liquid::FLUID_OWNER_WAKE_SCHEMA_VERSION {
            return Err("fluid runtime checkpoint contains an unsupported owner-event wake schema".to_owned());
        }
        self.owner_bounds()?;

        if self.active_donor_frontier.is_none()
            && (self.tick != 0 || self.donor_cursor.last_processed_position.is_some())
        {
            return Err("uninitialized fluid donor frontier cannot carry a non-zero tick or fair cursor".to_owned());
        }
        if let Some(frontier) = &self.active_donor_frontier {
            if frontier.len() > MAX_FLUID_CELLS_PER_STEP {
                return Err(format!(
                    "fluid runtime active-donor frontier has {} positions; limit is {MAX_FLUID_CELLS_PER_STEP}",
                    frontier.len()
                ));
            }
            let mut previous = None;
            for position in frontier {
                self.validate_position(*position, true, "active donor")?;
                let key = (position.x, position.y, position.z);
                if previous.is_some_and(|prior| prior >= key) {
                    return Err("fluid runtime active-donor frontier must be unique and sorted by absolute XYZ".to_owned());
                }
                previous = Some(key);
                if !settled_positions.contains(&[position.x, i64::from(position.y), position.z]) {
                    return Err(format!(
                        "active fluid donor {:?} is missing from the persisted settled-fluid sidecar",
                        BlockPosition::from(*position)
                    ));
                }
            }
        }
        if let Some(position) = self.donor_cursor.last_processed_position {
            self.validate_position(position, true, "fair cursor")?;
        }

        if self.owner_event_wake_frontier.pending_wakes.len() > MAX_FLUID_WAKE_CANDIDATES {
            return Err("fluid runtime owner-event wake frontier exceeds its candidate capacity".to_owned());
        }
        for candidate in &self.owner_event_wake_frontier.pending_wakes {
            // C112's donor-above stencil may reach one cell above the dimension's upper edge.
            // Keep that bounded i32 wake candidate; promotion resolves it without assuming Air.
            self.validate_position(candidate.position, false, "owner-event wake")?;
        }
        Ok(())
    }

    pub fn validate_for_epoch(&self, epoch: &VoxelWorldEpoch) -> Result<(), String> {
        let identity = FluidOwnerIdentity::from_epoch(epoch)?;
        if identity != self.owner_identity {
            return Err("fluid runtime checkpoint belongs to a different stable owner identity".to_owned());
        }
        if self.dimension_min_y != epoch.region().dimension_bounds.min_y
            || self.dimension_max_y_exclusive != epoch.region().dimension_bounds.max_y_exclusive
        {
            return Err("fluid runtime checkpoint dimension bounds differ from the current stable owner".to_owned());
        }
        if self.token.world_id != epoch.world_id()
            || epoch.world_revision() < self.token.world_revision
            || epoch.owner_epoch_sequence() < self.token.owner_epoch_sequence
            || epoch.shape_table_revision() < self.token.shape_table_revision
            || epoch.event_feed_sequence() < self.token.event_feed_sequence
            || epoch.edit_ledger_revision() < self.token.edit_ledger_revision
            || epoch.fluid_ledger_revision() < self.token.fluid_ledger_revision
        {
            return Err("fluid runtime checkpoint belongs to a regressed voxel owner epoch or ledger revision; explicit validated initialization is required".to_owned());
        }
        self.owner_event_wake_frontier.validate_for_epoch(epoch)?;
        // The checkpoint's event cursor must still be representable by this exact owner's
        // bounded history. This rejects a stable-identity match after streaming reconstruction
        // when the previous event range is no longer available.
        epoch.events_after(self.owner_event_wake_frontier.event_cursor)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedBodyState {
    pub translation_m: [f32; 3],
    pub rotation_xyzw: [f32; 4],
    pub linear_velocity_m_s: [f32; 3],
    pub angular_velocity_rad_s: [f32; 3],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedFragmentState {
    #[serde(default)]
    pub chunk_id: Option<String>,
    pub definition_id: String,
    pub half_extents_m: [f32; 3],
    pub translation_m: [f32; 3],
    pub rotation_xyzw: [f32; 4],
    pub linear_velocity_m_s: [f32; 3],
    pub angular_velocity_rad_s: [f32; 3],
}

fn legacy_grid_cell_size_m() -> f64 {
    0.25
}

impl Default for WorldStateFile {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl WorldStateFile {
    pub fn new(world_id: String) -> Self {
        Self {
            format_version: CURRENT_WORLD_STATE_FORMAT_VERSION,
            world_id,
            origin_m: [0.0; 3],
            grid_cell_size_m: 1.0,
            bodies: BTreeMap::new(),
            fractured: BTreeSet::new(),
            broken_bonds: BTreeSet::new(),
            damaged_bonds: BTreeMap::new(),
            fragments: BTreeMap::new(),
            block_cells: Vec::new(),
            block_excavations: Vec::new(),
            block_inventory: BTreeMap::new(),
            voxel_edit_overlay_schema_version: CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION,
            voxel_edits: Vec::new(),
            voxel_edit_ledger_revision: 0,
            voxel_inventory_schema_version: CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION,
            voxel_inventory: VoxelInventory::default(),
            voxel_fluid_ledger_schema_version: CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION,
            voxel_fluid_ledger_revision: 0,
            settled_fluids: Vec::new(),
            fluid_runtime_checkpoint_schema_version: CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION,
            fluid_runtime_checkpoints: Vec::new(),
        }
    }

    /// Restores this world's canonical player edit overlay and its exact monotonic revision.
    pub fn restore_voxel_edit_ledger(
        &self,
        ledger: &mut VoxelEditLedger,
    ) -> std::result::Result<(), String> {
        ledger.restore_world_with_revision_if_absent(
            &self.world_id,
            self.voxel_edit_ledger_revision,
            self.voxel_edits
                .iter()
                .map(|edit| (edit.position, edit.state.clone())),
        )
    }

    /// Restores this world's persisted settled-fluid sidecar into the world-scoped runtime ledger.
    /// Terrain must apply canonical block edits and validate state pins before fluid commits.
    pub fn restore_voxel_fluid_ledger(&self, ledger: &mut VoxelFluidLedger) -> std::result::Result<(), String> {
        let mut entries = Vec::with_capacity(self.settled_fluids.len());
        for cell in &self.settled_fluids {
            entries.push((
                BlockPosition {
                    x: cell.position[0],
                    y: i32::try_from(cell.position[1]).map_err(|_| {
                        format!("persisted voxel fluid Y coordinate {} is outside the runtime i32 range", cell.position[1])
                    })?,
                    z: cell.position[2],
                },
                cell.record.clone(),
            ));
        }
        ledger.restore_world_if_absent(&self.world_id, self.voxel_fluid_ledger_revision, entries)
    }

    #[cfg(test)]
    pub fn load_or_default(path: &Path, expected_world_id: &str) -> Result<Self> {
        Self::load_or_default_with_grid(path, expected_world_id, 1.0)
    }

    pub fn load_or_default_with_grid(
        path: &Path,
        expected_world_id: &str,
        target_grid_cell_size_m: f64,
    ) -> Result<Self> {
        let previous_path = previous_path(path);
        let backup_path = backup_path(path);
        let primary_result = load_valid_state(path, expected_world_id);
        let recover = || load_recovery_state([&previous_path, &backup_path], expected_world_id);

        let mut state = match primary_result {
            Ok(Some(state)) => state,
            Ok(None) => match recover()? {
                Some((state, recovered_from)) => {
                    eprintln!(
                        "Warning: recovered world '{}' from save recovery file '{}'",
                        expected_world_id,
                        recovered_from.display()
                    );
                    state
                }
                None => {
                    let mut state = Self::new(expected_world_id.to_owned());
                    state.grid_cell_size_m = target_grid_cell_size_m;
                    state
                }
            },
            Err(primary_error) => match recover() {
                Ok(Some((state, recovered_from))) => {
                    eprintln!(
                        "Warning: primary save '{}' is invalid; recovered world '{}' from '{}'. The primary file was preserved.",
                        path.display(),
                        expected_world_id,
                        recovered_from.display()
                    );
                    state
                }
                Ok(None) => return Err(primary_error),
                Err(recovery_error) => {
                    return Err(anyhow!(
                        "primary save '{}' is invalid ({primary_error:#}); recovery files are also invalid ({recovery_error:#})",
                        path.display()
                    ));
                }
            },
        };

        let previous_grid_cell_size_m = state.grid_cell_size_m;
        state.migrate_grid_cell_size(target_grid_cell_size_m)?;
        if (previous_grid_cell_size_m - target_grid_cell_size_m).abs() > 1.0e-9 {
            eprintln!(
                "Migrated world '{}' terrain-grid data from {:.6} m to {:.6} m cells. The migration is in memory; save the world to persist it.",
                expected_world_id, previous_grid_cell_size_m, target_grid_cell_size_m
            );
        }
        Ok(state)
    }

    fn migrate_grid_cell_size(&mut self, target_cell_size_m: f64) -> Result<()> {
        ensure!(
            target_cell_size_m.is_finite() && target_cell_size_m > 0.0,
            "target terrain grid cell size must be positive and finite"
        );
        ensure!(
            self.grid_cell_size_m.is_finite() && self.grid_cell_size_m > 0.0,
            "save contains an invalid terrain grid cell size"
        );

        let source_cell_size_m = self.grid_cell_size_m;
        if (source_cell_size_m - target_cell_size_m).abs() <= 1.0e-9 {
            self.grid_cell_size_m = target_cell_size_m;
            self.format_version = CURRENT_WORLD_STATE_FORMAT_VERSION;
            return Ok(());
        }

        let ratio = target_cell_size_m / source_cell_size_m;
        let rounded_ratio = ratio.round();
        ensure!(
            ratio >= 1.0
                && rounded_ratio <= i64::MAX as f64
                && (ratio - rounded_ratio).abs() <= 1.0e-9,
            "cannot losslessly coarsen saved terrain grid from {source_cell_size_m} m to {target_cell_size_m} m: the target must be an integer multiple"
        );
        let scale = rounded_ratio as i64;
        let area = scale
            .checked_mul(scale)
            .ok_or_else(|| anyhow!("terrain grid migration area overflow"))?;

        // A new cell represents area old cells. Summing their material masses preserves
        // areal density once block mass_per_placement is scaled by the same area factor.
        let mut old_columns: BTreeMap<(i64, i64), Vec<PersistedBlockCell>> = BTreeMap::new();
        for parcel in self.block_cells.drain(..) {
            old_columns
                .entry((parcel.coordinate_xz[0], parcel.coordinate_xz[1]))
                .or_default()
                .push(parcel);
        }

        let mut masses_by_column: BTreeMap<(i64, i64), BTreeMap<String, f64>> = BTreeMap::new();
        let mut top_votes_by_column: BTreeMap<(i64, i64), BTreeMap<String, u64>> = BTreeMap::new();
        for ((old_x, old_z), parcels) in old_columns {
            let coordinate = (old_x.div_euclid(scale), old_z.div_euclid(scale));
            if let Some(top) = parcels.last() {
                let votes = top_votes_by_column.entry(coordinate).or_default();
                let count = votes.entry(top.block_id.clone()).or_default();
                *count = count.saturating_add(1);
            }
            let masses = masses_by_column.entry(coordinate).or_default();
            for parcel in parcels {
                let total_mass = masses.entry(parcel.block_id).or_default();
                *total_mass += parcel.mass_units;
                ensure!(
                    total_mass.is_finite(),
                    "terrain grid migration overflowed material mass at {coordinate:?}"
                );
            }
        }

        let mut migrated_cells = Vec::new();
        for (coordinate, masses) in masses_by_column {
            let top_block_id = top_votes_by_column.get(&coordinate).and_then(|votes| {
                votes
                    .iter()
                    .max_by(|(left_id, left_count), (right_id, right_count)| {
                        left_count
                            .cmp(right_count)
                            .then_with(|| left_id.cmp(right_id))
                    })
                    .map(|(block_id, _)| block_id.clone())
            });

            for (block_id, mass_units) in &masses {
                if Some(block_id) != top_block_id.as_ref() {
                    migrated_cells.push(PersistedBlockCell {
                        coordinate_xz: [coordinate.0, coordinate.1],
                        block_id: block_id.clone(),
                        mass_units: *mass_units,
                    });
                }
            }
            if let Some(top_block_id) = top_block_id {
                if let Some(mass_units) = masses.get(&top_block_id) {
                    migrated_cells.push(PersistedBlockCell {
                        coordinate_xz: [coordinate.0, coordinate.1],
                        block_id: top_block_id,
                        mass_units: *mass_units,
                    });
                }
            }
        }
        self.block_cells = migrated_cells;

        // Excavation is an area-averaged heightfield displacement, not additive depth.
        let mut excavation_totals: BTreeMap<(i64, i64), f64> = BTreeMap::new();
        for excavation in self.block_excavations.drain(..) {
            let coordinate = (
                excavation.coordinate_xz[0].div_euclid(scale),
                excavation.coordinate_xz[1].div_euclid(scale),
            );
            let total_depth_m = excavation_totals.entry(coordinate).or_default();
            *total_depth_m += f64::from(excavation.depth_m);
            ensure!(
                total_depth_m.is_finite(),
                "terrain grid migration overflowed excavation depth at {coordinate:?}"
            );
        }
        self.block_excavations = excavation_totals
            .into_iter()
            .map(|((x, z), total_depth_m)| PersistedTerrainExcavation {
                coordinate_xz: [x, z],
                depth_m: (total_depth_m / area as f64) as f32,
            })
            .collect();

        self.grid_cell_size_m = target_cell_size_m;
        self.format_version = CURRENT_WORLD_STATE_FORMAT_VERSION;
        Ok(())
    }

    /// Validate the independently versioned scheduler checkpoint set before publication.
    /// Existing owner records cannot be silently dropped, rebound or moved backwards in time.
    pub fn validate_fluid_runtime_checkpoints(&self) -> Result<(), String> {
        if self.fluid_runtime_checkpoint_schema_version != CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION {
            return Err(format!(
                "unsupported fluid runtime checkpoint schema {}; expected {}",
                self.fluid_runtime_checkpoint_schema_version,
                CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION
            ));
        }
        let settled_positions = self.settled_fluids.iter()
            .map(|cell| cell.position)
            .collect::<BTreeSet<_>>();
        if settled_positions.len() != self.settled_fluids.len() {
            return Err("fluid runtime checkpoint validation found duplicate settled-fluid positions".to_owned());
        }
        let mut previous_key = None;
        for checkpoint in &self.fluid_runtime_checkpoints {
            let key = (
                checkpoint.owner_identity.world_id.clone(),
                checkpoint.owner_identity.terrain_coord,
                checkpoint.owner_identity.source_chunk_origin,
            );
            if previous_key.is_some_and(|prior| prior >= key) {
                return Err("fluid runtime checkpoints must be unique and sorted by full stable world/terrain/source-origin identity".to_owned());
            }
            previous_key = Some(key);
            checkpoint.validate_structure(&self.world_id, &settled_positions)?;
        }
        Ok(())
    }

    /// Require every previously published owner checkpoint to remain present, identity-stable
    /// and monotonic. This protects streamed-out owners and prevents stale save snapshots from
    /// overwriting a newer runtime frontier.
    pub fn validate_fluid_runtime_checkpoint_updates_from(
        &self,
        previous: &WorldStateFile,
    ) -> Result<(), String> {
        self.validate_fluid_runtime_checkpoints()?;
        previous.validate_fluid_runtime_checkpoints()?;
        for old in &previous.fluid_runtime_checkpoints {
            let key = (
                &old.owner_identity.world_id,
                old.owner_identity.terrain_coord,
                old.owner_identity.source_chunk_origin,
            );
            let Some(next) = self.fluid_runtime_checkpoints.iter().find(|candidate| {
                candidate.owner_identity.world_id == *key.0
                    && candidate.owner_identity.terrain_coord == key.1
                    && candidate.owner_identity.source_chunk_origin == key.2
            }) else {
                return Err(format!(
                    "fluid runtime checkpoint for owner {:?} was dropped from the replacement save",
                    old.owner_identity
                ));
            };
            if next.owner_identity != old.owner_identity
                || next.dimension_min_y != old.dimension_min_y
                || next.dimension_max_y_exclusive != old.dimension_max_y_exclusive
            {
                return Err("fluid runtime checkpoint stable owner identity or dimension changed; explicit validated initialization is required".to_owned());
            }
            let old_token = &old.token;
            let next_token = &next.token;
            if next_token.world_revision < old_token.world_revision
                || next_token.owner_epoch_sequence < old_token.owner_epoch_sequence
                || next_token.shape_table_revision < old_token.shape_table_revision
                || next_token.event_feed_sequence < old_token.event_feed_sequence
                || next_token.edit_ledger_revision < old_token.edit_ledger_revision
                || next_token.fluid_ledger_revision < old_token.fluid_ledger_revision
                || next.tick < old.tick
                || next.owner_event_wake_frontier.event_cursor
                    < old.owner_event_wake_frontier.event_cursor
                || (old.active_donor_frontier.is_some()
                    && next.active_donor_frontier.is_none())
            {
                return Err("fluid runtime checkpoint owner epoch, ledger revision, event cursor, initialized frontier or fixed tick regressed".to_owned());
            }
        }
        Ok(())
    }

    pub fn write_atomic(&self, path: &Path) -> Result<()> {
        self.validate_fluid_runtime_checkpoints().map_err(anyhow::Error::msg)?;
        let contents = serde_json::to_vec_pretty(self)?;
        atomic_replace(path, &contents, &self.world_id)
    }
}

fn load_valid_state(path: &Path, expected_world_id: &str) -> Result<Option<WorldStateFile>> {
    if !path.is_file() {
        return Ok(None);
    }

    let contents = fs::read_to_string(path)
        .with_context(|| format!("could not read save file '{}'", path.display()))?;
    let mut state: WorldStateFile = serde_json::from_str(&contents)
        .with_context(|| format!("invalid save file '{}'", path.display()))?;

    ensure!(
        (1..=CURRENT_WORLD_STATE_FORMAT_VERSION).contains(&state.format_version),
        "unsupported save format version {} in '{}'",
        state.format_version,
        path.display()
    );
    ensure!(
        (LEGACY_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION..=CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION)
            .contains(&state.voxel_edit_overlay_schema_version),
        "unsupported voxel edit overlay schema version {} in '{}' (supported: {}..={})",
        state.voxel_edit_overlay_schema_version,
        path.display(),
        LEGACY_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION,
        CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
    );
    // Schema v1 stored only one final state per position. It cannot recover how many times
    // a position was overwritten, so migrate conservatively using the record count as a floor.
    if state.voxel_edit_overlay_schema_version == LEGACY_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION {
        let minimum_revision = u64::try_from(state.voxel_edits.len())
            .context("saved voxel edit count exceeds the revision cursor range")?;
        state.voxel_edit_ledger_revision =
            state.voxel_edit_ledger_revision.max(minimum_revision);
        state.voxel_edit_overlay_schema_version = CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION;
    }
    let minimum_edit_revision = u64::try_from(state.voxel_edits.len())
        .context("saved voxel edit count exceeds the revision cursor range")?;
    ensure!(
        state.voxel_edit_ledger_revision >= minimum_edit_revision,
        "voxel edit ledger revision {} is below its {} saved records",
        state.voxel_edit_ledger_revision,
        minimum_edit_revision
    );
    ensure!(
        matches!(
            state.voxel_inventory_schema_version,
            1..=CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION
        ),
        "unsupported voxel inventory schema version {} in '{}' (supported: 1..={})",
        state.voxel_inventory_schema_version,
        path.display(),
        CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION
    );
    ensure!(
        state.voxel_fluid_ledger_schema_version == CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION,
        "unsupported voxel fluid ledger schema version {} in '{}' (supported: {})",
        state.voxel_fluid_ledger_schema_version,
        path.display(),
        CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION
    );
    if state.fluid_runtime_checkpoint_schema_version == LEGACY_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION {
        ensure!(
            state.fluid_runtime_checkpoints.is_empty(),
            "legacy fluid runtime checkpoint schema cannot contain runtime frontier records"
        );
        state.fluid_runtime_checkpoint_schema_version = CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION;
        // No donor frontier is synthesized during legacy migration.
    }
    ensure!(
        state.fluid_runtime_checkpoint_schema_version == CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION,
        "unsupported fluid runtime checkpoint schema version {} in '{}' (supported: {})",
        state.fluid_runtime_checkpoint_schema_version,
        path.display(),
        CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION
    );
    ensure!(
        state.voxel_fluid_ledger_revision >= state.settled_fluids.len() as u64,
        "voxel fluid ledger revision {} is below its {} live records",
        state.voxel_fluid_ledger_revision,
        state.settled_fluids.len()
    );
    let mut fluid_positions = BTreeSet::new();
    for (index, cell) in state.settled_fluids.iter().enumerate() {
        ensure!(
            i32::try_from(cell.position[1]).is_ok(),
            "save contains an out-of-range voxel fluid Y coordinate at record {index}"
        );
        ensure!(
            fluid_positions.insert(cell.position),
            "save contains duplicate voxel fluid coordinate {:?}",
            cell.position
        );
        cell.record.validate().map_err(|error| {
            anyhow!("save contains an invalid voxel fluid record at record {index}: {error}")
        })?;
    }

    ensure!(
        state.world_id == expected_world_id,
        "save belongs to world '{}', but the active world is '{}'",
        state.world_id,
        expected_world_id
    );
    let item_registry = VoxelItemRegistry::from_json(
        include_str!("../../data/voxel_item_catalogue.json"),
        VOXEL_ITEM_CATALOGUE_TARGET_VERSION,
    )
    .map_err(|error| anyhow!("embedded voxel item catalogue is invalid: {error}"))?;
    state
        .voxel_inventory
        .validate(&item_registry)
        .map_err(|error| {
            anyhow!(
                "voxel inventory in save '{}' is invalid against Minecraft {}: {error}",
                path.display(),
                VOXEL_ITEM_CATALOGUE_TARGET_VERSION
            )
        })?;

    ensure!(
        state.origin_m.iter().all(|value| value.is_finite()),
        "save contains a non-finite world origin"
    );
    ensure!(
        state.grid_cell_size_m.is_finite() && state.grid_cell_size_m > 0.0,
        "save contains an invalid terrain grid cell size"
    );

    for (id, body) in &mut state.bodies {
        ensure!(
            !id.trim().is_empty(),
            "save contains an empty persistent object id"
        );
        ensure!(
            body.translation_m
                .iter()
                .chain(body.rotation_xyzw.iter())
                .chain(body.linear_velocity_m_s.iter())
                .chain(body.angular_velocity_rad_s.iter())
                .all(|value| value.is_finite()),
            "save contains non-finite body state for '{id}'"
        );

        let norm_squared = body
            .rotation_xyzw
            .iter()
            .map(|component| component * component)
            .sum::<f32>();
        ensure!(
            norm_squared.is_finite() && norm_squared > 1.0e-12,
            "save contains a zero-length or invalid quaternion for '{id}'"
        );
        let inverse_norm = norm_squared.sqrt().recip();
        for component in &mut body.rotation_xyzw {
            *component *= inverse_norm;
        }
    }

    for id in &state.fractured {
        ensure!(
            !id.trim().is_empty(),
            "save contains an empty fractured object id"
        );
    }

    for id in &state.broken_bonds {
        ensure!(
            !id.trim().is_empty(),
            "save contains an empty broken bond id"
        );
    }

    for (id, damage) in &state.damaged_bonds {
        ensure!(
            !id.trim().is_empty(),
            "save contains an empty damaged bond id"
        );
        ensure!(
            damage.is_finite() && (0.0..1.0).contains(damage),
            "save contains invalid progressive damage for bond '{id}'"
        );
    }
    for (id, fragment) in &mut state.fragments {
        ensure!(!id.trim().is_empty(), "save contains an empty fragment id");
        ensure!(
            !fragment.definition_id.trim().is_empty(),
            "fragment '{id}' has an empty component definition id"
        );
        if let Some(chunk_id) = &fragment.chunk_id {
            ensure!(
                !chunk_id.trim().is_empty(),
                "fragment '{id}' has an empty owning chunk id"
            );
        }
        ensure!(
            fragment
                .half_extents_m
                .iter()
                .all(|value| value.is_finite() && *value > 0.0),
            "fragment '{id}' has invalid half extents"
        );
        ensure!(
            fragment
                .translation_m
                .iter()
                .chain(fragment.rotation_xyzw.iter())
                .chain(fragment.linear_velocity_m_s.iter())
                .chain(fragment.angular_velocity_rad_s.iter())
                .all(|value| value.is_finite()),
            "save contains non-finite fragment state for '{id}'"
        );

        let norm_squared = fragment
            .rotation_xyzw
            .iter()
            .map(|component| component * component)
            .sum::<f32>();
        ensure!(
            norm_squared.is_finite() && norm_squared > 1.0e-12,
            "save contains a zero-length or invalid fragment quaternion for '{id}'"
        );
        let inverse_norm = norm_squared.sqrt().recip();
        for component in &mut fragment.rotation_xyzw {
            *component *= inverse_norm;
        }
    }

    let mut excavation_coordinates = BTreeSet::new();
    for (index, excavation) in state.block_excavations.iter().enumerate() {
        ensure!(
            excavation.depth_m.is_finite()
                && excavation.depth_m > 0.0
                && excavation.depth_m <= 512.0,
            "save contains invalid terrain excavation depth at record {index}"
        );
        ensure!(
            excavation_coordinates.insert(excavation.coordinate_xz),
            "save contains duplicate terrain excavation coordinate {:?}",
            excavation.coordinate_xz
        );
    }

    for (block_id, mass_units) in &state.block_inventory {
        ensure!(
            !block_id.trim().is_empty(),
            "save contains an empty block id in the material inventory"
        );
        ensure!(
            mass_units.is_finite() && *mass_units > 0.0,
            "save contains invalid material inventory mass for '{block_id}'"
        );
    }

    for (index, block) in state.block_cells.iter().enumerate() {
        ensure!(
            !block.block_id.trim().is_empty(),
            "save contains an empty block id at terrain placement {index}"
        );
        ensure!(
            block.mass_units.is_finite() && block.mass_units > 0.0,
            "save contains invalid mass at terrain placement {index}"
        );
    }

    let mut voxel_edit_positions = BTreeSet::new();
    for (index, edit) in state.voxel_edits.iter_mut().enumerate() {
        ensure!(
            i32::try_from(edit.position[1]).is_ok(),
            "save contains an out-of-range voxel edit Y coordinate at record {index}"
        );
        ensure!(
            voxel_edit_positions.insert(edit.position),
            "save contains duplicate voxel edit coordinate {:?}",
            edit.position
        );
        edit.state = edit.state.canonicalized().map_err(|error| {
            anyhow!("save contains an invalid voxel block state at record {index}: {error}")
        })?;
    }

    state.validate_fluid_runtime_checkpoints().map_err(anyhow::Error::msg)?;
    Ok(Some(state))
}

fn load_recovery_state(
    candidates: [&Path; 2],
    expected_world_id: &str,
) -> Result<Option<(WorldStateFile, PathBuf)>> {
    let mut errors = Vec::new();

    for candidate in candidates {
        match load_valid_state(candidate, expected_world_id) {
            Ok(Some(state)) => return Ok(Some((state, candidate.to_owned()))),
            Ok(None) => {}
            Err(error) => errors.push(format!("'{}': {error:#}", candidate.display())),
        }
    }

    if errors.is_empty() {
        Ok(None)
    } else {
        Err(anyhow!(
            "no valid recovery save was found ({})",
            errors.join("; ")
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReplaceStage {
    TempSynced,
    PreviousSynced,
    PreviousCommitted,
    PrimaryRemoved,
    PrimaryCommitted,
    BackupRemoved,
    BackupCommitted,
}

fn atomic_replace(path: &Path, contents: &[u8], expected_world_id: &str) -> Result<()> {
    atomic_replace_with_hook(path, contents, expected_world_id, |_| Ok(()))
}

fn atomic_replace_with_hook<F>(
    path: &Path,
    contents: &[u8],
    expected_world_id: &str,
    mut after_stage: F,
) -> Result<()>
where
    F: FnMut(ReplaceStage) -> Result<()>,
{
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("could not create save directory '{}'", parent.display()))?;

    let temp_path = temp_path(path);
    let previous_path = previous_path(path);
    let previous_temp_path = previous_temp_path(path);
    let backup_path = backup_path(path);

    {
        let mut file = File::create(&temp_path).with_context(|| {
            format!("could not create temporary save '{}'", temp_path.display())
        })?;
        file.write_all(contents)
            .with_context(|| format!("could not write temporary save '{}'", temp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("could not flush temporary save '{}'", temp_path.display()))?;
    }

    // Validate the replacement before touching any existing recovery candidate.
    ensure!(
        load_valid_state(&temp_path, expected_world_id)?.is_some(),
        "temporary save '{}' could not be validated",
        temp_path.display()
    );
    sync_directory(parent)?;
    after_stage(ReplaceStage::TempSynced)?;

    let primary_is_valid = matches!(load_valid_state(path, expected_world_id), Ok(Some(_)));

    if primary_is_valid {
        if previous_temp_path.exists() {
            fs::remove_file(&previous_temp_path).with_context(|| {
                format!(
                    "could not remove stale previous-save temporary '{}'",
                    previous_temp_path.display()
                )
            })?;
        }

        // Copy through a newly created handle rather than fs::copy followed by
        // reopening the destination. This preserves our write handle through flush/sync
        // and avoids inheriting restrictive file attributes on Windows.
        let mut source_file = File::open(path)
            .with_context(|| format!("could not open current save '{}'", path.display()))?;
        let mut staged_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&previous_temp_path)
            .with_context(|| {
                format!(
                    "could not create staged previous save '{}'",
                    previous_temp_path.display()
                )
            })?;
        io::copy(&mut source_file, &mut staged_file).with_context(|| {
            format!(
                "could not copy current save '{}' into '{}'",
                path.display(),
                previous_temp_path.display()
            )
        })?;
        staged_file.flush().with_context(|| {
            format!(
                "could not flush staged previous save '{}'",
                previous_temp_path.display()
            )
        })?;
        staged_file.sync_all().with_context(|| {
            format!(
                "could not sync staged previous save '{}'",
                previous_temp_path.display()
            )
        })?;
        drop(staged_file);
        drop(source_file);
        ensure!(
            load_valid_state(&previous_temp_path, expected_world_id)?.is_some(),
            "staged previous save '{}' could not be validated",
            previous_temp_path.display()
        );
        sync_directory(parent)?;
        after_stage(ReplaceStage::PreviousSynced)?;

        // The current primary remains in place until the staged copy is durable.
        // The .bak generation is deliberately not modified at this stage.
        if previous_path.exists() {
            fs::remove_file(&previous_path).with_context(|| {
                format!(
                    "could not remove stale previous save '{}'",
                    previous_path.display()
                )
            })?;
        }
        fs::rename(&previous_temp_path, &previous_path).with_context(|| {
            format!(
                "could not commit staged previous save '{}' as '{}'",
                previous_temp_path.display(),
                previous_path.display()
            )
        })?;
        sync_directory(parent)?;
        after_stage(ReplaceStage::PreviousCommitted)?;
    }

    // On Windows, rename does not replace an existing destination. Before removing
    // the primary, either a validated .prev copy exists or an older .bak is preserved.
    if path.exists() {
        fs::remove_file(path).with_context(|| {
            format!(
                "could not remove previous primary save '{}'",
                path.display()
            )
        })?;
        sync_directory(parent)?;
    }
    after_stage(ReplaceStage::PrimaryRemoved)?;

    fs::rename(&temp_path, path)
        .with_context(|| format!("could not commit temporary save '{}'", temp_path.display()))?;
    sync_directory(parent)?;
    after_stage(ReplaceStage::PrimaryCommitted)?;

    // Rotate the staged previous primary into .bak only after the new primary is
    // committed. If .prev came from an earlier interrupted write, the same rule applies.
    if matches!(
        load_valid_state(&previous_path, expected_world_id),
        Ok(Some(_))
    ) {
        if backup_path.exists() {
            fs::remove_file(&backup_path).with_context(|| {
                format!(
                    "could not remove old save backup '{}'",
                    backup_path.display()
                )
            })?;
            sync_directory(parent)?;
            after_stage(ReplaceStage::BackupRemoved)?;
        }
        fs::rename(&previous_path, &backup_path).with_context(|| {
            format!(
                "could not rotate previous save '{}' into backup '{}'",
                previous_path.display(),
                backup_path.display()
            )
        })?;
        sync_directory(parent)?;
        after_stage(ReplaceStage::BackupCommitted)?;
    }

    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

fn previous_path(path: &Path) -> PathBuf {
    path.with_extension("json.prev")
}

fn previous_temp_path(path: &Path) -> PathBuf {
    path.with_extension("json.prev.tmp")
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<()> {
    File::open(path)
        .with_context(|| format!("could not open save directory '{}'", path.display()))?
        .sync_all()
        .with_context(|| format!("could not sync save directory '{}'", path.display()))
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<()> {
    // Directory handles are not opened portably through std::fs on all platforms.
    // Save contents are still synced before the corresponding rename operations.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION,
        CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION, CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION,
        CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION, CURRENT_WORLD_STATE_FORMAT_VERSION,
        LEGACY_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION, PersistedBlockCell, PersistedBodyState,
        PersistedFluidRuntimeCheckpoint, PersistedTerrainExcavation,
        PersistedVoxelBlockEdit, PersistedVoxelFluidCell, ReplaceStage, WorldStateFile,
        atomic_replace_with_hook, backup_path, previous_path, previous_temp_path, temp_path,
    };
    use crate::{
        liquid::{
            FLUID_OWNER_WAKE_SCHEMA_VERSION, FluidDonorCursor, FluidOwnerEventWakeFrontier,
            FluidOwnerIdentity, FluidPersistentPosition, FluidWakeCandidate, FluidWorldEpochToken,
            MAX_FLUID_WAKE_CANDIDATES,
        },
        voxel::{
            BlockPosition, BlockStateKey, FluidKind, NamespacedId, VoxelEditLedger,
            VoxelFluidLedger, VoxelFluidRecord, VoxelFluidValue, VoxelInventory,
        },
    };
    use anyhow::anyhow;
    use std::path::{Path, PathBuf};

    fn unique_save_path(label: &str) -> PathBuf {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "physics-sandbox-{label}-{}-{timestamp}.json",
            std::process::id()
        ))
    }

    fn cleanup_save_files(path: &Path) {
        for candidate in [
            path.to_owned(),
            temp_path(path),
            previous_path(path),
            previous_temp_path(path),
            backup_path(path),
        ] {
            let _ = std::fs::remove_file(candidate);
        }
    }

    fn sample_runtime_checkpoint() -> PersistedFluidRuntimeCheckpoint {
        let owner_identity = FluidOwnerIdentity {
            world_id: "test-world".to_owned(),
            terrain_coord: [0, 0],
            source_chunk_origin: [0, 0],
        };
        PersistedFluidRuntimeCheckpoint {
            owner_identity: owner_identity.clone(),
            dimension_min_y: -64,
            dimension_max_y_exclusive: 320,
            token: FluidWorldEpochToken {
                world_id: "test-world".to_owned(),
                world_revision: 1,
                owner_epoch_sequence: 0,
                shape_table_revision: 1,
                event_feed_sequence: 0,
                edit_ledger_revision: 0,
                fluid_ledger_revision: 1,
            },
            tick: 7,
            donor_cursor: FluidDonorCursor {
                last_processed_position: Some(FluidPersistentPosition { x: 0, y: 0, z: 0 }),
            },
            active_donor_frontier: Some(vec![FluidPersistentPosition { x: 0, y: 0, z: 0 }]),
            owner_event_wake_frontier: FluidOwnerEventWakeFrontier {
                schema_version: FLUID_OWNER_WAKE_SCHEMA_VERSION,
                owner_identity,
                event_cursor: 0,
                pending_event_sequence: None,
                pending_cell_offset: 0,
                pending_wakes: Vec::new(),
            },
        }
    }

    fn add_checkpoint_sidecar(state: &mut WorldStateFile) {
        state.voxel_fluid_ledger_revision = 1;
        state.settled_fluids = vec![PersistedVoxelFluidCell {
            position: [0, 0, 0],
            record: VoxelFluidRecord {
                block_state: BlockStateKey::simple("minecraft:water").unwrap(),
                value: VoxelFluidValue {
                    kind: FluidKind::Water,
                    level: 1,
                    source: false,
                },
            },
        }];
        state.fluid_runtime_checkpoints = vec![sample_runtime_checkpoint()];
    }

    fn sample_state() -> WorldStateFile {
        let mut state = WorldStateFile::new("test-world".to_owned());
        state.damaged_bonds.insert("bond-a".to_owned(), 0.75);
        state.block_cells.push(PersistedBlockCell {
            coordinate_xz: [-8, 17],
            block_id: "dirt".to_owned(),
            mass_units: 0.25,
        });
        state.block_inventory.insert("dirt".to_owned(), 0.125);
        state.block_excavations.push(PersistedTerrainExcavation {
            coordinate_xz: [-8, 17],
            depth_m: 0.25,
        });
        state.voxel_edits.push(PersistedVoxelBlockEdit {
            position: [-1, -17, 4],
            state: BlockStateKey::simple("minecraft:stone").unwrap(),
        });
        state.voxel_edit_ledger_revision = state.voxel_edits.len() as u64;
        state.bodies.insert(
            "body-a".to_owned(),
            PersistedBodyState {
                translation_m: [1.0, 2.0, 3.0],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                linear_velocity_m_s: [4.0, 5.0, 6.0],
                angular_velocity_rad_s: [0.1, 0.2, 0.3],
            },
        );
        state
    }

    fn interrupt_write_at(path: &Path, replacement: &WorldStateFile, target_stage: ReplaceStage) {
        let contents =
            serde_json::to_vec_pretty(replacement).expect("replacement state should serialize");
        let mut injected = false;
        let result = atomic_replace_with_hook(path, &contents, &replacement.world_id, |stage| {
            if stage == target_stage {
                injected = true;
                Err(anyhow!("injected interruption at {stage:?}"))
            } else {
                Ok(())
            }
        });

        assert!(injected, "replacement did not reach stage {target_stage:?}");
        assert!(
            result.is_err(),
            "injected interruption at {target_stage:?} should fail the write"
        );
    }

    #[test]
    fn save_round_trip_preserves_body_state() {
        let path = unique_save_path("roundtrip");
        let expected = sample_state();

        expected.write_atomic(&path).expect("save should succeed");
        let loaded =
            WorldStateFile::load_or_default(&path, "test-world").expect("save should load");

        assert_eq!(loaded.bodies.len(), 1);
        assert_eq!(loaded.bodies["body-a"].translation_m, [1.0, 2.0, 3.0]);
        assert_eq!(loaded.damaged_bonds["bond-a"], 0.75);
        assert_eq!(loaded.block_cells.len(), 1);
        assert_eq!(loaded.block_cells[0].coordinate_xz, [-8, 17]);
        assert_eq!(loaded.block_cells[0].block_id, "dirt");
        assert_eq!(loaded.block_cells[0].mass_units, 0.25);
        assert_eq!(loaded.block_inventory["dirt"], 0.125);
        assert_eq!(loaded.block_excavations.len(), 1);
        assert_eq!(loaded.block_excavations[0].coordinate_xz, [-8, 17]);
        assert_eq!(loaded.block_excavations[0].depth_m, 0.25);
        assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert_eq!(
            loaded.voxel_edit_overlay_schema_version,
            CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
        );
        assert_eq!(loaded.voxel_edits.len(), 1);
        assert_eq!(loaded.voxel_edits[0].position, [-1, -17, 4]);
        assert_eq!(
            loaded.voxel_edits[0].state,
            BlockStateKey::simple("minecraft:stone").unwrap()
        );
        let saved_material_mass = loaded
            .block_cells
            .iter()
            .map(|cell| cell.mass_units)
            .sum::<f64>()
            + loaded.block_inventory.values().sum::<f64>();
        assert!((saved_material_mass - 0.375).abs() < 1.0e-12);

        cleanup_save_files(&path);
    }

    #[test]
    fn version_seven_save_migrates_without_reinterpreting_legacy_terrain_data() {
        let path = unique_save_path("version-seven-voxel-edit-migration");
        let mut legacy = serde_json::to_value(sample_state()).unwrap();
        legacy["format_version"] = serde_json::json!(7);
        legacy
            .as_object_mut()
            .unwrap()
            .remove("voxel_edit_overlay_schema_version");
        legacy.as_object_mut().unwrap().remove("voxel_edits");
        legacy.as_object_mut().unwrap().remove("voxel_edit_ledger_revision");
        legacy["block_cells"].as_array_mut().unwrap().push(
            serde_json::to_value(PersistedBlockCell {
                coordinate_xz: [-3, -4],
                block_id: "granite".to_owned(),
                mass_units: 0.125,
            })
            .unwrap(),
        );
        legacy["block_inventory"]["stone"] = serde_json::json!(0.0625);
        legacy["block_excavations"].as_array_mut().unwrap().push(
            serde_json::to_value(PersistedTerrainExcavation {
                coordinate_xz: [6, -9],
                depth_m: 0.375,
            })
            .unwrap(),
        );
        std::fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("version-seven save should migrate with an empty XYZ edit list");

        assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert_eq!(
            loaded.voxel_edit_overlay_schema_version,
            CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
        );
        assert!(loaded.voxel_edits.is_empty());
        assert_eq!(loaded.block_cells.len(), 2);
        assert_eq!(loaded.block_cells[0].coordinate_xz, [-8, 17]);
        assert_eq!(loaded.block_cells[0].block_id, "dirt");
        assert_eq!(loaded.block_cells[0].mass_units, 0.25);
        assert_eq!(loaded.block_cells[1].coordinate_xz, [-3, -4]);
        assert_eq!(loaded.block_cells[1].block_id, "granite");
        assert_eq!(loaded.block_cells[1].mass_units, 0.125);
        assert_eq!(loaded.block_inventory["dirt"], 0.125);
        assert_eq!(loaded.block_inventory["stone"], 0.0625);
        assert_eq!(loaded.block_excavations.len(), 2);
        assert_eq!(loaded.block_excavations[0].coordinate_xz, [-8, 17]);
        assert_eq!(loaded.block_excavations[0].depth_m, 0.25);
        assert_eq!(loaded.block_excavations[1].coordinate_xz, [6, -9]);
        assert_eq!(loaded.block_excavations[1].depth_m, 0.375);

        cleanup_save_files(&path);
    }

    #[test]
    fn version_eight_legacy_edit_array_migrates_to_schema_two_without_coordinate_reinterpretation() {
        let path = unique_save_path("version-eight-legacy-voxel-edits");
        let mut legacy = serde_json::to_value(sample_state()).unwrap();
        legacy["format_version"] = serde_json::json!(8);
        legacy
            .as_object_mut()
            .unwrap()
            .remove("voxel_edit_overlay_schema_version");
        legacy.as_object_mut().unwrap().remove("voxel_edit_ledger_revision");
        legacy["voxel_edits"].as_array_mut().unwrap().push(
            serde_json::to_value(PersistedVoxelBlockEdit {
                position: [-128, -64, 127],
                state: BlockStateKey::air(),
            })
            .unwrap(),
        );
        std::fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("format-eight raw edit arrays must migrate to schema two");

        assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert_eq!(
            loaded.voxel_edit_overlay_schema_version,
            CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
        );
        assert_eq!(loaded.voxel_edit_ledger_revision, 2);
        assert_eq!(loaded.voxel_edits.len(), 2);
        assert_eq!(loaded.voxel_edits[0].position, [-1, -17, 4]);
        assert_eq!(loaded.voxel_edits[1].position, [-128, -64, 127]);
        assert_eq!(loaded.voxel_edits[1].state, BlockStateKey::air());

        // A format-8 read is upgraded in memory and its next serialization emits the exact
        // schema-v2 cursor, while the v1 history limitation remains explicit.
        let rewritten = serde_json::to_value(&loaded)
            .expect("the upgraded format-eight state should serialize");
        assert_eq!(
            rewritten["format_version"],
            serde_json::json!(CURRENT_WORLD_STATE_FORMAT_VERSION)
        );
        assert_eq!(
            rewritten["voxel_edit_overlay_schema_version"],
            serde_json::json!(CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION)
        );
        assert_eq!(rewritten["voxel_edit_ledger_revision"], serde_json::json!(2));
        assert_eq!(rewritten["voxel_edits"].as_array().unwrap().len(), 2);

        cleanup_save_files(&path);
    }

    #[test]
    fn loaded_overlay_restores_once_and_does_not_overwrite_unsaved_session_edits() {
        let path = unique_save_path("load-and-restore-voxel-overlay");
        let expected = sample_state();
        expected
            .write_atomic(&path)
            .expect("isolated format-eight overlay fixture should be written");
        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("saved overlay should load before startup restoration");

        let mut ledger = VoxelEditLedger::default();
        ledger
            .restore_world_if_absent(
                &loaded.world_id,
                loaded
                    .voxel_edits
                    .iter()
                    .map(|edit| (edit.position, edit.state.clone())),
            )
            .expect("loaded semantic edits should restore into the world-scoped session overlay");
        assert_eq!(ledger.edited_block_count("test-world"), 1);
        assert_eq!(
            ledger.entries_for_world("test-world"),
            vec![(
                [-1, -17, 4],
                BlockStateKey::simple("minecraft:stone").unwrap()
            )]
        );

        ledger
            .record(
                "test-world",
                BlockPosition {
                    x: -1,
                    y: -17,
                    z: 4,
                },
                BlockStateKey::air(),
            )
            .expect("an unsaved break should replace the in-memory overlay value");
        ledger
            .restore_world_if_absent(
                &loaded.world_id,
                loaded
                    .voxel_edits
                    .iter()
                    .map(|edit| (edit.position, edit.state.clone())),
            )
            .expect("reopening a world must not replace an already-restored session overlay");
        assert_eq!(ledger.edited_block_count("test-world"), 1);
        assert_eq!(
            ledger.entries_for_world("test-world")[0].1,
            BlockStateKey::air()
        );
        assert!(ledger.entries_for_world("other-world").is_empty());

        cleanup_save_files(&path);
    }

    #[test]
    fn absolute_voxel_edit_coordinates_are_not_rescaled_by_legacy_grid_migration() {
        let path = unique_save_path("voxel-edits-survive-grid-migration");
        let mut legacy = sample_state();
        legacy.grid_cell_size_m = 0.25;
        legacy
            .write_atomic(&path)
            .expect("format-eight fixture should be written to an isolated temp path");

        let migrated = WorldStateFile::load_or_default_with_grid(&path, "test-world", 1.0)
            .expect("legacy XZ grid migration should preserve the voxel overlay");

        assert_eq!(migrated.grid_cell_size_m, 1.0);
        assert_eq!(migrated.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert_eq!(migrated.voxel_edits.len(), 1);
        assert_eq!(migrated.voxel_edits[0].position, [-1, -17, 4]);
        assert_eq!(
            migrated.voxel_edits[0].state,
            BlockStateKey::simple("minecraft:stone").unwrap()
        );

        cleanup_save_files(&path);
    }

    #[test]
    fn voxel_edit_ledger_revision_round_trips_and_restores_exactly() {
        let path = unique_save_path("voxel-edit-ledger-revision");
        let mut state = sample_state();
        state.voxel_edit_ledger_revision = 7;
        state.write_atomic(&path).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world").unwrap();
        assert_eq!(loaded.voxel_edit_overlay_schema_version, 2);
        assert_eq!(loaded.voxel_edits.len(), 1);
        assert_eq!(loaded.voxel_edit_ledger_revision, 7);

        let mut ledger = VoxelEditLedger::default();
        loaded.restore_voxel_edit_ledger(&mut ledger).unwrap();
        assert_eq!(ledger.edited_block_count("test-world"), 1);
        assert_eq!(ledger.revision_for_world("test-world"), 7);
        let next = ledger
            .record(
                "test-world",
                BlockPosition { x: 9, y: 10, z: -11 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
            )
            .unwrap();
        assert_eq!(next, 8);
        assert_eq!(ledger.revision_for_world("test-world"), 8);

        cleanup_save_files(&path);
    }

    #[test]
    fn voxel_edit_ledger_revision_below_saved_record_count_is_rejected() {
        let path = unique_save_path("voxel-edit-ledger-revision-too-small");
        let mut state = sample_state();
        state.voxel_edit_ledger_revision = 0;
        std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

        let error = WorldStateFile::load_or_default(&path, "test-world").unwrap_err();
        assert!(error.to_string().contains("below its 1 saved records"));
        cleanup_save_files(&path);
    }

    #[test]
    fn unsupported_voxel_edit_overlay_schema_is_rejected() {
        let path = unique_save_path("unsupported-voxel-edit-schema");
        let mut value = serde_json::to_value(sample_state()).unwrap();
        value["voxel_edit_overlay_schema_version"] = serde_json::json!(99);
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        assert!(
            WorldStateFile::load_or_default(&path, "test-world").is_err(),
            "an unknown edit-overlay schema must fail closed"
        );
        cleanup_save_files(&path);
    }

    #[test]
    fn malformed_voxel_edit_records_are_rejected() {
        let mut out_of_range = serde_json::to_value(sample_state()).unwrap();
        out_of_range["voxel_edits"][0]["position"][1] = serde_json::json!(i64::MAX);

        let mut duplicate = serde_json::to_value(sample_state()).unwrap();
        let mut conflicting = duplicate["voxel_edits"][0].clone();
        conflicting["state"] = serde_json::to_value(BlockStateKey::air()).unwrap();
        duplicate["voxel_edits"]
            .as_array_mut()
            .unwrap()
            .push(conflicting);

        let mut invalid_state = serde_json::to_value(sample_state()).unwrap();
        invalid_state["voxel_edits"][0]["state"]["block_id"]["path"] =
            serde_json::json!("../stone");

        for (label, state) in [
            ("out-of-range-y", out_of_range),
            ("duplicate-position", duplicate),
            ("invalid-block-id", invalid_state),
        ] {
            let path = unique_save_path(label);
            std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
            assert!(
                WorldStateFile::load_or_default(&path, "test-world").is_err(),
                "malformed voxel edit record '{label}' should be rejected"
            );
            cleanup_save_files(&path);
        }
    }

    #[test]
    fn quarter_metre_save_coarsens_block_mass_and_area_averages_excavation() {
        let path = unique_save_path("quarter-metre-grid-migration");
        let mut legacy = WorldStateFile::new("test-world".to_owned());
        legacy.format_version = 6;
        legacy.grid_cell_size_m = 0.25;

        for x in 0..4 {
            for z in 0..4 {
                legacy.block_cells.push(PersistedBlockCell {
                    coordinate_xz: [x, z],
                    block_id: "dirt".to_owned(),
                    mass_units: 0.25,
                });
            }
        }
        for x in -4..0 {
            for z in 0..4 {
                legacy.block_cells.push(PersistedBlockCell {
                    coordinate_xz: [x, z],
                    block_id: "dirt".to_owned(),
                    mass_units: 0.25,
                });
            }
        }
        legacy.block_excavations.push(PersistedTerrainExcavation {
            coordinate_xz: [-1, 0],
            depth_m: 0.25,
        });
        legacy.block_inventory.insert("dirt".to_owned(), 0.5);
        legacy
            .write_atomic(&path)
            .expect("legacy save should write");

        let migrated = WorldStateFile::load_or_default_with_grid(&path, "test-world", 1.0)
            .expect("quarter-metre save should migrate to one-metre cells");

        assert_eq!(migrated.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert_eq!(migrated.grid_cell_size_m, 1.0);
        assert_eq!(migrated.block_cells.len(), 2);
        assert_eq!(migrated.block_cells[0].coordinate_xz, [-1, 0]);
        assert_eq!(migrated.block_cells[0].mass_units, 4.0);
        assert_eq!(migrated.block_cells[1].coordinate_xz, [0, 0]);
        assert_eq!(migrated.block_cells[1].mass_units, 4.0);
        assert_eq!(migrated.block_inventory["dirt"], 0.5);
        assert_eq!(migrated.block_excavations.len(), 1);
        assert_eq!(migrated.block_excavations[0].coordinate_xz, [-1, 0]);
        assert!((migrated.block_excavations[0].depth_m - 0.015625).abs() < 1.0e-7);

        cleanup_save_files(&path);
    }

    #[test]
    fn malformed_persisted_block_parcels_are_rejected() {
        for (field, invalid_value) in [
            ("mass_units", serde_json::json!(0.0)),
            ("mass_units", serde_json::json!(-0.25)),
            ("mass_units", serde_json::json!("not-a-number")),
            ("block_id", serde_json::json!("   ")),
        ] {
            let path = unique_save_path("malformed-block-parcel");
            let mut value = serde_json::to_value(sample_state()).unwrap();
            value["block_cells"][0][field] = invalid_value;
            std::fs::write(
                &path,
                serde_json::to_vec_pretty(&value).expect("malformed fixture should serialize"),
            )
            .expect("malformed save should be written");

            assert!(
                WorldStateFile::load_or_default(&path, "test-world").is_err(),
                "malformed terrain parcel field '{field}' should be rejected"
            );
            cleanup_save_files(&path);
        }
    }

    #[test]
    fn version_four_save_defaults_missing_material_inventory() {
        let path = unique_save_path("version-four-inventory-migration");
        let mut legacy = serde_json::to_value(sample_state()).unwrap();
        legacy["format_version"] = serde_json::json!(4);
        legacy.as_object_mut().unwrap().remove("block_inventory");
        legacy.as_object_mut().unwrap().remove("block_excavations");
        legacy.as_object_mut().unwrap().remove("grid_cell_size_m");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("voxel_edit_overlay_schema_version");
        legacy.as_object_mut().unwrap().remove("voxel_edits");
        legacy.as_object_mut().unwrap().remove("voxel_edit_ledger_revision");
        std::fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("version-four save should load with an empty material inventory");
        assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert!(loaded.block_inventory.is_empty());
        assert!(loaded.block_excavations.is_empty());

        cleanup_save_files(&path);
    }

    #[test]
    fn malformed_persisted_excavation_depths_are_rejected() {
        for value in [
            serde_json::json!(0.0),
            serde_json::json!(-0.25),
            serde_json::json!(513.0),
            serde_json::json!("deep"),
        ] {
            let path = unique_save_path("malformed-terrain-excavation");
            let mut state = serde_json::to_value(sample_state()).unwrap();
            state["block_excavations"][0]["depth_m"] = value;
            std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

            assert!(
                WorldStateFile::load_or_default(&path, "test-world").is_err(),
                "invalid persisted terrain excavation depth should be rejected"
            );
            cleanup_save_files(&path);
        }
    }

    #[test]
    fn version_five_save_defaults_missing_excavation_depths() {
        let path = unique_save_path("version-five-excavation-migration");
        let mut legacy = serde_json::to_value(sample_state()).unwrap();
        legacy["format_version"] = serde_json::json!(5);
        legacy.as_object_mut().unwrap().remove("block_excavations");
        legacy.as_object_mut().unwrap().remove("grid_cell_size_m");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("voxel_edit_overlay_schema_version");
        legacy.as_object_mut().unwrap().remove("voxel_edits");
        legacy.as_object_mut().unwrap().remove("voxel_edit_ledger_revision");
        std::fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("version-five save should migrate with empty terrain excavation");
        assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert!(loaded.block_excavations.is_empty());

        cleanup_save_files(&path);
    }

    #[test]
    fn version_one_save_migrates_to_current_format_without_losing_legacy_state() {
        let path = unique_save_path("version-one-migration");
        let mut legacy = serde_json::to_value(sample_state()).unwrap();
        legacy["format_version"] = serde_json::json!(1);
        legacy.as_object_mut().unwrap().remove("damaged_bonds");
        legacy.as_object_mut().unwrap().remove("block_excavations");
        legacy.as_object_mut().unwrap().remove("grid_cell_size_m");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("voxel_edit_overlay_schema_version");
        legacy.as_object_mut().unwrap().remove("voxel_edits");
        legacy.as_object_mut().unwrap().remove("voxel_edit_ledger_revision");
        std::fs::write(&path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("version-one save should migrate");
        assert_eq!(loaded.format_version, CURRENT_WORLD_STATE_FORMAT_VERSION);
        assert!(loaded.damaged_bonds.is_empty());
        assert!(loaded.block_excavations.is_empty());
        assert_eq!(loaded.bodies["body-a"].translation_m, [1.0, 2.0, 3.0]);

        cleanup_save_files(&path);
    }
    #[test]
    fn non_unit_quaternion_is_normalized_during_load() {
        let path = unique_save_path("normalize");
        let mut state = sample_state();
        state.bodies.get_mut("body-a").unwrap().rotation_xyzw = [0.0, 0.0, 0.0, 4.0];
        state.write_atomic(&path).expect("save should succeed");

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("non-unit quaternion should be normalized");
        assert_eq!(loaded.bodies["body-a"].rotation_xyzw, [0.0, 0.0, 0.0, 1.0]);

        cleanup_save_files(&path);
    }

    #[test]
    fn zero_quaternion_is_rejected() {
        let path = unique_save_path("zero-quaternion");
        let mut state = sample_state();
        state.bodies.get_mut("body-a").unwrap().rotation_xyzw = [0.0; 4];
        let contents = serde_json::to_vec(&state).expect("state should serialize");
        std::fs::write(&path, contents).expect("save file should be written");

        assert!(WorldStateFile::load_or_default(&path, "test-world").is_err());
        cleanup_save_files(&path);
    }

    #[test]
    fn corrupted_primary_recovers_from_valid_backup() {
        let path = unique_save_path("backup-recovery");
        let backup = backup_path(&path);
        let valid_state = sample_state();
        std::fs::write(
            &backup,
            serde_json::to_vec(&valid_state).expect("state should serialize"),
        )
        .expect("backup should be written");
        std::fs::write(&path, b"{ invalid json").expect("corrupt primary should be written");

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("valid backup should be used");
        assert_eq!(loaded.bodies.len(), 1);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("invalid json")
        );

        cleanup_save_files(&path);
    }

    #[test]
    fn interrupted_replacement_with_valid_primary_is_recoverable_at_every_stage() {
        let stages = [
            ReplaceStage::TempSynced,
            ReplaceStage::PreviousSynced,
            ReplaceStage::PreviousCommitted,
            ReplaceStage::PrimaryRemoved,
            ReplaceStage::PrimaryCommitted,
            ReplaceStage::BackupRemoved,
            ReplaceStage::BackupCommitted,
        ];

        for stage in stages {
            let path = unique_save_path("stage-interruption");
            let mut first_state = sample_state();
            first_state.bodies.get_mut("body-a").unwrap().translation_m = [1.0, 2.0, 3.0];
            first_state
                .write_atomic(&path)
                .expect("initial save should succeed");

            let mut current_state = sample_state();
            current_state
                .bodies
                .get_mut("body-a")
                .unwrap()
                .translation_m = [4.0, 5.0, 6.0];
            current_state
                .write_atomic(&path)
                .expect("second save should create a valid backup");

            let mut replacement = sample_state();
            replacement.bodies.get_mut("body-a").unwrap().translation_m = [7.0, 8.0, 9.0];
            interrupt_write_at(&path, &replacement, stage);

            let recovered = WorldStateFile::load_or_default(&path, "test-world")
                .expect("primary or recovery file must remain recoverable");
            assert_eq!(
                recovered.voxel_edit_overlay_schema_version,
                CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION
            );
            assert_eq!(
                recovered.voxel_edits,
                vec![PersistedVoxelBlockEdit {
                    position: [-1, -17, 4],
                    state: BlockStateKey::simple("minecraft:stone").unwrap(),
                }],
                "save interruption must not lose or mis-version the canonical edit overlay"
            );
            assert!(
                [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0],]
                    .contains(&recovered.bodies["body-a"].translation_m),
                "unexpected recovered state after interruption at {stage:?}"
            );

            let backup_state = WorldStateFile::load_or_default(&backup_path(&path), "test-world");
            if stage == ReplaceStage::BackupRemoved {
                assert!(
                    !backup_path(&path).exists(),
                    "backup should be at the injected post-removal stage"
                );
            } else {
                let backup_state =
                    backup_state.expect("backup should remain valid before rotation");
                let expected_backup_translation = if stage == ReplaceStage::BackupCommitted {
                    [4.0, 5.0, 6.0]
                } else {
                    [1.0, 2.0, 3.0]
                };
                assert_eq!(
                    backup_state.bodies["body-a"].translation_m, expected_backup_translation,
                    "backup was rotated before the primary commit at {stage:?}"
                );
            }

            cleanup_save_files(&path);
        }
    }

    #[test]
    fn interrupted_save_after_backup_recovery_preserves_known_good_backup() {
        let stages = [
            ReplaceStage::TempSynced,
            ReplaceStage::PrimaryRemoved,
            ReplaceStage::PrimaryCommitted,
        ];

        for stage in stages {
            let path = unique_save_path("recovered-backup-interruption");
            let backup = backup_path(&path);
            let recovered_state = sample_state();
            std::fs::write(
                &backup,
                serde_json::to_vec(&recovered_state).expect("state should serialize"),
            )
            .expect("known-good backup should be written");
            std::fs::write(&path, b"{ corrupt primary").expect("corrupt primary should be written");

            let mut replacement = sample_state();
            replacement.bodies.get_mut("body-a").unwrap().translation_m = [9.0, 8.0, 7.0];
            interrupt_write_at(&path, &replacement, stage);

            let loaded = WorldStateFile::load_or_default(&path, "test-world")
                .expect("interruption must leave a valid primary or recovery file");
            let expected_translation = if stage == ReplaceStage::PrimaryCommitted {
                [9.0, 8.0, 7.0]
            } else {
                [1.0, 2.0, 3.0]
            };
            assert_eq!(
                loaded.bodies["body-a"].translation_m, expected_translation,
                "wrong state recovered after interruption at {stage:?}"
            );

            let preserved_backup = WorldStateFile::load_or_default(&backup, "test-world")
                .expect("known-good backup path should remain valid");
            assert_eq!(
                preserved_backup.bodies["body-a"].translation_m,
                [1.0, 2.0, 3.0]
            );

            cleanup_save_files(&path);
        }
    }

    #[test]
    fn legacy_save_without_voxel_inventory_defaults_without_touching_legacy_ledgers() {
        let path = unique_save_path("legacy-save-empty-voxel-inventory");
        let mut legacy = sample_state();
        legacy
            .block_inventory
            .insert("legacy:dirt".to_owned(), 0.75);
        let mut value = serde_json::to_value(legacy).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("voxel_inventory_schema_version");
        object.remove("voxel_inventory");
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("legacy saves without an item inventory should load");
        assert_eq!(
            loaded.voxel_inventory_schema_version,
            CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION
        );
        assert_eq!(loaded.voxel_inventory, VoxelInventory::default());
        assert_eq!(loaded.block_inventory["legacy:dirt"], 0.75);
        assert_eq!(loaded.voxel_edits, sample_state().voxel_edits);

        cleanup_save_files(&path);
    }

    #[test]
    fn inventory_schema_one_stacks_migrate_with_empty_enchantments() {
        let path = unique_save_path("inventory-schema-one-enchantment-default");
        let mut value = serde_json::to_value(sample_state()).unwrap();
        let item_id =
            serde_json::to_value(NamespacedId::parse("minecraft:diamond_pickaxe").unwrap())
                .unwrap();
        value["voxel_inventory_schema_version"] = serde_json::json!(1);
        value["voxel_inventory"]["slots"][0] = serde_json::json!({
            "item_id": item_id,
            "count": 1,
            "damage": 0
        });
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("inventory schema 1 must remain readable after schema 2 adds enchantments");
        assert_eq!(loaded.voxel_inventory_schema_version, 1);
        let stack = loaded.voxel_inventory.slot(0).unwrap();
        assert_eq!(stack.item_id.to_string(), "minecraft:diamond_pickaxe");
        assert_eq!(stack.count, 1);
        assert!(stack.enchantments.is_empty());

        cleanup_save_files(&path);
    }

    #[test]
    fn unsupported_voxel_inventory_schema_fails_closed() {
        let path = unique_save_path("future-voxel-inventory-schema");
        let mut value = serde_json::to_value(sample_state()).unwrap();
        let unsupported_schema = CURRENT_VOXEL_INVENTORY_SCHEMA_VERSION + 1;
        value["voxel_inventory_schema_version"] = serde_json::json!(unsupported_schema);
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        let result = WorldStateFile::load_or_default(&path, "test-world");
        cleanup_save_files(&path);

        let error = result.expect_err("unknown future inventory schemas must fail closed");
        assert!(
            error
                .to_string()
                .contains("unsupported voxel inventory schema version")
        );
    }

    #[test]
    fn settled_fluid_sidecar_round_trips_absolute_records_and_world_revision() {
        let path = unique_save_path("settled-fluid-sidecar");
        let mut state = sample_state();
        state.voxel_fluid_ledger_revision = 9;
        state.settled_fluids = vec![
            PersistedVoxelFluidCell {
                position: [-128, -64, 127],
                record: VoxelFluidRecord {
                    block_state: BlockStateKey::simple("minecraft:water").unwrap(),
                    value: VoxelFluidValue { kind: FluidKind::Water, level: 5, source: false },
                },
            },
            PersistedVoxelFluidCell {
                position: [256, 72, -512],
                record: VoxelFluidRecord {
                    block_state: BlockStateKey::simple("minecraft:lava").unwrap(),
                    value: VoxelFluidValue { kind: FluidKind::Lava, level: 2, source: true },
                },
            },
        ];
        state.write_atomic(&path).unwrap();
        let loaded = WorldStateFile::load_or_default(&path, "test-world").unwrap();
        assert_eq!(loaded.voxel_fluid_ledger_schema_version, CURRENT_VOXEL_FLUID_LEDGER_SCHEMA_VERSION);
        assert_eq!(loaded.voxel_fluid_ledger_revision, 9);
        assert_eq!(loaded.settled_fluids, state.settled_fluids);
        let mut ledger = VoxelFluidLedger::default();
        loaded.restore_voxel_fluid_ledger(&mut ledger).unwrap();
        assert_eq!(ledger.revision_for_world("test-world"), 9);
        assert_eq!(ledger.record_count("test-world"), 2);
        assert_eq!(ledger.entries_for_world("test-world")[0].0, BlockPosition { x: -128, y: -64, z: 127 });
        cleanup_save_files(&path);
    }

    #[test]
    fn settled_fluid_sidecar_fluid_runtime_checkpoint_round_trips_queue_frontier_cursor_and_tick_atomically() {
        let path = unique_save_path("fluid-runtime-checkpoint-round-trip");
        let mut state = sample_state();
        add_checkpoint_sidecar(&mut state);
        state.write_atomic(&path).expect("valid runtime checkpoint should save");
        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("runtime checkpoint should reload");
        assert_eq!(
            loaded.fluid_runtime_checkpoint_schema_version,
            CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION
        );
        assert_eq!(loaded.fluid_runtime_checkpoints, state.fluid_runtime_checkpoints);
        let checkpoint = &loaded.fluid_runtime_checkpoints[0];
        assert_eq!(checkpoint.tick, 7);
        assert_eq!(checkpoint.active_donor_frontier.as_ref().unwrap().len(), 1);
        assert_eq!(checkpoint.donor_cursor.last_processed_position, Some(FluidPersistentPosition { x: 0, y: 0, z: 0 }));
        assert_eq!(checkpoint.owner_event_wake_frontier.event_cursor, 0);
        cleanup_save_files(&path);
    }

    #[test]
    fn settled_fluid_sidecar_fluid_runtime_checkpoint_set_rejects_duplicate_owner_records() {
        let mut state = sample_state();
        add_checkpoint_sidecar(&mut state);
        let duplicate = state.fluid_runtime_checkpoints[0].clone();
        state.fluid_runtime_checkpoints.push(duplicate);
        assert!(state.validate_fluid_runtime_checkpoints().unwrap_err().contains("unique and sorted"));
    }

    #[test]
    fn settled_fluid_sidecar_unsupported_fluid_runtime_checkpoint_schema_fails_closed() {
        let mut state = sample_state();
        state.fluid_runtime_checkpoint_schema_version =
            CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION + 1;
        assert!(state.write_atomic(&unique_save_path("unsupported-fluid-runtime-schema"))
            .unwrap_err().to_string().contains("unsupported fluid runtime checkpoint schema"));
    }

    #[test]
    fn legacy_save_migrates_runtime_schema_with_no_fabricated_frontier() {
        let path = unique_save_path("fluid-runtime-checkpoint-legacy");
        let mut value = serde_json::to_value(sample_state()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("fluid_runtime_checkpoint_schema_version");
        object.remove("fluid_runtime_checkpoints");
        std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("legacy save should migrate to an empty checkpoint contract");
        assert_eq!(
            loaded.fluid_runtime_checkpoint_schema_version,
            CURRENT_FLUID_RUNTIME_CHECKPOINT_SCHEMA_VERSION
        );
        assert!(loaded.fluid_runtime_checkpoints.is_empty());
        cleanup_save_files(&path);
    }

    #[test]
    fn settled_fluid_sidecar_fluid_runtime_checkpoint_rejects_wrong_owner_and_stale_or_regressing_epochs() {
        let mut state = sample_state();
        add_checkpoint_sidecar(&mut state);
        state.fluid_runtime_checkpoints[0].owner_identity.world_id = "other-world".to_owned();
        state.fluid_runtime_checkpoints[0].owner_event_wake_frontier.owner_identity.world_id = "other-world".to_owned();
        assert!(state.validate_fluid_runtime_checkpoints().unwrap_err().contains("does not match its save"));

        let mut previous = sample_state();
        add_checkpoint_sidecar(&mut previous);
        let mut next = previous.clone();
        next.fluid_runtime_checkpoints[0].token.owner_epoch_sequence = 1;
        next.fluid_runtime_checkpoints[0].token.event_feed_sequence = 1;
        next.fluid_runtime_checkpoints[0].tick = 8;
        next.fluid_runtime_checkpoints[0].owner_event_wake_frontier.event_cursor = 1;
        next.validate_fluid_runtime_checkpoint_updates_from(&previous).unwrap();

        next.fluid_runtime_checkpoints[0].token.world_revision = 0;
        assert!(next.validate_fluid_runtime_checkpoint_updates_from(&previous).unwrap_err().contains("regressed"));
    }

    #[test]
    fn settled_fluid_sidecar_fluid_runtime_checkpoint_rejects_duplicate_and_out_of_owner_frontier_positions() {
        let mut state = sample_state();
        add_checkpoint_sidecar(&mut state);
        state.fluid_runtime_checkpoints[0].active_donor_frontier = Some(vec![
            FluidPersistentPosition { x: 0, y: 0, z: 0 },
            FluidPersistentPosition { x: 0, y: 0, z: 0 },
        ]);
        assert!(state.validate_fluid_runtime_checkpoints().unwrap_err().contains("unique and sorted"));

        state.fluid_runtime_checkpoints[0].active_donor_frontier = Some(vec![
            FluidPersistentPosition { x: 128, y: 0, z: 0 },
        ]);
        state.settled_fluids[0].position = [128, 0, 0];
        assert!(state.validate_fluid_runtime_checkpoints().unwrap_err().contains("outside stable owner region"));

        state.fluid_runtime_checkpoints[0].active_donor_frontier = Some(vec![
            FluidPersistentPosition { x: 0, y: 320, z: 0 },
        ]);
        state.settled_fluids[0].position = [0, 320, 0];
        assert!(state.validate_fluid_runtime_checkpoints().unwrap_err().contains("outside vertical dimension"));
    }

    #[test]
    fn settled_fluid_sidecar_fluid_runtime_checkpoint_keeps_changed_owner_identity_as_a_separate_validated_entry() {
        let mut previous = sample_state();
        add_checkpoint_sidecar(&mut previous);
        let mut next = previous.clone();

        let mut new_owner = sample_runtime_checkpoint();
        new_owner.owner_identity.source_chunk_origin = [8, 0];
        new_owner.owner_event_wake_frontier.owner_identity = new_owner.owner_identity.clone();
        new_owner.tick = 0;
        new_owner.donor_cursor = FluidDonorCursor::default();
        new_owner.active_donor_frontier = None;
        new_owner.owner_event_wake_frontier.event_cursor = 0;

        // Keep the old owner record byte-for-byte. A new identity is an explicit separate
        // validated initialization, never a rebind of the previous queue/frontier.
        next.fluid_runtime_checkpoints.push(new_owner);
        next.fluid_runtime_checkpoints.sort_unstable_by_key(|checkpoint| (
            checkpoint.owner_identity.world_id.clone(),
            checkpoint.owner_identity.terrain_coord,
            checkpoint.owner_identity.source_chunk_origin,
        ));
        next.validate_fluid_runtime_checkpoint_updates_from(&previous).unwrap();
        assert_eq!(next.fluid_runtime_checkpoints.len(), 2);
        assert_eq!(
            next.fluid_runtime_checkpoints.iter().find(|checkpoint| checkpoint.owner_identity.source_chunk_origin == [0, 0]),
            previous.fluid_runtime_checkpoints.first()
        );
    }

    #[test]
    fn settled_fluid_sidecar_fluid_runtime_checkpoint_rejects_identity_rebind_and_wake_frontier_overflow() {
        let mut previous = sample_state();
        add_checkpoint_sidecar(&mut previous);
        let mut next = previous.clone();
        next.fluid_runtime_checkpoints[0].owner_identity.source_chunk_origin = [8, 0];
        next.fluid_runtime_checkpoints[0].owner_event_wake_frontier.owner_identity.source_chunk_origin = [8, 0];
        next.fluid_runtime_checkpoints[0].active_donor_frontier = Some(vec![
            FluidPersistentPosition { x: 128, y: 0, z: 0 },
        ]);
        next.fluid_runtime_checkpoints[0].donor_cursor.last_processed_position =
            Some(FluidPersistentPosition { x: 128, y: 0, z: 0 });
        next.settled_fluids[0].position = [128, 0, 0];
        next.fluid_runtime_checkpoints[0].token.owner_epoch_sequence = 1;
        next.fluid_runtime_checkpoints[0].owner_event_wake_frontier.event_cursor = 1;
        assert!(next.validate_fluid_runtime_checkpoint_updates_from(&previous).unwrap_err().contains("was dropped from the replacement save"));

        let mut overflow = sample_state();
        add_checkpoint_sidecar(&mut overflow);
        let mut checkpoint = sample_runtime_checkpoint();
        checkpoint.token.owner_epoch_sequence = 1;
        checkpoint.token.event_feed_sequence = 1;
        let mut wake = checkpoint.owner_event_wake_frontier.clone();
        wake.event_cursor = 1;
        for index in 0..=MAX_FLUID_WAKE_CANDIDATES {
            let y = -64 + (index / 128) as i32;
            let z = (index % 128) as i64;
            wake.pending_wakes.push(FluidWakeCandidate {
                position: FluidPersistentPosition { x: 0, y, z },
                first_event_sequence: 1,
                last_event_sequence: 1,
            });
        }
        overflow.fluid_runtime_checkpoints = vec![PersistedFluidRuntimeCheckpoint {
            owner_event_wake_frontier: wake,
            ..checkpoint
        }];
        assert!(overflow.validate_fluid_runtime_checkpoints().unwrap_err().contains("exceeds its candidate capacity"));
    }

    #[test]
    fn settled_fluid_sidecar_interrupted_save_recovers_a_whole_fluid_runtime_checkpoint_generation() {
        let path = unique_save_path("fluid-runtime-checkpoint-interrupted");
        let mut initial = sample_state();
        add_checkpoint_sidecar(&mut initial);
        initial.write_atomic(&path).expect("initial checkpoint save should succeed");

        let mut replacement = initial.clone();
        replacement.fluid_runtime_checkpoints[0].tick = 8;
        replacement.fluid_runtime_checkpoints[0].token.owner_epoch_sequence = 1;
        replacement.fluid_runtime_checkpoints[0].token.event_feed_sequence = 1;
        replacement.fluid_runtime_checkpoints[0].owner_event_wake_frontier.event_cursor = 1;
        interrupt_write_at(&path, &replacement, ReplaceStage::PrimaryRemoved);

        let loaded = WorldStateFile::load_or_default(&path, "test-world")
            .expect("a whole prior or replacement checkpoint must recover");
        assert!(loaded.fluid_runtime_checkpoints[0].tick == 7 || loaded.fluid_runtime_checkpoints[0].tick == 8);
        assert_eq!(
            loaded.fluid_runtime_checkpoints[0].owner_event_wake_frontier.event_cursor,
            loaded.fluid_runtime_checkpoints[0].token.owner_epoch_sequence
        );
        assert_eq!(loaded.settled_fluids, initial.settled_fluids);
        cleanup_save_files(&path);
    }

    #[test]
    fn settled_fluid_sidecar_rejects_duplicate_positions_and_invalid_revisions() {
        let path = unique_save_path("settled-fluid-sidecar-invalid");
        let record = VoxelFluidRecord {
            block_state: BlockStateKey::simple("minecraft:water").unwrap(),
            value: VoxelFluidValue { kind: FluidKind::Water, level: 3, source: false },
        };
        let mut duplicate = sample_state();
        duplicate.settled_fluids = vec![
            PersistedVoxelFluidCell { position: [1, 2, 3], record: record.clone() },
            PersistedVoxelFluidCell { position: [1, 2, 3], record: record.clone() },
        ];
        duplicate.voxel_fluid_ledger_revision = 2;
        // Deliberately bypass write_atomic: that writer correctly rejects invalid live state,
        // while this test exercises fail-closed validation of an externally malformed save.
        std::fs::write(&path, serde_json::to_vec(&duplicate).unwrap()).unwrap();
        assert!(WorldStateFile::load_or_default(&path, "test-world")
            .unwrap_err().to_string().contains("duplicate voxel fluid coordinate"));
        let mut invalid = sample_state();
        invalid.settled_fluids.push(PersistedVoxelFluidCell {
            position: [0, 0, 0], record,
        });
        invalid.voxel_fluid_ledger_revision = 0;
        std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(WorldStateFile::load_or_default(&path, "test-world")
            .unwrap_err().to_string().contains("below its 1 live records"));
        cleanup_save_files(&path);
    }

    #[test]
    fn staged_previous_save_is_recovered_before_older_backup() {
        let path = unique_save_path("previous-recovery-order");
        let previous = previous_path(&path);
        let backup = backup_path(&path);
        let mut newer_state = sample_state();
        newer_state.bodies.get_mut("body-a").unwrap().translation_m = [4.0, 5.0, 6.0];
        let older_state = sample_state();

        std::fs::write(
            &previous,
            serde_json::to_vec(&newer_state).expect("previous state should serialize"),
        )
        .expect("previous state should be written");
        std::fs::write(
            &backup,
            serde_json::to_vec(&older_state).expect("backup state should serialize"),
        )
        .expect("backup state should be written");

        let recovered = WorldStateFile::load_or_default(&path, "test-world")
            .expect("staged previous save should be recoverable");
        assert_eq!(recovered.bodies["body-a"].translation_m, [4.0, 5.0, 6.0]);

        cleanup_save_files(&path);
    }
}
