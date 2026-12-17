# Waterfall 3D Source-to-Solver Handoff

Status: design contract only. No waterfall particles are currently injected into the liquid runtime. The generated source records and the static renderer remain authoritative until a solver owner can accept, acknowledge, retain, and conserve the 3D volume.

## Purpose and authority

Big Globe's waterfall configured feature emits discrete Minecraft water blocks. The target currently preserves those as `WaterfallSourceCell` records and projects each owned block to one 1 m³ interval in `WaterChunkData` for the static mesh. This is a useful generation/render representation, not a falling-water simulation.

Keep the existing generation path unchanged:

`NaturalTerrain` recipe → `TerrainParameters` → `generate_chunk` → `TerrainChunkData`

The generated source record is immutable initial-condition data. Runtime ownership must move through an explicit handoff:

1. **Generated:** the terrain worker emits each deterministic source block, owned by its absolute XZ chunk.
2. **Pending:** runtime waits until the 3D solver region, collision data, and capacity are ready.
3. **Queued:** one complete source-invocation batch has been accepted by the solver's host-side queue.
4. **Uploaded:** the render-world spawn stage has confirmed the batch reached GPU state.
5. **Solver-owned:** the 3D solver exclusively owns its evolving fluid volume. Chunk unload/reload must not recreate or destroy it.
6. **Transferred/retired:** any later conversion to a surface/SWE owner uses a separately acknowledged volume transfer. Both owners must never count the same volume simultaneously.

The existing `WaterChunkData` remains the lake/ocean surface-water contract. Do not add vertical arrays or reinterpret its single interval per XZ cell to simulate falling water.

## Source-block coordinates and volume

WaterfallSourceCell.cell stores absolute integer XZ coordinates, and block_y stores the exact integer Y coordinate of the source block lower face. block_position() returns the canonical XYZ coordinate [x, block_y, z]. The source block occupies:

- X: cell[0] .. cell[0] + 1
- Y: block_y .. block_y + 1
- Z: cell[1] .. cell[1] + 1

Its geometric volume is exactly 1 m³ on the 1 m horizontal grid. bed_height_m() and surface_height_m() are derived float projections for the existing mesh and WaterChunkData; they are not canonical source coordinates. Preserve the feature invocation body_id, symmetry, and front-axis metadata on the source batch. flow_direction_xz describes the rotated feature pattern orientation; it is **not** a measured fluid velocity and must not be copied into particle velocity as a shortcut.

A source invocation may emit multiple blocks sharing one feature/body identity. Source-block ownership remains the owning absolute XZ chunk; the current one-cell render halo is culling metadata only and must never produce a second solver batch or add volume.

### Static source rendering

The current static mesh consumes every chunk-owned WaterfallSourceCell in TerrainChunkData, not the highest-only Waterfall interval in WaterChunkData. It builds source-block faces from canonical integer XYZ and removes a face only when a same-body source exists at the immediately adjacent XYZ coordinate. The neighboring-chunk halo is included in that lookup only for horizontal boundary culling; it is not rendered as owned geometry and contributes no volume. This preserves stacked source blocks without changing the 2D lake/ocean surface contract.
## Candidate PBF initialization mapping

The current PBF reference spacing is 0.0625 m. A uniform 16 × 16 × 16 cell-centred lattice inside one 1 m³ source block gives 4,096 sample positions and a geometric particle volume of:

`0.0625 m × 0.0625 m × 0.0625 m = 1 / 4096 m³`

Thus 4,096 particles represent 1 m³ under this candidate mapping. Position each sample at the block minimum plus `(i + 0.5) * 0.0625` on each axis, for `i = 0..15`. Use the source water phase. Initial velocity should be zero unless a source/runtime fixture proves a nonzero velocity; gravity and solver boundary conditions should create the falling motion. Do not invent horizontal velocity from the feature's orientation vector.

This mapping has passed initial PBF density/collision parity plus a two-second, 40,960-particle fixed-tick adapter stress fixture; it remains a candidate initialization and is not enabled in the live runtime.

