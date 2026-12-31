use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use bevy::{
    core_pipeline::schedule::camera_driver,
    prelude::*,
    render::{
        Render, RenderApp, RenderStartup, RenderSystems,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::{
            BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            BindingResource, BufferUsages, BufferVec, CachedComputePipelineId, CommandEncoder,
            CommandEncoderDescriptor, ComputePassDescriptor, ComputePipelineDescriptor,
            PipelineCache, ShaderStages, UniformBuffer, UninitBufferVec,
            binding_types::{storage_buffer, storage_buffer_read_only, uniform_buffer},
            encase::ShaderType,
        },
        renderer::{RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue},
    },
};

use super::collision_snapshot::{
    CollisionSnapshotBufferLease, CollisionSnapshotGpuConsumer, CollisionSnapshotOwner,
};
use super::reference_abi::{
    anisotropy_layout as reference_anisotropy_layout, finalize_layout as reference_finalize_layout,
    predict_layout as reference_predict_layout,
};
use super::sim_params::ReferenceSimParams;
use super::{
    PbfCollisionWorld, PbfKernelParameters, PbfPhase, REFERENCE_BUCKET_CAPACITY,
    REFERENCE_HASH_BUCKETS, REFERENCE_MAX_NEIGHBORS, REFERENCE_PARTICLE_CAPACITY,
};

const SHADER_PATH: &str = "shaders/liquid_pbf.wgsl";
const VOXEL_SHADER_PATH: &str = "shaders/liquid_voxel_pack.wgsl";
const ANISOTROPY_SHADER_PATH: &str = "shaders/liquid_anisotropy.wgsl";
const WORKGROUP_SIZE: u32 = 128;

// Production seed ingestion remains closed until collision dispatch, solver lifecycle,
// persistence, and conservation each have their own validated end-to-end path.
const GENERATED_FLUID_INJECTION_ENABLED: bool = cfg!(test);
const REFERENCE_INITIAL_POSITION_W: f32 = 0.5;
const HASH_MASK: u32 = REFERENCE_HASH_BUCKETS as u32 - 1;
const PARTICLE_SUBSTEPS: u32 = 2;
const CONSTRAINT_ITERATIONS: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
/// Seed positions and subsequent GPU state are solver-local to the accepted collision snapshot origin.
/// Emitters must subtract that epoch's absolute rebase origin before queue admission.
pub struct PbfParticleSeed {
    pub position: Vec3,
    pub velocity: Vec3,
    pub phase: PbfPhase,
}

impl PbfParticleSeed {
    pub fn new(position: Vec3, velocity: Vec3, phase: PbfPhase) -> Self {
        Self {
            position,
            velocity,
            phase,
        }
    }

    fn phase_mark(self) -> f32 {
        match self.phase {
            PbfPhase::Water => 0.0,
            PbfPhase::SheetWater => -0.01,
            PbfPhase::Lava => super::LavaMark::initial().encode(),
            PbfPhase::SleepingLava => super::LavaMark::sleeping_initial().encode(),
        }
    }
}

/// Stable identity for one source-block batch within a generated world.
///
/// For waterfalls, use the manifest world ID, a deterministic generation-recipe revision,
/// the source invocation identity (currently represented by WaterfallSourceCell.body_id), and
/// the exact absolute XYZ lower-block coordinate. Do not substitute chunk-local coordinates,
/// mesh-halo ownership, or a runtime counter.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PbfParticleBatchId {
    world_id: String,
    generation_revision: u64,
    source_invocation_id: u64,
    source_block_min_world: [i64; 3],
}

impl PbfParticleBatchId {
    pub fn new(
        world_id: impl Into<String>,
        generation_revision: u64,
        source_invocation_id: u64,
        source_block_min_world: [i64; 3],
    ) -> Self {
        Self {
            world_id: world_id.into(),
            generation_revision,
            source_invocation_id,
            source_block_min_world,
        }
    }

    pub fn world_id(&self) -> &str {
        &self.world_id
    }

    pub fn generation_revision(&self) -> u64 {
        self.generation_revision
    }

    pub fn source_invocation_id(&self) -> u64 {
        self.source_invocation_id
    }

    pub fn source_block_min_world(&self) -> [i64; 3] {
        self.source_block_min_world
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PbfQueuedBatchDisposition {
    /// This call appended the batch to the CPU spawn queue.
    Enqueued,
    /// An identical batch with this ID was already present in this queue generation.
    AlreadyEnqueued,
}

/// CPU queue admission receipt. This does not mean the render world or GPU has uploaded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PbfQueuedBatchReceipt {
    pub batch_id: PbfParticleBatchId,
    pub queue_generation: u64,
    pub first_particle: usize,
    pub particle_count: usize,
    pub disposition: PbfQueuedBatchDisposition,
}

/// GPU completion receipt for one admitted batch. This proves that its pbf_spawn
/// dispatch was submitted and completed on the render queue; it does not prove
/// persistent simulation ownership, world-save durability, or solver-to-SWE transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PbfGpuSpawnUploadReceipt {
    pub batch_id: PbfParticleBatchId,
    pub queue_generation: u64,
    pub first_particle: usize,
    pub particle_count: usize,
    pub gpu_first_particle: u32,
    pub submission_sequence: u64,
}

#[derive(Clone, Debug)]
struct PendingPbfGpuSpawnReceipt {
    batch_id: PbfParticleBatchId,
    queue_generation: u64,
    first_particle: usize,
    particle_count: usize,
    gpu_first_particle: u32,
}

/// Append-only particle seed queue. Appending never resets positions already
/// simulated in GPU memory. Calling clear starts a new simulation generation.
#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
pub struct PbfParticleSpawnQueue {
    particles: Vec<PbfParticleSeed>,
    generation: u64,
    admitted_batches: BTreeMap<PbfParticleBatchId, (usize, usize)>,
    gpu_spawn_upload_receipts: Arc<Mutex<Vec<PbfGpuSpawnUploadReceipt>>>,
}

impl PbfParticleSpawnQueue {
    /// Drain source batches whose pbf_spawn dispatch has completed on the GPU queue.
    ///
    /// Receipts are shared between the main and render worlds through this queue's extracted
    /// resource handle. They are in-memory and queue-generation scoped; receipts from generations
    /// retired by `clear()` are discarded rather than returned to the caller.
    pub fn drain_gpu_spawn_upload_receipts(&self) -> Vec<PbfGpuSpawnUploadReceipt> {
        let mut receipts = self
            .gpu_spawn_upload_receipts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        receipts
            .drain(..)
            .filter(|receipt| receipt.queue_generation == self.generation)
            .collect()
    }

    /// Current queue generation. GPU receipts from earlier generations are stale after clear.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Append one particle through the same all-or-nothing admission path as a batch.
    pub fn push(&mut self, particle: PbfParticleSeed) -> Result<(), PbfSpawnError> {
        self.push_batch(std::slice::from_ref(&particle))
    }

    /// Atomically append a complete seed batch.
    ///
    /// Every seed and the final capacity are validated before the queue is mutated, so a
    /// caller can retry a rejected source batch without leaving a prefix in the queue. This
    /// only guarantees CPU queue admission; it is not a GPU upload or solver-ownership receipt.
    pub fn push_batch(&mut self, particles: &[PbfParticleSeed]) -> Result<(), PbfSpawnError> {
        self.validate_batch(particles)?;
        self.particles.extend_from_slice(particles);
        Ok(())
    }

    /// Admit a stable source batch exactly once per queue generation.
    ///
    /// An identical retry returns the original queue range without appending again. Reusing
    /// an ID for different seed contents is an error: silently treating different source
    /// state as a retry could lose volume or hide a generation-revision bug.
    ///
    /// The returned receipt proves only CPU queue admission. GPU upload and solver ownership
    /// require separate render-world acknowledgements.
    pub fn admit_batch(
        &mut self,
        batch_id: PbfParticleBatchId,
        particles: &[PbfParticleSeed],
    ) -> Result<PbfQueuedBatchReceipt, PbfSpawnError> {
        if batch_id.world_id.trim().is_empty() {
            return Err(PbfSpawnError::EmptyBatchWorldId);
        }

        if let Some(&(first_particle, particle_count)) = self.admitted_batches.get(&batch_id) {
            let end_particle = first_particle + particle_count;
            let existing = self
                .particles
                .get(first_particle..end_particle)
                .expect("admitted batch range remains valid until queue clear");
            if !Self::same_seed_contents(existing, particles) {
                return Err(PbfSpawnError::BatchIdentityConflict);
            }

            return Ok(PbfQueuedBatchReceipt {
                batch_id,
                queue_generation: self.generation,
                first_particle,
                particle_count,
                disposition: PbfQueuedBatchDisposition::AlreadyEnqueued,
            });
        }

        self.validate_batch(particles)?;
        let first_particle = self.particles.len();
        let particle_count = particles.len();
        self.particles.extend_from_slice(particles);
        self.admitted_batches
            .insert(batch_id.clone(), (first_particle, particle_count));

        Ok(PbfQueuedBatchReceipt {
            batch_id,
            queue_generation: self.generation,
            first_particle,
            particle_count,
            disposition: PbfQueuedBatchDisposition::Enqueued,
        })
    }

    fn same_seed_contents(left: &[PbfParticleSeed], right: &[PbfParticleSeed]) -> bool {
        left.len() == right.len()
            && left.iter().zip(right).all(|(left, right)| {
                left.position.to_array().map(f32::to_bits)
                    == right.position.to_array().map(f32::to_bits)
                    && left.velocity.to_array().map(f32::to_bits)
                        == right.velocity.to_array().map(f32::to_bits)
                    && left.phase == right.phase
            })
    }

    fn validate_batch(&self, particles: &[PbfParticleSeed]) -> Result<(), PbfSpawnError> {
        if particles
            .iter()
            .any(|particle| !particle.position.is_finite() || !particle.velocity.is_finite())
        {
            return Err(PbfSpawnError::NonFiniteParticle);
        }

        let Some(new_len) = self.particles.len().checked_add(particles.len()) else {
            return Err(PbfSpawnError::ParticleCapacityExceeded {
                capacity: REFERENCE_PARTICLE_CAPACITY,
            });
        };
        if new_len > REFERENCE_PARTICLE_CAPACITY {
            return Err(PbfSpawnError::ParticleCapacityExceeded {
                capacity: REFERENCE_PARTICLE_CAPACITY,
            });
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.particles.clear();
        self.admitted_batches.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn len(&self) -> usize {
        self.particles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PbfSpawnError {
    NonFiniteParticle,
    EmptyBatchWorldId,
    BatchIdentityConflict,
    ParticleCapacityExceeded { capacity: usize },
}

impl std::fmt::Display for PbfSpawnError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFiniteParticle => write!(
                formatter,
                "liquid particle position and velocity must be finite"
            ),
            Self::EmptyBatchWorldId => write!(
                formatter,
                "liquid particle batch world ID must not be empty"
            ),
            Self::BatchIdentityConflict => write!(
                formatter,
                "liquid particle batch ID was reused with different seed contents"
            ),
            Self::ParticleCapacityExceeded { capacity } => {
                write!(
                    formatter,
                    "liquid particle capacity of {capacity} was exceeded"
                )
            }
        }
    }
}

impl std::error::Error for PbfSpawnError {}

#[derive(Resource, Clone, Copy, ExtractResource)]
#[extract_app(RenderApp)]
pub struct PbfGpuSettings {
    pub fixed_delta_seconds: f32,
    pub gravity: Vec3,
    pub substeps: u32,
    pub constraint_iterations: u32,
    /// Source THICKNESS.share() multiplier used by the 160-byte Sim uniform.
    pub thickness_share: f32,
}

impl Default for PbfGpuSettings {
    fn default() -> Self {
        Self {
            fixed_delta_seconds: 1.0 / 60.0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            substeps: PARTICLE_SUBSTEPS,
            constraint_iterations: CONSTRAINT_ITERATIONS,
            thickness_share: 1.0,
        }
    }
}

#[derive(Resource, Clone, Copy, Default, ExtractResource)]
#[extract_app(RenderApp)]
struct PbfGpuClock {
    fixed_tick: u64,
}

fn advance_pbf_fixed_tick(mut clock: ResMut<PbfGpuClock>) {
    clock.fixed_tick = clock.fixed_tick.wrapping_add(1);
}

#[derive(Clone, Copy, ShaderType)]
struct PbfGpuParams {
    counts: UVec4,
    sim: Vec4,
    kernel: Vec4,
    motion: Vec4,
    gravity: Vec4,
    frame: UVec4,
    voxel_origin: IVec4,
    voxel_dims: UVec4,
}

impl PbfGpuParams {
    fn from_reference(
        particle_count: u32,
        frame_index: u32,
        settings: PbfGpuSettings,
        collision: &PbfCollisionWorld,
        spawn_count: u32,
        spawn_offset: u32,
    ) -> Self {
        let parameters = PbfKernelParameters::from_reference();
        let h = parameters.smoothing_radius_m;
        let substeps = settings.substeps.clamp(2, 4);
        let dt = settings.fixed_delta_seconds / substeps as f32;

        Self {
            counts: UVec4::new(
                particle_count,
                HASH_MASK,
                REFERENCE_BUCKET_CAPACITY as u32,
                REFERENCE_MAX_NEIGHBORS as u32,
            ),
            sim: Vec4::new(dt, h, parameters.rest_density, parameters.relaxation),
            kernel: Vec4::new(
                parameters.poly6_coefficient,
                parameters.spiky_coefficient,
                parameters.artificial_pressure,
                parameters.artificial_pressure_reference_inverse,
            ),
            motion: Vec4::new(
                parameters.max_position_correction_m,
                0.0,
                super::REFERENCE_COLLISION_RADIUS_M,
                super::REFERENCE_COLLISION_EPSILON_M,
            ),
            gravity: settings.gravity.extend(0.0),
            frame: UVec4::new(frame_index, spawn_count, spawn_offset, 0),
            voxel_origin: collision
                .origin_cells()
                .extend(collision.bodies().len() as i32),
            voxel_dims: collision
                .dimensions()
                .extend(collision.voxel_count() as u32),
        }
    }
}

#[derive(Resource)]
struct PbfPipelines {
    layout: BindGroupLayoutDescriptor,
    reference_predict_layout: BindGroupLayoutDescriptor,
    reference_finalize_layout: BindGroupLayoutDescriptor,
    voxel_layout: BindGroupLayoutDescriptor,
    anisotropy_layout: BindGroupLayoutDescriptor,
    anisotropy: CachedComputePipelineId,
    clear_voxels: CachedComputePipelineId,
    accumulate: CachedComputePipelineId,
    pack: CachedComputePipelineId,
    spawn: CachedComputePipelineId,
    predict: CachedComputePipelineId,
    clear_hash: CachedComputePipelineId,
    insert: CachedComputePipelineId,
    gather: CachedComputePipelineId,
    lambda: CachedComputePipelineId,
    delta: CachedComputePipelineId,
    commit: CachedComputePipelineId,
    velocity: CachedComputePipelineId,
    finalize: CachedComputePipelineId,
}

struct PbfGpuBuffers {
    params: UniformBuffer<PbfGpuParams>,
    sim_params: UniformBuffer<ReferenceSimParams>,
    neighbor_indices: BufferVec<u32>,
    hash_counts: BufferVec<u32>,
    hash_items: BufferVec<u32>,
    voxel_words: BufferVec<u32>,
    body_data: BufferVec<Vec4>,
    spawn_data: BufferVec<Vec4>,
    fill_accum: UninitBufferVec<u32>,
    flow_accum: UninitBufferVec<i32>,
    packed_voxels: UninitBufferVec<u32>,
    reference_positions: UninitBufferVec<Vec4>,
    reference_velocities: UninitBufferVec<Vec4>,
    reference_predicted: UninitBufferVec<Vec4>,
    reference_corrected: UninitBufferVec<Vec4>,
    reference_lambdas: UninitBufferVec<f32>,
    reference_positions2: UninitBufferVec<Vec4>,
    reference_velocities2: UninitBufferVec<Vec4>,
    reference_compaction_counter: UninitBufferVec<u32>,
    reference_neighbor_counts: UninitBufferVec<u32>,
    reference_swe_state_disabled: UninitBufferVec<Vec4>,
    reference_swe_deposit_disabled: UninitBufferVec<u32>,
    reference_fine_state_disabled: UninitBufferVec<Vec4>,
    reference_fine_deposit_disabled: UninitBufferVec<u32>,
    reference_fine_rest_disabled: UninitBufferVec<f32>,
    anisotropy_output: UninitBufferVec<Vec4>,
}

impl PbfGpuBuffers {
    fn new() -> Self {
        Self {
            params: UniformBuffer::from(PbfGpuParams::from_reference(
                0,
                0,
                PbfGpuSettings::default(),
                &PbfCollisionWorld::default(),
                0,
                0,
            )),
            sim_params: UniformBuffer::from(ReferenceSimParams::from_current_runtime(
                0,
                0,
                PbfGpuSettings::default(),
                &PbfCollisionWorld::default(),
            )),
            neighbor_indices: BufferVec::new(BufferUsages::STORAGE),
            hash_counts: BufferVec::new(BufferUsages::STORAGE),
            hash_items: BufferVec::new(BufferUsages::STORAGE),
            voxel_words: BufferVec::new(BufferUsages::STORAGE),
            body_data: BufferVec::new(BufferUsages::STORAGE),
            spawn_data: BufferVec::new(BufferUsages::STORAGE),
            fill_accum: UninitBufferVec::new(BufferUsages::STORAGE),
            flow_accum: UninitBufferVec::new(BufferUsages::STORAGE),
            packed_voxels: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_positions: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_velocities: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_predicted: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_corrected: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_lambdas: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_positions2: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_velocities2: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_compaction_counter: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_neighbor_counts: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_swe_state_disabled: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_swe_deposit_disabled: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_fine_state_disabled: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_fine_deposit_disabled: UninitBufferVec::new(BufferUsages::STORAGE),
            reference_fine_rest_disabled: UninitBufferVec::new(BufferUsages::STORAGE),
            anisotropy_output: UninitBufferVec::new(BufferUsages::STORAGE),
        }
    }

    /// Reserve source arrays once at fixed capacity. They are live authoritative
    /// state; append-only spawn batches must not clear existing GPU contents.
    fn ensure_reference_particle_arrays(&mut self, particle_count: usize, device: &RenderDevice) {
        let allocation_count = REFERENCE_PARTICLE_CAPACITY;
        if self.reference_positions.capacity() < allocation_count {
            self.reference_positions.clear();
            self.reference_positions.add_multiple(allocation_count);
            self.reference_positions.reserve(allocation_count, device);
            self.reference_positions.write_buffer(device);

            self.reference_velocities.clear();
            self.reference_velocities.add_multiple(allocation_count);
            self.reference_velocities.reserve(allocation_count, device);
            self.reference_velocities.write_buffer(device);

            self.reference_neighbor_counts.clear();
            self.reference_neighbor_counts
                .add_multiple(allocation_count);
            self.reference_neighbor_counts
                .reserve(allocation_count, device);
            self.reference_neighbor_counts.write_buffer(device);

            self.reference_predicted.clear();
            self.reference_predicted.add_multiple(allocation_count);
            self.reference_predicted.reserve(allocation_count, device);
            self.reference_predicted.write_buffer(device);

            self.reference_corrected.clear();
            self.reference_corrected.add_multiple(allocation_count);
            self.reference_corrected.reserve(allocation_count, device);
            self.reference_corrected.write_buffer(device);

            self.reference_lambdas.clear();
            self.reference_lambdas.add_multiple(allocation_count);
            self.reference_lambdas.reserve(allocation_count, device);
            self.reference_lambdas.write_buffer(device);

            self.reference_positions2.clear();
            self.reference_positions2.add_multiple(allocation_count);
            self.reference_positions2.reserve(allocation_count, device);
            self.reference_positions2.write_buffer(device);

            self.reference_velocities2.clear();
            self.reference_velocities2.add_multiple(allocation_count);
            self.reference_velocities2.reserve(allocation_count, device);
            self.reference_velocities2.write_buffer(device);

            self.reference_compaction_counter.clear();
            self.reference_compaction_counter.add_multiple(4);
            self.reference_compaction_counter.reserve(4, device);
            self.reference_compaction_counter.write_buffer(device);
        }

        self.reserve_disabled_grid_bindings(device);
        let output_count = particle_count.max(1).saturating_mul(4);
        if self.anisotropy_output.capacity() < output_count {
            self.anisotropy_output.clear();
            self.anisotropy_output.add_multiple(output_count);
            self.anisotropy_output.reserve(output_count, device);
            self.anisotropy_output.write_buffer(device);
        }
    }
    /// Bindings for the 512² SWE and 1024² fine grids stay non-empty while the
    /// source Sim uniform disables both regions. They are one-element
    /// placeholders, not substitutes for the real grid resources.
    fn reserve_disabled_grid_bindings(&mut self, device: &RenderDevice) {
        if self.reference_swe_state_disabled.capacity() == 0 {
            self.reference_swe_state_disabled.add_multiple(1);
            self.reference_swe_state_disabled.write_buffer(device);
        }
        if self.reference_swe_deposit_disabled.capacity() == 0 {
            self.reference_swe_deposit_disabled.add_multiple(1);
            self.reference_swe_deposit_disabled.write_buffer(device);
        }
        if self.reference_fine_state_disabled.capacity() == 0 {
            self.reference_fine_state_disabled.add_multiple(1);
            self.reference_fine_state_disabled.write_buffer(device);
        }
        if self.reference_fine_deposit_disabled.capacity() == 0 {
            self.reference_fine_deposit_disabled.add_multiple(1);
            self.reference_fine_deposit_disabled.write_buffer(device);
        }
        if self.reference_fine_rest_disabled.capacity() == 0 {
            self.reference_fine_rest_disabled.add_multiple(1);
            self.reference_fine_rest_disabled.write_buffer(device);
        }
    }

    /// Sizes and zero-initializes the per-voxel accumulation and packed output
    /// buffers when the active collision region changes.
    fn resize_voxel_outputs(
        &mut self,
        voxel_count: usize,
        device: &RenderDevice,
        queue: &RenderQueue,
    ) {
        let allocation_count = voxel_count.max(1);
        let fill_count = allocation_count.saturating_mul(2);
        let flow_count = allocation_count.saturating_mul(3);
        let packed_count = allocation_count.saturating_mul(3);

        self.fill_accum.clear();
        self.fill_accum.add_multiple(fill_count);
        self.fill_accum.reserve(fill_count, device);
        self.fill_accum.write_buffer(device);

        self.flow_accum.clear();
        self.flow_accum.add_multiple(flow_count);
        self.flow_accum.reserve(flow_count, device);
        self.flow_accum.write_buffer(device);

        self.packed_voxels.clear();
        self.packed_voxels.add_multiple(packed_count);
        self.packed_voxels.reserve(packed_count, device);
        self.packed_voxels.write_buffer(device);
        let _ = queue;
    }

    /// Reserve the neighbor and hash side tables at their fixed source
    /// capacities so append batches cannot trigger backing-store replacement.
    fn reserve_particle_capacity(&mut self, device: &RenderDevice) {
        self.neighbor_indices.reserve(
            REFERENCE_PARTICLE_CAPACITY * REFERENCE_MAX_NEIGHBORS,
            device,
        );
        self.hash_counts.reserve(REFERENCE_HASH_BUCKETS, device);
        self.hash_items
            .reserve(REFERENCE_HASH_BUCKETS * REFERENCE_BUCKET_CAPACITY, device);
    }
}

#[derive(Resource, Default)]
struct PbfGpuState {
    buffers: Option<PbfGpuBuffers>,
    particle_count: u32,
    uploaded_generation: Option<u64>,
    uploaded_seed_count: usize,
    uploaded_collision_revision: Option<u64>,
    uploaded_voxel_region: Option<(IVec3, UVec3)>,
    anisotropy_capacity: usize,
    voxel_count: u32,
    voxel_outputs_need_clear: bool,
    frame_index: u32,
    last_fixed_tick: u64,
    spawn_count: u32,
    spawn_offset: u32,
    pending_spawn_receipts: Vec<PendingPbfGpuSpawnReceipt>,
    submitted_spawn_receipts: Vec<PbfGpuSpawnUploadReceipt>,
    spawn_submission_sequence: u64,
    bind_group: Option<BindGroup>,
    voxel_bind_group: Option<BindGroup>,
    anisotropy_bind_group: Option<BindGroup>,
    reference_predict_bind_group: Option<BindGroup>,
    reference_finalize_bind_group: Option<BindGroup>,
    collision_snapshot_generation: Option<u64>,
    collision_buffer_lease: Option<CollisionSnapshotBufferLease>,
}

pub struct PbfGpuPlugin;

impl Plugin for PbfGpuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PbfGpuClock>()
            .add_systems(FixedUpdate, advance_pbf_fixed_tick)
            .add_plugins((
                ExtractResourcePlugin::<PbfParticleSpawnQueue>::default(),
                ExtractResourcePlugin::<PbfGpuSettings>::default(),
                ExtractResourcePlugin::<PbfCollisionWorld>::default(),
                ExtractResourcePlugin::<PbfGpuClock>::default(),
            ));

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app
            .init_resource::<PbfGpuState>()
            .add_systems(RenderStartup, init_pbf_pipelines)
            .add_systems(
                Render,
                upload_particle_seeds
                    .in_set(RenderSystems::Prepare)
                    .before(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Render,
                prepare_pbf_bind_group.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(RenderGraph, dispatch_pbf.before(camera_driver))
            .add_systems(
                RenderGraph,
                acknowledge_completed_gpu_spawn_batches.in_set(RenderGraphSystems::Finish),
            );
    }
}

// Bevy's storage_buffer<T>(bool) argument is `has_dynamic_offset`, not access mode;
// it always creates read-write storage. Use storage_buffer_read_only<T>(false) for WGSL `var<storage, read>`.
fn init_pbf_pipelines(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    pipeline_cache: Res<PipelineCache>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "25124 liquid PBF source SoA storage layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<PbfGpuParams>(false),
                storage_buffer::<Vec<Vec4>>(false),          // pos
                storage_buffer::<Vec<Vec4>>(false),          // vel
                storage_buffer::<Vec<Vec4>>(false),          // pred
                storage_buffer::<Vec<Vec4>>(false),          // pred2
                storage_buffer::<Vec<f32>>(false),           // lam
                storage_buffer::<Vec<u32>>(false),           // nbr
                storage_buffer::<Vec<u32>>(false),           // cellCount
                storage_buffer::<Vec<u32>>(false),           // cellItems
                storage_buffer_read_only::<Vec<u32>>(false), // voxels
                storage_buffer_read_only::<Vec<Vec4>>(false), // bodies
                storage_buffer_read_only::<Vec<Vec4>>(false), // spawn staging
                storage_buffer::<Vec<u32>>(false),           // nbrCount
            ),
        ),
    );
    let reference_predict_layout = reference_predict_layout();
    let reference_finalize_layout = reference_finalize_layout();
    let voxel_layout = BindGroupLayoutDescriptor::new(
        "25124 liquid voxel accumulation and packing SoA layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<PbfGpuParams>(false),
                storage_buffer_read_only::<Vec<Vec4>>(false), // pos
                storage_buffer_read_only::<Vec<Vec4>>(false), // vel
                storage_buffer::<Vec<u32>>(false),            // fill
                storage_buffer::<Vec<i32>>(false),            // flow
                storage_buffer::<Vec<u32>>(false),            // packed
            ),
        ),
    );
    let anisotropy_layout = reference_anisotropy_layout();
    let anisotropy_shader = asset_server.load(ANISOTROPY_SHADER_PATH);
    let anisotropy_pipeline_layout = anisotropy_layout.clone();
    let anisotropy_queue = |entry_point: &'static str| {
        pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some(format!("25124 liquid anisotropy {entry_point}").into()),
            layout: vec![anisotropy_pipeline_layout.clone()],
            shader: anisotropy_shader.clone(),
            entry_point: Some(Cow::from(entry_point)),
            ..default()
        })
    };
    let shader = asset_server.load(SHADER_PATH);
    let pipeline_layout = layout.clone();
    let queue = |entry_point: &'static str| {
        pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some(format!("25124 liquid PBF {entry_point}").into()),
            layout: vec![pipeline_layout.clone()],
            shader: shader.clone(),
            entry_point: Some(Cow::from(entry_point)),
            ..default()
        })
    };
    let voxel_shader = asset_server.load(VOXEL_SHADER_PATH);
    let voxel_pipeline_layout = voxel_layout.clone();
    let voxel_queue = |entry_point: &'static str| {
        pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some(format!("25124 liquid voxel {entry_point}").into()),
            layout: vec![voxel_pipeline_layout.clone()],
            shader: voxel_shader.clone(),
            entry_point: Some(Cow::from(entry_point)),
            ..default()
        })
    };

    commands.insert_resource(PbfPipelines {
        layout,
        reference_predict_layout,
        reference_finalize_layout,
        voxel_layout,
        anisotropy_layout,
        anisotropy: anisotropy_queue("liquid_anisotropy"),
        clear_voxels: voxel_queue("liquid_clear"),
        accumulate: voxel_queue("liquid_accumulate"),
        pack: voxel_queue("liquid_pack"),
        spawn: queue("pbf_spawn"),
        predict: queue("pbf_predict"),
        clear_hash: queue("pbf_clear_hash"),
        insert: queue("pbf_insert"),
        gather: queue("pbf_gather"),
        lambda: queue("pbf_lambda"),
        delta: queue("pbf_delta"),
        commit: queue("pbf_commit"),
        velocity: queue("pbf_velocity"),
        finalize: queue("pbf_finalize"),
    });
}

fn reference_spawn_position(position: Vec3) -> Vec4 {
    position.extend(REFERENCE_INITIAL_POSITION_W)
}

/// Publish source-batch receipts only after all work already submitted to this queue completes.
/// The callback is intentionally short; consumers drain the shared ledger from the main world.
fn enqueue_gpu_spawn_completion_receipts(
    queue: &RenderQueue,
    ledger: Arc<Mutex<Vec<PbfGpuSpawnUploadReceipt>>>,
    receipts: Vec<PbfGpuSpawnUploadReceipt>,
) {
    if receipts.is_empty() {
        return;
    }
    queue.on_submitted_work_done(move || {
        let mut completed = ledger
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        completed.extend(receipts);
    });
}

