# Absolute-world 3D grid

The grid is a mathematical coordinate system, not a terrain or placement system. It allocates no cells and does not depend on resident chunks, voxel meshes, entities, or rendering.

## Configuration

The optional grid section in data/engine.json defines:

    {
      "grid": {
        "cell_size_world_units": 1.0,
        "origin_absolute_world_units": [0.0, 0.0, 0.0]
      }
    }

Omitting the section (or either individual field) uses a 1-unit cell size and zero absolute origin. The cell size is uniform across X, Y, and Z. With the engine's current 1 metre per world unit, one grid unit is one metre. Natural terrain requires this 1 m grid so its XZ samples match the 1-block scale used by Minecraft and Big Globe.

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

GridPlugin installs one GridSpec resource from validated engine settings and refreshes it only when RuntimeConfig changes. It creates no entities for empty cells. LOD uses GridRegionCoord for region adjacency while retaining continuous world-space distance and projected-error calculations; it does not snap camera positions or quantize visual LOD thresholds to the base grid.

The natural-terrain chunk remains 128 × 128 horizontal cells, now covering 128 m × 128 m. Its heightfield and block overlays remain continuous surface data. The 1 m grid does not introduce voxel terrain or per-cell ECS entities. Terrain vertical resolution, block-layer thickness, liquid solver resolution, and rigid-body collider detail remain separate concepts.

The grid subsystem does not create blocks, placement state, cell entities, terrain data, meshes, colliders, raycasts, or input systems. It supplies shared absolute-world coordinate semantics to systems that explicitly consume it.

## Big Globe source-field lattice contract

The optional Big Globe climate/snow adjunct samples the existing 1 m absolute-world XZ lattice; it does not allocate another grid or chunk lifecycle. Source coordinates are signed 32-bit integers and source cell coordinates use floor division with non-negative remainders, including at negative positions. Exact lattice points and exact X/Z grid lines are distinct sampling branches from interior XY interpolation.

Each configured grid layer carries a full source AutoCodec path ending in .salt plus an explicit precomputed 64-bit seed_salt. The world manifest records all 74 salts, and configuration validation recomputes each salt by permuting Java UTF-16 object-member code units and signed array indices through the Big Globe Stafford Permuter. A layer reorder or local schema rearrangement therefore cannot silently change the source field salt. Smooth layers use source smoothstep fractional coordinates; cubic layers use the source four-sample polynomial. The extracted AbstractGrid2D.getValue(long,int,int) bytecode XORs the grid salt before coordinate branching, including exact lattice points and both one-dimensional grid-line paths. The bulk-X method also applies salt before sampling. Permuter.toUniformDouble uses JVM lshr by 10 (signed arithmetic shift) and 2^-53; do not substitute toPositiveDouble's lushr-by-11 conversion.
