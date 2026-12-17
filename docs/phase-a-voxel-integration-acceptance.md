


# Phase A — Cross-system integration and performance acceptance (P1-27)

**Owner:** Agent 6  
**Status:** draft; acceptance tests, scenarios, matrix and benchmark artifacts authored. Sole-agent continuation has since wired the P1-23 builder identity chain, owner cursor catch-up, owner-unload/read-store availability and spawn/movement readiness into production source. No tests, builds, benchmarks, GPU operations, application sessions or save writes executed.  
**Scope:** Phase A canonical 1 m editable voxel world only. Phase B generation algorithms and liquid-solver expansion are excluded.

## 1. Decision summary

This assignment establishes a requirements-to-test matrix and the first source-level harness for existing public voxel contracts. It is not evidence that Phase A passes. The real integrated gate remains conjunctive: registry admission, official model/state rendering, collision/selection, player interaction, atomic owner-plus-session-overlay edits, coherent render/collider products, chunk and region propagation, same-process streaming, successful F5 persistence, genuine process restart and existing-save preservation must all agree on the same absolute XYZ states.

The smallest intended gameplay proof remains one admitted Granite state plus AIR. Granite remains unresolved (P1-22 reports 0 Available catalogue entries), so no production gameplay candidate is admitted. P1-22 reports schema-v4 capability/behavior data and typed proposal evaluators; P1-23's official Granite CPU model-graph/production-builder fixture is now integrated into the production terrain build path; P1-24 reports the ambiguous partial-selection-corner correction; P1-25 reports atomic owner-plus-ledger edits and now has additional owner cursor catch-up, unload/read-store, spawn and movement gates from the sole-agent continuation; P1-26 reports format-9/schema-1 persistence source. These remain uncompiled, unexecuted and runtime-unaccepted. The P1-23 full product identity chain is now wired into all three builders and rebuilt installation, but compilation, exact fan-out counters, GPU readback and runtime acceptance remain open.

The local test target is a source-included public-contract harness, not a full application black-box test. Cargo describes a binary-only package with src/main.rs and no src/lib.rs or [lib] target. The voxel module is public from the binary root; terrain and persistence are private application modules. The new Rust integration file imports src/voxel/mod.rs and src/persistence/state.rs directly and uses their public APIs. It does not change production visibility or introduce a second world abstraction. It cannot invoke private Bevy terrain scheduling, private F5 system wiring, installed mesh/collider ECS entities or foreground input. Those remain named blocked/manual cases pending stable P1-22–P1-26 seams or a later orchestrator-approved integration-test surface.

## 2. Exact local baseline and preservation

| Item | Observed at Agent 6 intake |
|---|---|
| Workspace | C:\Users\sfesg\Projects\25124 |
| Branch | integration/natural-terrain-vegetation-wip |
| HEAD | c4810699bdc4d1e3bbeee63f14a5e8e0484afe52 |
| Continuation recheck | Same branch and HEAD; origin reports two commits ahead; exact status-path count not frozen in this read-only recheck |
| git status --porcelain=v1 -uall at intake | 135 entries |
| Tracked modified | 64 |
| Tracked deleted | 5 |
| Untracked | 66 |
| Staged | 0 |
| Historical Agent 6 authoring snapshot | 147 entries: 69 tracked-dirty, 78 untracked, 0 staged; subsequent P1-25/P1-22 handoffs reported 149/150, so counts are not interchangeable |
| Agent 6-owned paths in latest status | 8 untracked files under tests/, benches/ and docs/; all other entries remain outside Agent 6 ownership |
| Root AGENT.md / AGENTS.md | Neither exists at checkout root |
| Nested AGENT.md under inspected tests, benches, docs, src | No matches found |
| Existing tests/ | Six fixture JSON files only; no Rust test source |
| Existing benches/ | Absent at intake |
| Cargo targets | Binary-only src/main.rs; no [lib], [[test]] or [[bench]] declarations |

The 135 intake worktree entries were treated as user-owned. No tracked or untracked baseline file was overwritten. Agent 6 authored exactly eight new untracked files under tests/, benches/ and docs/. The 147-entry figure above is a historical P1-27 snapshot; later P1-25 and P1-22 handoffs reported 149 and 150 respectively. This continuation independently rechecked the branch and HEAD (same branch/HEAD, two commits behind origin) but did not freeze a new aggregate path count, so those snapshots must not be treated as a current count. No production file, another agent's test file, existing fixture, user save, source archive, shared task record or outputs index is in this assignment's ownership.

The checkout has no nested AGENT.md instructions in the inspected test, benchmark, documentation and source trees. This is recorded as a read result for this baseline, not a promise that newly created or future folders cannot acquire instructions.

## 3. Authored artifacts

