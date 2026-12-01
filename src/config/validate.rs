use std::collections::HashSet;

use anyhow::{Result, ensure};

use super::load::ChunkSource;
use super::schema::{
    AlphaMode, BigGlobeGridStackSettings, BigGlobeOverworldFieldSettings, BlockBehavior,
    BlockCatalog, BlockPlacementAvailability, BodyType, ChunkFile, ColliderShape, ComponentCatalog,
    EngineSettings, GridSettings, MAX_CHUNK_DIMENSION, MaterialCatalog, TerrainGenerationRole,
    TerrainMaterialCategory, WorldGeneration, WorldManifest,
};

const SCHEMA_VERSION: u32 = 1;
const ENGINE_SCHEMA_VERSION: u32 = 3;
const CAMERA_PITCH_LIMIT_DEGREES: f32 = 89.0;

fn validate_lod_distance_settings(
    load_radius_chunks: u32,
    lod_visibility_distance_chunks: u32,
    lod_geometry_errors_m: [f32; 3],
    lod_quality: u8,
    max_far_lod_chunks: u32,
) -> Result<()> {
    ensure!(
        (2..=124).contains(&load_radius_chunks),
        "streaming.load_radius_chunks must be between 2 and 124"
    );
    ensure!(
        lod_visibility_distance_chunks >= load_radius_chunks.saturating_add(3)
            && lod_visibility_distance_chunks <= 500_000,
        "streaming.lod_visibility_distance_chunks must be at least three chunks beyond the full-detail radius and no greater than 500000"
    );
    ensure!(
        lod_geometry_errors_m
            .iter()
            .all(|error| error.is_finite() && (0.01..=8.0).contains(error))
            && lod_geometry_errors_m[0] > lod_geometry_errors_m[1]
            && lod_geometry_errors_m[1] > lod_geometry_errors_m[2],
        "streaming.lod_geometry_errors_m must be finite, in [0.01, 8], and strictly descend from Performance to Quality"
    );
    ensure!(
        lod_quality <= 2,
        "streaming.lod_quality must be 0 (Performance), 1 (Balanced), or 2 (Quality)"
    );
    ensure!(
        max_far_lod_chunks <= 4_096,
        "streaming.max_far_lod_chunks must not exceed 4096"
    );
    Ok(())
}

fn validate_environment_settings(day_cycle_seconds: f64) -> Result<()> {
    ensure!(
        day_cycle_seconds.is_finite() && (60.0..=86_400.0).contains(&day_cycle_seconds),
        "environment.day_cycle_seconds must be between 60 and 86400 seconds"
    );
    Ok(())
}

fn validate_big_globe_grid_stack(
    stack: &BigGlobeGridStackSettings,
    label: &str,
    paths: &mut HashSet<String>,
) -> Result<()> {
    ensure!(
        !stack.layers.is_empty(),
        "{label} must contain at least one layer"
    );
    for (index, layer) in stack.layers.iter().enumerate() {
        ensure!(
            layer.scale_x > 0 && layer.scale_z > 0,
            "{label}.layers[{index}] scales must be positive"
        );
        ensure!(
            layer.amplitude.is_finite() && layer.amplitude != 0.0,
            "{label}.layers[{index}] amplitude must be nonzero and finite"
        );
        ensure!(
            layer
                .seed_path
                .starts_with("dimensions.minecraft:overworld.generator.value.")
                && layer.seed_path.ends_with(".salt")
                && !layer.seed_path.contains(".."),
            "{label}.layers[{index}] must preserve the source AutoCodec .salt path"
        );
        ensure!(
            layer.seed_salt == super::schema::compute_big_globe_seed_from_path(&layer.seed_path),
            "{label}.layers[{index}] explicit seed_salt does not match its source AutoCodec path"
        );
        ensure!(
            paths.insert(layer.seed_path.clone()),
            "{label}.layers[{index}] duplicates an automatic salt path"
        );
    }
    Ok(())
}

fn validate_big_globe_field_settings(settings: &BigGlobeOverworldFieldSettings) -> Result<()> {
    ensure!(
        settings.sea_level_m.is_finite()
            && settings.cliff_scale_m.is_finite()
            && settings.cliff_scale_m > 0.0,
        "Big Globe sea level must be finite and cliff_scale_m positive"
    );
    ensure!(
        settings.temperature_height_lapse_per_m.is_finite()
            && settings.temperature_height_lapse_per_m >= 0.0,
        "Big Globe temperature height lapse must be finite and non-negative"
    );
    for (name, sigmoid) in [
        ("hilliness", &settings.hilliness),
        ("cliffiness", &settings.cliffiness),
    ] {
        ensure!(
            sigmoid.min.is_finite()
                && sigmoid.max.is_finite()
                && sigmoid.min <= sigmoid.max
                && sigmoid.exponent_scale.is_finite(),
            "Big Globe {name} sigmoid settings must be finite and ordered"
        );
    }
    ensure!(
        settings.erosion.len() == 9,
        "Big Globe preset must contain exactly nine signed erosion grids"
    );
    ensure!(
        settings
            .erosion
            .iter()
            .all(|entry| { entry.amplitude.is_finite() && entry.amplitude != 0.0 }),
        "Big Globe erosion amplitudes must be nonzero and finite"
    );
    ensure!(
        settings.shelf_height.curve_normalization.is_finite()
            && settings.shelf_height.curve_normalization > 0.0,
        "Big Globe shelf-height curve normalization must be positive and finite"
    );
    ensure!(
        [
            settings.snow_height.offset_m,
            settings.snow_height.height_scale,
            settings.snow_height.temperature_scale,
            settings.snow_height.sea_level_blend_distance_m,
        ]
        .iter()
        .all(|value| value.is_finite())
            && settings.snow_height.sea_level_blend_distance_m > 0.0,
        "Big Globe snow-height coefficients must be finite and the blend distance positive"
    );

    let mut paths = HashSet::new();
    validate_big_globe_grid_stack(&settings.hilliness.base, "hilliness.base", &mut paths)?;
    validate_big_globe_grid_stack(&settings.cliffiness.base, "cliffiness.base", &mut paths)?;
    validate_big_globe_grid_stack(
        &settings.shelf_height.layer1,
        "shelf_height.layer1",
        &mut paths,
    )?;
    validate_big_globe_grid_stack(
        &settings.shelf_height.layer2,
        "shelf_height.layer2",
        &mut paths,
    )?;
    validate_big_globe_grid_stack(
        &settings.shelf_height.layer3,
        "shelf_height.layer3",
        &mut paths,
    )?;
    validate_big_globe_grid_stack(
        &settings.shelf_height.layer4,
        "shelf_height.layer4",
        &mut paths,
    )?;
    for (index, erosion) in settings.erosion.iter().enumerate() {
        validate_big_globe_grid_stack(
            &erosion.grid,
            &format!("erosion[{index}].grid"),
            &mut paths,
        )?;
    }
    validate_big_globe_grid_stack(&settings.temperature, "temperature", &mut paths)?;
    Ok(())
}

