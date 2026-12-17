# 2026-12-07 — Runtime regression investigation and NaturalTerrain retirement

## Checkout and reference baseline

- Local checkout: `C:\Users\sfesg\Projects\25124`
- Branch: `integration/natural-terrain-vegetation-wip`
- Current source base before this work: `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`
- Exact local `main`: `7215bae0d1e242e36eae4efa040c87e4132aa84f`
- Merge-base: `7215bae0d1e242e36eae4efa040c87e4132aa84f`
- Only committed change after local `main`: `c481069` — “Integrate Big Globe terrain, water, materials, and vegetation”.
- The repo also has a local `target/release/physics_sandbox.exe` last written 2026-12-05 16:21:08 and `target/ci/physics_sandbox.exe` last written 2026-12-07 13:43:09. Neither artifact contains an inspected source-SHA association. No separate known-good post-terrain revision ref/tag was found, so the last smooth post-terrain build's exact source revision remains unverified.
- The pre-existing worktree contained extensive dirty and untracked user work across terrain, voxel, liquid, materials and shaders. All unrelated WIP remains unstaged and present. No destructive or publication Git operation was performed.

## Runtime investigation

- `main` already contains the previously recorded wind/cloud runtime correction: `53b763d35ee8cd94e4fe5037ac8dff157d0fefed` (“Remove wind and cloud advection systems”) and `f848973` (“Remove aerodynamic rigid-body simulation”). The current source does not reintroduce those systems.
- Existing Dec 7 instrumentation notes show the measured ECS and Avian systems below 1 ms/call while earlier 140–260 ms frame windows remained outside those instrumented systems. Those earlier low-FPS windows are not accepted gameplay evidence: the desktop was on the secure desktop.
- The active GPU PBF dispatch returns before recording compute work when its particle count is zero. Collision snapshot revision comparison uses immutable epoch counters; snapshot packing/upload is revision-gated. These inspections did not prove the GPU/render frame-cost cause.
- A newly identified world-stream lifecycle regression was fixed: after the camera had reached the spawned player, moving more than 16 m from the initial spawn caused stream focus to snap back to that old candidate every frame. The coordinator now completes a one-way camera handoff; death retries reset the handoff, and new sessions reinitialize it.
- A valid foreground same-workload runtime comparison was not possible in this session. `GetForegroundWindow` returned handle/PID 0 while `LockApp.exe` and `LogonUI.exe` were active. No unlock/authentication bypass was attempted. Consequently, sustained gameplay smoothness and the GPU/render bottleneck remain unverified; no FPS acceptance claim is made.

## Implementation

- Retired `WorldGeneration::NaturalTerrain` from the production enum, schema types/defaults, validator, runtime loader and world-library discovery. Old NaturalTerrain manifests are no longer selectable/loadable as a supported mode; their files remain preserved as user data.
- Removed the heightfield generation dispatch/data payload and switched the production terrain dispatcher/model to canonical `VoxelTerrain` region data only.
- Removed NaturalTerrain-exclusive Big Globe field, biome layout, lake, surface-depth/material/strata, vegetation and water generation/rendering modules, their `data/bigglobe/` runtime registry files, and the dedicated camera/console/spawn/heightfield interaction branches.
- New-world creation now writes a canonical VoxelTerrain manifest whose origin is derived/aligned from configured world grid origin. Player placement remains owned by the world-session coordinator and uses the world seed, dimension, origin, canonical voxel occupancy columns and the exact installed Avian collider; no fixed Y or manifest-specific spawn coordinate is used.
- Removed the retired block heightfield overlay's fill/excavation/terrain snapshot/dirty-column invalidation helpers and exclusive tests. Preserved shared block persistence/material/inventory primitives and the active PBR texture/mipmap implementation.
- Preserved canonical voxel mesh/collision/read-view owner code and the original GPU liquid modules/shaders. Historical Big Globe audit manifests and engineering docs are retained as records, not runtime routes.

