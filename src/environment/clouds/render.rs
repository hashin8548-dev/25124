use bevy::{
    core_pipeline::{
        Core3dSystems, FullscreenShader, prepass::ViewPrepassTextures, schedule::Core3d,
    },
    math::DVec3,
    prelude::*,
    render::{
        Render, RenderApp, RenderStartup, RenderSystems,
        extract_component::{
            ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin,
            UniformComponentPlugin,
        },
        render_resource::{
            binding_types::{sampler, texture_2d, texture_depth_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, ViewQuery},
        view::ViewTarget,
    },
};

use crate::{
    environment::{EnvironmentClock, WeatherState},
    world::WorldOrigin,
};

const SHADER_ASSET_PATH: &str = "shaders/environment/cloud_volume.wesl";
const CLOUD_WORLD_PERIOD_M: f64 = std::f64::consts::TAU / 0.000_1;

/// Camera data extracted once per frame and uploaded as a dynamic uniform.
/// World-space noise uses a periodic phase offset so floating-origin rebases do not shift clouds.
#[derive(Component, Default, Clone, Copy, ExtractComponent, ShaderType)]
#[extract_app(RenderApp)]
pub(crate) struct CloudRenderSettings {
    pub camera_position_tan_half_fov: Vec4,
    pub camera_right_aspect: Vec4,
    pub camera_up_coverage: Vec4,
    pub camera_forward_near: Vec4,
    /// XYZ: direction from cloud sample toward the dominant celestial light; W: relative intensity.
    pub sun_direction: Vec4,
    /// X: absolute camera altitude; Y: daylight factor; Z: storm activity; W: precipitation.
    pub environment_parameters: Vec4,
    pub cloud_world_offset_max_distance: Vec4,
}

pub(in crate::environment) fn update_cloud_render_settings(
    clock: Res<EnvironmentClock>,
    weather: Res<WeatherState>,
    origin: Res<WorldOrigin>,
    mut cameras: Query<(&Transform, &Projection, &mut CloudRenderSettings), With<Camera3d>>,
) {
    let (light_direction, daylight, light_intensity) = cloud_celestial_lighting(clock.phase());

    let stable_offset = origin.0 - weather.cloud_advection_offset_m;
    let stable_offset = DVec3::new(
        stable_offset.x.rem_euclid(CLOUD_WORLD_PERIOD_M),
        stable_offset.y.rem_euclid(CLOUD_WORLD_PERIOD_M),
        stable_offset.z.rem_euclid(CLOUD_WORLD_PERIOD_M),
    )
    .as_vec3();

    for (transform, projection, mut settings) in &mut cameras {
        let Projection::Perspective(perspective) = projection else {
            continue;
        };

        let forward = transform.forward().as_vec3();
        let right = transform.right().as_vec3();
        let up = transform.up().as_vec3();

        settings.camera_position_tan_half_fov =
            transform.translation.extend((perspective.fov * 0.5).tan());
        settings.camera_right_aspect = right.extend(perspective.aspect_ratio);
        settings.camera_up_coverage = up.extend(weather.cloud_coverage.clamp(0.0, 1.0));
        settings.camera_forward_near = forward.extend(perspective.near);
        let absolute_camera_altitude = origin.0.y + f64::from(transform.translation.y);
        settings.sun_direction = light_direction.extend(light_intensity);
        settings.environment_parameters = Vec4::new(
            absolute_camera_altitude as f32,
            daylight,
            weather.storm_activity.clamp(0.0, 1.0),
            weather.precipitation.clamp(0.0, 1.0),
        );
        settings.cloud_world_offset_max_distance = stable_offset.extend(perspective.far);
    }
}

fn cloud_celestial_lighting(phase: f64) -> (Vec3, f32, f32) {
    let angle = phase.rem_euclid(1.0) * std::f64::consts::TAU;
    let solar_direction =
        Vec3::new(angle.cos() as f32, angle.sin() as f32, 0.0).normalize_or_zero();
    let daylight = smoothstep(-0.12, 0.16, solar_direction.y);
    let light_direction = if solar_direction.y >= 0.0 {
        solar_direction
    } else {
        -solar_direction
    };
    let lunar_intensity = 0.002;
    let light_intensity = lunar_intensity + (1.0 - lunar_intensity) * daylight;
    (light_direction, daylight, light_intensity)
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod celestial_tests {
    use super::cloud_celestial_lighting;

    #[test]
    fn clouds_use_the_sun_during_day_and_moon_during_night() {
        let (noon_direction, noon_daylight, noon_intensity) = cloud_celestial_lighting(0.25);
        assert!(noon_direction.y > 0.999);
        assert!(noon_daylight > 0.999);
        assert!(noon_intensity > 0.999);

        let (midnight_direction, midnight_daylight, midnight_intensity) =
            cloud_celestial_lighting(0.75);
        assert!(midnight_direction.y > 0.999);
        assert!(midnight_daylight < 0.001);
        assert!((midnight_intensity - 0.002).abs() < 1.0e-6);
    }
}

#[derive(Default)]
pub(crate) struct CloudRenderPlugin;

impl Plugin for CloudRenderPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractComponentPlugin::<CloudRenderSettings>::default(),
            UniformComponentPlugin::<CloudRenderSettings>::default(),
        ));

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app
            .add_systems(RenderStartup, init_cloud_pipeline)
            .add_systems(
                Render,
                prepare_cloud_bind_groups.in_set(RenderSystems::PrepareBindGroups),
            )
            .configure_sets(
                Core3d,
                CloudCompositeSet
                    .after(Core3dSystems::EarlyPostProcess)
                    .before(Core3dSystems::PostProcess),
            )
            .add_systems(Core3d, composite_cloud_volume.in_set(CloudCompositeSet));
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CloudCompositeSet;

