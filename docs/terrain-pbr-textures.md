# Terrain PBR texture assets

The block catalogue references optional texture files under the Bevy asset root:

| Block | Base color | Normal + height | Specular |
|---|---|---|---|
| Dirt | `assets/textures/block/dirt.png` | `assets/textures/block/dirt_n.png` | `assets/textures/block/dirt_s.png` |
| Stone | `assets/textures/block/stone.png` | `assets/textures/block/stone_n.png` | `assets/textures/block/stone_s.png` |

Each terrain top face is a 0.25 m grid cell. Top-face and vertical cut-wall UVs use the block's configured `texture_scale_m` as a world-space repeat period, with a shared world-aligned phase so texture scale and parallax displacement remain consistent across cells and chunk boundaries. Compatible same-material top faces share render vertices at grid intersections (including across cells with matching surface offsets), while material boundaries and height steps remain separate.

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

Albedo, normal/height, specular, and optional occlusion inputs are handled independently. A missing or unsupported normal map omits only normal mapping and parallax; a missing or unsupported specular map omits only metallic/roughness and emission; a valid authored albedo and any other valid companions are retained. Only a missing/unsupported albedo forces a procedural base-color fallback. Startup logs identify each source path and whether that map was loaded.

## Inspected MIEJOJO files

The local `miejojo1024 v1.16` archive contains 1024×1024 PNG maps with the names above. Its archive readme says the files are MIEJOJO's property and may not be distributed without permission. The unpacked source contains no `texture.properties` declaration or standalone license file. Consequently, this repository does not ship those source PNGs; obtain permission from the author before adding them to a public repository or release.

The public pack page also says not to re-upload the pack without permission: https://www.planetminecraft.com/texture-pack/miejojo-free-raytracing-pack-1024-512-256-128-pom/

## Channel interpretation

Iris documents two common Minecraft PBR conventions. The sampled MIEJOJO maps are consistent with **oldPBR / seusPBR**, rather than LabPBR:

- Normal PNG RGB stores tangent-space normal components; alpha stores height.
- Specular PNG red stores smoothness, green stores metalness, and blue stores emission.
- The compiled path stores normal R/G as a two-channel normal map (Bevy reconstructs Z), inverse height as its separate depth map, and a two-channel metallic/roughness map with **R = inverse smoothness/roughness and G = metalness**. Bevy 0.20.1 explicitly supports that two-channel layout. The uncompressed source fallback retains the authored normal RGB components. Emission is extracted from oldPBR specular blue into a linear grayscale texture.

This identification is an evidence-based inference from the image channels, not a pack-authored format declaration. `data/blocks.json` makes the selected decoder explicit as `old_pbr`. LabPBR has a distinct layout and must not be decoded with the oldPBR path.

The Y orientation of the supplied tangent-space normal maps is not declared by the archive. It is therefore a per-material setting (`normal_map_y_flip`) rather than a hidden global assumption. The supplied configuration currently sets it to `false`; inspect a rendered test surface and flip it if the normal lighting is inverted. A source-pixel reconstruction audit found that the R/G-derived Z direction differs from the authored blue component by about 0.91° mean / 1.38° RMS for Dirt and 0.07° mean for Stone, before BC5 block-compression error. This supports the two-channel normal encoding but does not replace a rendered shading comparison. A channel audit of the configured maps found non-flat height data in `dirt_n.png` (alpha 58–254) and `stone_n.png` (alpha 94–178). The pack also contains `dirt_n2.png`, but the current Dirt catalogue entry intentionally selects `dirt_n.png`; `dirt_n2.png` alpha is 255 for about 99.4% of pixels and would supply almost no height variation when interpreted as oldPBR.

oldPBR does not define a dedicated ambient-occlusion channel. The block texture schema supports an optional separate linear-space RGBA8 `occlusion` map for sources that actually provide one; the runtime uploads it as Bevy's `occlusion_texture` with a linear mip chain. The inspected MIEJOJO set has no separate AO file, so the Dirt and Stone definitions leave this option unset rather than guessing at an unused alpha channel.

## Parallax and texture filtering

Bevy 0.20.1's `StandardMaterial` depth map enables perspective-dependent Relief parallax mapping without adding geometry. `parallax_relief_steps` controls the binary-search refinements directly (Dirt 12, Stone 10); `parallax_layers` continues to configure `max_parallax_layer_count`, which is a separate layer-count control and does not increase Relief's search steps. Higher Relief step counts cost additional depth-map lookups. Configured depth scales are Dirt 0.08 and Stone 0.07, relative to the world-space size of one texture tile. Runtime material creation applies a uniform 1.15 multiplier, yielding effective scales of 0.092 and 0.0805 respectively; this keeps the per-texture tuning intact while making all materials slightly deeper. Frontal views intentionally show little displacement; test close to the surface at a grazing camera angle. Parallax changes apparent surface depth, not the mesh silhouette.

