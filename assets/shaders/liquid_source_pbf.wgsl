// Source-order translation of original sim.clear.comp, sim.insert.comp and
// sim.gather.comp. These entry points retain the original 160-byte Sim block,
// sparse GLSL binding numbers, 128-thread workgroups and buffer ownership.
// They are not wired into the live Bevy solver until the remaining source PBF
// stages and host lifecycle can be dispatched as one complete transaction.

struct SourceBody {
    lo: vec4<f32>,
    hi: vec4<f32>,
    vel: vec4<f32>,
}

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

@group(0) @binding(0)
var<uniform> sim: Sim;

@group(0) @binding(8)
var<storage, read> voxel_words: array<u32>;

@group(0) @binding(12)
var<storage, read> source_bodies: array<SourceBody>;

var<private> source_shapes_enabled: bool;

// Original GLSL declares this as a read/write SSBO and uses atomicExchange,
// atomicAdd and atomicOr. Atomic storage preserves those semantics.
@group(0) @binding(6)
var<storage, read_write> cell_count: array<atomic<u32>>;

@group(0) @binding(3)
var<storage, read_write> predicted: array<vec4<f32>>;

@group(0) @binding(7)
var<storage, read_write> cell_items: array<u32>;

@group(0) @binding(2)
var<storage, read_write> velocity: array<vec4<f32>>;

@group(0) @binding(17)
var<storage, read_write> neighbors: array<u32>;

@group(0) @binding(18)
var<storage, read_write> neighbor_count: array<u32>;

@group(0) @binding(1)
var<storage, read_write> position: array<vec4<f32>>;

@group(0) @binding(4)
var<storage, read_write> predicted_two: array<vec4<f32>>;

@group(0) @binding(5)
var<storage, read_write> lambdas: array<f32>;

const MAX_NEIGHBORS: u32 = 48u;
const WORKGROUP_SIZE: u32 = 128u;

fn source_cell_of(position: vec3<f32>) -> vec3<i32> {
    return vec3<i32>(floor(position / vec3<f32>(sim.a.y)));
}

fn source_hash(cell: vec3<i32>) -> u32 {
    let unsigned_cell = vec3<u32>(cell);
    return ((unsigned_cell.x * 73856093u)
        ^ (unsigned_cell.y * 19349663u)
        ^ (unsigned_cell.z * 83492791u)) & sim.counts.y;
}

fn source_in_region(position: vec3<f32>) -> bool {
    let local_cell = vec3<i32>(floor(position)) - sim.origin.xyz;
    return all(local_cell >= vec3<i32>(0))
        && all(local_cell < sim.dims.xyz);
}

fn source_is_lava(material: f32) -> bool {
    return material >= 1.5;
}

fn source_lava_rest(material: f32) -> u32 {
    let bits = u32(max(floor((material - 2.0) * 0.5), 0.0));
    return (bits >> 5u) & 7u;
}

fn source_lava_asleep(material: f32) -> bool {
    return source_is_lava(material) && source_lava_rest(material) == 7u;
}

// Original sim.clear.comp:
// binding 0 Sim; binding 6 cell-count atomics.
// Host dispatch: 4096 workgroups (524288 invocations for the 524288 buckets).
@compute @workgroup_size(128, 1, 1)
fn sim_clear(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (global_id.x <= sim.counts.y) {
        atomicExchange(&cell_count[global_id.x], 0u);
    }
}

// Original sim.insert.comp:
// binding 0 Sim; binding 3 pred; binding 6 cell counts; binding 7 cell items.
// Host dispatch: ceil(particle_count / 128).
@compute @workgroup_size(128, 1, 1)
fn sim_insert(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle = global_id.x;
    if (particle >= sim.counts.x) {
        return;
    }

    let predicted_particle = predicted[particle];
    if (predicted_particle.w < 0.5) {
        return;
    }

    let hash = source_hash(source_cell_of(predicted_particle.xyz));
    let slot = atomicAdd(&cell_count[hash], 1u);
    if (slot < sim.counts.z) {
        cell_items[hash * sim.counts.z + slot] = particle;
    }
}

