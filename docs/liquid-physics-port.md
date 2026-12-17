# Liquid Simulation Port — Reference Analysis and Integration Contract

## Source identity

The reference source is the user's original, unreleased project. The agent-facing copy is:

C:\Users\sfesg\Downloads\NexusMods\25124_liquid_simulation_source

The original path remains intact as a preserved reference copy. Both directories currently contain 203 files. The 202 simulation payload files other than SOURCE_CONTEXT.md match recursively by SHA-256; the canonical context file contains newer agent-facing instructions and differs from the original context file. The source contains 89 shader files (40 compute, 27 fragment, 22 vertex) and 97 compiled Java class files; assets/flowcraft/shaders/index.txt lists the shader programs.

Internal identifiers such as com/flowcraft and assets/flowcraft are project-local names. They do not identify or establish affiliation with any similarly named public release.

## Source inspection

The Java .class files were decompiled for analysis only with CFR 0.152 into the Windows temporary directory. No original source files were rewritten. The main orchestration classes inspected include Liquid, Runtime, Gpu, Gpu.Core, LiquidRenderer, Gl, Shaders, Readback, State, Layers, Forms, Game, FluidView, FillGrid, WaterBlocks, and LavaBlocks.

Temporary decompilation output is not a maintained source tree. The original .class files remain the authoritative input for CPU-side behavior.

## Original simulation architecture

### 1. 3D particle solver

The core solver is a GPU particle fluid solver with position-based density constraints.

Observed reference parameters and limits:

- Particle lattice spacing: 0.0625 world units.
- Smoothing radius: 0.1125 world units.
- Maximum neighbours stored per particle: 48.
- Neighbour hash table: 524,288 buckets.
- Maximum entries per bucket: 24.
- Particle slots: 262,144.
- Active region: 128 x 96 x 128 cells.
- Solver substeps are selected in the range 2..4.
- Constraint iterations are selected in the range 2..8.

The compute pass order in Gpu.step is:

1. sim.predict
2. sim.clear
3. sim.insert
4. sim.gather
5. Repeat sim.lambda, sim.delta, sim.commit for each constraint iteration
6. sim.velocity
7. sim.finalize
8. sim.accumulate
9. sim.pack
10. sim.anisotropy

The density constraint uses a Poly6 kernel, a Spiky-gradient kernel, a per-particle lambda, and an artificial-pressure correction. The lambda pass computes normalized density, gradient sums, and constraint multipliers. The delta pass accumulates neighbour corrections, caps correction displacement, then applies swept solid collision and dynamic-body displacement. Velocity is reconstructed from corrected and previous positions before finalization.

Water and lava share the particle solver. The velocity-mark channel distinguishes liquid kind and stores lava heat/rest/layer state. The lava path has separate wake/sleep and heat/cooling logic rather than a separate unrelated particle solver.

### 2. Shallow-water solver

The SWE subsystem uses a 512 x 512 grid. Its kernels include state/flux shifting, take/absorb/raise, flux step, depth step, commit, emit, surface reconstruction, and packing.

It handles broad and relatively calm water regions without requiring the full 3D particle solver to represent every quiet surface cell. It exchanges volume with the particle system through takes and emitted particles.

### 3. Fine local solver

The fine subsystem uses a 1024 x 1024 grid at 16 samples per world cell over a 64 x 64 cell local region. It handles local detailed flow and surface shape with advection, velocity, depth, emission, surface reconstruction, restriction, and shape stages.

The fine region is coordinated with the SWE grid; it is not an independent liquid implementation.

### 4. Surface/rendering pipeline

The source includes separate particle depth/thickness and volume passes, sheet rendering, smoothing, composite surface rendering, and jet rendering. SWE and fine surfaces have their own draw paths. Lava has dedicated depth, marks, smoothing, shading, light, glow, frame, and face passes.

### 5. Solid and body interaction

The particle solver samples voxel occupancy and shape data, sweeps particle movement against solid boundaries, and accounts for up to 32 dynamic-body AABBs with linear velocities per uploaded frame. The game-side runtime also applies fluid interaction to world entities.

For 25124, the solver should not spawn every liquid particle as an Avian rigid-body entity. The fluid is a deformable continuum simulated in its own buffers. Avian bodies should be sampled as obstacles/displacers and receive buoyancy/drag through Avian's force interface.

## Adaptive voxel shape encoding

The reference shape registry stores at most 4096 deduplicated shapes. Each shape contains 256 horizontal columns (16 x 16). Each column stores a lower and upper vertical boundary quantized to 1/32 of a voxel. `Liquid.SHAPES = 4096` and `Liquid.shapeId()` returns zero when the registry reaches that count; valid registered IDs are therefore 1 through 4096. Although `SHAPE_SHIFT = 18` leaves a 14-bit field capable of representing IDs through 16,383, the original runtime does not allocate that wider range. This is confirmed by the decompiled `com.flowcraft.liquid.Liquid` constant and `shapeId` capacity check (around lines 61 and 127).

Source byte layout:

- 512 bytes per shape.
- For column k (row-major z * 16 + x), bytes 2*k and 2*k+1 are lower and upper.
- The upper value is clamped to 32 in the source.
- Two columns are packed into each u32; each 16-bit half is lower | (upper << 8).
- A shape therefore occupies 128 u32 words.
- Shape IDs are 1-based; zero means no custom shape.
- The shape table is appended after the voxel words. A voxel's shape ID occupies the bits above SHAPE_SHIFT = 18.

