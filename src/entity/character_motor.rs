//! Data-driven locomotion math shared by the human character controller.
//!
//! Gait clips remain authoritative for cadence and calibrated travel distance. The
//! motor consumes that calibration as a target speed, then owns actual displacement.

use bevy::prelude::{Vec2, Vec3};

/// Derives world speed from the clip's calibrated root-motion cycle without applying
/// its per-frame root displacement to the character transform.
pub(super) fn gait_speed_m_s(
    cycle_delta: Vec3,
    clip_duration_s: f32,
    fallback_speed_m_s: f32,
    maximum_speed_m_s: f32,
) -> f32 {
    let horizontal_cycle_distance = Vec2::new(cycle_delta.x, cycle_delta.z).length();
    let measured_speed = horizontal_cycle_distance / clip_duration_s;
    if measured_speed.is_finite() && measured_speed > 0.05 {
        measured_speed.min(maximum_speed_m_s)
    } else {
        fallback_speed_m_s.min(maximum_speed_m_s)
    }
}

/// Converts an over-limit upward-facing slope into a vertical blocking plane.
/// This keeps the character from climbing surfaces steeper than its configured walk angle.
pub(super) fn constrain_walkable_slope(normal: Vec3, minimum_up_dot: f32) -> Vec3 {
    let normal = normal.normalize_or_zero();
    let up_dot = normal.dot(Vec3::Y);
    if up_dot > 0.0 && up_dot < minimum_up_dot {
        Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero()
    } else {
        normal
    }
}

/// A step may only be attempted from stable ground when planar motion meets a wall.
/// The vertical threshold deliberately excludes jump takeoff and meaningful falling.
pub(super) fn should_attempt_step_up(
    was_grounded: bool,
    vertical_speed_m_s: f32,
    planar_velocity: Vec3,
    blocked_by_wall: bool,
) -> bool {
    was_grounded
        && vertical_speed_m_s.is_finite()
        && vertical_speed_m_s.abs() <= 0.25
        && planar_velocity.is_finite()
        && Vec2::new(planar_velocity.x, planar_velocity.z).length_squared() > 0.01
        && blocked_by_wall
}

/// Returns a finite, bounded downward correction beyond the probe's nominal contact distance.
pub(super) fn ground_snap_correction_m(
    hit_distance_m: f32,
    nominal_contact_distance_m: f32,
    maximum_snap_distance_m: f32,
) -> f32 {
    if !hit_distance_m.is_finite()
        || !nominal_contact_distance_m.is_finite()
        || !maximum_snap_distance_m.is_finite()
        || maximum_snap_distance_m <= 0.0
    {
        return 0.0;
    }

    (hit_distance_m - nominal_contact_distance_m).clamp(0.0, maximum_snap_distance_m)
}

/// A landing candidate must be a finite upward-facing surface within the walkable angle.
pub(super) fn is_walkable_landing_surface(normal: Vec3, minimum_up_dot: f32) -> bool {
    let normal = normal.normalize_or_zero();
    normal.is_finite()
        && normal.length_squared() > 0.99
        && normal.dot(Vec3::Y) >= minimum_up_dot
}

/// Moves horizontal velocity toward the requested planar velocity at a bounded rate.
/// Vertical velocity is deliberately preserved for Avian's gravity and jump handling.
pub(super) fn approach_horizontal_velocity(
    current_velocity: Vec3,
    target_velocity: Vec3,
    acceleration_m_s2: f32,
    deceleration_m_s2: f32,
    delta_s: f32,
) -> Vec3 {
    if !delta_s.is_finite() || delta_s <= 0.0 {
        return current_velocity;
    }

    let current = Vec2::new(current_velocity.x, current_velocity.z);
    let target = Vec2::new(target_velocity.x, target_velocity.z);
    let reducing_speed = target.length_squared() < current.length_squared()
        || target.dot(current) < 0.0;
    let rate = if reducing_speed {
        deceleration_m_s2
    } else {
        acceleration_m_s2
    }
    .max(0.0);
    let delta = target - current;
    let max_change = rate * delta_s;
    let next = if delta.length() <= max_change {
        target
    } else {
        current + delta.normalize_or_zero() * max_change
    };

    Vec3::new(next.x, current_velocity.y, next.y)
}

#[cfg(test)]
mod tests {
    use super::{
        approach_horizontal_velocity, gait_speed_m_s, ground_snap_correction_m,
        is_walkable_landing_surface, should_attempt_step_up,
    };
    use bevy::prelude::Vec3;

