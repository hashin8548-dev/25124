mod block_fluid;
mod collision;
mod collision_snapshot;
mod mark;
mod pbf;
mod pbf_gpu;
mod reference_abi;
mod runtime;
mod wake;
mod shape;
mod sim_params;
mod waterfall_seed;

pub use block_fluid::{
    FluidBlockStateMap, FluidBlockStateWrite, FluidCellSnapshot, FluidCellStateWrite,
    FluidCellSurface, FluidDonorCursor, FluidPersistenceCheckpoint, FluidPersistentCell,
    FluidPersistentPosition, FluidRuntimeCheckpointState, FluidStateMapping, FluidStepAccounting, FluidStepPlan,
    FluidStepRules, FluidWorldEpochToken, FluidWorldSnapshot, FLUID_PERSISTENCE_SCHEMA_VERSION,
    MAX_FLUID_CELLS_PER_STEP, MAX_FLUID_DONORS_PER_STEP, MAX_FLUID_PROFILE_STATES,
    MAX_FLUID_WRITES_PER_STEP, SettledFluidCell, plan_block_fluid_step,
    plan_block_fluid_step_with_cursor,
};
pub use runtime::{
    FluidRuntimeBlockProfile, FluidRuntimeProfileSet, FluidRuntimeStepReceipt,
    PreparedFluidRuntimeStep, commit_prepared_same_owner_fluid_fixed_step,
    prepare_same_owner_fluid_fixed_step, run_same_owner_fluid_fixed_step,
};
pub use wake::{
    FLUID_OWNER_WAKE_SCHEMA_VERSION, FluidOwnerEventWakeFrontier, FluidOwnerIdentity,
    FluidOwnerEventWakeIngestReceipt, FluidWakeCandidate, FluidWakePromotionReceipt,
    MAX_FLUID_WAKE_CANDIDATES, MAX_FLUID_WAKE_EVENT_CELLS_PER_INGEST,
    MAX_FLUID_WAKE_EVENTS_PER_INGEST,
};
pub use collision::{
    CollisionError, PbfBodyAabb, PbfCollisionWorld, REFERENCE_COLLISION_EPSILON_M,
    REFERENCE_COLLISION_RADIUS_M, REFERENCE_MAX_DYNAMIC_BODIES, REFERENCE_SHAPE_SHIFT, is_solid,
    project_particle_delta, push_bodies, shape_out, sweep,
};
pub use collision_snapshot::{
    CollisionChunkRevision, CollisionEventSource, CollisionRevisionSource,
    CollisionSnapshotBufferTag, CollisionSnapshotGpuConsumer, CollisionSnapshotOwner,
    CollisionSnapshotRevision, CollisionSnapshotUploadTicket, GpuCollisionUploadReceipt,
};
pub use mark::{
    LAVA_ASLEEP_REST, LAVA_MARK_BASE, LAVA_MARK_THRESHOLD, LavaMark, is_lava, is_lava_sleeping,
    lava_cooled, preserve_sheet_water_mark,
};
pub use pbf::{
    ParticleConstraint, ParticleNeighbors, PbfKernelParameters, PbfParticle, PbfPhase,
    REFERENCE_BUCKET_CAPACITY, REFERENCE_HASH_BUCKETS, REFERENCE_MAX_NEIGHBORS,
    REFERENCE_PARTICLE_CAPACITY, REFERENCE_PARTICLE_SPACING_M, REFERENCE_SMOOTHING_RADIUS_M,
    build_reference_neighbors, compute_reference_constraints, compute_reference_position_deltas,
};
pub use pbf_gpu::{
    PbfGpuSettings, PbfGpuSpawnUploadReceipt, PbfParticleBatchId, PbfParticleSeed,
    PbfParticleSpawnQueue, PbfQueuedBatchDisposition, PbfQueuedBatchReceipt, PbfSpawnError,
};
pub use shape::{
    MAX_REGISTERED_SHAPES, MAX_SHAPE_ID, SHAPE_COLUMN_COUNT, SHAPE_HEIGHT_STEPS,
    SHAPE_ID_BIT_COUNT, SHAPE_ID_SHIFT, SHAPE_PACKED_WORD_COUNT, SHAPE_RESOLUTION, ShapeColumns,
    ShapeError, ShapeId, ShapeRegistry, VerticalInterval,
};
pub use sim_params::{
    REFERENCE_FINE_REFINEMENT, REFERENCE_FINE_RESOLUTION, REFERENCE_SIM_PARAMS_BYTES,
    REFERENCE_SIM_REGION, REFERENCE_SWE_RESOLUTION, SIM_CONTROL_DROP_LAVA, SIM_CONTROL_DROP_WATER,
    SIM_CONTROL_INCLUDE_SLEEPING_LAVA, SIM_CONTROL_LAVA_COMPACTION, SIM_CONTROL_WAKE_LAVA_ALL,
};
pub use waterfall_seed::{
    WATERFALL_LATTICE_EDGE, WATERFALL_PARTICLE_VOLUME_M3, WATERFALL_SEEDS_PER_SOURCE_BLOCK,
    WaterfallSeedError, waterfall_source_block_seeds,
};

use crate::config::RuntimeConfig;
use bevy::prelude::*;

/// Liquid simulation foundation and plugin registration.
///
/// Settled block-space fluids have a deterministic CPU reference reducer and a dormant same-owner
/// fixed-step driver. The driver requires an explicit complete reversible profile set and caller
/// donor frontier, then publishes only through the voxel owner's atomic state+sidecar transaction.
/// The voxel sidecar save/restore path is coordinated outside this plugin; the VoxelTerrain
/// FixedUpdate hook and its retained active-donor frontier remain coordinator-owned. No settled
/// block-fluid system is automatically registered here. This path is separate from the PBF particle
/// owner and partial GPU solver.
///
/// The PBF numerical oracle is used for reproducible shader-port tests. The render-world backend
/// owns persistent GPU buffers and executes the current partial particle-solver passes.
/// Source-indexed SoA resources and sparse predict/finalize layouts are prepared but not yet
/// dispatched. Collision uses the reference's packed voxel-shape format and swept projections.
/// SWE/fine coupling and liquid rendering remain separate port stages.
pub struct LiquidPlugin;

impl Plugin for LiquidPlugin {
    fn build(&self, app: &mut App) {
        let settings = {
            let config = app.world().resource::<RuntimeConfig>();
            PbfGpuSettings {
                fixed_delta_seconds: (1.0 / config.engine.physics.fixed_hz) as f32,
                gravity: Vec3::from_array(config.effective_gravity_m_s2()),
                ..default()
            }
        };

        app.init_resource::<ShapeRegistry>()
            .init_resource::<PbfParticleSpawnQueue>()
            .init_resource::<PbfCollisionWorld>()
            .insert_resource(settings)
            .add_plugins((
                pbf_gpu::PbfGpuPlugin,
                collision_snapshot::CollisionSnapshotGpuPlugin,
            ));
    }
}
