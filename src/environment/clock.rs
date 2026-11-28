use bevy::prelude::*;

/// One complete sunrise-to-sunrise cycle in real-world seconds (2 hours).
pub const DAY_CYCLE_SECONDS: f64 = 2.0 * 60.0 * 60.0;

#[derive(Resource, Clone, Copy, Debug)]
pub struct EnvironmentClock {
    elapsed_seconds: f64,
}

impl Default for EnvironmentClock {
    fn default() -> Self {
        Self {
            elapsed_seconds: 0.0,
        }
    }
}

impl EnvironmentClock {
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
        (self.elapsed_seconds / DAY_CYCLE_SECONDS).rem_euclid(1.0)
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

pub(super) fn advance_clock(time: Res<Time>, mut clock: ResMut<EnvironmentClock>) {
    clock.advance(f64::from(time.delta_secs()));
}
