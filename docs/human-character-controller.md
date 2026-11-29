# Human character controller

The human controller is loaded from `data/entity_data/human/controller.json`. Action files are discovered recursively under `data/entity_data/human/actions/`; each JSON file is keyed by its filename (without `.json`). The configured locomotion actions must be named by the values of `locomotion.idle_clip`, `walk_clip`, and `run_clip`.

## Controls

| Input | Behavior |
| --- | --- |
| W / A / S / D | Walk relative to camera yaw |
| Shift + W / A / S / D | Run relative to camera yaw |
| Mouse | Rotate camera aim in yaw and pitch |

Gameplay has no camera-translation controls. In Simulation the mouse is captured; the camera follows behind and to the right of the character. The central crosshair is UI-only and does not change movement direction.

## Direction policy

`locomotion.sectors` defines the angular sectors used to classify normalized input vectors. Each sector name must have entries in both `walk_sectors` and `run_sectors`.

Each `MovementRule` controls three independent decisions:

- `reverse_playback`: play the selected action backwards (used by reverse walking).
- `face_opposite_travel`: turn the character body opposite the travel vector (used by reverse walking, so the character's back faces the target direction).
- `track_camera_aim`: allow the neck/head aim distribution to follow the camera yaw and pitch.

The supplied policy keeps camera aim for forward and forward-diagonal movement. Side movement turns the body toward travel and disables camera tracking. Walking backward and backward-diagonally reverses the walk action and faces opposite travel while the head tracks the camera. Running in side/backward sectors faces the travel direction and disables camera tracking.

## Root-motion pipeline

At startup the animation library parses all action tracks and caches one root-motion curve per clip.

1. A clip with meaningful authored horizontal root displacement uses that track first. The corresponding horizontal movement is stripped from the rendered root pose, while its vertical animation remains.
2. Only names listed in `root_motion.infer_for_clips` are eligible for in-place reconstruction. The supplied list contains `walk` and `run`; idle, gesture, and other actions are not synthesized as locomotion.
3. Reconstruction evaluates the configured foot-bone trajectories in root space. Low-foot samples with bounded vertical speed estimate the character's forward speed from the opposite foot motion. Cyclic centered differences include the loop boundary.
4. The clip is rejected unless the foot tracks close at the loop boundary, enough contact samples pass the configured thresholds, forward speed is plausible, velocity variation is bounded, and the cycle displacement is large enough. Rejected clips keep stationary horizontal root motion.
5. The resulting animation-derived displacement is passed to Avian3D `MoveAndSlide`. There is no separate horizontal velocity or code-driven position translation. Collision constraints can shorten or redirect the requested displacement.

The inference parameters are deliberately explicit: `root_bone`, `rig_space_rotation_degrees_xyz`, `foot_bones`, `forward_axis`, `up_axis`, contact thresholds, speed bounds, cycle-closure tolerance, and confidence limits. The supplied rig data is converted from its source orientation by the configurable -90 degree X parent rotation. Validate this orientation against the authored rig if the source model or export settings change.

## Rig and appearance

The controller's `bones` section defines the named hierarchy used to evaluate the action tracks. `head_aim.bones` distributes camera aim across the torso/chest/head chain using configurable weights, axes, smoothing, and yaw/pitch limits.

The current branch contains `.blend` and `.fbx` source files, but no glTF/GLB asset. Bevy's built-in scene loader does not consume those source formats directly. Until a skinned glTF/GLB export and its skeleton mapping are added, the controller spawns a data-configured procedural visual made from primitive mesh parts attached to the named rig bones. The avatar is therefore playable and animated, but it is not yet rendering the original authored skinned mesh.

## Validation

Run `./scripts/validate.ps1` on a machine with the repository's Rust toolchain and Windows build dependencies. The checks include formatting, all-target compilation, tests, and Clippy with warnings denied.
