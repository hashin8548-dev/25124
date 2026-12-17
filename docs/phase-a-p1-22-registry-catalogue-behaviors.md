# P1-22 — Canonical block registry, source catalogue and behavior semantics

Status: **source deliverable prepared for orchestrator review; runtime gates open**  
Date: 2026-12-14  
Owner: Agent 1 (P1-22)

## 1. Workspace baseline and preservation

Workspace: `C:\Users\sfesg\Projects\25124`  
Branch: `integration/natural-terrain-vegetation-wip`  
HEAD: `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`

The live re-entry snapshot was 148 dirty paths and 0 staged paths. The final observed inventory, after creating this handoff, was 150 dirty paths and 0 staged paths; the count includes the other concurrent workstreams and is not attributed wholesale to P1-22. No stage, commit, push, branch switch, reset, rebase, stash, clean, or destructive Git operation was performed. No source archives or user save files were edited.

P1-22 owns the catalogue data, block registry/capability code, catalogue loader, and voxel behavior module. The local `src/voxel/mod.rs` also contains P1-22 re-exports, but it is a shared interface path present in P1-25/Agent 4's reported changed-file set. This is an unresolved file-ownership overlap. No further edit to that file was made during reconciliation; the orchestrator must reconcile its final contents/hash with Agent 4 before integration.

## 2. Source catalogue reconciliation

The catalogue is schema version **4** with 995 unique identities:

| Source identity class | Count | Behavior disposition |
|---|---:|---|
| Minecraft 1.19.2 canonical blocks | 933 | 194 static; 739 dynamic and blocked |
| Big Globe 3.12.0 registered custom blocks | 61 | blocked pending complete state/default and class/callsite evidence |
| Incompatible source identity | 1 | unsupported |
| **Total** | **995** | **194 static, 800 blocked, 1 unsupported** |

The 933 canonical vanilla definitions span **21,448 state IDs**. The Big Globe records remain blocked: 45 observed variants are partial observations, not proof of the full registered property domains or default states. No behavior is marked implemented or unclassified.

The independent mapping-status partition remains unchanged:

- Available: 0
- Local-only: 0
- Unresolved: 991
- Incompatible: 3
- Unsupported: 1

No candidate was promoted. In particular, Granite remains unresolved and the first Granite + AIR gameplay slice remains unavailable pending its independent model/material/collision gate and further authorization.

## 3. Behavior schema and runtime API

The source capability surface in `BlockCapabilities` includes model/weighted variants, render class, face occlusion, independent collision and selection shapes, physical properties, immediate editor interactions, fluid metadata, waterloggable state, source light, support, source mining/drop semantics, behavior handler, and tick/persistence policy.

The per-identity `BlockBehaviorDefinition` keeps three fields together: disposition, typed handler, and explicit blockers. The catalogue loader builds a separate `BlockBehaviorRegistry` for all 995 entries; it does not conflate behavior availability with render/material/collision catalogue admission. The admitted `BlockStateRegistry` continues to receive only mappings whose complete available-admission checks pass.

The fail-closed wrapper now enforces:
- Static definitions use the static handler and have no blockers.
- Implemented definitions require a registerable handler and no blockers.
- Blocked definitions require a nested typed blocker and an outer dependency list exactly equal to the nested dependency set.
- Unsupported definitions use an explicit unsupported handler and no blocker list.
- Unclassified definitions cannot claim a handler or blockers.

A composite containing a blocked child is non-registerable. This permits the catalogue to retain a reusable handler candidate without making it executable as a production block behavior.

### Typed dynamic handler candidates

The pinned 1.19.2 behavior matrix identifies these source families, and the catalogue now preserves the corresponding typed proposal in a blocked composite:

| Source family | Identities with typed proposal |
|---|---:|
| Gravity/falling block | 23 |
| Axis-oriented placement | 44 |
| Leaf distance/decay | 9 |
| Living-surface spread/reversion | 2 |
| Crop growth | 6 |
| Support-attached light emitter | 8 |

The 92 corresponding catalogue entries remain **Blocked**. All other dynamic vanilla identities also remain explicitly blocked with source-class/family-derived dependencies. The Big Globe entries retain explicit unresolved blockers. No tick, RNG, landing, support, lighting, or owner semantics are silently inferred from a visual/material identifier.

The existing evaluator API consumes immutable behavior inputs and returns expected-state-guarded writes; it does not mutate chunks. Gravity proposes both cell writes for one owner transaction. The scheduler/owner must supply deterministic lifecycle order, RNG/moisture gates, support/soil samples, loaded-chunk state and current revision. These pure evaluators are not yet wired to a complete live source-equivalent scheduler, owner commit loop, or durable pending-tick path.

Source survival mining metadata remains separate from the editor's immediate break/place permission. Regression source now explicitly covers this distinction for Bedrock. Waterloggable capability also requires a canonical `waterlogged` state property.

## 4. Pinned target semantics and asset provenance

The catalogue retains structured target light/mining/drop semantics for all 933 vanilla entries. A read-only per-entry comparison against the pinned behavior matrix found no light-field mismatches. Within the catalogue's explicit `target_semantics` records, 43 entries have nonzero block-light emission and 410 have nonzero `block_light_filter`. This is the count of nonzero per-entry values, distinct from the matrix summary's broader filtering-behavior category.

The supplied private archive remains read-only and present at the previously recorded authorized path. Current size is 718,340,234 bytes and SHA-256 is:

`C1A720AF75B16C3140F20CF384BB71E767D0A1461A34AC5BE754BB6278B91119`

The separate texture inventory still has `complete: false`. It describes a limited allowlist (66 rows / 19 block names) and 55 installed texture-directory files; it is not a complete inventory of all block faces, state variants, aliases, animations, connected textures, or orphan assets. The existing audit identifies unresolved/missing model or texture dependencies. Missing materials are not aliased, and no render/material mapping is admitted by this work.

The current behavior capability data therefore does not establish that all 933 blocks are fully defined or playable. Collision/selection exactness, model graphs, material paths, render classes, and production light consumption remain separate admission/consumer requirements.

## 5. Files changed and read-back SHA-256

| Path | SHA-256 |
|---|---|
| `data/voxel_block_catalogue.json` | `9EFF4F7BEA2F28FEFCF15C9F921E772CEE06EB0148133CC37456430D2A7CD1A2` |
| `src/voxel/block.rs` | `B4894DD76BF7A53BEC201211DF572FB135D63C9ABFD35CE6590B497F2DD58762` |
| `src/voxel/catalogue.rs` | `D5FAA4D7E02758C53238F8122DB1CC17C39F6E32DC22C9EF822DE41CED6ACED2` |
| `src/voxel/behavior.rs` | `FC66F879FCF8D296A7B0542DF83507635EF201406D3FEF734D3E4A0795E1A0E3` |
| `docs/voxel-block-capability-contract-p1-22.md` | `E58FE7CD3CC53C5830C4FED7117701871EF4B7B2A860EAC4E2ACB476C8FC6AFD` |
| `src/voxel/mod.rs` (shared ownership overlap) | `414465635D9BE1B0D6C17D833BEB8C1AB63F4F459A506DED1467FD7F91B973BB` |

## 6. Regression source and verification boundary

Five new Rust test functions were added: three in `behavior.rs` (blocked composite registration, exact blocker-set agreement, and duplicate registration preservation) and two in `block.rs` (editor/mining separation and waterloggable-property enforcement). The catalogue's pinned-inventory test was expanded to assert the behavior denominator, six typed source-family mappings, representative blocked handlers, target semantic counts, and unchanged mapping-status counts.

**Read-only checks actually performed:** local JSON parsing and structural reconciliation of all 995 catalogue identities; unique-ID and disposition counts; exact outer/nested blocker dependency equality; family-to-handler coverage against the pinned 1.19.2 matrix; light/mining semantic field comparison; archive size/hash comparison; source-file hash read-back; branch/HEAD/staged/worktree inspection; process snapshot with zero Cargo/rustc processes.

**Not executed:** Rust tests, rustfmt, Cargo, rustc, compilation/build, benchmark, GPU/offscreen rendering, application launch, process control, live player interaction, save write, F5, or restart. These remain outside the current approval boundary. Authored tests have not passed until separately authorized and run.

## 7. Remaining blockers and integration dependencies

