# Terrain PBR texture assets

The block catalogue references optional texture files under the Bevy asset root:

| Block | Base color | Normal + height | Specular |
|---|---|---|---|
| Dirt | `assets/textures/block/dirt.png` | `assets/textures/block/dirt_n.png` | `assets/textures/block/dirt_s.png` |
| Stone | `assets/textures/block/stone.png` | `assets/textures/block/stone_n.png` | `assets/textures/block/stone_s.png` |

The runtime expects all three maps for a material to be present and loadable. Missing or failed maps use a neutral fallback material; they do not block world startup. Keep the paths in `data/blocks.json` in sync when using another pack or directory layout.

## Inspected MIEJOJO files

The local `miejojo1024 v1.16` archive contains 1024×1024 PNG maps with the names above. Its archive readme says the files are MIEJOJO's property and may not be distributed without permission. The unpacked source contains no `texture.properties` declaration or standalone license file. Consequently, this repository does not ship those source PNGs; obtain permission from the author before adding them to a public repository or release.

The public pack page also says not to re-upload the pack without permission: https://www.planetminecraft.com/texture-pack/miejojo-free-raytracing-pack-1024-512-256-128-pom/

## Channel interpretation

Iris documents two common Minecraft PBR conventions. The sampled MIEJOJO maps are consistent with **oldPBR / seusPBR**, rather than LabPBR:

- Normal PNG RGB stores tangent-space normal components; alpha stores height.
- Specular PNG red stores smoothness, green stores metalness, and blue stores emission.
- Bevy receives normal RGB unchanged, inverse height for its depth map, inverse smoothness as perceptual roughness, metalness in the blue channel of its metallic/roughness texture, and grayscale emission.

This identification is an evidence-based inference from the image channels, not a pack-authored format declaration. `data/blocks.json` makes the selected decoder explicit as `old_pbr`. LabPBR has a distinct layout and must not be decoded with the oldPBR path.

The Y orientation of the supplied tangent-space normal maps is not declared by the archive. It is therefore a per-material setting (`normal_map_y_flip`) rather than a hidden global assumption. The supplied configuration currently sets it to `false`; inspect a rendered test surface and flip it if the normal lighting is inverted.

oldPBR does not define a dedicated ambient-occlusion channel. The block texture schema therefore supports an optional separate linear-space RGBA8 `occlusion` map for sources that actually provide one; the runtime uploads it as Bevy's `occlusion_texture` with a linear mip chain. The inspected MIEJOJO set has no separate AO file, so its current Dirt and Stone definitions leave this option unset rather than guessing at an unused alpha channel. It is therefore a per-material setting (`normal_map_y_flip`) rather than a hidden global assumption. The supplied configuration currently sets it to `false`; inspect a rendered test surface and flip it if the normal lighting is inverted.

## Parallax limitations

Bevy 0.20.1's `StandardMaterial` depth map enables perspective-dependent parallax mapping without adding geometry. The configured relief method uses the tangent-space view direction and displaced UVs in Bevy's material shader. Keep depth scales conservative: extreme height discontinuities and intersecting surfaces can still show parallax artifacts, and the actual mesh silhouette is not displaced.

The depth map is generated from the oldPBR normal alpha channel using Bevy's convention (white = bottom, black = top). Visual confirmation under grazing angles is still required before treating texture rendering as fully validated.