#[derive(Resource)]
struct CloudRenderPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    pipeline_id: CachedRenderPipelineId,
}

#[derive(Component)]
struct CloudBindGroups {
    a: (TextureViewId, TextureViewId, BindGroup),
    b: (TextureViewId, TextureViewId, BindGroup),
}

type CloudViewBindGroupQueryData = (
    Entity,
    &'static ViewTarget,
    &'static ViewPrepassTextures,
    &'static DynamicUniformIndex<CloudRenderSettings>,
    Option<&'static mut CloudBindGroups>,
);

impl CloudBindGroups {
    fn swap_texture_slots(&mut self) {
        std::mem::swap(&mut self.a, &mut self.b);
    }
}

fn init_cloud_pipeline(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    asset_server: Res<AssetServer>,
    fullscreen_shader: Res<FullscreenShader>,
    pipeline_cache: Res<PipelineCache>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "cloud_volume_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                texture_depth_2d(),
                uniform_buffer::<CloudRenderSettings>(true),
            ),
        ),
    );
    let sampler = render_device.create_sampler(&SamplerDescriptor::default());
    let shader = asset_server.load(SHADER_ASSET_PATH);
    let vertex = fullscreen_shader.to_vertex_state();

    let pipeline_id = pipeline_cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("cloud_volume_pipeline".into()),
        layout: vec![layout.clone()],
        vertex,
        fragment: Some(FragmentState {
            shader,
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    });

    commands.insert_resource(CloudRenderPipeline {
        layout,
        sampler,
        pipeline_id,
    });
}

fn prepare_cloud_bind_groups(
    mut commands: Commands,
    mut views: Query<'_, '_, CloudViewBindGroupQueryData>,
    cloud_pipeline: Option<Res<CloudRenderPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    settings_uniforms: Res<ComponentUniforms<CloudRenderSettings>>,
    render_device: Res<RenderDevice>,
) {
    let Some(cloud_pipeline) = cloud_pipeline else {
        return;
    };
    let Some(settings_binding) = settings_uniforms.uniforms().binding() else {
        return;
    };
    let layout = pipeline_cache.get_bind_group_layout(&cloud_pipeline.layout);

    for (entity, view_target, prepass, _settings_index, maybe_groups) in &mut views {
        // The cloud pipeline is compiled for the camera's HDR intermediate target.
        // Never create bind groups for a future LDR camera: its attachment format is incompatible.
        if view_target.main_texture_format() != TextureFormat::Rgba16Float {
            continue;
        }

        let Some(depth_view) = prepass.depth_only_view() else {
            continue;
        };

        let create_group = |screen: &TextureView| {
            (
                screen.id(),
                depth_view.id(),
                render_device.create_bind_group(
                    "cloud_volume_bind_group",
                    &layout,
                    &BindGroupEntries::sequential((
                        screen,
                        &cloud_pipeline.sampler,
                        depth_view,
                        settings_binding.clone(),
                    )),
                ),
            )
        };

        let screen_a = view_target.main_texture_view();
        let screen_b = view_target.main_texture_other_view();

        if let Some(mut groups) = maybe_groups {
            // Bevy alternates the main and destination textures after post_process_write().
            // Swap the cached entries when their IDs are merely reversed; avoid rebuilding
            // both GPU bind groups on every other frame.
            if groups.a.0 == screen_b.id()
                && groups.b.0 == screen_a.id()
                && groups.a.1 == depth_view.id()
                && groups.b.1 == depth_view.id()
            {
                groups.swap_texture_slots();
            }

            if groups.a.0 != screen_a.id() || groups.a.1 != depth_view.id() {
                groups.a = create_group(screen_a);
            }
            if groups.b.0 != screen_b.id() || groups.b.1 != depth_view.id() {
                groups.b = create_group(screen_b);
            }
        } else {
            commands.entity(entity).insert(CloudBindGroups {
                a: create_group(screen_a),
                b: create_group(screen_b),
            });
        }
    }
}

fn composite_cloud_volume(
    view: ViewQuery<(
        &ViewTarget,
        &DynamicUniformIndex<CloudRenderSettings>,
        &CloudBindGroups,
    )>,
    cloud_pipeline: Option<Res<CloudRenderPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let Some(cloud_pipeline) = cloud_pipeline else {
        return;
    };
    let (view_target, settings_index, bind_groups) = view.into_inner();
    let Some(pipeline) = pipeline_cache.get_render_pipeline(cloud_pipeline.pipeline_id) else {
        return;
    };

    let post_process = view_target.post_process_write();
    let (_, _, bind_group) = if bind_groups.a.0 == post_process.source.id() {
        &bind_groups.a
    } else {
        &bind_groups.b
    };

    let mut pass = context
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("cloud_volume_composite"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post_process.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[settings_index.index()]);
    pass.draw(0..3, 0..1);
}
