use std::{
    env, fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process,
};

use anyhow::{Context, Result, bail, ensure};
use ctt::{
    AlphaMode, ColorSpace, Container, ConvertSettings, Format, Image as CttImage, PipelineOutput,
    Quality, Surface, TargetFormat, TextureKind, convert, encoders::Encoder,
};
use image::{ImageBuffer, Luma, LumaA, Rgba};
use serde_json::{Value, json};

const COMPILER_VERSION: u32 = 9;
const FNV1A64_OFFSET: u64 = 0xcbf29ce484222325;
const FNV1A64_PRIME: u64 = 0x00000100000001b3;

#[derive(Debug)]
struct Options {
    source_root: PathBuf,
    config: PathBuf,
    asset_root: PathBuf,
}

struct BlockTextureImages<'a> {
    albedo: &'a image::RgbaImage,
    normal: Option<&'a image::RgbaImage>,
    specular: Option<&'a image::RgbaImage>,
}

struct BlockTextureSources<'a> {
    albedo: &'a str,
    normal: Option<&'a Path>,
    specular: Option<&'a Path>,
    texture_settings: &'a Value,
    fingerprints: &'a BlockTextureFingerprints,
}

#[derive(Debug, PartialEq, Eq)]
struct BlockTextureFingerprints {
    albedo: String,
    normal: Option<String>,
    specular: Option<String>,
}

fn main() -> Result<()> {
    let options = parse_args()?;
    let source_root = options.source_root.canonicalize().with_context(|| {
        format!(
            "source asset root does not exist: {}",
            options.source_root.display()
        )
    })?;
    let config: Value =
        serde_json::from_slice(&fs::read(&options.config).with_context(|| {
            format!("could not read block config: {}", options.config.display())
        })?)
        .with_context(|| format!("invalid JSON in {}", options.config.display()))?;

    let blocks = config
        .get("blocks")
        .and_then(Value::as_object)
        .context("block config must contain an object named 'blocks'")?;

    let asset_root = absolute_path(&options.asset_root)?;
    fs::create_dir_all(&asset_root)
        .with_context(|| format!("could not create asset root {}", asset_root.display()))?;

    let mut compiled = 0usize;
    let mut cached = 0usize;
    let mut skipped_faces = 0usize;
    let mut skipped_missing_albedo = 0usize;
    for (block_id, definition) in blocks {
        let textures = definition
            .get("textures")
            .with_context(|| format!("block '{block_id}' is missing textures"))?;

        let format = textures
            .get("pbr_format")
            .and_then(Value::as_str)
            .context("texture pbr_format must be a string")?;
        ensure!(
            format == "old_pbr",
            "block '{block_id}' uses unsupported compiler format '{format}'"
        );

        let has_face_variants = textures
            .get("face_variants")
            .and_then(Value::as_object)
            .is_some_and(|variants| !variants.is_empty());
        if has_face_variants {
            println!(
                "Block '{block_id}': face variants are loaded by the runtime face-material path; source PNGs were left untouched"
            );
            skipped_faces += 1;
            continue;
        }

        let albedo_relative = safe_relative_path(texture_path(textures, "albedo")?)?;
        if !source_root.join(&albedo_relative).is_file() {
            println!(
                "Block '{block_id}': local albedo '{}' is absent; procedural/runtime fallback remains active",
                albedo_relative.display()
            );
            skipped_missing_albedo += 1;
            continue;
        }

        if compile_block(block_id, textures, &source_root, &asset_root)
            .with_context(|| format!("failed to compile block '{block_id}'"))?
        {
            compiled += 1;
        } else {
            cached += 1;
        }
    }

    let verified = verify_compiled_textures(&asset_root)?;
    println!(
        "Compiled {compiled} terrain material set(s); reused {cached} unchanged set(s); verified {verified} offline BCn KTX2 texture(s) in {}",
        asset_root.join("textures").join("compiled").display()
    );
    println!(
        "Skipped {skipped_faces} face-variant block(s) for runtime face loading and {skipped_missing_albedo} block(s) without a local albedo source."
    );
    println!(
        "Source PNGs were read-only; local KTX2 derivatives were written under the configured asset root."
    );
    Ok(())
}

const KTX2_IDENTIFIER: [u8; 12] = [
    0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, b'\r', b'\n', 0x1A, b'\n',
];

