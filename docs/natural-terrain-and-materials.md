# Natural terrain and material model

## Big Globe reference and existing port

The supplied Big Globe 3.12.0 archive was inspected beyond its README and screenshots. The investigation included the Overworld preset and biome-layout JSON under data/bigglobe/worldgen, plus the corresponding implementation classes for the terrain grids, erosion, lake structure, Overworld column, and random permutation.

The current natural-terrain generator is already the project's Big Globe-derived port, adapted to the target runtime. This is not a proposal to port terrain again. The reference's useful terrain-generation patterns are compositional rather than a single height-noise function:

- Regional relief is assembled from multiple spatial scales, with broad fields controlling the continental silhouette and smaller fields adding local variation.
- Cliff intensity and shelf height are independent controls, rather than one ridge function being reused for every landform.
- Erosion is a distinct signed multi-scale field.
- Climate and biome data are first-class inputs to terrain and surface-material selection.
- The data configuration describes the composition of those fields independently of the runtime sampling implementation.

The implementation adapts these patterns rather than copying Big Globe source code, presets, or exact coefficient data.

## Our generator

The implementation is in src/terrain/generation.rs and its private generation helpers.

- Coordinate model: all fields are sampled from absolute-world f64 coordinates. Chunk generation does not depend on the floating-origin offset.
- Interpolation: lattice values are hashed from the world seed and sampled with bicubic Catmull–Rom interpolation. The sampler reproduces lattice values exactly and has continuous first derivatives at lattice boundaries.
- Domain warp: two independent low-frequency fields warp the X and Z domains before terrain fields are evaluated.
- Continental relief and hills: separate multi-scale fields cover regional scales from kilometres down to tens of metres.
- Cliffs and shelves: cliff intensity, signed cliff direction, and a nonlinear shelf curve are separate fields.
- Erosion: a separate signed field combines regional through local scales.
- Drainage: an independently warped multi-scale zero-contour field carves branching valleys. A moisture gate and biome erosion factor modulate channel depth. This terrain-height modification is distinct from placed water bodies.
- Climate and biomes: temperature includes an altitude lapse term; moisture is separately warped. Each world manifest defines prioritized temperature/moisture profiles and their relief, erosion, cliff, soil-depth, and surface-material controls. Landform controls are blended across climate boundaries so biome thresholds do not introduce height discontinuities.
- Surface geology: biome soil depth, slope, altitude, and rock-patch fields determine whether the visible surface is soil or exposed rock. Lake columns additionally apply Big Globe's per-column `inLake` probability: selected columns use a 1 m mud primary layer and a deterministic 3–7 m clay secondary depth before reverting to the underlying biome soil/rock profile. Each biome references block IDs from the data-driven block catalogue.

The default new-world recipe is authored in src/ui.rs as world manifest data. Generation parameters and biome profiles are stored in the world JSON, not embedded in the chunk mesher.

## One-metre grid, chunks, and streaming

The terrain grid is now 1.0 m per horizontal cell. The current chunk remains 128 × 128 cells, so one chunk covers 128 m × 128 m. This matches the one-world-unit-per-block scale used by Minecraft and Big Globe. The chunk's shared vertex patch is 129 × 129 samples; adjacent chunks independently sample identical absolute edge coordinates.

This is still a continuous heightfield, not a voxel surface. The grid controls horizontal sampling and block-column addressing. Terrain elevation remains continuous, block overlays remain material columns on the surface, and vertical layer thickness remains independently defined in metres.

The existing path is WorldGeneration::NaturalTerrain → TerrainParameters::from_generation → owned worker snapshot → generation::generate_chunk → TerrainChunkData → the current terrain streaming/mesh/collider path. Terrain and generated water are outputs of this same chunk worker. No parallel water generator or worker lifecycle is permitted.

Height data is generated on worker tasks. The main thread creates the Bevy mesh, material groups, static collision trimesh, and chunk entities after checking chunk residency. Surface materials are grouped by their configured block IDs. Per-material UVs use absolute world coordinates reduced by the configured texture period, so chunk origins do not reset the texture phase.

A changed overlay column marks its chunk neighborhood dirty. Only loaded chunks whose terrain halo intersects those columns rebuild their surface meshes and collision geometry. Unloaded material remains in the block-world map and is not simulated until it falls within the active streaming region.

## Block and material invariants

The block catalogue (data/blocks.json) describes block behavior, physical-material reference, mass per placement, height contribution, repose angle, mobility, PBR source paths, and fallback appearance. The physical material catalogue (data/materials.json) contains density, friction, restitution, rolling resistance, and a normalized hardness_index for future fracture/indentation models. The hardness index is a gameplay coefficient in [0, 1], not a laboratory measurement.

The XZ cell area changed from 0.25 m × 0.25 m (0.0625 m²) to 1 m × 1 m (1 m²). Existing dirt and stone mass_per_placement values were multiplied by 16, from 0.25 to 4.0 mass units. This preserves material mass per square metre and leaves their vertical placement thickness unchanged. The new sand, gravel, clay, coarse-dirt, snow, and rock variants use the same area-calibrated mass convention. Mass remains independent of height_per_placement_m.

