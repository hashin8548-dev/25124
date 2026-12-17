---
project: 25124
record_kind: p1_23_render_model_collision_implementation
author: agent:orpheus
date: 2026-12-15
status: implementation-draft
confidence: high_for_readback_and_pinned_granite_source_graph; unverified_for_compilation_and_runtime
tags:
  - phase-a
  - voxel
  - rendering
  - model-state
  - meshing
  - collision
  - product-identity
---

# Phase A — P1-23 rendering, model and collision products

**Disposition:** P1-23's revision-aware builders and official Granite CPU fixture are now integrated into the production terrain source path on the ACER checkout. Initial generation and asynchronous per-source-chunk rebuilds invoke render, full-collider and partial-collider builders with one captured owner revision and reject mismatched identity maps. The installed render/collider pair retains that per-chunk identity; rebuilt output is revalidated against a fresh owner/halo snapshot immediately before replacement. Spawn readiness, interaction gating and player movement now consult current per-chunk products, while region-wide collision readiness requires every currently loaded owned chunk. The build snapshot still validates the complete owned-region fingerprint, but installed geometry identities contain stable global geometry provenance plus target/cardinal chunk revisions and serialized-content fingerprints, avoiding region-wide rebuild fan-out while still detecting same-revision content replacement. Catalogue admission remains closed pending candidate-specific GPU acceptance. No build, test, compiler, formatter, renderer, GPU, application or save operation was run, so the source remains uncompiled and unverified.

This is not catalogue admission or runtime acceptance. The schema-v4 Granite entry is still unresolved and the production catalogue loader still gates registration on status. The fixture deliberately reads that descriptor directly and registers it into an isolated in-memory test registry; it does not change the catalogue, loader, world or installed terrain.

## 1. Original P1-23 kickoff baseline and execution boundary

The following was the original P1-23 kickoff baseline, not the later parallel-continuation rebaseline. The P1-23 historical continuation is recorded in Section 10; the sole-agent Phase A continuation is recorded in Section 11.

| Item | Observed before the original P1-23 edits |
|---|---|
| Workspace | `C:\Users\sfesg\Projects\25124` |
| Branch | `integration/natural-terrain-vegetation-wip` |
| HEAD | `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52` |
| Upstream | two commits ahead of local HEAD |
| Git status porcelain entries | 113 |
| Staged paths | 0 |
| Tracked modified paths | 66 |
| Untracked paths | 66 |
| Existing owned files | all three target files already existed as untracked WIP |
| Cargo / rustc processes | none observed |
| Applicable AGENT.md / AGENTS.md | none found under the project tree |

The initial checkout contained substantial unrelated terrain, voxel, persistence, liquid, material, configuration, script and world-save WIP. All pre-existing changes and the original source archives were left in place. No staging, commit, push, branch movement, reset, rebase, stash, clean, catalogue mutation, world-save write or scheduler edit was performed.

P1-23 source authoring only. Cargo, rustc, compile, build, test, GPU/offscreen readback, app launch, process control and save operations were not run. The test code and future GPU predicates below are authored evidence only, not test results.

## 2. Owned files changed

| Path | Responsibility added or changed |
|---|---|
| `src/terrain/voxel_mesh.rs` | Revision-aware render entry point; chunk product identities on render output; official Granite graph resolver and CPU production-path fixture; existing P1-05A candidate GPU fixture now uses the official Granite model descriptor and real production material-key resolver for Granite. |
| `src/terrain/voxel_collision.rs` | Revision-aware full-cube collision product wrapper, returning per-source-chunk product identities alongside collision meshes. |
| `src/terrain/voxel_state_cache.rs` | Strict immutable build-snapshot capture and validation; stable region-layout identity; geometry-only owner provenance; target/cardinal revision and content identity; explicit unloaded-set and W/E/N/S provenance; install-revalidation predicate. |
| `src/terrain/mod.rs` | Production initial and async rebuild integration; exact builder-map parity; captured identity retention; final owner/halo revalidation; loaded-source collision readiness; unloaded product removal; spawn/interaction gating. |
| `src/world/player_spawn.rs` | Voxel spawn is admitted only when the owning region's loaded source-chunk products are all current. |
| `src/entity/mod.rs` | Player gravity/velocity freeze when the current source chunk is not current; swept horizontal movement gate across source-chunk bounds and capsule radius. |
| `docs/phase-a-voxel-render-products.md` | This P1-23 implementation handoff and ACER continuation record. |

This table includes the later sole-agent integration files. The Phase A catalogue remains unchanged and fail-closed; the sole-agent continuation did edit the owner/ledger and read-store seams, with details in Section 11.

## 3. Product identity contract

