struct PbfParams {
    counts: vec4<u32>, // particle count, hash mask, bucket capacity, max neighbors
    sim: vec4<f32>,    // dt, smoothing radius, rest density, relaxation
    kernel: vec4<f32>, // Poly6, Spiky, artificial pressure, inverse reference weight
    motion: vec4<f32>, // max correction, reserved, collision radius, collision epsilon
    gravity: vec4<f32>,
    frame: vec4<u32>,  // frame index, append count, append offset, reserved
    voxel_origin: vec4<i32>, // solver-local voxel origin xyz, dynamic body count
    voxel_dims: vec4<u32>,   // voxel dimensions xyz, dense voxel word count
};

@group(0) @binding(0) var<uniform> params: PbfParams;
@group(0) @binding(1) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> velocities: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> predicted_positions: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> corrected_positions: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> lambdas: array<f32>;
@group(0) @binding(6) var<storage, read_write> neighbor_indices: array<u32>;
@group(0) @binding(7) var<storage, read_write> hash_counts: array<atomic<u32>>;
@group(0) @binding(8) var<storage, read_write> hash_items: array<u32>;
@group(0) @binding(9) var<storage, read> voxel_words: array<u32>;
@group(0) @binding(10) var<storage, read> body_data: array<vec4<f32>>;
@group(0) @binding(11) var<storage, read> spawn_data: array<vec4<f32>>;
@group(0) @binding(12) var<storage, read_write> neighbor_counts: array<u32>;

const WORKGROUP_SIZE: u32 = 128u;
const HASH_BUCKET_COUNT: u32 = 524288u;
const LAVA_ASLEEP: u32 = 7u;
const SHAPE_SHIFT: u32 = 18u;
const SHAPE_RESOLUTION: u32 = 16u;
const SHAPE_COLUMN_COUNT: u32 = 256u;
const SHAPE_WORD_COUNT: u32 = 128u;

fn poly6(distance_squared: f32) -> f32 {
    let h = params.sim.y;
    let h_squared = h * h;
    if (distance_squared >= h_squared || distance_squared < 0.0) {
        return 0.0;
    }
    let d = h_squared - distance_squared;
    return params.kernel.x * d * d * d;
}

fn spiky_gradient(displacement: vec3<f32>, distance: f32) -> vec3<f32> {
    let h = params.sim.y;
    if (distance >= h || distance < 1.0e-6) {
        return vec3<f32>(0.0);
    }
    let q = h - distance;
    return params.kernel.y * q * q * displacement / distance;
}

fn is_lava(mark: f32) -> bool {
    return mark >= 1.5;
}

fn lava_rest(mark: f32) -> u32 {
    let packed = u32(max(floor((mark - 2.0) * 0.5), 0.0));
    return (packed >> 5u) & 7u;
}

fn is_lava_asleep(mark: f32) -> bool {
    return is_lava(mark) && lava_rest(mark) == LAVA_ASLEEP;
}

fn density_floor(mark: f32) -> f32 {
    if (mark < 0.0) {
        return 0.0;
    }
    if (is_lava(mark)) {
        return -0.03;
    }
    return -0.012;
}

fn cell_of(position: vec3<f32>) -> vec3<i32> {
    return vec3<i32>(floor(position / vec3<f32>(params.sim.y)));
}

fn hash_cell(cell: vec3<i32>) -> u32 {
    let x = bitcast<u32>(cell.x);
    let y = bitcast<u32>(cell.y);
    let z = bitcast<u32>(cell.z);
    let hash = (x * 73856093u) ^ (y * 19349663u) ^ (z * 83492791u);
    return hash & params.counts.y;
}

fn random3(seed_in: u32) -> vec3<f32> {
    var state = seed_in * 747796405u + 12345u;
    state = (state ^ (state >> 16u)) * 2246822519u;
    state = (state ^ (state >> 13u)) * 3266489917u;
    state = state ^ (state >> 16u);

    let second = state * 1664525u + 1013904223u;
    let third = second * 1664525u + 1013904223u;
    return vec3<f32>(
        f32(state >> 8u),
        f32(second >> 8u),
        f32(third >> 8u)
    ) / 16777216.0;
}

// -----------------------------------------------------------------------------
// Reference voxel occupancy and adaptive shape sampling
// -----------------------------------------------------------------------------

