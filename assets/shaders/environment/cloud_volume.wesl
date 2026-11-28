//! Depth-aware cloud volume compositor. Runs after TAA and before final post-processing.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

@group(0) @binding(0) var scene_color: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;
@group(0) @binding(2) var scene_depth: texture_depth_2d;

struct CloudRenderSettings {
    camera_position_tan_half_fov: vec4<f32>,
    camera_right_aspect: vec4<f32>,
    camera_up_coverage: vec4<f32>,
    camera_forward_near: vec4<f32>,
    sun_direction: vec4<f32>,
    environment_parameters: vec4<f32>,
    cloud_world_offset_max_distance: vec4<f32>,
};
@group(0) @binding(3) var<uniform> settings: CloudRenderSettings;

fn smooth01(value: f32) -> f32 {
    let t = clamp(value, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// Integer spatial frequencies share a 2π period, allowing precise phase wrapping
// when the engine rebases its double-precision world origin.
fn cloud_density(world_position: vec3<f32>, absolute_altitude: f32, coverage: f32) -> f32 {
    if coverage <= 0.001 {
        return 0.0;
    }

    let p = world_position * 0.0001;
    let coarse_wave = sin(dot(p, vec3<f32>(1.0, 1.0, 1.0)) + 0.28 * sin(p.x + p.z));
    let detail_wave = sin(dot(p, vec3<f32>(6.0, 9.0, 4.0)) + 0.35 * cos(p.y * 5.0 + p.z * 3.0));
    let erosion_wave = cos(dot(p, vec3<f32>(16.0, 13.0, 19.0)));
    let shape = 0.5 + 0.5 * (0.61 * coarse_wave + 0.27 * detail_wave + 0.12 * erosion_wave);
    let threshold = mix(0.76, 0.31, clamp(coverage, 0.0, 1.0));
    let coverage_density = smoothstep(threshold, min(threshold + 0.24, 1.0), shape);

    let normalized_height = (absolute_altitude - 900.0) / 4_300.0;
    let vertical_profile = smooth01(normalized_height / 0.16)
        * (1.0 - smooth01((normalized_height - 0.68) / 0.32));
    return clamp(coverage_density * vertical_profile, 0.0, 1.0);
}

fn cloud_layer_interval(
    ray_origin: vec3<f32>,
    ray_direction: vec3<f32>,
    maximum_distance: f32,
) -> vec2<f32> {
    if abs(ray_direction.y) < 0.0001 {
        if ray_origin.y < 900.0 || ray_origin.y > 5_200.0 {
            return vec2<f32>(1.0, 0.0);
        }
        return vec2<f32>(0.0, maximum_distance);
    }

    let bottom = (900.0 - ray_origin.y) / ray_direction.y;
    let top = (5_200.0 - ray_origin.y) / ray_direction.y;
    let entry = max(min(bottom, top), 0.0);
    let exit = min(max(bottom, top), maximum_distance);
    return vec2<f32>(entry, exit);
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let scene = textureSample(scene_color, scene_sampler, in.uv);
    let pixel = vec2<i32>(in.position.xy);
    let depth = textureLoad(scene_depth, pixel, 0);

    let camera_position = settings.camera_position_tan_half_fov.xyz;
    let tan_half_fov = settings.camera_position_tan_half_fov.w;
    let camera_right = settings.camera_right_aspect.xyz;
    let aspect = settings.camera_right_aspect.w;
    let camera_up = settings.camera_up_coverage.xyz;
    let coverage = settings.camera_up_coverage.w;
    let camera_forward = settings.camera_forward_near.xyz;
    let near_plane = settings.camera_forward_near.w;
    let cloud_world_offset = settings.cloud_world_offset_max_distance.xyz;
    let maximum_distance = settings.cloud_world_offset_max_distance.w;

    let screen = in.uv * 2.0 - vec2<f32>(1.0, 1.0);
    let ray_direction = normalize(
        camera_forward
        + camera_right * (screen.x * aspect * tan_half_fov)
        + camera_up * ((1.0 - 2.0 * in.uv.y) * tan_half_fov)
    );

    // Bevy's 3D projection uses reverse-Z: depth is zero at infinity and one at the near plane.
    var scene_distance = maximum_distance;
    if depth > 0.000001 {
        let view_distance = near_plane / depth;
        scene_distance = min(
            maximum_distance,
            view_distance / max(dot(ray_direction, camera_forward), 0.0001),
        );
    }

    let absolute_camera_altitude = settings.environment_parameters.x;
    let daylight = clamp(settings.environment_parameters.y, 0.0, 1.0);
    let storm_activity = clamp(settings.environment_parameters.z, 0.0, 1.0);
    let altitude_origin = vec3<f32>(camera_position.x, absolute_camera_altitude, camera_position.z);
    let interval = cloud_layer_interval(altitude_origin, ray_direction, scene_distance);
    if interval.y <= interval.x || coverage <= 0.001 {
        return scene;
    }

    // Keep near vertical cloud profiles detailed while increasing samples for long,
    // oblique rays. The upper bound makes worst-case per-pixel work deterministic.
    let step_count = u32(clamp(ceil((interval.y - interval.x) / 128.0), 16.0, 128.0));
    let step_length = (interval.y - interval.x) / f32(step_count);
    let jitter = fract(sin(dot(in.position.xy, vec2<f32>(12.9898, 78.233))) * 43_758.5453);
    var distance = interval.x + step_length * jitter;
    var transmittance = 1.0;
    var accumulated_light = vec3<f32>(0.0);
    let sun_direction = normalize(settings.sun_direction.xyz);
    let light_elevation = max(sun_direction.y, 0.0);
    let light_intensity = max(settings.sun_direction.w, 0.0);

    for (var i = 0u; i < 128u; i += 1u) {
        if i >= step_count || distance >= interval.y || transmittance < 0.02 {
            break;
        }

        let sample_position = camera_position + ray_direction * distance + cloud_world_offset;
        let sample_altitude = absolute_camera_altitude + ray_direction.y * distance;
        let density = cloud_density(sample_position, sample_altitude, coverage);
        if density > 0.002 {
            // Three short sun-ray samples approximate cloud self-shadowing without a second
            // full-volume march for each camera step.
            var shadow_depth = 0.0;
            for (var shadow_index = 0u; shadow_index < 3u; shadow_index += 1u) {
                let shadow_position = sample_position + sun_direction * (160.0 * (f32(shadow_index) + 1.0));
                let shadow_altitude = sample_altitude
                    + sun_direction.y * (160.0 * (f32(shadow_index) + 1.0));
                shadow_depth += cloud_density(shadow_position, shadow_altitude, coverage);
            }

            let direct_light = exp(-shadow_depth * 0.82);
            let phase = pow(max(dot(ray_direction, sun_direction), 0.0), 5.0);
            let ambient_night = vec3<f32>(0.012, 0.018, 0.032);
            let ambient_day = vec3<f32>(0.22, 0.29, 0.40);
            let ambient = mix(ambient_night, ambient_day, daylight);
            let storm_ambient = mix(ambient, vec3<f32>(0.085, 0.10, 0.14), storm_activity * 0.7);
            let lunar_color = vec3<f32>(0.24, 0.31, 0.48);
            let solar_color = vec3<f32>(1.0, 0.91, 0.77);
            let source_color = mix(lunar_color, solar_color, daylight);
            let sunlight = source_color * light_intensity * (0.3 + 0.7 * light_elevation);
            let lighting = storm_ambient + sunlight * direct_light * (0.35 + phase * 0.65);
            let step_transmittance = exp(-density * step_length * 0.001_05);
            let contribution = transmittance * (1.0 - step_transmittance);
            accumulated_light += lighting * contribution;
            transmittance *= step_transmittance;
        }

        distance += step_length;
    }

    return vec4<f32>(scene.rgb * transmittance + accumulated_light, scene.a);
}
