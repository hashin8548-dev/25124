//! Read-only support-aware surface sampling over canonical VoxelTerrain regions.
//!
//! A surface is an occupied block with air directly above it. Multiple surfaces may exist in
//! one X/Z column (for example, cave floors beneath overhangs); the query returns the highest
//! exposed surface that satisfies the caller's canonical support predicate.

use crate::voxel::{
    BlockPosition, BlockStateKey, BlockStateRegistry, BlockSupportRule, SECTION_EDGE,
    VoxelChunkRegion, block_chunk_address,
};

/// One support surface and the adjacent cell where a supported plant/block may be considered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelSurfaceSample {
    /// Absolute block coordinate occupied by the support state.
    pub support_position: BlockPosition,
    /// The immediately adjacent air cell above the support block.
    pub placement_position: BlockPosition,
    /// Canonical state read from the immutable region.
    pub support_state: BlockStateKey,
    /// Source-chunk owner for both positions.
    pub source_chunk_coord: [i64; 2],
    /// Revision of the source chunk captured with this sample.
    pub source_chunk_revision: u64,
}

/// Result of querying one absolute X/Z column.
///
/// Unavailable means the source chunk is not owned by the supplied region. A read-only halo
/// chunk is deliberately insufficient for placement ownership. NoSupportedSurface is a
/// complete owned-column result, not a synonym for missing or unloaded data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoxelSurfaceQueryResult {
    Supported(VoxelSurfaceSample),
    NoSupportedSurface,
    Unavailable { source_chunk_coord: [i64; 2] },
}

/// Finds the highest exposed, supported block in one canonical X/Z column.
///
/// The query is read-only. It consumes an immutable, already-coherent region snapshot and does
/// not register blocks, write an edit ledger, place vegetation, or invent biome/climate data.
/// support_rule is the prospective block's existing support contract; None is rejected because
/// "no support requirement" is not a substrate classification.
///
/// Only top-facing surfaces are considered. Allocated sparse sections are visited from high to
/// low Y, so work is proportional to stored sections rather than the full dimension height.
/// Requiring air directly above each support block also allows cave floors and shelves beneath
/// overhangs to be discovered.
pub fn sample_supported_surface_column(
    region: &VoxelChunkRegion,
    registry: &BlockStateRegistry,
    x: i64,
    z: i64,
    support_rule: &BlockSupportRule,
) -> Result<VoxelSurfaceQueryResult, String> {
    if support_rule.is_none() {
        return Err("surface query requires an explicit non-none support rule".to_owned());
    }
    // The canonical evaluator validates structure and registry references before its air fast path.
    // Evaluate against air solely as a preflight; support predicates must not select air.
    let air_state = BlockStateKey::air();
    let air_definition = registry
        .definition(&air_state.block_id)
        .ok_or_else(|| "canonical air block is missing from the voxel registry".to_owned())?;
    support_rule.is_satisfied_by(&air_state, air_definition, registry)?;

    let address = block_chunk_address(x, z);
    let source_chunk_coord = [address.chunk_x, address.chunk_z];
    let Some(source_chunk) = region.source_chunk(source_chunk_coord) else {
        return Ok(VoxelSurfaceQueryResult::Unavailable { source_chunk_coord });
    };
    let source_chunk_revision = source_chunk.chunk_revision();

    // The placement cell must remain inside the dimension.
    let Some(last_support_y) = region.dimension_bounds.max_y_exclusive.checked_sub(2) else {
        return Ok(VoxelSurfaceQueryResult::NoSupportedSurface);
    };
    if last_support_y < region.dimension_bounds.min_y {
        return Ok(VoxelSurfaceQueryResult::NoSupportedSurface);
    }

    for &section_y in source_chunk.sections().keys().rev() {
        let section_base_y = section_y
            .checked_mul(SECTION_EDGE)
            .ok_or_else(|| format!("surface section {section_y} overflows block Y"))?;

        for local_y in (0..SECTION_EDGE).rev() {
            let y = section_base_y
                .checked_add(local_y)
                .ok_or_else(|| format!("surface section {section_y} block Y overflows"))?;
            if y < region.dimension_bounds.min_y || y > last_support_y {
                continue;
            }

            let support_position = BlockPosition { x, y, z };
            let Some(support_state) =
                region
                    .get_block_state_ref(support_position)
                    .map_err(|error| {
                        format!("could not read surface support at {support_position:?}: {error}")
                    })?
            else {
                continue;
            };

            let placement_y = y
                .checked_add(1)
                .ok_or_else(|| "surface placement Y coordinate overflowed".to_owned())?;
            let placement_position = BlockPosition {
                x,
                y: placement_y,
                z,
            };
            if region
                .get_block_state_ref(placement_position)
                .map_err(|error| {
                    format!(
                        "could not read surface placement cell at {placement_position:?}: {error}"
                    )
                })?
                .is_some()
            {
                continue;
            }

            let canonical_state = registry
                .canonicalize(support_state)
                .map_err(|error| {
                    format!(
                        "surface support state '{}' at {support_position:?} is not registered/canonical: {error}",
                        support_state.block_id
                    )
                })?;
            if canonical_state != *support_state {
                return Err(format!(
                    "surface support state at {support_position:?} is not in canonical registry form"
                ));
            }
            let support_definition = registry
                .definition(&support_state.block_id)
                .ok_or_else(|| {
                    format!(
                        "surface support block '{}' at {support_position:?} has no registered definition",
                        support_state.block_id
                    )
                })?;

            if support_rule.is_satisfied_by(support_state, support_definition, registry)? {
                return Ok(VoxelSurfaceQueryResult::Supported(VoxelSurfaceSample {
                    support_position,
                    placement_position,
                    support_state: support_state.clone(),
                    source_chunk_coord,
                    source_chunk_revision,
                }));
            }
        }
    }

    Ok(VoxelSurfaceQueryResult::NoSupportedSurface)
}