`voxel_state_cache.rs` now separates two related identities that serve different purposes:

- `VoxelProductOwnerRevision` is the strict immutable build-snapshot descriptor captured from one `VoxelWorldEpoch`. It binds world ID/revision, owner-epoch sequence, session edit-ledger revision, collision-shape-table revision, deterministic registry fingerprint, exact absolute render-origin f64 bits, a source-region descriptor and the owner's immutable unloaded-chunk set.
- `VoxelSourceRegionIdentity` is the strict snapshot descriptor. It contains the terrain coordinate and source-chunk origin; 8×8 source-chunk grid; 16×16 X/Z chunk dimensions; 128×128 region footprint; vertical bounds; owned chunk count; and a deterministic fingerprint over every owned chunk coordinate, revision and serialized content. The builder validator uses it to reject a registry, origin or owned-region snapshot that differs from the captured epoch.
- `VoxelSourceRegionLayoutIdentity` is the stable region frame retained by installed per-chunk products. It preserves the coordinate, bounds and dimension contract without embedding the revision fingerprint of all 64 chunks.
- `VoxelProductGeometryOwnerIdentity` is the global geometry provenance copied into each installed product: world ID/revision, shape-table revision, registry fingerprint, exact absolute render-origin bits and stable source-region layout. Owner-epoch and edit-ledger cursors remain in the strict build descriptor but are deliberately not copied into every geometry identity.
- `VoxelNeighborChunkRevision` is one W/E/N/S dependency coordinate, optional chunk revision, deterministic serialized-content fingerprint and provenance enum `Owned`, `ReadOnlyHalo` or `Unavailable`. The last category includes an owner-marked unloaded coordinate even if stale bytes remain in the region snapshot. Missing/unloaded inputs carry no revision or content fingerprint and are not silently asserted to be air.
- `VoxelChunkProductIdentity` contains stable geometry-owner provenance, stable region layout, target source-chunk coordinate/revision/content fingerprint and four cardinal dependency records.

This separation is important for the edit-fanout contract. A local source edit increments that chunk's revision and changes the identities of the source chunk plus the four face-adjacent source chunks whose render/collider geometry can observe it. Serialized chunk fingerprints also catch replacement data that reuses the same local revision counter. It does not change product identities for the other source chunks in the same 8×8 region. The strict owner snapshot fingerprint still detects that the complete region changed while a full-region build was being captured; it is validation provenance, not a dependency of every installed product. Global geometry changes (world revision, shape table, registry or absolute render origin) continue to invalidate all affected products. Target/cardinal unload or load transitions change the target availability or neighbor provenance and invalidate the relevant local products.

The strict owner descriptor is captured with:
`voxel_state_cache::voxel_product_owner_revision(&VoxelWorldEpoch, terrain_origin_absolute)`

`voxel_mesh::build_voxel_region_products(region, registry, terrain_origin_absolute, target_chunk, include_collision_shapes, owner_revision, material_key)`

`voxel_collision::build_voxel_collision_products(region, registry, terrain_origin_absolute, target_chunk, owner_revision)`

`voxel_mesh::build_voxel_partial_collision_products(region, registry, terrain_origin_absolute, target_chunk, owner_revision)`

All three revision-aware builders validate the same strict `VoxelProductOwnerRevision`, derive per-chunk geometry identities from the same source/halo snapshot and return equal identity maps. The revision-aware render entry point rejects `include_collision_shapes=true`; full-cube collision and partial Avian compound colliders are generated by independent builders. All paths reject requested unloaded targets, omit owner-marked unloaded source chunks for full-region builds, treat unloaded cardinal neighbors as unavailable, and preserve identical identity maps. Legacy entry points retain their existing signatures and pass no owner availability set for compatibility.

**Install revalidation:** `voxel_state_cache::voxel_chunk_product_identity_matches_epoch` reconstructs the expected per-chunk geometry identity from a current immutable `VoxelWorldEpoch`, fresh build-region snapshot containing current cardinal halo inputs, matching registry and absolute render origin. It returns false when target or cardinal geometry dependencies changed or the target is unloaded. An unrelated owner-epoch increment does not invalidate a product if its target/cardinal inputs and global geometry provenance are unchanged. The Granite CPU fixture now asserts both cardinal-edit invalidation and stability across an unrelated owned-chunk edit.

The production terrain installer in `src/terrain/mod.rs` now captures the same owner revision for each initial/rebuild worker, calls all three revision-aware builders, requires exact map equality, stores the returned identity with both installed render and collision products, and re-derives the expected per-chunk identity from a freshly captured owner/halo snapshot immediately before replacing installed products. The strict full-region fingerprint is used to validate each worker snapshot, while per-chunk scheduling is driven by local target/cardinal geometry identity. See Section 11 for the ACER integration details and remaining acceptance boundary.