The current catalogue contains dirt, coarse_dirt, sand, gravel, clay, mud, snow, stone, granite, diorite, andesite, and bedrock. `mud` is generated-only (excluded from `selection_order`) for Big Globe lake surfaces and uses the existing Dirt texture maps as its fallback because the manifest-referenced source directory does not contain a Mud texture set. The default biome recipe selects snow/granite for alpine terrain, sand/andesite for arid terrain, and dirt/diorite for temperate terrain. Other selectable catalogued blocks are available for explicit placement.

Granular settling uses the active grid size for cardinal and diagonal neighbor distances. Terrain picking marches in grid-scaled steps while preserving its 1,024 m maximum query distance. Excavation advances by one horizontal cell width in metres. These operations do not use duplicated 0.25 m constants.

Block parcel mass and saved parcel mass use f64; fractional transfers split parcels and merge matching top materials. Removing a placed parcel returns its actual removed mass to a per-block inventory. Both world parcels and inventory are persisted.

Save format 7 records the grid-cell size. Legacy saves without this field are assumed to use the former default 0.25 m grid and are coarsened to 1 m cells on load: material masses are summed across each 4 × 4 old-cell footprint, excavation depth is area-averaged, and the majority top material is retained. This is an intentional resolution reduction; mixed sub-cell material layouts cannot remain spatially distinct at 1 m resolution. Inventory mass and world-space rigid-body transforms are not rescaled.

Granular variants currently share the dirt physical-material profile, and rock variants share the stone profile; repose angle and mobility remain per-block gameplay parameters. Dedicated per-material physical calibration is future work. Granular settling runs at a fixed interval, derives proposals from an immutable snapshot, sorts them deterministically, and claims source/destination cells before applying transfers. Only cells inside the active streamed region are considered. A placed solid overlay blocks transfers; the generated heightfield itself supplies the support elevation, so loose dirt may settle onto exposed rock.

## Source texture use

The block catalogue references project-owned source texture paths under `assets/textures/block`. These files are supplied and controlled by the project owner. Source maps and compiled derivatives remain eligible for normal repository tracking and portable packaging under the project's ownership.

The installer accepts an explicit project-owned source texture directory and copies only the named block maps. Missing files are reported against the specified directory; this does not change ownership or package eligibility.

## Explicit limitations and next work

The current implementation is a continuous surface/placement simulation, not a fully volumetric geological world.

- The soil-depth field determines surface exposure; it does not materialize a stack of subsurface strata.
- Player removal excavates a surface column and records the removed material in inventory; it does not yet expose detailed geological layers below the generated heightfield.
- Lake/ocean water and Big Globe waterfall source cells are generated in the same terrain chunk result and rendered through a separate child surface mesh. They are excluded from the terrain static collider. The current renderer handles full-coverage lake/ocean cells and 1 m³ waterfall source blocks as separate child geometry; fractional coverage and downward waterfall propagation are not yet supported.
- Generated water is not yet persisted or handed to SWE/PBF. Terrain edits do not yet refresh or conserve the generated water state.
- Lake overlap arbitration has deterministic target-side ordering but has not been proven identical to Big Globe's complete structure-generation ordering.
- Big Globe's waterfall context, feature-ID seed, outer 1-in-96 chance, air-above-origin gate, nested eight-way rotation, 100-cell replaceability volume, and source-cell placement pattern are ported into the existing chunk worker. Waterfall source blocks carry stable target-side body identity and source orientation; a one-cell render-only halo suppresses matching shared faces across adjacent chunks without duplicating source ownership. Dynamic downward flow and interaction with other surface decorators still require volumetric simulation. Lake sugar-cane source-seeded attempts (mud gate, 1/16 chance, nested 1–4 height selection) are attached to `TerrainChunkData`; attempts also carry adjacent-water eligibility and render as two intersecting child-mesh planes. This is visual-only vegetation: there are no sugar-cane block states, collision, or per-segment vertical `canPlaceAt` checks. Ice and lily-pad output remain unported: Big Globe derives `snow_chance` from `snowHeight - finalHeight`, with `snowHeight = snow_height.evaluate(applyCliffs(rawSnow * hilliness))`; although the preset `snow_height` expression is available, the underlying `rawSnow` from `getErosionAndSnow` is not yet represented. Do not replace it with a temperature/altitude heuristic.
- A face selects one biome surface material. Material appearance is not yet multi-texture blended at biome boundaries.
- Stone variants share the current stone physical-material profile; dedicated physical calibration is future work.
- Fracture and indentation mechanics are not yet implemented.

These limits should remain visible until their corresponding systems are implemented and tested.

## Water output integration

