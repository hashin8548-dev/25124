# Voxel save migration design: legacy world format 7

Status: **format-9 / overlay-schema-1 source implementation present; validation pending (2026-12-14).** The Phase A boundary persists player-authored canonical XYZ edits while regenerating deterministic base terrain from the active world manifest. Format-8 edit arrays remain readable input; full VoxelChunk snapshot serialization remains deferred.

## Active Phase A format 9 / voxel-overlay schema 1 — canonical player-edit overlay

The source implementation adds an additive `voxel_edits` array to the existing world-state document. Each entry contains an absolute integer `[X, Y, Z]` position and a canonical `BlockStateKey` (namespaced block ID plus ordered state properties). There is one latest-state record per edited coordinate; `minecraft:air` is stored explicitly so a player break remains authoritative over procedural terrain.

The world ID is already authoritative at the save-file root. Source-chunk coordinates are derived from absolute X/Z with Euclidean division at restore/replay time; section palette indices and streamed owner epochs are never serialized.

Formats 1–7 deserialize with an empty `voxel_edits` list and migrate in memory to format 9 / overlay schema 1. Format-8 saves retain their raw `voxel_edits` array and default the absent overlay schema marker to schema 1. No legacy `block_cells`, `block_excavations`, or `block_inventory` record is converted into an inferred 3D block. Those existing fields retain their current types and values. A F5 snapshot also preserves legacy parcel/inventory entries that the active block catalogue cannot materialize; when an unresolved parcel shares a column with a changed known parcel sequence, F5 fails closed instead of rewriting an incomplete column. The existing temporary-file validation, flush/sync, previous-save and backup rotation in `WorldStateFile::write_atomic` remains the save transaction.

The saved edit ledger is restored on startup/world selection and replays edits into regenerated source chunks before render/collider output is built. Replay is non-destructive: entries remain in the session ledger across unloads, so the same absolute edit is available when its owning region is regenerated. Generated cardinal-boundary fallback chunks receive applicable overlay edits; a live owner snapshot replaces only the matching fallback chunk before derived output is built. Existing in-memory edits win when returning to a world during the same process, so an older disk snapshot cannot overwrite unsaved edits.

This staged boundary persists only player edit deltas, not generated base VoxelChunk sections. The previous proposal below for storing source-owned VoxelChunk records, renaming the legacy ledgers, and recording full-conversion provenance is **deferred**; it is not part of the current Phase A save format.

## Non-negotiable preservation rules

Format 9 is the active world-save write schema; format 8 remains supported as input. The independent `voxel_edit_overlay_schema_version` is currently 1. The format-7 material/accounting payload remains a legacy compatibility contract: do not reinterpret, round, rescale, redistribute, or discard any format-7 value as part of the voxel edit-overlay work.

The current save has three independent material/accounting structures:

- block_cells: ordered, per-column parcels identified by absolute X/Z and block ID, carrying exact mass_units.
- block_excavations: per-column cumulative excavation depth_m.
- block_inventory: per-material mass_units held outside placed terrain.

These are not counts of Minecraft blocks and are not interchangeable with 1 m³ voxel cells. A parcel's vertical contribution is computed by the existing material definition from mass_units / mass_per_placement × height_per_placement_m. That can produce fractional metres and does not imply a one-to-one mass-to-cube conversion. Excavation depth is also continuous and may not align to an integer block boundary.

## Deferred full-chunk serialization proposal (not current format 9)

When, and only when, the runtime voxel terrain state is stable and its migration is independently testable, introduce a future save-format version (v10 or later) with:

1. voxel_chunk_schema_version and a collection of source-owned VoxelChunk records keyed by absolute source chunk X/Z; each chunk retains its own signed vertical sections and explicit dimension bounds.
2. A named legacy_column_ledger containing the exact ordered format-7 block_cells parcel records.
3. A named legacy_excavation_ledger containing the exact format-7 block_excavations records.
4. A named legacy_inventory_ledger containing the exact format-7 block_inventory map.
5. Migration provenance: source save version, migration implementation version, source-record digest, and per-material conservation summary.

The future-version reader must reject unknown/incompatible voxel chunk schema versions without deleting or overwriting the legacy ledgers. The future-version writer must preserve original parcel ordering, coordinate keys, block IDs and floating-point values. The three legacy ledgers remain the source of truth for legacy material accounting until a specific conversion has passed its conservation tests.

## Deferred full-chunk conversion policy

- Never expand mass_units into a rounded count of cubes. That loses fractional parcel mass and can change column height.
- Never turn height_per_placement_m into an integer block count without an explicit, material-specific representational rule and an exact residual ledger.
- Never round excavation depth_m to the nearest block, or infer an excavation depth from an absent voxel section.
- Do not infer block states from the legacy rendered material ID or texture filename. Only a verified block registry and an explicit mapping rule may select semantic states.
- If a column cannot be represented exactly by voxel cells (including fractional parcel mass/height or fractional excavation boundaries), retain the complete original ledger and mark that column as compatibility-projected. Do not claim exact XYZ parity for it.
- Keep inventory mass separate from placed voxels. A voxel placement must debit exactly the material mass prescribed by the existing material model, with any non-integral residual remaining in the accounting ledger.
- Preserve the existing heightfield/column projection as a compatibility layer until a per-material conversion table proves that the voxel and legacy representations agree.

## Future full-chunk migration idempotence and atomicity

Migration runs once on a copied save and produces a candidate for the future schema version; it never mutates the source save in place during conversion. Write the candidate to a sibling temporary file, flush it, validate it by re-reading, and atomically replace only after all checks pass. On any failure, keep the original v7 file intact and report the error.

A repeated migration attempt against an already-migrated save must not create additional voxels, duplicate mass, change parcel ordering, or advance a world revision. The migration provenance/digest must detect whether a save has already been transformed.

## Additional tests required before any future full-chunk serialization

1. **Record preservation:** round-trip all v7 parcel records, inventory entries, excavation records, IDs, coordinate ordering and exact floating-point payloads.
2. **Mass conservation:** per material, compare placed parcel mass + inventory mass before and after. Require exact source-record preservation; where a conversion ledger is introduced, require its per-material sum to equal the v7 total with no unexplained residual.
3. **Height preservation:** recompute every legacy column's height from its ordered parcels and material definitions before and after; retain fractional residuals exactly.
4. **Excavation preservation:** compare each absolute X/Z excavation coordinate and depth value before and after without integer snapping.
5. **Voxel mapping:** test only explicitly representable whole-block cases; test fractional parcel mass, non-1 m placement height, fractional excavation, unknown material ID and missing registry mapping as non-lossy compatibility cases.
6. **Negative/large coordinates:** preserve absolute signed column coordinates and map them to source chunks/sections with floor division.
7. **Idempotence/crash recovery:** repeated conversion produces the same digest; simulated write/validation failure leaves v7 untouched and does not publish partial v10 state.
8. **Runtime parity:** after reload, compare voxel samples, collision shapes, legacy heightfield projection, excavation floors, inventory and placed-mass totals.

## Sequencing gate

Do not implement this design until:
- normal terrain generation produces a stable, registered voxel payload;
- the actual Bevy material/mesh and Avian collision path is validated beyond the debug fixture;
- chunk unload/reload and world-revision semantics are stable;
- per-material whole/fractional legacy conversion policy is proven by the test matrix;
- the source block catalogue is complete enough for every mapped semantic state.

Until that separate gate passes, format 9 / overlay schema 1 remains limited to player-edit deltas; full VoxelChunk snapshots and legacy material-to-voxel conversion remain disabled.