fn accepted_spawn_count(current_count: usize, requested_count: usize) -> usize {
    REFERENCE_PARTICLE_CAPACITY
        .saturating_sub(current_count)
        .min(requested_count)
}
fn upload_particle_seeds(
    queue: Res<PbfParticleSpawnQueue>,
    settings: Res<PbfGpuSettings>,
    collision: Res<PbfCollisionWorld>,
    collision_owner: Res<CollisionSnapshotOwner>,
    collision_consumer: Res<CollisionSnapshotGpuConsumer>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut state: ResMut<PbfGpuState>,
) {
    if !GENERATED_FLUID_INJECTION_ENABLED {
        return;
    }

    // Keep queued sources untouched until a current owner snapshot has been accepted.
    // Generated-fluid injection remains disabled whenever the production owner is absent.
    let Some(collision_lease) = collision_owner.active_buffer_lease(&collision_consumer) else {
        return;
    };
    let collision_tag = collision_lease.tag().clone();
    let Some(snapshot_voxel_count) = collision_tag
        .dimensions
        .iter()
        .try_fold(1_u32, |count, dimension| count.checked_mul(*dimension))
    else {
        error!("Accepted collision snapshot dimensions overflow the PBF voxel count");
        return;
    };
    if snapshot_voxel_count == 0 {
        error!("Accepted collision snapshot has empty dimensions; refusing PBF upload");
        return;
    }
    let collision_generation = collision_tag.generation;
    if state.collision_snapshot_generation != Some(collision_generation) {
        state.bind_group = None;
        state.anisotropy_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
        state.collision_buffer_lease = Some(collision_lease.clone());
        state.collision_snapshot_generation = Some(collision_generation);
    } else {
        state.collision_buffer_lease = Some(collision_lease.clone());
    }

    state.frame_index = state.frame_index.wrapping_add(1);
    if state.spawn_count == 0 {
        state.spawn_offset = state.particle_count;
        if let Some(gpu) = state.buffers.as_mut() {
            gpu.spawn_data.clear();
        }
    }

    // A generation change is an explicit clear/reset, not an incremental edit.
    if state.uploaded_generation != Some(queue.generation) {
        state.buffers = Some(PbfGpuBuffers::new());
        state.particle_count = 0;
        state.spawn_count = 0;
        state.spawn_offset = 0;
        state.uploaded_seed_count = 0;
        state.pending_spawn_receipts.clear();
        state.uploaded_generation = Some(queue.generation);
        state.uploaded_collision_revision = None;
        state.uploaded_voxel_region = None;
        state.anisotropy_capacity = 0;
        state.voxel_count = 0;
        state.spawn_offset = 0;
        state.bind_group = None;
        state.voxel_bind_group = None;
        state.anisotropy_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
    }

    // Upload only newly appended seeds. Existing particle positions remain GPU-owned.
    if queue.particles.len() > state.uploaded_seed_count {
        let first_new = state.uploaded_seed_count;
        let new_seeds = &queue.particles[first_new..];
        let requested_count = new_seeds.len();
        let capacity_count = accepted_spawn_count(state.particle_count as usize, requested_count);
        // Never split a source batch at the GPU capacity boundary. The CPU queue has already
        // admitted complete batches atomically, so defer the whole observed tail if it cannot fit.
        let accepted_count = if capacity_count == requested_count {
            capacity_count
        } else {
            0
        };

        if accepted_count < requested_count {
            warn!(
                "Liquid particle capacity reached; deferred {} queued particles atomically",
                requested_count
            );
        }

        if accepted_count > 0 {
            let gpu_first_particle = state.particle_count;
            let accepted_end = first_new + accepted_count;
            for (batch_id, &(batch_first, batch_count)) in &queue.admitted_batches {
                let batch_end = batch_first.saturating_add(batch_count);
                if batch_count > 0 && batch_first >= first_new && batch_end <= accepted_end {
                    state
                        .pending_spawn_receipts
                        .push(PendingPbfGpuSpawnReceipt {
                            batch_id: batch_id.clone(),
                            queue_generation: queue.generation,
                            first_particle: batch_first,
                            particle_count: batch_count,
                            gpu_first_particle: gpu_first_particle
                                + u32::try_from(batch_first - first_new)
                                    .expect("admitted queue range fits the GPU particle index"),
                        });
                }
            }

            let gpu = state.buffers.get_or_insert_with(PbfGpuBuffers::new);
            gpu.reserve_particle_capacity(&render_device);

            for seed in new_seeds[..accepted_count].iter().copied() {
                gpu.spawn_data.push(reference_spawn_position(seed.position));
                gpu.spawn_data.push(Vec4::new(
                    seed.velocity.x,
                    seed.velocity.y,
                    seed.velocity.z,
                    seed.phase_mark(),
                ));
            }
            gpu.spawn_data.write_buffer(&render_device, &render_queue);

            if state.spawn_count == 0 {
                state.spawn_offset = state.particle_count;
            }
            state.spawn_count += accepted_count as u32;
            state.particle_count += accepted_count as u32;
            state.bind_group = None;
            state.voxel_bind_group = None;
            state.anisotropy_bind_group = None;
            state.reference_predict_bind_group = None;
            state.reference_finalize_bind_group = None;
        }

        // Keep a capacity-deferred tail pending for a later render prepare pass.
        state.uploaded_seed_count = first_new + accepted_count;
    }
    let collision_revision = collision.revision();
    if state.uploaded_collision_revision != Some(collision_revision) {
        let voxel_words = collision.voxel_words();
        let bodies = collision.bodies();
        let gpu = state.buffers.get_or_insert_with(PbfGpuBuffers::new);

        gpu.voxel_words.clear();
        if voxel_words.is_empty() {
            gpu.voxel_words.push(0);
        } else {
            for &word in voxel_words {
                gpu.voxel_words.push(word);
            }
        }
        gpu.voxel_words.write_buffer(&render_device, &render_queue);

        gpu.body_data.clear();
        debug_assert_eq!(
            std::mem::size_of::<Vec4>() * 3,
            super::reference_abi::REFERENCE_BODY_RECORD_BYTES as usize
        );
        for body in bodies {
            gpu.body_data.push(body.min.extend(0.0));
            gpu.body_data.push(body.max.extend(0.0));
            gpu.body_data.push(body.velocity.extend(0.0));
        }
        if bodies.is_empty() {
            // Reference Body is three vec4 values (48 bytes), even when
            // body_count=0; keep the minimum storage binding size valid.
            gpu.body_data.push(Vec4::ZERO);
            gpu.body_data.push(Vec4::ZERO);
            gpu.body_data.push(Vec4::ZERO);
        }
        gpu.body_data.write_buffer(&render_device, &render_queue);

        state.uploaded_collision_revision = Some(collision_revision);
        state.bind_group = None;
        state.anisotropy_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
    }

    let voxel_region = (IVec3::ZERO, UVec3::from_array(collision_tag.dimensions));
    if state.uploaded_voxel_region != Some(voxel_region) {
        let voxel_count = snapshot_voxel_count as usize;
        let gpu = state.buffers.get_or_insert_with(PbfGpuBuffers::new);
        gpu.resize_voxel_outputs(voxel_count, &render_device, &render_queue);
        state.uploaded_voxel_region = Some(voxel_region);
        state.voxel_count = u32::try_from(voxel_count).unwrap_or(u32::MAX);
        state.voxel_outputs_need_clear = true;
        state.voxel_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
    }

    let desired_anisotropy_capacity = state.particle_count as usize;
    if desired_anisotropy_capacity > state.anisotropy_capacity {
        let gpu = state.buffers.get_or_insert_with(PbfGpuBuffers::new);
        gpu.ensure_reference_particle_arrays(desired_anisotropy_capacity, &render_device);
        state.anisotropy_capacity = desired_anisotropy_capacity;
        state.anisotropy_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
    }

    let particle_count = state.particle_count;
    let frame_index = state.frame_index;
    let spawn_count = state.spawn_count;
    let spawn_offset = state.spawn_offset;
    let mut params = PbfGpuParams::from_reference(
        particle_count,
        frame_index,
        *settings,
        &collision,
        spawn_count,
        spawn_offset,
    );
    params.voxel_origin = IVec3::ZERO.extend(collision.bodies().len() as i32);
    params.voxel_dims = UVec3::from_array(collision_tag.dimensions).extend(snapshot_voxel_count);

    let Some(gpu) = state.buffers.as_mut() else {
        return;
    };
    gpu.params.set(params);
    gpu.params.write_buffer(&render_device, &render_queue);

    let mut sim_params = ReferenceSimParams::from_current_runtime(
        particle_count,
        frame_index,
        *settings,
        &collision,
    );
    sim_params.dims =
        IVec3::from_array(collision_tag.dimensions.map(|dimension| dimension as i32)).extend(0);
    sim_params.origin = IVec3::ZERO.extend(collision.bodies().len() as i32);
    gpu.sim_params.set(sim_params);
    gpu.sim_params.write_buffer(&render_device, &render_queue);
}

fn prepare_pbf_bind_group(
    pipeline: Res<PbfPipelines>,
    render_device: Res<RenderDevice>,
    pipeline_cache: Res<PipelineCache>,
    collision_owner: Res<CollisionSnapshotOwner>,
    collision_consumer: Res<CollisionSnapshotGpuConsumer>,
    mut state: ResMut<PbfGpuState>,
) {
    let Some(collision_lease) = collision_owner.active_buffer_lease(&collision_consumer) else {
        state.bind_group = None;
        state.anisotropy_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
        state.collision_buffer_lease = None;
        state.collision_snapshot_generation = None;
        return;
    };
    let generation = collision_lease.tag().generation;
    if state.collision_snapshot_generation != Some(generation) {
        state.bind_group = None;
        state.anisotropy_bind_group = None;
        state.reference_predict_bind_group = None;
        state.reference_finalize_bind_group = None;
        state.collision_snapshot_generation = Some(generation);
    }
    state.collision_buffer_lease = Some(collision_lease.clone());

    if state.particle_count == 0 {
        return;
    }

    let needs_main = state.bind_group.is_none();
    let needs_voxels = state.voxel_count > 0 && state.voxel_bind_group.is_none();
    let needs_anisotropy = state.anisotropy_bind_group.is_none();
    let needs_reference_predict = state.reference_predict_bind_group.is_none();
    let needs_reference_finalize = state.reference_finalize_bind_group.is_none();
    if !needs_main
        && !needs_voxels
        && !needs_anisotropy
        && !needs_reference_predict
        && !needs_reference_finalize
    {
        return;
    }

    let voxel_count = state.voxel_count;
    let Some(gpu) = state.buffers.as_ref() else {
        return;
    };

    let new_main = if needs_main {
        let (
            Some(positions),
            Some(velocities),
            Some(predicted),
            Some(corrected),
            Some(lambdas),
            Some(neighbor_indices),
            Some(hash_counts),
            Some(hash_items),
            Some(body_data),
            Some(spawn_data),
            Some(neighbor_counts),
        ) = (
            gpu.reference_positions.binding(),
            gpu.reference_velocities.binding(),
            gpu.reference_predicted.binding(),
            gpu.reference_corrected.binding(),
            gpu.reference_lambdas.binding(),
            gpu.neighbor_indices.binding(),
            gpu.hash_counts.binding(),
            gpu.hash_items.binding(),
            gpu.body_data.binding(),
            gpu.spawn_data.binding(),
            gpu.reference_neighbor_counts.binding(),
        )
        else {
            return;
        };

        Some(render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&pipeline.layout),
            &BindGroupEntries::sequential((
                &gpu.params,
                positions,
                velocities,
                predicted,
                corrected,
                lambdas,
                neighbor_indices,
                hash_counts,
                hash_items,
                BindingResource::Buffer(collision_lease.buffer().as_entire_buffer_binding()),
                body_data,
                spawn_data,
                neighbor_counts,
            )),
        ))
    } else {
        None
    };
    let new_voxel = if needs_voxels && voxel_count > 0 {
        let (
            Some(positions),
            Some(velocities),
            Some(fill_accum),
            Some(flow_accum),
            Some(packed_voxels),
        ) = (
            gpu.reference_positions.binding(),
            gpu.reference_velocities.binding(),
            gpu.fill_accum.binding(),
            gpu.flow_accum.binding(),
            gpu.packed_voxels.binding(),
        )
        else {
            return;
        };

        Some(render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&pipeline.voxel_layout),
            &BindGroupEntries::sequential((
                &gpu.params,
                positions,
                velocities,
                fill_accum,
                flow_accum,
                packed_voxels,
            )),
        ))
    } else {
        None
    };
    let new_anisotropy = if needs_anisotropy {
        let (
            Some(positions),
            Some(velocities),
            Some(anisotropy_output),
            Some(neighbor_indices),
            Some(neighbor_counts),
        ) = (
            gpu.reference_positions.binding(),
            gpu.reference_velocities.binding(),
            gpu.anisotropy_output.binding(),
            gpu.neighbor_indices.binding(),
            gpu.reference_neighbor_counts.binding(),
        )
        else {
            return;
        };

        Some(render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&pipeline.anisotropy_layout),
            &BindGroupEntries::with_indices((
                (0, &gpu.sim_params),
                (1, positions),
                (2, velocities),
                (
                    8,
                    BindingResource::Buffer(collision_lease.buffer().as_entire_buffer_binding()),
                ),
                (13, anisotropy_output),
                (17, neighbor_indices),
                (18, neighbor_counts),
            )),
        ))
    } else {
        None
    };
    let new_reference_predict = if needs_reference_predict {
        let (
            Some(positions),
            Some(velocities),
            Some(predicted),
            Some(hash_counts),
            Some(hash_items),
            Some(fill_accum),
            Some(packed_voxels),
            Some(body_data),
            Some(swe_state),
            Some(swe_deposit),
            Some(fine_state),
            Some(fine_deposit),
            Some(fine_rest),
        ) = (
            gpu.reference_positions.binding(),
            gpu.reference_velocities.binding(),
            gpu.reference_predicted.binding(),
            gpu.hash_counts.binding(),
            gpu.hash_items.binding(),
            gpu.fill_accum.binding(),
            gpu.packed_voxels.binding(),
            gpu.body_data.binding(),
            gpu.reference_swe_state_disabled.binding(),
            gpu.reference_swe_deposit_disabled.binding(),
            gpu.reference_fine_state_disabled.binding(),
            gpu.reference_fine_deposit_disabled.binding(),
            gpu.reference_fine_rest_disabled.binding(),
        )
        else {
            return;
        };

        Some(render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&pipeline.reference_predict_layout),
            &BindGroupEntries::with_indices((
                (0, &gpu.sim_params),
                (1, positions),
                (2, velocities),
                (3, predicted),
                (6, hash_counts),
                (7, hash_items),
                (
                    8,
                    BindingResource::Buffer(collision_lease.buffer().as_entire_buffer_binding()),
                ),
                (9, fill_accum),
                (11, packed_voxels),
                (12, body_data),
                (19, swe_state),
                (20, swe_deposit),
                (21, fine_state),
                (22, fine_deposit),
                (23, fine_rest),
            )),
        ))
    } else {
        None
    };

    let new_reference_finalize = if needs_reference_finalize {
        let (
            Some(positions),
            Some(velocities),
            Some(predicted),
            Some(corrected),
            Some(packed_voxels),
            Some(body_data),
            Some(neighbors),
            Some(neighbor_counts),
        ) = (
            gpu.reference_positions.binding(),
            gpu.reference_velocities.binding(),
            gpu.reference_predicted.binding(),
            gpu.reference_corrected.binding(),
            gpu.packed_voxels.binding(),
            gpu.body_data.binding(),
            gpu.neighbor_indices.binding(),
            gpu.reference_neighbor_counts.binding(),
        )
        else {
            return;
        };

        Some(render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&pipeline.reference_finalize_layout),
            &BindGroupEntries::with_indices((
                (0, &gpu.sim_params),
                (1, positions),
                (2, velocities),
                (3, predicted),
                (4, corrected),
                (
                    8,
                    BindingResource::Buffer(collision_lease.buffer().as_entire_buffer_binding()),
                ),
                (11, packed_voxels),
                (12, body_data),
                (17, neighbors),
                (18, neighbor_counts),
            )),
        ))
    } else {
        None
    };

    if let Some(bind_group) = new_main {
        state.bind_group = Some(bind_group);
    }
    if let Some(bind_group) = new_voxel {
        state.voxel_bind_group = Some(bind_group);
    }
    if let Some(bind_group) = new_anisotropy {
        state.anisotropy_bind_group = Some(bind_group);
    }
    if let Some(bind_group) = new_reference_predict {
        state.reference_predict_bind_group = Some(bind_group);
    }
    if let Some(bind_group) = new_reference_finalize {
        state.reference_finalize_bind_group = Some(bind_group);
    }
}
fn dispatch_pbf(
    pipeline_cache: Res<PipelineCache>,
    pipelines: Res<PbfPipelines>,
    mut state: ResMut<PbfGpuState>,
    settings: Res<PbfGpuSettings>,
    clock: Res<PbfGpuClock>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    collision_owner: Res<CollisionSnapshotOwner>,
    collision_consumer: Res<CollisionSnapshotGpuConsumer>,
) {
    if state.particle_count == 0 {
        state.last_fixed_tick = clock.fixed_tick;
        return;
    }

    let pending_ticks = clock.fixed_tick.wrapping_sub(state.last_fixed_tick);
    let spawn_count = state.spawn_count;
    if pending_ticks == 0 && spawn_count == 0 {
        return;
    }

    let Some(expected_generation) = state.collision_snapshot_generation else {
        state.last_fixed_tick = clock.fixed_tick;
        return;
    };
    if state
        .collision_buffer_lease
        .as_ref()
        .is_none_or(|lease| lease.tag().generation != expected_generation)
    {
        state.last_fixed_tick = clock.fixed_tick;
        return;
    }

    let submitted = collision_owner.with_active_buffer_for_dispatch(
        &collision_consumer,
        &render_queue,
        |_collision_buffer, collision_tag| {
            if collision_tag.generation != expected_generation {
                return false;
            }
            let mut command_encoder =
                render_device.create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("25124 owner-validated PBF collision solver dispatch"),
                });
            let Some(bind_group) = state.bind_group.as_ref() else {
                return false;
            };
            let voxel_bind_group = state.voxel_bind_group.as_ref();
            let anisotropy_bind_group = state.anisotropy_bind_group.as_ref();

            // Never record a partial solver sequence. Append work and simulation work
            // remain pending until all pipelines needed for that transaction are ready.
            if spawn_count > 0
                && pipeline_cache
                    .get_compute_pipeline(pipelines.spawn)
                    .is_none()
            {
                return false;
            }

            let required_pipelines = [
                pipelines.predict,
                pipelines.clear_hash,
                pipelines.insert,
                pipelines.gather,
                pipelines.lambda,
                pipelines.delta,
                pipelines.commit,
                pipelines.velocity,
                pipelines.finalize,
            ];
            if pending_ticks > 0
                && required_pipelines
                    .iter()
                    .any(|pipeline| pipeline_cache.get_compute_pipeline(*pipeline).is_none())
            {
                return false;
            }

            let voxel_count = state.voxel_count;
            if pending_ticks > 0 && voxel_count > 0 {
                let voxel_pipelines =
                    [pipelines.clear_voxels, pipelines.accumulate, pipelines.pack];
                if voxel_pipelines
                    .iter()
                    .any(|pipeline| pipeline_cache.get_compute_pipeline(*pipeline).is_none())
                    || voxel_bind_group.is_none()
                {
                    return false;
                }
            }
            if pending_ticks > 0
                && (pipeline_cache
                    .get_compute_pipeline(pipelines.anisotropy)
                    .is_none()
                    || anisotropy_bind_group.is_none())
            {
                return false;
            }

            let groups = state.particle_count.div_ceil(WORKGROUP_SIZE);
            let run_stage = |command_encoder: &mut CommandEncoder,
                             pipeline: CachedComputePipelineId,
                             workgroups: u32,
                             label: &'static str| {
                if workgroups == 0 {
                    return;
                }
                let Some(compute_pipeline) = pipeline_cache.get_compute_pipeline(pipeline) else {
                    return;
                };
                let mut pass = command_encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some(label),
                    ..default()
                });
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_pipeline(compute_pipeline);
                pass.dispatch_workgroups(workgroups, 1, 1);
            };

            let spawn_dispatch_recorded = spawn_count > 0;
            if spawn_dispatch_recorded {
                run_stage(
                    &mut command_encoder,
                    pipelines.spawn,
                    spawn_count.div_ceil(WORKGROUP_SIZE),
                    "Liquid PBF append particle seeds",
                );
            }

            let substeps = settings.substeps.clamp(2, 4);
            let iterations = settings.constraint_iterations.clamp(2, 8);

            let mut clear_voxel_outputs = state.voxel_outputs_need_clear;
            let voxel_group = if voxel_count > 0 {
                Some(voxel_bind_group.expect("voxel bind group readiness was checked"))
            } else {
                None
            };
            let voxel_workgroups = voxel_count.div_ceil(WORKGROUP_SIZE);

            for _ in 0..pending_ticks {
                for _ in 0..substeps {
                    run_stage(
                        &mut command_encoder,
                        pipelines.predict,
                        groups,
                        "Liquid PBF predict",
                    );
                    run_stage(
                        &mut command_encoder,
                        pipelines.clear_hash,
                        REFERENCE_HASH_BUCKETS as u32 / WORKGROUP_SIZE,
                        "Liquid PBF clear spatial hash",
                    );
                    run_stage(
                        &mut command_encoder,
                        pipelines.insert,
                        groups,
                        "Liquid PBF insert particles",
                    );
                    run_stage(
                        &mut command_encoder,
                        pipelines.gather,
                        groups,
                        "Liquid PBF gather neighbors",
                    );

                    for _ in 0..iterations {
                        run_stage(
                            &mut command_encoder,
                            pipelines.lambda,
                            groups,
                            "Liquid PBF density constraints",
                        );
                        run_stage(
                            &mut command_encoder,
                            pipelines.delta,
                            groups,
                            "Liquid PBF position corrections",
                        );
                        run_stage(
                            &mut command_encoder,
                            pipelines.commit,
                            groups,
                            "Liquid PBF commit corrections",
                        );
                    }

                    run_stage(
                        &mut command_encoder,
                        pipelines.velocity,
                        groups,
                        "Liquid PBF velocity reconstruction",
                    );
                    run_stage(
                        &mut command_encoder,
                        pipelines.finalize,
                        groups,
                        "Liquid PBF particle finalization",
                    );
                }

                if let Some(voxel_group) = voxel_group {
                    if clear_voxel_outputs {
                        let clear_pipeline = pipeline_cache
                            .get_compute_pipeline(pipelines.clear_voxels)
                            .expect("voxel clear pipeline readiness was checked");
                        let mut pass = command_encoder.begin_compute_pass(&ComputePassDescriptor {
                            label: Some("Liquid voxel accumulation clear"),
                            ..default()
                        });
                        pass.set_bind_group(0, voxel_group, &[]);
                        pass.set_pipeline(clear_pipeline);
                        pass.dispatch_workgroups(
                            voxel_count.saturating_mul(3).div_ceil(WORKGROUP_SIZE),
                            1,
                            1,
                        );
                        clear_voxel_outputs = false;
                    }

                    let accumulate_pipeline = pipeline_cache
                        .get_compute_pipeline(pipelines.accumulate)
                        .expect("voxel accumulation pipeline readiness was checked");
                    let mut pass = command_encoder.begin_compute_pass(&ComputePassDescriptor {
                        label: Some("Liquid voxel particle accumulation"),
                        ..default()
                    });
                    pass.set_bind_group(0, voxel_group, &[]);
                    pass.set_pipeline(accumulate_pipeline);
                    pass.dispatch_workgroups(groups, 1, 1);
                    drop(pass);

                    let pack_pipeline = pipeline_cache
                        .get_compute_pipeline(pipelines.pack)
                        .expect("voxel pack pipeline readiness was checked");
                    let mut pass = command_encoder.begin_compute_pass(&ComputePassDescriptor {
                        label: Some("Liquid voxel occupancy and velocity packing"),
                        ..default()
                    });
                    pass.set_bind_group(0, voxel_group, &[]);
                    pass.set_pipeline(pack_pipeline);
                    pass.dispatch_workgroups(voxel_workgroups, 1, 1);
                }

                let anisotropy_pipeline = pipeline_cache
                    .get_compute_pipeline(pipelines.anisotropy)
                    .expect("anisotropy pipeline readiness was checked");
                let mut pass = command_encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("Liquid anisotropy and surface descriptors"),
                    ..default()
                });
                pass.set_bind_group(
                    0,
                    anisotropy_bind_group.expect("anisotropy bind group readiness was checked"),
                    &[],
                );
                pass.set_pipeline(anisotropy_pipeline);
                pass.dispatch_workgroups(groups, 1, 1);
            }

            if state.voxel_outputs_need_clear && !clear_voxel_outputs {
                state.voxel_outputs_need_clear = false;
            }
            if spawn_dispatch_recorded {
                state.spawn_count = 0;
                state.spawn_submission_sequence =
                    state.spawn_submission_sequence.wrapping_add(1).max(1);
                let submission_sequence = state.spawn_submission_sequence;
                for pending in std::mem::take(&mut state.pending_spawn_receipts) {
                    state
                        .submitted_spawn_receipts
                        .push(PbfGpuSpawnUploadReceipt {
                            batch_id: pending.batch_id,
                            queue_generation: pending.queue_generation,
                            first_particle: pending.first_particle,
                            particle_count: pending.particle_count,
                            gpu_first_particle: pending.gpu_first_particle,
                            submission_sequence,
                        });
                }
            }
            render_queue.submit([command_encoder.finish()]);
            state.last_fixed_tick = clock.fixed_tick;
            true
        },
    );
    if submitted != Some(true) {
        // Pause the solver clock while the active owner generation cannot be proven.
        // No spawn receipt is emitted and queued source batches remain unconsumed.
        state.last_fixed_tick = clock.fixed_tick;
    }
}

/// Runs after Bevy's RenderGraphSystems::Submit. Queue callbacks therefore acknowledge
/// completion of the command buffers containing pbf_spawn, not just command recording.
fn acknowledge_completed_gpu_spawn_batches(
    queue: Res<RenderQueue>,
    spawn_queue: Res<PbfParticleSpawnQueue>,
    mut state: ResMut<PbfGpuState>,
) {
    let receipts = std::mem::take(&mut state.submitted_spawn_receipts);
    enqueue_gpu_spawn_completion_receipts(
        &queue,
        Arc::clone(&spawn_queue.gpu_spawn_upload_receipts),
        receipts,
    );
}
#[cfg(test)]
mod spawn_queue_tests {
    use super::*;

    fn seed(x: f32) -> PbfParticleSeed {
        PbfParticleSeed::new(Vec3::new(x, 1.0, 2.0), Vec3::ZERO, PbfPhase::Water)
    }

    fn batch_id(
        world_id: &str,
        generation_revision: u64,
        source_invocation_id: u64,
        source_block_min_world: [i64; 3],
    ) -> PbfParticleBatchId {
        PbfParticleBatchId::new(
            world_id,
            generation_revision,
            source_invocation_id,
            source_block_min_world,
        )
    }

    #[test]
    fn gpu_spawn_receipt_drain_discards_receipts_from_retired_generations() {
        let mut queue = PbfParticleSpawnQueue::default();
        let stale = PbfGpuSpawnUploadReceipt {
            batch_id: batch_id("world-a", 7, 99, [10, 5, -3]),
            queue_generation: queue.generation(),
            first_particle: 0,
            particle_count: 4,
            gpu_first_particle: 12,
            submission_sequence: 1,
        };
        queue.gpu_spawn_upload_receipts.lock().unwrap().push(stale);

        queue.clear();
        assert_eq!(queue.generation(), 1);
        let current = PbfGpuSpawnUploadReceipt {
            batch_id: batch_id("world-a", 7, 100, [11, 5, -3]),
            queue_generation: queue.generation(),
            first_particle: 4,
            particle_count: 4,
            gpu_first_particle: 16,
            submission_sequence: 2,
        };
        queue
            .gpu_spawn_upload_receipts
            .lock()
            .unwrap()
            .push(current.clone());

        assert_eq!(queue.drain_gpu_spawn_upload_receipts(), vec![current]);
        assert!(queue.drain_gpu_spawn_upload_receipts().is_empty());
    }

    #[test]
    fn source_batch_retry_returns_the_original_range_without_duplicate_seeds() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("world-a", 7, 99, [10, 5, -3]);
        let seeds = [seed(1.0), seed(2.0), seed(3.0)];

        let first = queue
            .admit_batch(id.clone(), &seeds)
            .expect("first admission");
        let retry = queue.admit_batch(id, &seeds).expect("idempotent retry");

        assert_eq!(first.disposition, PbfQueuedBatchDisposition::Enqueued);
        assert_eq!(
            retry.disposition,
            PbfQueuedBatchDisposition::AlreadyEnqueued
        );
        assert_eq!(first.queue_generation, retry.queue_generation);
        assert_eq!(first.first_particle, retry.first_particle);
        assert_eq!(first.particle_count, retry.particle_count);
        assert_eq!(queue.len(), seeds.len());
        assert_eq!(queue.particles, seeds);
    }

    #[test]
    fn source_batch_id_cannot_be_reused_for_different_seed_contents() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("world-a", 7, 99, [10, 5, -3]);
        let original = [seed(1.0), seed(2.0)];
        queue
            .admit_batch(id.clone(), &original)
            .expect("first admission");

        assert_eq!(
            queue.admit_batch(id, &[seed(1.0), seed(9.0)]),
            Err(PbfSpawnError::BatchIdentityConflict)
        );
        assert_eq!(queue.len(), original.len());
        assert_eq!(queue.particles, original);
    }

    #[test]
    fn source_batch_identity_scopes_world_recipe_invocation_and_xyz_cell() {
        let mut queue = PbfParticleSpawnQueue::default();
        let base = batch_id("world-a", 7, 99, [10, 5, -3]);
        let distinct = [
            batch_id("world-b", 7, 99, [10, 5, -3]),
            batch_id("world-a", 8, 99, [10, 5, -3]),
            batch_id("world-a", 7, 100, [10, 5, -3]),
            batch_id("world-a", 7, 99, [11, 5, -3]),
            batch_id("world-a", 7, 99, [10, 6, -3]),
            batch_id("world-a", 7, 99, [10, 5, -2]),
        ];

        queue.admit_batch(base, &[seed(1.0)]).unwrap();
        for (index, id) in distinct.into_iter().enumerate() {
            let receipt = queue
                .admit_batch(id, &[seed(index as f32 + 2.0)])
                .expect("each identity component scopes a distinct source batch");
            assert_eq!(receipt.disposition, PbfQueuedBatchDisposition::Enqueued);
        }

        assert_eq!(queue.len(), 7);
        assert_eq!(queue.admitted_batches.len(), 7);
    }

    #[test]
    fn source_batch_retry_compares_exact_float_bits() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("world-a", 7, 99, [10, 5, -3]);
        queue.admit_batch(id.clone(), &[seed(0.0)]).unwrap();
        let negative_zero =
            PbfParticleSeed::new(Vec3::new(-0.0, 1.0, 2.0), Vec3::ZERO, PbfPhase::Water);

        assert_eq!(
            queue.admit_batch(id, &[negative_zero]),
            Err(PbfSpawnError::BatchIdentityConflict)
        );
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn rejected_source_batch_does_not_reserve_its_identity() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("world-a", 7, 99, [10, 5, -3]);
        let invalid =
            PbfParticleSeed::new(Vec3::ZERO, Vec3::new(f32::NAN, 0.0, 0.0), PbfPhase::Water);

        assert_eq!(
            queue.admit_batch(id.clone(), &[seed(1.0), invalid]),
            Err(PbfSpawnError::NonFiniteParticle)
        );
        let receipt = queue
            .admit_batch(id, &[seed(1.0)])
            .expect("corrected retry should be admitted");
        assert_eq!(receipt.disposition, PbfQueuedBatchDisposition::Enqueued);
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn clearing_the_queue_retires_batch_ids_with_the_old_generation() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("world-a", 7, 99, [10, 5, -3]);
        let first = queue.admit_batch(id.clone(), &[seed(1.0)]).unwrap();
        assert_eq!(first.queue_generation, 0);

        queue.clear();

        let reloaded = queue.admit_batch(id, &[seed(1.0)]).unwrap();
        assert_eq!(reloaded.disposition, PbfQueuedBatchDisposition::Enqueued);
        assert_eq!(reloaded.queue_generation, 1);
        assert_eq!(reloaded.first_particle, 0);
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn capacity_rejected_source_batch_does_not_reserve_its_identity() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("world-a", 7, 99, [10, 5, -3]);
        queue
            .particles
            .resize(REFERENCE_PARTICLE_CAPACITY - 1, seed(0.0));

        assert_eq!(
            queue.admit_batch(id.clone(), &[seed(1.0), seed(2.0)]),
            Err(PbfSpawnError::ParticleCapacityExceeded {
                capacity: REFERENCE_PARTICLE_CAPACITY
            })
        );
        assert!(queue.admitted_batches.is_empty());

        queue.particles.pop();
        let receipt = queue
            .admit_batch(id, &[seed(1.0), seed(2.0)])
            .expect("the corrected retry should now fit");
        assert_eq!(receipt.disposition, PbfQueuedBatchDisposition::Enqueued);
        assert_eq!(receipt.particle_count, 2);
        assert_eq!(queue.len(), REFERENCE_PARTICLE_CAPACITY);
    }

    #[test]
    fn source_batch_requires_a_non_empty_world_identity() {
        let mut queue = PbfParticleSpawnQueue::default();
        let id = batch_id("", 7, 99, [10, 5, -3]);

        assert_eq!(
            queue.admit_batch(id, &[seed(1.0)]),
            Err(PbfSpawnError::EmptyBatchWorldId)
        );
        assert!(queue.is_empty());
        assert!(queue.admitted_batches.is_empty());
    }

    #[test]
    fn reference_seed_position_uses_the_original_active_marker() {
        let position = Vec3::new(1.25, -2.5, 3.75);
        assert_eq!(
            reference_spawn_position(position),
            Vec4::new(1.25, -2.5, 3.75, 0.5),
        );
    }

    #[test]
    fn queue_appends_without_mutating_prior_seed_order() {
        let mut queue = PbfParticleSpawnQueue::default();
        queue.push(seed(1.0)).expect("first seed");
        queue.push(seed(2.0)).expect("second seed");

        assert_eq!(queue.len(), 2);
        assert_eq!(queue.particles[0].position.x, 1.0);
        assert_eq!(queue.particles[1].position.x, 2.0);
    }

    #[test]
    fn queue_rejects_non_finite_particles() {
        let mut queue = PbfParticleSpawnQueue::default();
        let invalid = PbfParticleSeed::new(Vec3::splat(f32::NAN), Vec3::ZERO, PbfPhase::Water);

        assert_eq!(queue.push(invalid), Err(PbfSpawnError::NonFiniteParticle));
        assert!(queue.is_empty());
    }

    #[test]
    fn queue_rejects_seeds_beyond_reference_particle_capacity() {
        let mut queue = PbfParticleSpawnQueue::default();
        queue
            .particles
            .resize(REFERENCE_PARTICLE_CAPACITY, seed(0.0));

        assert_eq!(
            queue.push(seed(1.0)),
            Err(PbfSpawnError::ParticleCapacityExceeded {
                capacity: REFERENCE_PARTICLE_CAPACITY
            })
        );
        assert_eq!(queue.len(), REFERENCE_PARTICLE_CAPACITY);
    }

    #[test]
    fn spawn_capacity_accepts_the_remaining_prefix_without_overflow() {
        assert_eq!(accepted_spawn_count(0, 12), 12);
        assert_eq!(accepted_spawn_count(REFERENCE_PARTICLE_CAPACITY - 2, 5), 2);
        assert_eq!(accepted_spawn_count(REFERENCE_PARTICLE_CAPACITY, 1), 0);
        assert_eq!(accepted_spawn_count(REFERENCE_PARTICLE_CAPACITY + 1, 1), 0);
    }

    #[test]
    fn batch_admission_appends_all_seeds_in_stable_order() {
        let mut queue = PbfParticleSpawnQueue::default();
        let batch = [seed(1.0), seed(2.0), seed(3.0)];

        queue.push_batch(&batch).expect("complete batch");

        assert_eq!(queue.len(), batch.len());
        assert_eq!(
            queue.particles, batch,
            "batch order and contents must be preserved"
        );
    }

    #[test]
    fn invalid_batch_is_rejected_without_appending_a_valid_prefix() {
        let mut queue = PbfParticleSpawnQueue::default();
        queue.push(seed(-1.0)).expect("existing seed");
        let invalid = PbfParticleSeed::new(
            Vec3::new(2.0, 1.0, 2.0),
            Vec3::new(f32::INFINITY, 0.0, 0.0),
            PbfPhase::Water,
        );

        assert_eq!(
            queue.push_batch(&[seed(1.0), invalid]),
            Err(PbfSpawnError::NonFiniteParticle)
        );
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.particles[0].position.x, -1.0);
    }

    #[test]
    fn capacity_rejection_leaves_the_entire_batch_unappended() {
        let mut queue = PbfParticleSpawnQueue::default();
        queue
            .particles
            .resize(REFERENCE_PARTICLE_CAPACITY - 1, seed(0.0));

        assert_eq!(
            queue.push_batch(&[seed(1.0), seed(2.0)]),
            Err(PbfSpawnError::ParticleCapacityExceeded {
                capacity: REFERENCE_PARTICLE_CAPACITY
            })
        );
        assert_eq!(queue.len(), REFERENCE_PARTICLE_CAPACITY - 1);
        assert_eq!(
            queue
                .particles
                .last()
                .expect("pre-existing queue tail")
                .position
                .x,
            0.0
        );
    }

    #[test]
    fn empty_batch_is_a_no_op() {
        let mut queue = PbfParticleSpawnQueue::default();
        queue.push_batch(&[]).expect("empty batch");

        assert!(queue.is_empty());
        assert_eq!(queue.generation, 0);
    }

    #[test]
    fn clear_starts_a_new_generation() {
        let mut queue = PbfParticleSpawnQueue::default();
        queue.push(seed(1.0)).expect("seed");
        queue.clear();

        assert!(queue.is_empty());
        assert_eq!(queue.generation, 1);
    }
}

