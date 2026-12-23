# Procedural vegetation generation

> **Current VoxelTerrain status (2026-12-23):** The historical NaturalTerrain vegetation path remains inactive. The canonical VoxelTerrain renderer supports Opaque/Cutout/DoubleSidedCutout materials, Minecraft-style crossed planes, deterministic procedural alpha silhouettes, and an opt-in `BlockPositionOffset::MinecraftXz` capability. The offset is derived from absolute block X/Z using pinned 1.19.2 rendering-seed arithmetic and is applied consistently to block meshes, DDA selection, and selection outlines; legacy definitions default to no offset. Admission guards require collision-free, non-occluding, non-supporting blocks, non-culling visuals, and cell-local selection boxes. Crossed-plane geometry represents the source `block/cross` model's 45-degree/rescaled planes with a 5% inset. The pinned Mojang 1.19.2 audit identifies Dandelion and Poppy as `FlowerBlock` with `canPlaceAt` and `getStateForNeighborUpdate`; the existing atomic placement-support check and owner-event `PlantSupport` reducer cover those methods using `minecraft:dirt OR minecraft:farmland`. `data/voxel_block_candidates.json` describes Dandelion and Poppy with crossed-plane rendering, procedural-alpha material handles, the source 6×10×6 outline, no collision, and XZ offset. Both remain `unresolved` and are not registered in `BlockStateRegistry`: candidate-specific GPU render acceptance is absent. The world still generates granite only and exposes no source-grounded soil/biome/moisture surface or vegetation placement pass, so no flowers or trees are generated. Mushrooms and saplings remain blocked on distinct source behavior and lifecycle contracts. CPU/build evidence is not GPU pixel, foreground gameplay, save/restart, or Phase A acceptance.


Historical status at the time this design was written: vegetation generation and chunk rendering were integrated in the earlier NaturalTerrain path. The nine material definitions are now registered, but authored source-texture installation and in-game visual acceptance remain pending; this path is not wired into current VoxelTerrain. The existing project-owned source directory is referenced by the compiled terrain texture manifests. Private vegetation source import is a separate explicit local operation.

## Private Minecraft model parser, inheritance and CPU geometry foundation (2026-12-23)

The active branch contains a source-preserving parser in `src/voxel/minecraft_model.rs` and an independent CPU quad expander in `src/voxel/minecraft_model_geometry.rs`.

The parser preserves element model-space bounds (including valid values outside 0..16 and zero-thickness planes), rotation origin/axis/angle/rescale, shade, per-face texture tokens/UV/quarter-turn rotation/cullface/tint index, and raw parent identifiers. It rejects non-finite or inverted bounds, coordinates outside Minecraft's [-16,32] model range, elements with no faces, malformed face UV rotation, and an explicit null `elements` member. The raw AST distinguishes omitted `elements` from an explicit empty list.

