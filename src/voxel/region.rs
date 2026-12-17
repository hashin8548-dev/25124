use std::collections::{BTreeMap, BTreeSet};

use super::{
    BlockPosition, BlockStateKey, DimensionBounds, SOURCE_CHUNK_EDGE, VoxelAccessError, VoxelChunk,
    block_chunk_address,
};

pub const SOURCE_CHUNKS_PER_TERRAIN_REGION: i64 = 8;
pub const SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA: usize =
    (SOURCE_CHUNKS_PER_TERRAIN_REGION as usize) * (SOURCE_CHUNKS_PER_TERRAIN_REGION as usize);

/// A complete 128 m × 128 m streamed terrain tile, represented by its 8 × 8 source chunks.
///
/// The region is only an aggregation/indexing boundary. Source chunk coordinates remain
/// authoritative for ownership, section addressing and cross-chunk neighbor queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelChunkRegion {
    pub terrain_coord: [i64; 2],
    /// Absolute source chunk coordinate at this 128 m tile's minimum X/Z corner.
    pub source_chunk_origin: [i64; 2],
    pub dimension_bounds: DimensionBounds,
    /// The 64 source chunks owned by this 128 m terrain tile.
    chunks: BTreeMap<[i64; 2], VoxelChunk>,
    /// Optional one-source-chunk halo from adjacent regions; never emitted or collision-owned here.
    boundary_chunks: BTreeMap<[i64; 2], VoxelChunk>,
}

