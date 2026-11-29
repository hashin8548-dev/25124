use std::collections::BTreeMap;

use avian3d::prelude::{Forces, ReadRigidBodyForces, WriteRigidBodyForces};
use bevy::prelude::*;

use crate::physics::PhysicalEntityStats;

use super::actuation::{
    BodyAngularState, JointMotorTuning, joint_relative_pd_torque, project_joint_motor_torque,
};
use super::motion::HumanBalanceMode;
use super::{
    HumanActionState, HumanBodyPart, HumanMotionLibrary, HumanPhysicsSettings, HumanPlayer,
    HumanRig,
};

/// Control authority for the articulated body. Physics remains active in every mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HumanControlMode {
    #[default]
    Tracking,
    Recovering,
    AwaitingNewAction,
    Ragdoll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HumanInterruptionReason {
    HardJointDeviation,
    HardRelativePositionDeviation,
    SustainedDeviation,
    RecoveryTimeout,
    RecoveryStalled,
    NoStableCheckpoint,
    ExpiredCheckpoint,
    CheckpointOutOfReach,
    MissingPhysicsBody,
    NonFinitePhysicsState,
}

#[derive(Clone, Debug)]
pub struct HumanStableCheckpoint {
    pub root_translation: Vec3,
    pub root_rotation: Quat,
    /// Child body orientation relative to its nearest physical parent.
    pub joint_relative_rotations: BTreeMap<String, Quat>,
    pub captured_at_seconds: f32,
}

#[derive(Clone, Debug, Resource)]
pub struct HumanControlRuntime {
    pub mode: HumanControlMode,
    pub interrupted_action: Option<String>,
    pub interruption_reason: Option<HumanInterruptionReason>,
    pub deviation_seconds: f32,
    pub stable_seconds: f32,
    pub elapsed_seconds: f32,
    pub checkpoint: Option<HumanStableCheckpoint>,
    pub recovery_elapsed_seconds: f32,
    pub recovery_stagnant_seconds: f32,
    pub best_recovery_error_rad: f32,
    pub best_recovery_position_error_m: f32,
}

