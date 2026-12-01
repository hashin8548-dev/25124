use std::collections::BTreeMap;

use serde::Deserialize;

/// Maximum edge length supported by the bounded in-memory voxel mesher.
pub(crate) const MAX_CHUNK_DIMENSION: u32 = 32;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineSettings {
    pub schema_version: u32,
    pub physics: PhysicsSettings,
    pub camera: CameraSettings,
    pub rendering: RenderingSettings,
    pub streaming: StreamingSettings,
    #[serde(default)]
    pub grid: GridSettings,
    #[serde(default)]
    pub environment: EnvironmentSettings,
}

/// Absolute-world grid spacing and alignment. Missing settings use the 1-unit grid.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GridSettings {
    #[serde(default = "default_grid_cell_size_world_units")]
    pub cell_size_world_units: f64,
    #[serde(default)]
    pub origin_absolute_world_units: [f64; 3],
}

fn default_grid_cell_size_world_units() -> f64 {
    1.0
}

impl Default for GridSettings {
    fn default() -> Self {
        Self {
            cell_size_world_units: default_grid_cell_size_world_units(),
            origin_absolute_world_units: [0.0; 3],
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsSettings {
    pub meters_per_unit: f32,
    pub gravity_m_s2: [f32; 3],
    /// Multiplier applied to both engine-default and world-specific gravity vectors.
    #[serde(default = "default_physics_gravity_multiplier")]
    pub gravity_multiplier: f32,
    pub fixed_hz: f64,
    pub substeps: u32,
    pub restitution_threshold_m_s: f32,
    pub restitution_iterations: u32,
    pub contact_damping_ratio: f32,
    pub contact_frequency_factor: f32,
    pub max_overlap_solve_speed_m_s: f32,
    pub warm_start_coefficient: f32,
    pub sleep_linear_threshold_m_s: f32,
    pub sleep_angular_threshold_rad_s: f32,
    pub sleep_after_seconds: f32,
}

fn default_physics_gravity_multiplier() -> f32 {
    1.0
}

fn default_camera_far_clip_distance_m() -> f32 {
    20_000.0
}

fn default_day_cycle_seconds() -> f64 {
    7_200.0
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSettings {
    pub spawn_position_m: [f32; 3],
    pub yaw_degrees: f32,
    pub pitch_degrees: f32,
    pub move_speed_m_s: f32,
    pub sprint_multiplier: f32,
    pub mouse_radians_per_pixel: f32,
    #[serde(default = "default_camera_far_clip_distance_m")]
    pub far_clip_distance_m: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSettings {
    #[serde(default = "default_day_cycle_seconds")]
    pub day_cycle_seconds: f64,
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self {
            day_cycle_seconds: default_day_cycle_seconds(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderingSettings {
    pub key_light_illuminance_lux: f32,
    pub key_light_rotation_degrees_xyz: [f32; 3],
    pub shadows_enabled: bool,
}

fn default_object_chunk_size_m() -> f32 {
    16.0
}

fn default_lod_mid_distance_chunks() -> f32 {
    1.75
}

fn default_lod_visibility_distance_chunks() -> u32 {
    512
}

fn default_lod_geometry_errors_m() -> [f32; 3] {
    [0.75, 0.25, 0.05]
}

fn default_lod_max_screen_error_px() -> f32 {
    2.0
}

fn default_lod_region_size_world_units() -> f64 {
    32.0
}

fn default_lod_quality() -> u8 {
    1
}

fn default_max_far_lod_chunks() -> u32 {
    1024
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamingSettings {
    pub load_radius_chunks: u32,
    pub unload_radius_chunks: u32,
    #[serde(default = "default_object_chunk_size_m")]
    pub object_chunk_size_m: f32,
    pub max_parallel_chunk_loads: u32,
    pub max_chunk_spawns_per_frame: u32,
    pub greedy_meshing_enabled: bool,
    pub lod_enabled: bool,
    pub lod_near_distance_chunks: f32,
    #[serde(default = "default_lod_mid_distance_chunks")]
    pub lod_mid_distance_chunks: f32,
    pub lod_far_distance_chunks: f32,
    /// Independent outer radius for render-only hierarchical LOD coverage.
    #[serde(default = "default_lod_visibility_distance_chunks")]
    pub lod_visibility_distance_chunks: u32,
    /// Performance, Balanced, Quality world-space surface error thresholds.
    #[serde(default = "default_lod_geometry_errors_m")]
    pub lod_geometry_errors_m: [f32; 3],
    /// Maximum projected geometric error allowed for a selected surface LOD.
    #[serde(default = "default_lod_max_screen_error_px")]
    pub lod_max_screen_error_px: f32,
    /// Coarse spatial region width used to constrain adjacent LOD transitions.
    #[serde(default = "default_lod_region_size_world_units")]
    pub lod_region_size_world_units: f64,
    /// Selected geometry-quality profile: 0 = Performance, 1 = Balanced, 2 = Quality.
    #[serde(default = "default_lod_quality")]
    pub lod_quality: u8,
    /// Maximum authored chunks retained in the residency-independent far-LOD cache.
    /// Zero disables authored far-chunk LOD without disabling resident-chunk LOD.
    #[serde(default = "default_max_far_lod_chunks")]
    pub max_far_lod_chunks: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCatalog {
    pub schema_version: u32,
    pub materials: BTreeMap<String, MaterialDefinition>,
}

fn default_material_hardness_index() -> f32 {
    0.5
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialDefinition {
    pub density_kg_m3: f32,
    /// Normalized gameplay resistance for future fracture and indentation models (0 = soft, 1 = hard).
    #[serde(default = "default_material_hardness_index")]
    pub hardness_index: f32,
    pub static_friction: f32,
    pub dynamic_friction: f32,
    pub restitution: f32,
    #[serde(default)]
    pub rolling_resistance_coefficient: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentCatalog {
    pub schema_version: u32,
    pub definitions: BTreeMap<String, ComponentDefinition>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentDefinition {
    pub body_type: BodyType,
    pub collider: ColliderShape,
    pub material: String,
    pub swept_ccd: Option<SweptCcdDefinition>,
    #[serde(default)]
    pub destructibility: Option<DestructibilityDefinition>,
    #[serde(default)]
    pub bond_strength: Option<BondStrengthDefinition>,
    pub visual: VisualDefinition,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DestructibilityDefinition {
    pub impact_speed_threshold_m_s: f32,
    pub fragments_per_axis: [u32; 3],
}

/// Material-level stiffness, progressive damage and section failure limits for structural bonds.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BondStrengthDefinition {
    #[serde(default = "default_elastic_modulus_pa")]
    pub elastic_modulus_pa: f32,
    pub tensile_strength_pa: f32,
    #[serde(default = "default_compressive_strength_pa")]
    pub compressive_strength_pa: f32,
    pub shear_strength_pa: f32,
    pub bending_strength_pa: f32,
    pub torsional_strength_pa: f32,
    #[serde(default = "default_damage_rate_per_s")]
    pub damage_rate_per_s: f32,
}

fn default_elastic_modulus_pa() -> f32 {
    1.0e9
}
fn default_compressive_strength_pa() -> f32 {
    1.0e7
}
fn default_damage_rate_per_s() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CcdFilterDefinition {
    Default,
    Dynamic,
    All,
    None,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SweepModeDefinition {
    Linear,
    NonLinear,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweptCcdDefinition {
    pub filter: CcdFilterDefinition,
    pub mode: SweepModeDefinition,
    pub threshold: f32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BodyType {
    Static,
    Dynamic,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ColliderShape {
    Cuboid { half_extents: [f32; 3] },
    Sphere { radius: f32 },
    Capsule { radius: f32, segment_length: f32 },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    Opaque,
    Blend,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualDefinition {
    pub model: Option<String>,
    pub color_srgba: [f32; 4],
    pub perceptual_roughness: f32,
    pub metallic: f32,
    pub alpha_mode: AlphaMode,
}

/// Data-driven catalog for terrain materials. This is separate from rigid-body component
/// definitions because a terrain block is a surface/material behavior, not an ECS body.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockCatalog {
    pub schema_version: u32,
    #[serde(default)]
    pub selection_order: Vec<String>,
    pub blocks: BTreeMap<String, BlockDefinition>,
}

impl BlockCatalog {
    pub fn selectable_block_id(&self, index: usize) -> Option<&str> {
        if self.selection_order.is_empty() {
            self.blocks.keys().nth(index).map(String::as_str)
        } else {
            self.selection_order.get(index).map(String::as_str)
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockDefinition {
    pub behavior: BlockBehavior,
    pub material: String,
    pub mass_per_placement: f32,
    /// Terrain height contributed by one placement; gameplay mass remains independent.
    pub height_per_placement_m: f32,
    pub angle_of_repose_degrees: f32,
    pub mobility: f32,
    pub textures: BlockTextureDefinition,
    /// Optional classification used to validate procedural material-profile references.
    /// Legacy definitions remain valid and keep their existing placement behavior.
    #[serde(default)]
    pub terrain: Option<BlockTerrainMetadata>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerrainMaterialCategory {
    Soil,
    Sediment,
    Rock,
    Boundary,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerrainGenerationRole {
    Surface,
    Rock,
    Boundary,
    None,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlockPlacementAvailability {
    Both,
    UserPlaceable,
    GeneratedOnly,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockTerrainMetadata {
    pub category: TerrainMaterialCategory,
    pub generation_role: TerrainGenerationRole,
    pub placement: BlockPlacementAvailability,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlockBehavior {
    Granular,
    Solid,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PbrTextureFormat {
    /// Legacy SEUS/oldPBR packing: RGB normal, A height; specular R smoothness,
    /// G metalness, B emission.
    OldPbr,
    /// LabPBR has a different channel layout and must use its own decoder.
    LabPbr,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockFaceTextureDefinition {
    pub albedo: String,
    #[serde(default)]
    pub normal: Option<String>,
    #[serde(default)]
    pub specular: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProceduralAlphaShape {
    LeafCluster,
    Flower,
    Mushroom,
    Sapling,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockTextureDefinition {
    pub albedo: String,
    /// Optional oldPBR normal/height map. Missing maps do not disable other material inputs.
    #[serde(default)]
    pub normal: Option<String>,
    /// Optional oldPBR specular map. Missing maps do not disable other material inputs.
    #[serde(default)]
    pub specular: Option<String>,
    /// Optional linear-space occlusion texture. OldPBR does not define an AO channel.
    #[serde(default)]
    pub occlusion: Option<String>,
    /// Generic per-face source maps. Supported keys are "top" and "side"; each face
    /// independently inherits the block's PBR decoder, UV scale and parallax settings.
    #[serde(default)]
    pub face_variants: BTreeMap<String, BlockFaceTextureDefinition>,
    /// Optional alpha-mask cutoff for foliage and small plant materials.
    #[serde(default)]
    pub alpha_cutoff: Option<f32>,
    /// Shape used only when an authored albedo is unavailable and a procedural fallback is built.
    #[serde(default)]
    pub procedural_alpha_shape: Option<ProceduralAlphaShape>,
    pub pbr_format: PbrTextureFormat,
    /// Fallback base color used only when this block's configured texture set is unavailable.
    pub fallback_color_srgba: [f32; 4],
    /// Normal-map Y convention is pack-specific; true flips the tangent-space green axis.
    pub normal_map_y_flip: bool,
    pub texture_scale_m: f32,
    pub parallax_depth_scale: f32,
    pub parallax_layers: f32,
    /// Binary-search refinements used by Relief parallax mapping.
    #[serde(default = "default_parallax_relief_steps")]
    pub parallax_relief_steps: u32,
}

fn default_parallax_relief_steps() -> u32 {
    12
}

/// Climate and landform profile selected by absolute-world temperature and moisture fields.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerrainBiomeDefinition {
    pub id: String,
    /// Higher-priority matching profiles override lower-priority profiles.
    pub priority: i32,
    /// Normalized procedural temperature interval in [-1, 1].
    pub temperature_range: [f32; 2],
    /// Normalized procedural moisture interval in [-1, 1].
    pub moisture_range: [f32; 2],
    pub relief_scale: f32,
    pub erosion_scale: f32,
    pub cliff_scale: f32,
    pub soil_depth_m: f32,
    pub surface_block_id: String,
    pub rock_block_id: String,
    /// Optional weighted surface variants. Empty keeps the legacy surface material unchanged.
    #[serde(default)]
    pub surface_materials: Vec<TerrainSurfaceMaterialRule>,
    /// Optional weighted geological strata, selected by depth and stable absolute-world fields.
    #[serde(default)]
    pub rock_layers: Vec<TerrainRockLayerRule>,
}

/// A surface material eligible under climate, elevation and slope conditions. Weights are
/// relative selection weights; patch_scale_m controls spatial coherence, not cell randomness.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerrainSurfaceMaterialRule {
    pub block_id: String,
    pub weight: f32,
    pub patch_scale_m: f64,
    #[serde(default)]
    pub temperature_range: Option<[f32; 2]>,
    #[serde(default)]
    pub moisture_range: Option<[f32; 2]>,
    #[serde(default)]
    pub elevation_range_m: Option<[f32; 2]>,
    #[serde(default)]
    pub slope_range: Option<[f32; 2]>,
}

/// Optional rock variation within a depth interval measured downward from the rock/soil
/// boundary. Overlapping rules are resolved with independent per-material deterministic salts.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerrainRockLayerRule {
    pub block_id: String,
    pub depth_range_m: [f32; 2],
    pub weight: f32,
    pub patch_scale_m: f64,
    /// Boundary layers replace all weighted rock variants while inside their depth interval.
    #[serde(default)]
    pub boundary: bool,
}

/// Source-configured two-dimensional Big Globe field stack used as a climate/snow adjunct.
/// Grid salts retain their original decode paths explicitly, so moving a layer in this target
/// schema cannot silently reseed the source field.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeGridStackSettings {
    pub layers: Vec<BigGlobeGridLayerSettings>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BigGlobeGridInterpolation {
    Smooth,
    Cubic,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeGridLayerSettings {
    #[serde(rename = "type")]
    pub interpolation: BigGlobeGridInterpolation,
    pub scale_x: i32,
    pub scale_z: i32,
    pub amplitude: f64,
    /// Full AutoCodec decode path to this grid's implicit salt field in Big Globe 3.12.0.
    pub seed_path: String,
    /// Precomputed Java Permuter salt. Validation asserts this equals seed_path's recursive
    /// AutoCodec derivation; sampling never reparses strings in the per-column hot loop.
    pub seed_salt: u64,
}

/// Reproduce Big Globe Seed.computeSeedFromPath() over object-member names and array indices.
pub(crate) fn compute_big_globe_seed_from_path(path: &str) -> u64 {
    const PHI64: u64 = 0x9E37_79B9_7F4A_7C15;
    fn stafford(mut value: u64) -> u64 {
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }
    fn permute(seed: u64, value: i32) -> u64 {
        stafford(seed.wrapping_add((value as i64 as u64).wrapping_mul(PHI64)))
    }

    let mut seed = 0_u64;
    let mut chars = path.chars().peekable();
    while chars.peek().is_some() {
        let mut member = String::new();
        while let Some(character) = chars.peek().copied() {
            if character == '.' || character == '[' {
                break;
            }
            member.push(character);
            chars.next();
        }
        for code_unit in member.encode_utf16() {
            seed = permute(seed, i32::from(code_unit));
        }
        if chars.peek() == Some(&'.') {
            chars.next();
        } else if chars.peek() == Some(&'[') {
            chars.next();
            let mut index = String::new();
            while let Some(character) = chars.next() {
                if character == ']' {
                    break;
                }
                index.push(character);
            }
            if let Ok(index) = index.parse::<i32>() {
                seed = permute(seed, index);
            }
        } else {
            break;
        }
    }
    seed
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeSigmoidGridSettings {
    pub min: f64,
    pub max: f64,
    pub exponent_scale: f64,
    pub base: BigGlobeGridStackSettings,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeErosionGridSettings {
    pub amplitude: f64,
    pub grid: BigGlobeGridStackSettings,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeShelfHeightSettings {
    pub layer1: BigGlobeGridStackSettings,
    pub layer2: BigGlobeGridStackSettings,
    pub layer3: BigGlobeGridStackSettings,
    pub layer4: BigGlobeGridStackSettings,
    pub curve_normalization: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeSnowHeightSettings {
    pub offset_m: f64,
    pub height_scale: f64,
    pub temperature_scale: f64,
    pub sea_level_blend_distance_m: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BigGlobeOverworldFieldSettings {
    pub sea_level_m: f64,
    pub hilliness: BigGlobeSigmoidGridSettings,
    pub cliffiness: BigGlobeSigmoidGridSettings,
    pub cliff_scale_m: f64,
    pub shelf_height: BigGlobeShelfHeightSettings,
    pub erosion: Vec<BigGlobeErosionGridSettings>,
    pub temperature: BigGlobeGridStackSettings,
    pub temperature_height_lapse_per_m: f64,
    pub snow_height: BigGlobeSnowHeightSettings,
}

/// Declarative world-generation parameters. Generated terrain is materialized only for
/// chunks requested by the streaming scheduler.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorldGeneration {
    FlatPlatform {
        size_units: u64,
        border_height_units: u32,
        border_thickness_units: u32,
    },
    /// Continuous terrain sampled on the absolute-world grid (not the legacy voxel lattice).
    NaturalTerrain {
        seed: u64,
        /// Climate-selected landform and surface-material profiles.
        biomes: Vec<TerrainBiomeDefinition>,
        /// Optional source-compatible Big Globe Overworld snow/climate fields. Older manifests
        /// omit this adjunct and retain their existing target heightfield behavior.
        #[serde(default)]
        big_globe_fields: Option<BigGlobeOverworldFieldSettings>,
        chunk_size_cells: u32,
        base_height_m: f32,
        height_amplitude_m: f32,
        cliff_strength: f32,
        erosion_strength: f32,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub preview_asset: Option<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, serde_json::Value>,
    pub gravity_m_s2: Option<[f32; 3]>,
    /// Optional deterministic terrain recipe; region files remain supported for authored worlds.
    #[serde(default)]
    pub generation: Option<WorldGeneration>,
    #[serde(default)]
    pub regions: Vec<String>,
    pub objects: Vec<WorldObjectInstance>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionManifest {
    pub schema_version: u32,
    pub id: String,
    pub coordinate: [i32; 2],
    pub chunks: Vec<ChunkReference>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkReference {
    pub id: String,
    pub coordinate: [i32; 3],
    pub dimensions: [u32; 3],
    pub voxel_size_m: f32,
    pub path: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkFile {
    pub schema_version: u32,
    pub id: String,
    pub coordinate: [i32; 3],
    pub dimensions: [u32; 3],
    pub voxel_size_m: f32,
    /// Palette index zero is reserved for air. Remaining entries reference component definitions.
    pub palette: Vec<String>,
    /// Each row contains one hexadecimal palette index per X cell; rows are ordered by Z.
    pub layers: Vec<ChunkLayer>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkLayer {
    pub y: u32,
    pub rows: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldObjectInstance {
    pub id: String,
    pub definition: String,
    pub position_m: [f32; 3],
    pub rotation_degrees_xyz: [f32; 3],
}

#[cfg(test)]
mod tests {
    use super::{EngineSettings, GridSettings, StreamingSettings};

    #[test]
    fn legacy_streaming_settings_default_new_spatial_and_lod_fields() {
        let settings: StreamingSettings = serde_json::from_str(
            r#"{
                "load_radius_chunks": 2,
                "unload_radius_chunks": 3,
                "max_parallel_chunk_loads": 2,
                "max_chunk_spawns_per_frame": 2,
                "greedy_meshing_enabled": true,
                "lod_enabled": true,
                "lod_near_distance_chunks": 1.0,
                "lod_far_distance_chunks": 2.5
            }"#,
        )
        .unwrap();

        assert_eq!(settings.object_chunk_size_m, 16.0);
        assert_eq!(settings.lod_mid_distance_chunks, 1.75);
        assert_eq!(settings.lod_visibility_distance_chunks, 512);
        assert_eq!(settings.lod_geometry_errors_m, [0.75, 0.25, 0.05]);
        assert_eq!(settings.lod_max_screen_error_px, 2.0);
        assert_eq!(settings.lod_region_size_world_units, 32.0);
        assert_eq!(settings.lod_quality, 1);
        assert_eq!(settings.max_far_lod_chunks, 1024);
    }

    #[test]
    fn legacy_engine_settings_default_the_new_grid_section() {
        let mut legacy_value: serde_json::Value =
            serde_json::from_str(include_str!("../../data/engine.json")).unwrap();
        legacy_value.as_object_mut().unwrap().remove("grid");

        let engine: EngineSettings = serde_json::from_value(legacy_value).unwrap();
        assert_eq!(engine.grid, GridSettings::default());
        assert_eq!(engine.grid.cell_size_world_units, 1.0);
        assert_eq!(engine.grid.origin_absolute_world_units, [0.0; 3]);
    }

    #[test]
    fn partial_grid_configuration_defaults_its_absolute_origin() {
        let settings: GridSettings =
            serde_json::from_str(r#"{"cell_size_world_units":0.5}"#).unwrap();

        assert_eq!(settings.cell_size_world_units, 0.5);
        assert_eq!(settings.origin_absolute_world_units, [0.0; 3]);
    }

    #[test]
    fn legacy_engine_settings_default_gravity_multiplier_to_one() {
        let mut value: serde_json::Value =
            serde_json::from_str(include_str!("../../data/engine.json")).unwrap();
        value["physics"]
            .as_object_mut()
            .unwrap()
            .remove("gravity_multiplier");

        let engine: EngineSettings = serde_json::from_value(value).unwrap();
        assert_eq!(engine.physics.gravity_multiplier, 1.0);
    }
}