| Path | Purpose | Status |
|---|---|---|
| tests/phase_a_voxel_integration.rs | Source-included public-contract tests for canonical 3D occupancy, vertical bounds, signed coordinate ownership, chunk/region edges, DDA, atomic owner-plus-session-overlay break/place commits and owner events, in-memory overlay replay, current-format absolute-XYZ save round-trip and format-7 legacy-field preservation | Authored; not compiled or run |
| tests/phase_a_voxel_acceptance.feature | Black-box integrated scenarios including deterministic failure injection, installed-product coherence, streaming, persistence, migration and manual GPU/gameplay/save/restart acceptance | Authored specification; no Gherkin runner configured |
| tests/phase_a_voxel_acceptance_matrix.json | Machine-readable requirements-to-test mapping with expected assertions, failure modes, owners, dependencies and status | Authored; not schema-validated |
| benches/phase_a_voxel_performance.rs | Source-level microbenchmarks for region materialization, a registered chunk-write loop and overlay snapshot/replay | Authored; not compiled or run |
| benches/phase_a_voxel_performance_budgets.json | Structural ceilings, measurement requirements and deliberately unset timing budgets | Authored; not schema-validated |
| benches/phase_a_voxel_performance_result.template.json | Capture template for revision, hardware, timings, memory, throughput, scheduler and product counters | Authored; not populated |
| benches/phase_a_voxel_performance.py | Result-only checker. Missing evidence or unapproved thresholds fail closed; it does not execute workloads | Authored; not run |
| docs/phase-a-voxel-integration-acceptance.md | This report and the prioritized future verification runbook | Authored; read-back required |

The Rust integration test uses existing public voxel types/functions and the public WorldStateFile state API. Its persistence cases use unique paths under the operating system temporary directory when later executed; no user world path is included. No existing fixture has been changed.

The feature file is a requirements specification, not an executable test suite today. No Gherkin dependency or runner was present at baseline. The JSON matrix is the authoritative requirements index and is intentionally explicit about status rather than treating authored test names as passing evidence.

## 4. Requirements-to-test coverage

The complete matrix is in tests/phase_a_voxel_acceptance_matrix.json. It currently contains 28 functional/semantic requirements and 5 performance requirements (33 total). The Gherkin file expands those into player-visible, failure-injection and manual acceptance scenarios. Coverage summary:

