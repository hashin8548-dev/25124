use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::render_resource::{Extent3d, Face, TextureDimension, TextureFormat},
};

use crate::{
    config::{BlockDefinition, PbrTextureFormat, RuntimeConfig, schema::ProceduralAlphaShape},
    engine::AppMode,
    persistence::{PersistedBlockCell, PersistedTerrainExcavation, WorldStateFile},
    ui::MenuState,
};

const PARALLAX_DEPTH_BOOST: f32 = 1.15;

fn effective_parallax_depth_scale(configured: f32) -> f32 {
    configured * PARALLAX_DEPTH_BOOST
}

/// One indivisible placement mass. The amount is persisted independently of its rendered height.
#[derive(Clone, Debug)]
pub(crate) struct BlockParcel {
    pub block_id: String,
    pub mass_units: f64,
}

#[derive(Resource, Clone, Debug, Default)]
pub(crate) struct BlockWorld {
    world_id: String,
    active_block_id: String,
    columns: BTreeMap<(i64, i64), Vec<BlockParcel>>,
    /// Cumulative depth excavated below the procedural surface for each absolute grid column.
    excavation_depths: BTreeMap<(i64, i64), f32>,
    /// Conserved material removed from the world and available for later placement.
    inventory: BTreeMap<String, f64>,
}

impl BlockWorld {
    pub(crate) fn column(&self, x: i64, z: i64) -> Option<&[BlockParcel]> {
        self.columns.get(&(x, z)).map(Vec::as_slice)
    }

    pub(crate) fn to_persisted_cells(&self) -> Vec<PersistedBlockCell> {
        self.columns
            .iter()
            .flat_map(|(&(x, z), parcels)| {
                parcels.iter().map(move |parcel| PersistedBlockCell {
                    coordinate_xz: [x, z],
                    block_id: parcel.block_id.clone(),
                    mass_units: parcel.mass_units,
                })
            })
            .collect()
    }

    pub(crate) fn to_persisted_excavations(&self) -> Vec<PersistedTerrainExcavation> {
        self.excavation_depths
            .iter()
            .map(|(&(x, z), &depth_m)| PersistedTerrainExcavation {
                coordinate_xz: [x, z],
                depth_m,
            })
            .collect()
    }

    pub(crate) fn to_persisted_inventory(&self) -> BTreeMap<String, f64> {
        self.inventory.clone()
    }

    fn load_state(&mut self, world_id: &str, state: &WorldStateFile, config: &RuntimeConfig) {
        self.columns.clear();
        self.excavation_depths.clear();
        self.inventory = state
            .block_inventory
            .iter()
            .filter(|(id, mass)| {
                config.blocks.blocks.contains_key(*id) && mass.is_finite() && **mass > 0.0
            })
            .map(|(id, mass)| (id.clone(), *mass))
            .collect();
        for excavation in &state.block_excavations {
            self.excavation_depths.insert(
                (excavation.coordinate_xz[0], excavation.coordinate_xz[1]),
                excavation.depth_m,
            );
        }
        for cell in &state.block_cells {
            if !config.blocks.blocks.contains_key(&cell.block_id) {
                warn!(
                    "Ignoring saved terrain block '{}' because it is not in the active block catalog",
                    cell.block_id
                );
                continue;
            }
            let coordinate = (cell.coordinate_xz[0], cell.coordinate_xz[1]);
            self.columns
                .entry(coordinate)
                .or_default()
                .push(BlockParcel {
                    block_id: cell.block_id.clone(),
                    mass_units: cell.mass_units,
                });
        }
        self.world_id = world_id.to_owned();
        if !config.blocks.blocks.contains_key(&self.active_block_id) {
            self.active_block_id = config
                .blocks
                .selectable_block_id(0)
                .unwrap_or_default()
                .to_owned();
        }
    }

    fn push_parcel(&mut self, coordinate: (i64, i64), parcel: BlockParcel) {
        let column = self.columns.entry(coordinate).or_default();
        if let Some(top) = column
            .last_mut()
            .filter(|top| top.block_id == parcel.block_id)
        {
            top.mass_units += parcel.mass_units;
        } else {
            column.push(parcel);
        }
    }

    fn transfer_top_mass(
        &mut self,
        from: (i64, i64),
        to: (i64, i64),
        requested_mass_units: f64,
    ) -> bool {
        const MASS_EPSILON: f64 = 1.0e-12;

        if from == to || !requested_mass_units.is_finite() || requested_mass_units <= 0.0 {
            return false;
        }

        let moved = {
            let Some(column) = self.columns.get_mut(&from) else {
                return false;
            };
            let Some(top) = column.last_mut() else {
                return false;
            };
            let moved_mass_units = requested_mass_units.min(top.mass_units);
            if moved_mass_units <= MASS_EPSILON {
                return false;
            }

            top.mass_units -= moved_mass_units;
            let block_id = top.block_id.clone();
            if top.mass_units <= 0.0 {
                column.pop();
            }
            BlockParcel {
                block_id,
                mass_units: moved_mass_units,
            }
        };

        if self.columns.get(&from).is_some_and(Vec::is_empty) {
            self.columns.remove(&from);
        }
        self.push_parcel(to, moved);
        true
    }

    fn deposit(&mut self, coordinate: (i64, i64), definition: &BlockDefinition, block_id: &str) {
        let placement_mass = f64::from(definition.mass_per_placement);
        let available_mass = self.inventory.get(block_id).copied().unwrap_or(0.0);
        // Reuse returned material only when the inventory can fund a whole placement.
        // A partial inventory balance must not be silently consumed while also creating
        // a full placement from the player's external supply.
        if available_mass >= placement_mass {
            let remaining_inventory = available_mass - placement_mass;
            if remaining_inventory > 0.0 {
                self.inventory
                    .insert(block_id.to_owned(), remaining_inventory);
            } else {
                self.inventory.remove(block_id);
            }
        }
        self.push_parcel(
            coordinate,
            BlockParcel {
                block_id: block_id.to_owned(),
                mass_units: placement_mass,
            },
        );
    }

    fn add_to_inventory(&mut self, parcel: BlockParcel) {
        *self.inventory.entry(parcel.block_id).or_default() += parcel.mass_units;
    }

    fn remove_top(
        &mut self,
        coordinate: (i64, i64),
        catalog: &BTreeMap<String, BlockDefinition>,
    ) -> Option<BlockParcel> {
        const MASS_EPSILON: f64 = 1.0e-12;

        let (removed, column_is_empty) = {
            let parcels = self.columns.get_mut(&coordinate)?;
            let top = parcels.last_mut()?;
            let mass_per_placement = catalog
                .get(&top.block_id)
                .map_or(top.mass_units, |definition| {
                    f64::from(definition.mass_per_placement)
                });
            let removed_mass = mass_per_placement.min(top.mass_units);
            let block_id = top.block_id.clone();
            top.mass_units -= removed_mass;
            let mut removed_mass = removed_mass;

            if top.mass_units <= MASS_EPSILON {
                // Fold the sub-epsilon remainder into the removed parcel so it is not lost.
                removed_mass += top.mass_units;
                parcels.pop();
            }

            (
                BlockParcel {
                    block_id,
                    mass_units: removed_mass,
                },
                parcels.is_empty(),
            )
        };

        if column_is_empty {
            self.columns.remove(&coordinate);
        }
        Some(removed)
    }
}

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BlockUpdateSet;

#[derive(Resource, Default)]
pub(crate) struct BlockMaterials {
    pub(crate) materials: BTreeMap<String, Handle<StandardMaterial>>,
    /// Candidate/block material failures are terminal and never replaced by a procedural map.
    pub(crate) failures: BTreeMap<String, String>,
    ready: bool,
}

impl BlockMaterials {
    pub(crate) fn is_ready(&self) -> bool {
        self.ready
    }
}

#[derive(Clone)]
struct SourceTextureHandles {
    albedo: Handle<Image>,
    normal: Option<Handle<Image>>,
    specular: Option<Handle<Image>>,
    occlusion: Option<Handle<Image>>,
}

#[derive(Clone)]
struct CompiledTextureHandles {
    albedo: Handle<Image>,
    normal: Option<Handle<Image>>,
    depth: Option<Handle<Image>>,
    metallic_roughness: Option<Handle<Image>>,
    emissive: Option<Handle<Image>>,
}

#[derive(Clone)]
enum BlockTextureHandles {
    Compiled(CompiledTextureHandles),
    Source(SourceTextureHandles),
}

#[derive(Resource, Default)]
pub(crate) struct PendingBlockTextures {
    sources: BTreeMap<String, BlockTextureHandles>,
    face_sources: BTreeMap<String, BlockTextureHandles>,
    failures: BTreeMap<String, String>,
    started: bool,
    completed: bool,
}

/// Registers the exact texture-loading startup path used by BlockPlugin.
///
/// Offscreen material fixtures use this narrow seam with a filtered RuntimeConfig; they still
/// pass through AssetServer, the production completion system, and compiled_standard_material.
pub(crate) fn register_block_material_texture_loading(app: &mut App) {
    app.init_resource::<BlockMaterials>()
        .init_resource::<PendingBlockTextures>()
        .add_systems(Startup, begin_texture_loads);
}

pub struct BlockPlugin;

impl Plugin for BlockPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BlockWorld>();
        register_block_material_texture_loading(app);
        app.add_systems(
            Update,
            (
                sync_block_world,
                complete_texture_loads,
                choose_active_block,
            )
                .chain()
                .after(crate::camera::CameraUpdateSet)
                .after(crate::world::ChunkStreamingUpdateSet)
                .in_set(BlockUpdateSet),
        );
    }
}

fn begin_texture_loads(
    config: Res<RuntimeConfig>,
    asset_server: Res<AssetServer>,
    mut pending: ResMut<PendingBlockTextures>,
) {
    for (id, definition) in &config.blocks.blocks {
        let compiled_root = config
            .paths
            .assets_dir
            .join("textures")
            .join("compiled")
            .join(id);

        let handles = match resolve_compiled_texture_paths(
            &compiled_root,
            id,
            None,
            definition.textures.normal.is_some(),
            definition.textures.specular.is_some(),
        ) {
            Ok(Some(paths)) => Some(BlockTextureHandles::Compiled(compiled_texture_handles(
                &asset_server,
                id,
                None,
                &paths,
            ))),
            Ok(None) => Some(BlockTextureHandles::Source(load_source_texture_handles(
                &asset_server,
                &definition.textures.albedo,
                definition.textures.normal.as_deref(),
                definition.textures.specular.as_deref(),
                definition.textures.occlusion.as_deref(),
            ))),
            Err(error) => {
                // A present invalid manifest is terminal. Do not enqueue source-PNG handles:
                // complete_texture_loads has a shared readiness barrier, so unused fallback
                // loads would delay every otherwise-valid block material.
                pending.failures.insert(id.clone(), error);
                None
            }
        };
        if let Some(handles) = handles {
            pending.sources.insert(id.clone(), handles);
        }

        for (face, variant) in &definition.textures.face_variants {
            let key = format!("{id}::{face}");
            let face_root = compiled_root.join("faces").join(face);
            let handles =
                match resolve_compiled_texture_paths(
                    &face_root,
                    id,
                    Some(face),
                    variant.normal.is_some(),
                    variant.specular.is_some(),
                ) {
                    Ok(Some(paths)) => Some(BlockTextureHandles::Compiled(
                        compiled_texture_handles(&asset_server, id, Some(face), &paths),
                    )),
                    Ok(None) => Some(BlockTextureHandles::Source(load_source_texture_handles(
                        &asset_server,
                        &variant.albedo,
                        variant.normal.as_deref(),
                        variant.specular.as_deref(),
                        None,
                    ))),
                    Err(error) => {
                        pending.failures.insert(key.clone(), error);
                        None
                    }
                };
            if let Some(handles) = handles {
                pending.face_sources.insert(key, handles);
            }
        }
    }
    pending.started = true;
}

/// Resolves manifest-relative KTX2 paths inside one product directory. No PNG fallback is
/// allowed once a manifest exists: a malformed or incomplete product is a terminal loader error.
fn resolve_compiled_texture_paths(
    product_root: &Path,
    block_id: &str,
    face: Option<&str>,
    normal_required: bool,
    specular_required: bool,
) -> Result<Option<BTreeMap<String, PathBuf>>, String> {
    let manifest_path = product_root.join("manifest.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }

    let bytes = fs::read(&manifest_path).map_err(|error| {
        format!(
            "compiled material '{block_id}{}' manifest could not be read: {error}",
            face.map(|face| format!("::{face}")).unwrap_or_default()
        )
    })?;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "compiled material '{block_id}{}' manifest is invalid JSON: {error}",
            face.map(|face| format!("::{face}")).unwrap_or_default()
        )
    })?;
    let label = face
        .map(|face| format!("{block_id}::{face}"))
        .unwrap_or_else(|| block_id.to_owned());

    if manifest
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(1)
    {
        return Err(format!(
            "compiled material '{label}' has an unsupported manifest schema"
        ));
    }
    if manifest.get("block_id").and_then(serde_json::Value::as_str) != Some(block_id) {
        return Err(format!(
            "compiled material '{label}' manifest identifies a different block"
        ));
    }
    let manifest_face = manifest.get("face").and_then(serde_json::Value::as_str);
    if manifest_face != face {
        return Err(format!(
            "compiled material '{label}' manifest face identity does not match its product path"
        ));
    }
    let dimensions = manifest
        .get("dimensions")
        .and_then(serde_json::Value::as_array)
        .filter(|dimensions| {
            dimensions.len() == 2
                && dimensions
                    .iter()
                    .all(|value| value.as_u64().is_some_and(|v| v > 0))
        })
        .ok_or_else(|| format!("compiled material '{label}' manifest dimensions are invalid"))?;
    let _dimensions = (dimensions[0].as_u64(), dimensions[1].as_u64());

    let outputs = manifest
        .get("outputs")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| format!("compiled material '{label}' manifest has no outputs object"))?;
    if !outputs.contains_key("albedo") {
        return Err(format!(
            "compiled material '{label}' manifest is missing required albedo output"
        ));
    }
    if normal_required
        && (manifest
            .get("normal_compiled")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            || !outputs.contains_key("normal")
            || !outputs.contains_key("depth"))
    {
        return Err(format!(
            "compiled material '{label}' is missing a configured normal/depth product"
        ));
    }
    if specular_required
        && (manifest
            .get("specular_compiled")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            || !outputs.contains_key("metallic_roughness"))
    {
        return Err(format!(
            "compiled material '{label}' is missing a configured metallic/roughness product"
        ));
    }

    let canonical_root = product_root.canonicalize().map_err(|error| {
        format!("compiled material '{label}' directory is unavailable: {error}")
    })?;
    let mut resolved = BTreeMap::new();
    for (role, output) in outputs {
        if !matches!(
            role.as_str(),
            "albedo" | "normal" | "depth" | "metallic_roughness" | "emissive"
        ) {
            return Err(format!(
                "compiled material '{label}' manifest contains unsupported output role '{role}'"
            ));
        }
        let relative = output.as_str().ok_or_else(|| {
            format!("compiled material '{label}' output '{role}' is not a path string")
        })?;
        let relative_path = Path::new(relative);
        if relative.is_empty()
            || relative.contains(':')
            || relative_path.is_absolute()
            || relative_path
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
            || relative_path
                .extension()
                .and_then(|extension| extension.to_str())
                != Some("ktx2")
        {
            return Err(format!(
                "compiled material '{label}' output '{role}' has an unsafe or non-KTX2 path"
            ));
        }
        let output_path = product_root.join(relative_path);
        let canonical_output = output_path.canonicalize().map_err(|error| {
            format!("compiled material '{label}' output '{role}' is missing: {error}")
        })?;
        if !canonical_output.starts_with(&canonical_root) || !canonical_output.is_file() {
            return Err(format!(
                "compiled material '{label}' output '{role}' escapes its product directory"
            ));
        }
        resolved.insert(role.clone(), relative_path.to_path_buf());
    }

    Ok(Some(resolved))
}

