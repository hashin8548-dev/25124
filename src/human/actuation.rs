use std::collections::HashMap;

use avian3d::prelude::{Forces, ReadRigidBodyForces, WriteRigidBodyForces};
use bevy::{math::DVec3, prelude::*};

use super::motion::HumanBalanceMode;
use super::safety::{HumanControlMode, HumanControlRuntime};
use crate::{physics::PhysicalEntityStats, world::WorldOrigin};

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
    /// Absolute world-space root position at the start of the selected action.
    pub root_motion_anchor_abs: Option<DVec3>,
    /// Root-track vertical reference at the start of the selected action.
    pub root_motion_reference_y: Option<f32>,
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
            root_motion_anchor_abs: None,
            root_motion_reference_y: None,
        }
    }
}

impl HumanActionState {
    /// Change the sampled action without mutating any source JSON data.
    pub fn select(&mut self, action_name: &str, reverse: bool) {
        if self.action_name != action_name || self.reverse != reverse {
            self.restart(action_name, reverse);
        }
    }

    /// Restart an action after leaving a non-tracking control mode, even when its name
    /// matches the interrupted action. Its root-motion anchor must follow the current body.
    pub fn restart(&mut self, action_name: &str, reverse: bool) {
        self.action_name = action_name.to_owned();
        self.elapsed_seconds = 0.0;
        self.reverse = reverse;
        self.root_motion_anchor_abs = None;
        self.root_motion_reference_y = None;
    }
}