### Changed runtime/config files

`src/blocks/mod.rs`, `src/camera/free_fly.rs`, `src/config/library.rs`, `src/config/load.rs`, `src/config/mod.rs`, `src/config/schema.rs`, `src/config/validate.rs`, `src/console.rs`, `src/terrain/generation.rs`, `src/terrain/mod.rs`, `src/terrain/generation/voxel_terrain.rs`, `src/ui.rs`, `src/world/player_spawn.rs`, and `data/blocks.json`.

### Removed NaturalTerrain-exclusive files

`src/terrain/generation/big_globe_fields.rs`, `src/terrain/generation/biome_layout.rs`, `src/terrain/generation/lakes.rs`, `src/terrain/generation/surface_depth.rs`, `src/terrain/generation/surface_materials.rs`, `src/terrain/generation/surface_strata.rs`, `src/terrain/generation/vegetation.rs`, `src/terrain/vegetation_render.rs`, `src/terrain/water.rs`, and `data/bigglobe/`.

## Verification

- Focused regression command:
  `cargo test --offline --profile ci --bin physics_sandbox new_world_spawn_uses_seed_dimension_origin_waits_for_its_collider_and_resets_once -- --nocapture --test-threads=1`
  Result: **1 passed, 0 failed**. This covered seed/dimension/origin-derived candidate selection, collider gating, exactly-once spawn, camera focus handoff, death retry and world-session reset. It ran before the later NaturalTerrain source deletion pass.
- One application build was attempted:
  `cargo build --offline --profile ci --jobs 1 --bin physics_sandbox`
  It failed on removal-pass compile mistakes: a shared `MipSemantic` type was accidentally deleted, and `BTreeSet` was omitted from terrain owner-sync imports (plus one unused `BlockBehavior` import warning). Those source mistakes were corrected afterward, including restoring the shared mip enum, but the build was not rerun under the one-build budget. Build success is **not verified**.
- Scoped rustfmt passed after the final corrections.
- `git diff --check` passed.
- Active Rust source search returned no NaturalTerrain/Big Globe production symbols.
- No foreground runtime comparison was completed because the desktop was on the secure desktop. The acceptance requirement “same-workload gameplay remains smooth against known-good” is **not verified**.

## Remaining acceptance gaps

1. Identify the exact source SHA of the last known-smooth post-terrain build; available local executable timestamps do not prove source provenance.
2. Run the one allowed foreground same-world/configuration/display/activity comparison on an unlocked interactive desktop, using exact known-good and current binaries.
3. Run a successful final application build only if the validation budget is explicitly reopened. Do not infer success from the static fixes after the failed build.

No files were staged or committed, no branch was switched, and no history was changed.


## 2026-12-07 — continuation check after desktop became interactive

- The ACER desktop is now interactive: Win32 foreground window is Brave (Restore Runtime Regression, PID 9932), not the Windows secure desktop. However, the process list contains no physics_sandbox process; the only matching system process is background LockApp (PID 12036). No foreground game comparison was run.
- The local refs/reflog were rechecked. main remains 7215bae0d1e242e36eae4efa040c87e4132aa84f; the integration branch remains c4810699bdc4d1e3bbeee63f14a5e8e0484afe52; the only committed integration delta after main remains c481069. No tag or branch identifies the last smooth post-terrain build. The target/release executable timestamp remains 2026-12-05 22:21:08 UTC and target/ci remains 2026-12-07 19:43:09 UTC; neither has source-SHA provenance.
- There are no root or tracked/untracked non-ignored repository AGENT.md/AGENTS.md instruction files.
- No new build, test, app launch, branch operation or Git mutation was performed. The one application build attempt recorded above remains failed; source fixes after it have not been compiled. The interactive desktop removes the previous secure-desktop blocker, but a valid foreground comparison still requires an executable built from the exact current source and the exact known-good post-terrain reference.
- Runtime acceptance remains open. Do not treat the timestamped release/CI executables as known-good references without provenance, and do not treat the earlier background FPS samples as controlled measurements.