fn voxel_index(position: vec3<f32>) -> i32 {
    if (any(params.voxel_dims.xyz == vec3<u32>(0u))) {
        return -1;
    }

    let cell = vec3<i32>(floor(position)) - params.voxel_origin.xyz;
    if (any(cell < vec3<i32>(0)) ||
        any(vec3<u32>(cell) >= params.voxel_dims.xyz)) {
        return -1;
    }

    return (cell.y * i32(params.voxel_dims.z) + cell.z)
        * i32(params.voxel_dims.x) + cell.x;
}

fn voxel_at(position: vec3<f32>) -> u32 {
    let index = voxel_index(position);
    if (index < 0) {
        return 0u;
    }
    return voxel_words[u32(index)];
}

fn solid_top(voxel: u32) -> f32 {
    let kind = voxel & 255u;
    let height = f32((voxel >> 8u) & 255u);
    if (kind == 1u) {
        return select(height / 255.0, 1.0, height == 0.0);
    }
    if (kind == 2u) {
        return 0.89;
    }
    if (kind == 3u) {
        return select(height / 255.0, 0.89, height == 0.0);
    }
    return 0.0;
}

fn shape_interval(voxel: u32, position: vec3<f32>) -> vec2<f32> {
    let shape_id = voxel >> SHAPE_SHIFT;
    if (shape_id == 0u) {
        return vec2<f32>(0.0);
    }

    let column_x = min(u32(floor(fract(position.x) * 16.0)), 15u);
    let column_z = min(u32(floor(fract(position.z) * 16.0)), 15u);
    let column = column_z * SHAPE_RESOLUTION + column_x;
    let word_index = params.voxel_dims.w
        + (shape_id - 1u) * SHAPE_WORD_COUNT
        + (column >> 1u);
    if (word_index >= arrayLength(&voxel_words)) {
        return vec2<f32>(0.0);
    }

    let packed_word = voxel_words[word_index];
    let packed = (packed_word >> ((column & 1u) * 16u)) & 65535u;
    return vec2<f32>(f32(packed & 255u), f32(packed >> 8u));
}

fn is_solid(position: vec3<f32>) -> bool {
    let voxel = voxel_at(position);
    if ((voxel >> SHAPE_SHIFT) != 0u) {
        let interval = shape_interval(voxel, position);
        let y_step = floor(fract(position.y) * 32.0);
        return y_step >= interval.x && y_step < interval.y;
    }
    return fract(position.y) < solid_top(voxel);
}

// Preserve the source +X, -X, +Z, -Z order without dynamically
// indexing a function-local array; FXC cannot reliably address that array
// in the nested shape-exit sweep.
fn shape_out_direction(index: u32) -> vec2<f32> {
    if (index == 0u) {
        return vec2<f32>(1.0, 0.0);
    }
    if (index == 1u) {
        return vec2<f32>(-1.0, 0.0);
    }
    if (index == 2u) {
        return vec2<f32>(0.0, 1.0);
    }
    return vec2<f32>(0.0, -1.0);
}

fn shape_out(position: vec3<f32>) -> vec3<f32> {
    let radius = params.motion.z;
    let voxel = voxel_at(position);
    let interval = shape_interval(voxel, position);
    var output = position;

    let top = floor(position.y) + interval.y / 32.0 + radius;
    var best = top - position.y;
    output.y = top;

    let below = floor(position.y) + interval.x / 32.0 - radius;
    if (interval.x > 0.5 &&
        (position.y - below) < best &&
        !is_solid(vec3<f32>(position.x, below, position.z))) {
        best = position.y - below;
        output.y = below;
    }

    let cell = floor(position.xz * 16.0);

    for (var direction_index = 0u; direction_index < 4u; direction_index += 1u) {
        let direction = shape_out_direction(direction_index);
        for (var step = 1u; step <= 4u; step += 1u) {
            let mid = (cell + vec2<f32>(0.5) + direction * f32(step)) / 16.0;
            if (is_solid(vec3<f32>(mid.x, position.y, mid.y))) {
                continue;
            }

            let side = (cell + vec2<f32>(0.5)
                + direction * (f32(step) - 0.5)) / 16.0
                + direction * (radius + params.motion.w);
            var candidate = position;
            if (direction.x != 0.0) {
                candidate.x = side.x;
            }
            if (direction.y != 0.0) {
                candidate.z = side.y;
            }

            let distance = abs(candidate.x - position.x)
                + abs(candidate.z - position.z);
            if (distance < best) {
                best = distance;
                output = candidate;
            }
            break;
        }
    }

    return output;
}

