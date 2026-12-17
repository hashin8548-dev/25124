# Big Globe 3.12.0 source audit and parity ledger

Generated from the read-only extracted resource tree. This is an inventory and conservative parity classification, not a completion claim.

## Snapshot

- Source version: 3.12.0 / Minecraft 1.19.2 / Fabric
- JSON files in extracted data tree: 880
- Selected worldgen-related records (resources, tags, dimension types, palettes, script templates): 766
- Record kinds: resource=430, tag=336
- Implementation surface: 1450 compiled Big Globe .class files; no .java sources in the extracted tree
- Target HEAD: c4810699bdc4d1e3bbeee63f14a5e8e0484afe52 (integration/natural-terrain-vegetation-wip)
- Dirty working tree: True; status entries: 29; upstream divergence: 2	0

## Coverage

- Resource records: 766
- Statically reachable from the default world preset: 82

| Status | Count |
|---|---:|
| Exact | 0 |
| Adapted | 38 |
| Blocked | 4 |
| Missing | 724 |

### Coverage by registry and record kind

| Registry | Kind | Exact | Adapted | Blocked | Missing | Total |
|---|---|---:|---:|---:|---:|---:|
| bigglobe_end_biome_layout | resource | 0 | 0 | 0 | 5 | 5 |
| bigglobe_nether_biome | resource | 0 | 0 | 0 | 6 | 6 |
| bigglobe_overworld_biome_layout | resource | 0 | 21 | 0 | 0 | 21 |
| bigglobe_overworld_caverns | resource | 0 | 0 | 0 | 15 | 15 |
| bigglobe_overworld_caves | resource | 0 | 0 | 0 | 5 | 5 |
| bigglobe_script_structure_placement | resource | 0 | 0 | 0 | 15 | 15 |
| bigglobe_skylands | resource | 0 | 0 | 0 | 6 | 6 |
| bigglobe_wood_palettes | resource | 0 | 0 | 0 | 12 | 12 |
| biome | resource | 0 | 0 | 0 | 28 | 28 |
| biome | tag | 0 | 0 | 0 | 90 | 90 |
| configured_feature | resource | 0 | 11 | 0 | 243 | 254 |
| configured_feature | tag | 0 | 2 | 0 | 131 | 133 |
| dimension_type | resource | 0 | 0 | 3 | 0 | 3 |
| structure_set | resource | 0 | 1 | 0 | 15 | 16 |
| structure_type | tag | 0 | 0 | 0 | 7 | 7 |
| structure | resource | 0 | 2 | 0 | 41 | 43 |
| structure | tag | 0 | 0 | 0 | 7 | 7 |
| tag_blocks | tag | 0 | 0 | 0 | 60 | 60 |
| tag_fluids | tag | 0 | 0 | 0 | 2 | 2 |
| tag_items | tag | 0 | 0 | 0 | 36 | 36 |
| world_preset | resource | 0 | 1 | 0 | 0 | 1 |
| world_preset | tag | 0 | 0 | 1 | 0 | 1 |

## Current target boundary

| Area | Current evidence | Status |
|---|---|---|
| Terrain grid | 1 m cells, 128 x 128 chunk, continuous heightfield; save-format-7 migration | Preserve; not a source-height parity claim |
| Overworld fields | 87-layer adjunct with raw erosion/snow, hilliness, cliffs, shelf, temperature, foliage, magicalness, glacier crack threshold, source final top and snow chance | Adapted; target heightfield is still separate and other dimension/field families remain absent |
| Biomes/layouts | 21 Overworld nodes/17 biome outputs, 7 layout recipe pairs plus water/lava structure recipes; per-face water/lava recipe override gate and primary/secondary depth outputs implemented | Adapted; water/lava starts use the source 2:1 weighted selector; source block writes and unresolved lava target materials remain incomplete |
| Surface/geology | Data-driven target surface/depth profiles and lake mud/clay | Adapted; full source strata selector absent |
| Water | Same-worker water/lava lakes and ocean, waterfall source records, separate render-only lava/water surfaces, ice/lily/sugar-cane attempts | Adapted; target overlap tie-break is deterministic but not source-exact; persistent block states, arbitrary 3D lake volume and solver handoff absent |
| Vegetation | Deterministic Oak-only geometry, flowers/mushrooms and chunk ownership | Adapted; source WoodPalette and other profiles absent |
| Caves/caverns/ores/structures | No general source-compatible 3D feature/volume channel | Missing |
| Nether/End/Skylands | No complete dimension-specific generator/layout/feature runtime | Blocked/Missing per resource |
| Canonical material adapter | JSON-derived candidate source keys only; no full semantic adapter | Missing |