## 2026-12-08 — continuation: source/config/per-frame bottleneck triage

### Additional runtime evidence recovered

- Recovered foreground VoxelTerrain diagnostics from `%TEMP%\\25124-baseline-foreground-20261207.stderr.log` (103 frame windows, Dec 7 07:56–08:05 UTC). After startup/first-region installation, repeated 5-second windows remained around 3.8–4.4 FPS; representative late window: 264.46 ms average, 3.8 FPS, p95 518.77 ms. This confirms a severe observed VoxelTerrain frame-time problem for that run; it does not compare against known-good main or the last smooth post-terrain build.
- `%TEMP%\\25124-system-timings-20261207.stderr.log` (Dec 7 10:18–10:22 UTC) reports repeated 4.5–6.5 FPS windows (average 154–222 ms). Instrumented application Update systems remained individually small: camera follow ~0.03–0.04 ms, controller ~0.09 ms, chunk streaming ~0.04 ms, chunk LOD ~0.05 ms, cloud composite ~0.08 ms, animation ~0.25–0.30 ms. The timings do not include complete Avian internals, RenderApp extraction/prepare/queue, GPU execution, or presentation; therefore the unexplained frame cost is outside the timed systems or inside an uninstrumented dependency.
- The longer `%TEMP%\\25124-final-lut-parallax-timings-20261207.stderr.log` contains isolated spikes: `terrain.stream_terrain_chunks` max 1,032.65 ms at 19:09:40.924 UTC, contemporaneous with legacy vegetation `oak_log`/`poppy` unavailable warnings; `terrain.sync_voxel_chunk_read_views` max 493.53 ms at 10:31:48.506 UTC. Later calls were sub-millisecond on average. These are burst/startup or legacy-feature events, not evidence of the steady-state 4–6 FPS root cause.

### Source/config elimination results

- `data/engine.json` compared with local `main`: fixed physics configuration (120 Hz, 6 substeps, 16 restitution iterations, gravity multiplier 6) is unchanged; load/unload radii and far-LOD visibility/max-count settings are unchanged. The meaningful config deltas here are the grid cell size (0.25 m → 1.0 m) and newly explicit voxel-region streaming limits. Thus an accidental change to fixed timestep/substep/LOD visibility values is not supported as the cause.
- `src/world/lod.rs` and `src/world/far_lod.rs` have only timing instrumentation changes against `main`; no LOD algorithm delta. The far-LOD source explicitly clears/exits when the world has no legacy chunk sources, and the Voxel Overworld manifest has no legacy chunks, so the large legacy far-LOD candidate window is not populated for this world.
- The core block relief/parallax shader path is inherited from `main` (`a6aea43`, “Complete terrain materials and parallax pipeline”), not newly added by this work. A Nov 30 small-scene A/B under `%TEMP%\\25124-parallax-ab-off-20261130` and `...-on-20261130` observed stable-window median frame averages of 18.59 ms at depth 0 and 24.51 ms at depth 0.1 (34 vs 24 windows with at least 100 samples). This is weak, non-equivalent evidence that parallax has a cost; it does not explain the current VoxelTerrain frame time and is not a same-world comparison.
- `LiquidPlugin` is registered unconditionally, but its current module registers the PBF GPU and collision-snapshot adapters only. Source inspection confirmed generated-fluid injection is disabled, PBF particle upload returns immediately while disabled, and the compute dispatch returns when particle count is zero. This makes liquid a low-confidence candidate; do not disable preserved liquid WIP without measured RenderApp/GPU evidence.
- The streamed VoxelTerrain region recorded 2,033,282 occupied blocks, 50,257 visible faces, 201,028 render vertices, and 24,900 collision vertices. The worker creates one canonical region and performs mesh/collider preparation off-thread. This workload is not identical to the known-good NaturalTerrain history.