fn compiled_texture_handles(
    asset_server: &AssetServer,
    block_id: &str,
    face: Option<&str>,
    outputs: &BTreeMap<String, PathBuf>,
) -> CompiledTextureHandles {
    let mut product_root = PathBuf::from("textures").join("compiled").join(block_id);
    if let Some(face) = face {
        product_root.push("faces");
        product_root.push(face);
    }
    let load = |role: &str| {
        outputs.get(role).map(|relative| {
            let path = product_root.join(relative);
            asset_server.load(path.to_string_lossy().replace('\\', "/"))
        })
    };
    CompiledTextureHandles {
        albedo: load("albedo").expect("manifest resolver requires albedo"),
        normal: load("normal"),
        depth: load("depth"),
        metallic_roughness: load("metallic_roughness"),
        emissive: load("emissive"),
    }
}

fn load_source_texture_handles(
    asset_server: &AssetServer,
    albedo_path: &str,
    normal_path: Option<&str>,
    specular_path: Option<&str>,
    occlusion_path: Option<&str>,
) -> SourceTextureHandles {
    let load_srgb = |path: &str| {
        asset_server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.is_srgb = true;
                settings.asset_usage =
                    RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
            })
            .load(path.to_owned())
    };
    let load_linear = |path: &str| {
        asset_server
            .load_builder()
            .with_settings(|settings: &mut ImageLoaderSettings| {
                settings.is_srgb = false;
                settings.asset_usage =
                    RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
            })
            .load(path.to_owned())
    };
    SourceTextureHandles {
        albedo: load_srgb(albedo_path),
        normal: normal_path.map(load_linear),
        specular: specular_path.map(load_linear),
        occlusion: occlusion_path.map(load_linear),
    }
}

fn sync_block_world(
    config: Res<RuntimeConfig>,
    save: Res<WorldStateFile>,
    mut world: ResMut<BlockWorld>,
    mut performance_timer: crate::performance::SystemTimer<'_, '_>,
) {
    let _performance_timer = performance_timer.start("blocks.sync_block_world");

    // Settings edits also mark RuntimeConfig changed; only a world switch or save-resource
    // replacement should reload the persisted block snapshot and discard no live edits.
    if world.world_id != config.world.id {
        world.load_state(&config.world.id, &save, &config);
    }
}

pub(crate) fn complete_texture_loads(
    config: Res<RuntimeConfig>,
    asset_server: Res<AssetServer>,
    mut image_assets: ResMut<Assets<Image>>,
    mut standard_materials: ResMut<Assets<StandardMaterial>>,
    mut pending: ResMut<PendingBlockTextures>,
    mut output: ResMut<BlockMaterials>,
) {
    if !pending.started || pending.completed {
        return;
    }

    let mut waiting_for_assets = false;
    let mut dependency_failures = BTreeMap::<String, String>::new();
    let mut inspect_image = |block_id: &str, role: &str, handle: &Handle<Image>| match asset_server
        .load_state(handle.id())
    {
        bevy::asset::LoadState::Failed(error) => {
            dependency_failures.insert(
                block_id.to_owned(),
                format!("{role} asset load failed: {error}"),
            );
        }
        bevy::asset::LoadState::Loaded => {
            match asset_server.recursive_dependency_load_state(handle.id()) {
                bevy::asset::RecursiveDependencyLoadState::Loaded => {}
                bevy::asset::RecursiveDependencyLoadState::Failed(error) => {
                    dependency_failures.insert(
                        block_id.to_owned(),
                        format!("{role} dependency load failed: {error}"),
                    );
                }
                _ => waiting_for_assets = true,
            }
        }
        _ => waiting_for_assets = true,
    };

    for (id, handles) in &pending.sources {
        match handles {
            BlockTextureHandles::Compiled(handles) => {
                inspect_image(id, "albedo", &handles.albedo);
                if let Some(handle) = &handles.normal {
                    inspect_image(id, "normal", handle);
                }
                if let Some(handle) = &handles.depth {
                    inspect_image(id, "depth", handle);
                }
                if let Some(handle) = &handles.metallic_roughness {
                    inspect_image(id, "metallic/roughness", handle);
                }
                if let Some(handle) = &handles.emissive {
                    inspect_image(id, "emissive", handle);
                }
            }
            BlockTextureHandles::Source(handles) => {
                inspect_image(id, "albedo", &handles.albedo);
                if let Some(handle) = &handles.normal {
                    inspect_image(id, "normal", handle);
                }
                if let Some(handle) = &handles.specular {
                    inspect_image(id, "specular", handle);
                }
                if let Some(handle) = &handles.occlusion {
                    inspect_image(id, "occlusion", handle);
                }
            }
        }
    }
    for (key, handles) in &pending.face_sources {
        match handles {
            BlockTextureHandles::Compiled(handles) => {
                inspect_image(key, "face albedo", &handles.albedo);
                if let Some(handle) = &handles.normal {
                    inspect_image(key, "face normal", handle);
                }
                if let Some(handle) = &handles.depth {
                    inspect_image(key, "face depth", handle);
                }
                if let Some(handle) = &handles.metallic_roughness {
                    inspect_image(key, "face metallic/roughness", handle);
                }
                if let Some(handle) = &handles.emissive {
                    inspect_image(key, "face emissive", handle);
                }
            }
            BlockTextureHandles::Source(handles) => {
                inspect_image(key, "face albedo", &handles.albedo);
                if let Some(handle) = &handles.normal {
                    inspect_image(key, "face normal", handle);
                }
                if let Some(handle) = &handles.specular {
                    inspect_image(key, "face specular", handle);
                }
            }
        }
    }
    drop(inspect_image);
    if waiting_for_assets {
        return;
    }
    output.failures.extend(pending.failures.clone());
    for (id, error) in dependency_failures {
        let compiled_product = pending
            .sources
            .get(&id)
            .or_else(|| pending.face_sources.get(&id))
            .is_some_and(|handles| matches!(handles, BlockTextureHandles::Compiled(_)));
        if compiled_product {
            output.failures.insert(id, error);
        } else {
            // Preserve the existing source-PNG fallback/degradation policy. Strict fail-closed
            // semantics apply to compiled production sets whose manifest promises these maps.
            warn!("Source texture dependency for '{id}' failed: {error}");
        }
    }

    for (id, definition) in &config.blocks.blocks {
        if output.failures.contains_key(id) {
            warn!(
                "Block '{id}' compiled material rejected without procedural fallback: {}",
                output.failures.get(id).expect("failure was just checked")
            );
            continue;
        }
        let Some(handles) = pending.sources.get(id) else {
            continue;
        };
        if let BlockTextureHandles::Compiled(handles) = handles {
            match compiled_standard_material(
                id,
                definition,
                handles,
                definition.textures.normal.is_some(),
                definition.textures.specular.is_some(),
                &mut image_assets,
                &mut standard_materials,
            ) {
                Ok(material) => {
                    output.materials.insert(id.clone(), material);
                }
                Err(error) => {
                    warn!(
                        "Block '{id}' compiled material rejected without procedural fallback: {error}"
                    );
                    output.failures.insert(id.clone(), error);
                }
            }
            continue;
        }
        let BlockTextureHandles::Source(handles) = handles else {
            unreachable!("compiled texture handles were handled above");
        };
        {
            let Some(mut albedo) = image_assets.get_mut(&handles.albedo) else {
                warn!("Block '{id}' albedo texture could not be loaded; using fallback PBR");
                continue;
            };
            if !prepare_srgb_albedo_mip_chain(&mut albedo) {
                warn!(
                    "Block '{id}' albedo texture is not a supported single-layer RGBA8/RGBA16 source; using the terrain sampler without generated mipmaps"
                );
                albedo.sampler = terrain_texture_sampler();
            }
        }

        let Some((width, height, albedo_mip_levels, albedo_format)) =
            image_assets.get(&handles.albedo).map(|albedo| {
                (
                    albedo.texture_descriptor.size.width,
                    albedo.texture_descriptor.size.height,
                    albedo.texture_descriptor.mip_level_count,
                    albedo.texture_descriptor.format,
                )
            })
        else {
            warn!("Block '{id}' authored albedo disappeared during material setup");
            continue;
        };
        let normal_source_info = loaded_texture_info(&image_assets, handles.normal.as_ref());
        let specular_source_info = loaded_texture_info(&image_assets, handles.specular.as_ref());
        let occlusion_source_info = loaded_texture_info(&image_assets, handles.occlusion.as_ref());
        let normal_bytes = source_rgba8_map(
            &image_assets,
            handles.normal.as_ref(),
            (width, height),
            id,
            "normal/height",
        );
        let specular_bytes = source_rgba8_map(
            &image_assets,
            handles.specular.as_ref(),
            (width, height),
            id,
            "specular",
        );

        let (decoded_normal, decoded_specular) = match definition.textures.pbr_format {
            PbrTextureFormat::OldPbr => (
                normal_bytes.as_deref().and_then(decode_old_pbr_normal_map),
                specular_bytes
                    .as_deref()
                    .and_then(decode_old_pbr_specular_map),
            ),
            PbrTextureFormat::LabPbr => {
                warn!(
                    "Block '{id}' declares LabPBR, which is not yet supported; authored albedo is retained and unsupported PBR maps are omitted"
                );
                (None, None)
            }
        };

        let extent = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
        let normal_map = decoded_normal.as_ref().map(|decoded| {
            image_assets.add(image_with_rgba8_mip_chain(
                extent,
                decoded.normal.clone(),
                TextureFormat::Rgba8Unorm,
                MipSemantic::TangentNormal,
                usage,
            ))
        });
        let depth_map = decoded_normal.as_ref().map(|decoded| {
            image_assets.add(image_with_r8_depth(extent, decoded.depth.clone(), usage))
        });
        let metallic_roughness_map = decoded_specular.as_ref().map(|decoded| {
            image_assets.add(image_with_rgba8_mip_chain(
                extent,
                decoded.metallic_roughness.clone(),
                TextureFormat::Rgba8Unorm,
                MipSemantic::Linear,
                usage,
            ))
        });
        let emissive_map = decoded_specular.as_ref().and_then(|decoded| {
            decoded
                .emissive
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3].iter().any(|channel| *channel != 0))
                .then(|| {
                    image_assets.add(image_with_rgba8_mip_chain(
                        extent,
                        decoded.emissive.clone(),
                        TextureFormat::Rgba8Unorm,
                        MipSemantic::Linear,
                        usage,
                    ))
                })
        });

        let occlusion_map = handles.occlusion.as_ref().and_then(|handle| {
            let image = image_assets.get(handle)?;
            if image.texture_descriptor.format != TextureFormat::Rgba8Unorm
                || image.texture_descriptor.size.width != width
                || image.texture_descriptor.size.height != height
            {
                warn!(
                    "Block '{id}' occlusion map must be a matching linear RGBA8 image; omitting AO"
                );
                return None;
            }
            let bytes = image.data.clone()?;
            if bytes.len() != width as usize * height as usize * 4 {
                warn!("Block '{id}' occlusion map has an invalid byte count; omitting AO");
                return None;
            }
            Some(image_assets.add(image_with_rgba8_mip_chain(
                extent,
                bytes,
                TextureFormat::Rgba8Unorm,
                MipSemantic::Linear,
                usage,
            )))
        });

        let has_depth = depth_map.is_some();
        let has_metallic_roughness = metallic_roughness_map.is_some();
        let has_emissive = emissive_map.is_some();
        let has_occlusion = occlusion_map.is_some();
        let material = standard_materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(handles.albedo.clone()),
            alpha_mode: definition.textures.alpha_cutoff.map_or(
                bevy::prelude::AlphaMode::Opaque,
                bevy::prelude::AlphaMode::Mask,
            ),
            double_sided: definition.textures.alpha_cutoff.is_some(),
            cull_mode: if definition.textures.alpha_cutoff.is_some() {
                None
            } else {
                Some(Face::Back)
            },
            normal_map_texture: normal_map,
            flip_normal_map_y: definition.textures.normal_map_y_flip,
            metallic_roughness_texture: metallic_roughness_map,
            emissive: if has_emissive {
                bevy::color::LinearRgba::WHITE
            } else {
                bevy::color::LinearRgba::BLACK
            },
            emissive_texture: emissive_map,
            occlusion_texture: occlusion_map,
            metallic: if has_metallic_roughness { 1.0 } else { 0.0 },
            perceptual_roughness: 1.0,
            reflectance: 0.5,
            depth_map,
            parallax_depth_scale: effective_parallax_depth_scale(
                definition.textures.parallax_depth_scale,
            ),
            parallax_mapping_method: if has_depth {
                ParallaxMappingMethod::Relief {
                    max_steps: definition.textures.parallax_relief_steps,
                }
            } else {
                ParallaxMappingMethod::default()
            },
            max_parallax_layer_count: definition.textures.parallax_layers,
            ..default()
        });

        info!(
            "Block '{id}' source albedo='{}' ({}x{}, {:?}, {} mip levels); normal/height='{}' loaded={} image={:?} flip_y={}; specular='{}' loaded={} image={:?}; emissive={}, occlusion='{}' loaded={} image={:?}; Relief parallax={} (depth={:.3}, steps={})",
            definition.textures.albedo,
            width,
            height,
            albedo_format,
            albedo_mip_levels,
            definition
                .textures
                .normal
                .as_deref()
                .unwrap_or("<not configured>"),
            decoded_normal.is_some(),
            normal_source_info,
            definition.textures.normal_map_y_flip,
            definition
                .textures
                .specular
                .as_deref()
                .unwrap_or("<not configured>"),
            has_metallic_roughness,
            specular_source_info,
            has_emissive,
            definition
                .textures
                .occlusion
                .as_deref()
                .unwrap_or("<not configured>"),
            has_occlusion,
            occlusion_source_info,
            has_depth,
            effective_parallax_depth_scale(definition.textures.parallax_depth_scale),
            definition.textures.parallax_relief_steps
        );
        output.materials.insert(id.clone(), material);
    }

    for (id, definition) in &config.blocks.blocks {
        if output.materials.contains_key(id) || output.failures.contains_key(id) {
            continue;
        }
        warn!(
            "Block '{id}' is using a fallback PBR material because its authored texture set is unavailable or unsupported"
        );
        let material = procedural_fallback_material(
            id,
            definition,
            &mut image_assets,
            &mut standard_materials,
        );
        output.materials.insert(id.clone(), material);
    }

    for (key, handles) in &pending.face_sources {
        let Some((block_id, face)) = key.split_once("::") else {
            continue;
        };
        let Some(definition) = config.blocks.blocks.get(block_id) else {
            continue;
        };
        let Some(face_definition) = definition.textures.face_variants.get(face) else {
            continue;
        };

        let material = match handles {
            BlockTextureHandles::Compiled(handles) => {
                match compiled_standard_material(
                    block_id,
                    definition,
                    handles,
                    face_definition.normal.is_some(),
                    face_definition.specular.is_some(),
                    &mut image_assets,
                    &mut standard_materials,
                ) {
                    Ok(material) => Some(material),
                    Err(error) => {
                        output.failures.insert(key.clone(), error.clone());
                        warn!(
                            "Block '{block_id}' {face} compiled face material rejected without PNG fallback: {error}"
                        );
                        None
                    }
                }
            }
            BlockTextureHandles::Source(handles) => {
                let material = source_face_standard_material(
                    block_id,
                    face,
                    definition,
                    handles,
                    &mut image_assets,
                    &mut standard_materials,
                );
                if material.is_none() {
                    let error = format!(
                        "Block '{block_id}' {face} face albedo is unavailable; no other face material was substituted"
                    );
                    warn!("{error}");
                    output.failures.insert(key.clone(), error);
                }
                material
            }
        };
        if let Some(material) = material {
            output.materials.insert(key.clone(), material);
        }
    }

    // Generic placeability fallbacks use a dedicated diagnostic material. It is not borrowed
    // from any source block and cannot be mistaken for an admitted Minecraft texture.
    const UNRESOLVED_VOXEL_BLOCK_MATERIAL: &str = "__unresolved_voxel_block";
    if !output.materials.contains_key(UNRESOLVED_VOXEL_BLOCK_MATERIAL) {
        // Generic placeability fallbacks deliberately reuse the project's existing Dirt
        // StandardMaterial handle. This guarantees the same owner-authored PBR pipeline and
        // avoids substituting arbitrary vanilla/source textures for blocks without mappings.
        if let Some(dirt_material) = output.materials.get("dirt").cloned() {
            output.materials.insert(
                UNRESOLVED_VOXEL_BLOCK_MATERIAL.to_owned(),
                dirt_material,
            );
        } else {
            output.failures.insert(
                UNRESOLVED_VOXEL_BLOCK_MATERIAL.to_owned(),
                "the existing Dirt PBR material is required for generic voxel placement fallbacks".to_owned(),
            );
        }
    }

    // Release source companion handles after their channel data has been converted. The
    // StandardMaterial keeps only the derived GPU inputs; retaining the originals wastes CPU RAM.
    pending.sources.clear();
    pending.face_sources.clear();
    output.ready = true;
    pending.completed = true;
    info!(
        "Loaded {} terrain block PBR material sets",
        output.materials.len()
    );
}