| Gate | Required evidence | Test / scenario | Status |
|---|---|---|---|
| VOXEL-001 canonical XYZ/3D occupancy | Absolute namespaced state at distinct XYZ; implicit AIR | phase_a_voxel_state_is_canonical_absolute_xyz_and_true_3d_occupancy | Authored source; not executed |
| VOXEL-002 negative coordinates | Euclidean chunk, local-cell and section ownership | phase_a_voxel_negative_chunk_and_section_coordinates_use_euclidean_ownership | Authored source; not executed |
| VOXEL-003 dimension bounds | Lower inclusive, upper exclusive | canonical occupancy/bounds test | Authored source; not executed |
| VOXEL-004 X=15/16 | Two source chunks with one owning region | phase_a_voxel_16m_chunk_edge_15_16_is_two_owned_neighbors_in_one_region | Authored source; not executed |
| VOXEL-005 X=127/128 | Unique region ownership and read-only halo | phase_a_voxel_128m_region_edge_127_128_has_single_chunk_ownership | Authored synthetic ownership fixture; not live cross-region streaming |
| VOXEL-006 negative region replay | Negative region origin and absolute XYZ edit replay | phase_a_voxel_negative_region_owns_minus_one_and_replays_negative_xyz | Authored source; not executed |
| VOXEL-007 world-scoped overlay | Explicit AIR and placed-state overlay remain world-scoped | phase_a_voxel_overlay_replay_preserves_explicit_air_and_world_scope | Authored source; not executed |
| VOXEL-008 DDA/selection | Exact hit and unambiguous registered face | phase_a_voxel_dda_returns_exact_cell_and_registered_selection_face; P1-24 ambiguous-partial-corner fixture | Partial source coverage, not executed; Agent 6 fixture is full-cube only |
| VOXEL-009 break/stale hit | Owner+ledger break, AIR, stale-hit rejection | phase_a_voxel_owner_break_commits_with_session_overlay_and_event | Authored direct owner-API source; not executed |
| VOXEL-010 placement | Exact face-adjacent placement | phase_a_voxel_owner_places_and_records_the_exact_adjacent_face_cell | Authored direct owner-API source; not executed; placement guard accepts every proposed destination |
| VOXEL-011 owner+overlay success | Canonical owner state, overlay cursor and event agree | VOXEL-009/010 direct owner API fixtures | Authored source; not executed; not a Bevy input test |
| VOXEL-026 owner+overlay failure | Ledger failure cannot publish staged owner epoch | ledger_revision_failure_leaves_the_live_owner_unmodified | Partial source only: ledger cursor overflow seam; no general injected ledger failure |
| VOXEL-027 production interaction | Actual Bevy input handler uses atomic owner+ledger API | PhaseA-ProductionInteraction-AtomicEdit | Source-wired per P1-25 report; private Bevy system requires foreground manual acceptance |
| VOXEL-012 ordered events | Monotonic cursors and recoverable history overrun | P1-25 owner/event/read-store cursor fixtures | Partial source only; concurrent race and consumer resync fixture remains |
| VOXEL-013 stale worker | Captured owner/overlay/cardinal snapshot revalidated before install | P1-25 generation snapshot/completion/recheck source; PhaseA-StaleWorker-Rejection | Partial source implementation, not executed; full P1-23 identity-through-builders/install not reconciled |
| VOXEL-014 stale installed pair | Desired vs installed product IDs, stale state and gating | P1-25 Current/Degraded registry, stale collider removal and target gate | Partial source implementation, not executed; P1-23 identity must be proven identical at builder and install |
| VOXEL-015 product failures | Mesh, material, full/partial collider failures remain coherent | rebuild_failures_have_bounded_attempts_and_terminal_status | Partial source only: bounded retries/terminal state reported; separate failpoint coverage incomplete |
| VOXEL-016 cardinal invalidation | Target plus only affected cardinal neighbors | product_invalidation_crosses_region_and_negative_coordinate_boundaries | Partial source only; runtime fan-out counters unavailable |
| VOXEL-017 same-process stream reload | In-memory overlay replay before regenerated products install | PhaseA-Streaming-UnloadReload | Source-wired per P1-25 report; private Bevy streaming needs same-process manual acceptance |
| VOXEL-018 F5 save | Active-world overlay saves only after successful F5 | PhaseA-F5-ActiveWorld-Only | P1-26 source path exists; private F5 handler needs manual acceptance on disposable copy |
| VOXEL-019 restart/restore | New process restores last successful F5 snapshot | PhaseA-ProcessRestart-Restore | Manual acceptance; private startup/world-selection path |
| VOXEL-020 format-7 migration | Legacy records preserved; no inferred 3D edits | phase_a_voxel_format7_migration_preserves_legacy_world_records | Authored source; not executed |
| VOXEL-021 format-9/schema-1 round-trip | Absolute XYZ and explicit AIR survive serialization | phase_a_voxel_current_format_round_trip_persists_absolute_xyz_and_air | Authored source; not executed |
| VOXEL-022 recovery files | Corrupt primary, staged previous and backup recovery | P1-26 state.rs recovery fixtures listed in matrix | Authored source; not executed; direct state module only |
| VOXEL-023 existing save preservation | Legacy body/parcel/inventory/excavation/mass/material/provenance preserved | PhaseA-ExistingSave-Preservation on copied fixture | Manual comparison on disposable copy; original untouched |
| VOXEL-024 official Granite GPU | Official model/state graph through production renderer/readback | PhaseA-OfficialGranite-ModelReadback | Manual GPU gate after actual Granite admission and separate approval |
| VOXEL-025 foreground gameplay | Target, break/place, collision, stream, F5 and restart | PhaseA-Foreground-EditableWorld | Manual foreground/gameplay acceptance |
| VOXEL-028 behavior proposal lifecycle | Registered evaluator proposals committed only by owner | P1-22 evaluator + P1-25 commit_behavior_writes | Partial source only; no scheduler; 800 behaviors blocked / 0 implemented |
| PERF-001 product cardinality | 64 owned chunks; at most 64 render and collider groups | Agent 6 public-substrate microbench + PhaseA-ProductCardinality | Partial microbench source; not production mesh/collider group measurement |
| PERF-002 edit fan-out | Target plus at most four cardinal product groups | PhaseA-CardinalInvalidation-Fanout | Partial source invalidation; no measured fan-out counters |
| PERF-003 per-block ECS | Exactly zero block-owned ECS entities | PhaseA-EntityCardinality | Blocked on runtime entity-count observer |
| PERF-004 scheduler bound | Worker, queue and retry counts within configured limits | PhaseA-RebuildScheduler-Budget | Partial retry bound in source; worker/queue counters unavailable |
| PERF-005 performance baseline | p50/p95, memory, throughput and approved budgets | Microbench source + result-only checker | Baseline pending; timing budgets remain null |
### Negative and failure matrix

The feature scenarios explicitly require coverage for non-canonical/unregistered states; out-of-range Y; DDA axis/edge/corner ties; ambiguous hit faces; unloaded data; non-replaceable destinations; player overlap; stale owner hits; owner-to-overlay failure; event-order races; stale generation snapshots; stale worker completions; stale installed products; mesh/material/collider failures; bounded retry exhaustion; load/unload order; format-7 migration; malformed/duplicate edit records; corrupt primary with valid recovery; world-switch overlay isolation; original save invariance; and zero per-block ECS entities.

The existing source tests inspected during intake already contain focused cases for several individual subsystems. They are evidence that code fixtures exist, not that those tests were run or that the integrated user path passes. Agent 6 does not edit another agent's unit tests.

## 5. P1-22 through P1-26 integration reconciliation

The current ACER source reports and handoffs were read back for this continuation. The matrix distinguishes source-level delivery from compilation, execution and production acceptance. A handoff is evidence of what an owner reports in source; it does not promote the macro or close a runtime gate.