- `waterfall_candidate_lattice_density_calibration_diagnostic` evaluates one isolated block and the maximum rotated nine-block pattern. It confirms unique neighbor IDs and a maximum of 26 in-radius neighbors. Raw kernel density divided by reference rest density is 1.000000 at six-decimal precision for the 1,728 fully supported one-block interior particles and the 23,232 fully supported nine-block-patch interior particles. Their first correction is 0.000000 m at that precision. Across all particles, the maximum first correction is 0.001299 m, below the 0.00390625 m limit (one sixteenth of particle spacing).
- `waterfall_source_lattices_do_not_penetrate_a_receiving_surface` verifies the source lattice and maximum rotated patch against a full-cube receiving surface using the CPU collision projection. Every sample remains outside the receiver with the configured particle-radius clearance; the batch volume remains exactly one cubic metre per source block.
- `pbf_waterfall_lattice_gpu_parity_and_fixed_tick_stability` executes the actual WGSL `predict → clear hash → insert → gather → lambda → delta` stages on an NVIDIA GeForce RTX 2050 / Vulkan adapter for 40,960 particles: one isolated source block plus the maximum rotated nine-block patch. Every GPU neighbor set and count matches the CPU spatial-hash oracle, and the maximum is 26 unique neighbors. GPU lambda, normalized-density marker, and collision-projected positions match the CPU oracle to the six-decimal precision printed by the fixture. The same test reinitializes that population directly into GPU storage buffers and runs 120 fixed ticks (2 substeps and 4 constraint iterations each) against a 64×1×64 receiving plane at origin (-28,0,-28). Horizontal region checks use only the reference particle radius plus collision epsilon as the required clearance. All 40,960 particles remain active and finite, and no particle penetrates the receiving plane or exits the collision region. One observed NVIDIA/Vulkan run reported X [-6.690,11.352] m, Y [1.031,1.087] m, Z [-13.284,12.469] m, with mean/maximum speed 1.926/11.011 m/s. These final trajectory bounds are run observations, not exact deterministic golden values: GPU hash insertion uses atomic bucket appends, so concurrent insertion/summation order can vary slightly across adapter executions. The speed guard is derived from the two-second free-fall envelope plus 1 m/s.

This verifies the source-volume mapping, rest-state support, neighbor gather, one-step GPU/CPU parity, collision projection, and two seconds of bounded high-count GPU integration for these fixtures. `pbf_spawn_initializes_idempotent_waterfall_batches_on_adapter` admits ten identified source batches into `PbfParticleSpawnQueue`, retries all ten with `AlreadyEnqueued` and unchanged ranges, serializes the admitted queue payload into the two-vec4 staging format, and executes the actual WGSL `pbf_spawn` entry point for all 40,960 particles at append offset 7. It verifies every new position, velocity/phase mark, predicted/corrected position, lambda, and neighbor-count record, while preserving the seven-particle prefix. The live render-world path now records pending source receipts alongside `BufferVec::write_buffer` staging and the spawn dispatch; `acknowledge_completed_gpu_spawn_batches` runs in `RenderGraphSystems::Finish`, after Bevy's Submit set, and uses `wgpu::Queue::on_submitted_work_done` to publish a `PbfGpuSpawnUploadReceipt` into the queue's clone-shared ledger. The adapter regression exercises the real `wgpu` completion callback and verifies ten receipts, exact batch/range/generation/slot mappings, one submission sequence, and exactly-once draining. `PbfParticleSpawnQueue::drain_gpu_spawn_upload_receipts()` discards callbacks from generations retired by `clear()` and returns current-generation receipts only. The test still constructs its staging buffer directly rather than instantiating Bevy's full ExtractResource/RenderGraph plugin schedule, so that schedule-level integration remains a separate test. Receipts are in-memory and prove only completed GPU spawn dispatch, not persistent solver ownership or world-save durability. The maximum nine-block patch contains 36,864 particles; the fixed 262,144-particle PBF capacity remains global and shared with all other particle sources. That arithmetic is a capacity warning, not a reservation policy.

### CPU reference mapper

`src/liquid/waterfall_seed.rs` now provides `waterfall_source_block_seeds(source_block_min_world, solver_anchor_world)` as an isolated CPU reference mapper. It rebases absolute integer world-block coordinates against an integer solver anchor before converting to `f32`, rejects arithmetic overflow and local coordinates outside the precision window, then emits exactly 4,096 cell-centred `PbfParticleSeed` records in stable Y/Z/X loop order (X varies fastest). All seeds use the water phase and zero initial velocity. The helper is re-exported by `liquid`; it is not called by terrain generation or the live spawn queue.

