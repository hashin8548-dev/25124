use std::collections::HashMap;

use avian3d::prelude::{AngularVelocity, Gravity, LinearVelocity};
use bevy::prelude::*;
use serde::Deserialize;

/// A posture value of 10 provides a three-g load budget relative to the entity's
/// authored base mass. Human defaults use a total base mass of 73 kg.
const BASE_POSTURE_LOAD_MULTIPLIER: f32 = 3.0;
const MAX_RECOVERY_SECONDS: f32 = 2.5;

/// Generic physical capabilities shared by every articulated entity.
///
/// `frame` is a uniform linear scale relative to the authored model. Collider
/// dimensions scale by frame, mass by frame cubed, and inertia by frame to the fifth.
#[derive(Component, Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct PhysicalEntityStats {
    /// Motor force/torque multiplier. 10 is the baseline capable adult human.
    pub strength: f32,
    /// Load capacity relative to the baseline human body weight. 10 tolerates 3 g.
    pub posture: f32,
    /// Uniform authored-model scale. 1.0 is a one-to-one model-to-world mapping.
    pub frame: f32,
}

impl Default for PhysicalEntityStats {
    fn default() -> Self {
        Self {
            strength: 10.0,
            posture: 10.0,
            frame: 1.0,
        }
    }
}

impl PhysicalEntityStats {
    pub fn is_valid(self) -> bool {
        self.strength.is_finite()
            && (0.0..=1000.0).contains(&self.strength)
            && self.posture.is_finite()
            && (0.0..=1000.0).contains(&self.posture)
            && self.frame.is_finite()
            && (0.1..=5.0).contains(&self.frame)
    }

    pub fn strength_multiplier(self) -> f32 {
        self.strength / 10.0
    }

    pub fn mass_multiplier(self) -> f32 {
        self.frame.powi(3)
    }

    pub fn inertia_multiplier(self) -> f32 {
        self.frame.powi(5)
    }

    /// Capacity is absolute, so a larger/heavier frame consumes more posture.
    pub fn posture_capacity_newtons(
        self,
        reference_mass_kg: f32,
        gravity_m_s2: f32,
    ) -> f32 {
        reference_mass_kg.max(0.0)
            * gravity_m_s2.max(1.0)
            * BASE_POSTURE_LOAD_MULTIPLIER
            * (self.posture / 10.0)
    }
}

/// Runtime balance/load state owned by an articulated entity's root body.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PhysicalEntityPosture {
    /// Remaining time during which pose and locomotion assistance are suspended.
    pub recovery_seconds_remaining: f32,
    /// Current mass-weighted load estimate, in newtons.
    pub measured_load_newtons: f32,
    /// Load capacity derived from the entity's posture attribute, in newtons.
    pub capacity_newtons: f32,
}

impl PhysicalEntityPosture {
    pub fn assistance_suspended(self) -> bool {
        self.recovery_seconds_remaining > 0.0
    }
}

/// Associates one dynamic rigid-body segment with its articulated entity root.
///
/// This component is independent of human rig names so other entities can reuse
/// the same strength/posture/frame and overload behavior.
#[derive(Component, Clone, Debug)]
pub struct PhysicalEntityPart {
    owner: Entity,
    base_mass_kg: f32,
    base_characteristic_length_m: f32,
    previous_linear_velocity: Vec3,
    previous_angular_velocity: Vec3,
    has_previous_velocity: bool,
}

impl PhysicalEntityPart {
    pub fn new(owner: Entity, base_mass_kg: f32, characteristic_length_m: f32) -> Self {
        Self {
            owner,
            base_mass_kg,
            base_characteristic_length_m: characteristic_length_m.max(0.1),
            previous_linear_velocity: Vec3::ZERO,
            previous_angular_velocity: Vec3::ZERO,
            has_previous_velocity: false,
        }
    }

    pub fn owner(&self) -> Entity {
        self.owner
    }

    pub fn base_mass_kg(&self) -> f32 {
        self.base_mass_kg
    }

    pub fn mass_kg(&self, frame: f32) -> f32 {
        self.base_mass_kg * frame.powi(3)
    }

    pub fn characteristic_length_m(&self, frame: f32) -> f32 {
        self.base_characteristic_length_m * frame
    }
}

