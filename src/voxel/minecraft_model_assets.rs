//! Filesystem-backed cache for registered custom Minecraft block models.
//!
//! This layer resolves model inheritance, per-face texture aliases, and namespaced PNG paths.
//! It emits immutable CPU batches with AssetServer-relative paths; GPU image/material ownership
//! remains in the runtime renderer. Unregistered catalogue candidates are never scanned.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};

use serde::Deserialize;

use super::{
    BlockStateRegistry, MAX_MINECRAFT_RESOURCE_ROOTS, MinecraftModelQuad,
    MinecraftResourcePackStack, ModelGeometry, NamespacedId,
};

/// Maximum size of the explicit local resource-pack root manifest.
pub const MAX_MINECRAFT_RESOURCE_PACK_CONFIG_BYTES: u64 = 64 * 1024;
const MINECRAFT_RESOURCE_PACK_CONFIG_FILE: &str = "minecraft_resource_packs.json";
const MINECRAFT_RESOURCE_PACK_CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourcePackConfig {
    schema_version: u32,
    namespace_roots: Vec<NamespaceRootConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NamespaceRootConfig {
    namespace: String,
    /// A relative directory beneath the active AssetServer root.
    path: PathBuf,
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedMinecraftNamespaceRoot {
    pub(crate) namespace: String,
    pub(crate) relative_path: PathBuf,
    pub(crate) canonical_path: PathBuf,
}

#[derive(Clone, Debug)]
pub(crate) struct LoadedMinecraftResourcePackStack {
    pub(crate) stack: MinecraftResourcePackStack,
    pub(crate) canonical_assets_root: PathBuf,
    pub(crate) roots: Vec<ResolvedMinecraftNamespaceRoot>,
}

/// Parse one canonical manifest and construct the exact ordered namespace stack shared by
/// source-blockstate and admitted-custom-model loading.
pub(crate) fn load_minecraft_resource_pack_stack(
    data_root: &Path,
    assets_root: &Path,
) -> Result<LoadedMinecraftResourcePackStack, String> {
    let canonical_assets_root = std::fs::canonicalize(assets_root).map_err(|error| {
        format!(
            "could not canonicalize active Minecraft model asset root '{}': {error}",
            assets_root.display()
        )
    })?;
    if !canonical_assets_root.is_dir() {
        return Err(format!(
            "active Minecraft model asset root '{}' is not a directory",
            canonical_assets_root.display()
        ));
    }

    let manifest_path = data_root.join(MINECRAFT_RESOURCE_PACK_CONFIG_FILE);
    let manifest_file = File::open(&manifest_path).map_err(|error| {
        format!(
            "could not open explicit Minecraft resource-pack manifest '{}': {error}",
            manifest_path.display()
        )
    })?;
    let mut manifest_bytes = Vec::new();
    manifest_file
        .take(MAX_MINECRAFT_RESOURCE_PACK_CONFIG_BYTES + 1)
        .read_to_end(&mut manifest_bytes)
        .map_err(|error| {
            format!(
                "could not read Minecraft resource-pack manifest '{}': {error}",
                manifest_path.display()
            )
        })?;
    if manifest_bytes.len() as u64 > MAX_MINECRAFT_RESOURCE_PACK_CONFIG_BYTES {
        return Err(format!(
            "Minecraft resource-pack manifest '{}' exceeds the {} byte limit",
            manifest_path.display(),
            MAX_MINECRAFT_RESOURCE_PACK_CONFIG_BYTES
        ));
    }
    let manifest_source = String::from_utf8(manifest_bytes).map_err(|error| {
        format!(
            "Minecraft resource-pack manifest '{}' is not valid UTF-8: {error}",
            manifest_path.display()
        )
    })?;
    let manifest: ResourcePackConfig = serde_json::from_str(&manifest_source).map_err(|error| {
        format!(
            "Minecraft resource-pack manifest '{}' is invalid: {error}",
            manifest_path.display()
        )
    })?;
    if manifest.schema_version != MINECRAFT_RESOURCE_PACK_CONFIG_SCHEMA_VERSION {
        return Err(format!(
            "unsupported Minecraft resource-pack manifest schema_version {}; supported version is {}",
            manifest.schema_version, MINECRAFT_RESOURCE_PACK_CONFIG_SCHEMA_VERSION
        ));
    }
    if manifest.namespace_roots.is_empty() {
        return Err("Minecraft resource-pack manifest must declare at least one namespace root when custom models are registered".to_owned());
    }
    if manifest.namespace_roots.len() > MAX_MINECRAFT_RESOURCE_ROOTS {
        return Err(format!(
            "Minecraft resource-pack manifest declares {} roots; maximum is {}",
            manifest.namespace_roots.len(),
            MAX_MINECRAFT_RESOURCE_ROOTS
        ));
    }

    let mut stack_roots = Vec::with_capacity(manifest.namespace_roots.len());
    let mut resolved_roots = Vec::with_capacity(manifest.namespace_roots.len());
    for entry in manifest.namespace_roots {
        NamespacedId::new(&entry.namespace, "resource_root").map_err(|error| {
            format!(
                "invalid Minecraft resource namespace '{}': {error}",
                entry.namespace
            )
        })?;
        validate_asset_relative_root(&entry.path)?;
        let unresolved = canonical_assets_root.join(&entry.path);
        let canonical_path = std::fs::canonicalize(&unresolved).map_err(|error| {
            format!(
                "could not canonicalize configured Minecraft namespace root '{}': {error}",
                unresolved.display()
            )
        })?;
        if !canonical_path.is_dir() || !canonical_path.starts_with(&canonical_assets_root) {
            return Err(format!(
                "configured Minecraft namespace root '{}' must be a directory beneath active AssetServer root '{}'",
                canonical_path.display(),
                canonical_assets_root.display()
            ));
        }
        stack_roots.push((entry.namespace.clone(), canonical_path.clone()));
        resolved_roots.push(ResolvedMinecraftNamespaceRoot {
            namespace: entry.namespace,
            relative_path: entry.path,
            canonical_path,
        });
    }

    let stack = MinecraftResourcePackStack::new_with_namespace_roots(stack_roots)?;
    Ok(LoadedMinecraftResourcePackStack {
        stack,
        canonical_assets_root,
        roots: resolved_roots,
    })
}

/// One face-texture batch after model inheritance and resource-path validation.
#[derive(Clone, Debug, PartialEq)]
pub struct CachedMinecraftModelMaterialBatch {
    pub texture_id: NamespacedId,
    /// Normalized path relative to RuntimeConfig.paths.assets_dir, for AssetServer::load.
    pub asset_path: String,
    pub quads: Vec<MinecraftModelQuad>,
}

/// Fully validated immutable model data for one registered root model ID.
#[derive(Clone, Debug, PartialEq)]
pub struct CachedMinecraftModel {
    pub material_batches: Vec<CachedMinecraftModelMaterialBatch>,
}

/// CPU-side custom model cache.
///
/// Only model IDs referenced by definitions already registered in BlockStateRegistry are loaded.
/// A failure is retained per model ID and never creates a partial model or guessed texture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MinecraftModelAssetCatalog {
    models: BTreeMap<NamespacedId, CachedMinecraftModel>,
    errors: BTreeMap<NamespacedId, String>,
}

impl MinecraftModelAssetCatalog {
    /// Loads the models referenced by the registered runtime catalogue.
    ///
    /// The explicit data-root manifest is required only when a registered definition actually
    /// references ModelGeometry::Custom. Namespace roots are priority ordered and must stay
    /// beneath the active AssetServer root.
    pub fn load(
        data_root: &Path,
        assets_root: &Path,
        registry: &BlockStateRegistry,
    ) -> Result<Self, String> {
        let model_ids = registered_custom_model_ids(registry);
        if model_ids.is_empty() {
            return Ok(Self::default());
        }

        let loaded_stack = load_minecraft_resource_pack_stack(data_root, assets_root)?;
        let canonical_assets_root = loaded_stack.canonical_assets_root;
        let resource_stack = loaded_stack.stack;
        let mut catalog = Self::default();
        for model_id in model_ids {
            match load_one_model(&resource_stack, &canonical_assets_root, &model_id) {
                Ok(model) => {
                    catalog.models.insert(model_id, model);
                }
                Err(error) => {
                    catalog.errors.insert(model_id, error);
                }
            }
        }
        Ok(catalog)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.errors.is_empty()
    }

    pub fn model(&self, id: &NamespacedId) -> Option<&CachedMinecraftModel> {
        self.models.get(id)
    }

    pub fn error(&self, id: &NamespacedId) -> Option<&str> {
        self.errors.get(id).map(String::as_str)
    }

    pub fn models(&self) -> impl Iterator<Item = (&NamespacedId, &CachedMinecraftModel)> {
        self.models.iter()
    }

    pub fn errors(&self) -> impl Iterator<Item = (&NamespacedId, &str)> {
        self.errors.iter().map(|(id, error)| (id, error.as_str()))
    }
}

/// Stable key shared by the runtime material cache and the chunk mesher.
pub fn minecraft_model_material_key(
    block_id: &NamespacedId,
    model_id: &NamespacedId,
    texture_id: &NamespacedId,
) -> String {
    format!("minecraft_model|{block_id}|{model_id}|{texture_id}")
}

fn registered_custom_model_ids(registry: &BlockStateRegistry) -> BTreeSet<NamespacedId> {
    let mut model_ids = BTreeSet::new();
    for definition in registry.definitions() {
        let capabilities = &definition.capabilities;
        for model in std::iter::once(&capabilities.model).chain(
            capabilities
                .model_variants
                .iter()
                .map(|variant| &variant.model),
        ) {
            if let ModelGeometry::Custom { model_id } = &model.geometry {
                model_ids.insert(model_id.clone());
            }
        }
    }
    model_ids
}

fn validate_asset_relative_root(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(format!(
            "Minecraft namespace root '{}' must be a non-empty relative path",
            path.display()
        ));
    }
    for component in path.components() {
        match component {
            Component::CurDir | Component::Normal(_) => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "Minecraft namespace root '{}' may not escape the active AssetServer root",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn load_one_model(
    resource_stack: &MinecraftResourcePackStack,
    assets_root: &Path,
    model_id: &NamespacedId,
) -> Result<CachedMinecraftModel, String> {
    let model_set = resource_stack.load_model_set(model_id)?;
    let resolved = model_set.resolve(model_id)?;
    let batches = resolved.emit_material_batches()?;
    if let Some(quad) = batches
        .iter()
        .flat_map(|batch| batch.quads.iter())
        .find(|quad| quad.tint_index.is_some())
    {
        return Err(format!(
            "Minecraft custom model '{model_id}' uses unsupported tint index {:?} at element {} {:?}; block-colour resolution is not available",
            quad.tint_index, quad.element_index, quad.face
        ));
    }
    if let Some(quad) = batches
        .iter()
        .flat_map(|batch| batch.quads.iter())
        .find(|quad| !quad.shade)
    {
        return Err(format!(
            "Minecraft custom model '{model_id}' has shade=false at element {} {:?}; per-face unshaded rendering is not available",
            quad.element_index, quad.face
        ));
    }
    if batches.is_empty() {
        return Err(format!(
            "Minecraft custom model '{model_id}' contains no renderable faces"
        ));
    }

    let mut material_batches = Vec::with_capacity(batches.len());
    for batch in batches {
        let path = resource_stack
            .resolve_texture_file(&batch.albedo_texture)?
            .ok_or_else(|| {
                format!(
                    "Minecraft custom model '{model_id}' references missing texture '{}'",
                    batch.albedo_texture
                )
            })?;
        if !path.starts_with(assets_root) {
            return Err(format!(
                "Minecraft texture '{}' resolves outside active AssetServer root '{}'",
                path.display(),
                assets_root.display()
            ));
        }
        let relative = path.strip_prefix(assets_root).map_err(|_| {
            format!(
                "Minecraft texture '{}' cannot be represented relative to AssetServer root '{}'",
                path.display(),
                assets_root.display()
            )
        })?;
        let mut asset_components = Vec::new();
        for component in relative.components() {
            let Component::Normal(component) = component else {
                return Err(format!(
                    "Minecraft texture '{}' has an unsafe AssetServer-relative path",
                    path.display()
                ));
            };
            let component = component.to_str().ok_or_else(|| {
                format!(
                    "Minecraft texture '{}' contains a non-UTF-8 AssetServer path component",
                    path.display()
                )
            })?;
            asset_components.push(component);
        }
        if asset_components.is_empty() {
            return Err(format!(
                "Minecraft texture '{}' resolves to the AssetServer root itself",
                path.display()
            ));
        }
        material_batches.push(CachedMinecraftModelMaterialBatch {
            texture_id: batch.albedo_texture,
            asset_path: asset_components.join("/"),
            quads: batch.quads,
        });
    }
    Ok(CachedMinecraftModel { material_batches })
}

#[cfg(test)]
mod tests {
    use super::{MinecraftModelAssetCatalog, minecraft_model_material_key};
    use crate::voxel::{BlockStateDefinition, BlockStateRegistry, ModelGeometry, NamespacedId};
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock must be after UNIX epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "voxel-model-assets-{}-{nonce}-{}",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).expect("temporary test directory must be created");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture_registry(model_id: &str) -> BlockStateRegistry {
        let mut definition = BlockStateDefinition::full_cube("minecraft:test_block")
            .expect("test block ID must be valid");
        definition.capabilities.model.geometry = ModelGeometry::Custom {
            model_id: NamespacedId::parse(model_id).expect("test model ID must be valid"),
        };
        let mut registry = BlockStateRegistry::new();
        registry
            .register(definition)
            .expect("test definition must register");
        registry
    }

    fn write_fixture(root: &Path, model_source: &str, textures: &[&str], root_path: &str) {
        let assets = root.join("assets");
        let data = root.join("data");
        fs::create_dir_all(assets.join("models/block")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("minecraft_resource_packs.json"),
            format!(
                r#"{{"schema_version":1,"namespace_roots":[{{"namespace":"minecraft","path":"{root_path}"}}]}}"#
            ),
        )
        .unwrap();
        fs::write(assets.join("models/block/test.json"), model_source).unwrap();
        for texture in textures {
            let path = assets.join("textures/block").join(format!("{texture}.png"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, []).unwrap();
        }
    }

    const TWO_TEXTURE_MODEL: &str = r##"{
        "textures": {
            "upper": "minecraft:block/leaf",
            "edge": "minecraft:block/stem"
        },
        "elements": [{
            "from": [0, 0, 0],
            "to": [16, 16, 16],
            "faces": {
                "up": {"texture": "#upper"},
                "north": {"texture": "#edge"}
            }
        }]
    }"##;

    #[test]
    fn registered_custom_models_resolve_all_namespaced_textures_to_asset_paths() {
        let directory = TestDirectory::new();
        write_fixture(directory.path(), TWO_TEXTURE_MODEL, &["leaf", "stem"], ".");
        let registry = fixture_registry("minecraft:block/test");
        let catalog = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap();
        let model = catalog
            .model(&NamespacedId::parse("minecraft:block/test").unwrap())
            .expect("registered model must be cached");
        assert_eq!(model.material_batches.len(), 2);
        assert_eq!(
            model.material_batches[0].asset_path,
            "textures/block/leaf.png"
        );
        assert_eq!(
            model.material_batches[1].asset_path,
            "textures/block/stem.png"
        );
        assert_eq!(
            model
                .material_batches
                .iter()
                .map(|batch| batch.quads.len())
                .sum::<usize>(),
            2
        );
        assert_eq!(
            minecraft_model_material_key(
                &NamespacedId::parse("minecraft:test_block").unwrap(),
                &NamespacedId::parse("minecraft:block/test").unwrap(),
                &NamespacedId::parse("minecraft:block/leaf").unwrap(),
            ),
            "minecraft_model|minecraft:test_block|minecraft:block/test|minecraft:block/leaf"
        );
    }

    #[test]
    fn missing_texture_rejects_the_whole_model_without_a_partial_batch() {
        let directory = TestDirectory::new();
        write_fixture(directory.path(), TWO_TEXTURE_MODEL, &["leaf"], ".");
        let registry = fixture_registry("minecraft:block/test");
        let catalog = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap();
        let id = NamespacedId::parse("minecraft:block/test").unwrap();
        assert!(catalog.model(&id).is_none());
        assert!(
            catalog
                .error(&id)
                .expect("model failure must be retained")
                .contains("missing texture")
        );
    }

    #[test]
    fn unresolved_texture_variables_reject_the_whole_model() {
        let directory = TestDirectory::new();
        let unresolved = r##"{
            "elements": [{
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "faces": {"up": {"texture": "#missing"}}
            }]
        }"##;
        write_fixture(directory.path(), unresolved, &[], ".");
        let registry = fixture_registry("minecraft:block/test");
        let catalog = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap();
        let id = NamespacedId::parse("minecraft:block/test").unwrap();
        assert!(catalog.model(&id).is_none());
        assert!(
            catalog
                .error(&id)
                .expect("unresolved texture failure must be retained")
                .contains("unresolved")
        );
    }

    #[test]
    fn faces_with_tint_indices_fail_closed_without_block_colour_resolution() {
        let directory = TestDirectory::new();
        let tinted = r##"{
            "textures": {"all": "minecraft:block/leaf"},
            "elements": [{
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "faces": {"up": {"texture": "#all", "tintindex": 0}}
            }]
        }"##;
        write_fixture(directory.path(), tinted, &["leaf"], ".");
        let registry = fixture_registry("minecraft:block/test");
        let catalog = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap();
        let id = NamespacedId::parse("minecraft:block/test").unwrap();
        assert!(catalog.model(&id).is_none());
        assert!(
            catalog
                .error(&id)
                .expect("tinted model failure must be retained")
                .contains("unsupported tint index")
        );
    }

    #[test]
    fn unshaded_elements_fail_closed_until_face_shading_is_supported() {
        let directory = TestDirectory::new();
        let unshaded = r##"{
            "textures": {"all": "minecraft:block/leaf"},
            "elements": [{
                "from": [0, 0, 0],
                "to": [16, 16, 16],
                "shade": false,
                "faces": {"up": {"texture": "#all"}}
            }]
        }"##;
        write_fixture(directory.path(), unshaded, &["leaf"], ".");
        let registry = fixture_registry("minecraft:block/test");
        let catalog = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap();
        let id = NamespacedId::parse("minecraft:block/test").unwrap();
        assert!(catalog.model(&id).is_none());
        assert!(
            catalog
                .error(&id)
                .expect("unshaded model failure must be retained")
                .contains("shade=false")
        );
    }

    #[test]
    fn no_registered_custom_models_requires_no_private_resource_manifest() {
        let directory = TestDirectory::new();
        let registry = BlockStateRegistry::new();
        let catalog = MinecraftModelAssetCatalog::load(
            &directory.path().join("missing-data"),
            &directory.path().join("missing-assets"),
            &registry,
        )
        .unwrap();
        assert!(catalog.is_empty());
    }

    #[test]
    fn resource_roots_cannot_escape_the_active_asset_server_root() {
        let directory = TestDirectory::new();
        write_fixture(
            directory.path(),
            TWO_TEXTURE_MODEL,
            &["leaf", "stem"],
            "../outside",
        );
        let registry = fixture_registry("minecraft:block/test");
        let error = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap_err();
        assert!(error.contains("may not escape"));
    }

    #[test]
    fn resource_pack_manifest_rejects_malformed_and_duplicate_json_fields() {
        let directory = TestDirectory::new();
        write_fixture(directory.path(), TWO_TEXTURE_MODEL, &["leaf", "stem"], ".");
        let registry = fixture_registry("minecraft:block/test");
        let manifest_path = directory.path().join("data/minecraft_resource_packs.json");

        fs::write(&manifest_path, b"{").unwrap();
        let malformed = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap_err();
        assert!(
            malformed.contains("manifest") && malformed.contains("invalid"),
            "{malformed}"
        );

        fs::write(
            &manifest_path,
            r#"{"schema_version":1,"schema_version":1,"namespace_roots":[{"namespace":"minecraft","path":"."}]}"#,
        )
        .unwrap();
        let duplicate = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap_err();
        assert!(duplicate.contains("duplicate field"), "{duplicate}");
    }

    #[test]
    fn resource_pack_manifest_rejects_duplicate_root_declarations() {
        let directory = TestDirectory::new();
        write_fixture(directory.path(), TWO_TEXTURE_MODEL, &["leaf", "stem"], ".");
        let registry = fixture_registry("minecraft:block/test");
        let manifest_path = directory.path().join("data/minecraft_resource_packs.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        let duplicate = manifest["namespace_roots"][0].clone();
        manifest["namespace_roots"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let error = MinecraftModelAssetCatalog::load(
            &directory.path().join("data"),
            &directory.path().join("assets"),
            &registry,
        )
        .unwrap_err();
        assert!(error.contains("repeats namespace root"), "{error}");
    }
}