fn source_rgba8_map(
    image_assets: &Assets<Image>,
    handle: Option<&Handle<Image>>,
    expected_dimensions: (u32, u32),
    block_id: &str,
    map_name: &str,
) -> Option<Vec<u8>> {
    let Some(handle) = handle else {
        warn!(
            "Block '{block_id}' has no authored {map_name} map configured; that material input is omitted"
        );
        return None;
    };
    let Some(image) = image_assets.get(handle) else {
        warn!(
            "Block '{block_id}' authored {map_name} map could not be loaded; that material input is omitted"
        );
        return None;
    };
    if image.texture_descriptor.dimension != TextureDimension::D2
        || image.texture_descriptor.size.width != expected_dimensions.0
        || image.texture_descriptor.size.height != expected_dimensions.1
        || image.texture_descriptor.size.depth_or_array_layers != 1
        || image.texture_descriptor.mip_level_count != 1
    {
        warn!(
            "Block '{block_id}' authored {map_name} map must be a matching single-layer {}x{} 2D image; that material input is omitted",
            expected_dimensions.0, expected_dimensions.1
        );
        return None;
    }

    let expected_pixels =
        (expected_dimensions.0 as usize).checked_mul(expected_dimensions.1 as usize)?;
    let expected_rgba8_bytes = expected_pixels.checked_mul(4)?;
    let expected_rgba16_bytes = expected_pixels.checked_mul(8)?;
    let Some(bytes) = image.data.as_ref() else {
        warn!(
            "Block '{block_id}' authored {map_name} map has no CPU-readable image data; that material input is omitted"
        );
        return None;
    };

    match image.texture_descriptor.format {
        TextureFormat::Rgba8Unorm if bytes.len() == expected_rgba8_bytes => Some(bytes.clone()),
        TextureFormat::Rgba16Unorm if bytes.len() == expected_rgba16_bytes => {
            info!(
                "Block '{block_id}' authored {map_name} map uses RGBA16 UNORM; quantizing to RGBA8 at the renderer's semantic-buffer boundary"
            );
            crate::texture_utils::rgba16_unorm_bytes_to_rgba8(bytes)
        }
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba16Unorm => {
            warn!(
                "Block '{block_id}' authored {map_name} map has an invalid RGBA byte count; that material input is omitted"
            );
            None
        }
        _ => {
            warn!(
                "Block '{block_id}' authored {map_name} map must be linear RGBA8 or RGBA16 UNORM; that material input is omitted"
            );
            None
        }
    }
}

fn source_face_standard_material(
    block_id: &str,
    face: &str,
    definition: &BlockDefinition,
    handles: &SourceTextureHandles,
    image_assets: &mut Assets<Image>,
    standard_materials: &mut Assets<StandardMaterial>,
) -> Option<Handle<StandardMaterial>> {
    {
        let mut albedo = image_assets.get_mut(&handles.albedo)?;
        if !prepare_srgb_albedo_mip_chain(&mut albedo) {
            warn!(
                "Block '{block_id}' {face} face albedo is not a supported single-layer RGBA8/RGBA16 source; retaining authored image without generated mipmaps"
            );
            albedo.sampler = terrain_texture_sampler();
        }
    }
    let (width, height) = image_assets.get(&handles.albedo).map(|image| {
        (
            image.texture_descriptor.size.width,
            image.texture_descriptor.size.height,
        )
    })?;
    let dimensions = (width, height);
    let normal_bytes = source_rgba8_map(
        image_assets,
        handles.normal.as_ref(),
        dimensions,
        block_id,
        &format!("{face} face normal/height"),
    );
    let specular_bytes = source_rgba8_map(
        image_assets,
        handles.specular.as_ref(),
        dimensions,
        block_id,
        &format!("{face} face specular"),
    );
    let (decoded_normal, decoded_specular) = match definition.textures.pbr_format {
        PbrTextureFormat::OldPbr => (
            normal_bytes.as_deref().and_then(decode_old_pbr_normal_map),
            specular_bytes
                .as_deref()
                .and_then(decode_old_pbr_specular_map),
        ),
        PbrTextureFormat::LabPbr => {
            warn!(
                "Block '{block_id}' {face} face uses unsupported LabPBR; authored albedo is retained and companion maps are omitted"
            );
            (None, None)
        }
    };

    let extent = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
    let normal_map = decoded_normal.as_ref().map(|decoded| {
        image_assets.add(image_with_rgba8_mip_chain(
            extent,
            decoded.normal.clone(),
            TextureFormat::Rgba8Unorm,
            MipSemantic::TangentNormal,
            usage,
        ))
    });
    let depth_map = decoded_normal
        .as_ref()
        .map(|decoded| image_assets.add(image_with_r8_depth(extent, decoded.depth.clone(), usage)));
    let metallic_roughness_map = decoded_specular.as_ref().map(|decoded| {
        image_assets.add(image_with_rgba8_mip_chain(
            extent,
            decoded.metallic_roughness.clone(),
            TextureFormat::Rgba8Unorm,
            MipSemantic::Linear,
            usage,
        ))
    });
    let emissive_map = decoded_specular.as_ref().and_then(|decoded| {
        decoded
            .emissive
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[..3].iter().any(|channel| *channel != 0))
            .then(|| {
                image_assets.add(image_with_rgba8_mip_chain(
                    extent,
                    decoded.emissive.clone(),
                    TextureFormat::Rgba8Unorm,
                    MipSemantic::Linear,
                    usage,
                ))
            })
    });
    let has_depth = depth_map.is_some();
    let has_metallic_roughness = metallic_roughness_map.is_some();
    let has_emissive = emissive_map.is_some();
    info!(
        "Block '{block_id}' {face} face PBR maps resolved independently: normal={}, specular={}",
        has_depth, has_metallic_roughness
    );
    Some(standard_materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(handles.albedo.clone()),
        alpha_mode: definition.textures.alpha_cutoff.map_or(
            bevy::prelude::AlphaMode::Opaque,
            bevy::prelude::AlphaMode::Mask,
        ),
        double_sided: definition.textures.alpha_cutoff.is_some(),
        cull_mode: if definition.textures.alpha_cutoff.is_some() {
            None
        } else {
            Some(Face::Back)
        },
        normal_map_texture: normal_map,
        flip_normal_map_y: definition.textures.normal_map_y_flip,
        metallic_roughness_texture: metallic_roughness_map,
        emissive: if has_emissive {
            bevy::color::LinearRgba::WHITE
        } else {
            bevy::color::LinearRgba::BLACK
        },
        emissive_texture: emissive_map,
        metallic: if has_metallic_roughness { 1.0 } else { 0.0 },
        perceptual_roughness: 1.0,
        reflectance: 0.5,
        depth_map,
        parallax_depth_scale: effective_parallax_depth_scale(
            definition.textures.parallax_depth_scale,
        ),
        parallax_mapping_method: if has_depth {
            ParallaxMappingMethod::Relief {
                max_steps: definition.textures.parallax_relief_steps,
            }
        } else {
            ParallaxMappingMethod::default()
        },
        max_parallax_layer_count: definition.textures.parallax_layers,
        ..default()
    }))
}

fn compiled_standard_material(
    id: &str,
    definition: &BlockDefinition,
    handles: &CompiledTextureHandles,
    normal_required: bool,
    specular_required: bool,
    image_assets: &mut Assets<Image>,
    standard_materials: &mut Assets<StandardMaterial>,
) -> Result<Handle<StandardMaterial>, String> {
    let albedo = compiled_texture_handle(
        image_assets,
        Some(&handles.albedo),
        None,
        TextureFormat::Bc7RgbaUnormSrgb,
        None,
        true,
        id,
        "albedo",
    )?
    .expect("required albedo handle is present");
    let (width, height, mip_levels, albedo_format) = image_assets
        .get(&albedo)
        .map(|image| {
            (
                image.texture_descriptor.size.width,
                image.texture_descriptor.size.height,
                image.texture_descriptor.mip_level_count,
                image.texture_descriptor.format,
            )
        })
        .ok_or_else(|| format!("Block '{id}' compiled albedo disappeared during validation"))?;
    let dimensions = (width, height);
    let full_mip_levels = full_mip_level_count(width, height);
    if mip_levels != full_mip_levels {
        return Err(format!(
            "Block '{id}' compiled albedo has {mip_levels} mip levels; expected {full_mip_levels}"
        ));
    }

    let normal = compiled_texture_handle(
        image_assets,
        handles.normal.as_ref(),
        Some(dimensions),
        TextureFormat::Bc5RgUnorm,
        Some(full_mip_levels),
        normal_required,
        id,
        "normal",
    )?;
    let depth = compiled_texture_handle(
        image_assets,
        handles.depth.as_ref(),
        Some(dimensions),
        TextureFormat::Bc4RUnorm,
        Some(1),
        normal_required,
        id,
        "depth",
    )?;
    let metallic_roughness = compiled_texture_handle(
        image_assets,
        handles.metallic_roughness.as_ref(),
        Some(dimensions),
        TextureFormat::Bc5RgUnorm,
        Some(full_mip_levels),
        specular_required,
        id,
        "metallic/roughness",
    )?;
    let emissive = compiled_texture_handle(
        image_assets,
        handles.emissive.as_ref(),
        Some(dimensions),
        TextureFormat::Bc7RgbaUnorm,
        Some(full_mip_levels),
        false,
        id,
        "emissive",
    )?;

    let normal_info = loaded_texture_info(image_assets, normal.as_ref());
    let depth_info = loaded_texture_info(image_assets, depth.as_ref());
    let metallic_roughness_info = loaded_texture_info(image_assets, metallic_roughness.as_ref());
    let emissive_info = loaded_texture_info(image_assets, emissive.as_ref());
    let has_metallic_roughness = metallic_roughness.is_some();
    let has_emissive = emissive.is_some();
    let has_depth = depth.is_some();
    let material = standard_materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(albedo),
        alpha_mode: definition.textures.alpha_cutoff.map_or(
            bevy::prelude::AlphaMode::Opaque,
            bevy::prelude::AlphaMode::Mask,
        ),
        double_sided: definition.textures.alpha_cutoff.is_some(),
        cull_mode: if definition.textures.alpha_cutoff.is_some() {
            None
        } else {
            Some(Face::Back)
        },
        normal_map_texture: normal,
        flip_normal_map_y: definition.textures.normal_map_y_flip,
        metallic_roughness_texture: metallic_roughness,
        emissive: if has_emissive {
            bevy::color::LinearRgba::WHITE
        } else {
            bevy::color::LinearRgba::BLACK
        },
        emissive_texture: emissive,
        metallic: if has_metallic_roughness { 1.0 } else { 0.0 },
        perceptual_roughness: 1.0,
        reflectance: 0.5,
        depth_map: depth,
        parallax_depth_scale: effective_parallax_depth_scale(
            definition.textures.parallax_depth_scale,
        ),
        parallax_mapping_method: if has_depth {
            ParallaxMappingMethod::Relief {
                max_steps: definition.textures.parallax_relief_steps,
            }
        } else {
            ParallaxMappingMethod::default()
        },
        max_parallax_layer_count: definition.textures.parallax_layers,
        ..default()
    });

    info!(
        "Block '{id}' loaded complete compiled PBR set: albedo {}x{} GPU {:?}, {} mips; normal={:?}, flip_y={}, depth={:?}, metallic/roughness={:?}, emissive={:?}; Relief parallax={}, depth={:.3}, steps={}",
        width,
        height,
        albedo_format,
        mip_levels,
        normal_info,
        definition.textures.normal_map_y_flip,
        depth_info,
        metallic_roughness_info,
        emissive_info,
        has_depth,
        effective_parallax_depth_scale(definition.textures.parallax_depth_scale),
        definition.textures.parallax_relief_steps
    );
    Ok(material)
}