#[cfg(test)]
mod shader_tests {
    use naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };

    #[test]
    fn voxel_pack_shader_parses_and_validates() {
        let source = include_str!("../../assets/shaders/liquid_voxel_pack.wgsl");
        let module = wgsl::parse_str(source).expect("voxel packing WGSL must parse");
        let _info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("voxel packing WGSL must pass Naga validation");

        let bindings = module
            .global_variables
            .iter()
            .filter_map(|(_, global)| global.binding.as_ref().map(|binding| binding.binding))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            bindings,
            (0_u32..6).collect(),
            "voxel pack shader must match six sequential SoA bindings"
        );

        let entry_points = module
            .entry_points
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        for expected in ["liquid_clear", "liquid_accumulate", "liquid_pack"] {
            assert!(
                entry_points.contains(expected),
                "missing voxel pack WGSL entry point: {expected}"
            );
        }
        assert!(
            module
                .entry_points
                .iter()
                .all(|entry| entry.stage == naga::ShaderStage::Compute)
        );
    }

    #[test]
    fn anisotropy_shader_parses_validates_and_uses_reference_bindings() {
        let source = include_str!("../../assets/shaders/liquid_anisotropy.wgsl");
        let module = wgsl::parse_str(source).expect("translated anisotropy WGSL must parse");
        let _info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("translated anisotropy WGSL must pass Naga validation");

        let bindings = module
            .global_variables
            .iter()
            .filter_map(|(_, global)| global.binding.as_ref().map(|binding| binding.binding))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            bindings,
            [0_u32, 1, 2, 8, 13, 17, 18].into_iter().collect(),
            "anisotropy shader must preserve the original sparse GLSL binding indices"
        );

        assert_eq!(module.entry_points.len(), 1);
        assert_eq!(module.entry_points[0].name, "liquid_anisotropy");
        assert_eq!(
            module.entry_points[0].workgroup_size,
            [128, 1, 1],
            "reference anisotropy workgroup size must be preserved"
        );
    }
    #[test]
    fn pbf_compute_shader_parses_and_validates() {
        let source = include_str!("../../assets/shaders/liquid_pbf.wgsl");
        let module = wgsl::parse_str(source).expect("PBF WGSL must parse");
        let _info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("PBF WGSL must pass Naga validation");

        let bindings = module
            .global_variables
            .iter()
            .filter_map(|(_, global)| global.binding.as_ref().map(|binding| binding.binding))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            bindings,
            (0_u32..13).collect(),
            "WGSL resources must match the thirteen-entry Rust SoA bind-group layout"
        );

        let entry_points = module
            .entry_points
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        for expected in [
            "pbf_spawn",
            "pbf_predict",
            "pbf_clear_hash",
            "pbf_insert",
            "pbf_gather",
            "pbf_lambda",
            "pbf_delta",
            "pbf_commit",
            "pbf_velocity",
            "pbf_finalize",
        ] {
            assert!(
                entry_points.contains(expected),
                "missing WGSL entry point: {expected}"
            );
        }
        assert!(
            module
                .entry_points
                .iter()
                .all(|entry| entry.stage == naga::ShaderStage::Compute)
        );
    }

    #[test]
    fn source_predict_control_gate_parses_and_validates_its_exact_sparse_contract() {
        let source = include_str!("../../assets/shaders/liquid_predict_gate.wgsl");
        let module = wgsl::parse_str(source).expect("source predict gate WGSL must parse");
        let _info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("source predict gate WGSL must pass Naga validation");

        let bindings = module
            .global_variables
            .iter()
            .filter_map(|(_, global)| global.binding.as_ref().map(|binding| binding.binding))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            bindings,
            (0_u32..4).collect(),
            "bounded source predict gate must use only Sim, pos, vel, pred"
        );
        assert_eq!(module.entry_points.len(), 1);
        assert_eq!(module.entry_points[0].name, "sim_predict_control_gate");
        assert_eq!(module.entry_points[0].workgroup_size, [128, 1, 1]);
        assert_eq!(module.entry_points[0].stage, naga::ShaderStage::Compute);
    }

    #[test]
    fn source_predict_lava_helper_slices_parse_and_validate_sparse_contract() {
        let source = include_str!("../../assets/shaders/liquid_source_predict.wgsl");
        let module = wgsl::parse_str(source).expect("source predict helper WGSL must parse");
        let _info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("source predict helper WGSL must pass Naga validation");

        let bindings = module
            .global_variables
            .iter()
            .filter_map(|(_, global)| global.binding.as_ref().map(|binding| binding.binding))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            bindings,
            [0_u32, 1, 2, 3, 8, 12].into_iter().collect(),
            "source predict helpers must retain original sparse resource IDs"
        );

        let entry_points = module
            .entry_points
            .iter()
            .map(|entry| (entry.name.as_str(), entry.workgroup_size))
            .collect::<std::collections::BTreeMap<_, _>>();
        for entry in [
            "source_predict_lava_codec_probe",
            "source_predict_wake_probe",
            "source_predict_lava_heat_block_wake_probe",
            "source_predict_lava_dormant_probe",
        ] {
            assert_eq!(
                entry_points.get(entry),
                Some(&[128, 1, 1]),
                "source predict probe {entry} must retain the source workgroup"
            );
        }
    }
}
#[cfg(test)]
mod gpu_runtime_smoke_tests {
    use super::*;

    // Exercise source PBF pipeline compilation on DX12 as well as the default Vulkan path.
    // LIQUID_TEST_BACKEND=dx12 isolates FXC/D3D12 shader portability regressions.
    pub(super) fn smoke_instance() -> wgpu::Instance {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // Keep Vulkan as the deterministic default, but allow backend-isolated
        // compiler regression runs (e.g. LIQUID_TEST_BACKEND=dx12).
        descriptor.backends = match std::env::var("LIQUID_TEST_BACKEND").as_deref() {
            Ok("dx12") => wgpu::Backends::DX12,
            _ => wgpu::Backends::VULKAN,
        };
        wgpu::Instance::new(descriptor)
    }
    use bevy::render::render_resource::encase::UniformBuffer as EncasedUniformBuffer;
    use std::{
        future::Future,
        num::NonZeroU64,
        sync::{Arc, mpsc},
        task::{Context, Poll, Wake, Waker},
        thread,
        time::Duration,
    };
    use wgpu::util::DeviceExt;

    struct ThreadWake(thread::Thread);