### Build/binary provenance and limits

- `target/ci/physics_sandbox.exe` is 188,179,968 bytes, last written 2026-12-07 19:43:09 UTC. Relevant current source edits in `src/blocks/mod.rs`, `src/terrain/mod.rs`, `src/world/player_spawn.rs`, and `src/config/schema.rs` have later filesystem write times (22:17–22:19 UTC). The CI executable therefore predates those final source edits and cannot validate the current checkout.
- `target/release/physics_sandbox.exe` is 107,945,984 bytes, last written 2026-12-05 22:21:08 UTC. The contemporaneous `%TEMP%\\25124-physics_sandbox-20261205-162152.stderr.log` begins 46 seconds later, initializes Vulkan on the same RTX 2050/driver 621.14, and loads a NaturalTerrain world. This ties the binary to a NaturalTerrain runtime launch but still does not prove the exact source tree/SHA used to produce it or provide a comparable measured frame-time window.
- No app build or test was rerun. The only allowed task build attempt remains failed before the `MipSemantic` and `BTreeSet` source corrections; the corrected source is still uncompiled. No foreground game comparison against a source-identified known-good reference was possible this continuation.
- No source edits or Git mutations were made. The root performance cause remains unverified; the next diagnostic must time RenderApp/GPU and Avian internals on the exact current build against a source-identified known-good build under the same world, display settings, and camera workload. Do not make further offline generator changes or disable liquid work on this evidence alone.


## 2026-12-08 — Bounded Avian diagnostic and physics-schedule boundary

### Diagnostic capture (not foreground acceptance)

- Reused the existing `target/ci/physics_sandbox.exe` (188,179,968 bytes, last write 2026-12-07 19:43:09 UTC) because it already contained the opt-in `AVIAN_STEP_TIME` diagnostic added at 19:40:11 UTC. It predates the last NaturalTerrain retirement/source corrections and is explicitly **not** a final-source build.
- Launched PID 31260 with `--world worlds/voxel-overworld-25124/world.json --diagnostics`. Log: `%TEMP%\\25124-avian-diagnostic-20261208-031419.stderr.log`. Voxel region [0,0] completed and installed a merged collider; world spawn reached `ColliderReady` and spawned the player once at feet `(36.5,56.1,80.5)` on full-cube support. The first-region worker total was 46,309 ms (generation 17,667 ms, spawn index 130 ms, mesh 18,929 ms, collision 9,564 ms); install itself followed after worker completion. These are startup measurements, not the sustained frame-time cause.
- Post-install `AVIAN_STEP_TIME` five-second windows: 508–577 physics schedules, mean per-schedule time 3.323–3.742 ms, max 6.58–18.90 ms. Across five such windows, weighted mean is approximately 3.48 ms per schedule and ~107 schedules/sec. Detailed named solver/collision diagnostics sum to about 0.51–0.58 ms per schedule; therefore most measured PhysicsSchedule duration is not accounted for by the existing solver/broad/narrow diagnostics.
- In the same locked-session run, frame windows after the region install remained 244–254 ms average (~3.9–4.1 FPS), with p95 ~312–367 ms. These captures are not user gameplay acceptance because Windows was still on the secure desktop (`LockApp` foreground PID 12036).
- A six-second process sample showed CPU-heavy worker/driver threads; the main process thread used about 3.78 CPU-seconds over 6 s, with several other threads around 1.1–1.34 CPU-seconds each. WMI attributed ~19% 3D-engine utilization to this PID; `nvidia-smi` reported the RTX 2050 in P8 at 210/405 MHz, 12% global GPU, ~5.85 W. Because the session was locked/occluded and the GPU was in low-power P8, these figures are not representative foreground performance or a GPU bottleneck verdict.
- The diagnostic app was closed using `CloseMainWindow`; verification showed PID 31260 was no longer running. No source or Git state was changed by this diagnostic run.

### Avian schedule source audit