| Workstream | Current source/report evidence | P1-27 consequence and remaining acceptance |
|---|---|---|
| P1-22 catalogue and behavior | `docs/phase-a-p1-22-registry-catalogue-behaviors.md` reports schema v4, 995 identities, 21,448 vanilla state IDs, 194 Static / 800 Blocked / 1 Unsupported / 0 Implemented behaviors, and mapping status 0 Available / 0 Local-only / 991 Unresolved / 3 Incompatible / 1 Unsupported. `BlockBehaviorWrite` evaluators and typed handlers exist; Granite remains unresolved and texture inventory incomplete. | No candidate is production-admitted. Do not assume capability metadata or a CPU test fixture is a usable hotbar block. P1-27 can test source contracts only; official Granite GPU and gameplay remain gated on admission. No complete scheduled behavior worker or production light-field consumer is reported. |
| P1-23 rendering/collision | `docs/phase-a-voxel-render-products.md` reports an official 1.19.2 Granite model-graph fixture that resolves the official selector/parents and drives target CPU mesh/material-key and independent collision builders. `src/terrain/voxel_state_cache.rs` defines strict `VoxelProductOwnerRevision`, stable geometry-owner provenance, target/cardinal revision and content fingerprints, and install-revalidation predicates. | Sole-agent continuation now wires the same captured owner revision through initial and async render/full-collider/partial-collider builds, rejects mismatched identity maps, stores returned per-source identities with installed render/collider products, and re-derives the target key from a fresh owner/halo snapshot immediately before rebuilt installation. The strict whole-region content fingerprint validates each immutable build snapshot; installed product keys remain local so unrelated chunk edits do not force all 64 products to rebuild. This remains uncompiled/unrun source. Exact scheduler fan-out counters and product failure injection remain open. GPU readback remains manual/approval-gated. |
| P1-24 interaction | The interaction source report records shape-aware DDA and removal of an arbitrary fallback face for ambiguous partial-selection corners; it adds `ambiguous_partial_selection_corner_has_no_placement_face`. Camera target, input, hotbar, highlight and live capsule guard reside in Agent-4-owned `src/terrain/mod.rs`. | Agent 6's DDA fixture uses a full-cube selection, not a registered partial shape. The Agent 6 placement guard always returns true. The separate P1-24 regression is authored but not run. VOXEL-027 and foreground capsule/input feedback still require manual acceptance. |
| P1-25 owner and terrain | `docs/phase-a-p1-25-world-ownership-edit-consistency.md` reports production `handle_voxel_interaction_input` calling `break_target_with_ledger` / `place_target_with_ledger`; commit result carries owner/chunk/event/ledger revisions; ledger and read-store cursors are versioned. The sole-agent continuation additionally synchronizes lagging loaded owners to the latest per-world ledger cursor, replays bounded cardinal overlays, removes owner-unloaded render/collider/read-store/halo state, and gates spawn, interaction and movement on current products. | This supersedes the original P1-27 draft's stale claim that production input uses test-only wrappers then separately records the ledger. Source is uncompiled/unexecuted. Individual mesh/material/full/partial collider failpoints, scheduler worker/queue/fan-out counters and owner race stress remain open; private Bevy streaming and physics require manual acceptance. |
| P1-26 persistence and replay | `docs/phase-a-p1-26-streaming-persistence-implementation.md` reports world-state format 9 and voxel overlay schema 1, format-7/8 compatibility, canonical XYZ/AIR serialization, atomic writer/recovery fixtures, active-world F5 handler `save_world_on_f5`, and startup/world selection restore. P1-25 subsequently reports the production generation dispatcher consuming `generate_chunk_with_edit_snapshot` and checking overlay/owner/cardinal cursors. | State serialization/migration/recovery source is path-included through `src/persistence/state.rs`; tests remain unrun. Private `src/persistence/mod.rs` F5 and `src/main.rs` / `src/ui.rs` restore paths are not imported by Agent 6. True F5 success/failure, same-process private Bevy unload/reload and genuine process restart require manual acceptance on disposable copies. Only successful F5 crosses from in-memory overlay to disk durability. |

No Agent 6 adapter or duplicate production abstraction was added. The statements above describe the later sole-agent continuation and supersede the original Agent 6-only ownership snapshot.
## 6. Performance acceptance

The budget file deliberately separates structural invariants from hardware-dependent timing.

Structural ceilings authored:
- Exactly 64 owned source chunks in one 128 m region; cardinal halo contains at most 32 source-chunk entries and is not an owner.
- At most 64 distinct owned source-chunk render product groups and 64 collider product groups per resident region. Measure per-source-chunk groups, not raw Bevy mesh assets or collider primitives.
- A single internal cell edit schedules no more than the target plus four cardinal-dependent product groups. Only genuinely affected neighbors should be included.
- Per-block ECS entity count is exactly zero.
- Obsolete worker completions installed is exactly zero.
- Previously installed pairs whose revision differs from the current owner/build identity are never reported as current.
- Active workers, pending queue depth and retries per failed product do not exceed the actual configured concurrency, capacity and retry limits exposed by the implementation.

