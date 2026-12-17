struct PbfParams {
    counts: vec4<u32>,
    sim: vec4<f32>,
    kernel: vec4<f32>,
    motion: vec4<f32>,
    gravity: vec4<f32>,
    frame: vec4<u32>,
    voxel_origin: vec4<i32>,
    voxel_dims: vec4<u32>,
};



@group(0) @binding(0) var<uniform> params: PbfParams;
@group(0) @binding(1) var<storage, read> positions: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> velocities: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> fill_accum: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> flow_accum: array<atomic<i32>>;
@group(0) @binding(5) var<storage, read_write> packed_voxels: array<u32>;

@compute @workgroup_size(128, 1, 1)
fn liquid_clear(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let index = global_id.x;
    let voxel_count = params.voxel_dims.w;

    if (index < voxel_count * 2u) {
        atomicStore(&fill_accum[index], 0u);
    }
    if (index < voxel_count * 3u) {
        atomicStore(&flow_accum[index], 0);
    }
}
fn voxel_index(position: vec3<f32>) -> i32 {
    let dims = vec3<i32>(params.voxel_dims.xyz);
    if (any(dims <= vec3<i32>(0))) {
        return -1;
    }

    let cell = vec3<i32>(floor(position)) - params.voxel_origin.xyz;
    if (any(cell < vec3<i32>(0)) || any(cell >= dims)) {
        return -1;
    }

    return (cell.y * dims.z + cell.z) * dims.x + cell.x;
}

fn is_lava(mark: f32) -> bool {
    return mark >= 1.5;
}

fn lava_bits(mark: f32) -> u32 {
    return u32(max(floor((mark - 2.0) * 0.5), 0.0));
}

fn lava_heat(mark: f32) -> f32 {
    return (mark - 2.0) - f32(lava_bits(mark)) * 2.0;
}

fn random3(seed_in: u32, frame: u32) -> vec3<f32> {
    var state = seed_in * 747796405u + frame * 2891336453u + 12345u;
    state = state ^ (state >> 16u);
    state *= 2246822519u;
    state = state ^ (state >> 13u);
    state *= 3266489917u;
    state = state ^ (state >> 16u);

    let second = state * 1664525u + 1013904223u;
    let third = second * 1664525u + 1013904223u;
    return vec3<f32>(
        f32(state >> 8u),
        f32(second >> 8u),
        f32(third >> 8u)
    ) / 16777216.0;
}

fn round_even(value: f32) -> f32 {
    let lower = floor(value);
    let fraction = value - lower;
    if (fraction < 0.5) {
        return lower;
    }
    if (fraction > 0.5) {
        return lower + 1.0;
    }
    if ((u32(abs(lower)) & 1u) == 0u) {
        return lower;
    }
    return lower + 1.0;
}

@compute @workgroup_size(128, 1, 1)
fn liquid_accumulate(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let particle_index = global_id.x;
    if (particle_index >= params.counts.x) {
        return;
    }

    let position = positions[particle_index];
    if (position.w < 1.0) {
        return;
    }

    let cell_index = voxel_index(position.xyz);
    if (cell_index < 0) {
        return;
    }

    let voxel_count = params.voxel_dims.w;
    let index = u32(cell_index);
    let mark = velocities[particle_index].w;

    if (is_lava(mark)) {
        let heat = lava_heat(mark);
        if (heat < 0.2) {
            var contribution = 8192u;
            if (heat > 0.02) {
                let random_value = (particle_index * 2654435761u)
                    ^ (params.frame.x * 40503u);
                if ((random_value >> 25u) == 0u) {
                    contribution += 67108864u;
                }
            }
            atomicAdd(&fill_accum[voxel_count + index], contribution);
        }
        return;
    }

    let velocity = velocities[particle_index].xyz;
    let magnitude_class = min(u32(length(velocity) * 100.0), 15u);
    atomicAdd(&fill_accum[index], 1u + (magnitude_class << 13u));

    let quantized_velocity = clamp(
        vec3<i32>(i32(round_even(velocity.x * 100.0)), i32(round_even(velocity.y * 100.0)), i32(round_even(velocity.z * 100.0))),
        vec3<i32>(-3000),
        vec3<i32>(3000)
    );
    let flow_base = index * 3u;
    atomicAdd(&flow_accum[flow_base], quantized_velocity.x);
    atomicAdd(&flow_accum[flow_base + 1u], quantized_velocity.y);
    atomicAdd(&flow_accum[flow_base + 2u], quantized_velocity.z);
}

@compute @workgroup_size(128, 1, 1)
fn liquid_pack(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let voxel_index = global_id.x;
    let voxel_count = params.voxel_dims.w;
    if (voxel_index >= voxel_count) {
        return;
    }

    let fill_word = atomicExchange(&fill_accum[voxel_index], 0u);
    let flow_base = voxel_index * 3u;
    let flow_x = atomicExchange(&flow_accum[flow_base], 0);
    let flow_y = atomicExchange(&flow_accum[flow_base + 1u], 0);
    let flow_z = atomicExchange(&flow_accum[flow_base + 2u], 0);

    let count = fill_word & 8191u;
    var packed_velocity = 0u;
    if (count > 0u) {
        let divisor = f32(count);
        let velocity_x = clamp(
            i32(round_even((f32(flow_x) / divisor) * 0.5)),
            -1024,
            1023
        );
        let velocity_z = clamp(
            i32(round_even((f32(flow_z) / divisor) * 0.5)),
            -1024,
            1023
        );
        let velocity_y = clamp(
            i32(round_even((f32(flow_y) / divisor) * 0.25)),
            -512,
            511
        );

        packed_velocity = (bitcast<u32>(velocity_x) & 2047u)
            | ((bitcast<u32>(velocity_z) & 2047u) << 11u)
            | ((bitcast<u32>(velocity_y) & 1023u) << 22u);
    }

    packed_voxels[voxel_index * 2u] = fill_word;
    packed_voxels[voxel_index * 2u + 1u] = packed_velocity;
    packed_voxels[voxel_count * 2u + voxel_index] =
        atomicExchange(&fill_accum[voxel_count + voxel_index], 0u);
}
