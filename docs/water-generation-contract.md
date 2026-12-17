# Integrated Surface-Water Output Contract

Status: deterministic Big Globe water and lava lake basins, Overworld sea-level water, lake geology, discrete waterfall source blocks, sugar-cane attempts, and optional source-configured climate/snow fields are generated inside the existing terrain chunk worker and attached to `TerrainChunkData`. When the field adjunct is configured, lake ice and lily-pad attempts run in source invocation order and render as child meshes outside the terrain collider. Ice/lily outputs remain render-only metadata: the continuous water interval and volume accounting are not mutated, and persistent block states/collision are not implemented. Dynamic falling flow, terrain-edit policy, persistence, SWE/PBF handoff, and running-game visual acceptance remain incomplete.

## Single generation owner

The project already has a Big Globe-derived terrain-generation port. Do not port the terrain generator again and do not add a parallel water/world-generation subsystem.

The authoritative path is:

1. `WorldGeneration::NaturalTerrain` is the world recipe.
2. `TerrainParameters::from_generation` creates the immutable sampling snapshot.
3. `owned_clone` transfers that snapshot to the asynchronous chunk worker.
4. `generation::generate_chunk` samples terrain and water from the same world seed, recipe, absolute coordinates, and `GridSpec`.
5. `TerrainChunkData` carries terrain and `WaterChunkData` through the existing terrain streaming path.
6. The existing terrain streamer builds render-only water and lava surface geometry as children of that same chunk root.

Do not create another plugin, worker queue, scheduler, generator entry point, or independent generation lifecycle. `WaterChunkData` is an output representation, not a producer.

## One-metre horizontal grid

Natural terrain uses a 1.0 m horizontal cell width. The current 128 × 128 face grid therefore covers 128 m × 128 m and has a cell area of 1 m². The representation remains a continuous heightfield with at most one contiguous water interval per horizontal cell; it is not an arbitrary voxel-water volume.

Water volume is:

    sum(coverage * depth * cell_size_m * cell_size_m)

Producers, renderers, and consumers use the active `GridSpec`; they must not duplicate the 1.0 m default.

## Big Globe water reference

The extracted Big Globe 3.12.0 resources and implementation audit established:

- The Overworld preset declares sea level 0.
- The shared `lakes` structure set uses random-spread placement with spacing 32 chunks, separation 8, and salt 1,772,046,710. Its ordered weighted entries are water (weight 2), then lava (weight 1); the carver-seeded `nextInt(3)` draw selects water for 0/1 and lava for 2.
- Both lake structures use a horizontal radius of 32–96 m and vertical depth factor 0.125–0.25. Water uses still water, mud as the primary top/under material, and clay as a secondary under-surface at randomized depth 3–7. Lava uses source still lava, blackstone as the primary top/under material, and vertical basalt as its secondary under-surface at randomized depth 3–7.
- Lake placement samples a terrain reference height at a randomized position inside its start chunk, then samples 16 perimeter points for the minimum reference height. The waterline is `ceil(reference_height) - 4`.
- The basin uses a smooth radial dip with deterministic radial noise and a 16 m bank blend.
- Big Globe's Overworld generator fills columns below the sea-level plane with still water.
- The occasional-waterfall configured feature checks a 1-in-96 random condition and air above its origin before delegating to a separate configured waterfall feature.

The current lake/ocean/lava port implements the source-derived weighted entry selection, lake placement RNG chain, perimeter reference, radial basin/bank profile, source waterline convention, and 0 m sea plane. `WaterBodyKind::Lake` and `WaterBodyKind::LavaLake` remain distinct in `WaterChunkData`; lava surfaces are rendered with a separate material. Water-body IDs are deterministic IDs for this runtime; they are not Big Globe IDs.

## Chunk-aligned data representation

`WaterChunkData` is a structure-of-arrays output aligned to the terrain chunk. It has exactly 16,384 entries for the current 128 × 128 XZ face grid:

| Channel | Type | Contract |
|---|---|---|
| `body_ids` | `WaterBodyId(u64)` | Stable identity; zero is reserved for dry cells |
| `kinds` | `WaterBodyKind` | Stable discriminants: Dry=0, River=1, Lake=2, Pond=3, Ocean=4, Waterfall=5, LavaLake=6 |
| `coverage` | `f32` | Horizontal cell-area fraction covered; wet range (0,1] |
| `bed_height_m` | `f32` | Absolute bottom of the represented water interval in world metres (terrain bed for lakes/ocean; source-block bottom for waterfalls) |
| `surface_height_m` | `f32` | Absolute free-surface elevation in world metres |
| `depth_m` | `f32` | Positive local water-column depth |
| `flow_velocity_xz_m_s` | `[f32; 2]` | Horizontal velocity in metres per second, X then Z |

