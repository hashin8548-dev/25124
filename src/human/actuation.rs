use avian3d::prelude::{Forces, ReadRigidBodyForces, WriteRigidBodyForces};
use bevy::prelude::*;

use crate::physics::{PhysicalEntityPosture, PhysicalEntityStats};

use super::{
    HumanBodyPart, HumanLocomotionSettings, HumanMotionLibrary, HumanPhysicsSettings, HumanPlayer,
    HumanRig,
};

/// Current source action selected by the gameplay input state machine.
#[derive(Clone, Debug, Resource)]
pub struct HumanActionState {
    pub action_name: String,
    pub elapsed_seconds: f32,
    pub reverse: bool,
    pub heading_yaw_radians: f32,
    /// Continuous wall-grip intent, consumed on every fixed physics step.
    pub wall_grip_active: bool,
    /// Outward normal returned by the most recent wall probe.
    pub wall_grip_normal: Vec3,
    /// Horizontal input direction in world space.
    pub movement_direction: Vec3,
    /// Ground contact state from the environment probe.
    pub grounded: bool,
    /// Whether the current locomotion intent requests run speed.
    pub run_requested: bool,
}

impl Default for HumanActionState {
    fn default() -> Self {
        Self {
            action_name: "idle".to_owned(),
            elapsed_seconds: 0.0,
            reverse: false,
            heading_yaw_radians: 0.0,
            wall_grip_active: false,
            wall_grip_normal: Vec3::ZERO,
            movement_direction: Vec3::ZERO,
            grounded: false,
            run_requested: false,
        }
    }
}

impl HumanActionState {
    /// Change the sampled action without mutating any source JSON data.
    pub fn select(&mut self, action_name: &str, reverse: bool) {
        if self.action_name != action_name || self.reverse != reverse {
            self.action_name = action_name.to_owned();
            self.elapsed_seconds = 0.0;
            self.reverse = reverse;
        }
    }
}

fn grounded_locomotion_force(
    current_velocity: Vec3,
    movement_direction: Vec3,
    run_requested: bool,
    locomotion: &HumanLocomotionSettings,
    total_mass_kg: f32,
    strength_scale: f32,
) -> Vec3 {
    let direction = movement_direction.with_y(0.0).normalize_or_zero();
    let base_speed = if run_requested {
        locomotion.run_speed_m_s
    } else {
        locomotion.walk_speed_m_s
    };
    let target_velocity = direction * (base_speed * strength_scale.sqrt());
    let moving = direction.length_squared() > 0.5;
    let base_acceleration_limit = if moving {
        locomotion.max_acceleration_m_s2
    } else {
        locomotion.max_braking_acceleration_m_s2
    };
    let acceleration_limit = base_acceleration_limit * strength_scale;
    let acceleration =
        (target_velocity - current_velocity.with_y(0.0)) * locomotion.velocity_response_s_inv;
    acceleration.clamp_length_max(acceleration_limit) * total_mass_kg.max(0.0)
}

