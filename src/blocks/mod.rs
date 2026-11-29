use std::collections::{BTreeMap, BTreeSet};

use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

use crate::{
    config::{BlockBehavior, BlockDefinition, PbrTextureFormat, RuntimeConfig},
    engine::AppMode,
    grid::GridSpec,
    persistence::{PersistedBlockCell, PersistedTerrainExcavation, WorldStateFile},
    ui::MenuState,
    world::WorldOrigin,
};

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
    /// Columns changed since the last terrain-mesh refresh.
    dirty_columns: BTreeSet<(i64, i64)>,
    revision: u64,
}

impl BlockWorld {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn dirty_columns(&self) -> impl Iterator<Item = (i64, i64)> + '_ {
        self.dirty_columns.iter().copied()
    }

    pub(crate) fn clear_dirty_columns(&mut self) {
        self.dirty_columns.clear();
    }

    pub(crate) fn column(&self, x: i64, z: i64) -> Option<&[BlockParcel]> {
        self.columns.get(&(x, z)).map(Vec::as_slice)
    }

    pub(crate) fn excavation_depth(&self, x: i64, z: i64) -> f32 {
        self.excavation_depths.get(&(x, z)).copied().unwrap_or(0.0)
    }

    pub(crate) fn top_block_id(&self, x: i64, z: i64) -> Option<&str> {
        self.column(x, z)?
            .last()
            .map(|parcel| parcel.block_id.as_str())
    }

    pub(crate) fn column_height(&self, x: i64, z: i64, catalog: &RuntimeConfig) -> f32 {
        self.columns.get(&(x, z)).map_or(0.0, |parcels| {
            parcels.iter().fold(0.0, |height, parcel| {
                let Some(definition) = catalog.blocks.blocks.get(&parcel.block_id) else {
                    return height;
                };
                let placements =
                    (parcel.mass_units / f64::from(definition.mass_per_placement)) as f32;
                height + definition.height_per_placement_m * placements
            })
        })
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
        self.dirty_columns.clear();
        self.dirty_columns.extend(self.columns.keys().copied());
        self.dirty_columns
            .extend(self.excavation_depths.keys().copied());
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
            self.dirty_columns
                .insert((excavation.coordinate_xz[0], excavation.coordinate_xz[1]));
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
            self.dirty_columns.insert(coordinate);
        }
        self.world_id = world_id.to_owned();
        if !config.blocks.blocks.contains_key(&self.active_block_id) {
            self.active_block_id = config
                .blocks
                .selectable_block_id(0)
                .unwrap_or_default()
                .to_owned();
        }
        self.revision = self.revision.wrapping_add(1);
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
        self.dirty_columns.insert(from);
        self.dirty_columns.insert(to);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    fn deposit(&mut self, coordinate: (i64, i64), definition: &BlockDefinition, block_id: &str) {
        let placement_mass = f64::from(definition.mass_per_placement);
        let available_mass = self.inventory.get(block_id).copied().unwrap_or(0.0);
        // Reuse returned material only when the inventory can fund a whole placement.
        // A partial inventory balance must not be silently consumed while also creating
        // a full 0.25-unit placement from the player's external supply.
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
        self.dirty_columns.insert(coordinate);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Apply a bounded rectangular fill as stacked surface material columns.
    /// This is a developer command path; it intentionally creates material mass.
    pub(crate) fn fill_rectangle(
        &mut self,
        minimum_xz: (i64, i64),
        maximum_xz: (i64, i64),
        parcel: &BlockParcel,
    ) -> Result<usize, String> {
        const MAX_FILL_CELLS: i128 = 65_536;

        if minimum_xz.0 > maximum_xz.0 || minimum_xz.1 > maximum_xz.1 {
            return Err("fill bounds must be ordered from minimum to maximum".to_owned());
        }
        if parcel.block_id.trim().is_empty()
            || !parcel.mass_units.is_finite()
            || parcel.mass_units <= 0.0
        {
            return Err("fill material and mass must be valid and positive".to_owned());
        }

        let width = i128::from(maximum_xz.0) - i128::from(minimum_xz.0) + 1;
        let depth = i128::from(maximum_xz.1) - i128::from(minimum_xz.1) + 1;
        let cell_count = width
            .checked_mul(depth)
            .filter(|count| *count <= MAX_FILL_CELLS)
            .ok_or_else(|| "fill exceeds the 65,536-column safety limit".to_owned())?;

        for z in minimum_xz.1..=maximum_xz.1 {
            for x in minimum_xz.0..=maximum_xz.0 {
                let coordinate = (x, z);
                self.push_parcel(coordinate, parcel.clone());
                self.dirty_columns.insert(coordinate);
            }
        }

        self.revision = self.revision.wrapping_add(1);
        Ok(cell_count as usize)
    }

    /// Remove one deterministic terrain slice and return its material to inventory.
    pub(crate) fn excavate_surface(
        &mut self,
        coordinate: (i64, i64),
        depth_m: f32,
        parcel: BlockParcel,
    ) -> Result<f32, String> {
        const MAX_EXCAVATION_DEPTH_M: f32 = 512.0;

        if parcel.block_id.trim().is_empty()
            || !parcel.mass_units.is_finite()
            || parcel.mass_units <= 0.0
            || !depth_m.is_finite()
            || depth_m <= 0.0
        {
            return Err(
                "excavation depth and recovered material must be valid and positive".to_owned(),
            );
        }

        let updated_depth = self.excavation_depth(coordinate.0, coordinate.1) + depth_m;
        if !updated_depth.is_finite() || updated_depth > MAX_EXCAVATION_DEPTH_M {
            return Err(
                "terrain excavation reached the 512 m safety limit for this column".to_owned(),
            );
        }

        self.excavation_depths.insert(coordinate, updated_depth);
        self.add_to_inventory(parcel);
        self.dirty_columns.insert(coordinate);
        self.revision = self.revision.wrapping_add(1);
        Ok(updated_depth)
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
        self.dirty_columns.insert(coordinate);
        self.revision = self.revision.wrapping_add(1);
        Some(removed)
    }
}

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BlockUpdateSet;