Dry-cell canonical representation: body ID zero, kind Dry, coverage/depth/flow zero, and surface height equal to bed height. Every channel must be finite. Wet cells require a nonzero body ID, non-Dry kind, coverage in (0,1], positive depth, and `surface_height_m - bed_height_m = depth_m` within validator tolerance.

The container provides `validate()`, `global_cell()`, and `total_volume_m3(cell_size)`. That method measures the 2D projection only: when multiple waterfall source blocks share an XZ cell, only the highest block is represented there. For the full generated chunk total, `TerrainChunkData::total_generated_water_volume_m3(cell_size)` excludes the projected waterfall kind and adds every accepted, chunk-owned 3D source record exactly once; render halos are excluded. Still lakes and sea-level water have zero horizontal flow in this output representation.

## Implemented generation and rendering

- Terrain and water are returned from the same `generate_chunk` worker result and immutable recipe snapshot.
- Lake candidate placement and sea-level fill are deterministic from the world seed and absolute-world conventions. Shared terrain/water chunk boundaries use absolute coordinates.
- Water and lava lake fills take precedence over sea-level fill when the selected structure classifies a cell as wet. Lava uses `WaterBodyKind::LavaLake`, contributes its interval to generated fluid volume, and is rendered with a separate lava-surface mesh/material; water-only lake decorators are suppressed on lava starts.
- Candidate starts are sorted by source registry identifier (`bigglobe:lakes/lava`, then `bigglobe:lakes/water`) and absolute start chunk before per-column ownership is resolved. This is a deterministic target tie-break, not exact source overlap parity: `ScriptStructures.findLake()` takes the first start returned by Minecraft 1.19.2 `StructureAccessor.getStructureStarts()`, which traverses hash-map/set iteration rather than a specified sorted order.
- The terrain streamer builds separate render-only water and lava surface meshes plus lake-plant meshes from the generated chunk output. They are children of the same terrain chunk root and follow its lifetime; none is added to the terrain trimesh collider or `BlockWorld`.
- The lake/ocean and waterfall-source generators emit full-cell coverage. The initial mesher renders cells with coverage 1; partial coverage remains valid data but is skipped until its footprint geometry is defined. Each waterfall source cell projects to one 1 m³ block with `bed_height_m = surface_height_m - 1 m`, rather than incorrectly filling the gap down to the terrain bed.
- Lake surface geology now uses Big Globe's per-column `inLake` blend and source permutation salts: selected lake columns receive a 1 m mud primary layer and clay from 1 m down to a deterministic 3–7 m secondary depth. The original biome soil/rock profile resumes beneath that clay. The depth channel is generated with the same terrain worker and consumed by top-surface, excavation-material, and sidewall resolution.
- The lake surface selector uses the source's positive-double chance conversion and a separate per-column `Permuter` stream for the clay depth. A generated-only `mud` catalogue entry is not exposed in the block-selection order; it currently reuses the locally installed dirt texture maps because no mud map is present in the installed texture set.
- The waterfall port follows the source decorator schedule: absolute column seed `permute(worldSeed ^ 0xF9C81CB5E3A312C9, x, z)`, then surface Y and Java `Identifier.hashCode()` for `bigglobe:overworld/occasional_waterfall`. The outer 1-in-96 test and air-above-origin check run before the nested feature consumes `nextInt(8)` for Big Globe's eight symmetries. Its 100-cell front/side/up replaceability check gates the 3×3-or-smaller source patch at `originY + 1`.
- Accepted source cells are represented in WaterChunkData as WaterBodyKind::Waterfall; each projected cell accounts for one 1 m³ source block. TerrainChunkData also retains each source body identity, orientation, absolute XZ cell, and exact integer lower block Y for future solver handoff. The canonical source position is XYZ; float bed/surface heights are derived only for current rendering and the 2D projection. When multiple source heights share one XZ cell, the 2D water payload selects the highest while preserving individual 3D source records.
- The source-area replaceability test uses the target heightfield plus generated water-lake, lava-lake, and ocean occupancy. Other Big Globe surface decorators are not ported, so their replacement interactions remain outside this approximation. Duplicate waterfall source cells are deterministically coalesced by absolute cell/elevation; exact overlapping feature write-order parity is not yet proven.
- Lake sugar-cane invocation uses the source tag's independent feature seed `permute(worldSeed ^ 0xA8E28B8E72CA658D, x, z, hash("bigglobe:overworld/lakes/water_lake_sugar_cane"))`. The wrapper checks mud immediately below and then a 1/16 chance; its nested `placeFeature` reuses the same `Permuter` stream to choose requested height 1–4. `TerrainChunkData::lake_surface_features` stores deterministic attempts with absolute cell, water-surface Y, body identity, requested height, and cardinal adjacent-water eligibility. Eligible attempts render as two intersecting double-sided planes beneath the existing chunk root. This is visual-only: the target still has no vegetation block states, per-segment collision, or the source `state.canPlaceAt` vertical-obstruction loop.
- Structural tests verify 1 m cell spacing, lake-surface selection bounds/determinism, weighted water/lava entry choice, deterministic overlap tie-breaking, generated lava-fluid cells, separate water/lava render meshes, mud/clay/underlying geology resolution, sidewall stratigraphy, water surface elevation, waterfall RNG/rotation order, sea/lake/lava replaceability gates, non-flat worker integration (seed 0 emits 16 deterministic sources), one-cubic-metre source volume, preservation of lake volume, cross-chunk source ownership, one-cell render-halo ownership split, isolated six-face waterfall block meshing, shared-face suppression within and across chunks, sugar-cane RNG/seed/mud and adjacent-water gates, deterministic generated attempts (the real seed-916 lake fixture contains an eligible water-adjacent attempt), requested-height plant meshing, and water/collider separation. Full CI-profile validation passes: targeted lake tests 27/27, lava mesh partition 1/1, strata tests 5/5, `cargo check --offline --profile ci --jobs 1`, all 434 application tests, all 8 texture-compiler tests, scoped rustfmt check, and `git diff --check`. Visual appearance has not yet been inspected in a running game.

