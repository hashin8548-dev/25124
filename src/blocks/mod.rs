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

const PARALLAX_DEPTH_BOOST: f32 = 1.15;

fn effective_parallax_depth_scale(configured: f32) -> f32 {
    configured * PARALLAX_DEPTH_BOOST
}

fn configured_alpha_mode(definition: &BlockDefinition) -> AlphaMode {
    definition
        .textures
        .alpha_cutoff
        .map_or(AlphaMode::Opaque, AlphaMode::Mask)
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
struct PendingBlockTextures {
    sources: BTreeMap<String, BlockTextureHandles>,
    face_sources: BTreeMap<String, SourceTextureHandles>,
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
        let compiled_root = config
            .paths
            .assets_dir
            .join("textures")
            .join("compiled")
            .join(id);
        let compiled_albedo_path = compiled_root.join("albedo.ktx2");

        let has_face_variants = !definition.textures.face_variants.is_empty();
        let handles = if compiled_albedo_path.is_file() && !has_face_variants {
            let asset_path = |filename: &str| format!("textures/compiled/{id}/{filename}");
            let optional_map = |filename: &str| {
                compiled_root
                    .join(filename)
                    .is_file()
                    .then(|| asset_server.load(asset_path(filename)))
            };

            BlockTextureHandles::Compiled(CompiledTextureHandles {
                albedo: asset_server.load(asset_path("albedo.ktx2")),
                normal: optional_map("normal_rg.ktx2"),
                depth: optional_map("depth.ktx2"),
                metallic_roughness: optional_map("metallic_roughness_rg.ktx2"),
                emissive: optional_map("emissive.ktx2"),
            })
        } else {
            BlockTextureHandles::Source(load_source_texture_handles(
                &asset_server,
                &definition.textures.albedo,
                definition.textures.normal.as_deref(),
                definition.textures.specular.as_deref(),
                definition.textures.occlusion.as_deref(),
            ))
        };
        pending.sources.insert(id.clone(), handles);

        for (face, variant) in &definition.textures.face_variants {
            let key = format!("{id}::{face}");
            pending.face_sources.insert(
                key,
                load_source_texture_handles(
                    &asset_server,
                    &variant.albedo,
                    variant.normal.as_deref(),
                    variant.specular.as_deref(),
                    None,
                ),
            );
        }
    }
    pending.started = true;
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
    if pending.sources.values().any(|handles| match handles {
        BlockTextureHandles::Compiled(handles) => {
            !is_resolved(handles.albedo.id())
                || handles
                    .normal
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
                || handles
                    .depth
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
                || handles
                    .metallic_roughness
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
                || handles
                    .emissive
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
        }
        BlockTextureHandles::Source(handles) => {
            !is_resolved(handles.albedo.id())
                || handles
                    .normal
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
                || handles
                    .specular
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
                || handles
                    .occlusion
                    .as_ref()
                    .is_some_and(|handle| !is_resolved(handle.id()))
        }
    }) || pending.face_sources.values().any(|handles| {
        !is_resolved(handles.albedo.id())
            || handles
                .normal
                .as_ref()
                .is_some_and(|handle| !is_resolved(handle.id()))
            || handles
                .specular
                .as_ref()
                .is_some_and(|handle| !is_resolved(handle.id()))
    }) {
        return;
    }

    for (id, definition) in &config.blocks.blocks {
        let Some(handles) = pending.sources.get(id) else {
            continue;
        };
        if let BlockTextureHandles::Compiled(handles) = handles {
            let material = compiled_standard_material(
                id,
                definition,
                handles,
                &mut image_assets,
                &mut standard_materials,
            )
            .unwrap_or_else(|| {
                warn!(
                    "Block '{id}' compiled texture set is incomplete; using procedural PBR fallback"
                );
                procedural_fallback_material(
                    id,
                    definition,
                    &mut image_assets,
                    &mut standard_materials,
                )
            });
            output.materials.insert(id.clone(), material);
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
        alpha_mode: configured_alpha_mode(definition),
            base_color_texture: Some(handles.albedo.clone()),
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

    for (key, handles) in &pending.face_sources {
        let Some((block_id, face)) = key.split_once("::") else {
            continue;
        };
        let Some(definition) = config.blocks.blocks.get(block_id) else {
            continue;
        };
        let material = source_face_standard_material(
            block_id,
            face,
            definition,
            handles,
            &mut image_assets,
            &mut standard_materials,
        )
        .or_else(|| {
            warn!(
                "Block '{block_id}' {face} face texture is unavailable; using the block's base material"
            );
            output.materials.get(block_id).cloned()
        });
        if let Some(material) = material {
            output.materials.insert(key.clone(), material);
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
    if image.texture_descriptor.format != TextureFormat::Rgba8Unorm
        || image.texture_descriptor.size.width != expected_dimensions.0
        || image.texture_descriptor.size.height != expected_dimensions.1
        || image.texture_descriptor.size.depth_or_array_layers != 1
    {
        warn!(
            "Block '{block_id}' authored {map_name} map must be matching {}x{} linear RGBA8; that material input is omitted",
            expected_dimensions.0, expected_dimensions.1
        );
        return None;
    }
    let expected_bytes = (expected_dimensions.0 as usize)
        .checked_mul(expected_dimensions.1 as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    let Some(bytes) = image.data.as_ref() else {
        warn!(
            "Block '{block_id}' authored {map_name} map has no CPU-readable image data; that material input is omitted"
        );
        return None;
    };
    if expected_bytes != Some(bytes.len()) {
        warn!(
            "Block '{block_id}' authored {map_name} map has an invalid RGBA8 byte count; that material input is omitted"
        );
        return None;
    }
    Some(bytes.clone())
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
        if !ensure_rgba8_mip_chain(
            &mut albedo,
            MipSemantic::SrgbColor,
            TextureFormat::Rgba8UnormSrgb,
        ) {
            warn!(
                "Block '{block_id}' {face} face albedo is not RGBA8 sRGB; retaining authored image without generated mipmaps"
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
        alpha_mode: configured_alpha_mode(definition),
        base_color_texture: Some(handles.albedo.clone()),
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
    image_assets: &mut Assets<Image>,
    standard_materials: &mut Assets<StandardMaterial>,
) -> Option<Handle<StandardMaterial>> {
    let albedo = compiled_texture_handle(image_assets, Some(&handles.albedo), None, id, "albedo")?;
    let (width, height, mip_levels, albedo_format) = image_assets.get(&albedo).map(|image| {
        (
            image.texture_descriptor.size.width,
            image.texture_descriptor.size.height,
            image.texture_descriptor.mip_level_count,
            image.texture_descriptor.format,
        )
    })?;
    let dimensions = (width, height);

    // Companions are independent: one failed KTX2 load must not discard a valid compressed
    // albedo or any of the other maps that did load successfully.
    let normal = compiled_texture_handle(
        image_assets,
        handles.normal.as_ref(),
        Some(dimensions),
        id,
        "normal",
    );
    let depth = compiled_texture_handle(
        image_assets,
        handles.depth.as_ref(),
        Some(dimensions),
        id,
        "depth",
    );
    let metallic_roughness = compiled_texture_handle(
        image_assets,
        handles.metallic_roughness.as_ref(),
        Some(dimensions),
        id,
        "metallic/roughness",
    );
    let emissive = compiled_texture_handle(
        image_assets,
        handles.emissive.as_ref(),
        Some(dimensions),
        id,
        "emissive",
    );

    let normal_info = loaded_texture_info(image_assets, normal.as_ref());
    let depth_info = loaded_texture_info(image_assets, depth.as_ref());
    let metallic_roughness_info = loaded_texture_info(image_assets, metallic_roughness.as_ref());
    let emissive_info = loaded_texture_info(image_assets, emissive.as_ref());
    let has_metallic_roughness = metallic_roughness_info.is_some();
    let has_emissive = emissive.is_some();
    let has_depth = depth.is_some();
    let material = standard_materials.add(StandardMaterial {
        base_color: Color::WHITE,
        alpha_mode: configured_alpha_mode(definition),
        base_color_texture: Some(albedo),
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
        "Block '{id}' loaded compiled albedo {}x{} GPU {:?}, {} mips; normal={:?}, flip_y={}, depth={:?}, metallic/roughness={:?}, emissive={:?}; Relief parallax={}, depth={:.3}, steps={}",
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
    Some(material)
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

fn compiled_texture_handle(
    image_assets: &mut Assets<Image>,
    handle: Option<&Handle<Image>>,
    expected_dimensions: Option<(u32, u32)>,
    block_id: &str,
    map_name: &str,
) -> Option<Handle<Image>> {
    let handle = handle?.clone();
    let Some(mut image) = image_assets.get_mut(&handle) else {
        warn!(
            "Block '{block_id}' compiled {map_name} map failed to load; omitting only this material input"
        );
        return None;
    };
    let size = image.texture_descriptor.size;
    if size.width == 0
        || size.height == 0
        || size.depth_or_array_layers != 1
        || expected_dimensions.is_some_and(|expected| (size.width, size.height) != expected)
    {
        warn!(
            "Block '{block_id}' compiled {map_name} map has invalid dimensions {}x{}; omitting only this material input",
            size.width, size.height
        );
        return None;
    }
    image.sampler = terrain_texture_sampler();
    Some(handle)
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
    let (albedo_bytes, normal_bytes, depth_bytes) = generate_procedural_block_maps_with_alpha(
        id,
        definition.textures.fallback_color_srgba,
        definition.textures.procedural_alpha_shape,
    );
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
        alpha_mode: configured_alpha_mode(definition),
        base_color_texture: Some(albedo),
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
    generate_procedural_block_maps_with_alpha(id, base_color_srgba, None)
}

fn generate_procedural_block_maps_with_alpha(
    id: &str,
    base_color_srgba: [f32; 4],
    alpha_shape: Option<crate::config::schema::ProceduralAlphaShape>,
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
            let visible = alpha_shape.map_or(true, |shape| {
                procedural_alpha_shape_contains(shape, x, y, edge)
            });
            let alpha = if visible {
                base_color_srgba[3].clamp(0.0, 1.0)
            } else {
                0.0
            };
            albedo.push((alpha * 255.0).round() as u8);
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

fn procedural_alpha_shape_contains(
    shape: crate::config::schema::ProceduralAlphaShape,
    x: usize,
    y: usize,
    edge: usize,
) -> bool {
    let u = (x as f32 + 0.5) / edge as f32;
    let v = (y as f32 + 0.5) / edge as f32;
    let ellipse = |center: [f32; 2], radii: [f32; 2]| {
        let dx = (u - center[0]) / radii[0];
        let dy = (v - center[1]) / radii[1];
        dx * dx + dy * dy <= 1.0
    };
    let rect = |bounds: [f32; 4]| {
        (bounds[0]..=bounds[2]).contains(&u) && (bounds[1]..=bounds[3]).contains(&v)
    };

    use crate::config::schema::ProceduralAlphaShape;
    match shape {
        ProceduralAlphaShape::LeafCluster => [
            ([0.34, 0.35], [0.22, 0.21]),
            ([0.62, 0.34], [0.23, 0.22]),
            ([0.48, 0.55], [0.24, 0.23]),
            ([0.28, 0.68], [0.18, 0.19]),
            ([0.72, 0.66], [0.18, 0.19]),
        ]
        .into_iter()
        .any(|(center, radii)| ellipse(center, radii)),
        ProceduralAlphaShape::Flower => {
            rect([0.475, 0.30, 0.525, 0.98])
                || ellipse([0.37, 0.72], [0.15, 0.06])
                || ellipse([0.63, 0.62], [0.15, 0.06])
                || [
                    ([0.50, 0.16], [0.13, 0.11]),
                    ([0.64, 0.24], [0.12, 0.11]),
                    ([0.59, 0.39], [0.12, 0.11]),
                    ([0.41, 0.39], [0.12, 0.11]),
                    ([0.36, 0.24], [0.12, 0.11]),
                    ([0.50, 0.28], [0.09, 0.09]),
                ]
                .into_iter()
                .any(|(center, radii)| ellipse(center, radii))
        }
        ProceduralAlphaShape::Mushroom => {
            rect([0.455, 0.48, 0.545, 0.91])
                || ellipse([0.50, 0.35], [0.34, 0.20])
        }
        ProceduralAlphaShape::Sapling => {
            rect([0.48, 0.43, 0.52, 0.98])
                || [
                    ([0.36, 0.40], [0.20, 0.09]),
                    ([0.64, 0.31], [0.20, 0.09]),
                    ([0.35, 0.60], [0.18, 0.09]),
                    ([0.65, 0.51], [0.18, 0.09]),
                    ([0.50, 0.20], [0.17, 0.11]),
                ]
                .into_iter()
                .any(|(center, radii)| ellipse(center, radii))
        }
    }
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
    const MAX_RAY_DISTANCE_M: f64 = 1_024.0;
    let ray_step_m = grid.cell_size_world_units();
    let ray_steps = (MAX_RAY_DISTANCE_M / ray_step_m).ceil() as usize;
    let mut hit = None;
    let mut previous_clearance = f64::INFINITY;
    for step in 0..=ray_steps {
        let distance = (step as f64 * ray_step_m).min(MAX_RAY_DISTANCE_M);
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

    let cell_size_m = grid.cell_size_world_units() as f32;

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
                let distance = cell_size_m
                    * if dx != 0 && dz != 0 {
                        std::f32::consts::SQRT_2
                    } else {
                        1.0
                    };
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

fn image_with_r8_depth(extent: Extent3d, base_level: Vec<u8>, usage: RenderAssetUsages) -> Image {
    // Bevy Relief Mapping samples depth at explicit LOD 0. Mip levels would never be read,
    // so retain the full-resolution base level without allocating unused depth mip storage.
    let mut image = Image::new(
        extent,
        TextureDimension::D2,
        base_level,
        TextureFormat::R8Unorm,
        usage,
    );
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

    #[test]
    fn parallax_depth_is_boosted_uniformly_for_every_material() {
        assert!((effective_parallax_depth_scale(0.08) - 0.092).abs() < 1.0e-6);
        assert!((effective_parallax_depth_scale(0.07) - 0.0805).abs() < 1.0e-6);
        assert_eq!(effective_parallax_depth_scale(0.0), 0.0);
    }

    #[test]
    fn procedural_alpha_shapes_are_deterministic_and_have_transparent_pixels() {
        use crate::config::schema::ProceduralAlphaShape;

        for (id, shape) in [
            ("oak_leaves", ProceduralAlphaShape::LeafCluster),
            ("oak_sapling", ProceduralAlphaShape::Sapling),
            ("dandelion", ProceduralAlphaShape::Flower),
            ("brown_mushroom", ProceduralAlphaShape::Mushroom),
        ] {
            let first = generate_procedural_block_maps_with_alpha(
                id,
                [0.3, 0.4, 0.2, 1.0],
                Some(shape),
            )
            .0;
            let second = generate_procedural_block_maps_with_alpha(
                id,
                [0.3, 0.4, 0.2, 1.0],
                Some(shape),
            )
            .0;
            assert_eq!(first, second, "{id} alpha fallback must be deterministic");
            let mut transparent = 0;
            let mut opaque = 0;
            for pixel in first.chunks_exact(4) {
                match pixel[3] {
                    0 => transparent += 1,
                    255 => opaque += 1,
                    alpha => panic!("{id} mask generated non-binary alpha {alpha}"),
                }
            }
            assert!(transparent > 0, "{id} must have transparent pixels");
            assert!(opaque > 0, "{id} must retain visible pixels");
        }

        let opaque = generate_procedural_block_maps("stone", [0.3, 0.3, 0.3, 1.0]).0;
        assert!(
            opaque.chunks_exact(4).all(|pixel| pixel[3] == 255),
            "legacy solid materials must remain opaque"
        );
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
            assert!(
                definition.terrain.is_some(),
                "{block_id} must declare its terrain role"
            );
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
            catalog.blocks["mud"].terrain.as_ref().unwrap().placement,
            crate::config::schema::BlockPlacementAvailability::GeneratedOnly
        );
        assert_eq!(
            catalog.blocks["dirt"].terrain.is_none(),
            true,
            "the existing dirt definition is not reclassified by this change"
        );
        assert_eq!(
            catalog.blocks["dirt"].textures.albedo,
            "textures/block/dirt.png"
        );

        assert_eq!(catalog.selectable_block_id(2), Some("coarse_dirt"));
        assert_eq!(catalog.selectable_block_id(3), Some("sand"));
        assert_eq!(catalog.selectable_block_id(10), Some("bedrock"));
        assert_eq!(cycled_block_id(&catalog, "stone", 1), Some("coarse_dirt"));
        assert_eq!(cycled_block_id(&catalog, "dirt", -1), Some("obsidian"));
        assert!(!catalog.selection_order.iter().any(|id| id == "mud"));
    }

    #[test]
    fn vegetation_catalog_registers_materials_and_keeps_generated_plants_out_of_selection() {
        use crate::config::schema::ProceduralAlphaShape;

        let catalog: crate::config::schema::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let requested = [
            "oak_log",
            "oak_planks",
            "oak_leaves",
            "oak_sapling",
            "dandelion",
            "poppy",
            "brown_mushroom",
            "red_mushroom",
            "sponge",
        ];
        let unique_ids = catalog
            .blocks
            .keys()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(unique_ids.len(), catalog.blocks.len());

        for id in requested {
            let definition = catalog
                .blocks
                .get(id)
                .unwrap_or_else(|| panic!("vegetation material '{id}' is absent"));
            assert_eq!(definition.behavior, BlockBehavior::Solid);
            assert_eq!(definition.material, "timber");
            assert!((definition.mass_per_placement - 4.0).abs() < f32::EPSILON);
            assert!((definition.height_per_placement_m - 0.25).abs() < f32::EPSILON);
            assert_eq!(definition.angle_of_repose_degrees, 90.0);
            assert_eq!(definition.mobility, 0.0);
        }

        for id in ["oak_log", "oak_planks", "oak_sapling", "sponge"] {
            assert!(
                catalog.selection_order.iter().any(|selected| selected == id),
                "{id} must be available as a placeable material"
            );
        }
        for id in ["oak_leaves", "dandelion", "poppy", "brown_mushroom", "red_mushroom"] {
            assert!(
                !catalog.selection_order.iter().any(|selected| selected == id),
                "{id} is generated geometry, not a placeable column material"
            );
        }

        assert_eq!(
            catalog.blocks["oak_log"].textures.face_variants["side"].albedo,
            "textures/block/oak_log.png"
        );
        assert_eq!(
            catalog.blocks["oak_log"].textures.face_variants["top"].albedo,
            "textures/block/oak_log_top.png"
        );
        assert_eq!(
            catalog.blocks["oak_log"].textures.face_variants["top"].normal.as_deref(),
            Some("textures/block/oak_log_top_n.png")
        );

        let expected_shapes = [
            ("oak_leaves", ProceduralAlphaShape::LeafCluster),
            ("oak_sapling", ProceduralAlphaShape::Sapling),
            ("dandelion", ProceduralAlphaShape::Flower),
            ("poppy", ProceduralAlphaShape::Flower),
            ("brown_mushroom", ProceduralAlphaShape::Mushroom),
            ("red_mushroom", ProceduralAlphaShape::Mushroom),
        ];
        for (id, shape) in expected_shapes {
            assert_eq!(
                catalog.blocks[id].textures.alpha_cutoff,
                Some(0.45),
                "{id} requires a binary cutout"
            );
            assert_eq!(
                catalog.blocks[id].textures.procedural_alpha_shape,
                Some(shape),
                "{id} requires an authored-shape procedural fallback"
            );
        }
        assert_eq!(catalog.blocks["oak_log"].textures.alpha_cutoff, None);
        assert_eq!(catalog.blocks["sponge"].textures.alpha_cutoff, None);
        assert_eq!(catalog.blocks["sponge"].textures.procedural_alpha_shape, None);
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
        let cardinal_distance = 1.0_f32;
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
        assert!((records[0].mass_units - 4.0).abs() < f64::EPSILON);
    }
}
