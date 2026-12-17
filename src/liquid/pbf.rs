use std::collections::HashMap;

use bevy::prelude::*;

pub const REFERENCE_PARTICLE_SPACING_M: f32 = 0.0625;
pub const REFERENCE_SMOOTHING_RADIUS_M: f32 = 0.1125;
pub const REFERENCE_MAX_NEIGHBORS: usize = 48;
pub const REFERENCE_HASH_BUCKETS: usize = 524_288;
pub const REFERENCE_BUCKET_CAPACITY: usize = 24;
pub const REFERENCE_PARTICLE_CAPACITY: usize = 262_144;

const REFERENCE_ARTIFICIAL_PRESSURE: f32 = 8.0e-4;
const REFERENCE_MAX_COLLISION_CORRECTION_M: f32 = 0.03125 * 0.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PbfPhase {
    Water,
    SheetWater,
    Lava,
    SleepingLava,
}

impl PbfPhase {
    fn constraint_floor(self) -> f32 {
        match self {
            Self::Water => -0.012,
            Self::SheetWater => 0.0,
            Self::Lava | Self::SleepingLava => -0.03,
        }
    }

    fn is_sleeping(self) -> bool {
        matches!(self, Self::SleepingLava)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PbfParticle {
    pub position: Vec3,
    pub phase: PbfPhase,
    pub alive: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParticleConstraint {
    pub lambda: f32,
    pub normalized_density: f32,
}

/// Numerical parameters derived from the reference's Gpu.restState and Gpu.step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PbfKernelParameters {
    pub particle_spacing_m: f32,
    pub smoothing_radius_m: f32,
    pub rest_density: f32,
    pub relaxation: f32,
    pub poly6_coefficient: f32,
    pub spiky_coefficient: f32,
    pub artificial_pressure: f32,
    pub artificial_pressure_reference_inverse: f32,
    pub max_neighbors: usize,
    pub max_bucket_occupancy: usize,
    pub hash_bucket_count: usize,
    pub max_position_correction_m: f32,
}

impl Default for PbfKernelParameters {
    fn default() -> Self {
        Self::from_reference()
    }
}

impl PbfKernelParameters {
    pub fn from_reference() -> Self {
        let h = REFERENCE_SMOOTHING_RADIUS_M;
        let particle_spacing = REFERENCE_PARTICLE_SPACING_M;
        let poly6 = 315.0 / (201.06194 * powi(h, 9));
        let spiky = -45.0 / (std::f32::consts::PI * powi(h, 6));
        let (rest_density, rest_gradient_sum) =
            reference_rest_state(h, particle_spacing, poly6, spiky);
        let reference_distance = 0.2 * h;
        let reference_weight = poly6 * powi(h * h - reference_distance * reference_distance, 3);

        Self {
            particle_spacing_m: particle_spacing,
            smoothing_radius_m: h,
            rest_density,
            relaxation: rest_gradient_sum * 0.05,
            poly6_coefficient: poly6,
            spiky_coefficient: spiky,
            artificial_pressure: REFERENCE_ARTIFICIAL_PRESSURE,
            artificial_pressure_reference_inverse: 1.0 / reference_weight,
            max_neighbors: REFERENCE_MAX_NEIGHBORS,
            max_bucket_occupancy: REFERENCE_BUCKET_CAPACITY,
            hash_bucket_count: REFERENCE_HASH_BUCKETS,
            max_position_correction_m: REFERENCE_MAX_COLLISION_CORRECTION_M,
        }
    }

    pub fn poly6(&self, distance_squared: f32) -> f32 {
        let h_squared = self.smoothing_radius_m * self.smoothing_radius_m;
        if distance_squared >= h_squared || distance_squared < 0.0 {
            return 0.0;
        }

        self.poly6_coefficient * powi(h_squared - distance_squared, 3)
    }

    pub fn spiky_gradient(&self, displacement: Vec3) -> Vec3 {
        let distance = displacement.length();
        if distance >= self.smoothing_radius_m || distance < 1.0e-6 {
            return Vec3::ZERO;
        }

        let q = self.smoothing_radius_m - distance;
        displacement / distance * (self.spiky_coefficient * q * q)
    }

    fn hash_cell(&self, cell: IVec3) -> u32 {
        let x = cell.x as u32;
        let y = cell.y as u32;
        let z = cell.z as u32;
        (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663) ^ z.wrapping_mul(83_492_791))
            & (self.hash_bucket_count as u32 - 1)
    }

    fn cell_of(&self, position: Vec3) -> IVec3 {
        (position / self.smoothing_radius_m).floor().as_ivec3()
    }
}

fn reference_rest_state(h: f32, spacing: f32, poly6: f32, spiky: f32) -> (f32, f32) {
    let radius = (h / spacing).ceil() as i32 + 1;
    let mut density = 0.0;
    let mut gradients = Vec::new();

    for x in -radius..=radius {
        for y in -radius..=radius {
            for z in -radius..=radius {
                let displacement =
                    Vec3::new(x as f32 * spacing, y as f32 * spacing, z as f32 * spacing);
                let distance_squared = displacement.length_squared();
                if distance_squared >= h * h {
                    continue;
                }

                density += poly6 * powi(h * h - distance_squared, 3);
                let distance = distance_squared.sqrt();
                if distance <= 1.0e-6 {
                    continue;
                }

                let q = h - distance;
                gradients.push(displacement / distance * (spiky * q * q));
            }
        }
    }

    let inverse_density = 1.0 / density;
    let gradient_sum = gradients
        .into_iter()
        .map(|gradient| (gradient * inverse_density).length_squared())
        .sum();

    (density, gradient_sum)
}

fn powi(mut base: f32, mut exponent: u32) -> f32 {
    let mut result = 1.0;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result *= base;
        }
        base *= base;
        exponent >>= 1;
    }
    result
}