## Remaining Big Globe feature gaps

- Big Globe invokes the `surface_decorators` tag once for each of the 256 chunk columns, at `column.getFinalTopHeightI()`. The column RNG is seeded with `permute(worldSeed ^ 0xF9C81CB5E3A312C9, x, z)`; each sorted configured feature receives `permute(columnSeed, y, featureId.hashCode())` before execution. Thus the waterfall origin is the integer XZ column and final surface Y, not a separately distributed origin.
- The occasional-waterfall outer script and nested randomly rotated pattern are ported into the existing chunk worker. The outer 1-in-96 chance and air-above-origin test precede the nested eight-way symmetry choice; the target checks the source front=1..4/side=-2..2/up=-1..3 volume and emits water at selected front=1..3/side=-1..1 cells at `originY + 1`. Source identity and orientation are retained. The renderer now meshes every accepted 3D source record, including multiple source heights at one XZ cell; it does not render the lossy highest-only WaterChunkData waterfall projection. Exposed faces are culled in all six directions only when an adjacent source block has the same body identity. A one-cell render-only neighbor halo suppresses horizontal shared faces across chunk boundaries without transferring source ownership or adding volume to the current chunk. Vertical falling flow and clearing/replacing non-water decoration blocks require the later volumetric/SWE/PBF and surface-decoration ports. Exact overlapping feature write-order parity remains unproven.
- Lake `fluid_surface_feature` invocation is source-grounded: the structure piece iterates every integer XZ column in the intersection of its radius-aligned square bounding box and the current chunk, at water-surface Y (it does not perform a circle check in this feature pass). Each sorted feature gets an independent seed `permute(worldSeed ^ 0xA8E28B8E72CA658D, x, z, featureId.hashCode())`; the scripts themselves require water below for ice/lily pads and mud below for sugar cane. Sugar-cane attempts now carry a source-derived adjacent-water check and render as visual-only two-plane stalks at the requested 1–4 m height; no plant block states, collision, or full per-segment placement checks exist yet. The ice script converts `overworld/snow_chance` to an integer ice depth and replaces successive water blocks below the lake surface; the following lily-pad script checks water below and then performs its own 1/64 chance. The source field chain is `snowChance = snowHeight - finalHeight`, where `snowHeight = snow_height.evaluate(applyCliffs(rawSnow * hilliness))`; the preset expression is `y + (-2 + y * 0.015625 + temperature * -4)`, with a smooth blend toward `finalHeight` inside 32 m of sea level. Decompiled Big Globe 3.12.0 `ErosionGrid2D.getValueAndSnow` computes `value = absGrid.getValue(seed,x,z) / absGrid.maxValue()`, `curved = value * mixLinear(value, 2 - value, hilliness)`, `offset = 2 * hilliness / abs(amplitude)`, `snow = sqrt(curved * curved + offset * offset)`, then accumulates `amplitude * (1 - 2 * snow)` into `rawSnow` (and `amplitude * (1 - 2 * curved)` into `rawErosion`). The preset uses nine signed erosion amplitudes and nested smooth-grid octave stacks. `Seed.computeSeedFromPath` recursively permutes object member names and array indices to derive automatic grid salts; `AbstractGrid2D.getValue` XORs the grid salt before coordinate branching, so lattice points, exact X/Z grid lines, and interior XY interpolation all receive the same salted seed. `Permuter.toUniformDouble` uses JVM `lshr` (signed arithmetic shift) by 10 before multiplying by 2^-53. The target `terrain_height()` is a different multi-scale/domain-warped field from Big Globe's `applyCliffs(rawErosion * hilliness)` final top, and its temperature/hilliness/cliff/shelf fields are also not source-equivalent. Consequently, copying only `rawSnow` would not produce source-equivalent `snow_chance`; ice/lily output remains deferred until the full input field chain or an explicitly tested adaptation and feature replacement order are available. Do not substitute an altitude/temperature heuristic. The optional field chain and ice/lily feature outputs are now represented in `TerrainChunkData`; these remain render-only outputs rather than persistent block states.
- Lake overlap arbitration uses deterministic source-ID/start-coordinate order, but is explicitly not proven identical to Big Globe's hash-based `StructureAccessor` result order. Exact per-position source writes and cross-structure overlap parity remain open.
- Existing moisture-gated drainage carves terrain valleys only; it does not currently generate flowing rivers. Do not relabel it as river water or invent unsupported flow-accumulation thresholds.