Hardware metrics required:
- Region generation p50/p95.
- Mesh build and collider build p50/p95 independently.
- Product install and rebuild-queue wait p50/p95.
- Resident region, voxel section, mesh, collider and peak rebuild-queue bytes.
- Regions generated/sec and chunk product groups rebuilt/sec.
- CPU/GPU model, memory size, OS build, GPU driver/API, rustc, exact revision, worktree state, Cargo profile, warmup/sample count and cache state.

No defensible absolute millisecond or memory threshold exists in the captured baseline. Do not convert structural ceilings into guessed latency budgets. A representative measured run must establish a reproducible baseline before the orchestrator approves absolute timing limits or a maximum regression factor. The Python result checker rejects missing metrics and remains blocked while approved timing values are null.

The current microbench target intentionally measures only stable public substrate paths: construction of a 64-owned-chunk region, a 16-write source-chunk loop and overlay snapshot/replay. It does not claim to measure the production terrain mesher, collider builder, render/physics installation, streaming latency, GPU rendering or resident memory. Those measurements depend on P1-23/25 instrumentation and a later separately approved run.

## 7. Prioritized verification runbook (not executed)

1. **Static/test-target verification:** after P1-22–P1-26 interfaces stabilize, compile the source-included test and bench targets. Review test ownership boundaries and exact revision; preserve unrelated worktree entries.
2. **Voxel contract regression:** run Agent 6 source-contract tests with the P1-22–P1-25 unit tests for state identity, bounds, negative coordinates, DDA shapes/faces, owner transaction rollback, event order and stale target rejection.
3. **Chunk/region propagation:** mutate all four source-chunk faces; test X=15/16 and X=127/128; inspect current installed target/cardinal product identities; assert no diagonal duplicate ownership.
4. **Failure injection:** inject overlay write failure, stale generation completion, stale worker completion, mesh failure, material-preflight failure, collider failure and retry exhaustion. Verify both stale-worker rejection and stale-previously-installed-pair handling separately.
5. **Streaming:** in one process unload/reload target and neighbor regions in both orders. Verify explicit AIR/placed edits replay before first rebuilt product and remain isolated by world ID.
6. **Persistence/migration:** on isolated copies, run format-7 to current migration; current format state write/load; malformed/duplicate edit rejection; failed atomic save; corrupt primary with validated .prev/.bak; compare legacy bodies/fragments/destruction/provenance/parcel/inventory/excavation/mass/material records.
7. **Official model GPU gate:** only after Granite admission, exercise the actual official model/state selector graph through production preparation/readback. Record source revision, resource hashes and image predicates; do not substitute test-only cube geometry.
8. **Foreground player acceptance:** after an approved integrated build, run a real player target/break/place loop, selection outline, overlap rejection, render/collider coherence and recovery, X=15/16; unload/reload in-process; successful F5; close process; launch a new process and verify exact XYZ edits.
9. **Performance:** run the source-level microbench and instrumented engine benchmarks on a fixed, identified device. Capture JSON using benches/phase_a_voxel_performance_result.template.json, run the result-only checker, and review p50/p95, bytes, queue, workers, product fan-out, retry counts and entity cardinality against approved budgets.
10. **Final evidence freeze:** rerun focused checks after the last integration change, tie every result to exact HEAD and source hashes, inventory changed files, then let the orchestrator reconcile all Phase A gate evidence. No single source test or report closes Phase A.

Suggested commands for a later separately approved validation window:
- cargo test --offline --profile ci --test phase_a_voxel_integration -- --test-threads=1
- cargo bench --offline --profile ci --bench phase_a_voxel_performance -- --nocapture
- python benches/phase_a_voxel_performance.py <captured-result.json>
- cargo test --offline --profile ci -- --test-threads=1 only after serialized integration and sufficient workstation memory headroom

## 8. Verification results, manual acceptance and blockers

**Agent 6 execution record for this continuation:** directory/file inspection, read-only Git branch/HEAD/status inspection, source/report reads, and writes to the three Agent-6-owned acceptance artifacts only. No tests, Cargo/rustc/compiler/build, benchmarks, Python checker, GPU/offscreen operation, application launch, save write or restart was executed. The matrix execution summary remains all zeros.

**Authored but unexecuted:** 12 Rust integration test functions in `tests/phase_a_voxel_integration.rs`; 26 simple Gherkin scenarios plus one four-example outline (27 scenario clauses); 33 unique matrix requirements; three public-substrate microbenchmarks; one result-only checker. The Gherkin file is a specification; no runner is configured. No check is marked passed.

