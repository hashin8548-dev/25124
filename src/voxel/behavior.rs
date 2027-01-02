use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{
    Deserialize, Serialize,
    de::{Deserializer, MapAccess, SeqAccess, Visitor},
    ser::Serializer,
};

use super::{
    BlockFace, BlockPosition, BlockStateDefinition, BlockStateKey, BlockStateRegistry,
    NamespacedId, StatePropertyDefinition,
};

const MAX_LIGHT_REBUILD_CELLS: u64 = 1_048_576;
const MAX_SPONGE_NEIGHBOR_SAMPLES: usize = 1_024;
type PositionKey = (i64, i32, i64);

fn position_key(position: BlockPosition) -> PositionKey {
    (position.x, position.y, position.z)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BehaviorDisposition {
    #[default]
    Unclassified,
    Static,
    Implemented,
    Blocked,
    Unsupported,
}

impl BehaviorDisposition {
    pub fn is_registerable(self) -> bool {
        matches!(self, Self::Static | Self::Implemented)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BehaviorLifecycle {
    Placement,
    NeighborUpdate,
    ScheduledTick,
    RandomTick,
    FluidUpdate,
    BlockEntity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockRandomTickPolicy {
    None,
    SourceRandomTick,
}

impl Default for BlockRandomTickPolicy {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BlockScheduledTickPolicy {
    None,
    SourceScheduledTick { delay_ticks: u32 },
}

impl Default for BlockScheduledTickPolicy {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockLightProperties {
    /// Minecraft 1.19.2 block-light emission, in the inclusive range 0..=15.
    pub emitted: u8,
    /// Minecraft 1.19.2 light filtering/opacity, in the inclusive range 0..=15.
    pub filter: u8,
}

impl BlockLightProperties {
    pub const fn opaque() -> Self {
        Self {
            emitted: 0,
            filter: 15,
        }
    }

    pub const fn air() -> Self {
        Self {
            emitted: 0,
            filter: 0,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.emitted > 15 || self.filter > 15 {
            return Err("block-light emission and filtering must be in 0..=15".to_owned());
        }
        Ok(())
    }
}

impl Default for BlockLightProperties {
    fn default() -> Self {
        Self::opaque()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockMiningProperties {
    pub hardness: Option<f32>,
    pub blast_resistance: Option<f32>,
    pub diggable: Option<bool>,
    /// Numeric source tool/item IDs are evidence, not target item handles.
    #[serde(
        default,
        rename = "harvest_tool_item_ids",
        alias = "harvest_tools",
        serialize_with = "serialize_harvest_tools",
        deserialize_with = "deserialize_harvest_tools"
    )]
    pub harvest_tools: BTreeMap<u32, bool>,
    pub drop_item_numeric_ids: Vec<u32>,
    #[serde(default, rename = "source_material", alias = "material")]
    pub material: Option<String>,
}

fn deserialize_harvest_tools<'de, D>(deserializer: D) -> Result<BTreeMap<u32, bool>, D::Error>
where
    D: Deserializer<'de>,
{
    struct HarvestToolsVisitor;

    impl<'de> Visitor<'de> for HarvestToolsVisitor {
        type Value = BTreeMap<u32, bool>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an array of eligible source item IDs or a source eligibility map")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(BTreeMap::new())
        }

        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(BTreeMap::new())
        }

        fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
        where
            A: SeqAccess<'de>,
        {
            let mut tools = BTreeMap::new();
            while let Some(item_id) = sequence.next_element::<u32>()? {
                if tools.insert(item_id, true).is_some() {
                    return Err(serde::de::Error::custom(
                        "harvest tool item IDs must not contain duplicates",
                    ));
                }
            }
            Ok(tools)
        }

        fn visit_map<A>(self, mut entries: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut tools = BTreeMap::new();
            while let Some((item_id, eligible)) = entries.next_entry::<u32, bool>()? {
                if tools.insert(item_id, eligible).is_some() {
                    return Err(serde::de::Error::custom(
                        "harvest tool eligibility maps must not contain duplicate IDs",
                    ));
                }
            }
            Ok(tools)
        }
    }

    deserializer.deserialize_any(HarvestToolsVisitor)
}

fn serialize_harvest_tools<S>(tools: &BTreeMap<u32, bool>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    if tools.values().all(|eligible| *eligible) {
        tools
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .serialize(serializer)
    } else {
        tools.serialize(serializer)
    }
}

impl BlockMiningProperties {
    pub fn validate(&self) -> Result<(), String> {
        if self
            .hardness
            .is_some_and(|value| !value.is_finite() || value < -1.0)
            || self
                .blast_resistance
                .is_some_and(|value| !value.is_finite() || value < 0.0)
        {
            return Err("source mining hardness/resistance must be finite and valid".to_owned());
        }
        if self.hardness.is_some_and(|value| value < 0.0) && self.diggable == Some(true) {
            return Err("negative source hardness cannot be marked diggable".to_owned());
        }
        if self.harvest_tools.contains_key(&0)
            || self.drop_item_numeric_ids.contains(&0)
            || self
                .drop_item_numeric_ids
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                != self.drop_item_numeric_ids.len()
        {
            return Err("source mining tool/drop IDs contain zero or duplicate values".to_owned());
        }
        if self
            .material
            .as_ref()
            .is_some_and(|value| value.trim().is_empty() || value.trim() != value)
        {
            return Err("source mining material must be non-empty when present".to_owned());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BlockSupportRule {
    #[default]
    None,
    AnyBlockBelow,
    FullCubeBelow,
    SolidFaceBelow,
    AttachedFace,
    BlockIds {
        ids: Vec<NamespacedId>,
    },
    BlockTag {
        tag: NamespacedId,
    },
    /// Accepts a support state when any declared rule matches.
    ///
    /// Every branch is evaluated: unknown tags and unsupported predicates remain errors
    /// even when another branch would otherwise match.
    AnyOf {
        rules: Vec<Self>,
    },
}

impl BlockSupportRule {
    /// Maximum number of nested AnyOf nodes in one support predicate.
    pub const MAX_ANY_OF_DEPTH: usize = 8;
    /// Maximum alternatives allowed in any one AnyOf node.
    pub const MAX_ANY_OF_BRANCHES: usize = 16;
    /// Maximum total nodes evaluated across a complete support predicate tree.
    pub const MAX_ANY_OF_NODES: usize = 64;

    pub fn validate(
        &self,
        properties: &BTreeMap<String, StatePropertyDefinition>,
    ) -> Result<(), String> {
        let mut visited_nodes = 0;
        self.validate_at_depth(properties, 0, &mut visited_nodes)
    }

    fn validate_at_depth(
        &self,
        properties: &BTreeMap<String, StatePropertyDefinition>,
        any_of_depth: usize,
        visited_nodes: &mut usize,
    ) -> Result<(), String> {
        *visited_nodes = visited_nodes.saturating_add(1);
        if *visited_nodes > Self::MAX_ANY_OF_NODES {
            return Err(format!(
                "block support predicate exceeds maximum node count {}",
                Self::MAX_ANY_OF_NODES
            ));
        }
        if let Self::AnyOf { rules } = self {
            if any_of_depth >= Self::MAX_ANY_OF_DEPTH {
                return Err(format!(
                    "block support any-of nesting exceeds maximum depth {}",
                    Self::MAX_ANY_OF_DEPTH
                ));
            }
            if rules.is_empty() {
                return Err("block support any-of rule must contain at least one rule".to_owned());
            }
            if rules.len() > Self::MAX_ANY_OF_BRANCHES {
                return Err(format!(
                    "block support any-of rule has {} branches; maximum is {}",
                    rules.len(),
                    Self::MAX_ANY_OF_BRANCHES
                ));
            }
            for rule in rules {
                if rule.is_none() {
                    return Err(
                        "block support any-of rule cannot contain the 'none' sentinel".to_owned(),
                    );
                }
                rule.validate_at_depth(properties, any_of_depth + 1, visited_nodes)?;
            }
            return Ok(());
        }

        match self {
            Self::BlockIds { ids } => {
                if ids.is_empty() {
                    return Err("block support ID rule must contain at least one ID".to_owned());
                }
                let mut unique = BTreeSet::new();
                for id in ids {
                    if id.canonicalized()? != *id || !unique.insert(id) {
                        return Err(format!(
                            "support block ID '{id}' is non-canonical or duplicated"
                        ));
                    }
                }
            }
            Self::BlockTag { tag } => {
                if tag.canonicalized()? != *tag {
                    return Err(format!("support block tag '{tag}' is non-canonical"));
                }
            }
            Self::None
            | Self::AnyBlockBelow
            | Self::FullCubeBelow
            | Self::SolidFaceBelow
            | Self::AttachedFace => {}
            Self::AnyOf { .. } => unreachable!("AnyOf is handled before leaf validation"),
        }
        Ok(())
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Resolves a support rule against one canonical support state and its registered definition.
    /// Tag membership is read from the same canonical block registry used to validate the state.
    pub fn is_satisfied_by(
        &self,
        support_state: &BlockStateKey,
        support_definition: &BlockStateDefinition,
        registry: &BlockStateRegistry,
    ) -> Result<bool, String> {
        // Validate the complete predicate before the air fast path so malformed alternatives
        // cannot be hidden by an empty support sample.
        self.validate(&BTreeMap::new())?;
        self.validate_runtime_references(registry)?;
        let mut visited_nodes = 0;
        self.is_satisfied_by_at_depth(
            support_state,
            support_definition,
            registry,
            0,
            &mut visited_nodes,
        )
    }

    /// Check registry-dependent inputs before evaluating a sample.
    ///
    /// This must run before the air fast path: an unavailable support sample cannot
    /// turn an unknown tag or unsupported attached-face predicate into a valid negative.
    /// Structural validation above bounds this traversal to the support-rule node budget.
    fn validate_runtime_references(&self, registry: &BlockStateRegistry) -> Result<(), String> {
        match self {
            Self::BlockTag { tag } => {
                if registry
                    .block_tags()
                    .any(|(registered, _)| registered == tag)
                {
                    Ok(())
                } else {
                    Err(format!("block tag '{tag}' is not registered"))
                }
            }
            Self::AnyOf { rules } => {
                for rule in rules {
                    rule.validate_runtime_references(registry)?;
                }
                Ok(())
            }
            Self::AttachedFace => Err(
                "attached-face support cannot be resolved without a source attachment-face input"
                    .to_owned(),
            ),
            Self::None
            | Self::AnyBlockBelow
            | Self::FullCubeBelow
            | Self::SolidFaceBelow
            | Self::BlockIds { .. } => Ok(()),
        }
    }

    fn is_satisfied_by_at_depth(
        &self,
        support_state: &BlockStateKey,
        support_definition: &BlockStateDefinition,
        registry: &BlockStateRegistry,
        any_of_depth: usize,
        visited_nodes: &mut usize,
    ) -> Result<bool, String> {
        *visited_nodes = visited_nodes.saturating_add(1);
        if *visited_nodes > Self::MAX_ANY_OF_NODES {
            return Err(format!(
                "block support predicate exceeds maximum node count {}",
                Self::MAX_ANY_OF_NODES
            ));
        }
        if support_state.block_id != support_definition.block_id {
            return Err(format!(
                "support state '{}' does not match its registered definition '{}'",
                support_state.block_id, support_definition.block_id
            ));
        }
        if support_state.is_air() {
            return Ok(false);
        }

        match self {
            Self::None | Self::AnyBlockBelow => Ok(true),
            Self::FullCubeBelow => Ok(support_definition
                .capabilities
                .support_faces_for_state(support_state)
                .is_full_cube()),
            Self::SolidFaceBelow => Ok(support_definition
                .capabilities
                .support_faces_for_state(support_state)
                .supports_full_face(BlockFace::Up)),
            Self::BlockIds { ids } => Ok(ids.iter().any(|id| id == &support_state.block_id)),
            Self::BlockTag { tag } => registry.block_tag_contains(tag, &support_state.block_id),
            Self::AnyOf { rules } => {
                if any_of_depth >= Self::MAX_ANY_OF_DEPTH {
                    return Err(format!(
                        "block support any-of nesting exceeds maximum depth {}",
                        Self::MAX_ANY_OF_DEPTH
                    ));
                }
                if rules.is_empty() {
                    return Err(
                        "block support any-of rule must contain at least one rule".to_owned()
                    );
                }
                if rules.len() > Self::MAX_ANY_OF_BRANCHES {
                    return Err(format!(
                        "block support any-of rule has {} branches; maximum is {}",
                        rules.len(),
                        Self::MAX_ANY_OF_BRANCHES
                    ));
                }
                let mut satisfied = false;
                for rule in rules {
                    if rule.is_none() {
                        return Err(
                            "block support any-of rule cannot contain the 'none' sentinel"
                                .to_owned(),
                        );
                    }
                    // Deliberately evaluate every branch so malformed or unknown predicates
                    // cannot be hidden by an earlier successful alternative.
                    satisfied |= rule.is_satisfied_by_at_depth(
                        support_state,
                        support_definition,
                        registry,
                        any_of_depth + 1,
                        visited_nodes,
                    )?;
                }
                Ok(satisfied)
            }
            Self::AttachedFace => Err(
                "attached-face support cannot be resolved without a source attachment-face input"
                    .to_owned(),
            ),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockPersistenceProperties {
    pub random_tick_policy: BlockRandomTickPolicy,
    pub scheduled_tick_policy: BlockScheduledTickPolicy,
    pub persist_pending_ticks: bool,
    pub behavior_payload_version: Option<u32>,
}

impl BlockPersistenceProperties {
    pub fn validate(&self) -> Result<(), String> {
        if self.behavior_payload_version == Some(0) {
            return Err("behavior payload version must be positive when present".to_owned());
        }
        match self.scheduled_tick_policy {
            BlockScheduledTickPolicy::None if self.persist_pending_ticks => {
                Err("pending tick persistence requires a scheduled tick policy".to_owned())
            }
            BlockScheduledTickPolicy::SourceScheduledTick { delay_ticks: 0 } => {
                Err("source scheduled tick delay must be positive".to_owned())
            }
            BlockScheduledTickPolicy::SourceScheduledTick { .. }
                if self.persist_pending_ticks && self.behavior_payload_version.is_none() =>
            {
                Err("persisted pending ticks require a versioned behavior payload".to_owned())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum BlockBehaviorHandler {
    Unclassified,
    Static,
    Gravity {
        maximum_fall_distance: u32,
    },
    SpreadableSurface {
        reversion_block_id: NamespacedId,
        snowy_property: Option<String>,
        spread_light_threshold: u8,
        revert_light_threshold: u8,
        cover_opacity_threshold: u8,
        attempts_per_tick: u8,
    },
    AxisOrientedPlacement {
        axis_property: String,
        allowed_axes: BTreeSet<String>,
    },
    LeafDistanceDecay {
        distance_property: String,
        persistent_property: String,
        maximum_distance: u8,
    },
    PlantSupport {
        support: BlockSupportRule,
    },
    CropGrowth {
        age_property: String,
        maximum_age: u8,
        minimum_light: u8,
        soil: BlockSupportRule,
    },
    /// Minecraft 1.19.2 SpongeBlock onBlockAdded/neighborUpdate water absorption.
    /// This handler evaluates only state changes representable by the owner write-set;
    /// water-plant drops and cross-owner commits remain fail-closed integration gates.
    SpongeWaterAbsorption,
    Composite {
        handlers: Vec<BlockBehaviorHandler>,
    },
    Blocked {
        dependencies: Vec<String>,
    },
    Unsupported {
        reason: String,
    },
}

impl Default for BlockBehaviorHandler {
    fn default() -> Self {
        Self::Unclassified
    }
}

impl BlockBehaviorHandler {
    pub fn validate(
        &self,
        block_id: &NamespacedId,
        properties: &BTreeMap<String, StatePropertyDefinition>,
        support: &BlockSupportRule,
    ) -> Result<(), String> {
        match self {
            Self::Unclassified | Self::Static => Ok(()),
            Self::Gravity {
                maximum_fall_distance,
            } => {
                if *maximum_fall_distance == 0 || *maximum_fall_distance > 512 {
                    return Err(format!(
                        "{block_id} gravity maximum fall distance must be in 1..=512"
                    ));
                }
                Ok(())
            }
            Self::SpreadableSurface {
                reversion_block_id,
                snowy_property,
                spread_light_threshold,
                revert_light_threshold,
                cover_opacity_threshold,
                attempts_per_tick,
            } => {
                if reversion_block_id.canonicalized()? != *reversion_block_id
                    || *spread_light_threshold > 15
                    || *revert_light_threshold > 15
                    || *cover_opacity_threshold > 15
                    || *attempts_per_tick == 0
                {
                    return Err(format!(
                        "{block_id} spreadable-surface parameters are invalid"
                    ));
                }
                if let Some(name) = snowy_property {
                    let property = properties.get(name).ok_or_else(|| {
                        format!("{block_id} spread handler references missing '{name}' property")
                    })?;
                    if property.allowed_values
                        != BTreeSet::from(["false".to_owned(), "true".to_owned()])
                    {
                        return Err(format!(
                            "{block_id} spread property '{name}' must be boolean"
                        ));
                    }
                }
                Ok(())
            }
            Self::AxisOrientedPlacement {
                axis_property,
                allowed_axes,
            } => {
                let property = properties.get(axis_property).ok_or_else(|| {
                    format!("{block_id} axis handler references missing '{axis_property}' property")
                })?;
                if allowed_axes.is_empty()
                    || allowed_axes.iter().any(|axis| {
                        !matches!(axis.as_str(), "x" | "y" | "z")
                            || !property.allowed_values.contains(axis)
                    })
                {
                    return Err(format!(
                        "{block_id} axis handler is outside its state domain"
                    ));
                }
                Ok(())
            }
            Self::LeafDistanceDecay {
                distance_property,
                persistent_property,
                maximum_distance,
            } => {
                let persistent = properties.get(persistent_property).ok_or_else(|| {
                    format!("{block_id} leaf handler references missing '{persistent_property}'")
                })?;
                let distance = properties.get(distance_property).ok_or_else(|| {
                    format!("{block_id} leaf handler references missing '{distance_property}'")
                })?;
                if persistent.allowed_values
                    != BTreeSet::from(["false".to_owned(), "true".to_owned()])
                    || *maximum_distance == 0
                    || *maximum_distance > 7
                    || !(1..=*maximum_distance)
                        .all(|value| distance.allowed_values.contains(&value.to_string()))
                {
                    return Err(format!("{block_id} leaf state domains are invalid"));
                }
                Ok(())
            }
            Self::PlantSupport {
                support: handler_support,
            } => {
                handler_support.validate(properties)?;
                if handler_support.is_none() || handler_support != support {
                    return Err(format!(
                        "{block_id} plant support handler must match the capability support rule"
                    ));
                }
                Ok(())
            }
            Self::CropGrowth {
                age_property,
                maximum_age,
                minimum_light,
                soil,
            } => {
                let age = properties.get(age_property).ok_or_else(|| {
                    format!("{block_id} crop handler references missing '{age_property}'")
                })?;
                soil.validate(properties)?;
                if soil.is_none()
                    || *minimum_light > 15
                    || !(0..=*maximum_age)
                        .all(|value| age.allowed_values.contains(&value.to_string()))
                {
                    return Err(format!(
                        "{block_id} crop age/soil/light contract is invalid"
                    ));
                }
                Ok(())
            }
            Self::SpongeWaterAbsorption => {
                if block_id != &NamespacedId::parse("minecraft:sponge")? {
                    return Err(format!(
                        "{block_id} cannot use the Minecraft SpongeBlock absorption handler"
                    ));
                }
                Ok(())
            }
            Self::Composite { handlers } => {
                if handlers.is_empty()
                    || handlers
                        .iter()
                        .any(|handler| matches!(handler, Self::Composite { .. }))
                {
                    return Err(format!(
                        "{block_id} behavior composite must be non-empty and flat"
                    ));
                }
                for handler in handlers {
                    handler.validate(block_id, properties, support)?;
                }
                Ok(())
            }
            Self::Blocked { dependencies } => validate_blocker_list(dependencies, block_id),
            Self::Unsupported { reason } => {
                if reason.trim().is_empty() || reason.trim() != reason {
                    return Err(format!("{block_id} unsupported behavior requires a reason"));
                }
                Ok(())
            }
        }
    }

    pub fn is_registerable(&self) -> bool {
        match self {
            Self::Static
            | Self::Gravity { .. }
            | Self::SpreadableSurface { .. }
            | Self::AxisOrientedPlacement { .. }
            | Self::LeafDistanceDecay { .. }
            | Self::PlantSupport { .. }
            | Self::CropGrowth { .. }
            | Self::SpongeWaterAbsorption => true,
            Self::Composite { handlers } => {
                !handlers.is_empty() && handlers.iter().all(Self::is_registerable)
            }
            Self::Unclassified | Self::Blocked { .. } | Self::Unsupported { .. } => false,
        }
    }

    /// Reports which queued lifecycle trigger can invoke this handler. This describes the
    /// evaluator contract only; callers must still require a fully registerable behavior
    /// definition before scheduling work.
    pub fn supports_trigger(&self, trigger: BlockBehaviorTrigger) -> bool {
        match self {
            Self::Gravity { .. } => trigger == BlockBehaviorTrigger::ScheduledTick,
            Self::SpreadableSurface { .. } | Self::CropGrowth { .. } => {
                trigger == BlockBehaviorTrigger::RandomTick
            }
            Self::LeafDistanceDecay { .. } => matches!(
                trigger,
                BlockBehaviorTrigger::NeighborUpdate | BlockBehaviorTrigger::RandomTick
            ),
            Self::PlantSupport { .. } => trigger == BlockBehaviorTrigger::NeighborUpdate,
            Self::SpongeWaterAbsorption => matches!(
                trigger,
                BlockBehaviorTrigger::Placement | BlockBehaviorTrigger::NeighborUpdate
            ),
            Self::Composite { handlers } => handlers
                .iter()
                .any(|handler| handler.supports_trigger(trigger)),
            Self::Unclassified
            | Self::Static
            | Self::AxisOrientedPlacement { .. }
            | Self::Blocked { .. }
            | Self::Unsupported { .. } => false,
        }
    }

    pub fn has_blocker(&self) -> bool {
        match self {
            Self::Blocked { .. } => true,
            Self::Composite { handlers } => handlers.iter().any(Self::has_blocker),
            _ => false,
        }
    }

    fn blocker_dependencies(&self, output: &mut BTreeSet<String>) {
        match self {
            Self::Blocked { dependencies } => output.extend(dependencies.iter().cloned()),
            Self::Composite { handlers } => {
                for handler in handlers {
                    handler.blocker_dependencies(output);
                }
            }
            _ => {}
        }
    }
}

fn validate_blocker_list(values: &[String], block_id: &NamespacedId) -> Result<(), String> {
    let mut unique = BTreeSet::new();
    if values
        .iter()
        .any(|value| value.trim().is_empty() || value.trim() != value || !unique.insert(value))
    {
        return Err(format!(
            "{block_id} behavior dependencies contain empty or duplicate entries"
        ));
    }
    if values.is_empty() {
        return Err(format!(
            "{block_id} blocked behavior requires a named dependency"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockBehaviorDefinition {
    pub disposition: BehaviorDisposition,
    pub handler: BlockBehaviorHandler,
    #[serde(default)]
    pub blockers: Vec<String>,
}

impl BlockBehaviorDefinition {
    pub fn unclassified() -> Self {
        Self {
            disposition: BehaviorDisposition::Unclassified,
            handler: BlockBehaviorHandler::Unclassified,
            blockers: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_blocker_list_if_needed(&self.blockers)?;
        match self.disposition {
            BehaviorDisposition::Unclassified => {
                if !matches!(self.handler, BlockBehaviorHandler::Unclassified)
                    || !self.blockers.is_empty()
                {
                    return Err(
                        "unclassified behavior requires the unclassified handler and no blockers"
                            .to_owned(),
                    );
                }
            }
            BehaviorDisposition::Static => {
                if !matches!(self.handler, BlockBehaviorHandler::Static)
                    || !self.blockers.is_empty()
                {
                    return Err(
                        "static behavior requires the static handler and no blockers".to_owned(),
                    );
                }
            }
            BehaviorDisposition::Implemented => {
                if !self.handler.is_registerable() || !self.blockers.is_empty() {
                    return Err(
                        "implemented behavior requires a complete handler and no blockers"
                            .to_owned(),
                    );
                }
            }
            BehaviorDisposition::Blocked => {
                if self.blockers.is_empty() || !self.handler.has_blocker() {
                    return Err(
                        "blocked behavior requires a nested typed blocker and explicit dependencies"
                            .to_owned(),
                    );
                }
                let mut nested = BTreeSet::new();
                self.handler.blocker_dependencies(&mut nested);
                let declared: BTreeSet<_> = self.blockers.iter().cloned().collect();
                if nested != declared {
                    return Err(
                        "behavior wrapper blockers must exactly match nested handler dependencies"
                            .to_owned(),
                    );
                }
            }
            BehaviorDisposition::Unsupported => {
                if !matches!(self.handler, BlockBehaviorHandler::Unsupported { .. })
                    || !self.blockers.is_empty()
                {
                    return Err(
                        "unsupported behavior requires an unsupported handler and no blockers"
                            .to_owned(),
                    );
                }
            }
        }
        Ok(())
    }

    pub fn is_registerable(&self) -> bool {
        self.disposition.is_registerable()
            && self.handler.is_registerable()
            && self.blockers.is_empty()
    }
}

fn validate_blocker_list_if_needed(values: &[String]) -> Result<(), String> {
    let mut unique = BTreeSet::new();
    if values
        .iter()
        .any(|value| value.trim().is_empty() || value.trim() != value || !unique.insert(value))
    {
        return Err(
            "behavior blockers contain empty, non-canonical, or duplicate entries".to_owned(),
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct BlockBehaviorRegistry {
    definitions: BTreeMap<NamespacedId, BlockBehaviorDefinition>,
}

impl BlockBehaviorRegistry {
    pub fn register(
        &mut self,
        block_id: NamespacedId,
        definition: BlockBehaviorDefinition,
    ) -> Result<(), String> {
        definition.validate()?;
        if self.definitions.contains_key(&block_id) {
            return Err(format!(
                "behavior definition '{block_id}' is already registered"
            ));
        }
        self.definitions.insert(block_id, definition);
        Ok(())
    }

    pub fn definition(&self, block_id: &NamespacedId) -> Option<&BlockBehaviorDefinition> {
        self.definitions.get(block_id)
    }

    pub fn definitions(&self) -> impl Iterator<Item = (&NamespacedId, &BlockBehaviorDefinition)> {
        self.definitions.iter()
    }

    pub fn registerable_definition(
        &self,
        block_id: &NamespacedId,
    ) -> Option<&BlockBehaviorDefinition> {
        self.definition(block_id)
            .filter(|definition| definition.is_registerable())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockBehaviorTrigger {
    Placement,
    Interaction,
    NeighborUpdate,
    ScheduledTick,
    RandomTick,
    FluidUpdate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockBehaviorNeighbor {
    pub position: BlockPosition,
    pub state: BlockStateKey,
    pub loaded: bool,
    pub replaceable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrassSpreadTarget {
    pub position: BlockPosition,
    pub state: BlockStateKey,
    pub light_above: u8,
    pub opacity_above: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SpongeNeighborSampleValue {
    Loaded {
        state: BlockStateKey,
        fluid_is_water: bool,
        /// Supplied only when BucketPickup returned a non-empty item stack and changed
        /// the block to this canonical state.
        bucket_pickup_replacement: Option<BlockStateKey>,
        liquid_block: bool,
        water_plant: bool,
    },
    OutsideDimension,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SpongeNeighborSample {
    position: BlockPosition,
    value: SpongeNeighborSampleValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockBehaviorInput {
    pub trigger: BlockBehaviorTrigger,
    pub position: BlockPosition,
    pub state: BlockStateKey,
    pub air_state: BlockStateKey,
    pub below: Option<BlockBehaviorNeighbor>,
    pub fall_distance: Option<u32>,
    pub above_light: Option<u8>,
    pub above_opacity: Option<u8>,
    pub reversion_state: Option<BlockStateKey>,
    pub spread_state: Option<BlockStateKey>,
    pub grass_targets: Vec<GrassSpreadTarget>,
    pub leaf_neighbor_distances: Vec<Option<u8>>,
    pub support_satisfied: Option<bool>,
    pub soil_satisfied: Option<bool>,
    pub light_level: Option<u8>,
    /// Source RNG/moisture gate is produced by the scheduler; the handler does not invent RNG.
    pub source_growth_gate_passed: Option<bool>,
    previous_state: Option<BlockStateKey>,
    sponge_neighbor_samples: Vec<SpongeNeighborSample>,
}

impl BlockBehaviorInput {
    pub fn new(
        trigger: BlockBehaviorTrigger,
        position: BlockPosition,
        state: BlockStateKey,
    ) -> Self {
        Self {
            trigger,
            position,
            state,
            air_state: BlockStateKey::air(),
            below: None,
            fall_distance: None,
            above_light: None,
            above_opacity: None,
            reversion_state: None,
            spread_state: None,
            grass_targets: Vec::new(),
            leaf_neighbor_distances: Vec::new(),
            support_satisfied: None,
            soil_satisfied: None,
            light_level: None,
            source_growth_gate_passed: None,
            previous_state: None,
            sponge_neighbor_samples: Vec::new(),
        }
    }

    /// Supplies the previous canonical state for SpongeBlock.onBlockAdded's same-block guard.
    pub fn set_previous_state(&mut self, previous_state: BlockStateKey) {
        self.previous_state = Some(previous_state);
    }

    /// Adds a loaded source-neighbor sample. Block/fluid classification and BucketPickup's
    /// post-callback state must be resolved by the authoritative source adapter, not inferred
    /// from block IDs or class names.
    pub fn push_sponge_loaded_neighbor_sample(
        &mut self,
        position: BlockPosition,
        state: BlockStateKey,
        fluid_is_water: bool,
        bucket_pickup_replacement: Option<BlockStateKey>,
        liquid_block: bool,
        water_plant: bool,
    ) -> Result<(), String> {
        if bucket_pickup_replacement.is_some() && !fluid_is_water {
            return Err("successful SpongeBlock BucketPickup sample must be water-tagged".to_owned());
        }
        self.push_sponge_neighbor_sample(
            position,
            SpongeNeighborSampleValue::Loaded {
                state,
                fluid_is_water,
                bucket_pickup_replacement,
                liquid_block,
                water_plant,
            },
        )
    }

    /// Records an out-of-dimension position. Vanilla treats it as non-water.
    pub fn push_sponge_outside_dimension_neighbor_sample(
        &mut self,
        position: BlockPosition,
    ) -> Result<(), String> {
        self.push_sponge_neighbor_sample(position, SpongeNeighborSampleValue::OutsideDimension)
    }

    /// Records unavailable interior data. The evaluator fails closed instead of inventing air.
    pub fn push_sponge_unavailable_neighbor_sample(
        &mut self,
        position: BlockPosition,
    ) -> Result<(), String> {
        self.push_sponge_neighbor_sample(position, SpongeNeighborSampleValue::Unavailable)
    }

    fn push_sponge_neighbor_sample(
        &mut self,
        position: BlockPosition,
        value: SpongeNeighborSampleValue,
    ) -> Result<(), String> {
        if self.sponge_neighbor_samples.len() >= MAX_SPONGE_NEIGHBOR_SAMPLES {
            return Err(format!(
                "SpongeBlock neighborhood exceeds its {MAX_SPONGE_NEIGHBOR_SAMPLES}-sample limit"
            ));
        }
        if position == self.position {
            return Err("SpongeBlock neighborhood must not resample its origin".to_owned());
        }
        if self.sponge_neighbor_samples.iter().any(|sample| sample.position == position) {
            return Err(format!("SpongeBlock neighborhood repeats {position:?}"));
        }
        self.sponge_neighbor_samples.push(SpongeNeighborSample { position, value });
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockBehaviorWrite {
    pub position: BlockPosition,
    pub expected_state: BlockStateKey,
    pub next_state: BlockStateKey,
    pub trigger: BlockBehaviorTrigger,
}

impl BlockBehaviorWrite {
    fn new(
        position: BlockPosition,
        expected_state: BlockStateKey,
        next_state: BlockStateKey,
        trigger: BlockBehaviorTrigger,
    ) -> Self {
        Self {
            position,
            expected_state,
            next_state,
            trigger,
        }
    }
}

/// Exact registry identities whose pinned Minecraft 1.19.2 implementation class is
/// `net.minecraft.block.PillarBlock` (official class name `cpv`). This is a registry
/// identity map, not a superclass/model/property heuristic.
///
/// Source closure: Minecraft 1.19.2 client JAR SHA-256
/// `e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db`.
/// The raw `cpv` class is SHA-256
/// `9077c01fc8987863a8234e457bce3c6301410932a4f214d4886dcbe23ac8d591`;
/// `cpv.a(Lccx;)Lcvo;` (the PillarBlock override of `Block.getPlacementState`) is SHA-256
/// `505f105bf16cc2bc18ea0f4d4656e131356b978117a1f9a75c64d95d818982ee`.
/// Official Yarn 1.19.2+build.28 maps the override to
/// `Block.getPlacementState(ItemPlacementContext)`; its body reads
/// `PillarBlock.AXIS`, then `ItemUsageContext.getSide().getAxis()`, and writes that
/// value with `BlockState.with`.
const PINNED_PILLAR_BLOCK_PATHS: &[&str] = &[
    "acacia_log",
    "acacia_wood",
    "basalt",
    "birch_log",
    "birch_wood",
    "bone_block",
    "crimson_hyphae",
    "crimson_stem",
    "dark_oak_log",
    "dark_oak_wood",
    "deepslate",
    "jungle_log",
    "jungle_wood",
    "mangrove_log",
    "mangrove_wood",
    "muddy_mangrove_roots",
    "oak_log",
    "oak_wood",
    "ochre_froglight",
    "pearlescent_froglight",
    "polished_basalt",
    "purpur_pillar",
    "quartz_pillar",
    "spruce_log",
    "spruce_wood",
    "stripped_acacia_log",
    "stripped_acacia_wood",
    "stripped_birch_log",
    "stripped_birch_wood",
    "stripped_crimson_hyphae",
    "stripped_crimson_stem",
    "stripped_dark_oak_log",
    "stripped_dark_oak_wood",
    "stripped_jungle_log",
    "stripped_jungle_wood",
    "stripped_mangrove_log",
    "stripped_mangrove_wood",
    "stripped_oak_log",
    "stripped_oak_wood",
    "stripped_spruce_log",
    "stripped_spruce_wood",
    "stripped_warped_hyphae",
    "stripped_warped_stem",
    "verdant_froglight",
    "warped_hyphae",
    "warped_stem",
];

pub(crate) fn is_pinned_pillar_identity(block_id: &NamespacedId) -> bool {
    block_id.namespace() == "minecraft" && PINNED_PILLAR_BLOCK_PATHS.contains(&block_id.path())
}

/// Returns false only for the deliberate generic-placement fallback. A registered PillarBlock
/// behavior must be exactly one complete axis reducer; this class has no source-proven lifecycle
/// behavior beyond getPlacementState in the selected slice.
fn validate_pinned_pillar_placement_handler(
    definition: &BlockStateDefinition,
) -> Result<bool, String> {
    let handler = &definition.capabilities.behavior;
    if matches!(handler, BlockBehaviorHandler::Unclassified) {
        return Ok(false);
    }

    if !handler.is_registerable() || handler.has_blocker() {
        return Err(format!(
            "{} has an incomplete or blocked PillarBlock placement handler",
            definition.block_id
        ));
    }

    let (axis_property, allowed_axes) = match handler {
        BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property,
            allowed_axes,
        } => (axis_property.as_str(), allowed_axes),
        BlockBehaviorHandler::Composite { handlers } if handlers.len() == 1 => {
            match &handlers[0] {
                BlockBehaviorHandler::AxisOrientedPlacement {
                    axis_property,
                    allowed_axes,
                } => (axis_property.as_str(), allowed_axes),
                _ => {
                    return Err(format!(
                        "{} PillarBlock composite must contain only one axis placement reducer",
                        definition.block_id
                    ));
                }
            }
        }
        _ => {
            return Err(format!(
                "{} requires one source-equivalent PillarBlock axis placement reducer",
                definition.block_id
            ));
        }
    };

    let expected_axes = ["x", "y", "z"]
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    if axis_property != "axis" || allowed_axes != &expected_axes {
        return Err(format!(
            "{} PillarBlock placement must reduce the complete axis property",
            definition.block_id
        ));
    }

    if definition.properties.len() != 1 {
        return Err(format!(
            "{} PillarBlock source schema must contain only the axis property",
            definition.block_id
        ));
    }
    let property = definition.properties.get("axis").ok_or_else(|| {
        format!("{} is missing its canonical PillarBlock axis property", definition.block_id)
    })?;
    if property.allowed_values != expected_axes || property.default_value.as_deref() != Some("y") {
        return Err(format!(
            "{} PillarBlock axis schema must be x/y/z with default y",
            definition.block_id
        ));
    }

    Ok(true)
}

/// Collects axis-oriented placement rules from one registered behavior tree.
fn collect_axis_placement_rules<'a>(
    handler: &'a BlockBehaviorHandler,
    output: &mut Vec<(&'a str, &'a BTreeSet<String>)>,
) {
    match handler {
        BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property,
            allowed_axes,
        } => output.push((axis_property, allowed_axes)),
        BlockBehaviorHandler::Composite { handlers } => {
            for child in handlers {
                collect_axis_placement_rules(child, output);
            }
        }
        _ => {}
    }
}

/// Resolves state properties that depend on the exact clicked placement face.
///
/// The handler is read from the destination owner's canonical definition. Unhandled states are
/// canonicalized unchanged; ambiguous composites, unsupported faces, unknown blocks, and invalid
/// properties fail closed before the owner placement transaction begins.
pub fn resolve_block_placement_state(
    state: &BlockStateKey,
    face: BlockFace,
    registry: &BlockStateRegistry,
) -> Result<BlockStateKey, String> {
    let canonical = registry.canonicalize(state)?;
    let definition = registry.definition(&canonical.block_id).ok_or_else(|| {
        format!(
            "placement block '{}' has no registered definition",
            canonical.block_id
        )
    })?;
    if is_pinned_pillar_identity(&canonical.block_id)
        && !validate_pinned_pillar_placement_handler(definition)?
    {
        // The catalogue's Unclassified placement-only fallback remains a generic placeable
        // block; source-derived orientation is intentionally dormant until behavior admission.
        return Ok(canonical);
    }

    let mut rules = Vec::new();
    collect_axis_placement_rules(&definition.capabilities.behavior, &mut rules);

    let (axis_property, allowed_axes) = match rules.as_slice() {
        [] => return Ok(canonical),
        [rule] => *rule,
        _ => {
            return Err(format!(
                "placement behavior for '{}' contains {} axis-oriented reducers; exactly one is supported",
                canonical.block_id,
                rules.len()
            ));
        }
    };

    let axis = match face {
        BlockFace::Down | BlockFace::Up => "y",
        BlockFace::North | BlockFace::South => "z",
        BlockFace::West | BlockFace::East => "x",
    };
    if !allowed_axes.contains(axis) {
        return Err(format!(
            "placement face {face:?} selects axis '{axis}', which '{}' does not allow",
            canonical.block_id
        ));
    }
    let property = definition.properties.get(axis_property).ok_or_else(|| {
        format!(
            "placement block '{}' is missing axis property definition '{axis_property}'",
            canonical.block_id
        )
    })?;
    if !property.allowed_values.contains(axis) {
        return Err(format!(
            "placement block '{}' axis property '{axis_property}' does not permit '{axis}'",
            canonical.block_id
        ));
    }

    let mut properties = canonical.properties;
    properties.insert(axis_property.to_owned(), axis.to_owned());
    let oriented = BlockStateKey::new(canonical.block_id, properties)?;
    registry.canonicalize(&oriented)
}


/// Horizontal player orientation read by GlazedTerracottaBlock at placement time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockPlacementFacing {
    North,
    East,
    South,
    West,
}

impl BlockPlacementFacing {
    fn opposite(self) -> &'static str {
        match self {
            Self::North => "south",
            Self::East => "west",
            Self::South => "north",
            Self::West => "east",
        }
    }
}

/// The source method's input is part of the placement contract: Minecraft's
/// ShulkerBoxBlock reads the clicked side, while GlazedTerracottaBlock reads
/// horizontal player facing. These variants are intentionally not coercible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockFacingPlacementContext {
    ClickedFace(BlockFace),
    PlayerFacing(BlockPlacementFacing),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PinnedFacingPlacementTransform {
    ClickedFace,
    OppositePlayerFacing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PinnedFacingPlacementRule {
    block_path: &'static str,
    transform: PinnedFacingPlacementTransform,
}

// Exact registration-identity table from the pinned 1.19.2 registry artifact.
// Each row is keyed by the registered ID; source family or properties never
// imply membership in this table.
const PINNED_FACING_PLACEMENT_RULES: &[PinnedFacingPlacementRule] = &[
    PinnedFacingPlacementRule {\n        block_path: "black_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "blue_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "brown_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "cyan_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "gray_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "green_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "light_blue_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "light_gray_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "lime_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "magenta_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "orange_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "pink_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "purple_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "red_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "white_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "yellow_shulker_box",\n        transform: PinnedFacingPlacementTransform::ClickedFace,\n    },
    PinnedFacingPlacementRule {\n        block_path: "black_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "blue_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "brown_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "cyan_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "gray_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "green_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "light_blue_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "light_gray_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "lime_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "magenta_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "orange_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "pink_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "purple_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "red_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "white_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
    PinnedFacingPlacementRule {\n        block_path: "yellow_glazed_terracotta",\n        transform: PinnedFacingPlacementTransform::OppositePlayerFacing,\n    },
];

fn pinned_facing_placement_rule(block_id: &NamespacedId) -> Option<PinnedFacingPlacementRule> {
    if block_id.namespace() != "minecraft" {
        return None;
    }
    PINNED_FACING_PLACEMENT_RULES
        .iter()
        .copied()
        .find(|rule| rule.block_path == block_id.path())
}

pub(crate) fn is_pinned_shulker_box_identity(block_id: &NamespacedId) -> bool {
    pinned_facing_placement_rule(block_id).is_some_and(|rule| {
        rule.transform == PinnedFacingPlacementTransform::ClickedFace
    })
}

pub(crate) fn is_pinned_glazed_terracotta_identity(block_id: &NamespacedId) -> bool {
    pinned_facing_placement_rule(block_id).is_some_and(|rule| {
        rule.transform == PinnedFacingPlacementTransform::OppositePlayerFacing
    })
}

/// Resolve the pinned single-property horizontal/vertical facing placement family.
///
/// Minecraft 1.19.2 source proof:
/// - ShulkerBoxBlock class cqj, SHA-256
///   e44b9a7e0fd5df5bd8ee6053581057e925d680468d3d4181c548289faffdc12a;
///   method cqj#a(Lccx;)Lcvo;, 18 code bytes / 8 instructions, SHA-256
///   f125505a7cdbff4a0d6ae981d8bdbfa80ccd355810721757950ed5df6a68b556.
///   It reads ShulkerBoxBlock.FACING, ItemUsageContext.getSide(), then
///   writes that Direction to the state.
/// - GlazedTerracottaBlock class cms, SHA-256
///   89d7ec446351f2f35ad595d8836aaa29d59ae7d4e0309fd79ee218fe77e846b2;
///   method cms#a(Lccx;)Lcvo;, 21 code bytes / 9 instructions, SHA-256
///   d351c08211de5dc4ba0021d6759b4e6a4344f070df24510a44613dac1783809e.
///   It reads HorizontalFacingBlock.FACING, getPlayerFacing(),
///   Direction.getOpposite(), then writes the result.
///
/// The classes have additional block-entity, use, comparator, event, and
/// piston methods. None are implemented or admitted here. Only the verified
/// placement-state write is represented by the rule table below.
///
/// Current unresolved catalogue loading still supplies an empty-property
/// Unclassified full-cube fallback for these identities. That fallback remains
/// unchanged. This reducer activates only when a coordinator-provided runtime
/// definition has exactly the canonical single facing property and remains
/// Unclassified; it never fabricates schema or changes any admission gate.
pub fn resolve_pinned_facing_placement_state(
    state: &BlockStateKey,
    context: BlockFacingPlacementContext,
    registry: &BlockStateRegistry,
) -> Result<BlockStateKey, String> {
    let canonical = registry.canonicalize(state)?;
    let Some(rule) = pinned_facing_placement_rule(&canonical.block_id) else {
        return Ok(canonical);
    };

    let definition = registry
        .definition(&canonical.block_id)
        .ok_or_else(|| {
            format!(
                "pinned facing placement '{}' has no registered definition",
                canonical.block_id
            )
        })?;
    if !matches!(
        &definition.capabilities.behavior,
        BlockBehaviorHandler::Unclassified
    ) {
        return Err(format!(
            "{} facing placement fallback must remain Unclassified",
            canonical.block_id
        ));
    }

    // The live production loader installs an empty-property fallback for these
    // unresolved rows. Keep that fallback inert instead of inferring properties.
    if definition.properties.is_empty() {
        return Ok(canonical);
    }
    if definition.properties.len() != 1 {
        return Err(format!(
            "{} facing source schema must contain only the facing property",
            canonical.block_id
        ));
    }

    let (expected_facings, expected_default) = match rule.transform {
        PinnedFacingPlacementTransform::ClickedFace => (
            BTreeSet::from([
                "down".to_owned(),
                "east".to_owned(),
                "north".to_owned(),
                "south".to_owned(),
                "up".to_owned(),
                "west".to_owned(),
            ]),
            "up",
        ),
        PinnedFacingPlacementTransform::OppositePlayerFacing => (
            BTreeSet::from([
                "east".to_owned(),
                "north".to_owned(),
                "south".to_owned(),
                "west".to_owned(),
            ]),
            "north",
        ),
    };
    let facing = definition.properties.get("facing").ok_or_else(|| {
        format!(
            "{} facing source schema is missing facing",
            canonical.block_id
        )
    })?;
    if facing.allowed_values != expected_facings
        || facing.default_value.as_deref() != Some(expected_default)
    {
        return Err(format!(
            "{} facing source schema does not match the pinned family domain/default",
            canonical.block_id
        ));
    }

    let facing_value = match (rule.transform, context) {
        (
            PinnedFacingPlacementTransform::ClickedFace,
            BlockFacingPlacementContext::ClickedFace(face),
        ) => match face {
            BlockFace::Down => "down",
            BlockFace::Up => "up",
            BlockFace::North => "north",
            BlockFace::South => "south",
            BlockFace::West => "west",
            BlockFace::East => "east",
        },
        (
            PinnedFacingPlacementTransform::OppositePlayerFacing,
            BlockFacingPlacementContext::PlayerFacing(player_facing),
        ) => player_facing.opposite(),
        (PinnedFacingPlacementTransform::ClickedFace, _) => {
            return Err(format!(
                "{} placement source requires the clicked block face",
                canonical.block_id
            ));
        }
        (PinnedFacingPlacementTransform::OppositePlayerFacing, _) => {
            return Err(format!(
                "{} placement source requires horizontal player facing",
                canonical.block_id
            ));
        }
    };

    let oriented = BlockStateKey::new(
        canonical.block_id,
        [("facing".to_owned(), facing_value.to_owned())],
    )?;
    registry.canonicalize(&oriented)
}

/// ShulkerBoxBlock convenience entry point: its source method consumes getSide().
pub fn resolve_shulker_box_placement_state(
    state: &BlockStateKey,
    clicked_face: BlockFace,
    registry: &BlockStateRegistry,
) -> Result<BlockStateKey, String> {
    resolve_pinned_facing_placement_state(
        state,
        BlockFacingPlacementContext::ClickedFace(clicked_face),
        registry,
    )
}

/// GlazedTerracottaBlock convenience entry point: its source method consumes
/// opposite(getPlayerFacing()), not the clicked block face.
pub fn resolve_glazed_terracotta_placement_state(
    state: &BlockStateKey,
    player_facing: BlockPlacementFacing,
    registry: &BlockStateRegistry,
) -> Result<BlockStateKey, String> {
    resolve_pinned_facing_placement_state(
        state,
        BlockFacingPlacementContext::PlayerFacing(player_facing),
        registry,
    )
}

/// Evaluate a data-driven handler against one immutable owner snapshot. Returned writes are
/// proposals only; the owner must validate the expected state and commit them transactionally.
pub fn evaluate_block_behavior(
    handler: &BlockBehaviorHandler,
    input: &BlockBehaviorInput,
) -> Result<Vec<BlockBehaviorWrite>, String> {
    match handler {
        BlockBehaviorHandler::Static | BlockBehaviorHandler::AxisOrientedPlacement { .. } => {
            Ok(Vec::new())
        }
        BlockBehaviorHandler::Unclassified => {
            Err("block behavior is unclassified and cannot execute".to_owned())
        }
        BlockBehaviorHandler::Gravity {
            maximum_fall_distance,
        } => evaluate_gravity(*maximum_fall_distance, input),
        BlockBehaviorHandler::SpreadableSurface {
            reversion_block_id,
            spread_light_threshold,
            revert_light_threshold,
            cover_opacity_threshold,
            attempts_per_tick,
            ..
        } => evaluate_spreadable_surface(
            reversion_block_id,
            *spread_light_threshold,
            *revert_light_threshold,
            *cover_opacity_threshold,
            *attempts_per_tick,
            input,
        ),
        BlockBehaviorHandler::LeafDistanceDecay {
            distance_property,
            persistent_property,
            maximum_distance,
        } => evaluate_leaf_distance(
            distance_property,
            persistent_property,
            *maximum_distance,
            input,
        ),
        BlockBehaviorHandler::PlantSupport { .. } => evaluate_plant_support(input),
        BlockBehaviorHandler::CropGrowth {
            age_property,
            maximum_age,
            minimum_light,
            ..
        } => evaluate_crop_growth(age_property, *maximum_age, *minimum_light, input),
        BlockBehaviorHandler::SpongeWaterAbsorption => evaluate_sponge_water_absorption(input),
        BlockBehaviorHandler::Composite { handlers } => {
            let mut writes = Vec::new();
            for handler in handlers {
                writes.extend(evaluate_block_behavior(handler, input)?);
            }
            Ok(writes)
        }
        BlockBehaviorHandler::Blocked { dependencies } => Err(format!(
            "block behavior is blocked by: {}",
            dependencies.join("; ")
        )),
        BlockBehaviorHandler::Unsupported { reason } => {
            Err(format!("block behavior is unsupported: {reason}"))
        }
    }
}

fn evaluate_gravity(
    maximum_fall_distance: u32,
    input: &BlockBehaviorInput,
) -> Result<Vec<BlockBehaviorWrite>, String> {
    if input.trigger != BlockBehaviorTrigger::ScheduledTick {
        return Ok(Vec::new());
    }
    let Some(below) = &input.below else {
        return Ok(Vec::new());
    };
    let expected_below_y = input
        .position
        .y
        .checked_sub(1)
        .ok_or_else(|| "gravity source position has no representable block below".to_owned())?;
    let expected_below = BlockPosition {
        x: input.position.x,
        y: expected_below_y,
        z: input.position.z,
    };
    if below.position != expected_below {
        return Err(
            "gravity sample does not identify the directly adjacent block below".to_owned(),
        );
    }
    if !below.loaded || !below.replaceable {
        return Ok(Vec::new());
    }
    let fall_distance = input
        .fall_distance
        .ok_or_else(|| "gravity evaluation is missing its fall-distance sample".to_owned())?;
    if fall_distance > maximum_fall_distance {
        return Ok(Vec::new());
    }
    Ok(vec![
        BlockBehaviorWrite::new(
            input.position,
            input.state.clone(),
            input.air_state.clone(),
            input.trigger,
        ),
        BlockBehaviorWrite::new(
            below.position,
            below.state.clone(),
            input.state.clone(),
            input.trigger,
        ),
    ])
}

fn evaluate_spreadable_surface(
    reversion_block_id: &NamespacedId,
    spread_light_threshold: u8,
    revert_light_threshold: u8,
    cover_opacity_threshold: u8,
    attempts_per_tick: u8,
    input: &BlockBehaviorInput,
) -> Result<Vec<BlockBehaviorWrite>, String> {
    if input.trigger != BlockBehaviorTrigger::RandomTick {
        return Ok(Vec::new());
    }
    if input.grass_targets.len() > usize::from(attempts_per_tick) {
        return Err("spreadable-surface candidates exceed the source attempt count".to_owned());
    }
    let light = input
        .above_light
        .ok_or_else(|| "spreadable-surface tick is missing above-light sample".to_owned())?;
    let opacity = input
        .above_opacity
        .ok_or_else(|| "spreadable-surface tick is missing above-opacity sample".to_owned())?;

    if light < revert_light_threshold && opacity > cover_opacity_threshold {
        let next = input
            .reversion_state
            .as_ref()
            .filter(|state| &state.block_id == reversion_block_id)
            .ok_or_else(|| "spreadable-surface tick has no canonical reversion state".to_owned())?;
        return Ok(vec![BlockBehaviorWrite::new(
            input.position,
            input.state.clone(),
            next.clone(),
            input.trigger,
        )]);
    }
    if light < spread_light_threshold {
        return Ok(Vec::new());
    }
    let spread_state = input
        .spread_state
        .as_ref()
        .ok_or_else(|| "spreadable-surface tick has no canonical spread state".to_owned())?;
    Ok(input
        .grass_targets
        .iter()
        .filter(|target| {
            target.state.block_id == *reversion_block_id
                && target.light_above >= spread_light_threshold
                && target.opacity_above <= cover_opacity_threshold
        })
        .map(|target| {
            BlockBehaviorWrite::new(
                target.position,
                target.state.clone(),
                spread_state.clone(),
                input.trigger,
            )
        })
        .collect())
}

fn evaluate_leaf_distance(
    distance_property: &str,
    persistent_property: &str,
    maximum_distance: u8,
    input: &BlockBehaviorInput,
) -> Result<Vec<BlockBehaviorWrite>, String> {
    let persistent = parse_bool_property(&input.state, persistent_property)?;
    let distance = parse_u8_property(&input.state, distance_property)?;
    match input.trigger {
        BlockBehaviorTrigger::NeighborUpdate => {
            let target = input
                .leaf_neighbor_distances
                .iter()
                .flatten()
                .filter(|neighbor| **neighbor < maximum_distance)
                .map(|neighbor| *neighbor + 1)
                .min()
                .unwrap_or(maximum_distance)
                .min(maximum_distance);
            if target != distance {
                let next = with_property(&input.state, distance_property, target.to_string())?;
                Ok(vec![BlockBehaviorWrite::new(
                    input.position,
                    input.state.clone(),
                    next,
                    input.trigger,
                )])
            } else {
                Ok(Vec::new())
            }
        }
        BlockBehaviorTrigger::RandomTick if !persistent && distance == maximum_distance => {
            Ok(vec![BlockBehaviorWrite::new(
                input.position,
                input.state.clone(),
                input.air_state.clone(),
                input.trigger,
            )])
        }
        _ => Ok(Vec::new()),
    }
}

fn evaluate_plant_support(input: &BlockBehaviorInput) -> Result<Vec<BlockBehaviorWrite>, String> {
    if !matches!(
        input.trigger,
        BlockBehaviorTrigger::Placement | BlockBehaviorTrigger::NeighborUpdate
    ) {
        return Ok(Vec::new());
    }
    match input.support_satisfied {
        Some(false) => Ok(vec![BlockBehaviorWrite::new(
            input.position,
            input.state.clone(),
            input.air_state.clone(),
            input.trigger,
        )]),
        Some(true) => Ok(Vec::new()),
        None => Err("plant support evaluation is missing its source support result".to_owned()),
    }
}

fn evaluate_crop_growth(
    age_property: &str,
    maximum_age: u8,
    minimum_light: u8,
    input: &BlockBehaviorInput,
) -> Result<Vec<BlockBehaviorWrite>, String> {
    if input.trigger != BlockBehaviorTrigger::RandomTick {
        return Ok(Vec::new());
    }
    let light = input
        .light_level
        .ok_or_else(|| "crop random tick is missing its light sample".to_owned())?;
    let soil_satisfied = input
        .soil_satisfied
        .ok_or_else(|| "crop random tick is missing its soil result".to_owned())?;
    let growth_gate = input
        .source_growth_gate_passed
        .ok_or_else(|| "crop random tick is missing its source growth gate".to_owned())?;
    if !soil_satisfied || !growth_gate || light < minimum_light {
        return Ok(Vec::new());
    }
    let age = parse_u8_property(&input.state, age_property)?;
    if age >= maximum_age {
        return Ok(Vec::new());
    }
    let next = with_property(&input.state, age_property, (age + 1).to_string())?;
    Ok(vec![BlockBehaviorWrite::new(
        input.position,
        input.state.clone(),
        next,
        input.trigger,
    )])
}

/// Evaluates the source-defined 1.19.2 SpongeBlock water search.
///
/// Mojmap source is pinned at
/// pomidorka1515/64bit-1.19.2@19eca982e3f326c1e920341b50da289add8d686e,
/// SpongeBlock.java blob dd32d36df26d96b2547f2e3429d10d7c3ee781d2. Its lifecycle
/// and named-method mapping is cross-checked against Fabric Yarn 1.19.2+build.28.
/// Direction.values() order is DOWN, UP, NORTH, SOUTH, WEST, EAST.
fn evaluate_sponge_water_absorption(
    input: &BlockBehaviorInput,
) -> Result<Vec<BlockBehaviorWrite>, String> {
    if !matches!(
        input.trigger,
        BlockBehaviorTrigger::Placement | BlockBehaviorTrigger::NeighborUpdate
    ) {
        return Ok(Vec::new());
    }

    let sponge_id = NamespacedId::parse("minecraft:sponge")?;
    if input.state.block_id != sponge_id {
        return Err(format!(
            "SpongeWaterAbsorption received '{}', expected minecraft:sponge",
            input.state.block_id
        ));
    }
    if input.trigger == BlockBehaviorTrigger::Placement {
        let previous = input.previous_state.as_ref().ok_or_else(|| {
            "SpongeBlock placement is missing its previous state".to_owned()
        })?;
        if previous.block_id == sponge_id {
            return Ok(Vec::new());
        }
    }

    const MAX_DEPTH: u8 = 6;
    const MAX_COUNT: usize = 64;
    const DIRECTIONS: [(i64, i32, i64); 6] = [
        (0, -1, 0), // DOWN
        (0, 1, 0),  // UP
        (0, 0, -1), // NORTH
        (0, 0, 1),  // SOUTH
        (-1, 0, 0), // WEST
        (1, 0, 0),  // EAST
    ];

    // Own the bounded samples in a lookup map. The source BFS reads every six-neighbor
    // position for every dequeued water node; absent interior data is not equivalent to air.
    let mut samples = BTreeMap::<PositionKey, SpongeNeighborSampleValue>::new();
    for sample in &input.sponge_neighbor_samples {
        if samples
            .insert(position_key(sample.position), sample.value.clone())
            .is_some()
        {
            return Err(format!(
                "SpongeBlock neighborhood repeats sample {:?}",
                sample.position
            ));
        }
    }

    let mut queue = VecDeque::from([(input.position, 0_u8)]);
    let mut absorbed_positions = BTreeSet::<PositionKey>::new();
    let mut writes = Vec::new();
    let mut absorbed_count = 0_usize;

    while let Some((current, depth)) = queue.pop_front() {
        for (dx, dy, dz) in DIRECTIONS {
            let neighbor = BlockPosition {
                x: current.x.checked_add(dx).ok_or_else(|| {
                    format!("SpongeBlock search X coordinate overflows at {current:?}")
                })?,
                y: current.y.checked_add(dy).ok_or_else(|| {
                    format!("SpongeBlock search Y coordinate overflows at {current:?}")
                })?,
                z: current.z.checked_add(dz).ok_or_else(|| {
                    format!("SpongeBlock search Z coordinate overflows at {current:?}")
                })?,
            };
            if neighbor == input.position {
                continue;
            }
            let key = position_key(neighbor);
            if absorbed_positions.contains(&key) {
                continue;
            }
            let sample = samples.get(&key).ok_or_else(|| {
                format!("SpongeBlock search is missing neighbor sample at {neighbor:?}")
            })?;

            match sample {
                SpongeNeighborSampleValue::OutsideDimension => continue,
                SpongeNeighborSampleValue::Unavailable => {
                    return Err(format!(
                        "SpongeBlock search reached unavailable interior cell {neighbor:?}"
                    ));
                }
                SpongeNeighborSampleValue::Loaded { .. } => {}
            }

            let SpongeNeighborSampleValue::Loaded {
                state,
                fluid_is_water,
                bucket_pickup_replacement,
                liquid_block,
                water_plant,
            } = sample else {
                unreachable!("loaded sample was checked above");
            };
            if !fluid_is_water {
                continue;
            }

            // Vanilla tries BucketPickup first, then LiquidBlock, then water-plant material.
            let replacement = if let Some(picked_up) = bucket_pickup_replacement {
                if picked_up == state {
                    return Err(format!(
                        "SpongeBlock BucketPickup at {neighbor:?} succeeded without changing state"
                    ));
                }
                Some(picked_up.clone())
            } else if *liquid_block {
                Some(input.air_state.clone())
            } else if *water_plant {
                // dropResources() is a source side effect not representable by the current
                // BlockBehaviorWrite/owner-ledger transaction. Reject the entire proposal.
                return Err(format!(
                    "SpongeBlock water-plant removal at {neighbor:?} requires dropResources effects"
                ));
            } else {
                None
            };

            let Some(replacement) = replacement else {
                continue;
            };
            if !absorbed_positions.insert(key) {
                continue;
            }
            writes.push(BlockBehaviorWrite::new(
                neighbor,
                state.clone(),
                replacement,
                input.trigger,
            ));
            absorbed_count += 1;
            if depth < MAX_DEPTH {
                queue.push_back((neighbor, depth + 1));
            }
        }

        // Vanilla checks i > 64 after all six neighbors for the current queued node. Do
        // not clamp at 64: a complete node may increase the total beyond that threshold.
        if absorbed_count > MAX_COUNT {
            break;
        }
    }

    if absorbed_count > 0 {
        writes.push(BlockBehaviorWrite::new(
            input.position,
            input.state.clone(),
            BlockStateKey::simple("minecraft:wet_sponge")?,
            input.trigger,
        ));
    }
    Ok(writes)
}

fn parse_bool_property(state: &BlockStateKey, name: &str) -> Result<bool, String> {
    match state.property(name) {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(value) => Err(format!(
            "state property '{name}' has invalid boolean value '{value}'"
        )),
        None => Err(format!("state is missing required property '{name}'")),
    }
}

fn parse_u8_property(state: &BlockStateKey, name: &str) -> Result<u8, String> {
    state
        .property(name)
        .ok_or_else(|| format!("state is missing required property '{name}'"))?
        .parse::<u8>()
        .map_err(|_| format!("state property '{name}' is not a valid u8"))
}

fn with_property(
    state: &BlockStateKey,
    name: &str,
    value: String,
) -> Result<BlockStateKey, String> {
    let mut properties = state.properties.clone();
    properties.insert(name.to_owned(), value);
    BlockStateKey::new(state.block_id.clone(), properties)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockLightBounds {
    pub min: BlockPosition,
    pub max_exclusive: BlockPosition,
}

impl BlockLightBounds {
    pub fn new(min: BlockPosition, max_exclusive: BlockPosition) -> Result<Self, String> {
        let bounds = Self { min, max_exclusive };
        bounds.volume()?;
        Ok(bounds)
    }

    pub fn contains(&self, position: BlockPosition) -> bool {
        position.x >= self.min.x
            && position.x < self.max_exclusive.x
            && position.y >= self.min.y
            && position.y < self.max_exclusive.y
            && position.z >= self.min.z
            && position.z < self.max_exclusive.z
    }

    fn volume(&self) -> Result<u64, String> {
        let dx = self
            .max_exclusive
            .x
            .checked_sub(self.min.x)
            .ok_or_else(|| "block-light X bounds overflow".to_owned())?;
        let dy = i64::from(self.max_exclusive.y) - i64::from(self.min.y);
        let dz = self
            .max_exclusive
            .z
            .checked_sub(self.min.z)
            .ok_or_else(|| "block-light Z bounds overflow".to_owned())?;
        if dx <= 0 || dy <= 0 || dz <= 0 {
            return Err("block-light bounds must be non-empty on every axis".to_owned());
        }
        let volume = (dx as u64)
            .checked_mul(dy as u64)
            .and_then(|value| value.checked_mul(dz as u64))
            .ok_or_else(|| "block-light bounds volume overflows".to_owned())?;
        if volume > MAX_LIGHT_REBUILD_CELLS {
            return Err(format!(
                "block-light rebuild exceeds the {MAX_LIGHT_REBUILD_CELLS}-cell limit"
            ));
        }
        Ok(volume)
    }
}

/// Deterministic block-light field for one bounded loaded snapshot. Rebuild after emitter edits so
/// removed sources cannot leave stale propagated light. Sky light is handled separately.
#[derive(Clone, Debug, Default)]
pub struct BlockLightField {
    levels: BTreeMap<PositionKey, u8>,
}

impl BlockLightField {
    pub fn rebuild<F>(
        registry: &BlockStateRegistry,
        bounds: BlockLightBounds,
        mut sample: F,
    ) -> Result<Self, String>
    where
        F: FnMut(BlockPosition) -> Option<BlockStateKey>,
    {
        bounds.volume()?;
        let mut states = BTreeMap::<PositionKey, BlockStateKey>::new();
        let mut field = Self::default();
        let mut queue = VecDeque::new();

        for y in bounds.min.y..bounds.max_exclusive.y {
            for z in bounds.min.z..bounds.max_exclusive.z {
                for x in bounds.min.x..bounds.max_exclusive.x {
                    let position = BlockPosition { x, y, z };
                    let Some(state) = sample(position) else {
                        // Unknown/unloaded cells are not silently treated as air.
                        continue;
                    };
                    let state = registry.canonicalize(&state)?;
                    let definition = registry
                        .definition(&state.block_id)
                        .expect("canonicalize ensures a registered definition exists");
                    let light = definition.capabilities.light;
                    states.insert(position_key(position), state);
                    if light.emitted > 0 {
                        field.levels.insert(position_key(position), light.emitted);
                        queue.push_back(position);
                    }
                }
            }
        }

        while let Some(position) = queue.pop_front() {
            let current_level = field.levels[&position_key(position)];
            if current_level <= 1 {
                continue;
            }
            for neighbor in adjacent_positions(position) {
                if !bounds.contains(neighbor) {
                    continue;
                }
                let key = position_key(neighbor);
                let Some(state) = states.get(&key) else {
                    continue;
                };
                let definition = registry
                    .definition(&state.block_id)
                    .expect("sampled states were canonicalized");
                let opacity = definition.capabilities.light.filter;
                if opacity >= 15 {
                    continue;
                }
                let next_level = current_level.saturating_sub(opacity.max(1));
                if next_level > field.levels.get(&key).copied().unwrap_or(0) {
                    field.levels.insert(key, next_level);
                    queue.push_back(neighbor);
                }
            }
        }
        Ok(field)
    }

    pub fn light_at(&self, position: BlockPosition) -> u8 {
        self.levels
            .get(&position_key(position))
            .copied()
            .unwrap_or(0)
    }

    pub fn levels(&self) -> impl Iterator<Item = ((i64, i32, i64), u8)> + '_ {
        self.levels
            .iter()
            .map(|(position, level)| (*position, *level))
    }
}

fn adjacent_positions(position: BlockPosition) -> [BlockPosition; 6] {
    [
        BlockPosition {
            x: position.x.saturating_sub(1),
            ..position
        },
        BlockPosition {
            x: position.x.saturating_add(1),
            ..position
        },
        BlockPosition {
            y: position.y.saturating_sub(1),
            ..position
        },
        BlockPosition {
            y: position.y.saturating_add(1),
            ..position
        },
        BlockPosition {
            z: position.z.saturating_sub(1),
            ..position
        },
        BlockPosition {
            z: position.z.saturating_add(1),
            ..position
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::voxel::{
        BlockCapabilities, BlockStateDefinition, CollisionShape, ModelGeometry, RenderClass,
    };

    fn state(id: &str) -> BlockStateKey {
        BlockStateKey::simple(id).unwrap()
    }

    fn light_registry() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        registry
            .register(BlockStateDefinition::full_cube("test:solid").unwrap())
            .unwrap();

        let mut transparent = BlockCapabilities::full_cube();
        transparent.light.filter = 0;
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:transparent").unwrap(),
                properties: BTreeMap::new(),
                capabilities: transparent,
            })
            .unwrap();

        let mut torch = BlockCapabilities::full_cube();
        torch.collision = CollisionShape::None;
        torch.render_class = RenderClass::NonRendered;
        torch.model.geometry = ModelGeometry::Invisible;
        torch.light = BlockLightProperties {
            emitted: 14,
            filter: 0,
        };
        registry
            .register(BlockStateDefinition {
                block_id: NamespacedId::parse("test:torch").unwrap(),
                properties: BTreeMap::new(),
                capabilities: torch,
            })
            .unwrap();
        registry
    }

    #[test]
    fn light_field_propagates_and_rebuild_removes_deleted_emitters() {
        let registry = light_registry();
        let bounds = BlockLightBounds::new(
            BlockPosition { x: 0, y: 0, z: 0 },
            BlockPosition { x: 5, y: 1, z: 1 },
        )
        .unwrap();
        let lit = BlockLightField::rebuild(&registry, bounds, |position| {
            if position.x == 0 {
                Some(state("test:torch"))
            } else {
                Some(state("test:transparent"))
            }
        })
        .unwrap();
        assert_eq!(lit.light_at(BlockPosition { x: 0, y: 0, z: 0 }), 14);
        assert_eq!(lit.light_at(BlockPosition { x: 1, y: 0, z: 0 }), 13);
        assert_eq!(lit.light_at(BlockPosition { x: 4, y: 0, z: 0 }), 10);

        let dark = BlockLightField::rebuild(&registry, bounds, |_| Some(state("test:transparent")))
            .unwrap();
        assert_eq!(dark.light_at(BlockPosition { x: 1, y: 0, z: 0 }), 0);
    }

    #[test]
    fn leaf_distance_decay_supports_neighbor_and_random_tick_triggers() {
        let handler = BlockBehaviorHandler::LeafDistanceDecay {
            distance_property: "distance".to_owned(),
            persistent_property: "persistent".to_owned(),
            maximum_distance: 7,
        };
        assert!(handler.supports_trigger(BlockBehaviorTrigger::NeighborUpdate));
        assert!(handler.supports_trigger(BlockBehaviorTrigger::RandomTick));
        assert!(!handler.supports_trigger(BlockBehaviorTrigger::ScheduledTick));
    }

    #[test]
    fn gravity_waits_for_loaded_replaceable_destination_and_emits_atomic_move() {
        let handler = BlockBehaviorHandler::Gravity {
            maximum_fall_distance: 512,
        };
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::ScheduledTick,
            BlockPosition { x: 0, y: 2, z: 0 },
            state("minecraft:sand"),
        );
        input.fall_distance = Some(0);
        input.below = Some(BlockBehaviorNeighbor {
            position: BlockPosition { x: 0, y: 1, z: 0 },
            state: BlockStateKey::air(),
            loaded: false,
            replaceable: true,
        });
        assert!(
            evaluate_block_behavior(&handler, &input)
                .unwrap()
                .is_empty()
        );
        input.below.as_mut().unwrap().loaded = true;
        assert_eq!(evaluate_block_behavior(&handler, &input).unwrap().len(), 2);
    }

    #[test]
    fn gravity_requires_measured_fall_distance_and_enforces_its_limit() {
        let handler = BlockBehaviorHandler::Gravity {
            maximum_fall_distance: 512,
        };
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::ScheduledTick,
            BlockPosition { x: 0, y: 2, z: 0 },
            state("minecraft:sand"),
        );
        input.below = Some(BlockBehaviorNeighbor {
            position: BlockPosition { x: 0, y: 1, z: 0 },
            state: BlockStateKey::air(),
            loaded: true,
            replaceable: true,
        });

        let missing = evaluate_block_behavior(&handler, &input).unwrap_err();
        assert!(missing.contains("fall-distance sample"));

        input.fall_distance = Some(513);
        assert!(
            evaluate_block_behavior(&handler, &input)
                .unwrap()
                .is_empty()
        );

        input.fall_distance = Some(512);
        assert_eq!(evaluate_block_behavior(&handler, &input).unwrap().len(), 2);
    }

    #[test]
    fn gravity_rejects_a_nonadjacent_below_sample() {
        let handler = BlockBehaviorHandler::Gravity {
            maximum_fall_distance: 512,
        };
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::ScheduledTick,
            BlockPosition { x: 0, y: 2, z: 0 },
            state("minecraft:sand"),
        );
        input.fall_distance = Some(0);
        input.below = Some(BlockBehaviorNeighbor {
            position: BlockPosition { x: 0, y: 0, z: 0 },
            state: BlockStateKey::air(),
            loaded: true,
            replaceable: true,
        });

        let error = evaluate_block_behavior(&handler, &input).unwrap_err();
        assert!(error.contains("directly adjacent block below"));
    }

    #[test]
    fn grass_reversion_and_spread_use_source_light_and_cover_gates() {
        let handler = BlockBehaviorHandler::SpreadableSurface {
            reversion_block_id: NamespacedId::parse("minecraft:dirt").unwrap(),
            snowy_property: Some("snowy".to_owned()),
            spread_light_threshold: 9,
            revert_light_threshold: 4,
            cover_opacity_threshold: 2,
            attempts_per_tick: 4,
        };
        let grass = BlockStateKey::new(
            NamespacedId::parse("minecraft:grass_block").unwrap(),
            [("snowy".to_owned(), "false".to_owned())],
        )
        .unwrap();
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::RandomTick,
            BlockPosition { x: 0, y: 1, z: 0 },
            grass.clone(),
        );
        input.above_light = Some(3);
        input.above_opacity = Some(3);
        input.reversion_state = Some(state("minecraft:dirt"));
        let reverted = evaluate_block_behavior(&handler, &input).unwrap();
        assert!(
            matches!(reverted.as_slice(), [BlockBehaviorWrite { next_state, .. }] if next_state.block_id == NamespacedId::parse("minecraft:dirt").unwrap())
        );

        let mut spread_input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::RandomTick,
            BlockPosition { x: 0, y: 1, z: 0 },
            grass.clone(),
        );
        spread_input.above_light = Some(9);
        spread_input.above_opacity = Some(0);
        spread_input.spread_state = Some(grass);
        spread_input.grass_targets.push(GrassSpreadTarget {
            position: BlockPosition { x: 1, y: 1, z: 0 },
            state: state("minecraft:dirt"),
            light_above: 9,
            opacity_above: 0,
        });
        assert_eq!(
            evaluate_block_behavior(&handler, &spread_input)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn leaf_decay_respects_persistence_and_updates_distance() {
        let handler = BlockBehaviorHandler::LeafDistanceDecay {
            distance_property: "distance".to_owned(),
            persistent_property: "persistent".to_owned(),
            maximum_distance: 7,
        };
        let leaves = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_leaves").unwrap(),
            [
                ("distance".to_owned(), "7".to_owned()),
                ("persistent".to_owned(), "false".to_owned()),
            ],
        )
        .unwrap();
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::RandomTick,
            BlockPosition { x: 0, y: 0, z: 0 },
            leaves,
        );
        assert_eq!(evaluate_block_behavior(&handler, &input).unwrap().len(), 1);

        input.state = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_leaves").unwrap(),
            [
                ("distance".to_owned(), "7".to_owned()),
                ("persistent".to_owned(), "true".to_owned()),
            ],
        )
        .unwrap();
        assert!(
            evaluate_block_behavior(&handler, &input)
                .unwrap()
                .is_empty()
        );

        input.trigger = BlockBehaviorTrigger::NeighborUpdate;
        input.state = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_leaves").unwrap(),
            [
                ("distance".to_owned(), "7".to_owned()),
                ("persistent".to_owned(), "false".to_owned()),
            ],
        )
        .unwrap();
        input.leaf_neighbor_distances = vec![Some(2)];
        let writes = evaluate_block_behavior(&handler, &input).unwrap();
        assert_eq!(writes[0].next_state.property("distance"), Some("3"));

        input.state = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_leaves").unwrap(),
            [
                ("distance".to_owned(), "2".to_owned()),
                ("persistent".to_owned(), "false".to_owned()),
            ],
        )
        .unwrap();
        input.leaf_neighbor_distances = vec![None; 6];
        let writes = evaluate_block_behavior(&handler, &input).unwrap();
        assert_eq!(
            writes[0].next_state.property("distance"),
            Some("7"),
            "distance must increase again when the last supported neighbor disappears"
        );
    }

    #[test]
    fn axis_oriented_placement_resolves_clicked_face_and_preserves_other_state() {
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.behavior = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        let mut definition = BlockStateDefinition {
            block_id: NamespacedId::parse("test:pillar").unwrap(),
            properties: BTreeMap::new(),
            capabilities,
        };
        definition.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        definition.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        let mut registry = BlockStateRegistry::new();
        registry.register(definition).unwrap();

        let selected = BlockStateKey::new(
            NamespacedId::parse("test:pillar").unwrap(),
            [("waterlogged".to_owned(), "true".to_owned())],
        )
        .unwrap();
        let cases = [
            (BlockFace::Down, "y"),
            (BlockFace::Up, "y"),
            (BlockFace::North, "z"),
            (BlockFace::South, "z"),
            (BlockFace::West, "x"),
            (BlockFace::East, "x"),
        ];
        for (face, expected_axis) in cases {
            let placed = resolve_block_placement_state(&selected, face, &registry).unwrap();
            assert_eq!(placed.property("axis"), Some(expected_axis));
            assert_eq!(placed.property("waterlogged"), Some("true"));
        }
    }

    fn pinned_pillar_definition(block_id: &str) -> BlockStateDefinition {
        let mut definition = BlockStateDefinition::full_cube(block_id).unwrap();
        definition.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        definition.capabilities.behavior = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        definition
    }

    #[test]
    fn axis_oriented_placement_resolves_clicked_face_and_preserves_other_state_for_pinned_pillar_cohort() {
        assert_eq!(PINNED_PILLAR_BLOCK_PATHS.len(), 46);
        let mut seen = BTreeSet::new();
        let mut registry = BlockStateRegistry::new();
        for path in PINNED_PILLAR_BLOCK_PATHS {
            assert!(seen.insert(*path), "duplicate pinned PillarBlock path {path}");
            let block_id = format!("minecraft:{path}");
            registry.register(pinned_pillar_definition(&block_id)).unwrap();
        }

        let faces = [
            (BlockFace::Down, "y"),
            (BlockFace::Up, "y"),
            (BlockFace::North, "z"),
            (BlockFace::South, "z"),
            (BlockFace::West, "x"),
            (BlockFace::East, "x"),
        ];
        for path in PINNED_PILLAR_BLOCK_PATHS {
            let block_id = format!("minecraft:{path}");
            let selected = BlockStateKey::simple(&block_id).unwrap();
            for (face, expected_axis) in faces {
                let placed = resolve_block_placement_state(&selected, face, &registry).unwrap();
                assert_eq!(
                    placed.property("axis"),
                    Some(expected_axis),
                    "{block_id} on {face:?}"
                );
            }
        }

        // A non-vanilla fixture verifies preservation of unrelated canonical state. The
        // pinned PillarBlock schema itself consists of only the AXIS property.
        let mut generic_definition =
            BlockStateDefinition::full_cube("test:axis_extension").unwrap();
        generic_definition.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        generic_definition.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        generic_definition.capabilities.behavior = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        let mut generic_registry = BlockStateRegistry::new();
        generic_registry.register(generic_definition).unwrap();
        let selected_with_waterlogged = BlockStateKey::new(
            NamespacedId::parse("test:axis_extension").unwrap(),
            [("waterlogged".to_owned(), "true".to_owned())],
        )
        .unwrap();
        for (face, expected_axis) in faces {
            let placed = resolve_block_placement_state(
                &selected_with_waterlogged,
                face,
                &generic_registry,
            )
            .unwrap();
            assert_eq!(placed.property("axis"), Some(expected_axis));
            assert_eq!(placed.property("waterlogged"), Some("true"));
        }

        // The unresolved catalogue uses an Unclassified definition for generic placement.
        // That fallback is not a source-backed PillarBlock handler and must not gain axis logic.
        let mut fallback = BlockStateDefinition::full_cube("minecraft:oak_log").unwrap();
        fallback.capabilities.behavior = BlockBehaviorHandler::Unclassified;
        let mut fallback_registry = BlockStateRegistry::new();
        fallback_registry.register_placeable_unclassified(fallback).unwrap();
        let generic = BlockStateKey::simple("minecraft:oak_log").unwrap();
        assert_eq!(
            resolve_block_placement_state(&generic, BlockFace::West, &fallback_registry).unwrap(),
            generic
        );
    }

    #[test]
    fn axis_oriented_placement_fails_closed_for_restricted_or_ambiguous_rules_for_pinned_pillar_cohort() {
        let selected = BlockStateKey::simple("minecraft:oak_log").unwrap();

        let mut static_definition = pinned_pillar_definition("minecraft:oak_log");
        static_definition.capabilities.behavior = BlockBehaviorHandler::Static;
        let mut static_registry = BlockStateRegistry::new();
        static_registry.register(static_definition).unwrap();
        assert!(
            resolve_block_placement_state(&selected, BlockFace::West, &static_registry).is_err(),
            "a source PillarBlock must not silently accept a static behavior annotation"
        );

        let axis_rule = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        let mut blocked_definition = pinned_pillar_definition("minecraft:oak_log");
        blocked_definition.capabilities.behavior = BlockBehaviorHandler::Composite {
            handlers: vec![
                axis_rule.clone(),
                BlockBehaviorHandler::Blocked {
                    dependencies: vec!["source lifecycle remains incomplete".to_owned()],
                },
            ],
        };
        assert!(
            validate_pinned_pillar_placement_handler(&blocked_definition).is_err(),
            "a blocked composite must not execute only its axis child"
        );

        let mut restricted_definition = pinned_pillar_definition("minecraft:oak_log");
        restricted_definition.capabilities.behavior =
            BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["y"].into_iter().map(str::to_owned).collect(),
        };
        let mut restricted_registry = BlockStateRegistry::new();
        restricted_registry.register(restricted_definition).unwrap();
        assert!(
            resolve_block_placement_state(
                &selected,
                BlockFace::West,
                &restricted_registry,
            ).is_err(),
            "the source axis property must permit all three direction axes"
        );

        let mut wrong_property_definition = pinned_pillar_definition("minecraft:oak_log");
        wrong_property_definition.properties.remove("axis");
        wrong_property_definition.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        wrong_property_definition.capabilities.behavior =
            BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "facing".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        assert!(
            validate_pinned_pillar_placement_handler(&wrong_property_definition).is_err(),
            "the exact PillarBlock callback writes AXIS rather than a facing property"
        );

        let mut extra_property_definition = pinned_pillar_definition("minecraft:oak_log");
        extra_property_definition.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        assert!(
            validate_pinned_pillar_placement_handler(&extra_property_definition).is_err(),
            "PillarBlock's source class adds only the AXIS property"
        );
    }

    #[test]
    fn axis_oriented_placement_fails_closed_for_restricted_or_ambiguous_rules() {
        let mut restricted = BlockStateDefinition::full_cube("test:vertical_pillar").unwrap();
        restricted.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(["y".to_owned()], Some("y".to_owned())).unwrap(),
        );
        restricted.capabilities.behavior = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["y".to_owned()].into_iter().collect(),
        };
        let mut registry = BlockStateRegistry::new();
        registry.register(restricted).unwrap();
        let selected = BlockStateKey::simple("test:vertical_pillar").unwrap();
        assert!(
            resolve_block_placement_state(&selected, BlockFace::West, &registry).is_err(),
            "a face selecting an undeclared axis must not silently retain the default"
        );

        let mut ambiguous = BlockStateDefinition::full_cube("test:ambiguous_pillar").unwrap();
        ambiguous.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x".to_owned(), "y".to_owned(), "z".to_owned()],
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        let axis_rule = BlockBehaviorHandler::AxisOrientedPlacement {
            axis_property: "axis".to_owned(),
            allowed_axes: ["x", "y", "z"].into_iter().map(str::to_owned).collect(),
        };
        ambiguous.capabilities.behavior = BlockBehaviorHandler::Composite {
            handlers: vec![axis_rule.clone(), axis_rule],
        };
        registry.register(ambiguous).unwrap();
        assert!(
            resolve_block_placement_state(
                &BlockStateKey::simple("test:ambiguous_pillar").unwrap(),
                BlockFace::Up,
                &registry,
            )
            .is_err(),
            "multiple axis reducers must be rejected rather than choosing one"
        );
    }



    fn pinned_facing_definition(
        block_id: &str,
        values: &[&str],
        default: &str,
    ) -> BlockStateDefinition {
        let mut definition = BlockStateDefinition::full_cube(block_id).unwrap();
        definition.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                values.iter().map(|value| (*value).to_owned()),
                Some(default.to_owned()),
            )
            .unwrap(),
        );
        definition.capabilities.behavior = BlockBehaviorHandler::Unclassified;
        definition
    }

    fn pinned_glazed_terracotta_definition(block_id: &str) -> BlockStateDefinition {
        pinned_facing_definition(
            block_id,
            &["north", "east", "south", "west"],
            "north",
        )
    }

    fn pinned_shulker_box_definition(block_id: &str) -> BlockStateDefinition {
        pinned_facing_definition(
            block_id,
            &["north", "east", "south", "west", "up", "down"],
            "up",
        )
    }

    fn pinned_facing_placement_registry() -> BlockStateRegistry {
        let mut registry = BlockStateRegistry::new();
        for rule in PINNED_FACING_PLACEMENT_RULES {
            let block_id = format!("minecraft:{}", rule.block_path);
            let definition = match rule.transform {
                PinnedFacingPlacementTransform::ClickedFace => {
                    pinned_shulker_box_definition(&block_id)
                }
                PinnedFacingPlacementTransform::OppositePlayerFacing => {
                    pinned_glazed_terracotta_definition(&block_id)
                }
            };
            registry.register_placeable_unclassified(definition).unwrap();
        }
        registry
    }

    #[test]
    fn pinned_facing_placement_registry_is_exact_and_disjoint() {
        let mut identities = BTreeSet::new();
        let shulker = PINNED_FACING_PLACEMENT_RULES
            .iter()
            .filter(|rule| rule.transform == PinnedFacingPlacementTransform::ClickedFace)
            .count();
        let glazed = PINNED_FACING_PLACEMENT_RULES
            .iter()
            .filter(|rule| rule.transform == PinnedFacingPlacementTransform::OppositePlayerFacing)
            .count();
        assert_eq!(shulker, 17);
        assert_eq!(glazed, 16);
        assert_eq!(PINNED_FACING_PLACEMENT_RULES.len(), 33);
        for rule in PINNED_FACING_PLACEMENT_RULES {
            assert!(
                identities.insert(rule.block_path),
                "duplicate pinned facing placement ID {}",
                rule.block_path
            );
        }
        let registry = pinned_facing_placement_registry();
        assert_eq!(identities.len(), 33);
        for rule in PINNED_FACING_PLACEMENT_RULES {
            let id = NamespacedId::parse(&format!("minecraft:{}", rule.block_path)).unwrap();
            assert!(registry.definition(&id).is_some());
        }
    }

    #[test]
    fn shulker_box_placement_uses_clicked_face_for_all_pinned_identities() {
        let identities = PINNED_FACING_PLACEMENT_RULES
            .iter()
            .filter(|rule| rule.transform == PinnedFacingPlacementTransform::ClickedFace)
            .map(|rule| rule.block_path)
            .collect::<Vec<_>>();
        assert_eq!(identities.len(), 17);
        let registry = pinned_facing_placement_registry();
        for path in identities {
            let block_id = format!("minecraft:{path}");
            assert!(is_pinned_shulker_box_identity(&NamespacedId::parse(&block_id).unwrap()));
            let selected = BlockStateKey::simple(&block_id).unwrap();
            for face in BlockFace::ALL {
                let placed =
                    resolve_shulker_box_placement_state(&selected, face, &registry).unwrap();
                let expected = match face {
                    BlockFace::Down => "down",
                    BlockFace::Up => "up",
                    BlockFace::North => "north",
                    BlockFace::South => "south",
                    BlockFace::West => "west",
                    BlockFace::East => "east",
                };
                assert_eq!(
                    placed.property("facing"),
                    Some(expected),
                    "{block_id} on face {face:?}"
                );
            }
        }
    }

    #[test]
    fn shulker_box_empty_loader_fallback_stays_inert() {
        let mut fallback =
            BlockStateDefinition::full_cube("minecraft:shulker_box").unwrap();
        fallback.capabilities.behavior = BlockBehaviorHandler::Unclassified;
        let mut registry = BlockStateRegistry::new();
        registry.register_placeable_unclassified(fallback).unwrap();

        let selected = state("minecraft:shulker_box");
        for face in BlockFace::ALL {
            assert_eq!(
                resolve_shulker_box_placement_state(&selected, face, &registry).unwrap(),
                selected,
                "the unresolved loader fallback must not synthesize facing"
            );
        }
    }

    #[test]
    fn pinned_facing_placement_rejects_context_schema_and_handler_mismatch() {
        let registry = pinned_facing_placement_registry();
        let glazed = state("minecraft:red_glazed_terracotta");
        assert!(
            resolve_pinned_facing_placement_state(
                &glazed,
                BlockFacingPlacementContext::ClickedFace(BlockFace::North),
                &registry,
            )
            .is_err(),
            "GlazedTerracottaBlock must not consume the clicked block face"
        );
        let shulker = state("minecraft:shulker_box");
        assert!(
            resolve_pinned_facing_placement_state(
                &shulker,
                BlockFacingPlacementContext::PlayerFacing(BlockPlacementFacing::East),
                &registry,
            )
            .is_err(),
            "ShulkerBoxBlock must not consume horizontal player facing"
        );

        let mut invalid_domain =
            pinned_shulker_box_definition("minecraft:black_shulker_box");
        invalid_domain.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["north", "east", "south", "west", "up"].map(str::to_owned),
                Some("up".to_owned()),
            )
            .unwrap(),
        );
        let mut invalid_registry = BlockStateRegistry::new();
        invalid_registry.register_placeable_unclassified(invalid_domain).unwrap();
        assert!(
            resolve_shulker_box_placement_state(
                &state("minecraft:black_shulker_box"),
                BlockFace::Up,
                &invalid_registry,
            )
            .is_err(),
            "ShulkerBoxBlock requires all six canonical directions"
        );

        let mut invalid_default =
            pinned_shulker_box_definition("minecraft:blue_shulker_box");
        invalid_default.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["north", "east", "south", "west", "up", "down"].map(str::to_owned),
                Some("north".to_owned()),
            )
            .unwrap(),
        );
        let mut invalid_registry = BlockStateRegistry::new();
        invalid_registry.register_placeable_unclassified(invalid_default).unwrap();
        assert!(
            resolve_shulker_box_placement_state(
                &state("minecraft:blue_shulker_box"),
                BlockFace::West,
                &invalid_registry,
            )
            .is_err(),
            "ShulkerBoxBlock requires the source default facing=up"
        );

        let mut extra_property =
            pinned_shulker_box_definition("minecraft:white_shulker_box");
        extra_property.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false", "true"].map(str::to_owned),
                Some("false".to_owned()),
            )
            .unwrap(),
        );
        let mut invalid_registry = BlockStateRegistry::new();
        invalid_registry.register_placeable_unclassified(extra_property).unwrap();
        assert!(
            resolve_shulker_box_placement_state(
                &state("minecraft:white_shulker_box"),
                BlockFace::Down,
                &invalid_registry,
            )
            .is_err(),
            "extra undeclared source properties must fail closed"
        );

        let mut static_definition =
            pinned_shulker_box_definition("minecraft:yellow_shulker_box");
        static_definition.capabilities.behavior = BlockBehaviorHandler::Static;
        let mut static_registry = BlockStateRegistry::new();
        static_registry.register(static_definition).unwrap();
        assert!(
            resolve_shulker_box_placement_state(
                &state("minecraft:yellow_shulker_box"),
                BlockFace::East,
                &static_registry,
            )
            .is_err(),
            "placement-only transform must not override a non-Unclassified handler"
        );
    }

    #[test]
    fn glazed_terracotta_placement_rejects_inexact_schema_or_non_unclassified_handler() {
        let mut invalid_domain =
            pinned_glazed_terracotta_definition("minecraft:red_glazed_terracotta");
        invalid_domain.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["north", "south", "west"].map(str::to_owned),
                Some("north".to_owned()),
            )
            .unwrap(),
        );
        let mut invalid_registry = BlockStateRegistry::new();
        invalid_registry.register_placeable_unclassified(invalid_domain).unwrap();
        assert!(
            resolve_glazed_terracotta_placement_state(
                &state("minecraft:red_glazed_terracotta"),
                BlockPlacementFacing::North,
                &invalid_registry,
            )
            .is_err(),
            "GlazedTerracottaBlock requires all four horizontal directions"
        );

        let mut invalid_default =
            pinned_glazed_terracotta_definition("minecraft:blue_glazed_terracotta");
        invalid_default.properties.insert(
            "facing".to_owned(),
            StatePropertyDefinition::enumeration(
                ["north", "east", "south", "west"].map(str::to_owned),
                Some("east".to_owned()),
            )
            .unwrap(),
        );
        let mut invalid_registry = BlockStateRegistry::new();
        invalid_registry.register_placeable_unclassified(invalid_default).unwrap();
        assert!(
            resolve_glazed_terracotta_placement_state(
                &state("minecraft:blue_glazed_terracotta"),
                BlockPlacementFacing::West,
                &invalid_registry,
            )
            .is_err(),
            "GlazedTerracottaBlock requires the source default facing=north"
        );

        let mut extra_property =
            pinned_glazed_terracotta_definition("minecraft:white_glazed_terracotta");
        extra_property.properties.insert(
            "axis".to_owned(),
            StatePropertyDefinition::enumeration(
                ["x", "y", "z"].map(str::to_owned),
                Some("y".to_owned()),
            )
            .unwrap(),
        );
        let mut invalid_registry = BlockStateRegistry::new();
        invalid_registry.register_placeable_unclassified(extra_property).unwrap();
        assert!(
            resolve_glazed_terracotta_placement_state(
                &state("minecraft:white_glazed_terracotta"),
                BlockPlacementFacing::South,
                &invalid_registry,
            )
            .is_err(),
            "additional undeclared source properties must fail closed"
        );

        let mut static_definition =
            pinned_glazed_terracotta_definition("minecraft:yellow_glazed_terracotta");
        static_definition.capabilities.behavior = BlockBehaviorHandler::Static;
        let mut static_registry = BlockStateRegistry::new();
        static_registry.register(static_definition).unwrap();
        assert!(
            resolve_glazed_terracotta_placement_state(
                &state("minecraft:yellow_glazed_terracotta"),
                BlockPlacementFacing::East,
                &static_registry,
            )
            .is_err(),
            "placement-only transform must not overwrite a non-Unclassified behavior"
        );
    }

    #[test]
    fn glazed_terracotta_placement_reverses_horizontal_player_facing_for_pinned_cohort() {
        let identities = PINNED_FACING_PLACEMENT_RULES
            .iter()
            .filter(|rule| rule.transform == PinnedFacingPlacementTransform::OppositePlayerFacing)
            .map(|rule| rule.block_path)
            .collect::<Vec<_>>();
        assert_eq!(identities.len(), 16);
        let registry = pinned_facing_placement_registry();
        let facings = [
            (BlockPlacementFacing::North, "south"),
            (BlockPlacementFacing::East, "west"),
            (BlockPlacementFacing::South, "north"),
            (BlockPlacementFacing::West, "east"),
        ];

        for path in identities {
            let block_id = format!("minecraft:{path}");
            assert!(is_pinned_glazed_terracotta_identity(
                &NamespacedId::parse(&block_id).unwrap()
            ));
            let selected = BlockStateKey::simple(&block_id).unwrap();
            for (player_facing, expected_facing) in facings {
                let placed = resolve_glazed_terracotta_placement_state(
                    &selected,
                    player_facing,
                    &registry,
                )
                .unwrap();
                assert_eq!(
                    placed.property("facing"),
                    Some(expected_facing),
                    "{block_id} for player facing {player_facing:?}"
                );
                assert_eq!(placed.block_id, selected.block_id);
            }
        }
    }

    #[test]
    fn glazed_terracotta_placement_keeps_current_empty_loader_fallback_inert() {
        let mut fallback =
            BlockStateDefinition::full_cube("minecraft:black_glazed_terracotta").unwrap();
        fallback.capabilities.behavior = BlockBehaviorHandler::Unclassified;
        let mut registry = BlockStateRegistry::new();
        registry.register_placeable_unclassified(fallback).unwrap();

        let selected = state("minecraft:black_glazed_terracotta");
        for player_facing in [
            BlockPlacementFacing::North,
            BlockPlacementFacing::East,
            BlockPlacementFacing::South,
            BlockPlacementFacing::West,
        ] {
            assert_eq!(
                resolve_glazed_terracotta_placement_state(
                    &selected,
                    player_facing,
                    &registry
                )
                .unwrap(),
                selected,
                "the current generic loader fallback must not synthesize facing"
            );
        }
    }

    #[test]
    fn glazed_terracotta_placement_does_not_transform_other_identities() {
        let mut definition = BlockStateDefinition::full_cube("minecraft:stone").unwrap();
        definition.capabilities.behavior = BlockBehaviorHandler::Unclassified;
        let mut registry = BlockStateRegistry::new();
        registry.register_placeable_unclassified(definition).unwrap();

        let selected = state("minecraft:stone");
        assert_eq!(
            resolve_glazed_terracotta_placement_state(
                &selected,
                BlockPlacementFacing::West,
                &registry,
            )
            .unwrap(),
            selected
        );
    }

    #[test]
    fn support_rules_resolve_only_from_canonical_support_faces_and_ids() {
        let stone_state = state("minecraft:stone");
        let stone_definition = BlockStateDefinition::full_cube("minecraft:stone").unwrap();
        let mut partial = BlockStateDefinition::full_cube("test:top_supported").unwrap();
        partial.capabilities.collision = super::super::CollisionShape::None;
        partial.capabilities.support_faces.full_faces = BTreeSet::from([BlockFace::Up]);
        let partial_state = state("test:top_supported");
        let mut collision_only = BlockStateDefinition::full_cube("test:collision_only").unwrap();
        collision_only.capabilities.support_faces = Default::default();

        let mut registry = BlockStateRegistry::new();
        registry.register(stone_definition.clone()).unwrap();
        registry.register(partial.clone()).unwrap();
        registry.register(collision_only.clone()).unwrap();
        registry
            .register_block_tag(
                NamespacedId::parse("minecraft:dirt").unwrap(),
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
            BlockSupportRule::AnyBlockBelow
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .unwrap()
        );
        assert!(
            BlockSupportRule::FullCubeBelow
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .unwrap()
        );
        assert!(
            BlockSupportRule::SolidFaceBelow
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .unwrap()
        );
        assert!(
            BlockSupportRule::SolidFaceBelow
                .is_satisfied_by(&partial_state, &partial, &registry)
                .unwrap()
        );
        assert!(
            !BlockSupportRule::FullCubeBelow
                .is_satisfied_by(&partial_state, &partial, &registry)
                .unwrap()
        );
        assert!(
            !BlockSupportRule::SolidFaceBelow
                .is_satisfied_by(&state("test:collision_only"), &collision_only, &registry)
                .unwrap(),
            "collision geometry must not implicitly grant block support"
        );

        assert!(
            BlockSupportRule::BlockIds {
                ids: vec![NamespacedId::parse("minecraft:stone").unwrap()],
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .unwrap()
        );
        assert!(
            !BlockSupportRule::BlockIds {
                ids: vec![NamespacedId::parse("minecraft:dirt").unwrap()],
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .unwrap()
        );

        let dirt_tag = NamespacedId::parse("minecraft:dirt").unwrap();
        let grass_state = state("minecraft:grass_block");
        let grass_definition = BlockStateDefinition::full_cube("minecraft:grass_block").unwrap();
        registry.register(grass_definition.clone()).unwrap();
        assert!(
            BlockSupportRule::BlockTag {
                tag: dirt_tag.clone()
            }
            .is_satisfied_by(&grass_state, &grass_definition, &registry)
            .unwrap(),
            "members of a known tag must satisfy the tag rule"
        );
        assert!(
            !BlockSupportRule::BlockTag {
                tag: dirt_tag.clone()
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .unwrap(),
            "non-members of a known tag must not satisfy the tag rule"
        );
        assert!(
            BlockSupportRule::BlockTag {
                tag: NamespacedId::parse("minecraft:unknown_tag").unwrap(),
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .is_err(),
            "unknown tags must remain errors rather than empty membership"
        );
        assert!(
            BlockSupportRule::AttachedFace
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .is_err(),
            "attached support must not be guessed without a source face input"
        );

        let farmland_state = state("minecraft:farmland");
        let farmland_definition = BlockStateDefinition::full_cube("minecraft:farmland").unwrap();
        registry.register(farmland_definition.clone()).unwrap();
        let dirt_or_farmland = BlockSupportRule::AnyOf {
            rules: vec![
                BlockSupportRule::BlockTag {
                    tag: dirt_tag.clone(),
                },
                BlockSupportRule::BlockIds {
                    ids: vec![NamespacedId::parse("minecraft:farmland").unwrap()],
                },
            ],
        };
        dirt_or_farmland.validate(&BTreeMap::new()).unwrap();
        let serialized = serde_json::to_string(&dirt_or_farmland).unwrap();
        let deserialized: BlockSupportRule = serde_json::from_str(&serialized).unwrap();
        assert_eq!(
            deserialized, dirt_or_farmland,
            "composed support predicates must round-trip through the data representation"
        );
        assert!(
            dirt_or_farmland
                .is_satisfied_by(&grass_state, &grass_definition, &registry)
                .unwrap(),
            "a support state matching the tag branch must satisfy the disjunction"
        );
        assert!(
            dirt_or_farmland
                .is_satisfied_by(&farmland_state, &farmland_definition, &registry)
                .unwrap(),
            "a support state matching the explicit-ID branch must satisfy the disjunction"
        );
        assert!(
            !dirt_or_farmland
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .unwrap(),
            "a support state matching neither branch must not satisfy the disjunction"
        );
        assert!(
            BlockSupportRule::AnyOf { rules: Vec::new() }
                .validate(&BTreeMap::new())
                .is_err(),
            "an empty disjunction must be rejected"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::AnyBlockBelow,
                    BlockSupportRule::BlockTag {
                        tag: NamespacedId::parse("minecraft:unknown_tag").unwrap(),
                    },
                ],
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .is_err(),
            "a matching branch must not conceal an unknown tag in another branch"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::None,
                    BlockSupportRule::BlockTag {
                        tag: dirt_tag.clone(),
                    },
                ],
            }
            .validate(&BTreeMap::new())
            .is_err(),
            "the 'none' sentinel must not make a disjunction unconditionally true"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![BlockSupportRule::None],
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .is_err(),
            "runtime resolution must reject unvalidated 'none' branches too"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::AnyBlockBelow;
                    BlockSupportRule::MAX_ANY_OF_BRANCHES + 1
                ],
            }
            .validate(&BTreeMap::new())
            .is_err(),
            "oversized disjunctions must be rejected"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::AnyBlockBelow;
                    BlockSupportRule::MAX_ANY_OF_BRANCHES + 1
                ],
            }
            .is_satisfied_by(&stone_state, &stone_definition, &registry)
            .is_err(),
            "runtime resolution must enforce the branch limit too"
        );

        let within_depth = (0..BlockSupportRule::MAX_ANY_OF_DEPTH)
            .fold(BlockSupportRule::AnyBlockBelow, |rule, _| {
                BlockSupportRule::AnyOf { rules: vec![rule] }
            });
        assert!(
            within_depth.validate(&BTreeMap::new()).is_ok(),
            "the documented maximum nesting depth must remain valid"
        );
        assert!(
            within_depth
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .unwrap(),
            "nested alternatives within the maximum depth must resolve"
        );
        let beyond_depth = BlockSupportRule::AnyOf {
            rules: vec![within_depth.clone()],
        };
        assert!(
            beyond_depth.validate(&BTreeMap::new()).is_err(),
            "excessive nesting must be rejected before recursive traversal"
        );
        assert!(
            beyond_depth
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .is_err(),
            "runtime resolution must enforce the recursion limit too"
        );

        let over_budget = BlockSupportRule::AnyOf {
            rules: vec![
                BlockSupportRule::AnyOf {
                    rules: vec![
                        BlockSupportRule::AnyBlockBelow;
                        BlockSupportRule::MAX_ANY_OF_BRANCHES
                    ],
                };
                4
            ],
        };
        assert!(
            over_budget.validate(&BTreeMap::new()).is_err(),
            "a low-depth tree with excessive aggregate nodes must be rejected"
        );
        assert!(
            over_budget
                .is_satisfied_by(&stone_state, &stone_definition, &registry)
                .is_err(),
            "runtime evaluation must enforce the aggregate node budget too"
        );

        let air_definition = BlockStateDefinition {
            block_id: NamespacedId::parse("minecraft:air").unwrap(),
            properties: BTreeMap::new(),
            capabilities: super::super::BlockCapabilities::air(),
        };
        assert!(
            !BlockSupportRule::AnyBlockBelow
                .is_satisfied_by(&BlockStateKey::air(), &air_definition, &registry)
                .unwrap()
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![
                    BlockSupportRule::AnyBlockBelow,
                    BlockSupportRule::BlockTag {
                        tag: NamespacedId::parse("minecraft:unknown_tag").unwrap(),
                    },
                ],
            }
            .is_satisfied_by(&BlockStateKey::air(), &air_definition, &registry)
            .is_err(),
            "an air sample must not hide an unknown tag in a composed support rule"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![BlockSupportRule::AttachedFace],
            }
            .is_satisfied_by(&BlockStateKey::air(), &air_definition, &registry)
            .is_err(),
            "an air sample must not hide an unsupported attached-face predicate"
        );
        assert!(
            !dirt_or_farmland
                .is_satisfied_by(&BlockStateKey::air(), &air_definition, &registry)
                .unwrap(),
            "known flower support alternatives must still resolve as unsupported on air"
        );
        assert!(
            BlockSupportRule::AnyOf {
                rules: vec![BlockSupportRule::None],
            }
            .is_satisfied_by(&BlockStateKey::air(), &air_definition, &registry)
            .is_err(),
            "an air sample must not hide the None sentinel in a composed support rule"
        );
    }

    #[test]
    fn plant_support_removes_only_after_an_explicit_negative_sample() {
        let handler = BlockBehaviorHandler::PlantSupport {
            support: BlockSupportRule::FullCubeBelow,
        };
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::NeighborUpdate,
            BlockPosition { x: 0, y: 1, z: 0 },
            state("minecraft:torch"),
        );
        input.support_satisfied = Some(false);
        assert_eq!(evaluate_block_behavior(&handler, &input).unwrap().len(), 1);
        input.support_satisfied = None;
        assert!(evaluate_block_behavior(&handler, &input).is_err());
    }

    #[test]
    fn crop_growth_requires_light_soil_and_source_growth_gate() {
        let handler = BlockBehaviorHandler::CropGrowth {
            age_property: "age".to_owned(),
            maximum_age: 7,
            minimum_light: 9,
            soil: BlockSupportRule::BlockTag {
                tag: NamespacedId::parse("minecraft:farmland").unwrap(),
            },
        };
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::RandomTick,
            BlockPosition { x: 0, y: 1, z: 0 },
            BlockStateKey::new(
                NamespacedId::parse("minecraft:wheat").unwrap(),
                [("age".to_owned(), "2".to_owned())],
            )
            .unwrap(),
        );
        input.light_level = Some(9);
        input.soil_satisfied = Some(true);
        input.source_growth_gate_passed = Some(true);
        let writes = evaluate_block_behavior(&handler, &input).unwrap();
        assert_eq!(writes[0].next_state.property("age"), Some("3"));
    }

    fn add_sponge_sample(
        input: &mut BlockBehaviorInput,
        position: BlockPosition,
        water: bool,
    ) {
        input
            .push_sponge_loaded_neighbor_sample(
                position,
                if water { state("minecraft:water") } else { state("minecraft:air") },
                water,
                None,
                water,
                false,
            )
            .unwrap();
    }

    #[test]
    fn sponge_absorption_matches_source_direction_order_depth_and_count_cutoff() {
        let origin = BlockPosition { x: 0, y: 0, z: 0 };
        let handler = BlockBehaviorHandler::SpongeWaterAbsorption;
        let directions = [
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
            (-1, 0, 0),
            (1, 0, 0),
        ];

        // Depth 6 nodes are processed and can absorb adjacent depth-7 cells, but are
        // not themselves enqueued. This deliberately distinguishes max depth from radius.
        let mut line = BlockBehaviorInput::new(
            BlockBehaviorTrigger::NeighborUpdate,
            origin,
            state("minecraft:sponge"),
        );
        let mut line_samples = BTreeSet::new();
        for center_x in 0..=6_i64 {
            for (dx, dy, dz) in directions {
                let position = BlockPosition {
                    x: center_x + dx,
                    y: dy,
                    z: dz,
                };
                if position != origin {
                    line_samples.insert(position_key(position));
                }
            }
        }
        for (x, y, z) in line_samples {
            let position = BlockPosition { x, y, z };
            let water = y == 0 && z == 0 && (1..=7).contains(&x);
            add_sponge_sample(&mut line, position, water);
        }
        let line_writes = evaluate_block_behavior(&handler, &line).unwrap();
        let absorbed_line = line_writes
            .iter()
            .filter(|write| write.expected_state == state("minecraft:water"))
            .map(|write| write.position.x)
            .collect::<BTreeSet<_>>();
        assert_eq!(absorbed_line, BTreeSet::from([1, 2, 3, 4, 5, 6, 7]));
        assert_eq!(
            line_writes.last().unwrap().next_state,
            state("minecraft:wet_sponge")
        );

        // A dense radius-three fluid cube verifies the source's >64 check happens
        // after finishing a node: the pinned loop consumes 66 cells in this fixture.
        let mut dense = BlockBehaviorInput::new(
            BlockBehaviorTrigger::NeighborUpdate,
            origin,
            state("minecraft:sponge"),
        );
        for x in -4_i64..=4 {
            for y in -4_i32..=4 {
                for z in -4_i64..=4 {
                    if x == 0 && y == 0 && z == 0 {
                        continue;
                    }
                    let water = x.abs().max(i64::from(y).abs()).max(z.abs()) <= 3;
                    add_sponge_sample(&mut dense, BlockPosition { x, y, z }, water);
                }
            }
        }
        let dense_writes = evaluate_block_behavior(&handler, &dense).unwrap();
        let water_writes = dense_writes
            .iter()
            .filter(|write| write.expected_state == state("minecraft:water"))
            .collect::<Vec<_>>();
        assert_eq!(water_writes.len(), 66);
        assert_eq!(
            water_writes
                .iter()
                .take(6)
                .map(|write| position_key(write.position))
                .collect::<Vec<_>>(),
            vec![
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
                (-1, 0, 0),
                (1, 0, 0),
            ]
        );
        assert_eq!(dense_writes.last().unwrap().position, origin);
        assert_eq!(dense_writes.last().unwrap().next_state, state("minecraft:wet_sponge"));
    }

    #[test]
    fn sponge_absorption_uses_bucket_pickup_result_and_fails_closed_for_missing_effects() {
        let origin = BlockPosition { x: 0, y: 0, z: 0 };
        let pickup_position = BlockPosition { x: 1, y: 0, z: 0 };
        let mut input = BlockBehaviorInput::new(
            BlockBehaviorTrigger::NeighborUpdate,
            origin,
            state("minecraft:sponge"),
        );
        let mut samples = BTreeSet::new();
        for center in [origin, pickup_position] {
            for (dx, dy, dz) in [
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
                (-1, 0, 0),
                (1, 0, 0),
            ] {
                let position = BlockPosition {
                    x: center.x + dx,
                    y: center.y + dy,
                    z: center.z + dz,
                };
                if position != origin {
                    samples.insert(position_key(position));
                }
            }
        }
        for (x, y, z) in samples {
            let position = BlockPosition { x, y, z };
            if position == pickup_position {
                input
                    .push_sponge_loaded_neighbor_sample(
                        position,
                        state("test:waterlogged_pickup"),
                        true,
                        Some(state("test:dry_pickup")),
                        true,
                        false,
                    )
                    .unwrap();
            } else {
                add_sponge_sample(&mut input, position, false);
            }
        }
        let writes = evaluate_block_behavior(
            &BlockBehaviorHandler::SpongeWaterAbsorption,
            &input,
        )
        .unwrap();
        let pickup = writes.iter().find(|write| write.position == pickup_position).unwrap();
        assert_eq!(pickup.expected_state, state("test:waterlogged_pickup"));
        assert_eq!(pickup.next_state, state("test:dry_pickup"));
        assert_eq!(writes.last().unwrap().next_state, state("minecraft:wet_sponge"));

        let mut same_block_placement = BlockBehaviorInput::new(
            BlockBehaviorTrigger::Placement,
            origin,
            state("minecraft:sponge"),
        );
        same_block_placement.set_previous_state(state("minecraft:sponge"));
        assert!(
            evaluate_block_behavior(&BlockBehaviorHandler::SpongeWaterAbsorption, &same_block_placement)
                .unwrap()
                .is_empty()
        );

        let mut missing = BlockBehaviorInput::new(
            BlockBehaviorTrigger::NeighborUpdate,
            origin,
            state("minecraft:sponge"),
        );
        assert!(evaluate_block_behavior(&BlockBehaviorHandler::SpongeWaterAbsorption, &missing).is_err());
        missing
            .push_sponge_unavailable_neighbor_sample(BlockPosition { x: 0, y: -1, z: 0 })
            .unwrap();
        assert!(
            evaluate_block_behavior(&BlockBehaviorHandler::SpongeWaterAbsorption, &missing)
                .unwrap_err()
                .contains("unavailable")
        );

        let mut water_plant = BlockBehaviorInput::new(
            BlockBehaviorTrigger::NeighborUpdate,
            origin,
            state("minecraft:sponge"),
        );
        water_plant
            .push_sponge_loaded_neighbor_sample(
                BlockPosition { x: 0, y: -1, z: 0 },
                state("test:water_plant"),
                true,
                None,
                false,
                true,
            )
            .unwrap();
        assert!(
            evaluate_block_behavior(&BlockBehaviorHandler::SpongeWaterAbsorption, &water_plant)
                .unwrap_err()
                .contains("dropResources")
        );
    }

    #[test]
    fn blocked_and_unclassified_handlers_are_never_registerable() {
        assert!(!BlockBehaviorHandler::Unclassified.is_registerable());
        assert!(
            !BlockBehaviorHandler::Blocked {
                dependencies: vec!["source method audit".to_owned()]
            }
            .is_registerable()
        );
        assert!(!BlockBehaviorDefinition::unclassified().is_registerable());
    }

    #[test]
    fn blocked_composite_retains_typed_handler_without_runtime_admission() {
        let dependency = "source tick scheduling and owner commit are not integrated".to_owned();
        let definition = BlockBehaviorDefinition {
            disposition: BehaviorDisposition::Blocked,
            handler: BlockBehaviorHandler::Composite {
                handlers: vec![
                    BlockBehaviorHandler::Gravity {
                        maximum_fall_distance: 512,
                    },
                    BlockBehaviorHandler::Blocked {
                        dependencies: vec![dependency.clone()],
                    },
                ],
            },
            blockers: vec![dependency],
        };

        assert!(definition.validate().is_ok());
        assert!(definition.handler.has_blocker());
        assert!(!definition.handler.is_registerable());
        assert!(!definition.is_registerable());

        let mut registry = BlockBehaviorRegistry::default();
        let block_id = NamespacedId::parse("minecraft:sand").unwrap();
        registry.register(block_id.clone(), definition).unwrap();
        assert!(registry.definition(&block_id).is_some());
        assert!(registry.registerable_definition(&block_id).is_none());
    }

    #[test]
    fn blocked_composite_capability_is_rejected_by_block_state_registry() {
        let dependency = "falling-block lifecycle and owner commit are not integrated".to_owned();
        let mut capabilities = BlockCapabilities::full_cube();
        capabilities.behavior = BlockBehaviorHandler::Composite {
            handlers: vec![
                BlockBehaviorHandler::Gravity {
                    maximum_fall_distance: 512,
                },
                BlockBehaviorHandler::Blocked {
                    dependencies: vec![dependency],
                },
            ],
        };
        let definition = BlockStateDefinition {
            block_id: NamespacedId::parse("test:falling_block").unwrap(),
            properties: BTreeMap::new(),
            capabilities,
        };
        let error = BlockStateRegistry::new().register(definition).unwrap_err();
        assert!(
            error.contains("not admitted for runtime registration"),
            "a typed candidate with a blocked lifecycle must not enter BlockStateRegistry: {error}"
        );
    }

    #[test]
    fn block_mining_properties_accept_target_and_legacy_harvest_tool_shapes() {
        let target: BlockMiningProperties = serde_json::from_str(
            r#"{
                "hardness": 1.5,
                "blast_resistance": 6.0,
                "diggable": true,
                "harvest_tool_item_ids": [737, 742, 747],
                "drop_item_numeric_ids": [2],
                "source_material": "mineable/pickaxe"
            }"#,
        )
        .unwrap();

        assert_eq!(
            target.harvest_tools,
            BTreeMap::from([(737, true), (742, true), (747, true)])
        );
        assert_eq!(target.material.as_deref(), Some("mineable/pickaxe"));
        let serialized = serde_json::to_value(&target).unwrap();
        assert_eq!(
            serialized["harvest_tool_item_ids"],
            serde_json::json!([737, 742, 747])
        );
        assert_eq!(
            serialized["source_material"],
            serde_json::json!("mineable/pickaxe")
        );

        let legacy: BlockMiningProperties = serde_json::from_str(
            r#"{
                "hardness": 1.5,
                "blast_resistance": 6.0,
                "diggable": true,
                "harvest_tools": {"737": true, "747": false},
                "drop_item_numeric_ids": [2],
                "material": "mineable/pickaxe"
            }"#,
        )
        .unwrap();
        assert_eq!(
            legacy.harvest_tools,
            BTreeMap::from([(737, true), (747, false)])
        );
        assert!(
            serde_json::from_str::<BlockMiningProperties>(
                r#"{"harvest_tool_item_ids": [737, 737], "drop_item_numeric_ids": []}"#
            )
            .is_err()
        );
    }

    #[test]
    fn blocked_wrapper_requires_exact_nested_dependency_set() {
        let mismatched = BlockBehaviorDefinition {
            disposition: BehaviorDisposition::Blocked,
            handler: BlockBehaviorHandler::Blocked {
                dependencies: vec!["nested dependency".to_owned()],
            },
            blockers: vec!["different wrapper dependency".to_owned()],
        };
        assert!(mismatched.validate().is_err());

        let missing = BlockBehaviorDefinition {
            disposition: BehaviorDisposition::Blocked,
            handler: BlockBehaviorHandler::Gravity {
                maximum_fall_distance: 512,
            },
            blockers: vec!["lifecycle integration".to_owned()],
        };
        assert!(missing.validate().is_err());
    }

    #[test]
    fn duplicate_behavior_registration_does_not_replace_the_original() {
        let mut registry = BlockBehaviorRegistry::default();
        let block_id = NamespacedId::parse("minecraft:stone").unwrap();
        registry
            .register(
                block_id.clone(),
                BlockBehaviorDefinition {
                    disposition: BehaviorDisposition::Static,
                    handler: BlockBehaviorHandler::Static,
                    blockers: Vec::new(),
                },
            )
            .unwrap();
        let duplicate = registry.register(
            block_id.clone(),
            BlockBehaviorDefinition {
                disposition: BehaviorDisposition::Static,
                handler: BlockBehaviorHandler::Static,
                blockers: Vec::new(),
            },
        );
        assert!(duplicate.is_err());
        assert_eq!(
            registry.definition(&block_id).unwrap().disposition,
            BehaviorDisposition::Static
        );
    }
}