fn validate_grid_settings(grid: &GridSettings) -> Result<()> {
    ensure!(
        grid.cell_size_world_units.is_finite() && grid.cell_size_world_units > 0.0,
        "grid.cell_size_world_units must be positive and finite"
    );
    ensure!(
        grid.origin_absolute_world_units
            .iter()
            .all(|coordinate| coordinate.is_finite()),
        "grid.origin_absolute_world_units must contain only finite values"
    );
    Ok(())
}

fn validate_gravity_multiplier(multiplier: f32) -> Result<()> {
    ensure!(
        multiplier.is_finite() && (0.0..=100.0).contains(&multiplier),
        "physics.gravity_multiplier must be finite and between 0 and 100"
    );
    Ok(())
}

fn validate_camera_far_clip_distance(distance_m: f32) -> Result<()> {
    ensure!(
        distance_m.is_finite() && (1_000.0..=1_000_000.0).contains(&distance_m),
        "camera.far_clip_distance_m must be between 1000 and 1000000 meters"
    );
    Ok(())
}

fn validate_camera_far_clip_covers_lod(
    distance_m: f32,
    lod_visibility_distance_chunks: u32,
) -> Result<()> {
    let minimum_distance_m =
        f64::from(lod_visibility_distance_chunks) * f64::from(MAX_CHUNK_DIMENSION);
    ensure!(
        f64::from(distance_m) >= minimum_distance_m,
        "camera.far_clip_distance_m must cover the configured streaming.lod_visibility_distance_chunks radius"
    );
    Ok(())
}

