# Environment System

## Product decisions

- The default sunrise-to-sunrise cycle lasts 7,200 real seconds (2 hours); environment.day_cycle_seconds can be configured from 60 to 86,400 seconds.
- The normalized cycle phase is shared by celestial lighting, atmosphere, weather and cloud presentation.
- Clouds use a hybrid model: a coarse evolving weather field drives a procedural 3D density field; a GPU volumetric renderer consumes that field.
- Weather evolves continuously and drives cloud coverage, precipitation, storm intensity and visual cloud advection.
- Rendering target is maximum visual quality. Quality tiers and scalable budgets remain configuration, not separate simulation implementations.

## Runtime ownership

EnvironmentPlugin owns the environment clock, weather state and visual cloud-advection flow. It is registered through RenderingPlugin. Environmental wind is not coupled to gameplay physics.

- clock: unscaled real-time progression, monotonic elapsed time and a wrapped 24-hour cycle. The cycle duration is loaded from data/engine.json, defaulting to two hours.
- celestial: analytic sun/moon directions and one shadow-casting key light. The visible moon is currently a camera-relative sphere placeholder.
- weather: low-frequency evolving humidity, cloud coverage, temperature, precipitation, storm activity and integrated cloud advection.
- wind: mean horizontal flow used only to advect the visual cloud field.
- clouds: depth-aware fullscreen volume compositor, using a bounded procedural cloud field, integrated weather advection and a short sun-facing self-shadow march. The CPU density reference now mirrors the GPU density equation and altitude envelope.

## Rendering profile

The camera uses Bevy's HDR intermediate target, raymarched Earth atmosphere, a 64-sample sky integration budget, ACES tonemapping, natural bloom and temporal anti-aliasing. TAA enables the depth and motion-vector prepasses and is paired with MSAA disabled. Its view-frustum far distance is data-driven and defaults to 20,000 m, covering the configured 512-chunk LOD radius. The cloud compositor uses this same distance as its raymarch limit. Bevy's perspective depth is infinite reverse-Z; the far value bounds frustum visibility and cloud work rather than changing depth reconstruction. This is a deliberately expensive quality-first profile and has not yet been GPU frame-time profiled on target hardware.

Bevy models Atmosphere as a planet entity whose GlobalTransform is the planet center. Because this application uses a very large flat world, the atmosphere anchor follows the active camera in absolute X/Z while keeping its center one Earth radius below absolute sea level. The anchor is converted through WorldOrigin and updated before transform propagation, preventing the atmosphere from being lost when the floating origin moves far from the initial world origin. This is a local flat-world approximation; it does not introduce planetary terrain curvature.

## Cloud rendering target

The cloud renderer is a custom depth-aware Bevy Core3D compositor, not a mesh made from solid cloud colliders and not Bevy volumetric fog repurposed as clouds.

1. Generate a camera-centered world-space density field using weather coverage, integrated advection and multi-scale procedural noise.
2. Ray-march the density field with Beer-Lambert extinction, phase-function scattering, sun-facing lighting and cloud self-shadowing.
3. Add dedicated volumetric motion vectors and temporal history/denoising before moving the compositor into TAA; until then, render the cloud composite immediately after TAA and before tonemapping to avoid ghost trails. Add blue-noise jitter, adaptive step lengths and distance-dependent quality.
4. Keep weather simulation coarse and bounded; advect fields at simulation resolution rather than simulating a full atmospheric fluid at pixel resolution.
5. Keep wind/weather coupling on the visual environment side; it advects clouds but does not apply forces to rigid bodies.

## Physics coupling

The environment applies no aerodynamic drag, wind force or cloud updraft to rigid bodies. Wind is retained only as a visual weather input that advects cloud noise. Dynamic bodies are governed by Avian gravity, collision contacts, material properties and explicitly authored gameplay forces.

## Implementation status

Implemented: the configurable unscaled clock (two-hour default); analytic celestial key light; Earth atmosphere and solar disk; camera-relative lunar placeholder; camera-following flat-world atmosphere anchor; evolving weather state; mean-wind cloud advection; depth-aware distance-adaptive 16–128 step GPU cloud compositor with self-shadow samples and sun/moon day-night lighting, composited after TAA and before tonemapping; CPU cloud-density reference matching the shader's periodic noise, coverage curve and altitude envelope; raymarched atmosphere, configurable large-world camera far clip and TAA camera profile.

Not yet implemented: a spatial coarse weather volume; cloud temporal-history reprojection and volumetric motion vectors; blue-noise sequence/denoising; distance LOD; physically phase-lit moon; precipitation particles and lightning. Cloud illumination uses a twilight/daylight blend and a low-intensity lunar source approximation; it is not a calibrated atmospheric radiometry model. The GPU WESL pipeline still requires runtime validation and target-hardware profiling before the environment system can be considered complete.

## Validation gates

- Unit tests: configurable cycle wrap, monotonic weather time, finite bounded cloud density, shader/CPU density parity and continuous visual cloud advection. Configuration validation covers day-cycle duration and camera far-clip coverage.
- Engine tests: day/night transition, light direction, weather progression across multiple cycles, atmosphere tracking through floating-origin rebases.
- Render tests: atmosphere integration, depth-aware volumetric cloud stability, self-shadowing, temporal ghosting and camera movement.
- Physics tests: gravity-driven free-fall integration, contact response and stable fixed-step behavior. Environmental wind and cloud updrafts do not apply rigid-body forces.
- Performance: capture GPU frame time, CPU simulation time, memory and cloud-history cost at target resolutions.