fn verify_compiled_textures(asset_root: &Path) -> Result<usize> {
    let compiled_root = asset_root.join("textures").join("compiled");
    if !compiled_root.is_dir() {
        bail!(
            "compiled texture directory is missing: {}",
            compiled_root.display()
        );
    }

    let mut verified = 0usize;
    for entry in fs::read_dir(&compiled_root)
        .with_context(|| format!("could not enumerate {}", compiled_root.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let block_id = entry.file_name().to_string_lossy().into_owned();
        let manifest_path = entry.path().join("manifest.json");
        let manifest: Value = serde_json::from_slice(
            &fs::read(&manifest_path)
                .with_context(|| format!("could not read {}", manifest_path.display()))?,
        )
        .with_context(|| format!("invalid compiler manifest {}", manifest_path.display()))?;
        let dimensions = manifest
            .get("dimensions")
            .and_then(Value::as_array)
            .filter(|values| values.len() == 2)
            .context("texture manifest must contain [width, height] dimensions")?;
        let expected_width = dimensions[0]
            .as_u64()
            .context("texture manifest width must be an unsigned integer")?
            as u32;
        let expected_height = dimensions[1]
            .as_u64()
            .context("texture manifest height must be an unsigned integer")?
            as u32;
        let outputs = manifest
            .get("outputs")
            .and_then(Value::as_object)
            .context("texture manifest must contain an output object")?;

        for (semantic, output) in outputs {
            let relative = output
                .as_str()
                .with_context(|| format!("manifest output '{semantic}' must be a path"))?;
            let relative = safe_relative_path(relative)?;
            let path = entry.path().join(relative);
            let (width, height, mip_levels, vk_format) = verify_ktx2(&path)
                .with_context(|| format!("failed to verify {block_id} {semantic} output"))?;
            ensure!(
                (width, height) == (expected_width, expected_height),
                "{block_id} {semantic} KTX2 is {width}x{height}, expected {expected_width}x{expected_height}"
            );
            let expected_format = match semantic.as_str() {
                "albedo" => 146,                        // VK_FORMAT_BC7_SRGB_BLOCK.
                "emissive" => 145,                      // VK_FORMAT_BC7_UNORM_BLOCK.
                "normal" | "metallic_roughness" => 141, // VK_FORMAT_BC5_UNORM_BLOCK.
                "depth" => 139,                         // VK_FORMAT_BC4_UNORM_BLOCK.
                _ => bail!("unsupported compiled texture semantic '{semantic}'"),
            };
            ensure!(
                vk_format == expected_format,
                "{block_id} {semantic} KTX2 uses Vulkan format {vk_format}, expected {expected_format}"
            );
            if semantic == "depth" {
                ensure!(
                    mip_levels == 1,
                    "{block_id} depth must have exactly one mip level because Relief samples LOD 0"
                );
            } else {
                ensure!(
                    mip_levels > 1,
                    "{block_id} {semantic} KTX2 is missing its mip chain"
                );
            }
            println!(
                "Verified {block_id}/{semantic}: {width}x{height}, KTX2 vkFormat={vk_format}, mips={mip_levels}, file={} bytes",
                fs::metadata(&path)?.len()
            );
            verified += 1;
        }
    }

    ensure!(
        verified > 0,
        "no compiled KTX2 outputs were found under {}",
        compiled_root.display()
    );
    Ok(verified)
}

fn verify_ktx2(path: &Path) -> Result<(u32, u32, u32, u32)> {
    let mut file = fs::File::open(path)
        .with_context(|| format!("compiled KTX2 file is missing: {}", path.display()))?;
    ensure!(
        file.metadata()?.len() >= 80,
        "KTX2 file is shorter than its 80-byte header: {}",
        path.display()
    );
    let mut header = [0_u8; 80];
    file.read_exact(&mut header)?;
    ensure!(
        header[..12] == KTX2_IDENTIFIER,
        "compiled file {} does not have the KTX2 identifier",
        path.display()
    );
    let read_u32 = |offset: usize| {
        u32::from_le_bytes(
            header[offset..offset + 4]
                .try_into()
                .expect("four-byte header field"),
        )
    };
    Ok((read_u32(20), read_u32(24), read_u32(40), read_u32(12)))
}

fn parse_args() -> Result<Options> {
    let mut args = env::args_os().skip(1);
    let mut source_root = None;
    let mut config = PathBuf::from("data/blocks.json");
    let mut asset_root = PathBuf::from("assets");

    while let Some(arg) = args.next() {
        let name = arg.to_string_lossy();
        if name == "--help" || name == "-h" {
            println!(
                "Usage: compile_terrain_textures --source-root <assets-dir> [--config data/blocks.json] [--asset-root assets]"
            );
            process::exit(0);
        }
        let value = args
            .next()
            .with_context(|| format!("missing value after {name}"))?;
        match name.as_ref() {
            "--source-root" => source_root = Some(PathBuf::from(value)),
            "--config" => config = PathBuf::from(value),
            "--asset-root" => asset_root = PathBuf::from(value),
            _ => bail!("unknown argument: {name}"),
        }
    }

    Ok(Options {
        source_root: source_root.context("--source-root is required")?,
        config,
        asset_root,
    })
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(env::current_dir()?.join(path))
    }
}

fn safe_relative_path(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    ensure!(!path.as_os_str().is_empty(), "asset path cannot be empty");
    ensure!(!path.is_absolute(), "asset paths must be relative: {value}");
    ensure!(
        !value.contains(':') && !value.contains('\0'),
        "asset paths cannot contain drive or alternate-stream syntax: {value}"
    );
    for component in value.split(['/', '\\']) {
        ensure!(
            !component.is_empty() && component != "." && component != "..",
            "asset paths cannot contain empty, parent, or current-directory components: {value}"
        );
    }
    for component in path.components() {
        ensure!(
            matches!(component, Component::Normal(_)),
            "asset paths cannot contain root, parent, or current-directory components: {value}"
        );
    }
    Ok(path.to_path_buf())
}

