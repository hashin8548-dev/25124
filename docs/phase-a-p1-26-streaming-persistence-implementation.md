# P1-26 — Region streaming, overlay replay, save/load and migration

Status: **P1-26 format-9 / overlay-schema-1 source reviewed and continued; production replay is source-wired; runtime acceptance remains open.**

## 1. Scope and ownership

This report records the local source work for P1-26 only. The implementation is confined to persistence state/migration and F5 serialization, plus the generation-layer replay entry point and its focused source fixtures. It does not take ownership of the owner/ledger transaction or the streaming/install scheduler.

P1-26 is coordinated with the parallel P1-22–P1-25 and P1-27 workstreams. The connected environment did not expose an agent-dispatch/subagent operation, so no parallel workers were dispatched or claimed as verified here. The shared local worktree contains unrelated pre-existing and concurrent-looking WIP; those paths were not modified for this assignment.

## 2. Local baseline and preservation

Local checkout: `C:\Users\sfesg\Projects\25124`

- Branch: `integration/natural-terrain-vegetation-wip`
- HEAD at rebaseline: `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`
- Tracking branch: two commits ahead of the local HEAD at rebaseline.
- Initial porcelain snapshot: 113 entries, 0 staged; the worktree already contained substantial tracked modifications/deletions and untracked files.
- Later read-only status snapshot: 118 entries, 0 staged, 69 unstaged tracked entries and 49 untracked entries. The five-entry increase was not attributable with certainty; no unrelated path was touched to investigate it.
- Final read-only status snapshot at handoff: 121 entries, 0 staged, 69 unstaged tracked entries and 52 untracked entries. The P1-26 report accounts for one new untracked file; two additional untracked entries appeared since the prior snapshot and were not attributable. No unrelated path was modified.
- No root or applicable nested `AGENT.md` / `AGENTS.md` file was present in the project root, `src/`, `src/persistence/`, `src/terrain/`, `src/terrain/generation/`, or `docs/`.

The P1-26 source targets were already dirty at baseline. In particular, `src/main.rs`, `src/persistence/mod.rs`, `src/persistence/state.rs`, and `src/terrain/generation.rs` had pre-existing modifications; `src/terrain/generation/voxel_terrain.rs` was already untracked. The large pre-existing rewrite/deletion diff in `src/terrain/generation.rs` is not P1-26 work. The edits in this continuation were narrow source changes within those existing files; `src/terrain/mod.rs` remained read-only.

No original user world or save was opened, rewritten, migrated in place, or otherwise modified. No branch switch, stage, commit, push, reset, rebase, stash, clean, restore, or destructive action was performed.

## 3. Implemented source changes

### 3.1 `src/persistence/state.rs`

- Advanced the current world-state writer to format 9 because the new top-level schema field changes the strict (`deny_unknown_fields`) save shape. Added the independent `CURRENT_VOXEL_EDIT_OVERLAY_SCHEMA_VERSION = 1` for the edit payload itself.
- Added `voxel_edit_overlay_schema_version` with a serde default of schema 1. The existing `voxel_edits: Vec<PersistedVoxelBlockEdit>` field and its JSON array/record shape remain unchanged, so existing startup/world-library callers can continue iterating the edit vector.
- `WorldStateFile::new` and the manual `Default` implementation initialize a valid format-9/schema-1 state.
- The loader rejects an unknown overlay schema version. Existing format-8 files with the prior raw `voxel_edits` array remain valid input, omit the new schema field and default to schema 1; loading migrates their in-memory `format_version` to the current writer version 9. Formats 1–7 without the overlay fields default to an empty edit overlay.
- Added or strengthened isolated temporary-fixture test source for:
  - format-7 loading with no XYZ overlay while preserving exact legacy parcel IDs, signed X/Z coordinates, fractional mass values, inventory mass values and excavation depths;
  - compatibility of an existing format-8 raw edit array, preserving negative/large absolute coordinates and explicit AIR while defaulting to schema 1;
  - loading a saved overlay into `VoxelEditLedger`, then ensuring a newer same-process AIR edit is not overwritten by a repeated stale restore;
  - ensuring legacy XZ grid-cell migration does not rescale absolute XYZ voxel-edit coordinates;
  - failing closed for unsupported overlay schema versions, out-of-range Y, invalid state identity and duplicate/conflicting edit positions;
  - checking the overlay schema and canonical edit record through interrupted atomic replacement/recovery fixtures.

### 3.2 `src/persistence/mod.rs`

