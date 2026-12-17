# Voxel block-state substrate contract

Status: **storage foundation, opt-in terrain-streamer fixture, and source-side ray-selection/break/place primitives; player input, visible selection, runtime render/collider refresh, normal generation, and voxel persistence remain unintegrated. The shared block catalogue remains on its existing authoritative path.**

## Ownership and boundaries

The src/voxel module owns source-aligned semantic block-state identities, generic capability descriptors, sparse chunk storage, deterministic sections, and a read-only column projection.

The shared block catalogue (data/blocks.json, src/blocks/mod.rs) and general source-texture installer are owned by the active material workstream. This change deliberately does not write those files, copy textures, or edit the shared renderer/material implementation.

The existing terrain generator still produces the transitional heightfield. TerrainChunkData now carries an optional VoxelChunkRegion and the active streamer consumes that payload when supplied, while preserving the legacy heightfield mesh/collider. Normal Big Globe generation still emits None; only the debug fixture currently populates the optional field. Persistence, complete Big Globe generation and the liquid solver remain separate workstreams.

## Semantic identity

- NamespacedId stores a validated, lowercase namespaced ID. Namespace and path are distinct fields; traversal segments and malformed separators are rejected.
- BlockStateKey consists of a namespaced block ID and an ordered map of canonical properties. It preserves axis, facing, half, water level, snowy, age, leaf persistence/distance and any other declared property without encoding render/material IDs.
- BlockStateRegistry is a deterministic BTreeMap keyed by semantic IDs. Air is registered by default. State normalization rejects unknown blocks, undeclared properties and unsupported property values; only explicitly declared defaults may be filled.
- Section palette indices are compression-local and never semantic IDs.

## Generic capability descriptors

BlockCapabilities separates geometry/model variants, per-face map references and UV transforms, render class, full-face occlusion, collision shape, selection shape, physical fields, interaction policy (breakable, manually placeable, replaceable), and fluid semantics.

Geometry descriptors currently cover full cubes, partial axis-aligned unit boxes, crossed planes, custom model references, fluid surfaces and invisible states. Face mapping supports all six oriented faces and explicit per-face UV quarter-turn/mirror operations. The transitional Bevy voxel mesher currently accepts Opaque full-cube and partial-box geometry and resolves its face maps to existing project StandardMaterial handles. Cutout, crossed-plane, custom-model, animated, translucent, emissive and fluid rendering still require dedicated pipelines. Face visibility uses registered opacity/full-face metadata; collision and selection shapes are generated independently from render geometry.

Missing map roles are represented as None; the contract never invents or aliases another block's file. File existence, dimensions and encoding still need to be verified against the recovered source archive during catalogue assembly.

## Addressing and storage

- World block coordinates use 1 m cells.
- Source chunks are 16 × 16 in X/Z. Chunk ownership and local X/Z are resolved with div_euclid and rem_euclid, including negative coordinates.
- Sections are 16 × 16 × 16 = 4096 states. Section Y is signed and floor-divided.
- DimensionBounds supplies [min Y, max Y exclusive) for the dimension. No generic Overworld bounds are hard-coded.
- VoxelChunk contains a sparse ordered section map; an absent section means air. Empty sections are removed after edits.
- VoxelSection reserves palette index 0 for air, sorts all non-air semantic states, and packs palette indices contiguously across u64 word boundaries. Width and stream length are derived from the local palette and validated on deserialization. Existing palette replacements can update indices in-place; palette changes that invalidate canonical ordering/width trigger a repack.
- Voxel chunk JSON carries its own schema_version: 2 (now including a chunk content revision). This is not the project world-save version.

## Source-side ray targeting and owner mutation primitives (2026-12-09)

The voxel module now exposes a bounded 3D DDA query over one pinned `VoxelWorldEpoch`:

- `BlockRay::new` rejects non-finite/zero vectors and invalid maximum distance, then normalizes the direction with scale-before-square arithmetic so extreme finite components do not overflow or underflow.
- `raycast_blocks` steps the authoritative source-chunk grid and intersects the registered selection shape independently of collision/render geometry. Simultaneous axis crossings advance together rather than visiting zero-volume side cells. Traversal has an explicit maximum-cell budget.
- A hit contains the semantic state, hit face/point/distance, breakability, and the version tuple `world_id`, world revision, owner epoch sequence, source-chunk coordinate and chunk revision. Edge/corner/inside-shape hits may have no unambiguous face, in which case placement-position derivation returns None.
- The result distinguishes `Miss` from `Unavailable` (outside the published 64-chunk region or in an unloaded source chunk). Unknown/unloaded chunks are never treated as air through which the player can interact.
- `VoxelWorldOwner::break_target` and `place_target` validate the exact ray-hit version and state while holding the owner's write lock, validate current registered break/place/replaceability capabilities, mutate one canonical chunk, and publish a new owner epoch plus revised chunk lifecycle notice. A stale hit cannot silently apply to newer world contents.
- `place_target` only replaces air or a block explicitly marked `interactions.replaceable`. Its caller-supplied placement guard executes before publication under the owner write lock and must be short, pure and non-reentrant; the eventual player controller must use it to reject overlap with the player's current collision volume.
- `BlockInteractions.replaceable` is backward-compatible at the data boundary: omitted fields deserialize as false; air is explicitly replaceable. The catalogue loader/data owner has not been changed.

