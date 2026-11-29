use std::collections::{BTreeMap, BTreeSet};

use bevy::{
    asset::RenderAssetUsages,
    image::ImageLoaderSettings,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

use crate::{
    config::{BlockBehavior, BlockDefinition, RuntimeConfig},
    engine::AppMode,
    grid::GridSpec,
    persistence::{PersistedBlockCell, WorldStateFile},
    ui::MenuState,
    world::WorldOrigin,
};

/// One indivisible placement mass. The amount is persisted independently of its rendered height.
#[derive(Clone, Debug)]
pub(crate) struct BlockParcel {
    pub block_id: String,
    pub mass_units: f32,
}

#[derive(Resource, Clone, Debug, Default)]
pub(crate) struct BlockWorld {
    world_id: String,
    active_block_id: String,
    columns: BTreeMap<(i64, i64), Vec<BlockParcel>>,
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

    pub(crate) fn top_block_id(&self, x: i64, z: i64) -> Option<&str> {
        self.column(x, z)?.last().map(|parcel| parcel.block_id.as_str())
    }

    pub(crate) fn column_height(&self, x: i64, z: i64, catalog: &RuntimeConfig) -> f32 {
        self.columns.get(&(x, z)).map_or(0.0, |parcels| {
            parcels.iter().fold(0.0, |height, parcel| {
                let Some(definition) = catalog.blocks.blocks.get(&parcel.block_id) else {
                    return height;
                };
                let placements = parcel.mass_units / definition.mass_per_placement;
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

    fn load_state(&mut self, world_id: &str, state: &WorldStateFile, config: &RuntimeConfig) {
        self.dirty_columns.clear();
        self.dirty_columns.extend(self.columns.keys().copied());
        self.columns.clear();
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
            self.active_block_id = "dirt".to_owned();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn deposit(&mut self, coordinate: (i64, i64), definition: &BlockDefinition, block_id: &str) {
        self.columns
            .entry(coordinate)
            .or_default()
            .push(BlockParcel {
                block_id: block_id.to_owned(),
                mass_units: definition.mass_per_placement,
            });
        self.dirty_columns.insert(coordinate);
        self.revision = self.revision.wrapping_add(1);
    }

    fn remove_top(&mut self, coordinate: (i64, i64)) -> bool {
        let Some(parcels) = self.columns.get_mut(&coordinate) else {
            return false;
        };
        let removed = parcels.pop().is_some();
        if parcels.is_empty() {
            self.columns.remove(&coordinate);
        }
        if removed {
            self.dirty_columns.insert(coordinate);
            self.revision = self.revision.wrapping_add(1);
        }
        removed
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
            albedo: asset_server.load(definition.textures.albedo.clone()),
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
    images: Res<Assets<Image>>,
    mut image_assets: ResMut<Assets<Image>>,
    mut standard_materials: ResMut<Assets<StandardMaterial>>,
    mut pending: ResMut<PendingBlockTextures>,
    mut output: ResMut<BlockMaterials>,
) {
    if !pending.started || pending.completed {
        return;
    }

    if pending.sources.values().any(|handles| {
        !asset_server.is_loaded_with_dependencies(handles.albedo.id())
            || !asset_server.is_loaded_with_dependencies(handles.normal.id())
            || !asset_server.is_loaded_with_dependencies(handles.specular.id())
    }) {
        return;
    }

    for (id, definition) in &config.blocks.blocks {
        let Some(handles) = pending.sources.get(id) else {
            continue;
        };
        let Some(normal) = images.get(&handles.normal) else {
            warn!("Block '{id}' normal texture resource was not available after loading");
            continue;
        };
        let Some(specular) = images.get(&handles.specular) else {
            warn!("Block '{id}' specular texture resource was not available after loading");
            continue;
        };
        let Some(normal_bytes) = normal.data.as_deref() else {
            warn!("Block '{id}' normal map has no CPU-side image data");
            continue;
        };
        let Some(specular_bytes) = specular.data.as_deref() else {
            warn!("Block '{id}' specular map has no CPU-side image data");
            continue;
        };

        let width = normal.texture_descriptor.size.width;
        let height = normal.texture_descriptor.size.height;
        if width == 0
            || height == 0
            || specular.texture_descriptor.size.width != width
            || specular.texture_descriptor.size.height != height
            || normal_bytes.len() != width as usize * height as usize * 4
            || specular_bytes.len() != width as usize * height as usize * 4
        {
            warn!("Block '{id}' LabPBR maps must be matching RGBA8 textures");
            continue;
        }

        let pixel_count = width as usize * height as usize;
        // Bevy exposes dielectric reflectance as one scalar (not a per-pixel F0 map).
        // Convert the mean LabPBR dielectric F0 to Bevy's 0..=8% reflectance control.
        let (f0_sum, f0_count) = specular_bytes.chunks_exact(4).fold(
            (0_u64, 0_u64),
            |(sum, count), pixel| {
                if pixel[1] < 230 {
                    (sum + u64::from(pixel[1]), count + 1)
                } else {
                    (sum, count)
                }
            },
        );
        let reflectance = if f0_count == 0 {
            0.5
        } else {
            ((f0_sum as f32 / f0_count as f32) / 255.0 / 0.08).clamp(0.0, 1.0)
        };
        let mut tangent_normals = vec![255_u8; pixel_count * 4];
        let mut ambient_occlusion = vec![255_u8; pixel_count];
        let mut parallax_depth = vec![255_u8; pixel_count];
        let mut metallic_roughness = vec![255_u8; pixel_count * 4];
        let mut emissive = vec![0_u8; pixel_count * 4];

        for index in 0..pixel_count {
            let source = index * 4;
            let x = f32::from(normal_bytes[source]) / 127.5 - 1.0;
            let y = f32::from(normal_bytes[source + 1]) / 127.5 - 1.0;
            let xy_length_squared = (x * x + y * y).min(1.0);
            let z = (1.0 - xy_length_squared).sqrt();
            tangent_normals[source] = normal_bytes[source];
            tangent_normals[source + 1] = normal_bytes[source + 1];
            tangent_normals[source + 2] = (z * 255.0).round() as u8;
            tangent_normals[source + 3] = 255;

            // LabPBR packs AO into normal-map blue and height into alpha. Bevy's parallax
            // depth convention is the inverse: white is the bottom, black is the top.
            ambient_occlusion[index] = normal_bytes[source + 2];
            parallax_depth[index] = 255_u8.saturating_sub(normal_bytes[source + 3]);

            // LabPBR red is perceptual smoothness; Bevy consumes perceptual roughness in
            // the G channel, so invert without applying the linear-roughness square.
            // Green values 230..=255 denote metals; albedo becomes their approximate F0 tint.
            metallic_roughness[source] = 0;
            metallic_roughness[source + 1] = 255_u8.saturating_sub(specular_bytes[source]);
            metallic_roughness[source + 2] = if specular_bytes[source + 1] >= 230 { 255 } else { 0 };
            metallic_roughness[source + 3] = 255;

            // LabPBR alpha 255 is the no-emission sentinel; 0..=254 encode linear emission.
            let emission = if specular_bytes[source + 3] == 255 {
                0
            } else {
                ((u16::from(specular_bytes[source + 3]) * 255) / 254) as u8
            };
            emissive[source] = emission;
            emissive[source + 1] = emission;
            emissive[source + 2] = emission;
            emissive[source + 3] = 255;
        }

        let extent = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
        let normal_map = image_assets.add(Image::new(
            extent,
            TextureDimension::D2,
            tangent_normals,
            TextureFormat::Rgba8Unorm,
            usage,
        ));
        let occlusion_map = image_assets.add(Image::new(
            extent,
            TextureDimension::D2,
            ambient_occlusion,
            TextureFormat::R8Unorm,
            usage,
        ));
        let depth_map = image_assets.add(Image::new(
            extent,
            TextureDimension::D2,
            parallax_depth,
            TextureFormat::R8Unorm,
            usage,
        ));
        let metallic_roughness_map = image_assets.add(Image::new(
            extent,
            TextureDimension::D2,
            metallic_roughness,
            TextureFormat::Rgba8Unorm,
            usage,
        ));
        let emissive_map = image_assets.add(Image::new(
            extent,
            TextureDimension::D2,
            emissive,
            TextureFormat::Rgba8Unorm,
            usage,
        ));

        let material = standard_materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(handles.albedo.clone()),
            normal_map_texture: Some(normal_map),
            flip_normal_map_y: true,
            occlusion_texture: Some(occlusion_map),
            metallic_roughness_texture: Some(metallic_roughness_map),
            emissive: bevy::color::LinearRgba::WHITE,
            emissive_texture: Some(emissive_map),
            metallic: 1.0,
            perceptual_roughness: 1.0,
            reflectance,
            depth_map: Some(depth_map),
            parallax_depth_scale: definition.textures.parallax_depth_scale,
            parallax_mapping_method: ParallaxMappingMethod::Relief { max_steps: 5 },
            max_parallax_layer_count: definition.textures.parallax_layers,
            uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(
                1.0 / definition.textures.texture_scale_m,
            )),
            ..default()
        });
        output.materials.insert(id.clone(), material);
    }

    for (id, definition) in &config.blocks.blocks {
        if output.materials.contains_key(id) {
            continue;
        }
        warn!("Block '{id}' is using a fallback PBR material because its LabPBR maps could not be decoded");
        let material = standard_materials.add(StandardMaterial {
            base_color: if id == "stone" {
                Color::srgb(0.32, 0.33, 0.34)
            } else {
                Color::srgb(0.36, 0.24, 0.14)
            },
            perceptual_roughness: 0.92,
            ..default()
        });
        output.materials.insert(id.clone(), material);
        let _ = definition;
    }

    output.ready = true;
    pending.completed = true;
    info!("Loaded {} terrain block PBR material sets", output.materials.len());
}

fn choose_active_block(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<State<AppMode>>,
    menu: Res<MenuState>,
    config: Res<RuntimeConfig>,
    mut world: ResMut<BlockWorld>,
) {
    if *mode.get() != AppMode::Simulation || menu.visible {
        return;
    }
    let selected = if keys.just_pressed(KeyCode::Digit1) {
        Some("dirt")
    } else if keys.just_pressed(KeyCode::Digit2) {
        Some("stone")
    } else {
        None
    };
    if let Some(id) = selected.filter(|id| config.blocks.blocks.contains_key(*id)) {
        world.active_block_id = id.to_owned();
        info!("Selected terrain block '{id}'");
    }
}

fn interact_with_terrain(
    buttons: Res<ButtonInput<MouseButton>>,
    mode: Res<State<AppMode>>,
    menu: Res<MenuState>,
    config: Res<RuntimeConfig>,
    grid: Res<GridSpec>,
    origin: Res<WorldOrigin>,
    mut world: ResMut<BlockWorld>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<crate::camera::FreeFlyCamera>>,
) {
    if *mode.get() != AppMode::Simulation || menu.visible {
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
        let Some(base_height) = crate::terrain::sample_surface_height(&config, point.x, point.z) else {
            break;
        };
        let overlay = f64::from(world.column_height(cell.x, cell.z, &config));
        let clearance = point.y - (base_height + overlay);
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
    } else if removing && world.remove_top(coordinate) {
        info!("Removed the top terrain parcel at grid column {:?}", coordinate);
    }
}

#[derive(Clone)]
struct TransferProposal {
    from: (i64, i64),
    to: (i64, i64),
    excess_slope: f32,
}

fn settle_granular_blocks(
    time: Res<Time<Fixed>>,
    config: Res<RuntimeConfig>,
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

    const NEIGHBORS: [(i64, i64); 8] = [
        (-1, 0), (1, 0), (0, -1), (0, 1),
        (-1, -1), (1, -1), (-1, 1), (1, 1),
    ];

    // Read one immutable snapshot to make transfer proposals independent of iteration order.
    // The borrow ends before the live block map is mutated; no full BTreeMap clone is needed.
    let mut proposals = {
        let snapshot = &world.columns;
        let mut proposals = Vec::new();

        for (&from, parcels) in snapshot {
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
            let source_height =
                source_base as f32 + column_height_from_snapshot(snapshot, from, &config);

            let mut best: Option<((i64, i64), f32)> = None;
            for (dx, dz) in NEIGHBORS {
                let Some(nx) = from.0.checked_add(dx) else {
                    continue;
                };
                let Some(nz) = from.1.checked_add(dz) else {
                    continue;
                };
                let target_base = crate::terrain::sample_surface_height(
                    &config,
                    grid_cell_world_x(&config, nx),
                    grid_cell_world_z(&config, nz),
                )
                .unwrap_or(0.0);
                let target_height = target_base as f32
                    + column_height_from_snapshot(snapshot, (nx, nz), &config);
                let distance = if dx != 0 && dz != 0 {
                    0.3535534
                } else {
                    0.25
                };
                let allowed_drop =
                    definition.angle_of_repose_degrees.to_radians().tan() * distance;
                let excess = source_height - target_height - allowed_drop;
                if excess > 0.001
                    && best
                        .as_ref()
                        .is_none_or(|(_, current)| excess > *current)
                {
                    best = Some(((nx, nz), excess));
                }
            }
            if let Some((to, excess_slope)) = best {
                proposals.push(TransferProposal {
                    from,
                    to,
                    excess_slope: excess_slope * definition.mobility,
                });
            }
        }

        proposals
    };

    proposals.sort_by(|left, right| {
        right
            .excess_slope
            .total_cmp(&left.excess_slope)
            .then_with(|| left.from.cmp(&right.from))
            .then_with(|| left.to.cmp(&right.to))
    });

    let mut claimed_cells = std::collections::BTreeSet::new();
    let mut accepted = Vec::new();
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

    let moved_any = !accepted.is_empty();
    for proposal in accepted {
        // Move the live top parcel, not a snapshot clone. If an invariant is ever violated,
        // skip the transfer rather than creating or deleting material at the destination.
        let moved = world
            .columns
            .get_mut(&proposal.from)
            .and_then(Vec::pop);
        let Some(moved) = moved else {
            continue;
        };
        if world
            .columns
            .get(&proposal.from)
            .is_some_and(Vec::is_empty)
        {
            world.columns.remove(&proposal.from);
        }
        world.dirty_columns.insert(proposal.from);
        world.dirty_columns.insert(proposal.to);
        world.columns.entry(proposal.to).or_default().push(moved);
    }

    if moved_any {
        world.revision = world.revision.wrapping_add(1);
    }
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
            height + definition.height_per_placement_m
                * (parcel.mass_units / definition.mass_per_placement)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_catalog_distinguishes_granular_dirt_from_immobile_stone() {
        let source = include_str!("../../data/blocks.json");
        let catalog: crate::config::BlockCatalog = serde_json::from_str(source).unwrap();
        assert_eq!(catalog.blocks["dirt"].behavior, BlockBehavior::Granular);
        assert_eq!(catalog.blocks["stone"].behavior, BlockBehavior::Solid);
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
    fn persisted_columns_round_trip_without_losing_mass() {
        let config: crate::config::BlockCatalog =
            serde_json::from_str(include_str!("../../data/blocks.json")).unwrap();
        let mut state = BlockWorld::default();
        state.active_block_id = "dirt".to_owned();
        let dirt = config.blocks["dirt"].clone();
        state.deposit((10, -4), &dirt, "dirt");
        let records = state.to_persisted_cells();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].coordinate_xz, [10, -4]);
        assert!((records[0].mass_units - 0.25).abs() < f32::EPSILON);
    }
}