// Original sim.gather.comp:
// binding 0 Sim; binding 2 vel; binding 3 pred; binding 6 cell counts;
// binding 7 cell items; binding 17 neighbor indices; binding 18 neighbor count.
// Host dispatch: ceil(particle_count / 128). Cell traversal order is dz,dy,dx
// from -1 through +1; source bucket order is the atomic insertion order.
@compute @workgroup_size(128, 1, 1)
fn sim_gather(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle = global_id.x;
    if (particle >= sim.counts.x) {
        return;
    }

    let p = predicted[particle];
    if (p.w < 0.5 || !source_in_region(p.xyz)) {
        neighbor_count[particle] = 0u;
        return;
    }

    let controls = sim.e.w;
    let material = velocity[particle].w;
    if ((controls & 8) == 0 && source_lava_asleep(material)) {
        neighbor_count[particle] = 0u;
        return;
    }

    let center_cell = source_cell_of(p.xyz);
    let reach_squared = sim.a.y * sim.a.y * 1.1;
    let neighbor_base = particle * MAX_NEIGHBORS;
    var found = 0u;

    for (var dz = -1; dz <= 1; dz += 1) {
        for (var dy = -1; dy <= 1; dy += 1) {
            for (var dx = -1; dx <= 1; dx += 1) {
                let bucket = source_hash(center_cell + vec3<i32>(dx, dy, dz));
                let bucket_count = min(atomicLoad(&cell_count[bucket]), sim.counts.z);
                for (var slot = 0u; slot < bucket_count; slot += 1u) {
                    let other = cell_items[bucket * sim.counts.z + slot];
                    if (other == particle || found >= MAX_NEIGHBORS) {
                        continue;
                    }

                    let delta = p.xyz - predicted[other].xyz;
                    if (dot(delta, delta) < reach_squared) {
                        neighbors[neighbor_base + found] = other;
                        found += 1u;
                    }
                }
            }
        }
    }

    neighbor_count[particle] = found;
}

fn source_w_poly6(distance_squared: f32) -> f32 {
    let h = sim.a.y;
    let h_squared = h * h;
    if (distance_squared >= h_squared) {
        return 0.0;
    }
    let distance = h_squared - distance_squared;
    return sim.c.x * distance * distance * distance;
}

fn source_grad_spiky(displacement: vec3<f32>, distance: f32) -> vec3<f32> {
    let h = sim.a.y;
    if (distance >= h || distance < 1.0e-6) {
        return vec3<f32>(0.0);
    }
    let difference = h - distance;
    return sim.c.y * difference * difference * (displacement / distance);
}

// Original sim.lambda.comp, sparse ABI [0,1,2,3,5,17,18].
@compute @workgroup_size(128, 1, 1)
fn sim_lambda(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle = global_id.x;
    if (particle >= sim.counts.x) {
        return;
    }

    let predicted_particle = predicted[particle];
    if (predicted_particle.w < 0.5) {
        lambdas[particle] = 0.0;
        return;
    }

    let material = velocity[particle].w;
    if (source_lava_asleep(material)) {
        lambdas[particle] = 0.0;
        predicted[particle].w = position[particle].w;
        return;
    }

    let h = sim.a.y;
    let h_squared = h * h;
    var density = source_w_poly6(0.0);
    var gradient_sum = vec3<f32>(0.0);
    var gradient_squared_sum = 0.0;
    let neighbor_base = particle * MAX_NEIGHBORS;
    let count = neighbor_count[particle];

    for (var slot = 0u; slot < count; slot += 1u) {
        let other = neighbors[neighbor_base + slot];
        let other_position = predicted[other].xyz;
        let displacement = predicted_particle.xyz - other_position;
        let distance_squared = dot(displacement, displacement);
        if (distance_squared >= h_squared) {
            continue;
        }

        density += source_w_poly6(distance_squared);
        let gradient = source_grad_spiky(displacement, sqrt(distance_squared)) / sim.a.z;
        gradient_sum += gradient;
        gradient_squared_sum += dot(gradient, gradient);
    }

    let ratio = density / sim.a.z;
    let mut_pull = select(-0.012, 0.0, material < 0.0);
    let pull = select(mut_pull, -0.03, source_is_lava(material));
    let constraint = max(ratio - 1.0, pull);
    gradient_squared_sum += dot(gradient_sum, gradient_sum);
    lambdas[particle] = -constraint / (gradient_squared_sum + sim.a.w);
    predicted[particle].w = 1.0 + clamp(ratio, 0.0, 0.999);
}

// Original sim.commit.comp, sparse ABI [0,3,4].
@compute @workgroup_size(128, 1, 1)
fn sim_commit(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle = global_id.x;
    if (particle < sim.counts.x) {
        predicted[particle] = predicted_two[particle];
    }
}

