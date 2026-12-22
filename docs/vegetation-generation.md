# Procedural vegetation generation

> **Current VoxelTerrain status (2026-12-22):** This document is the historical NaturalTerrain vegetation-generation record; that generation path remains inactive. The current VoxelTerrain renderer now supports alpha-cutout and double-sided cutout materials, crossed-plane plant geometry, and deterministic procedural alpha silhouettes. The catalogue loader permits an absent authored albedo only when that material explicitly declares a procedural alpha shape; explicitly referenced auxiliary maps remain required. These are renderer/material primitives only: there is still no generated vegetation feature payload, placement pass, tree-trunk collision integration, or live visual acceptance. All candidate flora identities remain unresolved in the canonical voxel catalogue. The active world recipe generates granite only and exposes no source-grounded soil/biome/moisture surface input. Do not infer vegetation placement or revive NaturalTerrain from this renderer work. Current branch head: [`1fc5fb56`](https://github.com/hashin8548-dev/25124/commit/1fc5fb5632e77818c3601af125cc674980868832); see [Actions run 51188651590](https://github.com/hashin8548-dev/25124/actions/runs/51188651590).


Historical status at the time this design was written: vegetation generation and chunk rendering were integrated in the earlier NaturalTerrain path. The nine material definitions are now registered, but authored source-texture installation and in-game visual acceptance remain pending; this path is not wired into current VoxelTerrain. The project-owned source directory is referenced by the existing compiled texture manifests.

## Generation ownership

Vegetation is generated synchronously inside the existing terrain worker path:

`WorldGeneration::NaturalTerrain → TerrainParameters → generation::generate_chunk → TerrainChunkData`.

`TerrainChunkData::vegetation` is a render-ready feature payload in the same immutable recipe/seed snapshot as the heightfield and Big Globe water state. No vegetation plugin, scheduler, worker, mutable global RNG, voxel terrain, or separate world-generation lifecycle is introduced.

Positions in `VegetationChunkData` are relative to the terrain chunk root: X/Z are metres from the chunk minimum and Y is relative to `TerrainParameters::base_height_m`.

## Oak profiles and placement

`TreeProfile` describes supported biome IDs, trunk height/radius, branch count and attachment interval, branch length and rise, canopy radius/half-height/density, minimum spacing, soil/moisture/temperature limits, slope limit, and maximum dimensions.

| Profile | Trunk height | Canopy radius | Canopy half-height | Branches | Minimum spacing |
|---|---:|---:|---:|---:|---:|
| Compact | 5.0–6.5 m | 2.3–2.9 m | 1.45–1.9 m | 3–4, 2–3 cells | 7.0 m |
| Standard | 6.5–8.5 m | 3.0–3.7 m | 1.8–2.35 m | 3–4, 3–4 cells | 7.2 m |
| Broad canopy | 7.5–9.5 m | 3.65–4.25 m | 2.0–2.65 m | 3–4, 3–4 cells | 7.5 m |

Trunk segments are vertical and rooted at the exact cell-centre surface height for the current terrain mesh triangulation: the mean of the south-east and north-west diagonal vertices. Slope eligibility uses the steeper of the two terrain triangles. Branches originate on the trunk and extend along cardinal directions with independent attachment heights, rise, length, and branch salts. Leaves are emitted as five shaped height layers with deterministic cell-level density and are retained only near a trunk/branch support segment. Each leaf card is rejected unless its full bottom edge clears the maximum of the four terrain vertices in its cell, preventing canopy geometry from intersecting hillsides.

Candidate anchors use a world-aligned 9 m lattice with ±1 m deterministic jitter. Independent feature salts drive anchor jitter, profile choice, dimensions, branch layout, canopy layout, and leaves. Tree conflicts use an order-independent local-minimum priority based on the per-feature seed hash and absolute anchor coordinate. The 13 m reconstruction halo covers the 4.75 m maximum canopy-card reach (4.25 m radius plus half-card width) plus the 7.5 m maximum spacing conflict radius for features that can contribute geometry to a chunk. The worker also queries lake placements over that expanded absolute-coordinate bound so root height, soil, and water eligibility remain identical for candidate anchors reconstructed by neighboring chunks.

Tree eligibility uses the current biome ID, sampled temperature/moisture, surface-soil depth, exposed-rock and lake-clay state, actual surface slope, and water occupancy/source surface. There are no invented climate or water signals. The inspected world recipe currently defines only `alpine`, `arid`, and `temperate`; the oak profiles target `temperate` only. Additional forest/woodland profiles should be enabled only when those biome definitions are actually added to the recipe.

## Chunk ownership and geometry

The feature generator reconstructs the same deterministic candidate set in the chunk halo. It assigns:
- Trunks and trunk colliders to the chunk containing the anchor cell.
- Each branch half to the chunk owning its adjacent one-metre cell; the cylinder is split at the shared cell boundary.
- Each leaf card to its absolute XZ cell. Overlapping canopy candidates use a deterministic nearest-canopy/hash tie-break.
- Ground plants to their absolute placement cell.

This avoids generating one full tree in multiple chunks. Render features are child entities of the existing terrain chunk root and are therefore cleaned up with that root. They are deliberately not inserted into the terrain-surface refresh entity list.

## Ground cover

Dandelions and Poppies use separate material IDs selected on deterministic open-ground candidate cells. The gate checks supported biome, temperature, moisture, soil, exposed rock, water, and slope; flower positions under oak canopies are excluded.

Brown and Red Mushrooms use separate IDs and only pass a damp, shaded temperate gate. Shade is derived from the generated oak canopy set rather than a global or invented light field; a trunk-radius clearance check keeps mushrooms from intersecting tree trunks.

Ground plants and foliage use crossed double-sided quads and alpha-mask material clones. They add no collision geometry.

## Rendering and collision

Tree log segments render as cylinder meshes. Bark faces use `oak_log`; exposed ends use the generic `oak_log::top` face-variant material handle when configured, falling back to the base log material if the variant is unavailable. Leaves, flowers, and mushrooms use alpha-mask clones of their block materials.

The trunk collision cylinders are appended to the existing static terrain chunk trimesh. There is no Avian entity per tree segment, and no collision for branches, leaves, flowers, or mushrooms.

## Deferred runtime features

- Oak Sapling has no growth-tick implementation in the existing block-world lifecycle. It remains a placeable material/growth-origin representation only; player-planted saplings do not currently grow in-game.
- Oak Planks are placeable only and are not included in natural feature kinds.
- Sponge is placeable only. Natural underwater placement is deferred because the current inspected architecture does not expose an underwater-structure feature context.
- Collision covers trunks only. Branch and canopy collision are intentionally omitted.

## Material/texture handoff

See [vegetation-material-manifest.md](vegetation-material-manifest.md) for the registered nine-ID manifest, face-variant and alpha-cutout requirements, placeable/generated-only split, and deferred mechanics. The MIEJOJO archive's redistribution restrictions are respected: no archive pixels are committed or packaged. Expected authored texture paths remain configured, and deterministic procedural PBR/alpha silhouettes fill the gap until separately authorized assets are supplied. Do not substitute unrelated foliage or mushroom-block textures.

## Verification snapshot

- Historical terrain/vegetation generator integration at parent commit `c481069` passed `cargo fmt --all -- --check` and `cargo check --offline --profile ci --jobs 1` in the connected working tree. A subsequent local full run reported 374 application tests and 8 texture-compiler tests, but its worktree also contained separate uncommitted liquid-simulation WIP; those results are not a clean validation of this feature branch.
- On the current `integration/natural-terrain-vegetation-wip` branch, the VoxelTerrain renderer foundation and procedural fallback have been repaired and given a branch-scoped Linux Actions workflow. The latest workflow includes test-target compilation and eight focused renderer/support regressions. [Exact-head run 51188651590](https://github.com/hashin8548-dev/25124/actions/runs/51188651590) targets `1fc5fb5632e77818c3601af125cc674980868832` and is queued; no fresh compile/test pass is claimed yet. Earlier pushes cancelled preceding runs before all tests completed.
- The historical Linux validation at `b3a18bdd` passed `cargo check --tests --profile ci` and four focused renderer regressions. It did not provide GPU pixel readback or live gameplay acceptance. Vulkan readback was unavailable in that Colab runtime, and repository-wide formatting remained non-green.
- No in-game foliage visual review has been performed. MIEJOJO source textures remain absent and are not redistributed. Procedural silhouettes are a target-side fallback, not source texture provenance or pixel parity.

Reproduce the current CPU/build gate with:

    cargo check --locked --tests --profile ci --jobs 2