// Explicit axis selection avoids FXC's non-addressable dynamic vector-component lowering.
// The caller's axis domain is exactly 0 (X), 1 (Y), then 2 (Z).
fn vec3_axis_value(value: vec3<f32>, axis: u32) -> f32 {
    if (axis == 0u) {
        return value.x;
    }
    if (axis == 1u) {
        return value.y;
    }
    return value.z;
}

fn vec3_with_axis(value: vec3<f32>, axis: u32, component: f32) -> vec3<f32> {
    if (axis == 0u) {
        return vec3<f32>(component, value.y, value.z);
    }
    if (axis == 1u) {
        return vec3<f32>(value.x, component, value.z);
    }
    return vec3<f32>(value.x, value.y, component);
}

fn sweep(from_position: vec3<f32>, to_position: vec3<f32>) -> vec3<f32> {
    let radius = params.motion.z;
    var position = from_position;

    if (is_solid(position)) {
        let voxel = voxel_at(position);
        if ((voxel >> SHAPE_SHIFT) != 0u) {
            position = shape_out(position);
        } else {
            position.y = floor(position.y) + solid_top(voxel) + radius;
        }
    }

    for (var axis = 0u; axis < 3u; axis += 1u) {
        var candidate = position;
        candidate = vec3_with_axis(candidate, axis, vec3_axis_value(to_position, axis));
        let delta = vec3_axis_value(to_position, axis) - vec3_axis_value(position, axis);
        if (delta == 0.0) {
            continue;
        }

        var probe = candidate;
        probe = vec3_with_axis(probe, axis, vec3_axis_value(probe, axis) + sign(delta) * radius);

        let start_voxel = voxel_at(position);
        let probe_voxel = voxel_at(probe);
        let shaped_segment = (((start_voxel | probe_voxel) >> SHAPE_SHIFT) != 0u)
            && abs(delta) > 0.0625;

        if (shaped_segment) {
            let steps = min(u32(ceil(abs(delta) * 16.0)), 8u);
            for (var step = 1u; step < steps; step += 1u) {
                var mid = position;
                mid = vec3_with_axis(
                    mid,
                    axis,
                    vec3_axis_value(position, axis) + sign(delta) * radius
                        + delta * f32(step) / f32(steps),
                );
                if (is_solid(mid)) {
                    probe = mid;
                    break;
                }
            }
        }

        if (is_solid(probe)) {
            let voxel = voxel_at(probe);
            let cell = floor(vec3_axis_value(probe, axis));
            if ((voxel >> SHAPE_SHIFT) != 0u) {
                if (axis == 1u) {
                    let interval = shape_interval(voxel, probe);
                    if (delta > 0.0) {
                        candidate = vec3_with_axis(
                            candidate,
                            axis,
                            cell + interval.x / 32.0 - radius - params.motion.w,
                        );
                    } else {
                        candidate = vec3_with_axis(
                            candidate,
                            axis,
                            cell + interval.y / 32.0 + radius + params.motion.w,
                        );
                    }
                } else {
                    let sub_column = floor(vec3_axis_value(probe, axis) * 16.0) / 16.0;
                    if (delta > 0.0) {
                        candidate = vec3_with_axis(candidate, axis, sub_column - radius - params.motion.w);
                    } else {
                        candidate = vec3_with_axis(candidate, axis, sub_column + 0.0625 + radius + params.motion.w);
                    }
                }
            } else if (delta > 0.0) {
                candidate = vec3_with_axis(candidate, axis, cell - radius - params.motion.w);
            } else if (axis == 1u) {
                candidate = vec3_with_axis(candidate, axis, cell + solid_top(voxel) + radius + params.motion.w);
            } else {
                candidate = vec3_with_axis(candidate, axis, cell + 1.0 + radius + params.motion.w);
            }
        }

        position = candidate;
    }

    return position;
}

fn push_bodies(from_position: vec3<f32>, input_position: vec3<f32>) -> vec3<f32> {
    let radius = params.motion.z;
    var position = input_position;
    let body_count = min(u32(max(params.voxel_origin.w, 0)), 32u);

    for (var body_index = 0u; body_index < body_count; body_index += 1u) {
        let base = body_index * 3u;
        let lower = body_data[base].xyz - vec3<f32>(radius);
        let upper = body_data[base + 1u].xyz + vec3<f32>(radius);
        if (all(position > lower) && all(position < upper)) {
            let distance_to_lower = position - lower;
            let distance_to_upper = upper - position;
            var nearest = distance_to_lower.x;
            var face = vec3<f32>(lower.x, position.y, position.z);

            if (distance_to_upper.x < nearest) {
                nearest = distance_to_upper.x;
                face = vec3<f32>(upper.x, position.y, position.z);
            }
            if (distance_to_lower.z < nearest) {
                nearest = distance_to_lower.z;
                face = vec3<f32>(position.x, position.y, lower.z);
            }
            if (distance_to_upper.z < nearest) {
                nearest = distance_to_upper.z;
                face = vec3<f32>(position.x, position.y, upper.z);
            }
            if (distance_to_lower.y < nearest) {
                nearest = distance_to_lower.y;
                face = vec3<f32>(position.x, lower.y, position.z);
            }
            if (distance_to_upper.y < nearest) {
                face = vec3<f32>(position.x, upper.y, position.z);
            }

            position = sweep(from_position, face);
        }
    }

    return position;
}

