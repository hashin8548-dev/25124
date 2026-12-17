# Original Liquid Host and Resource Lifecycle Matrix

Authority: `Gpu.java`, `Gpu$Core.java`, `Liquid.java`, and the original shader index under the read-only source tree. Decompiled Java is used to recover host orchestration and allocation/write intent; original GLSL/class behavior remains authoritative. Target paths below were inspected at the current 25124 checkout.

## Original host allocations and target ownership

Source `Liquid.VOXELS = 128 × 96 × 128 = 1,572,864`. All byte sizes below are derived from the decompiled `Gpu()` constructor and the fixed source constants.

| Source resource | Source bytes / stride | Current target counterpart | Status |
|---|---:|---|---|
| pos, vel, pred, pred2, pos2, vel2 | 4,194,304 B each; vec4/u32-aligned 16 B records | `reference_positions`, `reference_velocities`, `reference_predicted`, `reference_corrected`, `reference_positions2`, `reference_velocities2` | Six full-capacity sidecars are reserved; current interim PBF uses the related live SoA storage with a non-source 13-binding layout. pos2/vel2 compaction behavior is not dispatched. |
| lam | 1,048,576 B; f32 per particle | `reference_lambdas` | Full-capacity sidecar reserved; original source constraint kernel/layout not production-dispatched. |
| nbr | 50,331,648 B; 48 × u32 per particle | `neighbor_indices` | Fixed source capacity reserved; current interim gather writes its own list, source `sim.gather` behavior not parity-proven. |
| nbrCount | 1,048,576 B; u32 per particle | `reference_neighbor_counts` | Full-capacity sidecar reserved; current interim gather owns active writes. |
| cellCount | 2,097,152 B; 524,288 × u32 | `hash_counts` | Capacity matches source bucket count; clear/insert/gather algorithms remain interim. |
| cellItems | 50,331,648 B; 524,288 × 24 × u32 | `hash_items` | Capacity matches source bucket/occupancy bounds; algorithmic parity not established. |
| voxels | 8,388,608 B; (1,572,864 voxel words + 524,288 shape words) × u32 | `voxel_words` from `PbfCollisionWorld` | Adapter uploads current supplied collision region; fixed full source region, appended shape-table lifecycle and loaded-chunk streaming are not connected end-to-end. |
| fill | 12,582,912 B; VOXELS × 2 × u32 | `fill_accum` | Target sized from current collision voxel count, not necessarily full source region; clear/accumulate/pack path is adapted. |
| flow | 18,874,368 B; VOXELS × 3 × i32 | `flow_accum` | Target sized from current collision voxel count; adapted quantization/velocity pack path. |
| packed | 18,874,368 B; VOXELS × 3 × u32 | `packed_voxels` | Target sized from current collision voxel count; adapted occupancy/velocity output, not source pack parity. |
| bodies | 1,536 B; 32 × 48 B (`lo`, `hi`, `vel`) | `body_data` vec4 stream | Exact 48 B record and 32-proxy limit are represented; no complete Avian extraction/force coupling or dynamic-body source behavior proof. |
| aniso | 16,777,216 B; 262,144 × 64 B | `anisotropy_output` | Four vec4 outputs per active particle; source sparse binding ABI corrected; full allocation is particle-count-dependent in target. |
| counter | 16 B; four u32 | `reference_compaction_counter` | Sidecar reserved; original compaction kernels and lifecycle are not implemented. |
| Sim uniform | 160 B; ten 16 B slots | `ReferenceSimParams` | Struct/slot serialization offsets verified; runtime value construction still leaves SWE/fine origins, control mask and wake sphere disabled and projects collision dims/origin differently from source host coordinates. |
| SWE parameters | 144 B | — | Not implemented. |
| SWE state, flux, surface, temp, moved, packed | 4,194,304 B each | one-element `reference_swe_state_disabled` placeholder only for common Sim bindings | Real 512² owner and its separate flux/surface/temp/moved/packed buffers are not implemented. |
| SWE deposit | 1,048,576 B | one-element `reference_swe_deposit_disabled` | Placeholder only; no deposit owner or particle exchange. |
| SWE emitted / take / patches / drawargs | 16 B / 32,768 B / 4,096 B / 16 B | — | Not implemented. |
| Fine parameters | 128 B | — | Not implemented. |
| Fine fa/fb/fadv/fdep/fext/fsurf | 16,777,216 B each | one-element `reference_fine_state_disabled` and `reference_fine_deposit_disabled` placeholders only for common Sim bindings | Real 1024² owners and stages are not implemented. |
| Fine floor / link / rest / restMoved / spill / wake / active | 4,194,304 / 65,536 / 16,384 / 16,384 / 4,194,304 / 16,384 / 16,384 B | one-element `reference_fine_rest_disabled` only for common Sim bindings | No actual fine-grid owners or restriction/shape state. |
| Fine patch lists / drawargs | 16,384 B each / 48 B | — | Not implemented. |
| jets / volume / lavaFaces / waterFaces | 24,576 B / initially 64 B / initially 64 B / initially 64 B | — | No source jet or specialized water/lava rendering resources. |
| view parameters / render targets | 432 B plus framebuffer-sized GPU targets | — | No source view uniform or liquid render target graph. |

Target PBF typed uniforms are separate: interim `PbfGpuParams` is 128 B and source-shaped `ReferenceSimParams` is 160 B. Do not alias them or label the 13-binding partial layout as the source common ABI. Target `reference_*_disabled` SWE/fine buffers are 1-element bindings, not real solver resources.