- Avian 0.8.0's `PhysicsSchedulePlugin` configures `PhysicsSchedule` with `SingleThreadedExecutor`. Its outer `FixedPostUpdate` pipeline is a separate ordered sequence: `PhysicsSystems::First → Prepare → StepSimulation → Writeback → Last`.
- The current `AVIAN_STEP_TIME` brackets only the inner `PhysicsSchedule` (begin after Avian diagnostics reset and before `PhysicsStepSystems::First`, end after `PhysicsStepSystems::Last`). It does **not** include outer `PhysicsSystems::Prepare` or `PhysicsSystems::Writeback`.
- Avian's omitted outer Prepare/Writeback includes physics transform propagation/Transform→Position sync, collider scale updates and collider mass-property recomputation; Writeback includes Position→Transform sync. These are concrete unmeasured physics candidates, not yet measured hot systems. The active VoxelTerrain static merged collider may participate in collider preparation, but no evidence yet attributes significant time to it.
- The project adds only two custom systems directly inside `PhysicsSchedule`: contact rolling resistance after NarrowPhase, and coupled restitution after `StoreContactImpulses`. Their existing per-system diagnostics in the earlier foreground candidate logs are around hundredths of a millisecond, and contact counts in this locked capture averaged below one per schedule. No source evidence currently supports either custom contact pass as the dominant cost.
- Therefore the latest evidence narrows a missing instrumentation boundary but still does **not** identify a safe code fix. Current `FRAME_TIME` remains far higher than the inner solver totals, and outer physics Prepare/Writeback plus RenderApp/GPU/presentation are unmeasured. Do not tune substeps, remove static collision, disable liquid, or change rendering on this evidence.

### Remaining acceptance limits

- The only available app executable used here is stale relative to final source cleanup; the final source remains uncompiled after the one failed build attempt and subsequent import/type corrections.
- The ACER Windows desktop was locked throughout this diagnostic. No valid foreground same-workload comparison against local `main` or the unidentified smooth post-terrain build was possible. No build/test budget was reused.
- Next useful evidence requires an unlocked, foreground run of the exact final-source build with timings around the outer `PhysicsSystems::Prepare` and `Writeback` phases plus RenderApp/GPU/present, compared with a source-identified known-good build under the same workload. Until then the root cause remains open and no runtime fix is claimed.


### 2026-12-08 — Unlocked desktop recheck; foreground takeover withheld

- Rechecked the authorized ACER session. `LockApp` and `LogonUI` are absent, so this is no longer the secure/locked desktop. Win32 `GetForegroundWindow` resolves to `LuaTools.exe` PID 18916 (window title `LuaTools`); the process inventory contains no `physics_sandbox` process.
- Did not launch or foreground `target/ci/physics_sandbox.exe`. Doing so would take focus from the existing application, and that executable predates final source cleanup. It would still not validate the final checkout or supply a source-identified known-good comparison.
- No app build, test, runtime capture, source edit, or Git mutation was performed. The single build attempt remains failed before the later `MipSemantic`/`BTreeSet` corrections; corrected source compile status remains unknown. The exact source SHA for the last smooth post-terrain build also remains unresolved.
- This removes only the secure-desktop blocker. Runtime acceptance still requires (a) exact provenance for the smooth reference, (b) an explicitly reopened build allowance for the corrected current source, and (c) an approved foreground game run so the active `LuaTools` window is not silently displaced. No performance root cause or runtime fix is claimed.


## 2026-12-08 — Compile/test completion; performance comparison invalidated

### Exact source and artifact provenance

