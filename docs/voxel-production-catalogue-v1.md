# Production voxel block catalogue - Phase A status

Last reconciled: 2026-12-14. This opening section describes the live Phase A checkout. The original v1 source-pack audit is retained below under an explicitly historical heading; its old schema, availability counts, and heightfield/worker statements are superseded and must not be used as current implementation facts.

## Current registry decision

The live data/voxel_block_catalogue.json is schema version 2 and contains 995 identities:

| Status | Count |
|---|---:|
| Available | 0 |
| Local-only | 0 |
| Unresolved | 991 |
| Incompatible | 3 |
| Unsupported | 1 |
| **Total** | **995** |

No non-air block state is currently admitted to the runtime registry. The P1-05B catalogue records now carry structured source evidence for Dirt, Coarse Dirt and Granite covering inherited full-cube outline/collision/selection, adjacent BlockItem placement, non-replaceability, hardness, tool requirements/effectiveness and drop identity. Dirt and Granite retain their existing runtime definition/material handles but remain unresolved pending candidate-specific production render acceptance; Coarse Dirt remains unresolved with no runtime definition or material handle. The P1-02R pixel test passes only its 10-case synthetic UV fixture; it is not production PBR rendering for these catalogue entries. No candidate has been promoted. Red Sand and Sand retain model-variant and CPU mesh-buffer evidence but do not have equivalent candidate-specific GPU pixel readback. Do not promote any entry on coarse boundingBox=block metadata, synthetic UV pixels, or texture presence alone.

The production catalogue admission validator remains unchanged and fail-closed. P1-05B corrected the stale Granite rejection-order and inventory-evidence tests, added a distinct collision-shape regression, and preserved the exact unresolved status inventory. The single authorized serialized Cargo command was attempted on the post-edit hashes but compilation stopped before any catalogue test executed: an unrelated existing `src/terrain/voxel_mesh.rs:4711` initializer uses unknown Bevy `DirectionalLight.shadows_enabled` instead of the locked API's `shadow_maps_enabled`. That renderer file is outside Agent 2's ownership and was not changed. The focused suite is therefore compile-blocked, not green and not a failed test assertion; no second Cargo command was run. Full output, hashes and process scan are recorded in the P1-05B section below. The detailed Agent 1 source report is 30-work/projects/25124/logs/2026-12-13-phase-a-agent-1-catalogue.md.

## Current Phase A runtime path

The active WorldGeneration::VoxelTerrain route calls generation::generate_chunk and the production voxel_terrain::generate_chunk worker. The worker returns a canonical three-dimensional VoxelChunkRegion, including full vertical section ownership and cardinal culling halo; the runtime streaming path passes the registry into the worker, replays the persisted edit snapshot into the generated region, and builds render/collision output from that same region. TerrainPlugin maintains per-region VoxelWorldOwner instances and the corresponding chunk/read-store and interaction/update systems. The old claim below that production worker output remains voxel_region: None is obsolete.

The format-8 voxel_edits persistence overlay stores absolute XYZ latest-state changes by world/128 m region/source chunk, including explicit air records for breaks; replay is integrated with worker output. This is still an overlay rather than full VoxelChunk serialization. Runtime consistency and replay tests are not substitutes for the foreground acceptance described below.

## GPU/render acceptance state

The current off-screen Bevy GPU test is terrain::voxel_mesh::tests::weighted_model_uv_transforms_reach_offscreen_bevy_gpu_pixels. P1-02R-DITHER-01 passed on the NVIDIA GeForce RTX 2050 using Vulkan: 1 passed, 0 failed, 476 filtered out; all seven retained byte-exact mirror, rotation, combined-transform, and UV-lock comparisons passed across the 10-case fixture. The fixture-only DebandDither::Disabled correction did not weaken or replace any assertion. Scope is limited: the test uses a synthetic asymmetric 16×16 texture and a StandardMaterial on candidate meshes, not the production albedo/normal/specular material pipeline; it demonstrates the tested UV-transform pixel behavior, not per-candidate PBR visual acceptance. Granite and Coarse Dirt were not rendered by this fixture. The Agent 2 source report is 30-work/projects/25124/logs/2026-12-13-phase-a-agent-2-gpu.md; its P1-02R result and source hash supersede the pre-rerun text retained later in that historical log.

The latest read-only P1-06B rebaseline of the live ACER checkout found `src/terrain/voxel_mesh.rs` at SHA-256 `d23c39933629ee4c23d4783674e58eea5aa75038f49830f42c481c06edad9a77`. Its initializer still contains the incompatible `shadows_enabled: false` field at line 4720; Agent 1's P1-06A compile correction is not yet present, so the compile blocker remains open. Earlier post-P1-05B reads observed `c8b89db58e5c541d9a4deec3cf184b5acb302cda594bdf1daff40438c4eb577b`, `99bedfd8371795a2d6b62862aae71c1e2698cbc6f1d3cf3b1dc95e745ad2c14f` and `603a022fecd1a4b1a84eb9b78095e8bca7e464711e154d413bc34a794933c47f`; this untracked WIP remains under separate Agent 1 ownership. The older `B863ED34…` hash in the P1-02R historical report is superseded; preserve the live WIP rather than comparing it to HEAD.

## Remaining Phase A gates

1. Admit at least one block only after exact source-backed identity/state/model/material/render/occlusion/collision/selection/replaceability/break/place support is present and the catalogue loader accepts it.
2. Retain the exact GPU rendered-pixel test as a green regression guard; P1-02R-DITHER-01 passed without removing or relaxing any original assertion.
3. Pass the focused catalogue, collision, generation, interaction, owner/ledger, persistence, hotbar, and CPU renderer tests against the integrated current source.
4. Establish a disposable VoxelTerrain world profile outside all existing saves, then prove target/break/place, rendered/collision parity, movement, positive/negative chunk seams, unload/reload, F5 save, process restart, and edited-state replay.
5. Pass the deterministic 16-case controller acceptance.

The existing worlds/voxel-overworld-25124 save is user data and must not be used as a test profile. Keep supplied model/texture archives read-only. Do not start Big Globe 3.12.0 Phase B or integrate the separate liquid solver until every Phase A gate passes.

## P1-04 — Two-block qualification and validation checkpoint (historical)

### Preflight and authorized current-file validation

The ACER checkout matched every supplied precondition before test launch:

| Gate | Observed |
|---|---|
| Checkout | `C:\Users\sfesg\Projects\25124` |
| Branch | `integration/natural-terrain-vegetation-wip` |
| HEAD | `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52` |
| Catalogue SHA-256 | `b38a2cc9275b2aaed6a9e240430be94286e64148097ff5709f9bb22c30e6becb` |
| Loader SHA-256 | `a0964a77ca4d0b4878b1d8f03f506eda5e3aa1757e1d996d39492d23e131a74b` |
| Dirty paths / staged paths | 113 / 0 |
| Competing `cargo.exe` or `rustc.exe` before launch | None |
| Active terminal sessions before launch | None |

The single authorized command was executed from the checkout exactly as specified:

```powershell
cargo test --offline --profile ci --jobs 1 voxel::catalogue -- --test-threads=1
```

Compilation succeeded (`Finished ci profile [unoptimized] target(s) in 1m 56s`), but the current focused suite is **RED**: 15 tests, 13 passed, 2 failed, 462 filtered out; Cargo exit code 1. The exact failures are:

1. `granite_candidate_cannot_be_promoted_from_unstructured_candidate_evidence` at `src/voxel/catalogue.rs:1759` expected the rejection text `target_collision_shape=full_cube evidence`. The loader rejects earlier at line 758-763 because `target_render_acceptance_status=offscreen_gpu_readback_verified` is absent. The admission path is still fail-closed; the test's expected first rejection is stale relative to the current validation order.
2. `pinned_target_inventory_matches_all_933_ids_and_complete_state_domains` at line 1505 expects the Granite reason to contain the older phrase `exact collision, selection, placement or block-replaceability semantics`. This is a stale reason-string assertion: the checked-in reason text has changed, and its claim that collision/selection, placement and replaceability are unverified is superseded by the direct class/Item/Material evidence recorded here and in the prior P1-01 ledger. The catalogue entry itself was deliberately not edited, so its reason text has not yet caught up with that source evidence. Granite remains unresolved and not admitted.

This is not a passing 13/13 result. No test or source assertion was edited, and no further Cargo command is authorized by this task. Post-test process inspection showed no Cargo/rustc process and no active terminal session.

### Coarse Dirt — exact block-item registration and source semantics

The pinned Minecraft 1.19.2 client JAR and Yarn build-28 mappings close the previous BlockItem linkage gap:

- `Blocks.COARSE_DIRT` is official field `cju.k:Lcjt;`, intermediary `field_10253`.
- `Items.COARSE_DIRT` is official field `caz.q:Lcat;`, intermediary `field_8460`. Its declared field type is the common `Item` base type, not `BlockItem`.
- The pinned `Blocks.<clinit>` initializes `cju.k`. In `Items.<clinit>`, the bytecode then reads `cju.k`, invokes `caz.a(Lcjt;)Lcat;`, and stores the returned item in `caz.q`.
- That `Items` helper constructs `byx` (`net.minecraft.item.BlockItem`) using its `(Block, Item.Settings)` constructor, then passes the instance through the Item registration helper. Therefore the runtime object held by `Items.COARSE_DIRT` is a real `BlockItem` for `Blocks.COARSE_DIRT`; this is stronger evidence than the block's `ItemConvertible` interface alone.