    impl Wake for ThreadWake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    pub(super) fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);

        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                Poll::Pending => thread::park_timeout(Duration::from_millis(25)),
            }
        }
    }

    fn append_f32(bytes: &mut Vec<u8>, value: f32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn append_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn append_vec4(bytes: &mut Vec<u8>, value: [f32; 4]) {
        for component in value {
            append_f32(bytes, component);
        }
    }

    fn append_uvec4(bytes: &mut Vec<u8>, value: [u32; 4]) {
        for component in value {
            append_u32(bytes, component);
        }
    }

    fn create_storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        })
    }

    fn storage_layout_entry(
        binding: u32,
        read_only: bool,
        min_binding_size: u64,
    ) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(min_binding_size),
            },
            count: None,
        }
    }

    fn make_vec4_record(value: [f32; 4]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(16);
        append_vec4(&mut bytes, value);
        bytes
    }

    fn make_f32_record(value: f32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4);
        append_f32(&mut bytes, value);
        bytes
    }

    fn make_u32_record(value: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4);
        append_u32(&mut bytes, value);
        bytes
    }
    fn make_params() -> Vec<u8> {
        let kernel = PbfKernelParameters::from_reference();
        let mut bytes = Vec::with_capacity(128);
        append_uvec4(
            &mut bytes,
            [
                1,
                HASH_MASK,
                REFERENCE_BUCKET_CAPACITY as u32,
                REFERENCE_MAX_NEIGHBORS as u32,
            ],
        );
        append_vec4(
            &mut bytes,
            [
                1.0 / 120.0,
                kernel.smoothing_radius_m,
                kernel.rest_density,
                kernel.relaxation,
            ],
        );
        append_vec4(
            &mut bytes,
            [
                kernel.poly6_coefficient,
                kernel.spiky_coefficient,
                kernel.artificial_pressure,
                kernel.artificial_pressure_reference_inverse,
            ],
        );
        append_vec4(
            &mut bytes,
            [
                kernel.max_position_correction_m,
                0.0,
                super::super::REFERENCE_COLLISION_RADIUS_M,
                super::super::REFERENCE_COLLISION_EPSILON_M,
            ],
        );
        append_vec4(&mut bytes, [0.0, -9.81, 0.0, 0.0]);
        append_uvec4(&mut bytes, [0, 0, 0, 0]);
        append_uvec4(&mut bytes, [0, 0, 0, 0]);
        append_uvec4(&mut bytes, [1, 1, 1, 1]);
        assert_eq!(bytes.len(), 128);
        bytes
    }

    fn make_anisotropy_params() -> Vec<u8> {
        let mut collision = PbfCollisionWorld::default();
        collision
            .replace_region(IVec3::ZERO, UVec3::ONE, vec![0])
            .expect("valid one-cell anisotropy collision region");
        let params =
            ReferenceSimParams::from_current_runtime(1, 0, PbfGpuSettings::default(), &collision);

        // Exercise the same encase writer used by Bevy's typed UniformBuffer,
        // not a manually assembled byte fixture.
        let mut buffer = EncasedUniformBuffer::new(Vec::<u8>::new());
        buffer
            .write(&params)
            .expect("source-compatible Sim uniform must serialize");
        let bytes = buffer.into_inner();
        assert_eq!(
            bytes.len(),
            super::super::sim_params::REFERENCE_SIM_PARAMS_BYTES as usize
        );
        bytes
    }
    #[test]
    fn pbf_spawn_initializes_authoritative_soa_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("GPU smoke skipped: no wgpu adapter available: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let limits = adapter.limits();
        assert!(
            limits.max_storage_buffers_per_shader_stage >= 7,
            "adapter {:?} cannot bind the seven SoA storage resources used by pbf_spawn",
            adapter_info
        );
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 liquid authoritative SoA spawn smoke"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request wgpu device for authoritative SoA spawn smoke");

        let mut params_bytes = make_params();
        params_bytes[84..88].copy_from_slice(&1_u32.to_le_bytes());
        params_bytes[88..92].copy_from_slice(&0_u32.to_le_bytes());
        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("liquid SoA spawn params"),
            contents: &params_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let spawn_bytes = {
            let mut bytes = Vec::with_capacity(32);
            append_vec4(&mut bytes, [1.25, 2.5, 3.75, 0.5]);
            append_vec4(&mut bytes, [0.125, -0.25, 0.375, -0.01]);
            bytes
        };
        let spawn_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("liquid SoA spawn seed"),
            contents: &spawn_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let make_output = |label: &'static str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let positions = make_output("authoritative positions", 16);
        let velocities = make_output("authoritative velocities", 16);
        let predicted = make_output("authoritative predicted positions", 16);
        let corrected = make_output("authoritative corrected positions", 16);
        let lambdas = make_output("authoritative lambdas", 4);
        let neighbor_counts = make_output("authoritative neighbor counts", 4);

        let layout_entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(128),
                },
                count: None,
            },
            storage_layout_entry(1, false, 16),
            storage_layout_entry(2, false, 16),
            storage_layout_entry(3, false, 16),
            storage_layout_entry(4, false, 16),
            storage_layout_entry(5, false, 4),
            storage_layout_entry(11, true, 32),
            storage_layout_entry(12, false, 4),
        ];
        let error_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("liquid authoritative SoA spawn layout"),
            entries: &layout_entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("liquid authoritative SoA spawn pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("liquid authoritative SoA PBF WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_pbf.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("liquid_pbf_spawn_soa"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("pbf_spawn"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("liquid authoritative SoA spawn group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: corrected.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: lambdas.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: spawn_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: neighbor_counts.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(error_scope.pop()) {
            panic!("wgpu rejected authoritative SoA spawn pipeline/resources: {error}");
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("liquid authoritative SoA spawn readback"),
            size: 72,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("liquid authoritative SoA spawn commands"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("liquid authoritative SoA spawn dispatch"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&positions, 0, &readback, 0, 16);
        encoder.copy_buffer_to_buffer(&velocities, 0, &readback, 16, 16);
        encoder.copy_buffer_to_buffer(&predicted, 0, &readback, 32, 16);
        encoder.copy_buffer_to_buffer(&corrected, 0, &readback, 48, 16);
        encoder.copy_buffer_to_buffer(&lambdas, 0, &readback, 64, 4);
        encoder.copy_buffer_to_buffer(&neighbor_counts, 0, &readback, 68, 4);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for authoritative SoA spawn");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("SoA spawn readback callback")
            .expect("map SoA spawn readback");
        let mapped = slice.get_mapped_range().expect("mapped SoA spawn range");
        let f32_at =
            |offset: usize| f32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        let u32_at =
            |offset: usize| u32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        let position = [f32_at(0), f32_at(4), f32_at(8), f32_at(12)];
        let velocity = [f32_at(16), f32_at(20), f32_at(24), f32_at(28)];
        let predicted_position = [f32_at(32), f32_at(36), f32_at(40), f32_at(44)];
        let corrected_position = [f32_at(48), f32_at(52), f32_at(56), f32_at(60)];
        let lambda = f32_at(64);
        let neighbor_count = u32_at(68);
        drop(mapped);
        readback.unmap();

        eprintln!(
            "Liquid SoA spawn adapter: {} ({:?}); pos={position:?}, vel={velocity:?}, pred={predicted_position:?}, pred2={corrected_position:?}, lambda={lambda}, nbrCount={neighbor_count}",
            adapter_info.name, adapter_info.backend
        );
        assert_eq!(position, [1.25, 2.5, 3.75, 0.5]);
        assert_eq!(velocity, [0.125, -0.25, 0.375, -0.01]);
        assert_eq!(predicted_position, position);
        assert_eq!(corrected_position, position);
        assert_eq!(lambda, 0.0);
        assert_eq!(neighbor_count, 0);
    }
    #[test]
    fn pbf_spawn_initializes_idempotent_waterfall_batches_on_adapter() {
        use super::super::waterfall_seed::waterfall_source_block_seeds;

        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Waterfall spawn GPU smoke skipped: no Vulkan adapter: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let limits = adapter.limits();
        assert!(limits.max_storage_buffers_per_shader_stage >= 7);
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 waterfall idempotent GPU spawn upload"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request wgpu device for waterfall spawn upload");

        // Build one isolated source block and the maximum rotated nine-block
        // feature patch, each admitted as a separately identified source batch.
        let solver_anchor = [-1, 0, 1];
        let mut source_blocks = vec![([5_i64, 1, 1], 41_u64)];
        for side in -1_i64..=1 {
            for front in 1_i64..=3 {
                source_blocks.push(([-side, 1, front], 99_u64));
            }
        }
        let mut spawn_queue = PbfParticleSpawnQueue::default();
        for (source_block, invocation_id) in source_blocks {
            let seeds = waterfall_source_block_seeds(source_block, solver_anchor)
                .expect("source block maps to a full 16-cubed lattice");
            let id =
                PbfParticleBatchId::new("waterfall-gpu-fixture", 7, invocation_id, source_block);
            let original = spawn_queue
                .admit_batch(id.clone(), &seeds)
                .expect("source block batch is admitted atomically");
            assert_eq!(original.disposition, PbfQueuedBatchDisposition::Enqueued);
            assert_eq!(
                original.first_particle + original.particle_count,
                spawn_queue.len()
            );

            let retry = spawn_queue
                .admit_batch(id, &seeds)
                .expect("identical source block retry returns its original receipt");
            assert_eq!(
                retry.disposition,
                PbfQueuedBatchDisposition::AlreadyEnqueued
            );
            assert_eq!(retry.first_particle, original.first_particle);
            assert_eq!(retry.particle_count, original.particle_count);
            assert_eq!(retry.queue_generation, original.queue_generation);
        }

        const APPEND_OFFSET: usize = 7;
        let spawn_count = spawn_queue.len();
        let total_count = APPEND_OFFSET + spawn_count;
        assert_eq!(spawn_count, 40_960);
        assert_eq!(
            spawn_queue.len(),
            spawn_count,
            "retry must not duplicate volume"
        );
        let prefix_position = [91.0, 92.0, 93.0, 0.75];
        let prefix_velocity = [81.0, 82.0, 83.0, 84.0];
        let mut position_bytes = Vec::with_capacity(total_count * 16);
        let mut velocity_bytes = Vec::with_capacity(total_count * 16);
        let mut predicted_bytes = Vec::with_capacity(total_count * 16);
        let mut corrected_bytes = Vec::with_capacity(total_count * 16);
        let mut lambda_bytes = Vec::with_capacity(total_count * 4);
        let mut neighbor_count_bytes = Vec::with_capacity(total_count * 4);
        for _ in 0..APPEND_OFFSET {
            append_vec4(&mut position_bytes, prefix_position);
            append_vec4(&mut velocity_bytes, prefix_velocity);
            append_vec4(&mut predicted_bytes, prefix_position);
            append_vec4(&mut corrected_bytes, prefix_position);
            append_f32(&mut lambda_bytes, 1234.0);
            append_u32(&mut neighbor_count_bytes, 99);
        }
        let mut spawn_bytes = Vec::with_capacity(spawn_count * 32);
        for seed in &spawn_queue.particles {
            append_vec4(
                &mut spawn_bytes,
                [
                    seed.position.x,
                    seed.position.y,
                    seed.position.z,
                    REFERENCE_INITIAL_POSITION_W,
                ],
            );
            append_vec4(
                &mut spawn_bytes,
                [
                    seed.velocity.x,
                    seed.velocity.y,
                    seed.velocity.z,
                    seed.phase_mark(),
                ],
            );
            append_vec4(&mut position_bytes, [0.0; 4]);
            append_vec4(&mut velocity_bytes, [0.0; 4]);
            append_vec4(&mut predicted_bytes, [0.0; 4]);
            append_vec4(&mut corrected_bytes, [0.0; 4]);
            append_f32(&mut lambda_bytes, -1.0);
            append_u32(&mut neighbor_count_bytes, u32::MAX);
        }

        let mut params_bytes = make_params();
        params_bytes[0..4].copy_from_slice(&(total_count as u32).to_le_bytes());
        params_bytes[84..88].copy_from_slice(&(spawn_count as u32).to_le_bytes());
        params_bytes[88..92].copy_from_slice(&(APPEND_OFFSET as u32).to_le_bytes());
        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("waterfall GPU spawn params"),
            contents: &params_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let spawn_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("waterfall admitted source spawn staging"),
            contents: &spawn_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let output_buffer = |label: &'static str, bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            })
        };
        let positions = output_buffer("waterfall spawned positions", &position_bytes);
        let velocities = output_buffer("waterfall spawned velocities", &velocity_bytes);
        let predicted = output_buffer("waterfall spawned predicted positions", &predicted_bytes);
        let corrected = output_buffer("waterfall spawned corrected positions", &corrected_bytes);
        let lambdas = output_buffer("waterfall spawned lambdas", &lambda_bytes);
        let neighbor_counts =
            output_buffer("waterfall spawned neighbor counts", &neighbor_count_bytes);

        let layout_entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(128),
                },
                count: None,
            },
            storage_layout_entry(1, false, 16),
            storage_layout_entry(2, false, 16),
            storage_layout_entry(3, false, 16),
            storage_layout_entry(4, false, 16),
            storage_layout_entry(5, false, 4),
            storage_layout_entry(11, true, 32),
            storage_layout_entry(12, false, 4),
        ];
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("waterfall admitted spawn layout"),
            entries: &layout_entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("waterfall admitted spawn pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("waterfall admitted spawn WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_pbf.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("waterfall pbf_spawn"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("pbf_spawn"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("waterfall admitted spawn bind group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: corrected.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: lambdas.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: spawn_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: neighbor_counts.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(validation_scope.pop()) {
            panic!("wgpu rejected waterfall admitted spawn resources: {error}");
        }

        let positions_bytes = total_count * 16;
        let scalar_bytes = total_count * 4;
        let velocities_offset = positions_bytes;
        let predicted_offset = positions_bytes * 2;
        let corrected_offset = positions_bytes * 3;
        let lambdas_offset = positions_bytes * 4;
        let neighbor_counts_offset = lambdas_offset + scalar_bytes;
        let readback_size = neighbor_counts_offset + scalar_bytes;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall admitted spawn readback"),
            size: readback_size as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("waterfall admitted spawn command encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("waterfall admitted pbf_spawn dispatch"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups((spawn_count as u32).div_ceil(WORKGROUP_SIZE), 1, 1);
        }
        for (source, source_offset, destination_offset, size) in [
            (&positions, 0_u64, 0_u64, positions_bytes as u64),
            (
                &velocities,
                0_u64,
                velocities_offset as u64,
                positions_bytes as u64,
            ),
            (
                &predicted,
                0_u64,
                predicted_offset as u64,
                positions_bytes as u64,
            ),
            (
                &corrected,
                0_u64,
                corrected_offset as u64,
                positions_bytes as u64,
            ),
            (&lambdas, 0_u64, lambdas_offset as u64, scalar_bytes as u64),
            (
                &neighbor_counts,
                0_u64,
                neighbor_counts_offset as u64,
                scalar_bytes as u64,
            ),
        ] {
            encoder.copy_buffer_to_buffer(
                source,
                source_offset,
                &readback,
                destination_offset,
                size,
            );
        }
        let submission = queue.submit([encoder.finish()]);
        let expected_upload_receipts = spawn_queue
            .admitted_batches
            .iter()
            .map(
                |(batch_id, &(first_particle, particle_count))| PbfGpuSpawnUploadReceipt {
                    batch_id: batch_id.clone(),
                    queue_generation: spawn_queue.generation,
                    first_particle,
                    particle_count,
                    gpu_first_particle: APPEND_OFFSET as u32 + first_particle as u32,
                    submission_sequence: 1,
                },
            )
            .collect::<Vec<_>>();
        let receipt_queue = RenderQueue::new(queue.clone());
        enqueue_gpu_spawn_completion_receipts(
            &receipt_queue,
            Arc::clone(&spawn_queue.gpu_spawn_upload_receipts),
            expected_upload_receipts.clone(),
        );

        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for waterfall admitted spawn and completion receipt");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("waterfall admitted spawn readback callback")
            .expect("map waterfall admitted spawn readback");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped waterfall spawn state");
        let read_f32 =
            |offset: usize| f32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        let read_u32 =
            |offset: usize| u32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        for index in 0..APPEND_OFFSET {
            let base = index * 16;
            assert_eq!(
                [
                    read_f32(base),
                    read_f32(base + 4),
                    read_f32(base + 8),
                    read_f32(base + 12)
                ],
                prefix_position,
                "spawn must not overwrite prior position slot {index}"
            );
            let velocity_base = velocities_offset + base;
            assert_eq!(
                [
                    read_f32(velocity_base),
                    read_f32(velocity_base + 4),
                    read_f32(velocity_base + 8),
                    read_f32(velocity_base + 12)
                ],
                prefix_velocity,
                "spawn must not overwrite prior velocity slot {index}"
            );
            assert_eq!(read_f32(lambdas_offset + index * 4), 1234.0);
            assert_eq!(read_u32(neighbor_counts_offset + index * 4), 99);
        }

        for (local_index, seed) in spawn_queue.particles.iter().enumerate() {
            let target_index = APPEND_OFFSET + local_index;
            let base = target_index * 16;
            let expected_position = [
                seed.position.x,
                seed.position.y,
                seed.position.z,
                REFERENCE_INITIAL_POSITION_W,
            ];
            let expected_velocity = [
                seed.velocity.x,
                seed.velocity.y,
                seed.velocity.z,
                seed.phase_mark(),
            ];
            let actual_position = [
                read_f32(base),
                read_f32(base + 4),
                read_f32(base + 8),
                read_f32(base + 12),
            ];
            let velocity_base = velocities_offset + base;
            let actual_velocity = [
                read_f32(velocity_base),
                read_f32(velocity_base + 4),
                read_f32(velocity_base + 8),
                read_f32(velocity_base + 12),
            ];
            let predicted_base = predicted_offset + base;
            let corrected_base = corrected_offset + base;
            assert_eq!(
                actual_position, expected_position,
                "spawned position {local_index}"
            );
            assert_eq!(
                actual_velocity, expected_velocity,
                "spawned velocity {local_index}"
            );
            assert_eq!(
                [
                    read_f32(predicted_base),
                    read_f32(predicted_base + 4),
                    read_f32(predicted_base + 8),
                    read_f32(predicted_base + 12)
                ],
                expected_position,
                "spawned predicted position {local_index}"
            );
            assert_eq!(
                [
                    read_f32(corrected_base),
                    read_f32(corrected_base + 4),
                    read_f32(corrected_base + 8),
                    read_f32(corrected_base + 12)
                ],
                expected_position,
                "spawned corrected position {local_index}"
            );
            assert_eq!(read_f32(lambdas_offset + target_index * 4), 0.0);
            assert_eq!(read_u32(neighbor_counts_offset + target_index * 4), 0);
        }
        drop(mapped);
        readback.unmap();

        let completed_receipts = spawn_queue.drain_gpu_spawn_upload_receipts();
        assert_eq!(completed_receipts, expected_upload_receipts);
        assert_eq!(completed_receipts.len(), 10);
        assert!(
            completed_receipts
                .iter()
                .all(|receipt| receipt.queue_generation == spawn_queue.generation)
        );
        assert!(
            completed_receipts
                .iter()
                .all(|receipt| receipt.submission_sequence == 1)
        );
        assert!(
            completed_receipts
                .iter()
                .all(|receipt| receipt.gpu_first_particle as usize
                    == APPEND_OFFSET + receipt.first_particle)
        );
        assert!(
            spawn_queue.drain_gpu_spawn_upload_receipts().is_empty(),
            "GPU completion receipts must be drained exactly once"
        );

        eprintln!(
            "Waterfall admitted pbf_spawn: {} ({:?}); source batches=10, spawn particles={spawn_count}, append offset={APPEND_OFFSET}, retry=deduplicated, SoA verified, completed GPU receipts={}",
            adapter_info.name,
            adapter_info.backend,
            completed_receipts.len()
        );
    }

    #[test]
    fn voxel_accumulate_and_pack_execute_and_clear_atomic_counters_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Voxel pack GPU smoke skipped: no wgpu adapter available: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 liquid voxel SoA smoke"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("request wgpu device for voxel SoA smoke");

        let positions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("liquid voxel SoA position"),
            contents: &make_vec4_record([0.5, 0.5, 0.5, 1.0]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("liquid voxel SoA velocity"),
            contents: &make_vec4_record([2.0, 1.0, -2.0, 0.0]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("liquid voxel SoA params"),
            contents: &make_params(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let fill_buffer = create_storage_buffer(&device, "liquid voxel SoA fill", 2 * 4);
        let flow_buffer = create_storage_buffer(&device, "liquid voxel SoA flow", 3 * 4);
        let packed_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("liquid voxel SoA packed output"),
            size: 3 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let layout_entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(128),
                },
                count: None,
            },
            storage_layout_entry(1, true, 16),
            storage_layout_entry(2, true, 16),
            storage_layout_entry(3, false, 8),
            storage_layout_entry(4, false, 12),
            storage_layout_entry(5, false, 12),
        ];
        let error_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("25124 liquid voxel SoA smoke bindings"),
            entries: &layout_entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("25124 liquid voxel SoA smoke layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("25124 liquid voxel pack WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_voxel_pack.wgsl").into(),
            ),
        });
        let pipelines = ["liquid_clear", "liquid_accumulate", "liquid_pack"]
            .iter()
            .map(|entry_point| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry_point),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect::<Vec<_>>();
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("25124 liquid voxel SoA smoke group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: fill_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: flow_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: packed_buffer.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(error_scope.pop()) {
            panic!("wgpu rejected liquid voxel SoA resources/pipelines: {error}");
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("liquid voxel SoA readback"),
            size: 12,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let dispatch_transaction = |encoder: &mut wgpu::CommandEncoder| {
            for (pipeline, workgroups) in pipelines.iter().zip([1_u32, 1, 1]) {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("25124 liquid voxel SoA accumulation and pack"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(workgroups, 1, 1);
            }
        };
        let read_packed = |submission| {
            let slice = readback.slice(..);
            let (sender, receiver) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .expect("wait for liquid voxel SoA packing");
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("voxel SoA readback callback")
                .expect("map voxel SoA readback");
            let mapped = slice.get_mapped_range().expect("mapped voxel SoA output");
            let words = [
                u32::from_le_bytes(mapped[0..4].try_into().unwrap()),
                u32::from_le_bytes(mapped[4..8].try_into().unwrap()),
                u32::from_le_bytes(mapped[8..12].try_into().unwrap()),
            ];
            drop(mapped);
            readback.unmap();
            words
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("25124 liquid voxel SoA first transaction"),
        });
        dispatch_transaction(&mut encoder);
        encoder.copy_buffer_to_buffer(&packed_buffer, 0, &readback, 0, 12);
        let first = read_packed(queue.submit([encoder.finish()]));

        let packed_velocity =
            (100_u32 & 2047) | ((((-100_i32) as u32) & 2047) << 11) | ((25_u32 & 1023) << 22);
        let expected_fill = 1 + (15 << 13);
        assert_eq!(first, [expected_fill, packed_velocity, 0]);

        queue.write_buffer(&positions, 0, &make_vec4_record([0.5, 0.5, 0.5, 0.0]));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("25124 liquid voxel SoA clear regression"),
        });
        dispatch_transaction(&mut encoder);
        encoder.copy_buffer_to_buffer(&packed_buffer, 0, &readback, 0, 12);
        let second = read_packed(queue.submit([encoder.finish()]));

        eprintln!(
            "Liquid voxel SoA GPU smoke: {} ({:?}, {:?}); first={first:?}, after_clear={second:?}",
            adapter_info.name, adapter_info.device_type, adapter_info.backend
        );
        assert_eq!(second, [0, 0, 0]);
    }
    #[test]
    fn anisotropy_reads_authoritative_soa_state_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Anisotropy GPU smoke skipped: no wgpu adapter available: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 liquid authoritative SoA anisotropy smoke"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("request wgpu device for SoA anisotropy smoke");

        let positions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("anisotropy authoritative position"),
            contents: &make_vec4_record([0.5, 0.5, 0.5, 1.0]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("anisotropy authoritative velocity"),
            contents: &make_vec4_record([2.0, 1.0, -2.0, 0.0]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let anisotropy_params_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("reference 160-byte anisotropy params"),
                contents: &make_anisotropy_params(),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let voxel_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("anisotropy empty collision voxel"),
            contents: &0_u32.to_le_bytes(),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let neighbor_indices_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("anisotropy empty neighbor list"),
                contents: &[0_u8; 48 * 4],
                usage: wgpu::BufferUsages::STORAGE,
            });
        let neighbor_counts_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("anisotropy neighbor count"),
            contents: &make_u32_record(0),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let anisotropy_output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("four anisotropy vectors per particle"),
            size: 4 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source-sparse anisotropy SoA layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_layout_entry(1, false, 16),
                storage_layout_entry(2, false, 16),
                storage_layout_entry(8, true, 4),
                storage_layout_entry(13, false, 64),
                storage_layout_entry(17, false, 48 * 4),
                storage_layout_entry(18, false, 4),
            ],
        });

        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("anisotropy SoA pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("reference anisotropy SoA WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_anisotropy.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("liquid_anisotropy_soa"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("liquid_anisotropy"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("anisotropy authoritative SoA group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: anisotropy_params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: voxel_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: anisotropy_output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: neighbor_indices_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: neighbor_counts_buffer.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(validation_scope.pop()) {
            panic!("wgpu rejected anisotropy SoA pipeline/resources: {error}");
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("anisotropy SoA four-vector readback"),
            size: 64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("anisotropy SoA compute transaction"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("translated reference anisotropy with SoA inputs"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&anisotropy_output, 0, &readback, 0, 64);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for anisotropy SoA compute submission");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("anisotropy SoA readback callback")
            .expect("map anisotropy SoA readback");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped anisotropy SoA output");
        let values = (0..16)
            .map(|index| f32::from_le_bytes(mapped[index * 4..index * 4 + 4].try_into().unwrap()))
            .collect::<Vec<_>>();
        drop(mapped);
        readback.unmap();

        // The first output vec4 is centre.xyz + reach.w; the remaining three
        // vec4 records carry the other covariance axes.
        let reach = values[3];
        eprintln!(
            "Anisotropy SoA adapter: {} ({:?}, {:?}); centre={:?}, reach={reach:.6}",
            adapter_info.name,
            adapter_info.device_type,
            adapter_info.backend,
            &values[0..3],
        );
        assert!(
            values.iter().all(|value| value.is_finite()),
            "all anisotropy vectors must be finite: {values:?}"
        );
        assert!(
            (reach - 0.03375).abs() < 1.0e-4,
            "source SoA anisotropy reach must preserve reference output, got {reach}"
        );
    }
    #[test]
    fn pbf_waterfall_lattice_gpu_parity_and_fixed_tick_stability() {
        use super::super::{
            PbfParticle, build_reference_neighbors, compute_reference_constraints,
            compute_reference_position_deltas, waterfall_seed::waterfall_source_block_seeds,
        };

        // Keep one isolated source block and the maximum nine-block symmetry-1 patch
        // in one solver-relative batch, separated far enough that their kernels do not overlap.
        let solver_anchor = [-1, 0, 1];
        let mut seeds = waterfall_source_block_seeds([5, 1, 1], solver_anchor).unwrap();
        for side in -1_i64..=1 {
            for front in 1_i64..=3 {
                seeds.extend(
                    waterfall_source_block_seeds([-side, 1, front], solver_anchor).unwrap(),
                );
            }
        }
        use super::super::collision::{
            PbfCollisionWorld, REFERENCE_COLLISION_RADIUS_M, is_solid, project_particle_delta,
        };

        let dt = 1.0 / 120.0;
        let gravity = Vec3::new(0.0, -9.81, 0.0);
        let cpu_particles = seeds
            .iter()
            .map(|seed| PbfParticle {
                position: seed.position + gravity * (dt * dt),
                phase: seed.phase,
                alive: true,
            })
            .collect::<Vec<_>>();
        let mut collision_world = PbfCollisionWorld::default();
        let collision_origin = IVec3::new(-28, 0, -28);
        let collision_dimensions = UVec3::new(64, 1, 64);
        collision_world
            .replace_region(
                collision_origin,
                collision_dimensions,
                vec![
                    1;
                    (collision_dimensions.x * collision_dimensions.y * collision_dimensions.z)
                        as usize
                ],
            )
            .unwrap();
        let kernel = PbfKernelParameters::from_reference();
        let cpu_neighbors = build_reference_neighbors(&cpu_particles, &kernel);
        let cpu_constraints =
            compute_reference_constraints(&cpu_particles, &cpu_neighbors, &kernel);
        let cpu_deltas = compute_reference_position_deltas(
            &cpu_particles,
            &cpu_neighbors,
            &cpu_constraints,
            &kernel,
            0,
        );
        let cpu_projected_positions = seeds
            .iter()
            .zip(&cpu_particles)
            .zip(&cpu_deltas)
            .map(|((seed, predicted), delta)| {
                project_particle_delta(&collision_world, seed.position, predicted.position, *delta)
            })
            .collect::<Vec<_>>();

        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("PBF gather GPU smoke skipped: no Vulkan adapter: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let limits = adapter.limits();
        let particle_count = seeds.len();
        let hash_item_bytes =
            (REFERENCE_HASH_BUCKETS * REFERENCE_BUCKET_CAPACITY * size_of::<u32>()) as u64;
        assert!(limits.max_storage_buffers_per_shader_stage >= 8);
        assert!(u64::from(limits.max_storage_buffer_binding_size) >= hash_item_bytes);
        assert!(limits.max_buffer_size >= hash_item_bytes);
        assert!(
            limits.max_compute_workgroups_per_dimension
                >= (REFERENCE_HASH_BUCKETS as u32).div_ceil(WORKGROUP_SIZE)
        );

        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 waterfall PBF gather parity"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request wgpu device for waterfall PBF gather parity");

        let mut position_bytes = Vec::with_capacity(particle_count * 16);
        let mut velocity_bytes = Vec::with_capacity(particle_count * 16);
        for seed in &seeds {
            append_vec4(
                &mut position_bytes,
                [seed.position.x, seed.position.y, seed.position.z, 0.5],
            );
            append_vec4(&mut velocity_bytes, [0.0, 0.0, 0.0, 0.0]);
        }
        let buffer = |label: &'static str, data: &[u8], usage: wgpu::BufferUsages| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: data,
                usage,
            })
        };
        let positions = buffer(
            "waterfall gather positions",
            &position_bytes,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        );
        let velocities = buffer(
            "waterfall gather velocities",
            &velocity_bytes,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        );
        let predicted = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall gather predicted positions"),
            size: (particle_count * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let corrected = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall gather corrected positions"),
            size: (particle_count * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let lambdas = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall gather lambdas"),
            size: (particle_count * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let neighbors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall gather neighbour indices"),
            size: (particle_count * REFERENCE_MAX_NEIGHBORS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let hash_counts = create_storage_buffer(
            &device,
            "waterfall gather hash counts",
            (REFERENCE_HASH_BUCKETS * 4) as u64,
        );
        let hash_items =
            create_storage_buffer(&device, "waterfall gather hash items", hash_item_bytes);
        let mut voxel_bytes = Vec::with_capacity(
            (collision_dimensions.x * collision_dimensions.y * collision_dimensions.z) as usize * 4,
        );
        for _ in 0..(collision_dimensions.x * collision_dimensions.y * collision_dimensions.z) {
            append_u32(&mut voxel_bytes, 1);
        }
        let voxels = buffer(
            "waterfall receiver collision plane",
            &voxel_bytes,
            wgpu::BufferUsages::STORAGE,
        );
        let bodies = buffer(
            "waterfall gather empty body sentinel",
            &[0_u8; 48],
            wgpu::BufferUsages::STORAGE,
        );
        let spawn = buffer(
            "waterfall gather empty spawn sentinel",
            &[0_u8; 32],
            wgpu::BufferUsages::STORAGE,
        );
        let neighbor_counts = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall gather neighbour counts"),
            size: (particle_count * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut params_bytes = make_params();
        params_bytes[0..4].copy_from_slice(&(particle_count as u32).to_le_bytes());
        for (index, value) in [
            collision_origin.x,
            collision_origin.y,
            collision_origin.z,
            0,
        ]
        .into_iter()
        .enumerate()
        {
            params_bytes[96 + index * 4..100 + index * 4].copy_from_slice(&value.to_le_bytes());
        }
        let voxel_dimensions = [
            collision_dimensions.x,
            collision_dimensions.y,
            collision_dimensions.z,
            collision_dimensions.x * collision_dimensions.y * collision_dimensions.z,
        ];
        for (index, value) in voxel_dimensions.into_iter().enumerate() {
            params_bytes[112 + index * 4..116 + index * 4].copy_from_slice(&value.to_le_bytes());
        }
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("waterfall gather PBF params"),
            contents: &params_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(128),
                },
                count: None,
            },
            storage_layout_entry(1, false, 16),
            storage_layout_entry(2, false, 16),
            storage_layout_entry(3, false, 16),
            storage_layout_entry(4, false, 16),
            storage_layout_entry(5, false, 4),
            storage_layout_entry(6, false, (REFERENCE_MAX_NEIGHBORS * 4) as u64),
            storage_layout_entry(7, false, (REFERENCE_HASH_BUCKETS * 4) as u64),
            storage_layout_entry(8, false, hash_item_bytes),
            storage_layout_entry(9, true, 4),
            storage_layout_entry(10, true, 48),
            storage_layout_entry(11, true, 32),
            storage_layout_entry(12, false, 4),
        ];
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("waterfall PBF gather layout"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("waterfall PBF gather pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("waterfall PBF gather WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_pbf.wgsl").into(),
            ),
        });
        let names = [
            "pbf_predict",
            "pbf_clear_hash",
            "pbf_insert",
            "pbf_gather",
            "pbf_lambda",
            "pbf_delta",
            "pbf_commit",
            "pbf_velocity",
            "pbf_finalize",
        ];
        let pipelines = names
            .iter()
            .map(|name| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect::<Vec<_>>();
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("waterfall PBF gather bind group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: corrected.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: lambdas.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: neighbors.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: hash_counts.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: hash_items.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: voxels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: bodies.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: spawn.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: neighbor_counts.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(validation_scope.pop()) {
            panic!("wgpu rejected waterfall PBF gather resources/pipelines: {error}");
        }

        let counts_bytes = particle_count * 4;
        let neighbor_bytes = particle_count * REFERENCE_MAX_NEIGHBORS * 4;
        let lambdas_bytes = particle_count * 4;
        let positions_bytes = particle_count * 16;
        let lambdas_offset = counts_bytes + neighbor_bytes;
        let predicted_offset = lambdas_offset + lambdas_bytes;
        let corrected_offset = predicted_offset + positions_bytes;
        let readback_bytes = corrected_offset + positions_bytes;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall PBF gather and constraint readback"),
            size: readback_bytes as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("waterfall PBF gather commands"),
        });
        let workgroups = [
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (REFERENCE_HASH_BUCKETS as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
            (particle_count as u32).div_ceil(WORKGROUP_SIZE),
        ];
        for (pipeline, count) in pipelines.iter().zip(workgroups).take(6) {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("waterfall PBF gather stage"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(count, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&neighbor_counts, 0, &readback, 0, counts_bytes as u64);
        encoder.copy_buffer_to_buffer(
            &neighbors,
            0,
            &readback,
            counts_bytes as u64,
            neighbor_bytes as u64,
        );
        encoder.copy_buffer_to_buffer(
            &lambdas,
            0,
            &readback,
            lambdas_offset as u64,
            lambdas_bytes as u64,
        );
        encoder.copy_buffer_to_buffer(
            &predicted,
            0,
            &readback,
            predicted_offset as u64,
            positions_bytes as u64,
        );
        encoder.copy_buffer_to_buffer(
            &corrected,
            0,
            &readback,
            corrected_offset as u64,
            positions_bytes as u64,
        );
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for waterfall PBF gather");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("waterfall PBF gather readback callback")
            .expect("map waterfall PBF gather readback");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped waterfall gather output");
        let read_u32 =
            |offset: usize| u32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        let mut max_gpu_neighbors = 0_usize;
        for index in 0..particle_count {
            let gpu_count = read_u32(index * 4) as usize;
            max_gpu_neighbors = max_gpu_neighbors.max(gpu_count);
            let mut gpu_indices = (0..gpu_count)
                .map(|slot| {
                    read_u32(counts_bytes + (index * REFERENCE_MAX_NEIGHBORS + slot) * 4) as usize
                })
                .collect::<Vec<_>>();
            let mut cpu_indices = cpu_neighbors.for_particle(index).to_vec();
            gpu_indices.sort_unstable();
            cpu_indices.sort_unstable();
            assert_eq!(
                gpu_count,
                cpu_indices.len(),
                "GPU neighbour count must match the CPU oracle for source particle {index}"
            );
            assert_eq!(
                gpu_indices, cpu_indices,
                "GPU neighbour set must match the CPU spatial-hash oracle for particle {index}"
            );
        }
        assert_eq!(max_gpu_neighbors, 26);

        let read_f32 =
            |offset: usize| f32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
        let mut maximum_lambda_error = 0.0_f32;
        let mut maximum_density_error = 0.0_f32;
        let mut maximum_position_delta_error = 0.0_f32;
        let mut maximum_gpu_correction = 0.0_f32;
        for index in 0..particle_count {
            let gpu_lambda = read_f32(lambdas_offset + index * 4);
            let gpu_density = read_f32(predicted_offset + index * 16 + 12);
            let gpu_position = Vec3::new(
                read_f32(corrected_offset + index * 16),
                read_f32(corrected_offset + index * 16 + 4),
                read_f32(corrected_offset + index * 16 + 8),
            );
            maximum_lambda_error =
                maximum_lambda_error.max((gpu_lambda - cpu_constraints[index].lambda).abs());
            maximum_density_error = maximum_density_error
                .max((gpu_density - cpu_constraints[index].normalized_density).abs());
            maximum_position_delta_error = maximum_position_delta_error
                .max((gpu_position - cpu_projected_positions[index]).length());
            maximum_gpu_correction =
                maximum_gpu_correction.max((gpu_position - cpu_particles[index].position).length());
            assert!(!is_solid(&collision_world, gpu_position));
            assert!(
                gpu_position.y >= 1.0 + REFERENCE_COLLISION_RADIUS_M - 1.0e-6,
                "GPU waterfall source particle {index} penetrated the receiving surface"
            );
        }
        assert!(
            maximum_lambda_error < 5.0e-3,
            "GPU PBF lambda must match the CPU oracle, max error {maximum_lambda_error}"
        );
        assert!(
            maximum_density_error < 1.0e-4,
            "GPU normalized density must match the CPU oracle, max error {maximum_density_error}"
        );
        assert!(
            maximum_position_delta_error < 1.0e-3,
            "GPU PBF plus collision projection must match the CPU oracle, max error {maximum_position_delta_error}"
        );
        assert!(maximum_gpu_correction <= kernel.particle_spacing_m / 16.0);

        drop(mapped);
        readback.unmap();

        eprintln!(
            "Waterfall PBF GPU reference parity: {} ({:?}, {:?}); particles={particle_count}, unique neighbours={max_gpu_neighbors}, max lambda error={maximum_lambda_error:.6}, max density error={maximum_density_error:.6}, max delta error={maximum_position_delta_error:.6}m, max correction={maximum_gpu_correction:.6}m",
            adapter_info.name, adapter_info.device_type, adapter_info.backend
        );

        // Reinitialize the exact source batch and run complete fixed ticks:
        // 2 substeps × (predict/hash/gather + 4 lambda/delta/commit iterations + velocity/finalize).
        const STABILITY_FIXED_TICKS: u32 = 120;
        const SUBSTEPS_PER_TICK: u32 = 2;
        const CONSTRAINT_ITERATIONS: u32 = 4;
        queue.write_buffer(&positions, 0, &position_bytes);
        queue.write_buffer(&velocities, 0, &velocity_bytes);

        let particle_workgroups = (particle_count as u32).div_ceil(WORKGROUP_SIZE);
        let hash_workgroups = (REFERENCE_HASH_BUCKETS as u32).div_ceil(WORKGROUP_SIZE);
        let mut stability_encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("waterfall PBF fixed-tick stability commands"),
            });
        let mut dispatch = |pipeline_index: usize, workgroups: u32| {
            let mut pass = stability_encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("waterfall PBF fixed-tick stage"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipelines[pipeline_index]);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(workgroups, 1, 1);
        };

        for _tick in 0..STABILITY_FIXED_TICKS {
            for _substep in 0..SUBSTEPS_PER_TICK {
                dispatch(0, particle_workgroups); // predict
                dispatch(1, hash_workgroups); // clear hash
                dispatch(2, particle_workgroups); // insert
                dispatch(3, particle_workgroups); // gather
                for _iteration in 0..CONSTRAINT_ITERATIONS {
                    dispatch(4, particle_workgroups); // lambda
                    dispatch(5, particle_workgroups); // delta + voxel/body projection
                    dispatch(6, particle_workgroups); // commit
                }
                dispatch(7, particle_workgroups); // velocity reconstruction
                dispatch(8, particle_workgroups); // finalize
            }
        }
        drop(dispatch);

        let final_readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("waterfall PBF fixed-tick state readback"),
            size: (particle_count * 32) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        stability_encoder.copy_buffer_to_buffer(
            &positions,
            0,
            &final_readback,
            0,
            (particle_count * 16) as u64,
        );
        stability_encoder.copy_buffer_to_buffer(
            &velocities,
            0,
            &final_readback,
            (particle_count * 16) as u64,
            (particle_count * 16) as u64,
        );
        let stability_submission = queue.submit([stability_encoder.finish()]);
        let final_slice = final_readback.slice(..);
        let (final_sender, final_receiver) = mpsc::channel();
        final_slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = final_sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(stability_submission),
                timeout: Some(Duration::from_secs(60)),
            })
            .expect("wait for waterfall PBF fixed-tick stability");
        final_receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("waterfall PBF fixed-tick readback callback")
            .expect("map waterfall PBF fixed-tick state");
        let final_mapped = final_slice
            .get_mapped_range()
            .expect("mapped waterfall PBF fixed-tick state");
        let read_final_f32 = |offset: usize| {
            f32::from_le_bytes(final_mapped[offset..offset + 4].try_into().unwrap())
        };
        let mut active_particles = 0_usize;
        let mut minimum_x = f32::INFINITY;
        let mut maximum_x = f32::NEG_INFINITY;
        let mut minimum_y = f32::INFINITY;
        let mut maximum_y = f32::NEG_INFINITY;
        let mut minimum_z = f32::INFINITY;
        let mut maximum_z = f32::NEG_INFINITY;
        let mut maximum_speed = 0.0_f32;
        let mut mean_speed = 0.0_f64;
        for index in 0..particle_count {
            let position_offset = index * 16;
            let velocity_offset = particle_count * 16 + index * 16;
            let position = Vec3::new(
                read_final_f32(position_offset),
                read_final_f32(position_offset + 4),
                read_final_f32(position_offset + 8),
            );
            let active = read_final_f32(position_offset + 12);
            let velocity = Vec3::new(
                read_final_f32(velocity_offset),
                read_final_f32(velocity_offset + 4),
                read_final_f32(velocity_offset + 8),
            );
            assert!(
                position.is_finite(),
                "non-finite waterfall position at {index}"
            );
            assert!(
                velocity.is_finite(),
                "non-finite waterfall velocity at {index}"
            );
            assert!(
                active >= 0.5,
                "waterfall source particle {index} was retired"
            );
            assert!(
                !is_solid(&collision_world, position),
                "waterfall source particle {index} ended inside a solid voxel at {position:?} with velocity {velocity:?}"
            );
            assert!(
                position.y >= 1.0 + REFERENCE_COLLISION_RADIUS_M - 1.0e-4,
                "waterfall particle {index} penetrated the receiving plane after fixed ticks: y={}",
                position.y
            );
            assert!(
                position.y < 4.0,
                "waterfall particle {index} escaped the bounded fall region: y={}",
                position.y
            );
            let horizontal_margin_m =
                REFERENCE_COLLISION_RADIUS_M + super::super::REFERENCE_COLLISION_EPSILON_M;
            assert!(
                position.x >= collision_origin.x as f32 + horizontal_margin_m
                    && position.x
                        < (collision_origin.x + collision_dimensions.x as i32) as f32
                            - horizontal_margin_m
                    && position.z >= collision_origin.z as f32 + horizontal_margin_m
                    && position.z
                        < (collision_origin.z + collision_dimensions.z as i32) as f32
                            - horizontal_margin_m,
                "waterfall particle {index} escaped the receiving collision region: {position:?}"
            );
            active_particles += 1;
            minimum_x = minimum_x.min(position.x);
            maximum_x = maximum_x.max(position.x);
            minimum_y = minimum_y.min(position.y);
            maximum_y = maximum_y.max(position.y);
            minimum_z = minimum_z.min(position.z);
            maximum_z = maximum_z.max(position.z);
            let speed = velocity.length();
            maximum_speed = maximum_speed.max(speed);
            mean_speed += f64::from(speed);
        }
        mean_speed /= particle_count as f64;
        assert_eq!(
            active_particles, particle_count,
            "fixed-tick integration must preserve the entire source volume population"
        );
        let two_second_free_fall_speed = 9.81 * STABILITY_FIXED_TICKS as f32 / 60.0;
        assert!(
            maximum_speed.is_finite() && maximum_speed < two_second_free_fall_speed + 1.0,
            "maximum speed must stay within the two-second free-fall envelope plus 1 m/s: {maximum_speed}"
        );
        assert!(mean_speed.is_finite() && mean_speed < 4.0);

        eprintln!(
            "Waterfall PBF fixed-tick stability: ticks={STABILITY_FIXED_TICKS}, substeps={SUBSTEPS_PER_TICK}, iterations={CONSTRAINT_ITERATIONS}, particles={active_particles}, x={minimum_x:.3}..{maximum_x:.3}m, y={minimum_y:.3}..{maximum_y:.3}m, z={minimum_z:.3}..{maximum_z:.3}m, speed mean/max={mean_speed:.3}/{maximum_speed:.3}m/s",
        );
        drop(final_mapped);
        final_readback.unmap();
    }

    #[test]
    fn pbf_compute_executes_and_sweeps_a_particle_against_static_voxel_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("GPU smoke skipped: no wgpu adapter available: {error}");
                return;
            }
        };
        let info = adapter.get_info();
        let limits = adapter.limits();
        let hash_item_bytes =
            (REFERENCE_HASH_BUCKETS * REFERENCE_BUCKET_CAPACITY * size_of::<u32>()) as u64;
        assert!(limits.max_storage_buffers_per_shader_stage >= 8);
        assert!(u64::from(limits.max_storage_buffer_binding_size) >= hash_item_bytes);
        assert!(limits.max_buffer_size >= hash_item_bytes);

        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 liquid PBF SoA compute smoke"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request wgpu device for liquid PBF SoA smoke");

        let buffer = |label: &'static str, data: &[u8], copy_src: bool| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: data,
                usage: wgpu::BufferUsages::STORAGE
                    | if copy_src {
                        wgpu::BufferUsages::COPY_SRC
                    } else {
                        wgpu::BufferUsages::empty()
                    },
            })
        };
        let positions = buffer("SoA pos", &make_vec4_record([0.5, 1.04, 0.5, 0.5]), true);
        let velocities = buffer("SoA vel", &make_vec4_record([0.0, -1.5, 0.0, 0.0]), true);
        let predicted = buffer("SoA pred", &make_vec4_record([0.5, 1.04, 0.5, 0.5]), false);
        let corrected = buffer("SoA pred2", &make_vec4_record([0.5, 1.04, 0.5, 0.5]), false);
        let lambdas = buffer("SoA lam", &make_f32_record(0.0), false);
        let neighbors = create_storage_buffer(&device, "SoA nbr", 48 * 4);
        let hash_counts = create_storage_buffer(
            &device,
            "SoA cellCount",
            (REFERENCE_HASH_BUCKETS * 4) as u64,
        );
        let hash_items = create_storage_buffer(&device, "SoA cellItems", hash_item_bytes);
        let voxels = buffer("SoA voxels", &1_u32.to_le_bytes(), false);
        let bodies = buffer("SoA empty Body sentinel", &[0_u8; 48], false);
        let spawn = buffer("SoA unused spawn seed", &[0_u8; 32], false);
        let neighbor_counts = buffer("SoA nbrCount", &make_u32_record(0), false);
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("SoA PBF params"),
            contents: &make_params(),
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(128),
                },
                count: None,
            },
            storage_layout_entry(1, false, 16),
            storage_layout_entry(2, false, 16),
            storage_layout_entry(3, false, 16),
            storage_layout_entry(4, false, 16),
            storage_layout_entry(5, false, 4),
            storage_layout_entry(6, false, 48 * 4),
            storage_layout_entry(7, false, (REFERENCE_HASH_BUCKETS * 4) as u64),
            storage_layout_entry(8, false, hash_item_bytes),
            storage_layout_entry(9, true, 4),
            storage_layout_entry(10, true, 48),
            storage_layout_entry(11, true, 32),
            storage_layout_entry(12, false, 4),
        ];
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("PBF SoA smoke layout"),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("PBF SoA smoke pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("PBF source SoA WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_pbf.wgsl").into(),
            ),
        });
        let names = [
            "pbf_predict",
            "pbf_clear_hash",
            "pbf_insert",
            "pbf_gather",
            "pbf_lambda",
            "pbf_delta",
            "pbf_commit",
            "pbf_velocity",
            "pbf_finalize",
        ];
        let pipelines = names
            .iter()
            .map(|name| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect::<Vec<_>>();
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("PBF SoA smoke bind group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: corrected.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: lambdas.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: neighbors.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: hash_counts.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: hash_items.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: voxels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: bodies.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: spawn.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: neighbor_counts.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(scope.pop()) {
            panic!("wgpu rejected PBF SoA resources/pipelines: {error}");
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("PBF SoA pos/vel readback"),
            size: 32,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("PBF SoA smoke commands"),
        });
        let workgroups = [
            1,
            (REFERENCE_HASH_BUCKETS as u32).div_ceil(WORKGROUP_SIZE),
            1,
            1,
            1,
            1,
            1,
            1,
            1,
        ];
        for (pipeline, count) in pipelines.iter().zip(workgroups) {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("PBF SoA smoke stage"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(count, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&positions, 0, &readback, 0, 16);
        encoder.copy_buffer_to_buffer(&velocities, 0, &readback, 16, 16);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for PBF SoA dispatch");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("PBF SoA readback callback")
            .expect("map PBF SoA readback");
        let mapped = slice.get_mapped_range().expect("mapped PBF SoA output");
        let position_y = f32::from_le_bytes(mapped[4..8].try_into().unwrap());
        let velocity_y = f32::from_le_bytes(mapped[20..24].try_into().unwrap());
        drop(mapped);
        readback.unmap();

        eprintln!(
            "Liquid SoA GPU smoke: {} ({:?}, {:?}); position_y={position_y:.6}, velocity_y={velocity_y:.6}",
            info.name, info.device_type, info.backend
        );
        assert!(position_y.is_finite());
        assert!(
            position_y >= 1.0310 && position_y < 1.04,
            "collision projection produced y={position_y}"
        );
        assert!(
            velocity_y.is_finite() && velocity_y < 0.0,
            "velocity reconstruction produced vy={velocity_y}"
        );
    }

    #[test]
    fn source_predict_control_gate_executes_drop_and_inactive_branches_on_adapter() {
        use super::super::{SIM_CONTROL_DROP_LAVA, SIM_CONTROL_DROP_WATER};

        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Source predict gate GPU smoke skipped: no wgpu adapter: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 source predict control-gate smoke"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("request wgpu device for source predict control gate");

        let initial_positions = [
            [1.0, 2.0, 3.0, 0.5],
            [4.0, 5.0, 6.0, 0.5],
            [7.0, 8.0, 9.0, 0.25],
        ];
        // Negative sheet-water marks remain water; 1.5 is the source lava boundary.
        let initial_velocities = [
            [0.0, 0.0, 0.0, -0.25],
            [0.0, 0.0, 0.0, 2.5],
            [0.0, 0.0, 0.0, 450.5],
        ];
        let initial_predicted = [[9.0, 8.0, 7.0, 6.0]; 3];
        let encode = |records: [[f32; 4]; 3]| {
            let mut bytes = Vec::with_capacity(3 * 16);
            for record in records {
                append_vec4(&mut bytes, record);
            }
            bytes
        };
        let position_seed = encode(initial_positions);
        let velocity_seed = encode(initial_velocities);
        let predicted_seed = encode(initial_predicted);

        let mut params_bytes = make_anisotropy_params();
        params_bytes[0..4].copy_from_slice(&3_u32.to_le_bytes());
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict gate 160-byte Sim uniform"),
            size: 160,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let positions = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict gate pos"),
            size: 48,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let velocities = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict gate vel"),
            size: 48,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let predicted = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict gate pred"),
            size: 48,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict gate pos/pred readback"),
            size: 96,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source predict gate exact sparse [0,1,2,3] layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_layout_entry(1, false, 48),
                storage_layout_entry(2, true, 48),
                storage_layout_entry(3, false, 48),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source predict gate pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bounded original sim.predict control-gate WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_predict_gate.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sim_predict_control_gate"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("sim_predict_control_gate"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source predict gate exact sparse resource group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(scope.pop()) {
            panic!("wgpu rejected source predict control-gate resources: {error}");
        }

        for flags in [
            SIM_CONTROL_DROP_WATER,
            SIM_CONTROL_DROP_LAVA,
            SIM_CONTROL_DROP_WATER | SIM_CONTROL_DROP_LAVA,
        ] {
            params_bytes[124..128].copy_from_slice(&flags.to_le_bytes());
            queue.write_buffer(&params, 0, &params_bytes);
            queue.write_buffer(&positions, 0, &position_seed);
            queue.write_buffer(&velocities, 0, &velocity_seed);
            queue.write_buffer(&predicted, 0, &predicted_seed);

            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("source predict control-gate dispatch"),
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("source predict control-gate pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&positions, 0, &readback, 0, 48);
            encoder.copy_buffer_to_buffer(&predicted, 0, &readback, 48, 48);
            let submission = queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            let (sender, receiver) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .expect("wait for source predict gate dispatch");
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("source predict gate readback callback")
                .expect("map source predict gate readback");
            let mapped = slice
                .get_mapped_range()
                .expect("mapped source predict gate output");
            let read_vec4 = |base: usize| {
                [
                    f32::from_le_bytes(mapped[base..base + 4].try_into().unwrap()),
                    f32::from_le_bytes(mapped[base + 4..base + 8].try_into().unwrap()),
                    f32::from_le_bytes(mapped[base + 8..base + 12].try_into().unwrap()),
                    f32::from_le_bytes(mapped[base + 12..base + 16].try_into().unwrap()),
                ]
            };
            let actual_positions = [read_vec4(0), read_vec4(16), read_vec4(32)];
            let actual_predicted = [read_vec4(48), read_vec4(64), read_vec4(80)];
            drop(mapped);
            readback.unmap();

            for index in 0..3 {
                let is_active = initial_positions[index][3] >= 0.5;
                let is_lava = initial_velocities[index][3] >= 1.5;
                let dropped = is_active
                    && if is_lava {
                        flags & SIM_CONTROL_DROP_LAVA != 0
                    } else {
                        flags & SIM_CONTROL_DROP_WATER != 0
                    };
                let expected_position = if dropped {
                    [
                        initial_positions[index][0],
                        initial_positions[index][1],
                        initial_positions[index][2],
                        0.0,
                    ]
                } else {
                    initial_positions[index]
                };
                let expected_predicted = if dropped {
                    expected_position
                } else if !is_active {
                    initial_positions[index]
                } else {
                    initial_predicted[index]
                };
                assert_eq!(
                    actual_positions[index], expected_position,
                    "flags={flags:#x}, particle={index}, pos"
                );
                assert_eq!(
                    actual_predicted[index], expected_predicted,
                    "flags={flags:#x}, particle={index}, pred"
                );
            }
        }

        eprintln!(
            "Source predict control-gate adapter: {} ({:?}, {:?}); sparse bindings [0,1,2,3], flags 0x1/0x2/0x3 passed",
            adapter_info.name, adapter_info.device_type, adapter_info.backend
        );
    }

    #[test]
    fn source_pbf_clear_insert_gather_execute_original_sparse_stages_on_adapter() {
        use std::collections::BTreeSet;

        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Source PBF stage GPU smoke skipped: no adapter: {error}");
                return;
            }
        };
        let adapter_info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 original source PBF stage adapter test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("request adapter device for original source PBF stages");

        const MASK: u32 = 4095;
        const BUCKETS: usize = (MASK + 1) as usize;
        const BUCKET_CAP: usize = REFERENCE_BUCKET_CAPACITY;
        const COUNT: usize = 4;
        const NEIGHBOR_STRIDE: usize = REFERENCE_MAX_NEIGHBORS;
        const THREADS: u32 = 128;

        let hash = |cell: [i32; 3]| {
            ((cell[0] as u32).wrapping_mul(73_856_093)
                ^ (cell[1] as u32).wrapping_mul(19_349_663)
                ^ (cell[2] as u32).wrapping_mul(83_492_791))
                & MASK
        };
        let mut center_cell = None;
        'search: for z in 4..64 {
            for y in 4..64 {
                for x in 4..64 {
                    let mut neighborhood = BTreeSet::new();
                    for dz in -1..=1 {
                        for dy in -1..=1 {
                            for dx in -1..=1 {
                                neighborhood.insert(hash([x + dx, y + dy, z + dz]));
                            }
                        }
                    }
                    if neighborhood.len() == 27 {
                        center_cell = Some([x, y, z]);
                        break 'search;
                    }
                }
            }
        }
        let center_cell = center_cell.expect("find collision-free 27-bucket neighborhood");

        // Start from the real typed source Sim encoder; patch only the source
        // host-owned count/hash/region slots used by these three isolated stages.
        let mut sim_bytes = make_anisotropy_params();
        sim_bytes[0..4].copy_from_slice(&(COUNT as u32).to_le_bytes());
        sim_bytes[4..8].copy_from_slice(&MASK.to_le_bytes());
        sim_bytes[8..12].copy_from_slice(&(BUCKET_CAP as u32).to_le_bytes());
        for axis in 0..3 {
            sim_bytes[16 + axis * 4..20 + axis * 4].copy_from_slice(&64_i32.to_le_bytes());
            sim_bytes[32 + axis * 4..36 + axis * 4].copy_from_slice(&(-32_i32).to_le_bytes());
        }
        let sim_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source PBF Sim 160B"),
            contents: &sim_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let h = 0.1125_f32;
        let base = [
            center_cell[0] as f32 * h,
            center_cell[1] as f32 * h,
            center_cell[2] as f32 * h,
        ];
        let predicted_records = [
            [base[0] + 0.010, base[1] + 0.010, base[2] + 0.010, 1.0],
            [base[0] + 0.040, base[1] + 0.010, base[2] + 0.010, 1.0],
            [base[0] + 0.070, base[1] + 0.010, base[2] + 0.010, 1.0],
            [base[0] + 0.020, base[1] + 0.020, base[2] + 0.020, 0.25],
        ];
        let mut predicted_bytes = Vec::with_capacity(COUNT * 16);
        let mut velocity_bytes = Vec::with_capacity(COUNT * 16);
        for record in predicted_records {
            append_vec4(&mut predicted_bytes, record);
            append_vec4(&mut velocity_bytes, [0.0, 0.0, 0.0, 0.0]);
        }

        let mut counts_bytes = Vec::with_capacity(BUCKETS * 4);
        for _ in 0..BUCKETS {
            append_u32(&mut counts_bytes, 37);
        }
        let mut items_bytes = Vec::with_capacity(BUCKETS * BUCKET_CAP * 4);
        for _ in 0..(BUCKETS * BUCKET_CAP) {
            append_u32(&mut items_bytes, u32::MAX);
        }
        let mut neighbors_bytes = Vec::with_capacity(COUNT * NEIGHBOR_STRIDE * 4);
        for _ in 0..(COUNT * NEIGHBOR_STRIDE) {
            append_u32(&mut neighbors_bytes, u32::MAX);
        }
        let mut neighbor_counts_bytes = Vec::with_capacity(COUNT * 4);
        for _ in 0..COUNT {
            append_u32(&mut neighbor_counts_bytes, 99);
        }

        let storage = |label: &'static str, bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            })
        };
        let predicted = storage("source pred", &predicted_bytes);
        let velocity = storage("source vel", &velocity_bytes);
        let cell_counts = storage("source atomic cell counts", &counts_bytes);
        let cell_items = storage("source cell items", &items_bytes);
        let neighbors = storage("source neighbor indices", &neighbors_bytes);
        let neighbor_counts = storage("source neighbor counts", &neighbor_counts_bytes);

        let uniform_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(160),
            },
            count: None,
        };
        let clear_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source sim.clear [0,6]"),
            entries: &[uniform_entry.clone(), storage_layout_entry(6, false, 4)],
        });
        let insert_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source sim.insert [0,3,6,7]"),
            entries: &[
                uniform_entry.clone(),
                storage_layout_entry(3, false, (COUNT * 16) as u64),
                storage_layout_entry(6, false, 4),
                storage_layout_entry(7, false, 4),
            ],
        });
        let gather_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source sim.gather [0,2,3,6,7,17,18]"),
            entries: &[
                uniform_entry,
                storage_layout_entry(2, false, (COUNT * 16) as u64),
                storage_layout_entry(3, false, (COUNT * 16) as u64),
                storage_layout_entry(6, false, 4),
                storage_layout_entry(7, false, 4),
                storage_layout_entry(17, false, 4),
                storage_layout_entry(18, false, 4),
            ],
        });

        let make_pipeline = |label: &'static str,
                             layout: &wgpu::BindGroupLayout,
                             shader: &wgpu::ShaderModule,
                             entry: &'static str| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source-order clear/insert/gather WGSL"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_source_pbf.wgsl").into(),
            ),
        });
        let clear_pipeline = make_pipeline("source sim.clear", &clear_layout, &shader, "sim_clear");
        let insert_pipeline =
            make_pipeline("source sim.insert", &insert_layout, &shader, "sim_insert");
        let gather_pipeline =
            make_pipeline("source sim.gather", &gather_layout, &shader, "sim_gather");

        let clear_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source sim.clear resources"),
            layout: &clear_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: cell_counts.as_entire_binding(),
                },
            ],
        });
        let insert_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source sim.insert resources"),
            layout: &insert_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: cell_counts.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: cell_items.as_entire_binding(),
                },
            ],
        });
        let gather_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source sim.gather resources"),
            layout: &gather_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: cell_counts.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: cell_items.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: neighbors.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: neighbor_counts.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(scope.pop()) {
            panic!("wgpu rejected source PBF layouts or pipelines: {error}");
        }

        let offsets = [
            0_u64,
            counts_bytes.len() as u64,
            (counts_bytes.len() + items_bytes.len()) as u64,
            (counts_bytes.len() + items_bytes.len() + neighbor_counts_bytes.len()) as u64,
        ];
        let readback_size = offsets[3] + neighbors_bytes.len() as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source PBF first-stage readback"),
            size: readback_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("source-order PBF compute stages"),
        });
        // Separate passes establish ordered stage boundaries: storage writes
        // from each source stage are visible to the next encoded pass.
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source sim.clear"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&clear_pipeline);
            pass.set_bind_group(0, &clear_group, &[]);
            pass.dispatch_workgroups((BUCKETS as u32).div_ceil(THREADS), 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source sim.insert"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&insert_pipeline);
            pass.set_bind_group(0, &insert_group, &[]);
            pass.dispatch_workgroups((COUNT as u32).div_ceil(THREADS), 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source sim.gather"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&gather_pipeline);
            pass.set_bind_group(0, &gather_group, &[]);
            pass.dispatch_workgroups((COUNT as u32).div_ceil(THREADS), 1, 1);
        }
        encoder.copy_buffer_to_buffer(
            &cell_counts,
            0,
            &readback,
            offsets[0],
            counts_bytes.len() as u64,
        );
        encoder.copy_buffer_to_buffer(
            &cell_items,
            0,
            &readback,
            offsets[1],
            items_bytes.len() as u64,
        );
        encoder.copy_buffer_to_buffer(
            &neighbor_counts,
            0,
            &readback,
            offsets[2],
            neighbor_counts_bytes.len() as u64,
        );
        encoder.copy_buffer_to_buffer(
            &neighbors,
            0,
            &readback,
            offsets[3],
            neighbors_bytes.len() as u64,
        );

        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for original source PBF stage readback");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("source PBF readback callback")
            .expect("map source PBF readback");
        let mapped = slice.get_mapped_range().expect("mapped source PBF outputs");
        let read_u32 = |base: usize| {
            u32::from_le_bytes(mapped[base..base + 4].try_into().expect("u32 readback"))
        };

        let center_bucket = hash(center_cell);
        let mut occupied = Vec::new();
        for bucket in 0..BUCKETS {
            let count = read_u32(offsets[0] as usize + bucket * 4);
            if count != 0 {
                occupied.push((bucket as u32, count));
            }
        }
        assert_eq!(
            occupied,
            vec![(center_bucket, 3)],
            "source bucket occupancy"
        );
        let item_base = offsets[1] as usize + center_bucket as usize * BUCKET_CAP * 4;
        let mut inserted = (0..3)
            .map(|slot| read_u32(item_base + slot * 4))
            .collect::<Vec<_>>();
        inserted.sort_unstable();
        assert_eq!(inserted, vec![0, 1, 2], "source bucket item indices");

        let actual_counts = (0..COUNT)
            .map(|particle| read_u32(offsets[2] as usize + particle * 4))
            .collect::<Vec<_>>();
        assert_eq!(actual_counts, vec![2, 2, 2, 0], "source neighbor counts");
        for particle in 0..3 {
            let base = offsets[3] as usize + particle * NEIGHBOR_STRIDE * 4;
            let mut actual = (0..2)
                .map(|slot| read_u32(base + slot * 4))
                .collect::<Vec<_>>();
            actual.sort_unstable();
            let expected = (0..3)
                .filter(|other| *other != particle)
                .map(|other| other as u32)
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "source neighbor set for {particle}");
        }
        drop(mapped);
        readback.unmap();

        eprintln!(
            "Source sim.clear -> sim.insert -> sim.gather adapter: {} ({:?}, {:?}); source sparse layouts [0,6], [0,3,6,7], [0,2,3,6,7,17,18], asymmetric multi-particle fixture passed",
            adapter_info.name, adapter_info.device_type, adapter_info.backend
        );
    }

    #[test]
    fn source_pbf_lambda_commit_velocity_match_cpu_oracle_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Source lambda/commit/velocity test skipped: {error}");
                return;
            }
        };
        let info = adapter.get_info();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 source lambda/commit/velocity adapter test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .expect("request source lambda adapter device");

        const N: usize = 4;
        const STRIDE: usize = REFERENCE_MAX_NEIGHBORS;
        const DT: f32 = 0.25;
        const H: f32 = 0.15;
        const REST: f32 = 1.0;
        const EPSILON: f32 = 0.1;
        const POLY6: f32 = 0.5;
        const SPIKY: f32 = 0.8;

        let pos = [
            [0.25, 0.25, 0.25, 1.0],
            [0.28, 0.26, 0.25, 1.0],
            [0.31, 0.25, 0.28, 1.0],
            [0.34, 0.25, 0.25, 0.25],
        ];
        let material = [0.0, -1.0, 0.0, 450.5];
        let pred = [
            [0.25, 0.25, 0.25, 1.0],
            [0.28, 0.26, 0.25, 1.0],
            [0.31, 0.25, 0.28, 0.25],
            [0.34, 0.25, 0.25, 1.0],
        ];
        let pred2 = [
            [0.26, 0.25, 0.25, 1.0],
            [0.29, 0.26, 0.25, 1.0],
            [0.32, 0.25, 0.28, 0.25],
            [0.35, 0.25, 0.25, 1.0],
        ];
        let neighbor_lists = [vec![1_u32], vec![0_u32], vec![], vec![]];

        let mut sim = make_anisotropy_params();
        sim[0..4].copy_from_slice(&(N as u32).to_le_bytes());
        for (offset, value) in [
            (48, DT),
            (52, H),
            (56, REST),
            (60, EPSILON),
            (80, POLY6),
            (84, SPIKY),
        ] {
            sim[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source Sim uniform"),
            contents: &sim,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let mut pos_bytes = Vec::new();
        let mut vel_bytes = Vec::new();
        let mut pred_bytes = Vec::new();
        let mut pred2_bytes = Vec::new();
        let mut lam_bytes = Vec::new();
        let mut nbr_bytes = Vec::new();
        let mut nbr_count_bytes = Vec::new();
        for i in 0..N {
            append_vec4(&mut pos_bytes, pos[i]);
            append_vec4(&mut vel_bytes, [0.0, 0.0, 0.0, material[i]]);
            append_vec4(&mut pred_bytes, pred[i]);
            append_vec4(&mut pred2_bytes, pred2[i]);
            lam_bytes.extend_from_slice(&(-77.0_f32).to_le_bytes());
            append_u32(&mut nbr_count_bytes, neighbor_lists[i].len() as u32);
            for slot in 0..STRIDE {
                append_u32(
                    &mut nbr_bytes,
                    neighbor_lists[i].get(slot).copied().unwrap_or(u32::MAX),
                );
            }
        }
        let storage = |label: &'static str, bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            })
        };
        let position = storage("source pos", &pos_bytes);
        let velocity = storage("source vel", &vel_bytes);
        let predicted = storage("source pred", &pred_bytes);
        let predicted_two = storage("source pred2", &pred2_bytes);
        let lambdas = storage("source lam", &lam_bytes);
        let neighbors = storage("source nbr", &nbr_bytes);
        let neighbor_counts = storage("source nbrCount", &nbr_count_bytes);

        let uniform_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(160),
            },
            count: None,
        };
        let make_layout = |label: &'static str, entries: Vec<wgpu::BindGroupLayoutEntry>| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &entries,
            })
        };
        let lambda_layout = make_layout(
            "source lambda [0,1,2,3,5,17,18]",
            vec![
                uniform_entry.clone(),
                storage_layout_entry(1, false, (N * 16) as u64),
                storage_layout_entry(2, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(5, false, (N * 4) as u64),
                storage_layout_entry(17, false, 4),
                storage_layout_entry(18, false, 4),
            ],
        );
        let commit_layout = make_layout(
            "source commit [0,3,4]",
            vec![
                uniform_entry.clone(),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(4, false, (N * 16) as u64),
            ],
        );
        let velocity_layout = make_layout(
            "source velocity [0,1,3,4]",
            vec![
                uniform_entry,
                storage_layout_entry(1, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(4, false, (N * 16) as u64),
            ],
        );

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source lambda/commit/velocity shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_source_pbf.wgsl").into(),
            ),
        });
        let pipeline =
            |label: &'static str, layout: &wgpu::BindGroupLayout, entry: &'static str| {
                let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(layout)],
                    immediate_size: 0,
                });
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pl),
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
        let lambda_pipeline = pipeline("source lambda", &lambda_layout, "sim_lambda");
        let commit_pipeline = pipeline("source commit", &commit_layout, "sim_commit");
        let velocity_pipeline = pipeline("source velocity", &velocity_layout, "sim_velocity");
        let bind = |label: &'static str,
                    layout: &wgpu::BindGroupLayout,
                    entries: Vec<(u32, &wgpu::Buffer)>| {
            let entries = entries
                .into_iter()
                .map(|(binding, buffer)| wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                })
                .collect::<Vec<_>>();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &entries,
            })
        };
        let lambda_group = bind(
            "source lambda resources",
            &lambda_layout,
            vec![
                (0, &uniform),
                (1, &position),
                (2, &velocity),
                (3, &predicted),
                (5, &lambdas),
                (17, &neighbors),
                (18, &neighbor_counts),
            ],
        );
        let commit_group = bind(
            "source commit resources",
            &commit_layout,
            vec![(0, &uniform), (3, &predicted), (4, &predicted_two)],
        );
        let velocity_group = bind(
            "source velocity resources",
            &velocity_layout,
            vec![
                (0, &uniform),
                (1, &position),
                (3, &predicted),
                (4, &predicted_two),
            ],
        );
        if let Some(error) = block_on(scope.pop()) {
            panic!("source stage pipeline validation failed: {error}");
        }

        let lambda_offset = 0_u64;
        let pred_after_lambda_offset = (N * 4) as u64;
        let pred_after_commit_offset = pred_after_lambda_offset + (N * 16) as u64;
        let velocity_offset = pred_after_commit_offset + (N * 16) as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source lambda/commit/velocity output"),
            size: velocity_offset + (N * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("source lambda/commit/velocity"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source lambda"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&lambda_pipeline);
            pass.set_bind_group(0, &lambda_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&lambdas, 0, &readback, lambda_offset, (N * 4) as u64);
        encoder.copy_buffer_to_buffer(
            &predicted,
            0,
            &readback,
            pred_after_lambda_offset,
            (N * 16) as u64,
        );
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source commit"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&commit_pipeline);
            pass.set_bind_group(0, &commit_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(
            &predicted,
            0,
            &readback,
            pred_after_commit_offset,
            (N * 16) as u64,
        );
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source velocity"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&velocity_pipeline);
            pass.set_bind_group(0, &velocity_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(
            &predicted_two,
            0,
            &readback,
            velocity_offset,
            (N * 16) as u64,
        );

        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait source lambda/commit/velocity");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("source stage callback")
            .expect("map source stage output");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped source stage output");
        let f32_at = |offset: usize| {
            f32::from_le_bytes(mapped[offset..offset + 4].try_into().expect("f32 readback"))
        };
        let vec4_at = |offset: usize| {
            [
                f32_at(offset),
                f32_at(offset + 4),
                f32_at(offset + 8),
                f32_at(offset + 12),
            ]
        };

        let poly6 = |r2: f32| {
            if r2 >= H * H {
                0.0
            } else {
                POLY6 * (H * H - r2).powi(3)
            }
        };
        for i in 0..N {
            let expected_lam = if i >= 2 {
                0.0
            } else {
                let j = 1 - i;
                let d = [
                    pred[i][0] - pred[j][0],
                    pred[i][1] - pred[j][1],
                    pred[i][2] - pred[j][2],
                ];
                let r2 = d.iter().map(|v| v * v).sum::<f32>();
                let r = r2.sqrt();
                let mut gsum = [0.0_f32; 3];
                let mut gsq = 0.0_f32;
                let density = poly6(0.0) + poly6(r2);
                if r < H && r >= 1.0e-6 {
                    let scale = SPIKY * (H - r) / 1.0_f32 * (H - r) / r / REST;
                    for axis in 0..3 {
                        gsum[axis] = d[axis] * scale;
                    }
                    gsq = gsum.iter().map(|v| v * v).sum::<f32>();
                }
                gsq += gsum.iter().map(|v| v * v).sum::<f32>();
                let ratio = density / REST;
                let pull = if material[i] < 0.0 { 0.0 } else { -0.012 };
                let c = (ratio - 1.0_f32).max(pull);
                -c / (gsq + EPSILON)
            };
            assert!(
                (f32_at(i * 4) - expected_lam).abs() < 1.0e-5,
                "lambda mismatch particle {i}"
            );
            let marker = vec4_at(pred_after_lambda_offset as usize + i * 16)[3];
            let expected_marker = match i {
                0 | 1 => {
                    1.0 + (poly6(0.0)
                        + poly6(
                            (0..3)
                                .map(|axis| {
                                    let d = pred[i][axis] - pred[1 - i][axis];
                                    d * d
                                })
                                .sum::<f32>(),
                        ) / REST)
                        .clamp(0.0, 0.999)
                }
                2 => pred[2][3],
                _ => pos[3][3],
            };
            assert!(
                (marker - expected_marker).abs() < 1.0e-5,
                "lambda marker mismatch particle {i}"
            );
            let committed = vec4_at(pred_after_commit_offset as usize + i * 16);
            for c in 0..4 {
                assert!(
                    (committed[c] - pred2[i][c]).abs() < 1.0e-6,
                    "commit mismatch particle {i} component {c}"
                );
            }
            let expected_v = if pred2[i][3] < 0.5 || pos[i][3] < 0.5 {
                [0.0; 4]
            } else {
                [
                    (pred2[i][0] - pos[i][0]) / DT,
                    (pred2[i][1] - pos[i][1]) / DT,
                    (pred2[i][2] - pos[i][2]) / DT,
                    pred2[i][3],
                ]
            };
            let actual_v = vec4_at(velocity_offset as usize + i * 16);
            for c in 0..4 {
                assert!(
                    (actual_v[c] - expected_v[c]).abs() < 1.0e-6,
                    "velocity mismatch particle {i} component {c}"
                );
            }
        }
        drop(mapped);
        readback.unmap();
        eprintln!(
            "Source sim.lambda -> sim.commit -> sim.velocity: {} ({:?}, {:?}); CPU lambda oracle, inactive/sleeping-lava markers and full vec4 commit/velocity passed",
            info.name, info.device_type, info.backend
        );
    }

    #[test]
    fn source_pbf_delta_matches_cpu_oracle_and_voxel_body_fixtures_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Source delta adapter fixture skipped: {error}");
                return;
            }
        };
        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        eprintln!(
            "Source sim.delta adapter limits: backend={:?}, storage_buffers_per_stage={}",
            info.backend, adapter_limits.max_storage_buffers_per_shader_stage
        );
        assert!(
            adapter_limits.max_storage_buffers_per_shader_stage >= 9,
            "the original sim.delta ABI requires nine storage buffers in one compute stage"
        );
        let mut required_limits = wgpu::Limits::default();
        required_limits.max_storage_buffers_per_shader_stage = 9;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 original source sim.delta adapter test"),
            required_features: wgpu::Features::empty(),
            required_limits,
            ..Default::default()
        }))
        .expect("request source delta adapter device");

        const N: usize = 52;
        const DIM: usize = 32;
        const VOXEL_COUNT: usize = DIM * DIM * DIM;
        const SHAPE_WORDS: usize = 128;
        const NEIGHBOR_STRIDE: usize = REFERENCE_MAX_NEIGHBORS;
        const H: f32 = 0.1125;
        const REST: f32 = 1.0;
        const RADIUS: f32 = 0.03125;
        const POLY6: f32 = 0.5;
        const SPIKY: f32 = 8.0;
        const SCORR: f32 = 0.001;
        const SCORR_REFERENCE: f32 = 1.0;
        const SEED: u32 = 7;

        let mut sim = make_anisotropy_params();
        sim[0..4].copy_from_slice(&(N as u32).to_le_bytes());
        sim[4..8].copy_from_slice(&HASH_MASK.to_le_bytes());
        sim[8..12].copy_from_slice(&(REFERENCE_BUCKET_CAPACITY as u32).to_le_bytes());
        sim[12..16].copy_from_slice(&SEED.to_le_bytes());
        for axis in 0..3 {
            sim[16 + axis * 4..20 + axis * 4].copy_from_slice(&(DIM as i32).to_le_bytes());
            sim[32 + axis * 4..36 + axis * 4].copy_from_slice(&0_i32.to_le_bytes());
        }
        for (offset, value) in [
            (44, 0_i32.to_le_bytes()),
            (48, (1.0_f32 / 60.0).to_le_bytes()),
            (52, H.to_le_bytes()),
            (56, REST.to_le_bytes()),
            (60, 0.01_f32.to_le_bytes()),
            (64, RADIUS.to_le_bytes()),
            (68, 0.0_f32.to_le_bytes()),
            (72, SCORR.to_le_bytes()),
            (76, SCORR_REFERENCE.to_le_bytes()),
            (80, POLY6.to_le_bytes()),
            (84, SPIKY.to_le_bytes()),
        ] {
            sim[offset..offset + 4].copy_from_slice(&value);
        }

        let mut initial_positions = vec![[10.10, 10.10, 10.10, 1.0]; N];
        initial_positions[2] = [10.16, 10.10, 10.10, 1.0];
        initial_positions[6] = [10.16, 10.10, 10.10, 1.0];
        initial_positions[8] = [10.16, 10.10, 10.10, 1.0];
        initial_positions[10] = [10.16, 10.10, 10.10, 1.0];
        // Last in-bounds cell and the exact upper exclusive region face.
        initial_positions[47] = [31.5, 10.10, 10.10, 1.0];
        initial_positions[48] = [32.0, 10.10, 10.10, 1.0];
        initial_positions[49] = [10.20, 10.10, 10.10, 0.25];
        initial_positions[50] = [10.22, 10.10, 10.10, 1.0];
        // An active particle below the lower collision-region face.
        initial_positions[51] = [-1.0, 10.10, 10.10, 1.0];
        let initial_predicted = initial_positions.clone();

        let mut materials = vec![0.0; N];
        materials[2] = -0.01;
        materials[50] = 450.5;
        let mut lambda_values = vec![0.0; N];
        lambda_values[0] = 0.0;
        lambda_values[2] = 1.0;
        lambda_values[6] = 0.5; // below the 0.6-radius clamp
        let pair_gradient = SPIKY * (H - 0.06_f32).powi(2);
        let clamp_distance = RADIUS * 0.6;
        lambda_values[8] = clamp_distance / pair_gradient; // at the clamp, within f32 rounding
        lambda_values[10] = (clamp_distance * 1.25) / pair_gradient; // above the clamp

        let mut neighbor_lists = vec![Vec::<u32>::new(); N];
        // Source MAX_NEIGHBORS boundary: one particle consumes all 48 ordered
        // slots. Several neighbors are coincident to exercise deterministic jitter.
        neighbor_lists[0] = (1..=48).map(|index| index as u32).collect();
        neighbor_lists[6] = vec![7];
        neighbor_lists[8] = vec![9];
        neighbor_lists[10] = vec![11];

        let mut position_bytes = Vec::with_capacity(N * 16);
        let mut velocity_bytes = Vec::with_capacity(N * 16);
        let mut predicted_bytes = Vec::with_capacity(N * 16);
        let predicted_two_bytes = vec![0_u8; N * 16];
        let mut lambda_bytes = Vec::with_capacity(N * 4);
        let mut neighbor_bytes = Vec::with_capacity(N * NEIGHBOR_STRIDE * 4);
        let mut neighbor_count_bytes = Vec::with_capacity(N * 4);
        for index in 0..N {
            append_vec4(&mut position_bytes, initial_positions[index]);
            append_vec4(&mut velocity_bytes, [0.0, 0.0, 0.0, materials[index]]);
            append_vec4(&mut predicted_bytes, initial_predicted[index]);
            append_f32(&mut lambda_bytes, lambda_values[index]);
            append_u32(
                &mut neighbor_count_bytes,
                neighbor_lists[index].len() as u32,
            );
            for slot in 0..NEIGHBOR_STRIDE {
                append_u32(
                    &mut neighbor_bytes,
                    neighbor_lists[index].get(slot).copied().unwrap_or(u32::MAX),
                );
            }
        }

        let voxel_words = vec![0_u32; VOXEL_COUNT + SHAPE_WORDS];
        let body_bytes = vec![0_u8; 32 * 48];
        let make_buffer = |label: &'static str, contents: &[u8], usage: wgpu::BufferUsages| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let sim_buffer = make_buffer(
            "source delta Sim 160B",
            &sim,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let storage_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let position = make_buffer("source delta pos", &position_bytes, storage_usage);
        let velocity = make_buffer("source delta vel", &velocity_bytes, storage_usage);
        let predicted = make_buffer("source delta pred", &predicted_bytes, storage_usage);
        let predicted_two = make_buffer("source delta pred2", &predicted_two_bytes, storage_usage);
        let lambdas = make_buffer("source delta lam", &lambda_bytes, storage_usage);
        let neighbors = make_buffer("source delta nbr", &neighbor_bytes, storage_usage);
        let neighbor_counts = make_buffer(
            "source delta nbrCount",
            &neighbor_count_bytes,
            storage_usage,
        );
        let voxel_bytes = voxel_words
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        let voxels = make_buffer(
            "source delta voxel words and shape table",
            &voxel_bytes,
            storage_usage,
        );
        let bodies = make_buffer("source delta 32 Body records", &body_bytes, storage_usage);

        let uniform_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(160),
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("original sim.delta sparse ABI [0,1,2,3,4,5,8,12,17,18]"),
            entries: &[
                uniform_entry,
                storage_layout_entry(1, false, (N * 16) as u64),
                storage_layout_entry(2, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(4, false, (N * 16) as u64),
                storage_layout_entry(5, false, (N * 4) as u64),
                storage_layout_entry(8, true, ((VOXEL_COUNT + SHAPE_WORDS) * 4) as u64),
                storage_layout_entry(12, true, 48),
                storage_layout_entry(17, false, 4),
                storage_layout_entry(18, false, 4),
            ],
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("original source sim.delta WGSL translation"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../assets/shaders/liquid_source_pbf.wgsl").into(),
            ),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source sim.delta pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("source sim.delta"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("sim_delta"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source sim.delta resources"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: position.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: predicted_two.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: lambdas.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: voxels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: bodies.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: neighbors.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: neighbor_counts.as_entire_binding(),
                },
            ],
        });
        if let Some(error) = block_on(scope.pop()) {
            panic!("wgpu rejected original sim.delta ABI or pipeline: {error}");
        }

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source sim.delta readback"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let dispatch_readback = || {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("source sim.delta dispatch"),
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("source sim.delta"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&predicted_two, 0, &readback, 0, (N * 16) as u64);
            let submission = queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            let (sender, receiver) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .expect("wait for source sim.delta");
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("source sim.delta readback callback")
                .expect("map source sim.delta outputs");
            let mapped = slice
                .get_mapped_range()
                .expect("mapped source delta readback");
            let outputs = (0..N)
                .map(|index| {
                    let offset = index * 16;
                    [
                        f32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap()),
                        f32::from_le_bytes(mapped[offset + 4..offset + 8].try_into().unwrap()),
                        f32::from_le_bytes(mapped[offset + 8..offset + 12].try_into().unwrap()),
                        f32::from_le_bytes(mapped[offset + 12..offset + 16].try_into().unwrap()),
                    ]
                })
                .collect::<Vec<_>>();
            drop(mapped);
            readback.unmap();
            outputs
        };

        // CPU oracle for the original neighbor correction, including the
        // near-coincident deterministic jitter branch and correction clamp.
        let random3 = |seed: u32| {
            let mut state = seed
                .wrapping_mul(747_796_405)
                .wrapping_add(SEED.wrapping_mul(2_891_336_453))
                .wrapping_add(12_345);
            state ^= state >> 16;
            state = state.wrapping_mul(2_246_822_519);
            state ^= state >> 13;
            state = state.wrapping_mul(3_266_489_917);
            state ^= state >> 16;
            let b = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let c = b.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            [
                (state >> 8) as f32 / 16_777_216.0,
                (b >> 8) as f32 / 16_777_216.0,
                (c >> 8) as f32 / 16_777_216.0,
            ]
        };
        let poly6 = |r2: f32| {
            if r2 >= H * H {
                0.0
            } else {
                let difference = H * H - r2;
                ((POLY6 * difference) * difference) * difference
            }
        };
        let mut oracle_outputs = Vec::with_capacity(N);
        let mut maximum_correction = 0.0_f32;
        for particle in 0..N {
            let current = initial_predicted[particle];
            if current[3] < 0.5 || particle == 50 || particle == 51 {
                // Inactive, sleeping-lava, and outside-region inputs are source
                // pass-through cases; the active particle 1 has zero neighbors.
                oracle_outputs.push(current);
                continue;
            }

            let mut delta = [0.0_f32; 3];
            for other in neighbor_lists[particle].iter().copied() {
                let other = other as usize;
                let separation = [
                    current[0] - initial_predicted[other][0],
                    current[1] - initial_predicted[other][1],
                    current[2] - initial_predicted[other][2],
                ];
                let distance_squared = separation.iter().map(|value| value * value).sum::<f32>();
                if distance_squared >= H * H {
                    continue;
                }
                if distance_squared < 1.0e-10 {
                    let jitter = random3((particle as u32) ^ ((other as u32) * 7919));
                    for axis in 0..3 {
                        delta[axis] += (jitter[axis] - 0.5) * ((0.02 * H) * REST);
                    }
                    continue;
                }

                let weighted = poly6(distance_squared) * SCORR_REFERENCE;
                let artificial_pressure = (((-SCORR * weighted) * weighted) * weighted) * weighted;
                let distance = distance_squared.sqrt();
                let gradient_scale = (SPIKY * (H - distance) * (H - distance)) / distance;
                for axis in 0..3 {
                    let gradient = gradient_scale * separation[axis];
                    delta[axis] +=
                        (lambda_values[particle] + lambda_values[other] + artificial_pressure)
                            * gradient;
                }
            }
            for component in &mut delta {
                *component /= REST;
            }
            let correction_length = delta.iter().map(|value| value * value).sum::<f32>().sqrt();
            let maximum = RADIUS * 0.6;
            if correction_length > maximum {
                let scale = maximum / correction_length;
                for component in &mut delta {
                    *component *= scale;
                }
            }
            maximum_correction =
                maximum_correction.max(delta.iter().map(|value| value * value).sum::<f32>().sqrt());
            oracle_outputs.push([
                current[0] + delta[0],
                current[1] + delta[1],
                current[2] + delta[2],
                current[3],
            ]);
        }

        let first_outputs = dispatch_readback();
        for particle in 0..N {
            for component in 0..4 {
                assert!(
                    (first_outputs[particle][component] - oracle_outputs[particle][component])
                        .abs()
                        < 2.0e-5,
                    "source delta CPU oracle mismatch particle {particle} component {component}: GPU={} CPU={}",
                    first_outputs[particle][component],
                    oracle_outputs[particle][component]
                );
            }
        }
        assert!(
            maximum_correction > RADIUS * 0.59,
            "fixture should exercise the source 0.6-radius correction clamp"
        );
        let correction_length = |particle: usize| {
            let before = initial_predicted[particle];
            let after = first_outputs[particle];
            ((after[0] - before[0]).powi(2)
                + (after[1] - before[1]).powi(2)
                + (after[2] - before[2]).powi(2))
            .sqrt()
        };
        let below_clamp = correction_length(6);
        assert!(below_clamp > 0.0 && below_clamp < RADIUS * 0.59);
        let at_clamp = correction_length(8);
        assert!(
            (at_clamp - RADIUS * 0.6).abs() < 2.0e-5,
            "source correction at the clamp boundary: {at_clamp}"
        );
        let above_clamp = correction_length(10);
        assert!(
            (above_clamp - RADIUS * 0.6).abs() < 2.0e-5,
            "source correction above the clamp must be capped: {above_clamp}"
        );
        assert_eq!(
            dispatch_readback(),
            first_outputs,
            "coincident-particle jitter and the complete delta stage must be deterministic for identical inputs"
        );
        assert_eq!(
            first_outputs[1], initial_predicted[1],
            "active zero-neighbor particle copied through"
        );
        assert_eq!(
            first_outputs[47], initial_predicted[47],
            "last in-bounds collision-region cell remains readable and unchanged in air"
        );
        assert_eq!(
            first_outputs[48], initial_predicted[48],
            "exact upper-exclusive collision-region face reads as out of region"
        );
        assert_eq!(
            first_outputs[49], initial_predicted[49],
            "inactive particle copied through"
        );
        assert_eq!(
            first_outputs[50], initial_predicted[50],
            "sleeping lava copied through"
        );
        assert_eq!(
            first_outputs[51], initial_predicted[51],
            "active particle below the lower collision-region face copies through"
        );
        assert_eq!(
            first_outputs[0][3].to_bits(),
            initial_predicted[0][3].to_bits(),
            "48-neighbor correction must preserve its activity marker exactly"
        );

        // A source shape ID of one selects the first 128-word shape payload.
        // Only subcolumn (x=4,z=1) contains [0,32), all other columns are empty.
        // A sweep from x=11.15 to x=11.40 must stop at the left face of that
        // 1/16-wide occupied subcolumn, offset by particle radius and epsilon.
        let mut shape_words = vec![0_u32; VOXEL_COUNT + SHAPE_WORDS];
        let block_index = ((10 * DIM + 10) * DIM) + 11;
        shape_words[block_index] = 1u32 << 18;
        shape_words[VOXEL_COUNT + 10] = 0x0000_2000;
        let shape_bytes = shape_words
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        queue.write_buffer(&voxels, 0, &shape_bytes);
        queue.write_buffer(&sim_buffer, 44, &0_i32.to_le_bytes());
        let mut shape_positions = vec![[11.30, 10.10, 10.10, 0.25]; N];
        shape_positions[0] = [11.15, 10.10, 10.10, 1.0];
        let mut shape_predicted = shape_positions.clone();
        shape_predicted[0] = [11.40, 10.10, 10.10, 1.0];
        let mut shape_position_bytes = Vec::new();
        let mut shape_predicted_bytes = Vec::new();
        for index in 0..N {
            append_vec4(&mut shape_position_bytes, shape_positions[index]);
            append_vec4(&mut shape_predicted_bytes, shape_predicted[index]);
        }
        queue.write_buffer(&position, 0, &shape_position_bytes);
        queue.write_buffer(&predicted, 0, &shape_predicted_bytes);
        queue.write_buffer(&lambdas, 0, &vec![0_u8; N * 4]);
        queue.write_buffer(&neighbor_counts, 0, &vec![0_u8; N * 4]);
        queue.write_buffer(&neighbors, 0, &vec![0_u8; N * NEIGHBOR_STRIDE * 4]);
        let shaped_outputs = dispatch_readback();
        assert!(
            (shaped_outputs[0][0] - 11.21825).abs() < 2.0e-5,
            "source 16x16 shape sweep must stop at x=11.21825, got {}",
            shaped_outputs[0][0]
        );
        assert!((shaped_outputs[0][1] - 10.10).abs() < 2.0e-5);
        assert!((shaped_outputs[0][2] - 10.10).abs() < 2.0e-5);

        // Column 20 is (x-subcolumn 4, z-subcolumn 1). Its packed interval
        // [3,4) exercises exact 1/32 vertical quantization and half-open faces.
        // Column 21 has the same interval; adjacent z-column 2 remains empty.
        shape_words[VOXEL_COUNT + 10] = 0x0403_0403;
        let edge_shape_bytes = shape_words
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        queue.write_buffer(&voxels, 0, &edge_shape_bytes);
        let mut edge_positions = vec![[11.30, 10.10, 10.10, 0.25]; N];
        let mut edge_predicted = edge_positions.clone();
        for index in 0..5 {
            edge_positions[index][3] = 1.0;
            edge_predicted[index][3] = 1.0;
            edge_positions[index][0] = 11.15;
            edge_predicted[index][0] = 11.40;
        }
        // Vertical lower edge is inclusive, and the upper edge is exclusive.
        edge_positions[0][1] = 10.0 + 3.0 / 32.0;
        edge_positions[1][1] = 10.0 + 4.0 / 32.0 - 0.0001;
        edge_positions[2][1] = 10.0 + 4.0 / 32.0;
        // Horizontal z column lower edge is inclusive; upper edge selects the
        // adjacent empty column. These are exact 1/16 boundaries.
        edge_positions[3][1] = 10.0 + 3.5 / 32.0;
        edge_positions[3][2] = 10.0 + 1.0 / 16.0;
        edge_positions[4][1] = 10.0 + 3.5 / 32.0;
        edge_positions[4][2] = 10.0 + 2.0 / 16.0;
        for index in 0..N {
            edge_predicted[index][1] = edge_positions[index][1];
            edge_predicted[index][2] = edge_positions[index][2];
        }
        let mut edge_position_bytes = Vec::new();
        let mut edge_predicted_bytes = Vec::new();
        for index in 0..N {
            append_vec4(&mut edge_position_bytes, edge_positions[index]);
            append_vec4(&mut edge_predicted_bytes, edge_predicted[index]);
        }
        queue.write_buffer(&position, 0, &edge_position_bytes);
        queue.write_buffer(&predicted, 0, &edge_predicted_bytes);
        let edge_outputs = dispatch_readback();
        for index in [0, 1, 3] {
            assert!(
                (edge_outputs[index][0] - 11.21825).abs() < 2.0e-5,
                "source shape interval/column lower boundary should collide for particle {index}: {}",
                edge_outputs[index][0]
            );
        }
        for index in [2, 4] {
            assert!(
                (edge_outputs[index][0] - 11.40).abs() < 2.0e-5,
                "source upper-exclusive or adjacent-column boundary should pass for particle {index}: {}",
                edge_outputs[index][0]
            );
        }

        // Collision-region origin is a signed absolute grid coordinate, not
        // an implicit zero-origin chunk. Exercise large positive and negative
        // anchors while keeping a solid at local voxel [1,1,1]. This validates
        // the source floor(world_position) - Sim.origin addressing path.
        let mut anchor_voxels = vec![0_u32; VOXEL_COUNT + SHAPE_WORDS];
        let anchor_voxel_index = ((1 * DIM + 1) * DIM) + 1;
        anchor_voxels[anchor_voxel_index] = 1u32;
        let anchor_voxel_bytes = anchor_voxels
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        queue.write_buffer(&voxels, 0, &anchor_voxel_bytes);
        for anchor in [
            [-1_000_000_i32, -64_i32, 1_000_000_i32],
            [1_000_000_i32, 128_i32, -1_000_000_i32],
        ] {
            let mut anchor_bytes = Vec::new();
            for component in anchor {
                append_u32(&mut anchor_bytes, component as u32);
            }
            queue.write_buffer(&sim_buffer, 32, &anchor_bytes);
            queue.write_buffer(&sim_buffer, 44, &0_i32.to_le_bytes());

            let mut anchor_positions = vec![
                [
                    anchor[0] as f32 + 1.5,
                    anchor[1] as f32 + 1.5,
                    anchor[2] as f32 + 1.5,
                    0.25,
                ];
                N
            ];
            anchor_positions[0][3] = 1.0;
            let mut anchor_position_bytes = Vec::new();
            for record in anchor_positions {
                append_vec4(&mut anchor_position_bytes, record);
            }
            queue.write_buffer(&position, 0, &anchor_position_bytes);
            queue.write_buffer(&predicted, 0, &anchor_position_bytes);
            queue.write_buffer(&lambdas, 0, &vec![0_u8; N * 4]);
            queue.write_buffer(&neighbor_counts, 0, &vec![0_u8; N * 4]);
            queue.write_buffer(&neighbors, 0, &vec![0_u8; N * NEIGHBOR_STRIDE * 4]);
            let anchor_outputs = dispatch_readback();
            assert!(
                (anchor_outputs[0][1] - (anchor[1] as f32 + 2.03175)).abs() < 3.0e-4,
                "source voxel address at signed large anchor {anchor:?}: got {}, expected {}",
                anchor_outputs[0][1],
                anchor[1] as f32 + 2.03175
            );
            assert_eq!(
                anchor_outputs[1][3], 0.25,
                "inactive marker must be preserved at signed large anchor {anchor:?}"
            );
        }

        // Restore zero collision anchor before the dynamic body proxy fixture.
        queue.write_buffer(&sim_buffer, 32, &[0_u8; 12]);
        let mut anchor_clear_positions = vec![[10.30, 10.10, 10.10, 0.25]; N];
        anchor_clear_positions[0] = [10.10, 10.10, 10.10, 1.0];
        let mut anchor_clear_bytes = Vec::new();
        for record in anchor_clear_positions {
            append_vec4(&mut anchor_clear_bytes, record);
        }
        queue.write_buffer(&position, 0, &anchor_clear_bytes);
        queue.write_buffer(&predicted, 0, &anchor_clear_bytes);

        // Dynamic body proxy uses the original 48-byte (lo,hi,velocity) record.
        // The particle is equidistant from the -X/-Y/-Z faces; source ordering
        // selects -X, then performs the same voxel sweep from the old position.
        queue.write_buffer(&voxels, 0, &vec![0_u8; (VOXEL_COUNT + SHAPE_WORDS) * 4]);
        let body_count = 1_i32.to_le_bytes();
        queue.write_buffer(&sim_buffer, 44, &body_count);
        let mut body_record = Vec::new();
        append_vec4(&mut body_record, [10.0, 10.0, 10.0, 0.0]);
        append_vec4(&mut body_record, [10.4, 10.4, 10.4, 0.0]);
        append_vec4(&mut body_record, [0.0, 0.0, 0.0, 0.0]);
        let mut all_body_records = body_record;
        all_body_records.resize(32 * 48, 0);
        queue.write_buffer(&bodies, 0, &all_body_records);
        let mut body_positions = vec![[10.30, 10.10, 10.10, 0.25]; N];
        body_positions[0] = [10.10, 10.10, 10.10, 1.0];
        // Strict AABB interior tests: a particle exactly on the expanded low-X
        // boundary is not pushed by the source body resolver.
        body_positions[1] = [10.0 - RADIUS, 10.10, 10.10, 1.0];
        let mut body_position_bytes = Vec::new();
        for record in body_positions {
            append_vec4(&mut body_position_bytes, record);
        }
        queue.write_buffer(&position, 0, &body_position_bytes);
        queue.write_buffer(&predicted, 0, &body_position_bytes);
        let body_outputs = dispatch_readback();
        assert!(
            (body_outputs[0][0] - (10.0 - RADIUS)).abs() < 2.0e-5,
            "source body push should choose the -X face first, got {}",
            body_outputs[0][0]
        );
        assert!((body_outputs[0][1] - 10.10).abs() < 2.0e-5);
        assert!((body_outputs[0][2] - 10.10).abs() < 2.0e-5);
        assert_eq!(
            body_outputs[1],
            [10.0 - RADIUS, 10.10, 10.10, 1.0],
            "source body AABB uses strict interior bounds"
        );

        // Exercise the full 32-record source bound and the final record index.
        // The first 31 AABBs are remote; record 31 contains particle zero. Its
        // 48-byte body velocity vector is populated, although sim.delta itself
        // consumes only lo/hi for positional resolution.
        let mut max_body_records = Vec::with_capacity(32 * 48);
        for body_index in 0..32 {
            let (low, high) = if body_index == 31 {
                ([10.0, 10.0, 10.0, 0.0], [10.4, 10.4, 10.4, 0.0])
            } else {
                let x = 20.0 + body_index as f32;
                ([x, 20.0, 20.0, 0.0], [x + 0.5, 20.5, 20.5, 0.0])
            };
            append_vec4(&mut max_body_records, low);
            append_vec4(&mut max_body_records, high);
            append_vec4(
                &mut max_body_records,
                [body_index as f32, 0.0, -(body_index as f32), 0.0],
            );
        }
        queue.write_buffer(&bodies, 0, &max_body_records);
        queue.write_buffer(&sim_buffer, 44, &32_i32.to_le_bytes());
        let max_body_outputs = dispatch_readback();
        assert!(
            (max_body_outputs[0][0] - (10.0 - RADIUS)).abs() < 2.0e-5,
            "source body_count=32 must consume record 31 in order"
        );
        assert_eq!(
            max_body_outputs[1],
            [10.0 - RADIUS, 10.10, 10.10, 1.0],
            "strict AABB boundary remains unchanged with max body count"
        );

        // Move the proxy AABB before the next dispatch and move the test
        // particle into the translated box. Delta must consume the newest
        // body record, not retain a cached/static AABB from the prior pass.
        let mut moved_body_records = Vec::new();
        append_vec4(&mut moved_body_records, [10.25, 9.0, 9.0, 0.0]);
        append_vec4(&mut moved_body_records, [10.65, 11.0, 11.0, 0.0]);
        append_vec4(&mut moved_body_records, [0.25, 0.0, 0.0, 0.0]);
        queue.write_buffer(&bodies, 0, &moved_body_records);
        queue.write_buffer(&sim_buffer, 44, &1_i32.to_le_bytes());
        let mut moved_proxy_positions = vec![[10.30, 10.10, 10.10, 0.25]; N];
        moved_proxy_positions[0] = [10.35, 10.10, 10.10, 1.0];
        let mut moved_proxy_bytes = Vec::new();
        for record in moved_proxy_positions {
            append_vec4(&mut moved_proxy_bytes, record);
        }
        queue.write_buffer(&position, 0, &moved_proxy_bytes);
        queue.write_buffer(&predicted, 0, &moved_proxy_bytes);
        let moved_proxy_outputs = dispatch_readback();
        assert!(
            (moved_proxy_outputs[0][0] - (10.25 - RADIUS)).abs() < 2.0e-5,
            "updated dynamic body AABB must push the particle to its translated low-X face: got {}",
            moved_proxy_outputs[0][0]
        );

        eprintln!(
            "Original sim.delta: {} ({:?}, {:?}); 48-neighbor/zero-neighbor CPU oracle, deterministic jitter, 0.6-radius clamp, inactive/sleeping/region gates, shape sweep, body counts 0/1/32 and updated proxy AABB passed",
            info.name, info.device_type, info.backend
        );
    }

    #[test]
    fn source_predict_lava_codec_helpers_match_cpu_oracle_on_adapter() {
        const N: usize = 5;
        const DT: f32 = 0.1;

        let instance = smoke_instance();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .expect("source predict codec test adapter");
        let info = adapter.get_info();
        let limits = adapter.limits();
        assert!(
            limits.max_storage_buffers_per_shader_stage >= 2,
            "adapter cannot bind the two source predict codec storage buffers"
        );
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 source sim.predict lava codec helper slice"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request source predict codec device");

        fn lava_mark(plate: u32, rest: u32, layer: u32, heat: f32) -> f32 {
            let bits = (plate & 31) | (rest.min(7) << 5) | (layer.min(3) << 8);
            (2.0 + (bits as f32 * 2.0)) + heat.clamp(0.0, 1.0)
        }
        let inputs = [
            [0.61, 0.12, -0.2, 0.0],
            [0.61, 0.12, -0.2, -0.01],
            [0.37, 0.0, 0.0, lava_mark(3, 0, 1, 0.63)],
            [0.82, 0.25, 0.0, lava_mark(21, 7, 3, 0.37)],
            [0.05, 0.70, 0.0, lava_mark(31, 4, 0, 0.205)],
        ];
        let mut velocity_bytes = Vec::with_capacity(N * 16);
        for input in inputs {
            append_vec4(&mut velocity_bytes, input);
        }
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict codec input marks and cooling controls"),
            contents: &velocity_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });

        let mut sim_bytes = make_anisotropy_params();
        assert_eq!(sim_bytes.len(), 160);
        sim_bytes[0..4].copy_from_slice(&(N as u32).to_le_bytes());
        sim_bytes[48..52].copy_from_slice(&DT.to_le_bytes());
        let sim_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict 160-byte Sim codec probe"),
            contents: &sim_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let predicted = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict codec output"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict codec readback"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source predict lava codec helper probe subset [0,2,3]"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_layout_entry(2, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source predict lava codec helper probe bindings"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source sim.predict lava mark/cooling helper slice"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../../assets/shaders/liquid_source_predict.wgsl"
            ))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source predict codec helper pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("source predict lava codec probe"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("source_predict_lava_codec_probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("source predict codec dispatch"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source predict codec probe pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&predicted, 0, &readback, 0, (N * 16) as u64);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for source predict codec probe");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("source predict codec map callback")
            .expect("map source predict codec readback");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped source predict codec");
        let mut gpu = [[0.0_f32; 4]; N];
        for (index, output) in gpu.iter_mut().enumerate() {
            for (component, value) in output.iter_mut().enumerate() {
                let offset = index * 16 + component * 4;
                *value = f32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
            }
        }
        drop(mapped);
        readback.unmap();

        let bits = |mark: f32| (((mark - 2.0) * 0.5).floor().max(0.0)) as u32;
        let plate = |mark: f32| (bits(mark) & 31) as f32;
        let rest = |mark: f32| (bits(mark) >> 5) & 7;
        let layer = |mark: f32| (bits(mark) >> 8) & 3;
        let heat = |mark: f32| (mark - 2.0) - (bits(mark) as f32 * 2.0);
        let asleep = |mark: f32| mark >= 1.5 && rest(mark) == 7;
        let woken = |mark: f32| lava_mark(plate(mark) as u32, 0, layer(mark), heat(mark));
        let cooled = |value: [f32; 4]| {
            let input_heat = heat(value[3]);
            let odd = value[0];
            let stirred = value[1];
            let bare = if layer(value[3]) == 3 { 1.0 } else { 0.0 };
            let crust = 0.26 + (1.0 - 0.26) * odd;
            let fract = odd * 7.31 - (odd * 7.31).floor();
            let cools =
                (bare * (1.0 - stirred)) * (0.3 + (0.5 * fract)) * (input_heat - crust).max(0.0);
            let smooth = if bare <= 0.0 {
                0.0
            } else if bare >= 0.5 {
                1.0
            } else {
                let t = bare / 0.5;
                t * t * (3.0 - 2.0 * t)
            };
            let warms = (((1.0 - smooth) * 0.5) + (stirred * 2.5)) * (1.0 - input_heat);
            (input_heat + ((warms - cools) * DT)).max(0.22)
        };
        let expected = inputs.map(|input| {
            let mark = input[3];
            if mark >= 1.5 {
                [
                    lava_mark(plate(mark) as u32, rest(mark), layer(mark), heat(mark)),
                    woken(mark),
                    cooled(input),
                    if asleep(mark) { 1.0 } else { 0.0 },
                ]
            } else {
                [
                    mark,
                    if input[2] < 0.0 {
                        -0.5_f32.max(0.002)
                    } else {
                        0.5
                    },
                    if mark < 0.0 { 1.0 } else { 0.0 },
                    0.0,
                ]
            }
        });
        for index in 0..N {
            for component in 0..4 {
                assert!(
                    (gpu[index][component] - expected[index][component]).abs() < 3.0e-5,
                    "source predict codec CPU oracle mismatch at [{index}][{component}]: GPU={} CPU={}",
                    gpu[index][component],
                    expected[index][component]
                );
            }
        }
        assert_eq!(gpu[0][1], -0.5, "water retains sheet state when marked");
        assert_eq!(
            gpu[1][2], 1.0,
            "negative marker is classified as sheet water"
        );
        assert_eq!(gpu[3][3], 1.0, "LAVA_ASLEEP rest state decodes exactly");
        assert_eq!(gpu[2][3], 0.0, "awake lava does not decode as sleeping");

        eprintln!(
            "Source sim.predict helper slice: {} ({:?}, {:?}); water/sheet sign, lava bitfield decode/encode, wake mark, asleep predicate and cooling CPU oracle passed",
            info.name, info.device_type, info.backend
        );
    }

    #[test]
    fn source_predict_lava_wake_precedence_matches_cpu_oracle_on_adapter() {
        const N: usize = 3;
        const BODY_CAPACITY: usize = 32;
        const BODY_STRIDE: usize = 48;
        const RADIUS: f32 = 0.03125;

        let instance = smoke_instance();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .expect("source predict wake test adapter");
        let info = adapter.get_info();
        let limits = adapter.limits();
        assert!(
            limits.max_storage_buffers_per_shader_stage >= 4,
            "source predict wake probe requires four storage buffers"
        );
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 source sim.predict lava wake precedence slice"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request source predict wake device");

        fn lava_mark(plate: u32, rest: u32, layer: u32, heat: f32) -> f32 {
            let bits = (plate & 31) | (rest.min(7) << 5) | (layer.min(3) << 8);
            (2.0 + (bits as f32 * 2.0)) + heat.clamp(0.0, 1.0)
        }

        let sleeping_mark = lava_mark(3, 7, 1, 0.63);
        let mut sim_bytes = make_anisotropy_params();
        assert_eq!(sim_bytes.len(), 160);
        sim_bytes[0..4].copy_from_slice(&(N as u32).to_le_bytes());
        for axis in 0..3 {
            sim_bytes[16 + axis * 4..20 + axis * 4].copy_from_slice(&32_i32.to_le_bytes());
            sim_bytes[32 + axis * 4..36 + axis * 4].copy_from_slice(&0_i32.to_le_bytes());
        }
        sim_bytes[64..68].copy_from_slice(&RADIUS.to_le_bytes());
        let sim_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict wake probe Sim 160B"),
            contents: &sim_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let positions = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict wake probe positions"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut velocity_bytes = Vec::with_capacity(N * 16);
        for _ in 0..N {
            append_vec4(&mut velocity_bytes, [0.0, 0.0, 0.0, sleeping_mark]);
        }
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict sleeping lava velocity/material marks"),
            contents: &velocity_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let predicted = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict wake probe result"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let body_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict 32 x 48-byte Body array"),
            size: (BODY_CAPACITY * BODY_STRIDE) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict wake probe readback"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source predict wake branch sparse probe [0,1,2,3,12]"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_layout_entry(1, false, (N * 16) as u64),
                storage_layout_entry(2, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(12, true, (BODY_CAPACITY * BODY_STRIDE) as u64),
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source predict wake branch bindings"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: body_buffer.as_entire_binding(),
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source sim.predict wake precedence helper slice"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../../assets/shaders/liquid_source_predict.wgsl"
            ))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source predict wake helper pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("source sim.predict wake precedence probe"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("source_predict_wake_probe"),
            compilation_options: Default::default(),
            cache: None,
        });

        let run_case = |control_flags: i32,
                        sphere: [f32; 4],
                        input_positions: [[f32; 4]; N],
                        body_records: &[([f32; 4], [f32; 4], [f32; 4])]| {
            assert!(body_records.len() <= BODY_CAPACITY);
            let mut sim_case = sim_bytes.clone();
            sim_case[44..48].copy_from_slice(&(body_records.len() as i32).to_le_bytes());
            sim_case[124..128].copy_from_slice(&control_flags.to_le_bytes());
            for (component, value) in sphere.iter().enumerate() {
                let offset = 144 + component * 4;
                sim_case[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
            queue.write_buffer(&sim_buffer, 0, &sim_case);

            let mut position_bytes = Vec::with_capacity(N * 16);
            for position in input_positions {
                append_vec4(&mut position_bytes, position);
            }
            queue.write_buffer(&positions, 0, &position_bytes);

            let mut body_bytes = Vec::with_capacity(BODY_CAPACITY * BODY_STRIDE);
            for (lo, hi, velocity) in body_records {
                append_vec4(&mut body_bytes, *lo);
                append_vec4(&mut body_bytes, *hi);
                append_vec4(&mut body_bytes, *velocity);
            }
            body_bytes.resize(BODY_CAPACITY * BODY_STRIDE, 0);
            queue.write_buffer(&body_buffer, 0, &body_bytes);

            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("source predict wake probe encoder"),
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("source predict wake probe pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&predicted, 0, &readback, 0, (N * 16) as u64);
            let submission = queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            let (sender, receiver) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(30)),
                })
                .expect("wait for source predict wake probe");
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("source predict wake map callback")
                .expect("map source predict wake readback");
            let mapped = slice
                .get_mapped_range()
                .expect("mapped source predict wake readback");
            let mut outputs = [[0.0_f32; 4]; N];
            for (index, output) in outputs.iter_mut().enumerate() {
                for (component, value) in output.iter_mut().enumerate() {
                    let offset = index * 16 + component * 4;
                    *value = f32::from_le_bytes(mapped[offset..offset + 4].try_into().unwrap());
                }
            }
            drop(mapped);
            readback.unmap();
            outputs
        };

        let cpu_oracle =
            |control_flags: i32,
             sphere: [f32; 4],
             position: [f32; 4],
             body_records: &[([f32; 4], [f32; 4], [f32; 4])]| {
                let cell = [
                    position[0].floor() as i32,
                    position[1].floor() as i32,
                    position[2].floor() as i32,
                ];
                let in_region = cell.iter().all(|value| (0..32).contains(value));
                let sleeping = in_region
                    && position[3] >= 1.0
                    && sleeping_mark >= 1.5
                    && (((((sleeping_mark - 2.0) * 0.5).floor().max(0.0)) as u32 >> 5) & 7) == 7;
                let mut wake = false;
                if sleeping {
                    wake = (control_flags & 4) != 0;
                    if !wake && sphere[3] > 0.0 {
                        let dx = position[0] - sphere[0];
                        let dy = position[1] - sphere[1];
                        let dz = position[2] - sphere[2];
                        wake = (dx * dx + dy * dy + dz * dz) < sphere[3] * sphere[3];
                    }
                    if !wake {
                        for (lo, hi, _) in body_records {
                            wake = wake
                                || ((0..3).all(|axis| position[axis] > lo[axis] - RADIUS)
                                    && (0..3).all(|axis| position[axis] < hi[axis] + RADIUS));
                        }
                    }
                }
                [
                    if sleeping { 1.0 } else { 0.0 },
                    if wake { 1.0 } else { 0.0 },
                    0.0,
                    0.0,
                ]
            };

        let no_bodies = Vec::new();
        let no_control_positions = [
            [5.0, 5.0, 5.0, 1.0],
            [5.0, 5.0, 5.0, 0.75],
            [32.0, 5.0, 5.0, 1.0],
        ];
        let no_control_outputs = run_case(0, [0.0; 4], no_control_positions, &no_bodies);
        for index in 0..N {
            assert_eq!(
                no_control_outputs[index],
                cpu_oracle(0, [0.0; 4], no_control_positions[index], &no_bodies),
                "no-control sleeping classification mismatch at {index}"
            );
        }

        let wake_all_positions = [
            [5.0, 5.0, 5.0, 1.0],
            [31.5, 31.5, 31.5, 1.0],
            [32.0, 5.0, 5.0, 1.0],
        ];
        let wake_all_outputs = run_case(4, [0.0; 4], wake_all_positions, &no_bodies);
        for index in 0..N {
            assert_eq!(
                wake_all_outputs[index],
                cpu_oracle(4, [0.0; 4], wake_all_positions[index], &no_bodies),
                "wake-all / region precedence mismatch at {index}"
            );
        }

        let sphere = [5.0, 5.0, 5.0, 1.0];
        let sphere_positions = [
            [5.0, 5.0, 5.0, 1.0],
            [6.0, 5.0, 5.0, 1.0],
            [5.999, 5.0, 5.0, 1.0],
        ];
        let sphere_outputs = run_case(0, sphere, sphere_positions, &no_bodies);
        for index in 0..N {
            assert_eq!(
                sphere_outputs[index],
                cpu_oracle(0, sphere, sphere_positions[index], &no_bodies),
                "local wake-sphere strict boundary mismatch at {index}"
            );
        }

        let body_one = [(
            [4.9, 4.9, 4.9, 0.0],
            [5.1, 5.1, 5.1, 0.0],
            [0.5, 1.0, -0.5, 0.0],
        )];
        let body_low = 4.9_f32 - RADIUS;
        let body_high = 5.1_f32 + RADIUS;
        let body_positions = [
            [5.0, 5.0, 5.0, 1.0],
            [body_low, 5.0, 5.0, 1.0],
            [body_high, 5.0, 5.0, 1.0],
        ];
        let body_outputs = run_case(0, [0.0; 4], body_positions, &body_one);
        for index in 0..N {
            assert_eq!(
                body_outputs[index],
                cpu_oracle(0, [0.0; 4], body_positions[index], &body_one),
                "dynamic-body strict AABB boundary mismatch at {index}"
            );
        }

        let mut body_thirty_two = Vec::with_capacity(BODY_CAPACITY);
        for body_index in 0..BODY_CAPACITY {
            if body_index == 31 {
                body_thirty_two.push(body_one[0]);
            } else {
                let x = 20.0 + body_index as f32;
                body_thirty_two.push((
                    [x, 20.0, 20.0, 0.0],
                    [x + 0.5, 20.5, 20.5, 0.0],
                    [body_index as f32, 0.0, -(body_index as f32), 0.0],
                ));
            }
        }
        let max_body_positions = [[5.0, 5.0, 5.0, 1.0]; N];
        let max_body_outputs = run_case(0, [0.0; 4], max_body_positions, &body_thirty_two);
        for index in 0..N {
            assert_eq!(
                max_body_outputs[index],
                cpu_oracle(0, [0.0; 4], max_body_positions[index], &body_thirty_two),
                "source max 32 body records / final record reachability mismatch at {index}"
            );
        }

        eprintln!(
            "Source sim.predict wake slice: {} ({:?}, {:?}); wake-all e.w bit 2, independent strict Sim.g sphere, strict Body AABBs, body counts 0/1/32 and in-region/asleep gates passed",
            info.name, info.device_type, info.backend
        );
    }

    const SOURCE_TEST_DIMS: [i32; 3] = [4, 3, 4];

    fn source_predict_test_lava_mark(plate: u32, rest: u32, layer: u32, heat: f32) -> f32 {
        let bits = (plate & 31) | (rest.min(7) << 5) | (layer.min(3) << 8);
        (2.0 + (bits as f32 * 2.0)) + heat.clamp(0.0, 1.0)
    }

    fn source_predict_test_voxels() -> Vec<u32> {
        let voxel_count =
            (SOURCE_TEST_DIMS[0] * SOURCE_TEST_DIMS[1] * SOURCE_TEST_DIMS[2]) as usize;
        let mut words = vec![0_u32; voxel_count + 128];
        let index = |x: usize, y: usize, z: usize| {
            (y * SOURCE_TEST_DIMS[2] as usize + z) * SOURCE_TEST_DIMS[0] as usize + x
        };

        // Full kind-1 block, kind-5 death material, and a half-height lava sink.
        words[index(0, 0, 0)] = 1;
        words[index(1, 0, 0)] = 5;
        words[index(2, 0, 0)] = 6 | (128 << 8);

        // Shape ID 1 overlays kind 5. Its (8,8) horizontal sub-column is
        // lower-inclusive [8,24) in 1/32-voxel vertical steps.
        words[index(3, 0, 0)] = 5 | (1 << 18);
        let column = 8 * 16 + 8;
        let packed_interval = 8_u32 | (24_u32 << 8);
        words[voxel_count + (column >> 1)] = packed_interval << ((column & 1) * 16);

        // Source water_at reads only the voxel immediately below the particle
        // when both source grid origins/resolutions are disabled.
        words[index(0, 1, 0)] = 2;
        words[index(1, 1, 0)] = 3;

        // Kind 2 is solid according to solid_top, but it is not in_block.
        words[index(0, 0, 1)] = 2;
        words
    }

    fn source_predict_test_voxel_at(position: [f32; 3], words: &[u32]) -> u32 {
        let cell = [
            position[0].floor() as i32,
            position[1].floor() as i32,
            position[2].floor() as i32,
        ];
        if (0..SOURCE_TEST_DIMS[0]).contains(&cell[0])
            && (0..SOURCE_TEST_DIMS[1]).contains(&cell[1])
            && (0..SOURCE_TEST_DIMS[2]).contains(&cell[2])
        {
            let index = ((cell[1] * SOURCE_TEST_DIMS[2] + cell[2]) * SOURCE_TEST_DIMS[0] + cell[0])
                as usize;
            words[index]
        } else {
            0
        }
    }

    fn source_predict_test_in_block(position: [f32; 3], words: &[u32]) -> bool {
        let voxel = source_predict_test_voxel_at(position, words);
        if (voxel >> 18) != 0 {
            let sub_x = (((position[0] - position[0].floor()) * 16.0).floor() as usize).min(15);
            let sub_z = (((position[2] - position[2].floor()) * 16.0).floor() as usize).min(15);
            let column = sub_z * 16 + sub_x;
            let voxel_count =
                (SOURCE_TEST_DIMS[0] * SOURCE_TEST_DIMS[1] * SOURCE_TEST_DIMS[2]) as usize;
            let word_index = voxel_count + (((voxel >> 18) - 1) as usize * 128) + (column >> 1);
            let packed = (words[word_index] >> ((column & 1) * 16)) & 65_535;
            let lower = (packed & 255) as f32;
            let upper = (packed >> 8) as f32;
            let local_y = (position[1] - position[1].floor()) * 32.0;
            return local_y >= lower && local_y < upper;
        }

        if voxel & 255 != 1 {
            return false;
        }
        let height = (voxel >> 8) & 255;
        let top = if height == 0 {
            1.0
        } else {
            height as f32 / 255.0
        };
        position[1] - position[1].floor() < top
    }

    fn source_predict_test_rand3(index: u32, frame: u32) -> [f32; 3] {
        let mut state = index
            .wrapping_mul(747_796_405)
            .wrapping_add(frame.wrapping_mul(2_891_336_453))
            .wrapping_add(12_345);
        state ^= state >> 16;
        state = state.wrapping_mul(2_246_822_519);
        state ^= state >> 13;
        state = state.wrapping_mul(3_266_489_917);
        state ^= state >> 16;
        let second = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let third = second.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        [
            (state >> 8) as f32 / 16_777_216.0,
            (second >> 8) as f32 / 16_777_216.0,
            (third >> 8) as f32 / 16_777_216.0,
        ]
    }

    fn source_predict_test_bits(mark: f32) -> u32 {
        (((mark - 2.0) * 0.5).floor().max(0.0)) as u32
    }

    fn source_predict_test_lava_heat(mark: f32) -> f32 {
        let bits = source_predict_test_bits(mark);
        (mark - 2.0) - (bits as f32 * 2.0)
    }

    fn source_predict_test_lava_kept(heat: f32, index: u32, frame: u32) -> f32 {
        heat + ((source_predict_test_rand3(index ^ 2_654_435_769, frame)[0] - 0.5) * 0.00025)
    }

    fn source_predict_test_smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
        let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn source_predict_test_lava_cooled(heat: f32, odd: f32, bare: f32, dt: f32) -> f32 {
        let crust = 0.26 + ((1.0 - 0.26) * odd);
        let odd_fraction = odd * 7.31 - (odd * 7.31).floor();
        let cools = (bare * (1.0 - 0.0)) * (0.3 + (0.5 * odd_fraction)) * (heat - crust).max(0.0);
        let warms = ((1.0 - source_predict_test_smoothstep(0.0, 0.5, bare)) * 0.5) * (1.0 - heat);
        (heat + ((warms - cools) * dt)).max(0.22)
    }

    fn source_predict_test_sim_bytes(count: usize, dt: f32, radius: f32, frame: u32) -> Vec<u8> {
        let mut bytes = make_anisotropy_params();
        assert_eq!(bytes.len(), 160);
        bytes[0..4].copy_from_slice(&(count as u32).to_le_bytes());
        bytes[12..16].copy_from_slice(&frame.to_le_bytes());
        for (axis, dimension) in SOURCE_TEST_DIMS.iter().enumerate() {
            bytes[16 + axis * 4..20 + axis * 4].copy_from_slice(&dimension.to_le_bytes());
            bytes[32 + axis * 4..36 + axis * 4].copy_from_slice(&0_i32.to_le_bytes());
        }
        bytes[44..48].copy_from_slice(&0_i32.to_le_bytes());
        bytes[48..52].copy_from_slice(&dt.to_le_bytes());
        bytes[64..68].copy_from_slice(&radius.to_le_bytes());
        bytes[112..144].fill(0); // e and f: no SWE/fine owners in this fixture.
        bytes[144..160].fill(0); // g: no independent wake sphere.
        bytes
    }

    fn source_predict_test_adapter() -> (wgpu::Device, wgpu::Queue, wgpu::AdapterInfo) {
        let instance = smoke_instance();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .expect("source predict lava branch adapter");
        let info = adapter.get_info();
        let limits = adapter.limits();
        assert!(
            limits.max_storage_buffers_per_shader_stage >= 5,
            "adapter {:?} cannot bind source predict voxel/particle subset",
            info
        );
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 source sim.predict lava branch probe"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            ..Default::default()
        }))
        .expect("request source predict lava branch device");
        (device, queue, info)
    }

    fn source_predict_test_read_vec4(bytes: &[u8], index: usize) -> [f32; 4] {
        std::array::from_fn(|component| {
            let offset = index * 16 + component * 4;
            f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        })
    }

    fn source_predict_cpu_dormant_result(
        position: [f32; 4],
        mark: f32,
        index: u32,
        frame: u32,
        dt: f32,
        radius: f32,
        words: &[u32],
    ) -> (f32, bool) {
        let voxel = source_predict_test_voxel_at([position[0], position[1], position[2]], words);
        let kind = voxel & 255;
        let bits = source_predict_test_bits(mark);
        let plate = (bits & 31) as f32;
        let layer = (bits >> 8) & 3;
        let bare = if layer == 3 { 1.0 } else { 0.0 };
        let mut heat = source_predict_test_lava_heat(mark);
        let in_block = source_predict_test_in_block([position[0], position[1], position[2]], words);
        let mut alive = true;

        let in_block_gate = heat < 0.2 && in_block;
        if !in_block_gate {
            let sunk = if kind == 6 {
                let height = (voxel >> 8) & 255;
                height == 0 || (position[1] - position[1].floor()) < height as f32 / 255.0
            } else {
                false
            };
            if sunk || kind == 5 {
                alive = false;
            }
        }

        if heat >= 0.2 {
            let under = source_predict_test_voxel_at(
                [position[0], position[1] - (radius + 0.04), position[2]],
                words,
            ) & 255;
            if under == 2 || under == 3 {
                heat -= dt * 0.9;
                if bare <= 0.5 && heat < 0.25 {
                    heat = 0.19;
                }
            } else {
                let odd = (plate * 0.618034 + 0.37).fract();
                heat = source_predict_test_lava_cooled(heat, odd, bare, dt);
            }
        } else {
            heat = (heat - (dt * 0.13)).max(0.0);
            if heat <= 0.0 && source_predict_test_rand3(index, frame)[1] < dt * 0.023 {
                alive = false;
            }
        }

        (
            source_predict_test_lava_mark(
                plate as u32,
                7,
                layer,
                source_predict_test_lava_kept(heat, index, frame),
            ),
            alive,
        )
    }

    #[test]
    fn source_predict_lava_heat_threshold_in_block_wake_matches_cpu_oracle_on_adapter() {
        const N: usize = 6;
        const RADIUS: f32 = 0.03125;
        let (device, queue, info) = source_predict_test_adapter();
        let mut sim_bytes = source_predict_test_sim_bytes(N, 0.1, RADIUS, 0);
        sim_bytes[124..128].copy_from_slice(&0_i32.to_le_bytes());

        let positions_data = [
            [0.5, 0.5, 0.5, 1.0],  // kind 1, heat below threshold
            [0.6, 0.5, 0.5, 1.0],  // kind 1, heat exactly at threshold
            [2.5, 0.5, 0.5, 1.0],  // kind 5, hot but not in_block
            [3.5, 0.25, 0.5, 1.0], // shape lower-inclusive boundary
            [3.5, 0.75, 0.5, 1.0], // shape upper-exclusive boundary
            [0.5, 0.5, 1.5, 0.75], // kind 2 is solid, but marker is not sleeping
        ];
        let heats = [0.199, 0.2, 0.201, 0.2, 0.2, 0.2];
        let mut position_bytes = Vec::with_capacity(N * 16);
        let mut velocity_bytes = Vec::with_capacity(N * 16);
        for (position, heat) in positions_data.into_iter().zip(heats) {
            append_vec4(&mut position_bytes, position);
            append_vec4(
                &mut velocity_bytes,
                [0.0, 0.0, 0.0, source_predict_test_lava_mark(3, 7, 1, heat)],
            );
        }

        let sim_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict heat/block wake Sim 160B"),
            contents: &sim_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let positions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict heat/block wake positions"),
            contents: &position_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict heat/block wake marks"),
            contents: &velocity_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let predicted = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict heat/block wake output"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let voxel_words = source_predict_test_voxels();
        let voxel_bytes = voxel_words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();
        let voxels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict real packed voxel/shape fixture"),
            contents: &voxel_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bodies = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict zero-count 48-byte Body fixture"),
            contents: &[0_u8; 48],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source predict heat/block wake sparse subset [0,1,2,3,8,12]"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_layout_entry(1, false, (N * 16) as u64),
                storage_layout_entry(2, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(8, true, voxel_bytes.len() as u64),
                storage_layout_entry(12, true, 48),
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source predict heat/block wake sparse bindings"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: voxels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: bodies.as_entire_binding(),
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source sim.predict heat/block wake shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../../assets/shaders/liquid_source_predict.wgsl"
            ))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source predict heat/block wake pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("source predict heat/block wake probe"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("source_predict_lava_heat_block_wake_probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict heat/block wake readback"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("source predict heat/block wake encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source predict heat/block wake pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(N.div_ceil(128) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&predicted, 0, &readback, 0, (N * 16) as u64);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for source predict heat/block wake dispatch");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("source predict heat/block wake map callback")
            .expect("map source predict heat/block wake readback");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped heat/block wake data");
        let outputs = (0..N)
            .map(|index| source_predict_test_read_vec4(&mapped, index))
            .collect::<Vec<_>>();
        drop(mapped);
        readback.unmap();

        let expected = (0..N)
            .map(|index| {
                let position = positions_data[index];
                let mark = source_predict_test_lava_mark(3, 7, 1, heats[index]);
                let cell = [
                    position[0].floor() as i32,
                    position[1].floor() as i32,
                    position[2].floor() as i32,
                ];
                let in_region =
                    (0..3).all(|axis| cell[axis] >= 0 && cell[axis] < SOURCE_TEST_DIMS[axis]);
                let sleeping =
                    in_region && position[3] >= 1.0 && source_predict_test_bits(mark) >> 5 & 7 == 7;
                let inside = source_predict_test_in_block(
                    [position[0], position[1], position[2]],
                    &voxel_words,
                );
                let wake = sleeping && source_predict_test_lava_heat(mark) >= 0.2 && inside;
                [
                    if sleeping { 1.0 } else { 0.0 },
                    0.0,
                    if inside { 1.0 } else { 0.0 },
                    if wake { 1.0 } else { 0.0 },
                ]
            })
            .collect::<Vec<_>>();
        for (index, (gpu, cpu)) in outputs.iter().zip(&expected).enumerate() {
            for component in 0..4 {
                assert!(
                    (gpu[component] - cpu[component]).abs() < 1.0e-6,
                    "heat/in_block wake mismatch at [{index}][{component}]: GPU={} CPU={}",
                    gpu[component],
                    cpu[component]
                );
            }
        }
        assert_eq!(outputs[0][3], 0.0, "heat below LAVA_SET does not wake");
        assert_eq!(
            outputs[1][3], 1.0,
            "heat exactly LAVA_SET wakes in kind-1 block"
        );
        assert_eq!(outputs[2][3], 0.0, "kind-5 material is not in_block");
        assert_eq!(outputs[3][3], 1.0, "shape lower boundary is inclusive");
        assert_eq!(outputs[4][3], 0.0, "shape upper boundary is exclusive");
        assert_eq!(outputs[5][0], 0.0, "active marker below 1 is not sleeping");
        assert!(
            !source_predict_test_in_block([0.5, 0.5, 1.5], &voxel_words),
            "kind 2 is solid by solid_top but not in_block"
        );

        eprintln!(
            "Source sim.predict heat/in_block wake slice: {} ({:?}, {:?}); below/at/above 0.2 threshold, kind 1 vs kind 2/5, packed shape interval edges and active/sleeping gate passed",
            info.name, info.device_type, info.backend
        );
    }

    #[test]
    fn source_predict_lava_dormant_cooling_survival_matches_cpu_oracle_on_adapter() {
        const N: usize = 42;
        const DT: f32 = 0.1;
        const RADIUS: f32 = 0.03125;
        const FRAME: u32 = 0;
        let (device, queue, info) = source_predict_test_adapter();
        let sim_bytes = source_predict_test_sim_bytes(N, DT, RADIUS, FRAME);
        assert_eq!(&sim_bytes[120..124], &0_i32.to_le_bytes(), "SWE disabled");
        assert_eq!(&sim_bytes[136..140], &0_i32.to_le_bytes(), "fine disabled");

        let mut positions_data = vec![[0.5, 2.5, 2.5, 1.0]; N];
        positions_data[0] = [0.5, 0.5, 0.5, 1.0]; // kind 1 in_block, low heat
        positions_data[1] = [1.5, 0.5, 0.5, 1.0]; // kind 5, low heat, dies
        positions_data[2] = [2.5, 0.5, 0.5, 1.0]; // kind 6 lava_sunk, dies
        positions_data[3] = [3.5, 0.25, 0.5, 1.0]; // shape lower-inclusive, survives
        positions_data[4] = [3.5, 0.75, 0.5, 1.0]; // shape upper-exclusive, kind 5 dies
        positions_data[5] = [0.5, 1.5, 0.5, 1.0]; // hot lava over kind-2 water
        positions_data[6] = [1.5, 1.5, 0.5, 1.0]; // hot bare lava over kind-3 water
        positions_data[7] = [2.5, 1.5, 0.5, 1.0]; // hot bare lava, dry cooling
        positions_data[8] = [0.5, 2.5, 2.5, 1.0]; // zero heat, deterministic random survivor

        let mut marks = vec![source_predict_test_lava_mark(3, 7, 0, 0.0); N];
        marks[0] = source_predict_test_lava_mark(3, 7, 0, 0.1);
        marks[1] = source_predict_test_lava_mark(3, 7, 0, 0.1);
        marks[2] = source_predict_test_lava_mark(3, 7, 0, 0.1);
        marks[3] = source_predict_test_lava_mark(3, 7, 0, 0.1);
        marks[4] = source_predict_test_lava_mark(3, 7, 0, 0.1);
        marks[5] = source_predict_test_lava_mark(3, 7, 1, 0.4);
        marks[6] = source_predict_test_lava_mark(6, 7, 3, 0.21);
        marks[7] = source_predict_test_lava_mark(6, 7, 3, 0.8);
        marks[8] = source_predict_test_lava_mark(3, 7, 0, 0.013);

        let mut position_bytes = Vec::with_capacity(N * 16);
        let mut velocity_bytes = Vec::with_capacity(N * 16);
        for (position, mark) in positions_data.iter().copied().zip(marks.iter().copied()) {
            append_vec4(&mut position_bytes, position);
            append_vec4(&mut velocity_bytes, [0.0, 0.0, 0.0, mark]);
        }
        let sim_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict dormant lava Sim 160B"),
            contents: &sim_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let positions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict dormant lava positions"),
            contents: &position_bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        });
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict dormant lava velocity/material SoA"),
            contents: &velocity_bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        });
        let predicted = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict dormant lava output"),
            size: (N * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let voxel_words = source_predict_test_voxels();
        let voxel_bytes = voxel_words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();
        let voxels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("source predict dormant lava packed voxel/shape words"),
            contents: &voxel_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source predict dormant lava sparse subset [0,1,2,3,8]"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_layout_entry(1, false, (N * 16) as u64),
                storage_layout_entry(2, false, (N * 16) as u64),
                storage_layout_entry(3, false, (N * 16) as u64),
                storage_layout_entry(8, true, voxel_bytes.len() as u64),
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("source predict dormant lava sparse bindings"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: voxels.as_entire_binding(),
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source sim.predict dormant lava shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../../assets/shaders/liquid_source_predict.wgsl"
            ))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source predict dormant lava pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("source predict dormant lava probe"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("source_predict_lava_dormant_probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("source predict dormant lava readback"),
            size: (N * 16 * 3) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("source predict dormant lava encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("source predict dormant lava pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(N.div_ceil(128) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&positions, 0, &readback, 0, (N * 16) as u64);
        encoder.copy_buffer_to_buffer(&velocities, 0, &readback, (N * 16) as u64, (N * 16) as u64);
        encoder.copy_buffer_to_buffer(&predicted, 0, &readback, (N * 32) as u64, (N * 16) as u64);
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .expect("wait for source predict dormant lava dispatch");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("source predict dormant lava map callback")
            .expect("map source predict dormant lava readback");
        let mapped = slice.get_mapped_range().expect("mapped dormant lava data");

        let mut expected_alive = Vec::with_capacity(N);
        for index in 0..N {
            let (expected_mark, alive) = source_predict_cpu_dormant_result(
                positions_data[index],
                marks[index],
                index as u32,
                FRAME,
                DT,
                RADIUS,
                &voxel_words,
            );
            expected_alive.push(alive);
            let position_output = source_predict_test_read_vec4(&mapped, index);
            let velocity_output = source_predict_test_read_vec4(&mapped, N + index);
            let predicted_output = source_predict_test_read_vec4(&mapped, (N * 2) + index);

            assert_eq!(
                position_output[..3],
                positions_data[index][..3],
                "dormant lava preserves XYZ at particle {index}"
            );
            assert_eq!(
                position_output[3],
                if alive { positions_data[index][3] } else { 0.0 },
                "dormant lava activity marker mismatch at particle {index}"
            );
            assert_eq!(
                velocity_output[..3],
                [0.0, 0.0, 0.0],
                "dormant lava zeroes velocity at particle {index}"
            );
            assert!(
                (velocity_output[3] - expected_mark).abs() < 1.0e-4,
                "dormant lava material mark mismatch at {index}: GPU={} CPU={}",
                velocity_output[3],
                expected_mark
            );
            let expected_prediction = [
                positions_data[index][0],
                positions_data[index][1],
                positions_data[index][2],
                if alive { positions_data[index][3] } else { 0.0 },
            ];
            for component in 0..4 {
                assert!(
                    (predicted_output[component] - expected_prediction[component]).abs() < 1.0e-6,
                    "dormant lava prediction mismatch at [{index}][{component}]: GPU={} CPU={}",
                    predicted_output[component],
                    expected_prediction[component]
                );
            }
        }
        drop(mapped);
        readback.unmap();

        assert!(expected_alive[0], "kind-1 in_block lava survives low heat");
        assert!(!expected_alive[1], "kind-5 lava dies outside in_block");
        assert!(!expected_alive[2], "lava_sunk kind-6 lava dies");
        assert!(
            expected_alive[3],
            "packed shape interval keeps lava inside in_block"
        );
        assert!(
            !expected_alive[4],
            "shape upper-exclusive boundary is outside in_block"
        );
        assert!(
            expected_alive[5],
            "hot lava over kind-2 water remains active"
        );
        assert!(
            expected_alive[6],
            "hot bare lava over kind-3 water remains active"
        );
        assert!(
            expected_alive[7],
            "hot dry lava remains active through lava_cooled"
        );
        assert!(
            expected_alive[8],
            "expired heat survives when deterministic roll misses"
        );
        assert!(
            !expected_alive[34],
            "deterministic rand3 index 34 crosses the survival threshold"
        );
        assert!(
            !expected_alive[41],
            "deterministic rand3 index 41 crosses the survival threshold"
        );

        eprintln!(
            "Source sim.predict dormant lava slice: {} ({:?}, {:?}); in_block/kind-5/lava_sunk survival, shape interval edges, hot water and dry cooling, lava_kept jitter, and rand3 heat-expiry boundary passed",
            info.name, info.device_type, info.backend
        );
    }
}

#[cfg(test)]
mod source_predict_awake_lava_tests {
    use super::gpu_runtime_smoke_tests::{block_on, smoke_instance};
    use std::{borrow::Cow, num::NonZeroU64, sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;

    const DIMS: [i32; 3] = [12, 10, 12];
    const ORIGIN: [i32; 3] = [-4, -2, -4];
    const RADIUS: f32 = 0.1;
    const DT: f32 = 1.0;
    const N: usize = 27;
    const SHAPE_SHIFT: u32 = 18;

    #[derive(Clone, Copy, Debug)]
    struct Body {
        lo: [f32; 3],
        hi: [f32; 3],
        velocity: [f32; 3],
    }

    #[derive(Clone, Copy, Debug)]
    struct Particle {
        position: [f32; 4],
        velocity: [f32; 4],
    }

    fn voxel_index(position: [f32; 3]) -> Option<usize> {
        let mut cell = [0_i32; 3];
        for axis in 0..3 {
            cell[axis] = position[axis].floor() as i32 - ORIGIN[axis];
            if cell[axis] < 0 || cell[axis] >= DIMS[axis] {
                return None;
            }
        }
        Some((((cell[1] * DIMS[2] + cell[2]) * DIMS[0]) + cell[0]) as usize)
    }

    fn voxel_at(position: [f32; 3], words: &[u32]) -> u32 {
        voxel_index(position).map_or(0, |index| words[index])
    }

    fn fract(value: f32) -> f32 {
        value - value.floor()
    }

    fn solid_top(encoded: u32) -> f32 {
        let kind = encoded & 255;
        let height = (encoded >> 8) & 255;
        match kind {
            1 => {
                if height == 0 {
                    1.0
                } else {
                    height as f32 / 255.0
                }
            }
            2 => 0.89,
            3 => {
                if height == 0 {
                    0.89
                } else {
                    height as f32 / 255.0
                }
            }
            _ => 0.0,
        }
    }

    fn shape_interval(encoded: u32, position: [f32; 3], words: &[u32]) -> (f32, f32) {
        let sub_x = ((fract(position[0]) * 16.0).floor() as usize).min(15);
        let sub_z = ((fract(position[2]) * 16.0).floor() as usize).min(15);
        let column = sub_z * 16 + sub_x;
        let voxel_count = (DIMS[0] * DIMS[1] * DIMS[2]) as usize;
        let shape_id = (encoded >> SHAPE_SHIFT) as usize;
        let word_index = voxel_count + ((shape_id - 1) * 128) + (column >> 1);
        let packed = (words[word_index] >> ((column & 1) * 16)) & 65_535;
        ((packed & 255) as f32, (packed >> 8) as f32)
    }

    fn shape_fills(encoded: u32, position: [f32; 3], words: &[u32]) -> bool {
        let (lower, upper) = shape_interval(encoded, position, words);
        let local_y = fract(position[1]) * 32.0;
        local_y >= lower && local_y < upper
    }

    fn is_solid(position: [f32; 3], words: &[u32]) -> bool {
        let encoded = voxel_at(position, words);
        if encoded >> SHAPE_SHIFT != 0 {
            return shape_fills(encoded, position, words);
        }
        fract(position[1]) < solid_top(encoded)
    }

    // Independent source-derived predicate; do not call the target WGSL helper.
    fn in_block(position: [f32; 3], words: &[u32]) -> bool {
        let encoded = voxel_at(position, words);
        if encoded >> SHAPE_SHIFT != 0 {
            return shape_fills(encoded, position, words);
        }
        encoded & 255 == 1 && fract(position[1]) < solid_top(encoded)
    }

    fn lava_sunk(encoded: u32, position: [f32; 3]) -> bool {
        if encoded & 255 != 6 {
            return false;
        }
        let height = (encoded >> 8) & 255;
        height == 0 || fract(position[1]) < height as f32 / 255.0
    }

    fn shape_out(position: [f32; 3], radius: f32, words: &[u32]) -> [f32; 3] {
        let encoded = voxel_at(position, words);
        let (lower, upper) = shape_interval(encoded, position, words);
        let cell_y = position[1].floor();
        let top = cell_y + upper / 32.0 + radius;
        let mut result = [position[0], top, position[2]];
        let mut best = top - position[1];

        let under = cell_y + lower / 32.0 - radius;
        if lower > 0.5 && position[1] - under < best {
            let candidate = [position[0], under, position[2]];
            if !is_solid(candidate, words) {
                best = position[1] - under;
                result = candidate;
            }
        }

        let cell_x = (position[0] * 16.0).floor();
        let cell_z = (position[2] * 16.0).floor();
        // The order is source-significant: +X, -X, +Z, -Z.
        let directions = [[1.0_f32, 0.0_f32], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
        for direction in directions {
            for distance in 1..=4 {
                let mid_x = ((cell_x + 0.5) + direction[0] * distance as f32) / 16.0;
                let mid_z = ((cell_z + 0.5) + direction[1] * distance as f32) / 16.0;
                if is_solid([mid_x, position[1], mid_z], words) {
                    continue;
                }

                let side_x = (((cell_x + 0.5) + direction[0] * (distance as f32 - 0.5)) / 16.0)
                    + direction[0] * (radius + 0.0005);
                let side_z = (((cell_z + 0.5) + direction[1] * (distance as f32 - 0.5)) / 16.0)
                    + direction[1] * (radius + 0.0005);
                let candidate = [
                    if direction[0] != 0.0 {
                        side_x
                    } else {
                        position[0]
                    },
                    position[1],
                    if direction[1] != 0.0 {
                        side_z
                    } else {
                        position[2]
                    },
                ];
                let travel =
                    (candidate[0] - position[0]).abs() + (candidate[2] - position[2]).abs();
                if travel < best {
                    best = travel;
                    result = candidate;
                }
                break;
            }
        }
        result
    }

    fn sweep(from: [f32; 3], to: [f32; 3], radius: f32, words: &[u32]) -> [f32; 3] {
        let mut current = from;
        if is_solid(current, words) {
            let encoded = voxel_at(current, words);
            if encoded >> SHAPE_SHIFT != 0 {
                current = shape_out(current, radius, words);
            } else {
                current[1] = current[1].floor() + solid_top(encoded) + radius;
            }
        }

        // Source processes X, then Y, then Z, using each adjusted component
        // when it computes the next axis' displacement.
        for axis in 0..3 {
            let mut next = current;
            next[axis] = to[axis];
            let displacement = to[axis] - current[axis];
            if displacement == 0.0 {
                continue;
            }
            let sign = displacement.signum();
            let mut probe = next;
            probe[axis] += sign * radius;

            let start_voxel = voxel_at(current, words);
            let probe_voxel = voxel_at(probe, words);
            if displacement.abs() > 0.0625 && ((start_voxel | probe_voxel) >> SHAPE_SHIFT) != 0 {
                let steps = ((displacement.abs() * 16.0).ceil() as u32).min(8);
                for step in 1..steps {
                    let mut middle = current;
                    middle[axis] =
                        current[axis] + sign * radius + displacement * step as f32 / steps as f32;
                    if is_solid(middle, words) {
                        probe = middle;
                        break;
                    }
                }
            }

            if is_solid(probe, words) {
                let encoded = voxel_at(probe, words);
                let cell = probe[axis].floor();
                if encoded >> SHAPE_SHIFT != 0 {
                    if axis == 1 {
                        let (lower, upper) = shape_interval(encoded, probe, words);
                        next[axis] = if displacement > 0.0 {
                            cell + lower / 32.0 - radius - 0.0005
                        } else {
                            cell + upper / 32.0 + radius + 0.0005
                        };
                    } else {
                        let sub = (probe[axis] * 16.0).floor() / 16.0;
                        next[axis] = if displacement > 0.0 {
                            sub - radius - 0.0005
                        } else {
                            sub + 0.0625 + radius + 0.0005
                        };
                    }
                } else if displacement > 0.0 {
                    next[axis] = cell - radius - 0.0005;
                } else if axis == 1 {
                    next[axis] = cell + solid_top(encoded) + radius + 0.0005;
                } else {
                    next[axis] = cell + 1.0 + radius + 0.0005;
                }
            }
            current = next;
        }
        current
    }

    fn push_bodies(
        original: [f32; 3],
        input: [f32; 3],
        radius: f32,
        words: &[u32],
        bodies: &[Body],
    ) -> [f32; 3] {
        let mut current = input;
        for body in bodies {
            let low = std::array::from_fn::<_, 3, _>(|axis| body.lo[axis] - radius);
            let high = std::array::from_fn::<_, 3, _>(|axis| body.hi[axis] + radius);
            if !(0..3).all(|axis| current[axis] > low[axis] && current[axis] < high[axis]) {
                continue;
            }

            let lower = std::array::from_fn::<_, 3, _>(|axis| current[axis] - low[axis]);
            let upper = std::array::from_fn::<_, 3, _>(|axis| high[axis] - current[axis]);
            let mut best = lower[0];
            let mut exit = [low[0], current[1], current[2]];
            if upper[0] < best {
                best = upper[0];
                exit = [high[0], current[1], current[2]];
            }
            if lower[2] < best {
                best = lower[2];
                exit = [current[0], current[1], low[2]];
            }
            if upper[2] < best {
                best = upper[2];
                exit = [current[0], current[1], high[2]];
            }
            if upper[1] < best {
                best = upper[1];
                exit = [current[0], high[1], current[2]];
            }
            if lower[1] < best {
                exit = [current[0], low[1], current[2]];
            }
            // Important source quirk: every body resolves by sweeping from
            // the original particle position, not the prior resolved point.
            current = sweep(original, exit, radius, words);
        }
        current
    }

    fn lava_bits(mark: f32) -> u32 {
        (((mark - 2.0) * 0.5).floor().max(0.0)) as u32
    }

    fn lava_mark(plate: u32, rest: u32, layer: u32, heat: f32) -> f32 {
        let bits = (plate & 31) | (rest.min(7) << 5) | (layer.min(3) << 8);
        (2.0 + bits as f32 * 2.0) + heat.clamp(0.0, 1.0)
    }

    fn oracle(
        particle: Particle,
        dt: f32,
        gravity: f32,
        radius: f32,
        anchor_y: i32,
        words: &[u32],
        bodies: &[Body],
    ) -> ([f32; 4], [f32; 4], [f32; 4]) {
        let mut output_position = particle.position;
        let mut output_velocity = particle.velocity;
        let original = particle.position;

        // This oracle starts at the source awake-lava branch boundary. The
        // caller's pre-branch inactive/admission/wake decisions are outside it.
        if original[3] < 1.0
            || particle.velocity[3] < 1.5
            || ((lava_bits(particle.velocity[3]) >> 5) & 7) == 7
            || voxel_index([original[0], original[1], original[2]]).is_none()
        {
            return (output_position, output_velocity, original);
        }

        let bits = lava_bits(particle.velocity[3]);
        let plate = bits & 31;
        let rest = (bits >> 5) & 7;
        let layer = (bits >> 8) & 3;
        let mut heat = (particle.velocity[3] - 2.0) - bits as f32 * 2.0;

        let mut velocity = [
            particle.velocity[0],
            particle.velocity[1],
            particle.velocity[2],
        ];
        velocity[1] -= gravity * dt;
        let speed =
            (velocity[0] * velocity[0] + velocity[1] * velocity[1] + velocity[2] * velocity[2])
                .sqrt();
        if speed > 30.0 {
            let scale = 30.0 / speed;
            for component in &mut velocity {
                *component *= scale;
            }
        }
        if heat < 0.2 {
            velocity[0] = 0.0;
            velocity[2] = 0.0;
        }

        let goal = [
            original[0] + velocity[0] * dt,
            original[1] + velocity[1] * dt,
            original[2] + velocity[2] * dt,
        ];
        let swept = sweep([original[0], original[1], original[2]], goal, radius, words);
        let resolved = push_bodies(
            [original[0], original[1], original[2]],
            swept,
            radius,
            words,
            bodies,
        );

        let starting_voxel = voxel_at([original[0], original[1], original[2]], words);
        let cold_in_block = heat < 0.2 && in_block([original[0], original[1], original[2]], words);
        let mut alive = true;
        if !cold_in_block
            && (lava_sunk(starting_voxel, [original[0], original[1], original[2]])
                || voxel_at(resolved, words) & 255 == 5
                || resolved[1] + (anchor_y as f32) < -70.0)
        {
            alive = false;
        }

        // Only the voxel-under branch is modeled: Sim.e.z == Sim.f.z == 0.
        if alive && heat >= 0.2 {
            let under = voxel_at(
                [resolved[0], resolved[1] - radius - 0.04, resolved[2]],
                words,
            ) & 255;
            if under == 2 || under == 3 {
                heat -= dt * 0.9;
                if original[3] - 1.0 < 0.8 || heat < 0.25 {
                    heat = 0.19;
                }
            }
        }

        output_velocity[3] = lava_mark(plate, rest, layer, heat);
        if !alive {
            output_position[3] = 0.0;
        }
        let prediction = [
            resolved[0],
            resolved[1],
            resolved[2],
            if alive { 1.0 } else { 0.0 },
        ];
        (output_position, output_velocity, prediction)
    }

    fn index(x: i32, y: i32, z: i32) -> usize {
        let lx = x - ORIGIN[0];
        let ly = y - ORIGIN[1];
        let lz = z - ORIGIN[2];
        (((ly * DIMS[2] + lz) * DIMS[0]) + lx) as usize
    }

    fn set_shape_column(words: &mut [u32], shape_id: usize, column: usize, lower: u8, upper: u8) {
        let voxel_count = (DIMS[0] * DIMS[1] * DIMS[2]) as usize;
        let word_index = voxel_count + ((shape_id - 1) * 128) + (column >> 1);
        let shift = (column & 1) * 16;
        let interval = u32::from(lower) | (u32::from(upper) << 8);
        words[word_index] &= !(65_535u32 << shift);
        words[word_index] |= interval << shift;
    }

    fn fixture_words() -> Vec<u32> {
        let voxel_count = (DIMS[0] * DIMS[1] * DIMS[2]) as usize;
        let mut words = vec![0_u32; voxel_count + 384];
        // Source full cube, kind 2 (solid_top but not in_block), kind 5
        // death material, and kind 6 lava-sunk cells.
        words[index(-1, 2, -2)] = 1;
        words[index(-2, 2, 1)] = 2;
        words[index(3, 2, -2)] = 5;
        words[index(4, 2, -2)] = 5;
        words[index(2, 2, 2)] = 6;
        words[index(3, 2, 2)] = 6 | (128 << 8);
        words[index(4, 1, 1)] = 3;

        // Shape 1: all 256 columns carry [8,24) in 1/32 units.
        for column in 0..256 {
            set_shape_column(&mut words, 1, column, 8, 24);
        }
        words[index(0, 2, 0)] = 1 | (1 << SHAPE_SHIFT);

        // Shape 2: only horizontal column (z=8,x=8) is occupied, full height.
        set_shape_column(&mut words, 2, 8 * 16 + 8, 0, 32);
        words[index(1, 2, 0)] = 1 | (2 << SHAPE_SHIFT);

        // Shape 3: a 6x6-column empty horizontal tunnel, 0.375m wide,
        // bounded by full-height solid columns in every direction.
        for column in 0..256 {
            let x = column % 16;
            let z = column / 16;
            if !(6..=11).contains(&x) || !(6..=11).contains(&z) {
                set_shape_column(&mut words, 3, column, 0, 32);
            }
        }
        words[index(1, 2, 1)] = 1 | (3 << SHAPE_SHIFT);
        words
    }

    fn particles() -> Vec<Particle> {
        let hot = lava_mark(3, 0, 0, 0.7);
        let cold = lava_mark(3, 0, 0, 0.1);
        vec![
            Particle {
                position: [-3.5, 3.5, -3.5, 1.0],
                velocity: [0.25, 0.0, 0.0, hot],
            }, // air
            Particle {
                position: [-2.5, 2.5, -1.5, 1.0],
                velocity: [2.0, 0.0, 0.0, hot],
            }, // full-block entry
            Particle {
                position: [-0.5, 2.5, -1.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // start embedded in full cube
            Particle {
                position: [-1.5, 2.5, 1.5, 1.0],
                velocity: [0.0, 0.0, 0.0, cold],
            }, // kind-2 solid, not in_block
            Particle {
                position: [-0.5, 2.5, -1.5, 1.0],
                velocity: [0.0, 0.0, 0.0, cold],
            }, // kind-1 in_block exemption
            Particle {
                position: [3.5, 2.5, -1.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // starts in kind 5
            Particle {
                position: [2.5, 2.5, -1.5, 1.0],
                velocity: [1.5, 0.0, 0.0, hot],
            }, // ends in kind 5
            Particle {
                position: [2.5, 2.25, 2.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // kind-6 zero = sunk
            Particle {
                position: [3.5, 2.25, 2.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // partial sink inside
            Particle {
                position: [3.5, 2.75, 2.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // partial sink outside
            Particle {
                position: [0.5, 2.25, 0.5, 1.0],
                velocity: [0.0, 0.0, 0.0, cold],
            }, // shape lower inclusive
            Particle {
                position: [0.5, 2.75, 0.5, 1.0],
                velocity: [0.0, 0.0, 0.0, cold],
            }, // shape upper exclusive
            Particle {
                position: [1.3, 2.5, 0.5, 1.0],
                velocity: [0.4, 0.0, 0.0, hot],
            }, // sweep enters one 1/16 shape column
            Particle {
                position: [-2.5, 2.5, 0.5, 1.0],
                velocity: [2.6, 0.0, 0.0, hot],
            }, // high-speed shape crossing with 8-step sub-sampling
            Particle {
                position: [2.0, 3.5, 0.0, 1.0],
                velocity: [1.0, 0.0, 0.0, hot],
            }, // one body
            Particle {
                position: [5.0, 3.5, 0.0, 1.0],
                velocity: [1.0, 0.0, 0.0, hot],
            }, // overlapping bodies
            Particle {
                position: [1.4, 3.5, 0.0, 1.0],
                velocity: [1.0, 0.0, 0.0, hot],
            }, // strict boundary contact
            Particle {
                position: [7.0, 3.5, 0.0, 1.0],
                velocity: [1.0, 0.0, 0.0, hot],
            }, // moved body between passes
            Particle {
                position: [7.5, 3.5, 0.5, 1.0],
                velocity: [1.0, 0.0, 0.0, hot],
            }, // upper X face exit is air
            Particle {
                position: [-3.5, 3.5, -3.5, 1.0],
                velocity: [0.0, 0.0, 0.0, 0.0],
            }, // non-lava pass-through
            Particle {
                position: [-3.5, 3.5, -3.5, 0.75],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // pre-admission pass-through
            Particle {
                position: [-3.5, 3.5, -3.5, 1.0],
                velocity: [0.0, 0.0, 0.0, lava_mark(3, 7, 0, 0.7)],
            }, // sleeping pass-through
            Particle {
                position: [-3.5, 0.5, -3.5, 1.0],
                velocity: [0.0, -30.0, 0.0, hot],
            }, // below-world death
            Particle {
                position: [1.5625, 2.5, 0.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // exact 1/16 horizontal column edge
            Particle {
                position: [4.5, 2.05, 1.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // hot water-at voxel-under cooling
            Particle {
                position: [8.0, 3.5, 0.5, 1.0],
                velocity: [0.0, 0.0, 0.0, hot],
            }, // exact upper X region boundary is exclusive
            Particle {
                position: [1.5, 2.5, 1.5, 1.0],
                velocity: [0.1, 0.0, 0.0, hot],
            }, // traversable 0.375m packed-shape tunnel
        ]
    }

    fn body(lo: [f32; 3], hi: [f32; 3], velocity: [f32; 3]) -> Body {
        Body { lo, hi, velocity }
    }

    fn body_bytes(bodies: &[Body]) -> Vec<u8> {
        let records = bodies.len().max(1);
        let mut bytes = Vec::with_capacity(records * 48);
        if bodies.is_empty() {
            bytes.extend_from_slice(&[0_u8; 48]);
        } else {
            for body in bodies {
                for value in body.lo.into_iter().chain([0.0]) {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                for value in body.hi.into_iter().chain([0.0]) {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                for value in body.velocity.into_iter().chain([0.0]) {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        bytes
    }

    fn sim_bytes(body_count: usize) -> Vec<u8> {
        let mut bytes = vec![0_u8; 160];
        bytes[0..4].copy_from_slice(&(N as u32).to_le_bytes());
        for axis in 0..3 {
            bytes[16 + axis * 4..20 + axis * 4].copy_from_slice(&DIMS[axis].to_le_bytes());
            bytes[32 + axis * 4..36 + axis * 4].copy_from_slice(&ORIGIN[axis].to_le_bytes());
        }
        bytes[28..32].copy_from_slice(&(-60_i32).to_le_bytes()); // source local-space anchor Y for below-world fixture
        bytes[44..48].copy_from_slice(&(body_count as i32).to_le_bytes());
        bytes[48..52].copy_from_slice(&DT.to_le_bytes()); // Sim.a.x = dt
        bytes[64..68].copy_from_slice(&RADIUS.to_le_bytes()); // Sim.b.x
        bytes[68..72].copy_from_slice(&0.05_f32.to_le_bytes()); // Sim.b.y gravity
        bytes[120..124].copy_from_slice(&0_i32.to_le_bytes()); // Sim.e.z: no SWE
        bytes[136..140].copy_from_slice(&0_i32.to_le_bytes()); // Sim.f.z: no fine
        bytes
    }

    fn vec4_bytes(values: &[[f32; 4]]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(values.len() * 16);
        for value in values {
            for component in value {
                bytes.extend_from_slice(&component.to_le_bytes());
            }
        }
        bytes
    }

    fn read_vec4(bytes: &[u8], index: usize) -> [f32; 4] {
        std::array::from_fn(|component| {
            let start = index * 16 + component * 4;
            f32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
        })
    }

    fn storage_entry(binding: u32, read_only: bool, size: u64) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(size),
            },
            count: None,
        }
    }

    fn upload_run(
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        bind_group: &wgpu::BindGroup,
        positions: &wgpu::Buffer,
        velocities: &wgpu::Buffer,
        predicted: &wgpu::Buffer,
        readback: &wgpu::Buffer,
        initial_positions: &[u8],
        initial_velocities: &[u8],
        body_buffer: &wgpu::Buffer,
        bodies: &[Body],
        run: usize,
    ) {
        let body_data = body_bytes(bodies);
        queue.write_buffer(body_buffer, 0, &body_data);
        queue.write_buffer(positions, 0, initial_positions);
        queue.write_buffer(velocities, 0, initial_velocities);
        queue.write_buffer(predicted, 0, &vec![0_u8; N * 16]);

        // The queue writes above are enqueued before this encoder submission.
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("source predict awake lava branch"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups(N.div_ceil(128) as u32, 1, 1);
        drop(pass);

        let base = (run * N * 48) as u64;
        encoder.copy_buffer_to_buffer(positions, 0, readback, base, (N * 16) as u64);
        encoder.copy_buffer_to_buffer(
            velocities,
            0,
            readback,
            base + (N * 16) as u64,
            (N * 16) as u64,
        );
        encoder.copy_buffer_to_buffer(
            predicted,
            0,
            readback,
            base + (N * 32) as u64,
            (N * 16) as u64,
        );
    }

    #[test]
    fn source_predict_awake_lava_voxel_body_matches_independent_oracle_on_adapter() {
        let instance = smoke_instance();
        let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        })) {
            Ok(adapter) => adapter,
            Err(error) => {
                eprintln!("Source awake-lava adapter fixture unavailable: {error}");
                return;
            }
        };
        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        assert!(
            adapter_limits.max_storage_buffers_per_shader_stage >= 5,
            "awake-lava source subset requires five storage buffers: {info:?}"
        );
        let mut required_limits = wgpu::Limits::default();
        required_limits.max_storage_buffers_per_shader_stage = 5;
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("25124 source sim.predict awake-lava test"),
            required_features: wgpu::Features::empty(),
            required_limits,
            ..Default::default()
        }))
        .expect("request awake-lava source adapter");

        let input = particles();
        assert_eq!(input.len(), N);
        let initial_positions = input
            .iter()
            .map(|particle| particle.position)
            .collect::<Vec<_>>();
        let initial_velocities = input
            .iter()
            .map(|particle| particle.velocity)
            .collect::<Vec<_>>();
        let position_data = vec4_bytes(&initial_positions);
        let velocity_data = vec4_bytes(&initial_velocities);
        let words = fixture_words();
        let voxel_data = words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<_>>();
        let body_slots = 3;
        let sim_data = sim_bytes(0);
        let sim_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("awake-lava Sim 160B"),
            contents: &sim_data,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let storage_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let positions = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("awake-lava pos vec4"),
            contents: &position_data,
            usage: storage_usage,
        });
        let velocities = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("awake-lava vel/material vec4"),
            contents: &velocity_data,
            usage: storage_usage,
        });
        let predicted = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("awake-lava pred vec4"),
            contents: &vec![0_u8; N * 16],
            usage: storage_usage,
        });
        let voxels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("awake-lava voxel/packed-shape words"),
            contents: &voxel_data,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bodies = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("awake-lava 48B body proxies"),
            size: (body_slots * 48) as u64,
            usage: storage_usage,
            mapped_at_creation: false,
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("source sim.predict awake-lava subset [0,1,2,3,8,12]"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(160),
                    },
                    count: None,
                },
                storage_entry(1, false, (N * 16) as u64),
                storage_entry(2, false, (N * 16) as u64),
                storage_entry(3, false, (N * 16) as u64),
                storage_entry(8, true, voxel_data.len() as u64),
                storage_entry(12, true, (body_slots * 48) as u64),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("source sim.predict awake-lava shared collision helpers"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../../assets/shaders/liquid_source_pbf.wgsl"
            ))),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("source awake-lava pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("source predict awake-lava branch probe"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("source_predict_awake_lava_voxel_body_probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("awake-lava source sparse resources"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: sim_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: predicted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: voxels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: bodies.as_entire_binding(),
                },
            ],
        });

        // The same compiled pipeline consumes three different body snapshots:
        // one body; two overlapping bodies in source order; then reversed order.
        // A fourth run moves the first proxy to prove that the same GPU resource
        // is refreshed between dispatches rather than baked into a fixture.
        let one_body = vec![body(
            [2.5, 2.0, -2.0],
            [3.5, 5.0, 2.0],
            [100.0, 200.0, 300.0],
        )];
        let body_a = body([5.5, 2.0, -2.0], [6.5, 5.0, 2.0], [0.0; 3]);
        let body_b = body([5.3, 2.0, -2.0], [6.3, 5.0, 2.0], [0.0; 3]);
        let multiple_ab = vec![one_body[0], body_a, body_b];
        let multiple_ba = vec![one_body[0], body_b, body_a];
        let moved_body = vec![body([7.7, 2.0, -2.0], [8.3, 5.0, 2.0], [-100.0, 0.0, 0.0])];
        let precedence_body = vec![body([-1.25, 2.0, -2.0], [-0.95, 3.0, -1.0], [0.0; 3])];
        let runs: [&[Body]; 5] = [
            &one_body,
            &multiple_ab,
            &multiple_ba,
            &moved_body,
            &precedence_body,
        ];

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("awake-lava 5-run SoA readback"),
            size: (5 * N * 48) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        for (run_index, bodies_for_run) in runs.iter().enumerate() {
            let sim = sim_bytes(bodies_for_run.len());
            queue.write_buffer(&sim_buffer, 0, &sim);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("source awake-lava dispatch and readback"),
            });
            upload_run(
                &queue,
                &mut encoder,
                &pipeline,
                &bind_group,
                &positions,
                &velocities,
                &predicted,
                &readback,
                &position_data,
                &velocity_data,
                &bodies,
                bodies_for_run,
                run_index,
            );
            queue.submit([encoder.finish()]);
            // Queue writes made by the next iteration follow this submission;
            // wgpu guarantees the buffer update/dispatch ordering on this queue.
        }

        let slice = readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(60)),
            })
            .expect("wait for awake-lava four-dispatch fixture");
        receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("awake-lava readback callback")
            .expect("map awake-lava readback");
        let mapped = slice
            .get_mapped_range()
            .expect("mapped awake-lava readback");

        for (run_index, bodies_for_run) in runs.iter().enumerate() {
            let base = run_index * N * 48;
            for particle_index in 0..N {
                let expected = oracle(
                    input[particle_index],
                    DT,
                    0.05,
                    RADIUS,
                    -60,
                    &words,
                    bodies_for_run,
                );
                let actual_position = read_vec4(&mapped[base..], particle_index);
                let actual_velocity = read_vec4(&mapped[base + N * 16..], particle_index);
                let actual_prediction = read_vec4(&mapped[base + N * 32..], particle_index);

                assert_eq!(
                    actual_position[3], expected.0[3],
                    "alive marker exact mismatch run={run_index} particle={particle_index}"
                );
                assert!(
                    (actual_velocity[3] - expected.1[3]).abs() < 1.0e-4,
                    "encoded heat/material mismatch run={run_index} particle={particle_index}: GPU={} CPU={}",
                    actual_velocity[3],
                    expected.1[3]
                );
                assert_eq!(
                    actual_velocity[..3],
                    input[particle_index].velocity[..3],
                    "awake-lava branch must not apply body velocity/impulse run={run_index} particle={particle_index}"
                );
                for component in 0..3 {
                    assert!(
                        (actual_prediction[component] - expected.2[component]).abs() < 2.0e-5,
                        "position mismatch run={run_index} particle={particle_index} component={component}: GPU={} CPU={}",
                        actual_prediction[component],
                        expected.2[component]
                    );
                }
                assert_eq!(
                    actual_prediction[3], expected.2[3],
                    "prediction alive state exact mismatch run={run_index} particle={particle_index}"
                );
                assert_eq!(
                    actual_position[..3],
                    expected.0[..3],
                    "original position xyz must remain unchanged run={run_index} particle={particle_index}"
                );
            }
        }

        // The oracle assertions below make sure the matrix really reaches the
        // source cases rather than merely comparing a path that never collided.
        let first_run_expected = oracle(input[1], DT, 0.05, RADIUS, -60, &words, &one_body);
        assert!(
            first_run_expected.2[0] < -1.0,
            "full-block sweep should stop before its +X face"
        );
        let shape_lower = oracle(input[10], DT, 0.05, RADIUS, -60, &words, &[]);
        assert!(
            shape_lower.2[1] < 2.25 && shape_lower.2[3] == 1.0,
            "lower-inclusive shape interval keeps cold lava alive and pushes below its lower face"
        );
        let shape_side = oracle(input[12], DT, 0.05, RADIUS, -60, &words, &[]);
        assert!(
            shape_side.2[0] > 1.3 && shape_side.2[0] < 1.5,
            "horizontal sweep must stop before the occupied 1/16 shape column"
        );
        let shape_graze = oracle(input[23], DT, 0.05, RADIUS, -60, &words, &[]);
        assert_eq!(
            shape_graze.2[0], input[23].position[0],
            "exact upper horizontal sub-column edge leaves X unchanged"
        );
        assert_eq!(
            shape_graze.2[2], input[23].position[2],
            "exact upper horizontal sub-column edge leaves Z unchanged"
        );
        assert!(
            (shape_graze.2[1] - 2.45).abs() < 1.0e-6,
            "only the source gravity step changes Y at the empty upper edge"
        );
        let water_cool = oracle(input[24], DT, 0.05, RADIUS, -60, &words, &[]);
        assert!(
            (water_cool.1[3] - lava_mark(3, 0, 0, 0.19)).abs() < 1.0e-4,
            "voxel-under kind-3 water cooling writes source 0.19 mark"
        );
        assert_eq!(
            oracle(input[25], DT, 0.05, RADIUS, -60, &words, &[]).2,
            input[25].position,
            "initially out-of-region lava passes through unchanged"
        );
        let narrow_passage = oracle(input[26], DT, 0.05, RADIUS, -60, &words, &[]);
        assert!(
            (narrow_passage.2[0] - 1.6).abs() < 2.0e-5,
            "0.375m shape-column tunnel must admit a 0.2m diameter particle without collision"
        );
        let multi_ab = oracle(input[15], DT, 0.05, RADIUS, -60, &words, &multiple_ab);
        let multi_ba = oracle(input[15], DT, 0.05, RADIUS, -60, &words, &multiple_ba);
        assert_ne!(
            multi_ab.2[0], multi_ba.2[0],
            "body-order precedence fixture must be order-sensitive"
        );
        let moved_without = oracle(input[17], DT, 0.05, RADIUS, -60, &words, &one_body);
        let moved_with = oracle(input[17], DT, 0.05, RADIUS, -60, &words, &moved_body);
        assert_ne!(
            moved_without.2[0], moved_with.2[0],
            "moving AABB must change the collision result"
        );
        let voxel_only = oracle(input[1], DT, 0.05, RADIUS, -60, &words, &[]);
        let voxel_then_body = oracle(input[1], DT, 0.05, RADIUS, -60, &words, &precedence_body);
        assert!(
            (voxel_only.2[0] + 1.1005).abs() < 2.0e-5,
            "voxel phase must first stop at the full-block face"
        );
        assert!(
            (voxel_then_body.2[0] + 1.35).abs() < 2.0e-5,
            "subsequent body phase must resolve the post-voxel point and re-sweep from the original position"
        );
        assert!(
            voxel_then_body.2[0] < voxel_only.2[0] - 0.1,
            "voxel-then-body order must differ from voxel-only/body-after-unswept-goal"
        );
        assert_eq!(
            oracle(input[19], DT, 0.05, RADIUS, -60, &words, &[]).2,
            input[19].position,
            "non-lava particle is pass-through"
        );
        assert_eq!(
            oracle(input[20], DT, 0.05, RADIUS, -60, &words, &[]).2,
            input[20].position,
            "pre-admission particle is pass-through in this branch-only probe"
        );
        assert_eq!(
            oracle(input[21], DT, 0.05, RADIUS, -60, &words, &[]).2,
            input[21].position,
            "sleeping lava is pass-through in this branch-only probe"
        );

        drop(mapped);
        readback.unmap();
        eprintln!(
            "Source sim.predict awake-lava branch: {} ({:?}, {:?}); independent source CPU oracle vs 27 cases on five real dispatches (one, overlapping/reordered, moved-proxy and voxel/body-precedence snapshots), packed shapes, voxel sweep, lava death and pass-through paths passed",
            info.name, info.device_type, info.backend
        );
    }
}

