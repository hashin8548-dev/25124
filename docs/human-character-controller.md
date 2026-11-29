# Human character controller

The human controller is loaded from `data/entity_data/human/controller.json`. Action files are discovered recursively under `data/entity_data/human/actions/`; each JSON file is keyed by its filename (without `.json`). The configured locomotion actions must be named by the values of `locomotion.idle_clip`, `walk_clip`, and `run_clip`.

## Controls and camera

| Input | Behavior |
| --- | --- |
| W / A / S / D | Walk relative to camera yaw |
| Shift + W / A / S / D | Run relative to camera yaw |
| Mouse | Rotate camera aim in yaw and pitch |

Gameplay has no camera-translation controls. In Simulation the mouse is captured; the camera follows behind and to the right of the character. The central white crosshair is UI-only and does not change movement direction.

## Direction policy

`locomotion.sectors` defines the angular sectors used to classify normalized input vectors. Each sector name must have entries in both `walk_sectors` and `run_sectors`.

Each `MovementRule` independently controls:

- `reverse_playback`: play the selected action backwards (used by reverse walking).
- `face_opposite_travel`: turn the body opposite the travel vector (used by reverse walking, so the character's back faces the target direction).
- `track_camera_aim`: allow the neck/chest/head aim distribution to follow camera yaw and pitch.

The supplied policy keeps camera aim for forward and forward-diagonal movement. Side movement turns the body toward travel and disables camera tracking. Walking backward and backward-diagonally reverses the walk action and faces opposite travel while the head tracks the camera. Running in side/backward sectors faces the travel direction and disables camera tracking.

The rig uses local `-Z` as its forward direction and local `+Y` as up. The camera and body yaw calculations use that same convention; reverse playback, body facing, and root-motion displacement therefore agree on the meaning of forward/backward.

## Runtime root motion

At startup, every action JSON is parsed and a root-motion curve is cached per clip.

1. Meaningful authored horizontal root displacement takes precedence. That displacement is removed from the rendered root pose before being applied to the character collider, preventing double movement while preserving vertical root bob.
2. In-place synthesis is limited to the clip names listed in `root_motion.infer_for_clips`. The shipped list contains `walk` and `run`; idle, gesture, and other clips do not receive synthesized locomotion.
3. The runtime evaluates the configured terminal foot-bone trajectories in root space. Low-foot samples with bounded vertical speed estimate forward travel from the opposite movement of a planted foot. Centered cyclic differences include the loop boundary.
4. Inference is rejected unless each foot track closes at the loop boundary, enough contact samples pass the configured thresholds, forward speed is plausible, velocity variation is bounded, and total cycle displacement is sufficient. Rejected clips retain stationary horizontal root motion rather than receiving an invented trajectory.
5. The animation-derived displacement is passed to Avian3D `MoveAndSlide`. There is no independent horizontal velocity or code-driven position translation; the only separate velocity term is vertical gravity. Collisions constrain the requested animation displacement.

The inference parameters are explicit: `root_bone`, `rig_space_rotation_degrees_xyz`, `foot_bones`, `forward_axis`, `up_axis`, contact thresholds, speed bounds, cycle-closure tolerance, and confidence limits. The supplied rig data is converted from its source orientation by a configurable -90-degree X parent rotation. If the source model or export settings change, validate the bone hierarchy, forward axis, and rest orientation against that source rig.

## Rig and appearance

The `bones` section defines the named hierarchy used to evaluate action tracks. `head_aim.bones` distributes camera aim over the configured torso/chest/head chain using per-bone weights, local-space axes, smoothing, and yaw/pitch limits.

The current branch contains `.blend` and `.fbx` source files, but no glTF/GLB asset. Bevy's built-in scene loader accepts glTF 2.0; it does not directly load Blender or FBX source files. Until a skinned glTF/GLB export and its skeleton mapping are added, the controller spawns a data-configured procedural visual made from primitive mesh parts attached to the named rig bones. The avatar is therefore playable and animated, but it is not yet rendering the original authored skinned mesh.

## Validation

Run `./scripts/validate.ps1` on a machine with the repository's Rust toolchain and Windows build dependencies. The repository validation script checks formatting, all-target compilation, tests, and Clippy with warnings denied.