fn loaded_texture_info(
    image_assets: &Assets<Image>,
    handle: Option<&Handle<Image>>,
) -> Option<(u32, u32, TextureFormat, u32)> {
    let image = image_assets.get(handle?.id())?;
    let descriptor = &image.texture_descriptor;
    Some((
        descriptor.size.width,
        descriptor.size.height,
        descriptor.format,
        descriptor.mip_level_count,
    ))
}

fn full_mip_level_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).leading_zeros()
}

fn compiled_texture_handle(
    image_assets: &mut Assets<Image>,
    handle: Option<&Handle<Image>>,
    expected_dimensions: Option<(u32, u32)>,
    expected_format: TextureFormat,
    expected_mip_levels: Option<u32>,
    required: bool,
    block_id: &str,
    map_name: &str,
) -> Result<Option<Handle<Image>>, String> {
    let Some(handle) = handle.cloned() else {
        return if required {
            Err(format!(
                "Block '{block_id}' requires compiled {map_name}, but its handle is absent"
            ))
        } else {
            Ok(None)
        };
    };
    let Some(mut image) = image_assets.get_mut(&handle) else {
        return Err(format!(
            "Block '{block_id}' compiled {map_name} image is not present in Assets<Image>"
        ));
    };
    let descriptor = &image.texture_descriptor;
    if descriptor.size.width == 0
        || descriptor.size.height == 0
        || descriptor.size.depth_or_array_layers != 1
        || expected_dimensions
            .is_some_and(|expected| (descriptor.size.width, descriptor.size.height) != expected)
    {
        return Err(format!(
            "Block '{block_id}' compiled {map_name} has invalid dimensions {}x{}x{}",
            descriptor.size.width, descriptor.size.height, descriptor.size.depth_or_array_layers
        ));
    }
    if descriptor.format != expected_format {
        return Err(format!(
            "Block '{block_id}' compiled {map_name} format is {:?}; expected {:?}",
            descriptor.format, expected_format
        ));
    }
    if expected_mip_levels.is_some_and(|expected| descriptor.mip_level_count != expected) {
        return Err(format!(
            "Block '{block_id}' compiled {map_name} has {} mip levels; expected {}",
            descriptor.mip_level_count,
            expected_mip_levels.expect("mip expectation was just checked")
        ));
    }
    image.sampler = terrain_texture_sampler();
    Ok(Some(handle))
}

const FALLBACK_TEXTURE_EDGE: usize = 128;

/// Replace only the procedural fallback albedo's alpha channel. RGB remains the deterministic
/// material pigment; the binary silhouette is sampled by Bevy's configured alpha-mask cutoff.
fn apply_procedural_alpha_shape(albedo: &mut [u8], shape: ProceduralAlphaShape) {
    let expected_bytes = FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE * 4;
    if albedo.len() != expected_bytes {
        return;
    }

    let edge = FALLBACK_TEXTURE_EDGE as f32;
    for y in 0..FALLBACK_TEXTURE_EDGE {
        for x in 0..FALLBACK_TEXTURE_EDGE {
            let nx = (x as f32 + 0.5) / edge;
            let ny = (y as f32 + 0.5) / edge;
            let opaque = match shape {
                ProceduralAlphaShape::LeafCluster => {
                    let noise = fallback_texture_noise(0x4C45_4146_5348_4150, x, y, 16) * 0.13;
                    [
                        (0.50, 0.50, 0.29, 0.34),
                        (0.34, 0.50, 0.22, 0.25),
                        (0.66, 0.50, 0.22, 0.25),
                        (0.40, 0.69, 0.22, 0.20),
                        (0.60, 0.69, 0.22, 0.20),
                    ]
                    .into_iter()
                    .any(|(cx, cy, rx, ry)| {
                        let dx = (nx - cx) / rx;
                        let dy = (ny - cy) / ry;
                        dx * dx + dy * dy <= 1.0 + noise
                    })
                }
                ProceduralAlphaShape::Flower => {
                    let petals = (0..5).any(|index| {
                        let angle = index as f32 * std::f32::consts::TAU / 5.0;
                        let cx = 0.50 + angle.cos() * 0.13;
                        let cy = 0.30 + angle.sin() * 0.13;
                        let dx = (nx - cx) / 0.105;
                        let dy = (ny - cy) / 0.12;
                        dx * dx + dy * dy <= 1.0
                    });
                    let center = {
                        let dx = (nx - 0.50) / 0.075;
                        let dy = (ny - 0.30) / 0.075;
                        dx * dx + dy * dy <= 1.0
                    };
                    petals || center || procedural_flower_stem_and_leaves(nx, ny)
                }
                ProceduralAlphaShape::Dandelion => {
                    // A compact many-rayed composite: twelve narrow petals around a small
                    // central disk, distinct from the broad four-petal Poppy fallback.
                    let petals = (0..12).any(|index| {
                        let angle = index as f32 * std::f32::consts::TAU / 12.0;
                        let cx = 0.50 + angle.cos() * 0.085;
                        let cy = 0.27 + angle.sin() * 0.085;
                        point_in_rotated_ellipse(nx, ny, cx, cy, 0.075, 0.032, angle)
                    });
                    let center = {
                        let dx = (nx - 0.50) / 0.052;
                        let dy = (ny - 0.27) / 0.052;
                        dx * dx + dy * dy <= 1.0
                    };
                    petals || center || procedural_flower_stem_and_leaves(nx, ny)
                }
                ProceduralAlphaShape::Poppy => {
                    // Four broad overlapping petals, arranged radially around the dark center.
                    let petals = (0..4).any(|index| {
                        let angle = index as f32 * std::f32::consts::FRAC_PI_2
                            + std::f32::consts::FRAC_PI_4;
                        let cx = 0.50 + angle.cos() * 0.082;
                        let cy = 0.27 + angle.sin() * 0.082;
                        point_in_rotated_ellipse(nx, ny, cx, cy, 0.105, 0.082, angle)
                    });
                    let center = {
                        let dx = (nx - 0.50) / 0.058;
                        let dy = (ny - 0.27) / 0.058;
                        dx * dx + dy * dy <= 1.0
                    };
                    petals || center || procedural_flower_stem_and_leaves(nx, ny)
                }
                ProceduralAlphaShape::Mushroom => {
                    let cap_y = (ny - 0.49) / 0.34;
                    let cap_width = if cap_y.abs() <= 1.0 {
                        0.36 * (1.0 - cap_y * cap_y).sqrt()
                    } else {
                        0.0
                    };
                    let cap = (0.14..=0.58).contains(&ny) && (nx - 0.50).abs() <= cap_width;
                    let stem = (0.445..=0.555).contains(&nx) && (0.47..=0.94).contains(&ny);
                    cap || stem
                }
                ProceduralAlphaShape::Sapling => {
                    let stem = (0.48..=0.52).contains(&nx) && (0.34..=0.96).contains(&ny);
                    let leaves = [
                        (0.50, 0.20, 0.13, 0.17),
                        (0.37, 0.34, 0.14, 0.10),
                        (0.63, 0.36, 0.14, 0.10),
                        (0.43, 0.48, 0.12, 0.08),
                        (0.58, 0.51, 0.12, 0.08),
                    ]
                    .into_iter()
                    .any(|(cx, cy, rx, ry)| {
                        let dx = (nx - cx) / rx;
                        let dy = (ny - cy) / ry;
                        dx * dx + dy * dy <= 1.0
                    });
                    stem || leaves
                }
            };
            albedo[(y * FALLBACK_TEXTURE_EDGE + x) * 4 + 3] = if opaque { 255 } else { 0 };
        }
    }
}

#[inline]
fn point_in_rotated_ellipse(
    x: f32,
    y: f32,
    center_x: f32,
    center_y: f32,
    radius_x: f32,
    radius_y: f32,
    angle: f32,
) -> bool {
    let dx = x - center_x;
    let dy = y - center_y;
    let cos = angle.cos();
    let sin = angle.sin();
    let local_x = dx * cos + dy * sin;
    let local_y = -dx * sin + dy * cos;
    let scaled_x = local_x / radius_x;
    let scaled_y = local_y / radius_y;
    scaled_x * scaled_x + scaled_y * scaled_y <= 1.0
}

#[inline]
fn procedural_flower_stem_and_leaves(x: f32, y: f32) -> bool {
    let stem = (0.475..=0.525).contains(&x) && (0.39..=0.96).contains(&y);
    let left_leaf = point_in_rotated_ellipse(x, y, 0.43, 0.66, 0.11, 0.055, -0.24);
    let right_leaf = point_in_rotated_ellipse(x, y, 0.57, 0.78, 0.11, 0.055, 0.24);
    stem || left_leaf || right_leaf
}

/// Build a real, tileable tangent-space material when a project's authored texture set is absent.
/// The generated maps are deterministic per block ID and remain runtime assets (no source PNGs).
fn procedural_fallback_material(
    id: &str,
    definition: &BlockDefinition,
    image_assets: &mut Assets<Image>,
    standard_materials: &mut Assets<StandardMaterial>,
) -> Handle<StandardMaterial> {
    let (mut albedo_bytes, normal_bytes, depth_bytes) =
        generate_procedural_block_maps(id, definition.textures.fallback_color_srgba);
    if let Some(shape) = definition.textures.procedural_alpha_shape {
        apply_procedural_alpha_shape(&mut albedo_bytes, shape);
    }
    let extent = Extent3d {
        width: FALLBACK_TEXTURE_EDGE as u32,
        height: FALLBACK_TEXTURE_EDGE as u32,
        depth_or_array_layers: 1,
    };
    let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
    let albedo = image_assets.add(image_with_rgba8_mip_chain(
        extent,
        albedo_bytes,
        TextureFormat::Rgba8UnormSrgb,
        MipSemantic::SrgbColor,
        usage,
    ));
    let normal = image_assets.add(image_with_rgba8_mip_chain(
        extent,
        normal_bytes,
        TextureFormat::Rgba8Unorm,
        MipSemantic::TangentNormal,
        usage,
    ));
    let depth = image_assets.add(image_with_r8_depth(extent, depth_bytes, usage));

    info!(
        "Block '{id}' generated {FALLBACK_TEXTURE_EDGE}x{FALLBACK_TEXTURE_EDGE} procedural fallback PBR maps; Relief parallax depth={:.3}, steps={}",
        effective_parallax_depth_scale(definition.textures.parallax_depth_scale),
        definition.textures.parallax_relief_steps
    );
    standard_materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(albedo),
        alpha_mode: definition.textures.alpha_cutoff.map_or(
            bevy::prelude::AlphaMode::Opaque,
            bevy::prelude::AlphaMode::Mask,
        ),
        double_sided: definition.textures.alpha_cutoff.is_some(),
        cull_mode: if definition.textures.alpha_cutoff.is_some() {
            None
        } else {
            Some(Face::Back)
        },
        normal_map_texture: Some(normal),
        flip_normal_map_y: definition.textures.normal_map_y_flip,
        depth_map: Some(depth),
        parallax_depth_scale: effective_parallax_depth_scale(
            definition.textures.parallax_depth_scale,
        ),
        parallax_mapping_method: ParallaxMappingMethod::Relief {
            max_steps: definition.textures.parallax_relief_steps,
        },
        max_parallax_layer_count: definition.textures.parallax_layers,
        metallic: 0.0,
        perceptual_roughness: 0.94,
        reflectance: 0.25,
        ..default()
    })
}

/// Generate seamless albedo, tangent-normal, and height maps from periodic value noise.
fn bevy_depth_from_height(height: f32) -> u8 {
    ((1.0 - height.clamp(0.0, 1.0)) * 255.0).round() as u8
}