// Original sim.velocity.comp, sparse ABI [0,1,3,4].
// The source reuses binding 4 as the temporary velocity output before finalize.
@compute @workgroup_size(128, 1, 1)
fn sim_velocity(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle = global_id.x;
    if (particle >= sim.counts.x) {
        return;
    }

    let predicted_particle = predicted[particle];
    let old_position = position[particle];
    if (predicted_particle.w < 0.5 || old_position.w < 0.5) {
        predicted_two[particle] = vec4<f32>(0.0);
        return;
    }

    predicted_two[particle] = vec4<f32>(
        (predicted_particle.xyz - old_position.xyz) / sim.a.x,
        predicted_particle.w,
    );
}


const SOURCE_SHAPE_SHIFT: u32 = 18u;
const SOURCE_LAVA_ASLEEP: u32 = 7u;

fn source_delta_voxel_index(world_position: vec3<f32>) -> i32 {
    let local = vec3<i32>(floor(world_position)) - sim.origin.xyz;
    if (any(local < vec3<i32>(0)) || any(local >= sim.dims.xyz)) {
        return -1;
    }
    return ((local.y * sim.dims.z + local.z) * sim.dims.x + local.x);
}

fn source_delta_voxel(world_position: vec3<f32>) -> u32 {
    let index = source_delta_voxel_index(world_position);
    if (index < 0) {
        return 0u;
    }
    return voxel_words[u32(index)];
}

fn source_delta_solid_top(encoded: u32) -> f32 {
    let kind = encoded & 255u;
    if (kind == 1u) {
        let height = (encoded >> 8u) & 255u;
        return select(f32(height) / 255.0, 1.0, height == 0u);
    }
    if (kind == 2u) {
        return 0.89;
    }
    if (kind == 3u) {
        let height = (encoded >> 8u) & 255u;
        return select(f32(height) / 255.0, 0.89, height == 0u);
    }
    return 0.0;
}

fn source_delta_shape_cell(encoded: u32, world_position: vec3<f32>) -> vec2<f32> {
    let column_xy = min(
        vec2<u32>(fract(world_position.xz) * 16.0),
        vec2<u32>(15u),
    );
    let column = column_xy.y * 16u + column_xy.x;
    let voxel_count = u32(sim.dims.x * sim.dims.y * sim.dims.z);
    let word_index = voxel_count
        + ((encoded >> SOURCE_SHAPE_SHIFT) - 1u) * 128u
        + (column >> 1u);
    let packed = voxel_words[word_index];
    let interval = (packed >> ((column & 1u) * 16u)) & 65535u;
    return vec2<f32>(f32(interval & 255u), f32(interval >> 8u));
}

fn source_delta_shape_fills(encoded: u32, world_position: vec3<f32>) -> bool {
    let interval = source_delta_shape_cell(encoded, world_position);
    let local_y = fract(world_position.y) * 32.0;
    return local_y >= interval.x && local_y < interval.y;
}

fn source_delta_is_solid(world_position: vec3<f32>) -> bool {
    let encoded = source_delta_voxel(world_position);
    if (source_shapes_enabled && (encoded >> SOURCE_SHAPE_SHIFT) != 0u) {
        return source_delta_shape_fills(encoded, world_position);
    }
    return fract(world_position.y) < source_delta_solid_top(encoded);
}

// Keep the source direction order explicit. Indexing a function-local
// direction array by the loop variable makes FXC treat the nested body sweep
// as an unrollable local-array access (X3550/X3511). Branch selection preserves
// the source's +X, -X, +Z, -Z traversal without a dynamically indexed array.
fn source_delta_shape_direction(index: i32) -> vec2<f32> {
    if (index == 0) {
        return vec2<f32>(1.0, 0.0);
    }
    if (index == 1) {
        return vec2<f32>(-1.0, 0.0);
    }
    if (index == 2) {
        return vec2<f32>(0.0, 1.0);
    }
    return vec2<f32>(0.0, -1.0);
}