pub fn validate_all(
    engine: &EngineSettings,
    materials: &MaterialCatalog,
    components: &ComponentCatalog,
    blocks: &BlockCatalog,
    world: &WorldManifest,
    chunks: &[ChunkSource],
) -> Result<()> {
    ensure!(
        engine.schema_version == ENGINE_SCHEMA_VERSION,
        "unsupported engine schema version {}",
        engine.schema_version
    );
    ensure!(
        materials.schema_version == SCHEMA_VERSION,
        "unsupported material catalogue schema version {}",
        materials.schema_version
    );
    ensure!(
        components.schema_version == SCHEMA_VERSION,
        "unsupported component catalogue schema version {}",
        components.schema_version
    );
    ensure!(
        blocks.schema_version == SCHEMA_VERSION,
        "unsupported block catalogue schema version {}",
        blocks.schema_version
    );
    let mut selectable_blocks = HashSet::new();
    for id in &blocks.selection_order {
        ensure!(
            blocks.blocks.contains_key(id),
            "block selection order references unknown block '{id}'"
        );
        ensure!(
            selectable_blocks.insert(id),
            "block selection order contains duplicate block '{id}'"
        );
    }
    ensure!(!blocks.blocks.is_empty(), "block catalogue is empty");
    for (id, block) in &blocks.blocks {
        ensure!(!id.trim().is_empty(), "block ids cannot be empty");
        ensure!(
            materials.materials.contains_key(&block.material),
            "block '{id}' references unknown physical material '{}'",
            block.material
        );
        ensure!(
            block.mass_per_placement.is_finite() && block.mass_per_placement > 0.0,
            "block '{id}' mass_per_placement must be positive and finite"
        );
        ensure!(
            block.height_per_placement_m.is_finite()
                && (0.001..=2.0).contains(&block.height_per_placement_m),
            "block '{id}' height_per_placement_m must be in [0.001, 2]"
        );
        ensure!(
            block.angle_of_repose_degrees.is_finite()
                && (0.0..=90.0).contains(&block.angle_of_repose_degrees),
            "block '{id}' angle_of_repose_degrees must be in [0, 90]"
        );
        ensure!(
            block.mobility.is_finite() && (0.0..=1.0).contains(&block.mobility),
            "block '{id}' mobility must be in [0, 1]"
        );
        ensure!(
            block.textures.texture_scale_m.is_finite() && block.textures.texture_scale_m > 0.0,
            "block '{id}' texture_scale_m must be positive and finite"
        );
        ensure!(
            block.textures.parallax_depth_scale.is_finite()
                && (0.0..=0.1).contains(&block.textures.parallax_depth_scale),
            "block '{id}' parallax_depth_scale must be in [0, 0.1]"
        );
        ensure!(
            block.textures.parallax_layers.is_finite()
                && (1.0..=64.0).contains(&block.textures.parallax_layers),
            "block '{id}' parallax_layers must be in [1, 64]"
        );
        ensure!(
            (1..=32).contains(&block.textures.parallax_relief_steps),
            "block '{id}' parallax_relief_steps must be in [1, 32]"
        );
        ensure!(
            block
                .textures
                .fallback_color_srgba
                .iter()
                .all(|channel| channel.is_finite() && (0.0..=1.0).contains(channel)),
            "block '{id}' fallback_color_srgba channels must be finite and in [0, 1]"
        );
        if let Some(alpha_cutoff) = block.textures.alpha_cutoff {
            ensure!(
                alpha_cutoff.is_finite() && (0.0..=1.0).contains(&alpha_cutoff),
                "block '{id}' alpha_cutoff must be finite and in [0, 1]"
            );
        }
        ensure!(
            block.textures.procedural_alpha_shape.is_none()
                || block.textures.alpha_cutoff.is_some(),
            "block '{id}' procedural_alpha_shape requires alpha_cutoff"
        );
        validate_asset_path(&block.textures.albedo)?;
        if let Some(normal) = &block.textures.normal {
            validate_asset_path(normal)?;
        }
        if let Some(specular) = &block.textures.specular {
            validate_asset_path(specular)?;
        }
        if let Some(occlusion) = &block.textures.occlusion {
            validate_asset_path(occlusion)?;
        }
        for (face, variant) in &block.textures.face_variants {
            ensure!(
                matches!(face.as_str(), "top" | "side"),
                "block '{id}' has unsupported face variant '{face}'"
            );
            validate_asset_path(&variant.albedo)?;
            if let Some(normal) = &variant.normal {
                validate_asset_path(normal)?;
            }
            if let Some(specular) = &variant.specular {
                validate_asset_path(specular)?;
            }
        }
        if let Some(terrain) = &block.terrain {
            let (expected_behavior, expected_category) = match terrain.generation_role {
                TerrainGenerationRole::Surface => (
                    BlockBehavior::Granular,
                    matches!(
                        terrain.category,
                        TerrainMaterialCategory::Soil | TerrainMaterialCategory::Sediment
                    ),
                ),
                TerrainGenerationRole::Rock => (
                    BlockBehavior::Solid,
                    terrain.category == TerrainMaterialCategory::Rock,
                ),
                TerrainGenerationRole::Boundary => (
                    BlockBehavior::Solid,
                    terrain.category == TerrainMaterialCategory::Boundary,
                ),
                TerrainGenerationRole::None => (block.behavior, true),
            };
            ensure!(
                block.behavior == expected_behavior && expected_category,
                "block '{id}' terrain category/role conflicts with its physical behavior"
            );
            match terrain.placement {
                BlockPlacementAvailability::GeneratedOnly => ensure!(
                    !selectable_blocks.contains(id),
                    "generated-only block '{id}' must not appear in block selection order"
                ),
                BlockPlacementAvailability::Both | BlockPlacementAvailability::UserPlaceable => {
                    ensure!(
                        selectable_blocks.contains(id),
                        "placeable terrain block '{id}' must appear in block selection order"
                    );
                }
            }
        }
        ensure!(
            matches!(block.behavior, BlockBehavior::Granular) || block.mobility == 0.0,
            "solid block '{id}' must have zero mobility"
        );
    }
    ensure!(
        world.schema_version == SCHEMA_VERSION,
        "unsupported world schema version {}",
        world.schema_version
    );

    validate_environment_settings(engine.environment.day_cycle_seconds)?;
    validate_grid_settings(&engine.grid)?;

    let physics = &engine.physics;
    ensure!(
        physics.meters_per_unit.is_finite()
            && (physics.meters_per_unit - 1.0).abs() <= f32::EPSILON,
        "physics.meters_per_unit must be exactly 1.0 (one world unit is one metre)"
    );
    ensure!(
        physics.gravity_m_s2.iter().all(|value| value.is_finite()),
        "gravity_m_s2 must contain only finite values"
    );
    validate_gravity_multiplier(physics.gravity_multiplier)?;
    ensure!(
        physics.fixed_hz.is_finite() && (30.0..=480.0).contains(&physics.fixed_hz),
        "physics.fixed_hz must be between 30 and 480 Hz"
    );
    ensure!(
        (1..=64).contains(&physics.substeps),
        "physics.substeps must be between 1 and 64"
    );
    ensure!(
        physics.restitution_threshold_m_s.is_finite() && physics.restitution_threshold_m_s >= 0.0,
        "physics.restitution_threshold_m_s must be finite and non-negative"
    );
    ensure!(
        (1..=16).contains(&physics.restitution_iterations),
        "physics.restitution_iterations must be between 1 and 16"
    );
    ensure!(
        physics.contact_damping_ratio.is_finite()
            && (0.1..=20.0).contains(&physics.contact_damping_ratio),
        "physics.contact_damping_ratio must be between 0.1 and 20"
    );
    ensure!(
        physics.contact_frequency_factor.is_finite()
            && (0.1..=10.0).contains(&physics.contact_frequency_factor),
        "physics.contact_frequency_factor must be between 0.1 and 10"
    );
    ensure!(
        physics.max_overlap_solve_speed_m_s.is_finite()
            && physics.max_overlap_solve_speed_m_s > 0.0,
        "physics.max_overlap_solve_speed_m_s must be positive and finite"
    );
    ensure!(
        physics.warm_start_coefficient.is_finite()
            && (0.0..=1.0).contains(&physics.warm_start_coefficient),
        "physics.warm_start_coefficient must be in [0, 1]"
    );
    ensure!(
        physics.sleep_linear_threshold_m_s.is_finite() && physics.sleep_linear_threshold_m_s > 0.0,
        "physics.sleep_linear_threshold_m_s must be positive and finite"
    );
    ensure!(
        physics.sleep_angular_threshold_rad_s.is_finite()
            && physics.sleep_angular_threshold_rad_s > 0.0,
        "physics.sleep_angular_threshold_rad_s must be positive and finite"
    );
    ensure!(
        physics.sleep_after_seconds.is_finite() && physics.sleep_after_seconds > 0.0,
        "physics.sleep_after_seconds must be positive and finite"
    );

    let camera = &engine.camera;
    validate_camera_far_clip_distance(camera.far_clip_distance_m)?;
    ensure!(
        camera
            .spawn_position_m
            .iter()
            .all(|value| value.is_finite()),
        "camera.spawn_position_m must contain only finite values"
    );
    ensure!(camera.yaw_degrees.is_finite(), "camera yaw must be finite");
    ensure!(
        camera.pitch_degrees.is_finite()
            && camera.pitch_degrees.abs() <= CAMERA_PITCH_LIMIT_DEGREES,
        "camera pitch must be between -89 and 89 degrees"
    );
    ensure!(
        camera.move_speed_m_s.is_finite() && camera.move_speed_m_s > 0.0,
        "camera move speed must be positive and finite"
    );
    ensure!(
        camera.sprint_multiplier.is_finite() && camera.sprint_multiplier >= 1.0,
        "camera sprint multiplier must be finite and at least 1.0"
    );
    ensure!(
        camera.mouse_radians_per_pixel.is_finite() && camera.mouse_radians_per_pixel >= 0.0,
        "camera mouse sensitivity must be finite and non-negative"
    );

    ensure!(
        engine.rendering.key_light_illuminance_lux.is_finite()
            && engine.rendering.key_light_illuminance_lux > 0.0,
        "key light illuminance must be positive and finite"
    );
    ensure!(
        engine
            .rendering
            .key_light_rotation_degrees_xyz
            .iter()
            .all(|value| value.is_finite()),
        "key light rotation must contain only finite values"
    );

    let streaming = &engine.streaming;
    validate_lod_distance_settings(
        streaming.load_radius_chunks,
        streaming.lod_visibility_distance_chunks,
        streaming.lod_geometry_errors_m,
        streaming.lod_quality,
        streaming.max_far_lod_chunks,
    )?;
    validate_camera_far_clip_covers_lod(
        camera.far_clip_distance_m,
        streaming.lod_visibility_distance_chunks,
    )?;
    ensure!(
        streaming.unload_radius_chunks > streaming.load_radius_chunks,
        "streaming.unload_radius_chunks must exceed load_radius_chunks to provide hysteresis"
    );
    ensure!(
        streaming.object_chunk_size_m.is_finite() && streaming.object_chunk_size_m > 0.0,
        "streaming.object_chunk_size_m must be positive and finite"
    );
    ensure!(
        streaming.lod_max_screen_error_px.is_finite()
            && (0.25..=8.0).contains(&streaming.lod_max_screen_error_px),
        "streaming.lod_max_screen_error_px must be between 0.25 and 8 pixels"
    );
    ensure!(
        streaming.lod_region_size_world_units.is_finite()
            && (0.25..=4096.0).contains(&streaming.lod_region_size_world_units),
        "streaming.lod_region_size_world_units must be between 0.25 and 4096 world units"
    );
    ensure!(
        streaming.lod_near_distance_chunks.is_finite() && streaming.lod_near_distance_chunks > 0.0,
        "streaming.lod_near_distance_chunks must be positive and finite"
    );
    ensure!(
        streaming.lod_mid_distance_chunks.is_finite()
            && streaming.lod_mid_distance_chunks > streaming.lod_near_distance_chunks,
        "streaming.lod_mid_distance_chunks must exceed the near distance"
    );
    ensure!(
        streaming.lod_far_distance_chunks.is_finite()
            && streaming.lod_far_distance_chunks > streaming.lod_mid_distance_chunks
            && streaming.lod_far_distance_chunks < streaming.lod_visibility_distance_chunks as f32,
        "streaming.lod_far_distance_chunks must exceed the mid distance and remain inside the independent LOD visibility radius"
    );
    ensure!(
        (1..=16).contains(&streaming.max_parallel_chunk_loads),
        "streaming.max_parallel_chunk_loads must be between 1 and 16"
    );
    ensure!(
        (1..=256).contains(&streaming.max_chunk_spawns_per_frame),
        "streaming.max_chunk_spawns_per_frame must be between 1 and 256"
    );
    let maximum_chunk_extent_m = chunks
        .iter()
        .map(|chunk| {
            chunk.dimensions.iter().copied().max().unwrap_or(0) as f32 * chunk.voxel_size_m
        })
        .fold(0.0_f32, f32::max);
    ensure!(
        (maximum_chunk_extent_m * streaming.load_radius_chunks as f32).is_finite()
            && (maximum_chunk_extent_m * streaming.unload_radius_chunks as f32).is_finite()
            && (maximum_chunk_extent_m * streaming.lod_visibility_distance_chunks as f32)
                .is_finite(),
        "streaming radii produce non-finite world-space distances"
    );

    ensure!(
        !materials.materials.is_empty(),
        "material catalogue is empty"
    );
    for (id, material) in &materials.materials {
        ensure!(!id.trim().is_empty(), "material ids cannot be empty");
        ensure!(
            material.density_kg_m3.is_finite() && material.density_kg_m3 > 0.0,
            "material '{id}' density must be positive and finite"
        );
        ensure!(
            material.hardness_index.is_finite() && (0.0..=1.0).contains(&material.hardness_index),
            "material '{id}' hardness_index must be in [0, 1]"
        );
        ensure!(
            material.static_friction.is_finite() && material.static_friction >= 0.0,
            "material '{id}' static friction must be finite and non-negative"
        );
        ensure!(
            material.dynamic_friction.is_finite() && material.dynamic_friction >= 0.0,
            "material '{id}' dynamic friction must be finite and non-negative"
        );
        ensure!(
            material.restitution.is_finite() && (0.0..=1.0).contains(&material.restitution),
            "material '{id}' restitution must be in [0, 1]"
        );
        ensure!(
            material.rolling_resistance_coefficient.is_finite()
                && (0.0..=1.0).contains(&material.rolling_resistance_coefficient),
            "material '{id}' rolling resistance coefficient must be in [0, 1]"
        );
    }

    ensure!(
        !components.definitions.is_empty(),
        "component catalogue is empty"
    );
    for (id, definition) in &components.definitions {
        ensure!(
            !id.trim().is_empty(),
            "component definition ids cannot be empty"
        );
        ensure!(
            materials.materials.contains_key(&definition.material),
            "component definition '{id}' references unknown material '{}'",
            definition.material
        );
        validate_collider(&definition.collider, id)?;
        validate_visual(&definition.visual, id)?;
        if let Some(ccd) = &definition.swept_ccd {
            ensure!(
                matches!(definition.body_type, BodyType::Dynamic),
                "static component definition '{id}' cannot configure swept CCD"
            );
            ensure!(
                ccd.threshold.is_finite() && (0.0..=1.0).contains(&ccd.threshold),
                "component definition '{id}' swept CCD threshold must be finite and in [0, 1]"
            );
        }
        if let Some(bond_strength) = &definition.bond_strength {
            ensure!(
                matches!(&definition.collider, ColliderShape::Cuboid { .. }),
                "bonded component definition '{id}' must use a cuboid collider"
            );
            ensure!(
                [
                    bond_strength.elastic_modulus_pa,
                    bond_strength.tensile_strength_pa,
                    bond_strength.compressive_strength_pa,
                    bond_strength.shear_strength_pa,
                    bond_strength.bending_strength_pa,
                    bond_strength.torsional_strength_pa,
                    bond_strength.damage_rate_per_s,
                ]
                .iter()
                .all(|value| value.is_finite() && *value > 0.0),
                "component '{id}' bond strength values must be positive and finite"
            );
        }
        if let Some(destructibility) = &definition.destructibility {
            ensure!(
                matches!(&definition.collider, ColliderShape::Cuboid { .. }),
                "destructible component definition '{id}' must use a cuboid collider"
            );
            ensure!(
                destructibility.impact_speed_threshold_m_s.is_finite()
                    && destructibility.impact_speed_threshold_m_s > 0.0,
                "component definition '{id}' destruction threshold must be positive and finite"
            );
            ensure!(
                destructibility
                    .fragments_per_axis
                    .iter()
                    .all(|count| (2..=4).contains(count))
                    && destructibility.fragments_per_axis.iter().product::<u32>() <= 64,
                "component definition '{id}' fragments_per_axis must be in [2, 4] with at most 64 fragments"
            );
            ensure!(
                definition.visual.model.is_none(),
                "destructible component definition '{id}' must use a procedural primitive visual"
            );
        }
    }

    if let Some(WorldGeneration::NaturalTerrain {
        biomes,
        big_globe_fields,
        chunk_size_cells,
        base_height_m,
        height_amplitude_m,
        cliff_strength,
        erosion_strength,
        ..
    }) = &world.generation
    {
        ensure!(
            !biomes.is_empty() && biomes.len() <= usize::from(u8::MAX),
            "natural terrain must define between 1 and 255 biome profiles"
        );
        let mut biome_ids = HashSet::new();
        for biome in biomes {
            ensure!(
                !biome.id.trim().is_empty() && biome_ids.insert(&biome.id),
                "natural terrain biome ids must be non-empty and unique"
            );
            ensure!(
                biome
                    .temperature_range
                    .iter()
                    .all(|value| value.is_finite() && (-1.0..=1.0).contains(value))
                    && biome.temperature_range[0] <= biome.temperature_range[1],
                "biome '{}' temperature_range must be an ordered interval in [-1, 1]",
                biome.id
            );
            ensure!(
                biome
                    .moisture_range
                    .iter()
                    .all(|value| value.is_finite() && (-1.0..=1.0).contains(value))
                    && biome.moisture_range[0] <= biome.moisture_range[1],
                "biome '{}' moisture_range must be an ordered interval in [-1, 1]",
                biome.id
            );
            ensure!(
                biome.relief_scale.is_finite() && (0.25..=2.5).contains(&biome.relief_scale),
                "biome '{}' relief_scale must be in [0.25, 2.5]",
                biome.id
            );
            ensure!(
                biome.erosion_scale.is_finite() && (0.0..=2.5).contains(&biome.erosion_scale),
                "biome '{}' erosion_scale must be in [0, 2.5]",
                biome.id
            );
            ensure!(
                biome.cliff_scale.is_finite() && (0.25..=2.5).contains(&biome.cliff_scale),
                "biome '{}' cliff_scale must be in [0.25, 2.5]",
                biome.id
            );
            ensure!(
                biome.soil_depth_m.is_finite() && (0.1..=8.0).contains(&biome.soil_depth_m),
                "biome '{}' soil_depth_m must be in [0.1, 8]",
                biome.id
            );
            ensure!(
                biome.surface_materials.len() < usize::from(u16::MAX),
                "biome '{}' may define at most {} weighted surface materials",
                biome.id,
                u16::MAX - 1
            );
            let surface_block = blocks.blocks.get(&biome.surface_block_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "biome '{}' references unknown surface block '{}'",
                    biome.id,
                    biome.surface_block_id
                )
            })?;
            let rock_block = blocks.blocks.get(&biome.rock_block_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "biome '{}' references unknown rock block '{}'",
                    biome.id,
                    biome.rock_block_id
                )
            })?;
            ensure!(
                surface_block.behavior == BlockBehavior::Granular,
                "biome '{}' surface block '{}' must have granular behavior",
                biome.id,
                biome.surface_block_id
            );
            ensure!(
                rock_block.behavior == BlockBehavior::Solid,
                "biome '{}' rock block '{}' must have solid behavior",
                biome.id,
                biome.rock_block_id
            );
            for rule in &biome.surface_materials {
                let definition = blocks.blocks.get(&rule.block_id).ok_or_else(|| {
                    anyhow::anyhow!(
                        "biome '{}' surface profile references unknown block '{}'",
                        biome.id,
                        rule.block_id
                    )
                })?;
                ensure!(
                    definition.behavior == BlockBehavior::Granular
                        && definition.terrain.as_ref().is_some_and(|metadata| {
                            metadata.generation_role == TerrainGenerationRole::Surface
                        }),
                    "biome '{}' surface profile block '{}' must be tagged as a generated granular surface",
                    biome.id,
                    rule.block_id
                );
                ensure!(
                    rule.weight.is_finite() && (0.001..=1000.0).contains(&rule.weight),
                    "biome '{}' surface profile weight for '{}' must be in [0.001, 1000]",
                    biome.id,
                    rule.block_id
                );
                ensure!(
                    rule.patch_scale_m.is_finite()
                        && (4.0..=100_000.0).contains(&rule.patch_scale_m),
                    "biome '{}' surface profile patch scale for '{}' must be in [4, 100000] m",
                    biome.id,
                    rule.block_id
                );
                for (name, range, bounds) in [
                    (
                        "temperature_range",
                        rule.temperature_range,
                        Some([-1.0, 1.0]),
                    ),
                    ("moisture_range", rule.moisture_range, Some([-1.0, 1.0])),
                    ("elevation_range_m", rule.elevation_range_m, None),
                    ("slope_range", rule.slope_range, Some([0.0, 8.0])),
                ] {
                    if let Some(range) = range {
                        ensure!(
                            range.iter().all(|value| value.is_finite())
                                && range[0] <= range[1]
                                && bounds.is_none_or(|[minimum, maximum]| {
                                    range[0] >= minimum && range[1] <= maximum
                                }),
                            "biome '{}' surface profile '{}' for '{}' is invalid",
                            biome.id,
                            name,
                            rule.block_id
                        );
                    }
                }
            }

            let mut boundary_layers = 0_usize;
            for rule in &biome.rock_layers {
                let definition = blocks.blocks.get(&rule.block_id).ok_or_else(|| {
                    anyhow::anyhow!(
                        "biome '{}' geology profile references unknown block '{}'",
                        biome.id,
                        rule.block_id
                    )
                })?;
                let expected_role = if rule.boundary {
                    TerrainGenerationRole::Boundary
                } else {
                    TerrainGenerationRole::Rock
                };
                ensure!(
                    definition.behavior == BlockBehavior::Solid
                        && definition
                            .terrain
                            .as_ref()
                            .is_some_and(|metadata| { metadata.generation_role == expected_role }),
                    "biome '{}' geology block '{}' must be tagged as {:?}",
                    biome.id,
                    rule.block_id,
                    expected_role
                );
                ensure!(
                    rule.depth_range_m.iter().all(|value| value.is_finite())
                        && rule.depth_range_m[0] >= 0.0
                        && rule.depth_range_m[0] < rule.depth_range_m[1]
                        && rule.depth_range_m[1] <= 512.0,
                    "biome '{}' geology depth range for '{}' must be ordered within [0, 512] m",
                    biome.id,
                    rule.block_id
                );
                ensure!(
                    rule.weight.is_finite() && (0.001..=1000.0).contains(&rule.weight),
                    "biome '{}' geology weight for '{}' must be in [0.001, 1000]",
                    biome.id,
                    rule.block_id
                );
                ensure!(
                    rule.patch_scale_m.is_finite()
                        && (4.0..=100_000.0).contains(&rule.patch_scale_m),
                    "biome '{}' geology patch scale for '{}' must be in [4, 100000] m",
                    biome.id,
                    rule.block_id
                );
                if rule.boundary {
                    boundary_layers += 1;
                    ensure!(
                        rule.depth_range_m[0] >= 64.0,
                        "biome '{}' geological boundary '{}' must begin at least 64 m below the rock top",
                        biome.id,
                        rule.block_id
                    );
                }
            }
            ensure!(
                boundary_layers <= 1,
                "biome '{}' may define at most one exclusive geological boundary layer",
                biome.id
            );
        }
        ensure!(
            *chunk_size_cells == 128,
            "natural-terrain chunk_size_cells must be 128 to match the terrain mesher"
        );
        ensure!(
            (engine.grid.cell_size_world_units - 1.0).abs() <= 1.0e-9,
            "natural terrain requires the 1-unit grid"
        );
        ensure!(
            base_height_m.is_finite() && (8.0..=512.0).contains(base_height_m),
            "natural terrain base_height_m must be in [8, 512]"
        );
        ensure!(
            height_amplitude_m.is_finite() && (4.0..=256.0).contains(height_amplitude_m),
            "natural terrain height_amplitude_m must be in [4, 256]"
        );
        ensure!(
            cliff_strength.is_finite() && (0.0..=2.0).contains(cliff_strength),
            "natural terrain cliff_strength must be in [0, 2]"
        );
        ensure!(
            erosion_strength.is_finite() && (0.0..=2.0).contains(erosion_strength),
            "natural terrain erosion_strength must be in [0, 2]"
        );
        if let Some(fields) = big_globe_fields {
            validate_big_globe_field_settings(fields)?;
        }
        ensure!(
            world.regions.is_empty(),
            "procedural natural-terrain worlds cannot also declare authored voxel regions"
        );
    }

    if let Some(WorldGeneration::FlatPlatform {
        size_units,
        border_height_units,
        border_thickness_units,
    }) = &world.generation
    {
        ensure!(
            (32..=255_000_000).contains(size_units) && size_units % 2 == 0,
            "flat-platform size_units must be an even value in [32, 255000000]"
        );
        ensure!(
            (1..=7).contains(border_height_units),
            "flat-platform border_height_units must be in [1, 7]"
        );
        ensure!(
            (1..=16).contains(border_thickness_units),
            "flat-platform border_thickness_units must be in [1, 16]"
        );
        ensure!(
            world.regions.is_empty(),
            "procedural flat-platform worlds cannot also declare authored voxel regions"
        );
    }

    ensure!(!world.id.trim().is_empty(), "world id cannot be empty");
    ensure!(!world.name.trim().is_empty(), "world name cannot be empty");
    let base_gravity = world.gravity_m_s2.unwrap_or(physics.gravity_m_s2);
    ensure!(
        base_gravity
            .iter()
            .all(|value| (value * physics.gravity_multiplier).is_finite()),
        "effective gravity must remain finite after applying physics.gravity_multiplier"
    );
    if let Some(gravity) = world.gravity_m_s2 {
        ensure!(
            gravity.iter().all(|value| value.is_finite()),
            "world gravity override must contain only finite values"
        );
    }

    let mut ids = HashSet::with_capacity(world.objects.len());
    for instance in &world.objects {
        ensure!(
            !instance.id.trim().is_empty(),
            "instance ids cannot be empty"
        );
        ensure!(
            ids.insert(instance.id.as_str()),
            "duplicate world instance id '{}'",
            instance.id
        );
        ensure!(
            components.definitions.contains_key(&instance.definition),
            "world instance '{}' references unknown component definition '{}'",
            instance.id,
            instance.definition
        );
        ensure!(
            instance.position_m.iter().all(|value| value.is_finite()),
            "world instance '{}' position must contain only finite values",
            instance.id
        );
        ensure!(
            instance
                .rotation_degrees_xyz
                .iter()
                .all(|value| value.is_finite()),
            "world instance '{}' rotation must contain only finite values",
            instance.id
        );
    }

    let mut chunk_ids = HashSet::new();
    let mut chunk_coordinates = HashSet::new();
    for chunk in chunks {
        ensure!(!chunk.id.trim().is_empty(), "chunk id cannot be empty");
        ensure!(
            chunk_ids.insert(chunk.id.as_str()),
            "duplicate chunk id '{}'",
            chunk.id
        );
        ensure!(
            chunk_coordinates.insert(chunk.coordinate),
            "duplicate chunk coordinate {:?}",
            chunk.coordinate
        );
        ensure!(
            chunk
                .dimensions
                .iter()
                .all(|dimension| (1..=32).contains(dimension)),
            "chunk '{}' dimensions must each be in [1, 32]",
            chunk.id
        );
        ensure!(
            chunk.voxel_size_m.is_finite() && chunk.voxel_size_m > 0.0,
            "chunk '{}' voxel_size_m must be positive and finite",
            chunk.id
        );
    }

    Ok(())
}