#[derive(Clone, Debug, Default)]
pub struct ParticleNeighbors {
    indices: Vec<Vec<usize>>,
}

impl ParticleNeighbors {
    pub fn for_particle(&self, index: usize) -> &[usize] {
        self.indices.get(index).map_or(&[], Vec::as_slice)
    }

    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn max_neighbor_count(&self) -> usize {
        self.indices.iter().map(Vec::len).max().unwrap_or(0)
    }
}

/// CPU implementation of the reference's hash/neighbor gathering pass.
///
/// This is a deterministic numerical oracle for shader-port tests, not the
/// intended high-count runtime backend. The production implementation belongs
/// in the Bevy render world and uses GPU storage buffers.
pub fn build_reference_neighbors(
    particles: &[PbfParticle],
    parameters: &PbfKernelParameters,
) -> ParticleNeighbors {
    let mut buckets: HashMap<u32, Vec<usize>> = HashMap::new();
    for (index, particle) in particles.iter().enumerate() {
        if !particle.alive {
            continue;
        }

        let bucket = parameters.hash_cell(parameters.cell_of(particle.position));
        let entries = buckets.entry(bucket).or_default();
        if entries.len() < parameters.max_bucket_occupancy {
            entries.push(index);
        }
    }

    let reach_squared = parameters.smoothing_radius_m * parameters.smoothing_radius_m * 1.1;
    let mut result = ParticleNeighbors {
        indices: vec![Vec::new(); particles.len()],
    };

    for (index, particle) in particles.iter().enumerate() {
        if !particle.alive {
            continue;
        }

        let cell = parameters.cell_of(particle.position);
        let neighbors = &mut result.indices[index];
        // Distinct spatial cells may alias the same hash bucket. Read each bucket only once
        // per query, otherwise its particle IDs are appended repeatedly and inflate density.
        let mut visited_buckets = [u32::MAX; 27];
        let mut visited_bucket_count = 0;

        'neighbor_cells: for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let bucket = parameters.hash_cell(cell + IVec3::new(dx, dy, dz));
                    if visited_buckets[..visited_bucket_count].contains(&bucket) {
                        continue;
                    }
                    visited_buckets[visited_bucket_count] = bucket;
                    visited_bucket_count += 1;

                    let Some(entries) = buckets.get(&bucket) else {
                        continue;
                    };

                    for &other_index in entries {
                        if other_index == index || !particles[other_index].alive {
                            continue;
                        }

                        let displacement = particle.position - particles[other_index].position;
                        if displacement.length_squared() >= reach_squared {
                            continue;
                        }

                        if neighbors.len() >= parameters.max_neighbors {
                            break 'neighbor_cells;
                        }
                        neighbors.push(other_index);
                    }
                }
            }
        }
    }

    result
}