## Decompiled execution contracts

- Overworld source accessors are implemented by `builderb0y.bigglobe.columns.OverworldColumn`: `getTemperature`, `getHeightAdjustedTemperature`, `getSurfaceTemperature`, `getFoliage`, `getHeightAdjustedFoliage`, `getSurfaceFoliage`, `getMagicalness`, `computeSnowHeight`, `getSnowChance`, `applyCliffs` and `getFinalTopHeightD`.
- The base temperature, foliage and magicalness stacks use `Permuter.stafford(worldSeed)`. The source preset contains 7 temperature, 7 foliage and 6 magicalness cubic layers; the target configuration now has all 20 with source path-derived salts.
- Height-adjusted temperature is `temperature - (y - seaLevel) / 512`; surface temperature evaluates it at final top height. Height-adjusted foliage is `foliage - abs(y - seaLevel) / 512`; surface foliage evaluates it at final top height.
- Snow height starts from `applyCliffs(rawSnow * hilliness)`, then evaluates the source snow-height script using height-adjusted temperature at that script input Y. `snowChance` is calculated against final top height before the sea-level blend.
- No independent Overworld moisture noise field is defined by this source world preset; this audit does not invent one.
- Glacier crack threshold is now evaluated from the source preset as `min(unmixLinear(-0.25, -0.5, temperature), unmixLinear(seaLevel, seaLevel - hilliness * 128, maxY))`; both ramps remain unclamped. Glacier bottom/top-height fields, crack Voronoi output and the vertical ice body remain outstanding.
- The source Overworld biome layout has 21 nodes and 17 distinct biome IDs. `BiomeLayout.Holder` links each ordinary parent to `ifMatch` and each `!parent` to `unlessMatch`; search follows the matching branch and returns the last visited non-null biome output.
- Layout range restrictions produce probabilities: `min`/`mid` increasing, `mid`/`max` decreasing, and `min`/`mid`/`max` triangular (midpoint defaults to the boundary midpoint). `smooth` defaults true and applies cubic smoothstep. `and` multiplies, `or` performs `p + (1 - p) * next`, and `not` returns `1 - p`; one source-permuted positive-double sample decides the final branch.
- The target embeds all 21 source JSON resources, validates their parent graph, evaluates the eight source property keys and records separate per-face biome, primary-surface and secondary-surface recipe indices. Primary top/under and secondary under block-state keys are retained; secondary source depth expressions are compiled once into a typed arithmetic AST.
- Source `generateSurface()` asks the layout tree for primary/secondary surfaces at unrounded `getFinalTopHeightD()`, unlike `getSurfaceBiome()` which queries at `ceil(finalTopHeightD())`. Primary and secondary depth expressions are evaluated from compiled source-compatible arithmetic ASTs; the primary script is loaded from `BigGlobeOverworldSurfaceSettings`, and secondary scripts are compiled from layout resources. The primary depth expression uses base depth 5, one bounded random draw, slope-squared attenuation/penalty, elevation adjustment and raw foliage adjustment.
- Source slope is `squareD(height(index XOR 1)-currentHeight, height(index XOR 0x10)-currentHeight)`, not a central or forward gradient. In absolute coordinates this selects heights at `(x XOR 1,z)` and `(x,z XOR 1)` within source-aligned 16x16 column chunks. The target samples a one-cell final-height halo, stores `slope_squared`, and evaluates the primary then ordered secondary depths using one Permuter seeded by `worldSeed XOR 0x7EF4E9F5C88A2506` at `(x,z)`.
- Evaluated source outputs are separate per-face primary depth integers and flattened ordered secondary depth-boundary integers indexed by per-face offset/length ranges. The source in-lake gate selects the active lake structure's primary/secondary recipe (water mud/clay or lava blackstone/basalt) before those scripts run; `water.json` and `lava.json` recipes are both loaded. These are recipe/depth outputs and do not themselves place surface blocks.
- Lake structure set source weights are water=2 and lava=1. The target's carver-seeded `nextInt(3)` maps draws 0/1 to water and draw 2 to lava, then evaluates the common center/radius/radial/depth RNG chain. The per-face seeded `getInLake()` gate selects the active water mud/clay or lava blackstone/basalt recipe. `WaterChunkData` stores water and lava as distinct fluid kinds and the renderer uses separate surface materials. Source lake-piece block writes remain absent; unresolved blackstone/basalt target mappings retain the explicit fallback.
- `ScriptStructures.findLake()` returns the first lake in `StructureAccessor.getStructureStarts()` order. Minecraft 1.19.2's accessor traverses a `HashMap<Structure, LongSet>` and the start-position set rather than a specified sorted registry order. The target sorts by source structure ID then absolute start chunk for deterministic ownership; this is a deliberate deterministic tie-break, not exact source overlap parity.

