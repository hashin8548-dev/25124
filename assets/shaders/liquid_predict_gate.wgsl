// Bounded first slice of the original sim.predict.comp entry point.
//
// This stage intentionally implements only the entry/count/inactive-marker and
// drop-kind gates. It has no voxel, Body, SWE, fine-grid, wake-sphere, or
// compaction access. Keep the exact source Sim byte layout and sparse bindings.
struct Sim {
    counts: vec4<u32>,
    dims: vec4<i32>,
    origin: vec4<i32>,
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
    d: vec4<f32>,
    e: vec4<i32>,
    f: vec4<i32>,
    g: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sim: Sim;
@group(0) @binding(1) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> velocities: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> predicted_positions: array<vec4<f32>>;

const SIM_CONTROL_DROP_WATER: i32 = 1;
const SIM_CONTROL_DROP_LAVA: i32 = 2;
const LAVA_MARK_THRESHOLD: f32 = 1.5;

fn is_lava(mark: f32) -> bool {
    return mark >= LAVA_MARK_THRESHOLD;
}

@compute @workgroup_size(128, 1, 1)
fn sim_predict_control_gate(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    if (index >= sim.counts.x) {
        return;
    }

    let position = positions[index];
    if (position.w < 0.5) {
        predicted_positions[index] = position;
        return;
    }

    let material_mark = velocities[index].w;
    let lava = is_lava(material_mark);
    let controls = sim.e.w;
    let drop_lava = lava && ((controls & SIM_CONTROL_DROP_LAVA) != 0);
    let drop_water = !lava && ((controls & SIM_CONTROL_DROP_WATER) != 0);
    if (drop_lava || drop_water) {
        positions[index].w = 0.0;
        predicted_positions[index] = vec4<f32>(position.xyz, 0.0);
        return;
    }
}
