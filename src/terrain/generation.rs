use std::borrow::Cow;

use crate::{
    config::{VoxelTerrainSettings, WorldDimension, WorldGeneration},
    grid::GridSpec,
    voxel::{BlockStateRegistry, DimensionBounds, VoxelChunkRegion, VoxelRegionEditSnapshot},
};

mod bigglobe_bedrock;
mod voxel_terrain;

pub(super) const CHUNK_CELLS: i64 = 128;

#[derive(Clone, Debug)]
pub(super) struct TerrainParameters<'a> {
    pub seed: u64,
    pub voxel_terrain: Cow<'a, VoxelTerrainSettings>,
    pub dimension_bounds: DimensionBounds,
}

impl<'a> TerrainParameters<'a> {
    pub(super) fn from_generation_with_dimension(
        generation: &'a WorldGeneration,
        world_dimension: Option<WorldDimension>,
    ) -> Option<Self> {
        let WorldGeneration::VoxelTerrain { settings } = generation else {
            return None;
        };
        let dimension = world_dimension?;
        let dimension_bounds =
            DimensionBounds::new(dimension.min_y, dimension.max_y_exclusive).ok()?;
        Some(Self {
            seed: settings.seed,
            voxel_terrain: Cow::Borrowed(settings),
            dimension_bounds,
        })
    }

    pub(super) fn owned_clone(&self) -> TerrainParameters<'static> {
        TerrainParameters {
            seed: self.seed,
            voxel_terrain: Cow::Owned(self.voxel_terrain.as_ref().clone()),
            dimension_bounds: self.dimension_bounds,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct TerrainChunkData {
    pub coord: [i64; 2],
    pub start_cell: [i64; 2],
    /// Canonical 3D voxel payload. No heightfield, foliage, water or legacy surface adapter exists.
    pub voxel_region: Option<VoxelChunkRegion>,
}

pub(super) fn generate_chunk(
    coord: [i64; 2],
    parameters: TerrainParameters<'_>,
    grid: GridSpec,
    registry: &BlockStateRegistry,
) -> Result<TerrainChunkData, String> {
    voxel_terrain::generate_chunk(coord, parameters, grid, registry)
}

/// Worker entry point that replays a dispatch-time session overlay before any render/collider
/// products are produced.
///
/// The caller must read `edit_snapshot.ledger_revision()` before moving the snapshot into this
/// function, then retain that cursor beside the asynchronous task/result. `TerrainChunkData` is
/// deliberately only the generated payload; it is not a freshness token. The streaming owner
/// must compare the retained cursor with `VoxelEditLedger::revision_for_world` after worker
/// completion and again immediately before installation, together with its target/cardinal-owner
/// identity. A mismatch rejects the result and requires a fresh bounded retry.
///
/// This function applies edits to the generated owned chunks and available generated cardinal
/// boundary copies. The terrain owner may then replace those boundary fallbacks with currently
/// loaded owner chunks before building render/collider products.
pub(super) fn generate_chunk_with_edit_snapshot(
    coord: [i64; 2],
    parameters: TerrainParameters<'_>,
    grid: GridSpec,
    registry: &BlockStateRegistry,
    edit_snapshot: VoxelRegionEditSnapshot,
) -> Result<TerrainChunkData, String> {
    voxel_terrain::generate_chunk_with_edit_snapshot(
        coord,
        parameters,
        grid,
        registry,
        edit_snapshot,
    )
}
