use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use avian3d::{
    dynamics::rigid_body::forces::{
        ConstantLinearAcceleration, Forces, ReadRigidBodyForces, WriteRigidBodyForces,
    },
    math::{ToF32Precision as _, ToRealPrecision as _},
    prelude::{
        Collider, CustomPositionIntegration, Gravity, GravityScale, LinearDamping, LinearVelocity,
        LockedAxes, Mass, MoveAndSlide, MoveAndSlideConfig, MoveAndSlideHitResponse, RigidBody,
        ShapeCastConfig, SpatialQuery, SpatialQueryFilter,
    },
};
use bevy::ecs::system::SystemParam;
use bevy::{
    asset::{AssetPath, LoadState},
    gltf::prelude::GltfAssetLabel,
    input::mouse::MouseMotion,
    math::{DVec3, Mat4},
    prelude::*,
    world_serialization::{WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceReady},
};
use serde::Deserialize;

use crate::{
    camera::{CameraUpdateSet, FreeFlyCamera},
    config::{
        BodyType, ChunkFile, ComponentCatalog, RuntimeConfig, WorldGeneration, validate_chunk_file,
    },
    engine::AppMode,
    grid::GridSpec,
    terrain::TerrainChunkRoot,
    ui::MenuState,
    world::WorldOrigin,
};

#[derive(Component)]
struct PlayerCharacter;

#[derive(Component)]
struct PlayerCameraCrosshair;

#[derive(Component)]
struct ModelRigRoot {
    player: Entity,
    handle: Handle<WorldAsset>,
    instance_ready: bool,
    resolved: bool,
}

#[derive(Component)]
struct ProceduralRigRoot {
    player: Entity,
}

fn mark_authored_model_instance_ready(
    ready: On<WorldInstanceReady>,
    mut models: Query<&mut ModelRigRoot>,
) {
    if let Ok(mut model) = models.get_mut(ready.entity) {
        model.instance_ready = true;
        info!("Authored human GLB world instance is ready for skeleton binding.");
    }
}

#[derive(Component)]
struct RigBone {
    player: Entity,
    name: String,
    rest_transform: Transform,
}

#[derive(Component, Default)]
struct RootMotionIntent(Vec3);

#[derive(Component)]
struct AnimationClock {
    clip: String,
    phase: f32,
    reverse: bool,
    track_camera_aim: bool,
    body_yaw: f32,
    transition_from_clip: Option<String>,
    transition_from_phase: f32,
    transition_from_reverse: bool,
    transition_from_looping: bool,
    transition_from_root_motion_enabled: bool,
    transition_from_pose: HashMap<String, Transform>,
    transition_elapsed_s: f32,
    transition_from_root_velocity_local: Vec3,
    last_root_velocity_local: Vec3,
    looping: bool,
    root_motion_enabled: bool,
    active_action: Option<AnimationActionBinding>,
}

#[derive(Component, Default)]
struct PlayerMotion {
    vertical_speed: f32,
    aim_angles: Vec2,
    grounded: bool,
    fly_enabled: bool,
    fall_elapsed_s: f32,
    fall_animation_elapsed_s: f32,
    fall_animation_started: bool,
    jump_requested: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FallAnimationTransition {
    None,
    Started,
    Landed,
}

type PlayerControllerQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut Transform,
        &'static mut AnimationClock,
        &'static mut RootMotionIntent,
        &'static mut PlayerMotion,
        &'static mut LinearVelocity,
        &'static mut GravityScale,
    ),
    With<PlayerCharacter>,
>;

type PlayerMovementQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Collider,
        &'static mut Transform,
        &'static mut RootMotionIntent,
        &'static mut PlayerMotion,
        &'static mut LinearVelocity,
        &'static mut ConstantLinearAcceleration,
    ),
    With<PlayerCharacter>,
>;

#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnimationActionEvent {
    pub(crate) player: Entity,
    pub(crate) action: String,
    pub(crate) clip: String,
    pub(crate) status: AnimationActionEventStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimationActionEventStatus {
    Started,
    Completed,
    Interrupted,
}

