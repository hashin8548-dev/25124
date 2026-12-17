# Agent 1 request: versioned voxel read/collision interface

Status: REQUEST FOR CONFIRMATION. No Agent 1 source files were changed by the liquid workstream.

The liquid side found the proposed interface in src/voxel/interface.rs:
- VOXEL_COLLISION_INTERFACE_VERSION = 1
- VoxelChunkReadView and VoxelBlockSample
- absolute BlockPosition, source chunk coordinate, world revision, chunk revision and dimension bounds
- VoxelChunkEventFeed with sequenced Loaded, Revised and Unloaded notices plus resync_required

Please confirm version 1 as the agreed read-only contract and clarify:

1. Is v1 stable? What changes require a version bump? Are snapshots immutable and revisions monotonic?
2. What API provides a coherent bounded-region/AABB read across source chunks and signed section Y? The current view exposes sample(position); liquid needs a batch iterator or region snapshot with revision tokens.
3. How is a consistent chunk snapshot obtained after a notice, and how is resync_required handled after event-retention rollover? Are absent sections air? Does unload identify the exact previously resident revision?
4. Confirm CollisionShape::Boxes local coordinate convention, face inclusion, overlap/union behavior and canonicalization.
5. Confirm whether collision metadata supports anything beyond None, FullCube and axis-aligned UnitBox collections. Unsupported custom/non-axis-aligned geometry must be explicit.
6. Confirm world identity and dimension-bound semantics on replacement/reload so old chunk revisions cannot alias a new world.

## Required liquid source shape representation

16×16 horizontal subcolumns per block; exactly one vertical interval per horizontal column; lower/upper quantized at 1/32 voxel, lower-inclusive/upper-exclusive; 128 u32 words / 512 bytes per shape; one-based IDs with zero reserved; operational capacity 4096.

Horizontal faces must align exactly to 1/16; vertical bounds to 1/32. Multiple boxes may union only when each horizontal column contains one contiguous vertical interval. If any column has disconnected intervals, reject the entire shape. Never fill gaps or merge lower/upper extremes. Adapter IDs remain stable and one-based, capped at 4096.

## Ownership split

Agent 1 owns semantic block identity, voxel storage, collision metadata and chunk lifecycle production. Agent 2/liquid owns a read-only adapter, source shape-registry mapping, solver-anchor rebasing and revision invalidation. Liquid must not mutate voxel storage, registry definitions or terrain generation.

World blocks are 1 m; they do not redefine source liquid particle spacing 0.0625 m or source solver-grid resolution.

Please reply with the agreed interface version, coherent bounded-region read API, revision/resync rules and collision-shape limitations for the adapter.
## Required coherent collision snapshot contract (liquid consumer requirements; Agent 1 owns implementation)

The existing per-cell `sample(position)` view plus sequenced events is not sufficient to pack one source collision region without mixed revisions. Before collision streaming can be consumed, Agent 2 requires a versioned, bounded snapshot contract with these properties:

1. **World identity and generation:** a stable world/dimension identity plus world-generation token. A snapshot or event from a previous world instance must never alias a replacement world with reused chunk coordinates/revisions.
2. **Single consistent revision:** the entire returned AABB is read from one immutable snapshot revision (or equivalent read transaction). Include the snapshot revision and the shape-table revision in the result. Do not combine independently sampled block values from different ticks.
3. **Absolute region geometry:** absolute signed integer origin and explicit dimensions for the half-open AABB, with overflow-safe extent validation. The liquid adapter performs local solver-anchor rebasing only after it receives this coherent absolute region.
4. **Explicit missing/unloaded semantics:** each cell/region distinguishes loaded air, loaded solid/fluid, unloaded chunk, missing section, and out-of-world. Unloaded/missing must not be silently converted to air or to a solid. The adapter can defer the region until all required cells are ready.
5. **Shape registry revision and lifetime:** shape IDs are stable within the declared shape-table revision; the table remains immutable/alive for the snapshot's lifetime. Zero remains no-shape; one-based IDs and the source 4096-entry adapter capacity are validated before packing.
6. **Changed-region stream:** events carry world identity, monotonic sequence, from/to revisions, and absolute changed bounds. The consumer can request a full resnapshot when event retention rolls over or `resync_required` is signaled. Incremental updates must not race an in-flight snapshot.
7. **Allocation-free bounded reads:** caller supplies reusable contiguous output spans / preallocated packed-word storage (or receives immutable flat arrays owned by the snapshot). No per-cell heap allocation, boxed iterator or per-cell object graph in the hot path.
8. **Snapshot pinning and acknowledgement:** the world snapshot and shape table remain pinned until the adapter has finished packing/uploading and acknowledges the corresponding revision. If that revision becomes obsolete during upload, the adapter discards it and requests a new coherent snapshot.

The collision adapter is the only consumer-side owner here. Agent 1 retains canonical voxel storage, block registry, shape metadata and chunk lifecycle. No second registry or storage implementation is introduced by Agent 2. Shape conversion still rejects any horizontal 1/16 subcolumn containing disconnected vertical intervals and any geometry that cannot be represented at exact 1/16 horizontal / 1/32 vertical boundaries.