/// Validates a chunk payload after its asynchronous read completes.
pub fn validate_chunk_file(
    chunk: &ChunkFile,
    source: &ChunkSource,
    components: &ComponentCatalog,
) -> Result<()> {
    ensure!(
        chunk.schema_version == SCHEMA_VERSION,
        "unsupported schema version {} in chunk '{}'",
        chunk.schema_version,
        chunk.id
    );
    ensure!(
        chunk.id == source.id,
        "chunk id '{}' does not match region index id '{}'",
        chunk.id,
        source.id
    );
    ensure!(
        chunk.coordinate == source.coordinate,
        "chunk '{}' coordinates do not match its region index",
        chunk.id
    );
    ensure!(
        chunk.dimensions == source.dimensions,
        "chunk '{}' dimensions do not match its region index",
        chunk.id
    );
    ensure!(
        (chunk.voxel_size_m - source.voxel_size_m).abs()
            <= f32::EPSILON * source.voxel_size_m.max(1.0),
        "chunk '{}' voxel size does not match its region index",
        chunk.id
    );
    ensure!(
        chunk
            .dimensions
            .iter()
            .all(|dimension| (1..=MAX_CHUNK_DIMENSION).contains(dimension)),
        "chunk '{}' dimensions must each be in [1, 32]",
        chunk.id
    );
    ensure!(
        chunk.voxel_size_m.is_finite() && chunk.voxel_size_m > 0.0,
        "chunk '{}' voxel_size_m must be positive and finite",
        chunk.id
    );
    ensure!(
        !chunk.palette.is_empty() && chunk.palette.len() <= 16 && chunk.palette[0] == "air",
        "chunk '{}' palette must contain 1-16 entries and reserve index zero for 'air'",
        chunk.id
    );

    for (index, definition_id) in chunk.palette.iter().enumerate().skip(1) {
        let Some(definition) = components.definitions.get(definition_id) else {
            anyhow::bail!(
                "chunk '{}' palette entry {index} references unknown definition '{definition_id}'",
                chunk.id
            );
        };
        ensure!(
            matches!(&definition.collider, ColliderShape::Cuboid { .. }),
            "chunk '{}' palette entry '{definition_id}' must use a cuboid collider",
            chunk.id
        );
    }

    let mut layer_ids = HashSet::new();
    for layer in &chunk.layers {
        ensure!(
            layer.y < chunk.dimensions[1],
            "chunk '{}' layer y={} is outside its height",
            chunk.id,
            layer.y
        );
        ensure!(
            layer_ids.insert(layer.y),
            "chunk '{}' has duplicate layer y={}",
            chunk.id,
            layer.y
        );
        ensure!(
            layer.rows.len() == chunk.dimensions[2] as usize,
            "chunk '{}' layer {} must contain exactly {} rows",
            chunk.id,
            layer.y,
            chunk.dimensions[2]
        );
        for (z, row) in layer.rows.iter().enumerate() {
            ensure!(
                row.len() == chunk.dimensions[0] as usize && row.is_ascii(),
                "chunk '{}' layer {} row {} must contain exactly {} ASCII palette characters",
                chunk.id,
                layer.y,
                z,
                chunk.dimensions[0]
            );
            for (x, character) in row.chars().enumerate() {
                let Some(palette_index) = character.to_digit(16) else {
                    anyhow::bail!(
                        "chunk '{}' layer {} row {} column {} has invalid palette character '{}'",
                        chunk.id,
                        layer.y,
                        z,
                        x,
                        character
                    );
                };
                ensure!(
                    palette_index < chunk.palette.len() as u32,
                    "chunk '{}' references palette index {} outside its palette",
                    chunk.id,
                    palette_index
                );
            }
        }
    }

    Ok(())
}

