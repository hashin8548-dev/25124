# Big Globe 3.12.0 source audit and parity ledger

Generated from the read-only extracted resource tree. This is an inventory and conservative parity classification, not a completion claim.

## Snapshot

- Source version: 3.12.0 / Minecraft 1.19.2 / Fabric
- JSON files in extracted data tree: 880
- Selected worldgen-related records (resources, tags, dimension types, palettes, script templates): 766
- Record kinds: resource=430, tag=336
- Implementation surface: 1450 compiled Big Globe .class files; no .java sources in the extracted tree
- Target HEAD: 7215bae0d1e242e36eae4efa040c87e4132aa84f (integration/natural-terrain-vegetation-wip)
- Dirty working tree: True; status entries: 157; upstream divergence: not configured

## Coverage

- Resource records: 766
- Statically reachable from the default world preset: 80

| Status | Count |
|---|---:|
| Exact | 0 |
| Adapted | 17 |
| Blocked | 4 |
| Missing | 745 |

### Coverage by registry and record kind

| Registry | Kind | Exact | Adapted | Blocked | Missing | Total |
|---|---|---:|---:|---:|---:|---:|
| bigglobe_end_biome_layout | resource | 0 | 0 | 0 | 5 | 5 |
| bigglobe_nether_biome | resource | 0 | 0 | 0 | 6 | 6 |
| bigglobe_overworld_biome_layout | resource | 0 | 0 | 0 | 21 | 21 |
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
| Overworld fields | 74-layer adjunct with raw erosion/snow, hilliness, cliffs, shelf, temperature, source final top and snow chance | Adapted; foliage, moisture and magicalness remain absent |
| Biomes/layouts | Three generic target profiles; no inherited 28-biome selector | Missing |
| Surface/geology | Data-driven target surface/depth profiles and lake mud/clay | Adapted; full source strata selector absent |
| Water | Same-worker lakes/ocean, waterfall source records, render-only ice/lily/sugar-cane attempts | Adapted; overlap, persistent states, vertical volume and solver handoff absent |
| Vegetation | Deterministic Oak-only geometry, flowers/mushrooms and chunk ownership | Adapted; source WoodPalette and other profiles absent |
| Caves/caverns/ores/structures | No general source-compatible 3D feature/volume channel | Missing |
| Nether/End/Skylands | No complete dimension-specific generator/layout/feature runtime | Blocked/Missing per resource |
| Canonical material adapter | JSON-derived candidate source keys only; no full semantic adapter | Missing |

## Decompiled execution contracts

- Overworld decorator implementation: `BigGlobeOverworldChunkGenerator.getFeatures` obtains the `OVERWORLD_SURFACE_DECORATORS` tag as a `SortedFeatureTag`; `BigGlobeChunkGenerator.runDecorators` iterates `getSortedFeatures()` for each Y level, derives `permute(columnSeed, y)`, reseeds each feature with `permute(blockSeed, Identifier.hashCode())`, and restores the column seed after the sequence.
- Overworld column seed: `permute(worldSeed ^ 0xF9C81CB5E3A312C9, x, z)`; feature seed: `permute(permute(columnSeed, y), Identifier(feature).hashCode())`.
- Runtime feature order is the array returned by `SortedFeatureTag.getSortedFeatures()`. The exact comparator used internally by that method is not yet audited; declared JSON tag indices are not claimed to be runtime order.
- Lake surface feature seed contract: `permute(worldSeed ^ 0xA8E28B8E72CA658D, x, z, Identifier(feature).hashCode())` for integer XZ positions in the lake-piece/chunk intersection at fluid surface Y. The exact caller method and structure overlap arbitration remain not fully reconciled.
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
- Lake structure overlap/start ordering is not proven equivalent to Big Globe.
- Full feature ordering and random consumption require audit of the source implementation classes; declared tag order alone is insufficient.
- Water and vegetation output are not persistent source block states and omit source vertical support/collision rules.
- Literal JSON reachability is conservative; compiled classes and dynamic scripts may add dependencies.

## Reproduction

    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/audit_bigglobe_port.ps1 -SourceRoot "<path-to-extracted-Big-Globe-3.12.0>"
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/audit_bigglobe_port.ps1 -SourceRoot "<path-to-extracted-Big-Globe-3.12.0>" -Check

The audit reads the extracted source only and writes these two target deliverables. It does not modify source resources.

**Acceptance state: NOT COMPLETE.** All Missing and Blocked resources remain enumerated in the machine-readable manifest.
