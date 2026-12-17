use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use avian3d::{
    collision::CollisionDiagnostics,
    diagnostics::PhysicsDiagnosticsSystems,
    dynamics::solver::SolverDiagnostics,
    prelude::{PhysicsSchedule, PhysicsStepSystems},
};
use bevy::{ecs::system::SystemParam, log::info, prelude::*, time::Real};

const REPORT_INTERVAL_SECONDS: f64 = 5.0;
const MAX_SAMPLES: usize = 8_192;

/// Presence of this resource enables detailed per-system timings.
#[derive(Resource)]
pub(crate) struct SystemTimingDiagnostics;

/// Per-system timing accumulator, kept as Bevy Local state so instrumentation is
/// allocation-free after the system's first run.
/// One optional ECS parameter keeps diagnostic instrumentation within Bevy's
/// system-parameter tuple limit, including large streaming systems.
#[derive(SystemParam)]
pub(crate) struct SystemTimer<'w, 's> {
    enabled: Option<Res<'w, SystemTimingDiagnostics>>,
    window: Local<'s, SystemTimeWindow>,
}

impl SystemTimer<'_, '_> {
    pub(crate) fn start(&mut self, name: &'static str) -> Option<SystemTimeGuard<'_>> {
        self.enabled
            .as_ref()
            .map(|_| time_system(&mut self.window, name))
    }
}

#[derive(Default)]
pub(crate) struct SystemTimeWindow {
    window_started: Option<std::time::Instant>,
    calls: u64,
    total: std::time::Duration,
    maximum: std::time::Duration,
}

/// RAII guard ensures timings include all early-return paths.
pub(crate) struct SystemTimeGuard<'a> {
    window: &'a mut SystemTimeWindow,
    started: std::time::Instant,
    name: &'static str,
}

pub(crate) fn time_system<'a>(
    window: &'a mut SystemTimeWindow,
    name: &'static str,
) -> SystemTimeGuard<'a> {
    let now = std::time::Instant::now();
    window.window_started.get_or_insert(now);
    SystemTimeGuard {
        window,
        started: now,
        name,
    }
}

impl Drop for SystemTimeGuard<'_> {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        self.window.calls += 1;
        self.window.total += elapsed;
        self.window.maximum = self.window.maximum.max(elapsed);

        let Some(window_started) = self.window.window_started else {
            return;
        };
        let wall = window_started.elapsed();
        if wall < std::time::Duration::from_secs(5) {
            return;
        }

        let calls = self.window.calls;
        let total_ms = self.window.total.as_secs_f64() * 1_000.0;
        let average_ms = if calls == 0 {
            0.0
        } else {
            total_ms / calls as f64
        };
        let maximum_ms = self.window.maximum.as_secs_f64() * 1_000.0;
        info!(
            target: "performance",
            "SYSTEM_TIME system={} calls={} total_ms={:.2} avg_ms={:.3} max_ms={:.2} wall_s={:.2}",
            self.name,
            calls,
            total_ms,
            average_ms,
            maximum_ms,
            wall.as_secs_f64()
        );
        self.window.window_started = Some(std::time::Instant::now());
        self.window.calls = 0;
        self.window.total = std::time::Duration::ZERO;
        self.window.maximum = std::time::Duration::ZERO;
    }
}

/// Opt-in frame-time telemetry for reproducible local rendering benchmarks.
pub struct PerformanceDiagnosticsPlugin;

impl Plugin for PerformanceDiagnosticsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(SystemTimingDiagnostics)
            .init_resource::<PhysicsScheduleWindow>()
            .add_systems(
                PhysicsSchedule,
                begin_physics_step
                    .after(PhysicsDiagnosticsSystems::Reset)
                    .before(PhysicsStepSystems::First),
            )
            .add_systems(
                PhysicsSchedule,
                finish_physics_step.after(PhysicsStepSystems::Last),
            )
            .add_systems(
                Update,
                (report_frame_time_window, report_physics_schedule_window),
            );
    }
}

#[derive(Resource, Default)]
struct PhysicsScheduleWindow {
    step_started: Option<Instant>,
    window_started: Option<Instant>,
    steps: u64,
    total_step: Duration,
    maximum_step: Duration,
    broad_phase: Duration,
    narrow_phase: Duration,
    prepare_constraints: Duration,
    update_velocity_increments: Duration,
    integrate_velocities: Duration,
    warm_start: Duration,
    solve_constraints: Duration,
    integrate_positions: Duration,
    relax_velocities: Duration,
    apply_restitution: Duration,
    finalize: Duration,
    store_impulses: Duration,
    swept_ccd: Duration,
    contact_constraints: u64,
    contacts: u64,
    recycled_contacts: u64,
}

