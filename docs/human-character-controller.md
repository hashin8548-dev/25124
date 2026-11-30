# Human character controller

The controller and its rig policy are loaded from **data/entity_data/human/controller.json**. Action JSON files are discovered recursively beneath **data/entity_data/human/actions/**; each clip is keyed by its filename without the .json suffix. Filename stems must be globally unique across the recursive directory. The controller's `excluded_actions` list is applied before files are deserialized or added to the runtime animation library; excluded source files remain on disk but are unavailable to the human controller. Each loaded action may contain only one track per bone; ambiguous clips/tracks are rejected instead of silently replacing HashMap entries. The configured jump, idle, walk, run, crouch-idle, sneak, fall, landing, and flight clip names must resolve during player spawn.

## Controls and camera

| Input | Behavior |
| --- | --- |
| W / A / S / D | Walk relative to camera yaw |
| Shift + W / A / S / D | Run relative to camera yaw; while flying, sprint |
| Hold Ctrl + W / A / S / D | Crouch-walk using the sneak gait |
| Hold Ctrl without movement | Crouched idle pose (`kneel.json`) |
| Space | Jump while grounded; ascend while flying |
| F | Toggle flight on or off |
| Hold Ctrl while flying | Descend |
| N | Nod |
| Mouse | Rotate camera aim in yaw and pitch |

Simulation has no camera-translation controls. Mouse look is independent from travel direction. The camera follows behind and slightly to the right of the character; a small white crosshair is rendered at screen center.

## Direction policy

locomotion.sectors defines the angular sectors used to classify the normalized input vector. Every sector name must have entries in walk_sectors, run_sectors, and sneak_sectors. Sneaking uses `kneel` for the idle crouch and `sneak` for its moving gait. The sneak policy follows camera head aim in all eight sectors, reverses the sneak cycle while moving backward (including diagonals), and faces opposite travel on those reverse sectors.

The locomotion.transition_duration_s setting controls a smoothstep cross-fade between idle, walk and run poses. A value of 0 disables cross-fading; positive values are bounded to one second. The transition source clip continues advancing during a normal fade. If input changes again before a fade completes, the currently blended bone pose and root-motion velocity are captured as the new source so the transition does not snap back to an earlier clip. Root displacement is blended separately from the rendered bone pose and continues through the existing collider movement path.

## Flight, falling, and landing

The `player.mass_kg` setting defines the human rigid body's explicit mass (70 kg by default), independent of the capsule's geometric volume or Avian's default collider density. The `jump` object configures the takeoff clip and a single upward impulse in N·s. Space applies that impulse only while the existing ground probe confirms support and vertical velocity is effectively zero; there is no coyote time, input buffer, variable-height logic, apex boost, or air control. The impulse is applied through Avian's mass-aware `Forces` API. The shared `physics.gravity_multiplier` in `data/engine.json` scales both engine-default gravity and world-specific gravity overrides; the checked-in value is 6.0, producing 58.86 m/s² from the 9.81 m/s² base vector. With the default 70 kg mass and 840 N·s impulse, the theoretical ballistic takeoff speed is 12 m/s, the apex is approximately 1.22 m, and total flight time is approximately 0.41 s. A world-specific gravity override keeps its direction and base magnitude but is also multiplied by the shared gravity multiplier. The controller does not change `GravityScale`, write vertical position, or maintain vertical velocity after takeoff, so Avian continues to integrate gravity and collisions normally. The `jump.json` clip is visual only: it plays once, holds its terminal frame, and releases to grounded locomotion on confirmed landing or hands off to the configured fall clip when the fall state starts. Jump root motion is disabled, so animation cannot move the physics collider.

Flight is toggled with F; WASD moves relative to camera yaw, Space ascends, and Ctrl descends. The same Space binding is interpreted contextually: a just-pressed key requests a grounded jump, while a held key controls ascent in flight. Cruise flight uses `creative_idle`, `creative_fly_forward`, and the dedicated `creative_fly_backward` clip with walk-sector facing/head-aim policy; its backward clip is not reverse-played and retains camera tracking. Holding Shift while moving in flight selects `fly.json` as the sprint posture, uses run-sector policy, and multiplies horizontal flight speed by `fly_sprint_speed_multiplier` (default 1.5: 6 m/s cruise, 9 m/s sprint). The checked-in `fly.json` is a static pose, not a cyclic gait; it is used as the sprint posture while the controller supplies the increased travel speed. Flight clips are in-place, so horizontal travel is supplied by the flight controller rather than extracted from animation root motion.

Ground contact is measured each movement frame with a downward capsule shape cast against the collision world. The spawn position is the character's feet position in world coordinates; the flat procedural platform has its top surface at Y=1, so the default controller now starts at Y=2.5 rather than inside its base slab.

A descending character first enters a movement-locked fall state: WASD, run, crouch, and manual action triggers are ignored, while F remains available to enter flight. The `fall` clip starts on the first controller update with downward velocity when `fall_start_delay_s` is zero (the default). It is sampled as a non-looping clip and holds its final pose while the character continues falling. The `landing` one-shot starts on ground contact only when the fall clip itself has been active for strictly more than `landing_min_fall_animation_s` (default 1.0 second). A shorter fall returns directly to grounded locomotion without playing the landing clip. Starting flight, becoming grounded before the fall threshold, or moving upward resets the fall timers.

User-defined actions remain disabled during descent. Air movement speeds, ground probe distance, and walkable slope angle are data-driven in `controller.json`; gravity is configured centrally in `engine.json`.

## One-shot actions

One-shot triggers are optional and data-driven through the top-level `action_bindings` array in `controller.json`. Each entry requires a unique `name`, an action JSON filename stem in `clip`, a `key`, a numeric `priority` from 0 to 255, and explicit `interruptible`, `apply_root_motion`, and `track_camera_aim` policies. For example:

    {
      "name": "wave",
      "clip": "wave",
      "key": "e",
      "priority": 10,
      "interruptible": true,
      "apply_root_motion": false,
      "track_camera_aim": true
    }

The referenced clip must exist beneath `actions/` and must not be one of the configured locomotion clips. Action keys accept letters, digits, Space, Enter, Tab, Escape, and F1-F12; keys cannot collide with movement/run bindings or another action trigger. The default `nod` action is bound to N. It holds the authored idle body pose while the Head track performs a short pitch gesture; camera aim is disabled during the gesture so it does not overwrite the nod.

A triggered action takes full-body animation control and temporarily holds directional locomotion and body turning. Its phase is clamped at the clip endpoint. The final pose is rendered before a `Completed` event is published and the controller cross-fades back to the current input-selected idle, walk, or run clip. An active action can be interrupted only when it is marked `interruptible` and the requested action has strictly higher priority. Simultaneous requests resolve by descending priority, then lexicographically by action name. Requests that cannot interrupt are ignored rather than queued.

Actions never receive synthesized foot-contact locomotion. Collider translation is disabled unless `apply_root_motion` is true, in which case the clip must contain meaningful authored horizontal root displacement; this is validated before the player spawns. One-shot root sampling is clamped to the authored clip duration and cannot accumulate loop cycles. The entity plugin publishes `AnimationActionEvent` messages with `Started`, `Completed`, and `Interrupted` status for gameplay systems that need to react to the lifecycle.

Each MovementRule independently controls:

- reverse_playback: reverse the selected clip (used for backward and reverse-diagonal walking).
- face_opposite_travel: face the character opposite the travel vector (the back faces the travel target).
- track_camera_aim: permit the weighted torso/chest/head chain to follow camera yaw and pitch.

The supplied policy keeps camera aim for forward and forward-diagonal movement. Side movement faces travel and disables camera tracking. Backward walking reverses the walk clip and faces opposite travel while the head can still follow the camera. Backward/side running faces the travel direction and disables camera tracking.

## Authored model and skeleton

The authored model is assets/models/entities/human/human.blend; the source FBX is retained alongside it. The armature is Character_Rig and has 20 deform bones whose names match the action JSON tracks. The rig hierarchy follows the Blender source exactly: Root; torso/chest/head and arm chains; and, on each side, Thigh with sibling Leg and Knee bones.

Bevy loads models/entities/human/human.glb#Scene0 through the Bevy 0.20 glTF 2.0 loader. The controller binds animation tracks to scene nodes by exact bone name. It waits until the WorldAssetRoot has produced its WorldInstance, then checks the full configured bone map before enabling the authored model. Missing nodes or load failures leave the procedural proxy visible and log the cause. The proxy can be disabled separately with model.use_procedural_fallback.

The GLB intentionally preserves the Blender source coordinate basis (export_yup=false). root_motion.rig_space_rotation_degrees_xyz applies the -90-degree X conversion from source Z-up to Bevy Y-up; the source rig's Root bind rotation is accounted for separately when converting root-space foot trajectories. The source forward direction is configured as local -Z in character space.

### Rebuild the GLB

The repository contains scripts/export_human_glb.py and .github/workflows/export-human-model.yml. The workflow runs Blender 5.3.0, the Blender version used to save the checked-in project, with a verified SHA-256 archive. It selects the authored armature and only meshes skinned to it, exports a GLB without duplicating animation data, then validates the GLB container, skin, and all controller bone node names. It also writes human_model_manifest.json with the armature hierarchy and exported node transforms.

To export locally, run this from the repository root in PowerShell:

    & 'C:\Program Files\Blender Foundation\Blender 5.3\blender.exe' --background --python scripts/export_human_glb.py

The workflow reruns on changes to the source blend, exporter, or controller schema and commits the resulting GLB and manifest. Do not hand-edit the generated manifest; rerun the exporter after editing the source model.

## Runtime root motion

At startup, each valid action file is parsed and a root-motion curve is cached.

1. Meaningful authored horizontal root displacement takes priority. It is transferred to the character collider and removed from the rendered root pose exactly once; vertical bob remains in the animation.
2. In-place reconstruction is limited to root_motion.infer_for_clips. The supplied allowlist is walk and run; idle, gestures and one-shot actions are never assigned synthetic locomotion.
3. The runtime evaluates configured foot-bone endpoints in Root space. The source model's foot endpoint is the tail of each Leg_L/R bone, represented by foot_local_points ([0, 0.375, 0] in source bone-local meters). Low-foot samples with bounded vertical speed estimate root speed from the opposite movement of a planted foot. Centered cyclic derivatives include the loop boundary.
4. A clip is rejected unless each configured foot trajectory closes at the cycle boundary, enough stance samples pass the thresholds, speed is plausible, velocity variation is bounded, and the cycle displacement is sufficient. Rejected clips retain stationary horizontal root motion rather than receiving an invented trajectory.
5. The inferred animation-derived displacement is converted to horizontal velocity while grounded; Avian integrates the dynamic body's position and resolves collisions. The airborne fall path does not apply root displacement, modify velocity, or move the body. `MoveAndSlide` with `CustomPositionIntegration` is reserved for flight mode only. Linear damping is explicitly zero.

Inference parameters are data-driven: the root bone and source-to-player basis, foot bones and endpoint offsets, forward/up axes, eligible clips, contact thresholds, speed bounds, cycle-closure tolerance and confidence limits.

## Head aim

head_aim.bones distributes aim over configured torso/chest/head bones. Each bone has an independent weight; local yaw/pitch axes, smoothing, yaw limit, and up/down pitch limits are configurable. Camera transforms are not derived from head transforms, preventing feedback.

## Validation

Run ./scripts/validate.ps1 on Windows with the repository's Rust toolchain to check formatting, all-target compilation, tests and Clippy with warnings denied. The model export workflow separately validates the GLB and skeleton map.

The Linux CI gameplay smoke test launches the rendered application under Xvfb and software Vulkan. It binds the authored GLB, then drives all eight configured direction sectors (forward, both forward diagonals, both lateral directions, backward, and both backward diagonals) at both walk and run speeds through Bevy ButtonInput. Each scenario checks measured horizontal displacement against camera-relative travel, body-facing yaw, reverse playback, and the configured head-aim target. The final stages check mouse-driven camera yaw and pitch through Bevy MouseMotion messages, verify that idle head aim follows the changed camera without rotating/translating the player, and inject Space before the character-follow system to assert that Simulation free-fly input cannot translate the camera. The test then drives the character into a test-only static barrier and asserts that Avian3D constrains the animation-derived displacement. Collision-floor support, camera distance/behind/height/shoulder offsets, camera orientation and FOV, and the crosshair's visibility, center anchoring, configured size, and white color are checked afterward. Shader pipeline failures and Bevy B0004 hierarchy warnings fail the job.