fn source_file(source_root: &Path, value: &str) -> Result<PathBuf> {
    let relative = safe_relative_path(value)?;
    let path = source_root
        .join(relative)
        .canonicalize()
        .with_context(|| format!("source texture is missing: {value}"))?;
    ensure!(
        path.starts_with(source_root),
        "source texture escapes the configured asset root: {value}"
    );
    Ok(path)
}

fn compile_block(
    block_id: &str,
    textures: &Value,
    source_root: &Path,
    asset_root: &Path,
) -> Result<bool> {
    ensure!(
        !block_id.is_empty()
            && block_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
        "block id contains unsupported path characters: {block_id}"
    );

    let albedo_rel = texture_path(textures, "albedo")?;
    let albedo_source = source_file(source_root, albedo_rel)?;
    let (normal_source, normal_fingerprint) = optional_source_fingerprint(
        optional_source_file(textures, "normal", source_root)?,
        "normal/height",
    );
    let (specular_source, specular_fingerprint) = optional_source_fingerprint(
        optional_source_file(textures, "specular", source_root)?,
        "specular",
    );
    let fingerprints = BlockTextureFingerprints {
        albedo: source_fingerprint(&albedo_source)?,
        normal: normal_fingerprint,
        specular: specular_fingerprint,
    };

    let final_dir = asset_root.join("textures").join("compiled").join(block_id);
    if block_outputs_are_current(&final_dir, &fingerprints, textures)? {
        println!("Block '{block_id}': source hashes and compiled outputs are unchanged; skipped");
        return Ok(false);
    }

    let albedo = image::open(&albedo_source)
        .with_context(|| format!("could not decode albedo {}", albedo_source.display()))?
        .to_rgba8();
    let (width, height) = albedo.dimensions();
    ensure!(width > 0 && height > 0, "albedo texture is empty");
    let normal = load_optional_map(normal_source.as_deref(), "normal/height", (width, height));
    let specular = load_optional_map(specular_source.as_deref(), "specular", (width, height));

    let parent = final_dir
        .parent()
        .context("compiled output directory has no parent")?;
    fs::create_dir_all(parent)?;

    let staging = parent.join(format!(".{block_id}.staging-{}", process::id()));
    let backup = parent.join(format!(".{block_id}.previous-{}", process::id()));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }
    fs::create_dir_all(&staging)?;

    let result = write_block_outputs(
        block_id,
        BlockTextureImages {
            albedo: &albedo,
            normal: normal.as_ref(),
            specular: specular.as_ref(),
        },
        BlockTextureSources {
            albedo: albedo_rel,
            normal: normal_source.as_deref(),
            specular: specular_source.as_deref(),
            texture_settings: textures,
            fingerprints: &fingerprints,
        },
        &staging,
    );

    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    let had_previous = final_dir.exists();
    if had_previous {
        fs::rename(&final_dir, &backup)
            .with_context(|| format!("could not stage previous output {}", final_dir.display()))?;
    }
    if let Err(error) = fs::rename(&staging, &final_dir) {
        if had_previous {
            let _ = fs::rename(&backup, &final_dir);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(error).with_context(|| format!("could not publish {}", final_dir.display()));
    }
    if had_previous {
        fs::remove_dir_all(&backup)?;
    }

    println!(
        "{block_id}: {width}x{height}, normal={}, specular={}, output={}",
        normal.is_some(),
        specular.is_some(),
        final_dir.display()
    );
    Ok(true)
}

fn optional_source_fingerprint(
    path: Option<PathBuf>,
    map_name: &str,
) -> (Option<PathBuf>, Option<String>) {
    let Some(path) = path else {
        return (None, None);
    };
    match source_fingerprint(&path) {
        Ok(fingerprint) => (Some(path), Some(fingerprint)),
        Err(error) => {
            eprintln!(
                "Warning: optional {map_name} map '{}' could not be fingerprinted ({error}); omitting only this map",
                path.display()
            );
            (None, None)
        }
    }
}

fn load_optional_map(
    path: Option<&Path>,
    map_name: &str,
    expected_dimensions: (u32, u32),
) -> Option<image::RgbaImage> {
    let path = path?;
    let source = match image::open(path) {
        Ok(image) => image.to_rgba8(),
        Err(error) => {
            eprintln!(
                "Warning: optional {map_name} map '{}' could not be decoded ({error}); omitting only this map",
                path.display()
            );
            return None;
        }
    };
    if source.dimensions() != expected_dimensions {
        eprintln!(
            "Warning: optional {map_name} map '{}' is {}x{}, expected {}x{} to match the albedo; omitting only this map",
            path.display(),
            source.width(),
            source.height(),
            expected_dimensions.0,
            expected_dimensions.1
        );
        return None;
    }
    Some(source)
}

