# Procedural vegetation generation

Status: vegetation generation and chunk rendering are integrated. Vegetation block registration/source-texture installation and in-game visual acceptance remain pending. The project-owned source directory is referenced by the existing compiled texture manifests.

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

- `cargo fmt --all -- --check`: passed.
- `cargo check --offline --profile ci --jobs 1`: passed.
- `git diff --check`: passed (the working tree emits line-ending conversion warnings for pre-existing LF files).
- Focused adjacent-chunk generation test: passed; adjacent chunks generated in forward and reverse order produce identical vegetation payloads.
- Full `cargo test --offline --profile ci --jobs 1 -- --test-threads=1`: 8 texture-compiler tests passed; 362 of 373 main-crate tests passed. All 16 vegetation-specific tests passed. Eleven unrelated/shared-WIP failures remained: one material catalog ordering assertion, two Big Globe field-reference assertions, seven Big Globe lake/water feature assertions (five generated-chunk panics caused by indexing an empty biome array, plus lake ice/sugar-cane reference mismatches), and one geological-sidewall material-strata assertion. These failures are outside the vegetation feature module; investigate the active material/world-generation WIP before treating the complete project suite as green.
- In-game visual review was not performed: no game process was running during the audit and none of the nine vegetation diffuse textures was installed.

The full-suite result above is the captured run before the final one-metre halo margin was raised from 12 m to 13 m to include the maximum half-leaf-card extent in spacing-conflict reconstruction. After that final change, `cargo test --offline --profile ci --jobs 1 vegetation -- --test-threads=1` passed all 16 matching tests.
