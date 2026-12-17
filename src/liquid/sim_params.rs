//! Shared 160-byte parameter ABI used by the original predict/finalize,
//! voxel, and anisotropy compute kernels.
//!
//! Keep the ten vec4 slots and their order stable. This is deliberately
//! separate from the port's compact PBF-specific uniform: the original
//! simulation shaders read these named slots and are not ABI-compatible with
//! that smaller struct.

use bevy::{prelude::*, render::render_resource::encase::ShaderType};

use super::{
    PbfCollisionWorld, PbfGpuSettings, PbfKernelParameters, REFERENCE_BUCKET_CAPACITY,
    REFERENCE_HASH_BUCKETS,
};

pub const REFERENCE_SIM_PARAMS_BYTES: u64 = 160;
pub const REFERENCE_SIM_REGION: IVec3 = IVec3::new(128, 96, 128);
pub const REFERENCE_SWE_RESOLUTION: i32 = 512;
pub const REFERENCE_FINE_RESOLUTION: i32 = 1024;
pub const REFERENCE_FINE_REFINEMENT: i32 = 16;

/// Original control-mask bits stored in Sim.e.w.
///
/// The source host assembles this transient mask only while simulation is live:
/// bit 0/1 come from dropKinds (drop water / drop lava); bit 2 is a one-tick
/// wake-all request after restoring lava marks; bit 3 is set while a live-lava
/// population is about to compact. Prediction consumes bits 0–2. Gather and
/// anisotropy consume bit 3 to include sleeping lava instead of filtering it.
pub const SIM_CONTROL_DROP_WATER: i32 = 1 << 0;
pub const SIM_CONTROL_DROP_LAVA: i32 = 1 << 1;
pub const SIM_CONTROL_WAKE_LAVA_ALL: i32 = 1 << 2;
pub const SIM_CONTROL_INCLUDE_SLEEPING_LAVA: i32 = 1 << 3;

/// Compatibility name: the source host raises this bit during compaction.
pub const SIM_CONTROL_LAVA_COMPACTION: i32 = SIM_CONTROL_INCLUDE_SLEEPING_LAVA;

/// The original Sim std140 uniform: ten 16-byte vector slots, exactly 160 B.
#[derive(Clone, Copy, Debug, PartialEq, ShaderType)]
pub(crate) struct ReferenceSimParams {
    pub counts: UVec4,
    pub dims: IVec4,
    pub origin: IVec4,
    pub a: Vec4,
    pub b: Vec4,
    pub c: Vec4,
    pub d: Vec4,
    pub e: IVec4,
    pub f: IVec4,
    pub g: Vec4,
}

