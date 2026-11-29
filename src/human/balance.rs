use avian3d::prelude::{
    Forces, Gravity, ReadRigidBodyForces, SpatialQuery, SpatialQueryFilter, WriteRigidBodyForces,
};
use bevy::prelude::*;

use super::motion::HumanBalanceMode;
use super::rig::RigBone;
use super::safety::{HumanControlMode, HumanControlRuntime};
use super::{
    HumanActionState, HumanBalanceSettings, HumanBodyPart, HumanMotionLibrary,
    HumanPhysicsSettings, HumanPlayer, HumanRig,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct FootSupport {
    pub point: Vec3,
    pub normal: Vec3,
}

pub(super) fn lower_leg_ankle_position(
    leg_transform: &Transform,
    bone: &RigBone,
    frame: f32,
) -> Option<Vec3> {
    let geometry = bone.collision_geometry.as_ref()?;
    let center_offset = Vec3::from_array(geometry.center_offset_bone_m) * frame;
    let bone_head = leg_transform.translation - leg_transform.rotation * center_offset;
    Some(bone_head + leg_transform.rotation * Vec3::Y * (bone.length_m * frame))
}

/// Probes a four-point foot patch derived from the lower-leg bone tail.
/// The current rig has no foot bones, so this is a virtual support patch, not a collider.
pub(super) fn probe_foot_support(
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
    leg_transform: &Transform,
    bone: &RigBone,
    settings: &HumanBalanceSettings,
    frame: f32,
) -> Option<FootSupport> {
    let ankle = lower_leg_ankle_position(leg_transform, bone, frame)?;
    let forward = (leg_transform.rotation * Vec3::NEG_Z)
        .with_y(0.0)
        .normalize_or_zero();
    let lateral = (leg_transform.rotation * Vec3::X)
        .with_y(0.0)
        .normalize_or_zero();
    if forward.length_squared() < 0.5 || lateral.length_squared() < 0.5 {
        return None;
    }

    let forward_offset = settings.foot_forward_offset_m * frame;
    let backward_offset = settings.foot_backward_offset_m * frame;
    let half_width = settings.foot_half_width_m * frame;
    let origin_height = settings.probe_origin_height_m * frame;
    let probe_distance = settings.probe_distance_m * frame;
    let contact_slop = settings.contact_slop_m * frame;
    let offsets = [
        forward * forward_offset + lateral * half_width,
        forward * forward_offset - lateral * half_width,
        -forward * backward_offset + lateral * half_width,
        -forward * backward_offset - lateral * half_width,
    ];

    let mut point_sum = Vec3::ZERO;
    let mut normal_sum = Vec3::ZERO;
    let mut hit_count = 0_u32;
    for offset in offsets {
        let origin = ankle + offset + Vec3::Y * origin_height;
        let Some(hit) = spatial_query.cast_ray(origin, Dir3::NEG_Y, probe_distance, true, filter)
        else {
            continue;
        };
        if hit.normal.dot(Vec3::Y) < settings.minimum_ground_normal_y {
            continue;
        }
        if (hit.distance - origin_height).abs() > contact_slop {
            continue;
        }
        point_sum += origin - Vec3::Y * hit.distance;
        normal_sum += hit.normal.normalize_or_zero();
        hit_count += 1;
    }

    if hit_count == 0 {
        return None;
    }
    let normal = normal_sum.normalize_or_zero();
    if normal.length_squared() < 0.5 {
        return None;
    }
    Some(FootSupport {
        point: point_sum / hit_count as f32,
        normal,
    })
}

pub(super) fn root_pose_pd_torque(
    root_rotation: Quat,
    root_angular_velocity: Vec3,
    target_rotation: Quat,
    stiffness: f32,
    damping: f32,
    max_torque: f32,
) -> Vec3 {
    let mut error = (target_rotation * root_rotation.inverse()).normalize();
    if error.w < 0.0 {
        error = -error;
    }
    let (axis, angle) = error.to_axis_angle();
    if !angle.is_finite() || !axis.is_finite() || !root_angular_velocity.is_finite() {
        return Vec3::ZERO;
    }

    (axis * stiffness.max(0.0) * angle - root_angular_velocity * damping.max(0.0))
        .clamp_length_max(max_torque.max(0.0))
}

/// Applies action-aware virtual foot reactions, center-of-mass correction and root orientation.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_human_balance(
    spatial_query: Option<SpatialQuery>,
    gravity: Res<Gravity>,
    action_state: Option<ResMut<HumanActionState>>,
    motions: Option<Res<HumanMotionLibrary>>,
    rig: Option<Res<HumanRig>>,
    settings: Option<Res<HumanPhysicsSettings>>,
    player: Option<Res<HumanPlayer>>,
    runtime: Option<Res<HumanControlRuntime>>,
    mut bodies: Query<(Entity, &HumanBodyPart, &Transform, Forces)>,
) {
    let (Some(mut action_state), Some(motions), Some(rig), Some(settings), Some(player)) =
        (action_state, motions, rig, settings, player)
    else {
        return;
    };
    if !settings.balance.enabled {
        return;
    }
    let hold_idle_pose = runtime.as_ref().is_some_and(|runtime| {
        matches!(
            runtime.mode,
            HumanControlMode::AwaitingNewAction | HumanControlMode::Ragdoll
        )
    });
    let balance_action_name = if hold_idle_pose {
        settings.controls.idle.clone()
    } else {
        action_state.action_name.clone()
    };
    let action_balance_mode = motions
        .action(&balance_action_name)
        .map(|action| action.balance_mode);
    if action_balance_mode.is_none() {
        action_state.grounded = false;
    }

    let frame = settings.stats.frame;
    let filter = SpatialQueryFilter::from_excluded_entities(player.bodies.values().copied());
    let mut weighted_com = Vec3::ZERO;
    let mut weighted_velocity = Vec3::ZERO;
    let mut total_mass = 0.0_f32;
    let mut supports = Vec::<(Entity, Vec3, Vec3, Vec3)>::with_capacity(2);
    let mut root_rotation = None;
    let mut root_angular_velocity = Vec3::ZERO;

    for (entity, part, transform, forces) in &mut bodies {
        let Some(mass) = settings.body_mass_kg_for_frame(&part.bone_name, frame) else {
            continue;
        };
        if settings.balance.com_correction_enabled {
            weighted_com += transform.translation * mass;
            weighted_velocity += forces.linear_velocity() * mass;
        }
        total_mass += mass;

        if entity == player.root {
            root_rotation = Some(transform.rotation);
            root_angular_velocity = forces.angular_velocity();
        }
        if let Some(spatial_query) = spatial_query.as_ref()
            && (part.bone_name == "Leg_L" || part.bone_name == "Leg_R")
            && let Some(bone) = rig.bone(&part.bone_name)
            && let Some(support) = probe_foot_support(
                spatial_query,
                &filter,
                transform,
                bone,
                &settings.balance,
                frame,
            )
        {
            supports.push((entity, transform.translation, support.point, support.normal));
        }
    }

    action_state.grounded = !supports.is_empty();

    // The root motor follows the authored Root track relative to the idle basis. In
    // fallback modes that target is idle/upright; recovery owns its own checkpoint motor.
    let strength = settings.stats.strength_multiplier().clamp(0.0, 2.0);
    let recovering = runtime
        .as_ref()
        .is_some_and(|runtime| runtime.mode == HumanControlMode::Recovering);
    if !recovering && let Some(root_rotation) = root_rotation {
        let heading_yaw = if action_state.heading_yaw_radians.is_finite() {
            action_state.heading_yaw_radians
        } else {
            0.0
        };
        let heading = Quat::from_rotation_y(heading_yaw);
        let target_action_name = balance_action_name.as_str();
        let target_rotation = motions
            .action(target_action_name)
            .and_then(|action| {
                let sample_time = if hold_idle_pose {
                    0.0
                } else {
                    action_state.elapsed_seconds
                };
                let reverse = !hold_idle_pose && action_state.reverse;
                rig.sample_engine_body_pose_scaled(
                    action,
                    sample_time,
                    reverse,
                    settings.stats.frame,
                )
                .ok()
            })
            .and_then(|pose| pose.get("Root").copied())
            .map(|root_target| {
                (heading * player.idle_root_rotation_engine.inverse() * root_target.rotation_engine)
                    .normalize()
            })
            .unwrap_or_else(|| Quat::from_rotation_y(heading_yaw));
        let torque = root_pose_pd_torque(
            root_rotation,
            root_angular_velocity,
            target_rotation,
            settings.balance.upright_stiffness_nm_per_rad * strength,
            settings.balance.upright_damping_nm_s_per_rad * strength,
            settings.balance.max_upright_torque_nm * strength,
        );
        if let Ok((_, _, _, mut root_forces)) = bodies.get_mut(player.root) {
            root_forces.apply_torque(torque);
        }
    }

    if recovering || action_balance_mode != Some(HumanBalanceMode::Grounded) || total_mass <= 0.0 {
        return;
    }
    if settings.balance.com_correction_enabled && !supports.is_empty() {
        let center_of_mass = weighted_com / total_mass;
        let center_of_mass_velocity = weighted_velocity / total_mass;
        let support_count = supports.len() as f32;
        let support_center =
            supports.iter().map(|(_, _, point, _)| *point).sum::<Vec3>() / support_count;
        let support_normal = supports
            .iter()
            .map(|(_, _, _, normal)| *normal)
            .sum::<Vec3>()
            .normalize_or_zero();
        let com_to_support = support_center - center_of_mass;
        let tangent_error = com_to_support - support_normal * com_to_support.dot(support_normal);
        let tangent_velocity =
            center_of_mass_velocity - support_normal * center_of_mass_velocity.dot(support_normal);
        let balance_force = (tangent_error * settings.balance.com_stiffness_n_per_m
            - tangent_velocity * settings.balance.com_damping_n_s_per_m)
            .clamp_length_max(settings.balance.max_balance_force_n * strength);

        // The physics solver already supplies normal ground reaction through collider
        // contacts. Add only the friction-limited tangential correction here; adding a
        // second body-weight normal force would double-count support and can launch the rig.
        // The moment arm approximates the ankle link missing from the current rig.
        for (entity, body_center, contact_point, normal) in supports {
            let normal_load = (-gravity.0).dot(normal).max(0.0) * total_mass / support_count;
            let mut tangential_force = balance_force / support_count;
            tangential_force -= normal * tangential_force.dot(normal);
            tangential_force =
                tangential_force.clamp_length_max(normal_load * settings.static_friction);
            if let Ok((_, _, _, mut body_forces)) = bodies.get_mut(entity) {
                body_forces.apply_force(tangential_force);
                body_forces.apply_torque((contact_point - body_center).cross(tangential_force));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::human::{HumanBalanceSettings, HumanPhysicsSettings, HumanRig};
    use bevy::prelude::{Quat, Transform, Vec3};
    use std::path::Path;

    #[test]
    fn root_pose_motor_tracks_authored_rotation_and_damps_root_rotation() {
        let yaw = 0.6;
        let upright = Quat::from_rotation_y(yaw);
        assert!(
            super::root_pose_pd_torque(upright, Vec3::ZERO, upright, 100.0, 30.0, 80.0,).length()
                < 1.0e-5
        );

        let tilted = upright * Quat::from_rotation_z(0.2);
        let correction = super::root_pose_pd_torque(tilted, Vec3::ZERO, upright, 100.0, 30.0, 80.0);
        assert!(correction.length() > 0.0);
        assert!(correction.dot(Vec3::Z) < 0.0);

        let damping = super::root_pose_pd_torque(upright, Vec3::X, upright, 100.0, 30.0, 80.0);
        assert!(damping.x < 0.0);
        assert!(damping.length() <= 80.0);
    }

    #[test]
    fn balance_system_initializes_without_query_conflicts() {
        use bevy::ecs::system::{IntoSystem, System};
        use bevy::prelude::World;

        let mut world = World::new();
        let mut system = IntoSystem::into_system(super::apply_human_balance);
        system.initialize(&mut world);
    }

    #[test]
    fn configured_foot_patch_offsets_are_validated() {
        let settings = HumanPhysicsSettings::load(Path::new("data")).unwrap();
        assert!(settings.balance.foot_forward_offset_m > settings.balance.foot_backward_offset_m);
        assert!(settings.balance.foot_half_width_m > 0.0);
        assert!((0.02..=0.12).contains(&settings.balance.foot_collider_thickness_m));
        assert!(settings.balance.probe_distance_m > settings.balance.probe_origin_height_m);
    }

    #[test]
    fn ankle_position_uses_rig_center_offset_and_bone_length() {
        let rig = HumanRig::load(Path::new("data")).unwrap();
        let bone = rig.bone("Leg_L").unwrap();
        let geometry = bone.collision_geometry.as_ref().unwrap();
        let transform = Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::IDENTITY,
            ..Default::default()
        };
        let center_offset = Vec3::from_array(geometry.center_offset_bone_m);
        let expected = transform.translation - center_offset + Vec3::Y * bone.length_m;
        let actual = super::lower_leg_ankle_position(&transform, bone, 1.0).unwrap();
        assert!((actual - expected).length() < 1.0e-6);
    }

    #[test]
    fn balance_settings_are_loaded_into_the_runtime_profile() {
        let settings = HumanPhysicsSettings::load(Path::new("data")).unwrap();
        let _: HumanBalanceSettings = settings.balance;
        assert!(settings.balance.enabled);
        assert!(settings.balance.com_correction_enabled);
        assert_eq!(settings.balance.max_balance_force_n, 180.0);
        assert_eq!(settings.balance.upright_stiffness_nm_per_rad, 520.0);
        assert_eq!(settings.balance.upright_damping_nm_s_per_rad, 95.0);
        assert_eq!(settings.balance.max_upright_torque_nm, 700.0);
    }
}