#[derive(Resource, Default)]
pub(crate) struct BlockMaterials {
    pub(crate) materials: BTreeMap<String, Handle<StandardMaterial>>,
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
    normal: Handle<Image>,
    specular: Handle<Image>,
    occlusion: Option<Handle<Image>>,
}

#[derive(Resource, Default)]
struct PendingBlockTextures {
    sources: BTreeMap<String, SourceTextureHandles>,
    started: bool,
    completed: bool,
}

pub struct BlockPlugin;

impl Plugin for BlockPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BlockWorld>()
            .init_resource::<BlockMaterials>()
            .init_resource::<PendingBlockTextures>()
            .add_systems(Startup, begin_texture_loads)
            .add_systems(
                Update,
                (
                    sync_block_world,
                    complete_texture_loads,
                    choose_active_block,
                    interact_with_terrain,
                )
                    .chain()
                    .after(crate::camera::CameraUpdateSet)
                    .after(crate::world::ChunkStreamingUpdateSet)
                    .in_set(BlockUpdateSet),
            )
            .add_systems(FixedUpdate, settle_granular_blocks);
    }
}

fn begin_texture_loads(
    config: Res<RuntimeConfig>,
    asset_server: Res<AssetServer>,
    mut pending: ResMut<PendingBlockTextures>,
) {
    for (id, definition) in &config.blocks.blocks {
        let handles = SourceTextureHandles {
            albedo: asset_server
                .load_builder()
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.is_srgb = true;
                    settings.asset_usage =
                        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
                })
                .load(definition.textures.albedo.clone()),
            normal: asset_server
                .load_builder()
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.is_srgb = false;
                    settings.asset_usage =
                        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
                })
                .load(definition.textures.normal.clone()),
            specular: asset_server
                .load_builder()
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.is_srgb = false;
                    settings.asset_usage =
                        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
                })
                .load(definition.textures.specular.clone()),
            occlusion: definition.textures.occlusion.as_ref().map(|path| {
                asset_server
                    .load_builder()
                    .with_settings(|settings: &mut ImageLoaderSettings| {
                        settings.is_srgb = false;
                        settings.asset_usage =
                            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
                    })
                    .load(path.clone())
            }),
        };
        pending.sources.insert(id.clone(), handles);
    }
    pending.started = true;
}

fn sync_block_world(
    config: Res<RuntimeConfig>,
    save: Res<WorldStateFile>,
    mut world: ResMut<BlockWorld>,
) {
    // Settings edits also mark RuntimeConfig changed; only a world switch or save-resource
    // replacement should reload the persisted block snapshot and discard no live edits.
    if world.world_id != config.world.id {
        world.load_state(&config.world.id, &save, &config);
    }
}