Verification on the ACER workstation: `cargo test --offline --bin physics_sandbox voxel::interaction::tests -- --nocapture` passes 14/14 focused tests. Coverage includes six axis directions, negative integer boundaries, partial selection shapes, unavailable chunks, extreme direction normalization, stale-hit rejection, break publication, place publication, replaceable/non-replaceable destinations and placement-guard rejection. The broader `cargo test --offline --bin physics_sandbox voxel:: -- --nocapture` filter passes 75/76 tests, including all 14 interaction tests. Its sole failure is outside this module: `voxel::catalogue::tests::five_cube_texture_inputs_match_project_and_compiler_manifests` asserts `compiler_version == 9` while all five existing user-modified compiled texture manifests now declare version 10 (actual 10, expected 9). Their diffs show version-10 depth-source/parameter WIP. Neither those manifests nor the shared texture compiler test was changed. The build reports two unrelated existing terrain dead-code warnings. Scoped rustfmt check passes; `git diff --check` exits 0 with only existing LF/CRLF conversion warnings.

This increment is a source/runtime API primitive, not an integrated player feature. No camera/input system calls the ray query yet; no visual highlight, hotbar/inventory UI, selected-item flow, block drops, player-collider calculation, neighbor mesh/collider rebuild, normal world generator payload, save-format migration, chunk unload/reload persistence, or foreground gameplay test has been delivered. The current owner API publishes the changed chunk; neighboring mesher/collider invalidation still needs to be wired into the runtime consumer. Do not claim Phase A acceptance.

## Legacy projection and persistence

VoxelChunk::project_column reads voxel truth and derives a top surface Y, surface state, and contiguous top material runs. It cannot mutate the source chunk and is not a second heightfield generator.

The project's existing world-save format remains version 7. No legacy excavation or mass-bearing parcel data has been reinterpreted as arbitrary XYZ block states, and no persistent data migration has been applied. A later migration must preserve old mass/material quantities explicitly and be versioned separately.

## Integration gates still open

1. Source archive recovered and catalogued read-only: the user-supplied original Miejojo v1.16 `assets.zip` is pinned by SHA-256 `c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119`. The source audit accounts for all 1,130 entries (1,096 files), 721 decoded images with zero failures, 251 texture families (237 referenced/mapped, 13 unreferenced and one ambiguous), four verified CTM configurations, 32 tile sets/96 tiles, 27 blockstates (24 compatible, two incompatible, one unresolved), and all 207 block/35 item models. Twenty-eight archive entries remain unresolved and two incompatible; 14 texture families / 24 images remain review-only. The archive is the user's original unreleased work and remains read-only/private. Its model/texture blockers are itemized in `target/voxel-catalogue-reference/unresolved-source-entry-dependency-review.json`; the texture-family review is `target/voxel-catalogue-reference/unreferenced-texture-family-review.json`.
2. Agree and assign the shared catalogue/registry integration owner before adding verified source and vanilla definitions. Current data/blocks.json has 22 legacy material definitions; it is not a complete block-state registry.
3. The engine-side renderer still accepts only the tested Opaque full-cube/partial-box path. UV orientation, animated/translucent/cutout handling, crossed planes, custom models, fluid surfaces, and full per-capability collision/selection coverage remain open. The new source-side DDA/owner break-place API is not wired to Bevy camera/input, rendering, neighbor invalidation or collider rebuild; do not treat it as live gameplay or claim unsupported render classes as active.
4. The optional TerrainChunkData/streamer path is present: one 128 × 128 m tile accepts exactly 8 × 8 source chunks and uses non-owning boundary halo chunks for neighbouring tile face visibility. Normal world generation still returns None; production voxel generation/conversion remains gated on the source catalogue and explicit user sequencing.
5. Automated Bevy mesh and Avian collision tests prove registered cube geometry, internal source-chunk face culling, outer 128 m seam culling, and no halo collision ownership. The live debug fixture still must be observed visually; this is not a full terrain switch. The heightfield remains authoritative and active underneath.
6. A v8 additive migration design preserving v7 parcel mass, excavation and inventory ledgers is documented in docs/voxel-save-migration-v7.md. Save version 7 is unchanged and no persistence code is implemented.
7. The versioned read-only liquid collision interface v1 is published in src/voxel/interface.rs and docs/voxel-liquid-interface-v1.md. Agent 2 still owns the adapter into the original liquid collision ABI.

