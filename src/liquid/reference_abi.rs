//! Sparse source-compatible PBF storage layouts and shared ABI records.
//!
//! These layouts intentionally preserve the original GLSL binding numbers.
//! They are prepared independently from the partial contiguous AoS PBF layout.

use bevy::{
    prelude::*,
    render::render_resource::{
        BindGroupLayoutDescriptor, BindGroupLayoutEntries, ShaderStages,
        binding_types::{storage_buffer, storage_buffer_read_only, uniform_buffer},
        encase::ShaderType,
    },
};

use super::sim_params::ReferenceSimParams;

pub const BINDING_SIM: u32 = 0;
pub const BINDING_POS: u32 = 1;
pub const BINDING_VEL: u32 = 2;
pub const BINDING_PRED: u32 = 3;
pub const BINDING_PRED2: u32 = 4;
#[allow(dead_code)] // Used by the not-yet-ported source constraint stages.
pub const BINDING_LAMBDA: u32 = 5;
pub const BINDING_CELL_COUNT: u32 = 6;
pub const BINDING_CELL_ITEMS: u32 = 7;
pub const BINDING_VOXELS: u32 = 8;
pub const BINDING_FILL: u32 = 9;
#[allow(dead_code)] // Consumed by the separate SWE/fine exchange stages.
pub const BINDING_FLOW: u32 = 10;
pub const BINDING_PACKED: u32 = 11;
pub const BINDING_BODIES: u32 = 12;
#[allow(dead_code)] // Used by the not-yet-ported descriptor/compaction stages.
pub const BINDING_ANISOTROPY: u32 = 13;
#[allow(dead_code)]
pub const BINDING_POS2: u32 = 14;
#[allow(dead_code)]
pub const BINDING_VEL2: u32 = 15;
#[allow(dead_code)]
pub const BINDING_COUNTER: u32 = 16;
pub const BINDING_NEIGHBORS: u32 = 17;
pub const BINDING_NEIGHBOR_COUNTS: u32 = 18;
pub const BINDING_SWE_STATE: u32 = 19;
pub const BINDING_SWE_DEPOSIT: u32 = 20;
pub const BINDING_FINE_STATE: u32 = 21;
pub const BINDING_FINE_DEPOSIT: u32 = 22;
pub const BINDING_FINE_REST: u32 = 23;

/// Original GLSL `Body` storage record: three aligned vec4 values (48 bytes).
/// The upload buffer remains a flat vec4 stream; each consecutive group of
/// three values is one record, matching this storage-array stride.
#[derive(Clone, Copy, Debug, PartialEq, ShaderType)]
pub(crate) struct ReferencePbfBody {
    pub min: Vec4,
    pub max: Vec4,
    pub velocity: Vec4,
}

pub const REFERENCE_BODY_RECORD_BYTES: u64 = 48;

/// Sparse layout consumed by the source-aligned prediction shader.
///
/// Grid bindings 19-23 are always present; when their region resolutions are
/// zero, one-element uninitialized placeholders are bound until their real
/// solvers are implemented. The disabled Sim.e.z / Sim.f.z values prevent
/// shader access to these placeholder records.
pub(crate) fn predict_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_POS, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VEL, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_CELL_COUNT, storage_buffer::<Vec<u32>>(false)),
            (BINDING_CELL_ITEMS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_VOXELS, storage_buffer_read_only::<Vec<u32>>(false)),
            (BINDING_FILL, storage_buffer::<Vec<u32>>(false)),
            (BINDING_PACKED, storage_buffer::<Vec<u32>>(false)),
            (
                BINDING_BODIES,
                storage_buffer_read_only::<Vec<ReferencePbfBody>>(false),
            ),
            (
                BINDING_SWE_STATE,
                storage_buffer_read_only::<Vec<Vec4>>(false),
            ),
            (BINDING_SWE_DEPOSIT, storage_buffer::<Vec<u32>>(false)),
            (
                BINDING_FINE_STATE,
                storage_buffer_read_only::<Vec<Vec4>>(false),
            ),
            (BINDING_FINE_DEPOSIT, storage_buffer::<Vec<u32>>(false)),
            (
                BINDING_FINE_REST,
                storage_buffer_read_only::<Vec<f32>>(false),
            ),
        ),
    );

    BindGroupLayoutDescriptor::new("25124 reference PBF predict sparse ABI", &entries)
}