/// Applies bounded forces and torques to pursue sampled pose targets.
///
/// Every segment remains a dynamic rigid body. The controller never writes transforms
/// or velocities. Jumping is a leg-extension torque target; take-off occurs only when
/// the articulated body pushes against a colliding surface.
#[allow(clippy::too_many_arguments)]
pub fn drive_human_action_pose(
    time: Res<Time<Fixed>>,
    action_state: Option<ResMut<HumanActionState>>,
    motions: Option<Res<HumanMotionLibrary>>,
    rig: Option<Res<HumanRig>>,
    settings: Option<Res<HumanPhysicsSettings>>,
    player: Option<Res<HumanPlayer>>,
    root_transforms: Query<(&Transform, &PhysicalEntityStats, &PhysicalEntityPosture)>,
    mut bodies: Query<(&HumanBodyPart, &Transform, Forces)>,
) {
    let (Some(mut action_state), Some(motions), Some(rig), Some(settings), Some(player)) =
        (action_state, motions, rig, settings, player)
    else {
        return;
    };

    let Ok((root_transform, stats, posture)) = root_transforms.get(player.root) else {
        return;
    };

    // Overload suspends the controller, not the rigid bodies or the physics solver.
    // The action clock pauses so its pose target resumes from the same motion phase.
    if posture.assistance_suspended() {
        return;
    }

    let Some(action) = motions.action(&action_state.action_name) else {
        warn!(
            "Human action '{}' is missing; selecting idle",
            action_state.action_name
        );
        action_state.select("idle", false);
        return;
    };

    let sample_time = if action.looping {
        action_state.elapsed_seconds += time.delta_secs();
        action_state.elapsed_seconds
    } else {
        action_state.elapsed_seconds =
            (action_state.elapsed_seconds + time.delta_secs()).min(action.duration_seconds);
        action_state.elapsed_seconds
    };
    let sampled = match rig.sample_engine_body_pose_scaled(
        action,
        sample_time,
        action_state.reverse,
        stats.frame,
    ) {
        Ok(pose) => pose,
        Err(error) => {
            warn!("Human action target sampling failed: {error:#}");
            return;
        }
    };
    let Some(root_target) = sampled.get("Root") else {
        return;
    };

    let (root_yaw, _, _) = root_transform.rotation.to_euler(EulerRot::YXZ);
    let heading_yaw = if action_state.heading_yaw_radians.is_finite() {
        action_state.heading_yaw_radians
    } else {
        root_yaw
    };
    let heading = Quat::from_rotation_y(heading_yaw);
    let strength_scale = stats.strength_multiplier();
    let mass_scale = stats.mass_multiplier();
    let inertia_scale = stats.inertia_multiplier();
    let rotational_assist = &settings.temporary_assists.rotational_assistance;
    let jump_assist = &settings.temporary_assists.jump_launch;
    let is_jump = action_state.action_name == settings.controls.jump;
    let jump_leg_scale = if is_jump && jump_assist.enabled {
        jump_assist.strength
    } else {
        1.0
    };

    let wall_grip_force = if action_state.wall_grip_active
        && action_state.wall_grip_normal.is_finite()
        && action_state.wall_grip_normal.length_squared() > 0.9
    {
        Some(
            -action_state.wall_grip_normal.normalize()
                * settings.climb_contact_push_force_n
                * strength_scale
                * mass_scale,
        )
    } else {
        None
    };

    for (part, transform, mut forces) in &mut bodies {
        // Forces already owns mutable access to both velocity components. Snapshot their
        // current values through its read interface before applying this step's assists.
        let linear_velocity = forces.linear_velocity();
        let angular_velocity = forces.angular_velocity();

        // This grounded motor acts on the dynamic pelvis as a bounded physical force.
        // Contacts, friction and articulated joints determine the resulting translation.
        if part.bone_name == "Root" && action_state.grounded {
            let drive_force = grounded_locomotion_force(
                linear_velocity,
                action_state.movement_direction,
                action_state.run_requested,
                &settings.locomotion,
                settings.total_mass_kg * mass_scale,
                strength_scale,
            );
            forces.apply_force(drive_force);
        }

        if (part.bone_name == "Hand_L" || part.bone_name == "Hand_R")
            && let Some(force) = wall_grip_force
        {
            forces.apply_force(force);
        }

        // The action-aware balance controller owns root orientation. This avoids a second
        // independent upright torque from the action pose tracker.
        if part.bone_name == "Root" {
            continue;
        }

        let Some(target) = sampled.get(&part.bone_name) else {
            continue;
        };
        let root_relative_rotation = root_target.rotation_engine.inverse() * target.rotation_engine;
        let desired_rotation = heading * root_relative_rotation;

        let mut rotation_error = (desired_rotation * transform.rotation.inverse()).normalize();
        if rotation_error.w < 0.0 {
            rotation_error = -rotation_error;
        }
        let (axis, angle) = rotation_error.to_axis_angle();
        if !angle.is_finite() || !axis.is_finite() {
            continue;
        }

        // Dedicated upright/balance torque is concentrated in the hip/knee chain.
        // Jumping scales only those physical actuators to track the authored extension pose.
        let leg_assist = rotational_assist.enabled
            && matches!(
                part.bone_name.as_str(),
                "Thigh_L" | "Thigh_R" | "Leg_L" | "Leg_R"
            );
        let assist_scale = if leg_assist {
            rotational_assist.strength * jump_leg_scale
        } else {
            1.0
        };
        let stiffness =
            settings.pose_stiffness_nm_per_rad * assist_scale * strength_scale * inertia_scale;
        let damping =
            settings.pose_damping_nm_s_per_rad * assist_scale * strength_scale * inertia_scale;
        let max_torque = (if leg_assist {
            rotational_assist.max_torque_nm
        } else {
            settings.max_pose_torque_nm
        }) * strength_scale
            * inertia_scale;

        // Segment translation remains a force-driven pose target relative to the live root.
        // There is no world-space pelvis tether and no transform/velocity correction.
        if part.bone_name != "Root" {
            let root_relative_position = root_target.rotation_engine.inverse()
                * (target.center_engine - root_target.center_engine);
            let desired_center = root_transform.translation + heading * root_relative_position;
            let force = ((desired_center - transform.translation)
                * (settings.pose_position_stiffness_n_per_m * stats.frame.powi(2))
                - linear_velocity * (settings.pose_position_damping_n_s_per_m * mass_scale))
                .clamp_length_max(settings.max_pose_force_n * strength_scale * mass_scale);
            forces.apply_force(force);
        }

        let torque =
            (axis * (stiffness * angle) - angular_velocity * damping).clamp_length_max(max_torque);
        forces.apply_torque(torque);
    }
}