Top-face and side-wall UVs are normalized by each block's `texture_scale_m` in the mesh. The material UV transform remains identity, and a world-aligned phase preserves repeat continuity across chunk boundaries.

Texture samplers use linear filtering, repeat addressing, mip chains, and 16x anisotropy to improve oblique-angle detail retention. Albedo and normal sampling can select lower mip levels as the surface recedes. The compiled normal-map processor uses CTT's triangle mip filter and BC5 encoding; Bevy reconstructs tangent-space Z from R/G and normalizes the final world-space normal. The source-PNG fallback keeps all three authored normal RGB components and generates its normal mips with the runtime's tangent-normal filter. Bevy 0.20.1's parallax shader explicitly samples the depth map at mip level 0 inside its relief loop, so the height field stays at source resolution even at distance; this preserves fine relief but can alias/shimmer when the 1024px cell becomes subpixel. A derivative-aware custom parallax shader or a deliberately lower-resolution depth map would be a separate optimization, not something the current mip chain automatically solves.

The depth map is generated by inverting oldPBR normal alpha: the compiler assumes the conventional height-map polarity (white = high), while Bevy's parallax shader treats white as deeper/bottom. Iris documents the channel assignment but the pack does not declare height polarity, so this inversion remains a rendering assumption to verify on a test surface. Startup logs report authored albedo path, dimensions, GPU/source format, mip count, every configured normal/specular/occlusion path, and whether each map is active. Compiled KTX2 logs also report the loaded GPU format and mip count. Procedural fallback paths report their 128×128 generated PBR maps. Use these messages to distinguish an asset-root/load problem from a rendering issue. Visual confirmation under grazing angles is still required before treating texture rendering as fully validated.


## Offline compilation and GPU streaming

The local-only compiler reads the source paths in data/blocks.json relative to the supplied texture-pack assets root.

Example command:

    cargo run --bin compile_terrain_textures -- --source-root "C:\path\to\miejojo1024 v1.16\assets" --config data/blocks.json --asset-root assets

The source PNGs are never modified. OldPBR normal RGB is decoded into a two-channel normal input, normal alpha is inverted into a separate depth map, and specular red/green/blue become roughness/metallic/emissive inputs. Only the final GPU-compressed KTX2 files and a manifest are retained in each compiled material directory.

The compiler writes final `.ktx2` files directly into `assets/textures/compiled/<block-id>/`; it does not use Bevy's runtime AssetProcessor or create a first-launch conversion cache. It uses the pinned CTT 0.5.0 conversion library to encode BC7 sRGB albedo, BC5 two-channel normal, BC4 depth, BC5 roughness/metallic, and BC7 linear emission. The source PNGs are read-only; transient semantic PNGs exist only inside the atomic staging directory and are removed after each encode. Runtime Bevy loads the resulting KTX2 files directly through its KTX2 image loader in unprocessed asset mode.

The compiler creates the mip chains before block compression so each semantic uses an appropriate filter: sRGB albedo is averaged in linear light; tangent normals are decoded to XY, Z is reconstructed, vectors are averaged and renormalized before storing two channels; roughness/metallic and emissive values are averaged in linear space. Bevy reconstructs tangent-space normal Z from the BC5 R/G samples and normalizes the transformed result in its PBR shader. Depth intentionally contains only mip level 0 because Bevy 0.20.1's Relief shader samples height using an explicit LOD-0 lookup in its ray-march loop; additional depth mips would consume storage without being sampled. This preserves the full-resolution height source but means distant Relief Mapping can alias and remain expensive. BCn is block-compressed and **not mathematically lossless**. The compiler validates each KTX2 identifier, width/height, Vulkan format and mip count, and manifests are reused only when source hashes and all material texture settings still match. The actual Dirt/Stone compile produced nine 1024×1024 KTX2 maps (11 mips for albedo/normal/MR/emissive, one depth level); their aggregate file size is about 10.8 MB. Visual fidelity and Relief appearance still require rendered comparison on the target GPU.

The portable packaging script excludes assets/textures/block image inputs and the entire assets/textures/compiled directory. The repository config supports Git LFS for texture PNG and KTX2 files so licensed assets can be versioned without bloating ordinary Git history. This does not grant redistribution rights: the inspected MIEJOJO source maps and their compiled derivatives remain local until explicit redistribution permission is obtained. The current machine keeps those specific files in .git/info/exclude, which is not committed. A package built without authorized texture assets uses the procedural fallback material.

For a local frame-time benchmark, launch the executable with `--diagnostics`. It reports five-second windows containing average frame time, average FPS, p99 frame time, estimated 1% low FPS (1000 ms divided by p99 frame time), and worst frame time. The flag is off by default and has no production overhead when omitted.