The precision guard is intentionally conservative: the largest accepted absolute local integer coordinate is 524,287 blocks, keeping the full 1/32 m half-spacing increments exactly representable in `f32`. This is a CPU geometry contract only. It does not validate PBF rest density, startup pressure, collision clearance, GPU upload, persistent solver ownership, or dynamic rendering.

### CPU source-batch identity and retry admission

`PbfParticleBatchId` is the exact composite key for one source-block batch: manifest `world_id`, deterministic generation-recipe revision, source invocation identity, and absolute XYZ lower-block coordinate. For the current waterfall output, the invocation identity is supplied from the source record's stable `body_id`; the block coordinate comes from `block_position()`. The recipe revision is an explicit caller-supplied value and must change whenever generation semantics affecting source identity/contents change. Chunk-local coordinates and the render halo are not valid identity fields.

`PbfParticleSpawnQueue::admit_batch()` records each accepted key and its original particle range. An identical retry returns `PbfQueuedBatchDisposition::AlreadyEnqueued` with the same range and `queue_generation`, without appending. It compares every position/velocity float by bit pattern plus phase; reusing an ID for changed contents returns `BatchIdentityConflict`. Non-finite input, empty world ID, or capacity rejection does not reserve the key. `clear()` clears the identity ledger and advances the queue generation so old receipts cannot be mistaken for current admission.

`PbfQueuedBatchReceipt` is only a CPU queue receipt (`batch_id`, queue generation, first particle, count, and disposition). The ledger is in-memory and scoped to this queue generation: it is not persisted across process restart, does not survive `clear()`, and is not a GPU upload or solver-ownership acknowledgement. No terrain producer currently builds these IDs or calls `admit_batch()`; the API is tested independently and source injection remains disabled.

## Required handoff and ownership mechanics

The current `PbfParticleSpawnQueue` is append-only. Its `clear()` increments the simulation generation, resets the whole GPU population, and clears the CPU batch-ID ledger; it is not a per-chunk removal operation. `push_batch()` validates the entire seed slice and capacity before appending. `admit_batch()` additionally provides queue-generation-scoped idempotence and a `PbfQueuedBatchReceipt` for the accepted CPU particle range. Neither API proves GPU upload or persistent solver ownership. It is not safe to mark a source uploaded/consumed merely because generation completed or CPU admission returned successfully.

A future integration must provide:

- A stable batch key containing world-generation identity/revision, feature invocation identity, and the absolute 3D source-block coordinate. `PbfParticleBatchId` now represents these fields and `admit_batch()` implements exact-content retry idempotence within one queue generation. Its caller must provide a stable recipe revision and source invocation ID; this API is not yet wired to `WaterfallSourceCell` production and its in-memory ledger does not survive restart/clear.
- All-or-nothing CPU admission via `push_batch()`/`admit_batch()`. Both reject a non-finite seed or capacity overflow before appending any prefix. `PbfQueuedBatchReceipt` identifies the accepted CPU queue range only. Capacity exhaustion must defer/reject the whole unaccepted batch; persistent retry state and render-world GPU upload receipts remain open.
- An explicit receipt from the render-world spawn stage. Track queued, uploaded, and solver-owned states separately; a host-side enqueue is not proof that GPU state was written.
- A persistent/resident simulation-region owner. Chunk mesh lifetime must not own simulated particles. Until water persistence or region-retention policy exists, do not hand off a source that could disappear on chunk eviction.
- Collision readiness for the complete initial volume and its fall path. The current manually supplied `PbfCollisionWorld` is not yet populated from loaded terrain chunks.
- A render ownership mask/receipt. Before the solver takes over a source block, the static waterfall mesh may render it. After takeover, the dynamic renderer must render the solver-owned volume and suppress the static source block; neither path may display/count it twice.
- A conservation ledger across every transfer: initial volume equals queued + solver-owned + surface-transferred + explicitly retired volume, within a documented numeric tolerance. A transfer changes ownership atomically; it does not duplicate the amount.

The initial lake/ocean payload is a different scale and topology. It should eventually initialize a real 512 × 512 SWE owner (and its 1024 × 1024 fine region) through a separate surface-volume interface. The current SWE/fine bindings are one-element disabled placeholders, not allocatable or addressable solvers. Do not send entire lake/ocean columns to PBF as a workaround.

## Current blockers (verified in the local tree)

