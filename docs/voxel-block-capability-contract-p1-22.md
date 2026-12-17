# P1-22 — Canonical block capability and behavior contract

Status: **published for parallel interface use**. This contract defines the current P1-22 API boundary; it does not admit any catalogue entry or claim Phase A acceptance.

## Identity and registry

- Identity remains `BlockStateKey { block_id: NamespacedId, properties: BTreeMap<String, String> }` at absolute integer `BlockPosition` XYZ. Palette indices are never cross-system identity.
- `BlockStateDefinition` owns canonical property domains and `BlockCapabilities`.
- `BlockCapabilities` is the single capability surface: model and weighted variants, render class, collision, selection, occlusion, physical properties, editor interactions, fluid semantics, block light, support, source mining metadata, behavior handler and persistence policy.
- `BlockStateRegistry` admits only validated definitions whose `BlockBehaviorHandler::is_registerable()` is true. `Blocked`, `Unsupported`, and `Unclassified` handlers are never registerable.
- `CatalogueEntry.behavior_definition` is a per-identity source-backed handler/disposition. Vanilla static entries use `Static`; dynamic entries retain a concrete handler only as a sub-handler of a fail-closed `Composite` while any source lifecycle dependency remains unresolved; Big Globe custom entries remain `Blocked`; incompatible source-only IDs remain `Unsupported`.
- When an entry has a runtime `definition`, the loader requires `definition.capabilities.behavior` to equal `behavior_definition.handler`. This prevents a registerable capability-level handler from bypassing a blocked per-identity composite; the same blocked handler must also fail direct `BlockStateRegistry` registration.
- Catalogue status remains independent of behavior disposition. A complete behavior handler does not admit a block without canonical state, material provenance, validated model/maps, collision shape, and all other required capabilities.

## Behavior API

`BlockBehaviorHandler` is data-driven and currently covers:
- `Gravity`: scheduled fall proposals with maximum fall distance and loaded/replaceable destination checks.
- `SpreadableSurface`: source light/cover thresholds, bounded candidate attempts, spread and dirt reversion.
- `AxisOrientedPlacement`: canonical axis-property domain and placement orientation.
- `LeafDistanceDecay`: persistent-leaf exemption, neighbor distance propagation and distance-7 decay.
- `PlantSupport`: explicit support predicate; unknown support is an error, not treated as air.
- `CropGrowth`: age transition gated by light, soil result and source RNG/moisture result.
- `Composite`: ordered sub-handlers; a nested blocker keeps the whole composite non-registerable.
- `Blocked`, `Unsupported`, and `Unclassified`: explicit fail-closed dispositions.

`evaluate_block_behavior` consumes an immutable `BlockBehaviorInput` and returns `BlockBehaviorWrite` proposals with expected-state guards. It never mutates chunks. Gravity emits both cell writes for one atomic owner transaction. Tick order, RNG draws, soil/support queries, chunk-loaded state and current snapshot revision are supplied by the owner/scheduler; handlers do not invent them.

`BlockLightProperties` stores pinned source emission/filter values. `BlockLightField` propagates block light through a bounded loaded snapshot, treats unknown/unloaded cells as unknown rather than air, and rebuilds after source removal to avoid stale light. Sky light remains separate.

`BlockMiningProperties` records source survival hardness, blast resistance, diggability, tool IDs, drop IDs and material. These values are not editor permissions or target item handles. `BlockSupportRule` describes source support semantics separately from immediate editor interaction policy. Handler-specific soil predicates (for example crop growth) are typed in the behavior handler; evaluators require the scheduler's verified support/soil result rather than querying unloaded cells or assuming air. `BlockPersistenceProperties` explicitly describes random/scheduled tick policy and versioned pending behavior data.

## Consumer contract

**Agent 2 — model/material/mesh/collider:** consume canonical `BlockCapabilities.model`, `model_variants`, `render_class`, `occlusion`, `collision`, `selection`, `physical`, `fluid`, and `light`. Do not infer collision/selection from render geometry or source mining hardness. Build products from one canonical snapshot and retain the owner/build revision identity requested by Agent 4.

**Agent 3 — player targeting/editing:** consume `capabilities.selection` for ray intersection, `capabilities.collision` for physical overlap, and `capabilities.interactions` for immediate editor break/place/replace legality. `capabilities.mining` is source survival metadata and must not silently gate editor-immediate edits or create drops. Source support/soil rules apply only where the selected interaction mode explicitly requires source placement semantics.