impl Default for HumanControlRuntime {
    fn default() -> Self {
        Self {
            mode: HumanControlMode::Tracking,
            interrupted_action: None,
            interruption_reason: None,
            deviation_seconds: 0.0,
            stable_seconds: 0.0,
            elapsed_seconds: 0.0,
            checkpoint: None,
            recovery_elapsed_seconds: 0.0,
            recovery_stagnant_seconds: 0.0,
            best_recovery_error_rad: f32::INFINITY,
            best_recovery_position_error_m: f32::INFINITY,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PoseDeviation {
    max_joint_angle_rad: f32,
    max_relative_position_m: f32,
}

#[derive(Clone, Copy)]
struct MeasuredBody {
    transform: Transform,
    linear_velocity: Vec3,
    angular_velocity: Vec3,
}

fn quaternion_angle(a: Quat, b: Quat) -> f32 {
    let dot = a.normalize().dot(b.normalize()).abs().clamp(-1.0, 1.0);
    2.0 * dot.acos()
}

fn root_rotation_pd_torque(
    current_rotation: Quat,
    desired_rotation: Quat,
    angular_velocity: Vec3,
    tuning: JointMotorTuning,
) -> Vec3 {
    let mut error = (desired_rotation * current_rotation.inverse()).normalize();
    if error.w < 0.0 {
        error = -error;
    }
    let (axis, angle) = error.to_axis_angle();
    if !angle.is_finite() || !axis.is_finite() {
        return Vec3::ZERO;
    }
    (axis * (tuning.stiffness * angle) - angular_velocity * tuning.damping)
        .clamp_length_max(tuning.max_torque.max(0.0))
}

fn root_translation_pd_force(
    current_translation: Vec3,
    desired_translation: Vec3,
    linear_velocity: Vec3,
    total_mass_kg: f32,
    settings: &super::HumanActionSafetySettings,
) -> Vec3 {
    let position_error = (desired_translation - current_translation).with_y(0.0);
    let planar_velocity = linear_velocity.with_y(0.0);
    let acceleration = (position_error * settings.root_position_stiffness_s2
        - planar_velocity * settings.root_position_damping_s_inv)
        .clamp_length_max(settings.max_root_recovery_acceleration_m_s2);
    acceleration * total_mass_kg.max(0.0)
}

fn update_deviation_timer(
    deviation: PoseDeviation,
    current_seconds: f32,
    delta_seconds: f32,
    frame: f32,
    settings: &super::HumanActionSafetySettings,
) -> (Option<HumanInterruptionReason>, f32) {
    if deviation.max_joint_angle_rad >= settings.hard_joint_deviation_rad {
        return (
            Some(HumanInterruptionReason::HardJointDeviation),
            current_seconds,
        );
    }
    let positional_scale = frame.clamp(0.1, 5.0);
    if deviation.max_relative_position_m
        >= settings.hard_relative_position_deviation_m * positional_scale
    {
        return (
            Some(HumanInterruptionReason::HardRelativePositionDeviation),
            current_seconds,
        );
    }

    let sustained = deviation.max_joint_angle_rad >= settings.soft_joint_deviation_rad
        || deviation.max_relative_position_m
            >= settings.soft_relative_position_deviation_m * positional_scale;
    let next_seconds = if sustained {
        current_seconds + delta_seconds.max(0.0)
    } else {
        0.0
    };
    if next_seconds >= settings.soft_deviation_seconds {
        (
            Some(HumanInterruptionReason::SustainedDeviation),
            next_seconds,
        )
    } else {
        (None, next_seconds)
    }
}

fn update_deviation_timer_with_checkpoint(
    deviation: PoseDeviation,
    current_seconds: f32,
    delta_seconds: f32,
    frame: f32,
    settings: &super::HumanActionSafetySettings,
    checkpoint_available: bool,
) -> (Option<HumanInterruptionReason>, f32) {
    if !checkpoint_available {
        return (None, 0.0);
    }
    update_deviation_timer(deviation, current_seconds, delta_seconds, frame, settings)
}

fn measure_action_deviation(
    rig: &HumanRig,
    player: &HumanPlayer,
    sampled: &BTreeMap<String, super::rig::HumanBonePose>,
    heading: Quat,
    bodies: &BTreeMap<String, MeasuredBody>,
) -> PoseDeviation {
    let Some(_root_target) = sampled.get("Root") else {
        return PoseDeviation::default();
    };

    let mut result = PoseDeviation::default();
    if let (Some(root), Some(root_target)) = (bodies.get("Root"), sampled.get("Root")) {
        let desired_root = (heading
            * player.idle_root_rotation_engine.inverse()
            * root_target.rotation_engine)
            .normalize();
        result.max_joint_angle_rad = quaternion_angle(root.transform.rotation, desired_root);
    }
    for child_name in player.bodies.keys().filter(|name| name.as_str() != "Root") {
        let Some(parent_name) = rig.nearest_body_parent_name(child_name) else {
            continue;
        };
        let (Some(parent), Some(child), Some(parent_target), Some(child_target)) = (
            bodies.get(parent_name),
            bodies.get(child_name),
            sampled.get(parent_name),
            sampled.get(child_name),
        ) else {
            continue;
        };

        let desired_parent =
            (heading * player.idle_root_rotation_engine.inverse() * parent_target.rotation_engine)
                .normalize();
        let desired_child =
            (heading * player.idle_root_rotation_engine.inverse() * child_target.rotation_engine)
                .normalize();
        let desired_relative = (desired_parent.inverse() * desired_child).normalize();
        let actual_relative =
            (parent.transform.rotation.inverse() * child.transform.rotation).normalize();
        result.max_joint_angle_rad = result
            .max_joint_angle_rad
            .max(quaternion_angle(actual_relative, desired_relative));

        // Compare the segment-center relationship in the parent frame. Absolute world
        // displacement is intentionally excluded so a valid root translation is harmless.
        let expected_local = parent_target.rotation_engine.inverse()
            * (child_target.center_engine - parent_target.center_engine);
        let actual_local = parent.transform.rotation.inverse()
            * (child.transform.translation - parent.transform.translation);
        result.max_relative_position_m = result
            .max_relative_position_m
            .max(actual_local.distance(expected_local));
    }
    result
}

fn measured_bodies(
    bodies: &Query<(Entity, &HumanBodyPart, &Transform, Forces)>,
) -> BTreeMap<String, MeasuredBody> {
    bodies
        .iter()
        .map(|(_, part, transform, forces)| {
            (
                part.bone_name.clone(),
                MeasuredBody {
                    transform: *transform,
                    linear_velocity: forces.linear_velocity(),
                    angular_velocity: forces.angular_velocity(),
                },
            )
        })
        .collect()
}

fn rigid_body_state_is_finite(
    transform: &Transform,
    linear_velocity: Vec3,
    angular_velocity: Vec3,
) -> bool {
    transform.translation.is_finite()
        && transform.rotation.is_finite()
        && linear_velocity.is_finite()
        && angular_velocity.is_finite()
}

fn measured_body_is_finite(body: &MeasuredBody) -> bool {
    rigid_body_state_is_finite(&body.transform, body.linear_velocity, body.angular_velocity)
}

fn capture_checkpoint(
    runtime: &HumanControlRuntime,
    rig: &HumanRig,
    player: &HumanPlayer,
    bodies: &BTreeMap<String, MeasuredBody>,
) -> Option<HumanStableCheckpoint> {
    let root = bodies.get("Root")?;
    let mut joint_relative_rotations = BTreeMap::new();
    for child_name in player.bodies.keys().filter(|name| name.as_str() != "Root") {
        let parent_name = rig.nearest_body_parent_name(child_name)?;
        let parent = bodies.get(parent_name)?;
        let child = bodies.get(child_name)?;
        joint_relative_rotations.insert(
            child_name.clone(),
            (parent.transform.rotation.inverse() * child.transform.rotation).normalize(),
        );
    }
    Some(HumanStableCheckpoint {
        root_translation: root.transform.translation,
        root_rotation: root.transform.rotation,
        joint_relative_rotations,
        captured_at_seconds: runtime.elapsed_seconds,
    })
}

fn checkpoint_is_stable(
    action: &super::HumanAction,
    action_state: &HumanActionState,
    deviation: PoseDeviation,
    bodies: &BTreeMap<String, MeasuredBody>,
    frame: f32,
    settings: &super::HumanActionSafetySettings,
) -> bool {
    action.balance_mode == HumanBalanceMode::Grounded
        && action_state.grounded
        && !action_state.wall_grip_active
        && action_state.movement_direction.length_squared() < 1.0e-4
        && deviation.max_joint_angle_rad <= settings.checkpoint_max_joint_error_rad
        && deviation.max_relative_position_m
            <= settings.checkpoint_max_relative_position_error_m * frame
        && !bodies.is_empty()
        && bodies.values().all(|body| {
            body.linear_velocity.length() <= settings.checkpoint_max_linear_speed_m_s
                && body.angular_velocity.length() <= settings.checkpoint_max_angular_speed_rad_s
        })
}

/// Compares measured relative body poses with the action pose sampled at the next fixed
/// physics time. This system runs before actuation, so intentional fast motion is not
/// compared against the previous frame's target.
#[allow(clippy::too_many_arguments)]
pub(super) fn monitor_human_action(
    time: Res<Time<Fixed>>,
    action_state: Option<Res<HumanActionState>>,
    runtime: Option<ResMut<HumanControlRuntime>>,
    motions: Option<Res<HumanMotionLibrary>>,
    rig: Option<Res<HumanRig>>,
    settings: Option<Res<HumanPhysicsSettings>>,
    player: Option<Res<HumanPlayer>>,
    bodies: Query<(Entity, &HumanBodyPart, &Transform, Forces)>,
) {
    let (
        Some(action_state),
        Some(mut runtime),
        Some(motions),
        Some(rig),
        Some(settings),
        Some(player),
    ) = (action_state, runtime, motions, rig, settings, player)
    else {
        return;
    };

    let delta_seconds = time.delta_secs().max(0.0);
    runtime.elapsed_seconds += delta_seconds;
    if runtime.mode == HumanControlMode::Ragdoll {
        return;
    }

    let body_states = measured_bodies(&bodies);
    if player
        .bodies
        .keys()
        .any(|name| !body_states.contains_key(name))
    {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interrupted_action = Some(action_state.action_name.clone());
        runtime.interruption_reason = Some(HumanInterruptionReason::MissingPhysicsBody);
        return;
    }
    if body_states
        .values()
        .any(|body| !measured_body_is_finite(body))
    {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interrupted_action = Some(action_state.action_name.clone());
        runtime.interruption_reason = Some(HumanInterruptionReason::NonFinitePhysicsState);
        return;
    }
    if runtime.mode != HumanControlMode::Tracking {
        return;
    }

    let Some(action) = motions.action(&action_state.action_name) else {
        return;
    };
    let sample_time = if action.looping {
        action_state.elapsed_seconds + delta_seconds
    } else {
        (action_state.elapsed_seconds + delta_seconds).min(action.duration_seconds)
    };
    let Ok(sampled) = rig.sample_engine_body_pose_scaled(
        action,
        sample_time,
        action_state.reverse,
        settings.stats.frame,
    ) else {
        return;
    };
    let heading_yaw = if action_state.heading_yaw_radians.is_finite() {
        action_state.heading_yaw_radians
    } else {
        0.0
    };
    let deviation = measure_action_deviation(
        &rig,
        &player,
        &sampled,
        Quat::from_rotation_y(heading_yaw),
        &body_states,
    );

    let (interruption, next_deviation_seconds) = update_deviation_timer_with_checkpoint(
        deviation,
        runtime.deviation_seconds,
        delta_seconds,
        settings.stats.frame,
        &settings.action_safety,
        runtime.checkpoint.is_some(),
    );
    runtime.deviation_seconds = next_deviation_seconds;
    if let Some(reason) = interruption {
        runtime.mode = HumanControlMode::Recovering;
        runtime.interrupted_action = Some(action_state.action_name.clone());
        runtime.interruption_reason = Some(reason);
        runtime.recovery_elapsed_seconds = 0.0;
        runtime.recovery_stagnant_seconds = 0.0;
        runtime.best_recovery_error_rad = f32::INFINITY;
        runtime.best_recovery_position_error_m = f32::INFINITY;
        runtime.stable_seconds = 0.0;
        return;
    }

    if checkpoint_is_stable(
        action,
        &action_state,
        deviation,
        &body_states,
        settings.stats.frame,
        &settings.action_safety,
    ) {
        runtime.stable_seconds += delta_seconds;
        if runtime.stable_seconds >= settings.action_safety.checkpoint_stability_seconds {
            runtime.checkpoint = capture_checkpoint(&runtime, &rig, &player, &body_states);
        }
    } else {
        runtime.stable_seconds = 0.0;
    }
}

/// Applies bounded joint and root orientation torques toward the last measured stable
/// checkpoint. It never writes transforms or clears momentum.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_human_recovery(
    time: Res<Time<Fixed>>,
    runtime: Option<ResMut<HumanControlRuntime>>,
    action_state: Option<Res<HumanActionState>>,
    rig: Option<Res<HumanRig>>,
    settings: Option<Res<HumanPhysicsSettings>>,
    player: Option<Res<HumanPlayer>>,
    root_stats: Query<&PhysicalEntityStats>,
    mut bodies: Query<(Entity, &HumanBodyPart, &Transform, Forces)>,
) {
    let (Some(mut runtime), Some(action_state), Some(rig), Some(settings), Some(player)) =
        (runtime, action_state, rig, settings, player)
    else {
        return;
    };
    if runtime.mode != HumanControlMode::Recovering {
        return;
    }

    let Some(checkpoint) = runtime.checkpoint.clone() else {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::NoStableCheckpoint);
        return;
    };
    if runtime.elapsed_seconds - checkpoint.captured_at_seconds
        > settings.action_safety.max_checkpoint_age_seconds
    {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::ExpiredCheckpoint);
        return;
    }