/// Computes the reference lambda and density channels for one PBF iteration.
pub fn compute_reference_constraints(
    particles: &[PbfParticle],
    neighbors: &ParticleNeighbors,
    parameters: &PbfKernelParameters,
) -> Vec<ParticleConstraint> {
    let mut constraints = vec![ParticleConstraint::default(); particles.len()];

    for (index, particle) in particles.iter().enumerate() {
        if !particle.alive || particle.phase.is_sleeping() {
            continue;
        }

        let mut density = parameters.poly6(0.0);
        let mut gradient_sum = Vec3::ZERO;
        let mut sum_gradient_squared = 0.0;

        for &neighbor_index in neighbors.for_particle(index) {
            let displacement = particle.position - particles[neighbor_index].position;
            let distance_squared = displacement.length_squared();
            if distance_squared >= parameters.smoothing_radius_m.powi(2) {
                continue;
            }

            density += parameters.poly6(distance_squared);

            let gradient = parameters.spiky_gradient(displacement) / parameters.rest_density;
            gradient_sum += gradient;
            sum_gradient_squared += gradient.length_squared();
        }

        let ratio = density / parameters.rest_density;
        let constraint = (ratio - 1.0).max(particle.phase.constraint_floor());
        sum_gradient_squared += gradient_sum.length_squared();

        constraints[index] = ParticleConstraint {
            lambda: -constraint / (sum_gradient_squared + parameters.relaxation),
            normalized_density: 1.0 + ratio.clamp(0.0, 0.999),
        };
    }

    constraints
}

/// Computes the reference PBF correction pass before solid/body projection.
///
/// The caller applies the reference's swept voxel collision and dynamic-body
/// displacement after this correction, as sim.delta does.
pub fn compute_reference_position_deltas(
    particles: &[PbfParticle],
    neighbors: &ParticleNeighbors,
    constraints: &[ParticleConstraint],
    parameters: &PbfKernelParameters,
    frame_index: u32,
) -> Vec<Vec3> {
    assert_eq!(particles.len(), constraints.len());
    let mut deltas = vec![Vec3::ZERO; particles.len()];
    let h_squared = parameters.smoothing_radius_m.powi(2);

    for (index, particle) in particles.iter().enumerate() {
        if !particle.alive || particle.phase.is_sleeping() {
            continue;
        }

        let lambda_i = constraints[index].lambda;
        let mut delta = Vec3::ZERO;

        for &neighbor_index in neighbors.for_particle(index) {
            let displacement = particle.position - particles[neighbor_index].position;
            let distance_squared = displacement.length_squared();
            if distance_squared >= h_squared {
                continue;
            }

            if distance_squared < 1.0e-10 {
                let seed = (index as u32) ^ (neighbor_index as u32).wrapping_mul(7919);
                let random = reference_random3(seed, frame_index) - Vec3::splat(0.5);
                delta += random * (0.02 * parameters.smoothing_radius_m * parameters.rest_density);
                continue;
            }

            let weight = parameters.poly6(distance_squared)
                * parameters.artificial_pressure_reference_inverse;
            let weight_squared = weight * weight;
            let weight_fourth = weight_squared * weight_squared;
            let artificial_pressure = -parameters.artificial_pressure * weight_fourth;
            let lambda_j = constraints[neighbor_index].lambda;
            let gradient = parameters.spiky_gradient(displacement);

            delta += (lambda_i + lambda_j + artificial_pressure) * gradient;
        }

        delta /= parameters.rest_density;
        let length = delta.length();
        if length > parameters.max_position_correction_m {
            delta *= parameters.max_position_correction_m / length;
        }
        deltas[index] = delta;
    }

    deltas
}

