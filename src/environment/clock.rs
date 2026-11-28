use bevy::prelude::*;

use crate::config::RuntimeConfig;

/// One complete sunrise-to-sunrise cycle in real-world seconds (2 hours).
pub const DAY_CYCLE_SECONDS: f64 = 2.0 * 60.0 * 60.0;

#[derive(Resource, Clone, Copy, Debug)]
pub struct EnvironmentClock {
    elapsed_seconds: f64,
    day_cycle_seconds: f64,
}

impl Default for EnvironmentClock {
    fn default() -> Self {
        Self {
            elapsed_seconds: 0.0,
            day_cycle_seconds: DAY_CYCLE_SECONDS,
        }
    }
}

impl EnvironmentClock {
    /// Set the complete sunrise-to-sunrise cycle duration.
    /// Invalid values are ignored; validated configuration supplies the supported range.
    pub fn set_day_cycle_seconds(&mut self, seconds: f64) {
        if seconds.is_finite() && (60.0..=86_400.0).contains(&seconds) {
            self.day_cycle_seconds = seconds;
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
        (self.elapsed_seconds / self.day_cycle_seconds).rem_euclid(1.0)
    }

    /// In-game local time in decimal hours, where phase zero is sunrise.
    pub fn local_hour(&self) -> f64 {
        self.phase() * 24.0
    }

    /// Monotonic elapsed simulation time, not wrapped at day boundaries.
    pub fn elapsed_seconds(&self) -> f64 {
        self.elapsed_seconds
    }
}

pub(super) fn configure_clock(
    config: Res<RuntimeConfig>,
    mut clock: ResMut<EnvironmentClock>,
) {
    clock.set_day_cycle_seconds(config.engine.environment.day_cycle_seconds);
}

pub(super) fn advance_clock(time: Res<Time<Real>>, mut clock: ResMut<EnvironmentClock>) {
    clock.advance(time.delta_secs_f64());
}

#[cfg(test)]
mod tests {
    use super::{EnvironmentClock, DAY_CYCLE_SECONDS};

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
    fn invalid_cycle_duration_does_not_replace_the_current_duration() {
        let mut clock = EnvironmentClock::default();
        clock.set_day_cycle_seconds(f64::NAN);
        clock.advance(DAY_CYCLE_SECONDS * 0.5);

        assert!((clock.phase() - 0.5).abs() < f64::EPSILON);
    }
}