`MinecraftModelSet` resolves a bounded parent chain (maximum 64 documents), rejects missing parent documents/cycles/depth overflow, defaults unqualified parent identifiers to the `minecraft` namespace, and merges texture variables from parent to child so child values shadow inherited keys. Runtime geometry fallback matches the model-baker behavior: with a parent, an empty child element list inherits parent elements; a non-empty child list replaces parent geometry rather than appending. An empty root model resolves to no geometry. The [Minecraft block model format](https://minecraft.wiki/w/Block_model) describes the parent/child model relationship, and the pinned version's [Yarn 1.19.2 JsonUnbakedModel API](https://maven.fabricmc.net/docs/yarn-1.19.2%2Bbuild.11/net/minecraft/client/render/model/json/JsonUnbakedModel.html) exposes parent links, element access and model/texture dependency traversal. The empty-list fallback and quad conventions were also cross-checked against a decompiled 22w43a snapshot ([source commit](https://github.com/exdj158/MinecraftDeobfuscated-Yarn/commit/417a95b64892587c5c1c099e17f6fffd1a5151db)); that snapshot is close to, but not the exact pinned 1.19.2 client source, so exact-client parity remains a validation item.

The CPU expander emits one quad per declared face with four ordered vertices. It calculates default face UV rectangles, applies source quarter-turn UV mapping, transforms positions around element rotation origins using axis-angle rotation and the model-baker rescale factors, and preserves per-face cullface/tint/shade data and resolved texture-reference outcomes. Vertex positions and UV values are normalized by 16 but are not clamped. Zero-thickness and zero-area faces remain represented; degenerate faces expose no fabricated normal. Unresolved variables (including Poppy's `#missing`) remain attached to geometry and are never substituted or dropped.

The exact code head [408ef0a9](https://github.com/hashin8548-dev/25124/commit/408ef0a94f1e7877e81a5fcc0f17362d0f3ed484) passed [Actions run 51341763992](https://github.com/hashin8548-dev/25124/actions/runs/51341763992): all 48 workflow steps passed, including test-target compilation, 25 model parser/parent graph/quad geometry unit tests, importer safety tests, existing renderer/support/owner-event regressions, and Dirt/flower software-Vulkan readbacks. The readback adapter is Mesa Lavapipe/llvmpipe, not a discrete GPU. The flower readback still uses the existing procedural alpha fallback; it is not a render of the owner's source art.

This is still a CPU geometry foundation only. It does not load model documents from resource packs, load texture images or GPU handles, group faces into per-material batches, apply block-state model orientation, bind into the live `ModelGeometry::Custom` mesher, or create chunk-owned production render meshes. The owner's real Dandelion/Poppy models and textures remain uninspected because ACER is offline. Dandelion/Poppy remain unresolved and absent from the production registry and generation path.

## Current VoxelTerrain support and tag infrastructure (2026-12-23)

The renderer/material work is now accompanied by a narrow, tested support lifecycle and a canonical tag registry. These systems do not activate the historical vegetation generator.

- `BlockSupportFaces` describes explicit support faces independently of collision geometry, selection, occlusion and visual model geometry. Legacy serialized definitions default to no declared support. Same-owner and cross-owner placement validate support before publishing owner epochs or the edit ledger.
- `BlockSupportRule::AnyOf` composes tag and explicit-ID rules. Validation and runtime evaluation are both bounded (maximum depth 8, 16 alternatives per node, 64 total nodes); empty disjunctions, `None` branches, unknown tags and unsupported predicates fail closed.
- The terrain loop ingests bounded owner events and samples coherent source/cardinal snapshots. Immediate `PlantSupport` loss removes synthetic unsupported blocks; `LeafDistanceDecay` neighbor updates sample six cardinal neighbors, treat a block in `minecraft:logs` as distance zero, and propagate both distance decreases and increases after support/log removal. Unavailable owners remain deferred, never air. Random/scheduled ticks and actual leaf decay remain disabled because no authoritative behavior clock and persistence contract exist.
- Two owner-event regressions exercise the flower-style support disjunction through canonical owner snapshots and ledger commits: one uses a pinned dirt-tag member (`minecraft:grass_block`), and one uses the explicit `minecraft:farmland` ID. Both use a synthetic `test:flower`; no vanilla candidate is admitted by these tests.
- A 1.19.2 third-party fork source cross-check suggests `FlowerBlock` inherits a `DIRT OR FARMLAND` support predicate, while mushrooms override their support/light checks and saplings retain random-tick growth. The fork is not the pinned Mojang client. Dandelion/poppy remain unresolved until their behavior is verified against target client SHA-1 `055b30d860ead928cba3849ba920c88b6950b654`; mushrooms and saplings remain separate blocked families.
- Face-oriented placement reads `AxisOrientedPlacement` from the selected block's canonical definition, maps the unambiguous clicked face to X/Y/Z, preserves other state properties, and commits through the existing owner-plus-ledger path. The destination owner must share the source world ID/revision; restricted axes and ambiguous handlers fail closed. End-to-end tests use a synthetic pillar, not an admitted vanilla log.
- `data/voxel_block_tags.json` contains pinned Minecraft 1.19.2 `minecraft:dirt` and flattened `minecraft:logs` membership. The latter has 36 members and pins all 10 nested tag source blobs as well as the parent tag. The loader reads from `CatalogueLoadContext.data_root`, validates exact membership/source closure, and includes tags in the canonical registry fingerprint. The portable Windows package requires the manifest.
- These primitives do not admit flowers or trees. Dandelion/poppy remain unresolved until the exact pinned-client `PlantBlock.canPlantOnTop` predicate (including farmland), complete models/materials, collision/selection and target rendering are accepted. Oak log/leaves and mushroom identities also remain unresolved; no candidate is installed into the runtime catalogue.

Validated head: [`596ce48cc8baaba23b9c23935a4d31d419f58bc2`](https://github.com/hashin8548-dev/25124/commit/596ce48cc8baaba23b9c23935a4d31d419f58bc2). [Actions run 51235912044](https://github.com/hashin8548-dev/25124/actions/runs/51235912044) passed `cargo check --locked --tests --profile ci --jobs 2` and all 21 focused commands, covering renderer, material fallback, bounded support predicates, dirt/log tag closure and tamper rejection, both flower support alternatives through owner events, leaf-distance propagation, and same-/cross-owner axis-oriented placement. This is CPU/build acceptance only; GPU pixel, save/restart and foreground gameplay acceptance remain separate.

## Voxel behavior and placement foundations (2026-12-23)

The following code is now part of the active canonical VoxelTerrain path; none of it revives the heightfield generator.

- `BlockSupportRule::AnyOf` allows data-driven disjunctions while imposing depth, branch and total-node budgets. All branches are evaluated so a matching alternative cannot mask malformed or unknown source predicates.
- The pinned `minecraft:logs` closure allows generic leaf-distance sampling without a hardcoded list of individual log IDs. The owner-event executor reads the target leaf state and coherent cardinal snapshots, commits a changed distance through the world edit ledger, and lets the next owner event propagate the result. Synthetic end-to-end coverage removes a log and observes two successive distance increases. Random-tick leaf decay is not implemented.
- `resolve_block_placement_state` applies exactly one registered axis-oriented handler to the selected state using the clicked face. The production interaction path resolves against the destination owner's registry after checking shared world identity/revision, then passes the resolved state into `place_target_across_owners_with_ledger`. A synthetic owner transaction proves the resolved axis survives canonicalization and edit-ledger commit.
- The exact-head Linux Actions gate at [run 51233090391](https://github.com/hashin8548-dev/25124/actions/runs/51233090391) passed compilation and all 19 focused commands.

These are reusable mechanics, not vanilla candidate admission. In particular, the oak-log state is still unresolved because its block model/state, material, collision, selection, render evidence and complete placement-source mapping have not all passed the catalogue gate. No trees or ground-cover features are generated yet.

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

See [vegetation-material-manifest.md](vegetation-material-manifest.md) for the registered nine-ID manifest, face-variant and alpha-cutout requirements, placeable/generated-only split, and deferred mechanics. The owner authorized internal 25124 integration of the original, unreleased MIEJOJO artwork on 2026-12-03. The source archive remains read-only; exact source models/textures may be installed and compiled locally, but source and derivative bytes remain Git-ignored and must not be committed, packaged or released from the public repository. See docs/vegetation-source-assets.md. Existing procedural flower masks are temporary renderer fallback tests, not substitutes for the owner's original artwork or final visual acceptance. Do not substitute unrelated foliage or mushroom-block textures.

## Verification snapshot

- Historical terrain/vegetation generator integration at parent commit `c481069` passed `cargo fmt --all -- --check` and `cargo check --offline --profile ci --jobs 1` in the connected working tree. A subsequent local full run reported 374 application tests and 8 texture-compiler tests, but its worktree also contained separate uncommitted liquid-simulation WIP; those results are not a clean validation of this feature branch.
- On the current `integration/natural-terrain-vegetation-wip` branch, [exact-head Actions run 51332803425](https://github.com/hashin8548-dev/25124/actions/runs/51332803425) passed at code/test head `e02f5efbc0d59c402860ae368fe76de8045339d9`. It passed the private vegetation importer and audited model-structure tests, test-target compilation, all focused renderer/support regressions, and software-Vulkan readbacks. This validates tooling and existing renderer tests, not the user's real source archive or source-art pixel parity. The GPU adapter is Mesa llvmpipe CPU/Vulkan. The ACER workstation is offline, so the local installer remains unexecuted and no owner assets were imported.
- The historical Linux validation at `b3a18bdd` passed `cargo check --tests --profile ci` and four focused renderer regressions. It did not provide GPU pixel readback or live gameplay acceptance. Vulkan readback was unavailable in that Colab runtime, and repository-wide formatting remained non-green.
- No in-game foliage visual review has been performed. MIEJOJO source models/textures remain absent from the tracked repository; the private installer has not yet been run because the connected ACER is offline. Procedural silhouettes are fallback-only renderer tests, not source artwork, source texture provenance or pixel parity.

Reproduce the current CPU/build gate with:

    cargo check --locked --tests --profile ci --jobs 2