    #[test]
    fn gait_speed_uses_clip_cycle_distance_and_clamps_to_controller_limit() {
        assert!((gait_speed_m_s(Vec3::new(0.0, 0.0, -2.0), 1.0, 1.5, 4.5) - 2.0).abs() < 0.0001);
        assert!((gait_speed_m_s(Vec3::new(0.0, 0.0, -8.0), 1.0, 1.5, 4.5) - 4.5).abs() < 0.0001);
        assert!((gait_speed_m_s(Vec3::new(0.0, 20.0, -2.0), 1.0, 1.5, 4.5) - 2.0).abs() < 0.0001);
    }

    #[test]
    fn stationary_or_invalid_gait_uses_the_configured_fallback() {
        assert_eq!(gait_speed_m_s(Vec3::ZERO, 1.0, 1.6, 4.5), 1.6);
        assert_eq!(gait_speed_m_s(Vec3::Z, 0.0, 1.6, 4.5), 1.6);
    }

    #[test]
    fn steep_upward_slopes_become_walls_but_walkable_slopes_are_preserved() {
        let walkable = Vec3::new(0.0, 0.9, 0.4358899).normalize();
        let steep = Vec3::new(0.0, 0.5, 0.8660254).normalize();
        let walkable_result = super::constrain_walkable_slope(walkable, 48_f32.to_radians().cos());
        let steep_result = super::constrain_walkable_slope(steep, 48_f32.to_radians().cos());

        assert!((walkable_result.dot(walkable) - 1.0).abs() < 0.0001);
        assert!(steep_result.y.abs() < 0.0001);
        assert!((steep_result.length() - 1.0).abs() < 0.0001);
    }

    #[test]
    fn step_up_requires_grounded_planar_motion_and_a_wall_contact() {
        assert!(should_attempt_step_up(true, 0.0, Vec3::X, true));
        assert!(!should_attempt_step_up(false, 0.0, Vec3::X, true));
        assert!(!should_attempt_step_up(true, 1.0, Vec3::X, true));
        assert!(!should_attempt_step_up(true, -1.0, Vec3::X, true));
        assert!(!should_attempt_step_up(true, 0.0, Vec3::ZERO, true));
        assert!(!should_attempt_step_up(true, 0.0, Vec3::X, false));
    }

    #[test]
    fn ground_snap_uses_only_the_extra_gap_and_clamps_to_its_limit() {
        assert_eq!(ground_snap_correction_m(0.04, 0.04, 0.12), 0.0);
        assert!((ground_snap_correction_m(0.10, 0.04, 0.12) - 0.06).abs() < 0.0001);
        assert!((ground_snap_correction_m(0.30, 0.04, 0.12) - 0.12).abs() < 0.0001);
        assert_eq!(ground_snap_correction_m(f32::NAN, 0.04, 0.12), 0.0);
    }

    #[test]
    fn step_landing_requires_a_walkable_upward_surface() {
        let minimum_up_dot = 48_f32.to_radians().cos();
        assert!(is_walkable_landing_surface(Vec3::Y, minimum_up_dot));
        assert!(!is_walkable_landing_surface(Vec3::new(0.0, 0.5, 0.866), minimum_up_dot));
        assert!(!is_walkable_landing_surface(Vec3::ZERO, minimum_up_dot));
    }

    #[test]
    fn horizontal_velocity_accelerates_and_decelerates_without_touching_vertical_speed() {
        let accelerated = approach_horizontal_velocity(
            Vec3::new(0.0, -3.0, 0.0),
            Vec3::new(4.0, 50.0, 0.0),
            10.0,
            20.0,
            0.1,
        );
        assert!((accelerated.x - 1.0).abs() < 0.0001);
        assert_eq!(accelerated.y, -3.0);

        let decelerated = approach_horizontal_velocity(
            Vec3::new(4.0, -3.0, 0.0),
            Vec3::ZERO,
            10.0,
            20.0,
            0.1,
        );
        assert!((decelerated.x - 2.0).abs() < 0.0001);
        assert_eq!(decelerated.y, -3.0);
    }

    #[test]
    fn reversing_direction_uses_deceleration_before_accelerating_the_other_way() {
        let next = approach_horizontal_velocity(
            Vec3::X * 4.0,
            Vec3::NEG_X * 4.0,
            10.0,
            20.0,
            0.1,
        );
        assert!((next.x - 2.0).abs() < 0.0001);
    }
}
