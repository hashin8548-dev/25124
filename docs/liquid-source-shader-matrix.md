# Original Liquid Shader Source-to-Target Matrix

Source authority: `C:\Users\sfesg\Downloads\NexusMods\25124_liquid_simulation_source\assets\flowcraft\shaders\index.txt` (89 shader programs). The corresponding shader files were verified in the read-only source directory. The target-side inventory currently contains six liquid WGSL assets: `liquid_pbf.wgsl`, `liquid_source_pbf.wgsl`, `liquid_source_predict.wgsl`, `liquid_predict_gate.wgsl`, `liquid_voxel_pack.wgsl`, and `liquid_anisotropy.wgsl`.

Status semantics:
- **Adapted candidate** means a target stage exists or a stage-like entry point exists, but source algorithm/layout/host parity is not established. Matching names are not proof of equivalence.
- **Source-shaped** means the translation visibly carries the source ABI/form, with only the specifically recorded validation cases passed. It does not imply whole-shader or gameplay parity.
- **Not implemented** means no target shader asset/entry point currently owns that original source shader.

Current row classification: 89 original programs total = 1 source-shaped, 11 adapted candidates, and 77 not implemented. These are inventory labels only; they are not a source-solver completion score.

Every original shader from the source index is listed below in source-index order. Workgroup size, dispatch bound, resource access and full per-file declaration/body equivalence still require the shader-by-shader audit; this matrix does not infer them from filenames.