#[cfg(test)]
mod tests {
    use super::{HumanActionState, HumanLocomotionSettings};
    use bevy::prelude::Vec3;

    #[test]
    fn selecting_a_new_action_restarts_only_its_pose_timeline() {
        let mut state = HumanActionState {
            action_name: "run".to_owned(),
            elapsed_seconds: 0.8,
            heading_yaw_radians: 1.2,
            ..Default::default()
        };
        state.select("jump", false);

        assert_eq!(state.action_name, "jump");
        assert_eq!(state.elapsed_seconds, 0.0);
        assert_eq!(state.heading_yaw_radians, 1.2);
    }

    #[test]
    fn grounded_locomotion_is_mass_scaled_and_strength_limited() {
        let locomotion = HumanLocomotionSettings {
            walk_speed_m_s: 2.2,
            run_speed_m_s: 4.8,
            max_acceleration_m_s2: 7.0,
            max_braking_acceleration_m_s2: 10.0,
            velocity_response_s_inv: 4.0,
        };
        let full_strength = super::grounded_locomotion_force(
            Vec3::ZERO,
            Vec3::NEG_Z,
            false,
            &locomotion,
            73.0,
            1.0,
        );
        let reduced_strength = super::grounded_locomotion_force(
            Vec3::ZERO,
            Vec3::NEG_Z,
            false,
            &locomotion,
            73.0,
            0.25,
        );
        assert!(full_strength.y.abs() < f32::EPSILON);
        assert!(full_strength.length() <= 73.0 * locomotion.max_acceleration_m_s2);
        assert!(reduced_strength.length() < full_strength.length());
        assert_eq!(
            super::grounded_locomotion_force(
                Vec3::ZERO,
                Vec3::NEG_Z,
                false,
                &locomotion,
                73.0,
                0.0,
            ),
            Vec3::ZERO
        );
    }

    #[test]
    fn drive_human_action_pose_query_initializes_without_overlapping_forces_access() {
        use bevy::ecs::system::{IntoSystem, System};
        let mut world = bevy::prelude::World::new();
        let mut system = IntoSystem::into_system(super::drive_human_action_pose);
        system.initialize(&mut world);
    }
}
