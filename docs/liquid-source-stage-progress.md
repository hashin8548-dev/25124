# Original liquid source-stage progress

Status: PARTIAL SOURCE-ORDER KERNEL TRANCHE. The live solver remains the 128-byte / 13-binding interim backend. This is not complete or source-equivalent liquid physics.

## Audit invariant

The source index contains 89 shader programs: 1 source-shaped, 11 adapted candidates, and 77 not implemented. The 89-row source matrix is authoritative. The new WGSL entrypoints remain adapted candidates: translation plus adapter execution does not prove full source parity or host integration.

## Source PBF host order

Per substep: sim.predict → sim.clear → sim.insert → sim.gather → repeat (sim.lambda → sim.delta → sim.commit) → sim.velocity → sim.finalize.
After all substeps: sim.accumulate → sim.pack → sim.anisotropy.

| Source stage | Original sparse bindings / access | Workgroup / dispatch | Current target |
|---|---|---|---|
| sim.predict | 0 Sim, 1 pos RW, 2 vel RW, 3 pred RW, 6 cellCount RW, 7 cellItems RW, 8 voxels RO, 9 fill RW, 11 packed RW, 12 bodies RO, 19 SWE state RO, 20 SWE deposit RW, 21 fine state RO, 22 fine deposit RW, 23 fine restriction RO | 128; ceil(N/128) | Drop-kind gate plus test-only lava codec/cooling, sleeping-lava wake-precedence, heat-plus-in_block wake, and dormant-lava cooling/survival slices; all helper adapter fixtures pass Vulkan/D3D12, but they do not implement full source main or production host controls. |
| sim.clear | 0 Sim, 6 atomic cellCount RW | 128; source host dispatches 4096 workgroups for 524288 counters | New sim_clear; fixture uses 4096 counters / 32 workgroups. |
| sim.insert | 0 Sim, 3 pred RW, 6 atomic cellCount RW, 7 cellItems RW | 128; ceil(N/128) | New sim_insert. |
| sim.gather | 0 Sim, 2 vel RW, 3 pred RW, 6 atomic cellCount RW, 7 cellItems RW, 17 nbr RW, 18 nbrCount RW | 128; ceil(N/128) | New sim_gather; active/region/sleeping-lava gates, 27-cell traversal, 48-neighbor cap and h²×1.1 radius included. |
| sim.lambda | 0 Sim, 1 pos RW, 2 vel RW, 3 pred RW, 5 lam RW, 17 nbr RW, 18 nbrCount RW | 128; ceil(N/128) | New sim_lambda; source density, gradient, constraint, material-pull and sleeping-lava behavior translated; asymmetric CPU-oracle adapter fixture passes Vulkan and D3D12. |
| sim.delta | 0 Sim, 1 pos RW, 2 vel RW, 3 pred RW, 4 pred2 RW, 5 lam RW, 8 voxels RO, 12 bodies RO, 17 nbr RW, 18 nbrCount RW | 128; ceil(N/128) | New source sim_delta translated with packed shape interval sampling, axis-sequential sweep, body proxy resolution, deterministic coincident jitter and correction clamp. Explicit scalar component helpers replace dynamic vector l-value writes in the sweep to avoid Naga HLSL's FXC forced-unroll path. Expanded CPU-oracle/collision fixture (52 slots, 48/0 neighbors, clamp boundaries, 1/16 column and 1/32 interval edges, lower/upper region faces, signed ±1,000,000 origins, body counts 0/1/32) passes pipeline creation and adapter readback on RTX 2050 / Vulkan and D3D12. Full shape topology/body-order parity and production wiring remain open. |
| sim.commit | 0 Sim, 3 pred RW, 4 pred2 RW | 128; ceil(N/128) | New sim_commit; full vec4 copy semantics verified in Vulkan/D3D12 adapter fixture. |
| sim.velocity | 0 Sim, 1 pos RW, 3 pred RW, 4 pred2 RW | 128; ceil(N/128) | New sim_velocity; inactive/active marker and full vec4 velocity semantics verified in Vulkan/D3D12 adapter fixture. |
| sim.finalize | 0 Sim, 1 pos RW, 2 vel RW, 3 pred RW, 4 pred2 RW, 8 voxels RO, 11 packed RW, 12 bodies RO, 17 nbr RW, 18 nbrCount RW | 128; ceil(N/128) | Interim pbf_finalize only; source material/wake/collision behavior absent. |
| sim.accumulate / sim.pack | Shader-specific sparse resource sets | 128; source particle and region dispatches | Interim voxel pack path only, not equivalent. |
| sim.anisotropy | 0 Sim, 1 pos RW, 2 vel RW, 8 voxels RO, 13 anisotropy RW, 17 nbr RW, 18 nbrCount RW | 128; ceil(N/128) | Sparse ABI corrected; existing symmetric single-particle fixture only. Asymmetric numerical parity remains open. |

Bindings above are original dense-resource registry indices; each shader uses a sparse subset. Do not compact or renumber. Writable GLSL SSBOs remain read/write in WGSL even when only loaded. Shape records use voxels(8); neighbor buffers use 17 and 18.

## New source-order WGSL tranche

Target files: `assets/shaders/liquid_source_pbf.wgsl` (seven source-named PBF entrypoints) and `assets/shaders/liquid_source_predict.wgsl` (test-only helper slice; not the source `sim_predict` main).
- sim_clear: ABI [0,6]; atomic reset for global IDs <= Sim.counts.y.
- sim_insert: ABI [0,3,6,7]; active predicted-position filter, floor(position / Sim.a.y), original three-prime hash, atomic bucket append and capacity guard.
- sim_gather: ABI [0,2,3,6,7,17,18]; active/region/sleeping-lava filters, dz/dy/dx 3×3×3 traversal, per-bucket clamp, self exclusion, 48-neighbor cap and h²×1.1 distance gate.
- sim_lambda: ABI [0,1,2,3,5,17,18]; source poly6 density, spiky gradient/rest-density normalization, gradient-square sum, material-dependent pull, regularizer and sleeping-lava marker handling.
- sim_commit: ABI [0,3,4]; copies pred2 to pred for every particle below counts.x.
- sim_velocity: ABI [0,1,3,4]; writes (pred-pos)/dt plus marker to binding 4, or zero when either source activity marker is inactive.
- sim_delta: ABI [0,1,2,3,4,5,8,12,17,18]; source neighbor correction, deterministic coincident jitter, correction clamp, packed 16×16 shape interval sweep, and 48-byte body-proxy collision. The axis sweep uses explicit scalar component branches to avoid the dynamic vector l-value emitted by Naga's HLSL backend.
- Rust layouts/tests assert exact binding vectors.
- Adapter test source_pbf_clear_insert_gather_execute_original_sparse_stages_on_adapter dispatches separate ordered compute passes and reads back counters, bucket item indices, neighbor counts and each stored neighbor for asymmetric multiparticle plus inactive input. NVIDIA RTX 2050 / Vulkan and D3D12 both pass. Adapter test source_pbf_lambda_commit_velocity_match_cpu_oracle_on_adapter compares lambda values and density markers with a CPU formula and checks every vec4 component from commit and velocity, including inactive and sleeping-lava branches; Vulkan and D3D12 both pass. Adapter test source_pbf_delta_matches_cpu_oracle_and_voxel_body_fixtures_on_adapter compares neighbor correction against a CPU oracle and exercises a 48-neighbor set, zero-neighbor particle, deterministic coincident jitter, below/at/above 0.6-radius clamp, inactive/sleeping/out-of-region pass-through, packed shape interval sweep, strict body AABB boundary and body counts 0/1/32. The same expanded fixture now passes pipeline creation and dispatch/readback on NVIDIA RTX 2050 / Vulkan and D3D12.
- The clear/insert/gather fixture uses a reduced 4096-bucket table and four particle slots; the delta fixture uses 52 particle slots. Neither covers the source host production 524288-bucket allocation or 262144-particle capacity. No compiled GLSL oracle or live Bevy rendergraph integration.

## Host lifecycle still required

Source `Sim` uniform is 160 bytes (ten 16-byte slots). The source host writes `counts`, `dims`, `origin`, `a`–`d`, `e`, `f`, and `g` independently. `Sim.e.w` is the transient control mask: bit 0 drop water, bit 1 drop lava, bit 2 wake all sleeping lava, bit 3 include sleeping lava while pending compaction. `Sim.g` is a separate local-space wake sphere; it is not an alias for wake-all. The 160-byte serializer/offset regression passes, but the target runtime still uploads `e = IVec4::ZERO` and `g = Vec4::ZERO`.

Decompiled source-host producer trace:

| Control / event | Source producer and conditions | Upload / lifetime |
|---|---|---|
| Drop water, `e.w & 1` | `Gpu.dropAll()` when lava is live; `Liquid.dropAll()` queues the request and cancels pending water spawns/droplets. Without live lava the host clears its particle state immediately instead of setting the GPU bit. | `Gpu.step` emits the bit only when `simulate && live`; clears `dropKinds` immediately after assembling the uniform. |
| Drop lava, `e.w & 2` | `Gpu.dropLava()` when `lavaLive`; public `Liquid.dropLava()` queues the request and removes pending lava spawns/droplets. | Same `dropKinds` upload-and-clear lifetime as drop water. |
| Wake all, `e.w & 4` | `Gpu.restore(snapshot)` calls `reset()`, restores SoA particles/marks, and sets `lavaWakeAll = true` when restored marks include lava. | Emitted on the next live simulated `Gpu.step`, then `lavaWakeAll` is cleared after uniform assembly. `Gpu.reset()` also clears it. |
| Include sleeping lava during compaction, `e.w & 8` | `Gpu.step` computes `packing = simulate && compaction.idle() && count>0 && secondsSince(lastCompact)>1s`; it sets bit 3 only when `packing && lavaLive`. | Same frame as `compact_clear` / `compact`; transient flag is not stored as persistent state. Gather/anisotropy use it to retain sleeping lava during pack. `sim.predict` itself consumes bits 0–2, not bit 3. |
| Local wake bounds, `Sim.g` | `Gpu.wakeAbout(x,y,z)` accumulates an inclusive integer AABB. Producers include `Gpu.setVoxel` for a removed solid or shape-bearing value while lava is live, and queued `takeLava(..., wake=true)` after `Gpu.takeLava`. | When `simulate && live && lavaLive && wakeCount>0`, host emits center `(lo+hi+1)/2 - anchor` and radius `length((hi-lo+1)/2)+2.5`; otherwise zero. `wakeCount` resets after the simulated uniform upload. |
| Particle append / marks | `Liquid.pour`, `pourLava`, `addDroplets`, and `restore` queue particle/spawn data; append is a separate host SoA producer, not a `Sim.e` flag. | Spawn/material queues and restored marks must be translated into authoritative GPU SoA and count state before source prediction. |