fn generate_procedural_block_maps(
    id: &str,
    base_color_srgba: [f32; 4],
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let seed = id.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
    });
    let edge = FALLBACK_TEXTURE_EDGE;
    let mut albedo = Vec::with_capacity(edge * edge * 4);
    let mut heights = vec![0.0_f32; edge * edge];
    let mut depth = Vec::with_capacity(edge * edge);

    for y in 0..edge {
        for x in 0..edge {
            let broad = fallback_texture_noise(seed ^ 0x9E37_79B9_7F4A_7C15, x, y, 64);
            let medium = fallback_texture_noise(seed ^ 0xD1B5_4A32_D192_ED03, x, y, 32);
            let fine = fallback_texture_noise(seed ^ 0x94D0_49BB_1331_11EB, x, y, 8);
            let grain = fallback_texture_noise(seed ^ 0xBF58_476D_1CE4_E5B9, x, y, 4);

            // The broad and medium fields make the material read as soil/stone at distance;
            // fine grain and pits break up highlights when the camera approaches the surface.
            let height = (0.5 + broad * 0.20 + medium * 0.13 + fine * 0.07 + grain * 0.025)
                .clamp(0.05, 0.95);
            heights[y * edge + x] = height;
            // Bevy's depth map convention is white = bottom, black = top.
            depth.push(bevy_depth_from_height(height));

            let pigment =
                (0.88 + broad * 0.17 + medium * 0.13 + fine * 0.085 + grain * 0.05).clamp(0.5, 1.3);
            for base_color in base_color_srgba.iter().take(3) {
                let base = base_color.clamp(0.0, 1.0);
                albedo.push((base * pigment * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            albedo.push((base_color_srgba[3].clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }

    let mut normal = Vec::with_capacity(edge * edge * 4);
    for y in 0..edge {
        for x in 0..edge {
            let left = heights[y * edge + (x + edge - 1) % edge];
            let right = heights[y * edge + (x + 1) % edge];
            let up = heights[((y + edge - 1) % edge) * edge + x];
            let down = heights[((y + 1) % edge) * edge + x];
            let tangent_normal =
                Vec3::new(-(right - left) * 5.0, 1.0, -(down - up) * 5.0).normalize_or_zero();
            normal.extend_from_slice(&[
                ((tangent_normal.x * 0.5 + 0.5) * 255.0).round() as u8,
                ((tangent_normal.y * 0.5 + 0.5) * 255.0).round() as u8,
                ((tangent_normal.z * 0.5 + 0.5) * 255.0).round() as u8,
                255,
            ]);
        }
    }

    (albedo, normal, depth)
}

/// Periodic bicubic noise. All supported scales divide the texture edge, so repeat sampling
/// has matching values and derivatives on opposite borders.
fn fallback_texture_noise(seed: u64, x: usize, y: usize, scale: usize) -> f32 {
    let grid = FALLBACK_TEXTURE_EDGE / scale;
    let gx = x as f32 / scale as f32;
    let gy = y as f32 / scale as f32;
    let x0 = gx.floor() as i64;
    let y0 = gy.floor() as i64;
    let tx = gx - x0 as f32;
    let ty = gy - y0 as f32;
    let mut rows = [0.0_f32; 4];

    for (row_index, row) in rows.iter_mut().enumerate() {
        let sample_y = (y0 + row_index as i64 - 1).rem_euclid(grid as i64);
        let samples = [
            fallback_texture_hash(seed, (x0 - 1).rem_euclid(grid as i64), sample_y),
            fallback_texture_hash(seed, x0.rem_euclid(grid as i64), sample_y),
            fallback_texture_hash(seed, (x0 + 1).rem_euclid(grid as i64), sample_y),
            fallback_texture_hash(seed, (x0 + 2).rem_euclid(grid as i64), sample_y),
        ];
        *row = fallback_cubic_interpolate(samples[0], samples[1], samples[2], samples[3], tx);
    }

    fallback_cubic_interpolate(rows[0], rows[1], rows[2], rows[3], ty)
}

fn fallback_texture_hash(seed: u64, x: i64, y: i64) -> f32 {
    let mut value = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xD1B5_4A32_D192_ED03);
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^= value >> 31;
    ((value >> 40) as f32 / (1_u32 << 24) as f32) * 2.0 - 1.0
}

fn fallback_cubic_interpolate(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + b) * t + c) * t + p1
}

fn cycled_block_id<'a>(
    catalog: &'a crate::config::schema::BlockCatalog,
    current_block_id: &str,
    direction: isize,
) -> Option<&'a str> {
    let selection_count = if catalog.selection_order.is_empty() {
        catalog.blocks.len()
    } else {
        catalog.selection_order.len()
    };
    if selection_count == 0 {
        return None;
    }

    let current_index = (0..selection_count)
        .find(|index| catalog.selectable_block_id(*index) == Some(current_block_id))
        .unwrap_or(0);
    let next_index =
        (current_index as isize + direction).rem_euclid(selection_count as isize) as usize;
    catalog.selectable_block_id(next_index)
}

fn choose_active_block(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<State<AppMode>>,
    menu: Res<MenuState>,
    console: Res<crate::console::ConsoleState>,
    config: Res<RuntimeConfig>,
    mut world: ResMut<BlockWorld>,
) {
    if *mode.get() != AppMode::Simulation || menu.visible || console.open {
        return;
    }
    let selected_index = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ]
    .iter()
    .position(|key| keys.just_pressed(*key));
    let cycle_direction = if keys.just_pressed(KeyCode::BracketRight) {
        Some(1)
    } else if keys.just_pressed(KeyCode::BracketLeft) {
        Some(-1)
    } else {
        None
    };
    let selected_id = selected_index
        .and_then(|index| config.blocks.selectable_block_id(index))
        .or_else(|| {
            cycle_direction.and_then(|direction| {
                cycled_block_id(&config.blocks, &world.active_block_id, direction)
            })
        })
        .filter(|id| config.blocks.blocks.contains_key(*id));
    if let Some(id) = selected_id {
        world.active_block_id = id.to_owned();
        info!("Selected terrain block '{id}'");
    }
}

#[derive(Clone, Copy)]
enum MipSemantic {
    SrgbColor,
    TangentNormal,
    Linear,
}

fn terrain_texture_sampler() -> ImageSampler {
    let mut descriptor = ImageSamplerDescriptor::linear();
    descriptor.set_address_mode(ImageAddressMode::Repeat);
    descriptor.set_anisotropic_filter(16);
    ImageSampler::Descriptor(descriptor)
}

fn ensure_rgba8_mip_chain(
    image: &mut Image,
    semantic: MipSemantic,
    expected_format: TextureFormat,
) -> bool {
    if image.texture_descriptor.format != expected_format {
        return false;
    }
    image.sampler = terrain_texture_sampler();
    if image.texture_descriptor.mip_level_count > 1 {
        return true;
    }
    let Some(base_level) = image.data.clone() else {
        return false;
    };
    let width = image.texture_descriptor.size.width;
    let height = image.texture_descriptor.size.height;
    let Some((data, mip_level_count)) =
        generate_rgba8_mip_chain(&base_level, width, height, semantic)
    else {
        return false;
    };
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = mip_level_count;
    true
}

/// Convert RGBA16 encoded albedo samples at the renderer boundary, then generate sRGB mips.
///
/// Bevy 0.20.1 loads PNG RGBA16 as linear Rgba16Unorm even when is_srgb=true. Preserve
/// the encoded code values during quantization and restore sRGB GPU sampling with RGBA8.
fn prepare_srgb_albedo_mip_chain(image: &mut Image) -> bool {
    if image.texture_descriptor.format == TextureFormat::Rgba16Unorm {
        let size = image.texture_descriptor.size;
        if image.texture_descriptor.dimension != TextureDimension::D2
            || size.depth_or_array_layers != 1
            || image.texture_descriptor.mip_level_count != 1
        {
            return false;
        }

        let Some(expected_bytes) = (size.width as usize)
            .checked_mul(size.height as usize)
            .and_then(|pixels| pixels.checked_mul(8))
        else {
            return false;
        };
        let Some(source_bytes) = image.data.as_ref() else {
            return false;
        };
        if source_bytes.len() != expected_bytes {
            return false;
        }
        let Some(quantized) = crate::texture_utils::rgba16_unorm_bytes_to_rgba8(source_bytes)
        else {
            return false;
        };

        image.data = Some(quantized);
        image.texture_descriptor.format = TextureFormat::Rgba8UnormSrgb;
        image.texture_descriptor.mip_level_count = 1;
    }

    ensure_rgba8_mip_chain(image, MipSemantic::SrgbColor, TextureFormat::Rgba8UnormSrgb)
}

/// Prepare an externally loaded voxel albedo image with the exact sampler and mip-chain
/// contract used by configured block source textures. Unsupported pixel layouts remain usable
/// with the terrain sampler, but are reported to the caller so it can record degraded filtering.
pub(crate) fn prepare_terrain_albedo_image(image: &mut Image) -> bool {
    let prepared = prepare_srgb_albedo_mip_chain(image);
    if !prepared {
        image.sampler = terrain_texture_sampler();
    }
    prepared
}

fn image_with_rgba8_mip_chain(
    extent: Extent3d,
    base_level: Vec<u8>,
    format: TextureFormat,
    semantic: MipSemantic,
    usage: RenderAssetUsages,
) -> Image {
    let (mip_data, mip_level_count) =
        generate_rgba8_mip_chain(&base_level, extent.width, extent.height, semantic)
            .unwrap_or_else(|| (base_level.clone(), 1));

    // Bevy's Image::new validates exactly one base level against the extent/format. Once that
    // invariant has been checked, the concatenated mip payload and descriptor count can be
    // installed together for RenderDevice::create_texture_with_data. Passing the concatenated
    // chain to Image::new makes its base-level assertion fail (e.g. 5,592,404 vs 4,194,304 B
    // for a 1024² RGBA8 image with a full mip chain).
    let mut image = Image::new(extent, TextureDimension::D2, base_level, format, usage);
    image.data = Some(mip_data);
    image.texture_descriptor.mip_level_count = mip_level_count;
    image.sampler = terrain_texture_sampler();
    image
}