/// Sparse layout consumed by the source-aligned finalization shader.
pub(crate) fn finalize_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_POS, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VEL, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED2, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VOXELS, storage_buffer_read_only::<Vec<u32>>(false)),
            (BINDING_PACKED, storage_buffer::<Vec<u32>>(false)),
            (
                BINDING_BODIES,
                storage_buffer_read_only::<Vec<ReferencePbfBody>>(false),
            ),
            (BINDING_NEIGHBORS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_NEIGHBOR_COUNTS, storage_buffer::<Vec<u32>>(false)),
        ),
    );

    BindGroupLayoutDescriptor::new("25124 reference PBF finalize sparse ABI", &entries)
}

/// Original `sim.delta.comp` sparse layout [0,1,2,3,4,5,8,12,17,18].
/// Voxel words and body proxies are read-only; all particle SSBO declarations
/// remain writable to preserve the original GLSL access contract.
pub(crate) fn source_delta_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_POS, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VEL, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED2, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_LAMBDA, storage_buffer::<Vec<f32>>(false)),
            (BINDING_VOXELS, storage_buffer_read_only::<Vec<u32>>(false)),
            (
                BINDING_BODIES,
                storage_buffer_read_only::<Vec<ReferencePbfBody>>(false),
            ),
            (BINDING_NEIGHBORS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_NEIGHBOR_COUNTS, storage_buffer::<Vec<u32>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.delta sparse ABI", &entries)
}

/// Original `sim.lambda.comp` sparse layout [0,1,2,3,5,17,18].
pub(crate) fn source_lambda_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_POS, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VEL, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_LAMBDA, storage_buffer::<Vec<f32>>(false)),
            (BINDING_NEIGHBORS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_NEIGHBOR_COUNTS, storage_buffer::<Vec<u32>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.lambda sparse ABI", &entries)
}

/// Original `sim.commit.comp` sparse layout [0,3,4].
pub(crate) fn source_commit_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED2, storage_buffer::<Vec<Vec4>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.commit sparse ABI", &entries)
}

/// Original `sim.velocity.comp` sparse layout [0,1,3,4].
pub(crate) fn source_velocity_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_POS, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED2, storage_buffer::<Vec<Vec4>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.velocity sparse ABI", &entries)
}

/// Sparse layouts for the first source-order PBF hash and neighborhood stages.
///
/// Original `sim.clear.comp` resource layout: Sim(0) and cell-count atomics(6).
pub(crate) fn source_clear_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_CELL_COUNT, storage_buffer::<Vec<u32>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.clear sparse ABI", &entries)
}

/// Original `sim.insert.comp` resource layout: Sim(0), pred(3),
/// cell-count atomics(6), and cell items(7).
pub(crate) fn source_insert_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_CELL_COUNT, storage_buffer::<Vec<u32>>(false)),
            (BINDING_CELL_ITEMS, storage_buffer::<Vec<u32>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.insert sparse ABI", &entries)
}

/// Original `sim.gather.comp` resource layout. GLSL declares its SSBOs
/// read/write, so these descriptors intentionally remain writable.
pub(crate) fn source_gather_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_VEL, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_PRED, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_CELL_COUNT, storage_buffer::<Vec<u32>>(false)),
            (BINDING_CELL_ITEMS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_NEIGHBORS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_NEIGHBOR_COUNTS, storage_buffer::<Vec<u32>>(false)),
        ),
    );
    BindGroupLayoutDescriptor::new("25124 source sim.gather sparse ABI", &entries)
}