`Sim.g` is independent of bit 2. Drop/wake masks are not wired to target runtime producers yet. Open host work: region-anchor rebasing; ordered spawn/droplet upload; restore/reset and asynchronous snapshot semantics; drop command queue; wake aggregation; compaction clear/compact and counter/readback acknowledgement; body updates; collision snapshot streaming; real SWE/fine owners and transfers; source host synchronization; persistent ownership and render handoff.

## SWE and fine remain disabled

SWE is 512×512; fine is 1024×1024. Existing one-element resources are disabled placeholders. Before enabling branches, implement actual source-sized arrays, host resource owners, shift/rebase lifecycle, all SWE flux/depth/commit/emit/surface/pack and fine sync/wake/advect/velocity/height/commit/surface/restrict stages, and every particle↔grid exchange. Larger placeholders are not ownership.

## Voxel collision boundary and representation incompatibility

Voxel module exports VOXEL_COLLISION_INTERFACE_VERSION = 1, VoxelChunkReadView, VoxelBlockSample and sequenced VoxelChunkEventFeed with absolute XYZ and world/chunk revisions. Inspected read view exposes per-block sample, not a coherent bounded-region snapshot.

Source shape codec: one-based IDs, operational capacity 4096, 128 u32 words (512 bytes) per shape, 16×16 horizontal columns, exactly one lower/upper interval per column quantized at 1/32 voxel. Generic voxel CollisionShape::Boxes may hold multiple AABBs. Two disconnected vertical intervals in one horizontal column cannot be represented: reject the entire shape explicitly; never fill gaps or merge extremes. Strict exact mapping requires horizontal faces on a 1/16 grid and vertical bounds on a 1/32 grid. Off-grid geometry is not silently approximated.

World blocks are 1 m; they do not redefine source particle spacing 0.0625 m or solver-grid resolution. Liquid adapter is read-only and must not modify voxel storage, registry or terrain generation.

## Agent 1 confirmation request

See docs/liquid-voxel-interface-request.md. Interface v1 exists in the tree; confirmation of its stability and a coherent bounded-region snapshot query remains pending.

## Backend/compiler evidence and production gate

Interim 128-byte / 13-binding `pbf_delta` still reproduces its separate FXC/D3D12 X3550/X3511 failure. The original-source `sim_delta` failure was traced to dynamically indexed vector component writes in `source_delta_sweep`: Naga emitted indexed HLSL l-values in the axis sweep, which FXC warned it could not address natively (X3550) and forced to unroll; the subsequent loop failed FXC's unroll limit (X3511, 13 iterations). The translation now selects/updates vec3 components through explicit scalar X/Y/Z branches; source axis order, arithmetic, collision samples and body loop remain. Regenerated Naga HLSL shows calls to `source_delta_component` / `source_delta_set_component` instead of indexed vector l-values. The expanded same-code CPU-oracle/collision fixture now passes pipeline creation and adapter readback on NVIDIA RTX 2050 / Vulkan and D3D12. The interim `pbf_delta` failure remains distinct and unresolved; neither backend was disabled.
No water/lava producer or Big Globe source generation is enabled. Production injection remains deferred until real Bevy rendergraph upload/dispatch, exactly-once solver ownership, collision streaming, static-to-dynamic rendering takeover, persistence/restart and volume conservation are proved.

## 77 source shaders still marked Not implemented

Adapted candidates are also not source-equivalent. The following 77 rows have no target mapping:

sim.compact_clear.comp
sim.compact.comp
swe.shift_state.comp
swe.shift_flux.comp
swe.take.comp
swe.absorb.comp
swe.raise.comp
swe.flux_step.comp
swe.depth_step.comp
swe.commit.comp
swe.emit.comp
swe.surface.comp
swe.pack.comp
fine.fine_shift.comp
fine.fine_shift_cols.comp
fine.fine_sync.comp
fine.fine_wake.comp
fine.fine_adv.comp
fine.fine_vel0.comp
fine.fine_vel.comp
fine.fine_h.comp
fine.fine_emit.comp
fine.fine_commit.comp
fine.fine_surface.comp
fine.fine_shape.comp
fine.fine_restrict.comp
particles.vs_full.vert
particles.vs_particle.vert
particles.vs_sheet.vert
particles.vs_volume.vert
particles.fs_volume_depth.frag
particles.fs_volume_thickness.frag
particles.fs_depth.frag
particles.fs_thickness.frag
particles.fs_sheet.frag
smooth.vs_full.vert
smooth.fs_smooth_h.frag
smooth.fs_smooth_v.frag
smooth.fs_smooth_h2.frag
surface.vs_full.vert
surface.fs_composite.frag
jet.vs_full.vert
jet.fs_composite.frag
jet.vs_jet.vert
jet.fs_jet.frag
lava.vs_full.vert
lava.vs_lava.vert
lava.vs_lava_wide.vert
lava.fs_lava_depth.frag
lava.fs_lava_marks.frag
lava.vs_lava_face.vert
lava.fs_lava_face_depth.frag
lava.fs_lava_smooth_h.frag
lava.fs_lava_smooth_v.frag
lava.fs_lava_smooth_h2.frag
lava.fs_lava_face_marks.frag
lava.fs_lava_shade.frag
lava.fs_lava_light.frag
lava.fs_lava_glow.frag
lava.fs_lava_frame.frag
swe_cull.vs_full.vert
swe_cull.cull.comp
swe_draw.vs_full.vert
swe_draw.vs_swe.vert
swe_draw.fs_swe.frag
fine_cull.vs_full.vert
fine_cull.cull.comp
fine_draw.vs_full.vert
fine_draw.vs_fine.vert
fine_draw.fs_fine.frag
fine_draw.vs_fine_side.vert
fine_draw.fs_fine_side.frag
fine_draw.vs_fine_fall.vert
fine_draw.fs_fine_fall.frag
water_blocks.vs_full.vert
water_blocks.vs_water_face.vert
water_blocks.fs_water_face.frag
## Historical build blocker (2026-11-30; superseded)

A previous test build stopped before running tests because concurrent terrain WIP then had:
- E0525 in src/terrain/voxel_mesh.rs: Startup closure moves static_voxel_collider and implements FnOnce rather than FnMut.
- E0599 in src/terrain/mod.rs: the tuple (stream_terrain_chunks, sync_voxel_chunk_read_views, refresh_terrain_surfaces) does not satisfy Bevy 0.20.1 .chain() schedule config bounds.
- E0505 in src/terrain/mod.rs: FaceTextureMaps is moved while maps.albedo remains borrowed.

Those diagnostics are historical, not the current blocker: the present focused liquid tests compile and execute successfully on both Vulkan and D3D12. The terrain/voxel files remain outside Agent 2 scope and were not changed by this work; this note does not assert the upstream terrain issues were independently corrected by Agent 2.
## Shader frontend validation

A standalone Naga parse/validation test covers `liquid_source_pbf.wgsl` and `liquid_source_predict.wgsl`. The source PBF shader has seven source-named entrypoints (`sim_clear`, `sim_insert`, `sim_gather`, `sim_lambda`, `sim_delta`, `sim_commit`, `sim_velocity`) at workgroup `[128,1,1]`. `liquid_source_predict.wgsl` retains the 160-byte `Sim` and `[128,1,1]` workgroup on all probe entrypoints. Its adapter subsets are: codec `[0,2,3]`; explicit wake precedence `[0,1,2,3,12]`; heat-plus-`in_block` wake `[0,1,2,3,8,12]`; dormant cooling/survival `[0,1,2,3,8]`. The union of helper bindings is `[0,1,2,3,8,12]`, a subset of original full `sim.predict` `[0,1,2,3,6,7,8,9,11,12,19,20,21,22,23]`. The four adapter tests (`source_predict_lava_codec_helpers_match_cpu_oracle_on_adapter`, `source_predict_lava_wake_precedence_matches_cpu_oracle_on_adapter`, `source_predict_lava_heat_threshold_in_block_wake_matches_cpu_oracle_on_adapter`, and `source_predict_lava_dormant_cooling_survival_matches_cpu_oracle_on_adapter`) pass pipeline creation and dispatch/readback on NVIDIA GeForce RTX 2050 / driver 621.14 / Vulkan and D3D12; the separate `source_predict_lava_helper_slices_parse_and_validate_sparse_contract` test passes Naga parse/validation and ABI/workgroup assertions. The wake probes check `e.w & 4`, independent `Sim.g` sphere, strict expanded body AABBs and body counts 0/1/32. The new voxel probe uses the source packed voxel/shape words at binding 8 and checks `LAVA_SET`/`in_block`; dormant-state tests check `lava_kept`, `lava_sunk`, kind-5 death, hot-water/dry cooling and the `rand3` survival gate. The full source `sim.predict` layout, entrypoint and downstream branches are still not translated or production-dispatched.

## Original `sim.predict` source-to-target branch map (audit + independently tested helper slices)

Original interface: workgroup `[128,1,1]`, dispatch `ceil(Sim.counts.x / 128)`, 160-byte ten-vec4 `Sim`; original sparse resources are `[0,1,2,3,6,7,8,9,11,12,19,20,21,22,23]`. In Rust, `predict_layout()` describes these full slots, though it is not wired to a source-main pipeline. Test-only probe subsets: codec/cooling `[0,2,3]`; explicit wake precedence `[0,1,2,3,12]`; heat-plus-`in_block` wake `[0,1,2,3,8,12]`; dormant cooling/survival `[0,1,2,3,8]`. Their union is `[0,1,2,3,8,12]`, not the full prediction ABI. Dynamic body records remain 48 bytes (lo, hi, velocity), with source count in `Sim.origin.w` and maximum count 32. All probe entrypoints use `[128,1,1]` and dispatch `ceil(probe_count/128)`; fixtures dispatch one group.

