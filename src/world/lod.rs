use std::collections::{BTreeMap, HashSet};

use bevy::{
    asset::RenderAssetUsages,
    ecs::system::SystemParam,
    math::DVec3,
    mesh::{Indices, Mesh, PrimitiveTopology},
    prelude::*,
};

use crate::{
    camera::FreeFlyCamera,
    config::{RuntimeConfig, WorldGeneration},
    engine::AppMode,
    physics::DestructionJournal,
    world::{WorldOrigin, generation::PLATFORM_COMPONENT, parse_voxel_instance_id},
};

use super::streaming::ChunkStreamingState;

/// Visual-only level-of-detail membership for every static voxel in a resident chunk.
/// Physics colliders are never replaced by these render proxies.
#[derive(Component, Clone, Debug)]
pub(crate) struct ChunkLodVisual {
    pub(crate) chunk_id: String,
    pub(crate) level: u8,
    pub(crate) max_level: u8,
    /// 0..=2 identifies a precomputed mesh-quality variant; u8::MAX is quality-independent.
    pub(crate) quality_level: u8,
    pub(crate) center: Vec3,
    pub(crate) half_extents: Vec3,
    pub(crate) near_distance_m: f32,
    pub(crate) mid_distance_m: f32,
    pub(crate) far_distance_m: f32,
    pub(crate) unload_distance_m: f32,
    /// Per-cell exact visuals shown only after a chunk fracture invalidates static snapshots.
    pub(crate) fallback_on_damage: bool,
}

pub(super) fn update_chunk_lod(
    mode: Res<State<AppMode>>,
    config: Res<RuntimeConfig>,
    camera: Query<&Transform, With<FreeFlyCamera>>,
    journal: Res<DestructionJournal>,
    mut visuals: Query<(&mut ChunkLodVisual, &mut Visibility)>,
) {
    if *mode.get() != AppMode::Simulation {
        return;
    }

    let Some(camera_position) = camera.iter().next().map(|transform| transform.translation) else {
        return;
    };

    let streaming = &config.engine.streaming;

    // Coarse proxies are snapshots of static occupancy. Once any voxel in a chunk fractures,
    // fall back to its exact LOD0 visuals so the proxy cannot resurrect broken platforms.
    let damaged_chunks: HashSet<String> = journal
        .fractured
        .iter()
        .filter_map(|id| parse_voxel_instance_id(id).map(|(chunk_id, _)| chunk_id.to_owned()))
        .collect();

    for (mut lod, mut visibility) in &mut visuals {
        if config.is_changed() {
            let chunk_extent_m = lod.half_extents.max_element() * 2.0;
            lod.near_distance_m = streaming.lod_near_distance_chunks * chunk_extent_m;
            lod.mid_distance_m = streaming.lod_mid_distance_chunks * chunk_extent_m;
            lod.far_distance_m = streaming.lod_far_distance_chunks * chunk_extent_m;
            lod.unload_distance_m =
                streaming.lod_visibility_distance_chunks as f32 * chunk_extent_m;
        }

        let distance = distance_to_aabb(
            camera_position,
            lod.center - lod.half_extents,
            lod.center + lod.half_extents,
        );
        let damaged = damaged_chunks.contains(&lod.chunk_id);
        let quality_matches = lod_quality_matches(streaming.lod_quality, lod.quality_level);
        let should_be_visible = quality_matches && lod_visual_is_visible(&lod, distance, damaged);
        visibility.set_if_neq(if should_be_visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
    }
}

/// Render-only stand-in for a physics body. It deliberately carries no Avian components.
#[derive(Component, Clone, Copy)]
pub(super) struct BodyLodProxy {
    pub(super) owner: Entity,
}

/// The physics body owns its unchanged collider/simulation state; this reference selects a
/// separate render-only proxy when the owner moves outside the full-detail radius.
#[derive(Component, Clone, Copy)]
pub(super) struct BodyLodOwner {
    pub(super) proxy: Entity,
    pub(super) radius_m: f32,
}

type BodyLodOwners<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static BodyLodOwner,
        &'static Transform,
        &'static mut Visibility,
    ),
    (With<BodyLodOwner>, Without<BodyLodProxy>),