fn complete_texture_loads(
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

    let is_resolved = |id| {
        asset_server.is_loaded_with_dependencies(id)
            || matches!(
                asset_server.load_state(id),
                bevy::asset::LoadState::Failed(_)
            )
    };
    if pending.sources.values().any(|handles| {
        !is_resolved(handles.albedo.id())
            || !is_resolved(handles.normal.id())
            || !is_resolved(handles.specular.id())
            || handles
                .occlusion
                .as_ref()
                .is_some_and(|handle| !is_resolved(handle.id()))
    }) {
        return;
    }

    for (id, definition) in &config.blocks.blocks {
        let Some(handles) = pending.sources.get(id) else {
            continue;
        };
        {
            let Some(mut albedo) = image_assets.get_mut(&handles.albedo) else {
                warn!("Block '{id}' albedo texture could not be loaded; using fallback PBR");
                continue;
            };
            if !ensure_rgba8_mip_chain(
                &mut albedo,
                MipSemantic::SrgbColor,
                TextureFormat::Rgba8UnormSrgb,
            ) {
                warn!(
                    "Block '{id}' albedo texture does not expose supported RGBA8 sRGB data; using linear filtering without generated mipmaps"
                );
                albedo.sampler = terrain_texture_sampler();
            }
        }

        let source_maps = image_assets.get(&handles.normal).and_then(|normal| {
            let specular = image_assets.get(&handles.specular)?;
            if normal.texture_descriptor.format != TextureFormat::Rgba8Unorm
                || specular.texture_descriptor.format != TextureFormat::Rgba8Unorm
            {
                return None;
            }
            Some((
                normal.texture_descriptor.size.width,
                normal.texture_descriptor.size.height,
                normal.data.clone()?,
                specular.data.clone()?,
                specular.texture_descriptor.size.width,
                specular.texture_descriptor.size.height,
            ))
        });
        let Some((width, height, normal_bytes, specular_bytes, specular_width, specular_height)) =
            source_maps
        else {
            warn!(
                "Block '{id}' normal/specular maps are unavailable or unsupported; keeping the authored albedo and generating fallback normal/depth maps"
            );
            let material = procedural_fallback_material_with_albedo(
                id,
                definition,
                handles.albedo.clone(),
                &mut image_assets,
                &mut standard_materials,
            );
            output.materials.insert(id.clone(), material);
            continue;
        };
        if width == 0
            || height == 0
            || specular_width != width
            || specular_height != height
            || normal_bytes.len() != width as usize * height as usize * 4
            || specular_bytes.len() != width as usize * height as usize * 4
        {
            warn!(
                "Block '{id}' normal and specular maps are not matching RGBA8 textures; keeping the authored albedo and generating fallback normal/depth maps"
            );
            let material = procedural_fallback_material_with_albedo(
                id,
                definition,
                handles.albedo.clone(),
                &mut image_assets,
                &mut standard_materials,
            );
            output.materials.insert(id.clone(), material);
            continue;
        }

        let occlusion_source = handles.occlusion.as_ref().and_then(|handle| {
            let image = image_assets.get(handle)?;
            if image.texture_descriptor.format != TextureFormat::Rgba8Unorm {
                return None;
            }
            Some((
                image.texture_descriptor.size.width,
                image.texture_descriptor.size.height,
                image.data.clone()?,
            ))
        });

        let decoded = match definition.textures.pbr_format {
            PbrTextureFormat::OldPbr => decode_old_pbr_maps(&normal_bytes, &specular_bytes),
            PbrTextureFormat::LabPbr => {
                warn!(
                    "Block '{id}' declares LabPBR, which is not yet supported; keeping the authored albedo and generating fallback normal/depth maps"
                );
                None
            }
        };
        let Some(decoded) = decoded else {
            warn!(
                "Block '{id}' PBR maps could not be decoded; keeping the authored albedo and generating fallback normal/depth maps"
            );
            let material = procedural_fallback_material_with_albedo(
                id,
                definition,
                handles.albedo.clone(),
                &mut image_assets,
                &mut standard_materials,
            );
            output.materials.insert(id.clone(), material);
            continue;
        };

        let extent = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
        let normal_map = image_assets.add(image_with_rgba8_mip_chain(
            extent,
            decoded.normal,
            TextureFormat::Rgba8Unorm,
            MipSemantic::TangentNormal,
            usage,
        ));
        let depth_map = image_assets.add(image_with_r8_mip_chain(extent, decoded.depth, usage));
        let metallic_roughness_map = image_assets.add(image_with_rgba8_mip_chain(
            extent,
            decoded.metallic_roughness,
            TextureFormat::Rgba8Unorm,
            MipSemantic::Linear,
            usage,
        ));
        let emissive_map = image_assets.add(image_with_rgba8_mip_chain(
            extent,
            decoded.emissive,
            TextureFormat::Rgba8Unorm,
            MipSemantic::Linear,
            usage,
        ));

        let occlusion_map = match occlusion_source {
            Some((ao_width, ao_height, ao_bytes))
                if ao_width == width
                    && ao_height == height
                    && ao_bytes.len() == width as usize * height as usize * 4 =>
            {
                Some(image_assets.add(image_with_rgba8_mip_chain(
                    extent,
                    ao_bytes,
                    TextureFormat::Rgba8Unorm,
                    MipSemantic::Linear,
                    usage,
                )))
            }
            Some(_) => {
                warn!(
                    "Block '{id}' occlusion map must be a matching linear RGBA8 image; omitting AO"
                );
                None
            }
            None if handles.occlusion.is_some() => {
                warn!("Block '{id}' occlusion map could not be read as linear RGBA8; omitting AO");
                None
            }
            None => None,
        };

        let material = standard_materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(handles.albedo.clone()),
            uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(
                1.0 / definition.textures.texture_scale_m,
            )),
            normal_map_texture: Some(normal_map),
            flip_normal_map_y: definition.textures.normal_map_y_flip,
            metallic_roughness_texture: Some(metallic_roughness_map),
            emissive: bevy::color::LinearRgba::WHITE,
            emissive_texture: Some(emissive_map),
            occlusion_texture: occlusion_map,
            metallic: 1.0,
            perceptual_roughness: 1.0,
            reflectance: 0.5,
            depth_map: Some(depth_map),
            parallax_depth_scale: definition.textures.parallax_depth_scale,
            parallax_mapping_method: ParallaxMappingMethod::Relief {
                max_steps: definition.textures.parallax_relief_steps,
            },
            max_parallax_layer_count: definition.textures.parallax_layers,
            ..default()
        });
        if let Some(albedo) = image_assets.get(&handles.albedo) {
            let size = albedo.texture_descriptor.size;
            info!(
                "Block '{id}' loaded authored albedo {}x{} with {} mip levels and matching {}x{} normal/specular maps; Relief parallax depth={:.3}, steps={}",
                size.width,
                size.height,
                albedo.texture_descriptor.mip_level_count,
                width,
                height,
                definition.textures.parallax_depth_scale,
                definition.textures.parallax_relief_steps
            );
        }
        output.materials.insert(id.clone(), material);
    }

    for (id, definition) in &config.blocks.blocks {
        if output.materials.contains_key(id) {
            continue;
        }
        warn!(
            "Block '{id}' is using a fallback PBR material because its texture maps are unavailable or unsupported"
        );
        let material = procedural_fallback_material(
            id,
            definition,
            &mut image_assets,
            &mut standard_materials,
        );
        output.materials.insert(id.clone(), material);
    }

    output.ready = true;
    pending.completed = true;
    info!(
        "Loaded {} terrain block PBR material sets",
        output.materials.len()
    );
}

const FALLBACK_TEXTURE_EDGE: usize = 128;

/// Build a real, tileable tangent-space material when a project's authored texture set is absent.
/// The generated maps are deterministic per block ID and remain runtime assets (no source PNGs).
fn procedural_fallback_material(
    id: &str,
    definition: &BlockDefinition,
    image_assets: &mut Assets<Image>,
    standard_materials: &mut Assets<StandardMaterial>,
) -> Handle<StandardMaterial> {
    let (albedo_bytes, normal_bytes, depth_bytes) =
        generate_procedural_block_maps(id, definition.textures.fallback_color_srgba);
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
    let depth = image_assets.add(image_with_r8_mip_chain(extent, depth_bytes, usage));

    info!(
        "Block '{id}' generated {FALLBACK_TEXTURE_EDGE}x{FALLBACK_TEXTURE_EDGE} procedural fallback PBR maps; Relief parallax depth={:.3}, steps={}",
        definition.textures.parallax_depth_scale,
        definition.textures.parallax_relief_steps
    );
    standard_materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(albedo),
        uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(
            1.0 / definition.textures.texture_scale_m,
        )),
        normal_map_texture: Some(normal),
        flip_normal_map_y: definition.textures.normal_map_y_flip,
        depth_map: Some(depth),
        parallax_depth_scale: definition.textures.parallax_depth_scale,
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