#[derive(Resource, Clone, Debug)]
struct ControllerConfig {
    schema_version: u32,
    player: PlayerSettings,
    camera: FollowCameraSettings,
    crosshair: CrosshairSettings,
    model: ModelSettings,
    input: InputSettings,
    jump: JumpSettings,
    locomotion: LocomotionSettings,
    air_movement: AirMovementSettings,
    action_bindings: Vec<AnimationActionBinding>,
    excluded_actions: Vec<String>,
    root_motion: RootMotionSettings,
    head_aim: HeadAimSettings,
    bones: Vec<BoneDefinition>,
    visuals: Vec<VisualPartDefinition>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ControllerFile {
    schema_version: u32,
    player: PlayerSettings,
    camera: FollowCameraSettings,
    crosshair: CrosshairSettings,
    model: ModelSettings,
    input: InputSettings,
    jump: JumpSettings,
    locomotion: LocomotionSettings,
    air_movement: AirMovementSettings,
    action_bindings: Vec<AnimationActionBinding>,
    excluded_actions: Vec<String>,
    root_motion: RootMotionSettings,
    head_aim: HeadAimSettings,
    bones: Vec<BoneDefinition>,
    visuals: Vec<VisualPartDefinition>,
}

impl Default for ControllerFile {
    fn default() -> Self {
        let defaults = ControllerConfig::default();
        Self {
            schema_version: defaults.schema_version,
            player: defaults.player,
            camera: defaults.camera,
            crosshair: defaults.crosshair,
            model: defaults.model,
            input: defaults.input,
            jump: defaults.jump,
            locomotion: defaults.locomotion,
            air_movement: defaults.air_movement,
            action_bindings: defaults.action_bindings,
            excluded_actions: defaults.excluded_actions,
            root_motion: defaults.root_motion,
            head_aim: defaults.head_aim,
            bones: defaults.bones,
            visuals: defaults.visuals,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PlayerSettings {
    spawn_position_m: [f32; 3],
    capsule_radius_m: f32,
    capsule_height_m: f32,
    mass_kg: f32,
    turn_smoothing: f32,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            spawn_position_m: [0.0, 2.5, 0.0],
            capsule_radius_m: 0.32,
            capsule_height_m: 2.0,
            mass_kg: 70.0,
            turn_smoothing: 14.0,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FollowCameraSettings {
    shoulder_offset_m: f32,
    height_m: f32,
    distance_m: f32,
    target_height_m: f32,
    fov_degrees: f32,
    position_smoothing: f32,
}

impl Default for FollowCameraSettings {
    fn default() -> Self {
        Self {
            shoulder_offset_m: 0.42,
            height_m: 0.30,
            distance_m: 3.75,
            target_height_m: 1.35,
            fov_degrees: 76.0,
            position_smoothing: 12.0,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CrosshairSettings {
    size_px: f32,
    color_srgba: [f32; 4],
}

impl Default for CrosshairSettings {
    fn default() -> Self {
        Self {
            size_px: 5.0,
            color_srgba: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ModelSettings {
    enabled: bool,
    gltf_scene_path: String,
    use_procedural_fallback: bool,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gltf_scene_path: "models/entities/human/human.glb".to_owned(),
            use_procedural_fallback: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct InputSettings {
    forward: String,
    backward: String,
    left: String,
    right: String,
    run: String,
    jump: String,
    sneak: String,
    fly: String,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            forward: "w".to_owned(),
            backward: "s".to_owned(),
            left: "a".to_owned(),
            right: "d".to_owned(),
            run: "shift".to_owned(),
            jump: "space".to_owned(),
            sneak: "control".to_owned(),
            fly: "f".to_owned(),
        }
    }
}

const MIN_JUMP_IMPULSE_N_S: f32 = 0.01;
const MAX_JUMP_IMPULSE_N_S: f32 = 10_000.0;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct JumpSettings {
    clip: String,
    impulse_n_s: f32,
}

impl Default for JumpSettings {
    fn default() -> Self {
        Self {
            clip: "jump".to_owned(),
            impulse_n_s: 840.0,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LocomotionSettings {
    idle_clip: String,
    walk_clip: String,
    run_clip: String,
    sneak_idle_clip: String,
    sneak_clip: String,
    idle_tracks_camera_aim: bool,
    transition_duration_s: f32,
    direction_deadzone: f32,
    sectors: Vec<DirectionSectorDefinition>,
    walk_sectors: BTreeMap<String, MovementRule>,
    run_sectors: BTreeMap<String, MovementRule>,
    sneak_sectors: BTreeMap<String, MovementRule>,
    fly_sectors: BTreeMap<String, MovementRule>,
}

impl Default for LocomotionSettings {
    fn default() -> Self {
        Self {
            idle_clip: "idle".to_owned(),
            walk_clip: "walk".to_owned(),
            run_clip: "run".to_owned(),
            sneak_idle_clip: "kneel".to_owned(),
            sneak_clip: "sneak".to_owned(),
            idle_tracks_camera_aim: true,
            transition_duration_s: 0.18,
            direction_deadzone: 0.15,
            sectors: default_direction_sectors(),
            walk_sectors: default_walk_rules(),
            run_sectors: default_run_rules(),
            sneak_sectors: default_sneak_rules(),
            fly_sectors: default_fly_rules(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct AirMovementSettings {
    fall_clip: String,
    landing_clip: String,
    fly_idle_clip: String,
    fly_forward_clip: String,
    fly_backward_clip: String,
    fly_sprint_clip: String,
    fall_start_delay_s: f32,
    landing_min_fall_animation_s: f32,
    fly_horizontal_speed_m_s: f32,
    fly_sprint_speed_multiplier: f32,
    fly_vertical_speed_m_s: f32,
    ground_probe_distance_m: f32,
    ground_max_angle_degrees: f32,
}

impl Default for AirMovementSettings {
    fn default() -> Self {
        Self {
            fall_clip: "fall".to_owned(),
            landing_clip: "landing".to_owned(),
            fly_idle_clip: "creative_idle".to_owned(),
            fly_forward_clip: "creative_fly_forward".to_owned(),
            fly_backward_clip: "creative_fly_backward".to_owned(),
            fly_sprint_clip: "fly".to_owned(),
            fall_start_delay_s: 0.0,
            landing_min_fall_animation_s: 1.0,
            fly_horizontal_speed_m_s: 6.0,
            fly_sprint_speed_multiplier: 1.5,
            fly_vertical_speed_m_s: 4.0,
            ground_probe_distance_m: 0.08,
            ground_max_angle_degrees: 48.0,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnimationActionBinding {
    name: String,
    clip: String,
    key: String,
    priority: u8,
    interruptible: bool,
    apply_root_motion: bool,
    track_camera_aim: bool,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct MovementRule {
    reverse_playback: bool,
    face_opposite_travel: bool,
    track_camera_aim: bool,
}

impl Default for MovementRule {
    fn default() -> Self {
        Self {
            reverse_playback: false,
            face_opposite_travel: false,
            track_camera_aim: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectionSectorDefinition {
    name: String,
    direction: [f32; 2],
    half_angle_degrees: f32,
}

fn default_direction_sectors() -> Vec<DirectionSectorDefinition> {
    [
        ("forward", [0.0, 1.0]),
        ("forward_right", [1.0, 1.0]),
        ("right", [1.0, 0.0]),
        ("backward_right", [1.0, -1.0]),
        ("backward", [0.0, -1.0]),
        ("backward_left", [-1.0, -1.0]),
        ("left", [-1.0, 0.0]),
        ("forward_left", [-1.0, 1.0]),
    ]
    .into_iter()
    .map(|(name, direction)| DirectionSectorDefinition {
        name: name.to_owned(),
        direction,
        half_angle_degrees: 22.5,
    })
    .collect()
}

fn default_walk_rules() -> BTreeMap<String, MovementRule> {
    let rule = |reverse_playback, face_opposite_travel, track_camera_aim| MovementRule {
        reverse_playback,
        face_opposite_travel,
        track_camera_aim,
    };
    [
        ("forward", rule(false, false, true)),
        ("forward_right", rule(false, false, true)),
        ("right", rule(false, false, false)),
        ("backward_right", rule(true, true, true)),
        ("backward", rule(true, true, true)),
        ("backward_left", rule(true, true, true)),
        ("left", rule(false, false, false)),
        ("forward_left", rule(false, false, true)),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

fn default_sneak_rules() -> BTreeMap<String, MovementRule> {
    let rule = |reverse_playback, face_opposite_travel| MovementRule {
        reverse_playback,
        face_opposite_travel,
        track_camera_aim: true,
    };
    [
        ("forward", rule(false, false)),
        ("forward_right", rule(false, false)),
        ("right", rule(false, false)),
        ("backward_right", rule(true, true)),
        ("backward", rule(true, true)),
        ("backward_left", rule(true, true)),
        ("left", rule(false, false)),
        ("forward_left", rule(false, false)),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

fn default_fly_rules() -> BTreeMap<String, MovementRule> {
    // Cruise flight follows walk-sector facing and camera-aim policy. Its
    // dedicated backward clip must not inherit walk's reverse-time playback.
    default_walk_rules()
        .into_iter()
        .map(|(name, mut rule)| {
            rule.reverse_playback = false;
            (name, rule)
        })
        .collect()
}

fn default_run_rules() -> BTreeMap<String, MovementRule> {
    [
        "forward",
        "forward_right",
        "right",
        "backward_right",
        "backward",
        "backward_left",
        "left",
        "forward_left",
    ]
    .into_iter()
    .map(|name| {
        (
            name.to_owned(),
            MovementRule {
                reverse_playback: false,
                face_opposite_travel: false,
                track_camera_aim: matches!(name, "forward" | "forward_right" | "forward_left"),
            },
        )
    })
    .collect()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RootMotionSettings {
    root_bone: String,
    rig_space_rotation_degrees_xyz: [f32; 3],
    foot_bones: Vec<String>,
    foot_local_points: BTreeMap<String, [f32; 3]>,
    infer_for_clips: Vec<String>,
    forward_axis: [f32; 3],
    up_axis: [f32; 3],
    synthesize_in_place: bool,
    authored_root_threshold_m: f32,
    contact_height_m: f32,
    max_cycle_endpoint_error_m: f32,
    max_vertical_foot_speed_m_s: f32,
    min_forward_speed_m_s: f32,
    max_forward_speed_m_s: f32,
    min_stride_distance_m: f32,
    min_contact_samples: usize,
    max_velocity_coefficient_of_variation: f32,
}

impl Default for RootMotionSettings {
    fn default() -> Self {
        Self {
            root_bone: "Root".to_owned(),
            rig_space_rotation_degrees_xyz: [-90.0, 0.0, 0.0],
            foot_bones: vec!["Leg_L".to_owned(), "Leg_R".to_owned()],
            foot_local_points: [
                ("Leg_L".to_owned(), [0.0, 0.375, 0.0]),
                ("Leg_R".to_owned(), [0.0, 0.375, 0.0]),
            ]
            .into_iter()
            .collect(),
            infer_for_clips: vec!["walk".to_owned(), "run".to_owned(), "sneak".to_owned()],
            forward_axis: [0.0, 0.0, -1.0],
            up_axis: [0.0, 1.0, 0.0],
            synthesize_in_place: true,
            authored_root_threshold_m: 0.015,
            contact_height_m: 0.08,
            max_cycle_endpoint_error_m: 0.025,
            max_vertical_foot_speed_m_s: 2.3,
            min_forward_speed_m_s: 0.05,
            max_forward_speed_m_s: 4.5,
            min_stride_distance_m: 0.04,
            min_contact_samples: 2,
            max_velocity_coefficient_of_variation: 0.8,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct HeadAimSettings {
    max_yaw_degrees: f32,
    max_pitch_up_degrees: f32,
    max_pitch_down_degrees: f32,
    smoothing: f32,
    yaw_axis: [f32; 3],
    pitch_axis: [f32; 3],
    bones: Vec<BoneAimWeight>,
}

impl Default for HeadAimSettings {
    fn default() -> Self {
        Self {
            max_yaw_degrees: 70.0,
            max_pitch_up_degrees: 35.0,
            max_pitch_down_degrees: 45.0,
            smoothing: 12.0,
            yaw_axis: [0.0, 1.0, 0.0],
            pitch_axis: [1.0, 0.0, 0.0],
            bones: vec![
                BoneAimWeight {
                    name: "Torso".to_owned(),
                    weight: 0.12,
                },
                BoneAimWeight {
                    name: "Chest".to_owned(),
                    weight: 0.28,
                },
                BoneAimWeight {
                    name: "Head".to_owned(),
                    weight: 0.60,
                },
            ],
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoneAimWeight {
    name: String,
    weight: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoneDefinition {
    name: String,
    parent: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PrimitiveShape {
    Cuboid,
    Sphere,
    Capsule,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VisualPartDefinition {
    name: String,
    bone: String,
    shape: PrimitiveShape,
    dimensions_m: [f32; 3],
    offset_m: [f32; 3],
    color_srgba: [f32; 4],
}

impl Default for ControllerConfig {
    fn default() -> Self {
        let bones = vec![
            bone("Root", None),
            bone("Torso", Some("Root")),
            bone("Chest", Some("Torso")),
            bone("Head", Some("Chest")),
            bone("Thigh_R", Some("Root")),
            bone("Leg_R", Some("Thigh_R")),
            bone("Knee_R", Some("Thigh_R")),
            bone("Thigh_L", Some("Root")),
            bone("Leg_L", Some("Thigh_L")),
            bone("Knee_L", Some("Thigh_L")),
            bone("Shoulder_R", Some("Chest")),
            bone("Arm_R", Some("Shoulder_R")),
            bone("Elbow_R", Some("Arm_R")),
            bone("Hand_R", Some("Arm_R")),
            bone("Tool_R", Some("Hand_R")),
            bone("Shoulder_L", Some("Chest")),
            bone("Arm_L", Some("Shoulder_L")),
            bone("Elbow_L", Some("Arm_L")),
            bone("Hand_L", Some("Arm_L")),
            bone("Tool_L", Some("Hand_L")),
        ];
        let visuals = vec![
            visual(
                "pelvis",
                "Root",
                PrimitiveShape::Cuboid,
                [0.32, 0.22, 0.20],
                [0.0, 0.0, 0.0],
                [0.12, 0.18, 0.24, 1.0],
            ),
            visual(
                "torso",
                "Torso",
                PrimitiveShape::Capsule,
                [0.16, 0.28, 0.16],
                [0.0, 0.16, 0.0],
                [0.18, 0.30, 0.42, 1.0],
            ),
            visual(
                "chest",
                "Chest",
                PrimitiveShape::Capsule,
                [0.18, 0.24, 0.17],
                [0.0, 0.12, 0.0],
                [0.18, 0.30, 0.42, 1.0],
            ),
            visual(
                "head",
                "Head",
                PrimitiveShape::Sphere,
                [0.14, 0.14, 0.14],
                [0.0, 0.12, 0.0],
                [0.72, 0.60, 0.48, 1.0],
            ),
            visual(
                "upper_arm_r",
                "Arm_R",
                PrimitiveShape::Capsule,
                [0.075, 0.23, 0.075],
                [0.0, 0.12, 0.0],
                [0.18, 0.30, 0.42, 1.0],
            ),
            visual(
                "forearm_r",
                "Elbow_R",
                PrimitiveShape::Capsule,
                [0.065, 0.22, 0.065],
                [0.0, 0.11, 0.0],
                [0.72, 0.60, 0.48, 1.0],
            ),
            visual(
                "upper_arm_l",
                "Arm_L",
                PrimitiveShape::Capsule,
                [0.075, 0.23, 0.075],
                [0.0, 0.12, 0.0],
                [0.18, 0.30, 0.42, 1.0],
            ),
            visual(
                "forearm_l",
                "Elbow_L",
                PrimitiveShape::Capsule,
                [0.065, 0.22, 0.065],
                [0.0, 0.11, 0.0],
                [0.72, 0.60, 0.48, 1.0],
            ),
            visual(
                "thigh_r",
                "Thigh_R",
                PrimitiveShape::Capsule,
                [0.09, 0.25, 0.09],
                [0.0, -0.12, 0.0],
                [0.12, 0.18, 0.24, 1.0],
            ),
            visual(
                "shin_r",
                "Leg_R",
                PrimitiveShape::Capsule,
                [0.07, 0.23, 0.07],
                [0.0, 0.11, 0.0],
                [0.12, 0.18, 0.24, 1.0],
            ),
            visual(
                "thigh_l",
                "Thigh_L",
                PrimitiveShape::Capsule,
                [0.09, 0.25, 0.09],
                [0.0, -0.12, 0.0],
                [0.12, 0.18, 0.24, 1.0],
            ),
            visual(
                "shin_l",
                "Leg_L",
                PrimitiveShape::Capsule,
                [0.07, 0.23, 0.07],
                [0.0, 0.11, 0.0],
                [0.12, 0.18, 0.24, 1.0],
            ),
        ];
        Self {
            schema_version: 1,
            player: PlayerSettings::default(),
            camera: FollowCameraSettings::default(),
            crosshair: CrosshairSettings::default(),
            model: ModelSettings::default(),
            input: InputSettings::default(),
            jump: JumpSettings::default(),
            locomotion: LocomotionSettings::default(),
            air_movement: AirMovementSettings::default(),
            action_bindings: Vec::new(),
            excluded_actions: Vec::new(),
            root_motion: RootMotionSettings::default(),
            head_aim: HeadAimSettings::default(),
            bones,
            visuals,
        }
    }
}

fn bone(name: &str, parent: Option<&str>) -> BoneDefinition {
    BoneDefinition {
        name: name.to_owned(),
        parent: parent.map(str::to_owned),
    }
}

fn visual(
    name: &str,
    bone: &str,
    shape: PrimitiveShape,
    dimensions_m: [f32; 3],
    offset_m: [f32; 3],
    color_srgba: [f32; 4],
) -> VisualPartDefinition {
    VisualPartDefinition {
        name: name.to_owned(),
        bone: bone.to_owned(),
        shape,
        dimensions_m,
        offset_m,
        color_srgba,
    }
}

impl ControllerConfig {
    fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("controller.json");
        let content = anyhow::Context::with_context(fs::read_to_string(&path), || {
            format!("could not read '{}'", path.display())
        })?;
        let file: ControllerFile =
            anyhow::Context::with_context(serde_json::from_str(&content), || {
                format!("invalid controller configuration '{}'", path.display())
            })?;
        let config = Self {
            schema_version: file.schema_version,
            player: file.player,
            camera: file.camera,
            crosshair: file.crosshair,
            model: file.model,
            input: file.input,
            jump: file.jump,
            locomotion: file.locomotion,
            air_movement: file.air_movement,
            action_bindings: file.action_bindings,
            excluded_actions: file.excluded_actions,
            root_motion: file.root_motion,
            head_aim: file.head_aim,
            bones: file.bones,
            visuals: file.visuals,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1,
            "unsupported human controller schema version {}",
            self.schema_version
        );
        ensure!(
            self.player.spawn_position_m.iter().all(|v| v.is_finite())
                && self.player.capsule_radius_m.is_finite()
                && (0.05..=1.0).contains(&self.player.capsule_radius_m)
                && self.player.capsule_height_m.is_finite()
                && self.player.capsule_height_m > self.player.capsule_radius_m * 2.0
                && self.player.mass_kg.is_finite()
                && (1.0..=1_000.0).contains(&self.player.mass_kg)
                && self.player.turn_smoothing.is_finite()
                && self.player.turn_smoothing > 0.0,
            "player dimensions, spawn position, and turn smoothing are invalid"
        );
        ensure!(
            self.camera.shoulder_offset_m.is_finite()
                && self.camera.height_m.is_finite()
                && self.camera.distance_m.is_finite()
                && self.camera.distance_m > 0.1
                && self.camera.target_height_m.is_finite()
                && self.camera.fov_degrees.is_finite()
                && (40.0..=110.0).contains(&self.camera.fov_degrees)
                && self.camera.position_smoothing.is_finite()
                && self.camera.position_smoothing > 0.0,
            "camera settings are invalid"
        );
        ensure!(
            self.model.gltf_scene_path.ends_with(".glb")
                && !self.model.gltf_scene_path.starts_with('/')
                && !self
                    .model
                    .gltf_scene_path
                    .split('/')
                    .any(|part| part == "..")
                && !self.model.gltf_scene_path.trim().is_empty(),
            "model.gltf_scene_path must be a relative .glb path inside the assets directory"
        );
        ensure!(
            self.crosshair.size_px.is_finite()
                && (1.0..=20.0).contains(&self.crosshair.size_px)
                && self
                    .crosshair
                    .color_srgba
                    .iter()
                    .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "crosshair size and color are invalid"
        );
        ensure!(
            self.locomotion.direction_deadzone.is_finite()
                && (0.0..1.0).contains(&self.locomotion.direction_deadzone)
                && self.locomotion.transition_duration_s.is_finite()
                && (0.0..=1.0).contains(&self.locomotion.transition_duration_s)
                && !self.locomotion.sectors.is_empty(),
            "locomotion direction deadzone, transition duration, or sector table is invalid"
        );
        let mut sector_names = HashSet::new();
        for sector in &self.locomotion.sectors {
            let direction = Vec2::from_array(sector.direction);
            ensure!(
                !sector.name.trim().is_empty()
                    && sector_names.insert(sector.name.as_str())
                    && direction.is_finite()
                    && direction.length_squared() > 0.9
                    && sector.half_angle_degrees.is_finite()
                    && (1.0..=90.0).contains(&sector.half_angle_degrees),
                "invalid or duplicate direction sector '{}'",
                sector.name
            );
            ensure!(
                self.locomotion.walk_sectors.contains_key(&sector.name)
                    && self.locomotion.run_sectors.contains_key(&sector.name)
                    && self.locomotion.sneak_sectors.contains_key(&sector.name)
                    && self.locomotion.fly_sectors.contains_key(&sector.name),
                "direction sector '{}' must have walk, run, sneak, and fly policies",
                sector.name
            );
        }
        ensure!(
            self.locomotion
                .walk_sectors
                .keys()
                .all(|name| sector_names.contains(name.as_str()))
                && self
                    .locomotion
                    .run_sectors
                    .keys()
                    .all(|name| sector_names.contains(name.as_str()))
                && self
                    .locomotion
                    .sneak_sectors
                    .keys()
                    .all(|name| sector_names.contains(name.as_str()))
                && self
                    .locomotion
                    .fly_sectors
                    .keys()
                    .all(|name| sector_names.contains(name.as_str())),
            "walk_sectors, run_sectors, sneak_sectors, and fly_sectors cannot define policies for unknown direction sectors"
        );
        ensure!(
            !self.input.forward.trim().is_empty()
                && !self.input.backward.trim().is_empty()
                && !self.input.left.trim().is_empty()
                && !self.input.right.trim().is_empty()
                && !self.input.run.trim().is_empty()
                && !self.input.jump.trim().is_empty()
                && !self.input.sneak.trim().is_empty()
                && !self.input.fly.trim().is_empty(),
            "input key bindings cannot be empty"
        );

        let movement_key_names = [
            &self.input.forward,
            &self.input.backward,
            &self.input.left,
            &self.input.right,
            &self.input.run,
            &self.input.jump,
            &self.input.sneak,
            &self.input.fly,
        ];
        ensure!(
            movement_key_names
                .iter()
                .all(|key| !movement_key_codes(key).is_empty()),
            "input key bindings contain an unsupported key"
        );
        let movement_key_count = movement_key_names
            .iter()
            .map(|key| movement_key_codes(key).len())
            .sum::<usize>();
        let movement_keys = movement_key_names
            .iter()
            .flat_map(|key| movement_key_codes(key))
            .collect::<HashSet<_>>();
        ensure!(
            movement_keys.len() == movement_key_count,
            "input key bindings must not share keys"
        );
        let mut action_names = HashSet::new();
        let mut action_keys = HashSet::new();
        for action in &self.action_bindings {
            ensure!(
                !action.name.trim().is_empty() && action_names.insert(action.name.as_str()),
                "animation action names must be non-empty and unique ('{}')",
                action.name
            );
            ensure!(
                !action.clip.trim().is_empty()
                    && action.clip != self.locomotion.idle_clip
                    && action.clip != self.locomotion.walk_clip
                    && action.clip != self.locomotion.run_clip
                    && action.clip != self.locomotion.sneak_idle_clip
                    && action.clip != self.locomotion.sneak_clip,
                "animation action '{}' must reference a non-locomotion clip",
                action.name
            );
            ensure!(
                !self
                    .excluded_actions
                    .iter()
                    .any(|excluded| excluded == &action.clip),
                "animation action '{}' references excluded clip '{}'",
                action.name,
                action.clip
            );
            let key = action_key_code(&action.key).ok_or_else(|| {
                anyhow::anyhow!(
                    "animation action '{}' uses unsupported key '{}'",
                    action.name,
                    action.key
                )
            })?;
            ensure!(
                action_keys.insert(key),
                "animation action key '{}' is assigned more than once",
                action.key
            );
            ensure!(
                !movement_keys.contains(&key),
                "animation action '{}' cannot share a key with a movement binding",
                action.name
            );
        }
        ensure!(
            !self.locomotion.idle_clip.trim().is_empty()
                && !self.locomotion.walk_clip.trim().is_empty()
                && !self.locomotion.run_clip.trim().is_empty()
                && !self.locomotion.sneak_idle_clip.trim().is_empty()
                && !self.locomotion.sneak_clip.trim().is_empty(),
            "locomotion clip names cannot be empty"
        );
        ensure!(
            !self.jump.clip.trim().is_empty()
                && self.jump.impulse_n_s.is_finite()
                && (MIN_JUMP_IMPULSE_N_S..=MAX_JUMP_IMPULSE_N_S).contains(&self.jump.impulse_n_s),
            "jump clip and impulse must be valid"
        );
        let air_clip_names = [
            self.air_movement.fall_clip.as_str(),
            self.air_movement.landing_clip.as_str(),
            self.air_movement.fly_idle_clip.as_str(),
            self.air_movement.fly_forward_clip.as_str(),
            self.air_movement.fly_backward_clip.as_str(),
            self.air_movement.fly_sprint_clip.as_str(),
        ];
        let mut unique_air_clip_names = HashSet::new();
        ensure!(
            air_clip_names
                .iter()
                .all(|name| { !name.trim().is_empty() && unique_air_clip_names.insert(*name) })
                && self.air_movement.fall_start_delay_s.is_finite()
                && self.air_movement.fall_start_delay_s >= 0.0
                && self.air_movement.landing_min_fall_animation_s.is_finite()
                && self.air_movement.landing_min_fall_animation_s > 0.0
                && self.air_movement.fly_horizontal_speed_m_s.is_finite()
                && self.air_movement.fly_horizontal_speed_m_s > 0.0
                && self.air_movement.fly_sprint_speed_multiplier.is_finite()
                && (1.01..=4.0).contains(&self.air_movement.fly_sprint_speed_multiplier)
                && self.air_movement.fly_vertical_speed_m_s.is_finite()
                && self.air_movement.fly_vertical_speed_m_s > 0.0
                && self.air_movement.ground_probe_distance_m.is_finite()
                && (0.01..=0.5).contains(&self.air_movement.ground_probe_distance_m)
                && self.air_movement.ground_max_angle_degrees.is_finite()
                && (1.0..=89.0).contains(&self.air_movement.ground_max_angle_degrees),
            "air movement clips, thresholds, speeds and ground probe settings are invalid"
        );
        ensure!(
            air_clip_names.iter().all(|name| {
                ![
                    self.locomotion.idle_clip.as_str(),
                    self.locomotion.walk_clip.as_str(),
                    self.locomotion.run_clip.as_str(),
                    self.locomotion.sneak_idle_clip.as_str(),
                    self.locomotion.sneak_clip.as_str(),
                ]
                .contains(name)
            }),
            "air movement clips must be distinct from locomotion clips"
        );
        ensure!(
            !air_clip_names.contains(&self.jump.clip.as_str())
                && ![
                    self.locomotion.idle_clip.as_str(),
                    self.locomotion.walk_clip.as_str(),
                    self.locomotion.run_clip.as_str(),
                    self.locomotion.sneak_idle_clip.as_str(),
                    self.locomotion.sneak_clip.as_str(),
                ]
                .contains(&self.jump.clip.as_str()),
            "jump clip must be distinct from all locomotion and air movement clips"
        );
        let required_clip_names = [
            self.jump.clip.as_str(),
            self.locomotion.idle_clip.as_str(),
            self.locomotion.walk_clip.as_str(),
            self.locomotion.run_clip.as_str(),
            self.locomotion.sneak_idle_clip.as_str(),
            self.locomotion.sneak_clip.as_str(),
            self.air_movement.fall_clip.as_str(),
            self.air_movement.landing_clip.as_str(),
            self.air_movement.fly_idle_clip.as_str(),
            self.air_movement.fly_forward_clip.as_str(),
            self.air_movement.fly_backward_clip.as_str(),
            self.air_movement.fly_sprint_clip.as_str(),
        ];
        let mut excluded_action_names = HashSet::new();
        for excluded_action in &self.excluded_actions {
            ensure!(
                !excluded_action.trim().is_empty()
                    && excluded_action.trim() == excluded_action.as_str()
                    && excluded_action_names.insert(excluded_action.as_str()),
                "excluded human action names must be non-empty, trimmed, and unique ('{}')",
                excluded_action
            );
            ensure!(
                !required_clip_names.contains(&excluded_action.as_str()),
                "required human movement clip '{}' cannot be excluded",
                excluded_action
            );
            ensure!(
                self.action_bindings
                    .iter()
                    .all(|binding| binding.clip != *excluded_action),
                "excluded human action '{}' cannot be used by an action binding",
                excluded_action
            );
        }
        ensure!(
            self.head_aim.max_yaw_degrees.is_finite()
                && (0.0..=180.0).contains(&self.head_aim.max_yaw_degrees)
                && self.head_aim.max_pitch_up_degrees.is_finite()
                && (0.0..=89.0).contains(&self.head_aim.max_pitch_up_degrees)
                && self.head_aim.max_pitch_down_degrees.is_finite()
                && (0.0..=89.0).contains(&self.head_aim.max_pitch_down_degrees)
                && self.head_aim.smoothing.is_finite()
                && self.head_aim.smoothing > 0.0,
            "head_aim limits and smoothing are invalid"
        );
        let yaw_axis = Vec3::from_array(self.head_aim.yaw_axis);
        let pitch_axis = Vec3::from_array(self.head_aim.pitch_axis);
        ensure!(
            yaw_axis.is_finite()
                && pitch_axis.is_finite()
                && yaw_axis.length_squared() > 0.9
                && pitch_axis.length_squared() > 0.9
                && yaw_axis.normalize().dot(pitch_axis.normalize()).abs() < 0.01,
            "head_aim yaw and pitch axes must be non-zero and perpendicular"
        );
        let forward = Vec3::from_array(self.root_motion.forward_axis);
        let up = Vec3::from_array(self.root_motion.up_axis);
        ensure!(
            forward.is_finite()
                && up.is_finite()
                && forward.length_squared() > 0.9
                && up.length_squared() > 0.9
                && forward.normalize().dot(up.normalize()).abs() < 0.01,
            "root_motion.forward_axis and up_axis must be finite, normalized-compatible, and perpendicular"
        );
        ensure!(
            self.root_motion.authored_root_threshold_m.is_finite()
                && self.root_motion.authored_root_threshold_m >= 0.0
                && self.root_motion.contact_height_m.is_finite()
                && self.root_motion.contact_height_m > 0.0
                && self.root_motion.max_cycle_endpoint_error_m.is_finite()
                && self.root_motion.max_cycle_endpoint_error_m > 0.0
                && self.root_motion.max_vertical_foot_speed_m_s.is_finite()
                && self.root_motion.max_vertical_foot_speed_m_s > 0.0
                && self.root_motion.min_forward_speed_m_s.is_finite()
                && self.root_motion.min_forward_speed_m_s > 0.0
                && self.root_motion.max_forward_speed_m_s.is_finite()
                && self.root_motion.max_forward_speed_m_s > self.root_motion.min_forward_speed_m_s
                && self.root_motion.min_stride_distance_m.is_finite()
                && self.root_motion.min_stride_distance_m > 0.0
                && self.root_motion.min_contact_samples >= 2
                && !self.root_motion.foot_bones.is_empty()
                && self
                    .root_motion
                    .infer_for_clips
                    .iter()
                    .all(|name| !name.trim().is_empty())
                && self
                    .root_motion
                    .max_velocity_coefficient_of_variation
                    .is_finite()
                && self.root_motion.max_velocity_coefficient_of_variation > 0.0,
            "root_motion confidence thresholds are invalid"
        );

        let mut bone_names = HashSet::new();
        for bone in &self.bones {
            ensure!(
                !bone.name.trim().is_empty(),
                "skeleton bone names cannot be empty"
            );
            ensure!(
                bone_names.insert(bone.name.as_str()),
                "duplicate skeleton bone '{}'",
                bone.name
            );
        }
        ensure!(
            bone_names.contains(self.root_motion.root_bone.as_str()),
            "root_motion.root_bone '{}' is not declared in bones",
            self.root_motion.root_bone
        );
        for bone in &self.bones {
            if let Some(parent) = &bone.parent {
                ensure!(
                    bone_names.contains(parent.as_str()),
                    "bone '{}' references missing parent '{}'",
                    bone.name,
                    parent
                );
            }
        }

        // Every configured bone must belong to one acyclic hierarchy rooted at root_bone.
        // Besides rejecting malformed rigs early, this keeps recursive bind-pose evaluation
        // from reaching a cycle or silently treating a disconnected subtree as another root.
        let root_name = self.root_motion.root_bone.as_str();
        let parent_by_name = self
            .bones
            .iter()
            .map(|bone| (bone.name.as_str(), bone.parent.as_deref()))
            .collect::<HashMap<_, _>>();
        ensure!(
            parent_by_name
                .get(root_name)
                .is_some_and(|parent| parent.is_none()),
            "root_motion.root_bone '{}' must be the root of the configured bone hierarchy",
            root_name
        );
        for bone in &self.bones {
            let mut current = bone.name.as_str();
            let mut visited = HashSet::new();
            loop {
                ensure!(
                    visited.insert(current),
                    "bone hierarchy contains a cycle involving '{}'",
                    current
                );
                if current == root_name {
                    break;
                }
                current = parent_by_name
                    .get(current)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "bone '{}' is not connected to configured root '{}'",
                            bone.name,
                            root_name
                        )
                    })?;
            }
        }

        ensure!(
            self.root_motion.foot_local_points.len() == self.root_motion.foot_bones.len(),
            "root_motion.foot_local_points must contain exactly one endpoint for each foot bone"
        );
        for name in &self.root_motion.foot_bones {
            ensure!(
                bone_names.contains(name.as_str()),
                "root_motion foot bone '{}' is not declared in bones",
                name
            );
            let point = self
                .root_motion
                .foot_local_points
                .get(name)
                .ok_or_else(|| {
                    anyhow::anyhow!("root_motion.foot_local_points is missing '{}'", name)
                })?;
            ensure!(
                point.iter().all(|value| value.is_finite()),
                "root_motion foot endpoint for '{}' contains a non-finite coordinate",
                name
            );
        }
        ensure!(
            self.root_motion
                .foot_local_points
                .keys()
                .all(|name| self.root_motion.foot_bones.contains(name)),
            "root_motion.foot_local_points contains an endpoint for an unconfigured foot bone"
        );
        for aim in &self.head_aim.bones {
            ensure!(
                bone_names.contains(aim.name.as_str()),
                "head_aim bone '{}' is not declared in bones",
                aim.name
            );
            ensure!(
                aim.weight.is_finite() && (0.0..=1.0).contains(&aim.weight),
                "head_aim weight for '{}' must be in [0, 1]",
                aim.name
            );
        }
        for visual in &self.visuals {
            ensure!(
                bone_names.contains(visual.bone.as_str()),
                "visual '{}' references missing bone '{}'",
                visual.name,
                visual.bone
            );
            ensure!(
                visual
                    .dimensions_m
                    .iter()
                    .all(|v| v.is_finite() && *v > 0.0)
                    && visual.offset_m.iter().all(|v| v.is_finite())
                    && visual
                        .color_srgba
                        .iter()
                        .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
                "visual '{}' has invalid dimensions, offset, or color",
                visual.name
            );
        }
        // Parent-cycle validation prevents recursive hierarchy evaluation from looping.
        let parents: HashMap<&str, Option<&str>> = self
            .bones
            .iter()
            .map(|bone| (bone.name.as_str(), bone.parent.as_deref()))
            .collect();
        let roots = self
            .bones
            .iter()
            .filter(|bone| bone.parent.is_none())
            .collect::<Vec<_>>();
        ensure!(
            roots.len() == 1 && roots[0].name == self.root_motion.root_bone,
            "the configured root bone must be the single hierarchy root"
        );
        for bone in &self.bones {
            let mut seen = HashSet::new();
            let mut current = Some(bone.name.as_str());
            while let Some(name) = current {
                ensure!(
                    seen.insert(name),
                    "skeleton hierarchy contains a cycle at '{}'",
                    name
                );
                current = parents.get(name).copied().flatten();
            }
        }
        for foot_name in &self.root_motion.foot_bones {
            let mut current = Some(foot_name.as_str());
            let mut descends_from_root = false;
            while let Some(name) = current {
                if name == self.root_motion.root_bone {
                    descends_from_root = true;
                    break;
                }
                current = parents.get(name).copied().flatten();
            }
            ensure!(
                descends_from_root,
                "root-motion foot bone '{}' must descend from '{}'",
                foot_name,
                self.root_motion.root_bone
            );
        }
        let aim_weight_sum = self
            .head_aim
            .bones
            .iter()
            .map(|bone| bone.weight)
            .sum::<f32>();
        ensure!(
            !self.head_aim.bones.is_empty() && aim_weight_sum > 0.0 && aim_weight_sum <= 1.0001,
            "head_aim bone weights must have a non-zero total no greater than 1"
        );
        Ok(())
    }
}

#[derive(Resource, Default)]
struct AnimationLibrary {
    clips: HashMap<String, AnimationClip>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootMotionSource {
    Stationary,
    Authored,
    FootContacts,
}

#[derive(Clone, Debug)]
struct AnimationClip {
    duration: f32,
    tracks: HashMap<String, AnimationTrack>,
    root_motion: RootMotionCurve,
}

#[derive(Clone, Debug)]
struct AnimationTrack {
    times: Vec<f32>,
    transforms: Vec<[f32; 16]>,
}

#[derive(Clone, Debug)]
struct RootMotionCurve {
    duration: f32,
    times: Vec<f32>,
    positions: Vec<Vec3>,
    cycle_delta: Vec3,
    source: RootMotionSource,
}

impl RootMotionCurve {
    fn stationary(duration: f32) -> Self {
        let duration = duration.max(0.001);
        Self {
            duration,
            times: vec![0.0, duration],
            positions: vec![Vec3::ZERO, Vec3::ZERO],
            cycle_delta: Vec3::ZERO,
            source: RootMotionSource::Stationary,
        }
    }

    fn position_at(&self, unwrapped_time: f32) -> Vec3 {
        if self.duration <= 0.0 || self.times.len() < 2 {
            return Vec3::ZERO;
        }
        let cycles = (unwrapped_time / self.duration).floor();
        let phase = unwrapped_time.rem_euclid(self.duration);
        let phase_position = self.sample_phase(phase);
        phase_position + self.cycle_delta * cycles
    }

    fn position_at_once(&self, phase: f32) -> Vec3 {
        if !phase.is_finite() || self.duration <= 0.0 || self.times.len() < 2 {
            return Vec3::ZERO;
        }
        self.sample_phase(phase.clamp(0.0, self.duration))
    }

    fn delta_once(&self, from: f32, to: f32) -> Vec3 {
        self.position_at_once(to) - self.position_at_once(from)
    }

    fn sample_phase(&self, phase: f32) -> Vec3 {
        if phase <= self.times[0] {
            return self.positions[0];
        }
        if phase >= self.times[self.times.len() - 1] {
            return *self.positions.last().unwrap_or(&Vec3::ZERO);
        }
        let upper = self
            .times
            .partition_point(|time| *time < phase)
            .min(self.times.len() - 1);
        let lower = upper.saturating_sub(1);
        let span = (self.times[upper] - self.times[lower]).max(f32::EPSILON);
        let t = ((phase - self.times[lower]) / span).clamp(0.0, 1.0);
        self.positions[lower].lerp(self.positions[upper], t)
    }

    fn delta(&self, from: f32, to: f32) -> Vec3 {
        self.position_at(to) - self.position_at(from)
    }
}

#[derive(Deserialize)]
struct ActionFile {
    animation: Vec<ActionTrackFile>,
}

#[derive(Deserialize)]
struct ActionTrackFile {
    name: String,
    time: Vec<f32>,
    transform: Vec<[f32; 16]>,
}

impl AnimationLibrary {
    fn load(actions_directory: &Path, config: &ControllerConfig) -> Result<Self> {
        let mut files = Vec::new();
        anyhow::Context::with_context(collect_json_files(actions_directory, &mut files), || {
            format!(
                "could not discover animation JSONs in '{}'",
                actions_directory.display()
            )
        })?;
        files.sort();

        let mut discovered_clip_names = HashSet::new();
        let mut library = Self::default();
        for path in files {
            let name = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned();
            ensure!(
                !name.trim().is_empty() && discovered_clip_names.insert(name.clone()),
                "multiple action JSON files resolve to clip name '{}' (filename stems must be globally unique)",
                name
            );
            if config.excluded_actions.contains(&name) {
                info!(
                    "Ignoring excluded human action '{}' (source file retained).",
                    name
                );
                continue;
            }
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(error) => {
                    warn!("Skipping animation '{}': {error}", path.display());
                    continue;
                }
            };
            let action: ActionFile = match serde_json::from_str(&content) {
                Ok(action) => action,
                Err(error) => {
                    warn!("Skipping malformed animation '{}': {error}", path.display());
                    continue;
                }
            };
            let mut tracks = HashMap::new();
            let mut duration = 0.0_f32;
            for track in action.animation {
                if track.name.trim().is_empty()
                    || track.time.is_empty()
                    || track.time.len() != track.transform.len()
                    || !track.time.iter().all(|t| t.is_finite())
                    || !track.time.windows(2).all(|w| w[0] < w[1])
                    || !track.transform.iter().flatten().all(|v| v.is_finite())
                {
                    warn!(
                        "Skipping invalid track '{}' in '{}'",
                        track.name,
                        path.display()
                    );
                    continue;
                }
                ensure!(
                    !tracks.contains_key(&track.name),
                    "animation '{}' contains duplicate bone track '{}'",
                    path.display(),
                    track.name
                );
                duration = duration.max(*track.time.last().unwrap_or(&0.0));
                tracks.insert(
                    track.name.clone(),
                    AnimationTrack {
                        times: track.time,
                        transforms: track.transform,
                    },
                );
            }
            if tracks.is_empty() || duration <= 0.0 {
                warn!(
                    "Skipping animation '{}' because it has no valid tracks",
                    path.display()
                );
                continue;
            }

            let mut clip = AnimationClip {
                duration,
                tracks,
                root_motion: RootMotionCurve::stationary(duration),
            };
            clip.root_motion = build_root_motion(&clip, config, &name);
            info!(
                "Loaded human action '{}' ({:.3}s, {} tracks, root motion: {:?}, {:.3}m/cycle)",
                name,
                clip.duration,
                clip.tracks.len(),
                clip.root_motion.source,
                clip.root_motion.cycle_delta.length()
            );
            library.clips.insert(name, clip);
        }
        ensure!(
            !library.clips.is_empty(),
            "no valid human action JSON files were found in '{}'",
            actions_directory.display()
        );
        Ok(library)
    }
}

fn validate_required_movement_assets(
    config: &ControllerConfig,
    library: &AnimationLibrary,
) -> Result<()> {
    for required_clip in [
        &config.jump.clip,
        &config.locomotion.idle_clip,
        &config.locomotion.walk_clip,
        &config.locomotion.run_clip,
        &config.locomotion.sneak_idle_clip,
        &config.locomotion.sneak_clip,
        &config.air_movement.fall_clip,
        &config.air_movement.landing_clip,
        &config.air_movement.fly_idle_clip,
        &config.air_movement.fly_forward_clip,
        &config.air_movement.fly_backward_clip,
        &config.air_movement.fly_sprint_clip,
    ] {
        ensure!(
            library.clips.contains_key(required_clip),
            "required human movement clip '{}' was not loaded",
            required_clip
        );
    }
    Ok(())
}

fn validate_action_assets(config: &ControllerConfig, library: &AnimationLibrary) -> Result<()> {
    for action in &config.action_bindings {
        let clip = library.clips.get(&action.clip).ok_or_else(|| {
            anyhow::anyhow!(
                "animation action '{}' references unloaded clip '{}'",
                action.name,
                action.clip
            )
        })?;
        ensure!(
            !action.apply_root_motion || clip.root_motion.source == RootMotionSource::Authored,
            "animation action '{}' requests root motion, but clip '{}' has no authored horizontal root displacement",
            action.name,
            action.clip
        );
    }
    Ok(())
}

fn collect_json_files(directory: &Path, result: &mut Vec<PathBuf>) -> Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_json_files(&path, result)?;
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            result.push(path);
        }
    }
    Ok(())
}

fn transform_from_matrix(values: &[f32; 16]) -> Transform {
    // Action JSON matrices are row-major; glam's array constructor consumes column-major data.
    let matrix = Mat4::from_cols_array(values).transpose();
    Transform::from_matrix(matrix)
}

impl AnimationTrack {
    fn interpolate(a: Transform, b: Transform, alpha: f32) -> Transform {
        Transform {
            translation: a.translation.lerp(b.translation, alpha),
            rotation: a.rotation.slerp(b.rotation, alpha).normalize(),
            scale: a.scale.lerp(b.scale, alpha),
        }
    }

    fn sample(&self, time: f32) -> Transform {
        if self.times.len() == 1 || time <= self.times[0] {
            return transform_from_matrix(&self.transforms[0]);
        }
        if time >= *self.times.last().unwrap_or(&0.0) {
            return transform_from_matrix(self.transforms.last().unwrap());
        }
        let upper = self
            .times
            .partition_point(|t| *t < time)
            .min(self.times.len() - 1);
        let lower = upper.saturating_sub(1);
        let duration = (self.times[upper] - self.times[lower]).max(f32::EPSILON);
        let alpha = ((time - self.times[lower]) / duration).clamp(0.0, 1.0);
        let a = transform_from_matrix(&self.transforms[lower]);
        let b = transform_from_matrix(&self.transforms[upper]);
        Self::interpolate(a, b, alpha)
    }

    fn sample_once(&self, time: f32, clip_duration: f32) -> Transform {
        if !clip_duration.is_finite() || clip_duration <= 0.0 {
            return self.sample(time);
        }
        self.sample(time.clamp(0.0, clip_duration))
    }

    fn sample_looping(&self, time: f32, clip_duration: f32) -> Transform {
        if self.times.len() < 2 || !clip_duration.is_finite() || clip_duration <= 0.0 {
            return self.sample(time);
        }

        let phase = time.rem_euclid(clip_duration);
        let last_index = self.times.len() - 1;
        let last_time = self.times[last_index];

        // When a track has a key at the clip endpoint, that key is the loop seam.
        // Blend the preceding key to the first pose instead of snapping from a
        // different authored endpoint pose to the first key on the next frame.
        let (closing_start_index, closing_start_time) = if last_time >= clip_duration {
            (last_index - 1, self.times[last_index - 1])
        } else {
            (last_index, last_time)
        };

        if phase >= closing_start_time {
            let closing_start = transform_from_matrix(&self.transforms[closing_start_index]);
            let first_pose = transform_from_matrix(&self.transforms[0]);
            let closing_duration = (clip_duration - closing_start_time).max(f32::EPSILON);
            let alpha = ((phase - closing_start_time) / closing_duration).clamp(0.0, 1.0);
            return Self::interpolate(closing_start, first_pose, alpha);
        }

        self.sample(phase)
    }
}

fn rig_space_rotation(config: &ControllerConfig) -> Quat {
    let degrees = config.root_motion.rig_space_rotation_degrees_xyz;
    Quat::from_euler(
        EulerRot::XYZ,
        degrees[0].to_radians(),
        degrees[1].to_radians(),
        degrees[2].to_radians(),
    )
}

fn build_root_motion(
    clip: &AnimationClip,
    config: &ControllerConfig,
    clip_name: &str,
) -> RootMotionCurve {
    let settings = &config.root_motion;
    let up = Vec3::from_array(settings.up_axis).normalize();
    if let Some(root_track) = clip.tracks.get(&settings.root_bone) {
        let start = root_track.sample(root_track.times[0]).translation;
        let end = root_track
            .sample(*root_track.times.last().unwrap())
            .translation;
        let rig_space = rig_space_rotation(config);
        let authored_delta = rig_space * (end - start);
        let authored_horizontal = authored_delta - up * authored_delta.dot(up);
        if authored_horizontal.length() >= settings.authored_root_threshold_m {
            let times = root_track
                .times
                .iter()
                .map(|time| *time - root_track.times[0])
                .collect::<Vec<_>>();
            let positions = root_track
                .times
                .iter()
                .map(|time| {
                    let delta = rig_space * (root_track.sample(*time).translation - start);
                    delta - up * delta.dot(up)
                })
                .collect::<Vec<_>>();
            let cycle_delta = *positions.last().unwrap_or(&Vec3::ZERO);
            return RootMotionCurve {
                duration: clip.duration,
                times,
                positions,
                cycle_delta,
                source: RootMotionSource::Authored,
            };
        }
    }

    if !settings.synthesize_in_place
        || !settings
            .infer_for_clips
            .iter()
            .any(|name| name == clip_name)
    {
        return RootMotionCurve::stationary(clip.duration);
    }
    infer_root_motion_from_feet(clip, config).unwrap_or_else(|| {
        debug!(
            "No confident foot-contact root-motion solution for this clip; retaining stationary horizontal root motion"
        );
        RootMotionCurve::stationary(clip.duration)
    })
}

fn infer_root_motion_from_feet(
    clip: &AnimationClip,
    config: &ControllerConfig,
) -> Option<RootMotionCurve> {
    let settings = &config.root_motion;
    let root_name = settings.root_bone.as_str();
    let mut times = clip
        .tracks
        .values()
        .flat_map(|track| track.times.iter().copied())
        .collect::<Vec<_>>();
    times.sort_by(f32::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() <= 0.00001);
    if times.len() < 3 {
        return None;
    }
    let time_origin = times[0];
    for time in &mut times {
        *time -= time_origin;
    }

    let parent_map = config
        .bones
        .iter()
        .map(|bone| (bone.name.as_str(), bone.parent.as_deref()))
        .collect::<HashMap<_, _>>();
    let up = Vec3::from_array(settings.up_axis).normalize();
    let forward = Vec3::from_array(settings.forward_axis).normalize();
    let rig_space = rig_space_rotation(config);
    let mut foot_positions = HashMap::<String, Vec<Vec3>>::new();

    for foot_name in &settings.foot_bones {
        // Partial contact evidence is not a valid basis for synthesized locomotion.
        // A missing configured foot makes this clip stationary instead of inferring from
        // whichever foot happened to have an animation track.
        if !clip.tracks.contains_key(foot_name) {
            return None;
        }
        let mut positions = Vec::with_capacity(times.len());
        for time in &times {
            let mut locals = HashMap::new();
            for (name, track) in &clip.tracks {
                locals.insert(
                    name.as_str(),
                    Mat4::from_scale_rotation_translation(
                        track.sample(time + time_origin).scale,
                        track.sample(time + time_origin).rotation,
                        track.sample(time + time_origin).translation,
                    ),
                );
            }
            let mut cache = HashMap::new();
            let root_matrix = bone_global_matrix(root_name, &parent_map, &locals, &mut cache)?;
            let foot_matrix = bone_global_matrix(foot_name, &parent_map, &locals, &mut cache)?;
            let determinant = root_matrix.determinant();
            if !determinant.is_finite() || determinant.abs() <= 1.0e-6 {
                return None;
            }
            let foot_local_point = Vec3::from_array(*settings.foot_local_points.get(foot_name)?);
            let foot_in_root = root_matrix
                .inverse()
                .transform_point3(foot_matrix.transform_point3(foot_local_point));
            let root_bind_rotation = clip
                .tracks
                .get(root_name)?
                .sample(clip.tracks.get(root_name)?.times[0])
                .rotation;
            let root_local_to_character = rig_space * root_bind_rotation;
            positions.push(root_local_to_character * foot_in_root);
        }
        foot_positions.insert(foot_name.clone(), positions);
    }

    if foot_positions.is_empty() {
        return None;
    }
    // A looping gait must return each configured contact bone to its starting position.
    // Non-periodic gestures and one-shot clips are rejected before motion synthesis.
    if foot_positions.values().any(|positions| {
        positions
            .first()
            .zip(positions.last())
            .is_none_or(|(first, last)| first.distance(*last) > settings.max_cycle_endpoint_error_m)
    }) {
        return None;
    }

    let interval_count = times.len() - 1;
    let mut candidates = vec![Vec::<f32>::new(); interval_count];
    for positions in foot_positions.values() {
        let min_height = positions
            .iter()
            .map(|position| position.dot(up))
            .fold(f32::INFINITY, f32::min);
        // The final key duplicates the first cycle pose. Evaluate every unique sample with a
        // centered cyclic derivative so stance at phase 0/duration is not silently discarded.
        for index in 0..interval_count {
            let previous = (index + interval_count - 1) % interval_count;
            let next = (index + 1) % interval_count;
            let previous_time = if previous > index {
                times[previous] - clip.duration
            } else {
                times[previous]
            };
            let next_time = if next < index {
                times[next] + clip.duration
            } else {
                times[next]
            };
            let dt = next_time - previous_time;
            if dt <= f32::EPSILON {
                continue;
            }
            let current_height = positions[index].dot(up);
            let before_height = positions[previous].dot(up);
            let after_height = positions[next].dot(up);
            let vertical_speed = (after_height - before_height).abs() / dt;
            if current_height > min_height + settings.contact_height_m
                || vertical_speed > settings.max_vertical_foot_speed_m_s
            {
                continue;
            }
            let before_horizontal = positions[previous] - up * before_height;
            let after_horizontal = positions[next] - up * after_height;
            let candidate_speed = (-(after_horizontal - before_horizontal) / dt).dot(forward);
            if (settings.min_forward_speed_m_s..=settings.max_forward_speed_m_s)
                .contains(&candidate_speed)
            {
                candidates[index].push(candidate_speed);
            }
        }
    }

    let measured = candidates
        .iter()
        .enumerate()
        .filter(|(_, values)| !values.is_empty())
        .map(|(index, values)| (index, values.iter().sum::<f32>() / values.len() as f32))
        .collect::<Vec<_>>();
    if measured.len() < settings.min_contact_samples {
        return None;
    }
    let raw_speeds = measured.iter().map(|(_, speed)| *speed).collect::<Vec<_>>();
    let mean = raw_speeds.iter().sum::<f32>() / raw_speeds.len() as f32;
    if !mean.is_finite() || mean <= settings.min_forward_speed_m_s {
        return None;
    }
    let variance = raw_speeds
        .iter()
        .map(|speed| (speed - mean).powi(2))
        .sum::<f32>()
        / raw_speeds.len() as f32;
    let coefficient_of_variation = variance.sqrt() / mean.max(f32::EPSILON);
    if !coefficient_of_variation.is_finite()
        || coefficient_of_variation > settings.max_velocity_coefficient_of_variation
    {
        return None;
    }

    // Fill unobserved swing intervals by cyclic interpolation between measured stance velocities.
    let mut velocities = vec![0.0_f32; interval_count];
    for index in 0..interval_count {
        if let Some((_, speed)) = measured
            .iter()
            .find(|(measured_index, _)| *measured_index == index)
        {
            velocities[index] = *speed;
            continue;
        }
        let previous = (1..=interval_count)
            .map(|offset| (index + interval_count - offset) % interval_count)
            .find(|candidate| {
                measured
                    .iter()
                    .any(|(measured_index, _)| measured_index == candidate)
            });
        let next = (1..=interval_count)
            .map(|offset| (index + offset) % interval_count)
            .find(|candidate| {
                measured
                    .iter()
                    .any(|(measured_index, _)| measured_index == candidate)
            });
        let (Some(previous), Some(next)) = (previous, next) else {
            velocities[index] = mean;
            continue;
        };
        let mut start_time = times[previous];
        let mut end_time = times[next];
        let mut sample_time = times[index];
        if previous > index {
            start_time -= clip.duration;
        }
        if next <= index {
            end_time += clip.duration;
        }
        if sample_time < start_time {
            sample_time += clip.duration;
        }
        if end_time <= start_time {
            velocities[index] = mean;
        } else {
            let alpha = ((sample_time - start_time) / (end_time - start_time)).clamp(0.0, 1.0);
            let start_speed = measured
                .iter()
                .find(|(i, _)| *i == previous)
                .map(|(_, s)| *s)
                .unwrap_or(mean);
            let end_speed = measured
                .iter()
                .find(|(i, _)| *i == next)
                .map(|(_, s)| *s)
                .unwrap_or(mean);
            velocities[index] = start_speed + (end_speed - start_speed) * alpha;
        }
    }

    let mut positions = vec![Vec3::ZERO; times.len()];
    for index in 0..interval_count {
        let dt = times[index + 1] - times[index];
        positions[index + 1] = positions[index] + forward * velocities[index] * dt;
    }
    let cycle_delta = *positions.last()?;
    if cycle_delta.dot(forward) < settings.min_stride_distance_m {
        return None;
    }
    Some(RootMotionCurve {
        duration: clip.duration,
        times,
        positions,
        cycle_delta,
        source: RootMotionSource::FootContacts,
    })
}

fn bone_global_matrix(
    name: &str,
    parents: &HashMap<&str, Option<&str>>,
    locals: &HashMap<&str, Mat4>,
    cache: &mut HashMap<String, Mat4>,
) -> Option<Mat4> {
    if let Some(matrix) = cache.get(name) {
        return Some(*matrix);
    }
    let local = *locals.get(name)?;
    let parent = *parents.get(name)?;
    let world = if let Some(parent) = parent {
        bone_global_matrix(parent, parents, locals, cache)? * local
    } else {
        local
    };
    cache.insert(name.to_owned(), world);
    Some(world)
}

#[derive(SystemParam)]
struct HumanSmokeWorldContext<'w> {
    runtime: Res<'w, RuntimeConfig>,
    origin: Res<'w, WorldOrigin>,
    menu: Res<'w, MenuState>,
}

#[derive(Resource, Default)]
struct HumanSmokeTest {
    mouse_radians_per_pixel: f32,
    stage: HumanSmokeStage,
    stage_elapsed: f32,
    total_elapsed: f32,
    movement_case_index: usize,
    movement_start: Option<Vec3>,
    barrier_entity: Option<Entity>,
    walk_distance_m: f32,
    run_distance_m: f32,
    mouse_aim_start: Option<Vec2>,
    mouse_aim_start_position: Option<Vec3>,
    mouse_aim_body_yaw: f32,
    mouse_yaw_delta_rad: f32,
    mouse_pitch_delta_rad: f32,
    camera_behind_distance_m: f32,
    camera_shoulder_offset_m: f32,
    camera_height_offset_m: f32,
    camera_translation_expected: Option<Vec3>,
    camera_translation_delta_m: Option<f32>,
    action_start_position: Option<Vec3>,
    action_start_head_rotation: Option<Quat>,
    action_player: Option<Entity>,
    action_started: bool,
    action_completed: bool,
    action_interrupted: bool,
    action_event_invalid: bool,
    action_head_motion_verified: bool,
    action_head_delta_rad: f32,
    action_debug_elapsed_second: u32,
}

#[derive(Clone, Copy)]
struct HumanSmokeMovementCase {
    name: &'static str,
    forward: bool,
    backward: bool,
    left: bool,
    right: bool,
    running: bool,
    reverse_playback: bool,
    face_opposite_travel: bool,
    track_camera_aim: bool,
}

impl HumanSmokeMovementCase {
    fn input_vector(self) -> Vec2 {
        Vec2::new(
            (if self.right { 1.0 } else { 0.0 }) - (if self.left { 1.0 } else { 0.0 }),
            (if self.forward { 1.0 } else { 0.0 }) - (if self.backward { 1.0 } else { 0.0 }),
        )
        .normalize_or_zero()
    }

    fn expected_clip(self, config: &ControllerConfig) -> &str {
        if self.running {
            &config.locomotion.run_clip
        } else {
            &config.locomotion.walk_clip
        }
    }
}

// Exercise the configured policy through real ButtonInput, animation sampling, root motion,
// and collision integration. These are contract scenarios, not alternate controller rules.
const HUMAN_SMOKE_MOVEMENT_CASES: [HumanSmokeMovementCase; 16] = [
    HumanSmokeMovementCase {
        name: "forward_walk",
        forward: true,
        backward: false,
        left: false,
        right: false,
        running: false,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "forward_diagonal_walk",
        forward: true,
        backward: false,
        left: false,
        right: true,
        running: false,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "forward_diagonal_left_walk",
        forward: true,
        backward: false,
        left: true,
        right: false,
        running: false,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "right_walk",
        forward: false,
        backward: false,
        left: false,
        right: true,
        running: false,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
    HumanSmokeMovementCase {
        name: "left_walk",
        forward: false,
        backward: false,
        left: true,
        right: false,
        running: false,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
    HumanSmokeMovementCase {
        name: "backward_walk",
        forward: false,
        backward: true,
        left: false,
        right: false,
        running: false,
        reverse_playback: true,
        face_opposite_travel: true,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "backward_diagonal_right_walk",
        forward: false,
        backward: true,
        left: false,
        right: true,
        running: false,
        reverse_playback: true,
        face_opposite_travel: true,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "backward_diagonal_left_walk",
        forward: false,
        backward: true,
        left: true,
        right: false,
        running: false,
        reverse_playback: true,
        face_opposite_travel: true,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "forward_run",
        forward: true,
        backward: false,
        left: false,
        right: false,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "forward_diagonal_run",
        forward: true,
        backward: false,
        left: false,
        right: true,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "forward_diagonal_left_run",
        forward: true,
        backward: false,
        left: true,
        right: false,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: true,
    },
    HumanSmokeMovementCase {
        name: "right_run",
        forward: false,
        backward: false,
        left: false,
        right: true,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
    HumanSmokeMovementCase {
        name: "left_run",
        forward: false,
        backward: false,
        left: true,
        right: false,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
    HumanSmokeMovementCase {
        name: "backward_run",
        forward: false,
        backward: true,
        left: false,
        right: false,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
    HumanSmokeMovementCase {
        name: "backward_diagonal_run",
        forward: false,
        backward: true,
        left: false,
        right: true,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
    HumanSmokeMovementCase {
        name: "backward_diagonal_left_run",
        forward: false,
        backward: true,
        left: true,
        right: false,
        running: true,
        reverse_playback: false,
        face_opposite_travel: false,
        track_camera_aim: false,
    },
];

#[derive(Clone, Copy, Default)]
enum HumanSmokeStage {
    #[default]
    AwaitAuthoredRig,
    Movement,
    MouseAim,
    CameraTranslation,
    CollisionSetup,
    Collision,
    Verify,
    ActionTrigger,
    ActionPlayback,
}

const HUMAN_SMOKE_GROUND_SETTLE_TIMEOUT_S: f32 = 2.0;
const HUMAN_SMOKE_BARRIER_WALK_FRACTION: f32 = 0.20;
const HUMAN_SMOKE_BARRIER_WIDTH_M: f32 = 1.25;
const HUMAN_SMOKE_BARRIER_DEPTH_M: f32 = 0.10;
const HUMAN_SMOKE_BARRIER_CLEARANCE_TOLERANCE_M: f32 = 0.10;

fn human_smoke_barrier_height_m(capsule_height_m: f32, capsule_radius_m: f32) -> f32 {
    capsule_height_m + 2.0 * capsule_radius_m
}

fn human_smoke_barrier_offset_m(capsule_radius_m: f32, baseline_walk_distance_m: f32) -> f32 {
    capsule_radius_m
        + HUMAN_SMOKE_BARRIER_DEPTH_M
        + baseline_walk_distance_m * HUMAN_SMOKE_BARRIER_WALK_FRACTION
}

fn human_smoke_barrier_max_distance_m(baseline_walk_distance_m: f32) -> f32 {
    (baseline_walk_distance_m * HUMAN_SMOKE_BARRIER_WALK_FRACTION
        + HUMAN_SMOKE_BARRIER_CLEARANCE_TOLERANCE_M)
        .min(baseline_walk_distance_m * 0.9)
}

pub(crate) fn enable_human_smoke_test(app: &mut App) {
    let mouse_radians_per_pixel = app
        .world()
        .resource::<RuntimeConfig>()
        .engine
        .camera
        .mouse_radians_per_pixel;
    app.insert_resource(HumanSmokeTest {
        mouse_radians_per_pixel,
        ..default()
    });
    app.add_systems(Startup, spawn_human_smoke_floor)
        .add_systems(
            Update,
            prepare_human_smoke_action_input
                .before(update_player_controller)
                .run_if(in_state(AppMode::Simulation)),
        )
        .add_systems(
            Update,
            capture_human_smoke_action_events
                .after(update_player_controller)
                .before(sync_crosshair)
                .run_if(in_state(AppMode::Simulation)),
        )
        .add_systems(
            Update,
            verify_human_smoke_camera_translation
                .after(CameraUpdateSet)
                .before(update_player_controller)
                .run_if(in_state(AppMode::Simulation)),
        )
        .add_systems(
            Update,
            run_human_smoke_test
                .after(sync_crosshair)
                .run_if(in_state(AppMode::Simulation)),
        );
}

fn spawn_human_smoke_floor(mut commands: Commands) {
    commands.spawn((
        Name::new("Human smoke-test safety floor"),
        RigidBody::Static,
        Collider::cuboid(100.0, 1.0, 100.0),
        Transform::from_xyz(0.0, -0.5, 0.0),
        GlobalTransform::default(),
    ));
}

fn verify_human_smoke_camera_translation(
    mut state: ResMut<HumanSmokeTest>,
    cameras: Query<&Transform, With<FreeFlyCamera>>,
) {
    let Some(expected_translation) = state.camera_translation_expected.take() else {
        return;
    };
    let Some(actual) = cameras.iter().next() else {
        state.camera_translation_delta_m = Some(f32::INFINITY);
        return;
    };
    state.camera_translation_delta_m = Some(actual.translation.distance(expected_translation));
}

fn report_human_smoke_failure(reason: &str, exit: &mut MessageWriter<AppExit>) {
    eprintln!("HUMAN_SMOKE_FAILURE={reason}");
    exit.write(AppExit::error());
}

fn prepare_human_smoke_action_input(
    mut state: ResMut<HumanSmokeTest>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
) {
    if !matches!(state.stage, HumanSmokeStage::ActionTrigger) {
        return;
    }

    for key in [
        KeyCode::KeyW,
        KeyCode::KeyA,
        KeyCode::KeyS,
        KeyCode::KeyD,
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
        KeyCode::Space,
        KeyCode::KeyN,
    ] {
        keys.release(key);
    }
    keys.press(KeyCode::KeyN);
    state.stage = HumanSmokeStage::ActionPlayback;
    state.stage_elapsed = 0.0;
    state.action_debug_elapsed_second = 0;
    println!(
        "HUMAN_SMOKE_STAGE=nod_input_prepared key_n_just_pressed={}",
        keys.just_pressed(KeyCode::KeyN)
    );
}

fn capture_human_smoke_action_events(
    mut action_events: MessageReader<AnimationActionEvent>,
    mut state: ResMut<HumanSmokeTest>,
) {
    for event in action_events.read() {
        if state.action_player != Some(event.player) || event.action != "nod" {
            continue;
        }
        if event.clip != "nod" {
            state.action_event_invalid = true;
            continue;
        }
        println!(
            "HUMAN_SMOKE_STAGE=nod_event status={:?} player={:?} clip={}",
            event.status, event.player, event.clip
        );
        match event.status {
            AnimationActionEventStatus::Started => state.action_started = true,
            AnimationActionEventStatus::Completed => state.action_completed = true,
            AnimationActionEventStatus::Interrupted => state.action_interrupted = true,
        }
    }
}

fn apply_human_smoke_case_input(keys: &mut ButtonInput<KeyCode>, movement: HumanSmokeMovementCase) {
    for key in [
        KeyCode::KeyW,
        KeyCode::KeyA,
        KeyCode::KeyS,
        KeyCode::KeyD,
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
    ] {
        keys.release(key);
    }

    if movement.forward {
        keys.press(KeyCode::KeyW);
    }
    if movement.left {
        keys.press(KeyCode::KeyA);
    }
    if movement.backward {
        keys.press(KeyCode::KeyS);
    }
    if movement.right {
        keys.press(KeyCode::KeyD);
    }
    if movement.running {
        keys.press(KeyCode::ShiftLeft);
    }
}

fn begin_human_smoke_movement(state: &mut HumanSmokeTest, keys: &mut ButtonInput<KeyCode>) {
    let movement = HUMAN_SMOKE_MOVEMENT_CASES[state.movement_case_index];
    // Movement input can be prepared while the spawn body is still descending, but
    // the measured interval begins only after the physics probe confirms support.
    state.movement_start = None;
    state.stage = HumanSmokeStage::Movement;
    state.stage_elapsed = 0.0;
    apply_human_smoke_case_input(keys, movement);
}

fn human_smoke_terrain_slope(
    runtime: &RuntimeConfig,
    origin: DVec3,
    position: Vec3,
) -> Option<(Vec2, f32)> {
    const SAMPLE_OFFSET_M: f64 = 0.5;
    let x = f64::from(position.x) + origin.x;
    let z = f64::from(position.z) + origin.z;
    let west = crate::terrain::sample_surface_height(runtime, x - SAMPLE_OFFSET_M, z)?;
    let east = crate::terrain::sample_surface_height(runtime, x + SAMPLE_OFFSET_M, z)?;
    let north = crate::terrain::sample_surface_height(runtime, x, z - SAMPLE_OFFSET_M)?;
    let south = crate::terrain::sample_surface_height(runtime, x, z + SAMPLE_OFFSET_M)?;
    let gradient = Vec2::new(
        ((east - west) / (2.0 * SAMPLE_OFFSET_M)) as f32,
        ((south - north) / (2.0 * SAMPLE_OFFSET_M)) as f32,
    );
    Some((gradient, gradient.length().atan().to_degrees()))
}

#[allow(clippy::too_many_arguments)]
fn run_human_smoke_test(
    mut commands: Commands,
    time: Res<Time>,
    config: Res<ControllerConfig>,
    world: HumanSmokeWorldContext,
    mut state: ResMut<HumanSmokeTest>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse_motion: MessageWriter<MouseMotion>,
    players: Query<(Entity, &Transform, &AnimationClock, &PlayerMotion), With<PlayerCharacter>>,
    models: Query<(Entity, &ModelRigRoot, &Visibility)>,
    bones: Query<(&RigBone, &Transform)>,
    children: Query<&Children>,
    mesh_nodes: Query<(), With<Mesh3d>>,
    terrain_chunks: Query<&TerrainChunkRoot>,
    cameras: Query<(&Transform, &FreeFlyCamera, &Projection)>,
    crosshairs: Query<(&Visibility, &Node, &BackgroundColor), With<PlayerCameraCrosshair>>,
    mut exit: MessageWriter<AppExit>,
) {
    if world.menu.visible {
        report_human_smoke_failure(
            "menu remained visible during the headless gameplay smoke test",
            &mut exit,
        );
        return;
    }

    let dt = time.delta_secs().max(0.0);
    state.total_elapsed += dt;
    state.stage_elapsed += dt;
    if state.total_elapsed > 45.0 {
        report_human_smoke_failure("timed out after 45 seconds", &mut exit);
        return;
    }

    let Some((player_entity, player_transform, clock, motion)) = players.iter().next() else {
        if state.stage_elapsed > 15.0 {
            report_human_smoke_failure("player character was not spawned", &mut exit);
        }
        return;
    };

    match state.stage {
        HumanSmokeStage::AwaitAuthoredRig => {
            // The smoke-test floor prevents an uncontrolled fall, but it must not let
            // character tests pass when procedural terrain failed to stream or render.
            let terrain_ready = terrain_chunks
                .iter()
                .any(TerrainChunkRoot::has_render_surface);
            if !terrain_ready {
                if state.stage_elapsed > 15.0 {
                    report_human_smoke_failure(
                        "natural terrain did not stream a renderable surface chunk",
                        &mut exit,
                    );
                }
                return;
            }

            let Some((model_entity, model, visibility)) = models
                .iter()
                .find(|(_, model, _)| model.player == player_entity)
            else {
                if state.stage_elapsed > 15.0 {
                    report_human_smoke_failure("authored GLB root was not spawned", &mut exit);
                }
                return;
            };

            if model.resolved && *visibility != Visibility::Visible {
                report_human_smoke_failure(
                    "authored GLB scene resolved but controller skeleton binding was rejected",
                    &mut exit,
                );
                return;
            }

            let mut bone_counts = HashMap::<&str, usize>::new();
            for (bone, _) in &bones {
                if bone.player == player_entity {
                    *bone_counts.entry(bone.name.as_str()).or_default() += 1;
                }
            }
            let all_controller_bones_bound = config
                .bones
                .iter()
                .all(|bone| bone_counts.get(bone.name.as_str()).copied().unwrap_or(0) >= 2);

            let mut pending = vec![model_entity];
            let mut visited = HashSet::new();
            let mut mesh_count = 0_usize;
            while let Some(entity) = pending.pop() {
                if !visited.insert(entity) {
                    continue;
                }
                if mesh_nodes.get(entity).is_ok() {
                    mesh_count += 1;
                }
                if let Ok(nested) = children.get(entity) {
                    pending.extend(nested.iter());
                }
            }

            if !model.resolved || !all_controller_bones_bound || mesh_count == 0 {
                if state.stage_elapsed > 20.0 {
                    report_human_smoke_failure(
                        "authored GLB did not instantiate all controller bones and mesh nodes",
                        &mut exit,
                    );
                }
                return;
            }

            println!(
                "HUMAN_SMOKE_STAGE=authored_rig_ready bones={} mesh_nodes={} movement_cases={}",
                config.bones.len(),
                mesh_count,
                HUMAN_SMOKE_MOVEMENT_CASES.len()
            );
            begin_human_smoke_movement(&mut state, &mut keys);
        }
        HumanSmokeStage::Movement => {
            // Do not include the spawn fall or any later airborne interval in a
            // grounded root-motion measurement. Once timing starts, loss of support
            // is a gameplay failure rather than horizontal movement to be ignored.
            if state.movement_start.is_none() {
                if !motion.grounded {
                    state.stage_elapsed = 0.0;
                    return;
                }
                state.movement_start = Some(player_transform.translation);
                state.stage_elapsed = 0.0;
                return;
            }
            if !motion.grounded {
                let movement = HUMAN_SMOKE_MOVEMENT_CASES[state.movement_case_index];
                report_human_smoke_failure(
                    &format!(
                        "{} lost ground support during its root-motion interval (vertical_speed={:.3} m/s)",
                        movement.name, motion.vertical_speed
                    ),
                    &mut exit,
                );
                return;
            }

            let Some(movement) = HUMAN_SMOKE_MOVEMENT_CASES
                .get(state.movement_case_index)
                .copied()
            else {
                report_human_smoke_failure(
                    "movement scenario index exceeded the smoke-test table",
                    &mut exit,
                );
                return;
            };
            let expected_clip = movement.expected_clip(&config);
            if clock.clip != expected_clip
                || clock.reverse != movement.reverse_playback
                || clock.track_camera_aim != movement.track_camera_aim
            {
                if state.stage_elapsed > 3.0 {
                    report_human_smoke_failure(
                        &format!(
                            "{} selected unexpected controller state (clip={}, reverse={}, track_aim={})",
                            movement.name, clock.clip, clock.reverse, clock.track_camera_aim
                        ),
                        &mut exit,
                    );
                }
                return;
            }
            if state.stage_elapsed < 1.25 {
                return;
            }

            let Some(start) = state.movement_start else {
                report_human_smoke_failure(
                    "directional movement test did not record its starting transform",
                    &mut exit,
                );
                return;
            };
            let horizontal_delta = Vec2::new(
                player_transform.translation.x - start.x,
                player_transform.translation.z - start.z,
            );
            let distance = horizontal_delta.length();
            let Some((_, camera, _)) = cameras.iter().next() else {
                report_human_smoke_failure("third-person camera was not present", &mut exit);
                return;
            };
            let camera_rotation = Quat::from_rotation_y(camera.yaw_radians);
            let expected_travel = (camera_rotation * Vec3::NEG_Z * movement.input_vector().y
                + camera_rotation * Vec3::X * movement.input_vector().x)
                .normalize_or_zero();
            let actual_travel =
                Vec3::new(horizontal_delta.x, 0.0, horizontal_delta.y).normalize_or_zero();
            let travel_alignment = actual_travel.dot(expected_travel);
            let mut expected_body_yaw = (-expected_travel.x).atan2(-expected_travel.z);
            if movement.face_opposite_travel {
                expected_body_yaw += std::f32::consts::PI;
            }

            if distance < 0.05 {
                let terrain_slope =
                    human_smoke_terrain_slope(&world.runtime, world.origin.0, start)
                        .map(|(gradient, angle)| {
                            format!(
                                "terrain_gradient=({:.3},{:.3}) terrain_slope_deg={angle:.1}",
                                gradient.x, gradient.y
                            )
                        })
                        .unwrap_or_else(|| "terrain_gradient=unavailable".to_owned());
                let heading_error = shortest_angle(clock.body_yaw, expected_body_yaw).to_degrees();
                report_human_smoke_failure(
                    &format!(
                        "{} produced no measurable animation-derived displacement (distance={distance:.3}, delta=({:.3},{:.3}), alignment={travel_alignment:.3}, actual=({:.3},{:.3}), expected=({:.3},{:.3}), heading_error_deg={heading_error:.1}, start=({:.2},{:.2},{:.2}), end=({:.2},{:.2},{:.2}), {terrain_slope})",
                        movement.name,
                        horizontal_delta.x,
                        horizontal_delta.y,
                        actual_travel.x,
                        actual_travel.z,
                        expected_travel.x,
                        expected_travel.z,
                        start.x,
                        start.y,
                        start.z,
                        player_transform.translation.x,
                        player_transform.translation.y,
                        player_transform.translation.z,
                    ),
                    &mut exit,
                );
                return;
            }
            if travel_alignment < 0.80 {
                let terrain_slope =
                    human_smoke_terrain_slope(&world.runtime, world.origin.0, start)
                        .map(|(gradient, angle)| {
                            format!(
                                "terrain_gradient=({:.3},{:.3}) terrain_slope_deg={angle:.1}",
                                gradient.x, gradient.y
                            )
                        })
                        .unwrap_or_else(|| "terrain_gradient=unavailable".to_owned());
                let heading_error = shortest_angle(clock.body_yaw, expected_body_yaw).to_degrees();
                report_human_smoke_failure(
                    &format!(
                        "{} moved in the wrong direction (alignment={travel_alignment:.3}, actual=({:.3},{:.3}), expected=({:.3},{:.3}), heading_error_deg={heading_error:.1}, start=({:.2},{:.2},{:.2}), end=({:.2},{:.2},{:.2}), {terrain_slope})",
                        movement.name,
                        actual_travel.x,
                        actual_travel.z,
                        expected_travel.x,
                        expected_travel.z,
                        start.x,
                        start.y,
                        start.z,
                        player_transform.translation.x,
                        player_transform.translation.y,
                        player_transform.translation.z,
                    ),
                    &mut exit,
                );
                return;
            }

            let facing_error = shortest_angle(clock.body_yaw, expected_body_yaw).abs();
            if facing_error > 0.25 {
                report_human_smoke_failure(
                    &format!(
                        "{} faced the wrong direction (yaw_error_deg={:.1})",
                        movement.name,
                        facing_error.to_degrees()
                    ),
                    &mut exit,
                );
                return;
            }

            let expected_aim = if movement.track_camera_aim {
                Vec2::new(
                    shortest_angle(expected_body_yaw, camera.yaw_radians).clamp(
                        -config.head_aim.max_yaw_degrees.to_radians(),
                        config.head_aim.max_yaw_degrees.to_radians(),
                    ),
                    camera.pitch_radians.clamp(
                        -config.head_aim.max_pitch_down_degrees.to_radians(),
                        config.head_aim.max_pitch_up_degrees.to_radians(),
                    ),
                )
            } else {
                Vec2::ZERO
            };
            let aim_error = motion.aim_angles.distance(expected_aim);
            if aim_error > 0.25 {
                report_human_smoke_failure(
                    &format!(
                        "{} applied the wrong head-aim policy (aim_error_deg={:.1})",
                        movement.name,
                        aim_error.to_degrees()
                    ),
                    &mut exit,
                );
                return;
            }

            if movement.name == "forward_walk" {
                state.walk_distance_m = distance;
            } else if movement.name == "forward_run" {
                state.run_distance_m = distance;
            }
            println!(
                "HUMAN_SMOKE_STAGE={} distance_m={distance:.3} travel_alignment={travel_alignment:.3} facing_error_deg={:.2} aim_error_deg={:.2}",
                movement.name,
                facing_error.to_degrees(),
                aim_error.to_degrees()
            );

            state.movement_case_index += 1;
            if state.movement_case_index < HUMAN_SMOKE_MOVEMENT_CASES.len() {
                begin_human_smoke_movement(&mut state, &mut keys);
            } else {
                apply_human_smoke_case_input(
                    &mut keys,
                    HumanSmokeMovementCase {
                        name: "idle",
                        forward: false,
                        backward: false,
                        left: false,
                        right: false,
                        running: false,
                        reverse_playback: false,
                        face_opposite_travel: false,
                        track_camera_aim: false,
                    },
                );
                // The final locomotion clip may still be blending its root velocity into
                // idle. Record the no-input baseline only after that intentional deceleration.
                state.mouse_aim_start = None;
                state.mouse_aim_start_position = None;
                state.mouse_aim_body_yaw = clock.body_yaw;
                state.stage = HumanSmokeStage::MouseAim;
                state.stage_elapsed = 0.0;
            }
        }
        HumanSmokeStage::MouseAim => {
            let Some((camera_transform, camera, _)) = cameras.iter().next() else {
                report_human_smoke_failure(
                    "mouse-look verification lost its camera or starting state",
                    &mut exit,
                );
                return;
            };

            if state.mouse_aim_start.is_none() || state.mouse_aim_start_position.is_none() {
                let transition_active =
                    animation_transition_is_active(clock, config.locomotion.transition_duration_s);
                let idle_clip_selected = clock.clip == config.locomotion.idle_clip;
                if transition_active
                    || !idle_clip_selected
                    || state.stage_elapsed < config.locomotion.transition_duration_s + 0.05
                {
                    return;
                }

                state.mouse_aim_start = Some(Vec2::new(camera.yaw_radians, camera.pitch_radians));
                state.mouse_aim_start_position = Some(player_transform.translation);
                state.mouse_aim_body_yaw = clock.body_yaw;
                state.stage_elapsed = 0.0;
                // Send an actual Bevy MouseMotion message only after idle root-motion
                // blending has finished; the regular input accumulator consumes it next frame.
                mouse_motion.write(MouseMotion {
                    delta: Vec2::new(80.0, -40.0),
                });
                return;
            }

            let (Some(start_aim), Some(start_position)) =
                (state.mouse_aim_start, state.mouse_aim_start_position)
            else {
                report_human_smoke_failure(
                    "mouse-look verification lost its starting state",
                    &mut exit,
                );
                return;
            };

            let sensitivity = state.mouse_radians_per_pixel;
            let expected_yaw_delta = -80.0 * sensitivity;
            let expected_pitch_delta = 40.0 * sensitivity;
            let yaw_delta = shortest_angle(start_aim.x, camera.yaw_radians);
            let pitch_delta = camera.pitch_radians - start_aim.y;
            let yaw_error = (yaw_delta - expected_yaw_delta).abs();
            let pitch_error = (pitch_delta - expected_pitch_delta).abs();
            if yaw_error > 0.015 || pitch_error > 0.015 {
                if state.stage_elapsed > 1.0 {
                    report_human_smoke_failure(
                        &format!(
                            "MouseMotion did not update independent camera yaw/pitch (yaw_error={yaw_error:.4}, pitch_error={pitch_error:.4})"
                        ),
                        &mut exit,
                    );
                }
                return;
            }
            if state.stage_elapsed < 0.6 {
                return;
            }

            let body_yaw_error = shortest_angle(state.mouse_aim_body_yaw, clock.body_yaw).abs();
            if body_yaw_error > 0.01 {
                report_human_smoke_failure(
                    &format!(
                        "mouse look changed player body orientation instead of camera aim (yaw_error_deg={:.2})",
                        body_yaw_error.to_degrees()
                    ),
                    &mut exit,
                );
                return;
            }

            let horizontal_player_delta = Vec2::new(
                player_transform.translation.x - start_position.x,
                player_transform.translation.z - start_position.z,
            )
            .length();
            if horizontal_player_delta > 0.02 {
                report_human_smoke_failure(
                    &format!(
                        "mouse look introduced player translation while idle ({horizontal_player_delta:.4} m)"
                    ),
                    &mut exit,
                );
                return;
            }

            if !clock.track_camera_aim {
                report_human_smoke_failure(
                    "idle did not restore independent head tracking after movement",
                    &mut exit,
                );
                return;
            }
            let expected_aim = Vec2::new(
                shortest_angle(clock.body_yaw, camera.yaw_radians).clamp(
                    -config.head_aim.max_yaw_degrees.to_radians(),
                    config.head_aim.max_yaw_degrees.to_radians(),
                ),
                camera.pitch_radians.clamp(
                    -config.head_aim.max_pitch_down_degrees.to_radians(),
                    config.head_aim.max_pitch_up_degrees.to_radians(),
                ),
            );
            let aim_error = motion.aim_angles.distance(expected_aim);
            if aim_error > 0.20 {
                report_human_smoke_failure(
                    &format!(
                        "head aim did not follow mouse-driven camera yaw/pitch (aim_error_deg={:.2})",
                        aim_error.to_degrees()
                    ),
                    &mut exit,
                );
                return;
            }

            state.mouse_yaw_delta_rad = yaw_delta;
            state.mouse_pitch_delta_rad = pitch_delta;
            println!(
                "HUMAN_SMOKE_STAGE=mouse_look yaw_delta_deg={:.2} pitch_delta_deg={:.2} aim_error_deg={:.2}",
                yaw_delta.to_degrees(),
                pitch_delta.to_degrees(),
                aim_error.to_degrees()
            );

            state.camera_translation_expected = Some(camera_transform.translation);
            state.camera_translation_delta_m = None;
            keys.press(KeyCode::Space);
            state.stage = HumanSmokeStage::CameraTranslation;
            state.stage_elapsed = 0.0;
        }
        HumanSmokeStage::CameraTranslation => {
            let Some(camera_translation_delta_m) = state.camera_translation_delta_m.take() else {
                if state.stage_elapsed > 1.0 {
                    report_human_smoke_failure(
                        "Simulation camera translation guard did not execute",
                        &mut exit,
                    );
                }
                return;
            };
            state.camera_translation_expected = None;
            if camera_translation_delta_m > 0.001 {
                report_human_smoke_failure(
                    &format!(
                        "Simulation camera moved in response to free-fly vertical input ({camera_translation_delta_m:.4} m)"
                    ),
                    &mut exit,
                );
                return;
            }
            keys.release(KeyCode::Space);
            println!(
                "HUMAN_SMOKE_STAGE=simulation_camera_translation delta_m={camera_translation_delta_m:.4}"
            );
            // Space is also the configured gameplay jump key. Let that jump and its landing
            // animation finish before measuring grounded locomotion against the barrier.
            state.stage = HumanSmokeStage::CollisionSetup;
            state.stage_elapsed = 0.0;
        }
        HumanSmokeStage::CollisionSetup => {
            if !motion.grounded
                || clock.clip != config.locomotion.idle_clip
                || animation_transition_is_active(clock, config.locomotion.transition_duration_s)
            {
                if state.stage_elapsed > 8.0 {
                    report_human_smoke_failure(
                        "player did not settle after camera-translation input",
                        &mut exit,
                    );
                }
                return;
            }

            let Some((_, camera, _)) = cameras.iter().next() else {
                report_human_smoke_failure(
                    "third-person camera was not present before collision verification",
                    &mut exit,
                );
                return;
            };
            let barrier_rotation = Quat::from_rotation_y(camera.yaw_radians);
            let barrier_forward = barrier_rotation * Vec3::NEG_Z;
            let barrier_offset =
                human_smoke_barrier_offset_m(config.player.capsule_radius_m, state.walk_distance_m);
            let barrier_height_m = human_smoke_barrier_height_m(
                config.player.capsule_height_m,
                config.player.capsule_radius_m,
            );
            let mut barrier_translation =
                player_transform.translation + barrier_forward * barrier_offset;
            barrier_translation.y = player_transform.translation.y;
            let barrier_entity = commands
                .spawn((
                    Name::new("Human smoke-test collision barrier"),
                    RigidBody::Static,
                    // Avian's cuboid arguments are full extents; span the complete capsule
                    // and extend one radius beyond both tips so it cannot slide underneath.
                    Collider::cuboid(
                        HUMAN_SMOKE_BARRIER_WIDTH_M,
                        barrier_height_m,
                        HUMAN_SMOKE_BARRIER_DEPTH_M,
                    ),
                    Transform {
                        translation: barrier_translation,
                        rotation: barrier_rotation,
                        ..default()
                    },
                    GlobalTransform::default(),
                ))
                .id();
            state.barrier_entity = Some(barrier_entity);
            println!(
                "HUMAN_SMOKE_BARRIER_EXTENTS_M={:.3},{:.3},{:.3}",
                HUMAN_SMOKE_BARRIER_WIDTH_M, barrier_height_m, HUMAN_SMOKE_BARRIER_DEPTH_M
            );

            state.movement_start = Some(player_transform.translation);
            keys.press(KeyCode::KeyW);
            state.stage = HumanSmokeStage::Collision;
            state.stage_elapsed = 0.0;
        }
        HumanSmokeStage::Collision => {
            if clock.clip != config.locomotion.walk_clip || clock.reverse {
                if state.stage_elapsed > 3.0 {
                    report_human_smoke_failure(
                        "collision-barrier test did not enter forward walking",
                        &mut exit,
                    );
                }
                return;
            }
            if state.stage_elapsed < 1.25 {
                return;
            }
            keys.release(KeyCode::KeyW);

            let Some(start) = state.movement_start else {
                report_human_smoke_failure(
                    "collision-barrier test did not record its starting transform",
                    &mut exit,
                );
                return;
            };
            let horizontal_delta = Vec2::new(
                player_transform.translation.x - start.x,
                player_transform.translation.z - start.z,
            );
            let distance = horizontal_delta.length();
            let Some((_, camera, _)) = cameras.iter().next() else {
                report_human_smoke_failure(
                    "third-person camera was not present during collision verification",
                    &mut exit,
                );
                return;
            };
            let expected_travel =
                (Quat::from_rotation_y(camera.yaw_radians) * Vec3::NEG_Z).normalize_or_zero();
            let actual_travel =
                Vec3::new(horizontal_delta.x, 0.0, horizontal_delta.y).normalize_or_zero();
            let travel_alignment = actual_travel.dot(expected_travel);
            let maximum_allowed_distance =
                human_smoke_barrier_max_distance_m(state.walk_distance_m);
            if distance < 0.05 || distance > maximum_allowed_distance || travel_alignment < 0.80 {
                report_human_smoke_failure(
                    &format!(
                        "animation root motion was not constrained by the static barrier (distance={distance:.3}, maximum={maximum_allowed_distance:.3}, alignment={travel_alignment:.3})"
                    ),
                    &mut exit,
                );
                return;
            }

            println!(
                "HUMAN_SMOKE_STAGE=collision_barrier distance_m={distance:.3} max_distance_m={maximum_allowed_distance:.3} travel_alignment={travel_alignment:.3}"
            );
            if let Some(barrier_entity) = state.barrier_entity.take() {
                commands.entity(barrier_entity).despawn();
                println!("HUMAN_SMOKE_STAGE=collision_barrier_removed");
            }
            state.stage = HumanSmokeStage::Verify;
            state.stage_elapsed = 0.0;
        }
        HumanSmokeStage::Verify => {
            if state.stage_elapsed < 0.3 {
                return;
            }

            let player_absolute = world.origin.0 + player_transform.translation.as_dvec3();
            let Some(surface_y) = crate::terrain::sample_surface_height(
                &world.runtime,
                player_absolute.x,
                player_absolute.z,
            ) else {
                report_human_smoke_failure(
                    "natural terrain surface could not be sampled beneath the player capsule",
                    &mut exit,
                );
                return;
            };
            let expected_center_height = surface_y as f32 + config.player.capsule_height_m * 0.5;
            let vertical_error = (player_transform.translation.y - expected_center_height).abs();

            // The wall impact can briefly unload the capsule from an inclined terrain face.
            // Allow a bounded settling interval, but never accept the fallback safety floor:
            // the sampled natural-surface height is checked immediately after contact returns.
            if !motion.grounded {
                if state.stage_elapsed < HUMAN_SMOKE_GROUND_SETTLE_TIMEOUT_S {
                    return;
                }
                report_human_smoke_failure(
                    &format!(
                        "player did not settle on the streamed natural-terrain collider (center_y={:.3}, expected_center_y={expected_center_height:.3}, surface_y={surface_y:.3}, vertical_speed_m_s={:.3}, vertical_error_m={vertical_error:.3})",
                        player_transform.translation.y, motion.vertical_speed
                    ),
                    &mut exit,
                );
                return;
            }

            if vertical_error > 0.35 {
                report_human_smoke_failure(
                    &format!(
                        "player was grounded away from the natural terrain surface (center_y={:.3}, expected={expected_center_height:.3}, surface_y={surface_y:.3})",
                        player_transform.translation.y
                    ),
                    &mut exit,
                );
                return;
            }

            let Some((camera_transform, camera, projection)) = cameras.iter().next() else {
                report_human_smoke_failure("third-person camera was not present", &mut exit);
                return;
            };
            let camera_distance = camera_transform
                .translation
                .distance(player_transform.translation);
            if camera_distance > 7.0 {
                report_human_smoke_failure(
                    "third-person camera did not follow the player",
                    &mut exit,
                );
                return;
            }

            let yaw_rotation = Quat::from_rotation_y(camera.yaw_radians);
            let camera_forward = yaw_rotation * Vec3::NEG_Z;
            let camera_right = yaw_rotation * Vec3::X;
            let camera_offset = camera_transform.translation - player_transform.translation;
            let behind_distance = -camera_offset.dot(camera_forward);
            let shoulder_offset = camera_offset.dot(camera_right);
            let height_offset = camera_offset.y;
            let expected_height_offset = config.camera.target_height_m + config.camera.height_m
                - config.player.capsule_height_m * 0.5;
            let camera_position_tolerance_m = 0.15;
            if (behind_distance - config.camera.distance_m).abs() > camera_position_tolerance_m
                || (shoulder_offset - config.camera.shoulder_offset_m).abs()
                    > camera_position_tolerance_m
                || (height_offset - expected_height_offset).abs() > camera_position_tolerance_m
            {
                report_human_smoke_failure(
                    &format!(
                        "third-person camera offset mismatch (behind={behind_distance:.3}/{:.3} m, shoulder={shoulder_offset:.3}/{:.3} m, height={height_offset:.3}/{expected_height_offset:.3} m)",
                        config.camera.distance_m, config.camera.shoulder_offset_m
                    ),
                    &mut exit,
                );
                return;
            }

            let expected_camera_forward =
                Quat::from_euler(EulerRot::YXZ, camera.yaw_radians, camera.pitch_radians, 0.0)
                    * Vec3::NEG_Z;
            if camera_transform
                .forward()
                .as_vec3()
                .dot(expected_camera_forward)
                < 0.999
            {
                report_human_smoke_failure(
                    "third-person camera orientation did not follow independent yaw/pitch",
                    &mut exit,
                );
                return;
            }

            let Projection::Perspective(perspective) = projection else {
                report_human_smoke_failure(
                    "third-person gameplay camera is not perspective-projected",
                    &mut exit,
                );
                return;
            };
            let expected_fov = config.camera.fov_degrees.to_radians();
            if (perspective.fov - expected_fov).abs() > 0.5_f32.to_radians() {
                report_human_smoke_failure(
                    &format!(
                        "third-person camera FOV mismatch (actual={:.2} deg, expected={:.2} deg)",
                        perspective.fov.to_degrees(),
                        config.camera.fov_degrees
                    ),
                    &mut exit,
                );
                return;
            }

            let Some((crosshair_visibility, crosshair_node, crosshair_background)) = crosshairs
                .iter()
                .find(|(visibility, _, _)| **visibility == Visibility::Visible)
            else {
                report_human_smoke_failure(
                    "gameplay crosshair was not visible in Simulation",
                    &mut exit,
                );
                return;
            };
            let crosshair_size = config.crosshair.size_px;
            let crosshair_is_centered = crosshair_node.position_type == PositionType::Absolute
                && crosshair_node.left == Val::Percent(50.0)
                && crosshair_node.top == Val::Percent(50.0)
                && crosshair_node.width == Val::Px(crosshair_size)
                && crosshair_node.height == Val::Px(crosshair_size)
                && crosshair_node.margin.left == Val::Px(-crosshair_size * 0.5)
                && crosshair_node.margin.top == Val::Px(-crosshair_size * 0.5);
            let expected_crosshair_color = Color::srgba(
                config.crosshair.color_srgba[0],
                config.crosshair.color_srgba[1],
                config.crosshair.color_srgba[2],
                config.crosshair.color_srgba[3],
            );
            if !crosshair_is_centered
                || config.crosshair.color_srgba != [1.0, 1.0, 1.0, 1.0]
                || crosshair_background.0 != expected_crosshair_color
                || *crosshair_visibility != Visibility::Visible
            {
                report_human_smoke_failure(
                    "gameplay crosshair was not a centered white configured-size marker",
                    &mut exit,
                );
                return;
            }

            state.camera_behind_distance_m = behind_distance;
            state.camera_shoulder_offset_m = shoulder_offset;
            state.camera_height_offset_m = height_offset;

            println!(
                "HUMAN_SMOKE_BASELINE_SUCCESS player_y={:.3} walk_m={:.3} run_m={:.3} camera_distance_m={camera_distance:.3} camera_behind_m={:.3} camera_shoulder_m={:.3} camera_height_m={:.3} direction_cases={} mouse_yaw_delta_deg={:.2} mouse_pitch_delta_deg={:.2}",
                player_transform.translation.y,
                state.walk_distance_m,
                state.run_distance_m,
                state.camera_behind_distance_m,
                state.camera_shoulder_offset_m,
                state.camera_height_offset_m,
                state.movement_case_index,
                state.mouse_yaw_delta_rad.to_degrees(),
                state.mouse_pitch_delta_rad.to_degrees()
            );

            let Some((_, head_transform)) = bones
                .iter()
                .find(|(bone, _)| bone.player == player_entity && bone.name == "Head")
            else {
                report_human_smoke_failure(
                    "authored Head bone was unavailable before the one-shot action test",
                    &mut exit,
                );
                return;
            };
            state.action_start_position = Some(player_transform.translation);
            state.action_start_head_rotation = Some(head_transform.rotation);
            state.action_player = Some(player_entity);
            state.action_started = false;
            state.action_completed = false;
            state.action_interrupted = false;
            state.action_event_invalid = false;
            state.action_head_motion_verified = false;
            state.action_head_delta_rad = 0.0;
            state.action_debug_elapsed_second = 0;
            state.stage = HumanSmokeStage::ActionTrigger;
            state.stage_elapsed = 0.0;
        }
        HumanSmokeStage::ActionTrigger => {}
        HumanSmokeStage::ActionPlayback => {
            let elapsed_second = state.stage_elapsed.floor() as u32;
            if elapsed_second > state.action_debug_elapsed_second {
                state.action_debug_elapsed_second = elapsed_second;
                println!(
                    "HUMAN_SMOKE_STAGE=nod_heartbeat elapsed_s={:.2} dt_s={:.4} total_s={:.2} active_action={} clock_clip={} phase={:.3} action_started={} action_completed={} head_delta_deg={:.2}",
                    state.stage_elapsed,
                    dt,
                    state.total_elapsed,
                    clock.active_action.as_ref().map_or("none", |action| action.name.as_str()),
                    clock.clip,
                    clock.phase,
                    state.action_started,
                    state.action_completed,
                    state.action_head_delta_rad.to_degrees(),
                );
            }
            if state.action_event_invalid {
                report_human_smoke_failure(
                    "nod action emitted an event for an unexpected animation clip",
                    &mut exit,
                );
                return;
            }
            if state.action_interrupted {
                report_human_smoke_failure(
                    "nod action was interrupted during its uninterrupted playback test",
                    &mut exit,
                );
                return;
            }

            let Some(binding) = config
                .action_bindings
                .iter()
                .find(|binding| binding.name == "nod")
            else {
                report_human_smoke_failure(
                    "the controller did not load the configured nod action binding",
                    &mut exit,
                );
                return;
            };
            if !binding.key.eq_ignore_ascii_case("n")
                || binding.clip != "nod"
                || binding.apply_root_motion
                || binding.track_camera_aim
            {
                report_human_smoke_failure(
                    "nod action binding must use N, disable root motion, and disable camera aim",
                    &mut exit,
                );
                return;
            }

            let Some(start_position) = state.action_start_position else {
                report_human_smoke_failure(
                    "nod action test did not capture its starting player transform",
                    &mut exit,
                );
                return;
            };
            let Some(start_head_rotation) = state.action_start_head_rotation else {
                report_human_smoke_failure(
                    "nod action test did not capture its starting Head pose",
                    &mut exit,
                );
                return;
            };
            let horizontal_root_delta = Vec2::new(
                player_transform.translation.x - start_position.x,
                player_transform.translation.z - start_position.z,
            )
            .length();
            if horizontal_root_delta > 0.02 {
                report_human_smoke_failure(
                    &format!(
                        "root-motion-disabled nod displaced the player by {horizontal_root_delta:.4} m"
                    ),
                    &mut exit,
                );
                return;
            }

            if let Some(active) = clock.active_action.as_ref() {
                if active.name != "nod" || active.clip != "nod" || clock.clip != "nod" {
                    report_human_smoke_failure(
                        &format!(
                            "N triggered an unexpected action (action={}, clip={})",
                            active.name, clock.clip
                        ),
                        &mut exit,
                    );
                    return;
                }
                if clock.track_camera_aim || clock.reverse {
                    report_human_smoke_failure(
                        "nod playback did not preserve its camera-aim and forward-playback policy",
                        &mut exit,
                    );
                    return;
                }

                let Some((_, head_transform)) = bones
                    .iter()
                    .find(|(bone, _)| bone.player == player_entity && bone.name == "Head")
                else {
                    report_human_smoke_failure(
                        "authored Head bone disappeared during nod playback",
                        &mut exit,
                    );
                    return;
                };
                let dot = start_head_rotation
                    .dot(head_transform.rotation)
                    .abs()
                    .clamp(0.0, 1.0);
                state.action_head_delta_rad = 2.0 * dot.acos();
                if clock.phase >= 0.28 && state.action_head_delta_rad >= 0.08 {
                    state.action_head_motion_verified = true;
                }
                if state.stage_elapsed > 2.5 && !state.action_head_motion_verified {
                    report_human_smoke_failure(
                        &format!(
                            "nod clip advanced without a measurable Head pose change (delta_deg={:.2})",
                            state.action_head_delta_rad.to_degrees()
                        ),
                        &mut exit,
                    );
                }
                return;
            }

            if state.action_completed {
                if !state.action_started {
                    report_human_smoke_failure(
                        "nod completion was observed without a Started event",
                        &mut exit,
                    );
                    return;
                }
                if !state.action_head_motion_verified {
                    report_human_smoke_failure(
                        "nod completed without the expected animated Head pose change",
                        &mut exit,
                    );
                    return;
                }
                if clock.clip != config.locomotion.idle_clip
                    || clock.reverse
                    || !clock.track_camera_aim
                {
                    report_human_smoke_failure(
                        &format!(
                            "nod did not return to idle locomotion (clip={}, reverse={}, track_aim={})",
                            clock.clip, clock.reverse, clock.track_camera_aim
                        ),
                        &mut exit,
                    );
                    return;
                }

                println!(
                    "HUMAN_SMOKE_STAGE=one_shot_nod started={} completed={} head_delta_deg={:.2} root_delta_m={:.4} return_clip={}",
                    state.action_started,
                    state.action_completed,
                    state.action_head_delta_rad.to_degrees(),
                    horizontal_root_delta,
                    clock.clip
                );
                println!("HUMAN_SMOKE_SUCCESS action=nod key=N");
                exit.write(AppExit::Success);
            } else if state.stage_elapsed > 2.5 {
                report_human_smoke_failure(
                    "nod did not complete and return to idle within 2.5 seconds",
                    &mut exit,
                );
            }
        }
    }
}

pub struct EntityPlugin;

impl Plugin for EntityPlugin {
    fn build(&self, app: &mut App) {
        let human_directory = app
            .world()
            .resource::<RuntimeConfig>()
            .paths
            .data_dir
            .join("entity_data")
            .join("human");
        let controller = match ControllerConfig::load(&human_directory) {
            Ok(config) => config,
            Err(error) => {
                error!(
                    "Human controller configuration failed: {error:#}. Player spawning will be disabled."
                );
                ControllerConfig::default()
            }
        };
        let animations = match AnimationLibrary::load(&human_directory.join("actions"), &controller)
        {
            Ok(library) => library,
            Err(error) => {
                error!(
                    "Human animation library failed: {error:#}. Locomotion will remain stationary."
                );
                AnimationLibrary::default()
            }
        };

        app.add_observer(mark_authored_model_instance_ready)
            .add_message::<AnimationActionEvent>()
            .insert_resource(controller)
            .insert_resource(animations)
            .add_systems(Startup, spawn_crosshair)
            .add_systems(Update, spawn_player.run_if(in_state(AppMode::Simulation)))
            .add_systems(OnExit(AppMode::Simulation), despawn_player)
            .add_systems(
                Update,
                (
                    apply_player_jump_impulse,
                    update_player_controller,
                    move_player_with_root_motion,
                    bind_authored_model,
                    animate_bones,
                    apply_head_aim,
                    follow_camera,
                    sync_crosshair,
                )
                    .chain()
                    .after(CameraUpdateSet)
                    .run_if(in_state(AppMode::Simulation)),
            );
    }
}

const PLAYER_SPAWN_CLEARANCE_M: f64 = 0.1;

/// Returns true when the circular horizontal footprint overlaps an X/Z-aligned surface cell.
fn circle_intersects_xz_bounds(
    center: DVec3,
    radius: f64,
    min_x: f64,
    max_x: f64,
    min_z: f64,
    max_z: f64,
) -> bool {
    let closest_x = center.x.clamp(min_x, max_x);
    let closest_z = center.z.clamp(min_z, max_z);
    let dx = center.x - closest_x;
    let dz = center.z - closest_z;
    dx * dx + dz * dz <= radius * radius
}

/// Samples the deterministic flat-platform generator without waiting for streamed colliders.
fn generated_platform_surface_y_at_spawn(
    center: DVec3,
    radius: f64,
    generation: &WorldGeneration,
) -> Option<f64> {
    let WorldGeneration::FlatPlatform {
        size_units,
        border_height_units,
        border_thickness_units,
    } = generation
    else {
        return None;
    };
    let size = i64::try_from(*size_units).ok()?;
    let min_cell = -(size / 2);
    let max_cell = min_cell + size;

    if center.x + radius <= min_cell as f64
        || center.x - radius >= max_cell as f64
        || center.z + radius <= min_cell as f64
        || center.z - radius >= max_cell as f64
    {
        return None;
    }

    let min_x = ((center.x - radius).floor() as i64).max(min_cell);
    let max_x = ((center.x + radius).floor() as i64).min(max_cell - 1);
    let min_z = ((center.z - radius).floor() as i64).max(min_cell);
    let max_z = ((center.z + radius).floor() as i64).min(max_cell - 1);
    let border_min = min_cell + i64::from(*border_thickness_units);
    let border_max = max_cell - i64::from(*border_thickness_units);
    let border_surface_y = f64::from(*border_height_units) + 1.0;
    let interior_surface_y = 1.0;
    let mut highest_surface_y: Option<f64> = None;

    for z in min_z..=max_z {
        for x in min_x..=max_x {
            if !circle_intersects_xz_bounds(
                center,
                radius,
                x as f64,
                (x + 1) as f64,
                z as f64,
                (z + 1) as f64,
            ) {
                continue;
            }

            let is_border = x < border_min || x >= border_max || z < border_min || z >= border_max;
            let surface_y = if is_border {
                border_surface_y
            } else {
                interior_surface_y
            };
            highest_surface_y =
                Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
        }
    }

    highest_surface_y
}

/// Samples natural terrain under the full player footprint before streamed meshes exist.
fn generated_natural_terrain_surface_y_at_spawn(
    center: DVec3,
    radius: f64,
    runtime: &RuntimeConfig,
) -> Option<f64> {
    if !matches!(
        runtime.world.generation.as_ref(),
        Some(WorldGeneration::NaturalTerrain { .. })
    ) {
        return None;
    }

    // Sample at half-cell spacing so local relief under the capsule rim is included,
    // rather than assuming the center column describes the full player footprint.
    let sample_spacing_m = (runtime.engine.grid.cell_size_world_units * 0.5).max(0.0625);
    let sample_count = (radius / sample_spacing_m).ceil() as i64;
    let radius_squared = radius * radius;
    let mut highest_surface_y: Option<f64> = None;

    for z in -sample_count..=sample_count {
        for x in -sample_count..=sample_count {
            let offset_x = x as f64 * sample_spacing_m;
            let offset_z = z as f64 * sample_spacing_m;
            if offset_x * offset_x + offset_z * offset_z > radius_squared {
                continue;
            }

            let surface_y = crate::terrain::sample_surface_height(
                runtime,
                center.x + offset_x,
                center.z + offset_z,
            )?;
            if !surface_y.is_finite() {
                return None;
            }
            highest_surface_y =
                Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
        }
    }

    highest_surface_y
}

/// Finds the highest static voxel top intersecting the player's capsule footprint.
fn highest_static_chunk_surface_y(
    chunk: &ChunkFile,
    components: &ComponentCatalog,
    center: DVec3,
    radius: f64,
) -> Result<Option<f64>> {
    let voxel_size = f64::from(chunk.voxel_size_m);
    let chunk_origin = DVec3::new(
        f64::from(chunk.coordinate[0]) * f64::from(chunk.dimensions[0]) * voxel_size,
        f64::from(chunk.coordinate[1]) * f64::from(chunk.dimensions[1]) * voxel_size,
        f64::from(chunk.coordinate[2]) * f64::from(chunk.dimensions[2]) * voxel_size,
    );
    let mut highest_surface_y: Option<f64> = None;

    for layer in &chunk.layers {
        let surface_y = chunk_origin.y + (f64::from(layer.y) + 1.0) * voxel_size;
        for (z, row) in layer.rows.iter().enumerate() {
            for (x, character) in row.chars().enumerate() {
                let palette_index = character.to_digit(16).ok_or_else(|| {
                    anyhow::anyhow!("chunk '{}' contains an invalid palette cell", chunk.id)
                })? as usize;
                if palette_index == 0 {
                    continue;
                }
                let definition_id = chunk.palette.get(palette_index).ok_or_else(|| {
                    anyhow::anyhow!(
                        "chunk '{}' references missing palette index {palette_index}",
                        chunk.id
                    )
                })?;
                let definition = components.definitions.get(definition_id).ok_or_else(|| {
                    anyhow::anyhow!(
                        "chunk '{}' references missing component '{definition_id}'",
                        chunk.id
                    )
                })?;
                if definition.body_type != BodyType::Static {
                    continue;
                }

                let min_x = chunk_origin.x + x as f64 * voxel_size;
                let min_z = chunk_origin.z + z as f64 * voxel_size;
                if !circle_intersects_xz_bounds(
                    center,
                    radius,
                    min_x,
                    min_x + voxel_size,
                    min_z,
                    min_z + voxel_size,
                ) {
                    continue;
                }

                highest_surface_y =
                    Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
            }
        }
    }

    Ok(highest_surface_y)
}

fn safe_spawn_feet_y(requested_feet_y: f64, highest_surface_y: Option<f64>) -> f64 {
    highest_surface_y.map_or(requested_feet_y, |surface_y| {
        requested_feet_y.max(surface_y + PLAYER_SPAWN_CLEARANCE_M)
    })
}

/// Resolves the configured absolute spawn point against all static terrain sources.
///
/// Authored chunk payloads are loaded and validated synchronously for the small spawn footprint.
/// Generated platforms are sampled from their deterministic recipe, so spawn safety does not
/// depend on the chunk-streaming queue or physics broad-phase timing.
fn resolve_player_spawn_position(
    runtime: &RuntimeConfig,
    requested_position_m: [f32; 3],
    capsule_radius_m: f32,
) -> Result<DVec3> {
    ensure!(
        requested_position_m.iter().all(|value| value.is_finite())
            && capsule_radius_m.is_finite()
            && capsule_radius_m > 0.0,
        "player spawn position and capsule radius must be finite, with a positive radius"
    );

    let requested = DVec3::from_array(requested_position_m.map(f64::from));
    let radius = f64::from(capsule_radius_m);
    let mut highest_surface_y = runtime.world.generation.as_ref().and_then(|generation| {
        generated_platform_surface_y_at_spawn(requested, radius, generation)
    });
    if let Some(natural_surface_y) =
        generated_natural_terrain_surface_y_at_spawn(requested, radius, runtime)
    {
        highest_surface_y = Some(
            highest_surface_y.map_or(natural_surface_y, |current| current.max(natural_surface_y)),
        );
    }

    for source in runtime.chunks.iter().filter(|source| !source.generated) {
        let voxel_size = f64::from(source.voxel_size_m);
        let min_x = f64::from(source.coordinate[0]) * f64::from(source.dimensions[0]) * voxel_size;
        let min_z = f64::from(source.coordinate[2]) * f64::from(source.dimensions[2]) * voxel_size;
        let max_x = min_x + f64::from(source.dimensions[0]) * voxel_size;
        let max_z = min_z + f64::from(source.dimensions[2]) * voxel_size;
        if !circle_intersects_xz_bounds(requested, radius, min_x, max_x, min_z, max_z) {
            continue;
        }

        let contents = fs::read_to_string(&source.path).map_err(|error| {
            anyhow::anyhow!("could not read terrain chunk '{}': {error}", source.id)
        })?;
        let chunk: ChunkFile = serde_json::from_str(&contents).map_err(|error| {
            anyhow::anyhow!(
                "terrain chunk '{}' contains invalid JSON: {error}",
                source.id
            )
        })?;
        validate_chunk_file(&chunk, source, &runtime.components).map_err(|error| {
            anyhow::anyhow!("terrain chunk '{}' failed validation: {error:#}", source.id)
        })?;

        if let Some(surface_y) =
            highest_static_chunk_surface_y(&chunk, &runtime.components, requested, radius)?
        {
            highest_surface_y =
                Some(highest_surface_y.map_or(surface_y, |current| current.max(surface_y)));
        }
    }

    let safe_feet_y = safe_spawn_feet_y(requested.y, highest_surface_y);
    Ok(DVec3::new(requested.x, safe_feet_y, requested.z))
}

#[allow(clippy::too_many_arguments)]
fn spawn_player(
    mut commands: Commands,
    config: Res<ControllerConfig>,
    animations: Res<AnimationLibrary>,
    runtime: Res<RuntimeConfig>,
    cameras: Query<&FreeFlyCamera>,
    origin: Res<WorldOrigin>,
    asset_server: Res<AssetServer>,
    grid: Res<GridSpec>,
    players: Query<Entity, With<PlayerCharacter>>,
    terrain_chunks: Query<(&TerrainChunkRoot, &Collider)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if !players.is_empty() {
        return;
    }

    // Natural terrain is streamed asynchronously. Do not let gravity start acting on the
    // character until the chunk containing its configured spawn point has a real Avian
    // collider in the ECS world. Sampling a future surface height alone is not support.
    if matches!(
        runtime.world.generation.as_ref(),
        Some(WorldGeneration::NaturalTerrain { .. })
    ) {
        let spawn_position = DVec3::from_array(config.player.spawn_position_m.map(f64::from));
        let collision_ready = terrain_chunks
            .iter()
            .any(|(terrain, _collider)| terrain.covers_world_position(spawn_position, *grid));
        if !collision_ready {
            return;
        }
    }

    if animations.clips.is_empty() {
        error!("Cannot spawn the human player because no action JSONs were loaded.");
        return;
    }
    if let Err(error) = validate_required_movement_assets(&config, &animations) {
        error!("Cannot spawn the human player because movement assets are invalid: {error:#}");
        return;
    }
    if let Err(error) = validate_action_assets(&config, &animations) {
        error!("Cannot spawn the human player because action bindings are invalid: {error:#}");
        return;
    }
    let initial_yaw = cameras
        .iter()
        .next()
        .map(|camera| camera.yaw_radians)
        .unwrap_or(0.0);
    let half_height = config.player.capsule_height_m * 0.5;
    let spawn_absolute = match resolve_player_spawn_position(
        &runtime,
        config.player.spawn_position_m,
        config.player.capsule_radius_m,
    ) {
        Ok(position) => position,
        Err(error) => {
            error!(
                "Cannot spawn the human player because terrain-safe placement failed: {error:#}"
            );
            return;
        }
    };
    if spawn_absolute.y > f64::from(config.player.spawn_position_m[1]) {
        info!(
            "Adjusted human spawn height from {:.3} m to {:.3} m to clear known terrain.",
            config.player.spawn_position_m[1], spawn_absolute.y
        );
    }
    let spawn_feet = (spawn_absolute - origin.0).as_vec3();
    let player = commands
        .spawn((
            Name::new("Human Player"),
            PlayerCharacter,
            RigidBody::Dynamic,
            LockedAxes::ROTATION_LOCKED,
            LinearDamping(0.0),
            GravityScale(1.0),
            ConstantLinearAcceleration(Vec3::ZERO),
            Mass(config.player.mass_kg),
            // capsule_height_m is the total tip-to-tip height; Avian's second argument is the
            // cylindrical segment height excluding the two hemispherical caps.
            Collider::capsule(
                config.player.capsule_radius_m,
                config.player.capsule_height_m - 2.0 * config.player.capsule_radius_m,
            ),
            Transform {
                translation: spawn_feet + Vec3::Y * half_height,
                rotation: Quat::from_rotation_y(initial_yaw),
                ..default()
            },
            GlobalTransform::default(),
            Visibility::Inherited,
            RootMotionIntent::default(),
            PlayerMotion::default(),
            AnimationClock {
                clip: config.locomotion.idle_clip.clone(),
                phase: 0.0,
                reverse: false,
                track_camera_aim: config.locomotion.idle_tracks_camera_aim,
                body_yaw: initial_yaw,
                transition_from_clip: None,
                transition_from_phase: 0.0,
                transition_from_reverse: false,
                transition_from_looping: false,
                transition_from_root_motion_enabled: false,
                transition_from_pose: HashMap::new(),
                transition_elapsed_s: 0.0,
                transition_from_root_velocity_local: Vec3::ZERO,
                last_root_velocity_local: Vec3::ZERO,
                looping: true,
                root_motion_enabled: true,
                active_action: None,
            },
        ))
        .id();

    // The source rig is Z-up. This configurable parent transform converts the entire
    // authored skeleton into Bevy's Y-up character-local space without rewriting any clip.
    let rig_space = commands
        .spawn((
            Name::new("Human Rig Space"),
            Transform {
                translation: Vec3::NEG_Y * half_height,
                rotation: rig_space_rotation(&config),
                ..default()
            },
            GlobalTransform::default(),
            Visibility::Inherited,
            ChildOf(player),
        ))
        .id();

    let procedural_root = commands
        .spawn((
            Name::new("Human Procedural Rig"),
            ProceduralRigRoot { player },
            Transform::IDENTITY,
            GlobalTransform::default(),
            if config.model.use_procedural_fallback {
                Visibility::Visible
            } else {
                Visibility::Hidden
            },
            ChildOf(rig_space),
        ))
        .id();

    if config.model.enabled {
        let asset_path = AssetPath::parse(&config.model.gltf_scene_path).into_owned();
        let model_handle =
            asset_server.load::<WorldAsset>(GltfAssetLabel::Scene(0).from_asset(asset_path));
        commands.spawn((
            Name::new("Human Authored GLB"),
            ModelRigRoot {
                player,
                handle: model_handle.clone(),
                instance_ready: false,
                resolved: false,
            },
            WorldAssetRoot(model_handle),
            Transform::IDENTITY,
            GlobalTransform::default(),
            Visibility::Hidden,
            ChildOf(rig_space),
        ));
    }

    let mut bone_entities = HashMap::<String, Entity>::new();
    let mut pending_bones = config.bones.iter().collect::<Vec<_>>();
    while !pending_bones.is_empty() {
        let Some(ready_index) = pending_bones.iter().position(|bone| {
            bone.parent
                .as_ref()
                .is_none_or(|parent| bone_entities.contains_key(parent))
        }) else {
            error!("Cannot instantiate human rig: unresolved or cyclic parent references remain.");
            break;
        };
        let bone = pending_bones.remove(ready_index);
        let parent = bone
            .parent
            .as_ref()
            .and_then(|parent| bone_entities.get(parent))
            .copied()
            .unwrap_or(procedural_root);
        let entity = commands
            .spawn((
                Name::new(bone.name.clone()),
                RigBone {
                    player,
                    name: bone.name.clone(),
                    rest_transform: Transform::IDENTITY,
                },
                Transform::IDENTITY,
                GlobalTransform::default(),
                Visibility::Inherited,
                ChildOf(parent),
            ))
            .id();
        bone_entities.insert(bone.name.clone(), entity);
    }

    for part in &config.visuals {
        let Some(&bone_entity) = bone_entities.get(&part.bone) else {
            continue;
        };
        let dimensions = part.dimensions_m;
        let mesh = match part.shape {
            PrimitiveShape::Cuboid => {
                Mesh::from(Cuboid::new(dimensions[0], dimensions[1], dimensions[2]))
            }
            PrimitiveShape::Sphere => Mesh::from(Sphere::new(dimensions[0])),
            PrimitiveShape::Capsule => Mesh::from(Capsule3d::new(dimensions[0], dimensions[1])),
        };
        let material = StandardMaterial {
            base_color: Color::srgba(
                part.color_srgba[0],
                part.color_srgba[1],
                part.color_srgba[2],
                part.color_srgba[3],
            ),
            perceptual_roughness: 0.78,
            ..default()
        };
        commands.spawn((
            Name::new(part.name.clone()),
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials.add(material)),
            Transform::from_translation(Vec3::from_array(part.offset_m)),
            GlobalTransform::default(),
            ChildOf(bone_entity),
        ));
    }

    info!(
        "Spawned human player with {} rig bones and {} procedural visual parts",
        config.bones.len(),
        config.visuals.len()
    );
}

fn despawn_player(mut commands: Commands, players: Query<Entity, With<PlayerCharacter>>) {
    for player in &players {
        commands.entity(player).despawn();
    }
}

fn spawn_crosshair(mut commands: Commands, config: Res<ControllerConfig>) {
    commands.spawn((
        PlayerCameraCrosshair,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            top: Val::Percent(50.0),
            width: Val::Px(config.crosshair.size_px),
            height: Val::Px(config.crosshair.size_px),
            margin: UiRect::all(Val::Px(-config.crosshair.size_px * 0.5)),
            border_radius: BorderRadius::MAX,
            ..default()
        },
        BackgroundColor(Color::srgba(
            config.crosshair.color_srgba[0],
            config.crosshair.color_srgba[1],
            config.crosshair.color_srgba[2],
            config.crosshair.color_srgba[3],
        )),
        Visibility::Hidden,
    ));
}

fn key_pressed(keys: &ButtonInput<KeyCode>, configured_key: &str) -> bool {
    movement_key_codes(configured_key)
        .into_iter()
        .any(|key| keys.pressed(key))
}

fn key_just_pressed(keys: &ButtonInput<KeyCode>, configured_key: &str) -> bool {
    movement_key_codes(configured_key)
        .into_iter()
        .any(|key| keys.just_pressed(key))
}

fn action_key_code(configured_key: &str) -> Option<KeyCode> {
    match configured_key.trim().to_ascii_lowercase().as_str() {
        "a" | "key_a" => Some(KeyCode::KeyA),
        "b" | "key_b" => Some(KeyCode::KeyB),
        "c" | "key_c" => Some(KeyCode::KeyC),
        "d" | "key_d" => Some(KeyCode::KeyD),
        "e" | "key_e" => Some(KeyCode::KeyE),
        "f" | "key_f" => Some(KeyCode::KeyF),
        "g" | "key_g" => Some(KeyCode::KeyG),
        "h" | "key_h" => Some(KeyCode::KeyH),
        "i" | "key_i" => Some(KeyCode::KeyI),
        "j" | "key_j" => Some(KeyCode::KeyJ),
        "k" | "key_k" => Some(KeyCode::KeyK),
        "l" | "key_l" => Some(KeyCode::KeyL),
        "m" | "key_m" => Some(KeyCode::KeyM),
        "n" | "key_n" => Some(KeyCode::KeyN),
        "o" | "key_o" => Some(KeyCode::KeyO),
        "p" | "key_p" => Some(KeyCode::KeyP),
        "q" | "key_q" => Some(KeyCode::KeyQ),
        "r" | "key_r" => Some(KeyCode::KeyR),
        "s" | "key_s" => Some(KeyCode::KeyS),
        "t" | "key_t" => Some(KeyCode::KeyT),
        "u" | "key_u" => Some(KeyCode::KeyU),
        "v" | "key_v" => Some(KeyCode::KeyV),
        "w" | "key_w" => Some(KeyCode::KeyW),
        "x" | "key_x" => Some(KeyCode::KeyX),
        "y" | "key_y" => Some(KeyCode::KeyY),
        "z" | "key_z" => Some(KeyCode::KeyZ),
        "0" | "digit0" => Some(KeyCode::Digit0),
        "1" | "digit1" => Some(KeyCode::Digit1),
        "2" | "digit2" => Some(KeyCode::Digit2),
        "3" | "digit3" => Some(KeyCode::Digit3),
        "4" | "digit4" => Some(KeyCode::Digit4),
        "5" | "digit5" => Some(KeyCode::Digit5),
        "6" | "digit6" => Some(KeyCode::Digit6),
        "7" | "digit7" => Some(KeyCode::Digit7),
        "8" | "digit8" => Some(KeyCode::Digit8),
        "9" | "digit9" => Some(KeyCode::Digit9),
        "space" => Some(KeyCode::Space),
        "enter" | "return" => Some(KeyCode::Enter),
        "tab" => Some(KeyCode::Tab),
        "escape" | "esc" => Some(KeyCode::Escape),
        "f1" => Some(KeyCode::F1),
        "f2" => Some(KeyCode::F2),
        "f3" => Some(KeyCode::F3),
        "f4" => Some(KeyCode::F4),
        "f5" => Some(KeyCode::F5),
        "f6" => Some(KeyCode::F6),
        "f7" => Some(KeyCode::F7),
        "f8" => Some(KeyCode::F8),
        "f9" => Some(KeyCode::F9),
        "f10" => Some(KeyCode::F10),
        "f11" => Some(KeyCode::F11),
        "f12" => Some(KeyCode::F12),
        _ => None,
    }
}

fn movement_key_codes(configured_key: &str) -> Vec<KeyCode> {
    match configured_key.trim().to_ascii_lowercase().as_str() {
        "shift" => vec![KeyCode::ShiftLeft, KeyCode::ShiftRight],
        "shift_left" => vec![KeyCode::ShiftLeft],
        "shift_right" => vec![KeyCode::ShiftRight],
        "control" | "ctrl" => vec![KeyCode::ControlLeft, KeyCode::ControlRight],
        "control_left" | "ctrl_left" => vec![KeyCode::ControlLeft],
        "control_right" | "ctrl_right" => vec![KeyCode::ControlRight],
        _ => action_key_code(configured_key).into_iter().collect(),
    }
}

fn direction_sector(input: Vec2, sectors: &[DirectionSectorDefinition]) -> Option<&str> {
    let direction = input.normalize_or_zero();
    if direction == Vec2::ZERO {
        return None;
    }
    sectors
        .iter()
        .filter_map(|sector| {
            let sector_direction = Vec2::from_array(sector.direction).normalize_or_zero();
            let alignment = direction.dot(sector_direction);
            let minimum_alignment = sector.half_angle_degrees.to_radians().cos();
            (alignment + 1.0e-4 >= minimum_alignment).then_some((alignment, sector.name.as_str()))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| name)
}

fn shortest_angle(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

fn animation_transition_weight(elapsed_s: f32, duration_s: f32) -> f32 {
    if !duration_s.is_finite() || duration_s <= 0.0 {
        return 1.0;
    }
    let t = (elapsed_s / duration_s).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn animation_transition_is_active(clock: &AnimationClock, duration_s: f32) -> bool {
    duration_s.is_finite()
        && duration_s > 0.0
        && clock.transition_elapsed_s < duration_s
        && (clock.transition_from_clip.is_some() || !clock.transition_from_pose.is_empty())
}

fn clear_animation_transition(clock: &mut AnimationClock) {
    clock.transition_from_clip = None;
    clock.transition_from_phase = 0.0;
    clock.transition_from_reverse = false;
    clock.transition_from_looping = false;
    clock.transition_from_root_motion_enabled = false;
    clock.transition_from_pose.clear();
    clock.transition_elapsed_s = 0.0;
    clock.transition_from_root_velocity_local = Vec3::ZERO;
}

fn begin_animation_transition(
    player_entity: Entity,
    clock: &mut AnimationClock,
    config: &ControllerConfig,
    motion: &PlayerMotion,
    bones: &Query<(&RigBone, &Transform), Without<PlayerCharacter>>,
) {
    if config.locomotion.transition_duration_s <= 0.0 {
        clear_animation_transition(clock);
        return;
    }

    let source_is_looping = clock.looping;
    let source_root_motion_enabled = clock.root_motion_enabled;
    let was_transitioning =
        animation_transition_is_active(clock, config.locomotion.transition_duration_s);
    if was_transitioning {
        let mut snapshot = HashMap::new();
        for (bone, bone_transform) in bones.iter() {
            if bone.player == player_entity {
                snapshot.insert(
                    bone.name.clone(),
                    remove_head_aim_from_pose(config, clock, motion, &bone.name, *bone_transform),
                );
            }
        }
        clock.transition_from_pose = snapshot;
        clock.transition_from_clip = None;
        clock.transition_from_looping = false;
        if clock.transition_from_pose.is_empty() {
            // Before the rig binds, retain a sampleable source rather than an empty snapshot.
            clock.transition_from_clip = Some(clock.clip.clone());
            clock.transition_from_phase = clock.phase;
            clock.transition_from_reverse = clock.reverse;
            clock.transition_from_looping = source_is_looping;
            clock.transition_from_root_motion_enabled = source_root_motion_enabled;
        } else {
            // The captured pose and velocity already represent the blended output.
            clock.transition_from_root_motion_enabled = true;
        }
    } else {
        clock.transition_from_clip = Some(clock.clip.clone());
        clock.transition_from_phase = clock.phase;
        clock.transition_from_reverse = clock.reverse;
        clock.transition_from_looping = source_is_looping;
        clock.transition_from_root_motion_enabled = source_root_motion_enabled;
        clock.transition_from_pose.clear();
    }
    clock.transition_from_root_velocity_local = clock.last_root_velocity_local;
    clock.transition_elapsed_s = 0.0;
}

fn root_motion_delta_with_transition(
    clock: &mut AnimationClock,
    animations: &AnimationLibrary,
    target_root_delta: Vec3,
    dt: f32,
    transition_duration_s: f32,
) -> Vec3 {
    let transition_was_active = animation_transition_is_active(clock, transition_duration_s);
    let previous_transition_phase = clock.transition_from_phase;
    if dt > 0.0 {
        if clock.transition_from_clip.is_some() && clock.transition_from_looping {
            clock.transition_from_phase += if clock.transition_from_reverse {
                -dt
            } else {
                dt
            };
        }
        if transition_was_active {
            clock.transition_elapsed_s += dt;
        }
    }

    let root_delta = if transition_was_active {
        let source_root_delta = if let Some(source_name) = &clock.transition_from_clip {
            if clock.transition_from_looping && clock.transition_from_root_motion_enabled {
                animations
                    .clips
                    .get(source_name)
                    .map(|source| {
                        source
                            .root_motion
                            .delta(previous_transition_phase, clock.transition_from_phase)
                    })
                    .unwrap_or_else(|| clock.transition_from_root_velocity_local * dt)
            } else {
                // One-shots hold their captured pose; fade their last actual velocity without wrapping.
                clock.transition_from_root_velocity_local * dt
            }
        } else {
            clock.transition_from_root_velocity_local * dt
        };
        source_root_delta.lerp(
            target_root_delta,
            animation_transition_weight(clock.transition_elapsed_s, transition_duration_s),
        )
    } else {
        target_root_delta
    };

    clock.last_root_velocity_local = if dt > 0.0 {
        root_delta / dt
    } else {
        Vec3::ZERO
    };
    if transition_was_active && clock.transition_elapsed_s >= transition_duration_s {
        clear_animation_transition(clock);
    }
    root_delta
}

fn advance_one_shot_phase(phase: f32, dt: f32, duration: f32) -> f32 {
    if !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let phase = if phase.is_finite() {
        phase.clamp(0.0, duration)
    } else {
        0.0
    };
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    (phase + dt).min(duration)
}

fn one_shot_is_finished(phase: f32, duration: f32) -> bool {
    duration.is_finite() && duration > 0.0 && phase >= duration
}

fn animation_action_can_interrupt(
    active: &AnimationActionBinding,
    requested: &AnimationActionBinding,
) -> bool {
    active.interruptible && requested.priority > active.priority
}

fn requested_animation_action<'a>(
    keys: &ButtonInput<KeyCode>,
    bindings: &'a [AnimationActionBinding],
) -> Option<&'a AnimationActionBinding> {
    bindings
        .iter()
        .filter(|binding| action_key_code(&binding.key).is_some_and(|key| keys.just_pressed(key)))
        .min_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.name.cmp(&b.name))
        })
}

fn reset_fall_timers(motion: &mut PlayerMotion) {
    motion.fall_elapsed_s = 0.0;
    motion.fall_animation_elapsed_s = 0.0;
    motion.fall_animation_started = false;
}

const GROUND_CONTACT_UPWARD_VELOCITY_EPSILON_M_S: f32 = 1.0e-4;

fn ground_probe_confirms_ground(ground_contact: bool, vertical_velocity: f32) -> bool {
    ground_contact && vertical_velocity <= GROUND_CONTACT_UPWARD_VELOCITY_EPSILON_M_S
}

/// Returns the gravity component tangent to a contacted surface.
/// Its negation cancels passive downhill acceleration without changing normal gravity.
fn ground_tangent_gravity(gravity: Vec3, ground_normal: Vec3) -> Vec3 {
    let normal = ground_normal.normalize_or_zero();
    if normal == Vec3::ZERO {
        return Vec3::ZERO;
    }
    gravity - normal * gravity.dot(normal)
}

fn can_start_ground_jump(grounded: bool, flying: bool, vertical_velocity: f32) -> bool {
    grounded && !flying && vertical_velocity.abs() <= GROUND_CONTACT_UPWARD_VELOCITY_EPSILON_M_S
}

fn can_request_ground_jump(
    jump_pressed: bool,
    flight_toggle_pressed: bool,
    camera_available: bool,
    grounded: bool,
    flying: bool,
    vertical_velocity: f32,
) -> bool {
    jump_pressed
        && !flight_toggle_pressed
        && camera_available
        && can_start_ground_jump(grounded, flying, vertical_velocity)
}

fn apply_player_jump_impulse(
    keys: Res<ButtonInput<KeyCode>>,
    menu: Res<MenuState>,
    config: Res<ControllerConfig>,
    cameras: Query<(), With<FreeFlyCamera>>,
    mut players: Query<(&mut PlayerMotion, Forces), With<PlayerCharacter>>,
) {
    let jump_pressed = key_just_pressed(&keys, &config.input.jump);
    let flight_toggle_pressed = key_just_pressed(&keys, &config.input.fly);
    let camera_available = !cameras.is_empty();

    for (mut motion, mut forces) in &mut players {
        motion.jump_requested = false;
        if menu.visible {
            continue;
        }

        if !can_request_ground_jump(
            jump_pressed,
            flight_toggle_pressed,
            camera_available,
            motion.grounded,
            motion.fly_enabled,
            forces.linear_velocity().y,
        ) {
            continue;
        }

        // This is the only jump-related physics change: one mass-aware upward impulse.
        // Avian continues to integrate gravity and every subsequent vertical update.
        forces.apply_linear_impulse(Vec3::Y * config.jump.impulse_n_s);
        motion.grounded = false;
        motion.jump_requested = true;
        reset_fall_timers(&mut motion);
    }
}

fn advance_fall_animation_state(
    motion: &mut PlayerMotion,
    dt: f32,
    fall_start_delay_s: f32,
    landing_min_fall_animation_s: f32,
) -> FallAnimationTransition {
    if motion.fly_enabled {
        reset_fall_timers(motion);
        return FallAnimationTransition::None;
    }
    if motion.grounded {
        let should_land = motion.fall_animation_started
            && motion.fall_animation_elapsed_s > landing_min_fall_animation_s;
        reset_fall_timers(motion);
        return if should_land {
            FallAnimationTransition::Landed
        } else {
            FallAnimationTransition::None
        };
    }
    if motion.vertical_speed >= 0.0 {
        reset_fall_timers(motion);
        return FallAnimationTransition::None;
    }
    if motion.fall_animation_started {
        motion.fall_animation_elapsed_s += dt.max(0.0);
        FallAnimationTransition::None
    } else {
        motion.fall_elapsed_s += dt.max(0.0);
        if motion.fall_elapsed_s > fall_start_delay_s {
            motion.fall_animation_started = true;
            motion.fall_animation_elapsed_s = 0.0;
            FallAnimationTransition::Started
        } else {
            FallAnimationTransition::None
        }
    }
}

fn internal_animation_action(name: &str, clip: &str, priority: u8) -> AnimationActionBinding {
    AnimationActionBinding {
        name: name.to_owned(),
        clip: clip.to_owned(),
        key: String::new(),
        priority,
        interruptible: true,
        apply_root_motion: false,
        track_camera_aim: true,
    }
}

fn start_animation_action(
    player_entity: Entity,
    clock: &mut AnimationClock,
    config: &ControllerConfig,
    motion: &PlayerMotion,
    bones: &Query<(&RigBone, &Transform), Without<PlayerCharacter>>,
    action: AnimationActionBinding,
) -> Option<AnimationActionBinding> {
    begin_animation_transition(player_entity, clock, config, motion, bones);
    let interrupted = clock.active_action.take();
    clock.active_action = Some(action.clone());
    clock.clip = action.clip;
    clock.phase = 0.0;
    clock.reverse = false;
    clock.looping = false;
    clock.root_motion_enabled = action.apply_root_motion;
    clock.track_camera_aim = action.track_camera_aim;
    interrupted
}

fn advance_stationary_transition(clock: &mut AnimationClock, dt: f32, transition_duration_s: f32) {
    if dt <= 0.0 {
        return;
    }
    if clock.transition_from_clip.is_some() && clock.transition_from_looping {
        clock.transition_from_phase += if clock.transition_from_reverse {
            -dt
        } else {
            dt
        };
    }
    if animation_transition_is_active(clock, transition_duration_s) {
        clock.transition_elapsed_s += dt;
    }
}

fn update_head_aim(
    config: &ControllerConfig,
    clock: &AnimationClock,
    motion: &mut PlayerMotion,
    camera_yaw: f32,
    camera_pitch: f32,
    dt: f32,
) {
    let target_aim = if clock.track_camera_aim {
        Vec2::new(
            shortest_angle(clock.body_yaw, camera_yaw).clamp(
                -config.head_aim.max_yaw_degrees.to_radians(),
                config.head_aim.max_yaw_degrees.to_radians(),
            ),
            camera_pitch.clamp(
                -config.head_aim.max_pitch_down_degrees.to_radians(),
                config.head_aim.max_pitch_up_degrees.to_radians(),
            ),
        )
    } else {
        Vec2::ZERO
    };
    let aim_alpha = 1.0 - (-config.head_aim.smoothing * dt).exp();
    motion.aim_angles = motion.aim_angles.lerp(target_aim, aim_alpha);
}

fn blend_animation_pose(from: Transform, to: Transform, weight: f32) -> Transform {
    Transform {
        translation: from.translation.lerp(to.translation, weight),
        rotation: from.rotation.slerp(to.rotation, weight).normalize(),
        scale: from.scale.lerp(to.scale, weight),
    }
}

fn remove_head_aim_from_pose(
    config: &ControllerConfig,
    clock: &AnimationClock,
    motion: &PlayerMotion,
    bone_name: &str,
    mut pose: Transform,
) -> Transform {
    if !clock.track_camera_aim {
        return pose;
    }
    let Some(weight) = config
        .head_aim
        .bones
        .iter()
        .find(|entry| entry.name == bone_name)
        .map(|entry| entry.weight)
    else {
        return pose;
    };
    let yaw_axis = Vec3::from_array(config.head_aim.yaw_axis).normalize_or_zero();
    let pitch_axis = Vec3::from_array(config.head_aim.pitch_axis).normalize_or_zero();
    let yaw = Quat::from_axis_angle(yaw_axis, motion.aim_angles.x * weight);
    let pitch = Quat::from_axis_angle(pitch_axis, motion.aim_angles.y * weight);
    pose.rotation = (pose.rotation * pitch.inverse() * yaw.inverse()).normalize();
    pose
}

fn sample_animation_bone_pose(
    config: &ControllerConfig,
    clip: &AnimationClip,
    bone_name: &str,
    rest_transform: Transform,
    phase: f32,
    looping: bool,
    extract_root_motion: bool,
) -> Transform {
    let Some(track) = clip.tracks.get(bone_name) else {
        return rest_transform;
    };
    let mut pose = if looping {
        track.sample_looping(phase, clip.duration)
    } else {
        track.sample_once(phase, clip.duration)
    };

    // Authored horizontal root displacement is moved to the character collider exactly once.
    if extract_root_motion
        && bone_name == config.root_motion.root_bone
        && clip.root_motion.source == RootMotionSource::Authored
    {
        let initial = track.sample(track.times[0]).translation;
        let up = Vec3::from_array(config.root_motion.up_axis).normalize();
        let rig_space = rig_space_rotation(config);
        let delta_in_character_space = rig_space * (pose.translation - initial);
        let horizontal_delta = delta_in_character_space - up * delta_in_character_space.dot(up);
        pose.translation -= rig_space.inverse() * horizontal_delta;
    }
    pose
}

#[allow(clippy::too_many_arguments)]
fn update_player_controller(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    menu: Res<MenuState>,
    time: Res<Time>,
    config: Res<ControllerConfig>,
    animations: Res<AnimationLibrary>,
    cameras: Query<&FreeFlyCamera>,
    mut action_events: MessageWriter<AnimationActionEvent>,
    mut players: PlayerControllerQuery<'_, '_>,
    bones: Query<(&RigBone, &Transform), Without<PlayerCharacter>>,
) {
    let Some(camera) = cameras.iter().next() else {
        return;
    };
    let camera_yaw = camera.yaw_radians;
    let camera_pitch = camera.pitch_radians;
    let dt = time.delta_secs().max(0.0);
    let camera_rotation = Quat::from_rotation_y(camera_yaw);
    let camera_forward = camera_rotation * Vec3::NEG_Z;
    let camera_right = camera_rotation * Vec3::X;

    for (
        player_entity,
        mut transform,
        mut clock,
        mut intent,
        mut motion,
        mut linear_velocity,
        mut gravity_scale,
    ) in &mut players
    {
        // Avian owns vertical velocity. This cache feeds animation-state logic;
        // gravity is never integrated manually by the character controller.
        motion.vertical_speed = linear_velocity.y;

        if menu.visible {
            intent.0 = Vec3::ZERO;
            clock.last_root_velocity_local = Vec3::ZERO;
            continue;
        }

        let mut input = Vec2::ZERO;
        if key_pressed(&keys, &config.input.forward) {
            input.y += 1.0;
        }
        if key_pressed(&keys, &config.input.backward) {
            input.y -= 1.0;
        }
        if key_pressed(&keys, &config.input.right) {
            input.x += 1.0;
        }
        if key_pressed(&keys, &config.input.left) {
            input.x -= 1.0;
        }
        let has_directional_input = input.length() > config.locomotion.direction_deadzone;
        if has_directional_input {
            input = input.normalize();
        }
        let sector = if has_directional_input {
            direction_sector(input, &config.locomotion.sectors)
        } else {
            None
        };
        let moving = sector.is_some();

        // Flight remains available during normal falling, but cannot interrupt the
        // takeoff pose: jump holds until landing or the fall animation takes over.
        let takeoff_action_active = clock
            .active_action
            .as_ref()
            .is_some_and(|active| active.name == "jump");
        if !takeoff_action_active && key_just_pressed(&keys, &config.input.fly) {
            motion.fly_enabled = !motion.fly_enabled;
            reset_fall_timers(&mut motion);
            if motion.fly_enabled {
                commands
                    .entity(player_entity)
                    .insert(CustomPositionIntegration);
                gravity_scale.0 = 0.0;
                linear_velocity.y = 0.0;
                motion.vertical_speed = 0.0;
                if let Some(interrupted) = clock.active_action.take() {
                    action_events.write(AnimationActionEvent {
                        player: player_entity,
                        action: interrupted.name,
                        clip: interrupted.clip,
                        status: AnimationActionEventStatus::Interrupted,
                    });
                }
            } else if !motion.grounded {
                commands
                    .entity(player_entity)
                    .remove::<CustomPositionIntegration>();
                gravity_scale.0 = 1.0;
                linear_velocity.y = 0.0;
                motion.vertical_speed = 0.0;
            } else {
                commands
                    .entity(player_entity)
                    .remove::<CustomPositionIntegration>();
                gravity_scale.0 = 1.0;
            }
        }

        if motion.fly_enabled {
            if let Some(interrupted) = clock.active_action.take() {
                action_events.write(AnimationActionEvent {
                    player: player_entity,
                    action: interrupted.name,
                    clip: interrupted.clip,
                    status: AnimationActionEventStatus::Interrupted,
                });
            }

            let fly_sprinting = moving && key_pressed(&keys, &config.input.run);
            let flight_rules = if fly_sprinting {
                &config.locomotion.run_sectors
            } else {
                &config.locomotion.fly_sectors
            };
            let fly_rule = if moving {
                flight_rules
                    .get(sector.unwrap_or("forward"))
                    .copied()
                    .unwrap_or_default()
            } else {
                MovementRule {
                    reverse_playback: false,
                    face_opposite_travel: false,
                    track_camera_aim: true,
                }
            };
            let target_clip = if !moving {
                config.air_movement.fly_idle_clip.as_str()
            } else if fly_sprinting {
                config.air_movement.fly_sprint_clip.as_str()
            } else if input.y < -0.1 {
                config.air_movement.fly_backward_clip.as_str()
            } else {
                config.air_movement.fly_forward_clip.as_str()
            };
            if clock.clip != target_clip
                || clock.reverse != fly_rule.reverse_playback
                || !clock.looping
            {
                begin_animation_transition(player_entity, &mut clock, &config, &motion, &bones);
                clock.clip = target_clip.to_owned();
                clock.phase = 0.0;
                clock.reverse = fly_rule.reverse_playback;
                clock.looping = true;
                clock.root_motion_enabled = false;
                clock.active_action = None;
                clock.track_camera_aim = fly_rule.track_camera_aim;
                clock.transition_from_root_motion_enabled = false;
                clock.transition_from_root_velocity_local = Vec3::ZERO;
            }

            let travel_direction =
                (camera_forward * input.y + camera_right * input.x).normalize_or_zero();
            let flight_speed = config.air_movement.fly_horizontal_speed_m_s
                * if fly_sprinting {
                    config.air_movement.fly_sprint_speed_multiplier
                } else {
                    1.0
                };
            let horizontal_velocity = travel_direction * flight_speed;
            let ascend = if key_pressed(&keys, &config.input.jump) {
                1.0
            } else {
                0.0
            };
            let descend = if key_pressed(&keys, &config.input.sneak) {
                1.0
            } else {
                0.0
            };
            motion.vertical_speed = (ascend - descend) * config.air_movement.fly_vertical_speed_m_s;
            linear_velocity.y = motion.vertical_speed;

            if moving {
                let mut target_yaw = (-travel_direction.x).atan2(-travel_direction.z);
                if fly_rule.face_opposite_travel {
                    target_yaw += std::f32::consts::PI;
                }
                let turn_alpha = 1.0 - (-config.player.turn_smoothing * dt).exp();
                let target_rotation = Quat::from_rotation_y(target_yaw);
                transform.rotation = transform
                    .rotation
                    .slerp(target_rotation, turn_alpha)
                    .normalize();
            }
            clock.body_yaw = transform.rotation.to_euler(EulerRot::YXZ).0;

            if dt > 0.0 {
                clock.phase += dt;
            }
            clock.track_camera_aim = fly_rule.track_camera_aim;
            clock.root_motion_enabled = false;
            clock.last_root_velocity_local = Vec3::ZERO;
            intent.0 = horizontal_velocity * dt;
            advance_stationary_transition(&mut clock, dt, config.locomotion.transition_duration_s);
            update_head_aim(&config, &clock, &mut motion, camera_yaw, camera_pitch, dt);
            continue;
        }

        if motion.jump_requested {
            let jump_action = internal_animation_action("jump", &config.jump.clip, u8::MAX);
            if let Some(interrupted) = start_animation_action(
                player_entity,
                &mut clock,
                &config,
                &motion,
                &bones,
                jump_action,
            ) {
                action_events.write(AnimationActionEvent {
                    player: player_entity,
                    action: interrupted.name,
                    clip: interrupted.clip,
                    status: AnimationActionEventStatus::Interrupted,
                });
            }
            action_events.write(AnimationActionEvent {
                player: player_entity,
                action: "jump".to_owned(),
                clip: config.jump.clip.clone(),
                status: AnimationActionEventStatus::Started,
            });
        }

        let fall_transition = advance_fall_animation_state(
            &mut motion,
            dt,
            config.air_movement.fall_start_delay_s,
            config.air_movement.landing_min_fall_animation_s,
        );
        match fall_transition {
            FallAnimationTransition::Started => {
                if let Some(interrupted) = clock.active_action.take() {
                    let status = if interrupted.name == "jump"
                        && animations
                            .clips
                            .get(&interrupted.clip)
                            .is_some_and(|clip| one_shot_is_finished(clock.phase, clip.duration))
                    {
                        AnimationActionEventStatus::Completed
                    } else {
                        AnimationActionEventStatus::Interrupted
                    };
                    action_events.write(AnimationActionEvent {
                        player: player_entity,
                        action: interrupted.name,
                        clip: interrupted.clip,
                        status,
                    });
                }
                begin_animation_transition(player_entity, &mut clock, &config, &motion, &bones);
                clock.clip = config.air_movement.fall_clip.clone();
                clock.phase = 0.0;
                clock.reverse = false;
                clock.looping = false;
                clock.root_motion_enabled = false;
                clock.track_camera_aim = true;
                clock.active_action = None;
                clock.transition_from_root_motion_enabled = false;
                clock.transition_from_root_velocity_local = Vec3::ZERO;
                info!(
                    "Human fall animation started after {:.3}s descending.",
                    motion.fall_elapsed_s
                );
            }
            FallAnimationTransition::Landed => {
                let landing = internal_animation_action(
                    "landing",
                    &config.air_movement.landing_clip,
                    u8::MAX,
                );
                if let Some(interrupted) = start_animation_action(
                    player_entity,
                    &mut clock,
                    &config,
                    &motion,
                    &bones,
                    landing,
                ) {
                    action_events.write(AnimationActionEvent {
                        player: player_entity,
                        action: interrupted.name,
                        clip: interrupted.clip,
                        status: AnimationActionEventStatus::Interrupted,
                    });
                }
                action_events.write(AnimationActionEvent {
                    player: player_entity,
                    action: "landing".to_owned(),
                    clip: config.air_movement.landing_clip.clone(),
                    status: AnimationActionEventStatus::Started,
                });
            }
            FallAnimationTransition::None => {}
        }

        let falling = !motion.grounded && motion.vertical_speed < 0.0;
        let sneaking = motion.grounded && key_pressed(&keys, &config.input.sneak);
        let running = moving && !sneaking && key_pressed(&keys, &config.input.run);
        let sector_name = sector.unwrap_or("idle");

        let selected_clip = if falling {
            if motion.fall_animation_started {
                config.air_movement.fall_clip.as_str()
            } else {
                config.locomotion.idle_clip.as_str()
            }
        } else if sneaking {
            if moving {
                config.locomotion.sneak_clip.as_str()
            } else {
                config.locomotion.sneak_idle_clip.as_str()
            }
        } else if !moving {
            config.locomotion.idle_clip.as_str()
        } else if running {
            config.locomotion.run_clip.as_str()
        } else {
            config.locomotion.walk_clip.as_str()
        };

        let rule = if falling {
            MovementRule {
                reverse_playback: false,
                face_opposite_travel: false,
                track_camera_aim: true,
            }
        } else if sneaking {
            if moving {
                config
                    .locomotion
                    .sneak_sectors
                    .get(sector_name)
                    .copied()
                    .unwrap_or_default()
            } else {
                MovementRule {
                    reverse_playback: false,
                    face_opposite_travel: false,
                    track_camera_aim: true,
                }
            }
        } else if !moving {
            MovementRule {
                reverse_playback: false,
                face_opposite_travel: false,
                track_camera_aim: config.locomotion.idle_tracks_camera_aim,
            }
        } else if running {
            config
                .locomotion
                .run_sectors
                .get(sector_name)
                .copied()
                .unwrap_or_default()
        } else {
            config
                .locomotion
                .walk_sectors
                .get(sector_name)
                .copied()
                .unwrap_or_default()
        };

        if motion.grounded
            && clock
                .active_action
                .as_ref()
                .is_some_and(|active| active.name == "jump")
            && let Some(jump_action) = clock.active_action.take()
        {
            let status = if animations
                .clips
                .get(&jump_action.clip)
                .is_some_and(|clip| one_shot_is_finished(clock.phase, clip.duration))
            {
                AnimationActionEventStatus::Completed
            } else {
                AnimationActionEventStatus::Interrupted
            };
            action_events.write(AnimationActionEvent {
                player: player_entity,
                action: jump_action.name,
                clip: jump_action.clip,
                status,
            });
        }

        // Complete ordinary one-shots after their final sample has been rendered.
        // The jump action is intentionally exempt: it holds its terminal pose until
        // landing or the fall-animation handoff.
        if let Some(completed_action) = clock
            .active_action
            .as_ref()
            .filter(|active| active.name != "jump")
            .and_then(|active| {
                animations
                    .clips
                    .get(&active.clip)
                    .filter(|clip| one_shot_is_finished(clock.phase, clip.duration))
                    .map(|_| active.clone())
            })
        {
            begin_animation_transition(player_entity, &mut clock, &config, &motion, &bones);
            clock.active_action = None;
            clock.root_motion_enabled = false;
            action_events.write(AnimationActionEvent {
                player: player_entity,
                action: completed_action.name,
                clip: completed_action.clip,
                status: AnimationActionEventStatus::Completed,
            });
            clock.looping = true;
            let locomotion_clip = animations
                .clips
                .get(selected_clip)
                .expect("configured human movement clips are validated before player spawn");
            clock.clip = selected_clip.to_owned();
            clock.reverse = rule.reverse_playback;
            clock.phase = if rule.reverse_playback {
                locomotion_clip.duration - 0.0001_f32.min(locomotion_clip.duration * 0.001)
            } else {
                0.0
            };
        }

        // Manual actions are suppressed during descent. The F flight toggle above
        // remains available and switches immediately to the flight controller.
        if !falling
            && let Some(requested) = requested_animation_action(&keys, &config.action_bindings)
        {
            let may_start = clock
                .active_action
                .as_ref()
                .is_none_or(|active| animation_action_can_interrupt(active, requested));
            if may_start {
                if let Some(interrupted) = start_animation_action(
                    player_entity,
                    &mut clock,
                    &config,
                    &motion,
                    &bones,
                    requested.clone(),
                ) {
                    action_events.write(AnimationActionEvent {
                        player: player_entity,
                        action: interrupted.name,
                        clip: interrupted.clip,
                        status: AnimationActionEventStatus::Interrupted,
                    });
                }
                info!(
                    "Starting player animation action '{}' (clip='{}', dt={:.4}s, phase={:.3}, falling={})",
                    requested.name,
                    requested.clip,
                    dt,
                    clock.phase,
                    falling
                );
                action_events.write(AnimationActionEvent {
                    player: player_entity,
                    action: requested.name.clone(),
                    clip: requested.clip.clone(),
                    status: AnimationActionEventStatus::Started,
                });
            }
        }

        if let Some(active_action) = clock.active_action.clone() {
            let Some(clip) = animations.clips.get(&active_action.clip) else {
                intent.0 = Vec3::ZERO;
                clock.last_root_velocity_local = Vec3::ZERO;
                continue;
            };
            clock.track_camera_aim = active_action.track_camera_aim;
            if active_action.name == "jump" {
                clock.phase = advance_one_shot_phase(clock.phase, dt, clip.duration);
                clock.root_motion_enabled = false;
                clock.last_root_velocity_local = Vec3::ZERO;
                intent.0 = Vec3::ZERO;
                advance_stationary_transition(
                    &mut clock,
                    dt,
                    config.locomotion.transition_duration_s,
                );
                update_head_aim(&config, &clock, &mut motion, camera_yaw, camera_pitch, dt);
                continue;
            }

            let previous_phase = clock.phase;
            clock.phase = advance_one_shot_phase(clock.phase, dt, clip.duration);
            let target_root_delta = if active_action.apply_root_motion && !falling {
                clip.root_motion.delta_once(previous_phase, clock.phase)
            } else {
                Vec3::ZERO
            };
            if falling {
                clock.transition_from_root_motion_enabled = false;
                clock.transition_from_root_velocity_local = Vec3::ZERO;
            }
            let root_delta_local = root_motion_delta_with_transition(
                &mut clock,
                &animations,
                target_root_delta,
                dt,
                config.locomotion.transition_duration_s,
            );
            intent.0 = if falling {
                Vec3::ZERO
            } else {
                transform.rotation * root_delta_local
            };
            if falling {
                clock.last_root_velocity_local = Vec3::ZERO;
            }
            update_head_aim(&config, &clock, &mut motion, camera_yaw, camera_pitch, dt);
            continue;
        }

        if falling {
            // No directional locomotion, root motion, turning, sneaking or manual
            // action is allowed during descent. The fall clip holds its endpoint pose.
            if motion.fall_animation_started {
                let Some(clip) = animations.clips.get(&config.air_movement.fall_clip) else {
                    intent.0 = Vec3::ZERO;
                    continue;
                };
                if clock.clip != config.air_movement.fall_clip || clock.looping {
                    begin_animation_transition(player_entity, &mut clock, &config, &motion, &bones);
                    clock.clip = config.air_movement.fall_clip.clone();
                    clock.phase = 0.0;
                    clock.looping = false;
                    clock.root_motion_enabled = false;
                    clock.track_camera_aim = true;
                    clock.transition_from_root_motion_enabled = false;
                    clock.transition_from_root_velocity_local = Vec3::ZERO;
                }
                if fall_transition != FallAnimationTransition::Started {
                    clock.phase = advance_one_shot_phase(clock.phase, dt, clip.duration);
                }
            } else if clock.clip != config.locomotion.idle_clip || !clock.looping {
                begin_animation_transition(player_entity, &mut clock, &config, &motion, &bones);
                clock.clip = config.locomotion.idle_clip.clone();
                clock.phase = 0.0;
                clock.reverse = false;
                clock.looping = true;
                clock.root_motion_enabled = false;
                clock.track_camera_aim = true;
                clock.transition_from_root_motion_enabled = false;
                clock.transition_from_root_velocity_local = Vec3::ZERO;
            } else {
                clock.phase += dt;
            }
            // Directional input and root motion are disabled during a fall.
            intent.0 = Vec3::ZERO;
            clock.last_root_velocity_local = Vec3::ZERO;
            clock.track_camera_aim = true;
            advance_stationary_transition(&mut clock, dt, config.locomotion.transition_duration_s);
            update_head_aim(&config, &clock, &mut motion, camera_yaw, camera_pitch, dt);
            continue;
        }

        let Some(clip) = animations.clips.get(selected_clip) else {
            intent.0 = Vec3::ZERO;
            warn!(
                "Configured human movement clip '{}' is not loaded; movement is stationary.",
                selected_clip
            );
            continue;
        };

        if clock.clip != selected_clip || clock.reverse != rule.reverse_playback || !clock.looping {
            begin_animation_transition(player_entity, &mut clock, &config, &motion, &bones);
            clock.clip = selected_clip.to_owned();
            clock.reverse = rule.reverse_playback;
            clock.looping = true;
            clock.root_motion_enabled = true;
            clock.phase = if rule.reverse_playback {
                clip.duration - 0.0001_f32.min(clip.duration * 0.001)
            } else {
                0.0
            };
        }
        clock.track_camera_aim = rule.track_camera_aim;

        let previous_phase = clock.phase;
        if dt > 0.0 {
            clock.phase += if clock.reverse { -dt } else { dt };
        }
        let target_root_delta = clip.root_motion.delta(previous_phase, clock.phase);
        let root_delta_local = root_motion_delta_with_transition(
            &mut clock,
            &animations,
            target_root_delta,
            dt,
            config.locomotion.transition_duration_s,
        );

        if moving {
            let travel_direction =
                (camera_forward * input.y + camera_right * input.x).normalize_or_zero();
            let mut target_yaw = (-travel_direction.x).atan2(-travel_direction.z);
            if rule.face_opposite_travel {
                target_yaw += std::f32::consts::PI;
            }
            let target_rotation = Quat::from_rotation_y(target_yaw);
            let turn_alpha = 1.0 - (-config.player.turn_smoothing * dt).exp();
            transform.rotation = transform
                .rotation
                .slerp(target_rotation, turn_alpha)
                .normalize();
            clock.body_yaw = transform.rotation.to_euler(EulerRot::YXZ).0;
            intent.0 = transform.rotation * root_delta_local;
        } else {
            intent.0 = Vec3::ZERO;
        }
        update_head_aim(&config, &clock, &mut motion, camera_yaw, camera_pitch, dt);
    }
}

fn move_player_with_root_motion(
    mut players: PlayerMovementQuery<'_, '_>,
    flight_move_and_slide: MoveAndSlide,
    spatial_query: SpatialQuery,
    time: Res<Time>,
    config: Res<ControllerConfig>,
    gravity: Res<Gravity>,
    human_smoke: Option<Res<HumanSmokeTest>>,
) {
    let delta = time.delta();
    let dt = delta.as_secs_f32();
    if dt <= 0.0 {
        return;
    }

    let probe_distance = config.air_movement.ground_probe_distance_m.real();
    let ground_probe = ShapeCastConfig {
        // Lift the cast origin to avoid starting in shallow contact penetration
        // after Avian's positional correction; compensate travel to preserve reach.
        max_distance: probe_distance * 2.0,
        target_distance: probe_distance * 0.5,
        compute_contact_on_penetration: true,
        ..default()
    };
    let max_ground_angle = config.air_movement.ground_max_angle_degrees.to_radians();
    let min_ground_dot = max_ground_angle.cos();

    for (
        entity,
        collider,
        mut transform,
        mut intent,
        mut motion,
        mut linear_velocity,
        mut ground_acceleration,
    ) in &mut players
    {
        if motion.fly_enabled {
            ground_acceleration.0 = Vec3::ZERO;
            // MoveAndSlide is deliberately flight-only. Flight owns its velocity and
            // custom position integration; ballistic movement never enters this branch.
            let requested_velocity = intent.0 / dt + Vec3::Y * linear_velocity.y;
            let filter = SpatialQueryFilter::from_excluded_entities([entity]);
            let output = flight_move_and_slide.move_and_slide(
                collider,
                transform.translation.real(),
                transform.rotation,
                requested_velocity,
                delta,
                &MoveAndSlideConfig::default(),
                &filter,
                |_| MoveAndSlideHitResponse::Accept,
            );
            transform.translation = output.position.f32();
            linear_velocity.0 = output.projected_velocity;
            motion.vertical_speed = output.projected_velocity.y;
            let ground_hit = spatial_query.cast_shape(
                collider,
                output.position + Vec3::Y * probe_distance,
                transform.rotation,
                Dir3::NEG_Y,
                &ground_probe,
                &filter,
            );
            motion.grounded =
                ground_hit.is_some_and(|hit| hit.normal1.dot(Vec3::Y) >= min_ground_dot);
            intent.0 = Vec3::ZERO;
            continue;
        }

        // The collision-barrier fixture is a vertical obstacle, not a support surface.
        // It must remain in Avian's physical collision world, but cannot be allowed to
        // occlude the downward ground probe once the capsule is pressed against it.
        let barrier_to_exclude = human_smoke.as_ref().and_then(|smoke| smoke.barrier_entity);
        let filter = if let Some(barrier) = barrier_to_exclude {
            SpatialQueryFilter::from_excluded_entities([entity, barrier])
        } else {
            SpatialQueryFilter::from_excluded_entities([entity])
        };
        let ground_hit = spatial_query.cast_shape(
            collider,
            transform.translation + Vec3::Y * probe_distance,
            transform.rotation,
            Dir3::NEG_Y,
            &ground_probe,
            &filter,
        );
        let walkable_ground_normal = ground_hit
            .filter(|hit| hit.normal1.dot(Vec3::Y) >= min_ground_dot)
            .map(|hit| hit.normal1);
        let grounded = walkable_ground_normal
            .is_some_and(|_| ground_probe_confirms_ground(true, linear_velocity.y));

        // Ground locomotion is authored root motion converted to horizontal velocity.
        // Once airborne, this system does not write velocity or position: Avian alone
        // integrates the impulse, gravity, contacts, and ballistic trajectory.
        if motion.grounded {
            let root_velocity = intent.0 / dt;
            linear_velocity.x = root_velocity.x;
            linear_velocity.z = root_velocity.z;
        }

        // A dynamic capsule on a slope otherwise receives gravity along the ground plane,
        // which can exceed a small diagonal root-motion component. Cancel only that tangent
        // component while the previous frame and current probe both confirm walkable support.
        // Normal gravity, jump impulses, airborne motion, and deliberate downhill root motion
        // remain under their existing Avian/controller paths.
        // ConstantLinearAcceleration persists through each fixed physics step, even when
        // the render/update rate is lower than the configured physics rate. Clear it whenever
        // support is lost so jumping and ballistic falling retain the full gravity vector.
        ground_acceleration.0 = if motion.grounded && grounded {
            walkable_ground_normal.map_or(Vec3::ZERO, |normal| {
                -ground_tangent_gravity(gravity.0, normal)
            })
        } else {
            Vec3::ZERO
        };

        motion.grounded = grounded;
        motion.vertical_speed = linear_velocity.y;

        if grounded && linear_velocity.y <= 0.0 {
            motion.vertical_speed = 0.0;
        }
        intent.0 = Vec3::ZERO;
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_authored_model(
    mut commands: Commands,
    config: Res<ControllerConfig>,
    asset_server: Res<AssetServer>,
    children: Query<&Children>,
    named_nodes: Query<(&Name, &Transform), Without<RigBone>>,
    node_visibility: Query<
        Option<&Visibility>,
        (Without<ModelRigRoot>, Without<ProceduralRigRoot>),
    >,
    mut models: Query<
        (
            Entity,
            &mut ModelRigRoot,
            Option<&WorldInstance>,
            &mut Visibility,
        ),
        Without<ProceduralRigRoot>,
    >,
    mut procedural_roots: Query<(&ProceduralRigRoot, &mut Visibility), Without<ModelRigRoot>>,
) {
    for (model_entity, mut model, instance, mut model_visibility) in &mut models {
        if model.resolved {
            continue;
        }

        if let Some(LoadState::Failed(error)) = asset_server.get_load_state(model.handle.id()) {
            model.resolved = true;
            *model_visibility = Visibility::Hidden;
            warn!(
                "Human GLB '{}' failed to load: {error}",
                config.model.gltf_scene_path
            );
            continue;
        }
        // WorldInstance exists while its hierarchy may still be queued. Only bind after
        // Bevy emits WorldInstanceReady for the root, which guarantees its child entities exist.
        if instance.is_none() || !model.instance_ready {
            continue;
        }

        let expected = config
            .bones
            .iter()
            .map(|bone| bone.name.as_str())
            .collect::<HashSet<_>>();
        let mut found = HashMap::<String, (Entity, Transform)>::new();
        let mut pending: Vec<Entity> = Vec::new();
        if let Ok(root_children) = children.get(model_entity) {
            pending.extend_from_slice(root_children);
        }
        while let Some(entity) = pending.pop() {
            // World-serialized GLTF nodes can omit Visibility on transform-only parents.
            // Preserve authored visibility where present, and supply the inherited default
            // only for missing nodes so every descendant has a complete visibility chain.
            if matches!(node_visibility.get(entity), Ok(None)) {
                commands.entity(entity).insert(Visibility::Inherited);
            }

            if let Ok((name, transform)) = named_nodes.get(entity) {
                let bone_name = name.as_str();
                if expected.contains(bone_name) {
                    found
                        .entry(bone_name.to_owned())
                        .or_insert((entity, *transform));
                }
            }
            if let Ok(nested) = children.get(entity) {
                pending.extend_from_slice(nested);
            }
        }

        let missing = expected
            .iter()
            .filter(|name| !found.contains_key(**name))
            .copied()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            model.resolved = true;
            *model_visibility = Visibility::Hidden;
            warn!(
                "Human GLB '{}' is missing controller bone nodes [{}]; using procedural fallback.",
                config.model.gltf_scene_path,
                missing.join(", ")
            );
            continue;
        }

        for (name, (entity, rest_transform)) in found {
            commands.entity(entity).insert(RigBone {
                player: model.player,
                name,
                rest_transform,
            });
        }
        model.resolved = true;
        *model_visibility = Visibility::Visible;
        for (procedural_root, mut visibility) in &mut procedural_roots {
            if procedural_root.player == model.player {
                *visibility = Visibility::Hidden;
            }
        }
        info!(
            "Bound {} authored human GLB skeleton nodes; procedural visual hidden.",
            expected.len()
        );
    }
}

fn animate_bones(
    config: Res<ControllerConfig>,
    animations: Res<AnimationLibrary>,
    clocks: Query<&AnimationClock, With<PlayerCharacter>>,
    mut bones: Query<(&RigBone, &mut Transform)>,
) {
    for (bone, mut transform) in &mut bones {
        let Ok(clock) = clocks.get(bone.player) else {
            continue;
        };
        let Some(clip) = animations.clips.get(&clock.clip) else {
            continue;
        };

        let target_pose = sample_animation_bone_pose(
            &config,
            clip,
            &bone.name,
            bone.rest_transform,
            clock.phase,
            clock.looping,
            clock.root_motion_enabled,
        );
        let pose = if animation_transition_is_active(clock, config.locomotion.transition_duration_s)
        {
            let source_pose = clock
                .transition_from_pose
                .get(&bone.name)
                .copied()
                .or_else(|| {
                    clock
                        .transition_from_clip
                        .as_ref()
                        .and_then(|name| animations.clips.get(name))
                        .map(|source| {
                            sample_animation_bone_pose(
                                &config,
                                source,
                                &bone.name,
                                bone.rest_transform,
                                clock.transition_from_phase,
                                clock.transition_from_looping,
                                clock.transition_from_root_motion_enabled,
                            )
                        })
                });
            source_pose
                .map(|source| {
                    blend_animation_pose(
                        source,
                        target_pose,
                        animation_transition_weight(
                            clock.transition_elapsed_s,
                            config.locomotion.transition_duration_s,
                        ),
                    )
                })
                .unwrap_or(target_pose)
        } else {
            target_pose
        };
        *transform = pose;
    }
}

fn apply_head_aim(
    config: Res<ControllerConfig>,
    clocks: Query<(&AnimationClock, &PlayerMotion), With<PlayerCharacter>>,
    mut bones: Query<(&RigBone, &mut Transform)>,
) {
    let yaw_axis = Vec3::from_array(config.head_aim.yaw_axis).normalize_or_zero();
    let pitch_axis = Vec3::from_array(config.head_aim.pitch_axis).normalize_or_zero();
    for (bone, mut transform) in &mut bones {
        let Ok((clock, motion)) = clocks.get(bone.player) else {
            continue;
        };
        if !clock.track_camera_aim {
            continue;
        }
        let Some(weight) = config
            .head_aim
            .bones
            .iter()
            .find(|entry| entry.name == bone.name)
            .map(|entry| entry.weight)
        else {
            continue;
        };
        let yaw = Quat::from_axis_angle(yaw_axis, motion.aim_angles.x * weight);
        let pitch = Quat::from_axis_angle(pitch_axis, motion.aim_angles.y * weight);
        transform.rotation = (transform.rotation * yaw * pitch).normalize();
    }
}

fn follow_camera(
    config: Res<ControllerConfig>,
    players: Query<&Transform, (With<PlayerCharacter>, Without<FreeFlyCamera>)>,
    mut cameras: Query<(&mut Transform, &mut Projection, &FreeFlyCamera), Without<PlayerCharacter>>,
    time: Res<Time>,
) {
    let Some(player) = players.iter().next() else {
        return;
    };
    let dt = time.delta_secs();
    for (mut camera_transform, mut projection, camera) in &mut cameras {
        let yaw_rotation = Quat::from_rotation_y(camera.yaw_radians);
        let forward = yaw_rotation * Vec3::NEG_Z;
        let right = yaw_rotation * Vec3::X;
        let feet_position = player.translation - Vec3::Y * (config.player.capsule_height_m * 0.5);
        let target = feet_position + Vec3::Y * config.camera.target_height_m;
        let wanted_position = target - forward * config.camera.distance_m
            + right * config.camera.shoulder_offset_m
            + Vec3::Y * config.camera.height_m;
        let alpha = 1.0 - (-config.camera.position_smoothing * dt).exp();
        camera_transform.translation = camera_transform.translation.lerp(wanted_position, alpha);
        camera_transform.rotation =
            Quat::from_euler(EulerRot::YXZ, camera.yaw_radians, camera.pitch_radians, 0.0);
        if let Projection::Perspective(perspective) = &mut *projection {
            perspective.fov = config.camera.fov_degrees.to_radians();
        }
    }
}

fn sync_crosshair(
    mode: Res<State<AppMode>>,
    menu: Res<MenuState>,
    mut crosshairs: Query<&mut Visibility, With<PlayerCameraCrosshair>>,
) {
    let visible = *mode.get() == AppMode::Simulation && !menu.visible;
    for mut visibility in &mut crosshairs {
        visibility.set_if_neq(if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_all_eight_direction_sectors() {
        let sectors = default_direction_sectors();
        assert_eq!(
            direction_sector(Vec2::new(0.0, 1.0), &sectors),
            Some("forward")
        );
        assert_eq!(
            direction_sector(Vec2::new(1.0, 1.0), &sectors),
            Some("forward_right")
        );
        assert_eq!(
            direction_sector(Vec2::new(1.0, 0.0), &sectors),
            Some("right")
        );
        assert_eq!(
            direction_sector(Vec2::new(1.0, -1.0), &sectors),
            Some("backward_right")
        );
        assert_eq!(
            direction_sector(Vec2::new(0.0, -1.0), &sectors),
            Some("backward")
        );
        assert_eq!(
            direction_sector(Vec2::new(-1.0, -1.0), &sectors),
            Some("backward_left")
        );
        assert_eq!(
            direction_sector(Vec2::new(-1.0, 0.0), &sectors),
            Some("left")
        );
        assert_eq!(
            direction_sector(Vec2::new(-1.0, 1.0), &sectors),
            Some("forward_left")
        );
    }

    #[test]
    fn checked_in_direction_rules_match_the_gameplay_contract() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let walk = &config.locomotion.walk_sectors;
        let run = &config.locomotion.run_sectors;
        let sneak = &config.locomotion.sneak_sectors;

        assert_eq!(sneak.len(), config.locomotion.sectors.len());
        for sector in ["forward", "forward_right", "forward_left", "right", "left"] {
            let rule = sneak.get(sector).unwrap();
            assert!(!rule.reverse_playback, "{sector} sneak should play forward");
            assert!(
                !rule.face_opposite_travel,
                "{sector} sneak should face travel"
            );
            assert!(
                rule.track_camera_aim,
                "{sector} sneak should follow camera aim"
            );
        }
        for sector in ["backward", "backward_right", "backward_left"] {
            let rule = sneak.get(sector).unwrap();
            assert!(rule.reverse_playback, "{sector} sneak should reverse");
            assert!(
                rule.face_opposite_travel,
                "{sector} sneak should face backward"
            );
            assert!(
                rule.track_camera_aim,
                "{sector} sneak should follow camera aim"
            );
        }

        for sector in ["forward", "forward_right", "forward_left"] {
            let rule = walk.get(sector).unwrap();
            assert!(!rule.reverse_playback, "{sector} walking must play forward");
            assert!(
                !rule.face_opposite_travel,
                "{sector} walking must face travel"
            );
            assert!(
                rule.track_camera_aim,
                "{sector} walking must track camera aim"
            );

            let rule = run.get(sector).unwrap();
            assert!(!rule.reverse_playback, "{sector} running must play forward");
            assert!(
                !rule.face_opposite_travel,
                "{sector} running must face travel"
            );
            assert!(
                rule.track_camera_aim,
                "{sector} running must track camera aim"
            );
        }

        for sector in ["left", "right"] {
            let rule = walk.get(sector).unwrap();
            assert!(!rule.reverse_playback, "{sector} walking must play forward");
            assert!(
                !rule.face_opposite_travel,
                "{sector} walking must face travel"
            );
            assert!(
                !rule.track_camera_aim,
                "{sector} walking must stop camera head tracking"
            );

            let rule = run.get(sector).unwrap();
            assert!(!rule.reverse_playback, "{sector} running must play forward");
            assert!(
                !rule.face_opposite_travel,
                "{sector} running must face travel"
            );
            assert!(
                !rule.track_camera_aim,
                "{sector} running must stop camera head tracking"
            );
        }

        for sector in ["backward", "backward_right", "backward_left"] {
            let rule = walk.get(sector).unwrap();
            assert!(
                rule.reverse_playback,
                "{sector} walking must reverse the walk clip"
            );
            assert!(
                rule.face_opposite_travel,
                "{sector} walking must face opposite travel"
            );
            assert!(
                rule.track_camera_aim,
                "{sector} walking must retain camera head tracking"
            );

            let rule = run.get(sector).unwrap();
            assert!(!rule.reverse_playback, "{sector} running must play forward");
            assert!(
                !rule.face_opposite_travel,
                "{sector} running must face travel"
            );
            assert!(
                !rule.track_camera_aim,
                "{sector} running must stop camera head tracking"
            );
        }
    }

    #[test]
    fn controller_config_rejects_cyclic_and_disconnected_bone_hierarchies() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");

        let mut cyclic = config.clone();
        cyclic
            .bones
            .iter_mut()
            .find(|bone| bone.name == "Torso")
            .expect("Torso must be declared")
            .parent = Some("Head".to_owned());
        assert!(
            cyclic.validate().is_err(),
            "a cycle in the torso/chest/head hierarchy must be rejected"
        );

        let mut disconnected = config;
        disconnected
            .bones
            .iter_mut()
            .find(|bone| bone.name == "Thigh_R")
            .expect("Thigh_R must be declared")
            .parent = None;
        assert!(
            disconnected.validate().is_err(),
            "a second root disconnected from the configured Root must be rejected"
        );
    }

    #[test]
    fn root_motion_authored_displacement_precedes_the_inference_allowlist() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let matrix = |translation: Vec3| {
            Mat4::from_translation(translation)
                .transpose()
                .to_cols_array()
        };
        let clip = AnimationClip {
            duration: 1.0,
            tracks: HashMap::from([(
                config.root_motion.root_bone.clone(),
                AnimationTrack {
                    times: vec![0.0, 1.0],
                    transforms: vec![matrix(Vec3::ZERO), matrix(Vec3::Y)],
                },
            )]),
            root_motion: RootMotionCurve::stationary(1.0),
        };

        let curve = build_root_motion(&clip, &config, "unlisted_gesture");
        let forward = Vec3::from_array(config.root_motion.forward_axis).normalize();
        assert_eq!(curve.source, RootMotionSource::Authored);
        assert!(
            curve.cycle_delta.dot(forward) >= config.root_motion.authored_root_threshold_m,
            "authored root displacement must remain authoritative for clips outside the inference allowlist"
        );
    }

    #[test]
    fn root_motion_inference_rejects_a_missing_configured_foot_track() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action directory must load");
        let mut incomplete_walk = animations
            .clips
            .get(&config.locomotion.walk_clip)
            .expect("the configured walk clip must load")
            .clone();
        let missing_foot = config.root_motion.foot_bones[0].clone();
        incomplete_walk.tracks.remove(&missing_foot);

        assert!(
            infer_root_motion_from_feet(&incomplete_walk, &config).is_none(),
            "missing configured foot trajectories must invalidate contact inference"
        );
        let curve = build_root_motion(&incomplete_walk, &config, &config.locomotion.walk_clip);
        assert_eq!(
            curve.source,
            RootMotionSource::Stationary,
            "failed contact inference must not synthesize partial-foot displacement"
        );
        assert_eq!(curve.cycle_delta, Vec3::ZERO);
    }

    #[test]
    fn root_motion_inference_rejects_non_periodic_foot_trajectories() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action directory must load");
        let mut one_shot = animations
            .clips
            .get(&config.locomotion.walk_clip)
            .expect("the configured walk clip must load")
            .clone();
        let foot_name = &config.root_motion.foot_bones[0];
        let foot_track = one_shot
            .tracks
            .get_mut(foot_name)
            .expect("the configured walk clip must animate every contact foot");
        let final_key = foot_track
            .transforms
            .last_mut()
            .expect("the contact foot track must have a final key");
        // Action matrices are row-major, so index 3 is the local X translation.
        // This turns the last cycle pose into a one-shot endpoint discontinuity.
        final_key[3] += 0.25;

        assert!(
            infer_root_motion_from_feet(&one_shot, &config).is_none(),
            "a foot trajectory that does not close at the cycle boundary must be rejected"
        );
        let curve = build_root_motion(&one_shot, &config, &config.locomotion.walk_clip);
        assert_eq!(
            curve.source,
            RootMotionSource::Stationary,
            "a non-periodic one-shot gait must not receive synthesized locomotion"
        );
        assert_eq!(curve.cycle_delta, Vec3::ZERO);
    }

    #[test]
    fn root_curve_integrates_cycles_without_losing_wrap_motion() {
        let curve = RootMotionCurve {
            duration: 1.0,
            times: vec![0.0, 1.0],
            positions: vec![Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)],
            cycle_delta: Vec3::new(0.0, 0.0, -1.0),
            source: RootMotionSource::FootContacts,
        };
        assert!((curve.delta(0.9, 1.1).z + 0.2).abs() < 0.001);
        assert!((curve.delta(1.9, 2.1).z + 0.2).abs() < 0.001);
        assert!((curve.delta(0.1, 2.1).z + 2.0).abs() < 0.001);
        assert!((curve.delta(0.1, -0.1).z - 0.2).abs() < 0.001);
    }

    #[test]
    fn stationary_curve_never_generates_translation() {
        let curve = RootMotionCurve::stationary(0.5);
        assert_eq!(curve.delta(0.0, 4.0), Vec3::ZERO);
    }

    #[test]
    fn supplied_gaits_build_confident_foot_contact_curves() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action directory must load");

        let forward = Vec3::from_array(config.root_motion.forward_axis).normalize();
        for clip_name in [&config.locomotion.walk_clip, &config.locomotion.run_clip] {
            let clip = animations
                .clips
                .get(clip_name)
                .unwrap_or_else(|| panic!("required gait '{clip_name}' must load"));
            assert_eq!(
                clip.root_motion.source,
                RootMotionSource::FootContacts,
                "in-place gait '{clip_name}' must pass the configured contact-confidence checks"
            );
            assert!(
                clip.root_motion.cycle_delta.dot(forward)
                    >= config.root_motion.min_stride_distance_m,
                "in-place gait '{clip_name}' must produce a positive, plausible stride"
            );
        }

        let idle = animations
            .clips
            .get(&config.locomotion.idle_clip)
            .expect("the configured idle action must load");
        assert_eq!(
            idle.root_motion.source,
            RootMotionSource::Stationary,
            "idle must never receive synthesized locomotion"
        );
        assert_eq!(idle.root_motion.cycle_delta, Vec3::ZERO);
    }

    fn temporary_action_test_directory() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_DIRECTORY_ID: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "physics_sandbox_action_test_{}_{}",
            std::process::id(),
            NEXT_DIRECTORY_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).expect("temporary action directory must be created");
        directory
    }

    #[test]
    fn action_library_rejects_duplicate_bone_tracks() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let source = fs::read_to_string(human_directory.join("actions/idle.json"))
            .expect("the checked-in idle action must be readable");
        let mut action: serde_json::Value =
            serde_json::from_str(&source).expect("the checked-in idle action must be valid JSON");
        let tracks = action["animation"]
            .as_array_mut()
            .expect("an action must contain an animation array");
        let duplicate_root_track = tracks
            .iter()
            .find(|track| track["name"] == "Root")
            .expect("idle action must contain its Root track")
            .clone();
        tracks.push(duplicate_root_track);

        let temporary_directory = temporary_action_test_directory();
        fs::write(
            temporary_directory.join("idle.json"),
            serde_json::to_vec(&action).expect("duplicate test action must serialize"),
        )
        .expect("duplicate test action must be written");
        let result = AnimationLibrary::load(&temporary_directory, &config);
        fs::remove_dir_all(&temporary_directory)
            .expect("temporary duplicate-track action directory must be removed");

        assert!(
            result.is_err(),
            "duplicate bone tracks must be rejected instead of silently overwriting each other"
        );
    }

    #[test]
    fn action_library_rejects_duplicate_clip_names_across_recursive_directories() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let source = human_directory.join("actions/idle.json");
        let temporary_directory = temporary_action_test_directory();
        let nested_directory = temporary_directory.join("nested");
        fs::create_dir_all(&nested_directory).expect("nested action directory must be created");
        fs::copy(&source, temporary_directory.join("idle.json"))
            .expect("root action fixture must be copied");
        fs::copy(&source, nested_directory.join("idle.json"))
            .expect("nested action fixture must be copied");

        let result = AnimationLibrary::load(&temporary_directory, &config);
        fs::remove_dir_all(&temporary_directory)
            .expect("temporary duplicate-clip action directory must be removed");

        assert!(
            result.is_err(),
            "duplicate filename stems in recursively discovered actions must be rejected"
        );
    }

    #[test]
    fn looping_track_interpolates_its_final_segment_back_to_the_first_pose() {
        let matrix = |scale: Vec3, rotation: Quat, translation: Vec3| {
            Mat4::from_scale_rotation_translation(scale, rotation, translation)
                .transpose()
                .to_cols_array()
        };
        let track = AnimationTrack {
            times: vec![0.0, 0.5, 1.0],
            transforms: vec![
                matrix(Vec3::ONE, Quat::IDENTITY, Vec3::ZERO),
                matrix(
                    Vec3::splat(1.5),
                    Quat::from_rotation_y(0.8),
                    Vec3::new(0.5, 1.0, 0.0),
                ),
                matrix(
                    Vec3::splat(2.0),
                    Quat::from_rotation_y(1.4),
                    Vec3::new(3.0, 2.0, 1.0),
                ),
            ],
        };
        let first_pose = track.sample(0.0);
        let discontinuous_endpoint = track.sample(1.0 - 0.0001);
        assert!(
            discontinuous_endpoint
                .rotation
                .dot(first_pose.rotation)
                .abs()
                < 0.99,
            "the fixture must contain a real authored rotation discontinuity"
        );

        let pose_before_wrap = track.sample_looping(1.0 - 0.0001, 1.0);
        assert!(
            pose_before_wrap
                .translation
                .distance(first_pose.translation)
                < 0.01,
            "translation must converge to the first pose before the loop wraps"
        );
        assert!(
            pose_before_wrap.rotation.dot(first_pose.rotation).abs() > 0.9999,
            "rotation must converge to the first pose before the loop wraps"
        );
        assert!(
            pose_before_wrap.scale.distance(first_pose.scale) < 0.01,
            "scale must converge to the first pose before the loop wraps"
        );
        assert!(
            (pose_before_wrap.rotation.length() - 1.0).abs() < 0.00001,
            "interpolated loop rotations must remain normalized"
        );
    }

    #[test]
    fn supplied_run_tracks_are_continuous_at_the_loop_boundary() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action directory must load");
        let clip = animations
            .clips
            .get(&config.locomotion.run_clip)
            .expect("the configured run clip must load");

        for (bone_name, track) in &clip.tracks {
            let first_pose = track.sample(0.0);
            let pose_before_wrap = track.sample_looping(clip.duration - 0.0001, clip.duration);
            assert!(
                pose_before_wrap
                    .translation
                    .distance(first_pose.translation)
                    < 0.01,
                "run track '{bone_name}' translation must close at the loop boundary"
            );
            assert!(
                pose_before_wrap.rotation.dot(first_pose.rotation).abs() > 0.9999,
                "run track '{bone_name}' rotation must close at the loop boundary"
            );
            assert!(
                pose_before_wrap.scale.distance(first_pose.scale) < 0.01,
                "run track '{bone_name}' scale must close at the loop boundary"
            );
        }
    }

    #[test]
    fn locomotion_transition_duration_is_data_driven_and_bounded() {
        let mut config = ControllerConfig::default();
        assert!(config.validate().is_ok());

        config.locomotion.transition_duration_s = 0.0;
        assert!(
            config.validate().is_ok(),
            "zero transition duration must disable cross-fading"
        );

        for invalid_duration in [-0.01, 1.01, f32::NAN, f32::INFINITY] {
            config.locomotion.transition_duration_s = invalid_duration;
            assert!(
                config.validate().is_err(),
                "transition duration {invalid_duration} must be rejected"
            );
        }
    }

    #[test]
    fn transition_snapshot_removes_the_previous_head_aim_offset() {
        let config = ControllerConfig::default();
        let clock = AnimationClock {
            clip: "walk".to_owned(),
            phase: 0.2,
            reverse: false,
            track_camera_aim: true,
            body_yaw: 0.0,
            transition_from_clip: None,
            transition_from_phase: 0.0,
            transition_from_reverse: false,
            transition_from_looping: false,
            transition_from_root_motion_enabled: false,
            transition_from_pose: HashMap::new(),
            transition_elapsed_s: 0.0,
            transition_from_root_velocity_local: Vec3::ZERO,
            last_root_velocity_local: Vec3::ZERO,
            looping: true,
            root_motion_enabled: true,
            active_action: None,
        };
        let motion = PlayerMotion {
            vertical_speed: 0.0,
            aim_angles: Vec2::new(0.35, -0.2),
            ..default()
        };
        let base_rotation = Quat::from_rotation_y(0.4);
        let head_weight = config
            .head_aim
            .bones
            .iter()
            .find(|entry| entry.name == "Head")
            .unwrap()
            .weight;
        let yaw = Quat::from_axis_angle(
            Vec3::from_array(config.head_aim.yaw_axis).normalize(),
            motion.aim_angles.x * head_weight,
        );
        let pitch = Quat::from_axis_angle(
            Vec3::from_array(config.head_aim.pitch_axis).normalize(),
            motion.aim_angles.y * head_weight,
        );
        let visible_pose = Transform::from_rotation(base_rotation * yaw * pitch);

        let snapshot = remove_head_aim_from_pose(&config, &clock, &motion, "Head", visible_pose);
        assert!(
            snapshot.rotation.dot(base_rotation).abs() > 0.9999,
            "the captured source pose must not contain head aim twice during a cross-fade"
        );
    }

    #[test]
    fn animation_transition_weight_uses_a_clamped_smoothstep() {
        assert_eq!(animation_transition_weight(0.0, 0.18), 0.0);
        assert_eq!(animation_transition_weight(0.09, 0.18), 0.5);
        assert_eq!(animation_transition_weight(0.18, 0.18), 1.0);
        assert_eq!(animation_transition_weight(0.30, 0.18), 1.0);
        assert_eq!(animation_transition_weight(-0.1, 0.18), 0.0);
        assert_eq!(animation_transition_weight(0.1, 0.0), 1.0);
    }

    #[test]
    fn animation_pose_blending_interpolates_all_transform_channels() {
        let from = Transform {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        let to = Transform {
            translation: Vec3::new(2.0, 4.0, 6.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            scale: Vec3::splat(3.0),
        };

        let midpoint = blend_animation_pose(from, to, 0.5);
        assert_eq!(midpoint.translation, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(midpoint.scale, Vec3::splat(2.0));
        assert!(
            midpoint
                .rotation
                .dot(Quat::from_rotation_y(std::f32::consts::FRAC_PI_4))
                .abs()
                > 0.9999
        );
        assert!((midpoint.rotation.length() - 1.0).abs() < 0.00001);
    }

    #[test]
    fn interrupted_animation_transition_can_snapshot_the_current_pose() {
        let mut clock = AnimationClock {
            clip: "run".to_owned(),
            phase: 0.12,
            reverse: false,
            track_camera_aim: true,
            body_yaw: 0.0,
            transition_from_clip: Some("walk".to_owned()),
            transition_from_phase: 0.4,
            transition_from_reverse: false,
            transition_from_looping: true,
            transition_from_root_motion_enabled: true,
            transition_from_pose: HashMap::new(),
            transition_elapsed_s: 0.07,
            transition_from_root_velocity_local: Vec3::Z,
            last_root_velocity_local: Vec3::NEG_Z,
            looping: true,
            root_motion_enabled: true,
            active_action: None,
        };

        assert!(animation_transition_is_active(&clock, 0.18));
        clock.transition_from_pose.insert(
            "Head".to_owned(),
            Transform::from_rotation(Quat::from_rotation_y(0.2)),
        );
        clock.transition_from_clip = None;
        clock.transition_elapsed_s = 0.0;

        assert!(animation_transition_is_active(&clock, 0.18));
        assert!(clock.transition_from_clip.is_none());
        assert!(clock.transition_from_pose.contains_key("Head"));
        assert_eq!(clock.transition_from_root_velocity_local, Vec3::Z);

        clear_animation_transition(&mut clock);
        assert!(!animation_transition_is_active(&clock, 0.18));
        assert!(clock.transition_from_pose.is_empty());
        assert!(clock.transition_from_clip.is_none());
        assert_eq!(clock.transition_from_root_velocity_local, Vec3::ZERO);
    }

    #[test]
    fn one_shot_track_sampling_clamps_at_the_authored_endpoint() {
        let matrix = |translation: Vec3| {
            Mat4::from_translation(translation)
                .transpose()
                .to_cols_array()
        };
        let track = AnimationTrack {
            times: vec![0.0, 1.0],
            transforms: vec![matrix(Vec3::ZERO), matrix(Vec3::X)],
        };

        assert_eq!(track.sample_once(-0.5, 1.0).translation, Vec3::ZERO);
        assert_eq!(track.sample_once(1.0, 1.0).translation, Vec3::X);
        assert_eq!(track.sample_once(4.0, 1.0).translation, Vec3::X);
        assert!(
            track.sample_looping(1.1, 1.0).translation.distance(Vec3::X) > 0.5,
            "looping and one-shot endpoint sampling must remain distinct"
        );
    }

    #[test]
    fn one_shot_root_motion_clamps_instead_of_accumulating_loop_cycles() {
        let curve = RootMotionCurve {
            duration: 1.0,
            times: vec![0.0, 1.0],
            positions: vec![Vec3::ZERO, Vec3::X],
            cycle_delta: Vec3::X,
            source: RootMotionSource::Authored,
        };

        let final_partial_step = curve.delta_once(0.9, 1.2);
        assert!((final_partial_step.x - 0.1).abs() < 0.0001);
        assert_eq!(curve.delta_once(1.0, 2.0), Vec3::ZERO);
        assert!(curve.delta(0.9, 1.2).x > final_partial_step.x);
    }

    #[test]
    fn one_shot_phase_clamps_and_completes_without_wrapping() {
        assert_eq!(advance_one_shot_phase(0.0, 0.4, 1.0), 0.4);
        assert_eq!(advance_one_shot_phase(0.8, 0.4, 1.0), 1.0);
        assert_eq!(advance_one_shot_phase(1.0, 0.4, 1.0), 1.0);
        assert!(one_shot_is_finished(1.0, 1.0));
        assert!(!one_shot_is_finished(0.999, 1.0));
        assert_eq!(advance_one_shot_phase(0.2, -1.0, 1.0), 0.2);
    }

    #[test]
    fn action_interruptions_require_a_higher_priority_and_an_interruptible_source() {
        let binding = |name: &str, priority, interruptible| AnimationActionBinding {
            name: name.to_owned(),
            clip: name.to_owned(),
            key: "e".to_owned(),
            priority,
            interruptible,
            apply_root_motion: false,
            track_camera_aim: true,
        };
        let active = binding("active", 10, true);
        assert!(animation_action_can_interrupt(
            &active,
            &binding("higher", 11, true)
        ));
        assert!(!animation_action_can_interrupt(
            &active,
            &binding("equal", 10, true)
        ));
        assert!(!animation_action_can_interrupt(
            &active,
            &binding("lower", 9, true)
        ));
        assert!(!animation_action_can_interrupt(
            &binding("locked", 1, false),
            &binding("higher", u8::MAX, true)
        ));
    }

    #[test]
    fn action_bindings_are_optional_unique_and_do_not_shadow_movement() {
        let mut config = ControllerConfig::default();
        assert!(config.validate().is_ok());

        config.action_bindings.push(AnimationActionBinding {
            name: "wave".to_owned(),
            clip: "wave".to_owned(),
            key: "e".to_owned(),
            priority: 5,
            interruptible: true,
            apply_root_motion: false,
            track_camera_aim: true,
        });
        assert!(config.validate().is_ok());

        config.action_bindings[0].key = "w".to_owned();
        assert!(config.validate().is_err());
        config.action_bindings[0].key = "e".to_owned();
        config.action_bindings.push(AnimationActionBinding {
            name: "wave_alias".to_owned(),
            clip: "wave".to_owned(),
            key: "E".to_owned(),
            priority: 6,
            interruptible: true,
            apply_root_motion: false,
            track_camera_aim: true,
        });
        assert!(config.validate().is_err());
    }

    #[test]
    fn action_root_motion_must_be_explicitly_authored() {
        let mut config = ControllerConfig::default();
        config.action_bindings.push(AnimationActionBinding {
            name: "dash".to_owned(),
            clip: "dash".to_owned(),
            key: "e".to_owned(),
            priority: 5,
            interruptible: true,
            apply_root_motion: true,
            track_camera_aim: false,
        });
        let stationary = AnimationClip {
            duration: 1.0,
            tracks: HashMap::new(),
            root_motion: RootMotionCurve::stationary(1.0),
        };
        let library = AnimationLibrary {
            clips: HashMap::from([("dash".to_owned(), stationary.clone())]),
        };
        assert!(validate_action_assets(&config, &library).is_err());

        config.action_bindings[0].apply_root_motion = false;
        assert!(validate_action_assets(&config, &library).is_ok());
        assert!(validate_action_assets(&config, &AnimationLibrary::default()).is_err());

        config.action_bindings[0].apply_root_motion = true;
        let authored = AnimationClip {
            root_motion: RootMotionCurve {
                source: RootMotionSource::Authored,
                ..stationary.root_motion.clone()
            },
            ..stationary
        };
        let library = AnimationLibrary {
            clips: HashMap::from([("dash".to_owned(), authored)]),
        };
        assert!(validate_action_assets(&config, &library).is_ok());
    }

    #[test]
    fn simultaneous_action_triggers_resolve_by_priority_then_name() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyE);
        keys.press(KeyCode::KeyF);
        let bindings = vec![
            AnimationActionBinding {
                name: "zeta".to_owned(),
                clip: "zeta".to_owned(),
                key: "e".to_owned(),
                priority: 10,
                interruptible: true,
                apply_root_motion: false,
                track_camera_aim: true,
            },
            AnimationActionBinding {
                name: "alpha".to_owned(),
                clip: "alpha".to_owned(),
                key: "f".to_owned(),
                priority: 10,
                interruptible: true,
                apply_root_motion: false,
                track_camera_aim: true,
            },
        ];
        let selected = requested_animation_action(&keys, &bindings).unwrap();
        assert_eq!(selected.name, "alpha");
    }

    #[test]
    fn fall_animation_and_landing_require_strictly_more_than_one_second() {
        let mut motion = PlayerMotion {
            grounded: false,
            vertical_speed: -1.0,
            ..default()
        };
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.5, 1.0, 1.0),
            FallAnimationTransition::None
        );
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.5, 1.0, 1.0),
            FallAnimationTransition::None,
            "a fall lasting exactly one second must not start the fall pose"
        );
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.001, 1.0, 1.0),
            FallAnimationTransition::Started
        );
        assert_eq!(
            advance_fall_animation_state(&mut motion, 1.0, 1.0, 1.0),
            FallAnimationTransition::None,
            "one second of fall animation is not enough to land"
        );
        assert_eq!(motion.fall_animation_elapsed_s, 1.0);
        advance_fall_animation_state(&mut motion, 0.001, 1.0, 1.0);
        motion.grounded = true;
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.0, 1.0, 1.0),
            FallAnimationTransition::Landed
        );
        assert!(!motion.fall_animation_started);
    }

    #[test]
    fn tangent_gravity_is_zero_on_flat_ground() {
        let tangent = ground_tangent_gravity(Vec3::new(0.0, -58.86, 0.0), Vec3::Y);
        assert!(tangent.length() <= 1.0e-5);
    }

    #[test]
    fn tangent_gravity_cancels_downhill_acceleration_on_a_slope() {
        let gravity = Vec3::new(0.0, -58.86, 0.0);
        let normal = Vec3::new(-0.057, 1.0, -0.403).normalize();
        let tangent = ground_tangent_gravity(gravity, normal);

        assert!(tangent.length() > 1.0);
        assert!(tangent.dot(normal).abs() <= 1.0e-4);
        assert!(tangent.z < 0.0, "gravity should pull downhill toward -Z");
        assert!(
            tangent.y < 0.0,
            "the downhill tangent follows the descending slope"
        );
        let correction = -tangent;
        assert!((correction + tangent).length() <= 1.0e-5);
    }

    #[test]
    fn invalid_ground_normal_does_not_create_a_gravity_correction() {
        assert_eq!(
            ground_tangent_gravity(Vec3::new(0.0, -9.81, 0.0), Vec3::ZERO),
            Vec3::ZERO
        );
    }

    #[test]
    fn upward_motion_cannot_be_mistaken_for_ground_contact_by_the_probe() {
        assert!(!ground_probe_confirms_ground(true, 4.3));
        assert!(ground_probe_confirms_ground(true, 0.00005));
        assert!(ground_probe_confirms_ground(true, 0.0001));
        assert!(!ground_probe_confirms_ground(true, 0.001));
        assert!(ground_probe_confirms_ground(true, 0.0));
        assert!(ground_probe_confirms_ground(true, -0.1));
        assert!(!ground_probe_confirms_ground(false, -0.1));
    }

    #[test]
    fn brief_falls_and_upward_motion_do_not_start_fall_or_landing() {
        let mut motion = PlayerMotion {
            grounded: false,
            vertical_speed: -1.0,
            ..default()
        };
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.9, 1.0, 1.0),
            FallAnimationTransition::None
        );
        motion.grounded = true;
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.0, 1.0, 1.0),
            FallAnimationTransition::None
        );
        motion.grounded = false;
        motion.vertical_speed = 4.0;
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.2, 1.0, 1.0),
            FallAnimationTransition::None
        );
        assert_eq!(motion.fall_elapsed_s, 0.0);
        assert!(!motion.fall_animation_started);
    }

    #[test]
    fn flying_clears_fall_state() {
        let mut motion = PlayerMotion {
            grounded: false,
            fly_enabled: true,
            vertical_speed: -4.0,
            fall_elapsed_s: 1.5,
            fall_animation_elapsed_s: 1.2,
            fall_animation_started: true,
            ..default()
        };
        assert_eq!(
            advance_fall_animation_state(&mut motion, 0.5, 1.0, 1.0),
            FallAnimationTransition::None
        );
        assert_eq!(motion.fall_elapsed_s, 0.0);
        assert_eq!(motion.fall_animation_elapsed_s, 0.0);
        assert!(!motion.fall_animation_started);
    }

    #[test]
    fn checked_in_sneak_and_air_movement_assets_are_loaded() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action files must load");
        validate_required_movement_assets(&config, &animations)
            .expect("all sneak and air movement clips must load");
        for name in [
            "kneel",
            "sneak",
            "fall",
            "landing",
            "fly",
            "creative_idle",
            "creative_fly_forward",
            "creative_fly_backward",
        ] {
            assert!(
                animations.clips.contains_key(name),
                "required movement clip '{name}' was not loaded"
            );
        }
        assert!(animations.clips.get("fall").unwrap().duration > 8.0);
        assert_eq!(
            animations.clips.get("sneak").unwrap().root_motion.source,
            RootMotionSource::FootContacts,
            "the sneak gait must synthesize locomotion from its configured foot contacts"
        );
    }

    #[test]
    fn cruise_flight_uses_walk_policy_and_shift_uses_run_policy_and_fly_asset() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory).unwrap();
        let air = &config.air_movement;
        assert_eq!(air.fly_idle_clip, "creative_idle");
        assert_eq!(air.fly_forward_clip, "creative_fly_forward");
        assert_eq!(air.fly_backward_clip, "creative_fly_backward");
        assert_eq!(air.fly_sprint_clip, "fly");
        assert_eq!(air.fly_sprint_speed_multiplier, 1.5);
        for sector in &config.locomotion.sectors {
            let fly = config
                .locomotion
                .fly_sectors
                .get(&sector.name)
                .unwrap_or_else(|| panic!("fly policy missing '{}'", sector.name));
            let walk = config
                .locomotion
                .walk_sectors
                .get(&sector.name)
                .expect("walk policy must define every sector");
            assert!(
                !fly.reverse_playback,
                "dedicated flight clips are never time-reversed"
            );
            assert_eq!(fly.face_opposite_travel, walk.face_opposite_travel);
            assert_eq!(fly.track_camera_aim, walk.track_camera_aim);
            assert!(config.locomotion.run_sectors.contains_key(&sector.name));
        }
        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("all configured flight assets must load");
        assert!(animations.clips.contains_key("fly"));
    }

    #[test]
    fn checked_in_nod_action_is_bound_and_animates_the_head_without_root_motion() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let binding = config
            .action_bindings
            .iter()
            .find(|binding| binding.name == "nod")
            .expect("the default controller must bind the nod action");
        assert_eq!(binding.key.to_ascii_lowercase(), "n");
        assert_eq!(binding.clip, "nod");
        assert!(!binding.apply_root_motion);
        assert!(!binding.track_camera_aim);

        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action directory must load");
        validate_action_assets(&config, &animations)
            .expect("the configured nod action must pass action asset validation");
        let nod = animations
            .clips
            .get("nod")
            .expect("the configured nod clip must load");
        assert_eq!(nod.root_motion.source, RootMotionSource::Stationary);
        assert_eq!(nod.root_motion.cycle_delta, Vec3::ZERO);
        let head = nod
            .tracks
            .get("Head")
            .expect("the nod clip must contain an authored Head track");
        let start = head.sample_once(0.0, nod.duration);
        let nod_peak = head.sample_once(0.25, nod.duration);
        let angular_delta = 2.0
            * start
                .rotation
                .dot(nod_peak.rotation)
                .abs()
                .clamp(0.0, 1.0)
                .acos();
        assert!(
            angular_delta > 0.1,
            "the checked-in nod must produce a visible Head rotation, got {angular_delta:.4} rad"
        );
    }

    #[test]
    fn checked_in_jump_action_is_loaded_for_physics_driven_takeoff() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let jump_path = human_directory.join("actions").join("jump.json");

        assert!(
            jump_path.is_file(),
            "jump.json must remain in the repository"
        );
        assert_eq!(config.jump.clip, "jump");
        assert_eq!(config.input.jump.to_ascii_lowercase(), "space");
        assert!((MIN_JUMP_IMPULSE_N_S..=MAX_JUMP_IMPULSE_N_S).contains(&config.jump.impulse_n_s));
        assert!(
            !config.excluded_actions.iter().any(|name| name == "jump"),
            "jump must not be excluded from the human controller"
        );

        let animations = AnimationLibrary::load(&human_directory.join("actions"), &config)
            .expect("the checked-in human action directory must load");
        validate_required_movement_assets(&config, &animations)
            .expect("the configured jump animation must be a required human movement asset");
        let jump = animations
            .clips
            .get(&config.jump.clip)
            .expect("jump.json must load under its configured clip name");
        let root = jump
            .tracks
            .get("Root")
            .expect("the takeoff clip must contain its root track");
        let start_root = root.sample(root.times[0]).translation;
        assert!(
            root.times
                .iter()
                .all(|time| { root.sample(*time).translation.distance(start_root) < 1.0e-4 }),
            "the jump root track must remain in place at every authored keyframe"
        );

        let action = internal_animation_action("jump", &config.jump.clip, u8::MAX);
        assert!(
            !action.apply_root_motion,
            "jump animation must not drive collider motion"
        );
    }

    #[test]
    fn checked_in_jump_impulse_has_a_natural_ballistic_flight_envelope() {
        let human_directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("entity_data")
            .join("human");
        let config = ControllerConfig::load(&human_directory)
            .expect("the checked-in human controller config must be valid");
        let defaults = ControllerConfig::default();
        assert_eq!(defaults.player.mass_kg, 70.0);
        assert_eq!(defaults.jump.impulse_n_s, 840.0);
        let mass_kg = config.player.mass_kg;

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let engine_config = crate::config::RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("tests/fixtures/sandbox/world.json"),
        )
        .expect("the checked-in engine physics settings must be valid");
        let gravity = engine_config.effective_gravity_m_s2();
        assert!(gravity[0].abs() < 1.0e-5 && gravity[2].abs() < 1.0e-5);
        let gravity_m_s2 = f64::from(gravity[1].abs());

        assert!(mass_kg.is_finite() && (1.0..=1_000.0).contains(&mass_kg));
        let takeoff_speed_m_s = f64::from(config.jump.impulse_n_s / mass_kg);
        assert!(
            (takeoff_speed_m_s - 12.0).abs() < 0.02,
            "the configured impulse must produce a 12 m/s takeoff speed, got {takeoff_speed_m_s:.3} m/s"
        );
        let apex_height_m = takeoff_speed_m_s.powi(2) / (2.0 * gravity_m_s2);
        let flight_time_s = 2.0 * takeoff_speed_m_s / gravity_m_s2;

        assert!(
            (1.15..=1.30).contains(&apex_height_m),
            "the checked-in impulse should produce a ~1.22 m ballistic apex, got {apex_height_m:.3} m"
        );
        assert!(
            (0.38..=0.44).contains(&flight_time_s),
            "the checked-in impulse should produce a ~0.41 s ballistic flight, got {flight_time_s:.3} s"
        );
    }

    #[test]
    fn ground_jump_requires_stable_ground_contact_and_never_uses_air_assistance() {
        assert!(can_start_ground_jump(true, false, 0.0));
        assert!(can_start_ground_jump(
            true,
            false,
            GROUND_CONTACT_UPWARD_VELOCITY_EPSILON_M_S * 0.5
        ));
        assert!(!can_start_ground_jump(false, false, 0.0));
        assert!(!can_start_ground_jump(true, true, 0.0));
        assert!(!can_start_ground_jump(true, false, -0.1));
        assert!(!can_start_ground_jump(true, false, 0.1));

        assert!(can_request_ground_jump(true, false, true, true, false, 0.0));
        assert!(!can_request_ground_jump(true, true, true, true, false, 0.0));
        assert!(!can_request_ground_jump(
            true, false, false, true, false, 0.0
        ));
        assert!(!can_request_ground_jump(
            false, false, true, true, false, 0.0
        ));
    }

    #[test]
    fn action_matrices_are_read_as_row_major_transforms() {
        let matrix = [
            1.0, 0.0, 0.0, 2.0, 0.0, 1.0, 0.0, 3.0, 0.0, 0.0, 1.0, 4.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let transform = transform_from_matrix(&matrix);
        assert_eq!(transform.translation, Vec3::new(2.0, 3.0, 4.0));
    }
}
#[cfg(test)]
mod spawn_safety_tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use bevy::math::DVec3;

    use super::{
        HUMAN_SMOKE_BARRIER_DEPTH_M, PLAYER_SPAWN_CLEARANCE_M,
        generated_natural_terrain_surface_y_at_spawn, generated_platform_surface_y_at_spawn,
        human_smoke_barrier_height_m, human_smoke_barrier_max_distance_m,
        human_smoke_barrier_offset_m, resolve_player_spawn_position, safe_spawn_feet_y,
    };
    use crate::config::{RuntimeConfig, WorldGeneration};

    #[test]
    fn human_smoke_barrier_intercepts_within_the_measured_walk_window() {
        let capsule_radius_m = 0.32;
        let capsule_height_m = 2.0;
        let baseline_walk_distance_m = 0.144;
        let barrier_height_m = human_smoke_barrier_height_m(capsule_height_m, capsule_radius_m);
        let barrier_half_height_m = barrier_height_m * 0.5;
        let capsule_half_height_m = capsule_height_m * 0.5;
        let vertical_margin_m = barrier_half_height_m - capsule_half_height_m;
        let vertical_rounding_tolerance_m = f32::EPSILON * barrier_height_m.max(1.0);
        let offset_m = human_smoke_barrier_offset_m(capsule_radius_m, baseline_walk_distance_m);
        // Avian's Collider::cuboid arguments are full extents, not half extents.
        let barrier_half_depth_m = HUMAN_SMOKE_BARRIER_DEPTH_M * 0.5;
        let clearance_m = offset_m - barrier_half_depth_m - capsule_radius_m;
        let maximum_distance_m = human_smoke_barrier_max_distance_m(baseline_walk_distance_m);

        assert!(
            vertical_margin_m + vertical_rounding_tolerance_m >= capsule_radius_m,
            "barrier must extend beyond both capsule tips by at least one radius"
        );
        assert!(
            clearance_m > 0.0,
            "barrier must not overlap the idle capsule"
        );
        assert!(
            clearance_m <= maximum_distance_m,
            "barrier must be reachable inside the measured walk window"
        );
        assert!(
            maximum_distance_m < baseline_walk_distance_m,
            "an unobstructed walk must exceed the collision acceptance threshold"
        );
    }

    fn flat_platform_runtime() -> (RuntimeConfig, PathBuf) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("physics-sandbox-spawn-safety-{nonce}"));
        fs::create_dir_all(&directory).expect("temporary world directory must be created");
        let manifest_path = directory.join("world.json");
        fs::write(
            &manifest_path,
            r#"{
                "schema_version": 1,
                "id": "spawn-safety-platform",
                "name": "Spawn Safety Platform",
                "gravity_m_s2": null,
                "generation": {
                    "kind": "flat_platform",
                    "size_units": 256,
                    "border_height_units": 4,
                    "border_thickness_units": 2
                },
                "regions": [],
                "objects": []
            }"#,
        )
        .expect("temporary world manifest must be written");
        let runtime = RuntimeConfig::load(root.join("data"), root.join("assets"), manifest_path)
            .expect("flat platform test world must load");
        (runtime, directory)
    }

