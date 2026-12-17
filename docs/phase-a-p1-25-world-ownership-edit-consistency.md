---
type: project-report
status: draft
created: 2026-12-14
updated: 2026-12-15
project: 25124
assignment: P1-25
agent: 4
confidence: high
---

# P1-25 — World ownership, atomic edits and derived-product coherence

**Disposition: substantial source implementation on the shared ACER checkout; not runtime- or test-verified.** This pass closes the production player-edit owner/overlay gap, adds an atomic owner batch transaction for the behavior evaluator's current write-set type, versions the read interface with owner/overlay cursors, and wires install freshness plus stale render/collider status into the terrain orchestration. P1-25 remains open pending source review, authorized checks and real gameplay/streaming acceptance.

## 1. Local baseline and preservation boundary

| Item | Observed value |
|---|---|
| Checkout | C:\Users\sfesg\Projects\25124 |
| Branch | integration/natural-terrain-vegetation-wip |
| HEAD | c4810699bdc4d1e3bbeee63f14a5e8e0484afe52 |
| Upstream | origin/integration/natural-terrain-vegetation-wip |
| Final worktree | 149 status paths: 69 tracked dirty, 80 untracked; 0 staged |
| ACER instruction files | No root/nested AGENT.md or AGENTS.md found during the read-only baseline scan |
| Target-file baseline | src/terrain/mod.rs was already modified; the four src/voxel owner/interface files existed as untracked WIP before this pass |

This is a shared, dirty working tree, not a clean checkout. src/terrain/mod.rs had pre-existing modifications at intake; its final hash below identifies the combined file, not an isolated Agent-4-only Git patch. The four voxel owner/ledger/interface files were existing untracked work and were edited in place. No cleanup, checkout, reset, rebase, stash, staging, commit or push was performed. Other workstreams added files while this assignment was in progress; those paths were preserved.

## 2. Changed source files

Agent 4 source edits in this pass:

- src/voxel/owner_epoch.rs — owner-plus-ledger break/place transaction boundary; immutable result/event payload; multi-cell behavior write-set transaction; overflow, stale and atomicity regression-test source.
- src/voxel/edit_ledger.rs — monotonic per-world overlay revision; revision captured by VoxelRegionEditSnapshot; restored ledger cursor preserved; overflow guard and regression-test source.
- src/voxel/interface.rs — interface version 2; read samples and lifecycle notices carry owner/overlay cursors; atomic region-publication preflight; immediate single-edit and multi-chunk behavior-commit cache publication; regression-test source.
- src/terrain/mod.rs — production input switched to atomic transactions; exact result/event revisions; generation snapshot and installation freshness integration; installed render/collider identities and product-status resource; bounded rebuild retry/degraded state; source/cardinal-neighbor invalidation; stale collider removal; target/input gating; regression-test source.