These identities describe source voxel inputs/dependencies and include deterministic source-chunk content fingerprints; they are not a content hash of mesh vertex/index bytes or generated collider buffers. The production installer compares the worker's stored identity to a freshly re-derived identity before replacement. The standalone install predicate remains available to CPU regressions and downstream consumers; no runtime rendering/physics behavior is claimed without authorized acceptance.

## 4. Official Granite source and fixture

The pinned source is Minecraft 1.19.2 from `target/voxel-catalogue-reference/minecraft-1.19.2-client.jar`. The direct read-only archive extraction on ACER confirmed the following exact resource bytes and SHA-256 values:

| Official JAR resource | SHA-256 |
|---|---|
| `assets/minecraft/blockstates/granite.json` | `f0565cc44c3b15b560051ba668fa2738636ee3d936be4a95416ac1c3adfc24c4` |
| `assets/minecraft/models/block/granite.json` | `f72ea815449f4bd7b0e87b7bc1cfdcf6f84e99534971df6cb612670adbd2735a` |
| `assets/minecraft/models/block/cube_all.json` | `be3205d629ffb9e03834c3d1d083f8a2c62e9f9ae80820755129408634e9144a` |
| `assets/minecraft/models/block/cube.json` | `3e4aacd02e816aeba38f83076596e18ded4cf49c01e17c62d1fce79850ffb84e` |
| `assets/minecraft/models/block/block.json` | `3ef6c442f1ab55d2a57fa58e28bb831268159052659f12b453b637b31ded1da8` |

The official Granite selector has one empty-state key and one model application: `minecraft:block/granite`. The leaf binds `all=minecraft:block/granite`; `cube_all` binds particle and all six directional faces to `#all`; `cube` defines one element from [0,0,0] to [16,16,16] and declares matching directional cullfaces; `block` contributes display metadata but no further geometry. There are no Granite blockstate properties, no weighted alternatives, no X/Y rotation and no UV lock for this source selector.

The fixture-only `build_official_granite_fixture_model` walks the embedded, pinned resource documents, resolves the selector and parent chain, rejects cycles/missing resources, merges and resolves texture aliases, requires particle and all six faces to resolve to the same Granite texture, checks the full-cube extent and checks the six source cullfaces/no explicit face-UV overrides. Its result is mapped to the production `BlockModel` shape: FullCube geometry, OpaqueFullFace culling, empty face overrides/UV transforms and the configured project texture maps.

The independent pinned vanilla Granite PNG hash is `1fe22cbe9883b7a27738e1c00bd43b0ca735d2882e1cb941ac9f4316afee7b69`. The actual target material mapping deliberately remains the project's configured Granite albedo/normal/specular PBR set from `data/blocks.json` and the current compiled KTX2 assets. The source vanilla texture identity and target project/PBR bytes are distinct. This fixture does **not** claim vanilla-vs-Miejojo pixel equality or silently substitute the vanilla PNG into the project's production material definition.

The CPU fixture reads the actual schema-v4 Granite catalogue entry (asserting that it remains `unresolved` and that its pinned-source/evidence fields are present), deserializes its target definition, and checks its zero-property state domain, no-variant base model, opaque render class, full-cube collision, SameAsCollision selection, six-face occlusion and configured texture maps. It then registers that descriptor only in an isolated test registry and exercises the real production render, material-key, full-cube collision and partial-collider builders on a three-block fixture containing a source-chunk seam (absolute X=15/16) plus an isolated Granite block. Authored assertions cover deterministic selector output, six-face material resolution, tangent presence, render/collision products, identical render/full/partial identity maps, region/registry/frame rejection, read-only halo provenance, owner-marked unloaded dependencies, and installation revalidation against a same-owner published neighbor revision.

The existing P1-05A `candidate_production_pbr_materials_render_offscreen_with_compiled_textures` fixture was updated so Granite uses this official selector/model descriptor, while Dirt, Coarse Dirt and Bedrock remain explicitly test-only cube controls. It now resolves every candidate material key through the existing production `resolve_voxel_material_key` function and keeps the existing real `BlockMaterials` / StandardMaterial / compiled KTX2 preparation and readback predicates. This preserves the original P1-05A controls and does not make its other three candidates official-model fixtures.

The target catalogue still has 0 Available candidates. Direct in-memory fixture registration is not a production-loader bypass or an admission decision; the real loader continues to fail closed for Granite until Agent 1 closes the catalogue predicate and its provenance.

## 5. Rendering, culling and collision boundaries