| Source branch (original `sim.predict.comp`) | Source condition / behavior | Required target owner or dependency |
|---|---|---|
| Invocation and inactive copy | Reject `id.x >= counts.x`; if `pos.w < 0.5`, copy the complete position to predicted and return. | PBF SoA pos(1), predicted(3), exact source count. |
| Material classification and drops (main around lines 1185–1217) | Material is `vel.w`; lava iff mark >= 1.5, sheet water iff mark < 0. Water drop is `e.w & 1`; lava drop is `e.w & 2`. Dropped particles clear pos.w and write predicted xyz with w=0. | Host drop command producers and one-shot upload/clear lifecycle; target e.w is currently zero. |
| Lava region and asleep gate (around 1218–1254) | Lava outside `in_region(pos.xyz)` is copied through. Sleeping means active lava with `pos.w >= 1` and `lava_rest(vel.w)==7`. | Region anchor/dimensions, lava bitfield codec, exact source marker state. |
| Lava wake precedence | For sleeping lava, try wake-all bit 2; otherwise test `Sim.g` sphere when `g.w>0`; then test each body AABB expanded by `Sim.b.x`; then the source heat threshold (`lava_heat(mark) >= LAVA_SET`) plus `in_block(pos)`. | Real host-produced e.w and g; current live body proxy array(12), max32; voxel collision/ownership; no substitute between g sphere and wake-all. |
| Dormant lava cooling and survival | If still asleep, update heat/material using source cooling/water/sink/block tests, write zeroed velocity with encoded mark, and copy or deactivate predicted marker according to source lifetime. | Full lava mark codec, voxel state(8), SWE state(19), fine state(21), and correct source dt. |
| Non-PBF water / grid-ground branch (around 1401–1493) | For water outside the PBF-owned surface, choose SWE or fine surface; if below surface, transfer velocity/mass to corresponding grid deposit and deactivate; otherwise apply gravity, clamp speed, predict position and source survival test. | Real 512×512 SWE and 1024×1024 fine owners, deposits(20,22), restriction(23), shift/rebase and ownership protocol. Current target resources are disabled placeholders. |
| Sheet / waiting / packed particle branch (around 1504–1638) | For `pos.w < 1`, count same-cell crowd using source hash buckets(6,7), use source room limit (water 9 / lava 6), wait marker and compaction state, then attempt fine/SWE join or preserve the waiting marker / promote to packed state. | Source bucket resources and exact state; complete grid ownership/deposit/exchange; pending-compaction lifetime. |
| Awake lava PBF branch (around 1640–1745) | Decode plate/rest/layer/heat; suppress horizontal velocity below set temperature; apply source voxel sweep and dynamic-body push; test lava sink/block/water cooling and world-bottom death; rewrite lava mark and predicted state. | Packed shape field and voxel kind lookup(8), body AABBs(12), exact lava mark transitions and region/world-Y mapping. |
| Active water PBF branch (around 1747 onward) | Gravity and speed clamp; high-speed look-ahead can atomically set the HIT bit in fill(9); source sweep and body push; water-surface interaction, marker/foam changes, downward impact crown/burst/drop branches, low-speed death and below-world death. | Fill(9), packed/material(11), voxel collision(8), bodies(12), host particle/drop ownership and later finalize. |
| Fine-grid exchange (around 1856–1986) | Fine surface ownership, perched/touching/under tests, speed-gated droplet or `fine_join`, and PBF→fine transfer/deactivation. | Complete fine state/deposit/restrict resources with source 1024² origin, 16× refinement and lifecycle. |
| SWE exchange (around 1987–2104) | Source SWE-column ownership, surface/resting/into tests and velocity/deposit transfer; may consume or preserve PBF particle state. | Complete SWE state/deposit owner, source 512² origin/shift/flux, and exchange acknowledgement. |
| Final occupancy/survival side effects (remaining main) | Source low-speed/solid checks and packed/fill interactions affect alive marker and downstream finalization. | Exact fill(9)/packed(11) semantics and subsequent source `sim.finalize`; prediction alone does not own those effects. |

Implemented test-only helper slices in `liquid_source_predict.wgsl`: lava/sheet codec and cooling helpers; `source_predict_in_region`; explicit wake precedence (wake-all bit 2, separate `Sim.g` sphere, strict body AABBs and counts 0/1/32); source voxel-index, solid-top, packed shape interval, `in_block` and `lava_sunk` helpers; heat-threshold-plus-`in_block` wake; source `lava_kept` jitter; and dormant-lava cooling/survival. CPU-oracle adapter probes cover threshold below/at/above `0.2`, kind 1 versus kind 2/kind 5, shape interval lower-inclusive/upper-exclusive boundaries, `lava_sunk`, hot-water versus dry cooling, cold decay and deterministic `rand3` survival/death. The dormant fixture holds `Sim.e.z` and `Sim.f.z` at zero, so its `water_at` proof is voxel-only and does not exercise SWE/fine. The active-water sweep/body branch and water-surface impacts, SWE/fine branches, waiting/packing, fill/HIT side effects, complete main particle state mutation across source branches, host-produced controls/reset timing, and the source main entrypoint remain unimplemented. The separate awake-lava voxel/body probe does not cover those branches. Do not enable a partial prediction gate in the production stage schedule.

### Audited source host control producers and lifetime (decompiled Gpu.java)

- `Gpu.dropAll()` sets `dropKinds |= 1` only while `lavaLive`; without live lava it cancels snapshot/readback/compaction state and clears particle counters instead (`Gpu.java:1367–1383`). `Gpu.dropLava()` sets bit 1 (`dropKinds |= 2`) only while `lavaLive` (`Gpu.java:1412–1415`).
- `Gpu.restore(snapshot)` sets `lavaWakeAll = true` when restored marks include lava (`Gpu.java:1359–1360`). `reset()` clears `dropKinds` and `lavaWakeAll` (`Gpu.java:1435–1443`).
- `takeLava(blocks)` updates voxel state and calls `wakeAbout(x,y,z)` only when the take request carries its wake flag and live lava exists (`Gpu.java:1425–1432`). `wakeAbout` aggregates an integer min/max AABB (`Gpu.java:1775–1788`); uniform assembly converts that aggregate to center/radius in `Sim.g` and adds the source 2.5 expansion (`Gpu.java:1895–1908`).
- During a live simulated step, `going = dropKinds | (lavaWakeAll ? 4 : 0) | (packing && lavaLive ? 8 : 0)` writes `Sim.e.w` (`Gpu.java:1891`). `dropKinds` and `lavaWakeAll` are cleared in that same parameter-assembly block (`1892–1893`); after the `Sim.g` lane is assembled, `wakeCount` is reset for that simulated live step (`1914`). The bit-3 packing condition is tied to pending compaction and live lava, not a general wake request.
- Target Rust still writes `Sim.e = IVec4::ZERO` and `Sim.g = Vec4::ZERO`. None of these host producers, queues, or reset lifetimes are wired into the target. Keep the wake tests on explicit fixture values; do not claim host integration.

The awake-lava voxel/body collision branch is now covered by a separate source-shaped probe and independent CPU oracle; it is not the complete source `sim.predict` main. The next prediction slices are: (1) active-water interaction and packed/fill side effects; (2) SWE/fine transfers only when their real owners exist; (3) append/restore/compaction lifetime and full source-main CPU-oracle adapter fixtures. Append-after-simulation state preservation is not covered. A complete `sim.predict` acceptance gate still requires every source branch, real resource owner, host producer/reset lifetime and downstream stage dependency.
## sim.delta fixture matrix and input classification

| Boundary | Fixture evidence | Classification / status |
|---|---|---|
| Zero neighbors | Active particle with neighbor count 0; output pass-through with no correction. | Source-defined; adapter CPU oracle + Vulkan/D3D12. |
| Maximum 48 neighbors | Particle 0 enumerates all 48 ordered slots. | Source-defined; adapter CPU oracle + Vulkan/D3D12. |
| Duplicate/coincident positions | The 48-neighbor set includes coincident positions; deterministic jitter output is dispatched twice and compared exactly. | Source-defined degeneracy handled by the source jitter branch; Vulkan/D3D12. |
| Correction clamp | Dedicated one-neighbor fixtures exercise below, at, and above the source 0.6-radius clamp. | Source-defined; CPU oracle + Vulkan/D3D12. |
| Inactive / sleeping lava / region edges | Inactive marker, sleeping-lava material marker, active X=-1, last in-bounds X=31.5 and upper-exclusive X=32 are explicit pass-through/addressing records. | Source-defined gates; CPU oracle + Vulkan/D3D12. |
| Shape ID zero | Empty voxel words have zero in shape-ID bits and follow ordinary solid/air handling. | Source-defined no-shape state; adapter path. |
| Valid shape ID and interval | Registered ID 1 addresses the first 128-word payload; source sweep enters the occupied subcolumn. | Source-defined; adapter fixture. |
| Horizontal shape column boundaries | Columns 20/21 contain the interval; lower Z boundary is inclusive, adjacent upper Z boundary selects an empty column. Horizontal coordinate edges are exact 1/16 steps. | Source-defined; same expanded fixture passed on Vulkan and D3D12. |
| Vertical shape quantization | Payload interval [3,4) exercises exact 1/32 lower-inclusive and upper-exclusive boundaries, plus a just-inside upper sample. | Source-defined; same expanded fixture passed on Vulkan and D3D12. |
| Shape ID outside uploaded range / malformed payload | `PbfCollisionWorld::replace_region` rejects every nonzero voxel shape ID above the appended shape count, a misaligned shape table, and tables over 4096 entries before GPU upload. Collision unit tests verify missing ID 1, partial payload, and over-capacity table rejection. | Target defensive input / source invariant violation; tested at CPU region ingestion, intentionally not dispatched to GPU. |
| Disconnected intervals / off-grid geometry | The source payload holds one vertical interval per horizontal column and cannot exactly encode disconnected or off-grid shapes. | Unsupported geometry; reject whole shape before packing. |
| Sweep leaving, grazing and narrow passage | Entering sweep and half-open grazing boundary are covered; a complete exit-path/narrow-gap topology oracle has not yet been added. | Not yet covered; preserve as open test work rather than inferring from entry test. |
| Body count 0/1/32 | Empty body buffer, one body, then 32 ordered records with only record 31 intersecting the particle. | Source-defined count bounds; Vulkan/D3D12. |
| Body AABB boundary, record layout and proxy motion | Strict expanded-low-X boundary remains unchanged; 48-byte body records include lo/hi/velocity; record 31 is reachable at count 32; a translated AABB uploaded between dispatches pushes a particle against its new low-X face. | Source-defined adapter inputs; Vulkan/D3D12. Host Avian-to-body-buffer synchronization remains unimplemented. |
| Body ordering / moving-body response | Record 31 reachability and a translated body AABB between dispatches are tested; overlapping-body tie ordering remains open. sim.delta resolves against current AABB bounds; Avian transform/velocity synchronization is a host responsibility. | Overlap-order fixture and live Avian/body-buffer producer remain open. |
| Negative local coordinate / region boundary | Local X=-1, exact upper-exclusive face X=32, and last in-bounds cell X=31.5 are explicit pass-through/addressing checks. | Source-defined; same expanded fixture passed on Vulkan and D3D12. |
| Signed large origin / region edge streaming | `Sim.origin.xyz` is consumed directly by `floor(position) - origin`; the adapter fixture addresses a solid at local `[1,1,1]` with origins `[-1,000,000,-64,1,000,000]` and `[1,000,000,128,-1,000,000]`. | Source-defined stage addressing; same expanded fixture passed on Vulkan and D3D12. Live world-anchor rebasing, snapshot streaming and chunk-edge updates remain unimplemented. |