#[cfg(test)]
mod voxel_snapshot_v2_consumer_tests {
    use crate::voxel::{
        BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry,
        CollisionShapeTable, DimensionBounds, SOURCE_CHUNKS_PER_TERRAIN_REGION, VoxelChunk,
        VoxelChunkRegion, VoxelCollisionSnapshot, VoxelSnapshotAvailability,
    };
    use std::collections::BTreeMap;

    const SOLVER_DIMS: [u32; 3] = [128, 96, 128];
    const SOURCE_SHAPE_WORDS: usize = 128;
    const SOURCE_SHAPE_CAPACITY: usize = 4096;

    #[derive(Debug)]
    struct PackedSolverRegion {
        origin: BlockPosition,
        dimensions: [u32; 3],
        world_id: String,
        world_revision: u64,
        shape_table_revision: u64,
        chunk_revisions: BTreeMap<[i64; 2], u64>,
        words: Vec<u32>,
    }

    fn validate_availability(
        availability: VoxelSnapshotAvailability,
        position: BlockPosition,
    ) -> Result<(), String> {
        match availability {
            VoxelSnapshotAvailability::Loaded => Ok(()),
            VoxelSnapshotAvailability::Unloaded => {
                Err(format!("source chunk is unloaded at {position:?}"))
            }
            VoxelSnapshotAvailability::Missing => {
                Err(format!("collision snapshot is missing {position:?}"))
            }
            VoxelSnapshotAvailability::OutOfDimension => Err(format!(
                "collision sample is outside world dimension at {position:?}"
            )),
        }
    }