- `src/liquid/mod.rs` describes the liquid backend as partial; original source `sim.predict` and `sim.finalize` are not fully translated/dispatched.
- `src/liquid/pbf_gpu.rs` exposes an append-only `PbfParticleSpawnQueue`, queue-generation-scoped `PbfParticleBatchId` retry deduplication, CPU admission receipts, and an in-memory `PbfGpuSpawnUploadReceipt` published only after the spawn dispatch completes on the render queue. The GPU receipt ledger is volatile and generation-filtered; there is still no durable source ledger, solver-owner receipt, or per-source retirement.
- `src/liquid/pbf_gpu.rs` reserves one-element disabled placeholders for SWE/fine bindings. They are not real 512²/1024² owners.
- `PbfCollisionWorld` is currently manually supplied; loaded-terrain collision streaming is not connected.
- The waterfall adapter regressions prove two seconds of bounded integration for 40,960 particles and execute `pbf_spawn` over ten queue-admitted, retry-deduplicated source batches. The production render system stages appended source seeds into `BufferVec`, records per-batch pending receipts, converts them to submitted receipts with absolute GPU slot and submission sequence after dispatch recording, then publishes `PbfGpuSpawnUploadReceipt` only from RenderGraph Finish after Submit through `Queue::on_submitted_work_done`. The adapter fixture verifies callback completion and exact-once receipt drain with a real Vulkan queue, but manually constructs its staging buffer; a schedule-level Bevy ExtractResource/RenderGraph integration test remains. Receipts are ephemeral and do not prove persistent solver ownership. Loaded-terrain collision streaming, persistence/restart retry, scene-render handoff, longer gameplay stability, and PBF-to-SWE transfer remain open.
- `WaterChunkData` deliberately stores one contiguous interval per XZ cell and cannot represent arbitrary disconnected or falling 3D water.

Until these blockers are addressed, keep source waterfall blocks as deterministic generated records plus static render-only geometry. Do not activate partial per-chunk particle injection.

## Acceptance gates before implementation

1. A source fixture reconstructs exact absolute 3D block cells, source invocation identity, symmetry, and chunk ownership, including adjacent-chunk output and halo exclusion.
2. [x] A CPU reference test verifies the 16³ lattice, 4,096 samples per 1 m³ block, deterministic ordering, phase, and geometric volume.
3. [x] Initial PBF preflight proves 1/4096 m³ particle accounting, full-support rest density, unique neighbor gather, bounded first-step correction, and no penetration for an isolated source block plus the rotated maximum nine-block patch above a static receiving surface. CPU and NVIDIA/Vulkan GPU one-step results are compared; multi-tick stability remains gate 6.
4. [x] Queue tests prove atomic CPU capacity admission, stable composite IDs, exact-content idempotent retry, changed-content conflict rejection, and queue-generation reset. [x] GPU completion receipt API is wired after the render-graph Submit stage and a real adapter callback test verifies ten batch receipts, slot mapping, queue generation, submission sequence and exactly-once drain. [ ] Persistent upload ledger/retry state and restart durability remain open.
5. Streaming tests prove chunk unload/reload does not reset, duplicate, or discard solver-owned sources.
6. [x] GPU adapter test proves a 40,960-particle source-shaped batch remains finite, active, collision-safe, and within its receiving region for 120 fixed ticks (2 substeps × 4 constraint iterations) on NVIDIA/Vulkan. [x] A second adapter test admits ten stable source batches, verifies exact-content retry deduplication, executes the actual WGSL `pbf_spawn` entry point at a nonzero append offset for all 40,960 seeds, checks every initialized SoA channel and prefix preservation, then verifies ten completion callbacks and exactly-once receipt draining. [ ] Add a Bevy schedule-level integration test spanning ExtractResource, the live `BufferVec` upload, RenderGraph dispatch, Submit and Finish callback; add persistent retry state and restart recovery. The adapter fixture constructs its staging buffer manually and tests the shared callback helper directly.
7. Render tests prove a source is visible in exactly one owner path before, during, and after handoff.
8. A volume ledger proves exact initial 1 m³-per-block accounting and conservation through any later PBF/SWE surface transfer.
9. Only after real SWE/fine owners exist, add an independently tested receiving-surface transfer with an explicit source/destination ownership receipt.

No production code change in this design note claims dynamic waterfall flow. Full gameplay and visual acceptance remain separate gates.