**Agent 4 — owner/transactions:** treat `BlockBehaviorWrite` as a proposal. Validate expected states against the current owner revision and commit related writes atomically through the single owner transaction. Never let a behavior evaluator mutate chunks or bypass ordered events.

**Agent 5 — persistence:** persist canonical `BlockStateKey` properties. Pending scheduled ticks or mutable behavior payloads must be explicitly versioned and durable when the source policy requires it; do not reconstruct dynamic state from visual/material IDs.

## P1-22 schema-v4 source reconciliation

The machine-readable catalogue is schema version **4** and contains **995 unique identities**: 933 pinned Minecraft 1.19.2 block identities with 21,448 canonical state IDs, 61 registered Big Globe 3.12.0 custom identities, and one separate incompatible-source identity. The 61 Big Globe entries remain blocked because registration evidence and partial observed model/worldgen states do not establish the complete registered property domain or default state.

The behavior classification/disposition counts reconcile as follows:

| Source classification | Count | Catalogue behavior disposition |
|---|---:|---|
| Minecraft static | 194 | static |
| Minecraft dynamic | 739 | blocked |
| Big Globe custom, state/class review incomplete | 61 | blocked |
| Incompatible source identity | 1 | unsupported |
| **Total** | **995** | 194 static, 800 blocked, 1 unsupported |

No entry has implemented or unclassified disposition. A blocked definition has both a nested BlockBehaviorHandler::Blocked dependency and an outer blocker list; schema validation requires the two dependency sets to match exactly. A Composite containing a blocked child is not registerable. The loader preserves all per-identity behavior descriptors in LoadedBlockCatalogue::behavior_registry, separately from the admitted BlockStateRegistry.

Six currently represented source families have reusable typed proposals retained inside blocked composites: gravity/falling blocks (23 identities), axis-oriented placement (44), leaf distance/decay (9), living-surface spread/reversion (2), crop age growth (6), and support-attached light emitters (8). These handler candidates do not claim exact live source behavior or gameplay completion: falling-block landing/impact/drop, source RNG and tick ordering, placement/facing, cross-chunk leaf propagation, soil/moisture/fertilization, neighbor support, authoritative owner commits and durable pending ticks remain integration dependencies. Other dynamic families remain explicitly blocked by their source lifecycle/class-family evidence rather than receiving invented mechanics.

Pinned source light/mining semantics are retained for all 933 vanilla entries and compared field-for-field with the per-block behavior matrix. Among these records, 43 have nonzero block-light emission and 410 have nonzero block_light_filter values. The latter count is the direct per-entry field count, not the matrix summary's broader “blocks filtering block light” category.

Catalogue mapping admission is deliberately unchanged: **0 available, 0 local-only, 991 unresolved, 3 incompatible, 1 unsupported**. No candidate was promoted. Candidate render/model/texture provenance, collision/selection geometry and the production owner/scheduler integration remain independent prerequisites.

The supplied private source archive is present and its current SHA-256 matches the pinned archive digest C1A720AF75B16C3140F20CF384BB71E767D0A1461A34AC5BE754BB6278B91119. However, data/block_texture_source_inventory.json remains complete: false. Its recorded allowlist and installed-texture observations are not a full source material/face/variant/animation inventory. Missing model or texture dependencies remain blockers. Archive contents remain private and read-only.

**Verification boundary:** schema/data reconciliation and source-family coverage were checked with read-only JSON parsing and deterministic static comparisons. Rust tests, Cargo/rustc, formatting, compilation, GPU/offscreen rendering and application/save operations were not run under the current authorization boundary.

## Fail-closed and evidence rules

- Missing source classes, unresolved method mappings, incomplete custom state domains, unknown collision/selection shape, missing textures, unresolved models, and unsupported render paths remain named blockers.
- A coarse vanilla bounding-box class is not an exact collision/selection shape.
- A source material/loot identifier is not a target drop implementation.
- A light emission value is not proof that the renderer has consumed propagated light.
- A pure behavior evaluator is not proof of live scheduler/owner integration; dynamic catalogue entries stay blocked until the relevant integration and persistence gates pass.
- No catalogue entry is promoted by this contract. The first gameplay admission remains the separately approved Granite + AIR slice only after its pinned model/material dependencies, exact collision/selection descriptors, candidate-specific offscreen GPU readback, behavior disposition, and editor interaction gates are independently verified.
