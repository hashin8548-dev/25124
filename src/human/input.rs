use avian3d::prelude::{LinearVelocity, SpatialQuery, SpatialQueryFilter};
use bevy::prelude::*;

use super::balance::probe_foot_support;
use super::safety::{HumanControlMode, HumanControlRuntime};
use super::{
    HumanActionState, HumanBodyPart, HumanMotionLibrary, HumanPhysicsSettings, HumanPlayer,
    HumanPlayerRoot, HumanRig,
};

const WALL_PROBE_DISTANCE_M: f32 = 1.0;
const DESCENDING_THRESHOLD_M_S: f32 = 0.25;

fn should_continue_jump_action(
    active_action: &str,
    jump_action: &str,
    grounded: bool,
    elapsed_seconds: f32,
    jump_duration_seconds: f32,
) -> bool {
    active_action == jump_action && (!grounded || elapsed_seconds < jump_duration_seconds)
}

fn should_enter_fall_action(
    active_action: &str,
    jump_action: &str,
    grounded: bool,
    descending: bool,
    was_climbing: bool,
) -> bool {
    !grounded && (descending || was_climbing || active_action != jump_action)
}

/// Selects source pose targets from player input and physical environment probes.
#[allow(clippy::too_many_arguments)]
pub fn update_human_controls(
    keys: Res<ButtonInput<KeyCode>>,
    spatial_query: SpatialQuery,
    action_state: Option<ResMut<HumanActionState>>,
    runtime: Option<ResMut<HumanControlRuntime>>,
    motions: Option<Res<HumanMotionLibrary>>,
    settings: Option<Res<HumanPhysicsSettings>>,
    player: Option<Res<HumanPlayer>>,
    rig: Option<Res<HumanRig>>,
    root: Query<(&Transform, &LinearVelocity), With<HumanPlayerRoot>>,
    body_transforms: Query<(&HumanBodyPart, &Transform), Without<HumanPlayerRoot>>,
) {
    let (
        Some(mut action_state),
        Some(mut runtime),
        Some(motions),
        Some(settings),
        Some(player),
        Some(rig),
    ) = (action_state, runtime, motions, settings, player, rig)
    else {
        return;
    };
    if runtime.mode == HumanControlMode::Recovering {
        return;
    }
    let Ok((root_transform, root_velocity)) = root.single() else {
        return;
    };

    // Derive a yaw-only movement basis so pitch/roll during a stumble cannot collapse
    // the direction vectors or leave the previous frame's input state stale.
    let projected_forward = (root_transform.rotation * Vec3::NEG_Z)
        .with_y(0.0)
        .normalize_or_zero();
    let heading_yaw = if projected_forward.length_squared() > 0.25 {
        (-projected_forward.x).atan2(-projected_forward.z)
    } else if action_state.heading_yaw_radians.is_finite() {
        action_state.heading_yaw_radians
    } else {
        0.0
    };
    action_state.heading_yaw_radians = heading_yaw;
    let heading = Quat::from_rotation_y(heading_yaw);
    let forward = heading * Vec3::NEG_Z;
    let right = heading * Vec3::X;

    // The rig has no foot bones yet. Probe a configurable footprint at each lower-leg
    // bone tail instead of treating a pelvis ray hit as a valid standing support base.
    let filter = SpatialQueryFilter::from_excluded_entities(player.bodies.values().copied());
    let frame = settings.stats.frame;
    let chest_origin = root_transform.translation + Vec3::Y * (0.75 * frame);
    let wall_hit = Dir3::new(forward).ok().and_then(|direction| {
        spatial_query.cast_ray(
            chest_origin,
            direction,
            WALL_PROBE_DISTANCE_M * frame,
            true,
            &filter,
        )
    });
    let grounded = ["Leg_L", "Leg_R"].into_iter().any(|leg_name| {
        let Some(bone) = rig.bone(leg_name) else {
            return false;
        };
        body_transforms.iter().any(|(part, transform)| {
            part.bone_name == leg_name
                && probe_foot_support(
                    &spatial_query,
                    &filter,
                    transform,
                    bone,
                    &settings.balance,
                    frame,
                )
                .is_some()
        })
    });
    let descending = root_velocity.0.y < -DESCENDING_THRESHOLD_M_S;

    let bindings = &settings.controls.bindings;
    let key_w = keys.pressed(bindings.forward);
    let key_a = keys.pressed(bindings.left);
    let key_s = keys.pressed(bindings.backward);
    let key_d = keys.pressed(bindings.right);
    let crouching = keys.pressed(bindings.crouch);
    let shift = bindings.run_modifiers.iter().any(|key| keys.pressed(*key));
    let jump_pressed = keys.just_pressed(bindings.jump);
    let jump_held = keys.pressed(bindings.jump);
    let horizontal_input = key_w || key_a || key_s || key_d;
    let backwards = key_s && !key_w;
    let run_input = key_w || key_a || key_d;
    let wall_ahead = wall_hit.is_some();
    let was_climbing = action_state.action_name == settings.controls.climb;
    let jump_duration_seconds = motions
        .action(settings.controls.jump.as_str())
        .map_or(0.0, |action| action.duration_seconds);

    let (selected, apply_wall_grip) = if runtime.mode == HumanControlMode::Ragdoll {
        if crouching {
            if horizontal_input {
                (
                    Some((
                        settings.controls.crouch.as_str(),
                        backwards && settings.controls.crouch_backwards_reverse,
                    )),
                    false,
                )
            } else {
                (
                    Some((settings.controls.crouched_idle.as_str(), false)),
                    false,
                )
            }
        } else if shift && run_input && !key_s {
            (Some((settings.controls.run.as_str(), false)), false)
        } else if horizontal_input {
            (
                Some((
                    settings.controls.walk.as_str(),
                    backwards && settings.controls.walk_backwards_reverse,
                )),
                false,
            )
        } else {
            (Some((settings.controls.idle.as_str(), false)), false)
        }
    } else if crouching {
        if horizontal_input {
            (
                Some((
                    settings.controls.crouch.as_str(),
                    backwards && settings.controls.crouch_backwards_reverse,
                )),
                false,
            )
        } else {
            (
                Some((settings.controls.crouched_idle.as_str(), false)),
                false,
            )
        }
    } else if was_climbing && wall_ahead && (jump_held || horizontal_input) {
        (Some((settings.controls.climb.as_str(), backwards)), true)
    } else if jump_pressed && wall_ahead {
        (Some((settings.controls.climb.as_str(), false)), true)
    } else if should_enter_fall_action(
        &action_state.action_name,
        &settings.controls.jump,
        grounded,
        descending,
        was_climbing,
    ) {
        (Some((settings.controls.fall.as_str(), false)), false)
    } else if (jump_pressed && grounded)
        || should_continue_jump_action(
            &action_state.action_name,
            &settings.controls.jump,
            grounded,
            action_state.elapsed_seconds,
            jump_duration_seconds,
        )
    {
        (Some((settings.controls.jump.as_str(), false)), false)
    } else if shift && run_input && !key_s {
        (Some((settings.controls.run.as_str(), false)), false)
    } else if horizontal_input {
        (
            Some((
                settings.controls.walk.as_str(),
                backwards && settings.controls.walk_backwards_reverse,
            )),
            false,
        )
    } else {
        (Some((settings.controls.idle.as_str(), false)), false)
    };

    if let Some((action, reverse)) = selected {
        let available_action = if motions.action(action).is_some() {
            action
        } else {
            settings.controls.idle.as_str()
        };
        match runtime.mode {
            HumanControlMode::Tracking => {
                action_state.select(available_action, available_action == action && reverse);
            }
            HumanControlMode::AwaitingNewAction => {
                let is_cancelled_action =
                    runtime.interrupted_action.as_deref() == Some(available_action);
                if !is_cancelled_action {
                    action_state.select(available_action, available_action == action && reverse);
                    runtime.mode = HumanControlMode::Tracking;
                    runtime.interrupted_action = None;
                    runtime.interruption_reason = None;
                }
            }
            HumanControlMode::Recovering => {}
            HumanControlMode::Ragdoll => {
                if horizontal_input || crouching || jump_pressed {
                    action_state.restart(available_action, available_action == action && reverse);
                    runtime.mode = HumanControlMode::Tracking;
                    runtime.interrupted_action = None;
                    runtime.interruption_reason = None;
                }
            }
        }
    }
    action_state.wall_grip_active = apply_wall_grip && wall_ahead;
    action_state.wall_grip_normal = wall_hit.map_or(Vec3::ZERO, |hit| hit.normal);
    let forward_axis = (if key_w { 1.0 } else { 0.0 }) - (if key_s { 1.0 } else { 0.0 });
    let side_axis = (if key_d { 1.0 } else { 0.0 }) - (if key_a { 1.0 } else { 0.0 });
    action_state.movement_direction =
        (forward * forward_axis + right * side_axis).normalize_or_zero();
    action_state.grounded = grounded;
    action_state.run_requested = shift && run_input && !key_s && !crouching;
}

#[cfg(test)]
mod tests {
    use super::{should_continue_jump_action, should_enter_fall_action};

    #[test]
    fn unsupported_non_jump_actions_enter_fall_even_without_downward_velocity() {
        assert!(should_enter_fall_action(
            "idle", "jump", false, false, false
        ));
        assert!(should_enter_fall_action(
            "walk", "jump", false, false, false
        ));
        assert!(should_enter_fall_action("jump", "jump", false, true, false));
        assert!(!should_enter_fall_action(
            "jump", "jump", false, false, false
        ));
        assert!(!should_enter_fall_action(
            "idle", "jump", true, false, false
        ));
    }

    #[test]
    fn jump_action_is_not_interrupted_by_ground_contact_before_takeoff_or_landing() {
        assert!(should_continue_jump_action("jump", "jump", true, 0.1, 0.35));
        assert!(should_continue_jump_action(
            "jump", "jump", false, 0.5, 0.35
        ));
        assert!(!should_continue_jump_action(
            "jump", "jump", true, 0.35, 0.35
        ));
        assert!(!should_continue_jump_action(
            "walk", "jump", true, 0.1, 0.35
        ));
    }
}