// Matches the source's nearest-exit search for a point embedded in a custom
// 16x16-column / 1-32-vertical interval shape. The four horizontal directions
// and their traversal order are source-significant.
fn source_delta_shape_out(world_position: vec3<f32>) -> vec3<f32> {
    let radius = sim.b.x;
    let encoded = source_delta_voxel(world_position);
    let interval = source_delta_shape_cell(encoded, world_position);
    let top = floor(world_position.y) + interval.y / 32.0 + radius;
    var result = vec3<f32>(world_position.x, top, world_position.z);
    var best = top - world_position.y;

    let under = floor(world_position.y) + interval.x / 32.0 - radius;
    if (interval.x > 0.5 && (world_position.y - under) < best) {
        if (!source_delta_is_solid(vec3<f32>(world_position.x, under, world_position.z))) {
            best = world_position.y - under;
            result.y = under;
        }
    }

    let cell = floor(world_position.xz * 16.0);
    for (var direction_index = 0; direction_index < 4; direction_index += 1) {
        let direction = source_delta_shape_direction(direction_index);
        for (var distance = 1; distance <= 4; distance += 1) {
            let middle = ((cell + vec2<f32>(0.5)) + direction * f32(distance)) / 16.0;
            if (source_delta_is_solid(vec3<f32>(middle.x, world_position.y, middle.y))) {
                continue;
            }

            let side = (((cell + vec2<f32>(0.5))
                + direction * (f32(distance) - 0.5)) / 16.0)
                + direction * (radius + 0.0005);
            let candidate = vec3<f32>(
                mix(world_position.x, side.x, abs(direction.x)),
                world_position.y,
                mix(world_position.z, side.y, abs(direction.y)),
            );
            let travel = abs(candidate.x - world_position.x)
                + abs(candidate.z - world_position.z);
            if (travel < best) {
                best = travel;
                result = candidate;
            }
            break;
        }
    }
    return result;
}

// Scalar component access is intentional here. Naga's HLSL backend lowers
// dynamic vector component writes to an indexed l-value; FXC forces the
// surrounding axis loop to unroll and then fails while lowering the nested
// body-proxy/sweep loop. Explicit branches preserve the source axis order and
// perform the same single-component update without an indexed l-value.
fn source_delta_component(value: vec3<f32>, axis: i32) -> f32 {
    if (axis == 0) {
        return value.x;
    }
    if (axis == 1) {
        return value.y;
    }
    return value.z;
}

fn source_delta_set_component(value: vec3<f32>, axis: i32, component: f32) -> vec3<f32> {
    if (axis == 0) {
        return vec3<f32>(component, value.y, value.z);
    }
    if (axis == 1) {
        return vec3<f32>(value.x, component, value.z);
    }
    return vec3<f32>(value.x, value.y, component);
}

// Source axis-sequential sweep. The shaped-region substep scan is capped at
// eight samples exactly as in sim.delta.comp.
fn source_delta_sweep(from_position: vec3<f32>, to_position: vec3<f32>) -> vec3<f32> {
    let radius = sim.b.x;
    var position_now = from_position;

    if (source_delta_is_solid(position_now)) {
        let encoded = source_delta_voxel(position_now);
        if (source_shapes_enabled && (encoded >> SOURCE_SHAPE_SHIFT) != 0u) {
            position_now = source_delta_shape_out(position_now);
        } else {
            position_now.y = floor(position_now.y)
                + source_delta_solid_top(encoded) + radius;
        }
    }

    for (var axis = 0; axis < 3; axis += 1) {
        var next = source_delta_set_component(
            position_now,
            axis,
            source_delta_component(to_position, axis),
        );
        let displacement = source_delta_component(to_position, axis)
            - source_delta_component(position_now, axis);
        if (displacement == 0.0) {
            continue;
        }

        var probe = source_delta_set_component(
            next,
            axis,
            source_delta_component(next, axis) + sign(displacement) * radius,
        );

        if (source_shapes_enabled && abs(displacement) > 0.0625) {
            let steps = min(u32(ceil(abs(displacement) * 16.0)), 8u);
            for (var step = 1u; step < steps; step += 1u) {
                let middle_component = source_delta_component(position_now, axis)
                    + sign(displacement) * radius
                    + displacement * f32(step) / f32(steps);
                let middle = source_delta_set_component(position_now, axis, middle_component);
                if (source_delta_is_solid(middle)) {
                    probe = middle;
                    break;
                }
            }
        }

        if (source_delta_is_solid(probe)) {
            let encoded = source_delta_voxel(probe);
            let cell = floor(source_delta_component(probe, axis));
            if (source_shapes_enabled && (encoded >> SOURCE_SHAPE_SHIFT) != 0u) {
                if (axis == 1) {
                    let interval = source_delta_shape_cell(encoded, probe);
                    if (displacement > 0.0) {
                        next = source_delta_set_component(
                            next,
                            axis,
                            cell + interval.x / 32.0 - radius - 0.0005,
                        );
                    } else {
                        next = source_delta_set_component(
                            next,
                            axis,
                            cell + interval.y / 32.0 + radius + 0.0005,
                        );
                    }
                } else {
                    let subcolumn = floor(source_delta_component(probe, axis) * 16.0) / 16.0;
                    if (displacement > 0.0) {
                        next = source_delta_set_component(
                            next,
                            axis,
                            subcolumn - radius - 0.0005,
                        );
                    } else {
                        next = source_delta_set_component(
                            next,
                            axis,
                            subcolumn + 0.0625 + radius + 0.0005,
                        );
                    }
                }
            } else if (displacement > 0.0) {
                next = source_delta_set_component(next, axis, cell - radius - 0.0005);
            } else if (axis == 1) {
                next = source_delta_set_component(
                    next,
                    axis,
                    cell + source_delta_solid_top(encoded) + radius + 0.0005,
                );
            } else {
                next = source_delta_set_component(next, axis, cell + 1.0 + radius + 0.0005);
            }
        }
        position_now = next;
    }
    return position_now;
}

