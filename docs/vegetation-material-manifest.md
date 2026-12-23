# Vegetation material manifest

> **Current VoxelTerrain status (2026-12-23):** Nine project material records and deterministic procedural PBR/alpha fallbacks are available; no MIEJOJO archive pixels are committed or redistributed. The active renderer supports crossed double-sided cutout planes. `BlockPositionOffset::MinecraftXz` reproduces the pinned 1.19.2 position-derived X/Z displacement and is shared by mesh rendering, DDA selection, and selection outlines; it is opt-in and leaves legacy records unchanged. The source `block/cross` model's 45-degree/rescaled plane bounds are represented with a 5% inset. The pinned Mojang client audit verifies Dandelion/Poppy use the `FlowerBlock` lifecycle methods `canPlaceAt` and `getStateForNeighborUpdate`. The target maps these to the canonical atomic placement-support check and owner-event `PlantSupport` reducer, with `minecraft:dirt OR minecraft:farmland`. `data/voxel_block_candidates.json` provides version-pinned, data-driven descriptors for Dandelion/Poppy, but both remain `unresolved` and are deliberately absent from the canonical runtime block-state registry until candidate-specific GPU readback/visual acceptance is verified. The supplement loader rejects attempts to change their status or override immutable base identity/source evidence. There is still no VoxelTerrain flora placement pass or verified soil/biome/moisture surface; the current recipe is granite-only. Mushrooms, saplings, leaves, and trees remain separate blocked candidates. CPU CI does not establish GPU pixel parity, foreground gameplay, save/restart, or Phase A acceptance.


This manifest defines the material contract consumed by procedural vegetation. The nine IDs are registered in data/blocks.json. The material catalogue and vegetation renderer use data-driven alpha-cutout and face-variant metadata. Private MIEJOJO source pixels and model JSON remain outside tracked source and are installed only to Git-ignored local runtime paths.

## Support and source-tag contract

The current target branch provides generic, source-pinned support infrastructure but does not promote a vegetation identity.

`BlockSupportFaces` is a declared, serialized capability independent of collision geometry. `BlockSupportRule::BlockTag` resolves through the canonical `BlockStateRegistry`; unknown tags fail closed. `BlockSupportRule::AnyOf` composes tag and explicit-ID alternatives with maximum nesting depth 8, 16 branches per node and 64 total predicate nodes. Empty disjunctions, `None` sentinels and malformed/unknown branches are rejected even if another branch would match.

The registry includes pinned Minecraft 1.19.2 `minecraft:dirt` membership from `InventivetalentDev/minecraft-assets` at ref `1.19.2`, source path `data/minecraft/tags/blocks/dirt.json`, Git blob SHA-1 `a75db4a093fb1a08e190c879218a74a451707851`. It also includes the exact flattened `minecraft:logs` tag closure (36 members) sourced from `data/minecraft/tags/blocks/logs.json`, blob SHA-1 `234e4fee28b2496da8ee9349881a5899718d32ae`, with all 10 nested log-tag source paths and blob hashes pinned in the manifest. The loader reads from the configured data root, validates parent and dependency provenance plus exact flattened membership, and includes tag membership in the registry fingerprint. Tampered, duplicated or missing dependencies and members are rejected. The portable package requires the manifest.

Dandelion/poppy remain unresolved until the exact Minecraft 1.19.2 `PlantBlock.canPlantOnTop` implementation (including any separate farmland alternative) is verified from the pinned client and all model/material/collision/selection/render admission gates pass. A modified 1.19.2 fork suggests dirt-tag OR farmland behavior but is not target-client proof. The generic support-loss and leaf-distance tests use synthetic plant definitions, not real vanilla candidates.

## Plant-family source cross-check (corroborating only)

