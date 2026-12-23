# Vegetation material manifest

> **Current VoxelTerrain status (2026-12-23):** The nine project material records, face variants, alpha-cutoff settings and deterministic procedural fallback silhouettes remain registered. The active VoxelTerrain renderer supports Opaque, Cutout and DoubleSidedCutout materials plus crossed-plane plant geometry; a missing authored albedo is allowed only with explicit `procedural_alpha_shape`, and referenced auxiliary maps remain mandatory. Generic runtime foundations now include bounded `BlockSupportRule::AnyOf`, pinned `minecraft:dirt` and `minecraft:logs` membership, immediate owner-event leaf-distance propagation, and face-oriented placement committed through same-owner and cross-owner owner/edit-ledger transactions. Synthetic flower owner-event tests now cover both the dirt-tag and explicit farmland support alternatives. Exact validated head [`596ce48c`](https://github.com/hashin8548-dev/25124/commit/596ce48cc8baaba23b9c23935a4d31d419f58bc2) passed compilation and all 21 focused regressions in [run 51235912044](https://github.com/hashin8548-dev/25124/actions/runs/51235912044). These synthetic tests do not admit or generate any flora ID. A separate third-party Minecraft 1.19.2 fork cross-check suggests flower support is dirt-or-farmland, but it is not the pinned Mojang client and cannot authorize candidate admission. Mushrooms use distinct support/light behavior and saplings require random-tick growth. Dandelion, poppy, mushrooms, oak log, oak leaves and sapling remain unresolved; no VoxelTerrain vegetation placement pass, tree-trunk collision or live GPU visual acceptance exists. The current recipe is granite-only without a verified soil/biome/moisture surface. MIEJOJO source pixels remain absent and are not redistributed.


This manifest defines the material contract consumed by procedural vegetation. The nine IDs are registered in `data/blocks.json`. The material catalogue and vegetation renderer use data-driven alpha-cutout and face-variant metadata; no MIEJOJO source pixels are included in this repository.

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
- Authored texture paths are configured, but the corresponding MIEJOJO archive textures have not been copied into the repository. Its README restricts redistribution without permission, so no extracted pixels are committed or packaged. Until separately licensed assets are supplied at those paths, startup uses generated procedural PBR maps.

The configured file names are expected future asset paths, not evidence that the source files are presently installed. Do not substitute `oak_leave.png` for `oak_leaves.png`, or `red_mushroom_block.png` for the small red mushroom, without explicit asset authorization and visual verification.

## Canonical behavior and placement integration

The target now executes two bounded neighbor behavior families through the existing owner-event scheduler and atomic owner/edit-ledger transaction. Immediate `PlantSupport` removes a synthetic unsupported state after a support edit. `LeafDistanceDecay` recalculates stored distance from six coherent cardinal snapshots; blocks in `minecraft:logs` contribute zero, neighboring leaves contribute their stored distance, and increases propagate after a log is removed. Unavailable owner samples fail closed. Random-tick decay and scheduled behavior remain disabled because the game has no authoritative block-behavior clock or persistence contract.

Face-oriented placement is generic and metadata-driven. A registered `AxisOrientedPlacement` handler maps the exact clicked face to X/Y/Z, preserves unrelated state properties, and rejects restricted/ambiguous definitions. Production input resolves this state using the destination owner's canonical registry after checking shared world identity/revision, then calls the existing atomic placement transaction. A synthetic owner/ledger regression proves that a west-face placement commits `axis=x` into canonical owner state and advances the ledger. No vanilla oak-log mapping is thereby admitted.

Exact branch validation: [run 51233090391](https://github.com/hashin8548-dev/25124/actions/runs/51233090391) passed test-target compilation and all 19 focused commands, including log-tag closure/tamper checks, support predicates, leaf-distance owner-event propagation, face resolution, owner transaction commit, cutout rendering and procedural alpha silhouettes. This is CPU/build evidence only, not GPU pixel or foreground gameplay acceptance.

## Selection and deferred mechanics

The historical column-world selection cycle exposed `oak_log`, `oak_planks`, `oak_sapling`, and `sponge`. In the active VoxelTerrain catalogue, these mappings remain unresolved and none is admitted for placement. Leaves, flowers, and mushrooms are intended as non-colliding crossed-plane visual features only after their canonical definitions and generation ownership are accepted.

The active runtime still has no sapling growth-tick lifecycle, sponge absorption solver, underwater-structure placement context, or generated vegetation placement pass. A generic support resolver and owner-scoped PlantSupport neighbor executor now exist, but only synthetic test definitions exercise that contract; dandelion/poppy remain unresolved until their exact source tag/support, model, collision and selection metadata is accepted. Leaf-distance decay and other behavior families remain deferred.