// Source dynamic-body resolution uses strict interior tests and source face
// priority: -X, +X, -Z, +Z, +Y, -Y on equal distances.
fn source_delta_push_bodies(
    original_position: vec3<f32>,
    input_position: vec3<f32>,
) -> vec3<f32> {
    var position_now = input_position;
    let radius = sim.b.x;
    let body_count = u32(max(sim.origin.w, 0));

    for (var body_index = 0u; body_index < body_count; body_index += 1u) {
        let body = source_bodies[body_index];
        let low = body.lo.xyz - vec3<f32>(radius);
        let high = body.hi.xyz + vec3<f32>(radius);
        if (all(position_now > low) && all(position_now < high)) {
            let lower_distance = position_now - low;
            let upper_distance = high - position_now;
            var best = lower_distance.x;
            var exit_point = vec3<f32>(low.x, position_now.y, position_now.z);

            if (upper_distance.x < best) {
                best = upper_distance.x;
                exit_point = vec3<f32>(high.x, position_now.y, position_now.z);
            }
            if (lower_distance.z < best) {
                best = lower_distance.z;
                exit_point = vec3<f32>(position_now.x, position_now.y, low.z);
            }
            if (upper_distance.z < best) {
                best = upper_distance.z;
                exit_point = vec3<f32>(position_now.x, position_now.y, high.z);
            }
            if (upper_distance.y < best) {
                best = upper_distance.y;
                exit_point = vec3<f32>(position_now.x, high.y, position_now.z);
            }
            if (lower_distance.y < best) {
                exit_point = vec3<f32>(position_now.x, low.y, position_now.z);
            }
            position_now = source_delta_sweep(original_position, exit_point);
        }
    }
    return position_now;
}

fn source_delta_rand3(seed: u32) -> vec3<f32> {
    var state = seed * 747796405u + sim.counts.w * 2891336453u + 12345u;
    state = state ^ (state >> 16u);
    state = state * 2246822519u;
    state = state ^ (state >> 13u);
    state = state * 3266489917u;
    state = state ^ (state >> 16u);
    let b = state * 1664525u + 1013904223u;
    let c = b * 1664525u + 1013904223u;
    return vec3<f32>(
        f32(state >> 8u),
        f32(b >> 8u),
        f32(c >> 8u),
    ) / 16777216.0;
}