src/voxel/mod.rs already exports the current behavior-commit result types in the live checkout; no module-root edit was needed in this pass. I did not edit src/voxel/block.rs, catalogue.rs, interaction.rs, src/terrain/voxel_mesh.rs, voxel_collision.rs, src/terrain/generation.rs, src/terrain/generation/voxel_terrain.rs, src/persistence/**, src/main.rs, src/ui.rs, tasks.md, another agent's report, or an outputs index.

## 3. Owner and overlay transaction contract

### Player break/place

Production input now calls these methods:

    VoxelWorldOwner::break_target_with_ledger(
        target: &BlockRayHit,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelEditCommitResult, String>;

    VoxelWorldOwner::place_target_with_ledger(
        target: &BlockRayHit,
        state: BlockStateKey,
        ledger: &mut VoxelEditLedger,
        placement_guard: impl FnOnce(BlockPosition, &BlockCapabilities) -> bool,
    ) -> Result<VoxelEditCommitResult, String>;

    VoxelWorldOwner::place_target_across_owners_with_ledger(
        source_owner: &VoxelWorldOwner,
        destination_owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        state: BlockStateKey,
        ledger: &mut VoxelEditLedger,
        placement_guard: impl FnOnce(BlockPosition, &BlockCapabilities) -> bool,
    ) -> Result<VoxelEditCommitResult, String>;

The request is the original immutable hit produced from one pinned owner epoch. Under the owner's write lock, the transaction revalidates world/revision/epoch, loaded source chunk, chunk revision, canonical state and interaction capability. Placement additionally validates hit-face adjacency, destination ownership/readiness, canonical destination replaceability, selected-state placeability and the player-volume callback.

For placement across adjacent 128 m owners, the coordinated API acquires both owner publication write locks in stable pointer-address order to prevent A→B/B→A deadlock. It keeps both epochs stable while revalidating the source hit, confirms disjoint source ownership and exactly one cardinal source-chunk step, checks destination loaded state and matching world revision, dimension, absolute rebase origin, shape-table/registry fingerprint and per-world overlay cursor, then stages the destination source chunk, owner event and lifecycle notice. The overlay revision is predicted with checked arithmetic and sequence capacity is preflighted. The staged destination epoch is validated before VoxelEditLedger::record; that record's canonicalization and overflow checks occur before its map mutations, leaving only infallible Arc publication after it succeeds. Both locks remain held until the overlay and destination owner epoch have been published. The source owner epoch is intentionally unchanged because the edited cell belongs solely to the destination owner. Same-owner calls delegate to the existing single-owner path. Any validation, sequence reservation or player-overlap failure exits before either live epoch or overlay is changed.

The changed chunk and replacement epoch are staged on a cloned immutable epoch. The live owner and ledger cursors must agree before the ledger is advanced. The lifecycle event sequence is checked before publication. The ledger record is applied before the new Arc<VoxelWorldEpoch> becomes visible; after that mutation, the remaining publication sequence has no fallible validation step. Ledger revision overflow or divergence therefore rejects the owner transaction without publishing the staged region. The prior break_target and place_target APIs remain only as cfg(test) compatibility wrappers for Agent 3's pre-existing unit fixtures; production builds use the owner-plus-ledger methods.

VoxelEditCommitResult exposes the committed epoch, world identity/revision, edited position, previous/new canonical states, source chunk coordinate/revision, owner epoch/event sequence, lifecycle-feed sequence and edit-ledger revision. The corresponding VoxelOwnerEpochEvent carries those cursors plus an edited_cells payload; the single-cell fields remain populated for break/place. Success logging and target reset in handle_voxel_interaction_input occur only after the atomic owner-plus-overlay result returns. A derived read-cache publication error is separately logged; the owner edit is not falsely rolled back or hidden.

### Behavior write-set bridge

P1-22's published contract document names BlockBehaviorIntent, while the live evaluator implementation currently emits BlockBehaviorWrite { position, expected_state, next_state, trigger }. The owner transaction was built against that actual source type:

    VoxelWorldOwner::commit_behavior_writes(
        expected_world_id: &str,
        expected_world_revision: u64,
        expected_owner_epoch_sequence: u64,
        writes: &[BlockBehaviorWrite],
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String>;

It rejects empty/duplicate writes, stale owner identity or epoch, unloaded/out-of-region cells, expected-state mismatch and non-canonical replacement states. All writes are staged into a map of copied source chunks; the ledger is cloned and advanced per authored cell. A single immutable owner epoch is published for the complete write-set, with one owner event containing ordered per-cell old/new states, trigger, chunk revision and ledger revision, and ordered per-chunk lifecycle notices. Any validation or ledger-overflow error leaves both the live owner and original ledger unchanged.

This provides the owner transaction API for the current evaluator proposal type. It does not add or claim a scheduled/random/neighbor behavior scheduler. The naming mismatch between the P1-22 contract document (BlockBehaviorIntent) and its current source type (BlockBehaviorWrite) remains an integration item to reconcile.

## 4. Revision and derived read-interface contract

VoxelEditLedger.record now returns a monotonically increasing per-world cursor. revision_for_world returns zero for an absent world; snapshot_region carries the exact cursor through VoxelRegionEditSnapshot.ledger_revision. Restoring a saved world stages entries and restores the resulting cursor. Explicit AIR remains a stored overlay state.

VOXEL_COLLISION_INTERFACE_VERSION is now 2. VoxelBlockSample and VoxelChunkLifecycleNotice include owner_epoch_sequence and edit_ledger_revision. The event feed sequence is checked rather than allowed to wrap silently; retention remains bounded, and consumers can resnapshot after an overrun.

VoxelChunkReadStore.publish_region_loaded_with_metadata validates the complete 64-chunk source region, registry mappings, revision monotonicity and event-sequence capacity before changing any cached entry or notice cursor. Cursor-only owner epoch advances update unchanged cached chunks without emitting false chunk-content revisions. publish_owner_edit immediately publishes one canonical post-edit chunk. publish_owner_behavior_commit validates the complete batch result, its chunk revisions and matching owner lifecycle event sequences before publishing all affected chunks. The regular terrain sync pass then advances metadata on unchanged chunks to the current owner epoch.

## 5. Generation and installed-product coherence

### Initial generation freshness

The live terrain dispatcher uses Agent 5's generation::generate_chunk_with_edit_snapshot entry point, so the session overlay is replayed before initial render/collider generation. The current dispatcher also captures a VoxelGenerationSnapshotIdentity containing world/revision/dimension, the global overlay cursor, and the exact 64 owned plus 32 cardinal-halo owner inputs: owner presence, world revision, shape-table revision, overlay revision, dimension, loaded state and chunk revision.

Loaded live cardinal owner chunks are supplied as boundary overrides so a newly streamed region uses the same current halo authority as subsequent source-chunk rebuilds. The immutable snapshot is rechecked when worker completion is collected and again immediately before initial installation, including when a result has waited in the ready queue. A stale result is discarded and enters a bounded retry path; it is not installed as current.

### Per-source-chunk products

Each source chunk tracks separate render and collision identities through VoxelChunkInstalledChildren. VoxelChunkProductRegistry exposes WaitingForOwner, Current, Rebuilding and Degraded states, including desired identity, the identities actually installed, attempt count, last error and terminal flag. Current is set only when render and collider identities both equal the desired VoxelChunkBuildIdentity (world/revision, shape-table revision, source identity/revision and four cardinal-neighbor revisions).

A newer identity invalidates source and cardinal-neighbor products; each neighbor is keyed by its own Euclidean-aligned 128 m region, including negative coordinates and region boundaries. Stale collider entities are removed before physics can continue against old occupancy. A stale render may remain as an explicitly non-current visual fallback. Input/targeting is gated unless the product status is Current. Rebuild failure uses five bounded attempts with exponential delays (200, 400, 800, 1,600 and 3,200 ms); the terminal Degraded state remains explicit rather than silently treating the old pair as current. Existing chunk-level render meshes and merged/partial chunk colliders are retained; no per-block ECS entities were introduced.

## 6. Evidence and regression-test source

Source anchors in the final ACER files:

- src/voxel/edit_ledger.rs: record (line 33), revision_for_world (69), snapshot_region (145), snapshot cursor getter (238).
- src/voxel/owner_epoch.rs: break_target_with_ledger (360), place_target_with_ledger (424), commit_behavior_writes (659), commit_edit (904); event/result types near lines 48, 199 and 212.
- src/voxel/interface.rs: interface version and sample/notices near lines 11–160; region preflight/publication near line 820; behavior-batch publication near line 1000; single-edit publication near line 1150.
- src/terrain/mod.rs: generation snapshot identity/capture near lines 590–720; freshness/retry near 862–915; initial dispatch and recheck near 1400–1710; owner/root-region identity check near 1960; source chunk rebuild and product state near 2612 onward; target/input gates and atomic calls near 3213–3510.

New or expanded regression-test source (authored, not executed):

- owner_edit_commit_publishes_one_owner_overlay_and_lifecycle_revision
- ledger_revision_failure_leaves_the_live_owner_unmodified
- behavior_write_batch_commits_all_chunks_in_one_owner_epoch_and_overlay
- behavior_ledger_overflow_rejects_the_entire_owner_batch
- ledger_revision_is_monotonic_per_world_and_captured_by_region_snapshot
- region_read_cache_preflight_prevents_partial_publication
- behavior_commit_publishes_all_changed_chunks_to_the_read_interface
- versioned_read_cache_carries_cursors_without_false_chunk_revisions
- owned_region_identity_ignores_refreshed_cardinal_halo_but_not_owned_changes
- product_invalidation_crosses_region_and_negative_coordinate_boundaries
- rebuild_failures_have_bounded_attempts_and_terminal_status
- cross_owner_placement_commits_destination_owner_and_ledger_together
- cross_owner_placement_guard_failure_publishes_neither_owner_nor_overlay
- cross_owner_placement_ledger_overflow_rejects_before_publication
- cross_owner_placement_rejects_divergent_owner_overlay_cursors
- cross_owner_placement_rejects_divergent_absolute_rebase_origins
- cross_owner_placement_uses_stable_lock_order_when_source_address_is_second
- phase_a_voxel_cross_region_placement_commits_one_destination_owner_and_overlay

The live tree's tests/phase_a_voxel_integration.rs includes the public eastward X=127/128 integration case. It verifies a rejected player-volume guard leaves both owner epochs, lifecycle cursors and ledger entries unchanged, then verifies a successful placement changes only the destination owner, publishes one destination lifecycle notice and advances the overlay to the same revision. Owner-level coverage additionally exercises overlay revision overflow, cursor divergence before the player guard, and the westward X=128/127 path with destination allocation ordered before source allocation so the reverse lock-acquisition branch is used. These source regressions are authored evidence only; they were not executed.

## 7. Parallel-work integration and ownership

- Agent 1/P1-22's BlockBehaviorWrite, handler registry and behavior evaluator exist in the shared checkout and were inspected. The owner batch API consumes that live write type.
- Agent 3/P1-24's report was read. The production terrain input now consumes the atomic transaction result; the hit/selection correction remains in Agent 3's owned interaction file.
- Agent 5/P1-26's persistence/streaming report and generation helper were read. The existing terrain dispatcher integrates the generation replay helper and validates the extended owner/halo identity before install. Persistence/save/restart sources remain in Agent 5's owned files.
- Agent 6/P1-27's integration test draft was inspected for contract compatibility. It remains authored, not executed.
- Agent 2/P1-23's mesh/collider builder files are present in the shared tree but were not edited. Current per-source-chunk render/collider identities are integrated at the terrain installation boundary.

No agent-dispatch/subagent capability was exposed by the connected toolset, so I cannot claim that I launched workers. The working checkout did contain concurrent P1-22/P1-24/P1-26/P1-27 artifacts; this pass reconciled against the live files and preserved all non-Agent-4 paths. src/terrain/mod.rs remained the sole source file edited for terrain orchestration.

## 8. Unrun checks and blockers

Not run: all Cargo/Rust tests, cargo check, cargo build, rustc, rustfmt, benchmarks, git diff --check, Bevy application launch, foreground interaction/gameplay, renderer/GPU work, F5 save, persistence writes, same-process unload/reload runtime checks and genuine restart/restore. The new tests are source evidence only, not passing tests.

Remaining gates/blockers:

1. Source has not been compiler-checked or tested; syntax, trait bounds and Bevy system-parameter compatibility remain unverified.
2. The P1-22 document's BlockBehaviorIntent name differs from the implemented BlockBehaviorWrite; orchestrator should reconcile the public name before adding a scheduler consumer.
3. The behavior write-set transaction is available, but no scheduled/random/neighbor behavior scheduler is wired to call it.
4. P1-26 persistence and migration implementation is not accepted by execution: format migration, save durability, same-process replay and real restart remain unverified.
5. Initial and per-chunk product identity, stale completion rejection, collider gating and bounded degraded recovery are source-wired but have not been observed in a live session.
6. Agent 2 mesh/collider output and Agent 1 catalogue/model admission still need their own source review and later production renderer proof. The catalogue/hotbar remains fail-closed; no hard-coded block fallback was introduced.
7. The complete Phase A acceptance matrix and the first playable Granite + AIR slice remain open.

## 9. Source hashes and final state

| File | Lines | Bytes | SHA-256 |
|---|---:|---:|---|
| src/voxel/owner_epoch.rs | 1,721 | 68,027 | 4A27672417C8C7BF2D429A44BF3D9940A1872D92DF2F0E211575E9289453D820 |
| src/voxel/edit_ledger.rs | 665 | 25,596 | 3B3EC2489914C1E5A2EA3EF06CFA7AF198BB20300917B7BF0483DBFDDF005DDF |
| src/voxel/interface.rs | 1,393 | 54,362 | 9EC82C8E8F02487589D38866D7E8AB3D8B11771ADB2308852736C555F04796BF |
| src/terrain/mod.rs | 4,729 | 177,211 | 482BB51C1A2626407ECA157D13635061D852D4AB46F4E6FF15ABE833E6325D53 |

Final observed repository state: branch/HEAD unchanged, 149 status paths (69 tracked dirty, 80 untracked), 0 staged. No source file was committed or pushed. No shared task ledger or outputs index was changed. This report is a draft implementation handoff, not P1-25 acceptance or Phase A completion. Its original Agent 4 ownership boundary and P1-23 integration status are historical; Section 10 records the later sole-agent continuation.

## 10. Sole-agent continuation — 2026-12-15

The post-handoff intake rechecked the local ACER checkout before editing. Branch and HEAD remain `integration/natural-terrain-vegetation-wip` / `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`; upstream is two commits ahead. The dirty worktree was preserved without reset, cleanup, stash, branch change, staging or commit.

This continuation adds `VoxelWorldOwner::place_target_across_owners_with_ledger` in `src/voxel/owner_epoch.rs`. It supports a single adjacent placement whose hit and destination are owned by two distinct cardinally adjacent terrain owners. The method acquires the two owner write locks in stable address order, holds both epochs stable while validating the source hit and destination owner, checks matching world, registry/shape revisions, dimension bounds, absolute rebase origin and edit-ledger cursors, validates destination loaded/replaceable/placeable state and the collision guard, and preflights the destination lifecycle sequence. It predicts the next overlay revision with checked arithmetic, builds and validates the immutable destination epoch and event payload, then calls the ledger's prevalidated record path and publishes the new destination Arc while both owner locks remain held. The source owner is not revised because no cell in that region changed. Same-owner placement delegates to the existing API.

`src/terrain/mod.rs` now resolves the destination region's actual owner instead of rejecting every cross-region destination. It still requires a Current destination render/collider pair. It routes placement through the coordinated API and invalidates the committed destination chunk plus its cardinal neighbors, removing any stale colliders. The hit/source owner and destination owner are revalidated by the transaction before publication.

Regression source was added to `src/voxel/owner_epoch.rs` for success, collision-guard rejection, overlay cursor divergence, mismatched absolute rebase origins, `u64::MAX` ledger overflow and reverse lock ordering with the boundary direction selected from actual owner object addresses; `tests/phase_a_voxel_integration.rs` covers the public eastward X=127/128 case. The Gherkin feature and VOXEL-005 acceptance row now describe the cross-owner transaction. The acceptance and render-product reports were corrected so they no longer claim that cross-owner placement is still categorically rejected.

The reported private archive was rechecked at `C:\Users\sfesg\Downloads\NexusMods\miejojo1024 v1.16\assets.zip`; its SHA-256 matches the pinned audit and it is 718,340,234 bytes. A read-only ZIP inventory and checked-in audit-manifest cross-check verified all 1,130 ZIP-member dispositions (1,096 file payloads plus 34 directory markers) and the Granite texture-entry hashes against the project files. No archive extraction, asset copy, compilation or candidate promotion occurred. The source-authorship/internal-integration authorization remains private; redistribution remains unapproved.

All new and pre-existing Rust source remains uncompiled and unexecuted. No Cargo build/test, Rust formatting, application startup, GPU/offscreen render, physics simulation, save/restore/restart or user-world write was performed. Phase A remains unaccepted; cross-region foreground gameplay, product/halo/collider coherence, mining progression, inventory/drop semantics, catalogue admission, behavior lifecycle, renderer-class coverage and persistence acceptance remain open.
