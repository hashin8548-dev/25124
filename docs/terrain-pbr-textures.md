# Terrain PBR texture assets

The block catalogue references optional texture files under the Bevy asset root:

| Block IDs | Project-owned source texture sets |
|---|---|
| dirt, stone | Existing albedo, `_n`, `_s` maps |
| coarse_dirt, sand, gravel, clay, snow | Albedo, `_n`, `_s` maps where supplied |
| granite, diorite, andesite, bedrock | Albedo, `_n`, `_s` maps where supplied |
| grass_block | Face-specific `grass_block_top` and `grass_block_side` map variants |
| podzol | Face-specific `podzol_top` and `podzol_side` map variants |
| remaining requested materials | Explicit source paths and optional PBR companions in `data/blocks.json` |

Each terrain top face is a 1 m grid cell. Top-face and vertical cut-wall UVs use the block's configured `texture_scale_m` as a world-space repeat period, with a shared world-aligned phase so texture scale and parallax displacement remain consistent across cells and chunk boundaries. Compatible same-material top faces share render vertices at grid intersections (including across cells with matching surface offsets), while material boundaries and height steps remain separate.

The runtime resolves these paths relative to the configured Bevy asset root. The checked-in source maps live at:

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

The project-owned source maps live under `assets/textures/block` and are included in repository/package workflows according to the project owner's asset policy. The installer accepts an explicit source texture directory and copies only allowlisted filenames. The runtime prefers `assets/textures/compiled/<block-id>/` when a compiled albedo exists and otherwise loads the source PNGs.

The catalogue explicitly loads each block's albedo, normal, and specular maps. It does not parse OptiFine `ctm`, `cem`, random-texture rules, `texture.properties`, or shader-pack programs; those features are separate from the oldPBR map decoder. Keep the paths in `data/blocks.json` synchronized with the files you are authorized to use.

Albedo, normal/height, specular, and optional occlusion inputs are handled independently. A missing or unsupported normal map omits only normal mapping and parallax; a missing or unsupported specular map omits only metallic/roughness and emission; a valid authored albedo and any other valid companions are retained. Only a missing/unsupported albedo forces a procedural base-color fallback. Startup logs identify each source path and whether that map was loaded.

## Texture provenance and storage

The project owner has confirmed that the configured terrain source maps are their own assets. The source PNGs and derived GPU-compressed KTX2 maps may be tracked and packaged as project-owned assets. The compiler preserves source PNGs and emits deterministic, manifest-backed KTX2 outputs. Compiler manifests record project-relative source paths, not machine-specific absolute paths.
## Channel interpretation

Iris documents two common Minecraft PBR conventions. The supplied maps are consistent with **oldPBR / seusPBR**, rather than LabPBR:

- Normal PNG RGB stores tangent-space normal components; alpha stores height.
- Specular PNG red stores smoothness, green stores metalness, and blue stores emission.
- The compiled path stores normal R/G as a two-channel normal map (Bevy reconstructs Z), inverse height as its separate depth map, and a two-channel metallic/roughness map with **R = inverse smoothness/roughness and G = metalness**. Bevy 0.20.1 explicitly supports that two-channel layout. The uncompressed source fallback retains the authored normal RGB components. Emission is extracted from oldPBR specular blue into a linear grayscale texture.

The owner explicitly confirmed oldPBR/SEUS channel semantics for the pinned v1.16 Oak Log side/top, Oak Planks, Sponge and Wet Sponge maps: normal RGB = tangent-space XYZ, normal alpha = height, and specular R/G/B = smoothness/metalness/emission. This owner confirmation applies only to those named source families. It does not establish model/state availability or candidate admission. It does not authorize source pixel changes, aliases or vanilla substitutions. Preserve Oak Log Side's unusual normal samples and Wet Sponge's sparse paired G/B pixels unchanged. For other map families, keep format claims scoped to their own source evidence. LabPBR has a distinct layout and must not be decoded with the oldPBR path.

The Y orientation of the supplied tangent-space normal maps is not declared by the source assets. It is therefore a per-material setting (`normal_map_y_flip`) rather than a hidden global assumption. The supplied configuration currently sets it to `false`; inspect a rendered test surface and flip it if the normal lighting is inverted. A source-pixel reconstruction audit found that the R/G-derived Z direction differs from the authored blue component by about 0.91° mean / 1.38° RMS for Dirt and 0.07° mean for Stone, before BC5 block-compression error. This supports the two-channel normal encoding but does not replace a rendered shading comparison. A channel audit of the configured maps found non-flat height data in `dirt_n.png` (alpha 58–254) and `stone_n.png` (alpha 94–178).

oldPBR does not define a dedicated ambient-occlusion channel. The block texture schema supports an optional separate linear-space RGBA8 `occlusion` map for sources that actually provide one; the runtime uploads it as Bevy's `occlusion_texture` with a linear mip chain. The supplied map set has no separate AO file, so the Dirt and Stone definitions leave this option unset rather than guessing at an unused alpha channel.

## 16-bit PNG ingestion boundary