- Overworld decorator implementation: `BigGlobeOverworldChunkGenerator.getFeatures` obtains the `OVERWORLD_SURFACE_DECORATORS` tag as a `SortedFeatureTag`; `BigGlobeChunkGenerator.runDecorators` iterates `getSortedFeatures()` for each Y level, derives `permute(columnSeed, y)`, reseeds each feature with `permute(blockSeed, Identifier.hashCode())`, and restores the column seed after the sequence.
- Overworld column seed: `permute(worldSeed ^ 0xF9C81CB5E3A312C9, x, z)`; feature seed: `permute(permute(columnSeed, y), Identifier(feature).hashCode())`.
- Runtime feature order is the array returned by `SortedFeatureTag.getSortedFeatures()`. The exact comparator used internally by that method is not yet audited; declared JSON tag indices are not claimed to be runtime order.
- Lake surface feature seed contract: `permute(worldSeed ^ 0xA8E28B8E72CA658D, x, z, Identifier(feature).hashCode())` for integer XZ positions in the lake-piece/chunk intersection at fluid surface Y. The `LakeStructure.Piece` invocation path is bytecode-audited; exact lake-start overlap order remains implementation-defined by the accessor collection.
- Big Globe `Permuter.nextDouble()` uses `toPositiveDouble` (unsigned shift 11); `toUniformDouble` is a distinct signed-shift-10 conversion. They are not interchangeable.

## Implementation class resolution

| Resolution | Resources |
|---|---:|
| classfile_present | 380 |
| external_minecraft_runtime_class_not_in_mod_archive | 50 |
| tag_definition_no_executable_implementation | 336 |

## Resource-level ledger

Every selected source resource has a record in data/bigglobe_port_manifest.json with source path/hash, resource ID, registry, implementation class resolution, literal dependencies, declared tag membership index, material dependencies, static reachability, target subsystem, status and rationale.

Tag indices reflect declared JSON order only; SortedFeatureTag bytecode ordering is not asserted. Static reachability follows literal JSON references and may miss dynamic script/class lookups.

## Material/state candidate manifest

Candidate keys are extracted from JSON resource strings and script text, with source references and current target registration checks. This is not compiled-class-constant complete; unresolved keys are preserved, never replaced with an arbitrary fallback.

## Determinism and ownership findings

- No general 3D feature-volume record exists for caves, caverns, ores and arbitrary structures.
- Lake structure overlap/start ordering is deterministic in the target but not proven equivalent to Big Globe's hash-based `StructureAccessor` list.
- Decorator dispatch and per-feature seed reseeding are verified from CFR decompilation. The internal SortedFeatureTag comparator, all nested feature RNG call sequences, and lake/structure overlap arbitration remain incomplete.
- Water and vegetation output are not persistent source block states and omit source vertical support/collision rules.
- Literal JSON reachability is conservative; compiled classes and dynamic scripts may add dependencies.

## Reproduction

    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/audit_bigglobe_port.ps1 -SourceRoot "<path-to-extracted-Big-Globe-3.12.0>"
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/audit_bigglobe_port.ps1 -SourceRoot "<path-to-extracted-Big-Globe-3.12.0>" -Check

The audit reads the extracted source only and writes these two target deliverables. It does not modify source resources.

**Acceptance state: NOT COMPLETE.** All Missing and Blocked resources remain enumerated in the machine-readable manifest.