The existing mesh builder already selects a static base model or calls `BlockCapabilities::resolve_model_for_state(canonical_state, absolute_BlockPosition)` for position-dependent variants. It applies discrete model rotations, mirror-U and UV-lock correction, resolves face material maps, applies model culling and the neighbor's registered occlusion/render class, and produces a tangent frame for StandardMaterial normal mapping. The source Granite fixture exercises the no-variant identity-transform branch; it does not replace the shared weighted-selector implementation already used for Dirt/Bedrock variants.

The generic target model path remains descriptor-driven: `BlockCapabilities::resolve_model_for_state` matches declared state predicates, preserves authored alternative order/weights, and selects weighted alternatives from the absolute `BlockPosition`. The mesh builder then applies the selected descriptor's transform, mirroring, UV-lock, texture and culling data. The Granite parent-graph walker added here is a source-oracle fixture, not a runtime importer for arbitrary JAR model graphs. Production graph flattening and catalogue evidence remain with Agent 1; the target mesher handles any supported canonical descriptor without block-ID-specific geometry branches.

Render, collision and selection remain separate capabilities:

- Render geometry is selected from `BlockModel` / model variants.
- Full-cube collision meshing reads registered `CollisionShape` and greedily merges exposed collider faces. Partial collision boxes are emitted by the separate bounded Avian compound-collider builder.
- Selection shapes are not read by either render builder or collider builder.
- Exposed render faces use the selected model's `FaceCullingRule`, the neighbor's `FaceOcclusion` and its `RenderClass`. Collider-face removal uses opposing collision-shape coverage instead of visual geometry.

**Current render-class limit:** production voxel mesh construction still accepts only `RenderClass::Opaque` and fails closed for Cutout, DoubleSidedCutout, Translucent, Emissive, Animated and Fluid. Invisible geometry is skipped; unsupported crossed-plane/custom/fluid-surface model geometry still returns an error rather than being substituted with a cube. This is a capability-driven boundary, not a claim that the listed pipelines have been implemented. Implementing those pipelines needs a renderer/material integration boundary; no unsupported class is marked complete here.

**Particle role:** the official vanilla model binds its particle texture to `#all`. The current BlockModel/face-material mesh path has no separate particle-material consumer. The fixture verifies the source alias resolves, while particle-render parity remains explicitly unsupported/unverified.

**Selector provenance:** the Granite fixture uses the official 1.19.2 JAR selector. Dirt/Bedrock Miejojo source-pack overrides remain separate evidence and are not merged with vanilla selector alternatives. This P1-23 change makes no precedence decision for those two override layers.

## 6. Verification plan reserved for later authorization

No build/test command in this section was executed during the original P1-23 task or this continuation.

| Check | Exact proposed scope | Expected acceptance predicate |
|---|---|---|
| CPU Granite fixture | `cargo test --offline --profile ci --jobs 1 --bin physics_sandbox terrain::voxel_mesh::official_granite_fixture_tests::official_granite_graph_and_catalogue_descriptor_build_real_production_products -- --exact --test-threads=1` | Compile succeeds; official selector/parent graph and schema-v4 target descriptor resolve; render/full/partial outputs share exact per-chunk identity maps; dimension, halo, unloaded-dependency, stale owner/neighbor and install-revalidation assertions pass. |
| Existing production PBR offscreen fixture (GPU required) | `cargo test --offline --profile ci --jobs 1 --bin physics_sandbox terrain::voxel_mesh::tests::candidate_production_pbr_materials_render_offscreen_with_compiled_textures -- --exact --test-threads=1` | Real Granite model output reaches production compiled PBR StandardMaterial handles; MikkTSpace tangent frame present; candidate material preparation/bind groups/pipelines ready; offscreen readback covers the Granite crops and existing control candidates. This is not vanilla PNG pixel parity and does not admit Granite. |
| Broader builder regression | `cargo test --offline --profile ci --jobs 1 --bin physics_sandbox terrain::voxel_mesh -- --test-threads=1` | Existing transform/UV/weighted model tests, face-culling tests, collider independence and chunk/region seam tests remain green. |

The first command is a proposed focused CPU fixture test; the second is the existing P1-05A GPU test updated with the official Granite source model; the third is the proposed broader builder filter. All require a separate build/test authorization. GPU execution and offscreen readback additionally require explicit GPU approval. The repository policy says these slots are separate from source-authoring permission.

## 7. Remaining blockers and integration dependencies