fn image_with_r8_depth(extent: Extent3d, base_level: Vec<u8>, usage: RenderAssetUsages) -> Image {
    // Bevy Relief Mapping samples depth at explicit LOD 0. Mip levels would never be read,
    // so retain the full-resolution base level without allocating unused depth mip storage.
    // The height lookup is scalar and high-frequency; nearest filtering avoids the extra
    // anisotropic/linear work that is useful for albedo and normal maps but not this LOD-0 pass.
    let mut image = Image::new(
        extent,
        TextureDimension::D2,
        base_level,
        TextureFormat::R8Unorm,
        usage,
    );
    let mut sampler = ImageSamplerDescriptor::nearest();
    sampler.set_address_mode(ImageAddressMode::Repeat);
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

fn generate_rgba8_mip_chain(
    base_level: &[u8],
    width: u32,
    height: u32,
    semantic: MipSemantic,
) -> Option<(Vec<u8>, u32)> {
    let expected_bytes = width.checked_mul(height)?.checked_mul(4)? as usize;
    if width == 0 || height == 0 || base_level.len() != expected_bytes {
        return None;
    }

    let mut current = base_level.to_vec();
    let mut combined = current.clone();
    let mut current_width = width;
    let mut current_height = height;
    let mut mip_level_count = 1;

    while current_width > 1 || current_height > 1 {
        let next_width = (current_width / 2).max(1);
        let next_height = (current_height / 2).max(1);
        let mut next = Vec::with_capacity(next_width as usize * next_height as usize * 4);

        for y in 0..next_height {
            for x in 0..next_width {
                let x0 = (x * 2).min(current_width - 1);
                let x1 = (x0 + 1).min(current_width - 1);
                let y0 = (y * 2).min(current_height - 1);
                let y1 = (y0 + 1).min(current_height - 1);
                let offsets = [
                    ((y0 * current_width + x0) * 4) as usize,
                    ((y0 * current_width + x1) * 4) as usize,
                    ((y1 * current_width + x0) * 4) as usize,
                    ((y1 * current_width + x1) * 4) as usize,
                ];

                match semantic {
                    MipSemantic::SrgbColor => {
                        for channel in 0..3 {
                            let average = offsets
                                .iter()
                                .map(|offset| srgb_to_linear(current[channel + offset]))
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
                    MipSemantic::TangentNormal => {
                        let mut normal = Vec3::ZERO;
                        for offset in offsets {
                            normal += Vec3::new(
                                f32::from(current[offset]) / 127.5 - 1.0,
                                f32::from(current[offset + 1]) / 127.5 - 1.0,
                                f32::from(current[offset + 2]) / 127.5 - 1.0,
                            );
                        }
                        let normal = normal.try_normalize().unwrap_or(Vec3::Z);
                        next.push(((normal.x * 0.5 + 0.5) * 255.0).round() as u8);
                        next.push(((normal.y * 0.5 + 0.5) * 255.0).round() as u8);
                        next.push(((normal.z * 0.5 + 0.5) * 255.0).round() as u8);
                        let alpha = offsets
                            .iter()
                            .map(|offset| f32::from(current[offset + 3]))
                            .sum::<f32>()
                            * 0.25;
                        next.push(alpha.round().clamp(0.0, 255.0) as u8);
                    }
                    MipSemantic::Linear => {
                        for channel in 0..4 {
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

        combined.extend_from_slice(&next);
        current = next;
        current_width = next_width;
        current_height = next_height;
        mip_level_count += 1;
    }

    Some((combined, mip_level_count))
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

#[derive(Debug)]
struct DecodedOldPbrNormal {
    normal: Vec<u8>,
    depth: Vec<u8>,
}

#[derive(Debug)]
struct DecodedOldPbrSpecular {
    metallic_roughness: Vec<u8>,
    emissive: Vec<u8>,
}

fn decode_old_pbr_normal_map(normal: &[u8]) -> Option<DecodedOldPbrNormal> {
    if normal.is_empty() {
        return None;
    }
    let (source_pixels, remainder) = normal.as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }

    let mut decoded_normal = vec![255_u8; normal.len()];
    let mut depth = vec![255_u8; source_pixels.len()];
    for (index, source_pixel) in source_pixels.iter().enumerate() {
        let offset = index * 4;
        // oldPBR stores tangent-space normal RGB and height in alpha.
        decoded_normal[offset..offset + 3].copy_from_slice(&source_pixel[..3]);
        decoded_normal[offset + 3] = 255;
        // Bevy relief mapping expects white at the bottom and black at the top.
        depth[index] = 255_u8.saturating_sub(source_pixel[3]);
    }

    Some(DecodedOldPbrNormal {
        normal: decoded_normal,
        depth,
    })
}

fn decode_old_pbr_specular_map(specular: &[u8]) -> Option<DecodedOldPbrSpecular> {
    if specular.is_empty() {
        return None;
    }
    let (source_pixels, remainder) = specular.as_chunks::<4>();
    if !remainder.is_empty() {
        return None;
    }

    let mut metallic_roughness = vec![255_u8; specular.len()];
    let mut emissive = vec![255_u8; specular.len()];
    for (index, source_pixel) in source_pixels.iter().enumerate() {
        let offset = index * 4;
        // Bevy's RG path reads roughness from R and metalness from G.
        metallic_roughness[offset] = 255;
        metallic_roughness[offset + 1] = 255_u8.saturating_sub(source_pixel[0]);
        metallic_roughness[offset + 2] = source_pixel[1];
        metallic_roughness[offset + 3] = 255;

        // oldPBR specular blue is emissive intensity.
        let emission = source_pixel[2];
        emissive[offset] = emission;
        emissive[offset + 1] = emission;
        emissive[offset + 2] = emission;
        emissive[offset + 3] = 255;
    }

    Some(DecodedOldPbrSpecular {
        metallic_roughness,
        emissive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::BlockBehavior;

    #[test]
    fn parallax_depth_is_boosted_uniformly_for_every_material() {
        assert!((effective_parallax_depth_scale(0.08) - 0.092).abs() < 1.0e-6);
        assert!((effective_parallax_depth_scale(0.07) - 0.0805).abs() < 1.0e-6);
        assert_eq!(effective_parallax_depth_scale(0.0), 0.0);
    }

    #[test]
    fn srgba_mipmaps_filter_in_linear_light() {
        let base = [
            0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
        ];
        let (mips, count) = generate_rgba8_mip_chain(&base, 2, 2, MipSemantic::SrgbColor).unwrap();
        assert_eq!(count, 2);
        assert_eq!(mips.len(), 20);
        assert!((i16::from(mips[16]) - 188).abs() <= 1);
    }

    /// Decode a generated 16-bit PNG through Bevy's same Image::from_buffer path used by
    /// ImageLoader::load. This pins PNG decoder -> DynamicImage -> Bevy Image conversion.
    fn bevy_decode_rgba16_png(width: u32, height: u32, samples: Vec<u16>, is_srgb: bool) -> Image {
        use std::io::Cursor;

        let source =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(width, height, samples)
                .expect("fixture dimensions must match the RGBA16 samples");
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba16(source)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .expect("RGBA16 fixture should encode as PNG");

        Image::from_buffer(
            encoded.get_ref(),
            bevy::image::ImageType::Extension("png"),
            bevy::image::CompressedImageFormats::default(),
            is_srgb,
            ImageSampler::Default,
            RenderAssetUsages::MAIN_WORLD,
        )
        .expect("Bevy should decode the generated RGBA16 PNG")
    }

    #[test]
    fn bevy_png_decode_keeps_rgba16_linear_companion_samples_for_little_endian_quantization() {
        let samples = vec![0_u16, 128, 32_768, 65_535];
        let image = bevy_decode_rgba16_png(1, 1, samples.clone(), false);
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba16Unorm);
        assert_eq!(image.texture_descriptor.mip_level_count, 1);
        let expected_bytes = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(image.data.as_deref(), Some(expected_bytes.as_slice()));

        let mut images = Assets::<Image>::default();
        let handle = images.add(image);
        let decoded =
            source_rgba8_map(&images, Some(&handle), (1, 1), "unit-test", "normal/height")
                .expect("well-formed RGBA16 PNG companion should be accepted");
        assert_eq!(decoded, [0, 0, 128, 255]);
    }

    #[test]
    fn bevy_png_rgba16_srgb_albedo_quantizes_before_linear_light_mip_generation() {
        let samples = vec![
            0_u16, 0, 0, 65_535, 65_535, 65_535, 65_535, 65_535, 0, 0, 0, 65_535, 65_535, 65_535,
            65_535, 65_535,
        ];
        let mut image = bevy_decode_rgba16_png(2, 2, samples, true);
        assert_eq!(
            image.texture_descriptor.format,
            TextureFormat::Rgba16Unorm,
            "Bevy 0.20.1 keeps 16-bit PNG storage linear even with is_srgb=true"
        );

        assert!(prepare_srgb_albedo_mip_chain(&mut image));
        assert_eq!(
            image.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(image.texture_descriptor.mip_level_count, 2);
        let data = image
            .data
            .as_ref()
            .expect("prepared image retains CPU mip data");
        assert_eq!(
            &data[..16],
            &[
                0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
            ]
        );
        assert_eq!(&data[16..20], &[188, 188, 188, 255]);
    }

    #[test]
    fn procedural_alpha_shapes_produce_nonempty_and_transparent_plant_silhouettes() {
        for shape in [
            ProceduralAlphaShape::LeafCluster,
            ProceduralAlphaShape::Flower,
            ProceduralAlphaShape::Dandelion,
            ProceduralAlphaShape::Poppy,
            ProceduralAlphaShape::Mushroom,
            ProceduralAlphaShape::Sapling,
        ] {
            let mut albedo = vec![255_u8; FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE * 4];
            apply_procedural_alpha_shape(&mut albedo, shape);
            let alpha = albedo
                .chunks_exact(4)
                .map(|pixel| pixel[3])
                .collect::<Vec<_>>();
            let opaque = alpha.iter().filter(|value| **value == 255).count();
            let transparent = alpha.iter().filter(|value| **value == 0).count();
            assert!(opaque > 0, "{shape:?} must retain visible pixels");
            assert!(transparent > 0, "{shape:?} must retain transparent pixels");
            assert_eq!(
                opaque + transparent,
                FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE,
                "{shape:?} silhouette must remain binary for AlphaMode::Mask"
            );
        }
    }

    #[test]
    fn dandelion_and_poppy_procedural_masks_are_distinct_and_deterministic() {
        fn alpha_mask(shape: ProceduralAlphaShape) -> Vec<u8> {
            let mut albedo = vec![255_u8; FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE * 4];
            apply_procedural_alpha_shape(&mut albedo, shape);
            albedo.chunks_exact(4).map(|pixel| pixel[3]).collect()
        }

        let dandelion = alpha_mask(ProceduralAlphaShape::Dandelion);
        let poppy = alpha_mask(ProceduralAlphaShape::Poppy);
        assert_ne!(
            dandelion, poppy,
            "species-specific flower fallbacks must not reuse one generic silhouette"
        );
        assert_eq!(
            dandelion,
            alpha_mask(ProceduralAlphaShape::Dandelion),
            "Dandelion fallback masks must be deterministic"
        );
        assert_eq!(
            poppy,
            alpha_mask(ProceduralAlphaShape::Poppy),
            "Poppy fallback masks must be deterministic"
        );
    }

    #[test]
    fn rgba8_image_constructor_validates_base_level_and_keeps_complete_mip_payload() {
        let base = vec![
            0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
        ];
        let image = image_with_rgba8_mip_chain(
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            base.clone(),
            TextureFormat::Rgba8UnormSrgb,
            MipSemantic::SrgbColor,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        let data = image.data.as_ref().expect("mip chain remains CPU-backed");
        assert_eq!(image.texture_descriptor.mip_level_count, 2);
        assert_eq!(&data[..base.len()], base.as_slice());
        assert_eq!(data.len(), 20);
    }

    #[test]
    fn tangent_normal_mipmaps_are_renormalized() {
        let base = [
            128, 128, 255, 255, 128, 128, 255, 255, 128, 128, 255, 255, 128, 128, 255, 255,
        ];
        let (mips, count) =
            generate_rgba8_mip_chain(&base, 2, 2, MipSemantic::TangentNormal).unwrap();
        assert_eq!(count, 2);
        assert_eq!(&mips[16..20], &[128, 128, 255, 255]);
    }

    #[test]
    fn relief_depth_texture_keeps_full_resolution_without_unused_mip_levels() {
        let image = image_with_r8_depth(
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            vec![0, 0, 0, 255],
            RenderAssetUsages::MAIN_WORLD,
        );
        assert_eq!(image.texture_descriptor.mip_level_count, 1);
        assert_eq!(image.data.as_deref(), Some([0, 0, 0, 255].as_slice()));
    }

    #[test]
    fn old_pbr_normal_and_height_decode_without_a_specular_companion() {
        let decoded = decode_old_pbr_normal_map(&[128, 64, 240, 200]).unwrap();
        assert_eq!(decoded.normal, [128, 64, 240, 255]);
        assert_eq!(decoded.depth, [55]);
    }

    #[test]
    fn old_pbr_specular_decodes_without_a_normal_companion() {
        let decoded = decode_old_pbr_specular_map(&[32, 96, 48, 255]).unwrap();
        assert_eq!(decoded.metallic_roughness, [255, 223, 96, 255]);
        assert_eq!(decoded.emissive, [48, 48, 48, 255]);
    }

    #[test]
    fn old_pbr_maps_reject_empty_or_incomplete_rgba_pixels_independently() {
        assert!(decode_old_pbr_normal_map(&[]).is_none());
        assert!(decode_old_pbr_normal_map(&[1, 2, 3]).is_none());
        assert!(decode_old_pbr_specular_map(&[]).is_none());
        assert!(decode_old_pbr_specular_map(&[1, 2, 3]).is_none());
    }

    #[test]
    fn fractional_transfer_splits_and_conserves_material_mass() {
        let mut world = BlockWorld::default();
        world.push_parcel(
            (0, 0),
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 0.25,
            },
        );

        assert!(world.transfer_top_mass((0, 0), (1, 0), 0.0625));
        assert!((world.column(0, 0).unwrap()[0].mass_units - 0.1875).abs() < 1.0e-12);
        assert!((world.column(1, 0).unwrap()[0].mass_units - 0.0625).abs() < 1.0e-12);
        let total_mass: f64 = world
            .columns
            .values()
            .flatten()
            .map(|parcel| parcel.mass_units)
            .sum();
        assert!((total_mass - 0.25).abs() < 1.0e-12);
    }

    #[test]
    fn repeated_fractional_transfers_preserve_f64_mass() {
        let mut world = BlockWorld::default();
        world.push_parcel(
            (0, 0),
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 0.25,
            },
        );

        let transfer = 0.000_123_456_789_f64;
        for index in 0..1000 {
            assert!(world.transfer_top_mass((0, 0), (index + 1, 0), transfer));
        }

        let total_mass: f64 = world
            .columns
            .values()
            .flatten()
            .map(|parcel| parcel.mass_units)
            .sum();
        assert!((total_mass - 0.25).abs() < 1.0e-12);
        assert!(
            (world.column(0, 0).unwrap()[0].mass_units - (0.25 - transfer * 1000.0)).abs()
                < 1.0e-12
        );
    }

    #[test]
    fn removed_material_is_persisted_and_reused_on_placement() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let dirt = catalog.blocks["dirt"].clone();
        let mut world = BlockWorld::default();

        world.deposit((0, 0), &dirt, "dirt");
        world.deposit((0, 0), &dirt, "dirt");
        let total_before = world
            .columns
            .values()
            .flatten()
            .map(|parcel| parcel.mass_units)
            .sum::<f64>()
            + world.inventory.values().sum::<f64>();

        let removed = world.remove_top((0, 0), &catalog.blocks).unwrap();
        assert!((removed.mass_units - 4.0).abs() < 1.0e-12);
        world.add_to_inventory(removed);

        assert!((world.column(0, 0).unwrap()[0].mass_units - 4.0).abs() < 1.0e-12);
        assert_eq!(world.inventory.get("dirt"), Some(&4.0));
        assert_eq!(world.to_persisted_inventory().get("dirt"), Some(&4.0));

        world.deposit((1, 0), &dirt, "dirt");
        assert_eq!(world.inventory.get("dirt"), None);
        let total_after = world
            .columns
            .values()
            .flatten()
            .map(|parcel| parcel.mass_units)
            .sum::<f64>()
            + world.inventory.values().sum::<f64>();
        assert!((total_after - total_before).abs() < 1.0e-12);
        assert!((world.column(1, 0).unwrap()[0].mass_units - 4.0).abs() < 1.0e-12);
    }

    #[test]
    fn deposit_preserves_sub_epsilon_inventory_remainder() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let dirt = catalog.blocks["dirt"].clone();
        let remainder = 5.0e-13_f64;
        let placement_mass = f64::from(dirt.mass_per_placement);
        let mut world = BlockWorld::default();
        world
            .inventory
            .insert("dirt".to_owned(), placement_mass + remainder);
        let total_before = world.inventory["dirt"];

        world.deposit((0, 0), &dirt, "dirt");

        assert!((world.inventory["dirt"] - remainder).abs() < 1.0e-16);
        let total_after =
            world.column(0, 0).unwrap()[0].mass_units + world.inventory.values().sum::<f64>();
        assert!((total_after - total_before).abs() < 1.0e-16);
    }

    #[test]
    fn incomplete_inventory_is_not_consumed_by_a_full_placement() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let dirt = catalog.blocks["dirt"].clone();
        let mut world = BlockWorld::default();
        world.inventory.insert("dirt".to_owned(), 0.1);

        world.deposit((0, 0), &dirt, "dirt");

        assert_eq!(world.inventory.get("dirt"), Some(&0.1));
        assert!((world.column(0, 0).unwrap()[0].mass_units - 4.0).abs() < 1.0e-12);
    }

    #[test]
    fn fractional_transfers_merge_matching_top_materials() {
        let mut world = BlockWorld::default();
        world.push_parcel(
            (0, 0),
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 0.25,
            },
        );
        world.push_parcel(
            (1, 0),
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 0.05,
            },
        );

        assert!(world.transfer_top_mass((0, 0), (1, 0), 0.10));
        assert_eq!(world.column(1, 0).unwrap().len(), 1);
        assert!((world.column(1, 0).unwrap()[0].mass_units - 0.15).abs() < 1.0e-12);
    }

    #[test]
    fn generated_fallback_pbr_maps_are_deterministic_and_non_uniform() {
        let color = [0.36, 0.24, 0.14, 1.0];
        let first = generate_procedural_block_maps("dirt", color);
        let repeated = generate_procedural_block_maps("dirt", color);
        let other = generate_procedural_block_maps("stone", color);

        assert_eq!(first, repeated);
        assert_ne!(first.0, other.0);
        assert_eq!(
            first.0.len(),
            FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE * 4
        );
        assert_eq!(
            first.1.len(),
            FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE * 4
        );
        assert_eq!(first.2.len(), FALLBACK_TEXTURE_EDGE * FALLBACK_TEXTURE_EDGE);
        assert!(
            first
                .0
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] != 92)
        );
        assert!(first.2.iter().min() < first.2.iter().max());
        assert!(
            first
                .1
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0] != 128 || pixel[2] != 128)
        );
    }

    #[test]
    fn procedural_height_is_converted_to_bevys_white_bottom_depth_convention() {
        assert_eq!(bevy_depth_from_height(0.0), 255);
        assert_eq!(bevy_depth_from_height(0.5), 128);
        assert_eq!(bevy_depth_from_height(1.0), 0);
        assert_eq!(bevy_depth_from_height(-1.0), 255);
        assert_eq!(bevy_depth_from_height(2.0), 0);
    }

    #[test]
    fn procedural_texture_noise_wraps_at_tile_boundaries() {
        for scale in [64, 32, 8, 4] {
            let left = fallback_texture_noise(25_124, 0, 37, scale);
            let right = fallback_texture_noise(25_124, FALLBACK_TEXTURE_EDGE, 37, scale);
            let top = fallback_texture_noise(25_124, 53, 0, scale);
            let bottom = fallback_texture_noise(25_124, 53, FALLBACK_TEXTURE_EDGE, scale);
            assert!((left - right).abs() < 1.0e-6);
            assert!((top - bottom).abs() < 1.0e-6);
        }
    }

    #[test]
    fn physical_material_catalog_separates_density_and_hardness_from_block_mass() {
        let materials: crate::config::schema::MaterialCatalog =
            serde_json::from_str(include_str!("../../data/materials.json")).unwrap();
        assert!(
            materials.materials["dirt"].hardness_index
                < materials.materials["stone"].hardness_index
        );
        assert_eq!(materials.materials["dirt"].density_kg_m3, 1600.0);
        assert_eq!(materials.materials["stone"].density_kg_m3, 2700.0);
        assert!((0.0..=1.0).contains(&materials.materials["dirt"].hardness_index));
        assert!((0.0..=1.0).contains(&materials.materials["stone"].hardness_index));
    }

    #[test]
    fn block_catalog_distinguishes_granular_dirt_from_immobile_stone() {
        let source = include_str!("../../data/blocks.json");
        let catalog: crate::config::schema::BlockCatalog = serde_json::from_str(source).unwrap();
        assert_eq!(catalog.blocks["dirt"].behavior, BlockBehavior::Granular);
        assert_eq!(catalog.blocks["stone"].behavior, BlockBehavior::Solid);
        assert!(catalog.blocks["dirt"].textures.occlusion.is_none());
        assert!(catalog.blocks["stone"].textures.occlusion.is_none());
        assert!((catalog.blocks["dirt"].mass_per_placement - 4.0).abs() < f32::EPSILON);
        assert!((catalog.blocks["stone"].mass_per_placement - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn block_catalog_exposes_all_requested_terrain_materials_without_duplicates() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let requested = [
            "grass_block",
            "coarse_dirt",
            "podzol",
            "mycelium",
            "sand",
            "red_sand",
            "gravel",
            "clay",
            "mud",
            "cobblestone",
            "deepslate",
            "cobbled_deepslate",
            "granite",
            "diorite",
            "andesite",
            "tuff",
            "calcite",
            "obsidian",
            "bedrock",
        ];

        let unique_ids = catalog
            .blocks
            .keys()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(unique_ids.len(), catalog.blocks.len());
        let selection_ids = catalog
            .selection_order
            .iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(selection_ids.len(), catalog.selection_order.len());
        for block_id in requested {
            let definition = catalog
                .blocks
                .get(block_id)
                .unwrap_or_else(|| panic!("requested terrain material '{block_id}' is absent"));
            assert!((definition.mass_per_placement - 4.0).abs() < f32::EPSILON);
        }

        let legacy_source_sets = [
            "coarse_dirt",
            "sand",
            "gravel",
            "clay",
            "granite",
            "diorite",
            "andesite",
            "bedrock",
        ];
        for block_id in legacy_source_sets {
            let definition = &catalog.blocks[block_id];
            assert!(
                definition.textures.normal.is_some(),
                "{block_id} normal map"
            );
            assert!(
                definition.textures.specular.is_some(),
                "{block_id} specular map"
            );
        }

        assert_eq!(
            catalog.blocks["grass_block"].textures.face_variants["top"].albedo,
            "textures/block/grass_block_top.png"
        );
        assert_eq!(
            catalog.blocks["grass_block"].textures.face_variants["side"].albedo,
            "textures/block/grass_block_side.png"
        );
        assert_eq!(
            catalog.blocks["podzol"].textures.face_variants["top"].albedo,
            "textures/block/podzol_top.png"
        );
        assert_eq!(
            catalog.blocks["podzol"].textures.face_variants["side"].albedo,
            "textures/block/podzol_side.png"
        );
        assert!(
            catalog.blocks["podzol"].textures.face_variants["side"]
                .specular
                .is_none()
        );
        assert!(
            catalog.blocks["grass_block"]
                .textures
                .face_variants
                .contains_key("top")
        );
        assert!(
            !catalog.blocks["grass_block"]
                .textures
                .face_variants
                .contains_key("side_overlay")
        );
        assert_eq!(
            catalog.blocks["dirt"].textures.albedo,
            "textures/block/dirt.png"
        );

        assert_eq!(catalog.selectable_block_id(2), Some("coarse_dirt"));
        assert_eq!(catalog.selectable_block_id(3), Some("sand"));
        assert_eq!(catalog.selectable_block_id(10), Some("bedrock"));
        assert_eq!(cycled_block_id(&catalog, "stone", 1), Some("coarse_dirt"));
        assert_eq!(cycled_block_id(&catalog, "dirt", -1), Some("sponge"));
        assert!(!catalog.selection_order.iter().any(|id| id == "mud"));
    }

    #[test]
    fn fractional_removal_reclaims_the_entire_remainder_without_losing_mass() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let mut world = BlockWorld::default();
        world.push_parcel(
            (-7, 11),
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 4.4,
            },
        );

        let first = world.remove_top((-7, 11), &catalog.blocks).unwrap();
        assert!((first.mass_units - 4.0).abs() < 1.0e-12);
        world.add_to_inventory(first);
        let second = world.remove_top((-7, 11), &catalog.blocks).unwrap();
        assert!((second.mass_units - 0.4).abs() < 1.0e-12);
        world.add_to_inventory(second);

        assert!(world.column(-7, 11).is_none());
        assert!((world.inventory["dirt"] - 4.4).abs() < 1.0e-12);
        assert!(world.remove_top((-7, 11), &catalog.blocks).is_none());
    }

    #[test]
    fn persisted_columns_round_trip_without_losing_mass() {
        let config: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let mut state = BlockWorld {
            active_block_id: "dirt".to_owned(),
            ..Default::default()
        };
        let dirt = config.blocks["dirt"].clone();
        state.deposit((10, -4), &dirt, "dirt");
        let records = state.to_persisted_cells();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].coordinate_xz, [10, -4]);
        assert!((records[0].mass_units - 4.0).abs() < f64::EPSILON);
    }
}

