use super::{BlockPosition, BlockStateKey, VoxelAccessError, VoxelChunk};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnMaterialRun {
    pub state: BlockStateKey,
    pub min_y: i32,
    /// Exclusive upper Y bound.
    pub max_y_exclusive: i32,
}

/// One-way compatibility view derived from a voxel column. It is not independently mutable.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelColumnProjection {
    pub block_x: i64,
    pub block_z: i64,
    pub surface_y_exclusive: Option<i32>,
    pub surface_state: Option<BlockStateKey>,
    pub surface_runs: Vec<ColumnMaterialRun>,
}

impl VoxelColumnProjection {
    pub fn height_m(&self) -> Option<f64> {
        self.surface_y_exclusive.map(f64::from)
    }
}

impl VoxelChunk {
    /// Derives the old column-oriented surface and contiguous top strata from voxel truth.
    ///
    /// The scan is deliberately read-only: legacy consumers cannot regenerate or mutate voxels
    /// through this adapter.
    pub fn project_column(
        &self,
        block_x: i64,
        block_z: i64,
    ) -> Result<VoxelColumnProjection, VoxelAccessError> {
        let mut surface_y_exclusive = None;
        let mut surface_state = None;
        let mut surface_runs = Vec::new();
        let mut active_state: Option<BlockStateKey> = None;
        let mut run_max_y = 0_i32;
        let mut run_min_y = 0_i32;
        let mut found_surface = false;

        for y in (self.dimension_bounds.min_y..self.dimension_bounds.max_y_exclusive).rev() {
            let state = self.get_block_state(BlockPosition {
                x: block_x,
                y,
                z: block_z,
            })?;

            if !found_surface {
                if state.is_air() {
                    continue;
                }
                found_surface = true;
                surface_y_exclusive = Some(y.saturating_add(1));
                surface_state = Some(state.clone());
                active_state = Some(state);
                run_max_y = y.saturating_add(1);
                run_min_y = y;
                continue;
            }

            if state.is_air() {
                break;
            }

            if active_state.as_ref() == Some(&state) {
                run_min_y = y;
            } else {
                surface_runs.push(ColumnMaterialRun {
                    state: active_state
                        .take()
                        .expect("a surface state starts the first run"),
                    min_y: run_min_y,
                    max_y_exclusive: run_max_y,
                });
                active_state = Some(state);
                run_max_y = y.saturating_add(1);
                run_min_y = y;
            }
        }

        if let Some(state) = active_state {
            surface_runs.push(ColumnMaterialRun {
                state,
                min_y: run_min_y,
                max_y_exclusive: run_max_y,
            });
        }

        Ok(VoxelColumnProjection {
            block_x,
            block_z,
            surface_y_exclusive,
            surface_state,
            surface_runs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::VoxelChunk;
    use crate::voxel::{BlockPosition, BlockStateKey, DimensionBounds};

    #[test]
    fn legacy_height_surface_and_strata_are_derived_from_voxels() {
        let mut chunk = VoxelChunk::new([0, 0], DimensionBounds::new(-16, 32).unwrap()).unwrap();
        for y in 0..4 {
            chunk
                .set_block_state(
                    BlockPosition { x: 3, y, z: 7 },
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                )
                .unwrap();
        }
        for y in 4..6 {
            chunk
                .set_block_state(
                    BlockPosition { x: 3, y, z: 7 },
                    BlockStateKey::simple("minecraft:dirt").unwrap(),
                )
                .unwrap();
        }

        let projection = chunk.project_column(3, 7).unwrap();
        assert_eq!(projection.height_m(), Some(6.0));
        assert_eq!(
            projection.surface_state,
            Some(BlockStateKey::simple("minecraft:dirt").unwrap())
        );
        assert_eq!(projection.surface_runs.len(), 2);
        assert_eq!(projection.surface_runs[0].min_y, 4);
        assert_eq!(projection.surface_runs[0].max_y_exclusive, 6);
        assert_eq!(projection.surface_runs[1].min_y, 0);
        assert_eq!(projection.surface_runs[1].max_y_exclusive, 4);
    }

    #[test]
    fn empty_voxel_column_projects_to_no_surface() {
        let chunk = VoxelChunk::new([0, 0], DimensionBounds::new(-8, 8).unwrap()).unwrap();
        let projection = chunk.project_column(0, 0).unwrap();
        assert_eq!(projection.height_m(), None);
        assert_eq!(projection.surface_state, None);
        assert!(projection.surface_runs.is_empty());
    }
}