**Harness boundary:** Cargo's project is binary-only. The Agent 6 integration file includes `../src/voxel/mod.rs` and `../src/persistence/state.rs` by path. It calls the actual voxel source-module APIs and public `WorldStateFile` state methods in a separate integration-test crate, but it does not import or instantiate the application crate, `src/main.rs`, `src/terrain/mod.rs`, `src/persistence/mod.rs` or `src/ui.rs`. Therefore it cannot prove production Bevy system scheduling, camera/input/hotbar/highlight, real capsule overlap, actual generation dispatch/unload/reload, ECS product installation, physics collider activation, private F5 save dispatch, active-world selection or startup restore. Source-module inclusion is not production-system integration.

**Manual acceptance required for private paths (all unexecuted; use disposable copies only):**

| Requirement | Private path outside harness | Required manual check |
|---|---|---|
| VOXEL-017 same-process stream unload/reload | `src/terrain/mod.rs` Bevy streaming/dispatch/install schedule | In one running process, edit a cell to explicit AIR and place another state; unload/reload target and cardinal-neighbor regions in both orders; verify overlay replay occurs before first mesh/collider build at identical absolute XYZ. |
| VOXEL-018 successful/failed F5 | `src/persistence/mod.rs::save_world_on_f5` | On a disposable copied world path, verify only the active world's overlay is serialized; force/observe a save failure and confirm it is not reported durable; confirm successful F5 produces format-9/schema-1 state. |
| VOXEL-019 restart/restore | `src/main.rs`, `src/ui.rs`, persistence startup/world-selection path | After successful F5, close and relaunch a new process with the same copied world ID/path; verify placed and AIR edits restore before first region product build. Unsaved session edits must not be expected to survive. |
| VOXEL-023 existing-save preservation | `src/persistence/state.rs` and production world selection/F5 | Copy the source save and recovery chain first; compare body/fragment/destruction/provenance, parcel, inventory, excavation, mass/material and recovery records before/after migration/save. Verify original path/hash unchanged; never use the original as a fixture. |
| VOXEL-024 official Granite production GPU | `src/terrain/voxel_mesh.rs` production model/material path and renderer | Only after P1-22 admits Granite and after separate GPU approval, run the official model graph through the production VoxelTerrain path and capture the pinned readback predicates. The P1-23 CPU fixture is not GPU evidence. |
| VOXEL-025 foreground editable world | `src/terrain/mod.rs`, camera/input, highlight, capsule and installed products | In a real foreground session, target, break and place; reject real capsule overlap; check selection/render/collider coherence, X=15/16 and X=127/128, failure/degraded recovery, stream reload, successful F5 and process restart. |
| VOXEL-027 production interaction | `src/terrain/mod.rs::handle_voxel_interaction_input` | Confirm break/place requests consume the atomic commit result, feedback only follows commit success, failure leaves no false success, and current target/capsule guards run. P1-25 reports the source wiring; Agent 6 cannot invoke the private Bevy system. |

**Remaining source/integration gates:**
1. P1-23 full identity chain is now source-wired in `src/terrain/mod.rs`: initial generation and async rebuilds pass one owner revision through render, full-collider and partial-collider builders, require exact product-identity map parity, retain the builder key on installed products and re-derive current target/cardinal identity immediately before rebuilt installation. This is not compile/test/runtime-accepted; exact product-group fan-out, mesh/material/full/partial-collider failure injection and production readback remain open.
2. P1-22 catalogue admission remains 0 Available; Granite is unresolved. Behavior handlers have 800 Blocked / 0 Implemented and no complete source-equivalent scheduler. The Phase A playable candidate gate remains open.
3. P1-25 source reports atomic owner+ledger input, replay revalidation, stale-collider removal and bounded retry, but no source was compiled or run. General owner/ledger failpoints, separate product-type failure hooks and queue/worker/product counters remain incomplete.
4. Agent 6 DDA test uses full-cube selection; placement callback returns true. Separate shape-aware Agent 3 source does not turn the Agent 6 fixture into production shape/capsule coverage.
5. Performance baselines remain empty. Public-substrate microbenchmarks do not measure production mesh/collider/install/scheduler performance; timing budgets stay unset.
6. The original user save and recovery chain were not accessed or modified. All eventual migration/recovery tests must use copied disposable fixtures.

No candidate was admitted and Phase A is not accepted. Phase B and liquid-solver expansion remain deferred.
## 9. Scope and handoff

Only the following Agent 6 paths are authored:
- tests/phase_a_voxel_integration.rs
- tests/phase_a_voxel_acceptance.feature
- tests/phase_a_voxel_acceptance_matrix.json
- benches/phase_a_voxel_performance.rs
- benches/phase_a_voxel_performance_budgets.json
- benches/phase_a_voxel_performance_result.template.json
- benches/phase_a_voxel_performance.py
- docs/phase-a-voxel-integration-acceptance.md

No production file, another agent's test file, existing fixture, catalogue, user save, source archive, tasks.md, current-state.md or outputs/_index.md was edited. No tests, builds, benchmarks, GPU work, app launches, process control or save writes were performed. No candidate was admitted and Phase A is not accepted.