@compute @workgroup_size(128, 1, 1)
fn pbf_predict(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let position = positions[i];
    let mark = velocities[i].w;

    if (position.w < 0.5 || is_lava_asleep(mark)) {
        predicted_positions[i] = position;
        return;
    }

    var velocity = velocities[i].xyz;
    velocity += params.gravity.xyz * params.sim.x;
    velocities[i] = vec4<f32>(velocity, mark);
    predicted_positions[i] = vec4<f32>(position.xyz + velocity * params.sim.x, position.w);
}

@compute @workgroup_size(128, 1, 1)
fn pbf_clear_hash(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let bucket = global_id.x;
    if (bucket < HASH_BUCKET_COUNT) {
        atomicStore(&hash_counts[bucket], 0u);
    }
}

@compute @workgroup_size(128, 1, 1)
fn pbf_insert(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let particle = predicted_positions[i];
    if (particle.w < 0.5) {
        return;
    }

    let bucket = hash_cell(cell_of(particle.xyz));
    let slot = atomicAdd(&hash_counts[bucket], 1u);
    if (slot < params.counts.z) {
        hash_items[bucket * params.counts.z + slot] = i;
    }
}

@compute @workgroup_size(128, 1, 1)
fn pbf_gather(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let particle = predicted_positions[i];
    if (particle.w < 0.5) {
        neighbor_counts[i] = 0u;
        return;
    }

    let base_cell = cell_of(particle.xyz);
    let reach_squared = params.sim.y * params.sim.y * 1.1;
    let neighbor_base = i * 48u;
    let max_neighbors = min(params.counts.w, 48u);
    var count = 0u;
    var visited_buckets: array<u32, 27>;
    var visited_bucket_count = 0u;

    for (var dz = -1; dz <= 1; dz += 1) {
        for (var dy = -1; dy <= 1; dy += 1) {
            for (var dx = -1; dx <= 1; dx += 1) {
                let bucket = hash_cell(base_cell + vec3<i32>(dx, dy, dz));
                var bucket_was_visited = false;
                for (var visited_index = 0u; visited_index < visited_bucket_count; visited_index += 1u) {
                    if (visited_buckets[visited_index] == bucket) {
                        bucket_was_visited = true;
                        break;
                    }
                }
                if (bucket_was_visited) {
                    continue;
                }
                visited_buckets[visited_bucket_count] = bucket;
                visited_bucket_count += 1u;

                let occupied = min(atomicLoad(&hash_counts[bucket]), params.counts.z);
                for (var slot = 0u; slot < occupied; slot += 1u) {
                    let j = hash_items[bucket * params.counts.z + slot];
                    if (j == i) {
                        continue;
                    }

                    let displacement = particle.xyz - predicted_positions[j].xyz;
                    if (dot(displacement, displacement) >= reach_squared) {
                        continue;
                    }

                    if (count >= max_neighbors) {
                        neighbor_counts[i] = count;
                        return;
                    }
                    neighbor_indices[neighbor_base + count] = j;
                    count += 1u;
                }
            }
        }
    }

    neighbor_counts[i] = count;
}