The source API exposes the normal `BlockItem` placement path (`getPlacementState`, `canPlace`, and `place`). For this plain Block, the item uses the block's default state and normal placement checks; it can be placed into a valid adjacent empty destination. It does not replace an occupied dirt/stone cell: Coarse Dirt uses `Material.SOIL`, and the vanilla material replaceability flag is false unless the builder's explicit `replaceable()` modifier is applied. The pinned Coarse Dirt construction does not enable that modifier. Dirt shares the same non-replaceable SOIL behavior; Granite uses non-replaceable STONE material.

Pinned target properties, from the behavior matrix and the 1.19.2 block/item data:

| Block | Block ID / default state | Class and lifecycle | Hardness / blast resistance | Tool and drops |
|---|---:|---|---:|---|
| Coarse Dirt | 10 / 11 | Base `Block`, static; no specialized lifecycle override | 0.5 / 0.5 | Diggable, shovel-effective, no required harvest tool (`harvest_tools=null`); drop item ID 16 = Coarse Dirt |
| Dirt | 9 / 10 | Base `Block`, static; no specialized lifecycle override | 0.5 / 0.5 | Diggable, shovel-effective, no required harvest tool (`harvest_tools=null`); drop item ID 15 = Dirt |
| Granite | 2 / 2 | Base `Block`, static; no specialized lifecycle override | 1.5 / 6.0 | Diggable, pickaxe harvest requirement; drop item ID 2 = Granite |

Each has one canonical default state and no state properties. The block-class proof is the `Block -> AbstractBlock` inheritance chain with no candidate-specific shape/lifecycle override; the inherited outline is a full cube, collision delegates to that outline when collidable, and selection uses the same full-cube outline. This conclusion comes from pinned class/settings behavior, not from treating the coarse Prismarine `boundingBox=block` label as an exact collision shape. All three are non-replaceable.

Coarse Dirt is not a vanilla FallingBlock. Its compiled class is the plain `Block`, its lifecycle classification is static, and its handler/override sets are empty. The local project `data/blocks.json` classifies Dirt and Coarse Dirt as granular with repose/mobility parameters; that is the project's separate terrain-material model, not proof of Minecraft gravity/falling behavior. Its official model root is `block/coarse_dirt`, resolving through `block/block -> block/cube -> block/cube_all` with no model dependency errors. The local coarse-dirt albedo, normal, and specular source textures and compiled material outputs exist. Nevertheless the current catalogue entry for `minecraft:coarse_dirt` remains unresolved and has no runtime definition or material handle; the source geometry and interaction facts above have not yet been encoded as its admitted runtime descriptors and provenance tokens.

### Phase A requirements versus deferred parity

The Phase A backlog's foreground acceptance explicitly requires breaking one block and placing a **different** block. That makes two distinct canonical block identities necessary for this acceptance path, even though the generic loader can validate a registry containing only one non-air entry.

Mandatory for Phase A's supported static block set:

- Exact target identity, default state, complete state-property domain, static/dynamic classification, and source provenance.
- Resolved model/texture/material dependencies, visual-state coverage, render class and face occlusion; the retained GPU pixel assertions must pass without being relaxed.
- Source-backed collision and selection geometry, explicit replaceability, and matching break/place/replace capabilities. Keep collision and selection independent from the render mesh.
- Real place/break transactions through the authoritative owner, including target/face, bounds, loaded-chunk, replaceability and player-overlap checks; renderer, collision, selection and persistence must observe the same state/revision.
- A selectable source for at least two distinct block IDs so the acceptance test can break one and place the other, followed by unload/reload/restart replay.
- Retain the source-exact hardness, harvest-tool requirement/effectiveness and drop identity in the source ledger for each admitted candidate. The current admission validator does not yet require hardness/tool/drop evidence; this is a documented Phase A catalogue-contract gap, not permission to omit those facts or mark a candidate available.

Deferrable as explicit runtime adaptations, provided they are not represented as vanilla parity:

- Mining-time accumulation and the exact hardness/player/tool-speed formula. Phase A can use an explicitly named instant-edit action, but its behavior must not be described as vanilla mining.
- Spawning dropped item stacks, inventory/stack decrement, and drop-table execution. Preserve the exact target drop identity in source evidence; the current runtime does not implement it.
- Shovel speed bonuses for Dirt/Coarse Dirt and other tool-efficiency detail. Neither requires a specific tool to harvest its drop; Granite does require a pickaxe harvest tool and is therefore a poor break-target choice until tool context exists or an explicit editor-mode bypass is documented.
- Full Minecraft item-use lifecycle, sound/particles/advancements, and non-static block ticking/neighbor behaviors. These three candidates are static base Blocks with no specialized lifecycle family, so such handlers are not needed to qualify this pair.

The current `validate_available_admission` checks canonical identity/state, static behavior, model dependencies, texture/compiled-manifest evidence, complete visual-state coverage, GPU acceptance status, model/application counts, exact collision and selection descriptors, required provenance references, matching break/place/replace booleans, render class, and full-face occlusion. It does not currently validate native hardness, harvest-tool rules, or drop identities. Keep that distinction visible: the permission booleans are the Phase A edit contract, not a full replacement for vanilla mining and loot semantics.

### Runtime behavior gap

`BlockInteractions` contains only `breakable`, `placeable`, and `replaceable` booleans. `VoxelWorldOwner::break_target` checks the breakable flag and immediately replaces the target state with air, then publishes the revised owner/chunk state. It has no mining progress, hardness timer, held-tool context, harvest eligibility, or item-drop operation. The boolean therefore means “the editor may remove this state,” not “vanilla mining of this block is implemented.”

`place_target` is more constrained: it validates the target owner/revision, derives the adjacent destination from the hit face, checks region bounds and chunk readiness, rejects occupied destinations unless the existing block is explicitly replaceable, checks the incoming block's placeable flag, and applies the player-volume overlap guard before publishing the new state. That provides a usable block-edit transaction, but not Minecraft ItemStack placement/consumption. For Dirt and Coarse Dirt, the permission values `breakable=true`, `placeable=true`, `replaceable=false` align with the source. The missing hardness/tool/drop execution remains a separately identified adaptation.

### Recommended two-block combination

**Dirt + Coarse Dirt** is the strongest two-block qualification pair. Both are static base Blocks with the same full-cube inherited geometry, SOIL/non-replaceable material behavior, 0.5 hardness and blast resistance, shovel mining efficiency without a required harvest tool, real BlockItem registrations, and drops of their own corresponding item. They differ in canonical identity, default state ID, texture, model dependency set and item/drop ID, so the pair proves genuinely distinct break/place identity without introducing Granite's pickaxe harvest restriction or a dynamic block lifecycle. Dirt exercises its four source-pack Y-rotation model alternatives; Coarse Dirt adds a single official cube-all model.

Recommendation is qualification priority only, not promotion. Dirt and Coarse Dirt remain unresolved, and Granite remains unresolved. Coarse Dirt still needs its runtime definition, resolved material handle, and catalogue descriptors/provenance (its source-level full-cube and interaction facts are now known); Dirt still lacks final per-candidate visual/material and interaction admission evidence. Do not change any status to available.

### Behaviour-matrix / reconciliation SHA cycle

Read-only hash inspection returned:

| Artifact | SHA-256 |
|---|---|
| Behavior matrix | `bdfc30d6d0c01a3f4def6aed5f79c7a2f7cc78ec98ce4d29243839f4d2e43496` |
| Current reconciliation | `5ad4f6a63805ed349c161775fe127237dc5741e0a4ea033d529417ee9bad1233` |
| Reconciliation SHA recorded as a matrix input | `7de30c98b5127e3a8d7dd7f5fe4c11a8b1e49fe6c696ba464ff6f87419dc9153` |
| Pinned Minecraft client JAR | `e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db` |
| Yarn 1.19.2 build-28 tiny mappings | `175f60102f4807fe1b046aec48b58e0b3bb53441b9e50c3d57596bef2c8f2ec5` |

This is a real dependency cycle, not just an opaque hash mismatch. `scripts/audit_vanilla_block_semantics.mjs` reads `block-system-source-reconciliation.json` as its canonical block source and fingerprints that reconciliation into the behavior matrix. Conversely, `scripts/build_voxel_block_source_ledger.mjs` consumes the behavior matrix as an input and fingerprints it into the reconciliation output. The matrix therefore records an older reconciliation hash while the current reconciliation has been generated from a matrix that itself depends on reconciliation. A SHA alone cannot recover the historical bytes represented by the recorded value.

Reproducible one-way graph:

1. Pin immutable raw inputs and versions: client JAR, Yarn mappings, Prismarine block/item data, extracted class files/manifest, official/source blockstate and model resources, and original asset archives.
2. Build an independent canonical block identity/state inventory directly from those inputs.
3. Build the vanilla behavior matrix from the pinned client classes, mappings, Prismarine data and independent identity/state inventory only; it must not read reconciliation output.
4. Build texture/material/model and Big Globe registration audits directly from their raw pinned sources.
5. Build the final source-to-catalogue reconciliation as a leaf join of the independent behavior matrix and the raw-source audits.
6. Let downstream catalogue generation/reporting consume the final reconciliation; never feed that output back into the behavior matrix.

Every output should record hashes of upstream raw inputs and script/schema versions only. Canonical JSON serialization, stable ordering and line endings should be fixed; volatile `generated_at` metadata should not participate in content hashes. No inventory, matrix or reconciliation was regenerated for P1-04.

### P1-04 disposition and blockers (at that checkpoint; superseded by P1-05B below)