A pinned third-party 1.19.2 fork was inspected at [`pomidorka1515/64bit-1.19.2@487cfcfb90680936c2dc685546be04c5bd36cb60`](https://github.com/pomidorka1515/64bit-1.19.2/commit/487cfcfb90680936c2dc685546be04c5bd36cb60). It describes `BushBlock` support as `minecraft:dirt` tag membership or `minecraft:farmland`, with `FlowerBlock` inheriting that rule. Its `MushroomBlock` overrides support/light checks and its `SaplingBlock` retains random-tick growth. This source is a modified fork, not the game's pinned Mojang client; it is corroborating evidence only. Exact behavior must still be checked against client SHA-1 `055b30d860ead928cba3849ba920c88b6950b654` before changing any vanilla catalogue status.

The target's generic `AnyOf` resolver and synthetic owner-event tests exercise the two flower support branches, but no dandelion or poppy candidate is admitted. Mushrooms and saplings remain separate blocked behavior families; do not copy the flower support rule onto them.

## Registered materials

| ID | Purpose | Texture paths configured | Runtime behavior |
|---|---|---|---|
| `oak_log` | Trunks and branches | `oak_log.png`, `oak_log_n.png`, `oak_log_s.png`; `oak_log_top.png` and companions for the `top` face | Placeable; procedural logs use bark on sides and end grain on exposed ends |
| `oak_planks` | Building material | `oak_planks.png` and optional PBR companions | Placeable only; never scattered |
| `oak_leaves` | Canopy foliage | `oak_leaves.png` | Generated foliage with alpha mask |
| `oak_sapling` | Placeable growth-origin representation | `oak_sapling.png` | Placeable; growth ticks are not implemented |
| `dandelion` | Yellow flower | `dandelion.png` | Generated ground cover with alpha mask |
| `poppy` | Red flower | `poppy.png` | Generated ground cover with alpha mask; no `rose` ID |
| `brown_mushroom` | Brown ground fungus | `brown_mushroom.png` | Generated ground cover with alpha mask |
| `red_mushroom` | Red ground fungus | `red_mushroom.png` | Generated ground cover with alpha mask |
| `sponge` | Porous building material | `sponge.png`, `sponge_n.png`, `sponge_s.png` | Placeable only; absorption and underwater-structure behavior are not implemented |

All nine entries currently use the existing `timber` physical-material profile as a neutral organic proxy. This assigns collision/placement metadata only; it does not model wood anisotropy, foliage softness, or sponge water absorption.

## Rendering and fallback contract

- `oak_log` declares generic `side` and `top` face variants. The renderer emits bark sides using the base/side material and exposed log ends through `oak_log::top`.
- `alpha_cutoff` is an optional block-texture setting. The terrain vegetation renderer derives cutout use and threshold from this setting instead of duplicating a list of material IDs.
- `procedural_alpha_shape` selects a deterministic fallback silhouette (leaf cluster, flower, mushroom, or sapling) when an authored albedo is absent. The catalogue validator permits this missing albedo only when the setting is explicitly present. The base fallback texels are transparent or opaque; normal sRGB mip filtering can create intermediate edge alpha, and the configured `AlphaMode::Mask` cutoff is applied when those levels are sampled. Explicitly configured normal/specular maps are still required. Legacy blocks without this setting remain opaque.
- Authored texture paths are configured. The owner confirmed on 2026-12-03 that the MIEJOJO textures are original, unreleased assets and authorized internal integration in 25124. This supersedes the old third-party redistribution assumption: extraction and local compilation are permitted for internal use, while the source ZIP remains read-only and extracted/compiled derivatives must remain private. Do not commit, package or release those bytes from the public repository. The local source installer and Git ignore policy are documented in docs/vegetation-source-assets.md. Until the source-faithful model path is implemented, procedural albedo is fallback/test-only and is not the owner's flower artwork.

The configured file names are asset paths, not evidence that the source files are presently installed. The local installer is dry-run-first and has not yet been run against the owner's source archive in this environment. Do not substitute `oak_leave.png` for `oak_leaves.png`, or `red_mushroom_block.png` for the small red mushroom, without explicit asset authorization and visual verification.

## Canonical behavior and placement integration

The target now executes two bounded neighbor behavior families through the existing owner-event scheduler and atomic owner/edit-ledger transaction. Immediate `PlantSupport` removes a synthetic unsupported state after a support edit. `LeafDistanceDecay` recalculates stored distance from six coherent cardinal snapshots; blocks in `minecraft:logs` contribute zero, neighboring leaves contribute their stored distance, and increases propagate after a log is removed. Unavailable owner samples fail closed. Random-tick decay and scheduled behavior remain disabled because the game has no authoritative block-behavior clock or persistence contract.

Face-oriented placement is generic and metadata-driven. A registered `AxisOrientedPlacement` handler maps the exact clicked face to X/Y/Z, preserves unrelated state properties, and rejects restricted/ambiguous definitions. Production input resolves this state using the destination owner's canonical registry after checking shared world identity/revision, then calls the existing atomic placement transaction. A synthetic owner/ledger regression proves that a west-face placement commits `axis=x` into canonical owner state and advances the ledger. No vanilla oak-log mapping is thereby admitted.

Exact branch validation: [run 51233090391](https://github.com/hashin8548-dev/25124/actions/runs/51233090391) passed test-target compilation and all 19 focused commands, including log-tag closure/tamper checks, support predicates, leaf-distance owner-event propagation, face resolution, owner transaction commit, cutout rendering and procedural alpha silhouettes. This is CPU/build evidence only, not GPU pixel or foreground gameplay acceptance.

## Selection and deferred mechanics

The historical column-world selection cycle exposed `oak_log`, `oak_planks`, `oak_sapling`, and `sponge`. In the active VoxelTerrain catalogue, these mappings remain unresolved and none is admitted for placement. Leaves, flowers, and mushrooms are intended as non-colliding crossed-plane visual features only after their canonical definitions and generation ownership are accepted.

The active runtime still has no sapling growth-tick lifecycle, sponge absorption solver, underwater-structure placement context, or generated vegetation placement pass. A generic support resolver and owner-scoped PlantSupport neighbor executor now exist, but only synthetic test definitions exercise that contract; dandelion/poppy remain unresolved until their exact source tag/support, model, collision and selection metadata is accepted. Leaf-distance decay and other behavior families remain deferred.


## Owner source-art authorization and local install

The owner confirmed authorship and internal 25124 use on 2026-12-03. Use the private local importer documented in docs/vegetation-source-assets.md; do not treat the superseded README redistribution assumption as an internal-use prohibition. The source ZIP and derivatives remain private. No local source import or model rendering is claimed until the importer is run on the connected workstation and the original models are consumed by VoxelTerrain.