fn validate_collider(collider: &ColliderShape, owner: &str) -> Result<()> {
    match collider {
        ColliderShape::Cuboid { half_extents } => ensure!(
            half_extents
                .iter()
                .all(|value| value.is_finite() && *value > 0.0),
            "component '{owner}' cuboid half_extents must be positive and finite"
        ),
        ColliderShape::Sphere { radius } => ensure!(
            radius.is_finite() && *radius > 0.0,
            "component '{owner}' sphere radius must be positive and finite"
        ),
        ColliderShape::Capsule {
            radius,
            segment_length,
        } => ensure!(
            radius.is_finite()
                && *radius > 0.0
                && segment_length.is_finite()
                && *segment_length >= 0.0,
            "component '{owner}' capsule dimensions are invalid"
        ),
    }
    Ok(())
}

fn validate_visual(visual: &super::schema::VisualDefinition, owner: &str) -> Result<()> {
    ensure!(
        visual
            .color_srgba
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value)),
        "component '{owner}' visual color must be finite sRGBA values in [0, 1]"
    );
    ensure!(
        visual.perceptual_roughness.is_finite()
            && (0.0..=1.0).contains(&visual.perceptual_roughness),
        "component '{owner}' roughness must be in [0, 1]"
    );
    ensure!(
        visual.metallic.is_finite() && (0.0..=1.0).contains(&visual.metallic),
        "component '{owner}' metallic value must be in [0, 1]"
    );
    if matches!(visual.alpha_mode, AlphaMode::Opaque) {
        ensure!(
            (visual.color_srgba[3] - 1.0).abs() <= f32::EPSILON,
            "component '{owner}' opaque visual alpha must equal 1.0"
        );
    }

    if let Some(model) = &visual.model {
        validate_asset_path(model).map_err(|error| {
            anyhow::anyhow!("component '{owner}' has invalid model path: {error}")
        })?;
    }
    Ok(())
}

