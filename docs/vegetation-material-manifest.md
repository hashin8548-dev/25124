# Vegetation material manifest

> **Current VoxelTerrain status (2026-12-22):** The nine material records, face-variant metadata, alpha-cutoff configuration and deterministic procedural fallback silhouettes remain registered in project data. The VoxelTerrain renderer now supports Opaque, Cutout and DoubleSidedCutout block materials plus crossed-plane geometry; plants use the double-sided cutout path. Missing authored albedo is accepted only when `procedural_alpha_shape` is explicitly declared, and missing explicitly referenced normal/specular maps remain errors. These changes do not generate or place vegetation: there is no VoxelTerrain vegetation feature payload or placement pass, and all flora catalogue mappings remain unresolved. The active world recipe is granite-only, with no soil/biome/moisture surface signal. The configured MIEJOJO textures are absent and their pixels are not redistributed. Current branch: [`1fc5fb56`](https://github.com/hashin8548-dev/25124/commit/1fc5fb5632e77818c3601af125cc674980868832); [Actions run 51188651590](https://github.com/hashin8548-dev/25124/actions/runs/51188651590) is queued.


This manifest defines the material contract consumed by procedural vegetation. The nine IDs are registered in `data/blocks.json`. The material catalogue and vegetation renderer use data-driven alpha-cutout and face-variant metadata; no MIEJOJO source pixels are included in this repository.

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

## Selection and deferred mechanics

The historical column-world selection cycle exposed `oak_log`, `oak_planks`, `oak_sapling`, and `sponge`. In the active VoxelTerrain catalogue, these mappings remain unresolved and none is admitted for placement. Leaves, flowers, and mushrooms are intended as non-colliding crossed-plane visual features only after their canonical definitions and generation ownership are accepted.

The active runtime still has no sapling growth-tick lifecycle, sponge absorption solver, underwater-structure placement context, or generated vegetation placement pass. A generic support resolver and owner-scoped PlantSupport neighbor executor now exist, but only synthetic test definitions exercise that contract; dandelion/poppy remain unresolved until their exact source tag/support, model, collision and selection metadata is accepted. Leaf-distance decay and other behavior families remain deferred.
