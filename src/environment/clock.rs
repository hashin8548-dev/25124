use bevy::prelude::*;

use crate::config::RuntimeConfig;

/// One complete sunrise-to-sunrise cycle in real-world seconds (2 hours).
pub const DAY_CYCLE_SECONDS: f64 = 2.0 * 60.0 * 60.0;

#[derive(Resource, Clone, Copy, Debug)]
pub struct EnvironmentClock {
    elapsed_seconds: f64,
    day_cycle_seconds: f64,
    phase_offset: f64,
}

impl Default for EnvironmentClock {
    fn default() -> Self {
        Self {
            elapsed_seconds: 0.0,
            day_cycle_seconds: DAY_CYCLE_SECONDS,
            phase_offset: 0.0,
        }
    }
}

impl EnvironmentClock {
    /// Set the complete sunrise-to-sunrise cycle duration.
    /// Invalid values are ignored; validated configuration supplies the supported range.
    pub fn set_day_cycle_seconds(&mut self, seconds: f64) {
        if seconds.is_finite() && (60.0..=86_400.0).contains(&seconds) {
            let current_phase = self.phase();
            self.day_cycle_seconds = seconds;
            let unshifted_phase = (self.elapsed_seconds / seconds).rem_euclid(1.0);
            self.phase_offset = (current_phase - unshifted_phase).rem_euclid(1.0);
        }
    }

    /// Advance monotonic environment time. Invalid or negative deltas are ignored.
    pub fn advance(&mut self, real_delta_seconds: f64) {
        if real_delta_seconds.is_finite() && real_delta_seconds > 0.0 {
            let next = self.elapsed_seconds + real_delta_seconds;
            if next.is_finite() {
                self.elapsed_seconds = next;
            }
        }
    }

    /// Normalized sunrise-to-sunrise phase in [0, 1).
    pub fn phase(&self) -> f64 {
        (self.elapsed_seconds / self.day_cycle_seconds + self.phase_offset).rem_euclid(1.0)
    }

    /// Hours elapsed since sunrise. Solar noon is local hour 6.0.
    pub fn local_hour(&self) -> f64 {
        self.phase() * 24.0
    }

    /// Set the in-game clock without changing the current sunrise-to-sunrise duration.
    /// Only the solar phase offset changes; monotonic elapsed time remains untouched.
    pub fn set_local_time(&mut self, hour: u8, minute: u8) -> bool {
        if hour >= 24 || minute >= 60 {
            return false;
        }

        let minutes_since_midnight = (u16::from(hour) * 60 + u16::from(minute)) as f64;
        let target_phase = (minutes_since_midnight / 1440.0 - 0.25).rem_euclid(1.0);
        let unshifted_phase = (self.elapsed_seconds / self.day_cycle_seconds).rem_euclid(1.0);
        let phase_offset = (target_phase - unshifted_phase).rem_euclid(1.0);
        if !phase_offset.is_finite() {
            return false;
        }

        self.phase_offset = phase_offset;
        true
    }

    /// Monotonic elapsed simulation time, not wrapped at day boundaries.
    pub fn elapsed_seconds(&self) -> f64 {
        self.elapsed_seconds
    }
}

pub(super) fn configure_clock(config: Res<RuntimeConfig>, mut clock: ResMut<EnvironmentClock>) {
    clock.set_day_cycle_seconds(config.engine.environment.day_cycle_seconds);
}

pub(super) fn advance_clock(
    time: Res<Time<Real>>,
    mut clock: ResMut<EnvironmentClock>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let _performance_timer = performance_timer.start("environment.advance_clock");

    clock.advance(time.delta_secs_f64());
}

#[cfg(test)]
mod tests {
    use super::{DAY_CYCLE_SECONDS, EnvironmentClock};

    #[test]
    fn configured_duration_controls_cycle_phase() {
        let mut clock = EnvironmentClock::default();
        clock.set_day_cycle_seconds(3_600.0);
        clock.advance(900.0);

        assert!((clock.phase() - 0.25).abs() < f64::EPSILON);
        assert!((clock.local_hour() - 6.0).abs() < f64::EPSILON);
        assert!((clock.elapsed_seconds() - 900.0).abs() < f64::EPSILON);
    }

    #[test]
    fn setting_local_time_changes_solar_phase_without_rewinding_elapsed_time() {
        let mut clock = EnvironmentClock::default();
        clock.advance(DAY_CYCLE_SECONDS + 900.0);

        assert!(clock.set_local_time(12, 30));
        assert!((clock.local_hour() - 6.5).abs() < 1.0e-10);
        assert_eq!(clock.elapsed_seconds(), DAY_CYCLE_SECONDS + 900.0);
    }

    #[test]
    fn in_game_clock_aligns_civil_time_with_sunrise_noon_sunset_and_midnight() {
        let mut clock = EnvironmentClock::default();

        assert!((clock.local_hour() - 0.0).abs() < f64::EPSILON);
        assert!(clock.set_local_time(6, 0));
        assert!(clock.phase().abs() < 1.0e-12);
        assert!(clock.set_local_time(12, 0));
        assert!((clock.phase() - 0.25).abs() < 1.0e-12);
        assert!(clock.set_local_time(18, 0));
        assert!((clock.phase() - 0.5).abs() < 1.0e-12);
        assert!(clock.set_local_time(0, 0));
        assert!((clock.phase() - 0.75).abs() < 1.0e-12);
    }

    #[test]
    fn setting_invalid_local_time_is_rejected_without_mutation() {
        let mut clock = EnvironmentClock::default();
        clock.advance(1234.0);
        let before = clock.elapsed_seconds();

        assert!(!clock.set_local_time(24, 0));
        assert!(!clock.set_local_time(12, 60));
        assert_eq!(clock.elapsed_seconds(), before);
    }

    #[test]
    fn invalid_cycle_duration_does_not_replace_the_current_duration() {
        let mut clock = EnvironmentClock::default();
        clock.set_day_cycle_seconds(f64::NAN);
        clock.advance(DAY_CYCLE_SECONDS * 0.5);

        assert!((clock.phase() - 0.5).abs() < f64::EPSILON);
    }
}