- Current catalogue status remains 0 available / 991 unresolved / 3 incompatible / 1 unsupported.
- Focused Cargo validation is red (13/15); two expectation failures remain unmodified.
- Coarse Dirt's BlockItem/Items link and core static-block semantics are verified, but its runtime catalogue definition, material handle, and encoded geometry/interaction provenance are incomplete.
- The GPU transform fixture passes, but production candidate PBR material rendering has not been demonstrated.
- The matrix/reconciliation dependency cycle remains unresolved.
- No source or catalogue file was edited; no candidate was promoted; no inventory/reconciliation artifact was regenerated. Only this investigation report is updated. The Cargo/rustc process inventory was clear after the test; no additional Cargo run was made.

## P1-05B — Catalogue-owner corrections and serialized validation

### Scope, preflight and final source identity

The live ACER checkout remained on branch `integration/natural-terrain-vegetation-wip`, HEAD `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`. Before editing, the catalogue and loader hashes exactly matched the P1-04 preflight (`b38a2cc9…` and `a0964a77…`). The starting worktree had 113 dirty paths and zero staged paths; both owned files were already untracked WIP. No competing Cargo/rustc process or active terminal session existed before the authorized run.

Final hashes after the P1-05B edits and scoped formatting:

| File | SHA-256 |
|---|---|
| `data/voxel_block_catalogue.json` | `ca17ed4e3ac6ac4efee2cdebfdd8b055d9ac1a80d7749dc163920f651f49a4a6` |
| `src/voxel/catalogue.rs` | `8141184df6ae683644df297000bcd1ad8dfa107079eb719d1d24bcb34ff300c7` |
| Pinned behavior matrix (unchanged) | `bdfc30d6d0c01a3f4def6aed5f79c7a2f7cc78ec98ce4d29243839f4d2e43496` |
| Pinned reconciliation (unchanged) | `5ad4f6a63805ed349c161775fe127237dc5741e0a4ea033d529417ee9bad1233` |

The final catalogue remains 2,780,682 bytes and parses as schema v2 JSON. Its 995 identities reconcile by `canonical_source` as follows:

| Source group | Count |
|---|---:|
| `pinned_minecraft_1_19_2_block_index` | 911 |
| `source_blockstate_override_2026_12_03` | 21 |
| `supplied_source_blockstate_override_2026_12_03` | 1 |
| `bigglobe_3_12_0_registered_block_reconciliation` | 61 |
| `project_material_provenance_audit` (`minecraft:mud`, unsupported) | 1 |
| **Total** | **995** |

The `project_material_provenance_audit` row is the separate `minecraft:mud` provenance record; it is not included in the 933 pinned/override Minecraft records or the 61 Big Globe registrations. The five-way status inventory remains exactly: 0 available, 0 local-only, 991 unresolved, 3 incompatible, 1 unsupported. Dirt, Coarse Dirt and Granite each remain unresolved. No entry was promoted and Coarse Dirt was not duplicated in the identity inventory.

### Pinned Minecraft 1.19.2 source identity

The evidence below is pinned to the actual client and mapping inputs, not to a coarse `boundingBox=block` observation:

| Input | Identity / SHA |
|---|---|
| Minecraft client 1.19.2 SHA-1 | `055b30d860ead928cba3849ba920c88b6950b654` |
| Minecraft client JAR SHA-256 | `e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db` |
| Yarn 1.19.2 build-28 tiny mappings SHA-256 | `175f60102f4807fe1b046aec48b58e0b3bb53441b9e50c3d57596bef2c8f2ec5` |
| Prismarine 1.19.2 block data SHA-256 | `f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f` |
| Supplied project texture-source archive SHA-256 | `c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119` |
| Extracted vanilla class audit SHA-256 | `2c567739abe5e0edcd08dc2e59c11c20701f12a83fd8eb5bd248ac64ea569784` |
| Vanilla class extraction manifest SHA-256 | `c83d399570e6a0c31d2201ebae3a321846d0eb5b10be7710a47c3e24d88d42dd` |

The following are SHA-256 hashes of the exact `.class` entries in the pinned client JAR:

| JAR class entry | Resolved class | SHA-256 |
|---|---|---|
| `cjt.class` | `net.minecraft.block.Block` | `925b9c36e587dff2a997ed7b8eecba6ecfccc761b5da7498aab8a0db919610a7` |
| `cvn.class` | `net.minecraft.block.AbstractBlock` | `eb1c34746593212632d54d9d4c87157ee22adc28eff35e9333caa4fcd4056f6f` |
| `cvn$a.class` | `AbstractBlock.AbstractBlockState` | `bc091e8e58c4b18e191c7dbacae98dd3d081684424c23eb1326d34d53210236f` |
| `cvn$c.class` | `AbstractBlock.Settings` | `d93fc32359fa4637e7dbe72add6bf8ca57da6eb8f37afb5f6544f08ed7199d2a` |
| `dpz.class` | `net.minecraft.block.Material` | `1f8c249922b00342ef9778099de3857dde813b008344c882fd43c5bf4631d686` |
| `dpz$a.class` | `Material.Builder` | `f720d512d19f843d112275481b453c09cc1c2f3bb3f1efadd4e56207d721f04c` |
| `cju.class` | `net.minecraft.block.Blocks` | `ff820d2cf48a25ff1e6cbc2b3c2ae4a655ef963c84069e7dcdf0e596ba5c597c` |
| `caz.class` | `net.minecraft.item.Items` | `a62bdabac2f16c7edfa20967c3cc94c421903010f0c69fa970caced2b60018b9` |
| `byx.class` | `net.minecraft.item.BlockItem` | `990b3f5eba4837b1491914b75d58f27eda66559735eb8d051aea59437243d72d` |
| `ccx.class` | `net.minecraft.item.ItemPlacementContext` | `92a1941d4e49c42e00f26f5a3e496e2fd7112f6ca02432f0e0d91e01607cf0ab` |

### Block registration and BlockItem linkage

The official `Blocks` class is `cju`; Yarn names its registry fields as follows. The bytecode observations are from `cju.<clinit>()V`:

| Target | `Blocks` field | Yarn field | ID-string load PC | field-write PC |
|---|---|---|---:|---:|
| Granite | `cju.c:Lcjt;` | `field_10474` | 68 | 102 |
| Dirt | `cju.j:Lcjt;` | `field_10566` | 327 | 361 |
| Coarse Dirt | `cju.k:Lcjt;` | `field_10253` | 364 | 398 |

The official `Items` class is `caz`. The fields are declared as the common `Item` type (`Lcat;`), but the object registered into each field is a genuine `BlockItem`:

| Target | `Items` field | Yarn field | `Blocks` field read in `Items.<clinit>` | Item-field write PC |
|---|---|---|---|---:|
| Granite | `caz.c:Lcat;` | `field_20394` | `cju.c` at PC 38 | 47 |
| Dirt | `caz.p:Lcat;` | `field_8831` | `cju.j` at PC 194 | 203 |
| Coarse Dirt | `caz.q:Lcat;` | `field_8460` | `cju.k` at PC 206 | 215 |

For each, `Items.<clinit>()V` calls `caz.a(Lcjt;Lbzj;)Lcat;` (Yarn `Items.register(Block, Item.Settings)`). That helper allocates `byx`, constructs it with `byx.<init>(Lcjt;Lcat$a;)V` (`BlockItem(Block, Item.Settings)`), and passes the instance to `caz.a(Lbyx;)Lcat;` (Yarn `Items.register(BlockItem)`). Thus each `Items.*` field points to an actual BlockItem bound to the matching Blocks field; this is not inferred from `ItemConvertible` alone.

Relevant mapped methods and their source owners are:

- `cvn.method_9530` — `AbstractBlock.getOutlineShape`.
- `cvn.method_9549` — `AbstractBlock.getCollisionShape`.
- `cvn.method_9571` — `AbstractBlock.getCullingShape`.
- `cvn.method_9616` — `AbstractBlock.canReplace`.
- `dpz.method_15800` — `Material.isReplaceable`.
- `dpz$a.method_15815` — opt-in `Material.Builder.replaceable()`.
- `byx.method_7707`, `method_7709`, and `method_7712` — `BlockItem.getPlacementState`, `canPlace`, and `place`.
- `caz.method_7988` and `method_7993` — `Items.register(Block, Item.Settings)` and `Items.register(BlockItem)`.

All three Blocks are ordinary `cjt` instances extending `cvn`; the behavior matrix classifies each static and reports no candidate-specific lifecycle handler or override. The inherited outline is a full cube; collidable-state collision delegates to that outline, and the culling/selection defaults use the same outline. The candidate constructors do not apply `Settings.noCollision()` or `Settings.nonOpaque()`. The `Material` flags default non-replaceable; `Material.Builder.replaceable()` is an explicit modifier and is not applied to these registrations. Dirt and Coarse Dirt use `Material.SOIL` (`dpz.t`, Yarn `field_15941`); Granite uses `Material.STONE` (`dpz.J`, Yarn `field_15914`). Their BlockItems place the default block state into a valid eligible adjacent cell. They cannot replace an occupied solid block at the destination because these materials are non-replaceable.

### Canonical candidate semantics and manifest reconciliation