- Read-only `git ls-remote origin refs/heads/main` resolved the current upstream mainline tip to `b8ec73dd44ce9e529f7d55dbeccb5d0640596ae3`. This is the exact SHA recorded as the accepted/green Nov 30 playable-alpha main in the project log. The local `refs/heads/main` is older (`7215bae0d1e242e36eae4efa040c87e4132aa84f`); current integration HEAD remains `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`.
- The Windows portable Actions run for `b8ec73d` is run `46561172895`, completed success on that exact `headSha`. Artifact `physics-sandbox-windows-x64` (ID `15445638547`) was downloaded; the 52,800,119-byte ZIP SHA-256 matched its `.sha256` sidecar exactly: `a39d80e36cfc89260264da6da4adecdcc70f78fcd6e19f59064c068dceea52b5`. The extracted executable SHA-256 is `4f729c0e14dab266125a0bb07d052450d9501fa89d9b9a665201ef2b67811ed6` (106,366,976 bytes).
- The official package workflow delegates to `scripts/package.ps1`, which explicitly requires Release and executes `cargo build --release --locked --target x86_64-pc-windows-msvc`. This matters: the current-source build below used the `ci` profile, whose `Cargo.toml` definition inherits `dev` with `opt-level = 0`. The two executables are not optimization-profile-equivalent.
- The Dec 5 local `target/release/physics_sandbox.exe` remains a post-integration release candidate (107,945,984 bytes, PDB present), but no stored build metadata, ref, or artifact manifest ties it to an exact source SHA. Do not relabel it as an exact source-identified post-terrain baseline. The Nov 30 `b8ec73d` package is a verified mainline baseline, but its bundled world/generator is NaturalTerrain and is not the same workload as the voxel runtime.

### Same authored-world probe — diagnostic only, not acceptance

- Built two temporary copies of the authored `tests/fixtures/sandbox` world. Both contained the same six files with identical SHA-256 per file; world manifest SHA-256 `3a14843af6ca57532df42b1d7637b0c4f74919838a6909c0faa41d88896545e1`. The fixture has four authored voxel chunks and its existing object set.
- The old baseline executable initially rejected the current engine JSON's three newer voxel-only streaming keys. The run was therefore prepared from the baseline package's own data/assets; only its common grid cell-size value was normalized from `0.25` to `1.0` so the fixture's metre-scale authored chunks matched the current engine. Both old and current executables were then passed the same baseline data directory, asset directory, physics/camera/render config, and byte-identical fixture manifests. The modified baseline engine JSON SHA-256 is `01361cc0e334a9cb195dd7df3ebb63725df538b06deac1059ab3949afc3fe144`.
- Baseline log `%TEMP%\\25124-baseline-b8ec73d-fixture.stderr.log`: post-start five-second windows were 12.33 ms (81.1 FPS, p99 21.57 ms), 13.08 ms (76.5 FPS, p99 19.62 ms), 12.26 ms (81.6 FPS, p99 17.96 ms), 12.72 ms (78.6 FPS, p99 38.85 ms), and 12.97 ms (77.1 FPS, p99 31.43 ms). Initial window included startup spikes (32.05 ms average, 2,069 ms worst).
- Current-source log `%TEMP%\\25124-current-c481069-fixture.stderr.log` showed 0.6–3.6 FPS windows. These values are **discarded as a comparison**: Win32 later confirmed `LockApp.exe` (PID 20776) owned the foreground window (HWND 67856), with `LogonUI.exe` also running; the current game process was not foreground. The Windows session had moved to the lock screen during this run. This is not valid gameplay frame-time evidence. In addition, the current executable was built with `ci` `opt-level=0`, whereas the official baseline executable was packaged with `--release`. Those are two independent confounders. Do not state that the current source is 3 FPS or that a 77–82 vs 3 FPS regression was measured.
- The earlier user-visible provisional comparison is superseded by this correction. No frame-time root cause or performance fix is established from these runs. Windows authentication was not bypassed. No game process remains running.

### Current-source compile and focused regression

