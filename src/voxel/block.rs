use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    BlockBehaviorHandler, BlockLightProperties, BlockMiningProperties, BlockPersistenceProperties,
    BlockPosition, BlockStateKey, BlockSupportRule, NamespacedId,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockFace {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl BlockFace {
    pub const ALL: [Self; 6] = [
        Self::Down,
        Self::Up,
        Self::North,
        Self::South,
        Self::West,
        Self::East,
    ];

    pub fn opposite(self) -> Self {
        match self {
            Self::Down => Self::Up,
            Self::Up => Self::Down,
            Self::North => Self::South,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::East => Self::West,
        }
    }
}

/// Axis-aligned box in normalized block-local coordinates [0, 1]³.
///
/// Shape lists are deliberately bounded: selection is evaluated by every DDA cell visit and
/// partial collision boxes become children of a per-source-chunk Avian compound collider.
const MAX_BOXES_PER_LOCAL_SHAPE: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl UnitBox {
    pub fn new(min: [f32; 3], max: [f32; 3]) -> Result<Self, String> {
        let value = Self { min, max };
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), String> {
        for axis in 0..3 {
            if !self.min[axis].is_finite()
                || !self.max[axis].is_finite()
                || self.min[axis] < 0.0
                || self.max[axis] > 1.0
                || self.min[axis] >= self.max[axis]
            {
                return Err(format!(
                    "invalid unit-box interval on axis {axis}: [{}, {}]",
                    self.min[axis], self.max[axis]
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ModelGeometry {
    FullCube,
    Partial { boxes: Vec<UnitBox> },
    CrossedPlanes,
    Custom { model_id: NamespacedId },
    FluidSurface,
    Invisible,
}

impl ModelGeometry {
    pub fn validate(&self) -> Result<(), String> {
        if let Self::Partial { boxes } = self {
            if boxes.is_empty() {
                return Err("partial block geometry must contain at least one box".to_owned());
            }
            if boxes.len() > MAX_BOXES_PER_LOCAL_SHAPE {
                return Err(format!(
                    "partial block geometry exceeds the {MAX_BOXES_PER_LOCAL_SHAPE}-box per-shape limit"
                ));
            }
            for shape in boxes {
                shape.validate()?;
            }
        }
        Ok(())
    }

    pub fn is_rendered(&self) -> bool {
        !matches!(self, Self::Invisible)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceUvTransform {
    /// Clockwise quarter-turns, canonical range 0..=3.
    pub quarter_turns_clockwise: u8,
    pub mirror_u: bool,
    pub mirror_v: bool,
}

impl FaceUvTransform {
    pub fn validate(&self) -> Result<(), String> {
        if self.quarter_turns_clockwise > 3 {
            return Err("face UV rotation must be in the range 0..=3 quarter-turns".to_owned());
        }
        Ok(())
    }
}

/// Map references are explicit source paths. A missing map is None; it is never filled by
/// borrowing a similarly named texture from another block.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceTextureMaps {
    pub albedo: Option<String>,
    pub normal: Option<String>,
    pub specular: Option<String>,
    pub roughness: Option<String>,
    pub metallic: Option<String>,
    pub height: Option<String>,
    pub ambient_occlusion: Option<String>,
    pub emissive: Option<String>,
    pub transparency_mask: Option<String>,
}

impl FaceTextureMaps {
    pub fn validate(&self) -> Result<(), String> {
        for (role, path) in [
            ("albedo", &self.albedo),
            ("normal", &self.normal),
            ("specular", &self.specular),
            ("roughness", &self.roughness),
            ("metallic", &self.metallic),
            ("height", &self.height),
            ("ambient_occlusion", &self.ambient_occlusion),
            ("emissive", &self.emissive),
            ("transparency_mask", &self.transparency_mask),
        ] {
            if let Some(path) = path
                && (path.trim().is_empty() || path.contains('\0'))
            {
                return Err(format!("invalid {role} texture asset path"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaceCullingRule {
    Never,
    #[default]
    OpaqueFullFace,
    SameStateOrOpaqueFullFace,
}

/// Describes which of this block's complete faces can hide a neighboring block face.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceOcclusion {
    pub full_faces: BTreeSet<BlockFace>,
}

impl FaceOcclusion {
    pub fn full_cube() -> Self {
        Self {
            full_faces: BlockFace::ALL.into_iter().collect(),
        }
    }

    pub fn occludes(&self, face: BlockFace) -> bool {
        self.full_faces.contains(&face)
    }
}

/// Faces that can physically support another block, independent of render occlusion,
/// collision geometry, selection geometry, or visual model geometry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockSupportFaces {
    #[serde(default)]
    pub full_faces: BTreeSet<BlockFace>,
}

impl BlockSupportFaces {
    pub fn full_cube() -> Self {
        Self {
            full_faces: BlockFace::ALL.into_iter().collect(),
        }
    }

    pub fn supports_full_face(&self, face: BlockFace) -> bool {
        self.full_faces.contains(&face)
    }

    pub fn is_full_cube(&self) -> bool {
        BlockFace::ALL
            .into_iter()
            .all(|face| self.full_faces.contains(&face))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockModel {
    pub geometry: ModelGeometry,
    /// Face-specific entries take priority over the explicitly configured default mapping.
    pub face_textures: BTreeMap<BlockFace, FaceTextureMaps>,
    pub default_texture: Option<FaceTextureMaps>,
    pub face_uv: BTreeMap<BlockFace, FaceUvTransform>,
    pub culling: FaceCullingRule,
}

impl Default for BlockModel {
    fn default() -> Self {
        Self {
            geometry: ModelGeometry::FullCube,
            face_textures: BTreeMap::new(),
            default_texture: None,
            face_uv: BTreeMap::new(),
            culling: FaceCullingRule::OpaqueFullFace,
        }
    }
}

impl BlockModel {
    pub fn texture_for_face(&self, face: BlockFace) -> Option<&FaceTextureMaps> {
        self.face_textures
            .get(&face)
            .or(self.default_texture.as_ref())
    }

    pub fn uv_for_face(&self, face: BlockFace) -> FaceUvTransform {
        self.face_uv.get(&face).copied().unwrap_or_default()
    }

    pub fn validate(&self) -> Result<(), String> {
        self.geometry.validate()?;
        for (face, texture) in &self.face_textures {
            texture
                .validate()
                .map_err(|error| format!("{face:?} face: {error}"))?;
        }
        if let Some(texture) = &self.default_texture {
            texture.validate()?;
        }
        for transform in self.face_uv.values() {
            transform.validate()?;
        }
        Ok(())
    }
}

/// Discrete model-space transform from a Minecraft 1.19.2 blockstate variant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockModelTransform {
    pub x_rotation_degrees: u16,
    pub y_rotation_degrees: u16,
    /// cube_mirrored resolves to a U-reversed face UV rectangle for every face.
    pub mirror_u: bool,
    pub uv_lock: bool,
}

impl BlockModelTransform {
    pub fn validate(&self) -> Result<(), String> {
        if ![0, 90, 180, 270].contains(&self.x_rotation_degrees) {
            return Err("block model X rotation must be 0, 90, 180 or 270 degrees".to_owned());
        }
        if ![0, 90, 180, 270].contains(&self.y_rotation_degrees) {
            return Err("block model Y rotation must be 0, 90, 180 or 270 degrees".to_owned());
        }
        Ok(())
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }
}

fn default_block_model_weight() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockModelVariant {
    /// All listed state properties must match. An empty map is the unconditional variant.
    pub when: BTreeMap<String, String>,
    /// Minecraft's default model-choice weight is one.
    #[serde(default = "default_block_model_weight")]
    pub weight: u32,
    #[serde(default)]
    pub transform: BlockModelTransform,
    pub model: BlockModel,
}

/// Resolved data for one position-stable model alternative.
#[derive(Clone, Copy, Debug)]
pub struct BlockModelSelection<'a> {
    pub model: &'a BlockModel,
    pub transform: BlockModelTransform,
    pub variant_index: Option<usize>,
}

/// Optional position-stable horizontal translation for Minecraft-style offset blocks.
///
/// The capability is separate from model transforms: it is derived from the absolute block
/// position and shared by rendering, selection and interaction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BlockPositionOffset {
    #[default]
    None,
    MinecraftXz {
        max_horizontal_offset: f32,
    },
}

impl BlockPositionOffset {
    pub const MINECRAFT_DEFAULT_MAX_HORIZONTAL_OFFSET: f32 = 0.25;

    /// Resolve the source-compatible X/Z displacement in metres.
    ///
    /// Minecraft 1.19.2 uses the stable BlockPos seed at (x, 0, z), with four bits
    /// per horizontal axis. Arithmetic remains f32 until callers promote the result.
    pub fn resolve(self, position: BlockPosition) -> Result<[f32; 2], String> {
        let Self::MinecraftXz {
            max_horizontal_offset,
        } = self
        else {
            return Ok([0.0, 0.0]);
        };

        if position.x < i64::from(i32::MIN)
            || position.x > i64::from(i32::MAX)
            || position.z < i64::from(i32::MIN)
            || position.z > i64::from(i32::MAX)
        {
            return Err(format!(
                "block position {:?} exceeds Minecraft 1.19.2's signed 32-bit X/Z offset range",
                position
            ));
        }
        if !max_horizontal_offset.is_finite()
            || max_horizontal_offset <= 0.0
            || max_horizontal_offset > Self::MINECRAFT_DEFAULT_MAX_HORIZONTAL_OFFSET
        {
            return Err(format!(
                "Minecraft XZ maximum horizontal offset must be finite and in (0, {}]",
                Self::MINECRAFT_DEFAULT_MAX_HORIZONTAL_OFFSET
            ));
        }

        let seed = minecraft_block_rendering_seed(BlockPosition {
            x: position.x,
            y: 0,
            z: position.z,
        });
        let displacement = |shift: u32| {
            let sample = ((seed >> shift) & 15) as f32;
            let normalized = sample / 15.0_f32;
            let centered = normalized - 0.5_f32;
            let half_scaled = centered * 0.5_f32;
            let scaled = half_scaled * max_horizontal_offset;
            scaled.clamp(-max_horizontal_offset, max_horizontal_offset)
        };

        Ok([displacement(0), displacement(8)])
    }

    fn maximum_axis_displacement(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::MinecraftXz {
                max_horizontal_offset,
            } => max_horizontal_offset * 0.25_f32,
        }
    }

    fn validate_for(self, capabilities: &BlockCapabilities) -> Result<(), String> {
        let Self::MinecraftXz {
            max_horizontal_offset,
        } = self
        else {
            return Ok(());
        };
        if !max_horizontal_offset.is_finite()
            || max_horizontal_offset <= 0.0
            || max_horizontal_offset > Self::MINECRAFT_DEFAULT_MAX_HORIZONTAL_OFFSET
        {
            return Err(format!(
                "Minecraft XZ maximum horizontal offset must be finite and in (0, {}]",
                Self::MINECRAFT_DEFAULT_MAX_HORIZONTAL_OFFSET
            ));
        }
        if capabilities.collision != CollisionShape::None {
            return Err("Minecraft XZ position offsets require collision-free blocks".to_owned());
        }
        if !capabilities.occlusion.full_faces.is_empty() {
            return Err("Minecraft XZ position offsets cannot declare occluding faces".to_owned());
        }
        if !capabilities.support_faces.full_faces.is_empty() {
            return Err("Minecraft XZ position offsets cannot declare support faces".to_owned());
        }
        if capabilities.model.culling != FaceCullingRule::Never
            || capabilities
                .model_variants
                .iter()
                .any(|variant| variant.model.culling != FaceCullingRule::Never)
        {
            return Err("Minecraft XZ position offsets require FaceCullingRule::Never".to_owned());
        }

        let maximum = self.maximum_axis_displacement();
        match &capabilities.selection {
            SelectionShape::None => {}
            SelectionShape::Boxes { boxes } => {
                let maximum_local = 1.0_f32 - maximum;
                for shape in boxes {
                    if shape.min[0] < maximum
                        || shape.min[2] < maximum
                        || shape.max[0] > maximum_local
                        || shape.max[2] > maximum_local
                    {
                        return Err(
                            "Minecraft XZ position offset would move a selection box outside its DDA cell"
                                .to_owned(),
                        );
                    }
                }
            }
            SelectionShape::FullCube | SelectionShape::SameAsCollision => {
                return Err(
                    "Minecraft XZ position offsets require SelectionShape::None or selection boxes confined to the DDA cell"
                        .to_owned(),
                );
            }
        }
        Ok(())
    }
}

/// Minecraft 1.19.2 AbstractBlock.getRenderingSeed / Mth.getSeed(BlockPos).
pub fn minecraft_block_rendering_seed(position: BlockPosition) -> i64 {
    let seed = (position.x.wrapping_mul(3_129_871))
        ^ (position.z.wrapping_mul(116_129_781))
        ^ i64::from(position.y);
    seed.wrapping_mul(seed)
        .wrapping_mul(42_317_861)
        .wrapping_add(seed.wrapping_mul(11))
        >> 16
}

/// Low 32 bits of LegacyRandomSource.nextLong after setSeed(seed).
/// BitRandomSource.nextLong concatenates two next(32) values; WeightedBakedModel then narrows
/// the long back to i32, so the second LCG step supplies the weighted-choice input.
pub(crate) fn minecraft_weighted_choice_random(seed: i64) -> i32 {
    minecraft_weighted_choice_random_after(seed, 0)
}

/// Return the low 32 bits of the next LegacyRandomSource.nextLong after the requested
/// number of weighted-model choices have already consumed one nextLong each.
pub(crate) fn minecraft_weighted_choice_random_after(seed: i64, consumed_draws: usize) -> i32 {
    const MULTIPLIER: u64 = 25_214_903_917;
    const INCREMENT: u64 = 11;
    const MASK: u64 = (1_u64 << 48) - 1;
    let mut state = (seed as u64 ^ MULTIPLIER) & MASK;
    let steps = consumed_draws.saturating_add(1).saturating_mul(2);
    for _ in 0..steps {
        state = state.wrapping_mul(MULTIPLIER).wrapping_add(INCREMENT) & MASK;
    }
    (state >> 16) as i32
}

/// Mirrors WeightedBakedModel -> WeightedRandom.getWeightedItem from Minecraft 1.19.2.
/// Java Math.abs(Integer.MIN_VALUE) remains negative; the first positive entry is then
/// selected by the ordered subtractive scan. Do not normalize that edge to an unsigned index.
pub(crate) fn minecraft_weighted_choice_index(
    random: i32,
    total_weight: i32,
    weights: impl IntoIterator<Item = i32>,
) -> Option<usize> {
    let mut remaining = random.wrapping_abs() % total_weight;
    for (index, weight) in weights.into_iter().enumerate() {
        remaining = remaining.wrapping_sub(weight);
        if remaining < 0 {
            return Some(index);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderClass {
    Opaque,
    Cutout,
    DoubleSidedCutout,
    Translucent,
    Emissive,
    Animated,
    Fluid,
    NonRendered,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum CollisionShape {
    None,
    FullCube,
    Boxes { boxes: Vec<UnitBox> },
}

impl CollisionShape {
    /// Maximum number of local AABBs contributed by one block state.
    pub const MAX_BOXES_PER_BLOCK: usize = MAX_BOXES_PER_LOCAL_SHAPE;

    pub fn validate(&self) -> Result<(), String> {
        if let Self::Boxes { boxes } = self {
            if boxes.is_empty() {
                return Err(
                    "collision boxes must contain at least one box; use `none` for pass-through"
                        .to_owned(),
                );
            }
            if boxes.len() > Self::MAX_BOXES_PER_BLOCK {
                return Err(format!(
                    "collision shape exceeds the {}-box per-block limit",
                    Self::MAX_BOXES_PER_BLOCK
                ));
            }
            for shape in boxes {
                shape.validate()?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SelectionShape {
    None,
    FullCube,
    Boxes { boxes: Vec<UnitBox> },
    SameAsCollision,
}

impl SelectionShape {
    /// Maximum number of independently ray-tested local AABBs per block state.
    pub const MAX_BOXES_PER_BLOCK: usize = MAX_BOXES_PER_LOCAL_SHAPE;

    pub fn validate(&self) -> Result<(), String> {
        if let Self::Boxes { boxes } = self {
            if boxes.is_empty() {
                return Err("selection boxes must contain at least one box; use `none` for non-selectable blocks".to_owned());
            }
            if boxes.len() > Self::MAX_BOXES_PER_BLOCK {
                return Err(format!(
                    "selection shape exceeds the {}-box per-block limit",
                    Self::MAX_BOXES_PER_BLOCK
                ));
            }
            for shape in boxes {
                shape.validate()?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalProperties {
    pub friction: f32,
    pub restitution: f32,
    pub density_kg_m3: Option<f32>,
}

impl Default for PhysicalProperties {
    fn default() -> Self {
        Self {
            friction: 0.6,
            restitution: 0.0,
            density_kg_m3: None,
        }
    }
}

impl PhysicalProperties {
    pub fn validate(&self) -> Result<(), String> {
        if !self.friction.is_finite() || self.friction < 0.0 {
            return Err("block friction must be finite and non-negative".to_owned());
        }
        if !self.restitution.is_finite() || !(0.0..=1.0).contains(&self.restitution) {
            return Err("block restitution must be finite and in [0, 1]".to_owned());
        }
        if let Some(density) = self.density_kg_m3
            && (!density.is_finite() || density <= 0.0)
        {
            return Err("block density must be positive and finite when present".to_owned());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FluidKind {
    Water,
    Lava,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FluidCollisionPolicy {
    None,
    SurfaceOnly,
    SolidVolume,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FluidProperties {
    pub kind: FluidKind,
    pub replaceable: bool,
    pub displaces_other_fluids: bool,
    pub collision: FluidCollisionPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockInteractions {
    pub breakable: bool,
    pub placeable: bool,
    /// Whether another block may be placed into this occupied cell.
    #[serde(default)]
    pub replaceable: bool,
}

impl Default for BlockInteractions {
    fn default() -> Self {
        Self {
            breakable: true,
            placeable: true,
            replaceable: false,
        }
    }
}

/// State-selected collision, selection, occlusion and support geometry.
/// A variant is selected by its most-specific matching property predicate; no match falls
/// back to the block's base capabilities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockStateShapeVariant {
    pub when: BTreeMap<String, String>,
    pub collision: CollisionShape,
    pub selection: SelectionShape,
    pub occlusion: FaceOcclusion,
    pub support_faces: BlockSupportFaces,
}


#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockCapabilities {
    pub model: BlockModel,
    /// Most-specific matching variant wins. Vector order breaks equal-specificity ties.
    pub model_variants: Vec<BlockModelVariant>,
    pub render_class: RenderClass,
    pub collision: CollisionShape,
    pub selection: SelectionShape,
    pub occlusion: FaceOcclusion,
    /// Selects per-state collision/render/support geometry such as slab half or double.
    #[serde(default)]
    pub state_shape_variants: Vec<BlockStateShapeVariant>,
    /// Source support surfaces. This is deliberately independent of collision and occlusion.
    #[serde(default)]
    pub support_faces: BlockSupportFaces,
    /// Optional position-derived horizontal translation shared by render and selection paths.
    #[serde(default)]
    pub position_offset: BlockPositionOffset,
    pub physical: PhysicalProperties,
    pub interactions: BlockInteractions,
    pub fluid: Option<FluidProperties>,
    /// Whether this solid state may retain an adjacent fluid state (for example waterlogged).
    #[serde(default)]
    pub waterloggable: bool,
    /// Source light emission and filtering, independent of emissive texture treatment.
    #[serde(default = "BlockLightProperties::opaque")]
    pub light: BlockLightProperties,
    /// Source support/soil semantics used by placement and neighbor updates.
    #[serde(default)]
    pub support: BlockSupportRule,
    /// Source survival mining/drop semantics; editor interaction remains immediate and separate.
    #[serde(default)]
    pub mining: BlockMiningProperties,
    /// Reusable source behavior handler. Blocked/unsupported handlers fail registry admission.
    #[serde(default)]
    pub behavior: BlockBehaviorHandler,
    /// Pending tick and mutable behavior-state persistence requirements.
    #[serde(default)]
    pub persistence: BlockPersistenceProperties,
}

impl BlockCapabilities {
    pub fn full_cube() -> Self {
        Self {
            model: BlockModel::default(),
            model_variants: Vec::new(),
            render_class: RenderClass::Opaque,
            collision: CollisionShape::FullCube,
            selection: SelectionShape::SameAsCollision,
            occlusion: FaceOcclusion::full_cube(),
            state_shape_variants: Vec::new(),
            support_faces: BlockSupportFaces::full_cube(),
            position_offset: BlockPositionOffset::None,
            physical: PhysicalProperties::default(),
            interactions: BlockInteractions::default(),
            fluid: None,
            waterloggable: false,
            light: BlockLightProperties::opaque(),
            support: BlockSupportRule::None,
            mining: BlockMiningProperties::default(),
            behavior: BlockBehaviorHandler::Static,
            persistence: BlockPersistenceProperties::default(),
        }
    }

    pub fn air() -> Self {
        Self {
            model: BlockModel {
                geometry: ModelGeometry::Invisible,
                face_textures: BTreeMap::new(),
                default_texture: None,
                face_uv: BTreeMap::new(),
                culling: FaceCullingRule::Never,
            },
            model_variants: Vec::new(),
            render_class: RenderClass::NonRendered,
            collision: CollisionShape::None,
            selection: SelectionShape::None,
            occlusion: FaceOcclusion::default(),
            state_shape_variants: Vec::new(),
            support_faces: BlockSupportFaces::default(),
            position_offset: BlockPositionOffset::None,
            physical: PhysicalProperties::default(),
            interactions: BlockInteractions {
                breakable: false,
                placeable: false,
                replaceable: true,
            },
            fluid: None,
            waterloggable: false,
            light: BlockLightProperties::air(),
            support: BlockSupportRule::None,
            mining: BlockMiningProperties::default(),
            behavior: BlockBehaviorHandler::Static,
            persistence: BlockPersistenceProperties::default(),
        }
    }

    fn state_shape_for_state<'a>(&'a self, state: &BlockStateKey) -> Option<&'a BlockStateShapeVariant> {
        self.state_shape_variants
            .iter()
            .filter(|variant| variant.when.iter().all(|(name, value)| state.property(name) == Some(value.as_str())))
            .max_by_key(|variant| variant.when.len())
    }

    pub fn collision_for_state<'a>(&'a self, state: &BlockStateKey) -> &'a CollisionShape {
        self.state_shape_for_state(state).map_or(&self.collision, |variant| &variant.collision)
    }

    pub fn selection_for_state<'a>(&'a self, state: &BlockStateKey) -> &'a SelectionShape {
        self.state_shape_for_state(state).map_or(&self.selection, |variant| &variant.selection)
    }

    pub fn occlusion_for_state<'a>(&'a self, state: &BlockStateKey) -> &'a FaceOcclusion {
        self.state_shape_for_state(state).map_or(&self.occlusion, |variant| &variant.occlusion)
    }

    pub fn support_faces_for_state<'a>(&'a self, state: &BlockStateKey) -> &'a BlockSupportFaces {
        self.state_shape_for_state(state).map_or(&self.support_faces, |variant| &variant.support_faces)
    }

    pub fn validate_state_shape_variants(
        &self,
        properties: &BTreeMap<String, StatePropertyDefinition>,
        block_id: &NamespacedId,
    ) -> Result<(), String> {
        let mut predicates = BTreeSet::new();
        for (index, variant) in self.state_shape_variants.iter().enumerate() {
            if variant.when.is_empty() {
                return Err(format!("{block_id} state-shape variant {index} must have a non-empty selector"));
            }
            if !predicates.insert(serde_json::to_string(&variant.when).map_err(|error| error.to_string())?) {
                return Err(format!("{block_id} repeats a state-shape selector"));
            }
            for previous in self.state_shape_variants.iter().take(index) {
                if previous.when.len() != variant.when.len() {
                    continue;
                }
                let overlaps = previous.when.iter().all(|(name, value)| {
                    variant.when.get(name).is_none_or(|other| other == value)
                });
                if overlaps {
                    return Err(format!(
                        "{block_id} state-shape variants {index} and an earlier variant have equally specific overlapping selectors"
                    ));
                }
            }
            for (name, value) in &variant.when {
                let property = properties.get(name).ok_or_else(|| {
                    format!("{block_id} state-shape variant {index} references undeclared property '{name}'")
                })?;
                if !property.allowed_values.contains(value) {
                    return Err(format!(
                        "{block_id} state-shape variant {index} uses unsupported {name}='{value}'"
                    ));
                }
            }
            variant.collision.validate()?;
            variant.selection.validate()?;
        }
        Ok(())
    }

    pub fn model_for_state<'a>(&'a self, state: &BlockStateKey) -> &'a BlockModel {
        self.model_variants
            .iter()
            .filter(|variant| {
                variant
                    .when
                    .iter()
                    .all(|(name, value)| state.property(name) == Some(value.as_str()))
            })
            .max_by_key(|variant| variant.when.len())
            .map_or(&self.model, |variant| &variant.model)
    }

    /// Selects the weighted alternative using Minecraft 1.19.2's position-seeded model random.
    /// Alternatives sharing the winning state predicate form one ordered weighted list.
    pub fn resolve_model_for_state(
        &self,
        state: &BlockStateKey,
        position: BlockPosition,
    ) -> Result<BlockModelSelection<'_>, String> {
        let Some((_, winning_variant)) = self
            .model_variants
            .iter()
            .enumerate()
            .filter(|(_, variant)| {
                variant
                    .when
                    .iter()
                    .all(|(name, value)| state.property(name) == Some(value.as_str()))
            })
            .max_by_key(|(_, variant)| variant.when.len())
        else {
            return Ok(BlockModelSelection {
                model: &self.model,
                transform: BlockModelTransform::default(),
                variant_index: None,
            });
        };

        let predicate = &winning_variant.when;
        let alternatives: Vec<_> = self
            .model_variants
            .iter()
            .enumerate()
            .filter(|(_, variant)| &variant.when == predicate)
            .collect();
        let total_weight = alternatives.iter().try_fold(0_i32, |total, (_, variant)| {
            let weight = i32::try_from(variant.weight).map_err(|_| {
                "block model weight exceeds the Minecraft signed-int range".to_owned()
            })?;
            total
                .checked_add(weight)
                .filter(|sum| *sum > 0)
                .ok_or_else(|| {
                    "block model total weight overflows Minecraft's signed-int range".to_owned()
                })
        })?;

        if position.x < i64::from(i32::MIN)
            || position.x > i64::from(i32::MAX)
            || position.z < i64::from(i32::MIN)
            || position.z > i64::from(i32::MAX)
        {
            return Err(format!(
                "block position {:?} exceeds Minecraft 1.19.2's signed 32-bit X/Z range",
                position
            ));
        }

        let random = minecraft_weighted_choice_random(minecraft_block_rendering_seed(position));
        let selected = minecraft_weighted_choice_index(
            random,
            total_weight,
            alternatives
                .iter()
                .map(|(_, variant)| variant.weight as i32),
        )
        .ok_or_else(|| {
            "Minecraft 1.19.2 weighted block model resolver did not select a positive-weight entry"
                .to_owned()
        })?;
        let (variant_index, variant) = alternatives[selected];
        Ok(BlockModelSelection {
            model: &variant.model,
            transform: variant.transform,
            variant_index: Some(variant_index),
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        self.model.validate()?;
        let mut total_weights = BTreeMap::<BTreeMap<String, String>, i32>::new();
        for variant in &self.model_variants {
            if variant.weight == 0 {
                return Err("block model alternatives must have a positive weight".to_owned());
            }
            variant.transform.validate()?;
            variant.model.validate()?;
            let weight = i32::try_from(variant.weight).map_err(|_| {
                "block model weight exceeds Minecraft's signed-int range".to_owned()
            })?;
            let total = total_weights.entry(variant.when.clone()).or_default();
            *total = total.checked_add(weight).ok_or_else(|| {
                "block model alternative weights exceed Minecraft's signed-int range".to_owned()
            })?;
        }
        self.collision.validate()?;
        self.selection.validate()?;
        self.physical.validate()?;
        self.light.validate()?;
        self.mining.validate()?;
        self.support.validate(&BTreeMap::new())?;
        self.position_offset.validate_for(self)?;
        self.persistence.validate()?;
        if self.render_class == RenderClass::NonRendered && self.model.geometry.is_rendered() {
            return Err("non_rendered blocks must use invisible model geometry".to_owned());
        }
        if self.fluid.is_some() && self.render_class != RenderClass::Fluid {
            return Err("fluid block states must use the fluid render classification".to_owned());
        }
        if self.fluid.is_none() && self.render_class == RenderClass::Fluid {
            return Err("fluid render classification requires explicit fluid semantics".to_owned());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatePropertyDefinition {
    pub allowed_values: BTreeSet<String>,
    /// Missing source properties are filled only when this explicit default exists.
    pub default_value: Option<String>,
}

impl StatePropertyDefinition {
    pub fn enumeration(
        allowed_values: impl IntoIterator<Item = String>,
        default_value: Option<String>,
    ) -> Result<Self, String> {
        let allowed_values: BTreeSet<_> = allowed_values
            .into_iter()
            .map(|value| value.to_ascii_lowercase())
            .collect();
        if allowed_values.is_empty() {
            return Err("state property must allow at least one value".to_owned());
        }
        if let Some(default) = &default_value
            && !allowed_values.contains(&default.to_ascii_lowercase())
        {
            return Err(format!(
                "state property default '{default}' is not an allowed value"
            ));
        }
        Ok(Self {
            allowed_values,
            default_value: default_value.map(|value| value.to_ascii_lowercase()),
        })
    }

    fn validate(&self, name: &str) -> Result<(), String> {
        if self.allowed_values.is_empty() {
            return Err(format!("state property '{name}' has no allowed values"));
        }
        for value in &self.allowed_values {
            if value.is_empty()
                || value.trim() != value
                || value.bytes().any(|byte| {
                    !(byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'.' | b'-' | b'/'))
                })
            {
                return Err(format!(
                    "state property '{name}' contains invalid value '{value}'"
                ));
            }
        }
        if let Some(default) = &self.default_value
            && !self.allowed_values.contains(default)
        {
            return Err(format!(
                "state property '{name}' has a default outside its allowed values"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockStateDefinition {
    pub block_id: NamespacedId,
    pub properties: BTreeMap<String, StatePropertyDefinition>,
    pub capabilities: BlockCapabilities,
}

impl BlockStateDefinition {
    pub fn full_cube(block_id: &str) -> Result<Self, String> {
        Ok(Self {
            block_id: NamespacedId::parse(block_id)?,
            properties: BTreeMap::new(),
            capabilities: BlockCapabilities::full_cube(),
        })
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.block_id.canonicalized()? != self.block_id {
            return Err(format!(
                "block identifier '{}' is not canonical",
                self.block_id
            ));
        }
        for (name, property) in &self.properties {
            if name.is_empty()
                || name.bytes().any(|byte| {
                    !(byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
                })
            {
                return Err(format!(
                    "invalid property name '{name}' in {}",
                    self.block_id
                ));
            }
            property.validate(name)?;
        }
        for variant in &self.capabilities.model_variants {
            for (name, value) in &variant.when {
                let property = self.properties.get(name).ok_or_else(|| {
                    format!(
                        "model variant for {} refers to undeclared property '{name}'",
                        self.block_id
                    )
                })?;
                if !property.allowed_values.contains(value) {
                    return Err(format!(
                        "model variant for {} uses unsupported {name}='{value}'",
                        self.block_id
                    ));
                }
            }
        }
        self.capabilities.validate()?;
        self.capabilities.validate_state_shape_variants(&self.properties, &self.block_id)?;
        self.capabilities.support.validate(&self.properties)?;
        if self.capabilities.waterloggable && !self.properties.contains_key("waterlogged") {
            return Err(format!(
                "{} is waterloggable but has no canonical 'waterlogged' state property",
                self.block_id
            ));
        }
        self.capabilities.behavior.validate(
            &self.block_id,
            &self.properties,
            &self.capabilities.support,
        )
    }
}

/// Semantic block-state registry. Stable IDs and properties are authoritative; compact palette
/// indices exist only inside individual sections.
#[derive(Clone, Debug)]
pub struct BlockStateRegistry {
    definitions: BTreeMap<NamespacedId, BlockStateDefinition>,
    /// Pinned source block-tag membership. This participates in the registry fingerprint,
    /// because support behavior and other derived products may depend on tag membership.
    block_tags: BTreeMap<NamespacedId, BTreeSet<NamespacedId>>,
}

impl Default for BlockStateRegistry {
    fn default() -> Self {
        let air = BlockStateDefinition {
            block_id: BlockStateKey::air().block_id,
            properties: BTreeMap::new(),
            capabilities: BlockCapabilities::air(),
        };
        Self {
            definitions: BTreeMap::from([(air.block_id.clone(), air)]),
            block_tags: BTreeMap::new(),
        }
    }
}

impl BlockStateRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, definition: BlockStateDefinition) -> Result<(), String> {
        definition.validate()?;
        if !definition.capabilities.behavior.is_registerable() {
            return Err(format!(
                "block behavior for '{}' is not admitted for runtime registration",
                definition.block_id
            ));
        }
        self.insert_unique_definition(definition)
    }

    /// Registers a safe generic placement definition without admitting source lifecycle behavior.
    ///
    /// This is deliberately separate from register(): unresolved, incompatible, and unsupported
    /// source behaviors remain blocked in BlockBehaviorRegistry. The fallback contributes only
    /// canonical state identity, visible cube geometry, collision/selection, and placement.
    pub fn register_placeable_unclassified(
        &mut self,
        definition: BlockStateDefinition,
    ) -> Result<(), String> {
        definition.validate()?;
        if !matches!(
            &definition.capabilities.behavior,
            BlockBehaviorHandler::Unclassified
        ) {
            return Err(format!(
                "placement fallback for '{}' must use the unclassified behavior handler",
                definition.block_id
            ));
        }
        if !definition.capabilities.interactions.placeable {
            return Err(format!(
                "placement fallback for '{}' must be placeable",
                definition.block_id
            ));
        }
        self.insert_unique_definition(definition)
    }

    /// Registers a source-pinned PillarBlock placement state without admitting any lifecycle behavior.
    ///
    /// This narrow path is available only to the audited Minecraft 1.19.2 PillarBlock identity set.
    /// The separate BlockBehaviorRegistry remains authoritative for ticks and lifecycle callbacks.
    pub(crate) fn register_placeable_pillar_axis_fallback(
        &mut self,
        definition: BlockStateDefinition,
    ) -> Result<(), String> {
        definition.validate()?;
        if !super::behavior::is_pinned_pillar_identity(&definition.block_id) {
            return Err(format!(
                "{} is not in the pinned PillarBlock placement cohort",
                definition.block_id
            ));
        }
        if !definition.capabilities.interactions.placeable {
            return Err(format!(
                "{} PillarBlock fallback must remain placeable",
                definition.block_id
            ));
        }
        if definition.properties.len() != 1 {
            return Err(format!(
                "{} PillarBlock fallback must contain only the canonical axis property",
                definition.block_id
            ));
        }
        let expected_axes = BTreeSet::from([
            "x".to_owned(),
            "y".to_owned(),
            "z".to_owned(),
        ]);
        let axis = definition.properties.get("axis").ok_or_else(|| {
            format!("{} PillarBlock fallback is missing axis", definition.block_id)
        })?;
        if axis.allowed_values != expected_axes || axis.default_value.as_deref() != Some("y") {
            return Err(format!(
                "{} PillarBlock fallback requires axis x/y/z with default y",
                definition.block_id
            ));
        }
        match &definition.capabilities.behavior {
            BlockBehaviorHandler::AxisOrientedPlacement {
                axis_property,
                allowed_axes,
            } if axis_property == "axis" && allowed_axes == &expected_axes => {}
            _ => {
                return Err(format!(
                    "{} PillarBlock fallback must contain exactly the placement-only axis reducer",
                    definition.block_id
                ));
            }
        }
        self.insert_unique_definition(definition)
    }

    /// Registers the exact GlazedTerracottaBlock placement-only facing fallback.
    ///
    /// This API does not admit a behavior handler: the definition must remain
    /// Unclassified and is passed through the existing strict generic registrar.
    /// The schema and generic FullCube/material/physics contract are pinned so
    /// only the verified facing state is added.
    pub(crate) fn register_placeable_glazed_terracotta_facing_fallback(
        &mut self,
        definition: BlockStateDefinition,
    ) -> Result<(), String> {
        definition.validate()?;
        if !super::behavior::is_pinned_glazed_terracotta_identity(&definition.block_id) {
            return Err(format!(
                "{} is not in the pinned GlazedTerracottaBlock placement cohort",
                definition.block_id
            ));
        }
        if !matches!(
            &definition.capabilities.behavior,
            BlockBehaviorHandler::Unclassified
        ) {
            return Err(format!(
                "{} glazed terracotta fallback must remain Unclassified",
                definition.block_id
            ));
        }
        if !definition.capabilities.interactions.placeable {
            return Err(format!(
                "{} glazed terracotta fallback must remain placeable",
                definition.block_id
            ));
        }
        if definition.properties.len() != 1 {
            return Err(format!(
                "{} glazed terracotta fallback must contain only facing",
                definition.block_id
            ));
        }
        let expected_facings = BTreeSet::from([
            "east".to_owned(),
            "north".to_owned(),
            "south".to_owned(),
            "west".to_owned(),
        ]);
        let facing = definition.properties.get("facing").ok_or_else(|| {
            format!(
                "{} glazed terracotta fallback is missing facing",
                definition.block_id
            )
        })?;
        if facing.allowed_values != expected_facings
            || facing.default_value.as_deref() != Some("north")
        {
            return Err(format!(
                "{} glazed terracotta fallback requires facing north/east/south/west with default north",
                definition.block_id
            ));
        }

        let mut expected_capabilities = BlockCapabilities::full_cube();
        expected_capabilities.behavior = BlockBehaviorHandler::Unclassified;
        expected_capabilities.model.default_texture = Some(FaceTextureMaps {
            albedo: Some("builtin://unresolved-voxel-block".to_owned()),
            ..FaceTextureMaps::default()
        });
        if definition.capabilities != expected_capabilities {
            return Err(format!(
                "{} glazed terracotta placement fallback must retain every generic FullCube capability and the unresolved material sentinel",
                definition.block_id
            ));
        }

        self.register_placeable_unclassified(definition)
    }

    fn insert_unique_definition(
        &mut self,
        definition: BlockStateDefinition,
    ) -> Result<(), String> {
        let id = definition.block_id.clone();
        if self.definitions.contains_key(&id) {
            return Err(format!(
                "block state definition '{id}' is already registered"
            ));
        }
        self.definitions.insert(id, definition);
        Ok(())
    }

    pub fn definition(&self, block_id: &NamespacedId) -> Option<&BlockStateDefinition> {
        self.definitions.get(block_id)
    }

    pub fn definitions(&self) -> impl Iterator<Item = &BlockStateDefinition> {
        self.definitions.values()
    }

    /// Registers one canonical source block tag without requiring every member to be an
    /// admitted runtime block. Unresolved catalogue identities still belong in source tags;
    /// only a sampled world state must already be registered/canonical.
    pub fn register_block_tag(
        &mut self,
        tag_id: NamespacedId,
        members: impl IntoIterator<Item = NamespacedId>,
    ) -> Result<(), String> {
        if tag_id.canonicalized()? != tag_id {
            return Err(format!("block tag ID '{tag_id}' is not canonical"));
        }
        if self.block_tags.contains_key(&tag_id) {
            return Err(format!("block tag '{tag_id}' is already registered"));
        }

        let mut member_set = BTreeSet::new();
        for member in members {
            if member.canonicalized()? != member {
                return Err(format!(
                    "block tag '{tag_id}' contains non-canonical member '{member}'"
                ));
            }
            if !member_set.insert(member.clone()) {
                return Err(format!(
                    "block tag '{tag_id}' contains duplicated member '{member}'"
                ));
            }
        }
        self.block_tags.insert(tag_id, member_set);
        Ok(())
    }

    /// Returns an error for an unknown tag. Unknown and known-empty tags are distinct states.
    pub fn block_tag_contains(
        &self,
        tag_id: &NamespacedId,
        block_id: &NamespacedId,
    ) -> Result<bool, String> {
        let members = self
            .block_tags
            .get(tag_id)
            .ok_or_else(|| format!("block tag '{tag_id}' is not registered"))?;
        Ok(members.contains(block_id))
    }

    pub fn block_tags(&self) -> impl Iterator<Item = (&NamespacedId, &BTreeSet<NamespacedId>)> {
        self.block_tags.iter()
    }

    pub fn canonicalize(&self, state: &BlockStateKey) -> Result<BlockStateKey, String> {
        let canonical = state.canonicalized()?;
        let definition = self
            .definitions
            .get(&canonical.block_id)
            .ok_or_else(|| format!("unregistered block state '{}'", canonical.block_id))?;
        for (name, value) in &canonical.properties {
            let property = definition.properties.get(name).ok_or_else(|| {
                format!(
                    "block '{}' does not support state property '{name}'",
                    state.block_id
                )
            })?;
            if !property.allowed_values.contains(value) {
                return Err(format!(
                    "block '{}' does not support {name}='{value}' (allowed: {})",
                    state.block_id,
                    property
                        .allowed_values
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }

        let mut properties = canonical.properties;
        for (name, definition) in &definition.properties {
            if !properties.contains_key(name) {
                let default = definition.default_value.as_ref().ok_or_else(|| {
                    format!(
                        "block '{}' requires state property '{name}' and has no default",
                        state.block_id
                    )
                })?;
                properties.insert(name.clone(), default.clone());
            }
        }

        Ok(BlockStateKey {
            block_id: state.block_id.clone(),
            properties,
        })
    }

    pub fn should_render_face(
        &self,
        current: &BlockStateKey,
        neighbor: &BlockStateKey,
        face: BlockFace,
    ) -> Result<bool, String> {
        let current = self.canonicalize(current)?;
        let neighbor = self.canonicalize(neighbor)?;
        if current.is_air() {
            return Ok(false);
        }
        if neighbor.is_air() {
            return Ok(true);
        }

        let current_definition = self
            .definitions
            .get(&current.block_id)
            .expect("canonicalize ensures current definition exists");
        let neighbor_definition = self
            .definitions
            .get(&neighbor.block_id)
            .expect("canonicalize ensures neighbor definition exists");
        let model = current_definition.capabilities.model_for_state(&current);
        if !model.geometry.is_rendered() {
            return Ok(false);
        }

        let hides_face = neighbor_definition
            .capabilities
            .occlusion_for_state(&neighbor)
            .occludes(face.opposite())
            && neighbor_definition.capabilities.render_class == RenderClass::Opaque;
        Ok(match model.culling {
            FaceCullingRule::Never => true,
            FaceCullingRule::OpaqueFullFace => !hides_face,
            FaceCullingRule::SameStateOrOpaqueFullFace => current != neighbor && !hides_face,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{
        BlockBehaviorHandler, BlockCapabilities, BlockFace, BlockLightProperties,
        BlockMiningProperties, BlockModel, BlockModelVariant, BlockPersistenceProperties,
        BlockPositionOffset, BlockStateDefinition, BlockStateRegistry, BlockStateShapeVariant,
        BlockSupportFaces, BlockSupportRule, CollisionShape, FaceCullingRule, FaceOcclusion,
        FaceTextureMaps,
        FaceUvTransform, FluidCollisionPolicy, FluidKind, FluidProperties, ModelGeometry,
        PhysicalProperties, RenderClass, SelectionShape, StatePropertyDefinition, UnitBox,
    };
    use crate::voxel::{
        BlockPosition, BlockRay, BlockRaycastResult, BlockStateKey, CollisionShapeTable,
        DimensionBounds, NamespacedId, VoxelChunk, VoxelChunkRegion, VoxelWorldOwner,
        raycast_blocks,
    };

    fn axis_log_definition() -> BlockStateDefinition {
        let axis = StatePropertyDefinition::enumeration(
            ["x".to_owned(), "y".to_owned(), "z".to_owned()],
            Some("y".to_owned()),
        )
        .unwrap();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.model_variants.push(BlockModelVariant {
            when: BTreeMap::from([("axis".to_owned(), "y".to_owned())]),
            weight: 1,
            transform: Default::default(),
            model: BlockModel::default(),
        });
        BlockStateDefinition {
            block_id: NamespacedId::parse("minecraft:oak_log").unwrap(),
            properties: BTreeMap::from([("axis".to_owned(), axis)]),
            capabilities,
        }
    }

    fn selection_test_owner(
        registry: BlockStateRegistry,
        placements: &[(BlockPosition, &str)],
    ) -> VoxelWorldOwner {
        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();

        for (position, block_id) in placements {
            let address = crate::voxel::block_chunk_address(position.x, position.z);
            let chunk = chunks
                .iter_mut()
                .find(|candidate| candidate.chunk_coord == [address.chunk_x, address.chunk_z])
                .expect("selection test placement belongs to the source region");
            chunk
                .set_block_state_registered(
                    *position,
                    BlockStateKey::simple(*block_id).unwrap(),
                    &registry,
                )
                .unwrap();
        }

        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        VoxelWorldOwner::new(
            "block-shape-semantics-test",
            1,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition {
                x: 0,
                y: bounds.min_y,
                z: 0,
            },
        )
        .unwrap()
    }

    #[test]
    fn registry_applies_only_declared_defaults_and_rejects_unknown_values() {
        let mut registry = BlockStateRegistry::new();
        registry.register(axis_log_definition()).unwrap();
        let raw = BlockStateKey::simple("minecraft:oak_log").unwrap();
        let canonical = registry.canonicalize(&raw).unwrap();
        assert_eq!(canonical.property("axis"), Some("y"));

        let invalid = BlockStateKey::new(
            raw.block_id.clone(),
            [("axis".to_owned(), "diagonal".to_owned())],
        )
        .unwrap();
        assert!(registry.canonicalize(&invalid).is_err());

        let unknown =
            BlockStateKey::new(raw.block_id, [("facing".to_owned(), "north".to_owned())]).unwrap();
        assert!(registry.canonicalize(&unknown).is_err());
    }

    #[test]
    fn block_tag_registry_is_canonical_data_driven_and_distinguishes_unknown_tags() {
        let mut registry = BlockStateRegistry::new();
        let dirt_tag = NamespacedId::parse("minecraft:dirt").unwrap();
        registry
            .register_block_tag(
                dirt_tag.clone(),
                [
                    "minecraft:dirt",
                    "minecraft:grass_block",
                    "minecraft:podzol",
                ]
                .into_iter()
                .map(|id| NamespacedId::parse(id).unwrap()),
            )
            .unwrap();

        assert!(
            registry
                .block_tag_contains(
                    &dirt_tag,
                    &NamespacedId::parse("minecraft:grass_block").unwrap()
                )
                .unwrap()
        );
        assert!(
            !registry
                .block_tag_contains(
                    &dirt_tag,
                    &NamespacedId::parse("minecraft:granite").unwrap()
                )
                .unwrap()
        );
        assert!(
            registry
                .block_tag_contains(
                    &NamespacedId::parse("minecraft:unknown_tag").unwrap(),
                    &NamespacedId::parse("minecraft:dirt").unwrap()
                )
                .is_err(),
            "unknown tags must not be treated as known empty tags"
        );
        assert!(
            registry
                .register_block_tag(
                    NamespacedId::parse("minecraft:duplicate").unwrap(),
                    [
                        NamespacedId::parse("minecraft:dirt").unwrap(),
                        NamespacedId::parse("minecraft:dirt").unwrap(),
                    ],
                )
                .is_err(),
            "duplicate tag members must be rejected"
        );
    }

    #[test]
    fn required_properties_without_defaults_are_not_silently_dropped() {
        let mut registry = BlockStateRegistry::new();
        let property =
            StatePropertyDefinition::enumeration(["lower".to_owned(), "upper".to_owned()], None)
                .unwrap();
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:door").unwrap(),
                properties: BTreeMap::from([("half".to_owned(), property)]),
                capabilities: BlockCapabilities::full_cube(),
            })
            .unwrap();
        assert!(
            registry
                .canonicalize(&BlockStateKey::simple("minecraft:door").unwrap())
                .is_err()
        );
    }

    #[test]
    fn culling_uses_registered_opacity_and_shape_metadata() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();

        let mut transparent = BlockCapabilities::full_cube();
        transparent.render_class = RenderClass::Translucent;
        transparent.occlusion.full_faces.clear();
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("minecraft:glass").unwrap(),
                properties: BTreeMap::new(),
                capabilities: transparent,
            })
            .unwrap();

        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        let glass = BlockStateKey::simple("minecraft:glass").unwrap();
        let air = BlockStateKey::air();
        assert!(
            !registry
                .should_render_face(&stone, &stone, BlockFace::East)
                .unwrap()
        );
        assert!(
            registry
                .should_render_face(&stone, &air, BlockFace::East)
                .unwrap()
        );
        assert!(
            registry
                .should_render_face(&stone, &glass, BlockFace::East)
                .unwrap()
        );
    }

    #[test]
    fn collision_and_selection_compounds_are_independent_of_visual_geometry() {
        let capabilities = BlockCapabilities {
            model: BlockModel {
                geometry: ModelGeometry::CrossedPlanes,
                face_textures: BTreeMap::new(),
                default_texture: None,
                face_uv: BTreeMap::new(),
                culling: FaceCullingRule::Never,
            },
            model_variants: Vec::new(),
            render_class: RenderClass::DoubleSidedCutout,
            collision: CollisionShape::Boxes {
                boxes: vec![
                    UnitBox::new([0.25, 0.0, 0.25], [0.75, 0.5, 0.75]).unwrap(),
                    UnitBox::new([0.0, 0.75, 0.0], [0.25, 1.0, 0.25]).unwrap(),
                ],
            },
            selection: SelectionShape::Boxes {
                boxes: vec![UnitBox::new([0.1, 0.1, 0.1], [0.9, 0.9, 0.9]).unwrap()],
            },
            occlusion: FaceOcclusion::default(),
            state_shape_variants: Vec::new(),
            support_faces: BlockSupportFaces::default(),
            position_offset: BlockPositionOffset::None,
            physical: PhysicalProperties::default(),
            interactions: Default::default(),
            fluid: None,
            waterloggable: false,
            light: BlockLightProperties::opaque(),
            support: BlockSupportRule::None,
            mining: BlockMiningProperties::default(),
            behavior: BlockBehaviorHandler::Static,
            persistence: BlockPersistenceProperties::default(),
        };

        capabilities.validate().unwrap();
        assert_eq!(
            match &capabilities.collision {
                CollisionShape::Boxes { boxes } => boxes.len(),
                _ => 0,
            },
            2
        );
        assert_eq!(
            match &capabilities.selection {
                SelectionShape::Boxes { boxes } => boxes.len(),
                _ => 0,
            },
            1
        );
    }

    #[test]
    fn dda_selects_the_nearest_box_from_a_multi_box_selection_shape() {
        let mut registry = BlockStateRegistry::new();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.collision = CollisionShape::None;
        capabilities.selection = SelectionShape::Boxes {
            boxes: vec![
                // The first box is farther along the ray; list order must not win over distance.
                UnitBox::new([0.75, 0.25, 0.4], [1.0, 0.75, 0.6]).unwrap(),
                UnitBox::new([0.25, 0.25, 0.4], [0.5, 0.75, 0.6]).unwrap(),
            ],
        };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:multi_selection").unwrap(),
                properties: BTreeMap::new(),
                capabilities,
            })
            .unwrap();

        let bounds = DimensionBounds::new(-64, 320).unwrap();
        let mut chunks = (0..8)
            .flat_map(|z| (0..8).map(move |x| VoxelChunk::new([x, z], bounds).unwrap()))
            .collect::<Vec<_>>();
        chunks[0]
            .set_block_state_registered(
                BlockPosition { x: 2, y: 0, z: 0 },
                BlockStateKey::simple("test:multi_selection").unwrap(),
                &registry,
            )
            .unwrap();
        let region = VoxelChunkRegion::new([0, 0], [0, 0], chunks).unwrap();
        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let owner = VoxelWorldOwner::new(
            "test-world",
            0,
            region,
            registry,
            shape_table,
            BTreeSet::new(),
            BlockPosition { x: 0, y: 0, z: 0 },
        )
        .unwrap();
        let epoch = owner.read_epoch().unwrap();
        let ray = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();

        let BlockRaycastResult::Hit(hit) = raycast_blocks(&epoch, ray, 32).unwrap() else {
            panic!("expected one of the two registered selection boxes to be hit");
        };
        assert_eq!(hit.position, BlockPosition { x: 2, y: 0, z: 0 });
        assert!((hit.distance - 2.25).abs() < 1.0e-9);
        assert_eq!(hit.face, Some(BlockFace::West));
    }

    #[test]
    fn dda_preserves_collision_none_full_cube_boxes_and_same_as_collision_policies() {
        let mut registry = BlockStateRegistry::new();

        // SameAsCollision over None is non-selectable; selection never fabricates a cube.
        let mut pass_through = BlockCapabilities::full_cube();
        pass_through.collision = CollisionShape::None;
        pass_through.selection = SelectionShape::SameAsCollision;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:pass_through").unwrap(),
                properties: BTreeMap::new(),
                capabilities: pass_through,
            })
            .unwrap();

        // A physically solid block can independently opt out of block targeting.
        let mut non_selectable = BlockCapabilities::full_cube();
        non_selectable.selection = SelectionShape::None;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:solid_not_selectable").unwrap(),
                properties: BTreeMap::new(),
                capabilities: non_selectable,
            })
            .unwrap();

        // SameAsCollision must preserve the exact partial collision extents.
        let mut partial_same_as_collision = BlockCapabilities::full_cube();
        partial_same_as_collision.collision = CollisionShape::Boxes {
            boxes: vec![UnitBox::new([0.25, 0.0, 0.25], [0.5, 1.0, 0.75]).unwrap()],
        };
        partial_same_as_collision.selection = SelectionShape::SameAsCollision;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:partial_same_as_collision").unwrap(),
                properties: BTreeMap::new(),
                capabilities: partial_same_as_collision,
            })
            .unwrap();
        registry
            .register(BlockStateDefinition::full_cube("test:full_default").unwrap())
            .unwrap();

        let owner = selection_test_owner(
            registry,
            &[
                (BlockPosition { x: 1, y: 0, z: 0 }, "test:pass_through"),
                (
                    BlockPosition { x: 2, y: 0, z: 0 },
                    "test:solid_not_selectable",
                ),
                (
                    BlockPosition { x: 3, y: 0, z: 0 },
                    "test:partial_same_as_collision",
                ),
                (BlockPosition { x: 4, y: 0, z: 0 }, "test:full_default"),
            ],
        );
        let epoch = owner.read_epoch().unwrap();

        let forward = BlockRay::new([0.0, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(partial_hit) = raycast_blocks(&epoch, forward, 32).unwrap()
        else {
            panic!("expected the partial SameAsCollision shape behind two non-targeted cells");
        };
        assert_eq!(partial_hit.position, BlockPosition { x: 3, y: 0, z: 0 });
        assert!((partial_hit.distance - 3.25).abs() < 1.0e-9);
        assert_eq!(partial_hit.face, Some(BlockFace::West));

        // The canonical full-cube capability still resolves through SameAsCollision.
        let reverse = BlockRay::new([6.0, 0.5, 0.5], [-1.0, 0.0, 0.0], 8.0).unwrap();
        let BlockRaycastResult::Hit(full_cube_hit) = raycast_blocks(&epoch, reverse, 32).unwrap()
        else {
            panic!("expected the default FullCube/SameAsCollision block");
        };
        assert_eq!(full_cube_hit.position, BlockPosition { x: 4, y: 0, z: 0 });
        assert!((full_cube_hit.distance - 1.0).abs() < 1.0e-9);
        assert_eq!(full_cube_hit.face, Some(BlockFace::East));
    }

    #[test]
    fn state_shape_variants_resolve_explicitly_supplied_state_geometry() {
        let half = StatePropertyDefinition::enumeration(
            ["lower".to_owned(), "upper".to_owned(), "whole".to_owned()],
            Some("lower".to_owned()),
        ).unwrap();
        let shape = |when: &str, min_y: f32, max_y: f32, face: BlockFace| {
            BlockStateShapeVariant {
                when: BTreeMap::from([("half".to_owned(), when.to_owned())]),
                collision: CollisionShape::Boxes {
                    boxes: vec![UnitBox {
                        min: [0.0, min_y, 0.0],
                        max: [1.0, max_y, 1.0],
                    }],
                },
                selection: SelectionShape::SameAsCollision,
                occlusion: FaceOcclusion {
                    full_faces: BTreeSet::from([face]),
                },
                support_faces: BlockSupportFaces {
                    full_faces: BTreeSet::from([face]),
                },
            }
        };
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.state_shape_variants = vec![
            shape("lower", 0.0, 0.25, BlockFace::Down),
            shape("upper", 0.75, 1.0, BlockFace::Up),
            BlockStateShapeVariant {
                when: BTreeMap::from([("half".to_owned(), "whole".to_owned())]),
                collision: CollisionShape::FullCube,
                selection: SelectionShape::SameAsCollision,
                occlusion: FaceOcclusion::full_cube(),
                support_faces: BlockSupportFaces::full_cube(),
            },
        ];
        let mut registry = BlockStateRegistry::new();
        registry.register(BlockStateDefinition {
            block_id: NamespacedId::parse("test:explicit_shape").unwrap(),
            properties: BTreeMap::from([("half".to_owned(), half)]),
            capabilities,
        }).unwrap();

        let make_state = |value: &str| {
            registry.canonicalize(&BlockStateKey::new(
                NamespacedId::parse("test:explicit_shape").unwrap(),
                [("half".to_owned(), value.to_owned())],
            ).unwrap()).unwrap()
        };
        let lower = make_state("lower");
        let upper = make_state("upper");
        let whole = make_state("whole");
        let definition = registry.definition(&lower.block_id).unwrap();

        let shape_table = CollisionShapeTable::from_registry(&registry).unwrap();
        let lower_shape_id = shape_table.shape_id_for_state(&lower, &registry).unwrap().unwrap();
        let upper_shape_id = shape_table.shape_id_for_state(&upper, &registry).unwrap().unwrap();
        let whole_shape_id = shape_table.shape_id_for_state(&whole, &registry).unwrap().unwrap();
        assert_ne!(lower_shape_id, upper_shape_id);
        assert_ne!(lower_shape_id, whole_shape_id);
        assert_eq!(whole_shape_id, shape_table.shape_id_for_block(&lower.block_id).unwrap());

        let CollisionShape::Boxes { boxes } = definition.capabilities.collision_for_state(&lower) else {
            panic!("explicit lower variant must resolve its supplied AABB");
        };
        assert_eq!(boxes[0].min, [0.0, 0.0, 0.0]);
        assert_eq!(boxes[0].max, [1.0, 0.25, 1.0]);
        assert_eq!(definition.capabilities.selection_for_state(&lower), &SelectionShape::SameAsCollision);
        assert!(definition.capabilities.occlusion_for_state(&lower).occludes(BlockFace::Down));
        assert!(definition.capabilities.support_faces_for_state(&lower).supports_full_face(BlockFace::Down));
        assert!(!definition.capabilities.support_faces_for_state(&lower).supports_full_face(BlockFace::Up));

        let CollisionShape::Boxes { boxes } = definition.capabilities.collision_for_state(&upper) else {
            panic!("explicit upper variant must resolve its supplied AABB");
        };
        assert_eq!(boxes[0].min, [0.0, 0.75, 0.0]);
        assert_eq!(boxes[0].max, [1.0, 1.0, 1.0]);
        assert!(definition.capabilities.occlusion_for_state(&upper).occludes(BlockFace::Up));
        assert!(definition.capabilities.support_faces_for_state(&upper).supports_full_face(BlockFace::Up));

        assert_eq!(definition.capabilities.collision_for_state(&whole), &CollisionShape::FullCube);
        assert!(definition.capabilities.support_faces_for_state(&whole).is_full_cube());
    }

    #[test]
    fn state_shape_variants_reject_equally_specific_overlapping_selectors() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.state_shape_variants = vec![
            BlockStateShapeVariant {
                when: BTreeMap::from([("half".to_owned(), "bottom".to_owned())]),
                collision: CollisionShape::FullCube,
                selection: SelectionShape::SameAsCollision,
                occlusion: FaceOcclusion::default(),
                support_faces: BlockSupportFaces::default(),
            },
            BlockStateShapeVariant {
                when: BTreeMap::from([("facing".to_owned(), "north".to_owned())]),
                collision: CollisionShape::None,
                selection: SelectionShape::None,
                occlusion: FaceOcclusion::default(),
                support_faces: BlockSupportFaces::default(),
            },
        ];
        let property = || StatePropertyDefinition::enumeration(
            ["bottom".to_owned(), "top".to_owned()],
            Some("bottom".to_owned()),
        ).unwrap();
        let facing = StatePropertyDefinition::enumeration(
            ["north".to_owned(), "south".to_owned()],
            Some("north".to_owned()),
        ).unwrap();
        let definition = BlockStateDefinition {
            block_id: NamespacedId::parse("test:ambiguous_shapes").unwrap(),
            properties: BTreeMap::from([
                ("half".to_owned(), property()),
                ("facing".to_owned(), facing),
            ]),
            capabilities,
        };
        let error = definition.validate().unwrap_err();
        assert!(error.contains("equally specific overlapping selectors"));
    }

    #[test]
    fn state_shape_variants_reject_undeclared_property_selectors() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.state_shape_variants = vec![BlockStateShapeVariant {
            when: BTreeMap::from([("half".to_owned(), "lower".to_owned())]),
            collision: CollisionShape::FullCube,
            selection: SelectionShape::SameAsCollision,
            occlusion: FaceOcclusion::full_cube(),
            support_faces: BlockSupportFaces::full_cube(),
        }];
        let mut registry = BlockStateRegistry::new();
        let error = registry.register(BlockStateDefinition {
            block_id: NamespacedId::parse("test:missing_shape_property").unwrap(),
            properties: BTreeMap::new(),
            capabilities,
        }).unwrap_err();
        assert!(error.contains("undeclared property 'half'"));
    }

    #[test]
    fn legacy_capability_data_defaults_to_no_support_faces() {
        let mut legacy_value = serde_json::to_value(BlockCapabilities::full_cube()).unwrap();
        legacy_value
            .as_object_mut()
            .expect("block capabilities serialize as an object")
            .remove("support_faces");
        legacy_value
            .as_object_mut()
            .expect("block capabilities serialize as an object")
            .remove("position_offset");

        let legacy: BlockCapabilities = serde_json::from_value(legacy_value).unwrap();
        assert!(
            legacy.support_faces.full_faces.is_empty(),
            "legacy definitions must not inherit support faces from their collision or full-cube constructor"
        );
        assert_eq!(
            legacy.position_offset,
            BlockPositionOffset::None,
            "legacy definitions must default to unshifted block positions"
        );
        assert!(
            BlockCapabilities::full_cube().support_faces.is_full_cube(),
            "new full-cube definitions explicitly declare all six support faces"
        );
    }

    #[test]
    fn empty_or_unbounded_collision_and_selection_shapes_are_rejected() {
        assert!(
            CollisionShape::Boxes { boxes: Vec::new() }
                .validate()
                .is_err()
        );
        assert!(
            SelectionShape::Boxes { boxes: Vec::new() }
                .validate()
                .is_err()
        );

        let too_many_boxes = vec![
            UnitBox::new([0.0; 3], [1.0; 3]).unwrap();
            CollisionShape::MAX_BOXES_PER_BLOCK + 1
        ];
        assert!(
            CollisionShape::Boxes {
                boxes: too_many_boxes.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            SelectionShape::Boxes {
                boxes: too_many_boxes
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn opaque_face_occlusion_requires_the_exact_opposing_full_face_for_all_directions() {
        let stone = BlockStateKey::simple("minecraft:stone").unwrap();

        for face in BlockFace::ALL {
            let mut registry = BlockStateRegistry::new();
            registry
                .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
                .unwrap();

            let mut opposing_occluder = BlockCapabilities::full_cube();
            opposing_occluder.occlusion.full_faces = BTreeSet::from([face.opposite()]);
            registry
                .register(BlockStateDefinition {
                    block_id: NamespacedId::parse("test:opposing_face_only").unwrap(),
                    properties: BTreeMap::new(),
                    capabilities: opposing_occluder,
                })
                .unwrap();

            let mut same_side_occluder = BlockCapabilities::full_cube();
            same_side_occluder.occlusion.full_faces = BTreeSet::from([face]);
            registry
                .register(BlockStateDefinition {
                    block_id: NamespacedId::parse("test:same_side_face_only").unwrap(),
                    properties: BTreeMap::new(),
                    capabilities: same_side_occluder,
                })
                .unwrap();

            let opposing = BlockStateKey::simple("test:opposing_face_only").unwrap();
            let same_side = BlockStateKey::simple("test:same_side_face_only").unwrap();

            assert!(
                !registry
                    .should_render_face(&stone, &opposing, face)
                    .unwrap(),
                "{face:?} must be hidden by the neighbor's {:?} face",
                face.opposite()
            );
            assert!(
                registry
                    .should_render_face(&stone, &same_side, face)
                    .unwrap(),
                "{face:?} must remain exposed when the neighbor only declares {face:?}"
            );
        }
    }

    #[test]
    fn only_opaque_opposing_full_faces_occlude_across_render_classes() {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("minecraft:stone").unwrap())
            .unwrap();

        let mut transparent = BlockCapabilities::full_cube();
        transparent.render_class = RenderClass::Translucent;
        // Even an explicitly full opposing face is not an opaque occluder.
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:transparent_full_face").unwrap(),
                properties: BTreeMap::new(),
                capabilities: transparent,
            })
            .unwrap();

        let stone = BlockStateKey::simple("minecraft:stone").unwrap();
        let transparent = BlockStateKey::simple("test:transparent_full_face").unwrap();
        assert!(
            registry
                .should_render_face(&stone, &transparent, BlockFace::East)
                .unwrap()
        );
        // The opaque stone neighbor does hide the transparent block's opposing face.
        assert!(
            !registry
                .should_render_face(&transparent, &stone, BlockFace::East)
                .unwrap()
        );
    }

    #[test]
    fn same_state_culling_can_remove_internal_faces_of_translucent_compounds() {
        let mut registry = BlockStateRegistry::new();
        let mut glass = BlockCapabilities::full_cube();
        glass.render_class = RenderClass::Translucent;
        glass.model.culling = FaceCullingRule::SameStateOrOpaqueFullFace;
        glass.collision = CollisionShape::None;
        glass.selection = SelectionShape::None;
        glass.occlusion.full_faces.clear();
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:glass_panel").unwrap(),
                properties: BTreeMap::new(),
                capabilities: glass,
            })
            .unwrap();
        let state = BlockStateKey::simple("test:glass_panel").unwrap();
        assert!(
            !registry
                .should_render_face(&state, &state, BlockFace::North)
                .unwrap()
        );
    }

    #[test]
    fn visual_geometry_and_collision_shapes_are_independent() {
        let capabilities = BlockCapabilities {
            model: BlockModel {
                geometry: ModelGeometry::CrossedPlanes,
                face_textures: BTreeMap::new(),
                default_texture: None,
                face_uv: BTreeMap::new(),
                culling: FaceCullingRule::Never,
            },
            model_variants: Vec::new(),
            render_class: RenderClass::DoubleSidedCutout,
            collision: CollisionShape::None,
            selection: SelectionShape::None,
            occlusion: Default::default(),
            state_shape_variants: Vec::new(),
            support_faces: BlockSupportFaces::default(),
            position_offset: BlockPositionOffset::None,
            physical: PhysicalProperties::default(),
            interactions: Default::default(),
            fluid: None,
            waterloggable: false,
            light: BlockLightProperties::opaque(),
            support: BlockSupportRule::None,
            mining: BlockMiningProperties::default(),
            behavior: BlockBehaviorHandler::Static,
            persistence: BlockPersistenceProperties::default(),
        };
        capabilities.validate().unwrap();
    }

    #[test]
    fn fluid_classification_has_explicit_render_and_collision_policy() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.render_class = RenderClass::Fluid;
        capabilities.model.geometry = ModelGeometry::FluidSurface;
        capabilities.collision = CollisionShape::None;
        capabilities.selection = SelectionShape::None;
        capabilities.occlusion.full_faces.clear();
        capabilities.fluid = Some(FluidProperties {
            kind: FluidKind::Water,
            replaceable: true,
            displaces_other_fluids: false,
            collision: FluidCollisionPolicy::SurfaceOnly,
        });
        capabilities.validate().unwrap();
    }

    #[test]
    fn face_maps_and_uv_orientation_resolve_without_cross_block_fallbacks() {
        let mut model = BlockModel::default();
        let faces = [
            (BlockFace::Up, "top"),
            (BlockFace::Down, "bottom"),
            (BlockFace::North, "north"),
            (BlockFace::South, "south"),
            (BlockFace::East, "east"),
            (BlockFace::West, "west"),
        ];
        for (face, suffix) in faces {
            model.face_textures.insert(
                face,
                FaceTextureMaps {
                    albedo: Some(format!("source/{suffix}.png")),
                    ..Default::default()
                },
            );
        }
        model.face_uv.insert(
            BlockFace::East,
            FaceUvTransform {
                quarter_turns_clockwise: 1,
                mirror_u: true,
                mirror_v: false,
            },
        );
        assert_eq!(
            model
                .texture_for_face(BlockFace::Up)
                .unwrap()
                .albedo
                .as_deref(),
            Some("source/top.png")
        );
        assert_eq!(
            model
                .texture_for_face(BlockFace::Down)
                .unwrap()
                .albedo
                .as_deref(),
            Some("source/bottom.png")
        );
        assert_eq!(
            model
                .texture_for_face(BlockFace::East)
                .unwrap()
                .albedo
                .as_deref(),
            Some("source/east.png")
        );
        assert_eq!(
            model.uv_for_face(BlockFace::East),
            FaceUvTransform {
                quarter_turns_clockwise: 1,
                mirror_u: true,
                mirror_v: false,
            }
        );
        assert_eq!(
            model
                .texture_for_face(BlockFace::North)
                .unwrap()
                .albedo
                .as_deref(),
            Some("source/north.png")
        );
        assert_eq!(
            model
                .texture_for_face(BlockFace::South)
                .unwrap()
                .albedo
                .as_deref(),
            Some("source/south.png")
        );
        assert_eq!(
            model
                .texture_for_face(BlockFace::West)
                .unwrap()
                .albedo
                .as_deref(),
            Some("source/west.png")
        );
    }

    #[test]
    fn state_properties_select_the_registered_model_variant() {
        let mut definition = axis_log_definition();
        definition
            .capabilities
            .model_variants
            .push(BlockModelVariant {
                when: BTreeMap::from([("axis".to_owned(), "x".to_owned())]),
                weight: 1,
                transform: Default::default(),
                model: BlockModel {
                    geometry: ModelGeometry::Custom {
                        model_id: NamespacedId::parse("test:models/oak_log_x").unwrap(),
                    },
                    ..BlockModel::default()
                },
            });
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        let state = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_log").unwrap(),
            [("axis".to_owned(), "x".to_owned())],
        )
        .unwrap();
        let canonical = registry.canonicalize(&state).unwrap();
        let model = registry
            .definition(&canonical.block_id)
            .unwrap()
            .capabilities
            .model_for_state(&canonical);
        assert!(matches!(model.geometry, ModelGeometry::Custom { .. }));
    }

    #[test]
    fn minecraft_xz_position_offset_matches_pinned_1_19_2_vectors_and_ignores_y() {
        let offset = BlockPositionOffset::MinecraftXz {
            max_horizontal_offset: 0.25,
        };
        let cases = [
            (
                BlockPosition { x: 0, y: 0, z: 0 },
                [0xbd80_0000, 0xbd80_0000],
            ),
            (
                BlockPosition { x: 1, y: 0, z: 0 },
                [0x3cee_eef0, 0xbb88_8888],
            ),
            (
                BlockPosition { x: 1, y: 24, z: 8 },
                [0xbd3b_bbbc, 0xbd19_999a],
            ),
            (
                BlockPosition {
                    x: -1,
                    y: -64,
                    z: -1,
                },
                [0xbcaa_aaaa, 0xbcaa_aaaa],
            ),
            (
                BlockPosition {
                    x: 17,
                    y: 12,
                    z: -31,
                },
                [0x3caa_aaac, 0xbd19_999a],
            ),
        ];
        for (position, expected_bits) in cases {
            let resolved = offset.resolve(position).unwrap();
            assert_eq!(
                [resolved[0].to_bits(), resolved[1].to_bits()],
                expected_bits,
                "pinned XZ offset changed at {position:?}"
            );
            let other_y = offset
                .resolve(BlockPosition {
                    y: position.y.saturating_add(7),
                    ..position
                })
                .unwrap();
            assert_eq!(resolved, other_y, "XZ offset must ignore block Y");
        }

        assert!(
            offset
                .resolve(BlockPosition {
                    x: i64::from(i32::MAX) + 1,
                    y: 0,
                    z: 0,
                })
                .is_err(),
            "the source BlockPos X domain is signed 32-bit"
        );
        assert!(
            offset
                .resolve(BlockPosition {
                    x: 0,
                    y: 0,
                    z: i64::from(i32::MIN) - 1,
                })
                .is_err(),
            "the source BlockPos Z domain is signed 32-bit"
        );
    }

    #[test]
    fn minecraft_xz_position_offset_requires_safe_render_collision_and_selection_capabilities() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.position_offset = BlockPositionOffset::MinecraftXz {
            max_horizontal_offset: 0.25,
        };
        capabilities.collision = CollisionShape::None;
        capabilities.selection = SelectionShape::Boxes {
            boxes: vec![UnitBox::new([0.3125, 0.0, 0.3125], [0.6875, 0.625, 0.6875]).unwrap()],
        };
        capabilities.occlusion = FaceOcclusion::default();
        capabilities.support_faces = BlockSupportFaces::default();
        capabilities.model.culling = FaceCullingRule::Never;
        capabilities.validate().unwrap();

        let mut invalid = capabilities.clone();
        invalid.collision = CollisionShape::FullCube;
        assert!(invalid.validate().unwrap_err().contains("collision-free"));

        let mut invalid = capabilities.clone();
        invalid.support_faces = BlockSupportFaces::full_cube();
        assert!(invalid.validate().unwrap_err().contains("support faces"));

        let mut invalid = capabilities.clone();
        invalid.model.culling = FaceCullingRule::OpaqueFullFace;
        assert!(
            invalid
                .validate()
                .unwrap_err()
                .contains("FaceCullingRule::Never")
        );

        let mut invalid = capabilities.clone();
        invalid.selection = SelectionShape::FullCube;
        assert!(invalid.validate().unwrap_err().contains("DDA cell"));

        let mut invalid = capabilities.clone();
        invalid.selection = SelectionShape::Boxes {
            boxes: vec![UnitBox::new([0.0, 0.0, 0.0], [0.5, 0.5, 0.5]).unwrap()],
        };
        assert!(invalid.validate().unwrap_err().contains("DDA cell"));

        let mut invalid = capabilities;
        invalid.position_offset = BlockPositionOffset::MinecraftXz {
            max_horizontal_offset: f32::NAN,
        };
        assert!(invalid.validate().unwrap_err().contains("finite"));
    }

    #[test]
    fn pinned_minecraft_rendering_seed_matches_1_19_2_block_pos_hash() {
        assert_eq!(
            super::minecraft_block_rendering_seed(BlockPosition { x: 0, y: 0, z: 0 }),
            0
        );
        assert_eq!(
            super::minecraft_block_rendering_seed(BlockPosition { x: 1, y: 0, z: 0 }),
            133_076_631_897_947
        );
        assert_eq!(
            super::minecraft_block_rendering_seed(BlockPosition { x: 1, y: 24, z: 8 }),
            61_298_088_582_717
        );
        assert_eq!(
            super::minecraft_block_rendering_seed(BlockPosition {
                x: -1,
                y: -64,
                z: -1
            }),
            52_541_653_973_741
        );
    }

    #[test]
    fn weighted_unconditional_variants_are_position_seeded_and_ordered() {
        let mut capabilities = BlockCapabilities::full_cube();
        for y in [0, 90, 180, 270] {
            capabilities.model_variants.push(BlockModelVariant {
                when: BTreeMap::new(),
                weight: 1,
                transform: super::BlockModelTransform {
                    y_rotation_degrees: y,
                    ..Default::default()
                },
                model: BlockModel::default(),
            });
        }
        capabilities.validate().unwrap();

        let state = BlockStateKey::simple("minecraft:dirt").unwrap();
        let mut selected = BTreeSet::new();
        for x in 0..128 {
            let position = BlockPosition { x, y: 24, z: 8 };
            let first = capabilities
                .resolve_model_for_state(&state, position)
                .unwrap();
            let second = capabilities
                .resolve_model_for_state(&state, position)
                .unwrap();
            assert_eq!(first.variant_index, second.variant_index);
            assert_eq!(
                first.transform.y_rotation_degrees,
                [0, 90, 180, 270][first.variant_index.unwrap()]
            );
            selected.insert(first.variant_index.unwrap());
        }
        assert_eq!(selected, BTreeSet::from([0, 1, 2, 3]));
    }

    #[test]
    fn weighted_selection_matches_pinned_legacy_random_golden_vectors() {
        let mut capabilities = BlockCapabilities::full_cube();
        for y in [0, 90, 180, 270] {
            capabilities.model_variants.push(BlockModelVariant {
                when: BTreeMap::new(),
                weight: 1,
                transform: super::BlockModelTransform {
                    y_rotation_degrees: y,
                    ..Default::default()
                },
                model: BlockModel::default(),
            });
        }
        let state = BlockStateKey::simple("minecraft:dirt").unwrap();
        let vectors = [
            (BlockPosition { x: 0, y: 24, z: 8 }, 3),
            (BlockPosition { x: 1, y: 24, z: 8 }, 1),
            (BlockPosition { x: 2, y: 24, z: 8 }, 2),
            (BlockPosition { x: 5, y: 24, z: 8 }, 0),
        ];
        for (position, expected_index) in vectors {
            let selected = capabilities
                .resolve_model_for_state(&state, position)
                .unwrap();
            assert_eq!(selected.variant_index, Some(expected_index));
        }
    }

    #[test]
    fn java_integer_minimum_abs_edge_selects_the_first_positive_weighted_model() {
        assert_eq!(
            super::minecraft_weighted_choice_index(i32::MIN, 4, [1, 1, 1, 1]),
            Some(0)
        );
        assert_eq!(
            super::minecraft_weighted_choice_index(i32::MIN, 7, [2, 3, 2]),
            Some(0)
        );
        assert_eq!(
            super::minecraft_weighted_choice_index(i32::MIN, i32::MAX, [i32::MAX - 1, 1]),
            Some(0)
        );
        assert_eq!(
            super::minecraft_weighted_choice_index(3, 4, [1, 1, 1, 1]),
            Some(3)
        );
    }

    #[test]
    fn invalid_model_variant_weights_and_rotations_are_rejected() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.model_variants.push(BlockModelVariant {
            when: BTreeMap::new(),
            weight: 0,
            transform: Default::default(),
            model: BlockModel::default(),
        });
        assert!(capabilities.validate().is_err());

        capabilities.model_variants[0].weight = 1;
        capabilities.model_variants[0].transform.y_rotation_degrees = 45;
        assert!(capabilities.validate().is_err());
    }

    #[test]
    fn invalid_physical_and_geometry_metadata_is_rejected() {
        assert!(
            PhysicalProperties {
                friction: 0.4,
                restitution: 1.4,
                density_kg_m3: None,
            }
            .validate()
            .is_err()
        );
        assert!(UnitBox::new([0.5, 0.0, 0.0], [0.5, 1.0, 1.0]).is_err());
        assert!(
            FaceTextureMaps {
                albedo: Some(" ".to_owned()),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn editor_interactions_are_independent_of_source_survival_mining() {
        let mut definition = BlockStateDefinition::full_cube("minecraft:bedrock").unwrap();
        definition.capabilities.interactions.breakable = true;
        definition.capabilities.interactions.placeable = true;
        definition.capabilities.mining = super::BlockMiningProperties {
            hardness: Some(-1.0),
            blast_resistance: Some(3_600_000.0),
            diggable: Some(false),
            harvest_tools: BTreeMap::new(),
            drop_item_numeric_ids: Vec::new(),
            material: Some("unbreakable".to_owned()),
        };

        assert!(definition.validate().is_ok());
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();
        let registered = registry
            .definition(&NamespacedId::parse("minecraft:bedrock").unwrap())
            .unwrap();
        assert!(registered.capabilities.interactions.breakable);
        assert!(registered.capabilities.interactions.placeable);
        assert_eq!(registered.capabilities.mining.hardness, Some(-1.0));
        assert_eq!(registered.capabilities.mining.diggable, Some(false));
    }

    #[test]
    fn waterloggable_capability_requires_a_canonical_waterlogged_property() {
        let mut definition = BlockStateDefinition::full_cube("minecraft:oak_stairs").unwrap();
        definition.capabilities.waterloggable = true;
        assert!(definition.validate().is_err());

        definition.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        assert!(definition.validate().is_ok());
    }
}