#[cfg(test)]
mod tests {
    use super::{VoxelSurfaceQueryResult, sample_supported_surface_column};
    use crate::voxel::{
        BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry, BlockSupportRule,
        DimensionBounds, NamespacedId, VoxelChunk, VoxelChunkRegion, block_chunk_address,
    };

    fn support_registry() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        for id in ["minecraft:dirt", "minecraft:stone", "minecraft:farmland"] {
            registry
                .register(BlockStateDefinition::full_cube(id).unwrap())
                .unwrap();
        }
        registry
            .register_block_tag(
                NamespacedId::parse("minecraft:dirt").unwrap(),
                [NamespacedId::parse("minecraft:dirt").unwrap()],
            )
            .unwrap();
        registry
    }

    fn flower_support_rule() -> BlockSupportRule {
        BlockSupportRule::AnyOf {
            rules: vec![
                BlockSupportRule::BlockTag {
                    tag: NamespacedId::parse("minecraft:dirt").unwrap(),
                },
                BlockSupportRule::BlockIds {
                    ids: vec![NamespacedId::parse("minecraft:farmland").unwrap()],
                },
            ],
        }
    }

    fn region_with_blocks(
        source_chunk_origin: [i64; 2],
        blocks: &[(BlockPosition, &str)],
        boundary_coords: &[[i64; 2]],
    ) -> VoxelChunkRegion {
        let bounds = DimensionBounds::new(-8, 32).unwrap();
        let mut chunks = Vec::with_capacity(64);
        for dz in 0..8_i64 {
            for dx in 0..8_i64 {
                chunks.push(
                    VoxelChunk::new(
                        [source_chunk_origin[0] + dx, source_chunk_origin[1] + dz],
                        bounds,
                    )
                    .unwrap(),
                );
            }
        }

        for (position, block_id) in blocks {
            let address = block_chunk_address(position.x, position.z);
            let chunk_coord = [address.chunk_x, address.chunk_z];
            let chunk = chunks
                .iter_mut()
                .find(|chunk| chunk.chunk_coord == chunk_coord)
                .expect("test block must be inside the region's owned source chunks");
            chunk
                .set_block_state(*position, BlockStateKey::simple(block_id).unwrap())
                .unwrap();
        }

        let region_coord = [
            source_chunk_origin[0].div_euclid(8),
            source_chunk_origin[1].div_euclid(8),
        ];
        let region = VoxelChunkRegion::new(region_coord, source_chunk_origin, chunks).unwrap();
        if boundary_coords.is_empty() {
            region
        } else {
            let boundary = boundary_coords
                .iter()
                .copied()
                .map(|coord| VoxelChunk::new(coord, bounds).unwrap());
            region.with_boundary_chunks(boundary).unwrap()
        }
    }

    #[test]
    fn finds_cave_floor_under_overhang_and_returns_source_revision() {
        let registry = support_registry();
        let region = region_with_blocks(
            [0, 0],
            &[
                (BlockPosition { x: 3, y: 4, z: 5 }, "minecraft:dirt"),
                (BlockPosition { x: 3, y: 9, z: 5 }, "minecraft:stone"),
            ],
            &[],
        );

        let result =
            sample_supported_surface_column(&region, &registry, 3, 5, &flower_support_rule())
                .unwrap();

        let VoxelSurfaceQueryResult::Supported(sample) = result else {
            panic!("expected the exposed Dirt cave floor to satisfy the flower support rule");
        };
        assert_eq!(sample.support_position, BlockPosition { x: 3, y: 4, z: 5 });
        assert_eq!(
            sample.placement_position,
            BlockPosition { x: 3, y: 5, z: 5 }
        );
        assert_eq!(
            sample.support_state,
            BlockStateKey::simple("minecraft:dirt").unwrap()
        );
        assert_eq!(sample.source_chunk_coord, [0, 0]);
        assert_eq!(sample.source_chunk_revision, 2);
    }

    #[test]
    fn does_not_select_dirt_buried_under_an_unsupported_surface_block() {
        let registry = support_registry();
        let region = region_with_blocks(
            [0, 0],
            &[
                (BlockPosition { x: 3, y: 4, z: 5 }, "minecraft:dirt"),
                (BlockPosition { x: 3, y: 5, z: 5 }, "minecraft:stone"),
            ],
            &[],
        );

        assert_eq!(
            sample_supported_surface_column(&region, &registry, 3, 5, &flower_support_rule(),)
                .unwrap(),
            VoxelSurfaceQueryResult::NoSupportedSurface
        );
    }

    #[test]
    fn empty_owned_column_returns_no_supported_surface() {
        let registry = support_registry();
        let region = region_with_blocks([0, 0], &[], &[]);

        assert_eq!(
            sample_supported_surface_column(&region, &registry, 3, 5, &flower_support_rule())
                .unwrap(),
            VoxelSurfaceQueryResult::NoSupportedSurface
        );
    }

    #[test]
    fn accepts_the_farmland_branch_of_the_existing_composite_support_rule() {
        let registry = support_registry();
        let region = region_with_blocks(
            [0, 0],
            &[(BlockPosition { x: 3, y: 4, z: 5 }, "minecraft:farmland")],
            &[],
        );

        let result =
            sample_supported_surface_column(&region, &registry, 3, 5, &flower_support_rule())
                .unwrap();
        let VoxelSurfaceQueryResult::Supported(sample) = result else {
            panic!("expected the Farmland ID branch to match");
        };
        assert_eq!(
            sample.support_state.block_id,
            NamespacedId::parse("minecraft:farmland").unwrap()
        );
    }

    #[test]
    fn does_not_treat_a_loaded_boundary_halo_chunk_as_owned_surface_data() {
        let registry = support_registry();
        let bounds = DimensionBounds::new(-8, 32).unwrap();
        let base = region_with_blocks([0, 0], &[], &[]);
        let mut halo = VoxelChunk::new([8, 0], bounds).unwrap();
        halo.set_block_state(
            BlockPosition { x: 128, y: 4, z: 4 },
            BlockStateKey::simple("minecraft:dirt").unwrap(),
        )
        .unwrap();
        let region = base.with_boundary_chunks([halo]).unwrap();

        assert_eq!(
            sample_supported_surface_column(&region, &registry, 128, 4, &flower_support_rule(),)
                .unwrap(),
            VoxelSurfaceQueryResult::Unavailable {
                source_chunk_coord: [8, 0],
            }
        );
    }

    #[test]
    fn invalid_support_references_fail_even_when_the_column_is_empty() {
        let registry = BlockStateRegistry::new();
        let region = region_with_blocks([0, 0], &[], &[]);
        let rule = BlockSupportRule::BlockTag {
            tag: NamespacedId::parse("minecraft:missing_tag").unwrap(),
        };

        let error = sample_supported_surface_column(&region, &registry, 3, 5, &rule).unwrap_err();
        assert!(error.contains("not registered"));
    }

    #[test]
    fn unregistered_exposed_world_states_fail_closed() {
        let registry = support_registry();
        let region = region_with_blocks(
            [0, 0],
            &[(BlockPosition { x: 3, y: 4, z: 5 }, "test:unknown_soil")],
            &[],
        );

        let error =
            sample_supported_surface_column(&region, &registry, 3, 5, &flower_support_rule())
                .unwrap_err();
        assert!(error.contains("test:unknown_soil"));
        assert!(error.contains("not registered"));
    }

    #[test]
    fn uses_euclidean_chunk_ownership_for_negative_world_coordinates() {
        let registry = support_registry();
        let region = region_with_blocks(
            [-8, 0],
            &[(BlockPosition { x: -1, y: 7, z: 0 }, "minecraft:dirt")],
            &[],
        );
        let address = block_chunk_address(-1, 0);
        assert_eq!([address.chunk_x, address.chunk_z], [-1, 0]);

        let result =
            sample_supported_surface_column(&region, &registry, -1, 0, &flower_support_rule())
                .unwrap();
        let VoxelSurfaceQueryResult::Supported(sample) = result else {
            panic!("expected negative-coordinate Dirt surface");
        };
        assert_eq!(sample.source_chunk_coord, [-1, 0]);
        assert_eq!(sample.support_position, BlockPosition { x: -1, y: 7, z: 0 });
    }

    #[test]
    fn uses_euclidean_chunk_ownership_for_negative_z_coordinates() {
        let registry = support_registry();
        let region = region_with_blocks(
            [0, -8],
            &[(BlockPosition { x: 3, y: 7, z: -1 }, "minecraft:dirt")],
            &[],
        );
        let address = block_chunk_address(3, -1);
        assert_eq!([address.chunk_x, address.chunk_z], [0, -1]);

        let result =
            sample_supported_surface_column(&region, &registry, 3, -1, &flower_support_rule())
                .unwrap();
        let VoxelSurfaceQueryResult::Supported(sample) = result else {
            panic!("expected negative-Z Dirt surface");
        };
        assert_eq!(sample.source_chunk_coord, [0, -1]);
        assert_eq!(sample.support_position, BlockPosition { x: 3, y: 7, z: -1 });
    }

    #[test]
    fn rejects_no_support_policy_and_cells_without_room_for_placement() {
        let registry = support_registry();
        let region = region_with_blocks(
            [0, 0],
            &[(BlockPosition { x: 3, y: 31, z: 5 }, "minecraft:dirt")],
            &[],
        );

        assert!(
            sample_supported_surface_column(&region, &registry, 3, 5, &BlockSupportRule::None,)
                .unwrap_err()
                .contains("non-none")
        );
        assert_eq!(
            sample_supported_surface_column(&region, &registry, 3, 5, &flower_support_rule(),)
                .unwrap(),
            VoxelSurfaceQueryResult::NoSupportedSurface
        );
    }
}