fn source_fingerprint(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)
        .with_context(|| format!("could not fingerprint source {}", path.display()))?;
    let mut hash = FNV1A64_OFFSET;
    let mut length = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        length += read as u64;
        for byte in &buffer[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV1A64_PRIME);
        }
    }
    Ok(format!("{hash:016x}:{length}"))
}

fn block_outputs_are_current(
    directory: &Path,
    fingerprints: &BlockTextureFingerprints,
    texture_settings: &Value,
) -> Result<bool> {
    let manifest_path = directory.join("manifest.json");
    let Ok(bytes) = fs::read(&manifest_path) else {
        return Ok(false);
    };
    let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(false);
    };
    if manifest.get("compiler_version").and_then(Value::as_u64) != Some(u64::from(COMPILER_VERSION))
        || manifest.get("texture_settings") != Some(texture_settings)
        || manifest.get("source_fingerprints")
            != Some(&json!({
                "albedo": fingerprints.albedo,
                "normal": fingerprints.normal,
                "specular": fingerprints.specular,
            }))
    {
        return Ok(false);
    }

    let Some(outputs) = manifest.get("outputs").and_then(Value::as_object) else {
        return Ok(false);
    };
    if !outputs.contains_key("albedo") {
        return Ok(false);
    }
    if manifest
        .get("normal_compiled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && (!outputs.contains_key("normal") || !outputs.contains_key("depth"))
    {
        return Ok(false);
    }
    if manifest
        .get("specular_compiled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && !outputs.contains_key("metallic_roughness")
    {
        return Ok(false);
    }

    for output in outputs.values() {
        let Some(name) = output.as_str() else {
            return Ok(false);
        };
        let Ok(relative) = safe_relative_path(name) else {
            return Ok(false);
        };
        let image_path = directory.join(relative);
        if !image_path.is_file() || verify_ktx2(&image_path).is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn texture_path<'a>(textures: &'a Value, key: &str) -> Result<&'a str> {
    textures
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("textures.{key} must be a path string"))
}

fn optional_source_file(
    textures: &Value,
    key: &str,
    source_root: &Path,
) -> Result<Option<PathBuf>> {
    let Some(value) = textures.get(key).and_then(Value::as_str) else {
        return Ok(None);
    };
    let relative = safe_relative_path(value)?;
    let candidate = source_root.join(relative);
    if !candidate.is_file() {
        println!(
            "Warning: optional {key} map '{value}' is missing; preserving other material inputs"
        );
        return Ok(None);
    }
    let path = candidate
        .canonicalize()
        .with_context(|| format!("could not resolve optional {key} map '{value}'"))?;
    ensure!(
        path.starts_with(source_root),
        "optional {key} map escapes the configured asset root: {value}"
    );
    Ok(Some(path))
}