1. **Catalogue admission remains blocked:** Granite's schema-v4 entry remains unresolved and the loader does not register it in the production `BlockStateRegistry`. Candidate-specific render acceptance evidence and authorized offscreen GPU readback are still required; the isolated CPU fixture is not an admission path.
2. **GPU and compilation are unverified:** the source and authored test fixtures have not been compiled or executed. The proposed CPU and GPU checks remain unrun.
3. **Render-class coverage remains incomplete:** only Opaque voxel rendering is implemented; additional alpha/cutout/translucent/emissive/animated/fluid pipelines require a separately agreed renderer integration scope.
4. **Particle material is not consumed:** official model particle alias is resolved as evidence, but there is no separate particle renderer input.
5. **Material pixel provenance differs:** target Granite uses the project's PBR assets, not the vanilla JAR Granite PNG. Pixel readback proves that project asset/render path only; source geometry/selector parity and target texture fidelity remain separate assertions.
6. **Integrated runtime acceptance remains open:** source now wires builder identity through installation, spawn, interaction and player movement, but compilation, physics schedule behavior, render/physics parity, streaming races and persistence acceptance remain unverified pending separate execution authorization.

## 8. Completion boundary

P1-23's builder identity contract, official Granite CPU fixture and production terrain source integration are authored locally as an implementation draft. Initial generation and async rebuild workers use the same revision-aware render/full-collider/partial-collider path, and rebuilt products are checked against a fresh owner/halo snapshot immediately before installation. Spawn, interaction and player movement are gated by current product status; whole-region spawn readiness accounts for the currently loaded source-chunk set. No claim is made that this patch compiles, passes tests, renders on GPU, or has accepted runtime physics behavior. Production registry admission and Phase A completion are not claimed. All execution checks remain reserved for later authorization.

Evidence paths:
- `src/terrain/voxel_mesh.rs` — production CPU mesher, new official Granite source resolver/fixtures, revision-aware render and partial-collider builders.
- `src/terrain/voxel_collision.rs` — independent full-cube collision builder and revision-aware full-collision product wrapper.
- `src/terrain/voxel_state_cache.rs` — immutable epoch capture, source-region fingerprint, explicit cardinal dependency provenance and pure install-revalidation predicate.
- `src/terrain/mod.rs` — production initial-generation and async-rebuild integration; identity parity, final owner/halo revalidation, source-chunk unload cleanup, read-store availability publication, collision readiness and interaction readiness.
- `src/world/player_spawn.rs` — voxel spawn gate requires complete current products for every owner-loaded source chunk in the selected region.
- `src/entity/mod.rs` — movement and gravity are gated by per-source-chunk product readiness, including capsule-radius swept bounds.
- `src/voxel/interface.rs` — owner-unloaded source chunks are excluded from the read-only cache and publish Unloaded/Loaded lifecycle notices on availability transitions.
- `src/voxel/owner_epoch.rs` — owner cursor synchronization after remote ledger advances; changed owned chunks publish notices without rewriting or invalidating unchanged local products.
- `src/persistence/mod.rs` and `src/persistence/state.rs` — inspected for the existing save/restore handoff; no persistence schema or save operation was changed in this continuation.
- `target/voxel-catalogue-reference/minecraft-1.19.2-client.jar` — exact source JAR used for read-only extraction of the official Granite selector/model resource bytes.
- `data/voxel_block_catalogue.json` and `data/blocks.json` — read by the fixture, not modified.


## 9. Local source fingerprints

The three owned files were untracked before this assignment; their initial local SHA-256 fingerprints and final read-back fingerprints are recorded here to distinguish the starting WIP from the authored result.

| File | Initial SHA-256 | Final SHA-256 |
|---|---|---|
| `src/terrain/voxel_mesh.rs` | `034C86532340984CB84060AABF58076A67AC983FF95946BB4930F86F6F55C829` | `7FDFA5C73EEB2CCDB877C9D2DE252EBBB195EC780E61E0044E156FA093D0519C` |
| `src/terrain/voxel_collision.rs` | `A7B870E717E5B8FFF6CBE4C74E9DE672C7B927FF9E935578E6BB318FAD6DE95C` | `FDEDB54A801A6B3FBC93DFF6E464C121A24DF945729D9C4F9C566A90FCDA2E33` |
| `src/terrain/voxel_state_cache.rs` | `A4B5C85FEF8E5BD8A7D12A5F66CC0C909EB896698221659371450A78F81BFF97` | `14C431C76A8AE2896C0AB571B2043D20CA0F745AB5CBDB6F5D5D9C142040193A` |



## 10. P1-23 parallel continuation — immutable builder identity and Granite CPU coverage

The continuation was executed against 30-work/projects/25124/tasks.md, including the P1-23 Agent 2 assignment and parallel-continuation section. The continued scope remained the three Agent 2 source files and this report. No src/terrain/mod.rs, catalogue, owner/ledger, persistence, input or other agent-owned implementation file was edited.

### Continuation baseline