The expanded fixture does not claim every row complete. Invalid shape IDs and malformed shape tables are rejected by CPU region ingestion before upload; disconnected/off-grid geometry remains unrepresentable; full sweep-exit/narrow-passage topology and overlapping-body tie ordering remain open; live world-anchor rebasing, coherent snapshot streaming and chunk-edge updates are not implemented.
## Original source sim.predict ABI and element strides

GLSL declarations in the read-only `sim.predict.comp` confirm `layout(local_size_x=128)` and `std140 Sim_block` with ten vec4 lanes (160B): counts uvec4 @0, dims ivec4 @16, origin ivec4 @32, a @48, b @64, c @80, d @96, e ivec4 @112, f ivec4 @128, g @144. Dispatch is `ceil(counts.x / 128)`.

| Binding | Original GLSL element | Access | Element stride | Role / bound evidence |
|---:|---|---|---:|---|
| 0 | `Sim` uniform | Uniform read | 160B | Ten vec4 lanes above; `origin.w` is body count. |
| 1 | `vec4` | Read/write | 16B | Particle position / alive marker SoA. |
| 2 | `vec4` | Read/write | 16B | Particle velocity + material mark SoA. |
| 3 | `vec4` | Read/write | 16B | Predicted particle state SoA. |
| 6 | `uint` | Read/write atomic use | 4B | Spatial hash bucket counts; source neighbor/gather capacity path. |
| 7 | `uint` | Read/write | 4B | Spatial hash bucket particle indices. |
| 8 | `uint` | Read-only | 4B | Packed voxel/shape field; shape payload follows voxel words. |
| 9 | `uint` | Read/write atomic use | 4B | Fill/HIT accumulation. `HIT = 0x40000000`. |
| 11 | `uint` | Read/write | 4B | Packed block/material state used by source particle interactions. |
| 12 | `Body { vec4 lo, vec4 hi, vec4 vel }` | Read-only | 48B | Dynamic rigid-body AABB and velocity; body count at `Sim.origin.w`, source maximum 32. |
| 19 | `vec4` | Read-only | 16B | SWE state; separate 512×512 owner. |
| 20 | `uint` | Read/write atomic use | 4B | SWE deposition accumulator. |
| 21 | `vec4` | Read-only | 16B | Fine-grid state; separate 1024×1024 owner. |
| 22 | `uint` | Read/write atomic use | 4B | Fine deposition accumulator. |
| 23 | `float` | Read-only | 4B | Fine restriction / ownership map. |

Other source constants declared in this shader: `NB=48`, `ROOM=9`, `SHAPE_SHIFT=18`, `LAVA_SET=0.2`, and `LAVA_ASLEEP=7`. These declaration-level sizes and sparse slots are source-confirmed; target runtime resource ownership/capacity, live uploads, atomic reset, and exchange semantics are not yet established by the helper-slice adapter test. Do not infer the full 262144-particle/hash allocation solely from the shader declaration.
## Original sim.delta ABI and element strides

The source `sim.delta.comp` declaration uses sparse bindings `[0,1,2,3,4,5,8,12,17,18]`, workgroup `[128,1,1]`, and dispatch `ceil(Sim.counts.x / 128)`. It shares the exact 160-byte `Sim` ten-vec4 layout listed above.

| Binding | Original GLSL element | Access | Stride |
|---:|---|---|---:|
| 0 | `Sim` uniform | Uniform read | 160B |
| 1 | `vec4` particle position | Read/write | 16B |
| 2 | `vec4` particle velocity/material | Read/write | 16B |
| 3 | `vec4` predicted position | Read/write | 16B |
| 4 | `vec4` second predicted/correction state | Read/write | 16B |
| 5 | `float` lambda | Read/write | 4B |
| 8 | `uint` packed voxel and appended shape words | Read-only | 4B |
| 12 | `Body { vec4 lo, vec4 hi, vec4 vel }` | Read-only | 48B |
| 17 | `uint` neighbor particle indices | Read/write | 4B |
| 18 | `uint` neighbor counts | Read/write | 4B |

Source constants on the stage path: maximum 48 neighbors; shape IDs are decoded from the packed voxel word and index 128-word shape payload records; collision is addressed with `floor(position) - Sim.origin.xyz` against `Sim.dims.xyz`. The focused adapter fixtures use a 52-particle allocation (one workgroup), a 32³ collision test region, and a 32-record body buffer; these test sizes are not the source production capacities. The shader's full declared resource interface and local size are source-shaped, but the current test allocation is intentionally smaller.
## Original source `sim.finalize` remaining boundary

Source audit: read-only `assets/flowcraft/shaders/sim.finalize.comp`, 1268 lines. Local size `[128,1,1]`; dispatch `ceil(Sim.counts.x / 128)`. Original sparse bindings `[0,1,2,3,4,8,11,12,17,18]` (Sim, position, velocity/material, predicted, pred2, voxel/shape words, packed state, Body proxies, neighbors, neighbor counts). `Sim` remains 160B. Particle/neighbor words are 4B, particle vectors are 16B, Body is 48B.

| Source path | Exact source behavior still required | Dependencies / result |
|---|---|---|
| Lifetime and source-stage gates (`main`, lines ~798 onward) | Count bound; handle still-waiting marker (`pos.w` in [0.5,1)), dead predicted marker, source region miss and already-asleep lava; preserve or clear complete SoA lanes in the same branch order. | Original pos(1), vel(2), pred(3), pred2(4), count and region; current `pbf_finalize` is a different interim 128-byte parameter/kernel ABI. |
| Neighbor-derived flow and material coupling | Consume up to 48 ordered neighbors; accumulate Poly6-weighted velocity delta, positional lean and neighborhood density (`about`); derive maximum lava/water heat, sleeping-lava presence, skin/layer state and water weight. | Neighbor list(17), count(18), predicted(3), corrected/pred2(4), velocity/material(2), source smoothing constants. |
| Collision and rigid-body helpers | Source voxel index/rebase, solid-top, shape-cell/fill, shape-out, axis sweep and ordered `push_bodies` AABB resolution; preserve strict expanded bounds and per-body resolution order. | Voxel/shape words(8), body records(12), `Sim.origin/dims/b.x`, source one-interval 16×16 shape representation. |
| Lava classification/layer/rest/thermal transitions | Decode plate/rest/layer/heat; derive tilted/bare/skin layer; below-set heat branch damps/fixes flow, applies heat loss and deterministic death/rest changes; hot branch applies drag/grip, solid-face damping, neighbor stiffness/keep, speed bounds, cooling and water heat loss; adjust rest/sleep state and propagate wake to sleeping neighbors. | `lava_mark`, `lava_kept` (deterministic per-particle random perturbation), `lava_cooled`, `wake_about` (neighbor material writes), voxel kind/sink/water state and source dt. These main branches are not implemented by the predict helper slices. |
| Lava final writes and trajectory | Apply source sleep zero-velocity rule; write updated velocity+mark; sweep from original position through corrected trajectory and then push through each body AABB; preserve the source marker while updating position. | Writes velocity(2) and position(1); source order with `pred2(4)`. |
| Water survival and foam/churn | Neighbor lava heat can probabilistically kill water; otherwise update velocity from neighbor flow, ground friction, damping, isolated-particle slowing, vertical/total/history speed limits; derive packed/crowd state, churn and downward-air foam; preserve sheet/wait sign via `marked`. | Neighbor buffers(17,18), voxel words(8), packed block count/state(11), previous velocity/foam marker(2.w), predicted position(3), position(1). |

Target `liquid_pbf.wgsl::pbf_finalize` is only an interim custom stage. It does not provide the original 160B `Sim`, sparse bindings above, source SoA state transitions, 48-neighbor material coupling, shape-aware sweep, body order, lava thermal/rest/wake behavior, water killing/foam logic or the source host ordering. `sim.finalize` must be ported and validated separately after full `sim.predict`; it is not covered by the prediction helper probes and is not production-equivalent.

Validation boundary: original source `sim.finalize` has been audited for interface and main branch structure only. No source-shaped WGSL translation, CPU oracle or Vulkan/D3D12 adapter fixture exists for this stage in this increment.
### `sim.finalize` exact sparse binding strides