- Re-exported the overlay schema constant and explicitly stamps schema 1 into the snapshot created by `save_world_on_f5`.
- Preserved the existing active-world-only snapshot: `entries_for_world(&target.world_id)` is serialized as canonical semantic absolute-XYZ edit records, including AIR; entries from another world are excluded.
- Kept the existing `WorldStateFile::write_atomic` call and atomic replacement/recovery path. User-facing save success remains set only after the write returns `Ok(())`; a write failure reports Notice / “Save failed”.
- Added an active-world identity guard: target, runtime config and previously loaded save must agree before serialization, preventing records from the wrong world being combined.
- Reconciled the live `BlockWorld` projection with legacy fields the current catalogue cannot materialize. Unknown block parcels/inventory are retained with their semantic values and per-column order; a mixed column is copied in original order only when its known parcel sequence is unchanged. If that sequence changed, the F5 snapshot fails closed rather than deleting/reordering unresolved material data.
- Expanded F5 regression source to check placed/AIR edits and world filtering; added isolated helper fixtures for unavailable-ID preservation and fail-closed mixed-column changes, plus a path-failure fixture asserting an unsuccessful write is not reported as disk-persistent.

### 3.3 `src/terrain/generation.rs` and `src/terrain/generation/voxel_terrain.rs`

- Added `generate_chunk_with_edit_snapshot` as a generation-layer entry point. It generates the canonical VoxelTerrain region, applies the immutable `VoxelRegionEditSnapshot` through `apply_to_region`, and returns the edited region before downstream mesh/collider construction.
- Added a negative-coordinate fixture that places explicit AIR into an owned source chunk and a non-air state into the east cardinal halo, then asserts both are replayed before the generation helper returns.
- The helper documents the exact caller boundary: capture `edit_snapshot.ledger_revision()` before moving the immutable snapshot into the worker; retain that cursor next to the task/result because `TerrainChunkData` does not carry it. The streaming owner must recheck the current overlay cursor and target/cardinal-owner identity after worker completion and again before installation.

### 3.4 Existing startup and world-selection paths inspected, not changed

- `src/main.rs` already loads the configured world state for direct startup, restores `world_state.voxel_edits` into `VoxelEditLedger::restore_world_if_absent`, and inserts the ledger resource before app setup.
- `src/ui.rs` already restores the selected world's saved edits when selecting a library world and when creating/starting a generated world. `restore_world_if_absent` preserves an already-populated in-process overlay when returning to a world, rather than replacing unsaved changes with stale disk contents.
- Neither caller was changed; the schema check occurs in the normal save loader before those existing restore paths receive the payload.

## 4. Save and migration contract

The current writer emits **world-state format 9**; existing format-8 files remain supported as input and migrate in memory when loaded. The voxel overlay also has a separate schema number, currently **1**, so the canonical edit payload can evolve independently. It persists one latest canonical `BlockStateKey` per absolute integer XYZ coordinate. Explicit AIR is a semantic edit and must remain in the saved delta. Palette indices, runtime mesh handles, owner epochs and generated chunk snapshots are not serialized.

This deliberately does **not** introduce full `VoxelChunk` serialization or convert legacy 2D material accounting into 3D blocks. The linked `docs/voxel-save-migration-v7.md` now records the active format-9 / overlay-schema-1 boundary, the format-8 input migration and the unchanged legacy no-inference / conservation rules. For format-1–7 migration, the old `block_cells`, `block_inventory` and `block_excavations` fields remain independent compatibility data. No parcel mass is rounded into cubes, no fractional excavation boundary is snapped, and no legacy block/material identifier is inferred as a canonical voxel state. Full chunk persistence and any legacy-to-voxel conversion remain deferred behind their own schema and conservation gates.

The source has one production save write path: `save_world_on_f5`. It snapshots the active world's current in-memory ledger and invokes the existing atomic writer. No periodic or application-exit save path was added. In-memory edits survive region unload/reload for the life of the process; they become disk-persistent only after successful F5 save completion. A failed F5 operation is not a successful persistence event.

## 5. Streaming replay and Agent 4 production-dispatch interface

The live streamer in `src/terrain/mod.rs` snapshots the world-scoped overlay at dispatch and calls `generation::generate_chunk_with_edit_snapshot` inside the worker before any mesh/collider products are built. The replay is non-destructive: the session ledger remains resident across region unloads, so the same absolute edit can be replayed again when its source chunk becomes owned by another generated region. The generated 32-chunk cardinal boundary is a culling fallback; current loaded owner chunks replace only their matching fallback entries before output construction.

