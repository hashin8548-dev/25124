# Terrain PBR texture assets

The block catalogue references optional texture files under the Bevy asset root:

| Block | Base color | Normal + height | Specular |
|---|---|---|---|
| Dirt | `assets/textures/block/dirt.png` | `assets/textures/block/dirt_n.png` | `assets/textures/block/dirt_s.png` |
| Stone | `assets/textures/block/stone.png` | `assets/textures/block/stone_n.png` | `assets/textures/block/stone_s.png` |

Each terrain top face is a 0.25 m grid cell and maps the complete texture independently (UV 0–1 on that face). Adjacent cells therefore restart the texture at their shared edge; they are not one continuous world-aligned top-surface texture. To preserve that UV seam, top-face render vertices are duplicated per cell. The physics collider remains vertex-shared. Vertical excavation/cut walls retain world-aligned UVs and repeat according to the block's `texture_scale_m`.

The runtime resolves these paths relative to the configured Bevy asset root. With the default project layout, install the six files under:

```text
assets/
  textures/
    block/
      dirt.png
      dirt_n.png
      dirt_s.png
      stone.png
      stone_n.png
      stone_s.png
```

The files must be present in the asset root used by the running executable. An OptiFine ZIP extracted elsewhere is not discovered automatically. The portable Windows package does not embed this pack. The original source PNGs remain excluded from this repository because the archive readme prohibits redistribution without permission.

The catalogue explicitly loads each block's albedo, normal, and specular maps. It does not parse OptiFine `ctm`, `cem`, random-texture rules, `texture.properties`, or shader-pack programs; those features are separate from the oldPBR map decoder. Keep the paths in `data/blocks.json` synchronized with the files you are authorized to use.

If the albedo loads but a PBR companion map is missing or unsupported, the renderer keeps the authored albedo and generates fallback normal/height maps. If the albedo itself is missing, it uses the generated procedural material. Startup remains non-fatal in either case.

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

oldPBR does not define a dedicated ambient-occlusion channel. The block texture schema supports an optional separate linear-space RGBA8 `occlusion` map for sources that actually provide one; the runtime uploads it as Bevy's `occlusion_texture` with a linear mip chain. The inspected MIEJOJO set has no separate AO file, so the Dirt and Stone definitions leave this option unset rather than guessing at an unused alpha channel.

## Parallax and texture filtering

Bevy 0.20.1's `StandardMaterial` depth map enables perspective-dependent Relief parallax mapping without adding geometry. `parallax_relief_steps` controls the binary-search refinements directly (Dirt 12, Stone 10); `parallax_layers` continues to configure `max_parallax_layer_count`, which is a separate layer-count control and does not increase Relief's search steps. Higher Relief step counts cost additional depth-map lookups. Current depth scales are Dirt 0.08 and Stone 0.07, relative to the world-space size of one texture tile and below Bevy's 0.1 default. Frontal views intentionally show little displacement; test close to the surface at a grazing camera angle. Parallax changes apparent surface depth, not the mesh silhouette.

Top-face UVs are normalized per cell and the material UV transform is identity, so every cell uses the full albedo, normal, and depth texture once. Side-wall UVs are normalized by `texture_scale_m` in the mesh, preserving world-aligned wall tiling without a material-level UV transform.

Texture samplers use linear filtering, repeat addressing, generated semantic mip chains, and 16x anisotropy to improve oblique-angle detail retention. Mipmaps still reduce high-frequency detail as the surface recedes, which is expected anti-aliasing behavior.

The depth map is generated from the oldPBR normal alpha channel using Bevy's convention (white = bottom, black = top). Startup logs now report authored albedo dimensions/mip count and the normal/specular map size; fallback paths explicitly report their 128×128 generated PBR maps. Use those messages to distinguish an asset-root/load problem from a rendering issue. Visual confirmation under grazing angles is still required before treating texture rendering as fully validated.