impl VoxelChunkRegion {
    pub fn new(
        terrain_coord: [i64; 2],
        source_chunk_origin: [i64; 2],
        chunks: impl IntoIterator<Item = VoxelChunk>,
    ) -> Result<Self, String> {
        let start_x = source_chunk_origin[0];
        let start_z = source_chunk_origin[1];
        if start_x.rem_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION) != 0
            || start_z.rem_euclid(SOURCE_CHUNKS_PER_TERRAIN_REGION) != 0
        {
            return Err(format!(
                "128 m terrain region source origin {source_chunk_origin:?} is not aligned to an 8×8 source-chunk region"
            ));
        }
        start_x
            .checked_add(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .ok_or_else(|| "terrain region X source-chunk extent overflows".to_owned())?;
        start_z
            .checked_add(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .ok_or_else(|| "terrain region Z source-chunk extent overflows".to_owned())?;

        let mut by_coord = BTreeMap::new();
        let mut dimension_bounds = None;
        for chunk in chunks {
            chunk.validate()?;
            if let Some(existing) = dimension_bounds {
                if existing != chunk.dimension_bounds {
                    return Err(format!(
                        "voxel source chunk {:?} has dimension bounds {:?}, expected {:?}",
                        chunk.chunk_coord, chunk.dimension_bounds, existing
                    ));
                }
            } else {
                dimension_bounds = Some(chunk.dimension_bounds);
            }

            let [chunk_x, chunk_z] = chunk.chunk_coord;
            let in_region = (start_x..start_x + SOURCE_CHUNKS_PER_TERRAIN_REGION)
                .contains(&chunk_x)
                && (start_z..start_z + SOURCE_CHUNKS_PER_TERRAIN_REGION).contains(&chunk_z);
            if !in_region {
                return Err(format!(
                    "source chunk {:?} is not owned by terrain region {terrain_coord:?}",
                    chunk.chunk_coord
                ));
            }
            if by_coord.insert(chunk.chunk_coord, chunk).is_some() {
                return Err(format!(
                    "duplicate source chunk ownership inside terrain region {terrain_coord:?}"
                ));
            }
        }

        let dimension_bounds =
            dimension_bounds.ok_or_else(|| "a voxel terrain region cannot be empty".to_owned())?;
        if by_coord.len() != SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA {
            return Err(format!(
                "terrain region {terrain_coord:?} requires exactly {} source chunks, received {}",
                SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA,
                by_coord.len()
            ));
        }

        for chunk_z in start_z..start_z + SOURCE_CHUNKS_PER_TERRAIN_REGION {
            for chunk_x in start_x..start_x + SOURCE_CHUNKS_PER_TERRAIN_REGION {
                if !by_coord.contains_key(&[chunk_x, chunk_z]) {
                    return Err(format!(
                        "terrain region {terrain_coord:?} is missing source chunk [{chunk_x}, {chunk_z}]"
                    ));
                }
            }
        }

        Ok(Self {
            terrain_coord,
            source_chunk_origin,
            dimension_bounds,
            chunks: by_coord,
            boundary_chunks: BTreeMap::new(),
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        self.dimension_bounds.validate()?;
        if self.chunks.len() != SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA {
            return Err(format!(
                "terrain region has {} source chunks; expected {}",
                self.chunks.len(),
                SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA
            ));
        }
        let rebuilt = Self::new(
            self.terrain_coord,
            self.source_chunk_origin,
            self.chunks.values().cloned(),
        )?;
        if rebuilt.dimension_bounds != self.dimension_bounds {
            return Err(
                "terrain region dimension bounds do not match its source chunks".to_owned(),
            );
        }

        let start_x = self.source_chunk_origin[0];
        let start_z = self.source_chunk_origin[1];
        let end_x = start_x + SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let end_z = start_z + SOURCE_CHUNKS_PER_TERRAIN_REGION;
        let min_x = start_x.saturating_sub(1);
        let min_z = start_z.saturating_sub(1);
        for (&[chunk_x, chunk_z], chunk) in &self.boundary_chunks {
            chunk.validate()?;
            if chunk.dimension_bounds != self.dimension_bounds {
                return Err(format!(
                    "boundary source chunk {:?} has different dimension bounds",
                    chunk.chunk_coord
                ));
            }
            let in_expanded_region =
                (min_x..=end_x).contains(&chunk_x) && (min_z..=end_z).contains(&chunk_z);
            let in_owned_region =
                (start_x..end_x).contains(&chunk_x) && (start_z..end_z).contains(&chunk_z);
            if !in_expanded_region || in_owned_region {
                return Err(format!(
                    "boundary source chunk {:?} lies outside the one-chunk neighbour halo",
                    chunk.chunk_coord
                ));
            }
        }
        Ok(())
    }

    /// Adds neighbouring source chunks strictly as read-only face-culling context.
    /// These chunks are never returned by source_chunks() and never become region collision owners.
    pub fn with_boundary_chunks(
        mut self,
        chunks: impl IntoIterator<Item = VoxelChunk>,
    ) -> Result<Self, String> {
        let start_x = self.source_chunk_origin[0];
        let start_z = self.source_chunk_origin[1];
        let end_x = start_x
            .checked_add(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .ok_or_else(|| "terrain region X source-chunk extent overflows".to_owned())?;
        let end_z = start_z
            .checked_add(SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .ok_or_else(|| "terrain region Z source-chunk extent overflows".to_owned())?;
        let min_x = start_x.saturating_sub(1);
        let min_z = start_z.saturating_sub(1);

        let mut boundary = BTreeMap::new();
        for chunk in chunks {
            chunk.validate()?;
            if chunk.dimension_bounds != self.dimension_bounds {
                return Err(format!(
                    "boundary source chunk {:?} has dimension bounds {:?}, expected {:?}",
                    chunk.chunk_coord, chunk.dimension_bounds, self.dimension_bounds
                ));
            }
            let [chunk_x, chunk_z] = chunk.chunk_coord;
            let in_expanded_region =
                (min_x..=end_x).contains(&chunk_x) && (min_z..=end_z).contains(&chunk_z);
            let in_owned_region =
                (start_x..end_x).contains(&chunk_x) && (start_z..end_z).contains(&chunk_z);
            if !in_expanded_region || in_owned_region {
                return Err(format!(
                    "boundary source chunk {:?} is not in the one-chunk halo around region {:?}",
                    chunk.chunk_coord, self.terrain_coord
                ));
            }
            if boundary.insert(chunk.chunk_coord, chunk).is_some() {
                return Err("duplicate source chunk in terrain region boundary halo".to_owned());
            }
        }

        self.boundary_chunks = boundary;
        self.validate()?;
        Ok(self)
    }

    pub fn boundary_chunk_count(&self) -> usize {
        self.boundary_chunks.len()
    }

    /// Returns only source chunks owned by this terrain region, never halo copies.
    pub fn source_chunk(&self, chunk_coord: [i64; 2]) -> Option<&VoxelChunk> {
        self.chunks.get(&chunk_coord)
    }

    /// Returns a copy-on-write region with one owned source chunk replaced.
    /// Boundary halo chunks remain read-only and are not modified by this operation.
    pub fn with_replaced_source_chunk(&self, chunk: VoxelChunk) -> Result<Self, String> {
        self.with_replaced_chunks([chunk], std::iter::empty())
    }

    /// Returns a copy-on-write region with one read-only culling-halo chunk replaced.
    /// Boundary chunks remain outside source ownership and are never returned by source_chunks().
    pub fn with_replaced_boundary_chunk(&self, chunk: VoxelChunk) -> Result<Self, String> {
        self.with_replaced_chunks(std::iter::empty(), [chunk])
    }

    /// Batch replacement validates and clones the aggregate region once. This is the preferred
    /// path for edit replay, where one streamed region may contain changes in many source chunks.
    pub fn with_replaced_chunks(
        &self,
        source_chunks: impl IntoIterator<Item = VoxelChunk>,
        boundary_chunks: impl IntoIterator<Item = VoxelChunk>,
    ) -> Result<Self, String> {
        let mut replacement = self.clone();
        let mut seen_source = BTreeSet::new();
        for chunk in source_chunks {
            let coord = chunk.chunk_coord;
            if !self.contains_source_chunk(coord) {
                return Err(format!(
                    "source chunk {coord:?} is not owned by terrain region {:?}",
                    self.terrain_coord
                ));
            }
            if !seen_source.insert(coord) {
                return Err(format!("duplicate replacement source chunk {coord:?}"));
            }
            if chunk.dimension_bounds != self.dimension_bounds {
                return Err(format!(
                    "replacement source chunk {coord:?} has dimension bounds {:?}, expected {:?}",
                    chunk.dimension_bounds, self.dimension_bounds
                ));
            }
            replacement.chunks.insert(coord, chunk);
        }

        let mut seen_boundary = BTreeSet::new();
        for chunk in boundary_chunks {
            let coord = chunk.chunk_coord;
            if !self.boundary_chunks.contains_key(&coord) {
                return Err(format!(
                    "source chunk {coord:?} is not present in terrain region {:?}'s boundary halo",
                    self.terrain_coord
                ));
            }
            if !seen_boundary.insert(coord) {
                return Err(format!("duplicate replacement boundary chunk {coord:?}"));
            }
            if chunk.dimension_bounds != self.dimension_bounds {
                return Err(format!(
                    "replacement boundary chunk {coord:?} has dimension bounds {:?}, expected {:?}",
                    chunk.dimension_bounds, self.dimension_bounds
                ));
            }
            replacement.boundary_chunks.insert(coord, chunk);
        }

        replacement.validate()?;
        Ok(replacement)
    }

    pub fn source_chunks(&self) -> impl Iterator<Item = &VoxelChunk> {
        self.chunks.values()
    }

    /// Read-only neighbors used for boundary face visibility. These chunks are never owned
    /// or emitted by this region.
    pub fn boundary_chunks(&self) -> impl Iterator<Item = &VoxelChunk> {
        self.boundary_chunks.values()
    }

    pub fn source_chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Returns None when the position is outside the owning dimension, its source chunk is
    /// neither owned nor present in the read-only halo, or the addressed section is absent (air).
    /// Direct VoxelChunk access remains strict and reports out-of-dimension coordinates.
    pub fn get_block_state(
        &self,
        position: BlockPosition,
    ) -> Result<Option<BlockStateKey>, VoxelAccessError> {
        // Positions beyond the world-owned vertical dimension have no voxel state. Treat them
        // as exterior air for neighborhood/face queries, while VoxelChunk's direct access API
        // continues to reject out-of-dimension reads and writes explicitly.
        if !self.dimension_bounds.contains(position.y) {
            return Ok(None);
        }
        let address = block_chunk_address(position.x, position.z);
        let coord = [address.chunk_x, address.chunk_z];
        let Some(chunk) = self
            .chunks
            .get(&coord)
            .or_else(|| self.boundary_chunks.get(&coord))
        else {
            return Ok(None);
        };
        chunk.get_block_state(position).map(Some)
    }

    /// Borrow the canonical state for hot render/collision neighbor queries without cloning
    /// namespaced IDs and state properties for every face.
    pub fn get_block_state_ref(
        &self,
        position: BlockPosition,
    ) -> Result<Option<&BlockStateKey>, VoxelAccessError> {
        if !self.dimension_bounds.contains(position.y) {
            return Ok(None);
        }
        let address = block_chunk_address(position.x, position.z);
        let coord = [address.chunk_x, address.chunk_z];
        let Some(chunk) = self
            .chunks
            .get(&coord)
            .or_else(|| self.boundary_chunks.get(&coord))
        else {
            return Ok(None);
        };
        chunk.get_block_state_ref(position)
    }

    pub fn contains_source_chunk(&self, chunk_coord: [i64; 2]) -> bool {
        self.chunks.contains_key(&chunk_coord)
    }

    pub fn block_origin_of_source_chunk(chunk_coord: [i64; 2]) -> Result<[i64; 2], String> {
        Ok([
            chunk_coord[0]
                .checked_mul(SOURCE_CHUNK_EDGE)
                .ok_or_else(|| "source chunk X origin overflows block coordinates".to_owned())?,
            chunk_coord[1]
                .checked_mul(SOURCE_CHUNK_EDGE)
                .ok_or_else(|| "source chunk Z origin overflows block coordinates".to_owned())?,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::{SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA, VoxelChunkRegion};
    use crate::voxel::{BlockPosition, BlockStateKey, DimensionBounds, VoxelChunk};

    fn fixture_region(terrain_coord: [i64; 2]) -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let start_x = terrain_coord[0] * 8;
        let start_z = terrain_coord[1] * 8;
        let chunks = (0..8)
            .flat_map(|z| {
                (0..8).map(move |x| VoxelChunk::new([start_x + x, start_z + z], bounds).unwrap())
            })
            .collect::<Vec<_>>();
        VoxelChunkRegion::new(terrain_coord, [start_x, start_z], chunks).unwrap()
    }

    #[test]
    fn one_hundred_twenty_eight_metre_tile_has_exactly_sixty_four_source_owners() {
        let region = fixture_region([0, 0]);
        assert_eq!(
            region.source_chunk_count(),
            SOURCE_CHUNKS_PER_TERRAIN_REGION_AREA
        );
        for z in 0..8 {
            for x in 0..8 {
                assert!(region.contains_source_chunk([x, z]));
            }
        }
    }

    #[test]
    fn duplicate_missing_and_foreign_chunk_ownership_are_rejected() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let mut duplicate = chunks.clone();
        duplicate.pop();
        duplicate.push(chunks[0].clone());
        assert!(VoxelChunkRegion::new([0, 0], [0, 0], duplicate).is_err());

        let mut missing = chunks.clone();
        missing.pop();
        assert!(VoxelChunkRegion::new([0, 0], [0, 0], missing).is_err());

        let mut foreign = chunks;
        foreign[0] = VoxelChunk::new([8, 0], bounds).unwrap();
        assert!(VoxelChunkRegion::new([0, 0], [0, 0], foreign).is_err());
    }

    #[test]
    fn adjacent_source_chunks_share_one_authoritative_neighbor_lookup() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let registry = {
            let mut registry = crate::voxel::BlockStateRegistry::new();
            registry
                .register(crate::voxel::BlockStateDefinition::full_cube("minecraft:stone").unwrap())
                .unwrap();
            registry
        };

        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 15, y: 20, z: 4 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        chunks[1]
            .set_block_state_registered(
                BlockPosition { x: 16, y: 20, z: 4 },
                BlockStateKey::simple("minecraft:stone").unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();

        assert_eq!(
            region
                .get_block_state(BlockPosition { x: 15, y: 20, z: 4 })
                .unwrap(),
            Some(BlockStateKey::simple("minecraft:stone").unwrap())
        );
        assert_eq!(
            region
                .get_block_state(BlockPosition { x: 16, y: 20, z: 4 })
                .unwrap(),
            Some(BlockStateKey::simple("minecraft:stone").unwrap())
        );
        assert_eq!(
            region
                .get_block_state(BlockPosition { x: 17, y: 20, z: 4 })
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(region.source_chunk([0, 0]).unwrap().chunk_revision(), 1);
        assert_eq!(region.source_chunk([1, 0]).unwrap().chunk_revision(), 1);
    }

    #[test]
    fn negative_outer_regions_keep_eight_by_eight_source_ownership() {
        let region = fixture_region([-1, -2]);
        assert_eq!(region.source_chunk_origin, [-8, -16]);
        assert!(region.contains_source_chunk([-8, -16]));
        assert!(region.contains_source_chunk([-1, -9]));
        assert!(!region.contains_source_chunk([0, -9]));
        assert_eq!(
            region
                .get_block_state(BlockPosition {
                    x: -1,
                    y: 0,
                    z: -145
                })
                .unwrap(),
            Some(BlockStateKey::air())
        );
        assert_eq!(
            region
                .get_block_state(BlockPosition {
                    x: 0,
                    y: 0,
                    z: -145
                })
                .unwrap(),
            None
        );
    }

    #[test]
    fn neighborhood_queries_treat_outside_dimension_as_exterior_air() {
        let region = fixture_region([0, 0]);

        assert_eq!(
            region
                .get_block_state(BlockPosition { x: 4, y: -65, z: 4 })
                .unwrap(),
            None
        );
        assert_eq!(
            region
                .get_block_state(BlockPosition { x: 4, y: 320, z: 4 })
                .unwrap(),
            None
        );

        // Direct source-chunk access still rejects these coordinates: the relaxed semantics
        // apply only to neighborhood reads used for culling external faces.
        let chunk = region.source_chunk([0, 0]).unwrap();
        assert!(
            chunk
                .get_block_state(BlockPosition { x: 4, y: -65, z: 4 })
                .is_err()
        );
        assert!(
            chunk
                .get_block_state(BlockPosition { x: 4, y: 320, z: 4 })
                .is_err()
        );
    }

    #[test]
    fn absolute_source_origin_is_explicit_and_must_be_128_metre_aligned() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([104 + x, -24 + z], bounds).unwrap()))
            .collect::<Vec<_>>();
        let region = VoxelChunkRegion::new([4, -1], [104, -24], chunks).unwrap();
        assert_eq!(region.terrain_coord, [4, -1]);
        assert_eq!(region.source_chunk_origin, [104, -24]);
    }
}
