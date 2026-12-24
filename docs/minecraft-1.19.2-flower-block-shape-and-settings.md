# Minecraft 1.19.2 Dandelion and Poppy shape/settings reconciliation

## Scope

This note records primary-source nonvisual semantics for `minecraft:dandelion` and `minecraft:poppy`. It does not admit either candidate, replace the procedural alpha fallback, or establish source-art/render acceptance.

## Pinned artifacts

The target version is the official Mojang 1.19.2 client JAR:
- URL: https://piston-data.mojang.com/v1/objects/055b30d860ead928cba3849ba920c88b6950b654/client.jar
- Size: 21,644,740 bytes
- SHA-1: `055b30d860ead928cba3849ba920c88b6950b654`
- SHA-256: `e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db`

The official client mappings came from Mojang's 1.19.2 version metadata:
- URL: https://piston-data.mojang.com/v1/objects/8e8c9be5dc27802caba47053d4fdea328f7f89bd/client.txt
- Size: 7,236,064 bytes
- SHA-1: `8e8c9be5dc27802caba47053d4fdea328f7f89bd`
- SHA-256: `c5db94c44c1ce6c5d3bfce64152831090310c202f4abe4375adbb3454afcec76`

The client JAR's complete SHA-1/SHA-256 match the already-pinned target artifact. Relevant individual client class-entry SHA-256 values:
| Class | Mapped class | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| `cmk.class` | `net.minecraft.world.level.block.FlowerBlock` | 1,208 | `8f91a6b314cccd9b2cd9079fc8aea77088c17569ce76e066a3c8f7e683a497d5` |
| `cju.class` | `net.minecraft.world.level.block.Blocks` | 96,311 | `ff820d2cf48a25ff1e6cbc2b3c2ae4a655ef963c84069e7dcdf0e596ba5c597c` |
| `dpz.class` | `net.minecraft.world.level.material.Material` | 3,959 | `1f8c249922b00342ef9778099de3857dde813b008344c882fd43c5bf4631d686` |
| `dpz$a.class` | `Material.Builder` | 1,288 | `f720d512d19f843d112275481b453c09cc1c2f3bb3f1efadd4e56207d721f04c` |
| `cvn$c.class` | `BlockBehaviour.Properties` | 7,518 | `d93fc32359fa4637e7dbe72add6bf8ca57da6eb8f37afb5f6544f08ed7199d2a` |
| `cvn$b.class` | `BlockBehaviour.OffsetType` | 989 | `176bfb44d4c28981adf443afa5333ec7f1bf053d9b02d3788a9007324a35817a` |
| `cqw.class` | `Block.SoundType` | 11,522 | `e8ca94cecbf3414ffe6619a9b2b0f0b1128f994e3439e971ad76ffafb11b4c1d` |

## Flower outline and selection

Official mappings identify `FlowerBlock -> cmk`, `FlowerBlock.SHAPE -> b`, and `FlowerBlock.getShape(BlockState, BlockGetter, BlockPos, CollisionContext) -> a`. The exact `cmk.class` initializer invokes `Block.createCuboidShape(5.0, 0.0, 5.0, 11.0, 10.0, 11.0)`; `getShape` returns that `SHAPE` constant.

The source outline/targeting prism is:
- X: 5/16 through 11/16
- Y: 0 through 10/16
- Z: 5/16 through 11/16

Both existing candidate descriptors already encode the matching selection box:
`min=[0.3125,0,0.3125]`, `max=[0.6875,0.625,0.6875]`.
Those coordinates are correct. The old supplement reason called the lower horizontal edge 6/16; that prose was wrong. This outline is a selection/targeting shape, not a collision shape.

## Dandelion and Poppy registration settings

Official mappings identify `Blocks -> cju`, with `DANDELION -> bE` and `POPPY -> bF`. Bytecode for both registrations constructs `FlowerBlock` with the same relevant settings chain:
1. `BlockBehaviour.Properties.of(Material.PLANT)`
2. `noCollission()`
3. `instabreak()`
4. `sound(SoundType.GRASS)`
5. `offsetType(BlockBehaviour.OffsetType.XZ)`

This proves that both registered blocks have an empty collision shape, use the shared FlowerBlock outline, are instant-break blocks, use grass sounds and request XZ offset. The existing project XZ parity regression, `minecraft_xz_position_offset_matches_pinned_1_19_2_vectors_and_ignores_y`, remains the validation for the adapter's numeric 0.25 horizontal offset; the enum name alone is not used to infer that magnitude.

## Material.PLANT replacement semantics

Official mappings identify `Material.PLANT -> dpz.e`, `Material.REPLACEABLE_PLANT -> dpz.g`, and `Material.Builder.replaceable() -> e`. The `Material.PLANT` initializer uses `noCollider()`, `notSolidBlocking()`, `nonSolid()` and `destroyOnPush()`, then builds the material. It does not invoke `replaceable()`.

The builder constructor leaves its replaceable boolean false; the separate `replaceable()` method sets it true. Thus `Material.PLANT` is non-replaceable. This confirms the existing candidate `interactions.replaceable=false`; it does not assert that every separate item-use path has identical replacement behavior.

## Candidate reconciliation and schema boundary

The source values agree with the existing candidate descriptors:
- outline/selection box: 5/16..11/16 XZ and 0..10/16 Y;
- collision: none;
- replaceable: false;
- breakable: true and hardness: 0 via `instabreak()`;
- offset type: XZ;
- sound group: GRASS.

The candidate supplement loader explicitly requires exact equality with the base catalogue for `canonical_evidence`, `target_semantics`, `canonical_state`, `source_behavior`, and source-pack fields. This change therefore corrects the supplement rationale and tests the typed descriptor, but does not overwrite canonical base evidence or the existing coarse-Prismarine status token `not_resolved_from_coarse_boundingBox_value`. That token still describes the limited coarse bounding-box source; the independent source note records the separate FlowerBlock method/settings proof.

Both candidates remain `Unresolved`, remain absent from the production `BlockStateRegistry`, and retain the procedural alpha fallback and current PlantSupport handler. Candidate-specific GPU/material acceptance, complete lifecycle behavior, original source-art integration, and soil/biome/moisture placement remain separate gates. Poppy's 16 zero-area unresolved `#missing` source-face references are untouched. No private artwork or derivative is added to the public repository.

## Reproduction path

The full official client JAR and client mappings were downloaded into an isolated ACER audit directory, verified against the artifact metadata and hashed. Class entries were read and hashed in memory; named class, field and method references were resolved through Mojang's official client mappings. A secondary Yarn/intermediary mapping was used only as a cross-reference. No JAR, mapping file, model, texture, archive or screenshot is included in this repository.