/// Measures mass-weighted inertial, rotational, speed and gravity loading after each
/// completed physics step. Exceeding posture capacity starts a load-dependent recovery
/// interval; the physics solver remains active while controller assistance is suspended.
pub fn update_physical_entity_posture(
    time: Res<Time<Fixed>>,
    gravity: Res<Gravity>,
    mut assemblies: Query<(Entity, &PhysicalEntityStats, &mut PhysicalEntityPosture)>,
    mut parts: Query<(&mut PhysicalEntityPart, &LinearVelocity, &AngularVelocity)>,
) {
    let frame_scales: HashMap<Entity, f32> = assemblies
        .iter()
        .map(|(entity, stats, _)| (entity, stats.frame))
        .collect();
    let mut measured_loads = HashMap::<Entity, f32>::new();
    let mut reference_masses = HashMap::<Entity, f32>::new();
    let dt = time.delta_secs().max(f32::EPSILON);
    let gravity_vector = gravity.0;

    for (mut part, linear_velocity, angular_velocity) in &mut parts {
        let owner = part.owner;
        let Some(frame) = frame_scales.get(&owner).copied() else {
            continue;
        };
        let velocity = linear_velocity.0;
        let angular_speed = angular_velocity.0;
        let (linear_acceleration, angular_acceleration) = if part.has_previous_velocity {
            (
                (velocity - part.previous_linear_velocity) / dt,
                (angular_speed - part.previous_angular_velocity) / dt,
            )
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        };
        part.previous_linear_velocity = velocity;
        part.previous_angular_velocity = angular_speed;
        part.has_previous_velocity = true;

        *reference_masses.entry(owner).or_default() += part.base_mass_kg;
        let characteristic_length = part.characteristic_length_m(frame);
        // At rest, acceleration minus gravity yields approximately 1 g of support load.
        // In free fall, the body accelerates with gravity and therefore feels weightless.
        let support_acceleration = (linear_acceleration - gravity_vector).length();
        let speed_acceleration = velocity.length() * 0.5;
        let rotational_acceleration = (angular_acceleration.length()
            + angular_speed.length_squared())
            * characteristic_length;
        let demand_acceleration =
            support_acceleration + speed_acceleration + rotational_acceleration;
        let segment_load = part.mass_kg(frame) * demand_acceleration.max(0.0);
        *measured_loads.entry(owner).or_default() += segment_load;
    }

    for (entity, stats, mut posture) in &mut assemblies {
        let load = measured_loads.get(&entity).copied().unwrap_or(0.0);
        let reference_mass = reference_masses.get(&entity).copied().unwrap_or(0.0);
        let capacity = stats.posture_capacity_newtons(reference_mass, gravity_vector.length());
        posture.measured_load_newtons = load;
        posture.capacity_newtons = capacity;

        let load_ratio = load / capacity.max(1.0);
        if load_ratio > 1.0 {
            // Severe impacts and large inertial loads recover more slowly.
            let recovery = (0.18 + (load_ratio - 1.0) * 0.18).clamp(0.12, MAX_RECOVERY_SECONDS);
            posture.recovery_seconds_remaining = posture.recovery_seconds_remaining.max(recovery);
        } else {
            posture.recovery_seconds_remaining = (posture.recovery_seconds_remaining - dt).max(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PhysicalEntityStats, update_physical_entity_posture};
    use bevy::prelude::*;

    #[test]
    fn baseline_stats_are_tuned_for_a_73_kg_human() {
        let stats = PhysicalEntityStats::default();
        assert_eq!(stats.strength, 10.0);
        assert_eq!(stats.posture, 10.0);
        assert_eq!(stats.frame, 1.0);
        assert!((stats.posture_capacity_newtons(73.0, 9.81) - 2_148.39).abs() < 0.1);
    }

    #[test]
    fn frame_scales_mass_and_inertia_cubically_and_to_the_fifth_power() {
        let stats = PhysicalEntityStats {
            frame: 2.0,
            ..Default::default()
        };
        assert_eq!(stats.mass_multiplier(), 8.0);
        assert_eq!(stats.inertia_multiplier(), 32.0);
    }

    #[test]
    fn invalid_stats_are_rejected_before_spawning_physics() {
        assert!(
            !PhysicalEntityStats {
                frame: 0.0,
                ..Default::default()
            }
            .is_valid()
        );
        assert!(
            !PhysicalEntityStats {
                strength: f32::INFINITY,
                ..Default::default()
            }
            .is_valid()
        );
        assert!(
            !PhysicalEntityStats {
                posture: -1.0,
                ..Default::default()
            }
            .is_valid()
        );
    }

    #[test]
    fn posture_capacity_is_absolute_and_does_not_grow_with_frame_mass() {
        let baseline = PhysicalEntityStats::default().posture_capacity_newtons(73.0, 9.81);
        let large = PhysicalEntityStats {
            frame: 2.0,
            ..Default::default()
        }
        .posture_capacity_newtons(73.0, 9.81);
        assert_eq!(baseline, large);
        assert_eq!(
            PhysicalEntityStats {
                frame: 2.0,
                ..Default::default()
            }
            .mass_multiplier(),
            8.0
        );
    }

    #[test]
    fn posture_load_system_initializes_without_query_conflicts() {
        use bevy::ecs::system::{IntoSystem, System};
        let mut world = World::new();
        let mut system = IntoSystem::into_system(update_physical_entity_posture);
        system.initialize(&mut world);
    }
}