    #[test]
    fn generated_platform_spawn_is_raised_above_interior_and_perimeter() {
        let (runtime, directory) = flat_platform_runtime();
        let interior = resolve_player_spawn_position(&runtime, [0.0, -10.0, 0.0], 0.32)
            .expect("interior spawn position must resolve");
        let perimeter = resolve_player_spawn_position(&runtime, [-127.5, -10.0, 0.0], 0.32)
            .expect("perimeter spawn position must resolve");
        let outside = resolve_player_spawn_position(&runtime, [200.0, -10.0, 0.0], 0.32)
            .expect("out-of-platform spawn position must resolve");

        assert!((interior.y - (1.0 + PLAYER_SPAWN_CLEARANCE_M)).abs() < 1.0e-9);
        assert!((perimeter.y - (5.0 + PLAYER_SPAWN_CLEARANCE_M)).abs() < 1.0e-9);
        assert_eq!(outside.y, -10.0);

        fs::remove_dir_all(directory).expect("temporary world directory must be removed");
    }

    #[test]
    fn generated_surface_sampling_respects_capsule_footprint() {
        let generation = WorldGeneration::FlatPlatform {
            size_units: 256,
            border_height_units: 4,
            border_thickness_units: 2,
        };
        let interior =
            generated_platform_surface_y_at_spawn(DVec3::new(0.0, 0.0, 0.0), 0.32, &generation);
        let border =
            generated_platform_surface_y_at_spawn(DVec3::new(-127.5, 0.0, 0.0), 0.32, &generation);

        assert_eq!(interior, Some(1.0));
        assert_eq!(border, Some(5.0));
    }