    // Consumer-side, test-only adapter: pin the supplied world/table revisions,
    // require one aligned 128x128 source tile, rebase absolute block positions
    // into the dense solver [y,z,x] layout, and append source packed shape words.
    fn pack_solver_region(
        snapshot: &VoxelCollisionSnapshot<'_>,
        expected_world_id: &str,
        expected_world_revision: u64,
        expected_shape_revision: u64,
        expected_origin: BlockPosition,
        source_kinds: &BTreeMap<String, u8>,
    ) -> Result<PackedSolverRegion, String> {
        if snapshot.interface_version() != 2 {
            return Err("unsupported voxel collision snapshot version".to_owned());
        }
        if !snapshot.matches_revision(
            expected_world_id,
            expected_world_revision,
            expected_shape_revision,
        ) {
            return Err("snapshot revision token is stale".to_owned());
        }
        let origin = snapshot.origin();
        if origin != expected_origin {
            return Err(format!(
                "snapshot origin {origin:?} does not match solver rebase {expected_origin:?}"
            ));
        }
        if origin.x.rem_euclid(128) != 0 || origin.z.rem_euclid(128) != 0 {
            return Err("solver region must align to one 128m terrain tile in X/Z".to_owned());
        }
        let dimensions = snapshot.dimensions();
        if dimensions != SOLVER_DIMS {
            return Err(format!(
                "solver collision dimensions {dimensions:?} do not match {SOLVER_DIMS:?}"
            ));
        }

        let voxel_count =
            (SOLVER_DIMS[0] as usize) * (SOLVER_DIMS[1] as usize) * (SOLVER_DIMS[2] as usize);
        let records = snapshot.shape_table().records();
        if records.len() > SOURCE_SHAPE_CAPACITY {
            return Err("source shape table exceeds the 4096-record shader capacity".to_owned());
        }
        let mut words = vec![0_u32; voxel_count + records.len() * SOURCE_SHAPE_WORDS];
        let mut chunk_revisions = BTreeMap::<[i64; 2], u64>::new();
        let mut first_error = None;

        snapshot
            .for_each_cell(|position, sample| {
                if first_error.is_some() {
                    return;
                }
                if let Err(error) = validate_availability(sample.availability, position) {
                    first_error = Some(error);
                    return;
                }
                let Some(chunk_revision) = sample.chunk_revision else {
                    first_error = Some(format!(
                        "Loaded sample {position:?} omitted its source chunk revision"
                    ));
                    return;
                };
                match chunk_revisions.entry(sample.source_chunk_coord) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(chunk_revision);
                    }
                    std::collections::btree_map::Entry::Occupied(entry)
                        if *entry.get() != chunk_revision =>
                    {
                        first_error = Some(format!(
                            "source chunk {:?} changed revision during one borrowed snapshot",
                            sample.source_chunk_coord
                        ));
                        return;
                    }
                    _ => {}
                }

                let kind = if let Some(state) = sample.state {
                    match source_kinds.get(&state.block_id.to_string()) {
                        Some(kind) => *kind,
                        None => {
                            first_error = Some(format!(
                                "no source voxel-kind mapping exists for {}",
                                state.block_id
                            ));
                            return;
                        }
                    }
                } else {
                    0 // canonical loaded air only; absence/unload is never mapped to air.
                };
                let shape_id = usize::from(sample.collision_shape_id);
                if shape_id > records.len() || shape_id > SOURCE_SHAPE_CAPACITY {
                    first_error = Some(format!(
                        "shape ID {} is absent from the pinned source table",
                        sample.collision_shape_id
                    ));
                    return;
                }

                let local_x = (position.x - origin.x) as usize;
                let local_y = (position.y - origin.y) as usize;
                let local_z = (position.z - origin.z) as usize;
                let dense_index = (local_y * SOLVER_DIMS[2] as usize + local_z)
                    * SOLVER_DIMS[0] as usize
                    + local_x;
                words[dense_index] = u32::from(kind) | (u32::from(sample.collision_shape_id) << 18);
            })
            .map_err(|error| format!("snapshot traversal failed: {error}"))?;
        if let Some(error) = first_error {
            return Err(error);
        }

        for (record_index, record) in records.iter().enumerate() {
            let expected_id = u16::try_from(record_index + 1)
                .map_err(|_| "source shape ID overflows u16".to_owned())?;
            if record.shape_id != expected_id || record.columns.len() != 256 {
                return Err(format!(
                    "shape record {} is not contiguous 256-column source ABI data",
                    record.shape_id
                ));
            }
            let record_base = voxel_count + record_index * SOURCE_SHAPE_WORDS;
            for word_index in 0..SOURCE_SHAPE_WORDS {
                let column_a = record.columns[word_index * 2];
                let column_b = record.columns[word_index * 2 + 1];
                let interval_a =
                    u32::from(column_a.lower_32nds) | (u32::from(column_a.upper_32nds) << 8);
                let interval_b =
                    u32::from(column_b.lower_32nds) | (u32::from(column_b.upper_32nds) << 8);
                words[record_base + word_index] = interval_a | (interval_b << 16);
            }
        }

        // Re-check the pinned token after the full CPU pack. A caller must also
        // compare this receipt with its current event-feed/world token before
        // accepting the eventual queue submission.
        if !snapshot.matches_revision(
            expected_world_id,
            expected_world_revision,
            expected_shape_revision,
        ) {
            return Err("snapshot revision changed while packing".to_owned());
        }

        Ok(PackedSolverRegion {
            origin,
            dimensions,
            world_id: snapshot.world_id().to_owned(),
            world_revision: snapshot.world_revision(),
            shape_table_revision: snapshot.shape_table_revision(),
            chunk_revisions,
            words,
        })
    }

    fn full_tile_region(
        bounds: DimensionBounds,
        registry: &BlockStateRegistry,
        stone_writes: &[BlockPosition],
    ) -> VoxelChunkRegion {
        let mut chunks = Vec::new();
        for chunk_z in 0..SOURCE_CHUNKS_PER_TERRAIN_REGION {
            for chunk_x in 0..SOURCE_CHUNKS_PER_TERRAIN_REGION {
                chunks.push(VoxelChunk::new([chunk_x, chunk_z], bounds).unwrap());
            }
        }
        for position in stone_writes {
            let address = crate::voxel::block_chunk_address(position.x, position.z);
            let chunk = chunks
                .iter_mut()
                .find(|chunk| chunk.chunk_coord == [address.chunk_x, address.chunk_z])
                .unwrap();
            chunk
                .set_block_state_registered(
                    *position,
                    BlockStateKey::simple("minecraft:stone").unwrap(),
                    registry,
                )
                .unwrap();
        }
        VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap()
    }

    #[test]
    fn snapshot_v2_consumer_packs_solver_tile_and_rejects_stale_or_incomplete_inputs() {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();
        let shapes = CollisionShapeTable::from_registry(&registry).unwrap();
        let region = full_tile_region(
            bounds,
            &registry,
            &[
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockPosition {
                    x: 64,
                    y: 20,
                    z: 64,
                },
            ],
        );
        let unloaded = std::collections::BTreeSet::new();
        let origin = BlockPosition { x: 0, y: -64, z: 0 };
        let snapshot = VoxelCollisionSnapshot::new(
            "fixture-world",
            41,
            origin,
            SOLVER_DIMS,
            bounds,
            &region,
            &registry,
            &shapes,
            &unloaded,
        )
        .unwrap();
        let source_kinds = BTreeMap::from([("minecraft:stone".to_owned(), 1_u8)]);
        let packed = pack_solver_region(
            &snapshot,
            "fixture-world",
            41,
            shapes.revision(),
            origin,
            &source_kinds,
        )
        .unwrap();

        assert_eq!(packed.origin, origin);
        assert_eq!(packed.dimensions, SOLVER_DIMS);
        assert_eq!(packed.world_id, "fixture-world");
        assert_eq!(packed.world_revision, 41);
        assert_eq!(packed.shape_table_revision, shapes.revision());
        assert_eq!(packed.chunk_revisions.len(), 64);
        assert!(packed.chunk_revisions.contains_key(&[0, 0]));
        let dense_count = (128 * 96 * 128) as usize;
        let stone_index = (((0_i32 - origin.y) as usize * 128) * 128) as usize;
        assert_eq!(packed.words[stone_index], 1 | (1 << 18));
        let air_index = stone_index + 1;
        assert_eq!(packed.words[air_index], 0);
        assert_eq!(packed.words.len(), dense_count + 128);
        assert_eq!(
            packed.words[dense_count], 0x2000_2000,
            "two [0,32] vertical intervals must pack into the source's low/high 16-bit columns"
        );

        assert!(
            pack_solver_region(
                &snapshot,
                "other-world",
                41,
                shapes.revision(),
                origin,
                &source_kinds,
            )
            .unwrap_err()
            .contains("stale")
        );
        assert!(
            pack_solver_region(
                &snapshot,
                "fixture-world",
                42,
                shapes.revision(),
                origin,
                &source_kinds,
            )
            .unwrap_err()
            .contains("stale")
        );
        assert!(
            pack_solver_region(
                &snapshot,
                "fixture-world",
                41,
                shapes.revision() + 1,
                origin,
                &source_kinds,
            )
            .unwrap_err()
            .contains("stale")
        );
        assert!(
            pack_solver_region(
                &snapshot,
                "fixture-world",
                41,
                shapes.revision(),
                BlockPosition {
                    x: 128,
                    y: -64,
                    z: 0
                },
                &source_kinds,
            )
            .unwrap_err()
            .contains("rebase")
        );

        let loaded_air = snapshot.sample(BlockPosition { x: 1, y: 0, z: 0 }).unwrap();
        assert_eq!(loaded_air.availability, VoxelSnapshotAvailability::Loaded);
        assert!(loaded_air.state.is_none());

        // A region is a complete 8x8 chunk tile. A wider bounded view can
        // explicitly distinguish adjacent Unloaded from Missing; neither is air.
        let adjacent_unloaded = std::collections::BTreeSet::from([[8, 0]]);
        let extended = VoxelCollisionSnapshot::new(
            "fixture-world",
            41,
            origin,
            [144, 96, 128],
            bounds,
            &region,
            &registry,
            &shapes,
            &adjacent_unloaded,
        )
        .unwrap();
        let unloaded_sample = extended
            .sample(BlockPosition { x: 128, y: 0, z: 0 })
            .unwrap();
        assert_eq!(
            unloaded_sample.availability,
            VoxelSnapshotAvailability::Unloaded
        );
        assert!(
            validate_availability(
                unloaded_sample.availability,
                BlockPosition { x: 128, y: 0, z: 0 }
            )
            .is_err()
        );

        let incomplete_chunks = (0..SOURCE_CHUNKS_PER_TERRAIN_REGION)
            .flat_map(|chunk_z| {
                (0..SOURCE_CHUNKS_PER_TERRAIN_REGION).filter_map(move |chunk_x| {
                    if [chunk_x, chunk_z] == [7, 7] {
                        None
                    } else {
                        Some(VoxelChunk::new([chunk_x, chunk_z], bounds).unwrap())
                    }
                })
            })
            .collect::<Vec<_>>();
        assert!(
            VoxelChunkRegion::new([0, 0], [0, 0], incomplete_chunks).is_err(),
            "a missing chunk within the selected 128x128 tile must prevent snapshot construction, never become air"
        );

        let no_unloaded_marker = std::collections::BTreeSet::new();
        let missing_view = VoxelCollisionSnapshot::new(
            "fixture-world",
            41,
            origin,
            [144, 96, 128],
            bounds,
            &region,
            &registry,
            &shapes,
            &no_unloaded_marker,
        )
        .unwrap();
        let missing_sample = missing_view
            .sample(BlockPosition { x: 128, y: 0, z: 0 })
            .unwrap();
        assert_eq!(
            missing_sample.availability,
            VoxelSnapshotAvailability::Missing
        );
        assert!(
            validate_availability(
                missing_sample.availability,
                BlockPosition { x: 128, y: 0, z: 0 }
            )
            .is_err()
        );
        let out_of_dimension = extended
            .sample(BlockPosition { x: 0, y: 320, z: 0 })
            .unwrap();
        assert_eq!(
            out_of_dimension.availability,
            VoxelSnapshotAvailability::OutOfDimension
        );
        assert!(
            validate_availability(
                out_of_dimension.availability,
                BlockPosition { x: 0, y: 320, z: 0 }
            )
            .is_err()
        );

        // Re-published region/revision with a second mutation changes the
        // per-chunk revision stamp; consumers must re-upload that chunk.
        let newer_region = full_tile_region(
            bounds,
            &registry,
            &[
                BlockPosition { x: 0, y: 0, z: 0 },
                BlockPosition { x: 1, y: 0, z: 0 },
            ],
        );
        let newer_unloaded = std::collections::BTreeSet::new();
        let newer_snapshot = VoxelCollisionSnapshot::new(
            "fixture-world",
            42,
            origin,
            SOLVER_DIMS,
            bounds,
            &newer_region,
            &registry,
            &shapes,
            &newer_unloaded,
        )
        .unwrap();
        let newer_packed = pack_solver_region(
            &newer_snapshot,
            "fixture-world",
            42,
            shapes.revision(),
            origin,
            &source_kinds,
        )
        .unwrap();
        assert!(
            newer_packed.chunk_revisions[&[0, 0]] > packed.chunk_revisions[&[0, 0]],
            "new source chunk revision must invalidate the cached chunk payload"
        );
        assert_ne!(newer_packed.world_revision, packed.world_revision);
    }
}
