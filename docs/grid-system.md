# Absolute-world 3D grid

The grid is a mathematical coordinate system, not a terrain or placement system. It allocates no cells and does not depend on resident chunks, voxel meshes, entities, or rendering.

## Configuration

The optional grid section in data/engine.json defines:

    {
      "grid": {
        "cell_size_world_units": 0.25,
        "origin_absolute_world_units": [0.0, 0.0, 0.0]
      }
    }

Omitting the section (or either individual field) uses the 0.25-unit cell size and zero absolute origin. The cell size is uniform across X, Y, and Z. It is independent of terrain voxel_size_m. The cell size and origin are validated as finite, and the cell size must be positive.

## Coordinate semantics

- GridCoord is a signed 64-bit integer triple identifying a logical cell. It is not a floating-point position, terrain voxel address, chunk coordinate, or ECS entity ID.
- GridRegionCoord is a separate signed 64-bit address for a coarse spatial region. GridSpec::world_to_region uses the configured absolute grid origin and an explicit region width; region coordinates do not reuse base-cell units.
- world_to_cell applies floor((absolute_position - grid_origin) / cell_size) independently to each axis. The minimum boundary is inclusive and the upper boundary is exclusive: an exact boundary belongs to the cell on its positive side. A position immediately below zero maps to -1.
- cell_min_corner returns the absolute minimum corner of the cell.
- cell_center returns the cell center.
- cell_bounds returns half-open bounds [min, max_exclusive).
- snap_world_position rounds each axis to the nearest lattice point. Half-way ties round away from zero relative to the configured grid origin. This is distinct from containing-cell lookup.
- GridCoord::adjacent moves one cell across one of the six axis-aligned faces and reports signed-integer overflow.

World-space calculations use f64. Cell identity and adjacency use checked i64 arithmetic. Extremely large cell coordinates can exceed f64 spatial resolution; operations that cannot represent a non-zero cell width report WorldPositionPrecisionExhausted rather than returning collapsed bounds or centers.

## Floating origin

The existing world convention remains authoritative: absolute position equals WorldOrigin.0 plus local Transform translation. Use GridSpec::world_to_cell_from_local with the current WorldOrigin.0. Do not persist a cell identity derived from a rebased Transform alone.

Rebasing subtracts the shift from local transforms and adds the same shift to WorldOrigin. The reconstructed absolute position, and therefore its grid coordinate, remains unchanged. Grid coordinates are not rebased or converted through terrain chunk metadata.

## Runtime integration and scope

GridPlugin installs one GridSpec resource from validated engine settings and refreshes it only when RuntimeConfig changes. It creates no entities for empty cells. LOD uses GridRegionCoord for region adjacency while retaining continuous world-space distance and projected-error calculations; it does not snap camera positions or quantize visual LOD thresholds to the 0.25-unit base grid.

This subsystem does not create blocks, placement state, cell entities, terrain data, meshes, colliders, raycasts, or input systems. Existing terrain voxel sizing, chunk streaming, and physics configuration remain separate.