Agent 4 owns `src/terrain/mod.rs` and the owner/ledger transaction boundary. The exact P1-26 generation interface is now wired in that file:

```rust
let edit_snapshot = voxel_edit_ledger.snapshot_region(&world_id, terrain_coord)?;
let edit_ledger_revision = edit_snapshot.ledger_revision();
let generated = generation::generate_chunk_with_edit_snapshot(
    terrain_coord, parameters, grid, &registry, edit_snapshot,
);
```

Capture `ledger_revision()` before moving the snapshot. The helper signature is `generate_chunk_with_edit_snapshot([i64; 2], TerrainParameters<'_>, GridSpec, &BlockStateRegistry, VoxelRegionEditSnapshot) -> Result<TerrainChunkData, String>`. The returned `TerrainChunkData` carries the generated region payload, not the freshness token; Agent 4 retains the captured cursor beside the task result and includes it in `VoxelGenerationSnapshotIdentity`. Agent 4 also captures world/build identity and live cardinal-owner overrides, applies the owner overrides after overlay replay, and revalidates the captured cursor plus the target/cardinal-owner identity at worker completion and immediately before installation. Mismatches reject the result and use the bounded stale-generation retry. Do not edit `src/terrain/mod.rs` to repeat this integration.

`snapshot_region` alone is not an install-time freshness guarantee; that guarantee comes from the caller-retained cursor and Agent 4's two currentness checks. The edit-after-dispatch / before-install race is therefore **source-integrated**, but remains runtime-unverified. This does not close the separate live-game unload/reload, F5/restart, owner transaction, read-cache or derived-product acceptance gates.

## 6. Test-source coverage (not executed)

The new/expanded source fixtures cover:
- schema-1 round-trip and F5 active-world filtering, including explicit AIR;
- format-7 compatibility without deriving 3D voxel edits and exact preservation of legacy parcel/inventory/excavation values;
- raw format-8 edit-array compatibility with absent schema metadata;
- idempotent startup/session restoration semantics and preserving newer unsaved in-memory edits;
- negative absolute coordinate preservation across legacy grid-cell migration;
- unsupported schema, malformed state, out-of-range Y and duplicate/conflicting absolute-position rejection;
- overlay preservation through simulated atomic-replacement interruption/recovery;
- generation replay of an owned AIR edit and a cardinal-halo placement at negative region coordinates;
- failed F5 reporting not marking the edit as disk-persistent;
- format-8 input re-serialization as a format-9/schema-1 envelope;
- preserving unavailable legacy parcel and inventory IDs when the relevant parcel column's known sequence is unchanged, and rejecting an unsafe F5 snapshot when that mixed column has changed;
- rejecting a future voxel-inventory schema version rather than interpreting an unknown payload as compatible.

No test source was executed as part of P1-26. In particular, there was no Cargo/rustc/test/build/check/benchmark command and no app, renderer, GPU or save-path execution.

## 7. Unrun acceptance procedure

Run only after separate authorization and only against a disposable copy/test-world save, never the original user world:

1. Load a copied format-7 fixture containing multiple parcel records, fractional mass, inventory and fractional excavation values. Save/reload in current format 9 and compare every legacy field exactly; confirm the voxel overlay is empty unless legacy format-8 edits were present.
2. Load both a raw format-8 edit array without the new schema field and a current format-9 schema-1 save. Compare canonical IDs, ordered properties, signed absolute XYZ and explicit AIR before and after load.
3. In an isolated world, place and break cells at negative coordinates, a source-chunk edge and a region edge. Unload/reload the edited owner region and its cardinal neighbor in different orders; verify owned and halo states before the first derived mesh/collider build.
4. Perform F5, inspect the copied save, terminate normally, restart and load through the production startup path. Verify that placed and AIR edit records replay before the initial region products are built.
5. Force a save failure and interrupt atomic replacement at each existing hook stage using disposable temp files. Verify failure feedback is not success and the primary/previous/backup recovery candidate retains a complete valid snapshot.
6. Exercise the dispatch race by editing a neighbor after the region snapshot and unloading that neighbor before completion. Agent 4's per-world overlay cursor and target/cardinal-owner freshness checks are now source-integrated at worker completion and immediately before install; the asynchronous live-world race still requires runtime acceptance.

These are proposed acceptance steps, not results. A real F5 → process exit → restart and edited-region unload/reload acceptance remains outstanding.

## 8. Evidence, checks and blockers