| Original source shader | Current target mapping | Status / evidence boundary |
|---|---|---|
| `sim.predict.comp` | `liquid_predict_gate.wgsl :: sim_predict_control_gate`; `liquid_source_predict.wgsl :: source_predict_lava_codec_probe`, `source_predict_wake_probe`, `source_predict_lava_heat_block_wake_probe`, `source_predict_lava_dormant_probe`; `liquid_source_pbf.wgsl :: source_predict_awake_lava_voxel_body_probe`; supporting host adapter `src/liquid/collision_snapshot.rs :: CollisionSnapshotGpuConsumer` | Test-only adapted slices: drop-kind gate, lava mark/cooling codec, sleeping-lava wake precedence, heat-plus-`in_block` wake, dormant-lava cooling/survival, and the awake-lava voxel/body branch. The awake branch has its own predictor-specific endpoint-shape-gated sweep (distinct from `sim.delta`) and body loop; 27-case independent CPU-oracle fixture passes on RTX 2050 / Vulkan and D3D12, including five body/precedence dispatch snapshots. It uses sparse subset `[0,1,2,3,8,12]`, disables SWE/fine, and is not the full 15-binding main. The separate collision snapshot consumer passes real GPU upload/readback and revision-race tests on both backends, but does not wire the probe or establish full `sim.predict` parity. Full source main, active water, SWE/fine exchange, drop producers and production controls remain absent; not production-dispatched |
| `sim.clear.comp` | `liquid_source_pbf.wgsl :: sim_clear`; interim `liquid_pbf.wgsl :: pbf_clear_hash` | Adapted candidate; source-order translation adapter-tested on Vulkan and D3D12 with sparse ABI [0,6]; not production-wired or source-executable compared |
| `sim.insert.comp` | `liquid_source_pbf.wgsl :: sim_insert`; interim `liquid_pbf.wgsl :: pbf_insert` | Adapted candidate; source-order translation adapter-tested on Vulkan and D3D12 with sparse ABI [0,3,6,7]; not production-wired or source-executable compared |
| `sim.gather.comp` | `liquid_source_pbf.wgsl :: sim_gather`; interim `liquid_pbf.wgsl :: pbf_gather` | Adapted candidate; source-order translation adapter-tested on Vulkan and D3D12 with sparse ABI [0,2,3,6,7,17,18]; not production-wired or source-executable compared |
| `sim.lambda.comp` | `liquid_source_pbf.wgsl :: sim_lambda`; interim `liquid_pbf.wgsl :: pbf_lambda` | Adapted candidate; source pressure/material branches translated; CPU-oracle GPU fixture passes on RTX 2050 / Vulkan and D3D12 |
| `sim.delta.comp` | `liquid_source_pbf.wgsl :: sim_delta`; interim `liquid_pbf.wgsl :: pbf_delta` | Adapted candidate; source neighbor correction, shape-aware voxel sweep and 48-byte body-proxy pass translated; expanded CPU-oracle/collision fixture covers 48/0 neighbors, clamp boundaries, 1/16 columns, 1/32 intervals, negative and positive 1,000,000 origins, body counts 0/1/32, and a translated proxy AABB between dispatches on RTX 2050 / Vulkan and D3D12; full source parity and production wiring remain open |
| `sim.commit.comp` | `liquid_source_pbf.wgsl :: sim_commit`; interim `liquid_pbf.wgsl :: pbf_commit` | Adapted candidate; exact sparse ABI [0,3,4], componentwise copy verified in Vulkan and D3D12 CPU-oracle fixture |
| `sim.velocity.comp` | `liquid_source_pbf.wgsl :: sim_velocity`; interim `liquid_pbf.wgsl :: pbf_velocity` | Adapted candidate; exact sparse ABI [0,1,3,4], inactive/active marker and componentwise velocity verified in Vulkan and D3D12 CPU-oracle fixture |
| `sim.finalize.comp` | `liquid_pbf.wgsl :: pbf_finalize` | Adapted candidate; source finalize/material/wake behavior incomplete |
| `sim.accumulate.comp` | `liquid_voxel_pack.wgsl :: liquid_accumulate` | Adapted voxel packing path; source parity not established |
| `sim.pack.comp` | `liquid_voxel_pack.wgsl :: liquid_pack` | Adapted voxel packing path; source parity not established |
| `sim.anisotropy.comp` | `liquid_anisotropy.wgsl :: liquid_anisotropy` | Source-shaped WGSL; sparse ABI corrected; single-fixture Vulkan and DX12 dispatch/readback pass; full numeric parity unverified |
| `sim.compact_clear.comp` | — | Not implemented |
| `sim.compact.comp` | — | Not implemented |
| `swe.shift_state.comp` | — | Not implemented |
| `swe.shift_flux.comp` | — | Not implemented |
| `swe.take.comp` | — | Not implemented |
| `swe.absorb.comp` | — | Not implemented |
| `swe.raise.comp` | — | Not implemented |
| `swe.flux_step.comp` | — | Not implemented |
| `swe.depth_step.comp` | — | Not implemented |
| `swe.commit.comp` | — | Not implemented |
| `swe.emit.comp` | — | Not implemented |
| `swe.surface.comp` | — | Not implemented |
| `swe.pack.comp` | — | Not implemented |
| `fine.fine_shift.comp` | — | Not implemented |
| `fine.fine_shift_cols.comp` | — | Not implemented |
| `fine.fine_sync.comp` | — | Not implemented |
| `fine.fine_wake.comp` | — | Not implemented |
| `fine.fine_adv.comp` | — | Not implemented |
| `fine.fine_vel0.comp` | — | Not implemented |
| `fine.fine_vel.comp` | — | Not implemented |
| `fine.fine_h.comp` | — | Not implemented |
| `fine.fine_emit.comp` | — | Not implemented |
| `fine.fine_commit.comp` | — | Not implemented |
| `fine.fine_surface.comp` | — | Not implemented |
| `fine.fine_shape.comp` | — | Not implemented |
| `fine.fine_restrict.comp` | — | Not implemented |
| `particles.vs_full.vert` | — | Not implemented |
| `particles.vs_particle.vert` | — | Not implemented |
| `particles.vs_sheet.vert` | — | Not implemented |
| `particles.vs_volume.vert` | — | Not implemented |
| `particles.fs_volume_depth.frag` | — | Not implemented |
| `particles.fs_volume_thickness.frag` | — | Not implemented |
| `particles.fs_depth.frag` | — | Not implemented |
| `particles.fs_thickness.frag` | — | Not implemented |
| `particles.fs_sheet.frag` | — | Not implemented |
| `smooth.vs_full.vert` | — | Not implemented |
| `smooth.fs_smooth_h.frag` | — | Not implemented |
| `smooth.fs_smooth_v.frag` | — | Not implemented |
| `smooth.fs_smooth_h2.frag` | — | Not implemented |
| `surface.vs_full.vert` | — | Not implemented |
| `surface.fs_composite.frag` | — | Not implemented |
| `jet.vs_full.vert` | — | Not implemented |
| `jet.fs_composite.frag` | — | Not implemented |
| `jet.vs_jet.vert` | — | Not implemented |
| `jet.fs_jet.frag` | — | Not implemented |
| `lava.vs_full.vert` | — | Not implemented |
| `lava.vs_lava.vert` | — | Not implemented |
| `lava.vs_lava_wide.vert` | — | Not implemented |
| `lava.fs_lava_depth.frag` | — | Not implemented |
| `lava.fs_lava_marks.frag` | — | Not implemented |
| `lava.vs_lava_face.vert` | — | Not implemented |
| `lava.fs_lava_face_depth.frag` | — | Not implemented |
| `lava.fs_lava_smooth_h.frag` | — | Not implemented |
| `lava.fs_lava_smooth_v.frag` | — | Not implemented |
| `lava.fs_lava_smooth_h2.frag` | — | Not implemented |
| `lava.fs_lava_face_marks.frag` | — | Not implemented |
| `lava.fs_lava_shade.frag` | — | Not implemented |
| `lava.fs_lava_light.frag` | — | Not implemented |
| `lava.fs_lava_glow.frag` | — | Not implemented |
| `lava.fs_lava_frame.frag` | — | Not implemented |
| `swe_cull.vs_full.vert` | — | Not implemented |
| `swe_cull.cull.comp` | — | Not implemented |
| `swe_draw.vs_full.vert` | — | Not implemented |
| `swe_draw.vs_swe.vert` | — | Not implemented |
| `swe_draw.fs_swe.frag` | — | Not implemented |
| `fine_cull.vs_full.vert` | — | Not implemented |
| `fine_cull.cull.comp` | — | Not implemented |
| `fine_draw.vs_full.vert` | — | Not implemented |
| `fine_draw.vs_fine.vert` | — | Not implemented |
| `fine_draw.fs_fine.frag` | — | Not implemented |
| `fine_draw.vs_fine_side.vert` | — | Not implemented |
| `fine_draw.fs_fine_side.frag` | — | Not implemented |
| `fine_draw.vs_fine_fall.vert` | — | Not implemented |
| `fine_draw.fs_fine_fall.frag` | — | Not implemented |
| `water_blocks.vs_full.vert` | — | Not implemented |
| `water_blocks.vs_water_face.vert` | — | Not implemented |
| `water_blocks.fs_water_face.frag` | — | Not implemented |