@compute @workgroup_size(128, 1, 1)
fn pbf_lambda(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let particle = predicted_positions[i];
    if (particle.w < 0.5) {
        lambdas[i] = 0.0;
        return;
    }

    let mark = velocities[i].w;
    if (is_lava_asleep(mark)) {
        lambdas[i] = 0.0;
        predicted_positions[i].w = positions[i].w;
        return;
    }

    var density = poly6(0.0);
    var gradient_sum = vec3<f32>(0.0);
    var sum_gradient_squared = 0.0;

    let count = min(neighbor_counts[i], min(params.counts.w, 48u));
    let base = i * 48u;
    for (var k = 0u; k < count; k += 1u) {
        let j = neighbor_indices[base + k];
        let displacement = particle.xyz - predicted_positions[j].xyz;
        let distance_squared = dot(displacement, displacement);
        if (distance_squared >= params.sim.y * params.sim.y) {
            continue;
        }

        density += poly6(distance_squared);
        let gradient = spiky_gradient(displacement, sqrt(distance_squared)) / params.sim.z;
        gradient_sum += gradient;
        sum_gradient_squared += dot(gradient, gradient);
    }

    let ratio = density / params.sim.z;
    let constraint = max(ratio - 1.0, density_floor(mark));
    sum_gradient_squared += dot(gradient_sum, gradient_sum);
    lambdas[i] = -constraint / (sum_gradient_squared + params.sim.w);
    predicted_positions[i].w = 1.0 + clamp(ratio, 0.0, 0.999);
}

@compute @workgroup_size(128, 1, 1)
fn pbf_delta(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let particle = predicted_positions[i];
    let mark = velocities[i].w;
    if (particle.w < 0.5 || is_lava_asleep(mark)) {
        corrected_positions[i] = particle;
        return;
    }

    let lambda_i = lambdas[i];
    let h_squared = params.sim.y * params.sim.y;
    let count = min(neighbor_counts[i], min(params.counts.w, 48u));
    let base = i * 48u;
    var delta = vec3<f32>(0.0);

    for (var k = 0u; k < count; k += 1u) {
        let j = neighbor_indices[base + k];
        let other = predicted_positions[j];
        let displacement = particle.xyz - other.xyz;
        let distance_squared = dot(displacement, displacement);
        if (distance_squared >= h_squared) {
            continue;
        }

        if (distance_squared < 1.0e-10) {
            let seed = i ^ (j * 7919u);
            delta += (random3(seed) - vec3<f32>(0.5))
                * (0.02 * params.sim.y * params.sim.z);
            continue;
        }

        let weight = poly6(distance_squared) * params.kernel.w;
        let weight_squared = weight * weight;
        let weight_fourth = weight_squared * weight_squared;
        let artificial_pressure = -params.kernel.z * weight_fourth;
        let correction_lambda = lambda_i + lambdas[j] + artificial_pressure;
        delta += correction_lambda * spiky_gradient(displacement, sqrt(distance_squared));
    }

    delta /= params.sim.z;
    let correction_length = length(delta);
    if (correction_length > params.motion.x) {
        delta *= params.motion.x / correction_length;
    }

    let from_position = positions[i].xyz;
    let collision_projected = sweep(from_position, particle.xyz + delta);
    let body_projected = push_bodies(from_position, collision_projected);
    corrected_positions[i] = vec4<f32>(body_projected, particle.w);
}

@compute @workgroup_size(128, 1, 1)
fn pbf_commit(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }
    predicted_positions[i] = corrected_positions[i];
}

@compute @workgroup_size(128, 1, 1)
fn pbf_velocity(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let current = positions[i];
    let predicted = predicted_positions[i];
    let mark = velocities[i].w;
    if (current.w < 0.5 || predicted.w < 0.5) {
        velocities[i] = vec4<f32>(0.0, 0.0, 0.0, mark);
        return;
    }

    let dt = max(params.sim.x, 1.0e-6);
    let velocity = (predicted.xyz - current.xyz) / dt;
    velocities[i] = vec4<f32>(velocity, mark);
}

@compute @workgroup_size(128, 1, 1)
fn pbf_finalize(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let i = global_id.x;
    if (i >= params.counts.x) {
        return;
    }

    let particle = predicted_positions[i];
    if (particle.w < 0.5 || is_lava_asleep(velocities[i].w)) {
        return;
    }
    positions[i] = vec4<f32>(particle.xyz, particle.w);
}


@compute @workgroup_size(128, 1, 1)
fn pbf_spawn(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let local_index = global_id.x;
    if (local_index >= params.frame.y) {
        return;
    }

    let target_index = params.frame.z + local_index;
    let source = local_index * 2u;
    let source_position = spawn_data[source];
    let velocity = spawn_data[source + 1u];

    // Source seed marker is 0.5; the first successful solver tick writes the
    // density marker (>= 1.0) to pos, matching the source active-state cycle.
    positions[target_index] = source_position;
    velocities[target_index] = velocity;
    predicted_positions[target_index] = source_position;
    corrected_positions[target_index] = source_position;
    lambdas[target_index] = 0.0;
    neighbor_counts[target_index] = 0u;
}