/// Preserve a successfully loaded authored albedo when companion OptiFine PBR maps are
/// unavailable. Only the missing normal/height response is synthesized.
fn procedural_fallback_material_with_albedo(
    id: &str,
    definition: &BlockDefinition,
    authored_albedo: Handle<Image>,
    image_assets: &mut Assets<Image>,
    standard_materials: &mut Assets<StandardMaterial>,
) -> Handle<StandardMaterial> {
    let material = procedural_fallback_material(id, definition, image_assets, standard_materials);
    if let Some(mut material_asset) = standard_materials.get_mut(&material) {
        material_asset.base_color_texture = Some(authored_albedo);
    }
    material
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
    if let Some(id) = selected_index
        .and_then(|index| config.blocks.selectable_block_id(index))
        .filter(|id| config.blocks.blocks.contains_key(*id))
    {
        world.active_block_id = id.to_owned();
        info!("Selected terrain block '{id}'");
    }
}

/// Input resources are injected individually by Bevy's system parameter model.
#[allow(clippy::too_many_arguments)]
fn interact_with_terrain(
    buttons: Res<ButtonInput<MouseButton>>,
    mode: Res<State<AppMode>>,
    menu: Res<MenuState>,
    console: Res<crate::console::ConsoleState>,
    config: Res<RuntimeConfig>,
    grid: Res<GridSpec>,
    origin: Res<WorldOrigin>,
    mut world: ResMut<BlockWorld>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<crate::camera::FreeFlyCamera>>,
) {
    if *mode.get() != AppMode::Simulation || menu.visible || console.open {
        return;
    }
    let placing = buttons.just_pressed(MouseButton::Left);
    let removing = buttons.just_pressed(MouseButton::Middle);
    if !placing && !removing {
        return;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    let Some(cursor) = window.cursor_position() else {
        return;
    };
    let Some((camera, camera_transform)) = cameras.iter().next() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(camera_transform, cursor) else {
        return;
    };

    let absolute_origin = origin.0 + ray.origin.as_dvec3();
    let direction = ray.direction.as_vec3().as_dvec3().normalize_or_zero();
    if direction == bevy::math::DVec3::ZERO {
        return;
    }

    // The terrain is a deterministic heightfield. A bounded ray march avoids allocating a
    // collider query per cell and resolves the exact absolute grid coordinate for placement.
    let mut hit = None;
    let mut previous_clearance = f64::INFINITY;
    for step in 0..=4_096 {
        let distance = step as f64 * 0.25;
        let point = absolute_origin + direction * distance;
        let Ok(cell) = grid.world_to_cell(point) else {
            break;
        };
        let Some(base_height) = crate::terrain::sample_surface_height(&config, point.x, point.z)
        else {
            break;
        };
        let excavation = f64::from(world.excavation_depth(cell.x, cell.z));
        let overlay = f64::from(world.column_height(cell.x, cell.z, &config));
        let clearance = point.y - (base_height - excavation + overlay);
        if clearance <= 0.0 && (previous_clearance > 0.0 || step == 0) {
            hit = Some((cell.x, cell.z));
            break;
        }
        previous_clearance = clearance;
    }

    let Some(coordinate) = hit else {
        return;
    };
    if placing {
        let Some(definition) = config.blocks.blocks.get(&world.active_block_id).cloned() else {
            return;
        };
        let active_block_id = world.active_block_id.clone();
        world.deposit(coordinate, &definition, &active_block_id);
    } else if removing {
        if let Some(removed) = world.remove_top(coordinate, &config.blocks.blocks) {
            let block_id = removed.block_id.clone();
            let mass_units = removed.mass_units;
            world.add_to_inventory(removed);
            info!(
                "Removed {mass_units:.6} mass units of '{block_id}' at grid column {:?}; returned material to inventory",
                coordinate
            );
        } else {
            let cell_size = grid.cell_size_world_units();
            let cell_x =
                grid.origin_absolute_world_units().x + (coordinate.0 as f64 + 0.5) * cell_size;
            let cell_z =
                grid.origin_absolute_world_units().z + (coordinate.1 as f64 + 0.5) * cell_size;
            let excavation_depth = world.excavation_depth(coordinate.0, coordinate.1);
            let Some(block_id) = crate::terrain::sample_surface_block_id(
                &config,
                cell_x,
                cell_z,
                excavation_depth,
                cell_size,
            ) else {
                return;
            };
            let Some(definition) = config.blocks.blocks.get(&block_id) else {
                return;
            };
            let excavation_step = cell_size as f32;
            let mass_units = f64::from(definition.mass_per_placement)
                * f64::from(excavation_step / definition.height_per_placement_m);
            let parcel = BlockParcel {
                block_id: block_id.clone(),
                mass_units,
            };
            match world.excavate_surface(coordinate, excavation_step, parcel) {
                Ok(updated_depth) => info!(
                    "Excavated {block_id} at grid column {:?} to {:.2} m below generated surface; recovered {:.6} mass units",
                    coordinate, updated_depth, mass_units
                ),
                Err(error) => warn!("Could not excavate terrain at {:?}: {error}", coordinate),
            }
        }
    }
}

#[derive(Clone)]
struct TransferProposal {
    from: (i64, i64),
    to: (i64, i64),
    excess_slope: f32,
    mass_units: f64,
}

fn is_solid_overlay(
    top: Option<&BlockParcel>,
    definitions: &BTreeMap<String, BlockDefinition>,
) -> bool {
    top.and_then(|parcel| definitions.get(&parcel.block_id))
        .is_some_and(|definition| definition.behavior == BlockBehavior::Solid)
}

fn is_within_active_region(coordinate: (i64, i64), center: (i64, i64), radius_cells: u64) -> bool {
    coordinate.0.abs_diff(center.0) <= radius_cells
        && coordinate.1.abs_diff(center.1) <= radius_cells
}

fn slope_excess_height(
    source_height: f32,
    target_height: f32,
    angle_of_repose_degrees: f32,
    horizontal_distance: f32,
) -> f32 {
    source_height - target_height - angle_of_repose_degrees.to_radians().tan() * horizontal_distance
}

fn reserve_transfer_proposals(mut proposals: Vec<TransferProposal>) -> Vec<TransferProposal> {
    proposals.sort_by(|left, right| {
        right
            .excess_slope
            .total_cmp(&left.excess_slope)
            .then_with(|| left.from.cmp(&right.from))
            .then_with(|| left.to.cmp(&right.to))
    });

    let mut claimed_cells = BTreeSet::new();
    let mut accepted = Vec::with_capacity(proposals.len().min(512));
    for proposal in proposals {
        // A cell participates in at most one transfer per tick. Claim both endpoints so
        // concurrent moves cannot remove and refill the same column in an order-dependent way.
        if claimed_cells.contains(&proposal.from) || claimed_cells.contains(&proposal.to) {
            continue;
        }
        claimed_cells.insert(proposal.from);
        claimed_cells.insert(proposal.to);
        accepted.push(proposal);
        if accepted.len() >= 512 {
            break;
        }
    }
    accepted
}

/// Only active streamed-region cells are simulated; unloaded material remains conserved and dormant.
#[allow(clippy::too_many_arguments)]
fn settle_granular_blocks(
    time: Res<Time<Fixed>>,
    config: Res<RuntimeConfig>,
    grid: Res<GridSpec>,
    origin: Res<WorldOrigin>,
    cameras: Query<&Transform, With<crate::camera::FreeFlyCamera>>,
    mut elapsed: Local<f32>,
    mut world: ResMut<BlockWorld>,
) {
    *elapsed += time.delta_secs();
    if *elapsed < 0.05 {
        return;
    }
    *elapsed %= 0.05;
    if !matches!(
        config.world.generation.as_ref(),
        Some(crate::config::WorldGeneration::NaturalTerrain { .. })
    ) {
        return;
    }

    let chunk_size_cells = match config.world.generation.as_ref() {
        Some(crate::config::WorldGeneration::NaturalTerrain {
            chunk_size_cells, ..
        }) => i64::from(*chunk_size_cells),
        _ => return,
    };
    let camera_local = cameras.iter().next().map_or_else(
        || {
            (bevy::math::DVec3::from_array(config.engine.camera.spawn_position_m.map(f64::from))
                - origin.0)
                .as_vec3()
        },
        |transform| transform.translation,
    );
    let camera_absolute = origin.0 + camera_local.as_dvec3();
    let Ok(camera_cell) = grid.world_to_cell(camera_absolute) else {
        return;
    };
    let active_radius_cells = i64::from(config.engine.streaming.unload_radius_chunks)
        .saturating_add(1)
        .saturating_mul(chunk_size_cells);
    let active_radius_cells_u64 = u64::try_from(active_radius_cells).unwrap_or(u64::MAX);
    let active_min_x = camera_cell.x.saturating_sub(active_radius_cells);
    let active_max_x = camera_cell.x.saturating_add(active_radius_cells);

    const NEIGHBORS: [(i64, i64); 8] = [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];

    // Read one immutable snapshot to make transfer proposals independent of iteration order.
    // The borrow ends before the live block map is mutated; no full BTreeMap clone is needed.
    let proposals = {
        let snapshot = &world.columns;
        let mut proposals = Vec::new();

        // BTreeMap ordering is lexicographic by absolute X then Z. Restrict the scan
        // to active X stripes before filtering Z so distant saved columns aren't visited.
        for (&from, parcels) in snapshot.range((active_min_x, i64::MIN)..=(active_max_x, i64::MAX))
        {
            if !is_within_active_region(
                from,
                (camera_cell.x, camera_cell.z),
                active_radius_cells_u64,
            ) {
                continue;
            }
            let Some(parcel) = parcels.last() else {
                continue;
            };
            let Some(definition) = config.blocks.blocks.get(&parcel.block_id) else {
                continue;
            };
            if definition.behavior != BlockBehavior::Granular || definition.mobility <= 0.0 {
                continue;
            }

            let source_base = crate::terrain::sample_surface_height(
                &config,
                grid_cell_world_x(&config, from.0),
                grid_cell_world_z(&config, from.1),
            )
            .unwrap_or(0.0);
            let source_height = source_base as f32 - world.excavation_depth(from.0, from.1)
                + column_height_from_snapshot(snapshot, from, &config);

            let mut best: Option<((i64, i64), f32)> = None;
            for (dx, dz) in NEIGHBORS {
                let Some(nx) = from.0.checked_add(dx) else {
                    continue;
                };
                let Some(nz) = from.1.checked_add(dz) else {
                    continue;
                };
                let target_has_solid_overlay = is_solid_overlay(
                    snapshot.get(&(nx, nz)).and_then(|column| column.last()),
                    &config.blocks.blocks,
                );
                if target_has_solid_overlay {
                    continue;
                }

                let target_base = crate::terrain::sample_surface_height(
                    &config,
                    grid_cell_world_x(&config, nx),
                    grid_cell_world_z(&config, nz),
                )
                .unwrap_or(0.0);
                let target_height = target_base as f32 - world.excavation_depth(nx, nz)
                    + column_height_from_snapshot(snapshot, (nx, nz), &config);
                let distance = if dx != 0 && dz != 0 { 0.3535534 } else { 0.25 };
                let excess = slope_excess_height(
                    source_height,
                    target_height,
                    definition.angle_of_repose_degrees,
                    distance,
                );
                if excess > 0.001 && best.as_ref().is_none_or(|(_, current)| excess > *current) {
                    best = Some(((nx, nz), excess));
                }
            }
            if let Some((to, excess_slope)) = best {
                let mass_units = mass_for_slope_excess(
                    excess_slope,
                    parcel.mass_units,
                    definition.height_per_placement_m,
                    definition.mass_per_placement,
                    definition.mobility,
                );
                if mass_units > 1.0e-12 {
                    proposals.push(TransferProposal {
                        from,
                        to,
                        excess_slope: excess_slope * definition.mobility,
                        mass_units,
                    });
                }
            }
        }

        proposals
    };

    for proposal in reserve_transfer_proposals(proposals) {
        // Split only the live top parcel. Partial mass stays in the source column, while the
        // transferred fraction is merged into the destination when its top material matches.
        world.transfer_top_mass(proposal.from, proposal.to, proposal.mass_units);
    }
}

fn mass_for_slope_excess(
    excess_height_m: f32,
    available_mass_units: f64,
    height_per_placement_m: f32,
    mass_per_placement: f32,
    mobility: f32,
) -> f64 {
    if !excess_height_m.is_finite()
        || !available_mass_units.is_finite()
        || !height_per_placement_m.is_finite()
        || !mass_per_placement.is_finite()
        || height_per_placement_m <= 0.0
        || mass_per_placement <= 0.0
        || available_mass_units <= 0.0
        || mobility <= 0.0
    {
        return 0.0;
    }

    // Moving m units lowers the source and raises the destination by the same amount.
    // Divide the excess by twice the material's height-per-mass ratio to avoid overshooting.
    let height_per_mass = f64::from(height_per_placement_m) / f64::from(mass_per_placement);
    (f64::from(excess_height_m) * f64::from(mobility) / (2.0 * height_per_mass))
        .clamp(0.0, available_mass_units)
}
fn column_height_from_snapshot(
    columns: &BTreeMap<(i64, i64), Vec<BlockParcel>>,
    coordinate: (i64, i64),
    config: &RuntimeConfig,
) -> f32 {
    columns.get(&coordinate).map_or(0.0, |parcels| {
        parcels.iter().fold(0.0, |height, parcel| {
            let Some(definition) = config.blocks.blocks.get(&parcel.block_id) else {
                return height;
            };
            height
                + definition.height_per_placement_m
                    * (parcel.mass_units / f64::from(definition.mass_per_placement)) as f32
        })
    })
}

fn grid_cell_world_x(config: &RuntimeConfig, coordinate: i64) -> f64 {
    config.engine.grid.origin_absolute_world_units[0]
        + (coordinate as f64 + 0.5) * config.engine.grid.cell_size_world_units
}

fn grid_cell_world_z(config: &RuntimeConfig, coordinate: i64) -> f64 {
    config.engine.grid.origin_absolute_world_units[2]
        + (coordinate as f64 + 0.5) * config.engine.grid.cell_size_world_units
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

fn image_with_rgba8_mip_chain(
    extent: Extent3d,
    base_level: Vec<u8>,
    format: TextureFormat,
    semantic: MipSemantic,
    usage: RenderAssetUsages,
) -> Image {
    let (data, mip_level_count) =
        generate_rgba8_mip_chain(&base_level, extent.width, extent.height, semantic)
            .unwrap_or((base_level, 1));
    let mut image = Image::new(extent, TextureDimension::D2, data, format, usage);
    image.texture_descriptor.mip_level_count = mip_level_count;
    image.sampler = terrain_texture_sampler();
    image
}

fn image_with_r8_mip_chain(
    extent: Extent3d,
    base_level: Vec<u8>,
    usage: RenderAssetUsages,
) -> Image {
    let (data, mip_level_count) =
        generate_r8_mip_chain(&base_level, extent.width, extent.height).unwrap_or((base_level, 1));
    let mut image = Image::new(
        extent,
        TextureDimension::D2,
        data,
        TextureFormat::R8Unorm,
        usage,
    );
    image.texture_descriptor.mip_level_count = mip_level_count;
    image.sampler = terrain_texture_sampler();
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

fn generate_r8_mip_chain(base_level: &[u8], width: u32, height: u32) -> Option<(Vec<u8>, u32)> {
    let expected_bytes = width.checked_mul(height)? as usize;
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
        let mut next = Vec::with_capacity(next_width as usize * next_height as usize);
        for y in 0..next_height {
            for x in 0..next_width {
                let x0 = (x * 2).min(current_width - 1);
                let x1 = (x0 + 1).min(current_width - 1);
                let y0 = (y * 2).min(current_height - 1);
                let y1 = (y0 + 1).min(current_height - 1);
                let values = [
                    current[(y0 * current_width + x0) as usize],
                    current[(y0 * current_width + x1) as usize],
                    current[(y1 * current_width + x0) as usize],
                    current[(y1 * current_width + x1) as usize],
                ];
                let average =
                    values.iter().map(|value| u32::from(*value)).sum::<u32>() as f32 * 0.25;
                next.push(average.round().clamp(0.0, 255.0) as u8);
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
struct DecodedOldPbrMaps {
    normal: Vec<u8>,
    depth: Vec<u8>,
    metallic_roughness: Vec<u8>,
    emissive: Vec<u8>,
}

fn decode_old_pbr_maps(normal: &[u8], specular: &[u8]) -> Option<DecodedOldPbrMaps> {
    if normal.is_empty() || normal.len() != specular.len() {
        return None;
    }
    let (normal_pixels, normal_remainder) = normal.as_chunks::<4>();
    let (specular_pixels, specular_remainder) = specular.as_chunks::<4>();
    if !normal_remainder.is_empty() || !specular_remainder.is_empty() {
        return None;
    }

    let pixel_count = normal_pixels.len();
    let mut decoded_normal = vec![255_u8; normal.len()];
    let mut depth = vec![255_u8; pixel_count];
    let mut metallic_roughness = vec![255_u8; normal.len()];
    let mut emissive = vec![255_u8; normal.len()];

    for (index, (normal_pixel, specular_pixel)) in
        normal_pixels.iter().zip(specular_pixels.iter()).enumerate()
    {
        let offset = index * 4;

        // oldPBR stores the complete tangent-space normal in RGB and height in alpha.
        decoded_normal[offset..offset + 3].copy_from_slice(&normal_pixel[..3]);
        decoded_normal[offset + 3] = 255;
        // Bevy relief mapping expects white at the bottom and black at the top.
        depth[index] = 255_u8.saturating_sub(normal_pixel[3]);

        // Bevy reads perceptual roughness from G and metallic from B.
        metallic_roughness[offset] = 255;
        metallic_roughness[offset + 1] = 255_u8.saturating_sub(specular_pixel[0]);
        metallic_roughness[offset + 2] = specular_pixel[1];
        metallic_roughness[offset + 3] = 255;

        // The oldPBR blue channel is emission; Bevy's emissive map is greyscale.
        let emission = specular_pixel[2];
        emissive[offset] = emission;
        emissive[offset + 1] = emission;
        emissive[offset + 2] = emission;
        emissive[offset + 3] = 255;
    }

    Some(DecodedOldPbrMaps {
        normal: decoded_normal,
        depth,
        metallic_roughness,
        emissive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn single_channel_depth_mips_are_appended_and_averaged() {
        let (mips, count) = generate_r8_mip_chain(&[0, 0, 0, 255], 2, 2).unwrap();
        assert_eq!(count, 2);
        assert_eq!(mips, [0, 0, 0, 255, 64]);
    }

    #[test]
    fn old_pbr_channels_map_to_bevy_material_inputs() {
        let normal = [128, 64, 240, 200];
        let specular = [32, 96, 48, 255];
        let decoded = decode_old_pbr_maps(&normal, &specular).unwrap();

        assert_eq!(decoded.normal, [128, 64, 240, 255]);
        assert_eq!(decoded.depth, [55]);
        assert_eq!(decoded.metallic_roughness, [255, 223, 96, 255]);
        assert_eq!(decoded.emissive, [48, 48, 48, 255]);
    }

    #[test]
    fn old_pbr_decoder_rejects_mismatched_and_empty_images() {
        assert!(decode_old_pbr_maps(&[], &[]).is_none());
        assert!(decode_old_pbr_maps(&[1, 2, 3], &[1, 2, 3]).is_none());
        assert!(decode_old_pbr_maps(&[1, 2, 3, 4], &[1, 2, 3, 4, 5, 6, 7, 8]).is_none());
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
        assert!((removed.mass_units - 0.25).abs() < 1.0e-12);
        world.add_to_inventory(removed);

        assert!((world.column(0, 0).unwrap()[0].mass_units - 0.25).abs() < 1.0e-12);
        assert_eq!(world.inventory.get("dirt"), Some(&0.25));
        assert_eq!(world.to_persisted_inventory().get("dirt"), Some(&0.25));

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
        assert!((world.column(1, 0).unwrap()[0].mass_units - 0.25).abs() < 1.0e-12);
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
        assert!((world.column(0, 0).unwrap()[0].mass_units - 0.25).abs() < 1.0e-12);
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
    fn slope_excess_is_converted_to_a_fractional_conserved_mass() {
        let moved = mass_for_slope_excess(0.07, 0.25, 0.175, 0.25, 1.0);
        let expected = f64::from(0.07_f32) / (2.0 * f64::from(0.175_f32) / f64::from(0.25_f32));
        assert!((moved - expected).abs() < 1.0e-12);
        assert!(moved < 0.25);
        assert_eq!(mass_for_slope_excess(0.07, 0.25, 0.175, 0.25, 0.0), 0.0);
    }

    #[test]
    fn rectangular_fill_creates_dirty_surface_columns_with_conserved_parcel_mass() {
        let parcel = BlockParcel {
            block_id: "dirt".to_owned(),
            mass_units: 0.75,
        };
        let mut world = BlockWorld::default();

        let filled = world.fill_rectangle((-1, 2), (1, 3), &parcel).unwrap();

        assert_eq!(filled, 6);
        assert_eq!(world.revision(), 1);
        assert_eq!(world.dirty_columns().count(), 6);
        assert_eq!(world.column(-1, 2).unwrap()[0].mass_units, 0.75);
        assert_eq!(world.column(1, 3).unwrap()[0].block_id, "dirt");
        assert_eq!(
            world
                .columns
                .values()
                .flatten()
                .map(|item| item.mass_units)
                .sum::<f64>(),
            4.5
        );
    }

    #[test]
    fn rectangular_fill_rejects_unbounded_or_invalid_requests() {
        let parcel = BlockParcel {
            block_id: "stone".to_owned(),
            mass_units: 0.25,
        };
        let mut world = BlockWorld::default();

        assert!(world.fill_rectangle((1, 0), (0, 0), &parcel).is_err());
        assert!(
            world
                .fill_rectangle((0, 0), (300, 300), &parcel)
                .unwrap_err()
                .contains("safety limit")
        );
        assert!(
            world
                .fill_rectangle(
                    (0, 0),
                    (0, 0),
                    &BlockParcel {
                        block_id: "stone".to_owned(),
                        mass_units: f64::NAN,
                    }
                )
                .is_err()
        );
        assert_eq!(world.revision(), 0);
        assert_eq!(world.dirty_columns().count(), 0);
    }

    #[test]
    fn excavation_lowers_the_surface_and_returns_material_to_inventory() {
        let mut world = BlockWorld::default();
        let parcel = BlockParcel {
            block_id: "dirt".to_owned(),
            mass_units: 0.5,
        };

        let depth = world.excavate_surface((-4, 7), 0.25, parcel).unwrap();

        assert_eq!(depth, 0.25);
        assert_eq!(world.excavation_depth(-4, 7), 0.25);
        assert_eq!(world.inventory["dirt"], 0.5);
        assert_eq!(world.dirty_columns().collect::<Vec<_>>(), vec![(-4, 7)]);
        assert_eq!(
            world.to_persisted_excavations(),
            vec![PersistedTerrainExcavation {
                coordinate_xz: [-4, 7],
                depth_m: 0.25,
            }]
        );
    }

    #[test]
    fn excavation_rejects_invalid_depth_mass_and_excessive_depth() {
        let mut world = BlockWorld::default();
        let parcel = BlockParcel {
            block_id: "stone".to_owned(),
            mass_units: 0.25,
        };

        assert!(world.excavate_surface((0, 0), 0.0, parcel.clone()).is_err());
        assert!(
            world
                .excavate_surface((0, 0), f32::NAN, parcel.clone())
                .is_err()
        );
        assert!(
            world
                .excavate_surface((0, 0), 513.0, parcel.clone())
                .is_err()
        );
        assert!(
            world
                .excavate_surface(
                    (0, 0),
                    0.25,
                    BlockParcel {
                        block_id: "stone".to_owned(),
                        mass_units: f64::NAN,
                    }
                )
                .is_err()
        );
        assert_eq!(world.revision(), 0);
        assert!(world.excavation_depths.is_empty());
        assert!(world.inventory.is_empty());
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
        assert!((catalog.blocks["dirt"].mass_per_placement - 0.25).abs() < f32::EPSILON);
        assert!((catalog.blocks["stone"].mass_per_placement - 0.25).abs() < f32::EPSILON);
    }

    #[test]
    fn granular_transfer_reservations_keep_every_cell_exclusive() {
        let mut claimed_sources = std::collections::BTreeSet::new();
        let mut claimed_destinations = std::collections::BTreeSet::new();
        let proposals = [((0, 0), (1, 0)), ((2, 0), (1, 0)), ((1, 0), (2, 0))];
        let mut accepted = Vec::new();
        for (from, to) in proposals {
            if claimed_sources.contains(&from)
                || claimed_sources.contains(&to)
                || claimed_destinations.contains(&from)
                || claimed_destinations.contains(&to)
            {
                continue;
            }
            claimed_sources.insert(from);
            claimed_destinations.insert(from);
            claimed_sources.insert(to);
            claimed_destinations.insert(to);
            accepted.push((from, to));
        }
        assert_eq!(accepted, vec![((0, 0), (1, 0))]);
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
                mass_units: 0.4,
            },
        );

        let first = world.remove_top((-7, 11), &catalog.blocks).unwrap();
        assert!((first.mass_units - 0.25).abs() < 1.0e-12);
        world.add_to_inventory(first);
        let second = world.remove_top((-7, 11), &catalog.blocks).unwrap();
        assert!((second.mass_units - 0.15).abs() < 1.0e-12);
        world.add_to_inventory(second);

        assert!(world.column(-7, 11).is_none());
        assert!((world.inventory["dirt"] - 0.4).abs() < 1.0e-12);
        assert!(world.remove_top((-7, 11), &catalog.blocks).is_none());
    }

    #[test]
    fn transfers_at_negative_grid_coordinates_preserve_mass_and_dirty_both_columns() {
        let mut world = BlockWorld::default();
        world.push_parcel(
            (-9, -4),
            BlockParcel {
                block_id: "dirt".to_owned(),
                mass_units: 0.25,
            },
        );

        assert!(world.transfer_top_mass((-9, -4), (-10, -5), 0.0625));
        assert!((world.column(-9, -4).unwrap()[0].mass_units - 0.1875).abs() < 1.0e-12);
        assert!((world.column(-10, -5).unwrap()[0].mass_units - 0.0625).abs() < 1.0e-12);
        assert_eq!(
            world.dirty_columns().collect::<Vec<_>>(),
            vec![(-10, -5), (-9, -4)]
        );
        let total = world
            .columns
            .values()
            .flatten()
            .map(|parcel| parcel.mass_units)
            .sum::<f64>()
            + world.inventory.values().sum::<f64>();
        assert!((total - 0.25).abs() < 1.0e-12);
    }

    #[test]
    fn repose_threshold_is_stable_for_cardinal_and_diagonal_neighbors() {
        let angle = 34.0_f32;
        let cardinal_distance = 0.25_f32;
        let diagonal_distance = std::f32::consts::SQRT_2 * cardinal_distance;
        let cardinal_drop = angle.to_radians().tan() * cardinal_distance;
        let diagonal_drop = angle.to_radians().tan() * diagonal_distance;

        assert!(slope_excess_height(cardinal_drop, 0.0, angle, cardinal_distance).abs() < 1.0e-6);
        assert!(slope_excess_height(diagonal_drop, 0.0, angle, diagonal_distance).abs() < 1.0e-6);
        assert!(slope_excess_height(cardinal_drop + 0.01, 0.0, angle, cardinal_distance) > 0.0);
        assert!(slope_excess_height(diagonal_drop + 0.01, 0.0, angle, diagonal_distance) > 0.0);
    }

    #[test]
    fn granular_transfer_reservations_are_deterministic_and_cell_exclusive() {
        let proposals = vec![
            TransferProposal {
                from: (0, 0),
                to: (1, 0),
                excess_slope: 0.5,
                mass_units: 0.1,
            },
            TransferProposal {
                from: (2, 0),
                to: (1, 0),
                excess_slope: 0.4,
                mass_units: 0.1,
            },
            TransferProposal {
                from: (1, 0),
                to: (2, 0),
                excess_slope: 0.3,
                mass_units: 0.1,
            },
            TransferProposal {
                from: (4, 0),
                to: (5, 0),
                excess_slope: 0.2,
                mass_units: 0.1,
            },
        ];

        let accepted = reserve_transfer_proposals(proposals);
        let endpoints = accepted
            .iter()
            .flat_map(|proposal| [proposal.from, proposal.to])
            .collect::<BTreeSet<_>>();
        assert_eq!(accepted.len(), 2);
        assert_eq!(endpoints.len(), accepted.len() * 2);
        assert_eq!(accepted[0].from, (0, 0));
        assert_eq!(accepted[0].to, (1, 0));
        assert_eq!(accepted[1].from, (4, 0));
        assert_eq!(accepted[1].to, (5, 0));
    }

    #[test]
    fn active_region_includes_negative_boundary_cells_and_excludes_distant_cells() {
        let center = (-100, 25);
        assert!(is_within_active_region((-110, 35), center, 10));
        assert!(is_within_active_region((-90, 15), center, 10));
        assert!(!is_within_active_region((-111, 25), center, 10));
        assert!(!is_within_active_region((-100, 36), center, 10));
    }

    #[test]
    fn only_solid_overlay_columns_obstruct_granular_transfers() {
        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let stone = BlockParcel {
            block_id: "stone".to_owned(),
            mass_units: 0.25,
        };
        let dirt = BlockParcel {
            block_id: "dirt".to_owned(),
            mass_units: 0.25,
        };

        assert!(!is_solid_overlay(None, &catalog.blocks));
        assert!(!is_solid_overlay(Some(&dirt), &catalog.blocks));
        assert!(is_solid_overlay(Some(&stone), &catalog.blocks));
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
        assert!((records[0].mass_units - 0.25).abs() < f64::EPSILON);
    }
}
