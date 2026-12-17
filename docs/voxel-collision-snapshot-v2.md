# Voxel collision snapshot v2

Status: **owner-side borrowed snapshot and source-shape table implemented in src/voxel/snapshot.rs; not yet consumed by Agent 2's solver adapter.** Agent 1 retains block storage, registry and shape ownership. Agent 2 remains responsible for packing/uploading into its solver ABI.

## Versioning and lifetime

VOXEL_COLLISION_SNAPSHOT_VERSION = 2 identifies the bounded snapshot contract. Existing VOXEL_COLLISION_INTERFACE_VERSION = 1 remains the separate chunk lifecycle notice feed. VoxelCollisionSnapshot<'a> borrows a complete immutable VoxelChunkRegion, its BlockStateRegistry, a matching CollisionShapeTable, the unloaded-chunk set, and the world identity string. Rust's borrow lifetime prevents those source values from being mutated or dropped while the view exists. The snapshot carries one caller-supplied world_id and world_revision, absolute block origin, [x,y,z] dimensions, and half-open dimension bounds. Chunk-local chunk_revision accompanies every loaded sample.

The constructor validates non-empty identity, non-zero dimensions, coordinate overflow, vertical extent, exact region dimension bounds, registered block states, and the shape-table registry fingerprint. A shape table built from another registry is rejected. The world owner must publish the region only after capturing all included source chunks from the same immutable world epoch represented by world_revision; do not combine chunks from different epochs.

## Sample semantics

VoxelSnapshotAvailability is explicit:

- Loaded: the source chunk is present. state = None and collision_shape_id = 0 means canonical air; non-air states are borrowed directly from the chunk.
- Unloaded: the world owner marked the source chunk unloaded. The consumer must invalidate cached collision and wait/resnapshot; never reinterpret it as air.
- Missing: the requested sample is outside the bounded snapshot or the requested source chunk has no loaded source data in the snapshot.
- OutOfDimension: Y is outside [min_y, max_y_exclusive); this is not air and not a collision shape.

sample(BlockPosition) does not clone block definitions. for_each_cell walks the bounded cuboid and passes a borrowed sample to the callback; no per-cell Vec, boxed iterator or block-capability clone is created. A consumer must reject or defer Missing, Unloaded, and OutOfDimension cells when building a complete solver region.

## Source-compatible shape table

CollisionShapeTable::from_registry canonicalizes the collision geometry definitions and assigns deterministic, one-based IDs within a shape-table revision. ID 0 is reserved for no collision. The operational cap is 4,096 non-empty shapes. Each record has 256 row-major horizontal columns (z * 16 + x) with lower/upper vertical interval endpoints in 1/32 block units. Full cubes encode [0,32] in every column. Box shapes must align exactly to 1/16 in X/Z and 1/32 in Y. Any horizontal column containing disconnected vertical intervals is rejected; it is never flattened into one broad interval.

shape_table_revision() pins the table lifetime/revision. Its registry fingerprint ensures metadata matches the registry used by the snapshot. Shape IDs are stable only within that revision; consumers must rebuild their packed cache on a new revision.

## Revisions and invalidation

The existing VoxelChunkEventFeed is the lifecycle/change stream. Consumers advance an event sequence cursor and process Loaded, Revised, and Unloaded notices carrying world ID/revision, source-chunk coordinate, and chunk revision. A Revised notice invalidates the source chunk even if a replacement has the same numeric per-instance revision counter. An Unloaded notice removes stale collision immediately. If event history overruns, resync_required means discard the affected cache and request a new snapshot rather than replay incomplete events.

A consumer pins world_id, world_revision, and shape_table_revision for the complete adapter pack/upload operation. matches_revision must be checked before accepting the uploaded result. A false result means discard the result and resnapshot; never apply data after a world rebase or registry/shape-table change.

## Minimal consumer example

~~~~rust
let snapshot = VoxelCollisionSnapshot::new(
    world_id,
    world_revision,
    absolute_origin,
    bounded_dimensions,
    dimension_bounds,
    &immutable_region,
    &registry,
    &shape_table,
    &unloaded_chunks,
)?;

let captured_shape_revision = snapshot.shape_table_revision();
let captured_world_revision = snapshot.world_revision();

snapshot.for_each_cell(|position, sample| {
    match sample.availability {
        VoxelSnapshotAvailability::Loaded => {
            // state=None is loaded air; non-air state and shape ID are borrowed.
            // Agent 2 packs this into reusable source-ABI buffers.
        }
        VoxelSnapshotAvailability::Unloaded
        | VoxelSnapshotAvailability::Missing
        | VoxelSnapshotAvailability::OutOfDimension => {
            // Mark the upload incomplete and request a fresh owner snapshot.
            // Never pack this cell as air.
        }
    }
})?;

if !snapshot.matches_revision(
    expected_world_id,
    captured_world_revision,
    captured_shape_revision,
) {
    // Discard the packed/upload candidate and resnapshot the new world epoch.
}
~~~~

The callback is illustrative; a real adapter must retain an incomplete/error flag and must not publish a partially packed region as collision-ready. The current v2 API defines the boundary only; it does not implement Agent 2's GPU packing, upload acknowledgements, or liquid solver changes.