## Explicit non-source target assets

| Target asset | Entrypoints | Purpose / boundary |
|---|---|---|
| `liquid_pbf.wgsl` | `pbf_spawn`, `pbf_predict`, `pbf_clear_hash`, `pbf_insert`, `pbf_gather`, `pbf_lambda`, `pbf_delta`, `pbf_commit`, `pbf_velocity`, `pbf_finalize` | Interim custom 13-binding / 128-byte `PbfGpuParams` backend. Its named PBF entrypoints are not accepted as original-stage translations without source formula/branch/resource comparison. |
| `src/liquid/collision_snapshot.rs` | `CollisionSnapshotGpuConsumer` | Revision-safe Agent 2 host adapter for borrowed snapshot-v2 collision voxels/shapes. Real wgpu upload/readback and generation-race acceptance tests pass on Vulkan and D3D12. Requires the production owner to implement a coherent revision/event-feed epoch guard; not wired into the render graph or prediction dispatch. |
| `liquid_predict_gate.wgsl` | `sim_predict_control_gate` | Isolated source-derived gate slice; not dispatched by the production Bevy render graph. |
| `liquid_voxel_pack.wgsl` | `liquid_clear`, `liquid_accumulate`, `liquid_pack` | Interim dense voxel occupancy/velocity pack path; not evidence of original `sim.accumulate` / `sim.pack` parity. |
| `liquid_anisotropy.wgsl` | `liquid_anisotropy` | Source-shaped translation; binding set was corrected to sparse IDs `[0,1,2,8,13,17,18]`. NVIDIA RTX 2050 / Vulkan single-particle pipeline/dispatch/readback passes with centre `[0.5,0.5,0.5]`, reach `0.033750`. Full source fixture comparison is still outstanding. |
| `liquid_source_predict.wgsl` | `source_predict_lava_codec_probe`, `source_predict_wake_probe`, `source_predict_lava_heat_block_wake_probe`, `source_predict_lava_dormant_probe` | Test-only helper slices for lava codec/cooling, sleeping-lava wake precedence, heat-plus-`in_block` wake, and dormant-lava cooling/survival. CPU-oracle adapter fixtures pass on RTX 2050 / Vulkan and D3D12; they remain reduced ABI probes, not the full source `sim.predict` layout or main. |
| `liquid_source_pbf.wgsl` | `sim_clear`, `sim_insert`, `sim_gather`, `sim_lambda`, `sim_delta`, `sim_commit`, `sim_velocity`, `source_predict_awake_lava_voxel_body_probe` | Seven experimental original PBF stage translations plus one test-only original `sim.predict` branch probe. Awake-lava uses a prediction-specific endpoint-shape-gated sweep (not the broader `sim.delta` helper) and ordered 48B body proxies; the 27-case CPU-oracle matrix passes Vulkan/D3D12 over five dispatches, including voxel-then-body precedence. Delta's scalar X/Y/Z vector-component helpers and prior FXC fix remain intact. No production render-graph integration or complete prediction entrypoint. |

## Consequence

At this checkpoint, no SWE or fine-grid source shader is implemented, none of the original particle/surface/lava rendering shader families is implemented, and source compaction has no target stage. The target has useful PBF, packing, collision and anisotropy WIP, but its interim PBF entrypoints are not a source-faithful replacement for the original compute family. Keep these rows open until each source shader has a reviewed source-to-target declaration/body/side-effect mapping and an appropriate test.