- Corrected compile errors in the spawn tests/generator/config/new-world setup: removed a stale NaturalTerrain-only test import and stale height projection assertion; changed `Cow<VoxelTerrainSettings>` access to `.as_ref()`; restored the test-only `BlockBehavior` import while removing its unused public re-export; renamed the new-world local origin array so it no longer shadows the `WorldOrigin` resource; removed two orphaned worker timing locals and an unnecessary mutable binding.
- `cargo fmt --all -- --check` passed (exit 0).
- Focused regression passed: `cargo test --offline --profile ci --jobs 1 --bin physics_sandbox new_world_spawn_uses_seed_dimension_origin_waits_for_its_collider_and_resets_once -- --nocapture --test-threads=1` — 1 passed, 0 failed, 382 filtered out. Log `%TEMP%\\25124-spawn-regression-final-20261208.log`. It covers the seed, `[-96,256)` dimension, non-zero grid origin, generated support occupancy, rejection of a wrong-region collider, exact collider readiness, single commit, and death/session reset.
- The single final-source application build in the validation profile passed: `cargo build --offline --profile ci --jobs 1 --bin physics_sandbox` — exit 0, 2m35s, 14 warnings. Log `%TEMP%\\25124-final-build-20261208.log`. `target/ci/physics_sandbox.exe` is 186,349,568 bytes, written 2026-12-08 05:02:26 UTC, SHA-256 `a64b0f843de6962e4ef03642dd4b488a88cfbcc79d255683cd0a12e82338d234`. This proves the current source compiles in `ci`; it is not a Release performance build.
- Warning audit retained work intentionally: six unused `liquid::reference_abi` layout functions and the liquid collision-snapshot `Completed` variant are part of the preserved liquid GPU WIP; `build_voxel_region` is used by voxel-mesh unit tests. Other private unused methods/helpers (`BlockWorld` surface-column methods, `TerrainChunkRoot::voxel_collision_entities`, `voxel_terrain::is_solid`/`value_noise_3d`, `build_voxel_collision_shapes`) were not deleted solely to silence warnings because their ownership/lifecycle intent needs separate review and no tested removal path was part of this single-build budget.
- An exhaustive Rust-source text search for `NaturalTerrain`, `natural_terrain`, `natural-terrain`, `BigGlobe`, `big_globe`, and `bigglobe` returned no matches under `src`. Historic `worlds/natural-terrain-*` manifests remain user data; they are not an active selectable generator path.

### Final state / outstanding gate

- Branch `integration/natural-terrain-vegetation-wip`, HEAD `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`, local main `7215bae0d1e242e36eae4efa040c87e4132aa84f`; worktree 101 porcelain entries, 64 modified tracked files, 53 untracked entries, zero staged; `git diff --check` exit 0 (CRLF normalization warnings only). No Git publication or history-changing operations.
- Spawn regression, formatting, and current-source `ci` build are complete. NaturalTerrain production Rust symbols are absent. Exact December 5 post-terrain release provenance remains unresolved.
- Performance acceptance remains **blocked**, not passed: the desktop is now locked (`LockApp` PID 20776; `LogonUI` PID 16688). A valid comparison requires an unlocked interactive desktop and comparable optimized Release executables; the only current-source build allowance was spent on the `ci` profile. Do not run another build or claim a runtime fix without an explicit budget change. Continue only after a comparable current Release binary and foreground session are available.


## 2026-12-08 — Optimized Release build and foreground runtime comparison

### Exact-source Release build

- Built the unchanged working tree at branch `integration/natural-terrain-vegetation-wip`, HEAD `c4810699bdc4d1e3bbeee63f14a5e8e0484afe52`, with:
  `cargo build --release --offline --locked --jobs 1 --target x86_64-pc-windows-msvc --bin physics_sandbox`
  Environment: `CARGO_INCREMENTAL=0`, `RUSTFLAGS=-C target-feature=+crt-static`.