fn write_block_outputs(
    block_id: &str,
    images: BlockTextureImages<'_>,
    sources: BlockTextureSources<'_>,
    output: &Path,
) -> Result<()> {
    let BlockTextureImages {
        albedo,
        normal,
        specular,
    } = images;
    let (width, height) = albedo.dimensions();
    let mut outputs = serde_json::Map::new();

    // Keep transient PNGs only inside the atomic staging directory. They are
    // consumed immediately by CTT and are never published as runtime assets.
    let albedo_source = output.join(".albedo.source.png");
    albedo.save_with_format(&albedo_source, image::ImageFormat::Png)?;
    compile_semantic_png_to_ktx2(&albedo_source, &output.join("albedo.ktx2"), "albedo")?;
    fs::remove_file(albedo_source)?;
    outputs.insert("albedo".to_owned(), json!("albedo.ktx2"));

    if let Some(normal) = normal {
        let mut normal_rg = ImageBuffer::<LumaA<u8>, Vec<u8>>::new(width, height);
        let mut depth = ImageBuffer::<Luma<u8>, Vec<u8>>::new(width, height);

        for (x, y, pixel) in normal_rg.enumerate_pixels_mut() {
            let source = normal.get_pixel(x, y).0;
            *pixel = LumaA([source[0], source[1]]);
            depth.put_pixel(x, y, Luma([bevy_depth_from_old_pbr_height(source[3])]));
        }

        let normal_source = output.join(".normal_rg.source.png");
        let depth_source = output.join(".depth.source.png");
        normal_rg.save_with_format(&normal_source, image::ImageFormat::Png)?;
        depth.save_with_format(&depth_source, image::ImageFormat::Png)?;
        compile_semantic_png_to_ktx2(&normal_source, &output.join("normal_rg.ktx2"), "normal")?;
        compile_semantic_png_to_ktx2(&depth_source, &output.join("depth.ktx2"), "depth")?;
        fs::remove_file(normal_source)?;
        fs::remove_file(depth_source)?;
        outputs.insert("normal".to_owned(), json!("normal_rg.ktx2"));
        outputs.insert("depth".to_owned(), json!("depth.ktx2"));
    }

    if let Some(specular) = specular {
        let mut metallic_roughness = ImageBuffer::<LumaA<u8>, Vec<u8>>::new(width, height);
        let mut emissive = image::RgbaImage::new(width, height);
        let mut has_emission = false;

        for (x, y, pixel) in metallic_roughness.enumerate_pixels_mut() {
            let source = specular.get_pixel(x, y).0;
            *pixel = LumaA(old_pbr_specular_to_roughness_metallic(source));
            let emission = source[2];
            has_emission |= emission != 0;
            emissive.put_pixel(x, y, Rgba([emission, emission, emission, 255]));
        }

        let mr_source = output.join(".metallic_roughness_rg.source.png");
        metallic_roughness.save_with_format(&mr_source, image::ImageFormat::Png)?;
        compile_semantic_png_to_ktx2(
            &mr_source,
            &output.join("metallic_roughness_rg.ktx2"),
            "metallic_roughness",
        )?;
        fs::remove_file(mr_source)?;
        outputs.insert(
            "metallic_roughness".to_owned(),
            json!("metallic_roughness_rg.ktx2"),
        );

        if has_emission {
            let emissive_source = output.join(".emissive.source.png");
            emissive.save_with_format(&emissive_source, image::ImageFormat::Png)?;
            compile_semantic_png_to_ktx2(
                &emissive_source,
                &output.join("emissive.ktx2"),
                "emissive",
            )?;
            fs::remove_file(emissive_source)?;
            outputs.insert("emissive".to_owned(), json!("emissive.ktx2"));
        }
    }

    let manifest = json!({
        "schema_version": 1,
        "compiler_version": COMPILER_VERSION,
        "block_id": block_id,
        "texture_settings": sources.texture_settings,
        "source_fingerprints": {
            "albedo": sources.fingerprints.albedo,
            "normal": sources.fingerprints.normal,
            "specular": sources.fingerprints.specular,
        },
        "source": {
            "albedo": sources.albedo,
            "normal": sources.normal.and_then(|_| sources.texture_settings.get("normal")).and_then(Value::as_str),
            "specular": sources.specular.and_then(|_| sources.texture_settings.get("specular")).and_then(Value::as_str),
        },
        "dimensions": [width, height],
        "normal_compiled": normal.is_some(),
        "specular_compiled": specular.is_some(),
        "outputs": outputs,
        "channel_semantics": {
            "normal_rg": "oldPBR normal R/G; tangent vector mips reconstruct Z and renormalize; BC5",
            "depth_r": "255 - oldPBR normal alpha; Bevy depth white is bottom; BC4 with one mip because Relief samples LOD 0",
            "metallic_roughness_rg": "R = 255 - specular red (roughness), G = specular green (metallic); linear RG mips; BC5",
            "emissive_rgb": "grayscale from oldPBR specular blue; linear mips; BC7 UNORM",
            "albedo": "full authored RGBA8 source; sRGB-correct mips; BC7 sRGB",
        }
    });
    fs::write(
        output.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}

#[derive(Clone, Copy)]
enum MipSemantic {
    SrgbRgba,
    Linear,
    TangentNormalRg,
}

fn compile_semantic_png_to_ktx2(source: &Path, output: &Path, semantic: &str) -> Result<()> {
    let decoded = image::open(source).with_context(|| {
        format!(
            "could not decode semantic {semantic} PNG {}",
            source.display()
        )
    })?;

    let (
        width,
        height,
        source_format,
        target_format,
        color_space,
        alpha,
        channels,
        mip_semantic,
        base,
    ) = match semantic {
        "albedo" => {
            let image = decoded.to_rgba8();
            let opaque = image.pixels().all(|pixel| pixel.0[3] == 255);
            (
                image.width(),
                image.height(),
                Format::R8G8B8A8_UNORM,
                Format::BC7_UNORM_BLOCK,
                ColorSpace::Srgb,
                if opaque {
                    AlphaMode::Opaque
                } else {
                    AlphaMode::Straight
                },
                4,
                MipSemantic::SrgbRgba,
                image.into_raw(),
            )
        }
        "normal" => {
            let image = decoded.to_luma_alpha8();
            (
                image.width(),
                image.height(),
                Format::R8G8_UNORM,
                Format::BC5_UNORM_BLOCK,
                ColorSpace::Linear,
                AlphaMode::Opaque,
                2,
                MipSemantic::TangentNormalRg,
                image.into_raw(),
            )
        }
        "depth" => {
            let image = decoded.to_luma8();
            (
                image.width(),
                image.height(),
                Format::R8_UNORM,
                Format::BC4_UNORM_BLOCK,
                ColorSpace::Linear,
                AlphaMode::Opaque,
                1,
                MipSemantic::Linear,
                image.into_raw(),
            )
        }
        "metallic_roughness" => {
            let image = decoded.to_luma_alpha8();
            (
                image.width(),
                image.height(),
                Format::R8G8_UNORM,
                Format::BC5_UNORM_BLOCK,
                ColorSpace::Linear,
                AlphaMode::Opaque,
                2,
                MipSemantic::Linear,
                image.into_raw(),
            )
        }
        "emissive" => {
            let image = decoded.to_rgba8();
            (
                image.width(),
                image.height(),
                Format::R8G8B8A8_UNORM,
                Format::BC7_UNORM_BLOCK,
                ColorSpace::Linear,
                AlphaMode::Opaque,
                4,
                MipSemantic::Linear,
                image.into_raw(),
            )
        }
        _ => bail!("unsupported semantic texture '{semantic}'"),
    };

    ensure!(width > 0 && height > 0, "{semantic} image is empty");
    let mip_chain = if semantic == "depth" {
        vec![(width, height, base)]
    } else {
        generate_semantic_mips(base, width, height, channels, mip_semantic)?
    };
    let surfaces = mip_chain
        .into_iter()
        .map(|(mip_width, mip_height, data)| Surface {
            stride: mip_width * channels as u32,
            data,
            width: mip_width,
            height: mip_height,
            depth: 1,
            slice_stride: 0,
            format: source_format,
            color_space,
            alpha,
        })
        .collect::<Vec<_>>();
    let input = CttImage {
        surfaces: vec![surfaces],
        kind: TextureKind::Texture2D,
    };
    let converted = convert(
        input,
        ConvertSettings {
            format: Some(TargetFormat::Compressed {
                format: target_format,
                encoder: Encoder::Auto,
            }),
            container: Container::ktx2(),
            quality: Quality::Basic,
            // All semantic mip levels have already been generated with the
            // correct channel-domain filter. Do not let CTT resize them again.
            mipmap: false,
            ..Default::default()
        },
    )
    .with_context(|| {
        format!(
            "CTT failed to encode {semantic} texture {}",
            source.display()
        )
    })?;
    let bytes = match converted {
        PipelineOutput::Encoded(bytes) => bytes,
        PipelineOutput::Raw(_) => {
            bail!("CTT returned raw pixels for compressed {semantic} texture")
        }
    };
    ensure!(
        bytes.len() >= 80 && bytes[..12] == KTX2_IDENTIFIER,
        "CTT returned an invalid KTX2 container for {semantic}"
    );
    fs::write(output, &bytes)
        .with_context(|| format!("could not write compressed texture {}", output.display()))?;
    println!(
        "CTT {semantic}: {width}x{height}, {} mip(s), {:?} -> {:?}, {} bytes",
        read_ktx2_mip_count(&bytes)?,
        source_format,
        target_format,
        bytes.len()
    );
    Ok(())
}

fn generate_semantic_mips(
    base: Vec<u8>,
    width: u32,
    height: u32,
    channels: usize,
    semantic: MipSemantic,
) -> Result<Vec<(u32, u32, Vec<u8>)>> {
    ensure!(
        base.len() == width as usize * height as usize * channels,
        "mip source has an invalid byte count"
    );
    let mut levels = vec![(width, height, base.clone())];
    let mut current = base;
    let mut current_width = width;
    let mut current_height = height;
    while current_width > 1 || current_height > 1 {
        let next_width = (current_width / 2).max(1);
        let next_height = (current_height / 2).max(1);
        let mut next = Vec::with_capacity(next_width as usize * next_height as usize * channels);
        for y in 0..next_height {
            for x in 0..next_width {
                let x0 = x * 2;
                let x1 = (x0 + 1).min(current_width - 1);
                let y0 = y * 2;
                let y1 = (y0 + 1).min(current_height - 1);
                let offsets = [
                    ((y0 * current_width + x0) as usize) * channels,
                    ((y0 * current_width + x1) as usize) * channels,
                    ((y1 * current_width + x0) as usize) * channels,
                    ((y1 * current_width + x1) as usize) * channels,
                ];
                match semantic {
                    MipSemantic::SrgbRgba => {
                        for channel in 0..3 {
                            let average = offsets
                                .iter()
                                .map(|offset| srgb_to_linear(current[offset + channel]))
                                .sum::<f32>()
                                * 0.25;
                            next.push(linear_to_srgb(average));
                        }
                        let alpha = offsets
                            .iter()
                            .map(|offset| f32::from(current[offset + 3]))
                            .sum::<f32>()
                            * 0.25;
                        next.push(alpha.round().clamp(0.0, 255.0) as u8);
                    }
                    MipSemantic::TangentNormalRg => {
                        let mut averaged = [0.0_f32; 3];
                        for offset in offsets {
                            let mut nx = f32::from(current[offset]) / 127.5 - 1.0;
                            let mut ny = f32::from(current[offset + 1]) / 127.5 - 1.0;
                            let xy_length = (nx * nx + ny * ny).sqrt();
                            if xy_length > 1.0 {
                                nx /= xy_length;
                                ny /= xy_length;
                            }
                            let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
                            averaged[0] += nx;
                            averaged[1] += ny;
                            averaged[2] += nz;
                        }
                        let length = (averaged[0] * averaged[0]
                            + averaged[1] * averaged[1]
                            + averaged[2] * averaged[2])
                            .sqrt();
                        if length > f32::EPSILON {
                            averaged.iter_mut().for_each(|value| *value /= length);
                        } else {
                            averaged = [0.0, 0.0, 1.0];
                        }
                        next.push(((averaged[0] * 0.5 + 0.5) * 255.0).round() as u8);
                        next.push(((averaged[1] * 0.5 + 0.5) * 255.0).round() as u8);
                    }
                    MipSemantic::Linear => {
                        for channel in 0..channels {
                            let average = offsets
                                .iter()
                                .map(|offset| f32::from(current[offset + channel]))
                                .sum::<f32>()
                                * 0.25;
                            next.push(average.round().clamp(0.0, 255.0) as u8);
                        }
                    }
                }
            }
        }
        levels.push((next_width, next_height, next.clone()));
        current = next;
        current_width = next_width;
        current_height = next_height;
    }
    Ok(levels)
}

fn srgb_to_linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let srgb = if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

fn old_pbr_specular_to_roughness_metallic(specular: [u8; 4]) -> [u8; 2] {
    [255_u8.saturating_sub(specular[0]), specular[1]]
}

fn bevy_depth_from_old_pbr_height(height: u8) -> u8 {
    255_u8.saturating_sub(height)
}

fn read_ktx2_mip_count(bytes: &[u8]) -> Result<u32> {
    ensure!(
        bytes.len() >= 80 && bytes[..12] == KTX2_IDENTIFIER,
        "invalid KTX2 output header"
    );
    Ok(u32::from_le_bytes(
        bytes[40..44].try_into().expect("four-byte mip count"),
    ))
}

#[cfg(test)]
mod tests {

    use std::{env, fs, process};

    use super::{
        BlockTextureFingerprints, COMPILER_VERSION, KTX2_IDENTIFIER,
        bevy_depth_from_old_pbr_height, block_outputs_are_current, compile_semantic_png_to_ktx2,
        load_optional_map, old_pbr_specular_to_roughness_metallic, safe_relative_path,
        source_fingerprint, verify_ktx2,
    };

    #[test]
    fn source_texture_paths_are_relative_and_reject_traversal() {
        assert_eq!(
            safe_relative_path("textures/block/grass_block_top.png").unwrap(),
            std::path::PathBuf::from("textures/block/grass_block_top.png")
        );
        for unsafe_path in [
            "",
            "../outside.png",
            "textures/../../outside.png",
            "/absolute/texture.png",
            "C:\\outside.png",
            "textures/./block.png",
        ] {
            assert!(
                safe_relative_path(unsafe_path).is_err(),
                "unsafe source path was accepted: {unsafe_path}"
            );
        }
    }

    #[test]
    fn ktx2_header_verification_reads_format_dimensions_and_mips() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "terrain-texture-ktx2-header-{}-{nonce}",
            process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("sample.ktx2");
        let mut header = [0_u8; 80];
        header[..12].copy_from_slice(&KTX2_IDENTIFIER);
        header[12..16].copy_from_slice(&146_u32.to_le_bytes());
        header[20..24].copy_from_slice(&1024_u32.to_le_bytes());
        header[24..28].copy_from_slice(&1024_u32.to_le_bytes());
        header[40..44].copy_from_slice(&11_u32.to_le_bytes());
        fs::write(&path, header).unwrap();

        assert_eq!(verify_ktx2(&path).unwrap(), (1024, 1024, 11, 146));
        let mut invalid = header;
        invalid[0] = 0;
        fs::write(&path, invalid).unwrap();
        assert!(verify_ktx2(&path).is_err());

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ctt_writes_bc7_bc5_and_bc4_ktx2_with_semantic_mips() {
        use image::{ImageBuffer, LumaA, Rgba};

        let directory = env::temp_dir().join(format!(
            "terrain-texture-ctt-{}-{}",
            process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();

        let albedo_source = directory.join("albedo.png");
        let albedo =
            image::RgbaImage::from_fn(4, 4, |x, y| Rgba([(x * 48) as u8, (y * 48) as u8, 96, 255]));
        albedo.save(&albedo_source).unwrap();
        let albedo_ktx2 = directory.join("albedo.ktx2");
        compile_semantic_png_to_ktx2(&albedo_source, &albedo_ktx2, "albedo").unwrap();
        assert_eq!(verify_ktx2(&albedo_ktx2).unwrap(), (4, 4, 3, 146));

        let normal_source = directory.join("normal.png");
        let mut normal = ImageBuffer::<LumaA<u8>, Vec<u8>>::new(4, 4);
        for (x, y, pixel) in normal.enumerate_pixels_mut() {
            *pixel = LumaA([((x * 16) + 112) as u8, ((y * 16) + 112) as u8]);
        }
        normal.save(&normal_source).unwrap();
        let normal_ktx2 = directory.join("normal.ktx2");
        compile_semantic_png_to_ktx2(&normal_source, &normal_ktx2, "normal").unwrap();
        assert_eq!(verify_ktx2(&normal_ktx2).unwrap(), (4, 4, 3, 141));

        let depth_source = directory.join("depth.png");
        image::GrayImage::from_fn(4, 4, |x, y| image::Luma([((x + y) * 32) as u8]))
            .save(&depth_source)
            .unwrap();
        let depth_ktx2 = directory.join("depth.ktx2");
        compile_semantic_png_to_ktx2(&depth_source, &depth_ktx2, "depth").unwrap();
        assert_eq!(verify_ktx2(&depth_ktx2).unwrap(), (4, 4, 1, 139));

        let mr_source = directory.join("metallic_roughness.png");
        let mr = ImageBuffer::<LumaA<u8>, Vec<u8>>::from_fn(4, 4, |x, y| {
            LumaA([((x * 32) + 64) as u8, ((y * 32) + 32) as u8])
        });
        mr.save(&mr_source).unwrap();
        let mr_ktx2 = directory.join("metallic_roughness.ktx2");
        compile_semantic_png_to_ktx2(&mr_source, &mr_ktx2, "metallic_roughness").unwrap();
        assert_eq!(verify_ktx2(&mr_ktx2).unwrap(), (4, 4, 3, 141));

        let emissive_source = directory.join("emissive.png");
        image::RgbaImage::from_fn(4, 4, |x, y| {
            let value = ((x + y) * 24) as u8;
            Rgba([value, value, value, 255])
        })
        .save(&emissive_source)
        .unwrap();
        let emissive_ktx2 = directory.join("emissive.ktx2");
        compile_semantic_png_to_ktx2(&emissive_source, &emissive_ktx2, "emissive").unwrap();
        assert_eq!(verify_ktx2(&emissive_ktx2).unwrap(), (4, 4, 3, 145));

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cache_invalidates_when_texture_settings_change_without_source_changes() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let directory =
            env::temp_dir().join(format!("terrain-texture-cache-{}-{nonce}", process::id()));
        fs::create_dir_all(&directory).unwrap();
        let image_path = directory.join("albedo.ktx2");
        let mut header = [0_u8; 80];
        header[..12].copy_from_slice(&KTX2_IDENTIFIER);
        header[12..16].copy_from_slice(&146_u32.to_le_bytes());
        header[20..24].copy_from_slice(&1_u32.to_le_bytes());
        header[24..28].copy_from_slice(&1_u32.to_le_bytes());
        header[40..44].copy_from_slice(&1_u32.to_le_bytes());
        fs::write(&image_path, header).unwrap();

        let fingerprints = BlockTextureFingerprints {
            albedo: "source-hash:12".to_owned(),
            normal: None,
            specular: None,
        };
        let settings = serde_json::json!({
            "albedo": "textures/block/dirt.png",
            "pbr_format": "old_pbr",
            "parallax_depth_scale": 0.08,
            "parallax_relief_steps": 12,
            "normal_map_y_flip": false,
        });
        let manifest = serde_json::json!({
            "compiler_version": COMPILER_VERSION,
            "texture_settings": settings,
            "source_fingerprints": {
                "albedo": fingerprints.albedo,
                "normal": null,
                "specular": null,
            },
            "outputs": { "albedo": "albedo.ktx2" },
        });
        fs::write(
            directory.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        assert!(block_outputs_are_current(&directory, &fingerprints, &settings).unwrap());
        let changed_settings = serde_json::json!({
            "albedo": "textures/block/dirt.png",
            "pbr_format": "old_pbr",
            "parallax_depth_scale": 0.04,
            "parallax_relief_steps": 12,
            "normal_map_y_flip": false,
        });
        assert!(!block_outputs_are_current(&directory, &fingerprints, &changed_settings).unwrap());

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn source_fingerprint_uses_stable_fnv1a64_content_hash() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "terrain-texture-fingerprint-{}-{nonce}",
            process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("source.bin");

        fs::write(&path, b"a").unwrap();
        assert_eq!(source_fingerprint(&path).unwrap(), "af63dc4c8601ec8c:1");
        let first = source_fingerprint(&path).unwrap();
        fs::write(&path, b"b").unwrap();
        assert_ne!(source_fingerprint(&path).unwrap(), first);

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn optional_companion_maps_are_omitted_when_missing_or_wrong_sized() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "terrain-texture-optional-map-{}-{nonce}",
            process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("normal.png");
        image::RgbaImage::new(1, 1).save(&path).unwrap();

        assert!(load_optional_map(None, "normal", (1, 1)).is_none());
        assert!(load_optional_map(Some(&path), "normal", (2, 2)).is_none());
        assert!(load_optional_map(Some(&path), "normal", (1, 1)).is_some());

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn old_pbr_height_is_inverted_for_bevy_relief_depth() {
        assert_eq!(bevy_depth_from_old_pbr_height(0), 255);
        assert_eq!(bevy_depth_from_old_pbr_height(255), 0);
        assert_eq!(bevy_depth_from_old_pbr_height(128), 127);
    }

    #[test]
    fn old_pbr_smoothness_and_metalness_are_packed_for_bevy_rg_layout() {
        assert_eq!(
            old_pbr_specular_to_roughness_metallic([64, 128, 32, 255]),
            [191, 128]
        );
        assert_eq!(
            old_pbr_specular_to_roughness_metallic([255, 0, 0, 255]),
            [0, 0]
        );
    }
}