| Candidate | Block ID / default state | Material | Hardness / resistance | Harvest semantics | Drop |
|---|---:|---|---:|---|---|
| Dirt | 9 / 10 | SOIL; non-replaceable | 0.5 / 0.5 | Shovel-effective; no required harvest tool | 15, `minecraft:dirt`, `Items.DIRT` |
| Coarse Dirt | 10 / 11 | SOIL; non-replaceable | 0.5 / 0.5 | Shovel-effective; no required harvest tool | 16, `minecraft:coarse_dirt`, `Items.COARSE_DIRT` |
| Granite | 2 / 2 | STONE; non-replaceable | 1.5 / 6.0 | Pickaxe harvest requirement; harvest-tool item IDs 737, 742, 747, 752, 757, 762 | 2, `minecraft:granite`, `Items.GRANITE` |

Each has one canonical default state and no state properties. All three have positive hardness and are diggable. The Prismarine `harvestTools=null` records for Dirt and Coarse Dirt mean there is no required harvest tool; their `mineable/shovel` category records shovel effectiveness. Granite's `mineable/pickaxe` category and non-null harvest-tool whitelist establish its pickaxe harvest requirement.

The three manifest records now carry structured evidence tokens for outline, collision, selection, break/place/replace permissions and their source references, native hardness/blast resistance/diggability, required/effective tool, drop numeric ID/identity/registry field, and BlockItem registry field. The old Granite prose claiming unresolved collision/selection, placeability and replaceability was replaced. Dirt's old coarse-bounding-box/ItemConvertible uncertainty tokens were likewise removed. Coarse Dirt was already present in the 995 identities; its canonical state and model facts were retained, and the missing static geometry/interaction/tool/drop evidence was added without creating a runtime definition or material handle.

The exact state remains unresolved for all three. Dirt and Granite retain their prior runtime definitions and material handles; their production candidate render-acceptance token remains `unverified_offscreen_gpu_readback`. Coarse Dirt remains without a `definition` and without a `material_handle`, so its source parity evidence does not make it runtime-registerable. No candidate status was changed.

### Render evidence boundary

The P1-02R GPU result is a synthetic asymmetric-texture UV-transform fixture using candidate meshes and an unlit StandardMaterial. It proves the retained exact mirror/rotation/UV-lock predicates only. It is not evidence of candidate production PBR map loading or model/terrain acceptance.

P1-05A's proposed production material test uses the real AssetServer dependency and production `compiled_standard_material` construction/preparation path, all four compiled maps, and test-only cube geometry. Its admissible claim is **candidate production-PBR material rendering with test-only cube geometry**. Even a pass does not prove the candidate's official model variants, runtime catalogue admission, VoxelTerrain worker integration, installed Mesh3d/MeshMaterial3d, collision or gameplay. Accordingly, `target_render_acceptance_status` remains unverified for Dirt, Coarse Dirt and Granite. Its intended future scope must be restricted to candidate-specific PBR material readback; separate model-variant and installed-terrain/gameplay evidence dimensions are still required. No synthetic P1-02 UV result is copied into candidate PBR acceptance evidence.

### Phase A instant-edit contract recommendation

The current `BlockInteractions` fields remain booleans: `breakable`, `placeable`, and `replaceable`. `VoxelWorldOwner::break_target` validates the target and permission, then immediately writes air and publishes the changed chunk/owner state. It does not accumulate hardness, check a held tool, determine harvest eligibility, or spawn the target drop. Therefore `breakable=true` is an **editor remove permission**, not vanilla mining. `place_target` checks the hit-face adjacent destination, owner/revision, region/chunk availability, replacement permission, placeability and player-overlap; it is an **editor placement transaction**, not full ItemStack placement/consumption.

P1-05B stores the native hardness, blast resistance, diggable flag, harvest requirement/effectiveness, target drop identity and item-registry field in the canonical evidence, but `validate_available_admission` does not yet parse or cross-check those source-semantic tokens. It validates the boolean edit capabilities and their provenance, not native mining/drop behavior. The smallest coherent Phase A contract is to add a typed source-interaction descriptor (hardness, diggable, required/effective tool plus any exact harvest whitelist, drop item identity/registry field and source references) and require that descriptor for every Available static block, while explicitly selecting an `editor_instant_no_drops` runtime profile for the current interaction path. Keep the native source semantics separate from editor behavior. Do not add timers, tool-speed simulation, inventory decrement or drop spawning in this work package.

### Catalogue regression corrections and verification result

The catalogue-owner test changes are limited to `src/voxel/catalogue.rs` tests:

- `pinned_target_inventory_matches_all_933_ids_and_complete_state_domains` now asserts the exact five-way 995-entry status split and stable evidence tokens for Dirt, Coarse Dirt and Granite, including target shape, permissions, hardness/tool and drop registry identity. It no longer depends on stale Granite prose.
- `granite_candidate_without_candidate_render_acceptance_cannot_be_promoted` confirms the structured geometry/replaceability/BlockItem evidence parses and that forcing Granite to Available is rejected at the first still-missing candidate GPU render-acceptance gate.
- `granite_candidate_with_render_acceptance_rejects_collision_shape_mismatch` uses the complete test-only admission fixture, changes only its collision evidence token, and verifies the later collision gate still rejects it. The production admission function and gate order were not changed.
- The existing general admission regression still checks missing evidence, shape mismatches and capability mismatches. No admission requirement was removed, relaxed or reordered.

Scoped static checks: `rustfmt --edition 2024 --check src/voxel/catalogue.rs` passed; `git diff --check` passed (Git emitted only existing LF-to-CRLF working-copy warnings); targeted JSON parsing, 995/933/61 identity counts, the exact 991/3/1 status split, candidate state IDs/evidence tokens, and trailing-whitespace checks passed.

The one authorized serialized Cargo command was invoked exactly once from the preflight checkout:

```powershell
cargo test --offline --profile ci --jobs 1 voxel::catalogue -- --test-threads=1
```

Cargo exited **1** after 47.17 seconds during compilation. The test binary did not start and **no catalogue test executed**, so there is no 16-test pass/fail count to report. The blocking compiler diagnostic is outside this work package:

```text
error[E0560]: struct `bevy::bevy_light::DirectionalLight` has no field named `shadows_enabled`
  --> src\terrain\voxel_mesh.rs:4711:17
help: a field with a similar name exists: `shadow_maps_enabled`
error: could not compile `physics_sandbox` (bin "physics_sandbox" test) due to 1 previous error
```

The same compile emitted an unused-import warning for `ClearColorConfig`, `RenderTarget`, `TextureFormat`, `TextureUsages` and `image::Image` around `src/terrain/voxel_mesh.rs:4824-4826`. That file is Agent 1's existing untracked WIP; its SHA-256 was `c8b89db58e5c541d9a4deec3cf184b5acb302cda594bdf1daff40438c4eb577b` immediately after the run, then `99bedfd8371795a2d6b62862aae71c1e2698cbc6f1d3cf3b1dc95e745ad2c14f`, and is now `603a022fecd1a4b1a84eb9b78095e8bca7e464711e154d413bc34a794933c47f`. The source still contains `shadows_enabled` at line 4710. It is outside Agent 2's ownership; this agent did not edit it. No targeted test, standalone build, second Cargo command or GPU run was attempted. A fresh post-run Desktop Commander process inventory and Windows CIM query found no `cargo.exe` or `rustc.exe`; HEAD and branch remained unchanged, dirty paths remained 113, staged paths 0, and the three owned files remained untracked. The P1-05B catalogue suite therefore remains **compile-blocked pending the separately owned renderer fix and a newly authorized serialized slot**, not green or assertion-red.

### P1-05B unresolved items

- The catalogue assertions and structured evidence corrections are in place, but Cargo compilation must be unblocked by the owner of `src/terrain/voxel_mesh.rs` before the 16 tests can be verified.
- Dirt and Granite still require candidate-specific production PBR acceptance. Coarse Dirt still requires a runtime definition/material handle and its own candidate PBR acceptance.
- The loader still does not type-check hardness/tool/drop semantics; the descriptor/profile contract above is a recommended next bounded step, not implemented here.
- The behavior-matrix/reconciliation cycle remains unchanged and unresolved. Neither artifact nor any generator script was regenerated or edited.

## P1-06B — report reconciliation and catalogue verification standby

The source-group table above was reconciled against a read-only parse of the live schema-v2 manifest. The observed canonical-source counts are 911 pinned Minecraft block-index records, 21 source blockstate overrides, 1 supplied source blockstate override, 61 Big Globe 3.12.0 registered blocks, and 1 separately sourced `minecraft:mud` project-material provenance record. The count equation is **911 + 21 + 1 + 61 + 1 = 995**. The manifest contains 995 identities. The observed status counts are 991 unresolved, 3 incompatible and 1 unsupported; no Available or Local-only entries exist. This preserves the exact five-way split of 0 Available, 0 Local-only, 991 Unresolved, 3 Incompatible and 1 Unsupported.

No catalogue JSON, loader, test source, admission function, candidate status, source archive, generator or material data was changed during P1-06B. The existing `validate_available_admission` requirements and fail-closed gate ordering remain intact. Dirt, Coarse Dirt and Granite remain Unresolved; candidate production render acceptance remains unverified. The separately sourced `minecraft:mud` record remains Unsupported.

### Read-only checkout baseline and standby state

| Item | P1-06B observation |
|---|---|
| Checkout | `C:\Users\sfesg\Projects\25124` |
| Branch / HEAD | `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52` |
| Dirty / staged paths | 113 / 0 |
| Manifest SHA-256 | `ca17ed4e3ac6ac4efee2cdebfdd8b055d9ac1a80d7749dc163920f651f49a4a6` |
| Catalogue loader SHA-256 | `8141184df6ae683644df297000bcd1ad8dfa107079eb719d1d24bcb34ff300c7` |
| Live Agent 1 renderer SHA-256 | `d23c39933629ee4c23d4783674e58eea5aa75038f49830f42c481c06edad9a77` |
| Renderer compile blocker | `DirectionalLight.shadows_enabled: false` remains at line 4720; Bevy 0.20.1 requires `shadow_maps_enabled` |
| Competing Cargo/rustc processes | None observed |