- Exit code 0. Cargo reported `Finished release profile [optimized] target(s) in 211m 04s`; 14 existing warnings, no errors. Build log: `%TEMP%\\25124-final-release-build-20261208.log`.
- Executable: `target/x86_64-pc-windows-msvc/release/physics_sandbox.exe`, 107,474,944 bytes, x64 PE machine `0x8664`, SHA-256 `D2006EC233678E8FD9400F25D0C29D6D923B073A9B072DD4A56DEB794DD508FC`.
- This is an optimized Release build of the exact final checkout, unlike the earlier CI-profile test build (`opt-level=0`). No source files were edited for this build.

### Voxel Overworld foreground launch

- Launched the Release executable with `--world worlds/voxel-overworld-25124/world.json --diagnostics`. Final app PID 15876; foreground HWND belongs to PID 15876; `Responding=True`; `LockApp` and `LogonUI` absent. App log: `%TEMP%\\25124-release-voxel-world-final-20261208.stderr.log`.
- Canonical region [0,0] installed with main-thread install 2.27 ms, worker mesh 1,295.20 ms, collision 895.33 ms. World session reached `ColliderReady` for candidate (36.5,64.0,80.5), feet (36.5,56.1,80.5), with the matching Avian collider installed. Player spawned grounded on full-cube support; 20 authored GLB skeleton nodes bound; camera follow activated.
- First startup frame window: 64.26 ms average, p95 93.18 ms, p99/worst 1,895.60 ms. Subsequent settled five-second windows: 65.4–82.4 FPS (74.1–82.4 in the most recent four windows). This is startup-plus-playable runtime evidence, not a 30–60 second traversal test.

### Controlled foreground comparison against source-identified mainline

- Reference: official Windows portable Release artifact for `origin/main=b8ec73dd44ce9e529f7d55dbeccb5d0640596ae3`, Actions run 46561172895, artifact ID 15445638547. Baseline executable SHA-256: `4F729C0E14DAB266125A0BB07D052450D9501FA89D9B9A665201EF2B67811ED6`.
- Used the same authored four-chunk fixture, six world/region/chunk files (all six SHA-256 values matched), same shared data directory, same baseline asset directory, and the same normalized 1.0 m grid cell size. Both executables ran on the same RTX 2050 / Vulkan host with the game foreground and no Windows lock screen. Current comparison log: `%TEMP%\\25124-current-release-fixture-20261208.stderr.log`; baseline log: `%TEMP%\\25124-baseline-b8ec73d-fixture.stderr.log`.
- Excluding each run's first startup window, baseline had 5 five-second windows: mean 78.98 FPS / 12.67 ms, range 76.5–81.6 FPS, mean p99 25.89 ms. Current Release had 20 windows: mean 77.52 FPS / 13.16 ms, range 55.2–92.8 FPS, mean p99 25.68 ms. Mean FPS difference: -1.85% current versus baseline; current showed greater window-to-window variability.
- This comparable Release-vs-Release fixture does **not** reproduce the previously reported sustained 3–4 FPS. The earlier current-side fixture capture is invalid because `LockApp`/`LogonUI` owned foreground and that executable used the unoptimized CI profile. The observed current mean/p99 are close to the source-identified mainline baseline; do not claim a confirmed frame-time regression from the old locked/CI capture.

### Limits and final state

- No exact source SHA for the separate smooth post-terrain-change build was found. The comparison above is against source-identified upstream mainline `b8ec73d` on the compact authored fixture; it is not proof of exact parity with the unidentified post-terrain build or a full VoxelOverworld traversal benchmark.
- No performance source change was justified or made. NaturalTerrain production retirement, the canonical voxel spawn lifecycle, and original liquid GPU WIP remain as previously implemented.
- Final Git audit after build/runtime: branch and HEAD unchanged; local main remains `7215bae0d1e242e36eae4efa040c87e4132aa84f`; 64 tracked modifications, 53 untracked, zero staged; `git diff --check` exit 0 (CRLF normalization warnings only). No commit, push, branch switch, reset, rebase, stash, clean, or history rewrite.
- The current Release app is left running in the foreground on the Voxel Overworld as PID 15876.