impl ReferenceSimParams {
    /// Builds the current collision/PBF projection of the source Sim block.
    ///
    /// The source uses a fixed 128x96x128 liquid region and absolute anchor Y;
    /// this port currently stores collision coordinates relative to its solver
    /// anchor, so dims.w is zero and dims.xyz reflect the uploaded collision
    /// region. SWE/fine origins and the lava wake sphere stay disabled until
    /// their owning world resources are connected.
    pub fn from_current_runtime(
        particle_count: u32,
        frame_index: u32,
        settings: PbfGpuSettings,
        collision: &PbfCollisionWorld,
    ) -> Self {
        let kernel = PbfKernelParameters::from_reference();
        let h = kernel.smoothing_radius_m;
        let poly6 = kernel.poly6_coefficient;
        let spiky = kernel.spiky_coefficient;
        let dq = 0.2 * h;
        let w_dq = poly6 * (h * h - dq * dq).powi(3);
        let substeps = settings.substeps.clamp(2, 4);
        let dt = (settings.fixed_delta_seconds / substeps as f32).min(0.008333334);
        let thickness_share = if settings.thickness_share.is_finite() {
            settings.thickness_share.clamp(0.0, 10.0)
        } else {
            0.0
        };
        let dimensions = collision.dimensions().as_ivec3();
        let body_count = collision.bodies().len() as i32;

        Self {
            counts: UVec4::new(
                particle_count,
                REFERENCE_HASH_BUCKETS as u32 - 1,
                REFERENCE_BUCKET_CAPACITY as u32,
                frame_index,
            ),
            dims: dimensions.extend(0),
            origin: collision.origin_cells().extend(body_count),
            a: Vec4::new(dt, h, kernel.rest_density, kernel.relaxation),
            b: Vec4::new(0.03125, settings.gravity.y, 8.0e-4, 1.0 / w_dq),
            c: Vec4::new(poly6, spiky, 0.02 * thickness_share, 0.985),
            d: Vec4::new(0.05, 0.7, 4.0, 2.4414062e-4),
            // Sim.e is (anchor.x - swe.origin.x, anchor.z - swe.origin.z,
            // swe resolution, source control flags). No SWE region is active yet.
            e: IVec4::ZERO,
            // Sim.f is (fine origin relative to anchor, fine resolution, scale).
            // A zero resolution disables the fine solver while preserving scale 16.
            f: IVec4::new(0, 0, 0, REFERENCE_FINE_REFINEMENT),
            // Sim.g is the local-space lava wake sphere (xyz center, w radius).
            g: Vec4::ZERO,
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::render::render_resource::encase::UniformBuffer as EncasedUniformBuffer;

    use super::*;

    #[test]
    fn sim_control_mask_matches_original_shader_consumers() {
        assert_eq!(SIM_CONTROL_DROP_WATER, 0x1);
        assert_eq!(SIM_CONTROL_DROP_LAVA, 0x2);
        assert_eq!(SIM_CONTROL_WAKE_LAVA_ALL, 0x4);
        assert_eq!(SIM_CONTROL_INCLUDE_SLEEPING_LAVA, 0x8);
        assert_eq!(
            SIM_CONTROL_LAVA_COMPACTION,
            SIM_CONTROL_INCLUDE_SLEEPING_LAVA
        );

        let all = SIM_CONTROL_DROP_WATER
            | SIM_CONTROL_DROP_LAVA
            | SIM_CONTROL_WAKE_LAVA_ALL
            | SIM_CONTROL_INCLUDE_SLEEPING_LAVA;
        assert_eq!(all, 0xF);
        assert_eq!(
            SIM_CONTROL_DROP_WATER
                & (SIM_CONTROL_DROP_LAVA
                    | SIM_CONTROL_WAKE_LAVA_ALL
                    | SIM_CONTROL_INCLUDE_SLEEPING_LAVA),
            0
        );
        assert_eq!(
            SIM_CONTROL_DROP_LAVA & (SIM_CONTROL_WAKE_LAVA_ALL | SIM_CONTROL_INCLUDE_SLEEPING_LAVA),
            0
        );
        assert_eq!(
            SIM_CONTROL_WAKE_LAVA_ALL & SIM_CONTROL_INCLUDE_SLEEPING_LAVA,
            0
        );
    }

    #[test]
    fn reference_sim_uniform_is_exactly_160_bytes() {
        assert_eq!(
            ReferenceSimParams::min_size().get(),
            REFERENCE_SIM_PARAMS_BYTES
        );
        assert_eq!(REFERENCE_SIM_REGION, IVec3::new(128, 96, 128));
        assert_eq!(REFERENCE_SWE_RESOLUTION, 512);
        assert_eq!(REFERENCE_FINE_RESOLUTION, 1024);
        assert_eq!(REFERENCE_FINE_REFINEMENT, 16);
    }

    #[test]
    fn reference_sim_uniform_serializes_each_source_slot_at_its_exact_offset() {
        let params = ReferenceSimParams {
            counts: UVec4::new(0x0102_0304, 0x1112_1314, 0x2122_2324, 0x3132_3334),
            dims: IVec4::new(-1, -2, -3, -4),
            origin: IVec4::new(-11, -12, -13, 14),
            a: Vec4::new(1.25, 2.5, 3.75, 5.0),
            b: Vec4::new(-1.0, -2.0, -3.0, -4.0),
            c: Vec4::new(0.125, 0.25, 0.5, 1.0),
            d: Vec4::new(10.0, 20.0, 30.0, 40.0),
            e: IVec4::new(21, 22, 512, 9),
            f: IVec4::new(-31, -32, 1024, 16),
            g: Vec4::new(101.0, 102.0, 103.0, 104.0),
        };
        let mut uniform = EncasedUniformBuffer::new(Vec::<u8>::new());
        uniform
            .write(&params)
            .expect("typed source Sim uniform must serialize");
        let bytes = uniform.into_inner();
        assert_eq!(bytes.len(), REFERENCE_SIM_PARAMS_BYTES as usize);

        let assert_slot = |offset: usize, expected: [u32; 4]| {
            for (component, expected) in expected.into_iter().enumerate() {
                let start = offset + component * 4;
                let actual =
                    u32::from_le_bytes(bytes[start..start + 4].try_into().expect("four bytes"));
                assert_eq!(actual, expected, "Sim slot byte offset {start}");
            }
        };
        assert_slot(
            0,
            [
                params.counts.x,
                params.counts.y,
                params.counts.z,
                params.counts.w,
            ],
        );
        assert_slot(
            16,
            [
                params.dims.x as u32,
                params.dims.y as u32,
                params.dims.z as u32,
                params.dims.w as u32,
            ],
        );
        assert_slot(
            32,
            [
                params.origin.x as u32,
                params.origin.y as u32,
                params.origin.z as u32,
                params.origin.w as u32,
            ],
        );
        for (offset, slot) in [
            (48, params.a),
            (64, params.b),
            (80, params.c),
            (96, params.d),
            (144, params.g),
        ] {
            assert_slot(
                offset,
                [
                    slot.x.to_bits(),
                    slot.y.to_bits(),
                    slot.z.to_bits(),
                    slot.w.to_bits(),
                ],
            );
        }
        assert_slot(
            112,
            [
                params.e.x as u32,
                params.e.y as u32,
                params.e.z as u32,
                params.e.w as u32,
            ],
        );
        assert_slot(
            128,
            [
                params.f.x as u32,
                params.f.y as u32,
                params.f.z as u32,
                params.f.w as u32,
            ],
        );
    }

    #[test]
    fn reference_sim_slots_match_source_parameter_order() {
        let mut collision = PbfCollisionWorld::default();
        collision
            .replace_region(
                IVec3::new(-4, 2, 7),
                UVec3::new(128, 96, 128),
                vec![0; 128 * 96 * 128],
            )
            .expect("valid reference-sized collision region");
        collision
            .set_bodies(vec![
                super::super::PbfBodyAabb::new(Vec3::ZERO, Vec3::ONE, Vec3::ZERO)
                    .expect("valid body"),
                super::super::PbfBodyAabb::new(Vec3::ONE, Vec3::splat(2.0), Vec3::ZERO)
                    .expect("valid body"),
            ])
            .expect("valid body set");
        let settings = PbfGpuSettings {
            fixed_delta_seconds: 1.0 / 60.0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            substeps: 2,
            constraint_iterations: 4,
            thickness_share: 0.5,
        };

        let params = ReferenceSimParams::from_current_runtime(37, 11, settings, &collision);
        let kernel = PbfKernelParameters::from_reference();

        assert_eq!(params.counts, UVec4::new(37, 524_287, 24, 11));
        assert_eq!(params.dims, IVec4::new(128, 96, 128, 0));
        assert_eq!(params.origin, IVec4::new(-4, 2, 7, 2));
        assert!((params.a.x - 1.0 / 120.0).abs() < 1.0e-8);
        assert_eq!(params.a.y, kernel.smoothing_radius_m);
        assert_eq!(params.a.z, kernel.rest_density);
        assert_eq!(params.a.w, kernel.relaxation);
        assert_eq!(params.b, Vec4::new(0.03125, -9.81, 8.0e-4, params.b.w));
        assert!(params.b.w.is_finite() && params.b.w > 0.0);
        assert_eq!(
            params.c,
            Vec4::new(
                kernel.poly6_coefficient,
                kernel.spiky_coefficient,
                0.01,
                0.985
            )
        );
        assert_eq!(params.d, Vec4::new(0.05, 0.7, 4.0, 2.4414062e-4));
        assert_eq!(params.e, IVec4::ZERO);
        assert_eq!(params.f, IVec4::new(0, 0, 0, 16));
        assert_eq!(params.g, Vec4::ZERO);
    }

    #[test]
    fn reference_dt_is_capped_and_thickness_share_is_clamped() {
        let settings = PbfGpuSettings {
            fixed_delta_seconds: 0.1,
            substeps: 2,
            thickness_share: 100.0,
            ..default()
        };
        let params =
            ReferenceSimParams::from_current_runtime(0, 0, settings, &PbfCollisionWorld::default());

        assert_eq!(params.a.x, 0.008333334);
        assert!((params.c.z - 0.2).abs() < 1.0e-6);
    }
}