The P1-06B report-only edit did not modify the manifest, catalogue loader or renderer. No Cargo command, build, test, rustc invocation or GPU run was made. The P1-05B serialized Cargo authorization was consumed by its compile-blocked attempt and is not reusable. Remain on verification standby until Agent 1 reports the narrow P1-06A renderer correction and a new explicit serialized catalogue-test slot is granted. A zero-process scan alone does not authorize execution.

### Remaining catalogue and Phase A blockers

- The renderer compile error still prevents catalogue tests from reaching the test binary; Agent 1's source/static correction and hash report are pending.
- A fresh explicit serialized catalogue-test slot is required after that correction. Until then the catalogue suite has no post-fix result; the previous attempt executed zero tests.
- Dirt and Granite still lack candidate-specific production PBR readback acceptance. Coarse Dirt also lacks a runtime definition/material handle and its own candidate PBR acceptance.
- The loader does not yet type-check hardness, harvest-tool and drop semantics as a typed runtime descriptor. The `editor_instant_no_drops` profile remains a recommendation, not an implemented behavior change; native source semantics must not be represented as vanilla mining parity.
- Installed model/terrain, collision/selection parity, persistence, streaming and foreground gameplay remain separate acceptance gates. Phase A remains open; Phase B and liquid-solver expansion remain deferred.

## Historical source-pack audit v1 (superseded)
### Data contract

The runtime reads data/voxel_block_catalogue.json. It does not read the ignored target/voxel-catalogue-reference audit report. Root schema_version is 1; unsupported versions fail closed. The source archive SHA-256, pinned Minecraft 1.19.2 client SHA-1/SHA-256 and supplementary block-index SHA-256 are checked against compile-time constants. These hashes bind the document to the supplied original source and pinned target evidence. The user confirms authorship, unreleased status and authorization for internal 25124 integration; public distribution remains outside this authorization.

catalogue_id, entries[].block_id, shapes[].shape_id, and entries[].collision_shape_id are canonical namespaced identifiers. Block-state definitions keep the semantic ID and property domain separate from material handles and local section-palette indices. properties maps canonical property names to a finite allowed_values set and an optional evidence-backed default_value. Missing properties are rejected unless that exact definition supplies an allowed default. The loader validates model conditions against declared domains. Model variants are ordered weighted alternatives grouped by their state predicate; an empty predicate is the unconditional variant. Each alternative carries X/Y quarter-turns, parent UV-U mirroring, and UV-lock metadata.

Each entry has a required status, reason, canonical_source, and canonical_evidence:

- available: validated definition and (for rendered geometry) a required, exact project material handle. Only this status is registered into BlockStateRegistry.
- local_only: a legacy non-registerable status only; it is not a rights category, and none of the five candidates currently retain it.
- unresolved, incompatible, unsupported: retained as explicit non-registerable decisions; no air/stone/dirt fallback is inferred.

material_handle resolves only against the existing RuntimeConfig.blocks material map. The loader verifies exact albedo/normal/specular paths and confirms each path is relative to the configured asset root and exists. It does not copy, compile, mutate or redistribute image data. Collision descriptors are independent from visual geometry. Every non-empty collision shape must name a shape-table entry and match its geometry exactly. Partial boxes are validated in normalized block-local coordinates.

Malformed identifiers, duplicate canonical IDs, unsupported versions or target fingerprints, invalid property domains/defaults, undeclared model conditions, invalid boxes, missing shape references, unavailable material handles, texture-path mismatches and missing assets produce actionable errors. Startup reports the validation failure and leaves the normal heightfield path active; it never substitutes another block/material.

### Current checked-in decisions

| Canonical block | Status | Evidence / reason |
|---|---|---|
| minecraft:granite | available | Pinned 1.19.2 state has no properties and one untransformed cube_all model; all six faces use Granite. Raw map fingerprints, compiled outputs, project paths, full-cube collision/selection, and shape-table reference validate. |
| minecraft:bedrock | unresolved | Four equal-weight alternatives (normal/mirrored, Y=0/180) are encoded as data and pass pinned weighted-choice and catalogue-backed Bevy mesh-buffer fixtures for face normals, vertices and mirrored UV orientation. Offscreen GPU render/readback and visual acceptance remain open; Granite remains the only available material. |
| minecraft:dirt | unresolved | Four equal-weight cube_all Y-rotation alternatives (0/90/180/270) are encoded as data and pass deterministic Bevy mesh-buffer fixtures. Offscreen GPU render/readback and visual acceptance remain open. |
| minecraft:red_sand | unresolved | Four equal-weight cube_all Y-rotation alternatives (0/90/180/270) are encoded as data and pass deterministic Bevy mesh-buffer fixtures. Offscreen GPU render/readback and visual acceptance remain open. |
| minecraft:sand | unresolved | Four equal-weight cube_all Y-rotation alternatives (0/90/180/270) are encoded as data and pass deterministic Bevy mesh-buffer fixtures. Offscreen GPU render/readback and visual acceptance remain open. |
| minecraft:grass_block | unresolved | Pinned 1.19.2 SnowyDirtBlock defaults snowy=false; the property domain is boolean and snowy=true selects the snowy model. No complete project material/model definition is supplied. |
| minecraft:stone | unresolved | Project/archive Stone albedo decode to pixel-identical 1024×1024 RGBA images (zero differing pixels); encoded PNG bytes differ. Other production dependency and acceptance gates remain open. |
| minecraft:mud | unsupported | The existing project Mud material still points to Dirt albedo/normal/specular maps; do not alias Dirt as Mud. |

All 27 source blockstate IDs retain explicit decisions: 25 unresolved and two incompatible (grass_path to canonical target dirt_path, and white_carpet with unsupported facing). Granite is the only available entry; Mud remains separately unsupported because its material maps are Dirt. Across the complete 29-entry catalogue there is one available entry, 25 unresolved entries, two incompatible entries and one unsupported entry.

All five materials are the user's original, unreleased texture works, and the user has authorized their internal integration in 25124. The raw images and compiled outputs remain private; the archive remains read-only. This ownership statement does not turn unresolved model mappings into available mappings.

The current target PhysicalProperties defaults (friction 0.6, restitution 0.0) are required by the current BlockCapabilities schema but are not asserted as Minecraft source-verified physical semantics. Granite's availability is limited to its existing opaque full-cube target representation; it is not a claim of complete Minecraft block behavior.

### Runtime path and remaining gate

TerrainPlugin loads and validates this catalogue from the configured data directory at Startup. A future normal TerrainChunkData.voxel_region can use the loaded registry through the existing streamer registry boundary. Today the worker still returns voxel_region: None; the manual Granite fixture remains the only producer. No second worker, scheduler or chunk lifecycle was introduced.

The pinned renderer audit and generic model pipeline reproduce Minecraft 1.19.2 position-seeded weighted selection: the block-position seed uses the pinned Mth.getSeed arithmetic; LegacyRandomSource.nextLong contributes its low signed 32-bit word; WeightedBakedModel applies Java signed Math.abs, remainder by total weight, and ordered subtractive resolution. The Integer.MIN_VALUE edge remains negative and selects the first positive-weight entry. X/Y model composition is R_y(-y) * R_x(-x). cube_mirrored_all reverses U on each model face; it does not reflect geometry. UV lock is derived from transformed cube-face frames and validated against deterministic mesh UV fixtures.

The source-backed fixtures load the checked-in catalogue and pass through the actual Bevy mesh builder: 16 weighted alternatives across Bedrock, Dirt, Red Sand and Sand, six face normals and vertex positions per output, plus mirrored UV and UV-lock/X/Y representative cases. Golden vectors verify ordered selection against pinned legacy-random behavior, including the Integer.MIN_VALUE edge. These tests validate Bevy mesh buffers, not a GPU/offscreen rendered image or complete arbitrary parent/element model semantics. Bedrock, Dirt, Red Sand and Sand therefore remain unresolved. Stone's decoded image mismatch is resolved at RGBA-pixel level, but Stone remains unresolved for remaining production gates. Grass Block's default is snowy=false; it remains unresolved for absent project definition/assets. Mud remains unsupported and is never aliased to Dirt.

VoxelWorldOwner publishes immutable Arc<VoxelWorldEpoch> values. One write lock serializes owned chunk replacement, whole-region replacement, paired registry/shape-table replacement, loaded/unloaded availability and rebasing. Each epoch includes world ID/revision, shape-table revision, absolute rebase origin, the immutable 64-chunk region, registry, shape table, and the same cloned VoxelChunkEventFeed whose sequence it captures. Chunk load/revise/unload publishes the corresponding lifecycle notice; whole-region or shape-table replacement publishes notices for all 64 chunks. The owner-epoch sequence advances for every publication, including a rebase; the chunk event-feed cursor advances only for chunk lifecycle notices. Snapshot-v2 exposes the owner epoch, rebase origin and feed cursor when constructed from an epoch; legacy snapshot construction remains compatible and has no owner metadata. Readers can retain an Arc snapshot, or use a short read-guard callback to exclude publication across an external commit boundary.