1. Reconcile the shared `src/voxel/mod.rs` re-export file with P1-25/Agent 4's ownership and exact final hash.
2. Complete the full source texture/model inventory and prove provenance for every candidate material/state/face/variant; do not promote while the inventory remains incomplete.
3. Complete exact collision/selection/model admission data independently from coarse source bounding-box classifications.
4. Connect typed behavior proposals to deterministic source-tick scheduling, support/soil queries, fixed-step work budgets, current owner revisions, ordered events and atomic multi-cell owner commits.
5. Wire block-light field propagation into the production render snapshot/lighting path; source emission values and a pure light-field implementation do not prove visible world illumination.
6. Complete versioned persistence for pending scheduled work where source semantics require it and prove chunk unload/reload behavior.
7. Keep catalogue admission at zero until each candidate's full state, asset, model, collision, selection, render and behavior requirements pass. Keep Phase A open; Phase B deferred.

**Handoff:** P1-22 source/schema/data work is prepared for orchestrator review. The shared `src/voxel/mod.rs` re-export file is the one identified ownership overlap: P1-22 re-exports were added there, while P1-25/Agent 4 also reports changes to the same file. No other agent's implementation files were edited. The orchestrator must reconcile the shared module export file and remaining system dependencies before treating the P1-22 contract as integrated.

## 8. P1-22 parallel continuation — schema-v4 Granite admission and behavior congruence (2026-12-14)

**Disposition: source/data correction prepared; admission remains closed.** This continuation audited the live checkout rather than relying on earlier schema-v1/v2 handoff statements. Changes are limited to the Agent 1-owned catalogue, loader, behavior test module, and P1-22 contract/report.

### Re-entry baseline and ownership