## Host method / lifecycle mapping

| Original host method / family | Target counterpart | Status / boundary |
|---|---|---|
| `Gpu()` / `Gpu.Core()` allocation and pipeline registration | `PbfGpuBuffers::new`, `ensure_reference_particle_arrays`, `init_pbf_pipelines` | Partial. Particle/SoA sidecars, body, collision, uniform and interim compute pipelines exist. No source render pipelines or full SWE/fine resources. |
| `bindSim()` | `reference_abi::{predict_layout, finalize_layout, anisotropy_layout}` plus partial backend layouts | Partial. Sparse predict/finalize/anisotropy descriptors preserve source IDs; predict/finalize are prepared but not production-dispatched. |
| `bindSwe()`, `bindFine()` | — | Not implemented. |
| `step()` / source per-frame Sim writes / PBF dispatch | `upload_particle_seeds`, `PbfGpuClock`, `ReferenceSimParams::from_current_runtime`, `dispatch_pbf` | Adapted. Current target dispatches the interim PBF schedule and voxel pack. Source drop/wake/compaction controls and full `Sim.e/f/g` producers are not wired. |
| `spawn()`, `writeParticles()`, `addDroplets()` | `PbfParticleSpawnQueue`, `upload_particle_seeds`, `pbf_spawn`, `PbfGpuSpawnUploadReceipt`; `waterfall_seed.rs` | Partial. Stable batch identity/retry, append, queue capacity and GPU completion receipts exist. Original spawn lattice traversal, jitter and complete generic emitter/drop lifecycle are not reproduced. |
| `restore()`, `dropAll()`, `dropLava()`, `reset()` | queue generation clear/reset only | Not implemented as original source particle/material transitions. |
| `setBodies()` | `PbfCollisionWorld::set_bodies` and 48 B body-data upload | Adapted record ABI; source host body selection and Avian force coupling remain incomplete. |
| `setRegion()`, `shapes()`, `setVoxel()` | `ShapeRegistry`, `PbfCollisionWorld::replace_region`, collision revision upload | Partial. Packed shape import/sampling tests exist; loaded chunk updates, incremental region rebase/unload and source wake notification are not wired. |
| `wakeAbout()` / wake bounds / `Sim.g` | — | Not implemented. |
| `swePlace()`, `sweFound()`, `sweAsk()`, `sweUpload()`, `sweStepReadback()` | — | Not implemented. No SWE scheduling, host queues, readbacks, wave injection, takes or emits. |
| `fineUpdate()` | — | Not implemented. No fine region shifting, floor/link upload, pending takes, emit/readback or restriction coordination. |
| `snapshotStep()`, `lavaStep()`, `fillStep()`, `compactionStep()`, readback drop/cancel methods | queue receipts only for spawn completion | Not implemented as source snapshots, lava/fill readbacks or GPU compaction/retirement. Spawn receipts are not persistence or solver ownership. |
| `takeLava()`, `lavaTakenBack()`, `setWaterFaces()`, `setLavaFaces()` | — | Not implemented. |
| `pourTaps()`, wave/jet/impact generation | — | Not implemented. |
| `updateVolume()`, `draw()`, `drawLava()`, resize/reload target methods | — | Not implemented. No source specialized water/sheet/volume/jet/SWE/fine/lava renderer or render-target lifecycle. |
| `frame()` / `redraw()` | Bevy fixed-tick clock plus render-graph compute system | Partial compute scheduling only; no source rendering/frame orchestration equivalent. |

## Source PBF orchestration versus target interim dispatch

| Source stage / host behavior | Current target |
|---|---|
| Per substep: predict → clear(4096 groups) → insert → gather → (lambda → delta → commit)×iterations → velocity → finalize | Similar-named partial WGSL entrypoints dispatch in this order; source-equivalent shader behavior is not established. Target clear-hash groups are `524288 / 128 = 4096`. |
| After all substeps: accumulate → pack → anisotropy | Target voxel clear (when required) → custom `liquid_accumulate` → custom `liquid_pack` → `liquid_anisotropy`. The first two packing kernels use the interim 128-byte PbfParams ABI rather than original Sim sparse ABI. |
| Separate compaction clear/compact ping-pong and counter readback | Source pos2/vel2/counter buffers are reserved; no target compaction pipeline or retirement semantics. |
| Independent SWE and fine schedule and readback/emit feedback | No target owners or passes; placeholders stay disabled. |

## Next host/runtime blockers

1. Implement source-host parameter producers and clear timing for dropKinds, lavaWakeAll, compaction eligibility, wake bounds and `Sim.g`; verify values against Gpu.java and source consumers.
2. Move original PBF kernels into the final sparse source ABI without keeping the custom interim layout as a semantic substitute. Add per-stage fixtures before wiring a whole schedule.
3. Implement source pos2/vel2 compaction plus counter/readback and append-after-compact lifecycle; preserve active counts, capacity and marker behavior.
4. Create real separate SWE and fine resource owners before enabling Sim bindings 19–23; port their host upload/shift/readback/emit scheduling together with all particle/grid transfers.
5. Integrate voxel collision changes via the agreed external block/voxel contract, and route Avian rigid bodies through the 32-record proxy plus force coupling.
6. Implement the original render target/view/material pipelines and handoff ownership; do not enable waterfall/lake fluid injection until persistence, exact-once upload and volume accounting are proven.