Bevy 0.20.1 decodes RGBA16 PNGs to linear Rgba16Unorm, even when the image loader receives is_srgb = true; it has no paired 16-bit sRGB view format. The image 0.25.10 PNG decoder preserves 16-bit channel samples and changes PNG big-endian words to native-endian CPU samples. Bevy's GPU-facing Rgba16Unorm pixel access consumes little-endian channel words. The runtime conversion helper therefore reads texture payload pairs with u16::from_le_bytes, matching the supported x64 GPU-facing contract.

At the existing 8-bit renderer boundary, quantize each RGBA component using round-to-nearest (sample + 128) / 257, retaining channel order and alpha. Normal/specular companion maps remain linear Rgba8Unorm semantic data. Albedo's encoded sample values are quantized without gamma conversion into a separate Rgba8UnormSrgb in-memory image before the existing linear-light mip generator runs. The owner PNG remains untouched. Generic Bevy Image::convert is not a valid path for Rgba16Unorm in v0.20.1.

The offline compiler uses the same shared conversion helper. Its rounding matches image 0.25.10's DynamicImage::to_rgba8 implementation, so this code reuse does not require a compiler-version bump or invalidate existing output manifests. Runtime correctness still requires loader-backed tests and an offscreen GPU readback; a CPU decode/mip test alone does not establish rendered material acceptance.
## Parallax and texture filtering

Bevy 0.20.1's `StandardMaterial` depth map enables perspective-dependent Relief parallax mapping without adding geometry. `parallax_relief_steps` controls the binary-search refinements directly (Dirt 12, Stone 10); `parallax_layers` continues to configure `max_parallax_layer_count`, which is a separate layer-count control and does not increase Relief's search steps. Higher Relief step counts cost additional depth-map lookups. Configured depth scales are Dirt 0.08 and Stone 0.07, relative to the world-space size of one texture tile. Runtime material creation applies a uniform 1.15 multiplier, yielding effective scales of 0.092 and 0.0805 respectively; this keeps the per-texture tuning intact while making all materials slightly deeper. Frontal views intentionally show little displacement; test close to the surface at a grazing camera angle. Parallax changes apparent surface depth, not the mesh silhouette.

Top-face and side-wall UVs are normalized by each block's `texture_scale_m` in the mesh. The material UV transform remains identity, and a world-aligned phase preserves repeat continuity across chunk boundaries.

Texture samplers use linear filtering, repeat addressing, mip chains, and 16x anisotropy to improve oblique-angle detail retention. Albedo and normal sampling can select lower mip levels as the surface recedes. The compiled normal-map processor uses CTT's triangle mip filter and BC5 encoding; Bevy reconstructs tangent-space Z from R/G and normalizes the final world-space normal. The source-PNG fallback keeps all three authored normal RGB components and generates its normal mips with the runtime's tangent-normal filter. Bevy 0.20.1's parallax shader explicitly samples the depth map at mip level 0 inside its relief loop, so the height field stays at source resolution even at distance; this preserves fine relief but can alias/shimmer when the 1024px cell becomes subpixel. A derivative-aware custom parallax shader or a deliberately lower-resolution depth map would be a separate optimization, not something the current mip chain automatically solves.

The depth map is generated by inverting oldPBR normal alpha: the compiler assumes the conventional height-map polarity (white = high), while Bevy's parallax shader treats white as deeper/bottom. Iris documents the channel assignment but the supplied source assets do not declare height polarity, so this inversion remains a rendering assumption to verify on a test surface. Startup logs report authored albedo path, dimensions, GPU/source format, mip count, every configured normal/specular/occlusion path, and whether each map is active. Compiled KTX2 logs also report the loaded GPU format and mip count. Procedural fallback paths report their 128×128 generated PBR maps. Use these messages to distinguish an asset-root/load problem from a rendering issue. Visual confirmation under grazing angles is still required before treating texture rendering as fully validated.


## Offline compilation and GPU streaming

The offline compiler reads the source paths in data/blocks.json relative to the supplied asset root. With the repository layout, use assets as the source root.

Example command:

    cargo run --bin compile_terrain_textures -- --source-root assets --config data/blocks.json --asset-root assets

The source PNGs are never modified. OldPBR normal RGB is decoded into a two-channel normal input, normal alpha is inverted into a separate depth map, and specular red/green/blue become roughness/metallic/emissive inputs. Only the final GPU-compressed KTX2 files and a manifest are retained in each compiled material directory.

The compiler writes final `.ktx2` files directly into `assets/textures/compiled/<block-id>/`; it does not use Bevy's runtime AssetProcessor or create a first-launch conversion cache. It uses the pinned CTT 0.5.0 conversion library to encode BC7 sRGB albedo, BC5 two-channel normal, BC4 depth, BC5 roughness/metallic, and BC7 linear emission. The source PNGs are read-only; transient semantic PNGs exist only inside the atomic staging directory and are removed after each encode. Runtime Bevy loads the resulting KTX2 files directly through its KTX2 image loader in unprocessed asset mode.

