# Vegetation material manifest

Prepared for the shared material-registry / source-texture agent. This file is additive; do not replace existing block definitions or installer entries.

## Requested IDs and roles

| ID | Role | Required diffuse source candidate | PBR candidates | Natural generation |
|---|---|---|---|---|
| `oak_log` | Oak trunks and branches | `oak_log.png` (bark side); `oak_log_top.png` (end grain) | Both bark and end-grain variants have matching `_n.png` and `_s.png` maps | Generated as log geometry |
| `oak_planks` | Placeable building material | `oak_planks.png` | `oak_planks_n.png`, `oak_planks_s.png` | Never scattered |
| `oak_leaves` | Oak canopy foliage | `oak_leaves.png`; project source also has singular `oak_leave.png` candidate | No exact `oak_leaves_n/s`; no companion maps for `oak_leave.png` | Generated canopy; requires alpha cutout |
| `oak_sapling` | Placeable sapling / future growth origin | `oak_sapling.png` | Not found | Not naturally scattered by this feature pass |
| `dandelion` | Open-ground yellow flower | `dandelion.png` | No `_n.png` or `_s.png` | Sparse ground cover; alpha cutout |
| `poppy` | Open-ground red flower (current name; **not** `rose`) | `poppy.png` | No `_n.png` or `_s.png` | Sparse ground cover; alpha cutout |
| `brown_mushroom` | Damp/shaded ground fungus | `brown_mushroom.png` | Not found | Sparse shaded ground cover; alpha cutout |
| `red_mushroom` | Damp/shaded ground fungus | `red_mushroom.png` | Not found; `red_mushroom_block.png` is a different mushroom-block texture and must not be substituted | Sparse shaded ground cover; alpha cutout |
| `sponge` | Placeable porous material | `sponge.png` | `sponge_n.png`, `sponge_s.png` | No random placement; underwater-structure placement deferred until such a feature context exists |

## Project-owned source inventory

The exact-name inventory was performed against the project-owner source directory referenced by the existing compiled texture manifests. These files are project-owned and eligible for normal repository tracking and portable packaging. This is an inventory of that directory only; it does not assert that a texture is absent from every other source location.

- `oak_log.png`, `oak_log_n.png`, `oak_log_s.png`
- `oak_log_top.png`, `oak_log_top_n.png`, `oak_log_top_s.png`
- `oak_planks.png`, `oak_planks_n.png`, `oak_planks_s.png`
- `oak_leave.png` (singular, diffuse only; visual alias candidate for `oak_leaves`)
- `dandelion.png`, `poppy.png` (diffuse only)
- `sponge.png`, `sponge_n.png`, `sponge_s.png`

No exact `oak_leaves.png`, `oak_sapling.png`, `brown_mushroom.png`, or `red_mushroom.png` entry was found in this directory. `red_mushroom_block.png` is a different block texture and must not be substituted for the small red mushroom plant. The singular `oak_leave.png` remains only a candidate alias and should be visually inspected before it is assigned to the `oak_leaves` material.

## Integration requirements

1. Reuse existing registry entries if another agent adds them; at the time of this audit all nine IDs were absent from the working registry.
2. Add only these nine definitions; preserve the current dirt, geological-material, world, and water WIP.
3. For `oak_log`, support generic face variants: `side` uses `oak_log` maps and `top` uses `oak_log_top` maps. Trunk/branch side faces must use bark and exposed ends must use end grain. The current renderer-side `BlockTextureDefinition.face_variants` schema field had no consumers in the audited loader/renderer yet; verify and implement the material-handle path before claiming the face variants work.
4. Leaves, flowers, mushrooms, and sapling require binary alpha-cutout material behavior (not opaque foliage and preferably not blended transparent sorting).
5. Diffuse, normal, and specular availability is per texture as listed above; do not infer companions for maps that are absent.
6. `oak_planks` and `sponge` remain user-placeable only. Sponge stays out of generic beach/cave/ocean scatter.
7. Material IDs must remain unique; do not add `rose`.
