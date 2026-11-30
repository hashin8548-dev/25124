# Spatially coherent level of detail

The resident-chunk LOD controller evaluates visual error in screen space while retaining the existing world-space distance bands as an upper bound on coarseness.

## Selection

For a perspective camera, projected geometric error is approximated by:

`error_px = error_world × viewport_height_px / (2 × view_depth × tan(vertical_fov / 2))`

The geometric error for each precomputed surface level comes from `streaming.lod_geometry_errors_m` and doubles at each subsequent LOD level, matching the mesh generation policy. The selected level is the coarsest available mesh whose projected error remains within `streaming.lod_max_screen_error_px`. Near/mid/far distance bands still cap the maximum LOD level, and the unload distance remains an outer visibility limit.

LOD bounds, camera position, and body-LOD distances are evaluated in absolute `DVec3` space using `WorldOrigin.0 + local Transform.translation`. This avoids converting large absolute coordinates to local `f32` before determining LOD.

Selection has asymmetric hysteresis: a coarser level must remain below 85% of the pixel-error budget before activation; an active coarse level is retained until its error exceeds 115% of the budget. Changes in selected RuntimeConfig clear this transient selection state.

## Spatial continuity

Each resident chunk center maps to a `GridRegionCoord` using `GridSpec::world_to_region`. The effective region width is the greater of `streaming.lod_region_size_world_units` and the largest authored or resident chunk extent, so adjacent chunks of different dimensions still land in adjacent or shared region coordinates. All chunks assigned to one region use that region's most detailed requested level. A neighbour propagation pass then refines coarse neighbours until face-adjacent regions differ by at most one level.

Region coordinates provide spatial grouping only. They do not snap the camera, alter terrain voxels, or quantize the screen-space error calculation. The 0.25-unit base cell size remains independent of voxel size, chunk dimensions, and the selected LOD region width.

## Mesh transitions and safety

The surface mesher keeps chunk-edge samples, side walls, and material boundaries exact while simplifying eligible top surfaces. Neighbour constraints reduce abrupt level changes without cross-fading unrelated mesh topologies. No attempt is made to morph vertices across meshes without a guaranteed vertex correspondence.

LOD remains render-only. Physics colliders are unchanged, and damaged chunks continue to use their exact per-cell fallback visuals rather than stale static snapshots.

## Configuration

- `lod_max_screen_error_px`: positive pixel error threshold, default 2.0; valid range 0.25–8.
- `lod_region_size_world_units`: coarse spatial region width, default 32.0; valid range 0.25–4096.
- `lod_geometry_errors_m`: existing Performance/Balanced/Quality world-space error profiles.
- `lod_near_distance_chunks`, `lod_mid_distance_chunks`, `lod_far_distance_chunks`, and `lod_visibility_distance_chunks`: existing distance caps and visibility range.

Older engine configurations omit the new fields safely and receive defaults.