This representation can produce non-square collision boundaries, including slopes and rounded profiles, while retaining a cell-addressable world. A single shape column stores only one vertical interval, so it cannot encode multiple disconnected vertical spans in one horizontal sub-column. Multiple vertically stacked cells can still form overhangs/cavities.

The first ported code is src/liquid/shape.rs. It provides validated source-byte import, occupancy sampling, exact 128-word packing, shape ID deduplication, and append-only packed upload slices. Unit tests cover the reference packing order and interval boundary semantics.

The numerical core is now also represented in src/liquid/pbf.rs as a deterministic CPU oracle: it derives rest density and relaxation from the original 6.25 cm lattice, uses the reference Poly6/Spiky coefficients and 11.25 cm radius, reproduces the 524,288-bucket hash with a 24-particle bucket cap and 48-neighbour list, computes the reference lambda/density channels, and computes the artificial-pressure position correction with deterministic, particle-pair-seeded coincident-particle separation and the reference 1.875 cm correction cap. This CPU implementation exists to test shader translations; it is not the high-count runtime backend.

## 25124 integration target

The target project is Rust 2024 with Bevy 0.20.1 and Avian3D 0.8.0.

The reference uses OpenGL 4.3 GLSL compute/graphics shaders and direct OpenGL buffer/dispatch calls. The target uses Bevy's render-world compute pipeline infrastructure and wgpu. The port must translate shader source and storage/binding layouts to WGSL/WESL-compatible shaders; copying the GLSL text into the Bevy asset directory would not execute it.

The intended module boundaries are:

- liquid::shape: shared packed collision-shape representation and registry.
- liquid::particle: particle lifecycle, tags, and SoA buffer schema.
- liquid::pbf: GPU particle solver passes and exact reference kernels.
- liquid::swe: broad shallow-water solver and particle exchange.
- liquid::fine: local high-resolution flow solver and surface reconstruction.
- liquid::collision: voxel-shape sampling, swept collision, and rigid-body displacers.
- liquid::material: data-driven liquid definitions and per-kind state/visual policy.
- liquid::render: particle volume, sheet, surface, jet, and lava render passes.

The render backend should own GPU buffers and compute pipelines. Main-world systems should provide deterministic inputs (spawns, shape/chunk changes, world-space body transforms/velocities, material IDs) and consume asynchronous readbacks only where world interaction requires them.

Do not treat every particle as a rigid body and do not snap particle positions to cell centers. Grid cells organize world data and provide collision samples; corrected particle positions remain continuous.

## Prediction/finalization source-contract audit (2026-11-30; original source ABI remains distinct from the active partial backend)

The original `sim.predict.comp` and `sim.finalize.comp` are not direct replacements for the current partial backend's 128-byte `PbfGpuParams` and separate SoA particle arrays. The original `Sim` uniform is 160 bytes: ten 16-byte vector blocks (`counts`, `dims`, `origin`, `a` through `g`). `Gpu.java` writes those blocks at lines 1880–1916 and binds the common resource set in `bindSim()` at line 396.

The original ordered resource set is:

| Binding | Resource |
|---:|---|
| 0 | `Sim` uniform |
| 1–5 | `pos`, `vel`, `pred`, `pred2`, `lam` |
| 6–8 | `cellCount`, `cellItems`, `voxels` |
| 9–11 | `fill`, `flow`, `packed` |
| 12–16 | `bodies`, `aniso`, `pos2`, `vel2`, `counter` |
| 17–18 | `nbr`, `nbrCount` |
| 19–23 | `sweState`, `sweDeposit`, `fa`, `fdep`, `frest` |

`sim.predict.comp` consumes bindings 0–3, 6–9, 11–12, and 19–23. It contains the lava wake/sleep and heat/survival transitions, collision/body handling, and particle handoff/deposit decisions against both SWE and fine-grid state. `sim.finalize.comp` consumes bindings 0–4, 8, 11–12, and 17–18. It reconstructs material-dependent velocity from the PBF neighborhood, couples water and lava neighbors, updates lava rest/layer/heat marks, wakes sleeping lava neighbors, applies voxel/body response, and updates water surface marks.

The common set is ordered by `Gpu.bindSim()`, while each shader declares only the resources it uses; shader binding numbers therefore must remain the original sparse indices when building separate wgpu layouts. At the earlier AoS checkpoint, the host fields (`position`, `predicted`, `corrected`, `velocity`, `start_position`, `lambda`, `neighbor_count`) were not byte-compatible aliases for source SoA buffers. The live-SoA increment below removes that active-backend AoS record, but it does not complete the original `sim.predict`/`sim.finalize` translations or provide the absent SWE origin/flags, fine-region origin/refinement, and lava wake sphere. Original source stages still require their own source-faithful WGSL, sparse layouts, live grid owners, and tests.

The reference dispatch remains per substep: `predict → clear → insert → gather → (lambda → delta → commit)* → velocity → finalize`, followed after all substeps by `accumulate → pack → anisotropy`. This ordering is confirmed by `Gpu.java` around lines 1962–1977 and is preserved by the current port. The PBF implementation does not yet implement the complete original prediction/finalization behavior.

## Shared original 160-byte simulation parameter ABI (2026-11-30)