## Explicit deferrals

No complete Big Globe biome, selector, noise, terrain, cave, ore, structure, decorator, feature scheduler, vegetation placement or lake generation port was added. No liquid solver or original-ABI adapter was added. No voxel save persistence was added. Normal generation still emits no voxel payload. The old continuous heightfield and its renderer/collider remain active as the authoritative transitional terrain.


## 2026-12-02 runtime-integration increment

### Confirmed code path

- TerrainChunkData now carries an optional voxel_region. Existing Big Globe/heightfield generation and its test fixture still set it to None; no generation algorithm was changed.
- The existing terrain streamer consumes an explicitly supplied voxel region, runs the voxel mesher, and inserts Bevy Mesh3d children with the already-loaded StandardMaterial handle from BlockMaterials. The original heightfield trimesh stays on the Avian RigidBody::Static root; each registered voxel cuboid is a collider child entity automatically associated with that same rigid body by Avian's ColliderHierarchyPlugin. This avoids unsupported nested Parry composite shapes.
- Voxel mesh children are not put in the legacy surface-refresh list. When a column edit rebuilds the old terrain trimesh, registered voxel collision shapes are rebuilt and retained; voxel render children remain attached to the same root.
- A debug-only manual granite fixture is gated by PHYSICS_SANDBOX_VOXEL_FIXTURE=1. It authors 16 minecraft:granite blocks seven metres in front of the active camera, with 4×2 columns and two vertical layers; the X columns cross an absolute 16 m source-chunk boundary. It uses the configured granite face maps and verifies their source image paths before registry construction. It does not add source-catalogue claims.
- VoxelChunkRegion owns exactly 64 source chunks per 128×128 m terrain tile. Optional one-source-chunk boundary halo copies support face visibility at adjacent 128 m region edges; halo chunks are not emitted and never own collision. Internal and cross-region seam tests exercise this.
- The v1 liquid read interface is in src/voxel/interface.rs and docs/voxel-liquid-interface-v1.md. The v8 save-migration proposal is in docs/voxel-save-migration-v7.md.

### Verification boundary

- Automated integration tests build actual Bevy Mesh assets and inspect geometry/face counts; execute Avian PhysicsPlugins, verify two voxel collider children become ColliderOf descendants of one static body, and prove a dynamic body is stopped by those colliders; and test internal 16 m and outer 128 m source-chunk seams/ownership.
- This is not a full voxel terrain switch: the fixture is opt-in, current terrain generation emits no voxel_region, and the legacy heightfield remains underneath and authoritative.
- Live runtime evidence uses an isolated copy of the current data configuration containing only existing coarse_dirt, granite and bedrock definitions, with existing compiled KTX2 material sets; the normal project config remains untouched. The app initialized RTX 2050/Vulkan and the terrain streamer logged 16 minecraft:granite states, 44 meshed faces, 16 registered Avian collider shapes, resolved Bevy materials, and 64 source-chunk Loaded notices for tile [0,0] (world revision 1). The app remained responsive and continued streaming adjacent terrain. A Win32 PrintWindow capture was dark/low-contrast and did not make the granite patch individually distinguishable, so visual face inspection is not yet accepted even though mesh/material entity construction and runtime submission are confirmed by code/log evidence.
- Save format 7 and all existing excavation, parcel mass and inventory logic remain unchanged. No voxel persistence or migration code has been implemented.
- The actual miejojo1024 v1.16.zip is still absent at the recorded Downloads path. data/block_texture_source_inventory.json still has complete=false and status=blocked_source_archive_missing. The previous 66-row installer allowlist remains only 19 families (44 present, 21 missing, one found-but-unsupported overlay); it is not an archive inventory. Archive README/licence, every family, variant, map, alias, animation and orphan asset therefore remain unverified.
- A first run with the full project block catalogue reached an existing Bevy image-worker panic in src/blocks/mod.rs: image_with_rgba8_mip_chain concatenates mip levels and passes the full chain to Image::new, whose size check expects base-level bytes only. This shared material-owner code was left unchanged. The isolated runtime run excludes missing/incomplete material entries and exercises already-compiled stone-family KTX2 materials instead.

