// Independently testable source sim.predict helper slice.
// This is not the complete sim.predict entry point and is not production-wired.
// Source: sim.predict.comp lava mark codec / cooling helpers (source lines 836-947).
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

struct BodyProxy {
    lo: vec4<f32>,
    hi: vec4<f32>,
    velocity: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sim: Sim;
@group(0) @binding(1) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> velocities: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> predicted: array<vec4<f32>>;
@group(0) @binding(8) var<storage, read> voxel_words: array<u32>;
@group(0) @binding(12) var<storage, read> body_proxies: array<BodyProxy>;

const LAVA_SET: f32 = 0.2;
const LAVA_ASLEEP: u32 = 7u;

fn sheet_water(mark: f32) -> bool {
    return mark < 0.0;
}

fn marked(value: f32, was: f32) -> f32 {
    if was < 0.0 {
        return -max(value, 0.002);
    }
    return value;
}

fn is_lava(mark: f32) -> bool {
    return mark >= 1.5;
}

fn lava_bits(mark: f32) -> u32 {
    return u32(max(floor((mark - 2.0) * 0.5), 0.0));
}

fn lava_plate(mark: f32) -> f32 {
    return f32(lava_bits(mark) & 31u);
}

fn lava_rest(mark: f32) -> u32 {
    return (lava_bits(mark) >> 5u) & 7u;
}

fn lava_layer(mark: f32) -> u32 {
    return (lava_bits(mark) >> 8u) & 3u;
}

fn lava_bare(mark: f32) -> f32 {
    return select(0.0, 1.0, lava_layer(mark) == 3u);
}

fn lava_heat(mark: f32) -> f32 {
    let bits = lava_bits(mark);
    return (mark - 2.0) - (f32(bits) * 2.0);
}

fn lava_mark(plate: f32, rest: u32, layer: u32, heat: f32) -> f32 {
    let bits = u32(plate) | (min(rest, LAVA_ASLEEP) << 5u) | (min(layer, 3u) << 8u);
    return (2.0 + (f32(bits) * 2.0)) + clamp(heat, 0.0, 1.0);
}

fn lava_asleep(mark: f32) -> bool {
    return is_lava(mark) && lava_rest(mark) == LAVA_ASLEEP;
}

fn lava_woken(mark: f32) -> f32 {
    return lava_mark(lava_plate(mark), 0u, lava_layer(mark), lava_heat(mark));
}

fn lava_cooled(heat: f32, odd: f32, bare: f32, stirred: f32) -> f32 {
    let crust = mix(0.26, 1.0, odd);
    let cools = (bare * (1.0 - stirred))
        * (0.3 + (0.5 * fract(odd * 7.31)))
        * max(heat - crust, 0.0);
    let warms = (((1.0 - smoothstep(0.0, 0.5, bare)) * 0.5) + (stirred * 2.5))
        * (1.0 - heat);
    return max(heat + ((warms - cools) * sim.a.x), 0.22);
}

// Source sim.predict voxel lookup and `in_block` semantics. The source sets
// its per-invocation `shaped` flag before the lava wake/material branches.
fn source_predict_voxel_index(position: vec3<f32>) -> i32 {
    let cell = vec3<i32>(floor(position)) - sim.origin.xyz;
    if any(cell < vec3<i32>(0)) || any(cell >= sim.dims.xyz) {
        return -1;
    }
    return ((cell.y * sim.dims.z + cell.z) * sim.dims.x) + cell.x;
}

fn source_predict_voxel(position: vec3<f32>) -> u32 {
    let index = source_predict_voxel_index(position);
    if index < 0 {
        return 0u;
    }
    return voxel_words[u32(index)];
}

fn source_predict_solid_top(voxel: u32) -> f32 {
    let kind = voxel & 255u;
    if kind == 1u {
        let height = (voxel >> 8u) & 255u;
        if height == 0u {
            return 1.0;
        }
        return f32(height) / 255.0;
    }
    if kind == 2u {
        return 0.89;
    }
    if kind == 3u {
        let height = (voxel >> 8u) & 255u;
        if height == 0u {
            return 0.89;
        }
        return f32(height) / 255.0;
    }
    return 0.0;
}

fn source_predict_shape_fills(voxel: u32, position: vec3<f32>) -> bool {
    let column_xy = min(vec2<u32>(fract(position.xz) * 16.0), vec2<u32>(15u));
    let column = column_xy.y * 16u + column_xy.x;
    let shape_id = voxel >> 18u;
    let voxel_count = u32(sim.dims.x * sim.dims.y * sim.dims.z);
    let word_index = voxel_count + ((shape_id - 1u) * 128u) + (column >> 1u);
    let packed = (voxel_words[word_index] >> ((column & 1u) * 16u)) & 65535u;
    let lower = f32(packed & 255u);
    let upper = f32(packed >> 8u);
    let local_y = fract(position.y) * 32.0;
    return local_y >= lower && local_y < upper;
}

// Deliberately not equivalent to is_solid(): the original function treats a
// shaped voxel by its packed interval, otherwise only kind 1 can wake lava.
fn source_predict_in_block(position: vec3<f32>) -> bool {
    let voxel = source_predict_voxel(position);
    if (voxel >> 18u) != 0u {
        return source_predict_shape_fills(voxel, position);
    }
    return (voxel & 255u) == 1u
        && fract(position.y) < source_predict_solid_top(voxel);
}

fn source_predict_lava_sunk(voxel: u32, position: vec3<f32>) -> bool {
    if (voxel & 255u) != 6u {
        return false;
    }
    let height = (voxel >> 8u) & 255u;
    if height == 0u {
        return true;
    }
    return fract(position.y) < (f32(height) / 255.0);
}

// With Sim.e.z == 0 and Sim.f.z == 0, source water_at has no SWE/fine
// contribution and reduces exactly to this under-voxel kind-2/kind-3 query.
fn source_predict_water_at_voxel(position: vec3<f32>) -> bool {
    let under = source_predict_voxel(
        position - vec3<f32>(0.0, sim.b.x + 0.04, 0.0),
    ) & 255u;
    return under == 2u || under == 3u;
}

fn source_predict_rand3(index: u32) -> vec3<f32> {
    var state = index * 747796405u + sim.counts.w * 2891336453u + 12345u;
    state = state ^ (state >> 16u);
    state = state * 2246822519u;
    state = state ^ (state >> 13u);
    state = state * 3266489917u;
    state = state ^ (state >> 16u);
    let second = state * 1664525u + 1013904223u;
    let third = second * 1664525u + 1013904223u;
    return vec3<f32>(
        f32(state >> 8u),
        f32(second >> 8u),
        f32(third >> 8u),
    ) / 16777216.0;
}

fn source_predict_lava_kept(heat: f32, index: u32) -> f32 {
    let jitter = (source_predict_rand3(index ^ 2654435769u).x - 0.5) * 0.00025;
    return heat + jitter;
}

// Called only after source predict's inactive, drop, region and sleeping-lava
// gates, with all explicit wake sources false.
fn source_predict_lava_heat_block_wake(position: vec3<f32>, mark: f32) -> bool {
    return lava_heat(mark) >= LAVA_SET && source_predict_in_block(position);
}

fn source_predict_lava_dormant_step(
    position: vec4<f32>,
    mark: f32,
    index: u32,
) -> vec2<f32> {
    let plate = lava_plate(mark);
    let bare = lava_bare(mark);
    let layer = lava_layer(mark);
    let voxel = source_predict_voxel(position.xyz);
    let kind = voxel & 255u;
    var heat = lava_heat(mark);
    var alive = 1.0;

    // Source sets local_9 to in_block only when heat is below LAVA_SET.
    // For hot lava that gate is false, so lava_sunk/kind-5 death still runs.
    let in_block_gate = heat < LAVA_SET && source_predict_in_block(position.xyz);
    if !in_block_gate {
        if source_predict_lava_sunk(voxel, position.xyz) || kind == 5u {
            alive = 0.0;
        }
    }

    if heat >= LAVA_SET {
        if source_predict_water_at_voxel(position.xyz) {
            heat = heat - (sim.a.x * 0.9);
            if !(bare > 0.5) && heat < 0.25 {
                heat = 0.19;
            }
        } else {
            let odd = fract((plate * 0.618034) + 0.37);
            heat = lava_cooled(heat, odd, bare, 0.0);
        }
    } else {
        heat = max(heat - (sim.a.x * 0.13), 0.0);
        if heat <= 0.0 && source_predict_rand3(index).y < (sim.a.x * 0.023) {
            alive = 0.0;
        }
    }

    let kept = source_predict_lava_kept(heat, index);
    return vec2<f32>(lava_mark(plate, LAVA_ASLEEP, layer, kept), alive);
}

// Test-only probe for the additional heat-threshold + in_block wake condition.
// Output: [sleeping, explicit wake source, in_block, final wake].
@compute @workgroup_size(128, 1, 1)
fn source_predict_lava_heat_block_wake_probe(
    @builtin(global_invocation_id) global_id: vec3<u32>,
) {
    let index = global_id.x;
    if index >= sim.counts.x {
        return;
    }
    let particle = positions[index];
    let mark = velocities[index].w;
    let in_region = source_predict_in_region(particle.xyz);
    let sleeping = in_region && particle.w >= 1.0 && lava_asleep(mark);
    let explicit_wake = sleeping && source_predict_lava_wake_decision(particle.xyz);
    let inside = source_predict_in_block(particle.xyz);
    let heat_wake = sleeping && !explicit_wake
        && source_predict_lava_heat_block_wake(particle.xyz, mark);
    predicted[index] = vec4<f32>(
        select(0.0, 1.0, sleeping),
        select(0.0, 1.0, explicit_wake),
        select(0.0, 1.0, inside),
        select(0.0, 1.0, explicit_wake || heat_wake),
    );
}

// Test-only dormant-lava branch. The fixture keeps both source grid owners
// disabled, so the source water_at path is reduced only by its voxel query.
@compute @workgroup_size(128, 1, 1)
fn source_predict_lava_dormant_probe(
    @builtin(global_invocation_id) global_id: vec3<u32>,
) {
    let index = global_id.x;
    if index >= sim.counts.x {
        return;
    }
    let particle = positions[index];
    let mark = velocities[index].w;
    if particle.w < 1.0
        || !source_predict_in_region(particle.xyz)
        || !lava_asleep(mark)
    {
        return;
    }

    let result = source_predict_lava_dormant_step(particle, mark, index);
    velocities[index] = vec4<f32>(0.0, 0.0, 0.0, result.x);
    if result.y < 0.5 {
        positions[index].w = 0.0;
        predicted[index] = vec4<f32>(particle.xyz, 0.0);
    } else {
        predicted[index] = particle;
    }
}

// Probe entry point for the source helper slice only.
// Lava output: round-tripped mark, awake mark, cooled heat, sleeping predicate.
// Water/sheet output: original mark, sign-preserving marker, sheet predicate, zero.
@compute @workgroup_size(128, 1, 1)
fn source_predict_lava_codec_probe(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    if index >= sim.counts.x {
        return;
    }

    let input = velocities[index];
    let mark = input.w;
    if is_lava(mark) {
        let plate = lava_plate(mark);
        let rest = lava_rest(mark);
        let layer = lava_layer(mark);
        let heat = lava_heat(mark);
        predicted[index] = vec4<f32>(
            lava_mark(plate, rest, layer, heat),
            lava_woken(mark),
            lava_cooled(heat, input.x, lava_bare(mark), input.y),
            select(0.0, 1.0, lava_asleep(mark)),
        );
    } else {
        predicted[index] = vec4<f32>(
            mark,
            marked(0.5, input.z),
            select(0.0, 1.0, sheet_water(mark)),
            0.0,
        );
    }
}
// Source sim.predict in-region check: voxel_index(floor(p) - Sim.origin.xyz).
fn source_predict_in_region(position: vec3<f32>) -> bool {
    let local_cell = vec3<i32>(floor(position)) - sim.origin.xyz;
    return all(local_cell >= vec3<i32>(0)) && all(local_cell < sim.dims.xyz);
}

// Source sleeping-lava wake precedence: one-shot wake-all, then strict local
// sphere, then strict body AABBs expanded by Sim.b.x. The source caller has
// already classified this particle as in-region, active, lava and asleep.
fn source_predict_lava_wake_decision(position: vec3<f32>) -> bool {
    var wake = (sim.e.w & 4) != 0;
    if !wake && sim.g.w > 0.0 {
        let offset = position - sim.g.xyz;
        wake = dot(offset, offset) < sim.g.w * sim.g.w;
    }
    if !wake {
        let body_count = u32(sim.origin.w);
        for (var body_index = 0u; body_index < body_count; body_index += 1u) {
            let body = body_proxies[body_index];
            let low = body.lo.xyz - vec3<f32>(sim.b.x);
            let high = body.hi.xyz + vec3<f32>(sim.b.x);
            if all(position > low) && all(position < high) {
                wake = true;
            }
        }
    }
    return wake;
}

// Test-only probe for the source sleeping-lava wake branch after the outer
// inactive/material/region classification. Output: [sleeping, wake, 0, 0].
@compute @workgroup_size(128, 1, 1)
fn source_predict_wake_probe(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    if index >= sim.counts.x {
        return;
    }
    let particle = positions[index];
    let mark = velocities[index].w;
    let in_region = source_predict_in_region(particle.xyz);
    let sleeping = in_region && particle.w >= 1.0 && lava_asleep(mark);
    let wake = sleeping && source_predict_lava_wake_decision(particle.xyz);
    predicted[index] = vec4<f32>(
        select(0.0, 1.0, sleeping),
        select(0.0, 1.0, wake),
        0.0,
        0.0,
    );
}