`src/liquid/sim_params.rs` now defines the original ten-slot `ReferenceSimParams` uniform as a shared contract rather than retaining a type named only for anisotropy. Its slot sequence and signedness match the WGSL `Sim` structure: `counts:uvec4`, `dims:ivec4`, `origin:ivec4`, `a..d:vec4`, `e/f:ivec4`, `g:vec4`. Its `ShaderType::min_size()` is asserted at 160 bytes. The existing anisotropy pipeline now binds this shared typed struct. The adapter fixture serializes it with the same Encase uniform writer rather than manually constructing the 160-byte values.

The current runtime projection fills PBF/collision values and the original baseline constants. `PbfGpuSettings::thickness_share` defaults to 1.0 and is clamped to [0,10] before applying the original 0.02 multiplier. The port collision region remains solver-anchor-relative, so `dims.w` is zero and `dims.xyz` are the uploaded region dimensions. SWE origin/resolution, fine origin/resolution, control flags, and the lava wake sphere remain disabled until those systems supply authoritative state. The original-shaped 160-byte `ReferenceSimParams` remains distinct from the custom 128-byte `PbfGpuParams` for the partial PBF WGSL kernels. The PBF kernels now bind separate live SoA arrays; the source `sim.predict`/`sim.finalize` stages still require their exact sparse layouts and behavior rather than reusing the partial-backend layout.

## Original buffer lifecycle and clear semantics (2026-11-30)

The original `Gpu()` constructor allocates the particle/hash/world/grid buffers at fixed capacities but does not blanket-clear the full PBF allocation. The working data is initialized by its owner/pass: position/velocity staging is uploaded in append segments; predict/gather/solver passes write derived state; and the spatial hash occupancy counters are reset by `sim.clear` on every substep (`Gl.dispatch(c.clear, 4096, 1)` = 524,288 invocations for the 524,288-bucket table) between `predict` and `insert`. The per-bucket item slots only need to be valid up to the just-written occupancy count.

Voxel data is uploaded by `setRegion()` to the dense prefix of the shared voxel buffer; appended shape records are uploaded at `Liquid.VOXELS + shape_index*128` words and the host tracks `shapesHeld` to avoid re-uploading known records. Subsequent voxel edits are single-word writes. Dynamic-body records are at most 32 x 48 bytes and are uploaded only when the list is nonempty; `Sim.origin.w` / body count gates reads, so stale tail bytes are not authoritative when count is zero.

SWE is region-owned. A far/new 512x512 origin resets SWE state to the source sentinels `(1,000,000, 0, -1e9, 0)` and clears flux/deposit. A nearby region move uses the dedicated state/flux shift kernels and a temporary buffer rather than clearing the whole grid. Fine-region movement uses its shift/column-shift kernels, copies fine state/surface/rest staging, clears spill, and fills wake state; fine deposits are cleared after they have been consumed (`fdepUsed`).

The PBF/hash portion of this lifecycle is now represented by live SoA state and per-substep hash clear. SWE/fine region lifecycle is still not implemented in the Rust runtime. Keep region revisions, shift/clear ownership, upload cursors, and consume/clear ordering explicit when those grid owners are added; do not replace change-driven uploads with full-region copies each render frame.
## Historical checkpoint: sparse source PBF storage ABI groundwork (2026-11-30; spawn-only sidecar state superseded below)

`src/liquid/reference_abi.rs` now records all 24 original binding constants and builds two independent sparse Bevy layouts with `BindGroupLayoutEntries::with_indices`: prediction bindings `[0,1,2,3,6,7,8,9,11,12,19,20,21,22,23]`; finalization bindings `[0,1,2,3,4,8,11,12,17,18]`. These are the original shader declarations, not remapped sequential bindings.

The original `Body` array element is typed as three aligned `vec4` values and asserted to have a 48-byte `ShaderType` minimum stride. The upload storage remains a flat `BufferVec<Vec4>` with min/max/velocity triplets, byte-compatible with one source body record. The empty-body case uploads three zero vectors so the storage binding still meets the one-record minimum while `Sim.origin.w` remains zero.

PbfGpuBuffers reserves GPU-only UninitBufferVec resources at the original 262,144-particle capacity for pos, vel, pred, pred2, lam, pos2, vel2, nbrCount, and a four-u32 compaction counter. Existing buffers are reused for neighbors, hash counts/items, voxels, packed volume, and bodies. The pos/vel/nbrCount arrays are initialized only for appended seeds by pbf_spawn; anisotropy no longer writes them. Other derived arrays remain GPU-uninitialized until their owning source stages write them.

Prediction bindings 19–23 have one-element uninitialized placeholders only while the SWE/fine resolutions in `ReferenceSimParams` remain zero. They are not real SWE/fine allocations, and the source shaders must not access them in this disabled state. The sparse prediction/finalization `BindGroup`s are now created and invalidated on particle-generation, collision, voxel-region, and capacity changes. No source predict/finalize shader pipeline is queued and these groups are not dispatched.

Important authority boundary: pbf_spawn initializes source-format pos/vel/nbrCount sidecars, but the active PBF solver still reads and updates the legacy AoS population. The sidecars are no longer overwritten by anisotropy, so their values persist as spawn-time snapshots; they become stale relative to particle motion after the first solver tick. They are not live source simulation state. Do not enable source predict/finalize dispatch until the solver itself moves to SoA authority and hash/neighbors plus real grid state are migrated together.

## Port status at the initial reference-SoA checkpoint (2026-11-30; superseded by the live-SoA increment below)

Recovered foundation:

- The absent liquid files were recovered from the local wip/liquid-physics-port commit without checking out or merging that branch. The WIP commit is a child of the live HEAD; its files were restored only into previously absent paths.
- src/liquid/shape.rs implements the 16 x 16 one-interval-per-column shape format, 1-based IDs, and 128-word packing. The registry enforces the source runtime cap of 4,096 IDs (1 through 4,096), with zero reserved for no custom shape. The 14-bit packed field can represent up to 16,383, but those additional IDs are not registered by the original runtime. Collision-region ingestion independently enforces the same 4,096-record limit before validating voxel shape references.
- src/liquid/pbf.rs implements a CPU numerical oracle with source-derived rest-state parameters, Poly6/Spiky kernels, hashed neighbors, density lambdas, artificial pressure, and deterministic coincident-particle separation. src/liquid/mark.rs now defines the source marker ABI: negative sheet-water marks, the lava classification threshold, exact plate/rest/layer/heat bit packing, sleeping/wake transitions, water-mark sign preservation, and lava cooling arithmetic. Spawn seeds use the same codec for the source's initial awake/sleeping lava values. This is a tested marker/state oracle, not the complete predict/finalize state machine.
- src/liquid/collision.rs implements packed-shape lookup, interval-aware axis sweeps, static voxel collision, and moving-body AABB projection. It validates packed shape-table alignment and shape IDs during region ingestion.
- src/liquid/pbf_gpu.rs and assets/shaders/liquid_pbf.wgsl contain a partial render-world GPU backend: packed 96-byte per-particle state, an eleven-binding PBF layout (the original eight resources plus source pos/vel/nbrCount outputs at bindings 8–10), append-only GPU spawn staging, persistent particle-buffer reservation, spatial hash insertion/gather, density lambda and delta/commit iterations, a distinct source-ordered velocity reconstruction pass, and basic particle finalization. src/liquid/reference_abi.rs separately defines the exact sparse predict/finalize resource layouts and full source binding constants; GPU-only SoA sidecars are reserved at reference capacity alongside reused hash/voxel/body resources. pbf_spawn writes source-format pos/vel/nbrCount into those sidecars while separately initializing legacy AoS state. Active PBF simulation still runs on AoS; the sidecars remain untouched after spawn, so they preserve source seed records but do not track simulated particle motion. The sparse prediction/finalization groups are constructed and invalidated but are not dispatched.
- assets/shaders/liquid_voxel_pack.wgsl implements the source-ordered sim.accumulate and sim.pack passes with separate GPU atomic fill/flow buffers, deterministic lava-channel accumulation, reference velocity quantization, and packed occupancy/velocity output. A separate five-binding layout keeps these resources isolated from the PBF solver layout.
- assets/shaders/liquid_anisotropy.wgsl is translated from the original sim.anisotropy.comp using Naga and now reads the existing 96-byte AoS particle records directly (position, velocity/material mark, and neighbor count). Its five-binding layout avoids the previous copy pass into source pos/vel/count sidecars while preserving the 128-thread workgroup and reference covariance/Jacobi, film, jet, and lava branches. It writes four vec4 records per particle. The output is GPU-resident but is not yet consumed by a surface renderer.
- A test-only wgpu 30.0.2 adapter harness executes the PBF, voxel-accumulate/pack, direct-AoS anisotropy, and source-compatible spawn GPU stages and reads back minimal output. The smoke harness explicitly selects Vulkan for reproducibility; it does not change the game runtime startup path or upload/read back the full particle population. The anisotropy adapter fixture serializes the shared 160-byte ReferenceSimParams through Encase typed uniform writing before binding it to the real compute pipeline.
- LiquidPlugin is registered through the existing EnginePlugin. Its settings use RuntimeConfig::effective_gravity_m_s2() and are refreshed when the runtime configuration changes.
- GPU dispatch is driven by extracted main-world FixedUpdate ticks rather than render-frame count. Spawn batches remain pending until the spawn pipeline is ready and the dispatch is recorded.
- Regression coverage has been added for shape packing, the distinction between 14-bit voxel-field capacity and the 4,096-entry source registry cap, collision-region rejection of a 4,097-record table, malformed shape-table data, collision boundaries, source water/sheet/lava mark encoding and thermal arithmetic, spawn-queue validation/capacity, and WGSL binding indices/entry points.

Validation state:

- cargo fmt --all -- --check passes for the workspace.
- cargo check --offline --profile ci --jobs 1 passes with pub mod liquid; enabled, the GPU backend compiled, and LiquidPlugin registered by the existing EnginePlugin.
- cargo test --offline --profile ci --jobs 1 liquid -- --nocapture --test-threads=1 passes: 43 passed, 0 failed. Fourteen regressions beyond the original 29 cover source marker encoding/thermal arithmetic, 4,097-shape collision-table rejection, the shared 160-byte Sim uniform contract, the full 0–23 binding map plus prediction/finalization sparse-layout subsets and 48-byte body stride, and direct-AoS anisotropy binding. All four real-adapter GPU smoke tests dispatched on NVIDIA GeForce RTX 2050 through Vulkan; anisotropy uses the typed Encase-serialized ReferenceSimParams buffer and reads AoS state directly.
- Naga validation confirms the PBF shader uses eleven contiguous bindings (0 through 10), including source-format spawn outputs; the voxel shader uses five (0 through 4); and the direct-AoS anisotropy shader uses five (0 through 4) with its 128-thread workgroup retained.
- Bevy 0.20.1 BufferVec and UninitBufferVec source was inspected. Persistent particle state uses BufferVec; GPU-written voxel accumulators and anisotropy staging/output use UninitBufferVec so the render world allocates storage without uploading CPU simulation state.
- PBF runtime smoke passed on NVIDIA GeForce RTX 2050 (DiscreteGpu, Vulkan). Nine PBF compute kernels were created and dispatched for one water particle falling toward a full solid voxel; readback was y = 1.031750 m, vy = -0.990000 m/s. The expected collision height is 1.031750 m (voxel top + 0.03125 m radius + 0.0005 m epsilon).
- Voxel runtime smoke passed on the same adapter. One active particle produced packed words [122881, 108847204, 0]; a subsequent inactive-particle tick produced [0, 0, 0], verifying occupancy/flow accumulation, bit packing, lava-channel output, and counter reset for this single-cell case.
- Anisotropy runtime smoke passed on the same adapter. The translated reference shader reads the AoS particle directly in a single dispatch; one active water particle produced finite four-vector output with centre [0.5, 0.5, 0.5] and reach 0.033750, matching the previous unpack-based readback.
- These adapter tests establish pipeline creation, dispatch, and minimal readback for isolated single-particle/single-cell cases, including the source-compatible pbf_spawn outputs. They do not establish high-count stability, full moving-body behavior, renderer consumption or visual quality, SWE/fine coupling, or gameplay interaction. The test harness pins Vulkan because the same PBF shader currently fails wgpu 30's Direct3D 12 FXC pipeline creation in `pbf_delta` (FXC X3511: loop cannot be unrolled in a timely manner). This is a backend-specific compiler limitation, not a source shader rewrite; D3D12 remains unvalidated for that stage.

Still missing or incomplete:

- The complete source prediction/finalization phase semantics, notably lava wake/sleep decisions, heat/cooling integration across neighborhoods, resting, water/lava interaction, particle survival, collision/body behavior, and SWE/fine-grid handoff. The exact scalar mark codec and cooling equation are now covered by a CPU oracle, but the GPU state transitions remain incomplete. The basic sim.velocity reconstruction and sim.accumulate/sim.pack/sim.anisotropy passes are distinct and source-ordered.
- GPU anisotropy descriptors are generated but are not yet consumed by particle-volume/depth/thickness or surface reconstruction/rendering passes. The shader parameter currently uses the reference baseline thickness coefficient (0.02); the original runtime multiplies it by the configurable THICKNESS.share() value, which is not yet represented in 25124 configuration.
- Population of the collision region from loaded chunks and the game's actual voxel/shape registry. PbfCollisionWorld remains a manually supplied resource.
- Avian body extraction/proxy updates, force coupling, buoyancy, and drag. Body velocity is uploaded but the current collision response does not yet reproduce all reference moving-body behavior.
- The 512 x 512 SWE solver and exchange with particles.
- The 1024 x 1024 fine local solver and coarse/fine exchange.
- Particle-volume/depth/thickness reconstruction, sheet rendering, smoothing, jets/waterfalls, and specialized lava rendering.
- Material definitions, emitters, water/lava thermal behavior, world persistence, streaming, and readback policy.
- Shared shape integration into terrain meshing, chunk compound collider generation, and general block collision.

Do not describe the liquid simulation as complete or playable until the remaining solver passes, SWE/fine exchange, world collision feed, rendering, gameplay, persistence, and GPU runtime validation are implemented and tested.

## Historical checkpoint: source-compatible spawn SoA seed writes (2026-11-30; later promoted to live SoA authority)

The original Gpu.spawn() writes a source position record (x,y,z,0.5) and a velocity/material record (vx,vy,vz,phaseMark) into separate SoA arrays. The Rust spawn staging now retains that initial position marker. pbf_spawn writes the source-form position, velocity, and zero neighbor-count into bindings 8, 9, and 10, while independently reconstructing position.w = 1.0 for the still-active legacy AoS solver. The main PBF bind-group layout and WGSL declarations now cover bindings 0 through 10.

A focused wgpu adapter test creates the pbf_spawn pipeline using its actual sparse entry-point resource set [0,1,7,8,9,10], dispatches one seed, and reads back the 96-byte AoS particle plus source pos/vel/nbrCount outputs. On NVIDIA GeForce RTX 2050 / Vulkan, the readback matched source position [1.25, 2.5, 3.75, 0.5], source velocity [0.125, -0.25, 0.375, -0.01], and neighbor count 0; the legacy AoS position was [1.25, 2.5, 3.75, 1.0].

This validates only the seed-stage bridge. The active PBF passes still simulate the AoS record. Direct-AoS anisotropy no longer copies into or overwrites the source sidecars; they persist as seed-time snapshots, not live particle state. Source predict/finalize remain undispatched until the active solver migrates to SoA. The original Gpu.spawn() lattice generation, anchor-relative placement, and jitter sequence are not claimed as ported by this change.
## Historical checkpoint: direct-AoS anisotropy and spawn-only sidecars (2026-11-30; superseded by the live-SoA increment below)

The previous liquid_aniso_unpack pass existed only to copy PbfParticleState.position, velocity, and neighbor_count into separate source-shaped buffers before anisotropy. The translated anisotropy shader now declares the 96-byte PbfParticleState record and reads those same fields directly. Its production layout is reduced from seven resources to five: Sim, AoS particle state, voxel words, anisotropy output, and neighbor indices. dispatch_pbf no longer queues, waits for, or dispatches the unpack pipeline, and the obsolete liquid_aniso_unpack.wgsl asset/test was removed.

