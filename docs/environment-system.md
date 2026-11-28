# Environment System

## Product decisions

- One complete sunrise-to-sunrise day lasts 7,200 real seconds (2 hours).
- The normalized cycle phase is shared by celestial lighting, atmosphere, weather and cloud presentation.
- Clouds use a hybrid model: a coarse evolving weather field drives a procedural 3D density field; a GPU volumetric renderer consumes that field.
- Weather evolves continuously and drives wind, cloud coverage, precipitation and storm intensity.
- Rendering target is maximum visual quality. Quality tiers and scalable budgets remain configuration, not separate simulation implementations.

## Runtime ownership

`EnvironmentPlugin` owns the environment clock and the shared weather and wind resources. It is registered through `RenderingPlugin`, while gameplay systems may read the same resources without depending on rendering code.

- `clock`: monotonic simulation time plus a wrapped day phase. Weather time must not reset at sunrise.
- `celestial`: analytic sun/moon directions and one shadow-casting key light. A single key light avoids competing shadow maps; separate visible sun and moon disks are renderer responsibilities.
- `weather`: low-frequency evolving humidity, cloud coverage, temperature, precipitation and storm activity.
- `wind`: deterministic world-space sampling with prevailing flow, gusts, turbulence and vertical drafts.
- `clouds/density`: procedural density sampling driven by weather and wind. This is the input contract for the volumetric renderer.

## Cloud rendering target

The production renderer should be a custom Bevy render-graph/shader path, not a mesh made from solid cloud colliders and not Bevy volumetric fog repurposed as clouds.

1. Generate a camera-centered, world-coordinate cloud volume using weather coverage and multi-scale 3D noise.
2. Ray-march the density field with Beer-Lambert extinction, phase-function scattering, sun-facing lighting and cloud self-shadowing.
3. Use temporal reprojection/history accumulation, blue-noise jitter, adaptive step lengths and distance-dependent quality.
4. Keep weather simulation coarse and bounded; advect fields at simulation resolution rather than simulating a full atmospheric fluid at pixel resolution.
5. Use the same wind/weather fields for cloud deformation, object aerodynamic forces, updrafts, precipitation and storm effects.

## Physics coupling

Wind is a velocity field, not a force. Dynamic rigid bodies should sample relative air velocity and apply aerodynamic drag:

`F = 0.5 * rho * Cd * A * |v_air - v_body| * (v_air - v_body)`

The implementation must use each body's exposed area and drag coefficient, clamp pathological forces, and run at a deliberate physics schedule. Static bodies receive no aerodynamic force. Cloud volumes do not create solid collision geometry; interaction is through wind, updraft, precipitation and localized storm effects.

## Implementation status

The initial runtime foundation is present: the two-hour clock, analytic celestial key light, evolving low-frequency weather state, deterministic wind sampling and procedural cloud-density function. The Bevy Earth atmosphere, atmospheric solar disk and camera-following lunar body are now installed. It does not yet include a physically phase-lit moon, GPU cloud ray marcher, temporal cloud history, precipitation particles, lightning, or aerodynamic forces on Avian bodies. Those are the next implementation stages and require runtime/render validation before being called complete.

## Validation gates

- Unit tests: cycle wrap, monotonic weather time, finite bounded cloud density, deterministic wind samples.
- Engine tests: day/night transition, light direction, weather progression across multiple cycles.
- Render tests: atmosphere, volumetric cloud stability, self-shadowing, temporal ghosting and camera movement.
- Physics tests: drag direction, force bounds, no static-body forces, stable fixed-step behavior.
- Performance: capture GPU frame time, CPU simulation time, memory and cloud history cost at target resolutions.