## Downstream lifecycle gaps

- Terrain excavation/overlays currently refresh terrain meshes and collision, but do not regenerate, displace, or conserve generated water. Define an explicit water edit policy before treating edits under water as correct.
- Generated water is not yet persisted. The world-state format 7 grid migration concerns surface block/excavation coordinates only.
- The water surface mesh is a static initial rendering consumer. Waterfall source blocks are present as initial conditions, but their downward propagation and velocity are not simulated yet; water is not handed to SWE/PBF. When runtime solvers are connected, initialize the generated volume and source metadata exactly once, with an explicit conservation check.
- This representation cannot describe aquifers, caves, overhang pockets, or multiple disconnected vertical intervals.

## Save and grid migration

World-state save format 7 records the grid cell size for persisted block and excavation coordinates. Legacy saves without this field are assumed to use the former 0.25 m default and are coarsened to 1 m cells on load. Block masses are summed across each 4 × 4 footprint, excavation depth is area-averaged, and inventory mass is preserved. This migration applies to persisted surface edits; generated water is not currently persisted.

## Big Globe snow/climate adjunct and lake ice/lily outputs

The 2026-12-01 implementation adds an optional `big_globe_fields` recipe to `WorldGeneration::NaturalTerrain`. Missing fields default to `None`, preserving existing manifests and the target heightfield. When enabled, `generation::generate_chunk` samples the source field adjunct on the same 1 m integer-aligned absolute-world XZ lattice and attaches one optional `BigGlobeFieldSample` per face cell to `TerrainChunkData`. The authoritative pipeline remains unchanged.

The current manifest recipe contains the extracted Big Globe 3.12.0 values: seven-octave hilliness, five-octave cliffiness, four independent three-octave shelf inputs, all nine signed erosion amplitudes and their nested smooth-grid octaves, seven-octave cubic temperature noise, and the preset snow-height coefficients. Every grid stores both its full original AutoCodec salt path and a precomputed `seed_salt`. Validation independently derives the salt from the full object-member/array-index path and rejects any mismatch or duplicate path; the per-cell sampler does not derive salts from target field order.

