# Autonomous implementation workstreams

This repository has several large, independent implementation areas. Any connected coding agent may take ownership of a workstream and carry it through to integration without waiting for additional scope instructions.

## Workstreams

- **Block simulations:** deliver the remaining source-defined block behavior and lifecycle simulation as a coherent runtime.
- **Fluids:** deliver the full fluid system and its integration with block states and the voxel world.
- **Big Globe generation:** deliver the Big Globe content and world-generation integration end to end.
- **Remaining content parity:** complete the remaining source-backed block, state, geometry, material, and interaction integration.

Each agent should choose its own architecture, decomposition, sequencing, and supporting sub-tasks. Coordinate with other workstreams through the repository and avoid conflicting edits. Do not stop at descriptors, plans, or isolated adapters: integrate the result into the running project and carry it through the relevant validation.

## Integration constraints

- Work only on the existing `integration/natural-terrain-vegetation-wip` branch.
- Do not create branches, force-push, or modify `main`.
- Integrate changes as fast-forward commits against the latest branch head.
- Keep the full non-air catalogue placeable while the specialized implementations are developed.
- Keep source status/provenance distinct from placement availability; generic placement must not be presented as completed simulation.
- Reuse the existing project Dirt PBR material for generic placement fallback until a source-backed material is implemented.
- Own validation and repair failures introduced by the workstream. Report concrete commits and end-to-end outcomes; do not report a descriptor or source index as a completed runtime capability.

These workstreams are intentionally broad. The implementing agent owns the technical decisions within its workstream.