**Integration handoff (historical Agent 6 boundary):** the following Section 10 supersedes the original P1-22–P1-26 parallel ownership split. Request a serialized authorized verification window only after source changes are reviewed. Do not start Phase B or liquid-solver expansion until the complete Phase A gate is accepted.

## 10. Sole-agent Phase A continuation — 2026-12-15

The prior multi-agent ownership reservations in the Orpheus task ledger were rescinded. This continuation was authored by the sole agent against the existing ACER worktree at branch `integration/natural-terrain-vegetation-wip`, HEAD `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`. The branch, HEAD, staged state and unrelated dirty WIP were preserved. The checkout reports two commits behind its upstream; no pull, branch operation, staging, commit or push was performed. Protected execution remains disabled: no Cargo/rustc/compiler/build/test/formatter/benchmark/GPU/application/physics/save/restore/restart commands were run.

### Production product pipeline and identity contract

`src/terrain/mod.rs` now invokes `build_voxel_region_products`, `build_voxel_collision_products` and `build_voxel_partial_collision_products` for initial generation and asynchronous source-chunk rebuilds. It constructs one initial owner epoch from the generated region, registry, world revision and session-ledger cursor; rebuild workers retain their exact immutable owner snapshot. The three builder identity maps must match exactly. Installed render and collision products retain the builder-returned source-chunk identity. Before a rebuilt product replaces ECS children, the installer captures a fresh owner/halo snapshot, re-derives the expected target identity and rejects any stale or mismatched worker output. Read-store publication uses the same final snapshot.

Strict worker snapshot identity fingerprints all 64 owned source chunks, including coordinate, revision and serialized content, as well as registry/global geometry provenance. Installed geometry keys are local: stable world/registry/shape/origin/region-layout provenance plus target and four cardinal chunk revisions/content fingerprints. This catches same-revision content replacement while avoiding whole-region product invalidation from an unrelated owned-chunk edit. The scheduler validates the strict region fingerprint once per immutable region pass and uses a fast local-key derivation for individual products.

### Owner ledger synchronization, availability and read store

The edit ledger is world-scoped, while owner cursors are region-scoped. `sync_voxel_chunk_read_views` now detects lagging loaded owner cursors, snapshots only the owner’s 8×8 owned region and four cardinal halos, replays the overlay, advances the owner cursor and emits Revised notices only for owned chunks whose canonical content changed. A halo-only update does not consume chunk-feed event sequences or mark unaffected products stale. A source regression covers a remote edit into a neighboring owner’s west halo followed by a successful edit in the catching-up owner.

Owner-marked unloaded chunks are removed from installed render/collider ECS children and spawn columns; a live cardinal owner’s unloaded state removes any stale generator-cached halo copy. The read-only cache publisher now accepts the unloaded set, preflights lifecycle event capacity, removes excluded chunk views and emits Unloaded notices, then emits Loaded when the chunk is subsequently published. Initial sync and rebuilt install both use this filtered publisher. Source regressions cover loaded-set readiness, stale halo removal and read-store Unloaded/Loaded transitions.

### Spawn, interaction and player movement

Voxel spawn readiness now requires matching accepted render/collider identities for every owner-loaded source chunk. Empty chunks are valid when their empty builder products have matching identities; raw collider entity count is not a readiness proof. The unrelated/legacy collider fallback was removed.

Break/place still use the canonical atomic owner-plus-ledger transaction. Placement checks the adjacent destination source chunk's current products and resolves its actual region owner. A new source-wired `VoxelWorldOwner::place_target_across_owners_with_ledger` acquires both owner publication locks in stable address order, validates the immutable hit, both region memberships, matching world/registry/shape/dimension revisions and shared edit-ledger cursor, then stages the destination chunk, lifecycle event and overlay cursor before publishing the destination epoch. The source owner remains unchanged. Validation or player-collision guard rejection publishes neither owner nor overlay. Unit and integration regression sources cover successful X=127/128 placement and guard-failure atomicity; they remain uncompiled and unexecuted. Live product readiness, halo refresh, collision and foreground gameplay acceptance remain open.

The entity movement chain now runs after terrain streaming publishes product status. In VoxelTerrain worlds, a player in a non-current source chunk has gravity and velocity frozen. Horizontal movement is checked against swept X/Z bounds expanded by the capsule radius; movement is stopped if any touched source chunk is not Current. Non-finite and excessive sweeps fail closed. Source regressions cover positive/negative chunk seams, capsule-radius overlap and bounded sweep size. This remains source-level gating until Bevy/Avian schedule and live collision behavior are accepted.

### Matrix amendments

