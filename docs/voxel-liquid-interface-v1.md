# Voxel collision/read interface v1

Status: **published in src/voxel/interface.rs; storage owner provides snapshots and lifecycle notices. Liquid solver and source collision ABI adapter remain owned by the separate liquid workstream.**

## Version and owners

- Interface version: VOXEL_COLLISION_INTERFACE_VERSION = 1.
- Voxel storage owner: src/voxel/ (VoxelChunk, canonical BlockStateKey, BlockStateRegistry, collision and capability metadata).
- Runtime publication owner: terrain streamer (VoxelChunkReadStore, VoxelChunkEventFeed).
- Liquid solver / adapter owner: Agent 2. The adapter consumes this read-only API and maps its samples to the original source collision ABI. It must not mutate voxel storage or own terrain block-state writes.
- Neither this interface nor this patch edits src/liquid/ or liquid shaders.

## Read API

The authoritative coordinate is an absolute 1 m XYZ block position:

| Field | Type | Meaning |
|---|---|---|
| absolute_position.x | i64 | Absolute world X block coordinate, metres |
| absolute_position.y | i32 | Absolute world Y block coordinate, metres |
| absolute_position.z | i64 | Absolute world Z block coordinate, metres |
| source_chunk_coord | [i64; 2] | Owning 16×16 source chunk [chunk_x, chunk_z] |
| section_y | i32 | Signed 16 m vertical section coordinate; floor division |
| state | BlockStateKey | Canonical namespaced block ID and ordered properties |
| collision_shape | CollisionShape | Registered full cube, registered unit-box set, or none |
| selection_shape | SelectionShape | Independent selection geometry |
| capabilities | BlockCapabilities | Physical, render, fluid, interaction, and model descriptors |
| dimension_bounds | DimensionBounds | Inclusive min Y, exclusive max Y |
| world_id | String | Active world identity |
| world_revision | u64 | Runtime world/generation epoch used to invalidate stale caches |
| chunk_revision | u64 | Source-chunk content revision, advanced when canonical block content changes |
| interface_version | u32 | Interface schema version |

Consumers acquire Res<VoxelChunkReadStore> and call sample(BlockPosition) for a single lookup, or read_view([chunk_x, chunk_z]) to acquire one validated borrowed source-chunk view and issue multiple samples without repeatedly validating the chunk. Missing/unloaded source chunks return None; positions outside a loaded chunk's vertical dimension return an access error. A position owned by another chunk is rejected by a chunk-scoped view.

The registry validates every newly published or revised source chunk before it enters the read store. Published chunks are immutable snapshots in the resource; consumers only receive borrowed read views and values.

## Lifecycle feed

Res<VoxelChunkEventFeed>::events_after(cursor) returns ordered VoxelChunkLifecycleNotice values:

- Loaded: a source chunk entered the active read store.
- Revised: canonical content changed while its world epoch and source-chunk ownership remained the same.
- Unloaded: a source chunk left the active read store or its world epoch was replaced.

Every event carries interface version, sequence, world ID/revision, source coordinate, chunk revision and dimension bounds. The feed retains the latest 4096 events. When a reader's cursor predates retained history, resync_required=true; the adapter must discard stale collision caches and resnapshot loaded source chunks from VoxelChunkReadStore. Do not attempt to reconstruct an incomplete event history.

Cache invalidation key: (world_id, world_revision, source_chunk_coord, chunk_revision, latest_processed_event_sequence). Always process Loaded/Revised/Unloaded by event sequence; a Revised event is authoritative invalidation even when a replacement chunk carries the same numeric chunk_revision counter. Treat an unload as authoritative even if a later load reuses the same content revision number. The event sequence orders lifecycle changes within this running process.

## Contract and adapter guidance

1. Treat BlockStateKey as the semantic identity; never infer collision from a texture, material name, block ID substring, or rendered mesh.
2. Read collision_shape and physical/fluid capabilities from the registered state descriptor. Apply the exact source ABI coordinate conversion only inside Agent 2's adapter.
3. Respect the half-open vertical dimension bounds. There is no assumed universal Overworld Y range.
4. Negative world coordinates use floor division. For example, absolute X=-1 belongs to source chunk X=-1 with local X=15.
5. Build/refresh the adapter's collision cache on Loaded and Revised; discard it on Unloaded. On event overrun, resnapshot instead of trusting the partial batch.
6. Solver code must not write voxel states, mutate VoxelChunk, or infer missing registry metadata. Voxel edits are performed by terrain/world ownership and become visible as a new chunk revision.
7. A source chunk is 16×16 in X/Z; each section is 16³. A 128×128 streamed terrain tile aggregates 8×8 source chunks, but lifecycle and collision ownership remain per 16×16 source chunk.
8. Save persistence is intentionally outside v1. World-save format 7 must not be reinterpreted by this adapter.

## Current implementation boundaries

The read view and feed are implemented and unit-tested. The terrain streamer publishes the currently loaded fixture/voxel regions into the store. The manually authored fixture is a debug-only opt-in; normal generated Big Globe terrain still returns voxel_region: None. The current renderer/collider integration is a transitional overlay on the existing heightfield path, not an authoritative full voxel terrain switch.

Agent 2's original ABI adapter is not implemented here and must remain in the liquid workstream. No liquid shader or src/liquid/ file was modified for v1.