    let mut body_states = BTreeMap::new();
    for (entity, part, transform, forces) in &mut bodies {
        body_states.insert(
            part.bone_name.clone(),
            (
                entity,
                *transform,
                forces.linear_velocity(),
                forces.angular_velocity(),
            ),
        );
    }
    if player
        .bodies
        .keys()
        .any(|name| !body_states.contains_key(name))
    {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::MissingPhysicsBody);
        return;
    }
    if body_states.values().any(|(_, transform, linear, angular)| {
        !rigid_body_state_is_finite(transform, *linear, *angular)
    }) {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::NonFinitePhysicsState);
        return;
    }

    let Some((root_entity, root_transform, root_linear_velocity, root_angular_velocity)) =
        body_states.get("Root").copied()
    else {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::NoStableCheckpoint);
        return;
    };
    if root_transform
        .translation
        .distance(checkpoint.root_translation)
        > settings.action_safety.max_recovery_displacement_m * settings.stats.frame
    {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::CheckpointOutOfReach);
        return;
    }

    let Ok(stats) = root_stats.get(player.root) else {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::NoStableCheckpoint);
        return;
    };
    let strength_scale = stats.strength_multiplier().clamp(0.0, 100.0);
    let frame = stats.frame;
    // Similar-frame muscle force scales with cross-sectional area (L²) and its
    // moment arm (L), giving an L³ torque-capacity scale, not the inertia L⁵ scale.
    let torque_scale = strength_scale * frame.powi(3);
    // For fixed controller bandwidth, critical damping scales approximately with
    // sqrt(inertia * stiffness): sqrt(L⁵ * L³) = L⁴.
    let tuning = JointMotorTuning {
        stiffness: settings.pose_stiffness_nm_per_rad * frame.powi(3) * 0.65,
        damping: settings.pose_damping_nm_s_per_rad * frame.powi(4),
        max_torque: settings.max_pose_torque_nm * torque_scale,
    };

    let root_error = quaternion_angle(root_transform.rotation, checkpoint.root_rotation);
    let root_position_error = (checkpoint.root_translation - root_transform.translation)
        .with_y(0.0)
        .length();
    let root_force = root_translation_pd_force(
        root_transform.translation,
        checkpoint.root_translation,
        root_linear_velocity,
        settings
            .body_mass_kg_for_frame("Root", frame)
            .expect("validated root segment mass exists"),
        &settings.action_safety,
    );
    let root_torque = root_rotation_pd_torque(
        root_transform.rotation,
        checkpoint.root_rotation,
        root_angular_velocity,
        tuning,
    );
    if let Ok((_, _, _, mut forces)) = bodies.get_mut(root_entity) {
        forces.apply_force(root_force);
        forces.apply_torque(root_torque);
    }

    let mut angle_sum = 0.0_f32;
    let mut max_joint_error = 0.0_f32;
    let mut joint_count = 0_u32;
    for child_name in player.bodies.keys().filter(|name| name.as_str() != "Root") {
        let Some(parent_name) = rig.nearest_body_parent_name(child_name) else {
            continue;
        };
        let (
            Some((parent_entity, parent_transform, _, parent_angular_velocity)),
            Some((child_entity, child_transform, _, child_angular_velocity)),
            Some(target_relative),
        ) = (
            body_states.get(parent_name),
            body_states.get(child_name),
            checkpoint.joint_relative_rotations.get(child_name),
        )
        else {
            continue;
        };
        let parent_state = BodyAngularState {
            rotation: parent_transform.rotation,
            angular_velocity: *parent_angular_velocity,
        };
        let child_state = BodyAngularState {
            rotation: child_transform.rotation,
            angular_velocity: *child_angular_velocity,
        };
        let actual_relative =
            (parent_transform.rotation.inverse() * child_transform.rotation).normalize();
        let error = quaternion_angle(actual_relative, *target_relative);
        angle_sum += error;
        max_joint_error = max_joint_error.max(error);
        joint_count += 1;

        let torque = project_joint_motor_torque(
            child_name,
            parent_transform.rotation,
            joint_relative_pd_torque(parent_state, child_state, *target_relative, tuning),
        );
        if let Ok((_, _, _, mut child_forces)) = bodies.get_mut(*child_entity) {
            child_forces.apply_torque(torque);
        }
        if let Ok((_, _, _, mut parent_forces)) = bodies.get_mut(*parent_entity) {
            parent_forces.apply_torque(-torque);
        }
    }

    let mean_joint_error = if joint_count == 0 {
        f32::INFINITY
    } else {
        angle_sum / joint_count as f32
    };
    let recovery_error = root_error + mean_joint_error;
    let delta_seconds = time.delta_secs().max(0.0);
    runtime.recovery_elapsed_seconds += delta_seconds;
    let angular_progress = runtime.best_recovery_error_rad - recovery_error
        > settings.action_safety.recovery_progress_epsilon_rad;
    let positional_progress = runtime.best_recovery_position_error_m - root_position_error
        > settings.action_safety.recovery_position_progress_epsilon_m;
    if angular_progress || positional_progress {
        runtime.best_recovery_error_rad = runtime.best_recovery_error_rad.min(recovery_error);
        runtime.best_recovery_position_error_m = runtime
            .best_recovery_position_error_m
            .min(root_position_error);
        runtime.recovery_stagnant_seconds = 0.0;
    } else {
        runtime.recovery_stagnant_seconds += delta_seconds;
    }

    let velocities_settled = body_states.values().all(|(_, _, linear, angular)| {
        linear.length() <= settings.action_safety.checkpoint_max_linear_speed_m_s
            && angular.length() <= settings.action_safety.checkpoint_max_angular_speed_rad_s
    });
    if root_error <= 0.18
        && max_joint_error <= 0.2
        && root_position_error
            <= settings
                .action_safety
                .checkpoint_max_relative_position_error_m
                * frame
        && action_state.grounded
        && velocities_settled
    {
        // Keep the interrupted action latched until input selects a different action.
        runtime.mode = HumanControlMode::AwaitingNewAction;
        runtime.deviation_seconds = 0.0;
        runtime.stable_seconds = 0.0;
        return;
    }

    if runtime.recovery_elapsed_seconds >= settings.action_safety.max_recovery_seconds {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::RecoveryTimeout);
    } else if runtime.recovery_stagnant_seconds
        >= settings.action_safety.recovery_stagnation_seconds
    {
        runtime.mode = HumanControlMode::Ragdoll;
        runtime.interruption_reason = Some(HumanInterruptionReason::RecoveryStalled);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HumanInterruptionReason, JointMotorTuning, PoseDeviation, quaternion_angle,
        rigid_body_state_is_finite, root_rotation_pd_torque, root_translation_pd_force,
        update_deviation_timer, update_deviation_timer_with_checkpoint,
    };
    use crate::human::HumanActionSafetySettings;
    use bevy::prelude::{Quat, Transform, Vec3};

    #[test]
    fn non_finite_rigid_body_state_is_rejected() {
        assert!(rigid_body_state_is_finite(
            &Transform::IDENTITY,
            Vec3::ZERO,
            Vec3::ZERO,
        ));

        let mut invalid_transform = Transform::IDENTITY;
        invalid_transform.translation.x = f32::NAN;
        assert!(!rigid_body_state_is_finite(
            &invalid_transform,
            Vec3::ZERO,
            Vec3::ZERO,
        ));

        assert!(!rigid_body_state_is_finite(
            &Transform::IDENTITY,
            Vec3::ZERO,
            Vec3::new(0.0, f32::INFINITY, 0.0),
        ));
    }

    #[test]
    fn initial_deviation_is_ignored_until_a_stable_checkpoint_exists() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: settings.hard_joint_deviation_rad + 0.5,
            max_relative_position_m: 0.0,
        };
        let (reason, timer) = update_deviation_timer_with_checkpoint(
            deviation,
            0.0,
            1.0 / 60.0,
            1.0,
            &settings,
            false,
        );
        assert_eq!(reason, None);
        assert_eq!(timer, 0.0);

        let (reason, _) = update_deviation_timer_with_checkpoint(
            deviation,
            0.0,
            1.0 / 60.0,
            1.0,
            &settings,
            true,
        );
        assert_eq!(reason, Some(HumanInterruptionReason::HardJointDeviation));
    }

    #[test]
    fn hard_angular_deviation_interrupts_immediately() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: settings.hard_joint_deviation_rad + 0.01,
            max_relative_position_m: 0.0,
        };
        let (reason, timer) = update_deviation_timer(deviation, 0.0, 1.0 / 60.0, 1.0, &settings);
        assert_eq!(reason, Some(HumanInterruptionReason::HardJointDeviation));
        assert_eq!(timer, 0.0);
    }

    #[test]
    fn hard_relative_position_deviation_interrupts_immediately() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: 0.0,
            max_relative_position_m: settings.hard_relative_position_deviation_m + 0.01,
        };
        let (reason, _) = update_deviation_timer(deviation, 0.0, 1.0 / 60.0, 1.0, &settings);
        assert_eq!(
            reason,
            Some(HumanInterruptionReason::HardRelativePositionDeviation)
        );
    }

    #[test]
    fn moderate_deviation_requires_persistence_and_resets_when_tracking_recovers() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: settings.soft_joint_deviation_rad + 0.1,
            max_relative_position_m: 0.0,
        };
        let (reason, timer) = update_deviation_timer(deviation, 0.0, 0.05, 1.0, &settings);
        assert_eq!(reason, None);
        assert!((timer - 0.05).abs() < f32::EPSILON);

        let (reason, timer) =
            update_deviation_timer(PoseDeviation::default(), timer, 0.05, 1.0, &settings);
        assert_eq!(reason, None);
        assert_eq!(timer, 0.0);
    }

    #[test]
    fn sustained_moderate_deviation_interrupts_after_configured_duration() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: settings.soft_joint_deviation_rad + 0.1,
            max_relative_position_m: 0.0,
        };
        let (reason, timer) = update_deviation_timer(
            deviation,
            settings.soft_deviation_seconds - 0.01,
            0.02,
            1.0,
            &settings,
        );
        assert_eq!(reason, Some(HumanInterruptionReason::SustainedDeviation));
        assert!(timer >= settings.soft_deviation_seconds);
    }

    #[test]
    fn root_recovery_torque_scales_with_error_and_respects_capacity() {
        let tuning = JointMotorTuning {
            stiffness: 100.0,
            damping: 0.0,
            max_torque: 1_000.0,
        };
        let small = root_rotation_pd_torque(
            Quat::IDENTITY,
            Quat::from_rotation_x(0.1),
            Vec3::ZERO,
            tuning,
        );
        let large = root_rotation_pd_torque(
            Quat::IDENTITY,
            Quat::from_rotation_x(0.2),
            Vec3::ZERO,
            tuning,
        );
        assert!((large.length() - 2.0 * small.length()).abs() < 1.0e-3);

        let capped = root_rotation_pd_torque(
            Quat::IDENTITY,
            Quat::from_rotation_x(1.0),
            Vec3::ZERO,
            JointMotorTuning {
                max_torque: 3.0,
                ..tuning
            },
        );
        assert!((capped.length() - 3.0).abs() < 1.0e-5);
    }

    #[test]
    fn positional_safety_envelope_scales_with_body_frame_not_strength() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: 0.0,
            max_relative_position_m: 0.5,
        };
        let (baseline_reason, _) = update_deviation_timer(deviation, 0.0, 0.01, 1.0, &settings);
        let (large_frame_reason, timer) =
            update_deviation_timer(deviation, 0.0, 0.01, 2.0, &settings);
        assert_eq!(
            baseline_reason,
            Some(HumanInterruptionReason::HardRelativePositionDeviation)
        );
        assert_eq!(large_frame_reason, None);
        assert!(timer > 0.0);
    }

    #[test]
    fn root_recovery_force_is_planar_mass_scaled_and_acceleration_bounded() {
        let settings = HumanActionSafetySettings::default();
        let force = root_translation_pd_force(
            Vec3::ZERO,
            Vec3::new(10.0, 5.0, 0.0),
            Vec3::ZERO,
            20.0,
            &settings,
        );
        assert!(force.x > 0.0);
        assert_eq!(force.y, 0.0);
        assert_eq!(force.z, 0.0);
        assert!(
            (force.length() - 20.0 * settings.max_root_recovery_acceleration_m_s2).abs() < 1.0e-4
        );

        let mass_scaled = root_translation_pd_force(
            Vec3::ZERO,
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::ZERO,
            40.0,
            &settings,
        );
        let half_mass = root_translation_pd_force(
            Vec3::ZERO,
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::ZERO,
            20.0,
            &settings,
        );
        assert!((mass_scaled.length() - 2.0 * half_mass.length()).abs() < 1.0e-4);
    }

    #[test]
    fn angular_comparison_uses_shortest_quaternion_arc() {
        let a = Quat::from_rotation_y(0.4);
        let b = -a;
        assert!(quaternion_angle(a, b) < 1.0e-5);
        assert!(
            (quaternion_angle(Quat::IDENTITY, Quat::from_rotation_x(0.5)) - 0.5).abs() < 1.0e-5
        );
    }

    #[test]
    fn safety_thresholds_are_independent_of_strength_values() {
        let settings = HumanActionSafetySettings::default();
        let deviation = PoseDeviation {
            max_joint_angle_rad: settings.hard_joint_deviation_rad,
            max_relative_position_m: 0.0,
        };
        let (first, _) = update_deviation_timer(deviation, 0.0, 0.016, 1.0, &settings);
        // Strength is deliberately not an input to the safety decision.
        let (second, _) = update_deviation_timer(deviation, 0.0, 0.016, 1.0, &settings);
        assert_eq!(first, second);
        assert_eq!(first, Some(HumanInterruptionReason::HardJointDeviation));
        let _ = Vec3::ZERO;
    }
}