| Binding | Original GLSL element | Access | Stride |
|---:|---|---|---:|
| 0 | `Sim` uniform | Uniform read | 160B |
| 1 | `vec4` current particle position / marker | Read/write | 16B |
| 2 | `vec4` velocity / material mark | Read/write | 16B |
| 3 | `vec4` predicted particle position | Read/write | 16B |
| 4 | `vec4` corrected / second predicted position | Read/write | 16B |
| 8 | `uint` voxel + shape words | Read-only | 4B |
| 11 | `uint` packed block/crowd state | Read/write | 4B |
| 12 | `Body { vec4 lo, vec4 hi, vec4 vel }` | Read-only | 48B |
| 17 | `uint` ordered neighbor particle indices | Read/write | 4B |
| 18 | `uint` per-particle neighbor count | Read/write | 4B |

Source interface is `[0,1,2,3,4,8,11,12,17,18]`, workgroup `[128,1,1]`, dispatch `ceil(Sim.counts.x/128)`. `sim.finalize` does not bind the SWE/fine state buffers directly; its audited source main uses the listed PBF/voxel/body/neighbor resources and must still respect upstream grid ownership and host scheduling.

## Agent 2 — source sim.predict awake-lava voxel/body branch (2026-12-03)

This increment adds one isolated branch probe, not a translated main and not a production dispatch. The probe starts after source admission/wake processing, for an already-active (pos.w >= 1), in-region, awake lava particle. Non-lava, inactive, waiting (pos.w < 1), sleeping, and initially out-of-region inputs are explicit pass-through cases in this branch-only entrypoint. Source drop controls, wait/crowd admission, wake production and main's complete branch ownership are not reimplemented here.

### Source-to-target branch map

| Original GLSL source | Source semantics and order | Target / oracle mapping | Coverage boundary |
|---|---|---|---|
| main lines 1185–1254 | Inactive pos.w < 0.5 copies to pred; classify lava from vel.w; drop gates use Sim.e.w; active lava outside in_region copies through; sleeping means active lava with rest marker 7. Sleeping wake order is wake-all bit 2, then independent Sim.g sphere, then body AABBs, then heat >= 0.2 plus in_block; otherwise execute dormant branch. | Prior probes in liquid_source_predict.wgsl cover wake and dormant helpers. source_predict_awake_lava_voxel_body_probe reproduces branch-local non-lava/inactive/waiting/sleeping/outside pass-through only. | Entry point assumes admission and wake resolution already selected awake lava. It does not execute the full main gates or produce host controls. |
| voxel line 310; solid_top 319; shape_fills 347; is_solid 360 | Dense lookup is floor(world)-Sim.origin.xyz, x-fast in [y,z,x]. Unshaped solidity uses source solid_top; shaped solidity uses the packed shape interval. An out-of-region source voxel lookup returns zero/air. | Reuses source_delta_voxel[_index], source_delta_solid_top, source_delta_shape_cell, source_delta_shape_fills, and source_delta_is_solid in liquid_source_pbf.wgsl. Independent Rust oracle: voxel_index, voxel_at, solid_top, shape_interval, shape_fills, is_solid. | Source OOB-as-air lookup is not permission to convert missing/unloaded world snapshot data to air. Snapshot adapter rejects incomplete input before a collision buffer can be ready. |
| lava_sunk line 378 | Only material kind 6 participates; height byte 0 sinks the whole voxel, otherwise fract(y) < height/255. Evaluated against the particle's starting voxel and original position. | source_awake_lava_sunk at WGSL line 693; independent CPU lava_sunk. | Tests kind 6 at zero and partial-height thresholds, inside and outside. |
| in_block line 393 | For a shaped voxel use shape_fills regardless of material kind. Without a shape ID, only kind 1 and fract(y) < solid_top qualify. This predicate is not equivalent to generic is_solid. | source_awake_lava_in_block at WGSL line 707; independent CPU in_block. | Kind 1 versus kind 2, plus shaped intervals and horizontal shape columns, are separately covered. |
| shape_out line 418 | Starting inside a solid shape, search nearest vertical/horizontal escape in source order; horizontal directions are +X, -X, +Z, -Z, retaining strict-distance tie semantics. | source_delta_shape_out at WGSL line 356; independent CPU shape_out. | Embedded full block and shaped lower-interval fixtures exercise initial depenetration; arbitrary malformed shape payloads are rejected by consumer packing rather than dispatched. |
| sweep line 505 | If start is solid, first shape-out or raise to source solid top plus radius. Then sweep axes X, Y, Z sequentially. Probe endpoint plus signed radius. Shape sub-sampling runs only when shaped, abs(delta)>1/16, and either current voxel or endpoint probe voxel contains a non-zero shape ID; sample count is min(ceil(abs(delta)*16),8), source loop 1..steps. Resolve shape and ordinary faces with source half-open interval and 0.0005 offsets. | Prediction-specific source_predict_awake_lava_sweep at WGSL line 806; independent CPU sweep at Rust line 7662. It intentionally does not call the broader source_delta_sweep: that helper's intermediate-sample gate is different for sim.delta. | Fixtures cover full-block entry/embedded start, high-speed shape crossing and eight-sample cap, shape lower-inclusive/upper-exclusive 1/32 boundaries, horizontal 1/16 column edge, and a 6×6-column 0.375m-wide packed-shape passage traversed by a 0.2m-diameter particle. |
| push_bodies line 684 | Iterate body_index=0..Sim.origin.w in ascending order. Expand each lo/hi AABB by Sim.b.x; hit only on strict interior p>lo && p<hi. Face priority on ties is -X,+X,-Z,+Z,+Y,-Y because each replacement uses strict <. Each chosen exit is resolved with sweep(original_particle_position,exit), not from the previous pushed point. Body.vel is not consumed; this branch applies no rigid-body impulse. | source_predict_awake_lava_push_bodies at WGSL line 908; independent CPU push_bodies at Rust line 7733. | Zero, one, overlapping multiple, order-reversed overlapping, strict boundary contact, and a proxy AABB changed between dispatches. Body records are synthetic test inputs; live Avian-to-buffer synchronization is not implemented. |
| main lines 1640–1670 | For awake lava, subtract Sim.b.y * Sim.a.x from local Y velocity, clamp speed to 30, decode lava mark fields, zero local X/Z when heat < 0.2, then call sweep(original,original+v*dt) followed by push_bodies(original,swept). | Probe WGSL lines 719 onward; independent CPU oracle at Rust line 7787. | GPU test compares all predicted position lanes with source-derived CPU computation. Stored velocity.xyz remains unchanged, as in the source branch. |
| main lines 1671–1703 | Read original voxel. If heat < 0.2, in_block(original) protects lava from death. Otherwise test lava_sunk(original_voxel,original), then kind 5 at the resolved voxel, then (resolved.y + Sim.dims.w) < -70. | Probe WGSL after body resolution; separate starting_voxel and resolved_voxel variables preserve the two positions. CPU oracle mirrors that distinction. | Tests distinguish starting kind-5, resolved kind-5, start lava-sunk, cold kind-1 in_block, and vertical-world death. |
| water_at line 921; main lines 1705–1738 | If still alive and hot, query water at resolved position. First query is voxel-under at p - (0,Sim.b.x+0.04,0), kind 2 or 3; then subtract dt*0.9 and set heat to 0.19 when (packing-1)<0.8 or heat falls below 0.25. Later water_at branches query fine/SWE grids. | Probe executes only voxel-under; Sim.e.z=0 and Sim.f.z=0 in every adapter fixture. Rust oracle independently checks the same voxel offset/kinds and mark result. | Kind-3 voxel-under cooling is tested. Fine/SWE water queries and their resource/ownership semantics are explicitly not covered. |
| main lines 1736–1745 | Write encoded lava_mark(plate,rest,layer,heat) to velocity.w; if dead set position.w=0; write predicted=vec4(resolved,lives) and return. | source_awake_lava_mark, branch writeout in the probe; CPU oracle returns position, velocity and predicted separately. | Integer/marker branch outcomes are exact; material encoding and predicted positions use only the tolerances recorded below. |

The source helper distinctions are intentional: is_solid, in_block, lava_sunk, and shape_fills have different material/shape rules and must not be collapsed into one generic solid predicate. The original prediction sweep also has a distinct endpoint-shape gate from the delta sweep. Both differences are represented directly in the translation and oracle.

### Awake-lava CPU oracle and fixture matrix

src/liquid/pbf_gpu.rs::source_predict_awake_lava_tests implements its own source-derived region indexing, packed-shape interval reader, solidity predicates, shape-out search, axis-ordered sweep, ordered body AABB resolver, mark decode/encode, branch death/cooling decisions and state writeout. It does not call target shader helpers or WGSL-equivalent Rust wrappers. The adapter uploads the same 27 inputs and runs five GPU dispatches, each compared against this independent oracle. The fifth dispatch isolates voxel/body precedence: the voxel sweep first stops at the block face, then the body loop resolves that post-voxel point by re-sweeping from the original particle position.

| Boundary / case family | Fixture details | Classification |
|---|---|---|
| No collision / air | Active hot lava moves through empty negative-coordinate cells. | Source-defined |
| Full block | Sweep enters a kind-1 cube; another input starts embedded and exercises source shape-out/solid-top recovery. | Source-defined |
| Source-specific solidity | Kind 2 has non-zero solid_top but is not unshaped in_block; cold kind-1 in_block survives the otherwise lethal gate. | Source-defined distinction |
| Packed vertical interval | Shape 1 has [8,24); lower endpoint is inclusive and upper endpoint exclusive at 1/32 block precision. | Source-defined |
| Horizontal shape edge | Shape 2 occupies only XZ column (8,8); a swept entry resolves against the 1/16 boundary, and the adjacent exact upper column remains empty. | Source-defined |
| Narrow passage | Shape 3 has a 6×6 empty column tunnel (0.375m width) surrounded by full-height columns; a radius-0.1 particle traverses the tunnel. | Source-defined |
| High-speed shape sweep | A long path enters an endpoint shape voxel and exercises the original maximum-eight intermediate samples. | Source-defined |
| Multiple voxel/body candidates | Multiple overlapping bodies are resolved in ascending list order; reverse order changes the selected sequential result. Each body exit re-sweeps from the original particle point. | Source-defined ordering |
| Body cardinality and bounds | No body, one body, multiple overlapping bodies, and exact expanded-AABB boundary contact. | Source-defined |
| Proxy refresh | The same binding-12 buffer is updated to a moved AABB before a later dispatch and changes the output. | Source-defined consumer behavior; synthetic proxy upload |
| Body velocity | Proxy velocity values are populated but do not cause a particle impulse in this branch. | Source-defined |
| Lava death | Start kind 6 at height byte 0; partial kind-6 height inside/outside; kind 5 at original/resolved point; vertical world-bottom test. | Source-defined |
| Heat and water | Hot lava, voxel-under kind-3 water cooling to mark 0.19; cold horizontal velocity suppression; active mark write. | Source-defined; other SWE/fine water queries unsupported in this fixture |
| Region and coordinates | Negative region origin, exact upper-exclusive X cell, initially out-of-region pass-through, and source lookup's OOB-air behavior during a sweep. | Source-defined |
| Unrelated states | Non-lava, waiting marker (pos.w=0.75) and sleeping lava pass through unchanged in this branch-only entrypoint. | Source-defined pass-through at this probe boundary; full main gates remain outside the probe |