fn validate_asset_path(asset: &str) -> Result<()> {
    let mut parts = asset.split('#');
    let asset_path = parts.next().unwrap_or_default();
    let scene_selector = parts.next();
    ensure!(
        parts.next().is_none(),
        "model reference may contain only one scene selector"
    );
    ensure!(!asset_path.trim().is_empty(), "model path is empty");
    ensure!(
        !asset_path.starts_with('/') && !asset_path.contains('\\'),
        "model paths must be relative and use forward slashes"
    );
    if let Some(selector) = scene_selector {
        let scene_index = selector
            .strip_prefix("Scene")
            .ok_or_else(|| anyhow::anyhow!("model scene selector must use the form '#SceneN'"))?;
        ensure!(
            !scene_index.is_empty() && scene_index.bytes().all(|byte| byte.is_ascii_digit()),
            "model scene selector must use the form '#SceneN'"
        );
        ensure!(
            scene_index.parse::<usize>().is_ok(),
            "model scene selector index is outside the supported range"
        );
    }
    for component in asset_path.split('/') {
        ensure!(
            !component.is_empty() && component != "." && component != "..",
            "model paths cannot contain empty, current-directory, or parent-directory components"
        );
        ensure!(
            !component.contains(':'),
            "model paths cannot contain platform drive or URI prefixes"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        validate_camera_far_clip_covers_lod, validate_camera_far_clip_distance,
        validate_environment_settings, validate_gravity_multiplier, validate_grid_settings,
        validate_lod_distance_settings,
    };
    use crate::config::RuntimeConfig;

    #[test]
    fn gravity_multiplier_validation_rejects_invalid_scales() {
        assert!(validate_gravity_multiplier(0.0).is_ok());
        assert!(validate_gravity_multiplier(1.0).is_ok());
        assert!(validate_gravity_multiplier(6.0).is_ok());
        assert!(validate_gravity_multiplier(100.0).is_ok());
        assert!(validate_gravity_multiplier(-0.01).is_err());
        assert!(validate_gravity_multiplier(100.01).is_err());
        assert!(validate_gravity_multiplier(f32::NAN).is_err());
        assert!(validate_gravity_multiplier(f32::INFINITY).is_err());
    }

    #[test]
    fn environment_cycle_validation_accepts_supported_durations() {
        assert!(validate_environment_settings(7_200.0).is_ok());
        assert!(validate_environment_settings(60.0).is_ok());
        assert!(validate_environment_settings(86_400.0).is_ok());
        assert!(validate_environment_settings(0.0).is_err());
        assert!(validate_environment_settings(f64::NAN).is_err());
        assert!(validate_environment_settings(86_400.1).is_err());
    }

    #[test]
    fn camera_far_clip_validation_accepts_large_world_visibility_ranges() {
        assert!(validate_camera_far_clip_distance(20_000.0).is_ok());
        assert!(validate_camera_far_clip_distance(1_000.0).is_ok());
        assert!(validate_camera_far_clip_distance(1_000_000.0).is_ok());
        assert!(validate_camera_far_clip_distance(999.0).is_err());
        assert!(validate_camera_far_clip_distance(f32::INFINITY).is_err());
        assert!(validate_camera_far_clip_distance(1_000_001.0).is_err());
        assert!(validate_camera_far_clip_covers_lod(20_000.0, 512).is_ok());
        assert!(validate_camera_far_clip_covers_lod(16_000.0, 512).is_err());
    }

    #[test]
    fn lod_distance_validation_accepts_124_and_500000_chunks() {
        assert!(validate_lod_distance_settings(124, 500_000, [0.75, 0.25, 0.05], 1, 4_096).is_ok());
        assert!(validate_lod_distance_settings(124, 500_000, [0.75, 0.25, 0.05], 1, 0).is_ok());
        assert!(
            validate_lod_distance_settings(124, 500_000, [0.75, 0.25, 0.05], 1, 4_097).is_err()
        );
    }

    #[test]
    fn lod_distance_validation_rejects_unsupported_radius_and_quality_values() {
        assert!(validate_lod_distance_settings(125, 500_000, [0.75, 0.25, 0.05], 1, 1024).is_err());
        assert!(validate_lod_distance_settings(124, 500_001, [0.75, 0.25, 0.05], 1, 1024).is_err());
        assert!(validate_lod_distance_settings(124, 126, [0.75, 0.25, 0.05], 1, 1024).is_err());
        assert!(validate_lod_distance_settings(124, 127, [0.75, f32::NAN, 0.05], 1, 1024).is_err());
        assert!(validate_lod_distance_settings(124, 127, [0.75, 0.25, 0.05], 3, 1024).is_err());
        assert!(validate_lod_distance_settings(124, 127, [0.25, 0.75, 0.05], 1, 1024).is_err());
        assert!(validate_lod_distance_settings(124, 127, [0.75, 0.25, 0.0], 1, 1024).is_err());
    }

    #[test]
    fn collider_validation_accepts_valid_shapes_and_rejects_invalid_dimensions() {
        use super::validate_collider;
        use crate::config::ColliderShape;

        assert!(
            validate_collider(
                &ColliderShape::Cuboid {
                    half_extents: [0.5, 0.5, 0.5]
                },
                "valid-cuboid"
            )
            .is_ok()
        );
        assert!(validate_collider(&ColliderShape::Sphere { radius: 0.5 }, "valid-sphere").is_ok());
        assert!(
            validate_collider(
                &ColliderShape::Capsule {
                    radius: 0.25,
                    segment_length: 0.5
                },
                "valid-capsule"
            )
            .is_ok()
        );
        assert!(
            validate_collider(&ColliderShape::Sphere { radius: 0.0 }, "invalid-sphere").is_err()
        );
    }

    #[test]
    fn every_indexed_chunk_payload_matches_its_region_metadata() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let config = RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("tests/fixtures/sandbox/world.json"),
        )
        .expect("sample region metadata should validate");

        for source in &config.chunks {
            let contents = std::fs::read_to_string(&source.path)
                .unwrap_or_else(|error| panic!("could not read chunk '{}': {error}", source.id));
            let chunk: super::super::schema::ChunkFile = serde_json::from_str(&contents)
                .unwrap_or_else(|error| {
                    panic!("chunk '{}' contains invalid JSON: {error}", source.id)
                });
            super::validate_chunk_file(&chunk, source, &config.components).unwrap_or_else(
                |error| panic!("chunk '{}' failed payload validation: {error:#}", source.id),
            );
        }
    }

    #[test]
    fn model_scene_selectors_are_explicit_and_numeric() {
        use super::validate_asset_path;

        assert!(validate_asset_path("models/part.glb").is_ok());
        assert!(validate_asset_path("models/part.glb#Scene0").is_ok());
        assert!(validate_asset_path("models/part.glb#Scene12").is_ok());
        assert!(validate_asset_path("models/part.glb#Scene").is_err());
        assert!(validate_asset_path("models/part.glb#DefaultScene").is_err());
        assert!(validate_asset_path("models/part.glb#Scene-1").is_err());
    }

    #[test]
    fn checked_in_data_and_world_are_valid_without_reading_user_save_data() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let config = RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("tests/fixtures/sandbox/world.json"),
        )
        .expect("sample configuration should validate");

        assert_eq!(config.world.id, "sandbox");
        assert_eq!(config.world.objects.len(), 4);
        assert_eq!(config.chunks.len(), 4);
        assert_eq!(config.world.objects[1].definition, "primitive.steel_block");
        assert_eq!(config.world.objects[2].definition, "primitive.timber_crate");
    }

    #[test]
    fn grid_configuration_requires_positive_finite_cell_size_and_finite_origin() {
        use super::GridSettings;

        assert!(validate_grid_settings(&GridSettings::default()).is_ok());

        for cell_size_world_units in [0.0, -0.25, f64::NAN, f64::INFINITY] {
            let invalid = GridSettings {
                cell_size_world_units,
                ..GridSettings::default()
            };
            assert!(validate_grid_settings(&invalid).is_err());
        }

        let invalid_origin = GridSettings {
            origin_absolute_world_units: [0.0, f64::NAN, 0.0],
            ..GridSettings::default()
        };
        assert!(validate_grid_settings(&invalid_origin).is_err());
    }
}