/// The original GLSL resources are Sim(0), pos(1), vel(2), voxels(8),
/// anisotropy output(13), neighbors(17), and neighbor counts(18).
pub(crate) fn anisotropy_layout() -> BindGroupLayoutDescriptor {
    let entries = BindGroupLayoutEntries::with_indices(
        ShaderStages::COMPUTE,
        (
            (BINDING_SIM, uniform_buffer::<ReferenceSimParams>(false)),
            (BINDING_POS, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VEL, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_VOXELS, storage_buffer_read_only::<Vec<u32>>(false)),
            (BINDING_ANISOTROPY, storage_buffer::<Vec<Vec4>>(false)),
            (BINDING_NEIGHBORS, storage_buffer::<Vec<u32>>(false)),
            (BINDING_NEIGHBOR_COUNTS, storage_buffer::<Vec<u32>>(false)),
        ),
    );

    BindGroupLayoutDescriptor::new("25124 reference anisotropy sparse ABI", &entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_binding_constants_retain_original_dense_range_and_sparse_use() {
        assert_eq!(
            [
                BINDING_SIM,
                BINDING_POS,
                BINDING_VEL,
                BINDING_PRED,
                BINDING_PRED2,
                BINDING_LAMBDA,
                BINDING_CELL_COUNT,
                BINDING_CELL_ITEMS,
                BINDING_VOXELS,
                BINDING_FILL,
                BINDING_FLOW,
                BINDING_PACKED,
                BINDING_BODIES,
                BINDING_ANISOTROPY,
                BINDING_POS2,
                BINDING_VEL2,
                BINDING_COUNTER,
                BINDING_NEIGHBORS,
                BINDING_NEIGHBOR_COUNTS,
                BINDING_SWE_STATE,
                BINDING_SWE_DEPOSIT,
                BINDING_FINE_STATE,
                BINDING_FINE_DEPOSIT,
                BINDING_FINE_REST,
            ],
            std::array::from_fn(|index| index as u32)
        );
    }

    #[test]
    fn predict_layout_preserves_original_sparse_binding_numbers() {
        let layout = predict_layout();
        let bindings = layout
            .entries
            .iter()
            .map(|entry| entry.binding)
            .collect::<Vec<_>>();
        assert_eq!(
            bindings,
            vec![0, 1, 2, 3, 6, 7, 8, 9, 11, 12, 19, 20, 21, 22, 23]
        );
    }

    #[test]
    fn finalize_layout_preserves_original_sparse_binding_numbers() {
        let layout = finalize_layout();
        let bindings = layout
            .entries
            .iter()
            .map(|entry| entry.binding)
            .collect::<Vec<_>>();
        assert_eq!(bindings, vec![0, 1, 2, 3, 4, 8, 11, 12, 17, 18]);
    }

    #[test]
    fn source_pbf_stage_layouts_preserve_original_sparse_binding_numbers() {
        let bindings = |layout: BindGroupLayoutDescriptor| {
            layout
                .entries
                .iter()
                .map(|entry| entry.binding)
                .collect::<Vec<_>>()
        };
        assert_eq!(bindings(source_clear_layout()), vec![0, 6]);
        assert_eq!(bindings(source_insert_layout()), vec![0, 3, 6, 7]);
        assert_eq!(
            bindings(source_gather_layout()),
            vec![0, 2, 3, 6, 7, 17, 18]
        );
        assert_eq!(
            bindings(source_lambda_layout()),
            vec![0, 1, 2, 3, 5, 17, 18]
        );
        assert_eq!(bindings(source_commit_layout()), vec![0, 3, 4]);
        assert_eq!(bindings(source_velocity_layout()), vec![0, 1, 3, 4]);
        assert_eq!(
            bindings(source_delta_layout()),
            vec![0, 1, 2, 3, 4, 5, 8, 12, 17, 18]
        );
    }

    #[test]
    fn anisotropy_layout_preserves_original_sparse_binding_numbers() {
        let layout = anisotropy_layout();
        let bindings = layout
            .entries
            .iter()
            .map(|entry| entry.binding)
            .collect::<Vec<_>>();
        assert_eq!(bindings, vec![0, 1, 2, 8, 13, 17, 18]);
    }

    #[test]
    fn source_body_record_is_three_vec4_values() {
        assert_eq!(
            ReferencePbfBody::min_size().get(),
            REFERENCE_BODY_RECORD_BYTES
        );
    }
}