>;
type BodyLodProxies<'w, 's> = Query<
    'w,
    's,
    (
        &'static BodyLodProxy,
        &'static mut Transform,
        &'static mut Visibility,
    ),
    (
        With<BodyLodProxy>,
        Without<BodyLodOwner>,
        Without<FreeFlyCamera>,
    ),
>;

pub(super) fn update_physics_body_lod(
    mode: Res<State<AppMode>>,
    config: Res<RuntimeConfig>,
    camera: Query<&Transform, With<FreeFlyCamera>>,
    mut owners: BodyLodOwners<'_, '_>,
    mut proxies: BodyLodProxies<'_, '_>,
) {
    if *mode.get() != AppMode::Simulation {
        return;
    }
    if !config.engine.streaming.lod_enabled {
        for (_, _, _, mut visibility) in &mut owners {
            visibility.set_if_neq(Visibility::Visible);
        }
        for (_, _, mut visibility) in &mut proxies {
            visibility.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let Some(camera_position) = camera.iter().next().map(|transform| transform.translation) else {
        return;
    };

    for (owner, body, body_transform, mut body_visibility) in &mut owners {
        let Ok((proxy, mut proxy_transform, mut proxy_visibility)) = proxies.get_mut(body.proxy)
        else {
            continue;
        };
        if proxy.owner != owner {
            continue;
        }
        proxy_transform.translation = body_transform.translation;
        proxy_transform.rotation = body_transform.rotation;
        proxy_transform.scale = body_transform.scale;

        let distance = camera_position.distance(body_transform.translation);
        let full_detail_radius = config.engine.streaming.load_radius_chunks as f32 * body.radius_m;
        let lod_visibility_radius =
            config.engine.streaming.lod_visibility_distance_chunks as f32 * body.radius_m;

        // Hysteresis keeps one representation active through the threshold band. The owner
        // and proxy are switched in one update, so the pair is never rendered simultaneously.
        let (show_full_detail, show_lod) = body_lod_visibility(
            distance,
            full_detail_radius,
            lod_visibility_radius,
            *body_visibility != Visibility::Hidden,
            *proxy_visibility == Visibility::Visible,
        );

        body_visibility.set_if_neq(if show_full_detail {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
        proxy_visibility.set_if_neq(if show_lod {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
    }
}

#[derive(Component)]
pub(super) struct FarPlatformLod {
    world_size_units: u64,
    lod_distance_chunks: u32,
    anchor_cell: [i64; 2],
    loaded_revision: u64,
    loaded_chunk_coordinates: Vec<[i32; 2]>,
    has_geometry: bool,
}

type FarPlatformLodQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut FarPlatformLod,
        &'static mut Mesh3d,
        &'static mut MeshMaterial3d<StandardMaterial>,
        &'static mut Transform,
        &'static mut Visibility,
    ),
    Without<FreeFlyCamera>,
>;

#[derive(SystemParam)]
pub(super) struct FarPlatformLodSystem<'w, 's> {
    mode: Res<'w, State<AppMode>>,
    config: Res<'w, RuntimeConfig>,
    world_origin: Res<'w, WorldOrigin>,
    camera: Query<'w, 's, &'static Transform, With<FreeFlyCamera>>,
    streaming: Res<'w, ChunkStreamingState>,
}

/// Builds a chunk-grid-aligned far surface. The far mesh covers every platform cell in
/// the square LOD window except cells whose full-detail chunks are already resident.
/// Pending and queued chunks remain covered, so streaming cannot expose black gaps.
pub(super) fn update_far_platform_lod(
    context: FarPlatformLodSystem,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut far_platforms: FarPlatformLodQuery<'_, '_>,
) {
    let is_simulation =
        *context.mode.get() == AppMode::Simulation && context.config.engine.streaming.lod_enabled;
    let generation = context.config.world.generation.as_ref();
    let Some(WorldGeneration::FlatPlatform { size_units, .. }) =
        generation.filter(|_| is_simulation)
    else {
        for (_, _, _, _, _, mut visibility) in &mut far_platforms {
            visibility.set_if_neq(Visibility::Hidden);
        }
        return;
    };
    let Some(camera_transform) = context.camera.iter().next() else {
        return;
    };

    let camera_absolute = context.world_origin.0 + camera_transform.translation.as_dvec3();
    let anchor_cell = far_platform_camera_cell(camera_absolute);
    let lod_distance = context
        .config
        .engine
        .streaming
        .lod_visibility_distance_chunks;
    let loaded_revision = context.streaming.platform_loaded_revision();
    let visual = context
        .config
        .components
        .definitions
        .get(PLATFORM_COMPONENT)
        .map(|definition| &definition.visual);
    let Some(visual) = visual else {
        warn!("Far platform LOD is unavailable because the platform visual definition is missing");
        return;
    };

    let new_material = || StandardMaterial {
        base_color: Color::srgba(
            visual.color_srgba[0],
            visual.color_srgba[1],
            visual.color_srgba[2],
            visual.color_srgba[3],
        ),
        perceptual_roughness: visual.perceptual_roughness,
        metallic: visual.metallic,
        alpha_mode: match visual.alpha_mode {
            crate::config::AlphaMode::Opaque => AlphaMode::Opaque,
            crate::config::AlphaMode::Blend => AlphaMode::Blend,
        },
        ..default()
    };

    if let Some((_, mut far, mut mesh_handle, mut material_handle, mut transform, mut visibility)) =
        far_platforms.iter_mut().next()
    {
        let residency_changed = far.loaded_revision != loaded_revision;
        let changed = context.config.is_changed()
            || far.world_size_units != *size_units
            || far.lod_distance_chunks != lod_distance
            || far.anchor_cell != anchor_cell
            || residency_changed;
        if changed {
            if residency_changed {
                far.loaded_chunk_coordinates =
                    context.streaming.loaded_platform_chunk_coordinates();
                far.loaded_revision = loaded_revision;
            }
            let (mesh, has_geometry) = flat_platform_lod_frontier(
                *size_units,
                anchor_cell,
                lod_distance,
                &far.loaded_chunk_coordinates,
            );
            mesh_handle.0 = meshes.add(mesh);
            material_handle.0 = materials.add(new_material());
            far.world_size_units = *size_units;
            far.lod_distance_chunks = lod_distance;
            far.anchor_cell = anchor_cell;
            far.has_geometry = has_geometry;
        }
        if context.world_origin.is_changed() || changed {
            transform.translation =
                far_platform_local_translation(far.anchor_cell, context.world_origin.0);
        }
        visibility.set_if_neq(if far.has_geometry {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
    } else {
        let loaded_chunk_coordinates = context.streaming.loaded_platform_chunk_coordinates();
        let (mesh, has_geometry) = flat_platform_lod_frontier(
            *size_units,
            anchor_cell,
            lod_distance,
            &loaded_chunk_coordinates,
        );
        commands.spawn((
            Name::new("procedural:flat-platform:far-lod"),
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials.add(new_material())),
            Transform::from_translation(far_platform_local_translation(
                anchor_cell,
                context.world_origin.0,
            )),
            if has_geometry {
                Visibility::Visible
            } else {
                Visibility::Hidden
            },
            FarPlatformLod {
                world_size_units: *size_units,
                lod_distance_chunks: lod_distance,
                anchor_cell,
                loaded_revision,
                loaded_chunk_coordinates,
                has_geometry,
            },
        ));
    }
}

fn far_platform_camera_cell(camera_absolute: DVec3) -> [i64; 2] {
    [
        (camera_absolute.x / 32.0).floor() as i64,
        (camera_absolute.z / 32.0).floor() as i64,
    ]
}

fn far_platform_local_translation(anchor_cell: [i64; 2], world_origin: DVec3) -> Vec3 {
    Vec3::new(
        (anchor_cell[0] as f64 * 32.0 - world_origin.x) as f32,
        (1.0 - world_origin.y) as f32,
        (anchor_cell[1] as f64 * 32.0 - world_origin.z) as f32,
    )
}

fn flat_platform_lod_rectangles(
    size_units: u64,
    anchor_cell: [i64; 2],
    lod_distance_chunks: u32,
    loaded_chunk_coordinates: &[[i32; 2]],
) -> Vec<[f64; 4]> {
    let half_extent = size_units as f64 * 0.5;
    let radius = i64::from(lod_distance_chunks);
    let min_x = (anchor_cell[0].saturating_sub(radius) as f64 * 32.0).max(-half_extent);
    let max_x =
        (anchor_cell[0].saturating_add(radius).saturating_add(1) as f64 * 32.0).min(half_extent);
    let min_z = (anchor_cell[1].saturating_sub(radius) as f64 * 32.0).max(-half_extent);
    let max_z =
        (anchor_cell[1].saturating_add(radius).saturating_add(1) as f64 * 32.0).min(half_extent);
    if min_x >= max_x || min_z >= max_z {
        return Vec::new();
    }

    let mut loaded_by_z = BTreeMap::<i64, Vec<i64>>::new();
    for coordinate in loaded_chunk_coordinates {
        let x = i64::from(coordinate[0]);
        let z = i64::from(coordinate[1]);
        let x_min = x as f64 * 32.0;
        let x_max = (x + 1) as f64 * 32.0;
        let z_min = z as f64 * 32.0;
        let z_max = (z + 1) as f64 * 32.0;
        if x_min < max_x && x_max > min_x && z_min < max_z && z_max > min_z {
            loaded_by_z.entry(z).or_default().push(x);
        }
    }
    for columns in loaded_by_z.values_mut() {
        columns.sort_unstable();
        columns.dedup();
    }

    // Sweep only chunk-row boundaries touched by resident chunks. This keeps mesh
    // complexity proportional to the active frontier, even at the 500,000-chunk limit.
    let mut z_edges = vec![min_z, max_z];
    for &z in loaded_by_z.keys() {
        let z_min = (z as f64 * 32.0).clamp(min_z, max_z);
        let z_max = ((z + 1) as f64 * 32.0).clamp(min_z, max_z);
        if z_min < z_max {
            z_edges.push(z_min);
            z_edges.push(z_max);
        }
    }
    z_edges.sort_by(f64::total_cmp);
    z_edges.dedup_by(|left, right| (*left - *right).abs() < 1.0e-9);

    let mut rectangles = Vec::new();
    for band in z_edges.windows(2) {
        let z_min = band[0];
        let z_max = band[1];
        if z_min >= z_max {
            continue;
        }
        let row = (((z_min + z_max) * 0.5) / 32.0).floor() as i64;
        let mut columns = loaded_by_z
            .get(&row)
            .into_iter()
            .flatten()
            .map(|&x| {
                (
                    (x as f64 * 32.0).max(min_x),
                    ((x + 1) as f64 * 32.0).min(max_x),
                )
            })
            .filter(|(x_min, x_max)| x_min < x_max)
            .collect::<Vec<_>>();
        columns.sort_by(|left, right| left.0.total_cmp(&right.0));

        let mut cursor = min_x;
        for (x_min, x_max) in columns {
            if x_min > cursor {
                rectangles.push([cursor, x_min, z_min, z_max]);
            }
            cursor = cursor.max(x_max);
            if cursor >= max_x {
                break;
            }
        }
        if cursor < max_x {
            rectangles.push([cursor, max_x, z_min, z_max]);
        }
    }
    rectangles
}

fn flat_platform_lod_frontier(
    size_units: u64,
    anchor_cell: [i64; 2],
    lod_distance_chunks: u32,
    loaded_chunk_coordinates: &[[i32; 2]],
) -> (Mesh, bool) {
    let rectangles = flat_platform_lod_rectangles(
        size_units,
        anchor_cell,
        lod_distance_chunks,
        loaded_chunk_coordinates,
    );
    let has_geometry = !rectangles.is_empty();
    let anchor_x = anchor_cell[0] as f64 * 32.0;
    let anchor_z = anchor_cell[1] as f64 * 32.0;
    let mut positions = Vec::<[f32; 3]>::with_capacity(rectangles.len() * 4);
    let mut normals = Vec::<[f32; 3]>::with_capacity(rectangles.len() * 4);
    let mut uvs = Vec::<[f32; 2]>::with_capacity(rectangles.len() * 4);
    let mut indices = Vec::<u32>::with_capacity(rectangles.len() * 6);
    for [x_min, x_max, z_min, z_max] in rectangles {
        let local_x_min = (x_min - anchor_x) as f32;
        let local_x_max = (x_max - anchor_x) as f32;
        let local_z_min = (z_min - anchor_z) as f32;
        let local_z_max = (z_max - anchor_z) as f32;
        let base = positions.len() as u32;
        positions.extend([
            [local_x_min, -0.0002, local_z_min],
            [local_x_max, -0.0002, local_z_min],
            [local_x_max, -0.0002, local_z_max],
            [local_x_min, -0.0002, local_z_max],
        ]);
        normals.extend([[0.0, 1.0, 0.0]; 4]);
        uvs.extend([
            [local_x_min / 32.0, local_z_min / 32.0],
            [local_x_max / 32.0, local_z_min / 32.0],
            [local_x_max / 32.0, local_z_max / 32.0],
            [local_x_min / 32.0, local_z_max / 32.0],
        ]);
        // Reverse the X/Z winding so every rectangle faces upward (+Y).
        indices.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    (mesh, has_geometry)
}

fn body_lod_visibility(
    distance: f32,
    full_detail_radius: f32,
    lod_visibility_radius: f32,
    was_full_detail: bool,
    was_lod_visible: bool,
) -> (bool, bool) {
    let full_detail = distance <= full_detail_radius
        || (was_full_detail && distance <= full_detail_radius * 1.05);
    let lod_limit = lod_visibility_radius * if was_lod_visible { 1.05 } else { 1.0 };
    (full_detail, !full_detail && distance <= lod_limit)
}

fn lod_quality_matches(active_quality: u8, mesh_quality: u8) -> bool {
    mesh_quality == u8::MAX || mesh_quality == active_quality
}

fn distance_to_aabb(point: Vec3, min: Vec3, max: Vec3) -> f32 {
    point.distance(point.clamp(min, max))
}

fn lod_visual_is_visible(lod: &ChunkLodVisual, distance: f32, damaged: bool) -> bool {
    if lod.fallback_on_damage {
        damaged && distance <= lod.unload_distance_m
    } else if damaged {
        false
    } else {
        lod_level_is_visible(
            lod.level,
            lod.max_level,
            distance,
            lod.near_distance_m,
            lod.mid_distance_m,
            lod.far_distance_m,
            lod.unload_distance_m,
        )
    }
}

fn lod_level_is_visible(
    level: u8,
    max_level: u8,
    distance: f32,
    near: f32,
    mid: f32,
    far: f32,
    unload: f32,
) -> bool {
    match level {
        0 if max_level == 0 => distance <= unload,
        0 => distance <= near,
        1 if max_level == 1 => distance > near && distance <= unload,
        1 => distance > near && distance <= mid,
        2 if max_level == 2 => distance > mid && distance <= unload,
        2 => distance > mid && distance <= far,
        3 if max_level >= 3 => distance > far && distance <= unload,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChunkLodVisual, body_lod_visibility, distance_to_aabb, far_platform_camera_cell,
        far_platform_local_translation, flat_platform_lod_frontier, flat_platform_lod_rectangles,
        lod_level_is_visible, lod_quality_matches, lod_visual_is_visible,
    };
    use bevy::prelude::Vec3;
    use bevy::{
        math::DVec3,
        mesh::{Mesh, VertexAttributeValues},
    };

    #[test]
    fn lod_distance_uses_chunk_bounds_not_only_the_chunk_center() {
        let min = Vec3::new(-16.0, 0.0, -16.0);
        let max = Vec3::new(0.0, 16.0, 0.0);
        assert_eq!(distance_to_aabb(Vec3::new(-1.0, 8.0, -8.0), min, max), 0.0);
        assert!((distance_to_aabb(Vec3::new(3.0, 8.0, -8.0), min, max) - 3.0).abs() < 1.0e-5);
        assert!(
            (distance_to_aabb(Vec3::new(3.0, 20.0, 4.0), min, max) - 41.0_f32.sqrt()).abs()
                < 1.0e-5
        );
    }

    #[test]
    fn exact_per_cell_visuals_replace_static_snapshots_only_after_damage() {
        let fallback = ChunkLodVisual {
            chunk_id: "chunk_platform".to_owned(),
            level: 0,
            max_level: 0,
            quality_level: u8::MAX,
            center: Vec3::ZERO,
            half_extents: Vec3::splat(8.0),
            near_distance_m: 16.0,
            mid_distance_m: 28.0,
            far_distance_m: 40.0,
            unload_distance_m: 48.0,
            fallback_on_damage: true,
        };
        let snapshot = ChunkLodVisual {
            fallback_on_damage: false,
            ..fallback.clone()
        };

        assert!(!lod_visual_is_visible(&fallback, 4.0, false));
        assert!(lod_visual_is_visible(&fallback, 4.0, true));
        assert!(!lod_visual_is_visible(&fallback, 48.1, true));
        assert!(lod_visual_is_visible(&snapshot, 4.0, false));
        assert!(!lod_visual_is_visible(&snapshot, 4.0, true));
    }

    #[test]
    fn physics_body_lod_switches_are_hysteretic_and_never_overlap() {
        let (full, lod) = body_lod_visibility(10.0, 10.0, 100.0, false, false);
        assert!(full);
        assert!(!lod);

        let (full, lod) = body_lod_visibility(10.4, 10.0, 100.0, true, false);
        assert!(full);
        assert!(!lod);

        let (full, lod) = body_lod_visibility(10.6, 10.0, 100.0, true, false);
        assert!(!full);
        assert!(lod);

        let (full, lod) = body_lod_visibility(104.0, 10.0, 100.0, false, true);
        assert!(!full);
        assert!(lod);

        let (full, lod) = body_lod_visibility(106.0, 10.0, 100.0, false, true);
        assert!(!full);
        assert!(!lod);
        assert!(!(full && lod));
    }

    #[test]
    fn active_quality_selects_only_its_precomputed_mesh_variant() {
        assert!(lod_quality_matches(0, 0));
        assert!(!lod_quality_matches(0, 1));
        assert!(lod_quality_matches(1, 1));
        assert!(!lod_quality_matches(1, 2));
        assert!(lod_quality_matches(2, 2));
        assert!(lod_quality_matches(2, u8::MAX));
    }

    #[test]
    fn four_lod_levels_use_non_overlapping_distance_bands() {
        let near = 10.0;
        let mid = 17.5;
        let far = 25.0;
        let unload = 30.0;

        assert!(lod_level_is_visible(0, 3, near, near, mid, far, unload));
        assert!(!lod_level_is_visible(
            0,
            3,
            near + 0.1,
            near,
            mid,
            far,
            unload
        ));
        assert!(lod_level_is_visible(
            1,
            3,
            near + 0.1,
            near,
            mid,
            far,
            unload
        ));
        assert!(lod_level_is_visible(1, 3, mid, near, mid, far, unload));
        assert!(!lod_level_is_visible(
            1,
            3,
            mid + 0.1,
            near,
            mid,
            far,
            unload
        ));
        assert!(lod_level_is_visible(
            2,
            3,
            mid + 0.1,
            near,
            mid,
            far,
            unload
        ));
        assert!(lod_level_is_visible(2, 3, far, near, mid, far, unload));
        assert!(!lod_level_is_visible(
            2,
            3,
            far + 0.1,
            near,
            mid,
            far,
            unload
        ));
        assert!(lod_level_is_visible(
            3,
            3,
            far + 0.1,
            near,
            mid,
            far,
            unload
        ));
        assert!(lod_level_is_visible(3, 3, unload, near, mid, far, unload));
        assert!(!lod_level_is_visible(
            3,
            3,
            unload + 0.1,
            near,
            mid,
            far,
            unload
        ));
    }

    #[test]
    fn far_platform_anchor_tracks_chunk_cells_not_camera_distance_or_altitude() {
        assert_eq!(
            far_platform_camera_cell(DVec3::new(31.9, 32.0, -0.1)),
            [0, -1]
        );
        assert_eq!(
            far_platform_camera_cell(DVec3::new(32.1, 50_000.0, -0.1)),
            [1, -1]
        );

        let origin = DVec3::new(96.0, 49_152.0, -96.0);
        let local = far_platform_local_translation([3, -2], origin);
        assert_eq!(local.x, 0.0);
        assert_eq!(local.z, 32.0);
        assert!((local.y as f64 + origin.y - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn flat_platform_far_lod_uses_a_chunk_aligned_square_instead_of_a_camera_ring() {
        let rectangles = flat_platform_lod_rectangles(256, [0, 0], 2, &[]);
        assert_eq!(rectangles, vec![[-64.0, 96.0, -64.0, 96.0]]);
    }

    #[test]
    fn flat_platform_far_lod_leaves_holes_only_for_resident_chunk_cells() {
        let rectangles = flat_platform_lod_rectangles(256, [0, 0], 2, &[[0, 0], [1, 0]]);
        assert!(!rectangles.is_empty());
        assert!(rectangles.iter().all(|[x_min, x_max, z_min, z_max]| {
            !(*x_min < 32.0 && *x_max > 0.0 && *z_min < 32.0 && *z_max > 0.0)
                && !(*x_min < 64.0 && *x_max > 32.0 && *z_min < 32.0 && *z_max > 0.0)
        }));
        assert!(
            rectangles.iter().any(|rect| {
                (rect[1] - 0.0).abs() < 1.0e-9 && rect[2] <= 0.0 && rect[3] >= 32.0
            })
        );
        assert!(
            rectangles.iter().any(|rect| {
                (rect[0] - 64.0).abs() < 1.0e-9 && rect[2] <= 0.0 && rect[3] >= 32.0
            })
        );
    }

    #[test]
    fn flat_platform_far_lod_clips_the_square_to_platform_bounds() {
        let rectangles = flat_platform_lod_rectangles(256, [3, 3], 4, &[]);
        assert_eq!(rectangles, vec![[-32.0, 128.0, -32.0, 128.0]]);
    }

    #[test]
    fn flat_platform_far_lod_covers_500000_chunks_with_constant_mesh_complexity() {
        let (mesh, has_geometry) = flat_platform_lod_frontier(255_000_000, [0, 0], 500_000, &[]);
        let VertexAttributeValues::Float32x3(positions) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
        else {
            panic!("far-field surface must expose float3 positions");
        };

        assert!(has_geometry);
        assert_eq!(positions.len(), 4);
        assert!(
            positions
                .iter()
                .all(|position| (position[1] + 0.0002).abs() < 1.0e-6)
        );
        let min_x = positions.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let max_x = positions
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_z = positions.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
        let max_z = positions
            .iter()
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(min_x, -16_000_000.0);
        assert_eq!(max_x, 16_000_032.0);
        assert_eq!(min_z, -16_000_000.0);
        assert_eq!(max_z, 16_000_032.0);
    }

    #[test]
    fn lower_resolution_chunks_keep_the_best_available_level_until_unload() {
        let (near, mid, far, unload) = (10.0, 17.5, 25.0, 30.0);
        assert!(lod_level_is_visible(0, 0, 20.0, near, mid, far, unload));
        assert!(!lod_level_is_visible(0, 0, 30.1, near, mid, far, unload));
        assert!(lod_level_is_visible(1, 1, 29.9, near, mid, far, unload));
        assert!(!lod_level_is_visible(1, 1, 30.1, near, mid, far, unload));
        assert!(lod_level_is_visible(2, 2, 29.9, near, mid, far, unload));
    }
}