Exact assertions cover alive marker, original position lanes, stored velocity XYZ, and predicted alive state. Floating-point assertions use 2e-5 on predicted XYZ and 1e-4 on encoded material mark; no wider epsilon is used. Both backends passed with the same branch outcomes. No backend-specific discrepancy was observed.

### Tested shader ABI and dispatch boundary

This test-only entrypoint uses original sparse binding numbers for resources it actually consumes: [0,1,2,3,8,12]. It is a reduced subset of the complete source sim.predict sparse interface, which remains [0,1,2,3,6,7,8,9,11,12,19,20,21,22,23].

| Binding / lane | Tested element | Layout |
|---|---|---|
| 0 Sim | Ten vec4 lanes: counts @0, dims @16, origin @32, a @48, b @64, c @80, d @96, e @112, f @128, g @144 | 160 bytes, uniform |
| 1 position | vec4 | 16-byte stride |
| 2 velocity/material | vec4 | 16-byte stride |
| 3 predicted | vec4 | 16-byte stride |
| 8 voxel_words | u32 dense voxels followed by packed shape words | 4-byte stride |
| 12 SourceBody | lo: vec4, hi: vec4, vel: vec4 | 48-byte stride |

Workgroup is [128,1,1]. The fixture has 27 particles, so dispatch_workgroups(ceil(27/128),1,1) is [1,1,1]; the entrypoint returns for global_id.x >= Sim.counts.x. The dense fixture uses a 12×10×12 test region with a negative origin and shape records following the 4-byte voxel words. This is not the production 128×96×128 collision cache. Binding 12 is a three-record buffer; Sim.origin.w controls the source body count per dispatch.

The full source sim.predict buffer interface is still outstanding. The fixture sets Sim.e.z=0 and Sim.f.z=0 to keep water_at in its voxel-under branch. It does not bind/fake the SWE, fine, fill, packed-block, grid-deposit or restriction resources. It does not claim full-main ABI validation.

### Snapshot v2 consumer assessment and bounded adapter

The actual Agent 1 API is VoxelCollisionSnapshot<'a> in src/voxel/snapshot.rs, with public VoxelSnapshotAvailability, VoxelSnapshotSample and revision accessors. It borrows a complete immutable VoxelChunkRegion, BlockStateRegistry, CollisionShapeTable, unloaded-chunk set and world identity string. new(...) validates dimensions, bounds, registry fingerprint, shape-table correspondence and source region. sample/for_each_cell return explicit Loaded, Unloaded, Missing, or OutOfDimension; loaded air is Loaded with state=None and collision_shape_id=0. The shape table exposes a pinned revision and deterministic one-based IDs, 256 horizontal columns per shape, each with a lower/upper 1/32 interval. These intervals directly match the source solver's 128-word-per-shape table.

The synthetic consumer test in voxel_snapshot_v2_consumer_tests::pack_solver_region implements this mapping:

1. Select one terrain tile whose absolute X/Z origin is 128-block aligned (8×8 source chunks, 64 chunks total). Choose a 96-block Y band inside DimensionBounds; pass absolute origin and [128,96,128] to VoxelCollisionSnapshot::new. VoxelChunkRegion is exactly the 8×8 chunk tile, while the snapshot bounds the vertical slice.
2. Pin and validate interface_version()==2, world ID/revision, shape-table revision and expected absolute rebase origin before traversing. Re-check the supplied revision token after CPU packing and immediately before an eventual upload is accepted.
3. Traverse cells through for_each_cell. Convert absolute positions to local coordinates and write the source dense index ((localY*128+localZ)*128+localX). Canonical loaded air (state=None, shape ID 0) maps to word 0. Any Unloaded, Missing or OutOfDimension cell rejects the entire candidate; none are treated as air.
4. Non-air block_id requires an explicit block-to-source-kind mapping. The fixture only maps minecraft:stone to kind 1; unknown kinds fail closed. There is no universal voxel-to-particle or material conversion.
5. Keep one-based shape IDs unchanged only while the exact pinned shape-table revision is retained and records are contiguous. Pack source word kind | (shape_id<<18); append exactly 128 u32 words per record, each containing the two adjacent 16-bit [lower,upper] columns. A shape-table revision change requires rebuilding voxel IDs and the full shape payload.
6. Capture every loaded source chunk's [chunk_x,chunk_z] and chunk_revision. A Revised notice invalidates that chunk even if a per-instance counter is reused; Unloaded removes the previous cached collision immediately. If the event feed reports resync_required, discard the affected cache and request a new snapshot. A world rebase invalidates the entire 128×96×128 tile.
7. Keep the snapshot and borrowed source region/registry/shape table alive until CPU packing and validation have completed. The packed u32 array is owned; retain its staging bytes through the staging-buffer copy submission and completion. Compare against the current world/revision token obtained from the owner/event feed before accepting the upload; snapshot.matches_revision compares the supplied token with the borrowed snapshot and cannot independently discover a newer world epoch.

Current API limitations that must be preserved in the consumer contract:

- VoxelChunkRegion::new requires a complete 64-chunk tile. If an in-tile source chunk is missing, region construction fails before a snapshot can expose a per-cell Missing/Unloaded marker for that hole. The synthetic fixture confirms a 63-chunk tile is rejected. Do not substitute air or pack a partial tile.
- A chunk already present in the borrowed region samples Loaded; changing only the unloaded marker set does not mutate that immutable region into an unloaded state. The owner must publish a replacement region/revision and the consumer must use VoxelChunkEventFeed notices to invalidate cached data. The v1 lifecycle feed is separate from snapshot version 2: events_after(sequence) returns retained notices and resync_required after its bounded 4,096-notice history is overrun.
- The borrowed snapshot cannot enforce that the world owner assembled every region chunk from the same world epoch. The producer must provide one immutable epoch; the consumer's event-feed cursor/current world token must be checked at acceptance time. Agent 2 now has a revision-safe GPU consumer adapter in src/liquid/collision_snapshot.rs, but the live world snapshot producer, owner epoch lock and Bevy render-graph streaming system are not integrated.

Memory/upload budget for one maximum tile: 128*96*128 = 1,572,864 dense u32 words (6,291,456 bytes). The maximum shape payload is 4096*128 u32 words (2,097,152 bytes). Combined source voxel/shape storage is bounded at 8,388,608 bytes (8 MiB), excluding reusable CPU/GPU staging bookkeeping. One changed 16×96×16 chunk contains 24,576 u32 words (98,304 bytes) before source-layout scattering. The current test packer materializes an owned full dense region and shape payload; a production consumer should reuse bounded allocations and batch/coalesce row updates rather than allocate per-cell objects. A shape-table change or world rebase requires a full repack; a chunk revision change can invalidate only that chunk's CPU cache before the source-layout upload is batched.

The original snapshot fixture remains a CPU-only packer test. Agent 2's separate revision-safe GPU consumer in src/liquid/collision_snapshot.rs now uploads the packed voxel and shape payload with a real wgpu buffer copy, waits for the queue submission, and only then returns a generation-tagged acceptance receipt. Its dispatch method revalidates the owner epoch and feed cursor and runs the caller's collision-dependent queue-submit callback while that epoch guard remains held; a replacement-pending, stale or invalidated cache never reaches the callback. The adapter still requires a production owner implementation of CollisionRevisionSource::with_current_revision that holds one coherent lock across world ID/revision, shape revision, absolute rebase and event-feed sequence; the live Bevy render graph remains unwired.

### Revision-safe GPU collision snapshot consumer

Agent 2 implementation: src/liquid/collision_snapshot.rs, re-exported from src/liquid/mod.rs. It consumes Agent 1's borrowed VoxelCollisionSnapshot and retains no canonical chunk, block-registry or shape-table ownership. The owner supplies CollisionSnapshotRevision (world ID/revision, shape-table revision, absolute rebase origin, event-feed sequence), a CollisionEventSource, and an implementation of CollisionRevisionSource::with_current_revision. That callback must hold the same owner epoch guard used by chunk publication until the callback returns; the event-feed writer must serialize its sequence update under that guard.

The consumer requires interface version 2, dimensions [128,96,128], a complete aligned 8×8 source-chunk tile, exactly 64 unique chunk owners, and absolute X/Z origin equal to the first source chunk coordinate multiplied by 16. It records all 64 chunk revisions and verifies every traversed sample reports the matching source chunk coordinate/revision. It packs x-fast dense little-endian u32 voxel words and exactly 128 u32 words per pinned shape record, with source kind | (shape_id<<18). This fixture has one full-cube shape and uploads 6,291,968 bytes (1,572,864 voxel words plus 128 shape words). Maximum with 4096 shape records is 8 MiB.

Upload path: RenderDevice creates an upload staging buffer and a target associated with the packed revision tag; a command encoder copies staging to target; RenderQueue submits; RenderDevice::poll waits for that submission. The final pre-submit token/feed/generation validation holds the owner epoch guard through RenderQueue::submit. A GpuCollisionUploadReceipt is returned only after completion and a final owner-epoch/feed-sequence/generation check accepts the buffer as active. Snapshot identity/revisions are checked at acquisition, after packing, atomically before submission and after GPU completion. A new staging generation clears the old active allocation while its replacement is being prepared.