| Item | Re-read before continuation edits |
|---|---|
| Workspace | C:\Users\sfesg\Projects\25124 |
| Branch / HEAD | integration/natural-terrain-vegetation-wip / c4810699bdc4d1e3bbeee63f14a5e8e0484afe52 |
| Porcelain entries | 150 |
| Tracked dirty paths | 69 |
| Untracked paths | 81 |
| Staged paths | 0 |
| Existing P1-23 source/report files | already untracked WIP |
| Protected installer / catalogue files | observed in their pre-existing worktree states; no write call was made to these paths |

The baseline counts include concurrent work by other agents; the counts are not attributed to P1-23. This continuation authored changes only in voxel_mesh.rs, voxel_collision.rs, voxel_state_cache.rs and this report.

### Full immutable build identity

voxel_product_owner_revision now captures from one &VoxelWorldEpoch; it no longer accepts independently supplied world/epoch/revision scalars. The captured value contains:

- world ID, world revision, owner-epoch sequence and edit-ledger revision;
- collision-shape-table revision and deterministic FNV-1a registry fingerprint;
- exact absolute render-origin f64::to_bits() values;
- source region terrain coordinate and source-chunk origin;
- fixed source-region dimensions (8×8 chunks, each 16×16 blocks, 128×128 blocks total) and vertical DimensionBounds;
- owned source-chunk count plus deterministic fingerprint of all owned chunk coordinates and revisions;
- the owner epoch's immutable unloaded-chunk coordinate set.

Each VoxelChunkProductIdentity carries that owner value, source-region descriptor, target source-chunk coordinate/revision, and the four face-adjacent dependencies in West, East, North, South order. Every neighbor records its coordinate, optional captured revision and one of Owned, ReadOnlyHalo or Unavailable. Missing and owner-marked unloaded dependencies have no usable revision. Cached bytes for an owner-unloaded coordinate are not allowed to masquerade as an available neighbor.

The same captured owner value is validated against the builder's supplied registry fingerprint, origin frame and owned-region descriptor before geometry generation. The source-region fingerprint binds the chunk revisions; cardinal halo chunk revisions are then bound directly into each per-chunk identity. These are input identities, not hashes of the output mesh or collider buffers.

### Shared identity across the three builders

The revision-aware render entry point rejects embedded collider generation. Agent 4 must pass include_collision_shapes=false and call the independent full-cube and partial-collider builders with the same owner value, registry, build-region snapshot, target and origin. Each output carries product_identities keyed by source chunk.

The authored Granite CPU fixture asserts exact map equality for render, full-cube collision and partial-collider output. It also asserts that render and collision face generation are independent: the full-cube collider uses registered CollisionShape, while partial boxes are emitted by a separate bounded compound builder. For owner-marked unloaded source chunks, all three revision-aware paths reject a requested unloaded target; for a full-region request, they omit unloaded source products. The partial-collider path skips unloaded source chunks before generating the bounded compound shapes.

### Installation revalidation boundary

voxel_chunk_product_identity_matches_epoch reconstructs the expected target identity from a current immutable epoch, fresh build-region snapshot, matching registry and current absolute origin. It returns false for an unloaded target or a changed per-chunk identity; validation errors are returned as Err so the installer can fail closed. The Granite fixture source checks that an original identity matches its captured epoch, then publishes a changed cardinal neighbor through the same VoxelWorldOwner, verifies the owner-epoch sequence advances, and asserts the stale identity no longer matches while the newly derived identity does.

This is the strongest source-level installation proof possible without editing Agent 4's owned scheduler. Read-only inspection of src/terrain/mod.rs found no call to the three revision-aware builders, no product_identities transfer and no stored VoxelChunkProductIdentity on its installed outputs. The actual install path therefore remains NOT INTEGRATED / NOT PROVEN until Agent 4 stores the per-chunk identity with installed render and collision products and invokes the revalidation predicate immediately before installation with a fresh halo snapshot. Agent 2 did not edit that file.

### Granite CPU fixture continuation

The fixture now validates schema version 4 and the current Granite catalogue evidence fields while requiring status to remain unresolved. It still consumes the pinned 1.19.2 blockstate selector and four-model parent graph, maps that source graph into the catalogue's target BlockModel, and sends the result through the production CPU mesh/material resolver and independent collision builders.

The fixture covers the 15/16 source-chunk seam, a read-only halo dependency, owner identity and dimension fields, target/source revisions, exact cross-product identity equality, changed-registry/origin/region rejection, same-owner publication invalidation and owner-marked unloaded-neighbor handling. The unloaded-neighbor case keeps stale chunk data in the region but marks its owner coordinate unloaded; the adjacent loaded Granite block must expose its face instead of being culled against those stale bytes. The fixture remains authored test source only.

