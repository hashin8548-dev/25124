# Natural terrain and material model

## Big Globe reference investigation

The supplied Big Globe 3.12.0 archive was inspected beyond its README and screenshots. The investigation included the overworld preset and biome-layout JSON under `data/bigglobe/worldgen`, plus the corresponding implementation classes for `CubicGrid`, `SmoothGrid`, `WorleyGrid`, `ErosionGrid2D`, and scripted grids.

The reference's useful terrain-generation patterns are compositional rather than a single height-noise function:

- Regional relief is assembled from multiple spatial scales, with broad fields controlling the continental silhouette and smaller fields adding local variation.
- Cliff intensity and shelf height are independent controls, rather than one ridge function being reused for every landform.
- Erosion is a distinct signed multi-scale field.
- Climate and biome data are first-class inputs to terrain and surface-material selection.
- The data configuration describes the composition of those fields independently of the runtime sampling implementation.

This project does not copy Big Globe source code, presets, or exact coefficient data. It uses an original deterministic field composition with comparable categories of controls.

## Our generator

The implementation is in `src/terrain/generation.rs`.

- **Coordinate model:** all fields are sampled from absolute-world `f64` coordinates. Chunk generation does not depend on the floating-origin offset.
- **Interpolation:** lattice values are hashed from the world seed and sampled with bicubic Catmull–Rom interpolation. The sampler reproduces lattice values exactly and has continuous first derivatives at lattice boundaries.
- **Domain warp:** two independent low-frequency fields warp the X and Z domains before terrain fields are evaluated.
- **Continental relief and hills:** separate multi-scale fields cover regional scales from kilometres down to tens of metres.
- **Cliffs and shelves:** cliff intensity, signed cliff direction, and a nonlinear shelf curve are separate fields.
- **Erosion:** a separate signed field combines regional through local scales.
- **Drainage:** an independently warped multi-scale zero-contour field carves branching valleys. A moisture gate and biome erosion factor modulate channel depth.
- **Climate and biomes:** temperature includes an altitude lapse term; moisture is separately warped. Each world manifest defines prioritized temperature/moisture profiles and their relief, erosion, cliff, soil-depth, and surface-material controls. Landform controls are blended across climate boundaries so biome thresholds do not introduce height discontinuities.
- **Surface geology:** biome soil depth, slope, altitude, and rock-patch fields determine whether the visible surface is soil or exposed rock. Each biome references block IDs from the data-driven block catalogue.

The default new-world recipe is authored in `src/ui.rs` as world manifest data. Generation parameters and biome profiles are stored in the world JSON, not embedded in the chunk mesher.

## Chunks, meshes, and streaming

The current natural terrain representation is a continuous heightfield, not a voxel surface. One chunk covers 128 × 128 cells. With the required 0.25 m grid, that is a 32 m square. Each generated chunk contains a shared halo around its visible 129 × 129 vertex patch; adjacent chunks independently sample identical absolute edge coordinates.

Height data is generated on worker tasks. The main thread creates the Bevy mesh, material groups, static collision trimesh, and chunk entities after checking chunk residency. Surface materials are grouped by their configured block IDs. Per-material UVs use absolute world coordinates reduced by the configured texture period, so chunk origins do not reset the texture phase.

A changed overlay column marks its chunk neighborhood dirty. Only loaded chunks whose terrain halo intersects those columns rebuild their surface meshes and collision geometry. Unloaded material remains in the block-world map and is not simulated until it falls within the active streaming region.

## Block and material invariants

The block catalogue (`data/blocks.json`) describes block behavior, physical-material reference, mass per placement, height contribution, repose angle, mobility, PBR source paths, and fallback appearance. The physical material catalogue (`data/materials.json`) contains density, friction, restitution, rolling resistance, and a normalized `hardness_index` for future fracture/indentation models. The hardness index is a gameplay coefficient in [0, 1], not a laboratory measurement.

The configured grid cell size remains 0.25 world units. That is a spatial length, not mass. One full placement contributes 0.25 material mass units, independently of its height contribution. Runtime parcel mass and saved parcel mass use `f64`; fractional transfers split parcels and merge matching top materials. Removing a placed parcel returns its actual removed mass to a per-block inventory. Both world parcels and inventory are persisted.

Granular settling runs at a fixed interval, derives proposals from an immutable snapshot, sorts them deterministically, and claims source/destination cells before applying transfers. Only cells inside the active streamed region are considered. A placed solid overlay blocks transfers; the generated heightfield itself supplies the support elevation, so loose dirt may settle onto exposed rock.

## Explicit limitations and next work

The current implementation is a continuous surface/placement simulation, not a fully volumetric geological world.

- The soil-depth field determines surface exposure; it does not yet materialize a stack of subsurface Dirt and Stone strata.
- Player removal currently removes placed overlay material into inventory. It does not excavate the underlying generated heightfield or expose deeper strata.
- Drainage is a deterministic procedural valley network, not a hydrological solver with catchment accumulation, discharge, sediment transport, or water simulation.
- A face selects one biome surface material. Geometry controls blend across biome boundaries, but material appearance is not yet multi-texture blended at those boundaries.
- Stone is a static solid overlay with an independent material definition; fracture mechanics are not yet implemented.
- The supplied MIEJOJO PNGs are not redistributed here because the pack readme prohibits re-upload without permission. The renderer expects authorized local files at the paths in `data/blocks.json` and falls back to configured material colors when they are absent.

These limits are deliberate and should remain visible until the corresponding volume, excavation, hydrology, transition-shading, and fracture systems are implemented and tested.
