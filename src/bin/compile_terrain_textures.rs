#[path = "../texture_utils.rs"]
mod texture_utils;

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
use image::{ImageBuffer, LumaA, Rgba};
use serde_json::{Value, json};

const COMPILER_VERSION: u32 = 10;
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
    source_settings: &'a Value,
    texture_settings: &'a Value,
    face: Option<&'a str>,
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
    let mut compiled_faces = 0usize;
    let mut cached_faces = 0usize;
    let mut skipped_missing_albedo = 0usize;
    let mut skipped_face_albedos = 0usize;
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

        let albedo_relative = safe_relative_path(texture_path(textures, "albedo")?)?;
        if source_root.join(&albedo_relative).is_file() {
            if compile_block(block_id, textures, &source_root, &asset_root)
                .with_context(|| format!("failed to compile block '{block_id}'"))?
            {
                compiled += 1;
            } else {
                cached += 1;
            }
        } else {
            println!(
                "Block '{block_id}': local base albedo '{}' is absent; base material remains unresolved",
                albedo_relative.display()
            );
            skipped_missing_albedo += 1;
        }

        let Some(face_variants) = textures.get("face_variants").and_then(Value::as_object) else {
            continue;
        };
        for (face, variant) in face_variants {
            let face_albedo_relative = safe_relative_path(texture_path(variant, "albedo")?)?;
            if !source_root.join(&face_albedo_relative).is_file() {
                println!(
                    "Block '{block_id}' face '{face}': local albedo '{}' is absent; face material remains unresolved",
                    face_albedo_relative.display()
                );
                skipped_face_albedos += 1;
                continue;
            }

            if compile_face_variant(block_id, face, textures, variant, &source_root, &asset_root)
                .with_context(|| format!("failed to compile block '{block_id}' face '{face}'"))?
            {
                compiled_faces += 1;
            } else {
                cached_faces += 1;
            }
        }
    }

    let verified = verify_compiled_textures(&asset_root)?;
    println!(
        "Compiled {} base material set(s) and {} face material set(s); reused {} base and {} face set(s); verified {verified} offline BCn KTX2 texture(s) in {}",
        compiled,
        compiled_faces,
        cached,
        cached_faces,
        asset_root.join("textures").join("compiled").display()
    );
    println!(
        "Skipped {skipped_missing_albedo} base set(s) and {skipped_face_albedos} face set(s) without a local albedo source."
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

    let mut product_directories = Vec::new();
    let mut pending_directories = vec![compiled_root.clone()];
    while let Some(directory) = pending_directories.pop() {
        for entry in fs::read_dir(&directory)
            .with_context(|| format!("could not enumerate {}", directory.display()))?
        {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending_directories.push(entry.path());
            }
        }
        if directory.join("manifest.json").is_file() {
            product_directories.push(directory);
        }
    }

    let mut verified = 0usize;
    for product_directory in product_directories {
        let product_id = product_directory
            .strip_prefix(&compiled_root)
            .unwrap_or(&product_directory)
            .to_string_lossy()
            .replace('\\', "/");
        let manifest_path = product_directory.join("manifest.json");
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
            let path = product_directory.join(relative);
            let (width, height, mip_levels, vk_format) = verify_ktx2(&path)
                .with_context(|| format!("failed to verify {product_id} {semantic} output"))?;
            ensure!(
                (width, height) == (expected_width, expected_height),
                "{product_id} {semantic} KTX2 is {width}x{height}, expected {expected_width}x{expected_height}"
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
                "{product_id} {semantic} KTX2 uses Vulkan format {vk_format}, expected {expected_format}"
            );
            if semantic == "depth" {
                ensure!(
                    mip_levels == 1,
                    "{product_id} depth must have exactly one mip level because Relief samples LOD 0"
                );
            } else {
                ensure!(
                    mip_levels > 1,
                    "{product_id} {semantic} KTX2 is missing its mip chain"
                );
            }
            println!(
                "Verified {product_id}/{semantic}: {width}x{height}, KTX2 vkFormat={vk_format}, mips={mip_levels}, file={} bytes",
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
    compile_texture_product(block_id, None, textures, textures, source_root, asset_root)
}

fn compile_face_variant(
    block_id: &str,
    face: &str,
    block_texture_settings: &Value,
    face_texture_settings: &Value,
    source_root: &Path,
    asset_root: &Path,
) -> Result<bool> {
    ensure!(
        !face.is_empty()
            && face
                .bytes()
                .all(|byte| { byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' }),
        "face variant contains unsupported path characters: {face}"
    );
    let manifest_settings = json!({
        "block_texture_settings": block_texture_settings,
        "face": face,
        "face_texture_settings": face_texture_settings,
    });
    compile_texture_product(
        block_id,
        Some(face),
        face_texture_settings,
        &manifest_settings,
        source_root,
        asset_root,
    )
}

fn compile_texture_product(
    block_id: &str,
    face: Option<&str>,
    source_maps: &Value,
    manifest_settings: &Value,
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

    let albedo_rel = texture_path(source_maps, "albedo")?;
    let albedo_source = source_file(source_root, albedo_rel)?;
    let (normal_source, normal_fingerprint) = optional_source_fingerprint(
        optional_source_file(source_maps, "normal", source_root)?,
        "normal/height",
    );
    let (specular_source, specular_fingerprint) = optional_source_fingerprint(
        optional_source_file(source_maps, "specular", source_root)?,
        "specular",
    );
    let fingerprints = BlockTextureFingerprints {
        albedo: source_fingerprint(&albedo_source)?,
        normal: normal_fingerprint,
        specular: specular_fingerprint,
    };

    let mut final_dir = asset_root.join("textures").join("compiled").join(block_id);
    let material_id = if let Some(face) = face {
        final_dir.push("faces");
        final_dir.push(face);
        format!("{block_id}::{face}")
    } else {
        block_id.to_owned()
    };
    if block_outputs_are_current(&final_dir, &fingerprints, manifest_settings)? {
        println!(
            "Material '{material_id}': source hashes and compiled outputs are unchanged; skipped"
        );
        return Ok(false);
    }

    let albedo = texture_utils::dynamic_image_to_rgba8_unorm(
        image::open(&albedo_source)
            .with_context(|| format!("could not decode albedo {}", albedo_source.display()))?,
    );
    let (width, height) = albedo.dimensions();
    ensure!(width > 0 && height > 0, "albedo texture is empty");
    let normal = load_optional_map(normal_source.as_deref(), "normal/height", (width, height));
    let specular = load_optional_map(specular_source.as_deref(), "specular", (width, height));

    let parent = final_dir
        .parent()
        .context("compiled output directory has no parent")?;
    fs::create_dir_all(parent)?;

    let staging = parent.join(format!(
        ".{}-staging-{}",
        face.unwrap_or(block_id),
        process::id()
    ));
    let backup = parent.join(format!(
        ".{}-previous-{}",
        face.unwrap_or(block_id),
        process::id()
    ));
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
            source_settings: source_maps,
            texture_settings: manifest_settings,
            face,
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
        "{material_id}: {width}x{height}, normal={}, specular={}, output={}",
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
        Ok(image) => texture_utils::dynamic_image_to_rgba8_unorm(image),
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

    let depth_map_source = if let Some(normal) = normal {
        let mut normal_rg = ImageBuffer::<LumaA<u8>, Vec<u8>>::new(width, height);
        for (x, y, pixel) in normal_rg.enumerate_pixels_mut() {
            let source = normal.get_pixel(x, y).0;
            *pixel = LumaA([source[0], source[1]]);
        }

        let normal_source = output.join(".normal_rg.source.png");
        normal_rg.save_with_format(&normal_source, image::ImageFormat::Png)?;
        compile_semantic_png_to_ktx2(&normal_source, &output.join("normal_rg.ktx2"), "normal")?;
        fs::remove_file(normal_source)?;
        outputs.insert("normal".to_owned(), json!("normal_rg.ktx2"));

        if let Some((depth, source_kind)) = depth_map_from_normal_map(normal) {
            let depth_png_source = output.join(".depth.source.png");
            depth.save_with_format(&depth_png_source, image::ImageFormat::Png)?;
            compile_semantic_png_to_ktx2(&depth_png_source, &output.join("depth.ktx2"), "depth")?;
            fs::remove_file(depth_png_source)?;
            outputs.insert("depth".to_owned(), json!("depth.ktx2"));
            println!("Block '{block_id}': compiled parallax depth from {source_kind}");
            Some(source_kind)
        } else {
            println!(
                "Block '{block_id}': normal map has no authored height channel or reconstructable gradient; parallax disabled instead of compiling a flat depth map"
            );
            None
        }
    } else {
        None
    };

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
        "face": sources.face,
        "material_id": if let Some(face) = sources.face {
            format!("{block_id}::{face}")
        } else {
            block_id.to_owned()
        },
        "texture_settings": sources.texture_settings,
        "source_fingerprints": {
            "albedo": sources.fingerprints.albedo,
            "normal": sources.fingerprints.normal,
            "specular": sources.fingerprints.specular,
        },
        "source": {
            "albedo": sources.albedo,
            "normal": sources.normal.and_then(|_| sources.source_settings.get("normal")).and_then(Value::as_str),
            "specular": sources.specular.and_then(|_| sources.source_settings.get("specular")).and_then(Value::as_str),
        },
        "dimensions": [width, height],
        "normal_compiled": normal.is_some(),
        "depth_source": depth_map_source.unwrap_or("unavailable"),
        "specular_compiled": specular.is_some(),
        "outputs": outputs,
        "channel_semantics": {
            "normal_rg": "oldPBR normal R/G; tangent vector mips reconstruct Z and renormalize; BC5",
            "depth_r": "authored oldPBR normal alpha when it contains height; otherwise a periodic Poisson reconstruction from tangent-normal gradients; Bevy depth white is bottom; BC4 with one mip because Relief samples LOD 0",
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

/// Prefer the authored oldPBR normal-alpha height channel. Some supplied normal maps use
/// opaque alpha; for those maps reconstruct a periodic height field from the tangent-space
/// normal gradients instead of emitting a constant, visually inert depth texture.
fn depth_map_from_normal_map(
    normal: &image::RgbaImage,
) -> Option<(image::GrayImage, &'static str)> {
    let pixel_count = (normal.width() as f64) * (normal.height() as f64);
    if pixel_count == 0.0 {
        return None;
    }

    let mut alpha_min = u8::MAX;
    let mut alpha_max = u8::MIN;
    let mut alpha_sum = 0.0_f64;
    let mut alpha_sum_squared = 0.0_f64;
    for pixel in normal.pixels() {
        let alpha = pixel[3];
        alpha_min = alpha_min.min(alpha);
        alpha_max = alpha_max.max(alpha);
        let value = f64::from(alpha);
        alpha_sum += value;
        alpha_sum_squared += value * value;
    }
    let alpha_mean = alpha_sum / pixel_count;
    let alpha_variance = (alpha_sum_squared / pixel_count - alpha_mean * alpha_mean).max(0.0);
    let alpha_standard_deviation = alpha_variance.sqrt();

    if alpha_max.saturating_sub(alpha_min) >= 8 && alpha_standard_deviation >= 2.0 {
        let depth = image::GrayImage::from_fn(normal.width(), normal.height(), |x, y| {
            image::Luma([bevy_depth_from_old_pbr_height(normal.get_pixel(x, y)[3])])
        });
        return Some((depth, "authored normal-alpha height"));
    }

    derive_depth_from_tangent_normals(normal).map(|depth| (depth, "normal-gradient reconstruction"))
}

/// Reconstruct a seamless relative height field from periodic tangent-space normals.
/// The normal map is reduced to at most 256² before integration; Relief itself samples
/// depth at LOD 0, so retaining a full 1024² height map adds bandwidth without mip benefit.
fn derive_depth_from_tangent_normals(normal: &image::RgbaImage) -> Option<image::GrayImage> {
    const MAX_EDGE: u32 = 256;
    const MAX_CG_ITERATIONS: usize = 512;

    let source_width = normal.width();
    let source_height = normal.height();
    let width = source_width.min(MAX_EDGE) as usize;
    let height = source_height.min(MAX_EDGE) as usize;
    if width < 4 || height < 4 {
        return None;
    }
    let cell_count = width.checked_mul(height)?;

    let mut slope_x = vec![0.0_f32; cell_count];
    let mut slope_y = vec![0.0_f32; cell_count];

    for y in 0..height {
        let source_y0 = y * source_height as usize / height;
        let source_y1 = ((y + 1) * source_height as usize / height).max(source_y0 + 1);
        for x in 0..width {
            let source_x0 = x * source_width as usize / width;
            let source_x1 = ((x + 1) * source_width as usize / width).max(source_x0 + 1);
            let mut normal_sum = [0.0_f32; 3];
            let mut samples = 0.0_f32;

            for source_y in source_y0..source_y1 {
                for source_x in source_x0..source_x1 {
                    let pixel = normal.get_pixel(source_x as u32, source_y as u32);
                    let nx = f32::from(pixel[0]) * (2.0 / 255.0) - 1.0;
                    let ny = f32::from(pixel[1]) * (2.0 / 255.0) - 1.0;
                    let nz = (1.0 - nx * nx - ny * ny).max(0.0025).sqrt();
                    let length = (nx * nx + ny * ny + nz * nz).sqrt().max(1.0e-6);
                    normal_sum[0] += nx / length;
                    normal_sum[1] += ny / length;
                    normal_sum[2] += nz / length;
                    samples += 1.0;
                }
            }

            let nx = normal_sum[0] / samples;
            let ny = normal_sum[1] / samples;
            let nz = (normal_sum[2] / samples).max(0.05);
            let index = y * width + x;
            // For n = normalize(-dh/du, -dh/dv, 1), the height gradient is -n.xy/n.z.
            slope_x[index] = (-nx / nz).clamp(-4.0, 4.0);
            slope_y[index] = (-ny / nz).clamp(-4.0, 4.0);
        }
    }

    // Remove the non-integrable constant tilt component before solving on a periodic tile.
    let mean_x = slope_x.iter().sum::<f32>() / cell_count as f32;
    let mean_y = slope_y.iter().sum::<f32>() / cell_count as f32;
    for value in &mut slope_x {
        *value -= mean_x;
    }
    for value in &mut slope_y {
        *value -= mean_y;
    }

    let mut right_hand_side = vec![0.0_f32; cell_count];
    for y in 0..height {
        let up = (y + height - 1) % height;
        let down = (y + 1) % height;
        for x in 0..width {
            let left = (x + width - 1) % width;
            let right = (x + 1) % width;
            let index = y * width + x;
            let divergence = 0.5
                * (slope_x[y * width + right] - slope_x[y * width + left]
                    + slope_y[down * width + x]
                    - slope_y[up * width + x]);
            right_hand_side[index] = -divergence;
        }
    }
    let rhs_mean = right_hand_side.iter().sum::<f32>() / cell_count as f32;
    for value in &mut right_hand_side {
        *value -= rhs_mean;
    }

    let initial_residual_norm = dot_product(&right_hand_side, &right_hand_side);
    if !initial_residual_norm.is_finite() || initial_residual_norm <= 1.0e-10 {
        return None;
    }

    // Solve -Laplacian(height) = -div(gradient) with periodic boundary conditions.
    // Conjugate gradient avoids the low-frequency bias and seam drift of row-wise integration.
    let mut height_field = vec![0.0_f32; cell_count];
    let mut residual = right_hand_side.clone();
    let mut direction = residual.clone();
    let mut operator_direction = vec![0.0_f32; cell_count];
    let mut residual_norm = initial_residual_norm;

    for _ in 0..MAX_CG_ITERATIONS {
        apply_periodic_negative_laplacian(&direction, width, height, &mut operator_direction);
        let denominator = dot_product(&direction, &operator_direction);
        if !denominator.is_finite() || denominator <= 1.0e-20 {
            break;
        }

        let alpha = residual_norm / denominator;
        for index in 0..cell_count {
            height_field[index] += alpha * direction[index];
            residual[index] -= alpha * operator_direction[index];
        }

        let next_residual_norm = dot_product(&residual, &residual);
        if !next_residual_norm.is_finite() {
            return None;
        }
        if next_residual_norm <= initial_residual_norm * 1.0e-7 {
            break;
        }

        let beta = next_residual_norm / residual_norm;
        for index in 0..cell_count {
            direction[index] = residual[index] + beta * direction[index];
        }
        residual_norm = next_residual_norm;
    }

    if !height_field.iter().all(|value| value.is_finite()) {
        return None;
    }
    let mut sorted_height = height_field.clone();
    sorted_height.sort_by(f32::total_cmp);
    let lower = sorted_height[(cell_count * 2 / 100).min(cell_count - 1)];
    let upper = sorted_height[(cell_count * 98 / 100).min(cell_count - 1)];
    if !lower.is_finite() || !upper.is_finite() || upper - lower < 1.0e-4 {
        return None;
    }

    let height_image = image::GrayImage::from_fn(width as u32, height as u32, |x, y| {
        let value = height_field[y as usize * width + x as usize];
        let normalized = ((value - lower) / (upper - lower)).clamp(0.0, 1.0);
        image::Luma([(normalized * 255.0).round() as u8])
    });
    let depth_image = image::GrayImage::from_fn(width as u32, height as u32, |x, y| {
        image::Luma([255_u8.saturating_sub(height_image.get_pixel(x, y)[0])])
    });
    Some(image::imageops::resize(
        &depth_image,
        source_width,
        source_height,
        image::imageops::FilterType::CatmullRom,
    ))
}

fn apply_periodic_negative_laplacian(
    values: &[f32],
    width: usize,
    height: usize,
    output: &mut [f32],
) {
    for y in 0..height {
        let up = (y + height - 1) % height;
        let down = (y + 1) % height;
        for x in 0..width {
            let left = (x + width - 1) % width;
            let right = (x + 1) % width;
            let index = y * width + x;
            output[index] = 4.0 * values[index]
                - values[y * width + left]
                - values[y * width + right]
                - values[up * width + x]
                - values[down * width + x];
        }
    }
}

fn dot_product(left: &[f32], right: &[f32]) -> f32 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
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

    use serde_json::Value;

    use super::{
        BlockTextureFingerprints, COMPILER_VERSION, KTX2_IDENTIFIER,
        bevy_depth_from_old_pbr_height, block_outputs_are_current, compile_block,
        compile_face_variant, compile_semantic_png_to_ktx2, depth_map_from_normal_map,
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
    fn compiled_pbr_path_accepts_rgba16_source_maps_and_emits_complete_cacheable_set() {
        use image::{ImageBuffer, Rgba};
        use serde_json::json;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "terrain-texture-rgba16-compile-{}-{nonce}",
            process::id()
        ));
        let source_root = directory.join("source");
        let block_root = source_root.join("textures/block");
        let asset_root = directory.join("runtime-assets");
        fs::create_dir_all(&block_root).unwrap();

        let edge = 16_u32;
        let albedo_path = block_root.join("oak_planks_albedo_16bit_fixture.png");
        let normal_path = block_root.join("oak_planks_normal_16bit_fixture.png");
        let specular_path = block_root.join("oak_planks_specular_16bit_fixture.png");

        let albedo = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_fn(edge, edge, |x, y| {
            Rgba([
                (x * 8 * 257) as u16,
                (y * 8 * 257) as u16,
                200 * 257,
                u16::MAX,
            ])
        });
        albedo.save(&albedo_path).unwrap();

        let height_at = |x: f32, y: f32| {
            let tau = std::f32::consts::TAU;
            0.28 * (tau * x / edge as f32).sin() + 0.19 * (tau * y / edge as f32).cos()
        };
        let encode = |value: f32| {
            ((value * 0.5 + 0.5) * f32::from(u16::MAX))
                .round()
                .clamp(0.0, f32::from(u16::MAX)) as u16
        };
        let normal = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_fn(edge, edge, |x, y| {
            let x = x as f32;
            let y = y as f32;
            let dx = 0.5 * (height_at(x + 1.0, y) - height_at(x - 1.0, y));
            let dy = 0.5 * (height_at(x, y + 1.0) - height_at(x, y - 1.0));
            let length = (dx * dx + dy * dy + 1.0).sqrt();
            Rgba([
                encode(-dx / length),
                encode(-dy / length),
                encode(1.0 / length),
                u16::MAX,
            ])
        });
        normal.save(&normal_path).unwrap();

        let specular = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_fn(edge, edge, |x, y| {
            let smoothness = (56_000_u32 - x * 1_200) as u16;
            let metalness = (y * 3_500) as u16;
            Rgba([smoothness, metalness, 0, u16::MAX])
        });
        specular.save(&specular_path).unwrap();

        for path in [&albedo_path, &normal_path, &specular_path] {
            assert!(
                matches!(
                    image::open(path).unwrap(),
                    image::DynamicImage::ImageRgba16(_)
                ),
                "fixture must be stored as a native 16-bit RGBA PNG"
            );
        }

        let original_bytes = [
            fs::read(&albedo_path).unwrap(),
            fs::read(&normal_path).unwrap(),
            fs::read(&specular_path).unwrap(),
        ];
        let source_root = source_root.canonicalize().unwrap();
        let settings = json!({
            "albedo": "textures/block/oak_planks_albedo_16bit_fixture.png",
            "normal": "textures/block/oak_planks_normal_16bit_fixture.png",
            "specular": "textures/block/oak_planks_specular_16bit_fixture.png",
            "pbr_format": "old_pbr",
            "normal_map_y_flip": false,
            "parallax_depth_scale": 0.025,
            "parallax_relief_steps": 8
        });

        assert!(
            compile_block(
                "oak_planks_rgba16_fixture",
                &settings,
                &source_root,
                &asset_root
            )
            .unwrap(),
            "first compile should create the derived KTX2 product"
        );

        // The same loader used by compile_block must accept RGBA16 companions and
        // return the explicitly quantized 8-bit representation used by BC formats.
        let loaded_normal =
            load_optional_map(Some(&normal_path), "16-bit fixture normal", (edge, edge))
                .expect("the 16-bit normal PNG should be accepted by the offline compiler");
        let decoded_normal = image::open(&normal_path).unwrap().to_rgba8();
        assert_eq!(loaded_normal, decoded_normal);
        assert_eq!(loaded_normal.dimensions(), (edge, edge));

        let output = asset_root
            .join("textures")
            .join("compiled")
            .join("oak_planks_rgba16_fixture");
        let expected_outputs = [
            ("albedo", "albedo.ktx2", 146_u32, 5_u32),
            ("normal", "normal_rg.ktx2", 141_u32, 5_u32),
            ("depth", "depth.ktx2", 139_u32, 1_u32),
            (
                "metallic_roughness",
                "metallic_roughness_rg.ktx2",
                141_u32,
                5_u32,
            ),
        ];
        for (key, filename, vk_format, mip_levels) in expected_outputs {
            let output_path = output.join(filename);
            assert!(
                output_path.is_file(),
                "missing compiled runtime output {filename}"
            );
            assert_eq!(
                verify_ktx2(&output_path).unwrap(),
                (edge, edge, mip_levels, vk_format),
                "unexpected KTX2 encoding for {filename}"
            );
            let manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(output.join("manifest.json")).unwrap()).unwrap();
            assert_eq!(manifest["outputs"][key], filename);
        }

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(output.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["normal_compiled"], true);
        assert_eq!(manifest["specular_compiled"], true);
        assert_eq!(manifest["depth_source"], "normal-gradient reconstruction");
        assert_eq!(manifest["dimensions"], json!([edge, edge]));
        assert_eq!(
            manifest["source_fingerprints"]["albedo"],
            source_fingerprint(&albedo_path).unwrap()
        );
        assert_eq!(
            manifest["source_fingerprints"]["normal"],
            source_fingerprint(&normal_path).unwrap()
        );
        assert_eq!(
            manifest["source_fingerprints"]["specular"],
            source_fingerprint(&specular_path).unwrap()
        );

        assert_eq!(fs::read(&albedo_path).unwrap(), original_bytes[0]);
        assert_eq!(fs::read(&normal_path).unwrap(), original_bytes[1]);
        assert_eq!(fs::read(&specular_path).unwrap(), original_bytes[2]);

        assert!(
            !compile_block(
                "oak_planks_rgba16_fixture",
                &settings,
                &source_root,
                &asset_root
            )
            .unwrap(),
            "identical source fingerprints/settings and verified outputs should hit the compiler cache"
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn face_variant_products_have_independent_manifests_fingerprints_and_cache_entries() {
        use image::Rgba;
        use serde_json::json;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            env::temp_dir().join(format!("terrain-texture-face-{}-{nonce}", process::id()));
        let source_root = directory.join("source");
        let block_root = source_root.join("textures/block");
        let asset_root = directory.join("runtime-assets");
        fs::create_dir_all(&block_root).unwrap();

        let albedo_path = block_root.join("grass_block_side_fixture.png");
        image::RgbaImage::from_fn(8, 8, |x, y| Rgba([(x * 21) as u8, (y * 19) as u8, 64, 255]))
            .save(&albedo_path)
            .unwrap();
        let source_bytes = fs::read(&albedo_path).unwrap();

        let block_settings = json!({
            "albedo": "textures/block/grass_block_top.png",
            "pbr_format": "old_pbr",
            "texture_scale_m": 1.0,
            "parallax_depth_scale": 0.055,
            "parallax_relief_steps": 12,
            "face_variants": {
                "side": {
                    "albedo": "textures/block/grass_block_side_fixture.png",
                    "normal": null,
                    "specular": null
                }
            }
        });
        let face_settings = &block_settings["face_variants"]["side"];
        let source_root = source_root.canonicalize().unwrap();

        assert!(
            compile_face_variant(
                "grass_block",
                "side",
                &block_settings,
                face_settings,
                &source_root,
                &asset_root
            )
            .unwrap(),
            "first face compile must create a separate product"
        );

        let output = asset_root.join("textures/compiled/grass_block/faces/side");
        let manifest: Value =
            serde_json::from_slice(&fs::read(output.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["block_id"], "grass_block");
        assert_eq!(manifest["face"], "side");
        assert_eq!(manifest["material_id"], "grass_block::side");
        assert_eq!(
            manifest["source"]["albedo"],
            "textures/block/grass_block_side_fixture.png"
        );
        assert_eq!(
            manifest["source_fingerprints"]["albedo"],
            source_fingerprint(&albedo_path).unwrap()
        );
        assert_eq!(
            manifest["texture_settings"]["block_texture_settings"],
            block_settings
        );
        assert_eq!(manifest["outputs"]["albedo"], "albedo.ktx2");
        assert_eq!(
            verify_ktx2(&output.join("albedo.ktx2")).unwrap(),
            (8, 8, 4, 146)
        );
        assert_eq!(fs::read(&albedo_path).unwrap(), source_bytes);

        assert!(
            !compile_face_variant(
                "grass_block",
                "side",
                &block_settings,
                face_settings,
                &source_root,
                &asset_root
            )
            .unwrap(),
            "matching source fingerprints/settings and verified face products must reuse the cache"
        );

        let changed_face = json!({
            "albedo": "textures/block/grass_block_side_fixture.png",
            "normal": null,
            "specular": "textures/block/missing_specular.png"
        });
        assert!(
            compile_face_variant(
                "grass_block",
                "side",
                &block_settings,
                &changed_face,
                &source_root,
                &asset_root
            )
            .unwrap(),
            "changing only the face map configuration invalidates its independent cache entry"
        );
        let changed_manifest: Value =
            serde_json::from_slice(&fs::read(output.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(changed_manifest["specular_compiled"], false);
        assert!(changed_manifest["source_fingerprints"]["specular"].is_null());
        assert_eq!(fs::read(&albedo_path).unwrap(), source_bytes);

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
    fn opaque_normal_alpha_reconstructs_non_flat_depth_from_tangent_gradients() {
        use image::Rgba;

        let edge = 64_u32;
        let tau = std::f32::consts::TAU;
        let height_at = |x: f32, y: f32| {
            0.28 * (tau * x / edge as f32).sin() + 0.19 * (tau * y / edge as f32).cos()
        };
        let normal = image::RgbaImage::from_fn(edge, edge, |x, y| {
            let x = x as f32;
            let y = y as f32;
            let dx = 0.5 * (height_at(x + 1.0, y) - height_at(x - 1.0, y));
            let dy = 0.5 * (height_at(x, y + 1.0) - height_at(x, y - 1.0));
            let length = (dx * dx + dy * dy + 1.0).sqrt();
            let encode = |value: f32| ((value * 0.5 + 0.5) * 255.0).round() as u8;
            Rgba([
                encode(-dx / length),
                encode(-dy / length),
                encode(1.0 / length),
                255,
            ])
        });

        let (depth, source) = depth_map_from_normal_map(&normal)
            .expect("the normal-gradient field should produce a depth map");
        assert_eq!(source, "normal-gradient reconstruction");
        let minimum = depth.pixels().map(|pixel| pixel[0]).min().unwrap();
        let maximum = depth.pixels().map(|pixel| pixel[0]).max().unwrap();
        assert!(
            maximum.saturating_sub(minimum) >= 150,
            "reconstructed depth range was only {minimum}..{maximum}"
        );
    }

    #[test]
    fn supplied_granite_normal_reconstructs_a_non_flat_depth_map() {
        use std::path::Path;

        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/textures/block/granite_n.png");
        let normal = image::open(&path)
            .unwrap_or_else(|error| panic!("could not load supplied Granite normal map: {error}"))
            .to_rgba8();
        let (depth, source) = depth_map_from_normal_map(&normal)
            .expect("supplied Granite normals should yield a usable height map");
        let minimum = depth.pixels().map(|pixel| pixel[0]).min().unwrap();
        let maximum = depth.pixels().map(|pixel| pixel[0]).max().unwrap();
        assert_eq!(source, "normal-gradient reconstruction");
        assert!(
            maximum.saturating_sub(minimum) >= 80,
            "Granite depth variation was too small: {minimum}..{maximum}"
        );
    }

    #[test]
    fn flat_normal_map_without_authored_height_disables_parallax_depth() {
        use image::Rgba;

        let normal = image::RgbaImage::from_pixel(16, 16, Rgba([128, 128, 255, 255]));
        assert!(depth_map_from_normal_map(&normal).is_none());
    }

    #[test]
    fn varying_authored_normal_alpha_remains_the_preferred_height_source() {
        use image::Rgba;

        let normal =
            image::RgbaImage::from_fn(8, 8, |x, y| Rgba([128, 128, 255, ((x + y) * 16) as u8]));
        let (depth, source) = depth_map_from_normal_map(&normal).unwrap();
        assert_eq!(source, "authored normal-alpha height");
        assert_eq!(depth.get_pixel(0, 0)[0], 255);
        assert_eq!(depth.get_pixel(7, 7)[0], 31);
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