fn root_motion_pd_force(
    current_y: f32,
    target_y: f32,
    vertical_velocity: f32,
    total_mass_kg: f32,
    stiffness: f32,
    damping: f32,
    max_acceleration: f32,
) -> Vec3 {
    let acceleration = ((target_y - current_y) * stiffness - vertical_velocity * damping)
        .clamp(-max_acceleration.max(0.0), max_acceleration.max(0.0));
    Vec3::Y * acceleration * total_mass_kg.max(0.0)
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

#[derive(Clone, Copy)]
pub(super) struct BodyAngularState {
    pub(super) rotation: Quat,
    pub(super) angular_velocity: Vec3,
}

#[derive(Clone, Copy)]
pub(super) struct JointMotorTuning {
    pub(super) stiffness: f32,
    pub(super) damping: f32,
    pub(super) max_torque: f32,
}

/// Computes a bounded world-space PD torque from the measured and desired
/// parent-child relative orientations. Angular damping is evaluated in the parent frame.
pub(super) fn joint_relative_pd_torque(
    parent: BodyAngularState,
    child: BodyAngularState,
    desired_relative: Quat,
    tuning: JointMotorTuning,
) -> Vec3 {
    let current_relative = (parent.rotation.inverse() * child.rotation).normalize();
    let desired_relative = desired_relative.normalize();
    let mut error = (desired_relative * current_relative.inverse()).normalize();
    if error.w < 0.0 {
        error = -error;
    }

    let (axis, angle) = error.to_axis_angle();
    if !angle.is_finite() || !axis.is_finite() {
        return Vec3::ZERO;
    }

    let relative_angular_velocity =
        parent.rotation.inverse() * (child.angular_velocity - parent.angular_velocity);
    let torque_parent_local =
        axis * (tuning.stiffness * angle) - relative_angular_velocity * tuning.damping;
    (parent.rotation * torque_parent_local).clamp_length_max(tuning.max_torque.max(0.0))
}

/// A revolute actuator is allowed to drive only its hinge degree of freedom.
/// Spherical-joint actuators retain their full three-axis torque.
pub(super) fn project_joint_motor_torque(
    child_name: &str,
    parent_rotation: Quat,
    torque: Vec3,
) -> Vec3 {
    if child_name.starts_with("Leg_") || child_name.starts_with("Hand_") {
        let hinge_axis = (parent_rotation * Vec3::X).normalize_or_zero();
        hinge_axis * torque.dot(hinge_axis)
    } else {
        torque
    }
}

/// Applies action-driven joint-relative PD torques and bounded environmental forces.
///
/// Action JSON supplies desired body orientations. The controller converts those targets
/// into relative joint errors and applies equal-and-opposite torques to parent and child.
/// Avian constraints preserve joint anchors; no segment translation springs or transform
/// corrections are applied. Every segment remains a dynamic rigid body.
#[allow(clippy::too_many_arguments)]
pub fn drive_human_action_pose(
    time: Res<Time<Fixed>>,
    action_state: Option<ResMut<HumanActionState>>,
    runtime: Option<Res<HumanControlRuntime>>,
    motions: Option<Res<HumanMotionLibrary>>,
    rig: Option<Res<HumanRig>>,
    settings: Option<Res<HumanPhysicsSettings>>,
    player: Option<Res<HumanPlayer>>,
    origin: Res<WorldOrigin>,
    root_transforms: Query<(&Transform, &PhysicalEntityStats)>,
    mut bodies: Query<(Entity, &HumanBodyPart, &Transform, Forces)>,
) {
    let (
        Some(mut action_state),
        Some(runtime),
        Some(motions),
        Some(rig),
        Some(settings),
        Some(player),
    ) = (action_state, runtime, motions, rig, settings, player)
    else {
        return;
    };

    if runtime.mode == HumanControlMode::Recovering {
        return;
    }
    let hold_idle_pose = matches!(
        runtime.mode,
        HumanControlMode::AwaitingNewAction | HumanControlMode::Ragdoll
    );
    let Ok((root_transform, stats)) = root_transforms.get(player.root) else {
        return;
    };

    let target_action_name = if hold_idle_pose {
        settings.controls.idle.as_str()
    } else {
        action_state.action_name.as_str()
    };
    let Some(action) = motions.action(target_action_name) else {
        warn!(
            "Human action '{}' is missing; selecting idle",
            target_action_name
        );
        action_state.select("idle", false);
        return;
    };

    let sample_time = if hold_idle_pose {
        0.0
    } else if action.looping {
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
    if action_state.root_motion_anchor_abs.is_none() {
        action_state.root_motion_anchor_abs =
            Some(root_transform.translation.as_dvec3() + origin.0);
    }
    if action_state.root_motion_reference_y.is_none() {
        let Ok(initial_pose) = rig.sample_engine_body_pose_scaled(
            action,
            0.0,
            action_state.reverse,
            stats.frame,
        ) else {
            return;
        };
        let Some(initial_root) = initial_pose.get("Root") else {
            return;
        };
        action_state.root_motion_reference_y = Some(initial_root.center_engine.y);
    }

    let (root_yaw, _, _) = root_transform.rotation.to_euler(EulerRot::YXZ);
    let heading_yaw = if action_state.heading_yaw_radians.is_finite() {
        action_state.heading_yaw_radians
    } else {
        root_yaw
    };
    let heading = Quat::from_rotation_y(heading_yaw);
    let strength_scale = stats.strength_multiplier();
    let frame = stats.frame;
    // Similar-frame actuator torque scales with muscle cross-sectional area (L²)
    // and its moment arm (L). Damping follows a separate L⁴ estimate.
    let torque_scale = frame.powi(3);
    let damping_scale = frame.powi(4);
    let jump_assist = &settings.temporary_assists.jump_launch;
    let root_motion_enabled = runtime.mode == HumanControlMode::Tracking
        && (action.balance_mode == HumanBalanceMode::Grounded
            || action_state.action_name == settings.controls.jump);
    let root_motion_anchor_abs = action_state
        .root_motion_anchor_abs
        .unwrap_or(root_transform.translation.as_dvec3() + origin.0);
    let root_motion_reference_y = action_state
        .root_motion_reference_y
        .unwrap_or(root_target.center_engine.y);
    let is_jump = !hold_idle_pose && action_state.action_name == settings.controls.jump;
    let jump_leg_scale = if is_jump && jump_assist.enabled {
        jump_assist.strength
    } else {
        1.0
    };

    let wall_grip_force = if !hold_idle_pose
        && action_state.wall_grip_active
        && action_state.wall_grip_normal.is_finite()
        && action_state.wall_grip_normal.length_squared() > 0.9
    {
        Some(
            -action_state.wall_grip_normal.normalize()
                * settings.climb_contact_push_force_n
                * strength_scale
                * stats.mass_multiplier(),
        )
    } else {
        None
    };

    let mut body_states = HashMap::with_capacity(player.bodies.len());
    for (entity, part, transform, mut forces) in &mut bodies {
        let angular_velocity = forces.angular_velocity();
        body_states.insert(
            entity,
            BodyAngularState {
                rotation: transform.rotation,
                angular_velocity,
            },
        );

        if part.bone_name == "Root" && root_motion_enabled {
            // Root-track vertical motion is part of the authored action, not just a
            // visual animation. Track it with a bounded whole-assembly force while
            // leaving horizontal locomotion and airborne fall physics independent.
            let target_y = (root_motion_anchor_abs.y - origin.0.y) as f32
                + (root_target.center_engine.y - root_motion_reference_y);
            let strength = stats.strength_multiplier().clamp(0.0, 2.0);
            let root_force = root_motion_pd_force(
                transform.translation.y,
                target_y,
                forces.linear_velocity().y,
                settings.total_mass_kg * stats.mass_multiplier(),
                settings.action_safety.root_position_stiffness_s2 * strength,
                settings.action_safety.root_position_damping_s_inv * strength,
                settings.action_safety.max_root_recovery_acceleration_m_s2 * strength,
            );
            forces.apply_force(root_force);
        }

        if part.bone_name == "Root" && action_state.grounded && !hold_idle_pose {
            let drive_force = grounded_locomotion_force(
                forces.linear_velocity(),
                action_state.movement_direction,
                action_state.run_requested,
                &settings.locomotion,
                settings.total_mass_kg * stats.mass_multiplier(),
                strength_scale,
            );
            forces.apply_force(drive_force);
        }

        if (part.bone_name == "Hand_L" || part.bone_name == "Hand_R")
            && let Some(force) = wall_grip_force
        {
            forces.apply_force(force);
        }
    }

    // Drive every articulated edge once. Parent and child receive equal-and-opposite
    // torques, so internal pose tracking does not inject net angular momentum.
    for (child_name, child_entity) in &player.bodies {
        if child_name == "Root" {
            continue;
        }
        let Some(parent_name) = rig.nearest_body_parent_name(child_name) else {
            continue;
        };
        let Some(parent_entity) = player.bodies.get(parent_name) else {
            continue;
        };
        let (Some(parent_state), Some(child_state)) = (
            body_states.get(parent_entity),
            body_states.get(child_entity),
        ) else {
            continue;
        };
        let (Some(parent_target), Some(child_target)) =
            (sampled.get(parent_name), sampled.get(child_name))
        else {
            continue;
        };

        let desired_parent_rotation =
            (heading * player.idle_root_rotation_engine.inverse() * parent_target.rotation_engine)
                .normalize();
        let desired_child_rotation =
            (heading * player.idle_root_rotation_engine.inverse() * child_target.rotation_engine)
                .normalize();

        let is_leg_joint = matches!(
            child_name.as_str(),
            "Thigh_L" | "Thigh_R" | "Leg_L" | "Leg_R"
        );
        // Jump launch remains an action-specific leg extension boost. No extra
        // rotational assistance is applied to limbs during idle, walk, or other poses.
        let jump_leg_assist = is_jump && jump_assist.enabled && is_leg_joint;
        let assist_scale = if jump_leg_assist { jump_leg_scale } else { 1.0 };
        let stiffness = settings.pose_stiffness_nm_per_rad * assist_scale * torque_scale;
        let damping = settings.pose_damping_nm_s_per_rad * assist_scale * damping_scale;
        let max_torque = settings.max_pose_torque_nm * assist_scale * strength_scale * torque_scale;

        let desired_relative =
            (desired_parent_rotation.inverse() * desired_child_rotation).normalize();
        let torque = joint_relative_pd_torque(
            *parent_state,
            *child_state,
            desired_relative,
            JointMotorTuning {
                stiffness,
                damping,
                max_torque,
            },
        );
        let torque = project_joint_motor_torque(child_name, parent_state.rotation, torque);

        if let Ok((_, _, _, mut child_forces)) = bodies.get_mut(*child_entity) {
            child_forces.apply_torque(torque);
        }
        if let Ok((_, _, _, mut parent_forces)) = bodies.get_mut(*parent_entity) {
            parent_forces.apply_torque(-torque);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BodyAngularState, HumanActionState, HumanLocomotionSettings, JointMotorTuning,
        joint_relative_pd_torque, project_joint_motor_torque, root_motion_pd_force,
    };
    use bevy::{math::DVec3, prelude::{Quat, Vec3}};

    #[test]
    fn root_motion_servo_tracks_authored_vertical_displacement_with_a_finite_force_cap() {
        let at_target = root_motion_pd_force(1.0, 1.0, 0.0, 73.0, 100.0, 20.0, 30.0);
        assert_eq!(at_target, Vec3::ZERO);

        let corrective = root_motion_pd_force(1.0, 1.1, 0.0, 73.0, 100.0, 20.0, 30.0);
        assert!((corrective.y - 730.0).abs() < 1.0e-3);

        let capped = root_motion_pd_force(1.0, 2.0, 0.0, 73.0, 100.0, 20.0, 30.0);
        assert!((capped.y - 2_190.0).abs() < 1.0e-3);
    }

    #[test]
    fn selecting_a_new_action_restarts_only_its_pose_timeline_and_root_anchor() {
        let mut state = HumanActionState {
            action_name: "run".to_owned(),
            elapsed_seconds: 0.8,
            heading_yaw_radians: 1.2,
            root_motion_anchor_abs: Some(DVec3::new(1.0, 2.0, 3.0)),
            root_motion_reference_y: Some(0.75),
            ..Default::default()
        };
        state.restart("jump", false);

        assert_eq!(state.action_name, "jump");
        assert_eq!(state.elapsed_seconds, 0.0);
        assert_eq!(state.heading_yaw_radians, 1.2);
        assert_eq!(state.root_motion_anchor_abs, None);
        assert_eq!(state.root_motion_reference_y, None);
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
    fn joint_relative_motor_is_invariant_to_common_world_rotation() {
        let parent = Quat::from_rotation_y(0.7);
        let child = parent * Quat::from_rotation_x(0.25);
        let torque = joint_relative_pd_torque(
            BodyAngularState {
                rotation: parent,
                angular_velocity: Vec3::ZERO,
            },
            BodyAngularState {
                rotation: child,
                angular_velocity: Vec3::ZERO,
            },
            Quat::from_rotation_x(0.25),
            JointMotorTuning {
                stiffness: 500.0,
                damping: 80.0,
                max_torque: 1_000.0,
            },
        );
        assert!(torque.length() < 1.0e-4);
    }

    #[test]
    fn joint_relative_motor_corrects_child_error_and_damps_relative_velocity() {
        let child_rotation = Quat::from_rotation_z(0.2);
        let stationary_parent = BodyAngularState {
            rotation: Quat::IDENTITY,
            angular_velocity: Vec3::ZERO,
        };
        let displaced_child = BodyAngularState {
            rotation: child_rotation,
            angular_velocity: Vec3::ZERO,
        };
        let corrective = joint_relative_pd_torque(
            stationary_parent,
            displaced_child,
            Quat::IDENTITY,
            JointMotorTuning {
                stiffness: 500.0,
                damping: 80.0,
                max_torque: 1_000.0,
            },
        );
        assert!(corrective.z < 0.0);

        let moving_child = BodyAngularState {
            rotation: Quat::IDENTITY,
            angular_velocity: Vec3::Z,
        };
        let damping = joint_relative_pd_torque(
            stationary_parent,
            moving_child,
            Quat::IDENTITY,
            JointMotorTuning {
                stiffness: 0.0,
                damping: 80.0,
                max_torque: 1_000.0,
            },
        );
        assert!(damping.z < 0.0);
    }

    #[test]
    fn revolute_actuator_torque_is_projected_to_the_hinge_axis() {
        let parent_rotation = Quat::from_rotation_z(0.35);
        let hinge_axis = parent_rotation * Vec3::X;
        let torque = Vec3::new(2.0, 3.0, 4.0);
        let projected = project_joint_motor_torque("Leg_L", parent_rotation, torque);
        assert!((projected.cross(hinge_axis)).length() < 1.0e-5);
        assert!((projected.length() - torque.dot(hinge_axis).abs()).abs() < 1.0e-5);

        let spherical = project_joint_motor_torque("Thigh_L", parent_rotation, torque);
        assert_eq!(spherical, torque);
    }

    #[test]
    fn drive_human_action_pose_query_initializes_without_overlapping_forces_access() {
        use bevy::ecs::system::{IntoSystem, System};
        let mut world = bevy::prelude::World::new();
        let mut system = IntoSystem::into_system(super::drive_human_action_pose);
        system.initialize(&mut world);
    }
}