A real wgpu adapter test now creates the direct-AoS anisotropy pipeline and dispatches it without intermediate buffers or a copy pass. On NVIDIA GeForce RTX 2050 / Vulkan, the output remains centre [0.5, 0.5, 0.5], reach 0.033750; Naga validates the five-binding shader ABI. This is an isolated one-particle result, not high-count or visual validation.

The source pos, vel, and nbrCount sidecars are now written only by pbf_spawn in the current production path; anisotropy reads the AoS state and never writes those sidecars. This removes the overwrite race and preserves the exact source seed records. However, because the active solver still updates AoS only, the sidecars remain spawn-time snapshots and become stale as particles move. They are not yet authoritative live SoA simulation state, and source predict/finalize remain disabled.

## Live SoA PBF ownership increment (2026-11-30)

### Ownership boundary and data flow

The active partial Rust PBF backend has now migrated off the 96-byte `PbfParticleState` AoS. Its authoritative GPU particle state is a set of independent storage arrays at the source particle capacity of 262,144:

| Array | Element ABI | Current owner / use |
|---|---:|---|
| `pos` | 16-byte `vec4<f32>` | Authoritative position and activity/density marker; written by spawn and PBF finalize, read by PBF, voxel packing, and anisotropy |
| `vel` | 16-byte `vec4<f32>` | Authoritative velocity plus source material mark in `.w`; written by spawn and velocity reconstruction, read by all consuming passes |
| `pred` | 16-byte `vec4<f32>` | Predicted/candidate position and density marker; written by predict/lambda/commit, read by neighbors, correction, velocity and finalize |
| `pred2` | 16-byte `vec4<f32>` | Correction scratch written by delta and copied to `pred` by commit; it is not the source compaction `pos2` array |
| `lam` | 4-byte `f32` | Per-particle PBF constraint multiplier |
| `nbr` | 48 x 4-byte `u32` | Fixed 48-neighbor index slice per particle |
| `nbrCount` | 4-byte `u32` | Per-particle active neighbor count |

The existing active PBF WGSL uses a **partial-backend-specific 13-slot sequential layout**, not the original source common binding map and not the sparse `sim.predict`/`sim.finalize` layouts:

| WGSL binding | Resource |
|---:|---|
| 0 | 128-byte `PbfGpuParams` uniform |
| 1–5 | `pos`, `vel`, `pred`, `pred2`, `lam` |
| 6–8 | `nbr`, `cellCount`, `cellItems` |
| 9–10 | voxel words, body vec4 stream (three vec4 values / 48-byte body record) |
| 11 | append-only spawn staging |
| 12 | `nbrCount` |

The 160-byte `ReferenceSimParams` remains a separate source ABI. It is used by translated anisotropy; the current PBF and voxel kernels use the 128-byte `PbfGpuParams`. Do not conflate either uniform with the other or with the original common sparse resource bindings 0–23.

### Initialization and append lifetime

`PbfGpuBuffers::ensure_reference_particle_arrays` reserves the SoA arrays once at their fixed full capacity. A later append does not clear, recreate, or rewrite existing position/velocity/prediction/lambda/count values. Spawn writes only the appended range: source `pos=(x,y,z,0.5)`, `vel=(vx,vy,vz,mark)`, initializes `pred` and `pred2` from the position seed, sets `lam=0`, and sets `nbrCount=0`. The source marker 0.5 is intentionally retained; a completed active PBF finalize writes the predicted marker into `pos.w`. That marker progression is why voxel accumulation and anisotropy require `pos.w >= 1.0`, while PBF neighbor/solver activity checks use the 0.5 threshold.

The arrays use `UninitBufferVec`: allocation itself is not zero initialization. Spawn initializes every newly admitted particle slot before the active particle count exposes it to the solver. Derived per-particle values are written by their owning PBF stages before downstream use. Hash counters are reset by the existing clear-hash stage each substep. Slots outside the active particle count are not authoritative.

The active partial-backend stage sequence remains `pbf_predict → pbf_clear_hash → pbf_insert → pbf_gather → (pbf_lambda → pbf_delta → pbf_commit)* → pbf_velocity → pbf_finalize`, followed by voxel accumulation/packing and anisotropy. The PBF WGSL, voxel packing WGSL, anisotropy WGSL, and their Bevy layouts now read/write the same live `pos`/`vel`/`pred`/`pred2`/`lam`/`nbrCount` arrays. There is no production full-population AoS mirror and no per-frame AoS↔SoA copy pass.

### Source behavior verified for this mapping