`BigGlobeFieldSample` carries `hilliness`, `raw_erosion`, `raw_snow`, `cliffiness`, `shelf_height`, `temperature`, source `final_top_height`, returned `snow_height`, and pre-sea-level-blend `snow_chance`. Erosion/snow use `sqrt(curved * curved + offset * offset)`; snow chance is raw snow height minus source final height. The sea-level blend affects returned snow height only. This source final height is an adjunct result and does not replace `terrain_height()` or the terrain mesh algorithm.

The lake `fluid_surface_feature` schedule is now represented in source tag order: ice, lily pads, then sugar cane. Ice receives the source-seeded per-column feature identifier and `snow_chance`, performs source Java rounding, and attempts a downward still-water replacement until the first non-water block. The following lily-pad predicate checks the block immediately below after the ice replacement and only then consumes its 1-in-64 selector. Feature identifiers use Java `String.hashCode()` for the exact configured resource IDs. Sugar-cane's previous identifier hash was corrected to the source ID hash (`1916319325`).

`TerrainChunkData` stores ice request/replacement depth and successful lily-pad attempts separately from `WaterChunkData`. Ice is represented as render-only geometry attached under the existing terrain chunk root; lily pads are likewise render-only children. Neither enters the terrain collider or mutates water coverage, bed/surface elevations, depth, or volume accounting. This is deliberate: the water payload continues to represent one contiguous vertical interval per XZ cell and cannot represent an arbitrary disconnected voxel volume or block replacement state. The ice mesh exposes replaced depth via its side faces, while preserving the underlying generated water interval for conservation and future solver handoff.

**Source-bytecode corrections and parity boundary:** The extracted 3.12.0 `AbstractGrid2D.getValue(long,int,int)` loads `salt.value` and executes `lxor` before floor-division/remainder and branch dispatch. Its bulk-X path also applies the XOR before scalar sampling. Therefore lattice points, exact X/Z grid lines, and interior XY interpolation all receive the salted seed; the earlier branch-specific XOR audit was incorrect. `Permuter.toUniformDouble(long)` uses JVM `lshr` by 10 (signed arithmetic shift) followed by multiplication by 2^-53. `toPositiveDouble(long)` is a different method and uses `lushr` by 11. Grid lattice values use the former. The sampler and fixed golden fixtures follow those bytecode semantics.

The source temperature value consumed by the preset snow-height script is height-adjusted at the script's input Y, which is `applyCliffs(rawSnow * hilliness)`; it is not adjusted at the source final top height. The implementation now evaluates temperature at this snow-Y before applying `y + (-2 + y * 0.015625 + temperature * -4)`. `snow_chance` remains the unblended snow-height result minus source final top height; only the returned snow height is blended toward final top within 32 m of sea level.

The source-compatible Big Globe final top is a separate adjunct value, not the target's existing terrain height. The terrain mesh/collider still uses the existing target heightfield. Ice depth and lily-pad selection are deterministic feature outputs evaluated in tag order, but the 2D water interval only approximates the source block-state column: it cannot represent arbitrary disconnections or non-water decorations. Render-only ice/lily geometry is not a persistent block state and has no block collision. Lake-structure overlap ordering also remains unproven. No running-game visual acceptance has been performed.

The 2026-12-01 fixture set verifies nested automatic salts, negative-coordinate floor division, exact lattice/line/interior grid samples, smooth/cubic interpolation, all field outputs and the snow-height sea-level distinction, lake ice rounding/early termination, ice-before-lily suppression, and deterministic chunk generation against independent reference calculations. This does not constitute full worldgen-feature parity: vertical block-state lifecycle, overlapping structure order, and live-game visuals remain outside the verified contract.


## 3D waterfall solver handoff (design only)

Waterfall source blocks remain deterministic 1 m³ generation records plus static render-only geometry. The separate [waterfall-3d-solver-handoff.md](waterfall-3d-solver-handoff.md) defines the source-to-solver ownership lifecycle, candidate 16³ PBF initialization lattice, atomic admission/receipt requirements, streaming/persistence constraints, render ownership transition, and volume-conservation gates. It is explicitly a design contract, not a claim of dynamic flow.

The current PBF backend cannot safely receive generated source batches yet: its append-only global spawn queue has no per-source GPU receipt/retirement, `clear()` resets the whole simulation generation, collision is manually supplied, and the original source predict/finalize stages remain incomplete. SWE/fine bindings are disabled one-element placeholders, not real grid owners. Keep lake/ocean surface water in `WaterChunkData`; do not use that single-interval-per-XZ representation for falling 3D flow or send large lake/ocean volumes through PBF.