#[cfg(debug_assertions)]
pub(crate) mod owner_pbr_windowed_review {
    use super::*;
    use bevy::{pbr::ParallaxMappingMethod, window::PrimaryWindow};
    use std::path::PathBuf;

    #[derive(Resource, Default)]
    struct ReviewSceneState {
        scene_ready: bool,
        parallax_enabled: bool,
    }

    #[derive(Resource)]
    struct ReviewOrbit {
        yaw: f32,
        pitch: f32,
        distance: f32,
        target: Vec3,
    }

    impl Default for ReviewOrbit {
        fn default() -> Self {
            Self {
                yaw: 0.95,
                pitch: 0.10,
                distance: 4.35,
                target: Vec3::new(0.0, 0.52, 0.0),
            }
        }
    }

    #[derive(Component)]
    struct ReviewCamera;

    #[derive(Component, Clone)]
    struct ReviewFaceMaterial {
        parallax_on: Handle<StandardMaterial>,
        parallax_off: Handle<StandardMaterial>,
    }

    fn without_parallax(
        source: &Handle<StandardMaterial>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        let mut material = materials
            .get(source)
            .unwrap_or_else(|| panic!("review source material {:?} is missing", source.id()))
            .clone();
        // Keep normal mapping and all material channels; remove only the height-map POM path.
        material.depth_map = None;
        material.parallax_depth_scale = 0.0;
        material.parallax_mapping_method = ParallaxMappingMethod::default();
        materials.add(material)
    }

    fn spawn_review_block(
        commands: &mut Commands,
        face_mesh: &Handle<Mesh>,
        center: Vec3,
        size: f32,
        label: &str,
        side_on: &Handle<StandardMaterial>,
        side_off: &Handle<StandardMaterial>,
        top_on: &Handle<StandardMaterial>,
        top_off: &Handle<StandardMaterial>,
    ) {
        let half = size * 0.5;
        let side_faces = [
            (
                "north",
                Vec3::new(0.0, 0.0, half),
                Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ),
            (
                "south",
                Vec3::new(0.0, 0.0, -half),
                Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            ),
            (
                "east",
                Vec3::new(half, 0.0, 0.0),
                Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
            ),
            (
                "west",
                Vec3::new(-half, 0.0, 0.0),
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            ),
        ];
        for (face, offset, rotation) in side_faces {
            commands.spawn((
                Name::new(format!("{label} {face} face")),
                Mesh3d(face_mesh.clone()),
                MeshMaterial3d(side_on.clone()),
                ReviewFaceMaterial {
                    parallax_on: side_on.clone(),
                    parallax_off: side_off.clone(),
                },
                Transform::from_translation(center + offset).with_rotation(rotation),
            ));
        }

        for (face, offset, rotation) in [
            ("top", Vec3::new(0.0, half, 0.0), Quat::IDENTITY),
            (
                "bottom",
                Vec3::new(0.0, -half, 0.0),
                Quat::from_rotation_x(std::f32::consts::PI),
            ),
        ] {
            commands.spawn((
                Name::new(format!("{label} {face} face")),
                Mesh3d(face_mesh.clone()),
                MeshMaterial3d(top_on.clone()),
                ReviewFaceMaterial {
                    parallax_on: top_on.clone(),
                    parallax_off: top_off.clone(),
                },
                Transform::from_translation(center + offset).with_rotation(rotation),
            ));
        }
    }

    fn setup_review_scene(
        mut commands: Commands,
        config: Res<RuntimeConfig>,
        block_materials: Res<BlockMaterials>,
        mut standard_materials: ResMut<Assets<StandardMaterial>>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut state: ResMut<ReviewSceneState>,
    ) {
        if state.scene_ready || !block_materials.is_ready() {
            return;
        }

        assert!(
            block_materials.failures.is_empty(),
            "review build must not hide source material failures: {:?}",
            block_materials.failures
        );
        assert_eq!(
            config.blocks.blocks.len(),
            4,
            "review config must contain only Oak Log, Oak Planks, Sponge and test-only Wet Sponge"
        );

        let require_material = |key: &str| {
            block_materials
                .materials
                .get(key)
                .unwrap_or_else(|| panic!("production source-PBR loader omitted '{key}'"))
                .clone()
        };

        let oak_side_on = require_material("oak_log::side");
        let oak_top_on = require_material("oak_log::top");
        let planks_on = require_material("oak_planks");
        let sponge_on = require_material("sponge");
        let wet_sponge_on = require_material("wet_sponge");

        for (key, handle) in [
            ("oak_log::side", &oak_side_on),
            ("oak_log::top", &oak_top_on),
            ("oak_planks", &planks_on),
            ("sponge", &sponge_on),
            ("wet_sponge", &wet_sponge_on),
        ] {
            let material = standard_materials
                .get(handle)
                .unwrap_or_else(|| panic!("production StandardMaterial '{key}' is not resident"));
            assert!(
                material.depth_map.is_some(),
                "{key} has no bound height map"
            );
            assert!(
                material.parallax_depth_scale > 0.0,
                "{key} has zero effective parallax depth"
            );
            assert!(
                matches!(
                    material.parallax_mapping_method,
                    ParallaxMappingMethod::Relief { .. }
                ),
                "{key} is not configured for Relief parallax"
            );
            info!(
                "Review material {key}: POM depth={:.5}, max layers={:.1}, Relief={:?}",
                material.parallax_depth_scale,
                material.max_parallax_layer_count,
                material.parallax_mapping_method
            );
        }

        let oak_side_off = without_parallax(&oak_side_on, &mut standard_materials);
        let oak_top_off = without_parallax(&oak_top_on, &mut standard_materials);
        let planks_off = without_parallax(&planks_on, &mut standard_materials);
        let sponge_off = without_parallax(&sponge_on, &mut standard_materials);
        let wet_sponge_off = without_parallax(&wet_sponge_on, &mut standard_materials);
        let sponge_material = standard_materials
            .get(&sponge_on)
            .expect("Sponge production material must be resident");
        let wet_sponge_material = standard_materials
            .get(&wet_sponge_on)
            .expect("test-only Wet Sponge material must be resident");
        assert!(
            sponge_material.emissive_texture.is_none(),
            "Sponge must not acquire an emissive texture from the Wet Sponge map set"
        );
        assert!(
            wet_sponge_material.emissive_texture.is_some(),
            "Wet Sponge must retain the emission texture derived from its owner specular blue channel"
        );

        let block_size = 1.0;
        let mut face_mesh_data = Plane3d::default()
            .mesh()
            .size(block_size, block_size)
            .build();
        assert!(
            face_mesh_data.attribute(Mesh::ATTRIBUTE_NORMAL).is_some()
                && face_mesh_data.attribute(Mesh::ATTRIBUTE_UV_0).is_some(),
            "review face mesh requires normals and UV0 before tangent construction"
        );
        // Plane3d's local UV basis is U=+X, V=+Z with normal=+Y.
        // Bevy computes B = tangent.w * cross(N, T), so w=-1 yields B=+Z.
        // The shader's Relief parallax path is compiled only for meshes with tangents.
        let tangent_count = face_mesh_data.count_vertices();
        face_mesh_data.insert_attribute(
            Mesh::ATTRIBUTE_TANGENT,
            vec![[1.0_f32, 0.0, 0.0, -1.0]; tangent_count],
        );
        assert!(
            face_mesh_data.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(),
            "review face mesh must expose vertex tangents to Bevy's PBR shader"
        );
        let face_mesh = meshes.add(face_mesh_data);

        let ground_mesh = meshes.add(Plane3d::default().mesh().size(9.0, 9.0).build());
        let ground_material = standard_materials.add(StandardMaterial {
            base_color: Color::srgb(0.045, 0.055, 0.07),
            perceptual_roughness: 1.0,
            metallic: 0.0,
            ..default()
        });
        commands.spawn((
            Name::new("Owner PBR review floor — test-only"),
            Mesh3d(ground_mesh),
            MeshMaterial3d(ground_material),
            Transform::from_xyz(0.0, -0.015, 0.0),
        ));

        spawn_review_block(
            &mut commands,
            &face_mesh,
            Vec3::new(-1.8, block_size * 0.5, 0.0),
            block_size,
            "Oak Log — source side + end-grain",
            &oak_side_on,
            &oak_side_off,
            &oak_top_on,
            &oak_top_off,
        );
        spawn_review_block(
            &mut commands,
            &face_mesh,
            Vec3::new(-0.6, block_size * 0.5, 0.0),
            block_size,
            "Oak Planks",
            &planks_on,
            &planks_off,
            &planks_on,
            &planks_off,
        );
        spawn_review_block(
            &mut commands,
            &face_mesh,
            Vec3::new(0.6, block_size * 0.5, 0.0),
            block_size,
            "Sponge",
            &sponge_on,
            &sponge_off,
            &sponge_on,
            &sponge_off,
        );
        spawn_review_block(
            &mut commands,
            &face_mesh,
            Vec3::new(1.8, block_size * 0.5, 0.0),
            block_size,
            "Wet Sponge — test-only material clone using owner Wet Sponge maps",
            &wet_sponge_on,
            &wet_sponge_off,
            &wet_sponge_on,
            &wet_sponge_off,
        );

        commands.spawn((
            Name::new("Owner PBR review camera"),
            Camera3d::default(),
            bevy::camera::Exposure { ev100: 14.0 },
            AmbientLight {
                color: Color::WHITE,
                brightness: 100.0,
                ..default()
            },
            Camera {
                clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.025, 0.04)),
                ..default()
            },
            Msaa::Off,
            bevy::core_pipeline::tonemapping::Tonemapping::KhronosPbrNeutral,
            bevy::core_pipeline::tonemapping::DebandDither::Disabled,
            ReviewCamera,
            Transform::IDENTITY,
        ));
        commands.spawn((
            Name::new("Owner PBR review key light"),
            DirectionalLight {
                illuminance: 64_000.0,
                shadow_maps_enabled: true,
                ..default()
            },
            Transform::from_xyz(4.5, 2.4, 3.0).looking_at(Vec3::new(0.0, 0.4, 0.0), Vec3::Y),
        ));

        state.scene_ready = true;
        state.parallax_enabled = true;
        info!(
            "Owner PBR review scene ready: left-to-right Oak Log, Oak Planks, Sponge, Wet Sponge (test-only config clone). P toggles Relief parallax; arrow keys orbit; PageUp/PageDown zoom. Geometry is test-only full-cube preview geometry, not source models or catalogue registrations."
        );
    }

    fn review_camera_controls(
        keys: Res<ButtonInput<KeyCode>>,
        time: Res<Time>,
        orbit: ResMut<ReviewOrbit>,
        mut cameras: Query<&mut Transform, With<ReviewCamera>>,
    ) {
        let mut orbit = orbit;
        let Ok(mut camera) = cameras.single_mut() else {
            return;
        };
        let delta = time.delta_secs();
        let turn = 0.75 * delta;
        if keys.pressed(KeyCode::ArrowLeft) {
            orbit.yaw -= turn;
        }
        if keys.pressed(KeyCode::ArrowRight) {
            orbit.yaw += turn;
        }
        if keys.pressed(KeyCode::ArrowUp) {
            orbit.pitch = (orbit.pitch + turn).clamp(0.08, 0.85);
        }
        if keys.pressed(KeyCode::ArrowDown) {
            orbit.pitch = (orbit.pitch - turn).clamp(0.08, 0.85);
        }
        if keys.pressed(KeyCode::PageUp) {
            orbit.distance = (orbit.distance - 2.0 * delta).clamp(2.8, 8.0);
        }
        if keys.pressed(KeyCode::PageDown) {
            orbit.distance = (orbit.distance + 2.0 * delta).clamp(2.8, 8.0);
        }

        let horizontal = orbit.distance * orbit.pitch.cos();
        camera.translation = orbit.target
            + Vec3::new(
                horizontal * orbit.yaw.sin(),
                orbit.distance * orbit.pitch.sin(),
                horizontal * orbit.yaw.cos(),
            );
        camera.look_at(orbit.target, Vec3::Y);
    }

    fn toggle_review_parallax(
        keys: Res<ButtonInput<KeyCode>>,
        mut state: ResMut<ReviewSceneState>,
        mut faces: Query<(&ReviewFaceMaterial, &mut MeshMaterial3d<StandardMaterial>)>,
        mut windows: Query<&mut Window, With<PrimaryWindow>>,
    ) {
        if !keys.just_pressed(KeyCode::KeyP) || !state.scene_ready {
            return;
        }
        state.parallax_enabled = !state.parallax_enabled;
        for (choice, mut material) in &mut faces {
            material.0 = if state.parallax_enabled {
                choice.parallax_on.clone()
            } else {
                choice.parallax_off.clone()
            };
        }
        let mode = if state.parallax_enabled { "ON" } else { "OFF" };
        for mut window in &mut windows {
            window.title = format!(
                "Owner PBR Review — Oak Log / Oak Planks / Sponge / Wet Sponge — Relief Parallax {mode} — P toggles"
            );
        }
        info!("Owner PBR review: Relief parallax {mode}");
    }

    pub(crate) fn run_owner_pbr_review() -> anyhow::Result<()> {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = project_root.join("assets");
        let mut config = RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )?;

        config
            .blocks
            .blocks
            .retain(|key, _| matches!(key.as_str(), "oak_log" | "oak_planks" | "sponge"));
        // Wet Sponge is deliberately added only to this in-memory review config clone.
        let mut wet_sponge = config
            .blocks
            .blocks
            .get("sponge")
            .expect("Sponge material settings must exist for test-only Wet Sponge review")
            .clone();
        wet_sponge.textures.albedo = "textures/block/wet_sponge.png".to_owned();
        wet_sponge.textures.normal = Some("textures/block/wet_sponge_n.png".to_owned());
        wet_sponge.textures.specular = Some("textures/block/wet_sponge_s.png".to_owned());
        wet_sponge.textures.face_variants.clear();
        config
            .blocks
            .blocks
            .insert("wet_sponge".to_owned(), wet_sponge);
        config.blocks.selection_order = vec![
            "oak_log".to_owned(),
            "oak_planks".to_owned(),
            "sponge".to_owned(),
            "wet_sponge".to_owned(),
        ];
        assert_eq!(config.blocks.blocks.len(), 4);

        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: assets_root.to_string_lossy().into_owned(),
                    mode: AssetMode::Unprocessed,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Owner PBR Review - Oak Log / Oak Planks / Sponge / Wet Sponge - Relief Parallax ON - P toggles".to_owned(),
                        resolution: (1600u32, 900u32).into(),
                        ..default()
                    }),
                    ..default()
                }),
        );
        app.insert_resource(config)
            .insert_resource(ReviewSceneState::default())
            .insert_resource(ReviewOrbit::default())
            .insert_resource(ClearColor(Color::srgb(0.025, 0.035, 0.05)))
            .add_systems(
                Update,
                (
                    complete_texture_loads,
                    setup_review_scene,
                    review_camera_controls,
                    toggle_review_parallax,
                )
                    .chain(),
            );
        register_block_material_texture_loading(&mut app);

        println!(
            "Opening isolated owner PBR review window. Left-to-right: Oak Log, Oak Planks, Sponge. P toggles Relief parallax; arrow keys orbit; PageUp/PageDown zoom. Close the window to end the review build."
        );
        let _exit = app.run();
        assert!(
            app.world().resource::<ReviewSceneState>().scene_ready,
            "review window closed before production source-PBR materials and blocks were prepared"
        );
        Ok(())
    }
}