- Original `sim.delta` writes binding 4 (`pred2`) and `sim.commit` copies binding 4 to binding 3 (`pred`). The new active partial backend preserves this scratch/commit distinction.
- Original `pos2` and `vel2` are separate compaction ping-pong buffers. They are still reserved separately and are not aliases for `pred2`, `start_position`, or current `vel`.
- Original `sim.accumulate` and `sim.anisotropy` read authoritative `pos`/`vel` records and neighbor state. Their target shaders now read the same SoA arrays directly.
- The translated anisotropy output stores centre.xyz and reach in the first vec4; the adapter test reads the reach from output component 3 (the first record's `.w`). It verifies centre [0.5, 0.5, 0.5] and reach 0.033750.

### Validation evidence

Commands on ACER / repository `C:\\Users\\sfesg\\Projects\\25124`:

- `cargo fmt --all -- --check` — PASS.
- `cargo check --offline --profile ci --jobs 1` — PASS.
- `cargo test --offline --profile ci --jobs 1 liquid -- --nocapture --test-threads=1` — PASS, 43 passed / 0 failed.
- Naga validates all three updated WGSL modules and their expected binding sets: PBF 0–12, voxel 0–5, anisotropy 0–6.
- NVIDIA GeForce RTX 2050 / Vulkan PBF dispatch readback: `pos.y=1.031750`, `vel.y=-0.990000` after the static voxel sweep.
- NVIDIA GeForce RTX 2050 / Vulkan spawn readback: `pos=[1.25,2.5,3.75,0.5]`, `vel=[0.125,-0.25,0.375,-0.01]`, `pred=pred2=pos`, `lam=0`, `nbrCount=0`.
- NVIDIA GeForce RTX 2050 / Vulkan voxel packing readback: `[122881,108847204,0]`, followed by `[0,0,0]` on an inactive tick.
- NVIDIA GeForce RTX 2050 / Vulkan anisotropy readback: centre `[0.5,0.5,0.5]`, reach `0.033750`.
- `git diff --check` — PASS apart from the existing LF-to-CRLF warnings on `Cargo.lock`, `Cargo.toml`, and `src/main.rs`.

### Explicit limits / next work

This change establishes live SoA ownership for the existing *partial Rust PBF backend*. It does **not** mean the original source `sim.predict.comp` or `sim.finalize.comp` have been translated or dispatched. Their exact sparse layouts and bind groups remain prepared, while their full lava wake/sleep, thermal/material transition, water/lava coupling, SWE/fine exchange, and source collision semantics remain incomplete. The original 512x512 SWE and 1024x1024 fine resources are still not allocated; one-element placeholders remain disabled and must not be accessed. The current collision world is still manually supplied, anisotropy output is not rendered, and high-count stability / Bevy scene integration / visual gameplay are not established.

D3D12/FXC remains a separate known backend limitation: the existing PBF delta loop previously failed pipeline creation with FXC X3511. The verified adapter path remains Vulkan; this increment does not claim D3D12 compatibility.

Repository preservation: branch `main`, HEAD `7215bae0d1e242e36eae4efa040c87e4132aa84f`, 197 commits ahead of `upstream/main`; expected WIP paths remain unstaged, with no staged files and no checkout/reset/rebase/commit/push.


## Original Sim.e.w control mask and bounded sim.predict gate (2026-11-30)

### Control mask recovered from source host and shader consumers

The original `Gpu.step(simulate)` builds `Sim.e.w` as a transient mask only while `simulate && live`:

| Bit | Host source | Meaning / consumers |
|---:|---|---|
| 0 (`0x1`) | `dropKinds & 1` | Drop water particles. `sim.predict.comp` clears their position activity marker and publishes inactive `pred`. |
| 1 (`0x2`) | `dropKinds & 2` | Drop lava particles. Same prediction gate, restricted to `is_lava(vel.w)`. |
| 2 (`0x4`) | `lavaWakeAll ? 4 : 0` | One-shot wake-all for sleeping lava; host sets it when restoring a snapshot containing lava marks. `sim.predict.comp` consumes it before the local wake sphere/body-neighborhood wake paths. |
| 3 (`0x8`) | `packing && lavaLive ? 8 : 0` | Include sleeping lava during the pending compaction pass. `sim.gather.comp` and `sim.anisotropy.comp` otherwise skip sleeping lava. |

After building the mask the source clears `dropKinds` and `lavaWakeAll`; the mask is not a persistent material flag. Bit 3 is derived from the current compaction eligibility (`compaction.idle()`, population nonempty, more than one second since the previous compact) and a live lava population. It is consumed by neighbor gathering and anisotropy so sleeping lava is retained/represented for compaction; it does not itself compact particles. The original shader scan found no other `Sim.e.w` consumers. `Sim.g` is a separate local-space wake sphere populated from the accumulated wake bounds and cleared when no wake request exists.

### Bounded source prediction translation

Added `assets/shaders/liquid_predict_gate.wgsl` as a deliberately separate first slice of the original `sim.predict.comp`. It preserves the source 160-byte `Sim` uniform layout and the exact minimal resource subset statically required by this slice: binding 0 Sim, binding 1 pos, binding 2 vel, binding 3 pred. Workgroup size is 128, matching the source. It implements only:

1. particle count guard;
2. inactive marker guard (`pos.w < 0.5`) that copies pos to pred and returns;
3. water/lava classification from `vel.w >= 1.5`;
4. bit-0/bit-1 selective drop, clearing `pos.w` and writing `pred=(pos.xyz,0)`.

It does not access voxel words, bodies, SWE/fine state/deposits, the wake sphere, or compaction resources. The stage is **not wired into the live Bevy dispatch graph** yet. The remaining original predict behavior must be translated before replacing the current partial PBF prediction stage: lava wake/heat/survival, body and voxel interaction, region exit/death, SWE/fine handoff, resting, and associated velocity/material state changes are not part of this slice.

### Validation evidence

- Naga validates the new WGSL module; its only resource bindings are exactly [0,1,2,3], with one compute entry point and workgroup [128,1,1].
- A Vulkan adapter test on NVIDIA GeForce RTX 2050 creates the actual 160-byte uniform / four-binding wgpu pipeline, dispatches the gate, and reads back pos and pred for masks 0x1, 0x2, and 0x3. The fixture covers negative sheet-water mark, awake lava mark, and an inactive/sleeping-lava slot. All expectations pass.
- A unit test asserts the four control bits are pairwise distinct and the combined mask is 0xF.
- Full liquid suite after this increment: `cargo test --offline --profile ci --jobs 1 liquid -- --nocapture --test-threads=1` — 46 passed, 0 failed.

### Integration boundary

The current Rust `ReferenceSimParams::from_current_runtime` still sets `e=IVec4::ZERO`; application-side drop kinds, restore wake-all, compaction eligibility, and wake bounds are not yet connected to the source parameter upload. The isolated gate test supplies the source control bits directly in a byte-accurate fixture to validate shader behavior only. Do not claim the runtime supports source drop/wake/compaction behavior until those host producers and consumers are integrated and tested. Bit 3's active consumer contract is established, but its producer and complete source compaction lifecycle still need end-to-end validation.


## Sparse anisotropy ABI correction and adapter validation (2026-12-02)

Source comparison of sim.anisotropy.comp found the GLSL resource set at bindings 0, 1, 2, 8, 13, 17, 18. The prior WGSL/Rust layout compacted the latter resources to 3, 4, 5, 6, contradicting the sparse source ABI.

Corrected assets/shaders/liquid_anisotropy.wgsl, src/liquid/reference_abi.rs, and src/liquid/pbf_gpu.rs so the WGSL declarations, generated member names, shared Bevy layout descriptor, production bind-group entries, and direct wgpu adapter fixture all retain source binding IDs 0, 1, 2, 8, 13, 17, 18. The original GLSL declares position, velocity, anisotropy output, neighbor indices, and neighbor counts as writable storage blocks and voxels as readonly; the corrected WGSL/layout access modes retain those declarations.

Validation: cargo test --offline --profile ci anisotropy_reads_authoritative_soa_state_on_adapter -- --nocapture passed on NVIDIA GeForce RTX 2050 / Vulkan. The test created the sparse wgpu bind-group layout and compute pipeline, dispatched one workgroup, and read back centre [0.5, 0.5, 0.5] with reach 0.033750. During correction the first adapter attempt caught one stale WGSL member access still using the old binding-6 struct member; that reference was changed to the binding-18 member, and the subsequent pipeline/dispatch/readback passed.

This is a verified ABI and single-fixture adapter correction, not a full anisotropy parity proof or a complete source port. The production plugin's real RenderGraph schedule and the wider solver lifecycle remain separate validation gates. The current 13-binding PbfGpuParams backend remains interim; the source-aligned Sim uniform/layout declarations do not turn its alternate PBF kernels into the original PBF algorithms.

The source sim.delta.comp is 865 lines and declares a distinct resource interface from the current pbf_delta entry point in liquid_pbf.wgsl. The latter remains an adapted partial solver kernel and has not been shown equivalent by source fixture comparison. The source SWE/fine compute families and source render pipelines remain without target owners/translations. Do not claim source equivalence from this focused anisotropy test.


## D3D12/FXC reproduction for the interim PBF backend (2026-12-02)

Added a test-only LIQUID_TEST_BACKEND selector to the existing GPU smoke-instance factory. Vulkan remains the default; LIQUID_TEST_BACKEND=dx12 selects only wgpu Backends::DX12 for backend-isolated verification. No production backend preference or disabled-backend setting was changed.

Reproduction command: `$env:LIQUID_TEST_BACKEND='dx12'; cargo test --offline --profile ci pbf_compute_executes_and_sweeps_a_particle_against_static_voxel_on_adapter -- --nocapture`.

Observed failure during wgpu compute-pipeline creation for entry point `pbf_delta`: `FXC D3DCompile error (0x80004005)`, warning X3550 at generated WGSL line 389 (array reference used as an l-value; loop forced to unroll), and error X3511 at generated WGSL line 526 (unable to unroll loop, loop does not appear to terminate in a timely manner / unrolled loop too large). The test exits 1 before dispatch/readback on DX12. The prior Vulkan run of the same test passes.

Mapping: generated WGSL line 526 is the partial backend's dynamic neighbour loop `for (k = 0; k < count; ++k)` in `pbf_delta`, where count is clamped to the source maximum of 48. The original sim.delta.comp also reads the per-particle neighbour count and iterates `k < n_6` with NB=48. The original algorithm therefore has a dynamic neighbour-count loop; this finding is a D3D12 FXC code-generation limitation for the current WGSL/HLSL path, not proof of an algorithmic divergence. The X3550 warning refers to a separate array write in the same WGSL module. Do not replace the source-style loop with an altered solver or silently disable D3D12 to mask the failure.

Scope: this reproduces the known X3511 in the current custom 13-binding/128-byte PbfGpuParams interim backend. It does not yet compile an original-source-equivalent sim.delta translation on D3D12, and it does not establish whether an equivalent WGSL stage can be expressed in a form accepted by FXC. Vulkan remains the passing adapter backend for the current PBF smoke coverage. An isolated anisotropy pipeline using the same sparse layout also passes on NVIDIA GeForce RTX 2050 / DX12 with centre [0.5, 0.5, 0.5] and reach 0.033750; this shows that the DX12 device/backend can create and dispatch that shader, while the current PBF delta path remains compiler-blocked.


## Detailed source mapping indexes (2026-12-02)

- `docs/liquid-source-shader-matrix.md` lists every shader in the original source `index.txt` and explicitly classifies target mappings as adapted candidate, source-shaped (limited fixture evidence), or not implemented.
- `docs/liquid-host-resource-matrix.md` maps the original `Gpu.java` resource allocations and host method families to target owners, with original byte sizes/strides and remaining lifecycle gaps. These are audit matrices, not acceptance of the source port.