The acceptance matrix now has 36 functional/cross-system requirements and five performance requirements (41 total). VOXEL-013/014 reflect the now-wired builder identity chain and stale-pair gating; VOXEL-016 records local target/cardinal identity and unrelated-edit stability; VOXEL-017 includes loaded-owner cursor catch-up. Four new source-wired/manual-acceptance requirements were added: VOXEL-029 cross-region owner cursor catch-up, VOXEL-030 owner-unload availability across render/collision/halo/read store, VOXEL-031 movement gated by current collision products and VOXEL-032 loaded-source region readiness/spawn. VOXEL-038 covers the version-pinned item/source-ID/material-speed crosswalk; VOXEL-039 covers the separate namespaced item inventory and F5 schema-2 persistence/migration; VOXEL-040 covers the 869-table official loot catalogue (745 deterministic subset/124 blocked); VOXEL-041 covers held mining target/tool identity, hardness/tool progress and staged break/drop inventory. All four are authored/unexecuted. All acceptance rows remain uncompiled and unexecuted. Performance fan-out counters and queue/worker instrumentation remain open.

### Remaining Phase A blockers

- The production catalogue remains 0 Available / 0 Local-only / 991 Unresolved / 3 Incompatible / 1 Unsupported. Granite is still unresolved pending candidate-specific model/render acceptance and authorized offscreen GPU readback. No candidate or behavior disposition was promoted.
- Dynamic block behavior remains source infrastructure only: 0 Implemented behavior identities and no production scheduled/random/neighbor behavior lifecycle scheduler or light-field consumer.
- The original Miejojo source ZIP remains outside the repository at `C:\Users\sfesg\Downloads\NexusMods\miejojo1024 v1.16\assets.zip`. Its SHA-256 and byte size match the pinned audit. A read-only archive inventory and checked-in audit-manifest cross-check confirmed 1,096 file payloads plus 34 directory markers (1,130 ZIP members). Every member has one primary disposition: 140 mapped, 52 reused, 905 `non_block_asset` entries including the 34 directory markers (871 non-block file payloads), 31 unresolved/missing and 2 incompatible. The archive contains 27 source blockstates (20 compatible, 2 incompatible, 5 unresolved), 242 model files, 69 referenced texture files, 5 animation sidecars and 100 OptiFine/CTM paths; the deeper face/state/CTM/orphan inventory remains incomplete. The Granite albedo/normal/specular files exactly match their source ZIP entries; the separate Polished Granite files are classified as orphan/unreferenced and were not substituted. No archive extraction, asset copy, compile or candidate admission occurred. The private/internal-use authorization boundary remains in force.
- Cross-owner placement is now source-wired through the coordinated two-owner/ledger transaction and production input path. Owner-level source regressions cover guard failure, overlay cursor divergence, mismatched absolute rebase origins, `u64::MAX` ledger overflow and both lock-order branches; the public integration case covers eastward X=127/128 placement and rejected-state/event/overlay stability. All remain uncompiled/unexecuted; destination product readiness, live halo/collider coherence and foreground boundary gameplay acceptance remain open. A pinned 1.19.2 item registry and separate 36-slot/9-slot-hotbar VoxelInventory are now source-wired, with namespaced item stacks, durability, exact source material-speed lookup, numeric harvest/drop ID reconciliation, independent WorldStateFile inventory schema 2, load validation and F5 snapshot/preflight. The inventory remains separate from legacy XZ mass inventory. The production handler now has source-wired held-button mining progress keyed to the block snapshot and complete selected item stack, source harvest eligibility/material speed, persisted deterministic Silk Touch evaluation, a pinned 1.19.2 loot evaluator, preflighted drop/tool-damage inventory and owner break commit. The loot catalogue covers 869 table identities (745 deterministic subset, 124 blocked) and refuses unsupported contexts. Catalogue admission remains zero, so all survival mining still fails closed until candidate-specific source/model/material/collision/renderer admission occurs. Silk Touch/Fortune, random/bonus rolls, NBT/container loot, world-item overflow entities, item-backed placement/consumption and full inventory UI remain outstanding; no blocked loot semantics are approximated.
- Renderer coverage remains Opaque only; cutout, double-sided cutout, translucent, emissive, animated and fluid pipelines remain unsupported; model particle material has no renderer consumer. Vanilla texture-pixel parity is not claimed.
- Persistence format 9 / voxel overlay schema 1 remain unchanged; additive voxel inventory schema 2 and namespaced stack payload were added to WorldStateFile. Load validation checks item identities/counts/durability against the pinned registry, old saves default to an empty inventory, and F5 snapshots/preflights the separate inventory while preserving legacy XZ mass records. These source changes and their regression fixtures remain unexecuted. F5 durability/failure, same-process overlay streaming, world switching, genuine restart/restore, format-7/8 migration and mixed legacy-save preservation remain unaccepted; legacy save loss guards were not weakened.
- Exact mesh/material/full-collider/partial-collider failpoint injection, worker/queue/fan-out counters, compilation, the new CPU regressions, renderer/GPU readback, foreground physics/gameplay and performance baselines all remain unrun.

The execution summary remains `tests_executed=0`, `builds_executed=0`, `benchmarks_executed=0`, `gpu_operations=0`, `app_launches=0`, `saves_written_to_user_world=0` and `original_user_save_accessed=false`. The matrix is a requirements record, not a pass claim. Phase A is not accepted and Phase B remains deferred.