Water is generated inside the existing Big Globe-derived chunk-generation path. The authoritative flow remains TerrainParameters snapshot → generation::generate_chunk → TerrainChunkData → terrain streaming. WaterChunkData is a data-only output representation attached to that existing chunk result; it does not own a worker, scheduler, plugin, or independent generation lifecycle.

See water-generation-contract.md for source semantics, current output fields, and downstream requirements.

## Big Globe snow and ice field adjunct

The target's terrain height sampler remains its existing multi-scale/domain-warped algorithm; it is not replaced by Big Globe's Overworld terrain generator. A separate optional big_globe_fields recipe under WorldGeneration::NaturalTerrain now provides the complete source field chain needed for a defensible snow_chance: seven-octave cubic hilliness, nine signed erosion grids and raw erosion/raw snow accumulation, cliffiness, the four-input shelf-height script, seven-octave cubic temperature, source cliff interpolation/final top height, and source snow height/chance. The extracted preset scales, amplitudes, signed erosion coefficients, and script constants are stored in the world manifest. Each of the 74 layers stores a full AutoCodec salt path and a precomputed salt validated against the recursive source path algorithm.

The reference implementation bytecode resolves an earlier handoff discrepancy: AbstractGrid2D.getValue(long,int,int) XORs the salt before coordinate branch dispatch, so lattice points and exact X/Z grid lines are salted just like interior XY interpolation. Permuter.toUniformDouble uses JVM lshr (signed arithmetic shift) by 10, not lushr; the latter belongs to the distinct positive-double conversion. The temperature adjustment consumed by snow_height is evaluated at applyCliffs(rawSnow * hilliness), the script's input Y. snow_chance is calculated before the sea-level snow-height blend.

The source final top is exposed as an adjunct field output and is not written into the target heightfield or terrain collider. Ice and lily-pad attempts run in source tag order against this snow chance; ice's downward still-water replacement result gates the following lily-pad water-below test. Ice and lily geometry remain render-only children outside the terrain collider, with underlying WaterChunkData unchanged. The one-interval-per-XZ water representation approximates the source vertical block-state loop and cannot represent arbitrary disconnected voxels. Lake-overlap order, persistent block states/collision, and running-game visuals remain unverified.
## Implementation status (2026-12-01)

The optional NaturalTerrain field adjunct is present with explicit legacy-manifest defaults. Its source preset recipe is data-driven, with 74 original grid layers and validated automatic salts. The source-compatible final top height and snow fields are computed per column without altering the target heightfield. The fixed nested-grid and complete-field fixtures are maintained in `src/terrain/generation/big_globe_fields.rs`; see the water-generation contract for detailed output, parity boundaries, and validation evidence.

Lake ice and lily-pad output is attached to the existing `TerrainChunkData` result and rendered as child geometry outside the terrain collider. The generated water interval and volume remain unchanged. Persistent Minecraft block states, exact overlap arbitration, vertical obstruction behavior, and running-game visual acceptance remain outstanding.


## Expanded surface and rock profiles

Each `TerrainBiomeDefinition` can define `surface_materials` and `rock_layers`. Surface rules are weighted candidates gated by temperature, moisture, absolute elevation and slope intervals. Candidates use independent material-ID salts with absolute-world value-noise coordinates. A compact `u16` index is stored per 1 m face column in `TerrainChunkData`; index zero preserves the original biome `surface_block_id`, and positive values point to profile entries. The same profile lookup is used by top-face sampling, excavation and sidewall generation.

Rock rules define depth ranges below the soil/rock interface. Overlapping candidates are selected with deterministic material-specific weighted noise; an explicitly tagged `boundary` rule has exclusive precedence and is used for the deep Bedrock boundary. Empty profiles preserve the legacy biome rock ID. Catalogue metadata (`terrain.category`, `terrain.generation_role` and `terrain.placement`) distinguishes generated surfaces, rock strata and lower boundaries from ordinary user-placeable blocks. The generated-only Mud entry remains excluded from the selection order.

The active world manifest opts into surface rules for Grass Block, Coarse Dirt, Podzol, Mycelium, Sand, Red Sand, Gravel, Clay and wet-lowland Mud. Granite, Diorite and Andesite join shallow rock variation; Cobblestone, Tuff, Calcite, Obsidian, Cobbled Deepslate and Deepslate occupy their configured geological intervals, with Bedrock at the lower boundary. Low-elevation wet/slope filters are the current approximation for beaches and fine sediment; the current model does not expose a distinct distance-to-water or river-proximity field.

Grass Block and Podzol use generic `textures.face_variants` metadata. The mesh selects the configured `top` or `side` material key; no Grass-Block-specific renderer branch is used. A separate side-overlay layer is not currently supported; no source or licensing claim is inferred from its absence.

The lake rule remains authoritative: the top metre is Mud, the next deterministic 3–7 m interval is Clay, then the original biome soil and depth-selected rock profiles continue. Empty profile compatibility and the existing dirt assertions keep legacy terrain manifests on the previous material-selection path.