- Workspace: C:\Users\sfesg\Projects\25124
- Branch / HEAD: integration/natural-terrain-vegetation-wip / c4810699bdc4d1e3bbeee63f14a5e8e0484afe52
- Re-entry worktree: **150 dirty paths, 0 staged paths**. This inventory includes concurrent workstreams and pre-existing P1-22 WIP; it is not a P1-22-only change count.
- No stage, commit, push, branch switch, reset, rebase, stash, clean, or destructive Git operation was performed.
- No applicable project AGENT.md / AGENTS.md files were present at the checkout, src, src/voxel, data, or tests paths checked.
- src/voxel/mod.rs is shared/orchestrator-owned. It was not edited. src/terrain/**, Agent 2 renderer/material/mesh files, Agent 3 interaction files, Agent 4 owner/terrain files, and Agent 5 persistence files were not edited.

### Granite: live schema-v4 admission

The live data/voxel_block_catalogue.json parses as schema version **4**, with **995** unique identities. The current mapping-status partition is **0 available, 0 local-only, 991 unresolved, 3 incompatible, 1 unsupported**. Independent behavior dispositions are **194 static, 800 blocked, 1 unsupported**. There are no implemented or unclassified behavior dispositions.

minecraft:granite is currently **unresolved**, not available. Its live record has:
- Pinned Minecraft 1.19.2 identity and propertyless state: numeric/default state ID 2, range [2, 2], zero properties, decoded defaults.
- canonical_source=pinned_minecraft_1_19_2_block_index; canonical_identity_status=verified_against_pinned_prismarine_data_and_mojang_client_jar.
- One official blockstate model root and one source model application. The pinned client JAR (e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db) was read directly: assets/minecraft/blockstates/granite.json selects minecraft:block/granite; that model inherits minecraft:block/cube_all; cube_all maps down, up, north, east, south, and west to #all.
- Exact project material handle granite, with albedo/normal/specular maps at textures/block/granite.png, granite_n.png, and granite_s.png. All three source files exist and their sizes match the compiled manifest's source fingerprints. The compiled manifest is schema 1 / compiler 10 / 1024×1024 and lists four outputs; all four outputs exist under assets/textures/compiled/granite/: albedo.ktx2, normal_rg.ktx2, depth.ktx2, and metallic_roughness_rg.ktx2.
- Opaque full-cube model, physics_sandbox:full_cube collision, same_as_collision selection, and six full occlusion faces. The canonical evidence carries pinned-client getCollisionShape and getOutlineShape method references.
- Immediate editor capabilities say breakable/placeable; replaceability evidence is false. Source survival metadata is distinct: hardness 1.5, blast resistance 6, diggable, pickaxe tool IDs 737,742,747,752,757,762, and drop item numeric ID 2 (minecraft:granite). These source mining requirements/drop IDs do not mean the editor currently enforces tool harvest or executes vanilla drops.
- Static behavior disposition and no source lifecycle family.

The decisive remaining admission predicate is candidate-specific rendering. validate_available_admission requires exactly target_render_acceptance_status=offscreen_gpu_readback_verified; Granite currently records target_render_acceptance_status=unverified_offscreen_gpu_readback. Therefore the loader rejects Granite before it can enter BlockStateRegistry. Resolved blockstate/model ancestry, source maps, compiled products, cube descriptors, and CPU mesh fixtures do **not** substitute for an accepted offscreen GPU readback. No status was promoted.

Two additional evidence boundaries remain explicit:
- target_semantics.physical_properties_status says the pinned target registry/Prismarine record does not provide source-verified physical properties. Friction 0.6 and restitution 0 are current project defaults; density is unknown. They must not be described as Minecraft-verified physics.
- The Granite target_semantics.collision_selection_status string still says not_resolved_from_coarse_boundingBox_value, while the separate canonical-evidence fields carry exact full-cube collision/selection values and pinned method references. This is a metadata reconciliation item, not grounds to weaken the independent admission predicate. It was left unchanged pending a dedicated source-evidence comparison.

### Historical available discrepancy reconciled

The single historical Granite available entry appears in docs/voxel-production-catalogue-v1.md under the explicitly superseded “Historical source-pack audit v1” section. That nested table describes a **29-entry source-pack candidate subset** (1 available Granite, 25 unresolved, 2 incompatible, 1 unsupported), not the current 995-identity source catalogue. Its Granite decision was limited to the then-existing opaque full-cube target representation, material paths, and collision/selection descriptor; it explicitly did not claim complete Minecraft gameplay behavior.

The opening/current section of that same document records the later **schema-v2 / 995-identity** decision: zero available, with Granite unresolved pending candidate-specific production render acceptance. The live schema-v4 catalogue preserves that zero-available decision and the stricter loader gate. The discrepancy is therefore historical scope and predicate drift, not an unexplained live status change:
1. The old 29-entry v1 candidate slice is superseded and must not be read as current admission.
2. The expanded v2 catalogue withdrew Granite admission pending candidate-specific render acceptance.
3. The live v4 loader still requires a verified offscreen GPU readback; Granite's present evidence is explicitly unverified.

docs/voxel-production-catalogue-v1.md was inspected read-only and not edited because it is outside this continuation's P1-22-owned paths.

### Behavior registry/capability bypass found and closed

A live JSON comparison found two entries whose separate behavior surfaces disagreed: minecraft:sand and minecraft:red_sand.

Each CatalogueEntry.behavior_definition correctly retained Composite(Gravity, Blocked{falling-entity motion/landing/impact/drop/owner-scheduling dependency}), but definition.capabilities.behavior contained only registerable Gravity. Because BlockStateRegistry::register validates the capability handler directly while BlockBehaviorRegistry separately retains the per-identity disposition, the unwrapped capability descriptor could bypass the fail-closed composite when registered through that direct API.

Owned-file correction:
- In data/voxel_block_catalogue.json, both capability handlers now exactly match their per-identity blocked composite, including the same identity-specific blocker. Their mapping statuses remain unresolved; no handler is marked implemented and no registration is admitted.
- In src/voxel/catalogue.rs, load_block_catalogue now rejects any runtime definition whose capabilities.behavior is not exactly equal to behavior_definition.handler. This keeps the admitted capability surface and the full per-identity behavior registry congruent.
- The pinned-inventory regression now compares these two handler representations for every entry with a runtime definition.
- In src/voxel/catalogue.rs, loader_rejects_capability_behavior_drift_from_catalogue_descriptor constructs a deliberately divergent descriptor and asserts rejection.
- In src/voxel/behavior.rs, blocked_composite_capability_is_rejected_by_block_state_registry asserts that a Composite containing a typed handler plus a nested blocker is not directly registerable.

A fresh read-only parse after the data correction found **zero** capability/descriptor mismatches among all six entries with runtime definitions. The overall 995-entry mapping-status and behavior-disposition partitions remain unchanged.

### Verification boundary

Read-only checks performed:
- Parsed the complete schema-v4 catalogue and recomputed its identity/status/behavior counts.
- Compared capability handlers to per-identity behavior handlers across all runtime definitions.
- Read the pinned Minecraft client JAR's Granite blockstate and model JSON plus its cube_all parent.
- Checked source-map paths, dimensions/fingerprints in the Granite compiled manifest, and existence of all four compiled KTX2 outputs.
- Inspected the loader's admission predicates and current Granite evidence, and compared the historical v1 29-entry table against the later v2 and live v4 decisions.
- Rechecked the branch, HEAD, worktree/staged counts, and protected shared-module hash.

**Not executed:** Cargo, rustc, compilation, Rust tests, rustfmt, benchmarks, renderer/GPU/offscreen readback, application launch, gameplay, save writes, process control, restart, or F5. The new/expanded regression source is authored but **unverified until separately authorized test execution**. No candidate is accepted by this report.

### Remaining blockers and next steps

1. Obtain candidate-specific Granite offscreen GPU readback, record the exact source/runtime/render-product revisions and evidence, then re-evaluate the strict render gate. Do not infer acceptance from KTX2 presence or CPU mesh fixtures.
2. Reconcile the stale-looking Granite target_semantics.collision_selection_status metadata only with a dedicated pinned-client evidence check; preserve the existing exact canonical evidence and admission checks meanwhile.
3. Complete the full source texture/model/state/face/variant inventory; data/block_texture_source_inventory.json still has complete: false. The existing allowlist and compiled files are not a complete source-archive inventory.
4. Keep dynamic source handlers blocked until the scheduler, tick/RNG ordering, support/soil queries, current owner-revision checks, ordered events, atomic multi-cell owner commits, and versioned pending-tick persistence are integrated and verified.
5. Request a fresh explicit serialized verification slot before running the focused catalogue/behavior tests. No previous slot was treated as reusable.
6. Reconcile src/voxel/mod.rs only through the orchestrator/shared-interface owner. It was not changed here. Keep Phase A open and Phase B deferred.

### Final SHA-256 checkpoint

Hashes after the source/data changes and before this handoff's final append; src/voxel/block.rs is unchanged, and src/voxel/mod.rs is protected/shared and unchanged.

| Path | SHA-256 | Bytes |
|---|---|---:|
| data/voxel_block_catalogue.json | 5A14B3300B181C5B55DB5C6FFA54430B7F5DD43683F1D873FACF1E1BAAC0D0FB | 5053072 |
| src/voxel/catalogue.rs | A926970642D3B210E3C763578640BBCAB4F28285F08A34846E7420E7EF4E54BD | 128906 |
| src/voxel/behavior.rs | E2520C7B9978B75F4B9497BCA4C048EC0C4C1D71510EBFA34B32816B4F646DCE | 52496 |
| docs/voxel-block-capability-contract-p1-22.md | D4A89B3879290BF5F07CE66FBA5F329C7F4C13599FD38C4A7C338DC5F898CA6C | 10143 |
| src/voxel/block.rs (unchanged) | B4894DD76BF7A53BEC201211DF572FB135D63C9ABFD35CE6590B497F2DD58762 | 64203 |
| src/voxel/mod.rs (not edited) | 414465635D9BE1B0D6C17D833BEB8C1AB63F4F459A506DED1467FD7F91B973BB | 3123 |

The final SHA-256 of this continuation report is recorded in the orchestrator handoff response after its last write.

## 9. Sole-agent continuation — read-only source-pack inventory reconciliation (2026-12-15)

**Disposition: archive provenance and several candidate assets reverified; admission remains closed.**

The external archive was rechecked at the recorded private path. Its byte size remains 718,340,234 and its SHA-256 recomputes to the catalogue's pinned `SOURCE_ARCHIVE_SHA256`:

`C1A720AF75B16C3140F20CF384BB71E767D0A1461A34AC5BE754BB6278B91119`

The archive was opened read-only with ZIP metadata/stream reads; no entry was extracted or copied. The checked-in `target/voxel-catalogue-reference/miejojo-source-pack-audit.json` was compared against the actual archive fingerprint and selected entry hashes. The manifest assigns one primary disposition to every one of the 1,130 ZIP members, including 34 directory markers. Its all-member counts are 140 mapped, 52 reused, 905 `non_block_asset` (including the 34 directory markers), 31 unresolved/missing and 2 incompatible. Excluding the directory markers yields these file-payload counts:

| Primary disposition (file payloads only) | Count |
|---|---:|
| Mapped canonical block or dependency | 140 |
| Reused verified project asset | 52 |
| Non-block asset (905 all-member entries less 34 directory markers) | 871 |
| Unresolved or missing dependency | 31 |
| Incompatible with target version | 2 |
| **File payloads total** | **1,096** |

The read-only directory inventory confirms 541 file entries under `assets/textures/block/`, 207 source block models, 35 source item models, 27 source blockstates and 100 OptiFine/CTM paths. The pinned audit records 242 total model files, 79 models reachable from source blockstates, 96 resolved model-graph nodes, 69 referenced texture files, five animation sidecars, 43 byte-identical alias groups and three alternate-resolution groups. Twenty source blockstates are target-compatible, two are incompatible and five remain unresolved. The archive contains no `assets/minecraft/` namespace; its paths are under the pack's own `assets/` root. Source compatibility therefore continues to be checked against the pinned Minecraft 1.19.2 client rather than assumed from the pack's `v1.16` label or matching file names.

The broad archive-entry classification is complete, but the deeper source-to-runtime inventory remains incomplete. The checked-in `data/block_texture_source_inventory.json` correctly remains `complete: false`: it does not yet establish every target block's face/material/variant graph, all orphan semantics, connected-texture interpretation, animated render support or alternate-state coverage. The 100 CTM paths and five animation sidecars are evidence of source requirements, not proof of production consumers. No CTM, animated, cutout, double-sided cutout, translucent, emissive or fluid renderer was added here.

### Candidate-specific findings

The ZIP entries `assets/textures/block/granite.png`, `granite_n.png` and `granite_s.png` are byte-identical to `assets/textures/block/granite.png`, `granite_n.png` and `granite_s.png` in the project checkout. Their lengths and SHA-256 digests match exactly:

- `granite.png`: 1,863,980 bytes; `6A0BA26DCEB17AC0265774F4A6FB8F78647590C0A859BCB7DE4F954DB864DEB5`.
- `granite_n.png`: 522,624 bytes; `B14E75767A7EB8F003E42B3ABC2FCB89605C0D2E34A4115162B71CE19975DA58`.
- `granite_s.png`: 472,133 bytes; `5F1E7F4733C4468A27C4564A91EE67C34BDCEFF92ED4E0B0F9619F711BF3E3D4`.

The audit classifies these three files as `reused_verified_project_asset`; all are 1024×1024 RGB PNGs. This confirms source bytes for the existing Granite candidate materials only. The base `minecraft:granite` blockstate/model ancestry remains the official pinned Minecraft 1.19.2 `granite → cube_all` path, not a Granite model from the source pack. The archive's `granite_stairs.json` helper model is explicitly classified as non-block/orphan (not reachable from a supplied blockstate graph). The separate `polished_granite.png`, `polished_granite_n.png` and `polished_granite_s.png` files are likewise classified as orphan/unreferenced; they are not substituted for Granite. Granite remains `unresolved` because `target_render_acceptance_status=unverified_offscreen_gpu_readback`, while the loader requires `offscreen_gpu_readback_verified`. No status or material mapping was promoted.

The archive's `minecraft:granite_wall` blockstate is a distinct stateful `WallBlock` identity: six properties, nine multipart model applications, neighbor-connected geometry and fluid drain/fill/neighbor/placement lifecycle families. Its behavior remains `Blocked`, and its catalogue mapping remains `unresolved` because a complete supported production model/material/collision/selection mapping is not established. The presence of Granite Wall models is not evidence for the base Granite block's identity or renderer.

The audit metadata reports no `pack.mcmeta`, README, LICENSE, LICENCE or NOTICE entry. The user-confirmed original/unreleased-work authorization for internal 25124 integration remains the only use authorization recorded; redistribution remains prohibited/unapproved. The archive and derivatives remain private.

**No archive contents were extracted, copied, recompiled or redistributed.** No catalogue or block mapping status changed. No Cargo/Rust build/test, formatting, GPU/offscreen readback, application startup, save, physics or restart operation was executed in this continuation. All previous P1-22 source tests remain authored and unverified. Phase A remains open.

## 10. Sole-agent continuation — pinned item identity bridge (2026-12-15)

The block behaviour schema intentionally stores source harvest-tool and drop item numeric IDs as evidence, not as runtime handles. A separate data file, `data/voxel_item_catalogue.json`, now supplies a namespaced item crosswalk from the matching Minecraft 1.19.2 PrismarineJS/minecraft-data records.

Pinned source blob hashes:
- `data/pc/1.19.2/items.json`: `6a535ac8736674d0d132d5042dd0ab8408bb491a`.
- `data/pc/1.19.2/materials.json`: `409d30e4cdeafb0d995b8cc0b396ef0de62239b2`.

The generated manifest has 1,152 unique namespaced item IDs and 1,152 numeric reconciliation IDs, 121 exact-key mining-speed assignments across 31 item definitions, source stack/durability/repair/enchantment properties, and a source provenance record. The runtime loader pins the exact source blob hashes and target version. Numeric IDs are never inventory identities.

`src/voxel/item.rs` adds `VoxelItemRegistry`, a JSON wire adapter from namespaced strings to the shared `NamespacedId`, source ID lookup, exact material-speed lookup, and a resolved block mining contract. Every numeric harvest/drop key is checked against the item registry; only harvest entries marked true are returned as eligible tools. The adapter does not guess quantities or loot probabilities from item IDs.

The same module adds `ItemStack` and a separate 36-slot/9-slot-hotbar `VoxelInventory` resource with stack-size, damage, hotbar and registry validation; deterministic insert/remainder behavior; all-or-nothing removal; and selected durable-tool breakage. It remains separate from the legacy XZ mass inventory.

World-state format 9 now has an independent voxel inventory schema 1 field. Older saves without that field default to an empty item inventory; load validation checks stored item IDs/counts/durability against the pinned item manifest. The terrain runtime copies inventory from the active world-state resource on world change, and F5 snapshots it independently of legacy block inventory and XYZ edit overlays, after an item/inventory preflight.

Authored but unexecuted regression sources cover source blob fingerprint rejection, item source ID reconciliation, mining-speed tags, harvest boolean semantics, mining contract resolution, stack insertion/removal/durability, malformed inventory rejection, F5 inventory round-trip and legacy-save defaults. None has been compiled or run.

**This does not close the P1-24 mining gate.** The production interaction handler remains immediate editor-style break/place. Held mining progress, cancellation, tool-aware damage speed in the production loop, exact loot table quantity/probability/conditions, inventory-full drop entities, item-backed placement mapping and inventory HUD remain open. In particular, `drop_item_numeric_ids` alone is not treated as a complete loot-table description. Phase A remains unaccepted.

## 11. Sole-agent continuation — pinned block loot and survival-mining consumer (2026-12-15)

The prior item registry bridge is now paired with an audited block loot subset and a production-consumer draft. The official Minecraft 1.19.2 client JAR at `target/voxel-catalogue-reference/minecraft-1.19.2-client.jar` was read directly (no application launch or GPU operation). Its pinned SHA-256 is `E1AC65DE9B471B6916CC457FDCFF00C1BAFAC17027AA79100C4DF893B3D956DB` and its pinned download SHA-1 is `055b30d860ead928cba3849ba920c88b6950b654`.

`scripts/build_voxel_loot_catalogue.ps1` verifies both jar fingerprints, reads each `data/minecraft/loot_tables/blocks/*.json` archive member, validates conditions/functions/entry structure against the namespaced item catalogue and writes `data/voxel_loot_catalogue.json`. Every one of the 869 block loot table identities receives exactly one disposition: 745 `supported_subset` and 124 `blocked`. The supported subset admits only fixed single-roll item/alternatives roots, target block-state predicates, player-mining `survives_explosion` behavior, item-ID/Silk-Touch-only match-tool forms, and bounded fixed integer `set_count`/`limit_count` plus explosion-decay functions. Deterministic Silk Touch match-tool predicates are supported by the persisted item-enchantment list. Fortune bonus rolls, random/bonus rolls, unsupported match-tool tags/components/enchantments, NBT/container contents, contextual functions and other source constructs are blocked with reasons, not approximated.

The generated manifest's exact JSON byte hash is pinned in `src/voxel/loot.rs` using FNV-1a-64 to detect manifest drift; source authenticity is independently anchored to the official client SHA-256/SHA-1 and each table's source SHA-256. The runtime loader also validates table counts and every drop item name against the namespaced item registry. The runtime evaluator implements the supported subset only: granite and dirt resolve to their specified single item, stone without Silk Touch resolves to cobblestone, glass without Silk Touch produces no item, and a blocked table such as Fortune-dependent iron ore rejects survival mining.

The production terrain handler now uses the pinned item/loot registries for its held-button mining draft. Mining progress is keyed to world/revision/owner epoch/source chunk/chunk revision/block state/selected namespaced tool; it resets when target or tool changes, applies source hardness and exact material speed with the source harvest penalty, and caps frame deltas. It requires the block mapping status to be Available plus canonical runtime breakability and validated source mining semantics. A supported loot result is checked against the source block drop-ID whitelist. Selected durable-tool damage and drops are staged in a copied inventory first; insufficient inventory capacity, unknown items, blocked loot or stale owner state reject the break. The copied inventory is published only after the canonical owner+overlay break commits.

**Critical current boundary:** catalogue admission still remains 0 Available / 0 Local-only / 991 Unresolved / 3 Incompatible / 1 Unsupported. Therefore all production survival mining remains fail-closed until a candidate completes source/model/material/collision/renderer admission. No catalogue status, source behavior classification, item mapping or unsupported loot table was promoted by this work. The loot evaluator does not yet support item enchantment storage/evaluation (Silk Touch/Fortune), stochastic rolls, NBT/container content, contextual loot entity state, world-item overflow entities or a complete item-backed placement lifecycle.

Regression sources were added for loot manifest drift, exact simple drops, stone alternatives, Silk-Touch-only glass, blocked/unknown loot, mining progress/hardness/tool/harvest multipliers, target/tool identity reset, hitch bounds, unbreakable/invalid input and cancellation. The acceptance Gherkin and VOXEL-040/041 matrix rows list these contracts. None has been compiled or executed.


## 12. Sole-agent continuation — Granite shape-evidence scope audit (2026-12-16)

A dedicated read-only comparison was made between the schema-v4 Granite entry, the generated target behavior matrix, the pinned Prismarine block record, the compiled class audit and Yarn 1.19.2 mappings.

- The generated `target_semantics.collision_selection_status=not_resolved_from_coarse_boundingBox_value` is intentionally scoped to the Prismarine record's coarse `boundingBox: "block"` classification. The generator writes that disposition directly; it does not claim that Mojang's class hierarchy is unknown.
- The pinned class/mapping evidence resolves `cjt` to `net.minecraft.block.Block`, `cvn` to `net.minecraft.block.AbstractBlock`, and confirms that Granite inherits the base methods. The audited `AbstractBlock.getOutlineShape` bytecode invokes `VoxelShapes.fullCube()`; its Yarn mapping is `getOutlineShape`.
- The audited `AbstractBlock.getCollisionShape` method checks the `collidable` field and, when enabled, delegates to a BlockState method; otherwise it returns an empty shape. This inspection did not independently resolve that delegated BlockState result for Granite or prove the default setting value.
- Therefore the coarse Prismarine disposition is not a contradictory duplicate of the richer `canonical_evidence` fields. It remains unchanged until the state-level collision/default-settings path is fully verified. Do not convert the partial method trace into a claim that the entire collision derivation has now been independently audited.
- No catalogue mapping, behavior disposition, runtime definition, or admission predicate changed. Granite remains `unresolved`; `target_render_acceptance_status` remains `unverified_offscreen_gpu_readback`, and the production loader still requires `offscreen_gpu_readback_verified`.

No Cargo/rustc build, test, formatting, GPU/offscreen operation, application launch, gameplay, save, physics or restart command was run. This note records source evidence only; Phase A remains open.


## 13. Sole-agent continuation — Granite collision/default resolution (2026-12-16)

The previous section's open question about Granite's default collision setting and delegated state shape is now resolved from the pinned Minecraft 1.19.2 client JAR. This remains source evidence only; the production render-admission gate is unchanged.

- `AbstractBlock.Settings.<init>(Material, Function)` sets the mapped `collidable` field to true. The mapped `Settings.noCollision()` method explicitly sets `collidable=false` (and `opaque=false`).
- In the pinned `Blocks` static initializer, the Granite registration interval calls `Settings.of(...)`, applies `requiresTool()` and hardness/resistance settings, constructs a plain `Block`, then registers it. There is no `noCollision()` call between Granite's registry identifier and the following registry-field store. Granite therefore retains the constructor default `collidable=true`.
- Pinned `AbstractBlock.getCollisionShape` bytecode checks that collidable flag. When true, it calls the state-level `getOutlineShape(BlockView, BlockPos)`; when false, it returns `VoxelShapes.empty()`.
- Pinned `AbstractBlock.getOutlineShape` bytecode returns `VoxelShapes.fullCube()`. Yarn 1.19.2+build.28 maps the state-level methods to `AbstractBlockState.getCollisionShape` and `getOutlineShape`, respectively; the mapped `Settings.noCollision()` API is the explicit collision opt-out.
- Consequently Granite's target collision shape is `full_cube`, and its outline/selection shape is `full_cube` through the inherited default. This agrees with the already-present `canonical_evidence` fields `target_collision_shape=full_cube`, `target_outline_shape=full_cube`, and `target_selection_shape=same_as_collision`. No contradictory catalogue field needs rewriting.
- `target_semantics.collision_selection_status=not_resolved_from_coarse_boundingBox_value` remains unchanged because it records the narrower limitation of Prismarine's coarse `boundingBox` field; it is not the Mojang-derived runtime shape conclusion.
- Catalogue admission remains closed: Granite's candidate render acceptance is still `unverified_offscreen_gpu_readback`, while the runtime loader requires `offscreen_gpu_readback_verified`. Its status remains `unresolved`; this source audit does not admit a candidate or close Phase A.

Evidence path: pinned client JAR SHA-256 `e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db`; class records `cvn` (AbstractBlock), `cvn$c` (AbstractBlock.Settings), `cvn$a` (AbstractBlockState), `cjt` (Block), plus the pinned Yarn build. Independent mapping reference: Yarn 1.19.2+build.28 `AbstractBlockState.getCollisionShape/getOutlineShape` and `AbstractBlock.Settings.noCollision`.

No Cargo/rustc build, test, format, GPU/offscreen operation, application launch, gameplay, physics, save, restore, restart, staging or commit was run. Phase A remains open.


## 14. Sole-agent continuation — preserve Granite coarse/canonical evidence separation (2026-12-16)

Added a focused source regression in `src/voxel/catalogue.rs`, inside `granite_candidate_without_candidate_render_acceptance_cannot_be_promoted`. It asserts both:
- `canonical_evidence.target_collision_shape=full_cube`, matching the pinned Mojang class/shape path; and
- `target_semantics.collision_selection_status=not_resolved_from_coarse_boundingBox_value`, retaining the narrow Prismarine provenance limitation.

The regression prevents future readers or edits from conflating the two evidence scopes. It does not alter the catalogue, runtime shape definition, candidate status, or render admission. The regression is authored but not compiled or executed.



## 15. Sole-agent continuation — bind render admission to candidate identity (2026-12-16)

A second read-only pass traced the schema-v4 render-acceptance fields through the actual producer/consumer paths. It found that `validate_available_admission` required the success token `target_render_acceptance_status=offscreen_gpu_readback_verified` and a non-empty `target_render_acceptance_source`, but did not require either field to identify the `CatalogueEntry.block_id`. A verified status copied from another candidate could therefore satisfy the status check on the wrong entry. The source string is only checked for non-emptiness.

### Focused source correction

`src/voxel/catalogue.rs` now requires the unique evidence field `target_render_acceptance_candidate_id` to equal the exact canonical `block_id` currently being admitted. Missing, mismatched, or duplicate candidate-ID tokens fail closed through the same unique-key `evidence_field` parser added in the previous continuation.

The positive in-memory loader fixture now carries `target_render_acceptance_candidate_id=minecraft:granite`. Added `candidate_render_acceptance_must_match_entry_identity` to assert rejection for both a mismatched candidate ID (`minecraft:dirt`) and a missing candidate ID. The earlier duplicate-key regression remains in place for contradictory render-status values. These are authored source regressions only; none was compiled or executed.

### Producer and evidence boundary

- `scripts/build_voxel_block_source_ledger.mjs` produces source/model inventory facts such as model application counts and model identities. It is not a GPU acceptance producer.
- `src/terrain/voxel_mesh.rs::tests::candidate_production_pbr_materials_render_offscreen_with_compiled_textures` loads four project PBR materials, constructs the official Granite model graph for Granite, uses test-only cube controls for Dirt/Coarse Dirt/Bedrock, captures two offscreen views in memory, checks prepared materials/bind groups/pipelines, and evaluates per-candidate pixel crops. It does not persist a candidate-bound readback receipt or write catalogue evidence.
- The checked-in Granite record remains `unresolved` with `target_render_acceptance_status=unverified_offscreen_gpu_readback`. The real catalogue was not changed and no candidate was promoted.

The identity token is a narrow guard, not a complete evidence artifact. The loader still does not cryptographically bind a readback to the current candidate model dependency closure, the exact project compiled-material manifest, renderer/test configuration, GPU adapter, or readback bytes. A non-empty `target_render_acceptance_source` is not proof that its referenced artifact exists or matches those inputs. A later authorized evidence producer should emit a structured, candidate-bound receipt containing at least the canonical block ID, target model/state dependency fingerprint, project material-manifest fingerprint, renderer/test contract identity, readback artifact digest and dimensions/views; the consumer must compare those inputs with the current entry before accepting the receipt. The offscreen renderer itself must still be executed and the actual readback observed.

No catalogue status, schema version, loader threshold, model/material descriptor, or renderer behavior was changed. No Cargo/rustc build, test, formatting, GPU/offscreen readback, application startup, gameplay, physics, save, restore, restart, staging, or commit was run. Phase A remains open.

## 16. Sole-agent continuation - candidate GPU readback receipt contract (2026-12-16)

A deeper inspection of `src/terrain/voxel_mesh.rs` establishes the exact boundary of the existing offscreen test and the missing producer contract.

### What the current test actually exercises

`candidate_production_pbr_materials_render_offscreen_with_compiled_textures` constructs a headless Bevy app from the production runtime configuration. It checks the four configured PBR material definitions and their loaded 1024×1024 KTX2 maps, including formats, mip counts, material handles, parallax settings, pipeline readiness and GPU bind groups. It then calls the production voxel region mesher and material-key resolver, and renders two `Rgba8UnormSrgb` render targets with `COPY_SRC` usage. The two views are oblique and grazing, with MSAA disabled and the test's explicit tonemapping settings. The readback callback retains two raw `Vec<u8>` buffers in process memory; the test checks each candidate crop for pixel coverage and colour variation.

Only Granite in this four-material scene uses the pinned official Minecraft 1.19.2 Granite blockstate/model graph. Dirt, Coarse Dirt and Bedrock are explicitly documented test-only full-cube controls. They exercise their production PBR material handles and the production mesher, but do not establish official per-block model parity and cannot receive a catalogue render-acceptance receipt from this scene.

The current test emits no durable readback files or receipt. Its captures are discarded after assertions. It also does not persist GPU adapter/backend identity or a fingerprint binding the tested model/material inputs to the current catalogue entry. It is therefore a valuable render regression test, but not yet an admission-evidence producer.

### Required receipt and consumer contract

A future receipt must be structured data, separate from the semicolon-delimited `canonical_evidence` string. Its minimum fields are:

- Schema version, canonical candidate block ID, and the exact canonical state keys covered. A default-state-only run cannot claim coverage of unrendered property combinations.
- A fingerprint of the exact catalogue entry inputs used: canonical state domain, runtime model descriptor and ordered model variants.
- A fingerprint of the resolved model dependency closure, including the pinned blockstate/model resource hashes and resolved parent chain.
- A fingerprint of the project material manifest and every compiled texture output consumed by the tested material. Source PNG identity alone is insufficient to identify the compiled GPU inputs.
- Renderer contract identity: exact test identifier/source revision, Bevy version, render-target dimensions and pixel format, view definitions, MSAA/tonemapping settings, and the thresholds actually asserted.
- GPU adapter/backend/device information from the render device used for the capture.
- One persisted raw readback artifact per required view, with candidate crop coordinates, image dimensions, format, byte length, and a cryptographic digest whose algorithm is explicitly named in the receipt. The receipt records per-view coverage and unique-colour measurements with their thresholds.
- A result/disposition that is produced only after the complete test exits successfully and all readbacks and pipeline diagnostics have been observed.

The producer should write its initial artifacts under an ignored `target/voxel-render-acceptance/<candidate-id>/` directory. A separate explicit promotion step may copy a reviewed, validated receipt and its readback artifacts into a stable project data location; merely running a unit test must not mutate the checked-in catalogue or mark a block `available`.

The admission consumer must resolve receipt paths beneath an explicitly supplied project/evidence root, reject absolute paths and traversal, verify every artifact exists and matches its recorded digest using the algorithm named in the receipt, and compare all candidate/model/material/renderer inputs against the current entry and current assets. Missing, stale, malformed, duplicate, mismatched or unverifiable receipts must fail closed. The current success token and non-empty source string remain descriptive metadata only; neither can substitute for receipt validation.

Do not implement a homemade non-cryptographic hash as an acceptance digest. Use the maintained BLAKE3-256 implementation already present in the locked dependency graph, with the algorithm identifier stored alongside every digest. Do not label BLAKE3 output as SHA-256 or treat the existing test-only 64-bit compiler fingerprint as cryptographic.

### Implementation order and current disposition

1. Extend the existing offscreen test into a receipt producer only after its readback/pipeline assertions succeed; persist Granite's two raw views and exact input metadata. Do not issue receipts for the three cube controls.
2. Add a small schema/validator that checks receipt structure, safe paths, content hashes, and exact current candidate dependencies. Keep receipt verification separate from catalogue generation so a test cannot silently promote production data.
3. Add the runtime admission comparison for verified receipts and regressions for missing, stale, wrong-candidate, wrong-model, wrong-manifest, corrupt-readback and duplicate-artifact cases.
4. Generate and inspect an actual Granite receipt in an authorized GPU test run. Only then may an explicit catalogue update be considered. Expand the renderer fixture and state coverage independently before accepting other candidates.

This section specifies the next implementation boundary from inspected source; it is not a generated receipt or a claim of GPU acceptance. The checked-in catalogue remains unchanged, Granite remains unresolved, and Phase A remains open. No test, build, formatting, GPU readback, application launch or gameplay operation was performed in this continuation.

## 17. Sole-agent continuation - Granite receipt producer source (2026-12-16)

Added `src/voxel/render_acceptance.rs` as a typed schema for candidate-bound receipts, renderer/test metadata, GPU adapter details, prepared-pipeline diagnostics, input fingerprints and per-view readback artifacts. It uses explicit `blake3-256` digests. The crate was already present in `Cargo.lock` at 1.8.7; it is now declared as a direct dependency so the project can use the maintained implementation without introducing a new package version or relying on an undeclared transitive crate. The module includes source regressions for the standard empty-input digest vector and deterministic ordered-map fingerprints; they remain uncompiled and unrun.

The existing `candidate_production_pbr_materials_render_offscreen_with_compiled_textures` test now contains a producer step after the current material, bind-group, pipeline and per-candidate pixel assertions. On a successful execution it is designed to:
- Persist the two full RGBA readbacks under ignored `target/voxel-render-acceptance/minecraft_granite/` paths.
- Record only the Granite candidate crops in the receipt; Dirt, Coarse Dirt and Bedrock remain non-admission controls.
- Fingerprint the Granite catalogue descriptor without mutable admission-status prose, the pinned vanilla Granite blockstate/model resource hashes and parent chain, the Granite material configuration, the compiled manifest and each compiled output, and the explicit renderer contract.
- Record the actual `RenderAdapterInfo` exposed by Bevy 0.20.1, material/pipeline readiness counters, crop coordinates, image dimensions/format, per-view coverage and colour metrics, and BLAKE3-256 readback digests.
- Write `receipt.json` only after the test's current assertions have succeeded and the artifact files have been written/read back by length.

This is producer source, not a produced receipt. A standalone consumer API is now authored: `load_verified_render_acceptance_receipt` loads a project-relative receipt and calls `verify_render_acceptance_receipt` against caller-supplied current candidate/state/fingerprint inputs. The verifier rejects unsafe/absolute/traversing/symlinked artifact paths, unsupported algorithms, duplicate/missing views, invalid renderer/pipeline metadata, stale fingerprints, mismatched byte lengths, incorrect BLAKE3 digests, and crop metrics that do not recompute from the persisted RGBA pixels. It is not yet wired into `validate_available_admission`, and no runtime promotion path consumes it. Its source regression tests are authored but uncompiled/unrun. No loader threshold or production catalogue entry was changed; Granite remains unresolved and no block was promoted.

No test, build, formatting, GPU/offscreen readback, application start, gameplay, save, physics, restart, Git stage, or commit was run in this continuation. Phase A remains open.

## 18. Sole-agent continuation — derive receipt expectations from live project inputs (2026-12-16)

The Granite receipt producer and explicit consumer now share one deterministic expectation builder in `src/voxel/render_acceptance.rs`.

- `granite_render_acceptance_expectation(project_root, assets_root, catalogue_source)` first requires the supplied catalogue bytes to match the actual safe-resolved `data/voxel_block_catalogue.json`, then fingerprints the current Granite candidate descriptor, schema-v4/Minecraft 1.19.2 target identity and pinned source-pack identity, the project Granite material definition, the compiled Granite manifest and every listed output, and the actual `src/terrain/voxel_mesh.rs` test source. It rejects missing/duplicate Granite entries, unsupported Granite property domains, source-pack overrides, a non-Granite material handle, mismatched pinned target hashes, missing files, symlinks and unsafe/aliased compiled output names.
- The candidate fingerprint intentionally excludes mutable status/reason/admission prose. The current fixture only covers the property-free `minecraft:granite` state; this does not claim coverage for any other block or state family.
- The producer in `candidate_production_pbr_materials_render_offscreen_with_compiled_textures` now consumes that expectation instead of independently reconstructing the fingerprint fields. It checks that the measured Granite crops match the declared oblique/grazing view crops before receipt creation.
- `verify_granite_render_acceptance_receipt` and `load_current_granite_render_acceptance_receipt` derive expected inputs internally from the live checkout, then validate persisted readback hashes, RGBA dimensions, candidate crops, recomputed coverage/colour metrics, adapter and pipeline diagnostics. The previous generic lower-level API remains available for explicit callers that already hold independently computed expectations.
- Source regressions now cover current material/test-source fingerprint derivation, stale material rejection, property-domain and duplicate-candidate rejection, unsafe compiled output rejection, and successful/tampered-input paths through a fixture receipt with persisted RGBA captures. These tests are authored only; they have not been compiled or executed.

The explicit consumer is still not connected to `validate_available_admission`. The raw receipt/readbacks are emitted to ignored `target/`; making production catalogue loading depend on that directory would break packaged/runtime installations. The stable-proof design is implemented as source in Section 19, but no proof record, schema migration, catalogue change or promotion is made until a real GPU receipt exists and has been inspected.

No test, build, formatting, GPU/offscreen readback, application start, gameplay, save, physics, restart, Git stage, or commit was run in this continuation. No receipt was generated. Granite remains unresolved; Phase A remains open.


## 19. Sole-agent continuation — stable reviewed evidence record boundary (2026-12-16)

Added a compact stable evidence-record schema and capture-to-record builder in `src/voxel/render_acceptance.rs`, exported through `src/voxel/mod.rs`.

- `build_current_granite_render_acceptance_evidence_record` reads a project-relative capture receipt, verifies it against current on-disk catalogue/material/compiled-output/renderer inputs, checks each persisted RGBA readback and its recomputed crop measurements, then returns a compact summary. The summary retains the exact capture-receipt BLAKE3 digest, candidate/state/fingerprint/renderer identity, GPU adapter and pipeline diagnostics, and each required view's crop, RGBA metadata, readback digest and measured metrics. It omits the raw pixel bytes and temporary `target/` paths.
- The record is schema version 1 and starts as `pending_review`. `verify_current_granite_render_acceptance_evidence_record` and `load_current_granite_render_acceptance_evidence_record` reject that status; admission-grade loading requires the explicit `reviewed_for_admission` state and rechecks the record against current candidate/model/material/manifest/compiled-output/renderer-source fingerprints. This keeps a successful capture distinct from a human-reviewed promotion.
- A stable reviewed record can be loaded without the original raw readback files being present in the game installation. Its per-view digest and metrics remain forensic anchors, but this verifier does not recompute pixels from absent artifacts and the record is not digitally signed. The review marker is an explicit repository-governed approval state, not cryptographic reviewer identity.
- The fixture regression was expanded to model the full lifecycle: create a capture receipt with readbacks; build a pending-review record; prove the loader rejects it; mark a fixture record reviewed; load it after deleting temporary raw captures; and reject it when the live material definition changes. This source test remains uncompiled and unrun.

The stable record is not yet referenced by `CatalogueEntry` or `validate_available_admission`; no stable record file is created in the actual project, no catalogue schema/data is changed, and Granite remains unresolved. The remaining integration must define a durable evidence index/path and loader contract (including fail-closed behavior for missing records) without hard-coding a Granite-only predicate into the generic catalogue admission path. That integration follows a real, authorized GPU receipt and independent image review; no promotion is implied by the new schema.

No test, build, formatting, GPU/offscreen readback, application startup, gameplay, physics, save, restore, restart or Git publication/state operation was performed. No receipt or reviewed proof record was generated. Phase A remains open; Phase B remains deferred.


## 20. Sole-agent continuation — indexed reviewed evidence required for generic admission (2026-12-16)

Added a versioned candidate evidence index and connected it to the generic `Available` admission path.

- `VoxelRenderAcceptanceEvidenceIndex` / `VoxelRenderAcceptanceEvidenceIndexEntry` define schema version 1 at `data/voxel_render_acceptance/index.json`. Each canonical candidate maps to one stable evidence-record path and BLAKE3-256 digest. The index rejects unsupported schema versions, non-canonical candidate IDs, duplicate candidate IDs, case-insensitive duplicate paths, non-normal/traversing paths, wrong record-directory roots, and malformed digests.
- `validate_available_admission` now requires the candidate's unique `target_render_acceptance_evidence_blake3_256` pointer and `target_model_dependency_closure_blake3_256` fingerprint. It resolves the index, requires the index digest to match the candidate-pinned digest, hashes the exact record bytes, and only then loads the typed record. Missing or mismatched evidence fails closed; an `offscreen_gpu_readback_verified` text marker alone is no longer sufficient.
- Stable evidence record schema version 2 adds state coverage to each view. The generic verifier requires `reviewed_for_admission`, exact candidate identity and descriptor fingerprint, the catalogue-pinned model dependency fingerprint, the complete canonical state domain as unique allowed-value combinations, and the same full state-key set on each accepted view. It also revalidates the current material definition, compiled manifest and all compiled outputs, renderer test-source hash and named test function, renderer-contract fingerprint, adapter/backend identity, ready pipeline diagnostics, and one valid readback summary per renderer view. The existing safe resolver rejects path traversal, non-normal components, symlinks and paths outside the supplied project/assets roots.
- A fixture regression models an indexed reviewed record, verifies the successful fixture lookup, rejects a pending-review record, and rejects the record after the live fixture material changes. The test uses synthetic metadata and digests only; it does not represent a GPU capture or an independently reviewed image.

The generic consumer compares the model-dependency-closure fingerprint with the exact digest pinned in the catalogue evidence. It does not yet reconstruct every non-Granite source blockstate/model dependency graph from original archives at runtime; each block family still needs a source-backed expectation builder and an independently reviewed actual render receipt. The stable record and review status are not digitally signed, so repository change control remains the approval boundary; BLAKE3 establishes content identity, not reviewer identity or authenticity.

No `data/voxel_render_acceptance/index.json` or stable record was created in the actual project. `data/voxel_block_catalogue.json` and all candidate statuses remain unchanged; Granite remains unresolved and no candidate is promoted. The Rust tests are authored but were not compiled or run. No format/build/Cargo/rustc, GPU/offscreen capture, application, gameplay, physics, save/restart, or Git publication/state operation was performed. Phase A remains open and Phase B remains deferred.


## 21. Source follow-up — explicit project, data, and asset roots (2026-12-16)

A source audit found that the generic indexed-evidence consumer inferred the project root using `assets_root.parent()` and resolved the index/record from that root. This only works when `--assets` points to the default sibling `assets/`, and it does not respect a separately configured `--data` directory.

The loader context now carries three independent roots:
- `project_root`: the resolved project root, used for renderer-source provenance.
- `data_root`: the active `RuntimeConfig.paths.data_dir`, used for `blocks.json`, the evidence index, and stable evidence records.
- `assets_root`: the active `RuntimeConfig.paths.assets_dir`, used for compiled material manifests and outputs.

The evidence-index constant is now relative to the configured data root (`voxel_render_acceptance/index.json`); index record paths must begin with `voxel_render_acceptance/` and are resolved beneath that same root. No root is inferred from another. The runtime constructs the context from the three `ProjectPaths` fields; all 16 catalogue test context literals were updated.

The synthetic record-loader regression now places both the data root and compiled-asset root outside the project root and copies identical fixture inputs into those override locations. It exercises the explicit-root contract while retaining the renderer-source lookup under the real fixture project root. The catalogue loader regression that formerly expected an `Available` fixture to register without a durable evidence pointer now expects the required candidate-pinned digest to fail closed. Synthetic evidence remains limited to verifier mechanics and is not a real render capture or catalogue approval.

No tests/builds/formatting/Cargo/rustc/GPU/offscreen capture/app/runtime/gameplay/physics/save/restart operations were performed. The new and modified regression sources remain uncompiled and unexecuted. The actual catalogue is unchanged at 0 Available; Granite remains unresolved and Phase B remains deferred.


## 22. Follow-up — gravity evaluator requires bounded spatial context (2026-12-16)

The gravity proposal evaluator now fails closed when the scheduler supplies incomplete or inconsistent movement context. A scheduled gravity tick with a present, loaded, replaceable destination requires an explicit `fall_distance` sample; missing distance is an error, a distance above `maximum_fall_distance` produces no writes, and the exact maximum remains admissible. The destination must be the directly adjacent cell at the same X/Z and Y−1; non-adjacent samples and a source Y coordinate with no representable cell below are rejected.

Regression sources in `src/voxel/behavior.rs` now cover the measured-distance requirement, the maximum-distance boundary, and non-adjacent destination rejection. The existing loaded/replaceable movement regression supplies an explicit zero-distance sample. These are authored source tests only; they were not compiled or run. No behavior scheduler was added, no behavior was promoted to implemented, and no catalogue or runtime admission state changed. Phase A remains open; Phase B remains deferred.


## 23. Sole-agent continuation — bounded behavior scheduler core (2026-12-16)

Added `src/voxel/behavior_scheduler.rs` and exported its scheduler/event API from `src/voxel/mod.rs`.

- `BlockBehaviorScheduler` is a Bevy resource backed by a `BTreeMap<(due_tick, sequence), event>`. Equal-tick events therefore retain deterministic enqueue order. Every event pins the canonical expected block state and absolute position.
- The queue is bounded at 65,536 pending events; each due-batch read is bounded to 1,024 events. Due-batch reads are non-destructive. Scheduled delays must be positive and use checked tick arithmetic.
- Only `NeighborUpdate`, `ScheduledTick`, and externally selected `RandomTick` events are accepted. Placement remains immediate; fluid and block-entity events fail closed.
- Batch acknowledgement validates every event, its exact stored contents, due status, uniqueness, and stable order before removing any entry. A malformed or partially stale batch leaves the queue unchanged.
- `commit_evaluated_batch` validates the pending batch and proposal trigger set, then delegates the complete write-set to `VoxelWorldOwner::commit_behavior_writes`. An owner/ledger failure leaves all scheduled events pending; success acknowledges the full batch. Empty proposal batches can be acknowledged without publishing an empty owner revision.
- Five source regressions cover due ordering/budgeting, non-destructive reads, checked delay, rejected triggers, and all-or-none acknowledgement.

This is the scheduler core and transaction seam only. No production Bevy system currently creates neighbor/scheduled/random events, captures immutable owner/light/support inputs, evaluates due events, or calls this API. Random candidate selection is deliberately external and does not claim Minecraft 1.19.2 random-tick parity. Pending-event save/restore and behavior persistence payloads are not connected. The catalogue remains 0 Available / 0 Local-only / 991 Unresolved / 3 Incompatible / 1 Unsupported; no behavior was promoted. Tests remain authored but uncompiled/unrun. Phase A remains open; Phase B deferred.


## 24. Follow-up — owner-scoped scheduler queues (2026-12-16)

The first scheduler revision had one global due-batch API even though `TerrainVoxelOwnerRuntime` stores a separate `VoxelWorldOwner` per 8×8 source-chunk region. A caller could therefore combine due events from separate owners, while `commit_behavior_writes` can publish only one owner epoch at a time.

- Added `BlockBehaviorOwnerScope`, keyed by canonical world ID and aligned source-chunk region origin. Origins are validated using `SOURCE_CHUNKS_PER_TERRAIN_REGION` and Euclidean division, including negative coordinates.
- Every scheduled event now carries its owner scope. Due-batch reads, owner pending counts, next-due lookup, and no-op acknowledgement are scope-filtered.
- `commit_evaluated_batch` rejects world mismatches and reads the owner epoch to verify world ID, region origin, world revision, and owner-epoch sequence against the requested snapshot before attempting publication. The owner transaction still revalidates under its publication lock, so a race after this preflight remains fail-closed.
- Added source regressions for independent owner/world due batches, aligned/invalid scope origins, and cross-owner acknowledgement rejection. Existing scheduler tests were adapted to explicit scopes.

This closes the queue's owner-isolation contract only. The terrain runtime still does not produce or process behavior ticks, sample canonical neighbor/light inputs, implement source-compatible random selection, or persist pending ticks. These regressions remain uncompiled and unrun. Catalogue admission is unchanged; Phase A remains open and Phase B deferred.


The scope's identity fields are private; callers must use the validating constructor and read-only accessors. This prevents public struct construction from bypassing world-ID normalization and region-origin alignment.


## 25. Follow-up — atomic schedule ingestion and trigger contract (2026-12-16)

The owner-scoped queue now exposes an atomic multi-request insertion surface so a future owner-history consumer can derive neighbor and delayed-tick requests for several regions, validate the entire set, and only then advance its event cursors.

- Added `BlockBehaviorScheduleRequest` and `BlockBehaviorScheduler::schedule_batch`. All trigger kinds, canonical state keys, queue capacity, and the complete sequence range are checked before the pending map or sequence counter changes. `schedule_at` now delegates to the same batch path.
- Added `cancel_owner_scope` so pending work can be discarded for one unloaded/replaced owner or after owner-history eviction without touching other regions. Sequence numbers remain monotonic and are not recycled.
- Added `BlockBehaviorHandler::supports_trigger` as the central lifecycle-to-queue contract: gravity uses scheduled ticks; spreadable surface and crop handlers use random ticks; leaf distance and plant support use neighbor updates; static/placement-only and blocked/unclassified/unsupported handlers do not accept queued triggers. Composite handlers report the union of their member triggers, but callers must still check that the enclosing behavior definition is fully registerable.
- Added three authored scheduler regressions for atomic multi-owner ingestion (including failed-batch non-mutation), owner-scoped cancellation, and handler trigger mapping.

This is still scheduler infrastructure, not a live Bevy event producer or tick processor. Catalogue inspection found 800 `blocked`, 194 `static`, and 1 `unsupported` behavior definitions, with zero `implemented` definitions. Dynamic behavior execution therefore remains gated; do not schedule blocked handlers or infer readiness from an evaluator variant alone. Owner edit event ingestion, canonical neighborhood/light sampling, source-compatible random candidate generation, tick evaluation, and pending-tick persistence remain open. All newly added Rust tests are authored only and remain uncompiled/unrun. Catalogue admission remains unchanged; Phase A remains open and Phase B deferred.

## 26. Follow-up — bounded owner-event cursor ingestion (2026-12-16)

Added `BlockBehaviorOwnerEventCursor` to `src/voxel/behavior_scheduler.rs` and exported it from `src/voxel/mod.rs`.

- Each cursor is keyed by canonical world/region owner scope and consumes one immutable `VoxelWorldEpoch` history snapshot. It validates exact contiguous owner-event coverage through the snapshot's latest owner epoch sequence, including event/world identity.
- A caller-supplied derivation callback receives the complete event slice and current simulation tick. It may derive scheduled work for multiple neighboring owner regions; every request is checked against its absolute block position's aligned owner-region origin and the same world identity.
- Requests are inserted through one `schedule_batch`. The source cursor advances only after the entire queue insertion succeeds. History eviction, a sequence gap, derivation failure, wrong target scope, or invalid trigger leaves the cursor and queue unchanged.
- Added explicit owner-scope reset for history eviction/owner replacement. It cancels that scope's pending work and positions its cursor at the supplied epoch before the caller rebuilds derived work from the canonical snapshot. Owner unload can forget the cursor and cancel that scope without affecting other regions.
- Four source regressions cover contiguous history validation, multi-region insertion, derivation/enqueue failure atomicity, and target-scope/history-gap rejection.

This closes only the event-history-to-queue transaction boundary. The derivation callback is not implemented against canonical neighborhood/light snapshots; no loaded-neighbor policy, registerable-definition admission, source-compatible random selection, fixed-tick consumer, or pending-tick persistence was introduced. The catalogue still has zero implemented dynamic definitions. The scheduler remains dormant infrastructure; Rust tests remain authored but uncompiled/unrun. Phase A remains open and Phase B deferred.

## 27. Follow-up — loaded-snapshot neighbor invalidation derivation (2026-12-16)

Added the pure `derive_neighbor_update_requests` function and `BlockBehaviorNeighborhoodSample` result enum in `src/voxel/behavior_scheduler.rs`, exported from `src/voxel/mod.rs`.

- The builder validates event world identity, each edited cell's absolute-position/source-chunk identity, and the edited cell's source owner region before deriving any candidates.
- It collects the six orthogonal neighbor positions using checked coordinate arithmetic, deduplicates them in deterministic position order, and caps one derivation at 65,536 candidate positions.
- The caller supplies a resolver over immutable loaded canonical owner snapshots. A loaded sparse/absent section must be returned as canonical air; an out-of-dimension position is explicitly distinct; an in-dimension unavailable/unloaded position aborts the entire derivation instead of being skipped or interpreted as air.
- Each loaded neighbor is canonicalized and admitted only through `BlockBehaviorRegistry::registerable_definition` with a handler that supports `NeighborUpdate`. The derived request pins the sampled expected state, current simulation tick, and target owner region computed from the absolute block position. Boundary neighbors can therefore be routed to a different owner in the same world.
- Added five source regressions for cross-region routing and deduplication, unavailable-snapshot failure, out-of-dimension and trigger filtering, malformed/foreign edit rejection, and cursor retry after a failed neighborhood derivation.

This is a pure derivation seam, not a production snapshot resolver or live Bevy system. The caller still must provide a coherent immutable set of loaded owner epochs for every sampled region; the callback boundary does not prove cross-owner snapshot revision coherence. No canonical light/support/fall-distance builder, delayed-tick policy seeding, random-tick parity, fixed-tick processing, or pending-tick persistence was added. Current catalogue admission still has zero implemented dynamic definitions. Tests remain authored but uncompiled/unrun; Phase A remains open and Phase B deferred.


## 28. Follow-up — typed cardinal-owner neighborhood snapshots (2026-12-16)

Added `BlockBehaviorNeighborhoodSnapshotSet` and `derive_neighbor_update_requests_from_snapshots` in `src/voxel/behavior_scheduler.rs`, exported from `src/voxel/mod.rs`.

- The set retains the exact source `Arc<VoxelWorldEpoch>` plus only supplied cardinal owner epochs. It rejects duplicate, diagonal, non-adjacent, wrong-world, wrong-world-revision, incompatible-dimension, or mismatched registry-fingerprint snapshots.
- Derivation verifies that the event source epoch is the exact source allocation held by the set. A replacement publication with the same numeric world revision cannot be substituted underneath an earlier event history read.
- Sampling distinguishes out-of-dimension positions from unavailable owner data. Missing owners and explicitly unloaded/missing source chunks return `Unavailable`; loaded sparse cells/sections return registry-canonical air; loaded stored states are canonicalized through the owning epoch's block registry.
- Added five source regressions for loaded/air/exterior sampling, metadata and cardinal-boundary rejection, absent/unloaded owner handling, snapshot-backed cross-owner derivation, and stale source-epoch rejection.

This is a typed immutable snapshot adapter, not a live integration with `TerrainVoxelOwnerRuntime.by_region` or a global cross-owner publication lock. It validates the same world-revision/dimension/registry compatibility already required by terrain boundary snapshots and pins the exact source epoch; a future live producer must still collect/retry owner snapshots under a world-level consistency boundary if it needs proof that no owner changed during collection. No light/support/fall-distance sampling, delayed/random tick seeding, fixed-tick evaluation, or pending-tick persistence was added. There are 25 authored scheduler tests; none were compiled or run. Dynamic catalogue behavior definitions remain absent, Phase A remains open, and Phase B remains deferred.