This is the canonical source-side API, not yet the live TerrainPlugin runtime owner. The two cursors are deliberately distinct: VoxelWorldEpoch.events_after uses owner_epoch_sequence for every publication; chunk_event_feed().events_after uses event_feed_sequence for chunk lifecycle notices only. Solver event consumers must use the latter for VoxelChunkNoticeBatch and validate owner_epoch_sequence separately in the revision token. Agent 2 has begun wiring the GPU snapshot consumer to VoxelWorldOwner, but its adapter remains a separate ownership boundary and currently has compile errors; no Agent 2 file was changed.

The normal generation slice is not yet enabled: the active WorldManifest / WorldGeneration schema exposes no dimension-provided vertical bounds, and the only [-64, 320) range in the streamer is inside the debug fixture. No Overworld range is hard-coded as a substitute. Worker-generated TerrainChunkData still sets voxel_region: None; the manual Granite fixture is the only producer. Keep the heightfield render/collision fallback authoritative until normal worker output, stream lifecycle, consumer integration, save/load, and heightfield/voxel parity gates pass.

### Reproduction

~~~~powershell
cargo test --offline --profile ci --jobs 1 voxel::catalogue -- --test-threads=1
rustfmt --edition 2024 --check src\voxel\block.rs src\voxel\catalogue.rs src\voxel\chunk.rs src\voxel\id.rs src\voxel\interface.rs src\voxel\owner_epoch.rs src\voxel\projection.rs src\voxel\region.rs src\voxel\section.rs src\voxel\snapshot.rs src\terrain\voxel_mesh.rs
git diff --check
~~~~

These are parser/loader and invariant tests; they are not visual acceptance or proof of normal generation/streaming.

## P1-07 — Authorized serialized catalogue test attempt (compile-blocked)

**Result: slot consumed; zero catalogue tests executed.** The P1-07 preflight passed immediately before the one authorized invocation. ACER was online and the preceding Desktop Commander session scan returned no active sessions. The single PowerShell execution repeated and matched the exact slot preconditions: branch `integration/natural-terrain-vegetation-wip`; HEAD `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`; 113 dirty paths; 0 staged paths; zero Cargo/rustc processes; no applicable `AGENT.md` files at repository root, `data`, `src`, `src/terrain` or `src/voxel`; and the renderer-field scan found exactly one `shadow_maps_enabled: false` and zero `shadows_enabled:` initializers.

Preflight SHA-256 values:

| File | SHA-256 |
|---|---|
| `src/terrain/voxel_mesh.rs` | `034c86532340984cb84060aabf58076a67ac983ff95946bb4930f86f6f55c829` |
| `src/blocks/mod.rs` | `e1c0f51c3c14a13fa632bee53f293e08ebb42d10d32d2912665acf2b1396a0c5` |
| `data/voxel_block_catalogue.json` | `ca17ed4e3ac6ac4efee2cdebfdd8b055d9ac1a80d7749dc163920f651f49a4a6` |
| `src/voxel/catalogue.rs` | `8141184df6ae683644df297000bcd1ad8dfa107079eb719d1d24bcb34ff300c7` |
| `docs/voxel-production-catalogue-v1.md` (pre-run) | `e9f792843e6778a6fa53ce8114a7f4283a0570e4c23d620cf193bffd9fce05bf` |

The exact authorized command was invoked **once** from the project root:

```powershell
cargo test --offline --profile ci --jobs 1 voxel::catalogue -- --test-threads=1
```

Cargo exited **101** after 40.92 seconds during test-target compilation. The compiler reached the Agent 1 PBR fixture schedule and found a Rust visibility error: `PendingBlockTextures` is private at `src/blocks/mod.rs:282`, while `complete_texture_loads` is declared `pub(crate)` beginning at line 457 and is used as a system in the Bevy schedule at `src/terrain/voxel_mesh.rs:4885`. The compiler reports that the private type is exposed through the function and rejects the system chain. This is a compile-time error, not a catalogue assertion failure. The preceding Bevy `DirectionalLight.shadows_enabled` error is absent after P1-06A's field correction.

### Complete Cargo output

```text
   Compiling physics_sandbox v0.1.0 (C:\Users\sfesg\Projects\25124)
warning: type `PendingBlockTextures` is more private than the item `complete_texture_loads`
   --> src\blocks\mod.rs:457:1
    |
457 | / pub(crate) fn complete_texture_loads(
458 | |     config: Res<RuntimeConfig>,
459 | |     asset_server: Res<AssetServer>,
460 | |     mut image_assets: ResMut<Assets<Image>>,
...   |
463 | |     mut output: ResMut<BlockMaterials>,
464 | | ) {
    | |_^ function `complete_texture_loads` is reachable at visibility `pub(crate)`
    |
note: but type `PendingBlockTextures` is only usable at visibility `pub(self)`
   --> src\blocks\mod.rs:282:1
    |
282 | struct PendingBlockTextures {
    | ^^^^^^^^^^^^^^^^^^^^^^^^^^^
    = note: `#[warn(private_interfaces)]` on by default

error: type `PendingBlockTextures` is private
    --> src\terrain\voxel_mesh.rs:4884:17
     |
4884 | /                 (
4885 | |                     crate::blocks::complete_texture_loads,
4886 | |                     setup_candidate_pbr_scene,
4887 | |                     finish_candidate_pbr_readback,
4888 | |                 )
4889 | |                     .chain(),
     | |____________________________^ private type