### Continuation evidence and fingerprints

| Path | SHA-256 after continuation | Bytes |
|---|---|---:|
| src/terrain/voxel_mesh.rs | 30F722CDC028535D52D5BD9C315341974328661629B895E19E9912DF0A818C40 | 254253 |
| src/terrain/voxel_collision.rs | 767B19ECA61E6F9D9D6D73AE59D3A74E86B78F204763EA97FF3ADE4263BFDF6E | 45041 |
| src/terrain/voxel_state_cache.rs | A3034D91936A96090359411363120A267909EC66524D8613A5E918468E25A40A | 27832 |

Static read-only source inspection confirmed all call sites for face_neighbor_state_at_index were updated, the old is_owned field is no longer referenced, and the embedded Granite resource/texture SHA-256 literals are all 64 hexadecimal characters. The earlier visual impression that the cube_all digest was truncated was incorrect; its original value was already complete and no hash correction was made.

No Cargo, rustc, compile, build, test, GPU/offscreen readback, application launch, physics simulation, stage, commit, push, save, restore, restart or branch operation was executed. The focused CPU Granite fixture, owner-ledger catch-up, same-revision content replacement, source-chunk readiness, movement-sweep, halo-unload and read-store lifecycle regressions, broader mesher regression and P1-05A GPU/readback fixture all remain unrun.

## 11. Sole-agent Phase A continuation — owner coherence, unload, readiness and movement

This section supersedes the historical Agent 2/Agent 4 ownership split recorded above. On 2026-12-15 the Orpheus task ledger was reread and the previous parallel ownership reservations were explicitly rescinded. The continuation was authored against the existing ACER worktree without changing its branch, HEAD, staged state or unrelated dirty WIP. The implementation remains a draft; no protected validation or runtime action was executed.

### Production build and install path

`src/terrain/mod.rs` now uses the revision-aware render, full-collider and partial-collider builders for both initial region generation and asynchronous source-chunk rebuilds. The three per-source-chunk identity maps must match exactly. Initial generation creates a provisional owner from the same world revision, registry, shape table, edit-ledger cursor and region that will become authoritative after install; the owner epoch is retained with the ready build. Rebuild tasks retain the exact immutable owner snapshot they used.

Before a rebuilt product replaces ECS children, the installer makes a fresh owner/halo snapshot, derives the current strict owner revision, re-derives the requested source-chunk identity and requires equality with both the worker request and the identity returned by the builders. The read-only store is published from that same final snapshot. A stale or unavailable product is not installed. The prior render may remain only as a visual fallback; outdated collision is removed and is never treated as current physics support.

### Local identity and same-revision content replacement

`VoxelChunkProductIdentity` now separates stable global geometry provenance from strict build-snapshot validation. Its global provenance binds world ID/revision, registry fingerprint, collision-shape-table revision, absolute render-origin bits and stable region layout. Its local geometry key binds the target chunk and four cardinal neighbors by both their local revision counters and deterministic SHA-256-independent FNV-1a fingerprints of their serialized canonical chunk bytes. The strict owner snapshot separately fingerprints all 64 owned chunks (coordinates, revisions and content) for worker validation.

The scheduler validates that strict snapshot once per region pass, then derives the 64 local keys without serializing the complete 64-chunk region for each target. An unrelated owned-chunk edit therefore does not remesh every chunk in the region, while a replacement chunk that reuses an old revision counter but contains different block bytes still invalidates its dependents. Render/full/partial builder parity and final install revalidation use the same key contract.

### Owner edit-ledger catch-up across loaded regions

`VoxelEditLedger` owns a single monotonically increasing cursor per world, while each `VoxelWorldOwner` publishes its own local cursor. Previously, an edit in one 128 m terrain tile advanced the global cursor and only that tile's owner. Other loaded owners then refused their next write as ledger-diverged, and their copied cardinal halo could lag.

`sync_voxel_chunk_read_views` now detects a loaded owner's cursor behind the world ledger, snapshots only that owner's bounded 8×8 region plus four cardinal owner halos, replays the overlay against that owner's immutable epoch, and publishes the synchronized cursor. `VoxelWorldOwner::publish_region_with_edit_ledger_revision` advances the cursor and emits Revised notices only for owned chunks whose canonical bytes changed; unchanged owned products are not invalidated just because the global cursor advanced. The event batch is preflighted before it is published. A CPU regression is authored for replaying a remote edit into a neighboring owner’s west halo and then successfully editing the catching-up owner.

### Owner-unload and read-store availability

