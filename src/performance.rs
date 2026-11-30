use std::collections::VecDeque;

use bevy::{log::info, prelude::*, time::Real};

const REPORT_INTERVAL_SECONDS: f64 = 5.0;
const MAX_SAMPLES: usize = 8_192;

/// Opt-in frame-time telemetry for reproducible local rendering benchmarks.
pub struct PerformanceDiagnosticsPlugin;

impl Plugin for PerformanceDiagnosticsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, report_frame_time_window);
    }
}

#[derive(Default)]
struct FrameTimeWindow {
    samples_ms: VecDeque<f64>,
    elapsed_seconds: f64,
}

fn report_frame_time_window(time: Res<Time<Real>>, mut window: Local<FrameTimeWindow>) {
    let delta_seconds = time.delta_secs_f64();
    if !delta_seconds.is_finite() || delta_seconds <= 0.0 {
        return;
    }

    if window.samples_ms.len() == MAX_SAMPLES {
        window.samples_ms.pop_front();
    }
    window.samples_ms.push_back(delta_seconds * 1_000.0);
    window.elapsed_seconds += delta_seconds;

    if window.elapsed_seconds < REPORT_INTERVAL_SECONDS || window.samples_ms.is_empty() {
        return;
    }

    let mut sorted = window.samples_ms.iter().copied().collect::<Vec<_>>();
    sorted.sort_by(f64::total_cmp);

    let sample_count = sorted.len();
    let average_ms = sorted.iter().sum::<f64>() / sample_count as f64;
    let p99_index = ((sample_count as f64 * 0.99).ceil() as usize)
        .saturating_sub(1)
        .min(sample_count - 1);
    let p99_ms = sorted[p99_index];
    let worst_ms = sorted[sample_count - 1];
    let average_fps = 1_000.0 / average_ms;
    let one_percent_low_fps = 1_000.0 / p99_ms;

    info!(
        target: "performance",
        "FRAME_TIME window={:.1}s samples={} avg={:.2}ms avg_fps={:.1} p99={:.2}ms one_percent_low_fps={:.1} worst={:.2}ms",
        window.elapsed_seconds,
        sample_count,
        average_ms,
        average_fps,
        p99_ms,
        one_percent_low_fps,
        worst_ms
    );

    window.samples_ms.clear();
    window.elapsed_seconds = 0.0;
}

#[cfg(test)]
mod tests {
    #[test]
    fn p99_index_selects_the_worst_one_percent_tail() {
        let mut samples = (1..=100).map(f64::from).collect::<Vec<_>>();
        samples.sort_by(f64::total_cmp);
        let index = ((samples.len() as f64 * 0.99).ceil() as usize)
            .saturating_sub(1)
            .min(samples.len() - 1);
        assert_eq!(samples[index], 99.0);
    }
}