fn begin_physics_step(mut window: ResMut<PhysicsScheduleWindow>) {
    window.step_started = Some(Instant::now());
}

fn finish_physics_step(
    mut window: ResMut<PhysicsScheduleWindow>,
    solver: Option<Res<SolverDiagnostics>>,
    collision: Option<Res<CollisionDiagnostics>>,
) {
    let Some(started) = window.step_started.take() else {
        return;
    };
    let elapsed = started.elapsed();
    window.window_started.get_or_insert_with(Instant::now);
    window.steps += 1;
    window.total_step += elapsed;
    window.maximum_step = window.maximum_step.max(elapsed);

    if let Some(solver) = solver {
        window.prepare_constraints += solver.prepare_constraints;
        window.update_velocity_increments += solver.update_velocity_increments;
        window.integrate_velocities += solver.integrate_velocities;
        window.warm_start += solver.warm_start;
        window.solve_constraints += solver.solve_constraints;
        window.integrate_positions += solver.integrate_positions;
        window.relax_velocities += solver.relax_velocities;
        window.apply_restitution += solver.apply_restitution;
        window.finalize += solver.finalize;
        window.store_impulses += solver.store_impulses;
        window.swept_ccd += solver.swept_ccd;
        window.contact_constraints += u64::from(solver.contact_constraint_count);
    }

    if let Some(collision) = collision {
        window.broad_phase += collision.broad_phase;
        window.narrow_phase += collision.narrow_phase;
        window.contacts += u64::from(collision.contact_count);
        window.recycled_contacts += u64::from(collision.recycled_count);
    }
}

fn report_physics_schedule_window(mut window: ResMut<PhysicsScheduleWindow>) {
    let Some(started) = window.window_started else {
        return;
    };
    let wall = started.elapsed();
    if wall < Duration::from_secs(5) || window.steps == 0 {
        return;
    }

    let steps = window.steps as f64;
    let average_ms = |duration: Duration| duration.as_secs_f64() * 1_000.0 / steps;
    info!(
        target: "performance",
        "AVIAN_STEP_TIME wall_s={:.2} steps={} avg_step_ms={:.3} max_step_ms={:.3} broad_ms={:.3} narrow_ms={:.3} prepare_ms={:.3} velocity_ms={:.3} warm_start_ms={:.3} solve_ms={:.3} position_ms={:.3} relax_ms={:.3} restitution_ms={:.3} finalize_ms={:.3} store_ms={:.3} ccd_ms={:.3} avg_contact_constraints={:.1} avg_contacts={:.1} avg_recycled={:.1}",
        wall.as_secs_f64(),
        window.steps,
        average_ms(window.total_step),
        window.maximum_step.as_secs_f64() * 1_000.0,
        average_ms(window.broad_phase),
        average_ms(window.narrow_phase),
        average_ms(window.prepare_constraints),
        average_ms(window.update_velocity_increments) + average_ms(window.integrate_velocities),
        average_ms(window.warm_start),
        average_ms(window.solve_constraints),
        average_ms(window.integrate_positions),
        average_ms(window.relax_velocities),
        average_ms(window.apply_restitution),
        average_ms(window.finalize),
        average_ms(window.store_impulses),
        average_ms(window.swept_ccd),
        window.contact_constraints as f64 / steps,
        window.contacts as f64 / steps,
        window.recycled_contacts as f64 / steps,
    );
    *window = PhysicsScheduleWindow::default();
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
    let p95_index = ((sample_count as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(sample_count - 1);
    let p95_ms = sorted[p95_index];
    let p99_index = ((sample_count as f64 * 0.99).ceil() as usize)
        .saturating_sub(1)
        .min(sample_count - 1);
    let p99_ms = sorted[p99_index];
    let worst_ms = sorted[sample_count - 1];
    let average_fps = 1_000.0 / average_ms;
    let one_percent_low_fps = 1_000.0 / p99_ms;

    info!(
        target: "performance",
        "FRAME_TIME window={:.1}s samples={} avg={:.2}ms avg_fps={:.1} p95={:.2}ms p99={:.2}ms one_percent_low_fps={:.1} worst={:.2}ms",
        window.elapsed_seconds,
        sample_count,
        average_ms,
        average_fps,
        p95_ms,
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