// Original sim.delta.comp sparse ABI:
// 0 Sim, 1 pos RW, 2 vel RW, 3 pred RW, 4 pred2 RW, 5 lam RW,
// 8 voxels RO, 12 bodies RO, 17 nbr RW, 18 nbrCount RW.
@compute @workgroup_size(128, 1, 1)
fn sim_delta(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle = global_id.x;
    if (particle >= sim.counts.x) {
        return;
    }

    let predicted_particle = predicted[particle];
    let inactive_or_outside = predicted_particle.w < 0.5
        || source_delta_voxel_index(predicted_particle.xyz) < 0;
    if (inactive_or_outside || source_lava_asleep(velocity[particle].w)) {
        predicted_two[particle] = predicted_particle;
        return;
    }

    source_shapes_enabled = true;
    let h = sim.a.y;
    let h_squared = h * h;
    let lambda_i = lambdas[particle];
    let neighbor_base = particle * MAX_NEIGHBORS;
    let neighbor_total = neighbor_count[particle];
    var delta = vec3<f32>(0.0);

    for (var slot = 0u; slot < neighbor_total; slot += 1u) {
        let other = neighbors[neighbor_base + slot];
        let other_position = predicted[other].xyz;
        let separation = predicted_particle.xyz - other_position;
        let distance_squared = dot(separation, separation);
        if (distance_squared >= h_squared) {
            continue;
        }

        if (distance_squared < 1.0e-10) {
            let jitter = source_delta_rand3(particle ^ (other * 7919u));
            delta += (jitter - vec3<f32>(0.5)) * ((0.02 * h) * sim.a.z);
            continue;
        }

        let poly6 = source_w_poly6(distance_squared);
        let weighted = poly6 * sim.b.w;
        let artificial_pressure = (((-sim.b.z * weighted) * weighted)
            * weighted) * weighted;
        delta += ((lambda_i + lambdas[other]) + artificial_pressure)
            * source_grad_spiky(separation, sqrt(distance_squared));
    }

    delta /= vec3<f32>(sim.a.z);
    let maximum_correction = sim.b.x * 0.6;
    let correction_length = length(delta);
    if (correction_length > maximum_correction) {
        delta *= maximum_correction / correction_length;
    }

    let original_position = position[particle].xyz;
    let swept = source_delta_sweep(original_position, predicted_particle.xyz + delta);
    let resolved = source_delta_push_bodies(original_position, swept);
    predicted_two[particle] = vec4<f32>(resolved, predicted_particle.w);
}


// -----------------------------------------------------------------------------
// Isolated original sim.predict awake-lava voxel/body branch.
//
// This test-only entrypoint uses its own predictor-specific endpoint-shape-gated
// voxel sweep (distinct from sim.delta), while sharing shape-out and sequential
// body-AABB helpers above. It intentionally does not implement
// the complete sim.predict main, particle admission/crowd path, active water,
// SWE/fine queries, fill/HIT side effects, or production host controls.
// Sparse resources consumed here: [0,1,2,3,8,12].
// -----------------------------------------------------------------------------

fn source_awake_lava_bits(mark: f32) -> u32 {
    return u32(max(floor((mark - 2.0) * 0.5), 0.0));
}

fn source_awake_lava_plate(mark: f32) -> f32 {
    return f32(source_awake_lava_bits(mark) & 31u);
}

fn source_awake_lava_layer(mark: f32) -> u32 {
    return (source_awake_lava_bits(mark) >> 8u) & 3u;
}

fn source_awake_lava_bare(mark: f32) -> f32 {
    return select(0.0, 1.0, source_awake_lava_layer(mark) == 3u);
}

fn source_awake_lava_heat(mark: f32) -> f32 {
    let bits = source_awake_lava_bits(mark);
    return (mark - 2.0) - (f32(bits) * 2.0);
}

fn source_awake_lava_mark(plate: f32, rest: u32, layer: u32, heat: f32) -> f32 {
    let bits = u32(plate) | (min(rest, SOURCE_LAVA_ASLEEP) << 5u)
        | (min(layer, 3u) << 8u);
    return (2.0 + (f32(bits) * 2.0)) + clamp(heat, 0.0, 1.0);
}

fn source_awake_lava_sunk(voxel: u32, position: vec3<f32>) -> bool {
    if (voxel & 255u) != 6u {
        return false;
    }
    let height = (voxel >> 8u) & 255u;
    if height == 0u {
        return true;
    }
    return fract(position.y) < (f32(height) / 255.0);
}

// The source in_block predicate is intentionally narrower than collision
// is_solid: for unshaped voxels only kind 1 participates; shaped voxels use
// the source packed shape interval irrespective of their material kind.
fn source_awake_lava_in_block(position: vec3<f32>) -> bool {
    let voxel = source_delta_voxel(position);
    if (voxel >> SOURCE_SHAPE_SHIFT) != 0u {
        return source_delta_shape_fills(voxel, position);
    }
    return (voxel & 255u) == 1u
        && fract(position.y) < source_delta_solid_top(voxel);
}