Every chunk notice inside the 8×8 owned tile invalidates the whole staged allocation; world identity/revision changes also invalidate it. The packed cell's source chunk coordinate and per-cell chunk revision must match the exact 64-entry ownership/revision map before any upload is eligible. An event-feed overrun/resync_required increments the invalidation generation and requires a complete fresh snapshot. Missing, Unloaded and OutOfDimension samples, a missing block-kind mapping, a non-zero shape on canonical air, an invalid shape ID/table, incomplete tile ownership, stale per-chunk/world/shape revisions and stale rebases reject the candidate; only Loaded canonical air with shape ID zero maps to zero. Each in-flight target is held in a StagedCollisionBuffer tagged with the full snapshot identity and generation. Stale queue completions cannot publish over a newer generation.

Dispatch is intentionally callback-scoped. with_active_buffer_for_dispatch checks the event feed and current revision, then invokes the caller's GPU queue-submit closure while the owner epoch guard is still held. The caller must encode and submit collision-dependent work inside that closure rather than retaining the buffer for later; the tests assert that the owner revision mutex remains held at the upload queue-submit boundary and during the GPU readback submission. This closes the validate-then-submit window that a detached buffer getter would leave.

The four tests selected by collision_snapshot_ cover: actual upload/readback and byte-level voxel/shape checks; older completion versus nested newer generation; bounded-feed overrun, invalidation and complete resnapshot; revision changes during packing, after packing, before submission, during GPU upload (the last injects a Revised notice in the owned tile), and after GPU completion before publication; Loaded/Revised/Unloaded invalidation; stale world ID/revision/shape/rebase; 63/64 ownership; and Loaded air versus Missing, Unloaded, OutOfDimension. Explicit Vulkan and D3D12 results are recorded below.
 
### Verification record

Hardware: NVIDIA GeForce RTX 2050, driver 621.14, WGPU 30.0.2. Backends selected explicitly through LIQUID_TEST_BACKEND=vulkan and LIQUID_TEST_BACKEND=dx12. Pipeline creation and dispatch/readback both ran on each backend.

| Command selector | Vulkan | D3D12 |
|---|---:|---:|
| collision_snapshot_ | 4 passed, 0 failed (real 6,291,968-byte upload/readback, epoch-lock dispatch, revision races, stale completion and resnapshot) | 4 passed, 0 failed (same GPU upload/readback and race matrix) |
| source_predict_awake_lava_voxel_body_matches_independent_oracle_on_adapter | 1 passed, 0 failed (27 cases × five dispatches) | 1 passed, 0 failed (27 cases × five dispatches) |
| source_predict_lava_ | 5 passed, 0 failed | 5 passed, 0 failed |
| source_pbf_delta_matches_cpu_oracle_and_voxel_body_fixtures_on_adapter | 1 passed, 0 failed | 1 passed, 0 failed |

Snapshot adapter CPU test: snapshot_v2_consumer_packs_solver_tile_and_rejects_stale_or_incomplete_inputs — 1 passed, 0 failed. The pre-existing collision and shape unit suites had passed in the live re-baseline (7/7 each). Final `cargo check` and collision-test target compilation pass; `rustfmt --check --edition 2024 src/liquid/collision_snapshot.rs src/liquid/mod.rs src/liquid/pbf_gpu.rs` and `git diff --check` pass. Cargo check reports 11 pre-existing warnings in unrelated config/terrain/reference-ABI code; the new consumer adds none. Git emitted only the existing LF-to-CRLF working-copy notices on unrelated modified tracked files.

PowerShell commands from repository root:

$env:LIQUID_TEST_BACKEND='vulkan'
cargo test --offline --profile ci --jobs 1 collision_snapshot_ -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='dx12'
cargo test --offline --profile ci --jobs 1 collision_snapshot_ -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='vulkan'
cargo test --offline --profile ci --jobs 1 source_predict_awake_lava_voxel_body_matches_independent_oracle_on_adapter -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='dx12'
cargo test --offline --profile ci --jobs 1 source_predict_awake_lava_voxel_body_matches_independent_oracle_on_adapter -- --nocapture --test-threads=1
cargo test --offline --profile ci --jobs 1 snapshot_v2_consumer_packs_solver_tile_and_rejects_stale_or_incomplete_inputs -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='vulkan'
cargo test --offline --profile ci --jobs 1 source_predict_lava_ -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='dx12'
cargo test --offline --profile ci --jobs 1 source_predict_lava_ -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='vulkan'
cargo test --offline --profile ci --jobs 1 source_pbf_delta_matches_cpu_oracle_and_voxel_body_fixtures_on_adapter -- --nocapture --test-threads=1
$env:LIQUID_TEST_BACKEND='dx12'
cargo test --offline --profile ci --jobs 1 source_pbf_delta_matches_cpu_oracle_and_voxel_body_fixtures_on_adapter -- --nocapture --test-threads=1
cargo check --offline --profile ci --jobs 1
rustfmt --check --edition 2024 src/liquid/collision_snapshot.rs src/liquid/mod.rs src/liquid/pbf_gpu.rs
git diff --check

### Remaining source and integration work

This increment does not complete sim.predict or imply production behavior. Remaining original branches include the complete main admission/drop/wake flow, waiting/crowd/hash/compaction and restore/append lifetime, active-water voxel/body sweep, water-surface/impact/foam/drop and fill/HIT effects, packed block/material interactions, and full SWE/fine water ownership queries and exchange. The full 15-binding sim.predict interface still needs real host-owned buffers and branch-complete CPU-oracle fixtures. sim.finalize remains a separate source stage with neighbor-derived flow/material coupling, lava thermal/rest/wake changes, water foam/survival and final writes; the current interim pbf_finalize is not equivalent.

Host Sim.e.w drop/wake/packing producers, Sim.g wake sphere construction, their reset/one-shot lifetime and append/restore/compaction are not integrated. Target host currently uploads Sim.e=0 and Sim.g=0. The revision-safe GPU collision snapshot consumer is a callable Agent 2 adapter, not a live render-graph system: production snapshot acquisition/epoch locking, continuous event-feed subscription, region-rebase coordination, collision-cache scheduling and consumer-to-predictor binding remain unintegrated. Synthetic Body buffers do not prove live Avian transform/body synchronization. SWE/fine owners, render graph integration, liquid particle/lava rendering, persistence, water/lava injection and volume conservation remain incomplete. Keep the awake-lava entrypoint test-only and do not schedule it in production.

## Production collision upload and render integration — partial (2026-12-03)

The consumer upload path is being moved from a synchronous `stage_snapshot` completion to an asynchronous generation-tagged ticket. Upload submission is queued without a device wait; a queue completion callback marks the pending operation complete. `poll_pending_uploads` performs the owner/feed/generation revalidation and is the only path that can activate a completed allocation. Blocking waits remain under `cfg(test)` helpers.

`CollisionSnapshotGpuPlugin` extracts the shared consumer to RenderApp and performs non-blocking device polling plus retired-allocation collection during `RenderSystems::Prepare`. This is GPU completion/retirement housekeeping, not yet automatic production snapshot acquisition or acceptance: the checked-in Agent 1 surface still needs a concrete owner-epoch adapter that exposes a borrowed snapshot, event cursor, and world/shape/rebase token under one coherent guard. Do not combine independent chunk-store and event-feed locks to emulate that contract.

Active collision dispatch is callback-scoped. Its queue submit callback runs under the owner epoch guard and holds an allocation lease until `RenderQueue::on_submitted_work_done`; retiring a generation drops the active reference but retains the allocation while any dispatch lease is in flight. This path does not pool/reuse buffers prematurely.

Production acceptance scheduling, an Agent 1 production owner adapter, scheduled 64-chunk snapshot acquisition, actual collision RenderGraph binding, and full source solver integration remain open. The awake-lava voxel/body probe remains test-only. No claim is made for complete `sim.predict`, `sim.finalize`, SWE/fine, Avian, rendering, persistence, conservation, or generated-fluid injection.

The async refactor and dispatch-retirement regression tests require successful compilation and fresh Vulkan/D3D12 runs before this tranche can be accepted; the previous synchronous-consumer backend results do not automatically validate the new lifecycle code.

## Production collision upload and RenderApp integration — partial (2026-12-04)

### Production owner adapter

Agent 2 now implements `CollisionRevisionSource` for Agent 1's `VoxelWorldOwner` without changing any `src/voxel` owner files. Long packing holds an immutable `Arc<VoxelWorldEpoch>` acquired with `read_epoch`; short validation/submit/accept/dispatch callbacks use `with_current_epoch` so the owner's read guard remains held through the critical queue operation. The snapshot comes directly from `VoxelWorldEpoch::collision_snapshot`, retaining the borrowed region/registry/shape-table ownership in the Agent 1 epoch.

The owner publication sequence and chunk lifecycle feed sequence are separate namespaces and are both retained in `CollisionSnapshotRevision`/`CollisionSnapshotBufferTag`. `owner_epoch_sequence` changes for world, shape/registry, rebase, region and chunk publications; `event_feed_sequence` is replayed only through `VoxelWorldEpoch::chunk_event_feed().events_after()`. Do not use `VoxelWorldEpoch::events_after()` for chunk invalidation; that method is keyed by the distinct owner sequence. Region replacement's 64 chunk notices, chunk revise/load/unload notices, and feed overrun are handled by the pinned canonical chunk feed; owner-token changes cover shape rebuilds, rebases and owner/world changes.

`CollisionSnapshotOwner` is an extracted Bevy resource containing the shared `Arc<VoxelWorldOwner>` and an explicit source-block-to-solver-kind map. `CollisionSnapshotGpuPlugin` extracts it with the shared consumer and schedules `prepare_collision_snapshot_gpu` in `RenderSystems::Prepare` before bind-group preparation. Each render prepare step pins one owner epoch, polls and validates completed uploads against the live owner, and starts a new async upload when neither active nor pending bytes match that owner revision.