#[cfg(test)]
mod compiled_texture_manifest_tests {
    use super::{
        BlockMaterials, BlockTextureHandles, PendingBlockTextures, complete_texture_loads,
        register_block_material_texture_loading, resolve_compiled_texture_paths,
    };
    use crate::config::RuntimeConfig;
    use bevy::{
        asset::{AssetApp, AssetMode, AssetPlugin},
        image::{ImageLoader, ImagePlugin},
        prelude::{App, MinimalPlugins, StandardMaterial, Startup, Update},
    };
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        process,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn temp_directory() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "terrain-runtime-manifest-{}-{nonce}",
            process::id()
        ));
        fs::create_dir_all(&path).expect("temporary fixture directory must be writable");
        path
    }

    fn write_product(root: &std::path::Path, block_id: &str, face: Option<&str>) {
        fs::create_dir_all(root).expect("product directory must be created");
        for filename in [
            "albedo.ktx2",
            "normal_rg.ktx2",
            "depth.ktx2",
            "metallic_roughness_rg.ktx2",
        ] {
            fs::write(root.join(filename), b"fixture-product")
                .expect("fixture output must be created");
        }
        let outputs = json!({
            "albedo": "albedo.ktx2",
            "normal": "normal_rg.ktx2",
            "depth": "depth.ktx2",
            "metallic_roughness": "metallic_roughness_rg.ktx2"
        });
        let manifest = json!({
            "schema_version": 1,
            "compiler_version": 10,
            "block_id": block_id,
            "face": face,
            "material_id": face.map(|face| format!("{block_id}::{face}"))
                .unwrap_or_else(|| block_id.to_owned()),
            "dimensions": [16, 16],
            "normal_compiled": true,
            "specular_compiled": true,
            "outputs": outputs
        });
        fs::write(
            root.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn manifest_resolves_independent_base_and_face_products() {
        let root = temp_directory();
        let base = root.join("textures/compiled/grass_block");
        let side = base.join("faces/side");
        write_product(&base, "grass_block", None);
        write_product(&side, "grass_block", Some("side"));

        let base_paths = resolve_compiled_texture_paths(&base, "grass_block", None, true, true)
            .expect("valid base manifest should resolve")
            .expect("base product manifest should select KTX2");
        let face_paths =
            resolve_compiled_texture_paths(&side, "grass_block", Some("side"), true, true)
                .expect("valid face manifest should resolve")
                .expect("face product manifest should select KTX2");

        assert_eq!(base_paths["albedo"], PathBuf::from("albedo.ktx2"));
        assert_eq!(face_paths["albedo"], PathBuf::from("albedo.ktx2"));
        assert_ne!(base, side, "base and face products have distinct roots");
        assert_eq!(
            face_paths.keys().cloned().collect::<Vec<_>>(),
            vec![
                "albedo".to_owned(),
                "depth".to_owned(),
                "metallic_roughness".to_owned(),
                "normal".to_owned(),
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_absence_uses_legacy_png_but_invalid_or_incomplete_manifest_fails_closed() {
        let root = temp_directory();
        let legacy = root.join("textures/compiled/stone");
        fs::create_dir_all(&legacy).unwrap();
        assert_eq!(
            resolve_compiled_texture_paths(&legacy, "stone", None, false, false).unwrap(),
            None
        );

        let face = root.join("textures/compiled/grass_block/faces/top");
        write_product(&face, "grass_block", Some("top"));
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(face.join("manifest.json")).unwrap()).unwrap();
        manifest["outputs"]["albedo"] = json!("../../unrelated/albedo.ktx2");
        fs::write(
            face.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        assert!(
            resolve_compiled_texture_paths(&face, "grass_block", Some("top"), true, true).is_err(),
            "traversal paths must not resolve outside the face product"
        );

        write_product(&face, "grass_block", Some("top"));
        fs::remove_file(face.join("depth.ktx2")).unwrap();
        assert!(
            resolve_compiled_texture_paths(&face, "grass_block", Some("top"), true, true).is_err(),
            "a present manifest with a missing required output is a hard product failure"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_rejects_invalid_base_manifest_without_queuing_png_handles() {
        let root = temp_directory();
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = root.join("assets");
        let invalid_product = assets_root.join("textures/compiled/andesite");
        fs::create_dir_all(&invalid_product).unwrap();
        fs::write(invalid_product.join("manifest.json"), b"{invalid json")
            .expect("the invalid compiled manifest fixture must be writable");

        let mut config = RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("the repository runtime configuration must load");
        config
            .blocks
            .blocks
            .retain(|id, _| matches!(id.as_str(), "andesite" | "clay"));
        assert!(config.blocks.blocks.contains_key("andesite"));
        // This regression verifies source-handle selection, not image decoding. Leave
        // source PNGs absent so AssetServer cannot retain file handles after the assertions.

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin {
                file_path: assets_root.to_string_lossy().into_owned(),
                mode: AssetMode::Unprocessed,
                ..Default::default()
            })
            .add_plugins(ImagePlugin::default())
            .register_asset_loader(ImageLoader::new(bevy::image::CompressedImageFormats::NONE))
            .insert_resource(config);
        register_block_material_texture_loading(&mut app);
        app.update();

        {
            let pending = app.world().resource::<PendingBlockTextures>();
            assert!(
                pending
                    .failures
                    .get("andesite")
                    .is_some_and(|error| error.contains("invalid JSON")),
                "a present malformed base manifest must be recorded as a product failure"
            );
            assert!(
                !pending.sources.contains_key("andesite"),
                "a rejected compiled product must not queue legacy albedo/companion handles"
            );
            assert!(
                matches!(
                    pending.sources.get("clay"),
                    Some(BlockTextureHandles::Source(_))
                ),
                "absence of a compiled manifest must retain the legacy PNG compatibility path"
            );
        }

        drop(app);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn update_completes_invalid_base_manifest_without_waiting_for_png_fallback_assets() {
        let root = temp_directory();
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let assets_root = root.join("assets");
        let invalid_product = assets_root.join("textures/compiled/andesite");
        fs::create_dir_all(&invalid_product).unwrap();
        fs::write(invalid_product.join("manifest.json"), b"{invalid json")
            .expect("the invalid compiled manifest fixture must be writable");

        let mut config = RuntimeConfig::load(
            project_root.join("data"),
            assets_root.clone(),
            project_root
                .join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("the repository runtime configuration must load");
        config.blocks.blocks.retain(|id, _| id == "andesite");
        let andesite = config
            .blocks
            .blocks
            .get("andesite")
            .expect("the malformed-manifest block must remain configured");
        let missing_source_albedo = assets_root.join(&andesite.textures.albedo);
        assert!(
            !missing_source_albedo.exists(),
            "the fixture must not contain a source PNG that could mask a fallback request"
        );

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin {
                file_path: assets_root.to_string_lossy().into_owned(),
                mode: AssetMode::Unprocessed,
                ..Default::default()
            })
            .add_plugins(ImagePlugin::default())
            .register_asset_loader(ImageLoader::new(bevy::image::CompressedImageFormats::NONE))
            .init_asset::<StandardMaterial>()
            .insert_resource(config);
        register_block_material_texture_loading(&mut app);
        app.add_systems(Update, complete_texture_loads);

        // Run the real Startup and Update systems directly, without ticking AssetServer's
        // asset-processing schedules between them. If the rejected product queued a missing
        // source-PNG handle, complete_texture_loads would observe it as NotLoaded/Loading and
        // leave the shared readiness barrier pending.
        app.finish();
        app.cleanup();
        app.world_mut().run_schedule(Startup);

        {
            let pending = app.world().resource::<PendingBlockTextures>();
            assert!(pending.started, "the production Startup loader must run");
            assert!(
                pending
                    .failures
                    .get("andesite")
                    .is_some_and(|error| error.contains("invalid JSON")),
                "the malformed compiled base product must be rejected at Startup"
            );
            assert!(
                pending.sources.is_empty(),
                "the rejected base product must not enqueue source PNG handles"
            );
            assert!(
                pending.face_sources.is_empty(),
                "the isolated base fixture must not enqueue face source handles"
            );
        }

        app.world_mut().run_schedule(Update);

        {
            let pending = app.world().resource::<PendingBlockTextures>();
            let materials = app.world().resource::<BlockMaterials>();
            assert!(
                pending.completed,
                "the production material-completion system must finish without waiting for unused PNG assets"
            );
            assert!(
                materials.ready,
                "the material resource must reach its terminal ready state"
            );
            assert!(
                materials.materials.is_empty(),
                "a rejected compiled product must not install a fallback material"
            );
            assert!(
                materials
                    .failures
                    .get("andesite")
                    .is_some_and(|error| error.contains("invalid JSON")),
                "the Startup rejection must propagate into the published BlockMaterials failure map"
            );
        }

        drop(app);
        fs::remove_dir_all(root).unwrap();
    }
}
