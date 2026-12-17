# Voxel source-pack audit — Minecraft 1.19.2

## Provenance

The user confirms that the supplied textures are their original, unreleased works and authorizes their internal integration in 25124. The recorded local archive path and filename are locators only; they do not attribute the artwork to any similarly named public listing or creator. The archive contains no README, LICENSE, LICENCE, NOTICE, or pack.mcmeta entry; that is an archive-content observation only and is not a third-party permission gate for these user-owned works.

- Size: 718,340,234 bytes
- SHA-256: C1A720AF75B16C3140F20CF384BB71E767D0A1461A34AC5BE754BB6278B91119
- The original archive remains read-only and private. Do not publish or distribute the originals or derivatives outside the authorized 25124 project context without explicit user authorization.

The canonical target is Minecraft 1.19.2. Mojang's pinned client JAR is the authoritative blockstate/model/vanilla-texture reference. The pinned PrismarineJS minecraft-data 1.19.2 block definitions are supplementary property/bounds data, not a replacement for the Mojang assets. Exact paths, hashes, URL and expected Mojang SHA-1 are recorded in the generated audit JSON.

For the Stone albedo mismatch, the expanded archive entry and project PNG were decoded to RGBA and compared pixel by pixel. Both are 1024×1024 and all 1,048,576 pixels match. The encoded PNG files are not byte-identical; the equivalence claim is decoded-image identity only. The supplied archive remains read-only.

The pinned 1.19.2 client also confirms Grass Block's boolean snowy property defaults to false in SnowyDirtBlock's default state; the snowy=true blockstate selects the snow-covered model. This verifies the default property, not the availability of a complete project Grass Block material/model mapping.

## Reproduction

Run from the repository root:

```powershell
node --check scripts\audit_voxel_source_catalogue.mjs
node --test scripts\tests\audit_voxel_source_catalogue.test.mjs
node scripts\audit_voxel_source_catalogue.mjs --archive "C:\Users\sfesg\Downloads\NexusMods\miejojo1024 v1.16\assets.zip" --project-root . --vanilla-client target\voxel-catalogue-reference\minecraft-1.19.2-client.jar --prismarine-blocks target\voxel-catalogue-reference\minecraft-data-1.19.2-blocks.json --output target\voxel-catalogue-reference\miejojo-source-pack-audit.json
```

The output is intentionally under Git-ignored `target/`. The audit reads every source ZIP member, verifies each expanded entry against its ZIP CRC, hashes file content, inspects PNG headers, parses blockstates and animation sidecars, resolves source/vanilla model-parent chains and texture variables, and validates source blockstate property constraints against the pinned target definitions. It assigns one primary disposition to every ZIP member, including directory markers.

## Current verified result

| Measure | Result |
|---|---:|
| ZIP files | 1,096 |
| ZIP directory records | 34 |
| ZIP members total | 1,130 |
| Mapped canonical block/model dependencies | 140 |
| Reused byte-identical project assets | 52 |
| Non-block/orphan entries, including 34 ZIP directory markers | 905 |
| Unresolved or missing dependencies | 31 |
| Incompatible target-version mappings | 2 |
| Supplied blockstate IDs | 27 |
| Blockstates compatible at ID/property level | 20 |
| Blockstates incompatible | 2 |
| Blockstates unresolved after model/texture resolution | 5 |
| Source model JSON files across `assets/models/**` | 242 |
| Source block-model JSON files under `assets/models/block/` | 207 |
| Source models reachable from supplied blockstates | 79 |
| Model dependency graph nodes, including vanilla parents | 96 |
| Referenced source texture paths | 69 |
| Animation sidecars | 5 |

The 27 source blockstate IDs are all present in the generated reconciliation section. Every ZIP member has exactly one primary disposition; the script and report validator enforce that the disposition counts sum to 1,130 and that member paths are unique. The 905 `non_block_asset` entries include the 34 ZIP directory markers (`source_role=directory_marker`); the file-payload-only non-block/orphan count is therefore 871. The 1,096 file payloads reconcile as 140 mapped + 52 reused + 871 non-block/orphan + 31 unresolved/missing + 2 incompatible.

## Known unresolved / incompatible cases

- The glass-pane, jungle-leaves, spruce-leaves, smooth-quartz-stairs, and wheat blockstate families have unresolved texture-variable references.
- `assets/models/block/piston_extended.json` is invalid JSON (missing a comma at line 12, column 3) and contains a self-parent reference. The source file is left unchanged and classified unresolved.
- `grass_path` has no corresponding Minecraft 1.19.2 block definition/blockstate; the target uses `dirt_path`. No silent alias is applied.
- `white_carpet` uses a `facing` state constraint that is not present in the target canonical definition. No silent property is invented.

## Explicit limits

Canonical target property domains and numeric default-state IDs are included, but property default values remain unresolved in the audit output until the state-ID/property-order mapping is independently validated. Model inheritance, variables, applications, face UV fields, element rotations and animation JSON are inventoried; this does **not** mean the complete game renderer implements them.

The current renderer subset implements the pinned Minecraft 1.19.2 weighted blockstate choices for full cubes, position-seeded selection, X/Y quarter-turn composition, the cube_mirrored_all U reversal, and UV locking. The implementation was checked against the pinned client bytecode and deterministic Bevy mesh-buffer fixtures. It is not yet an offscreen/GPU rendered-pixel validation; Bedrock, Dirt, Red Sand and Sand therefore remain catalogue-unresolved. The generic model pipeline does not yet claim arbitrary parent inheritance, element transforms, multipart models, animation, or non-opaque rendering parity.

This audit does not populate the complete production BlockStateRegistry, materialize normal generated terrain into voxel regions, wire the owner epoch into the live TerrainPlugin/solver consumer, implement additional non-opaque render paths, migrate saves, or establish visual acceptance. Internal use of the user-owned source is authorized in 25124; public disclosure or distribution outside that project context requires explicit authorization. Keep the inventory status complete: false until the independent technical inventory and production gates are passed.