### Async acceptance and lifetime

`stage_snapshot` now submits upload work and returns `CollisionSnapshotUploadTicket { generation, uploaded_bytes }`; it does not wait for the GPU. A WGPU queue completion callback marks the pending operation complete. The next non-blocking render prepare poll performs the final world/shape/rebase/owner-sequence/chunk-feed/generation check while holding the current owner epoch guard before publishing an active allocation. Blocking waits exist only in `#[cfg(test)]` helpers.

Collision-dependent work is exposed through `with_active_buffer_for_dispatch`: the consumer validates the current owner/feed/generation, then calls the queue-submit closure while the owner guard is held. A dispatch lease increments the allocation's in-flight count and is released only by `RenderQueue::on_submitted_work_done`. Replacing or invalidating an active generation moves its allocation to a retired list; it is retained while submitted dispatches reference it and dropped only after the completion callback releases the final lease. No buffer pool/reuse path is introduced.

### Regression coverage added; execution blocked

New tests in `collision_snapshot.rs` use Agent 1's real `VoxelWorldOwner` and assert the distinct owner/feed cursors, Revised/Loaded/Unloaded notices, 64 notices on full region replacement, rebase owner-sequence changes without false chunk-feed increments, shape-table rebuild revisions, and a new-world cursor reset. A second test schedules the same upload-prepare system in a Bevy schedule with real `RenderDevice`/`RenderQueue`, pins a full 64-chunk owner epoch, supersedes an in-flight generation with a full region replacement, then checks active generation metadata and GPU readback. This schedule harness is a production-system integration fixture; it is not a claim that the main terrain runtime already installs the owner resource.

`cargo check --offline --profile ci --jobs 1` passes after the owner adapter, RenderApp system and test additions (12 pre-existing warnings in other config/terrain/reference-ABI code; no new consumer warnings). `rustfmt --edition 2024 src/liquid/collision_snapshot.rs src/liquid/mod.rs` passes. Test-target verification is blocked by existing unrelated checkout issues: `cargo check --tests` stops at `src/voxel/catalogue.rs:693` (`String == NamespacedId` type mismatch), while `cargo test --no-run` on this Windows host also fails mapping cached `libtest`/`serde` metadata with paging-file error 1455 and rustc `STATUS_STACK_BUFFER_OVERRUN`. The new Agent 2 Vulkan/D3D12 tests therefore have not been executed against this latest owner integration. Earlier 4/4 backend results are from the previous async consumer iteration and must not be cited as verification of this production tranche.

### Still open

The normal terrain runtime still does not create/publish this `VoxelWorldOwner` into `CollisionSnapshotOwner`; callers must explicitly install the owner and source-kind mapping. `TerrainChunkData` does not yet provide the complete normal runtime owner snapshot schedule. The consumer's dispatch callback is available but is not bound to the actual PBF source collision compute/render graph. The current tests do not prove normal terrain generation -> owner publication -> RenderApp Extract -> Prepare -> collision dispatch in the running app. These are remaining integration gates, along with an executable test binary on a functioning Windows test build environment.

The awake-lava voxel/body probe remains test-only. No full `sim.predict`, `sim.finalize`, SWE/fine, Avian coupling, liquid rendering, persistence, conservation, or generated-fluid injection is claimed.


## Production owner / PBF collision integration follow-up (2026-12-04)

### Owner epoch and source-kind integration

Agent 2 now installs a terrain-side VoxelWorldOwner bridge in src/terrain/mod.rs. Owners are constructed only from an actual TerrainChunkRoot that has both a complete VoxelChunkRegion and its canonical BlockStateRegistry. One owner is retained per region origin. Region revision changes, registry/shape-table changes, world changes and owner replacement publish into the Agent 1 owner contract; a changed active owner invalidates the GPU consumer before it is installed. WorldOrigin is converted to an exact integral block origin and published with publish_rebase. A region is eligible only when its X/Z tile origin matches that rebase and its vertical extent covers the solver's 96-block range. Missing or ambiguous owner coverage clears the resource and fails closed.

The bridge does not mutate src/voxel/**. It consumes the owner epoch API as published by Agent 1. CollisionSnapshotOwner::set_owner_from_registry derives source-kind sentinels from the currently pinned registry: canonical states with CollisionShape::None map to kind zero; states with collision geometry map to kind one. The collision shape ID and packed shape records remain sourced from the matching CollisionShapeTable; the mapping does not infer shape geometry or special-case material names. Registry replacement naturally rebuilds the derived mapping on the next snapshot generation.

### Async acceptance, GPU leases and PBF binding

The async RenderApp upload/acceptance path remains in place. Upload staging returns a generation ticket without a production GPU wait. Render prepare polls completion and accepts only after current owner epoch, chunk-feed cursor, shape/rebase revision and generation checks. The owner epoch adapter uses chunk_event_feed().events_after() for the chunk-feed cursor; the distinct owner publication sequence is checked separately.

CollisionSnapshotBufferLease holds the accepted allocation while prepared PBF bind groups refer to it. The main PBF collision storage binding (shader binding 9) and anisotropy collision binding (binding 8) now use this accepted owner buffer rather than the legacy PbfCollisionWorld voxel-word buffer. The PBF render-graph dispatch system revalidates the active tag/generation and records/submits the collision-dependent command encoder inside with_active_buffer_for_dispatch, while the owner epoch read guard and submission lease are held. Retired allocations are retained while either a prepared allocation lease or a submitted dispatch callback still references them. No buffer pooling or premature reuse is introduced.

Production generated-fluid seed ingestion is explicitly disabled (GENERATED_FLUID_INJECTION_ENABLED = cfg!(test)). Missing/stale owner data pauses collision-dependent dispatch; seeds are not drained without an accepted collision lease. This gate remains until collision dispatch, the full solver lifecycle, persistence and conservation have independent validation.

### Verification - GPU backends

Hardware: NVIDIA GeForce RTX 2050. Commands were run on the connected Windows checkout in the ci profile, with LIQUID_TEST_BACKEND selected explicitly.

| Test selector | Vulkan | D3D12 |
|---|---:|---:|
| collision_snapshot_ | 7 passed, 0 failed | 7 passed, 0 failed |
| source_kind_map_is_derived_from_collision_shape_semantics_not_material_names | 1 passed, 0 failed | 1 passed, 0 failed |

The seven collision tests include canonical Agent 1 owner/feed cursor and lifecycle coverage, stale-completion and event-feed-overrun behavior, current-revision rejection at upload boundaries, scheduled 64-chunk owner upload/acceptance and full dense readback, dispatch lease retirement, and fail-closed dimension/availability validation. The 64-chunk test read back 6,291,456 bytes on each backend. The lease test submitted two GPU buffer copies from the accepted allocation, invalidated/retired it while both queue submissions were in flight, and observed the retired allocation remain pinned until completion callbacks ran. Both backends reported the test adapter as NVIDIA GeForce RTX 2050 (DiscreteGpu).

cargo check --offline --profile ci --jobs 1 passed after the production terrain owner bridge and PBF bind-group/dispatch changes. cargo check --tests --offline --profile ci --jobs 1 also passed. rustfmt --edition 2024 --check for src/liquid/collision_snapshot.rs, src/liquid/pbf_gpu.rs, src/liquid/mod.rs and src/terrain/mod.rs, plus git diff --check, passed. Existing unrelated config/terrain/reference-ABI warnings remain.

### Remaining proof boundary

The normal terrain generator still constructs TerrainChunkData with voxel_region: None; therefore the new terrain bridge cannot install an owner in the default generated world until Agent 1's production terrain path provides the complete region and matching registry. The debug-only manual voxel fixture is not a substitute for the normal production owner publisher. The 64-chunk owner test exercises the real Agent 1 owner API, GPU upload system and device, but its Bevy schedule harness is not a full default-app terrain-to-Extract-to-RenderApp-to-PBF-dispatch test.

The PBF render graph now consumes the accepted collision buffer in source code, but no live PBF dispatch was executed in this verification pass. With generated-fluid injection deliberately disabled, the normal application has no generated PBF particles to drive that dispatch. The bridge, PBF bind-group path and actual queue submission path compile; a complete running-app collision dispatch, full sim.predict / sim.finalize, SWE/fine, Avian coupling, liquid rendering, persistence and conservation remain unproven. Do not enable generated-fluid injection until those gates close.


### Additional PBF shader / runtime verification (2026-12-04)

The shader_parses selector passed 3/3 on both explicit backend selections: anisotropy_shader_parses_validates_and_uses_reference_bindings, pbf_compute_shader_parses_and_validates, and voxel_pack_shader_parses_and_validates. These are Naga shader parse/validation tests; they do not execute a PBF render-graph dispatch.

The non-test application binary built successfully with cargo build --offline --profile ci --jobs 1. Launching it with PHYSICS_SANDBOX_VOXEL_FIXTURE=1 --human-smoke-test initialized Bevy, selected NVIDIA GeForce RTX 2050/Vulkan and entered Simulation, but exited with code 1 after a worker-thread assertion in bevy_image/src/image.rs:1131 (pixel-data byte length/format mismatch: 4,194,304 versus 5,592,404). The owner-install and accepted-snapshot diagnostics did not appear before the panic. Treat this as an app-level blocker; it is not evidence of owner extraction/acceptance or live PBF dispatch.

### Running-app blocker backtrace detail (2026-12-04)

A second launch with RUST_BACKTRACE=1 reproduced the same startup failure. The trace identifies the call chain as `bevy_image::image::Image::new` -> `physics_sandbox::blocks::image_with_rgba8_mip_chain` -> `physics_sandbox::blocks::complete_texture_loads` (the decoded `DecodedOldPbrNormal` map path). At 1024x1024 RGBA8, Image::new expects 4,194,304 base-level bytes but receives 5,592,404 bytes, consistent with an oversized/full mip-chain payload being passed as one base level after `generate_rgba8_mip_chain` rejects it and `unwrap_or((base_level, 1))` preserves the original vector. This is a separate pre-existing block texture loading issue; it was not changed in the collision work. The app aborts before the terrain owner install/accepted-snapshot diagnostics, so this run cannot prove owner extraction or collision dispatch.