// Test-only execution of the admitted, active, already-awake lava sub-branch.
// sim.e.z and sim.f.z must be zero for the fixture: this keeps water_at on its
// voxel-under path and makes no assertion about SWE/fine resource semantics.
@compute @workgroup_size(128, 1, 1)
fn source_predict_awake_lava_voxel_body_probe(
    @builtin(global_invocation_id) global_id: vec3<u32>,
) {
    let particle_index = global_id.x;
    if particle_index >= sim.counts.x {
        return;
    }

    let original = position[particle_index];
    let old_velocity = velocity[particle_index];
    let mark = old_velocity.w;

    // This entry point starts after the source admission/crowd logic. All
    // other categories/states are pass-through here, not full-main behavior.
    if original.w < 1.0 || !source_is_lava(mark)
        || source_lava_asleep(mark) || !source_in_region(original.xyz)
    {
        predicted[particle_index] = original;
        return;
    }

    source_shapes_enabled = true;
    let plate = source_awake_lava_plate(mark);
    let rest = source_lava_rest(mark);
    let layer = source_awake_lava_layer(mark);
    let bare = source_awake_lava_bare(mark);
    var heat = source_awake_lava_heat(mark);

    var particle_velocity = old_velocity.xyz;
    particle_velocity.y = particle_velocity.y - sim.b.y * sim.a.x;
    let speed_before_limit = length(particle_velocity);
    if speed_before_limit > 30.0 {
        particle_velocity *= 30.0 / speed_before_limit;
    }
    if heat < 0.2 {
        particle_velocity.x = 0.0;
        particle_velocity.z = 0.0;
    }

    // Source ordering: continuous shape-aware voxel sweep, then ordered body
    // AABB push-out; each body's exit re-sweeps from the original position.
    let goal = original.xyz + particle_velocity * sim.a.x;
    let swept = source_predict_awake_lava_sweep(original.xyz, goal);
    let resolved = source_predict_awake_lava_push_bodies(original.xyz, swept);

    let starting_voxel = source_delta_voxel(original.xyz);
    let resolved_voxel = source_delta_voxel(resolved);
    let resolved_kind = resolved_voxel & 255u;
    let protected_by_cold_in_block = heat < 0.2
        && source_awake_lava_in_block(original.xyz);
    var lives = 1.0;
    if !protected_by_cold_in_block {
        if source_awake_lava_sunk(starting_voxel, original.xyz)
            || resolved_kind == 5u
            || (resolved.y + f32(sim.dims.w)) < -70.0
        {
            lives = 0.0;
        }
    }

    // The fixture sets SWE/fine owners disabled. Source water_at then reduces
    // to the voxel below the resolved particle (kind 2 or kind 3).
    if lives > 0.5 && heat >= 0.2 {
        let under_kind = source_delta_voxel(
            resolved - vec3<f32>(0.0, sim.b.x + 0.04, 0.0),
        ) & 255u;
        if under_kind == 2u || under_kind == 3u {
            heat = heat - (sim.a.x * 0.9);
            if (original.w - 1.0) < 0.8 || heat < 0.25 {
                heat = 0.19;
            }
        }
    }

    velocity[particle_index].w = source_awake_lava_mark(plate, rest, layer, heat);
    if lives < 0.5 {
        position[particle_index].w = 0.0;
    }
    predicted[particle_index] = vec4<f32>(resolved, lives);
}