**Read-only source evidence inspected:** `src/persistence/state.rs`, `src/persistence/mod.rs`, `src/main.rs`, `src/ui.rs`, `src/blocks/mod.rs`, `src/voxel/edit_ledger.rs`, `src/terrain/mod.rs` (read-only; Agent 4-owned), `src/terrain/generation.rs`, `src/terrain/generation/voxel_terrain.rs`, `docs/voxel-save-migration-v7.md`, `docs/voxel-block-state-contract.md`, the P1-21C audit, the P1-25 continuation report, plus the P1-26 task and project architecture/engineering constraints.

**Static check performed in the earlier P1-26 draft only:** a scoped `git diff --check` passed for the earlier source snapshot, with existing CRLF-normalization warnings. It has not been rerun for this continuation. No shell/Git command was run in this continuation.

**Current source read-back SHA-256 (exact byte lengths matched file metadata):**
- `src/persistence/mod.rs` — 23,948 bytes, CRLF, `cb6b3381c1c49ada8162b5e0749d57d30f816772a1ac5905aa18f58363f732f6`
- `src/persistence/state.rs` — 57,221 bytes, LF, `262614a660e97a942de613d6bed09fb1438c1b662afd49252bf5cda27cdeb99d`
- `src/terrain/generation.rs` — 3,246 bytes, LF, `08f66e6a9fcce48494fbca2c94a9024722ca9126c28909cc918bc5382355f075`
- `docs/voxel-save-migration-v7.md` — 9,356 bytes, LF, `77a293cc6c8b3764fbf24246f1527ebc5dda087622bc675a6028f524f70c5857`

**Not run:** all Cargo/rustc commands, tests, compilation, builds, app/renderer launches, GPU work, benchmarks, F5 execution, user-world save migration, process-exit/restart acceptance, and interactive region streaming tests.

**Outstanding blockers / handoff:**
- Agent 4's dispatch integration is already present in the live checkout and is documented in §5. `src/terrain/mod.rs` was read-only in this continuation; no re-integration is requested.
- The owner mutation → in-memory ledger atomicity, read-store lag and stale installed render/collider degradation/recovery remain separate P1-25 responsibilities and are not claimed fixed here. The dispatch-time overlay/owner freshness gate is integrated in source, but has not been runtime exercised.
- There is no automated runtime acceptance yet for F5 → process restart or real edited-region unload/reload.
- The worktree began substantially dirty and two commits behind its tracking branch. Existing WIP is preserved; no publication or destructive repository operation was performed.
- No connected parallel-agent dispatch capability was available, so coordination with P1-22–P1-25 and P1-27 is by the documented file ownership/interface boundary, not by claimed worker execution.

P1-26 source work remains an implementation draft pending compiler/test review and runtime acceptance. It is not a Phase A acceptance or evidence that the original user save has been migrated.

## 9. Sole-agent continuation — additive item inventory and mining save boundary (2026-12-15)

World-state format remains 9 and the existing voxel edit-overlay schema remains 1. An independent `voxel_inventory_schema_version=2` and namespaced `voxel_inventory` payload were added to `WorldStateFile`. Earlier saves missing these properties deserialize to an empty 36-slot inventory; saved legacy XZ block mass records and absolute XYZ voxel edit overlay are unchanged. The current loader validates stored item names/counts/durability against the exact pinned item manifest before exposing the inventory to gameplay.

The terrain runtime copies the inventory from the active `WorldStateFile` on world-state/world identity changes. F5 copies the separate `VoxelInventory` resource into the save snapshot, writes the current schema version 2, and performs item/enchantment-registry/inventory validation before entering the existing atomic replacement/recovery path. The authored F5 source fixture includes a Silk Touch diamond pickaxe and asserts its enchantment survives snapshot serialization. This does not weaken the fail-closed legacy parcel/body/destruction/inventory preservation checks.

Held mining progress is transient and not serialized. Only committed item inventory stacks/durability and the existing voxel edit overlay are persisted. Drops and durable-tool damage are staged in a copy of the inventory before the owner break; on successful owner+ledger break the staged inventory replaces the resource in the same serialized Bevy system update. If drop insertion cannot fit, the break is rejected before owner/overlay publication. This is a main-thread prepare/commit ordering, not a separately proven multithreaded joint owner/inventory lock primitive.

Regression source covers schema-1 inventory in the F5 snapshot, legacy-save defaults without changing old mass records/voxel edits, and inventory validation. These tests are not compiled/executed. F5 durability/failure recovery, world switching, unload/reload, process restart and exact legacy-save preservation remain unaccepted on disposable copies only.