    #[test]
    fn requested_spawn_above_terrain_is_never_moved_down() {
        assert_eq!(safe_spawn_feet_y(12.0, Some(5.0)), 12.0);
        assert_eq!(safe_spawn_feet_y(-3.0, None), -3.0);
        assert_eq!(
            safe_spawn_feet_y(-3.0, Some(5.0)),
            5.0 + PLAYER_SPAWN_CLEARANCE_M
        );
    }

    #[test]
    fn natural_terrain_spawn_is_raised_above_the_entire_capsule_footprint() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runtime = RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("worlds/natural-terrain-1796047117786796100/world.json"),
        )
        .expect("checked-in natural terrain world must load");
        let requested = DVec3::new(0.0, -10.0, 0.0);
        let highest_surface =
            generated_natural_terrain_surface_y_at_spawn(requested, 0.32, &runtime)
                .expect("natural terrain sampler must return a footprint height");
        let resolved = resolve_player_spawn_position(&runtime, [0.0, -10.0, 0.0], 0.32)
            .expect("natural terrain spawn must resolve");

        assert!(
            (resolved.y - (highest_surface + PLAYER_SPAWN_CLEARANCE_M)).abs() < 1.0e-9,
            "spawn must clear the highest sampled terrain under the capsule, got {}",
            resolved.y
        );
    }

    #[test]
    fn authored_static_voxel_column_lifts_spawn_above_its_actual_top() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let runtime = RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("tests/fixtures/sandbox/world.json"),
        )
        .expect("authored terrain fixture must load");
        let resolved = resolve_player_spawn_position(&runtime, [7.5, -10.0, 7.5], 0.32)
            .expect("authored terrain spawn position must resolve");

        assert!(
            (resolved.y - (1.0 + PLAYER_SPAWN_CLEARANCE_M)).abs() < 1.0e-9,
            "spawn must clear the top of the static voxel terrain surface, got {}",
            resolved.y
        );
    }
}