// The original sim.predict::sweep has a narrower shape-subsampling gate than
// sim.delta: intermediate samples are taken only if either the current voxel
// or the endpoint probe voxel carries a shape ID. Keep this separate from the
// shared sim.delta sweep so source-specific tunnelling behavior is not changed.
fn source_predict_awake_lava_sweep(
    from_position: vec3<f32>,
    to_position: vec3<f32>,
) -> vec3<f32> {
    let radius = sim.b.x;
    var position_now = from_position;

    if (source_delta_is_solid(position_now)) {
        let encoded = source_delta_voxel(position_now);
        if (source_shapes_enabled && (encoded >> SOURCE_SHAPE_SHIFT) != 0u) {
            position_now = source_delta_shape_out(position_now);
        } else {
            position_now.y = floor(position_now.y)
                + source_delta_solid_top(encoded) + radius;
        }
    }

    for (var axis = 0; axis < 3; axis += 1) {
        var next = source_delta_set_component(
            position_now,
            axis,
            source_delta_component(to_position, axis),
        );
        let displacement = source_delta_component(to_position, axis)
            - source_delta_component(position_now, axis);
        if (displacement == 0.0) {
            continue;
        }

        var probe = source_delta_set_component(
            next,
            axis,
            source_delta_component(next, axis) + sign(displacement) * radius,
        );

        if (source_shapes_enabled && abs(displacement) > 0.0625) {
            let start_voxel = source_delta_voxel(position_now);
            let probe_voxel = source_delta_voxel(probe);
            if (((start_voxel | probe_voxel) >> SOURCE_SHAPE_SHIFT) != 0u) {
                let steps = min(u32(ceil(abs(displacement) * 16.0)), 8u);
                for (var step = 1u; step < steps; step += 1u) {
                    let middle_component = source_delta_component(position_now, axis)
                        + sign(displacement) * radius
                        + displacement * f32(step) / f32(steps);
                    let middle = source_delta_set_component(
                        position_now, axis, middle_component,
                    );
                    if (source_delta_is_solid(middle)) {
                        probe = middle;
                        break;
                    }
                }
            }
        }

        if (source_delta_is_solid(probe)) {
            let encoded = source_delta_voxel(probe);
            let cell = floor(source_delta_component(probe, axis));
            if (source_shapes_enabled && (encoded >> SOURCE_SHAPE_SHIFT) != 0u) {
                if (axis == 1) {
                    let interval = source_delta_shape_cell(encoded, probe);
                    if (displacement > 0.0) {
                        next = source_delta_set_component(
                            next, axis, cell + interval.x / 32.0 - radius - 0.0005,
                        );
                    } else {
                        next = source_delta_set_component(
                            next, axis, cell + interval.y / 32.0 + radius + 0.0005,
                        );
                    }
                } else {
                    let subcolumn = floor(source_delta_component(probe, axis) * 16.0) / 16.0;
                    if (displacement > 0.0) {
                        next = source_delta_set_component(
                            next, axis, subcolumn - radius - 0.0005,
                        );
                    } else {
                        next = source_delta_set_component(
                            next, axis, subcolumn + 0.0625 + radius + 0.0005,
                        );
                    }
                }
            } else if (displacement > 0.0) {
                next = source_delta_set_component(next, axis, cell - radius - 0.0005);
            } else if (axis == 1) {
                next = source_delta_set_component(
                    next, axis, cell + source_delta_solid_top(encoded) + radius + 0.0005,
                );
            } else {
                next = source_delta_set_component(
                    next, axis, cell + 1.0 + radius + 0.0005,
                );
            }
        }
        position_now = next;
    }
    return position_now;
}

// Original sim.predict::push_bodies: body iteration is ascending, strict
// expanded-AABB interior, strict '<' face updates, priority -X,+X,-Z,+Z,+Y,-Y.
// Every body exit re-sweeps from the original particle point.
fn source_predict_awake_lava_push_bodies(
    original_position: vec3<f32>,
    input_position: vec3<f32>,
) -> vec3<f32> {
    var position_now = input_position;
    let radius = sim.b.x;
    let body_count = u32(max(sim.origin.w, 0));

    for (var body_index = 0u; body_index < body_count; body_index += 1u) {
        let body = source_bodies[body_index];
        let low = body.lo.xyz - vec3<f32>(radius);
        let high = body.hi.xyz + vec3<f32>(radius);
        if (all(position_now > low) && all(position_now < high)) {
            let lower_distance = position_now - low;
            let upper_distance = high - position_now;
            var best = lower_distance.x;
            var exit_point = vec3<f32>(low.x, position_now.y, position_now.z);

            if (upper_distance.x < best) {
                best = upper_distance.x;
                exit_point = vec3<f32>(high.x, position_now.y, position_now.z);
            }
            if (lower_distance.z < best) {
                best = lower_distance.z;
                exit_point = vec3<f32>(position_now.x, position_now.y, low.z);
            }
            if (upper_distance.z < best) {
                best = upper_distance.z;
                exit_point = vec3<f32>(position_now.x, position_now.y, high.z);
            }
            if (upper_distance.y < best) {
                best = upper_distance.y;
                exit_point = vec3<f32>(position_now.x, high.y, position_now.z);
            }
            if (lower_distance.y < best) {
                exit_point = vec3<f32>(position_now.x, low.y, position_now.z);
            }
            position_now = source_predict_awake_lava_sweep(original_position, exit_point);
        }
    }
    return position_now;
}