The compiler creates the mip chains before block compression so each semantic uses an appropriate filter: sRGB albedo is averaged in linear light; tangent normals are decoded to XY, Z is reconstructed, vectors are averaged and renormalized before storing two channels; roughness/metallic and emissive values are averaged in linear space. Bevy reconstructs tangent-space normal Z from the BC5 R/G samples and normalizes the transformed result in its PBR shader. Depth intentionally contains only mip level 0 because Bevy 0.20.1's Relief shader samples height using an explicit LOD-0 lookup in its ray-march loop; additional depth mips would consume storage without being sampled. This preserves the full-resolution height source but means distant Relief Mapping can alias and remain expensive. BCn is block-compressed and **not mathematically lossless**. The compiler validates each KTX2 identifier, width/height, Vulkan format and mip count, and manifests are reused only when source hashes and all material texture settings still match. The actual Dirt/Stone compile produced nine 1024×1024 KTX2 maps (11 mips for albedo/normal/MR/emissive, one depth level); their aggregate file size is about 10.8 MB. Visual fidelity and Relief appearance still require rendered comparison on the target GPU.

Project-owned source PNGs and compiled KTX2 maps are eligible for Git tracking and portable packaging. Procedural fallback remains available for any material whose configured source or compiled map is genuinely absent.

For a local frame-time benchmark, launch the executable with `--diagnostics`. It reports five-second windows containing average frame time, average FPS, p99 frame time, estimated 1% low FPS (1000 ms divided by p99 frame time), and worst frame time. The flag is off by default and has no production overhead when omitted.

## Expanded material and face-variant source integration

The requested natural-terrain catalogue now includes Grass Block, Coarse Dirt, Podzol, Mycelium, Sand, Red Sand, Gravel, Clay, Mud, Cobblestone, Deepslate, Cobbled Deepslate, Granite, Diorite, Andesite, Tuff, Calcite, Obsidian and Bedrock. Existing catalogue entries are reused; Mud remains generated-only and Dirt is unchanged.

Grass Block uses generic top and side face variants: `grass_block_top` supplies the upper face, and `grass_block_side` supplies vertical faces. Podzol similarly uses `podzol_top` and `podzol_side`. These are project-owned source paths declared in `data/blocks.json`; the renderer applies each face's albedo and optional normal/specular maps through the same PBR decoder as base textures.

### Project-owned source map installation

The installer accepts an explicit directory containing the project owner's source PNG files:

    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/install-source-block-textures.ps1 -SourceTextureRoot "C:\path\to\owned\textures\block" -DryRun

Remove `-DryRun` to copy only explicitly named source files into `assets/textures/block`. The importer performs exact filename matching, rejects path escapes and duplicate destinations, and reports present/missing diffuse, normal and specular maps. Missing files are reported against the explicitly supplied directory only; no claim is made about other source locations.

### Verified project-owned source directory inventory (2026-12-01)

The source directory referenced by the repository's existing compiled texture manifests is:

    [local project-owner-supplied source directory]

This is a directory of project-owner supplied source files. The source audit and installer use this directory directly; the unrelated ZIP is not the source of the imported files and its README does not govern these project-owned assets.

The importer checked 66 explicit diffuse/normal/specular entries: 45 exact source files were present, 44 were installable, 21 were absent, and one present Grass Block overlay diffuse was not installable because the renderer has no alpha-overlay material layer. Twenty files were copied into the repository's asset directory during the initial import; 24 pre-existing destination files were retained. SHA-256 comparison matched all 44 present, installable destination maps against the manifest-referenced source directory.

Complete diffuse/normal/specular triplets are present for Coarse Dirt, Sand, Red Sand, Gravel, Clay, Cobblestone, Granite, Diorite, Andesite, Obsidian and Bedrock. Grass Block has complete top and side triplets. Podzol has a complete top triplet and side diffuse/normal maps; `podzol_side_s.png` is absent. `grass_block_side_overlay.png` is present, while its normal/specular companions are absent; the renderer does not currently composite the overlay.

No separate source maps are present in this directory for Calcite, Cobbled Deepslate, Deepslate, Mud, Mycelium or Tuff. Mud deliberately retains the existing Dirt-map fallback. Calcite, Cobbled Deepslate, Deepslate, Mycelium and Tuff use the configured procedural/runtime fallback until their project-owned source maps are supplied. These statements describe this exact source directory, not all possible owner source locations.

The local installer was run against this directory and wrote `assets/textures/block/source-texture-inventory.txt`. It leaves existing maps untouched unless `-Force` is passed, and its dry-run does not write files.

### Offline compiler validation

Running `cargo run --offline --profile ci --jobs 1 --bin compile_terrain_textures -- --source-root assets --config data/blocks.json --asset-root assets` completed successfully. It compiled 13 material sets, reused two unchanged sets (Dirt and Stone), and verified 63 KTX2 outputs. Grass Block and Podzol were skipped by the single-base-texture compiler because their face variants are loaded by the runtime. Five blocks without source albedo (Calcite, Cobbled Deepslate, Deepslate, Mycelium and Tuff) were correctly left on fallback materials. The compiler did not modify source PNGs.