fn reference_random3(index: u32, frame: u32) -> Vec3 {
    let mut state = index
        .wrapping_mul(747_796_405)
        .wrapping_add(frame.wrapping_mul(2_891_333_453))
        .wrapping_add(12_345);

    state ^= state >> 16;
    state = state.wrapping_mul(2_246_822_519);
    state ^= state >> 13;
    state = state.wrapping_mul(3_266_483_917);
    state ^= state >> 16;

    let second = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    let third = second.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

    Vec3::new(
        (state >> 8) as f32,
        (second >> 8) as f32,
        (third >> 8) as f32,
    ) / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn particle(position: Vec3) -> PbfParticle {
        PbfParticle {
            position,
            phase: PbfPhase::Water,
            alive: true,
        }
    }

    #[test]
    fn reference_parameters_reproduce_reference_scale_and_rest_state() {
        let parameters = PbfKernelParameters::from_reference();

        assert_eq!(parameters.particle_spacing_m, 0.0625);
        assert_eq!(parameters.smoothing_radius_m, 0.1125);
        assert_eq!(parameters.max_neighbors, 48);
        assert_eq!(parameters.hash_bucket_count, 524_288);
        assert_eq!(parameters.max_bucket_occupancy, 24);
        assert!(parameters.rest_density.is_finite() && parameters.rest_density > 0.0);
        assert!(parameters.relaxation.is_finite() && parameters.relaxation > 0.0);
    }

    #[test]
    fn waterfall_candidate_lattice_density_calibration_diagnostic() {
        use super::super::waterfall_seed::waterfall_source_block_seeds;

        let parameters = PbfKernelParameters::from_reference();
        let anchor = [0, 1, 0];

        let one_block = waterfall_source_block_seeds([0, 1, 0], anchor)
            .unwrap()
            .into_iter()
            .map(|seed| PbfParticle {
                position: seed.position,
                phase: seed.phase,
                alive: true,
            })
            .collect::<Vec<_>>();
        let density_ratios = |particles: &[PbfParticle], neighbors: &ParticleNeighbors| {
            let h_squared = parameters.smoothing_radius_m * parameters.smoothing_radius_m;
            particles
                .iter()
                .enumerate()
                .map(|(index, particle)| {
                    let mut density = parameters.poly6(0.0);
                    for &neighbor_index in neighbors.for_particle(index) {
                        let distance_squared = (particle.position
                            - particles[neighbor_index].position)
                            .length_squared();
                        if distance_squared < h_squared {
                            density += parameters.poly6(distance_squared);
                        }
                    }
                    density / parameters.rest_density
                })
                .collect::<Vec<_>>()
        };

        let one_neighbors = build_reference_neighbors(&one_block, &parameters);
        let one_constraints =
            compute_reference_constraints(&one_block, &one_neighbors, &parameters);
        let one_deltas = compute_reference_position_deltas(
            &one_block,
            &one_neighbors,
            &one_constraints,
            &parameters,
            0,
        );
        let one_density_ratios = density_ratios(&one_block, &one_neighbors);
        let one_stats = one_density_ratios
            .iter()
            .zip(&one_deltas)
            .zip(&one_neighbors.indices)
            .map(|((density_ratio, delta), neighbor_ids)| {
                (*density_ratio, delta.length(), neighbor_ids.len())
            })
            .collect::<Vec<_>>();
        let one_bulk_stats = one_block
            .iter()
            .zip(&one_stats)
            .filter(|(particle, _)| {
                particle
                    .position
                    .cmpgt(Vec3::splat(parameters.smoothing_radius_m))
                    .all()
                    && particle
                        .position
                        .cmplt(Vec3::splat(1.0 - parameters.smoothing_radius_m))
                        .all()
            })
            .map(|(_, stats)| *stats)
            .collect::<Vec<_>>();

        let mut nine_block_patch = Vec::new();
        for block_z in 0..3 {
            for block_x in 0..3 {
                // Symmetry 1 rotates the source front/side patch into [-side, front].
                let rotated_x = 1 - block_z;
                let rotated_z = block_x + 1;
                nine_block_patch.extend(
                    waterfall_source_block_seeds([rotated_x, 1, rotated_z], [-1, 0, 1])
                        .unwrap()
                        .into_iter()
                        .map(|seed| PbfParticle {
                            position: seed.position,
                            phase: seed.phase,
                            alive: true,
                        }),
                );
            }
        }
        let patch_neighbors = build_reference_neighbors(&nine_block_patch, &parameters);
        let patch_constraints =
            compute_reference_constraints(&nine_block_patch, &patch_neighbors, &parameters);
        let patch_deltas = compute_reference_position_deltas(
            &nine_block_patch,
            &patch_neighbors,
            &patch_constraints,
            &parameters,
            0,
        );
        let patch_density_ratios = density_ratios(&nine_block_patch, &patch_neighbors);
        let patch_stats = patch_density_ratios
            .iter()
            .zip(&patch_deltas)
            .zip(&patch_neighbors.indices)
            .map(|((density_ratio, delta), neighbor_ids)| {
                (*density_ratio, delta.length(), neighbor_ids.len())
            })
            .collect::<Vec<_>>();
        let patch_bulk_stats = nine_block_patch
            .iter()
            .zip(&patch_stats)
            .filter(|(particle, _)| {
                particle.position.x > parameters.smoothing_radius_m
                    && particle.position.x < 3.0 - parameters.smoothing_radius_m
                    && particle.position.y > 1.0 + parameters.smoothing_radius_m
                    && particle.position.y < 2.0 - parameters.smoothing_radius_m
                    && particle.position.z > parameters.smoothing_radius_m
                    && particle.position.z < 3.0 - parameters.smoothing_radius_m
            })
            .map(|(_, stats)| *stats)
            .collect::<Vec<_>>();

        let summarize = |label: &str, stats: &[(f32, f32, usize)]| {
            let min_density = stats
                .iter()
                .map(|entry| entry.0)
                .fold(f32::INFINITY, f32::min);
            let max_density = stats
                .iter()
                .map(|entry| entry.0)
                .fold(f32::NEG_INFINITY, f32::max);
            let mean_density = stats.iter().map(|entry| entry.0).sum::<f32>() / stats.len() as f32;
            let max_delta = stats.iter().map(|entry| entry.1).fold(0.0, f32::max);
            let mean_delta = stats.iter().map(|entry| entry.1).sum::<f32>() / stats.len() as f32;
            let min_neighbors = stats.iter().map(|entry| entry.2).min().unwrap_or(0);
            let max_neighbors = stats.iter().map(|entry| entry.2).max().unwrap_or(0);
            eprintln!(
                "{label}: particles={}, neighbors={min_neighbors}..{max_neighbors}, density_ratio={min_density:.6}..{max_density:.6} (mean {mean_density:.6}), first_delta={max_delta:.6}m (mean {mean_delta:.6}m)",
                stats.len(),
            );
        };

        summarize("waterfall one-block", &one_stats);
        summarize("waterfall one-block bulk", &one_bulk_stats);
        summarize("waterfall rotated 3x3x1 patch", &patch_stats);
        summarize("waterfall rotated 3x3x1 bulk", &patch_bulk_stats);

        let assert_unique_neighbor_ids = |neighbors: &ParticleNeighbors| {
            for neighbor_ids in &neighbors.indices {
                let mut sorted = neighbor_ids.clone();
                sorted.sort_unstable();
                assert!(
                    sorted.windows(2).all(|pair| pair[0] != pair[1]),
                    "one hashed neighbor bucket must not be visited more than once"
                );
            }
        };
        assert_unique_neighbor_ids(&one_neighbors);
        assert_unique_neighbor_ids(&patch_neighbors);
        assert_eq!(one_neighbors.max_neighbor_count(), 26);
        assert_eq!(patch_neighbors.max_neighbor_count(), 26);
        assert!(!one_bulk_stats.is_empty());
        assert!(!patch_bulk_stats.is_empty());
        assert!(
            one_stats
                .iter()
                .chain(&patch_stats)
                .all(|(density, delta, _)| density.is_finite()
                    && *density > 0.0
                    && delta.is_finite())
        );
        assert!(
            one_stats
                .iter()
                .chain(&patch_stats)
                .all(|(_, delta, _)| *delta <= parameters.particle_spacing_m / 16.0),
            "the first rest-state correction must remain below one sixteenth of a particle spacing"
        );
        assert!(
            one_bulk_stats
                .iter()
                .chain(&patch_bulk_stats)
                .all(|(density, delta, _)| (*density - 1.0).abs() < 1.0e-4 && *delta < 1.0e-5),
            "particles with full kernel support must begin at the reference rest state"
        );
    }

    #[test]
    fn waterfall_source_lattices_do_not_penetrate_a_receiving_surface() {
        use super::super::collision::{
            PbfCollisionWorld, REFERENCE_COLLISION_RADIUS_M, is_solid, project_particle_delta,
        };
        use super::super::waterfall_seed::{
            WATERFALL_PARTICLE_VOLUME_M3, waterfall_source_block_seeds,
        };

        let verify_patch = |source_blocks: &[[i64; 3]],
                            solver_anchor: [i64; 3],
                            dimensions: UVec3| {
            let voxel_count = (dimensions.x * dimensions.y * dimensions.z) as usize;
            let mut collision = PbfCollisionWorld::default();
            collision
                .replace_region(IVec3::ZERO, dimensions, vec![1; voxel_count])
                .unwrap();

            let mut particle_count = 0;
            for source_block in source_blocks {
                for seed in waterfall_source_block_seeds(*source_block, solver_anchor).unwrap() {
                    // A 0.125 m downward predicted step crosses the receiver surface.
                    let predicted = seed.position - Vec3::Y * 0.125;
                    let projected =
                        project_particle_delta(&collision, seed.position, predicted, Vec3::ZERO);
                    assert!(
                        !is_solid(&collision, projected),
                        "collision projection must not leave a waterfall sample inside the receiver"
                    );
                    assert!(
                        projected.y >= 1.0 + REFERENCE_COLLISION_RADIUS_M - 1.0e-6,
                        "the receiver must retain the particle-radius clearance"
                    );
                    assert_eq!(projected.x, seed.position.x);
                    assert_eq!(projected.z, seed.position.z);
                    particle_count += 1;
                }
            }

            assert_eq!(
                particle_count,
                source_blocks.len()
                    * super::super::waterfall_seed::WATERFALL_SEEDS_PER_SOURCE_BLOCK
            );
            assert_eq!(
                particle_count as f64 * WATERFALL_PARTICLE_VOLUME_M3,
                source_blocks.len() as f64,
                "collision projection cannot change source volume accounting"
            );
        };

        verify_patch(&[[0, 1, 0]], [0, 0, 0], UVec3::ONE);

        // Symmetry 1 maps the source front/side cells to [-side, front]. This is the
        // maximum nine-block patch above a flat 3x3 receiving surface.
        let rotated_patch = (-1_i64..=1)
            .flat_map(|side| (1_i64..=3).map(move |front| [-side, 1, front]))
            .collect::<Vec<_>>();
        verify_patch(&rotated_patch, [-1, 0, 1], UVec3::new(3, 1, 3));
    }

    #[test]
    fn neighbor_gather_excludes_self_and_caps_count() {
        let parameters = PbfKernelParameters::from_reference();
        let particles = (0..100)
            .map(|index| {
                let x = (index % 5) as f32 * 0.001;
                let y = ((index / 5) % 5) as f32 * 0.001;
                let z = (index / 25) as f32 * 0.001;
                particle(Vec3::new(x, y, z))
            })
            .collect::<Vec<_>>();

        let neighbors = build_reference_neighbors(&particles, &parameters);

        assert_eq!(neighbors.len(), particles.len());
        assert!(neighbors.max_neighbor_count() <= REFERENCE_MAX_NEIGHBORS);
        for index in 0..particles.len() {
            assert!(!neighbors.for_particle(index).contains(&index));
        }
    }

    #[test]
    fn lambda_and_position_delta_are_finite() {
        let parameters = PbfKernelParameters::from_reference();
        let particles = vec![
            particle(Vec3::new(0.0, 0.0, 0.0)),
            particle(Vec3::new(0.04, 0.0, 0.0)),
            particle(Vec3::new(0.02, 0.035, 0.0)),
        ];
        let neighbors = build_reference_neighbors(&particles, &parameters);
        let constraints = compute_reference_constraints(&particles, &neighbors, &parameters);
        let deltas =
            compute_reference_position_deltas(&particles, &neighbors, &constraints, &parameters, 1);

        assert!(
            constraints
                .iter()
                .all(|state| { state.lambda.is_finite() && state.normalized_density.is_finite() })
        );
        assert!(deltas.iter().all(|delta| delta.is_finite()));
        assert!(
            deltas
                .iter()
                .all(|delta| delta.length() <= parameters.max_position_correction_m + 1.0e-6)
        );
    }

    #[test]
    fn sheet_water_and_lava_use_their_reference_constraint_floors() {
        let parameters = PbfKernelParameters::from_reference();
        assert_eq!(PbfPhase::Water.constraint_floor(), -0.012);
        assert_eq!(PbfPhase::SheetWater.constraint_floor(), 0.0);
        assert_eq!(PbfPhase::Lava.constraint_floor(), -0.03);
        assert!(PbfPhase::SleepingLava.is_sleeping());

        let mut particles = vec![particle(Vec3::ZERO), particle(Vec3::new(0.02, 0.0, 0.0))];
        particles[0].phase = PbfPhase::SheetWater;
        particles[1].phase = PbfPhase::SleepingLava;
        let neighbors = build_reference_neighbors(&particles, &parameters);
        let constraints = compute_reference_constraints(&particles, &neighbors, &parameters);

        assert_eq!(constraints[1], ParticleConstraint::default());
        assert!(constraints[0].lambda.is_finite());
    }
}