When a source chunk is marked unloaded, the terrain scheduler now removes its render and collider children, removes its installed product identity and spawn-support columns, and keeps readiness closed until a later load is rebuilt. A live neighboring owner’s unloaded state overrides any stale generator-cached halo bytes; those bytes are removed from the build halo rather than treated as real geometry. The read-only `VoxelChunkReadStore` publisher accepts the owner-unloaded set, preflights lifecycle event capacity, removes excluded cache entries, emits Unloaded notices and skips their stale bytes. Later load publication emits Loaded notices. Initial sync and final rebuild installation both use this filtered publisher.

### Spawn, interaction and player physics gates

Voxel spawning now requires complete matching render/collider products for every currently loaded source chunk in the selected terrain region. Empty chunks are valid when their empty render/collider products carry the same accepted identity; non-empty ECS collider count is not used as proof of readiness. The previous unrelated-collider fallback has been removed.

Interaction targeting and break/place input already consult source-chunk product status; placement also requires the destination chunk to have current products and resolves its actual owner. Cross-region placement is now source-wired through `VoxelWorldOwner::place_target_across_owners_with_ledger`: it acquires both owner locks in stable address order, validates the shared world/registry/shape/dimension and edit-ledger revisions, stages the destination chunk plus lifecycle event and overlay cursor, and only then publishes the destination epoch. The source and destination owners must also share the absolute rebase origin; divergent world/registry/shape/dimension/overlay identity fails closed. The source owner is unchanged. The production handler invalidates the destination source chunk and its cardinal-neighbour products and removes stale colliders. Owner-level regression source covers eastward/westward boundaries, reverse lock ordering, guard failure, divergent overlay cursors, mismatched absolute rebase origins and ledger overflow; the public integration test covers eastward X=127/128 success and guard-failure atomicity. None has been compiled or run. Destination product/halo coherence and live boundary gameplay remain manual acceptance gates.

The player movement chain now runs after terrain streaming has published current product status. In VoxelTerrain worlds, a player whose occupied source chunk is not current has gravity and velocity frozen. Horizontal movement is checked against the swept X/Z bounds expanded by the configured capsule radius; if any touched source chunk is not current, horizontal intent/velocity is stopped. The sweep is bounded and fails closed for non-finite or excessive movement deltas. This is source-level gating only; its interaction with Bevy/Avian schedule ordering and actual collision contacts remains unverified until authorized runtime acceptance.

### Remaining Phase A blockers

- The production catalogue still admits zero candidates. Granite remains unresolved pending its own candidate-specific render acceptance evidence and authorized offscreen GPU readback. No catalogue status or behavior disposition was promoted. Survival mining now has a source-wired held-progress/tool/loot/inventory path, but it deliberately rejects every candidate until that admission gate is satisfied.
- The data-driven behavior registry/evaluators/light field remain primarily pure infrastructure; the production lifecycle scheduler is not yet integrated and the catalogue contains no dynamically Implemented behavior candidates. Static, blocked and unsupported source classifications were not changed.
- Cross-region placement is source-wired through the coordinated owner/overlay transaction and production handler, with owner-level and integration regression source authored. It remains uncompiled, unexecuted and unaccepted in a foreground session; stale destination products/unloaded owners fail closed. Item inventory/schema-2 persistence, 39 pinned enchantment definitions with persisted stack levels, deterministic Silk Touch loot, the pinned deterministic loot subset and held mining/tool/durability staging are also source-wired but uncompiled/unexecuted; all survival mining remains blocked while catalogue admission is zero. Fortune/Unbreaking RNG semantics, random bonus rolls, NBT/container contexts, inventory-full world item entities, item-backed placement/consumption and behavior-driven placement/lifecycle effects remain outstanding.
- Persistence schema and save/restore logic were inspected but not edited or executed. F5, world switch, restart, migration, mixed-save recovery and round-trip behavior remain unaccepted.
- Render-class coverage is still Opaque only; cutout, double-sided cutout, translucent, emissive, animated and fluid render pipelines remain unsupported. Particle material has no consumer. Exact vanilla texture-pixel parity is not claimed.
- All newly authored regressions, compilation, renderer/GPU readback, physics, streaming stress and persistence acceptance remain unrun under the current execution restriction.

### Worktree and evidence boundary

The historical SHA-256 tables in Sections 9–10 describe the earlier P1-23 continuation and are not fingerprints of the final 2026-12-15 source. The source paths changed in this section are `src/terrain/mod.rs`, `src/terrain/voxel_state_cache.rs`, `src/terrain/voxel_mesh.rs`, `src/voxel/owner_epoch.rs`, `src/voxel/interface.rs`, `src/world/player_spawn.rs` and `src/entity/mod.rs`, plus this report. The ACER branch and HEAD were preserved. No stage, commit, push, branch operation, build, test, GPU/app/physics run or save/restore/restart was performed.