warning: `physics_sandbox` (bin "physics_sandbox" test) generated 1 warning
error: could not compile `physics_sandbox` (bin "physics_sandbox" test) due to 1 previous error; 1 warning emitted
P1_07_CARGO_EXIT_CODE=101
```

No `running N tests` line or test-harness output occurred: **0 catalogue tests executed**. Therefore passed/failed/ignored/filtered test counts are not available; this is not a zero-test assertion failure and not a passing suite. The only reported warning is `private_interfaces` for the public(crate) function exposing the private pending-texture parameter type.

### Post-run state

The required post-run checks completed after process termination:

| Item | Post-run observation |
|---|---|
| Branch / HEAD | `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52` |
| Dirty / staged paths | 113 / 0 |
| Cargo/rustc processes | 0 |
| Active terminal sessions | 0 |
| Renderer SHA-256 | `034c86532340984cb84060aabf58076a67ac983ff95946bb4930f86f6f55c829` |
| Blocks SHA-256 | `e1c0f51c3c14a13fa632bee53f293e08ebb42d10d32d2912665acf2b1396a0c5` |
| Manifest SHA-256 | `ca17ed4e3ac6ac4efee2cdebfdd8b055d9ac1a80d7749dc163920f651f49a4a6` |
| Catalogue loader SHA-256 | `8141184df6ae683644df297000bcd1ad8dfa107079eb719d1d24bcb34ff300c7` |

Every post-run file hash matched its preflight value; branch, HEAD and working-tree counts were unchanged. No catalogue data, loader or test source was modified during this run. No retry, second Cargo command, general build, format command, or GPU test was run. **The P1-07 one-invocation authorization is consumed.** Any visibility correction belongs to Agent 1's source ownership and requires a separate source-change handoff; another catalogue test attempt requires a new explicit serialized slot. Agent 1's PBR GPU test remains unauthorized and gated on a passing catalogue suite.

The five source groups remain 911 + 21 + 1 + 61 + 1 = 995. The exact status split remains 0 Available, 0 Local-only, 991 Unresolved, 3 Incompatible and 1 Unsupported. No candidate is admitted or promoted; PBR candidate acceptance, model/terrain integration, collision/selection parity, persistence, streaming and foreground gameplay remain separate open gates.


## P1-09 — Serialized voxel catalogue test result (2026-12-14)

### Disposition

**The exact authorized command compiled, executed the catalogue harness, and failed two assertions: 14 passed, 2 failed, 0 ignored, 0 measured, 463 filtered; Cargo exit 101.** This one-command P1-09 slot is consumed. The failures are test assertions, not compilation failures. No source, manifest, loader, asset, configuration, save, or other project content was edited. P1-07 remains consumed independently; no retry or PBR/GPU slot is authorized.

### Exact command and execution

Invoked exactly once from `C:\Users\sfesg\Projects\25124`:

```powershell
cargo test --offline --profile ci --jobs 1 voxel::catalogue -- --test-threads=1
```

Desktop Commander reported process runtime **211.97 seconds** and exit code **101**. Cargo completed the `ci` profile compilation in **3m 22s**. The main catalogue harness ran for **7.99s**. No compiler warning or compile error was reported.

### Immediate preflight

| Gate | Observed immediately before execution |
|---|---|
| Workspace | `C:\Users\sfesg\Projects\25124` |
| Branch / HEAD | `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52` |
| Expanded dirty / staged paths | 135 / 0 |
| `src/blocks/mod.rs` | `BA32D6DB27EC85172A4F9739C2CF265EB546A9F76567CF99F8C7C6B0A04C63E8` |
| `src/terrain/voxel_mesh.rs` | `034C86532340984CB84060AABF58076A67AC983FF95946BB4930F86F6F55C829` |
| `data/voxel_block_catalogue.json` | `CA17ED4E3AC6AC4EFEE2CDEBFDD8B055D9AC1A80D7749DC163920F651F49A4A6` |
| `src/voxel/catalogue.rs` | `8141184DF6AE683644DF297000BCD1AD8DFA107079EB719D1D24BCB34FF300C7` |
| `docs/voxel-production-catalogue-v1.md` | `DDA9D626E56FCC120521BA5E7808146D9D20229078C842D36C8CE44AB440D16B` |
| Applicable ancestor/root/nested `AGENT.md` / `AGENTS.md` | None found at checked ancestors, repository root, `src`, `src/blocks`, `src/terrain`, `src/voxel`, `data`, or `docs` |
| Cargo / rustc process counts | 0 / 0 |
| Active sessions | Sole session PID `11024`, `Blocked: false`; process inventory identified it as `powershell.exe` |
| PID 11024 read-only tail | `Open Folder in RSCode (Safe).cmd`; `FolderExists=True`; `Folder not found`; `Press any key to continue` |

P1-09 Section 4's corrected report digest matched the live file. The local preflight returned `P1_09_LOCAL_PREFLIGHT=PASS`. PID 11024 remained untouched: no input, interaction, termination, or closure.

### Complete Cargo output

The captured stdout/stderr was:

```text
   Compiling physics_sandbox v0.1.0 (C:\Users\sfesg\Projects\25124)
    Finished `ci` profile [unoptimized] target(s) in 3m 22s
     Running unittests src\bin\compile_terrain_textures.rs (target\ci\deps\compile_terrain_textures-d6249930e177a5b7.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s

     Running unittests src\main.rs (target\ci\deps\physics_sandbox-a0a03130f736806d.exe)

running 16 tests
test voxel::catalogue::tests::available_admission_rejects_missing_evidence_shapes_and_capability_mismatches ... ok
test voxel::catalogue::tests::available_mapping_registers_only_after_material_and_shape_validation ... ok
test voxel::catalogue::tests::checked_in_manifest_registers_only_validated_cube_mappings ... ok
test voxel::catalogue::tests::duplicate_canonical_ids_are_rejected_even_when_entries_differ_in_case ... ok
test voxel::catalogue::tests::dynamic_falling_block_candidates_cannot_be_promoted_without_runtime_lifecycle_support ... ok
test voxel::catalogue::tests::five_cube_texture_inputs_match_project_and_compiler_manifests ... ok
test voxel::catalogue::tests::granite_candidate_with_render_acceptance_rejects_collision_shape_mismatch ... ok
test voxel::catalogue::tests::granite_candidate_without_candidate_render_acceptance_cannot_be_promoted ... FAILED
test voxel::catalogue::tests::identity_inventory_unknown_ids_missing_ids_and_malformed_domains_fail_closed ... ok
test voxel::catalogue::tests::invalid_property_domains_defaults_and_model_conditions_are_rejected ... ok
test voxel::catalogue::tests::material_dependencies_are_checked_for_every_model_variant ... ok
test voxel::catalogue::tests::missing_materials_assets_and_shape_references_fail_closed ... ok
test voxel::catalogue::tests::pinned_target_inventory_matches_all_933_ids_and_complete_state_domains ... ok
test voxel::catalogue::tests::schema_version_target_and_provenance_are_strict ... ok
test voxel::catalogue::tests::stable_ordering_and_local_only_status_prevent_unverified_registration ... ok
test voxel::catalogue::tests::static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified ... FAILED

failures:

---- voxel::catalogue::tests::granite_candidate_without_candidate_render_acceptance_cannot_be_promoted stdout ----

thread 'voxel::catalogue::tests::granite_candidate_without_candidate_render_acceptance_cannot_be_promoted' (10744) panicked at src\voxel\catalogue.rs:1845:9:
Granite should be rejected at the first unmet candidate-render gate: available mapping minecraft:granite requires target_behavior_classification=static because runtime lifecycle handlers are not represented (found None)
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- voxel::catalogue::tests::static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified stdout ----

thread 'voxel::catalogue::tests::static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified' panicked at src\voxel\catalogue.rs:1945:13:
minecraft:dirt must remain blocked pending offscreen visual acceptance: available mapping minecraft:dirt requires target_behavior_classification=static because runtime lifecycle handlers are not represented (found None)


failures:
    voxel::catalogue::tests::granite_candidate_without_candidate_render_acceptance_cannot_be_promoted
    voxel::catalogue::tests::static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified

test result: FAILED. 14 passed; 2 failed; 0 ignored; 0 measured; 463 filtered out; finished in 7.99s

error: test failed, to rerun pass `--bin physics_sandbox`
```

The auxiliary `compile_terrain_textures` test binary ran 0 tests with 12 filtered out. The focused `physics_sandbox` catalogue harness ran 16: **14 passed, 2 failed, 0 ignored, 0 measured, 463 filtered out**. There was no `running` line missing from the main test harness; it executed all 16 selected tests.

### Failure interpretation

Both failures report the same earlier rejection gate. The test expected the candidate to be rejected for lacking candidate-specific offscreen-render acceptance. Instead, the admission validator rejected the mapping first because `target_behavior_classification=static` was absent:

1. `granite_candidate_without_candidate_render_acceptance_cannot_be_promoted` — assertion at `src/voxel/catalogue.rs:1845`; Granite was rejected for missing static behavior classification before the expected render-acceptance gate.
2. `static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified` — assertion at `src/voxel/catalogue.rs:1945`; Dirt was rejected for the same missing classification before the expected offscreen-render gate.

This confirms compilation and execution after P1-08A, but leaves two stale or incomplete test-fixture/validation-order expectations to be reconciled by the owning agents. This report does not select a code change. Catalogue statuses were not modified or promoted. The failure output's suggested rerun is not authorization; **no retry was run**.

### Immediate post-run snapshot (before report edits)

| Item | Observed |
|---|---|
| Workspace | `C:\Users\sfesg\Projects\25124` |
| Branch / HEAD | `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52` |
| Expanded dirty / staged paths | 135 / 0 |
| `src/blocks/mod.rs` SHA-256 | `BA32D6DB27EC85172A4F9739C2CF265EB546A9F76567CF99F8C7C6B0A04C63E8` |
| `src/terrain/voxel_mesh.rs` SHA-256 | `034C86532340984CB84060AABF58076A67AC983FF95946BB4930F86F6F55C829` |
| `data/voxel_block_catalogue.json` SHA-256 | `CA17ED4E3AC6AC4EFEE2CDEBFDD8B055D9AC1A80D7749DC163920F651F49A4A6` |
| `src/voxel/catalogue.rs` SHA-256 | `8141184DF6AE683644DF297000BCD1AD8DFA107079EB719D1D24BCB34FF300C7` |
| `docs/voxel-production-catalogue-v1.md` pre-append SHA-256 | `DDA9D626E56FCC120521BA5E7808146D9D20229078C842D36C8CE44AB440D16B` |
| Cargo / rustc process counts | 0 / 0 |
| Active sessions | Only PID `11024`, `Blocked: false` |
| PID 11024 identity / tail | `powershell.exe`; same RSCode safe-folder-launch probe, `FolderExists=True`, `Folder not found`, `Press any key to continue` |

The post-run process scan independently showed PID 11024 as `powershell.exe`; no Cargo/rustc process remained. PID 11024 was not interacted with, sent input, terminated, or closed. No other terminal session remained.

### Scope and downstream status

No source edits, catalogue/manifest/loader changes, status promotion, or asset/config/save modifications were made. No Cargo retry, additional Cargo/build/check/format/test command, app launch, renderer operation, or GPU execution occurred. This was the single P1-09 catalogue command only. **P1-09 is consumed; P1-07 remains consumed; no PBR/GPU authorization exists.** Phase A and all separate production render, catalogue-admission, gameplay and persistence acceptance gates remain open.


## P1-11 — Granite/Dirt behavior-evidence delimiter repair (2026-12-14)

**Disposition: source/static delivery complete; orchestrator review required.** The two existing target_behavior_classification=static tokens are now correctly delimited in the Granite and Dirt production evidence strings. The validator and its ordering are unchanged. All production candidate statuses remain unchanged; Granite and Dirt are still unresolved. No Cargo, rustc, compilation, build, test, application, renderer or GPU operation was run.

### Exact source/data changes

data/voxel_block_catalogue.json:
- minecraft:dirt (entry around line 19811): inserted one "; " between the existing target_block_item_source=...#caz.Items-static-init-BlockItem-factory token and the existing target_behavior_classification=static token.
- minecraft:granite (entry around line 22586): inserted one "; " between the existing target_harvest_tool_item_ids=737,742,747,752,757,762 token and the existing target_behavior_classification=static token.
- No classification/source/family token was added or duplicated. No other manifest field, reason, definition, identity or status changed.

src/voxel/catalogue.rs:
- granite_candidate_without_candidate_render_acceptance_cannot_be_promoted: moved its in-memory Granite status=available mutation to after evidence preconditions; now asserts parsed static classification, exact behavior-matrix source, and target_behavior_families=none before promotion. Its existing expected rejection at the offscreen-render acceptance gate is unchanged.
- static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified: before the in-memory available mutation for each static candidate in the Bedrock/Dirt loop, asserts parsed static classification, exact behavior-matrix provenance, and target_behavior_families=none. Its expected render-gate rejection is unchanged.
- dynamic_falling_block_candidates_cannot_be_promoted_without_runtime_lifecycle_support: before in-memory promotion of Sand and Red Sand, asserts parsed dynamic classification, exact behavior-matrix provenance, and the existing family list gravity_falling_block,landing_behavior,neighbor_updates,scheduled_tick,stainable_color. It now also checks that the validator error contains found Some("dynamic") before retaining the existing fail-closed static-classification error assertion.
- No production logic, including evidence_field, validate_available_admission, or predicate order, was edited.

### Pre-edit and post-edit state

The mandatory pre-edit checkpoint passed exactly: workspace C:\Users\sfesg\Projects\25124; branch/HEAD integration/natural-terrain-vegetation-wip / c4810699bdc4d1e3bbeee63f14a5e8e0484afe52; expanded dirty/staged 135/0; no applicable project AGENT.md / AGENTS.md files; Cargo/rustc process counts 0/0. All five specified pre-edit hashes matched P1-11.

The post-edit snapshot, taken before report append, retained the same workspace, branch, HEAD, 135/0 expanded dirty/staged count, and zero Cargo/rustc processes. PID 11024 remained the only terminal session (powershell.exe, Blocked: false) with the documented RSCode safe-folder probe tail unchanged; it was not interacted with.

| File | SHA-256 after source/static edits |
|---|---|
| src/blocks/mod.rs | BA32D6DB27EC85172A4F9739C2CF265EB546A9F76567CF99F8C7C6B0A04C63E8 |
| src/terrain/voxel_mesh.rs | 034C86532340984CB84060AABF58076A67AC983FF95946BB4930F86F6F55C829 |
| data/voxel_block_catalogue.json | DF874A7858B912E53392C3DCAF9ED22EDF2D064D3DDA2DC4F87B5FE5E2B9DD7B |
| src/voxel/catalogue.rs | 273FB5F95C9B13B56738545AC5CBC66531AB7509866013F7B77A03A7BE504564 |

### Static checks actually performed

- Complete manifest ConvertFrom-Json parse: **PASS**; schema 2, 995 entries.
- Status inventory: **0 available, 0 local-only, 991 unresolved, 3 incompatible, 1 unsupported** — unchanged.
- canonical_evidence extraction: Granite/Dirt each parse as static; Bedrock remains static; Sand/Red Sand each parse as dynamic. Each has the exact behavior-matrix provenance and expected family token.
- Exact repair checks: one newly delimited classification token per Granite/Dirt entry; classification, source and family keys each occur exactly once in both.
- rustfmt --edition 2024 --check src\voxel\catalogue.rs: **PASS**, exit 0. An initial check showed only line-wrapping differences in the new assertions; those lines were aligned manually and the final check passed.
- Explicit trailing-whitespace scan of both edited files: **0 issues**.
- git diff --check: **PASS**, exit 0. Git emitted its existing LF-to-CRLF working-copy warnings for numerous unrelated WIP files. Since the edited catalogue/loader files are pre-existing untracked WIP at this checkpoint, git diff --check does not cover their contents; the explicit trailing-whitespace scan covered both edited files directly.

### Verification limits and handoff

This establishes JSON parseability, evidence-token extraction, formatting, whitespace and working-tree integrity only. **The Rust code has not been compiled and none of the revised regression tests has been executed.** P1-07 and P1-09 remain consumed. No new serialized test slot exists; a separate orchestrator authorization is required before rerunning voxel::catalogue. No PBR/GPU authorization is granted. Candidate render acceptance and all other catalogue admission gates remain open; no candidate was promoted.

**P1-11 source/static changes are complete and await orchestrator review.**


## Agent 2 P1-16 serialized catalogue test result (2026-12-14)

**Disposition: PASS.** The exact P1-16 command was invoked once after the complete fresh preflight. Compilation completed and the focused catalogue harness passed all 16 selected tests. No candidate was promoted and no source/catalogue file was changed by this run.

### Exact command and result

```powershell
cargo test --offline --profile ci --jobs 1 voxel::catalogue -- --test-threads=1
```

- Working directory: `C:\Users\sfesg\Projects\25124`.
- Invocation count: **1**. No retry or supplementary Cargo/rustc/build/check/test command was issued.
- Cargo process exit: **0**; Desktop Commander process runtime: **126.88s**.
- Compilation: `Finished `ci` profile [unoptimized] target(s) in 1m 55s`; no compiler warning/error appeared in the captured output.
- Auxiliary `compile_terrain_textures` harness: **0 passed, 0 failed, 0 ignored, 0 measured; 12 filtered**.
- Focused `physics_sandbox` `voxel::catalogue` harness: **16 passed, 0 failed, 0 ignored, 0 measured; 463 filtered**; harness runtime **9.78s**.
- Failing tests: **none**.

### Fresh preflight

- Workspace: `C:\Users\sfesg\Projects\25124`.
- Branch / HEAD: `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`.
- Expanded dirty / staged: **135 / 0**.
- All five required SHA-256 values matched the authorized checkpoint:

| File | SHA-256 |
|---|---|
| `src/blocks/mod.rs` | `BA32D6DB27EC85172A4F9739C2CF265EB546A9F76567CF99F8C7C6B0A04C63E8` |
| `src/terrain/voxel_mesh.rs` | `034C86532340984CB84060AABF58076A67AC983FF95946BB4930F86F6F55C829` |
| `data/voxel_block_catalogue.json` | `DF874A7858B912E53392C3DCAF9ED22EDF2D064D3DDA2DC4F87B5FE5E2B9DD7B` |
| `src/voxel/catalogue.rs` | `273FB5F95C9B13B56738545AC5CBC66531AB7509866013F7B77A03A7BE504564` |
| `docs/voxel-production-catalogue-v1.md` | `C7BCDE0C6EE5D982F55C24F01A197DB7D95CD6434FC7FBDEB43FCD764B632EEF` |

- Applicable instruction scan: no `AGENT.md` or `AGENTS.md` at the checkout ancestors or affected paths (`data`, `src`, `src\voxel`, `docs`).
- Cargo / rustc process counts: **0 / 0**, confirmed by PowerShell and the process inventory.
- Terminal sessions: only PID `11024`, `powershell.exe`, `Blocked: false`. Its read-only tail matched the documented RSCode safe-folder probe; PID 11024 was not interacted with.

### Immediate post-run snapshot (before either report edit)

- Branch / HEAD unchanged: `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`.
- Expanded dirty / staged: **135 / 0**.
- All five hashes were unchanged from the preflight table above, including the pre-report local document hash `C7BCDE0C6EE5D982F55C24F01A197DB7D95CD6434FC7FBDEB43FCD764B632EEF`.
- Cargo / rustc process counts: **0 / 0** by PowerShell and process inventory.
- Terminal sessions: only PID `11024`, `powershell.exe`, `Blocked: false`; runtime at snapshot **19014s**. The read-only tail was unchanged:
  ```text
  Launcher=C:\Users\sfesg\Desktop\Open Folder in RSCode (Safe).cmd
  TestFolder=C:\Users\sfesg\AppData\Local\Temp\RSCode-Folder-Open-Probe
  FolderExists=True
  Folder not found:
  "C:\Users\sfesg\AppData\Local\Temp\RSCode-Folder-Open-Probe"
  Press any key to continue . . .
  ```
- No project source/data changed during the test. Working-tree counts and all five checkpoint hashes remained unchanged. PID 11024 was not interacted with.

### Scope and disposition

P1-16 is consumed. No retry, extra Cargo command, application, renderer, GPU/PBR operation, catalogue promotion, or candidate status change occurred. This test pass validates the focused catalogue test selection on the exact local checkout only; it does not establish candidate render acceptance or authorize PBR/GPU work. Stop for orchestrator review.



### Complete captured Cargo process output

```text
   Compiling physics_sandbox v0.1.0 (C:\Users\sfesg\Projects\25124)
    Finished `ci` profile [unoptimized] target(s) in 1m 55s
     Running unittests src\bin\compile_terrain_textures.rs (target\ci\deps\compile_terrain_textures-d6249930e177a5b7.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s

     Running unittests src\main.rs (target\ci\deps\physics_sandbox-a0a03130f736806d.exe)

running 16 tests
test voxel::catalogue::tests::available_admission_rejects_missing_evidence_shapes_and_capability_mismatches ... ok
test voxel::catalogue::tests::available_mapping_registers_only_after_material_and_shape_validation ... ok
test voxel::catalogue::tests::checked_in_manifest_registers_only_validated_cube_mappings ... ok
test voxel::catalogue::tests::duplicate_canonical_ids_are_rejected_even_when_entries_differ_in_case ... ok
test voxel::catalogue::tests::dynamic_falling_block_candidates_cannot_be_promoted_without_runtime_lifecycle_support ... ok
test voxel::catalogue::tests::five_cube_texture_inputs_match_project_and_compiler_manifests ... ok
test voxel::catalogue::tests::granite_candidate_with_render_acceptance_rejects_collision_shape_mismatch ... ok
test voxel::catalogue::tests::granite_candidate_without_candidate_render_acceptance_cannot_be_promoted ... ok
test voxel::catalogue::tests::identity_inventory_unknown_ids_missing_ids_and_malformed_domains_fail_closed ... ok
test voxel::catalogue::tests::invalid_property_domains_defaults_and_model_conditions_are_rejected ... ok
test voxel::catalogue::tests::material_dependencies_are_checked_for_every_model_variant ... ok
test voxel::catalogue::tests::missing_materials_assets_and_shape_references_fail_closed ... ok
test voxel::catalogue::tests::pinned_target_inventory_matches_all_933_ids_and_complete_state_domains ... ok
test voxel::catalogue::tests::schema_version_target_and_provenance_are_strict ... ok
test voxel::catalogue::tests::stable_ordering_and_local_only_status_prevent_unverified_registration ... ok
test voxel::catalogue::tests::static_cube_candidates_remain_blocked_until_offscreen_render_acceptance_is_verified ... ok

test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 463 filtered out; finished in 9.78s
```

Remote process completion record: exit code **0**, runtime **126.88s**.
