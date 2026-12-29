use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::Resource;
use serde::{Deserialize, Serialize};

use super::{BlockMiningProperties, NamespacedId};

pub const VOXEL_ITEM_CATALOGUE_SCHEMA_VERSION: u32 = 2;
pub const VOXEL_ITEM_CATALOGUE_TARGET_VERSION: &str = "1.19.2";
pub const DEFAULT_VOXEL_INVENTORY_SLOT_COUNT: usize = 36;
pub const DEFAULT_VOXEL_HOTBAR_SLOT_COUNT: usize = 9;
pub const MAX_VOXEL_INVENTORY_SLOT_COUNT: usize = 128;
pub const PINNED_VOXEL_ITEMS_GIT_BLOB_SHA1: &str = "6a535ac8736674d0d132d5042dd0ab8408bb491a";
pub const PINNED_VOXEL_MATERIALS_GIT_BLOB_SHA1: &str = "409d30e4cdeafb0d995b8cc0b396ef0de62239b2";
pub const PINNED_VOXEL_ENCHANTMENTS_GIT_BLOB_SHA1: &str =
    "478207bcedc17282e557355a715180974678bdb8";
/// FNV-1a-64 over the exact generated item/enchantment catalogue JSON bytes.
pub const PINNED_VOXEL_ITEM_CATALOGUE_FNV1A64: u64 = 0xbbbe821bb5e0621e;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelItemCatalogueDocument {
    schema_version: u32,
    target_minecraft_version: String,
    source: VoxelItemSource,
    summary: VoxelItemCatalogueSummary,
    entries: Vec<VoxelItemDefinitionWire>,
    enchantments: Vec<VoxelEnchantmentWire>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelItemSource {
    repository: String,
    #[serde(rename = "ref")]
    source_ref: String,
    items_path: String,
    items_git_blob_sha1: String,
    materials_path: String,
    materials_git_blob_sha1: String,
    enchantments_path: String,
    enchantments_git_blob_sha1: String,
    authority: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelItemCatalogueSummary {
    item_count: usize,
    unique_numeric_ids: usize,
    unique_namespaced_ids: usize,
    mining_speed_assignments: usize,
    tool_items_with_speed_data: usize,
    enchantment_count: usize,
    air_item_id: String,
}

/// Canonical item identity plus pinned 1.19.2 stack/tool capabilities.
/// Numeric IDs are retained only as source-reconciliation evidence; runtime inventory
/// and persistence use the namespaced item ID.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelItemDefinitionWire {
    id: String,
    numeric_id: u32,
    display_name: String,
    max_stack_size: u16,
    #[serde(default)]
    max_durability: Option<u32>,
    #[serde(default)]
    enchant_categories: Vec<String>,
    #[serde(default)]
    repair_with: Vec<String>,
    #[serde(default)]
    dig_speed_by_material: BTreeMap<String, f32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "VoxelItemDefinitionWire")]
pub struct VoxelItemDefinition {
    pub id: NamespacedId,
    pub numeric_id: u32,
    pub display_name: String,
    pub max_stack_size: u16,
    pub max_durability: Option<u32>,
    pub enchant_categories: Vec<String>,
    pub repair_with: Vec<NamespacedId>,
    pub dig_speed_by_material: BTreeMap<String, f32>,
}

impl TryFrom<VoxelItemDefinitionWire> for VoxelItemDefinition {
    type Error = String;

    fn try_from(wire: VoxelItemDefinitionWire) -> Result<Self, Self::Error> {
        Ok(Self {
            id: NamespacedId::parse(&wire.id)?,
            numeric_id: wire.numeric_id,
            display_name: wire.display_name,
            max_stack_size: wire.max_stack_size,
            max_durability: wire.max_durability,
            enchant_categories: wire.enchant_categories,
            repair_with: wire
                .repair_with
                .iter()
                .map(|id| NamespacedId::parse(id))
                .collect::<Result<Vec<_>, _>>()?,
            dig_speed_by_material: wire.dig_speed_by_material,
        })
    }
}

impl VoxelItemDefinition {
    fn validate(&self) -> Result<(), String> {
        if self.id.canonicalized()? != self.id {
            return Err(format!("voxel item ID '{}' is not canonical", self.id));
        }
        if self.display_name.trim().is_empty() {
            return Err(format!("voxel item {} has no display name", self.id));
        }
        if !(1..=64).contains(&self.max_stack_size) {
            return Err(format!(
                "voxel item {} has invalid stack size {}",
                self.id, self.max_stack_size
            ));
        }
        if self
            .max_durability
            .is_some_and(|durability| durability == 0)
        {
            return Err(format!(
                "voxel item {} has zero maximum durability",
                self.id
            ));
        }

        let mut categories = BTreeSet::new();
        for category in &self.enchant_categories {
            if category.is_empty()
                || category.trim() != category
                || !category.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'-')
                })
                || !categories.insert(category)
            {
                return Err(format!(
                    "voxel item {} has an invalid or duplicate enchantment category",
                    self.id
                ));
            }
        }

        let mut repair_items = BTreeSet::new();
        for repair_item in &self.repair_with {
            if repair_item.canonicalized()? != *repair_item || !repair_items.insert(repair_item) {
                return Err(format!(
                    "voxel item {} has a non-canonical or duplicate repair item",
                    self.id
                ));
            }
        }

        for (material, speed) in &self.dig_speed_by_material {
            if material.is_empty()
                || material.trim() != material
                || !speed.is_finite()
                || *speed <= 0.0
            {
                return Err(format!(
                    "voxel item {} has invalid mining speed for material '{}'",
                    self.id, material
                ));
            }
        }
        Ok(())
    }

    pub fn mining_speed(&self, material: Option<&str>) -> f32 {
        material
            .and_then(|material| self.dig_speed_by_material.get(material).copied())
            .unwrap_or(1.0)
    }

    pub fn is_mining_tool(&self) -> bool {
        !self.dig_speed_by_material.is_empty()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VoxelEnchantmentWire {
    id: String,
    numeric_id: u32,
    display_name: String,
    max_level: u8,
    category: String,
    #[serde(default)]
    exclude: Vec<String>,
    treasure_only: bool,
    curse: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelEnchantmentDefinition {
    pub id: NamespacedId,
    pub numeric_id: u32,
    pub display_name: String,
    pub max_level: u8,
    pub category: String,
    pub exclude: BTreeSet<NamespacedId>,
    pub treasure_only: bool,
    pub curse: bool,
}

impl TryFrom<VoxelEnchantmentWire> for VoxelEnchantmentDefinition {
    type Error = String;

    fn try_from(wire: VoxelEnchantmentWire) -> Result<Self, Self::Error> {
        Ok(Self {
            id: NamespacedId::parse(&wire.id)?,
            numeric_id: wire.numeric_id,
            display_name: wire.display_name,
            max_level: wire.max_level,
            category: wire.category,
            exclude: wire
                .exclude
                .iter()
                .map(|id| NamespacedId::parse(id))
                .collect::<Result<BTreeSet<_>, _>>()?,
            treasure_only: wire.treasure_only,
            curse: wire.curse,
        })
    }
}

impl VoxelEnchantmentDefinition {
    fn validate(&self) -> Result<(), String> {
        if self.id.canonicalized()? != self.id
            || self.display_name.trim().is_empty()
            || self.max_level == 0
            || self.category.is_empty()
            || self.category.trim() != self.category
        {
            return Err(format!("invalid pinned enchantment definition {}", self.id));
        }
        for excluded in &self.exclude {
            if excluded.canonicalized()? != *excluded || excluded == &self.id {
                return Err(format!(
                    "enchantment {} has an invalid exclusion {}",
                    self.id, excluded
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemEnchantment {
    pub enchantment_id: NamespacedId,
    pub level: u8,
}

/// Immutable mapping from namespaced runtime IDs and pinned source IDs to definitions.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedBlockMiningProperties {
    pub hardness: Option<f32>,
    pub blast_resistance: Option<f32>,
    pub diggable: Option<bool>,
    pub requires_harvest_tool: bool,
    pub harvest_tools: BTreeSet<NamespacedId>,
    pub drop_items: Vec<NamespacedId>,
    pub material: Option<String>,
}

impl ResolvedBlockMiningProperties {
    pub fn can_harvest_with(&self, selected_item: Option<&NamespacedId>) -> bool {
        !self.requires_harvest_tool
            || selected_item.is_some_and(|item| self.harvest_tools.contains(item))
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Clone, Debug, Default)]
pub struct VoxelItemRegistry {
    by_id: BTreeMap<NamespacedId, VoxelItemDefinition>,
    by_numeric_id: BTreeMap<u32, NamespacedId>,
    enchantments_by_id: BTreeMap<NamespacedId, VoxelEnchantmentDefinition>,
    enchantments_by_numeric_id: BTreeMap<u32, NamespacedId>,
    target_version: String,
    source_item_blob_sha1: String,
    source_materials_blob_sha1: String,
    source_enchantments_blob_sha1: String,
}

impl VoxelItemRegistry {
    pub fn from_json(source: &str, expected_target_version: &str) -> Result<Self, String> {
        if fnv1a64(source.as_bytes()) != PINNED_VOXEL_ITEM_CATALOGUE_FNV1A64 {
            return Err(
                "voxel item catalogue bytes differ from the pinned generated manifest".to_owned(),
            );
        }
        let document: VoxelItemCatalogueDocument = serde_json::from_str(source)
            .map_err(|error| format!("could not parse voxel item catalogue: {error}"))?;
        if document.schema_version != VOXEL_ITEM_CATALOGUE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported voxel item catalogue schema {}; expected {}",
                document.schema_version, VOXEL_ITEM_CATALOGUE_SCHEMA_VERSION
            ));
        }
        if document.target_minecraft_version != expected_target_version
            || document.target_minecraft_version != VOXEL_ITEM_CATALOGUE_TARGET_VERSION
        {
            return Err(format!(
                "voxel item catalogue targets Minecraft {}, expected {}",
                document.target_minecraft_version, expected_target_version
            ));
        }
        validate_source_provenance(&document.source)?;

        let mut registry = Self {
            target_version: document.target_minecraft_version,
            source_item_blob_sha1: document.source.items_git_blob_sha1,
            source_materials_blob_sha1: document.source.materials_git_blob_sha1.clone(),
            source_enchantments_blob_sha1: document.source.enchantments_git_blob_sha1.clone(),
            ..Self::default()
        };
        let mut speed_assignments = 0_usize;
        let mut tool_items = 0_usize;
        for wire in document.entries {
            let item = VoxelItemDefinition::try_from(wire)?;
            item.validate()?;
            if registry.by_numeric_id.contains_key(&item.numeric_id) {
                return Err(format!(
                    "duplicate voxel item numeric evidence ID {}",
                    item.numeric_id
                ));
            }
            if registry.by_id.contains_key(&item.id) {
                return Err(format!("duplicate voxel item ID {}", item.id));
            }
            speed_assignments += item.dig_speed_by_material.len();
            if !item.dig_speed_by_material.is_empty() {
                tool_items += 1;
            }
            registry
                .by_numeric_id
                .insert(item.numeric_id, item.id.clone());
            registry.by_id.insert(item.id.clone(), item);
        }

        let air = NamespacedId::parse(&document.summary.air_item_id)?;
        if air != NamespacedId::parse("minecraft:air")?
            || registry.by_numeric_id.get(&0) != Some(&air)
            || !registry.by_id.contains_key(&air)
        {
            return Err("voxel item catalogue must map numeric item 0 to minecraft:air".to_owned());
        }
        if document.summary.item_count != registry.by_id.len()
            || document.summary.unique_numeric_ids != registry.by_numeric_id.len()
            || document.summary.unique_namespaced_ids != registry.by_id.len()
            || document.summary.mining_speed_assignments != speed_assignments
            || document.summary.tool_items_with_speed_data != tool_items
        {
            return Err(
                "voxel item catalogue summary does not match its validated records".to_owned(),
            );
        }
        for item in registry.by_id.values() {
            for repair_item in &item.repair_with {
                if !registry.by_id.contains_key(repair_item) {
                    return Err(format!(
                        "voxel item {} refers to unknown repair item {}",
                        item.id, repair_item
                    ));
                }
            }
        }

        for wire in document.enchantments {
            let enchantment = VoxelEnchantmentDefinition::try_from(wire)?;
            enchantment.validate()?;
            if registry.enchantments_by_id.contains_key(&enchantment.id)
                || registry
                    .enchantments_by_numeric_id
                    .contains_key(&enchantment.numeric_id)
            {
                return Err(format!(
                    "duplicate voxel enchantment identity {}",
                    enchantment.id
                ));
            }
            registry
                .enchantments_by_numeric_id
                .insert(enchantment.numeric_id, enchantment.id.clone());
            registry
                .enchantments_by_id
                .insert(enchantment.id.clone(), enchantment);
        }
        if registry.enchantments_by_id.len() != document.summary.enchantment_count {
            return Err(
                "voxel item catalogue enchantment count does not match its summary".to_owned(),
            );
        }
        for enchantment in registry.enchantments_by_id.values() {
            for excluded in &enchantment.exclude {
                if !registry.enchantments_by_id.contains_key(excluded) {
                    return Err(format!(
                        "enchantment {} excludes unknown enchantment {}",
                        enchantment.id, excluded
                    ));
                }
            }
        }
        Ok(registry)
    }

    pub fn target_version(&self) -> &str {
        &self.target_version
    }

    pub fn source_item_blob_sha1(&self) -> &str {
        &self.source_item_blob_sha1
    }

    pub fn source_materials_blob_sha1(&self) -> &str {
        &self.source_materials_blob_sha1
    }

    pub fn source_enchantments_blob_sha1(&self) -> &str {
        &self.source_enchantments_blob_sha1
    }

    pub fn enchantment_definition(&self, id: &NamespacedId) -> Option<&VoxelEnchantmentDefinition> {
        self.enchantments_by_id.get(id)
    }

    pub fn enchantment_by_numeric_id(
        &self,
        numeric_id: u32,
    ) -> Option<&VoxelEnchantmentDefinition> {
        let id = self.enchantments_by_numeric_id.get(&numeric_id)?;
        self.enchantments_by_id.get(id)
    }

    pub fn enchantment_count(&self) -> usize {
        self.enchantments_by_id.len()
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    pub fn definition(&self, id: &NamespacedId) -> Option<&VoxelItemDefinition> {
        self.by_id.get(id)
    }

    pub fn definition_by_numeric_id(&self, numeric_id: u32) -> Option<&VoxelItemDefinition> {
        let id = self.by_numeric_id.get(&numeric_id)?;
        self.by_id.get(id)
    }

    pub fn resolve_source_item_id(&self, numeric_id: u32) -> Result<&NamespacedId, String> {
        self.by_numeric_id.get(&numeric_id).ok_or_else(|| {
            format!(
                "source item numeric ID {} is absent from the pinned {} item registry",
                numeric_id, self.target_version
            )
        })
    }

    pub fn resolve_source_item_ids(
        &self,
        numeric_ids: &[u32],
    ) -> Result<Vec<NamespacedId>, String> {
        let air = NamespacedId::parse("minecraft:air")?;
        let mut seen = BTreeSet::new();
        let mut result = Vec::with_capacity(numeric_ids.len());
        for numeric_id in numeric_ids {
            let id = self.resolve_source_item_id(*numeric_id)?;
            if id == &air {
                return Err(
                    "source mining/drop semantics cannot resolve to minecraft:air".to_owned(),
                );
            }
            if !seen.insert(id.clone()) {
                return Err(format!("source item list resolves duplicate item {}", id));
            }
            result.push(id.clone());
        }
        Ok(result)
    }

    /// Checks every source key against the registry; only true entries are harvest-eligible.
    pub fn resolve_harvest_tool_ids(
        &self,
        source_tools: &BTreeMap<u32, bool>,
    ) -> Result<BTreeSet<NamespacedId>, String> {
        let air = NamespacedId::parse("minecraft:air")?;
        let mut result = BTreeSet::new();
        for (numeric_id, can_harvest) in source_tools {
            let item_id = self.resolve_source_item_id(*numeric_id)?;
            if item_id == &air {
                return Err("minecraft:air cannot be a harvest tool".to_owned());
            }
            if *can_harvest {
                result.insert(item_id.clone());
            }
        }
        Ok(result)
    }

    pub fn mining_speed(&self, item_id: &NamespacedId, material: Option<&str>) -> f32 {
        self.definition(item_id)
            .map(|item| item.mining_speed(material))
            .unwrap_or(1.0)
    }

    /// Resolves the target block registry's optional harvest-tool array.
    /// None means no specific harvest tool is required; Some(empty) remains a strict
    /// requirement with no accepted tool, preserving the source distinction.
    pub fn resolve_target_mining_properties(
        &self,
        hardness: f32,
        blast_resistance: f32,
        diggable: bool,
        harvest_tool_item_ids: Option<&[u32]>,
        drop_item_numeric_ids: &[u32],
        material: &str,
    ) -> Result<ResolvedBlockMiningProperties, String> {
        if !hardness.is_finite()
            || hardness < -1.0
            || !blast_resistance.is_finite()
            || blast_resistance < 0.0
            || (hardness < 0.0 && diggable)
            || material.is_empty()
            || material.trim() != material
        {
            return Err(
                "target block mining semantics contain invalid hardness, resistance, or material"
                    .to_owned(),
            );
        }
        let harvest_tools = match harvest_tool_item_ids {
            Some(ids) => self.resolve_source_item_ids(ids)?.into_iter().collect(),
            None => BTreeSet::new(),
        };
        Ok(ResolvedBlockMiningProperties {
            hardness: Some(hardness),
            blast_resistance: Some(blast_resistance),
            diggable: Some(diggable),
            requires_harvest_tool: harvest_tool_item_ids.is_some(),
            harvest_tools,
            drop_items: self.resolve_source_item_ids(drop_item_numeric_ids)?,
            material: Some(material.to_owned()),
        })
    }

    /// Reconciles block-catalogue source IDs into namespaced runtime item identities.
    pub fn resolve_block_mining_properties(
        &self,
        mining: &BlockMiningProperties,
    ) -> Result<ResolvedBlockMiningProperties, String> {
        mining.validate()?;
        Ok(ResolvedBlockMiningProperties {
            hardness: mining.hardness,
            blast_resistance: mining.blast_resistance,
            diggable: mining.diggable,
            requires_harvest_tool: !mining.harvest_tools.is_empty(),
            harvest_tools: self.resolve_harvest_tool_ids(&mining.harvest_tools)?,
            drop_items: self.resolve_source_item_ids(&mining.drop_item_numeric_ids)?,
            material: mining.material.clone(),
        })
    }
}

fn validate_source_provenance(source: &VoxelItemSource) -> Result<(), String> {
    if source.repository != "PrismarineJS/minecraft-data"
        || source.source_ref != "master"
        || source.items_path != "data/pc/1.19.2/items.json"
        || source.materials_path != "data/pc/1.19.2/materials.json"
        || source.enchantments_path != "data/pc/1.19.2/enchantments.json"
        || !source
            .items_git_blob_sha1
            .eq_ignore_ascii_case(PINNED_VOXEL_ITEMS_GIT_BLOB_SHA1)
        || !source
            .materials_git_blob_sha1
            .eq_ignore_ascii_case(PINNED_VOXEL_MATERIALS_GIT_BLOB_SHA1)
        || !source
            .enchantments_git_blob_sha1
            .eq_ignore_ascii_case(PINNED_VOXEL_ENCHANTMENTS_GIT_BLOB_SHA1)
        || source.authority.trim().is_empty()
    {
        return Err("voxel item catalogue source provenance is incomplete or unpinned".to_owned());
    }
    Ok(())
}

/// Runtime item stack. Numeric registry IDs are deliberately not serialized.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemStack {
    pub item_id: NamespacedId,
    pub count: u16,
    #[serde(default)]
    pub damage: u32,
    /// Enchantments are explicitly persisted; levels are validated against the pinned registry.
    #[serde(default)]
    pub enchantments: Vec<ItemEnchantment>,
}

impl ItemStack {
    pub fn new(
        item_id: NamespacedId,
        count: u16,
        damage: u32,
        registry: &VoxelItemRegistry,
    ) -> Result<Self, String> {
        let stack = Self {
            item_id,
            count,
            damage,
            enchantments: Vec::new(),
        };
        stack.validate(registry)?;
        Ok(stack)
    }

    pub fn validate(&self, registry: &VoxelItemRegistry) -> Result<(), String> {
        if self.count == 0 {
            return Err("voxel item stacks must contain at least one item".to_owned());
        }
        if self.item_id == NamespacedId::parse("minecraft:air")? {
            return Err("minecraft:air is an empty-slot sentinel, not an item stack".to_owned());
        }
        let definition = registry
            .definition(&self.item_id)
            .ok_or_else(|| format!("unknown voxel item {}", self.item_id))?;
        if self.count > definition.max_stack_size {
            return Err(format!(
                "voxel item {} stack count {} exceeds maximum {}",
                self.item_id, self.count, definition.max_stack_size
            ));
        }
        match definition.max_durability {
            Some(maximum) if self.damage >= maximum => {
                return Err(format!(
                    "voxel item {} damage {} reaches maximum durability {}",
                    self.item_id, self.damage, maximum
                ));
            }
            None if self.damage != 0 => {
                return Err(format!(
                    "non-durable voxel item {} cannot have damage",
                    self.item_id
                ));
            }
            _ => {}
        }

        if !self.enchantments.is_empty() && self.count != 1 {
            return Err("enchanted voxel item stacks must contain exactly one item".to_owned());
        }
        let mut seen = BTreeSet::new();
        for (index, enchantment) in self.enchantments.iter().enumerate() {
            if enchantment.level == 0 || !seen.insert(enchantment.enchantment_id.clone()) {
                return Err(format!(
                    "voxel item {} has a zero-level or duplicate enchantment {}",
                    self.item_id, enchantment.enchantment_id
                ));
            }
            if enchantment.enchantment_id.canonicalized()? != enchantment.enchantment_id {
                return Err(format!(
                    "voxel item {} has a non-canonical enchantment ID",
                    self.item_id
                ));
            }
            let enchantment_definition = registry
                .enchantment_definition(&enchantment.enchantment_id)
                .ok_or_else(|| {
                    format!("unknown voxel enchantment {}", enchantment.enchantment_id)
                })?;
            if enchantment.level > enchantment_definition.max_level {
                return Err(format!(
                    "enchantment {} level {} exceeds maximum {}",
                    enchantment.enchantment_id, enchantment.level, enchantment_definition.max_level
                ));
            }
            if !definition
                .enchant_categories
                .contains(&enchantment_definition.category)
            {
                return Err(format!(
                    "item {} is not in enchantment category {}",
                    self.item_id, enchantment_definition.category
                ));
            }
            for previous in &self.enchantments[..index] {
                let previous_definition = registry
                    .enchantment_definition(&previous.enchantment_id)
                    .ok_or_else(|| {
                        format!("unknown voxel enchantment {}", previous.enchantment_id)
                    })?;
                if enchantment_definition
                    .exclude
                    .contains(&previous.enchantment_id)
                    || previous_definition
                        .exclude
                        .contains(&enchantment.enchantment_id)
                {
                    return Err(format!(
                        "enchantments {} and {} are mutually exclusive",
                        enchantment.enchantment_id, previous.enchantment_id
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn can_stack_with(&self, other: &Self) -> bool {
        self.item_id == other.item_id
            && self.damage == other.damage
            && self.enchantments == other.enchantments
    }

    pub fn add_enchantment(
        &mut self,
        enchantment_id: NamespacedId,
        level: u8,
        registry: &VoxelItemRegistry,
    ) -> Result<(), String> {
        let mut staged = self.clone();
        staged.enchantments.push(ItemEnchantment {
            enchantment_id,
            level,
        });
        staged.validate(registry)?;
        *self = staged;
        Ok(())
    }

    pub fn enchantment_level(&self, enchantment_id: &NamespacedId) -> Option<u8> {
        self.enchantments
            .iter()
            .find(|enchantment| &enchantment.enchantment_id == enchantment_id)
            .map(|enchantment| enchantment.level)
    }
}

/// Player-owned item inventory. Kept separate from legacy XZ material mass inventory.
#[derive(Resource, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelInventory {
    slots: Vec<Option<ItemStack>>,
    hotbar_slot_count: u16,
    selected_hotbar_slot: u16,
}

impl Default for VoxelInventory {
    fn default() -> Self {
        Self {
            slots: vec![None; DEFAULT_VOXEL_INVENTORY_SLOT_COUNT],
            hotbar_slot_count: DEFAULT_VOXEL_HOTBAR_SLOT_COUNT as u16,
            selected_hotbar_slot: 0,
        }
    }
}

impl VoxelInventory {
    pub fn new(slot_count: usize, hotbar_slot_count: usize) -> Result<Self, String> {
        if slot_count == 0 || slot_count > MAX_VOXEL_INVENTORY_SLOT_COUNT {
            return Err(format!(
                "voxel inventory slot count must be in 1..={}",
                MAX_VOXEL_INVENTORY_SLOT_COUNT
            ));
        }
        if hotbar_slot_count == 0 || hotbar_slot_count > slot_count {
            return Err("voxel inventory hotbar size must fit its slot array".to_owned());
        }
        Ok(Self {
            slots: vec![None; slot_count],
            hotbar_slot_count: hotbar_slot_count as u16,
            selected_hotbar_slot: 0,
        })
    }

    pub fn slots(&self) -> &[Option<ItemStack>] {
        &self.slots
    }

    pub fn hotbar_slot_count(&self) -> usize {
        usize::from(self.hotbar_slot_count)
    }

    pub fn selected_hotbar_slot(&self) -> usize {
        usize::from(self.selected_hotbar_slot)
    }

    pub fn selected_stack(&self) -> Option<&ItemStack> {
        self.slots
            .get(self.selected_hotbar_slot())
            .and_then(Option::as_ref)
    }

    pub fn selected_item_id(&self) -> Option<&NamespacedId> {
        self.selected_stack().map(|stack| &stack.item_id)
    }

    pub fn selected_tool_mining_speed(
        &self,
        registry: &VoxelItemRegistry,
        material: Option<&str>,
    ) -> f32 {
        self.selected_item_id()
            .map(|item_id| registry.mining_speed(item_id, material))
            .unwrap_or(1.0)
    }

    pub fn select_hotbar_slot(&mut self, slot: usize) -> bool {
        if slot >= self.hotbar_slot_count() {
            return false;
        }
        self.selected_hotbar_slot = slot as u16;
        true
    }

    pub fn slot(&self, index: usize) -> Option<&ItemStack> {
        self.slots.get(index).and_then(Option::as_ref)
    }

    pub fn validate(&self, registry: &VoxelItemRegistry) -> Result<(), String> {
        if self.slots.is_empty() || self.slots.len() > MAX_VOXEL_INVENTORY_SLOT_COUNT {
            return Err("voxel inventory has an invalid slot array length".to_owned());
        }
        if self.hotbar_slot_count() == 0
            || self.hotbar_slot_count() > self.slots.len()
            || self.selected_hotbar_slot() >= self.hotbar_slot_count()
        {
            return Err("voxel inventory hotbar selection is out of range".to_owned());
        }
        for (index, stack) in self.slots.iter().enumerate() {
            if let Some(stack) = stack {
                stack.validate(registry).map_err(|error| {
                    format!("voxel inventory slot {} is invalid: {}", index, error)
                })?;
            }
        }
        Ok(())
    }

    /// Existing matching stacks are filled before empty slots. Returns the uninserted count.
    pub fn insert(
        &mut self,
        item_id: &NamespacedId,
        amount: u32,
        damage: u32,
        registry: &VoxelItemRegistry,
    ) -> Result<u32, String> {
        self.validate(registry)?;
        if amount == 0 {
            return Ok(0);
        }
        if item_id == &NamespacedId::parse("minecraft:air")? {
            return Err("minecraft:air cannot be inserted into a voxel inventory".to_owned());
        }
        let definition = registry
            .definition(item_id)
            .ok_or_else(|| format!("unknown voxel item {}", item_id))?;
        match definition.max_durability {
            Some(maximum) if damage >= maximum => {
                return Err(format!(
                    "invalid durability {} for item {}",
                    damage, item_id
                ));
            }
            None if damage != 0 => {
                return Err(format!("non-durable item {} cannot have damage", item_id));
            }
            _ => {}
        }
        let stack_limit = u32::from(definition.max_stack_size);
        let mut remaining = amount;
        for slot in &mut self.slots {
            let Some(existing) = slot else { continue };
            if existing.item_id == *item_id
                && existing.damage == damage
                && existing.enchantments.is_empty()
            {
                let room = stack_limit.saturating_sub(u32::from(existing.count));
                let moved = remaining.min(room);
                existing.count += moved as u16;
                remaining -= moved;
                if remaining == 0 {
                    return Ok(0);
                }
            }
        }
        for slot in &mut self.slots {
            if slot.is_some() {
                continue;
            }
            let moved = remaining.min(stack_limit);
            *slot = Some(ItemStack {
                item_id: item_id.clone(),
                count: moved as u16,
                damage,
                enchantments: Vec::new(),
            });
            remaining -= moved;
            if remaining == 0 {
                break;
            }
        }
        Ok(remaining)
    }

    /// Removal is all-or-nothing; an insufficient request never partially consumes a stack.
    pub fn remove(
        &mut self,
        item_id: &NamespacedId,
        amount: u32,
        registry: &VoxelItemRegistry,
    ) -> Result<(), String> {
        if amount == 0 {
            return Ok(());
        }
        if item_id == &NamespacedId::parse("minecraft:air")?
            || registry.definition(item_id).is_none()
        {
            return Err(format!("unknown or non-inventory voxel item {}", item_id));
        }
        self.validate(registry)?;
        let available = self
            .slots
            .iter()
            .flatten()
            .filter(|stack| {
                stack.item_id == *item_id && stack.damage == 0 && stack.enchantments.is_empty()
            })
            .map(|stack| u32::from(stack.count))
            .sum::<u32>();
        if available < amount {
            return Err(format!(
                "voxel inventory has {} of {}, but {} are required",
                available, item_id, amount
            ));
        }
        let mut remaining = amount;
        for slot in &mut self.slots {
            let Some(stack) = slot else { continue };
            if stack.item_id != *item_id || stack.damage != 0 || !stack.enchantments.is_empty() {
                continue;
            }
            let removed = remaining.min(u32::from(stack.count));
            stack.count -= removed as u16;
            remaining -= removed;
            if stack.count == 0 {
                *slot = None;
            }
            if remaining == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Damages the selected durable item; returns true when the item breaks and its slot clears.
    pub fn add_enchantment_to_slot(
        &mut self,
        slot_index: usize,
        enchantment_id: NamespacedId,
        level: u8,
        registry: &VoxelItemRegistry,
    ) -> Result<(), String> {
        let mut staged = self.clone();
        let mut stack = staged
            .slots
            .get(slot_index)
            .and_then(Option::as_ref)
            .cloned()
            .ok_or_else(|| format!("voxel inventory slot {slot_index} is empty or out of range"))?;
        if stack.count != 1 {
            return Err("enchantments can only be applied to a single-item stack".to_owned());
        }
        stack.add_enchantment(enchantment_id, level, registry)?;
        staged.slots[slot_index] = Some(stack);
        staged.validate(registry)?;
        *self = staged;
        Ok(())
    }

    pub fn damage_selected_item(
        &mut self,
        amount: u32,
        registry: &VoxelItemRegistry,
    ) -> Result<bool, String> {
        if amount == 0 {
            return Ok(false);
        }
        self.validate(registry)?;
        let index = self.selected_hotbar_slot();
        let stack = self
            .slots
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| "selected voxel hotbar slot is empty".to_owned())?;
        let definition = registry
            .definition(&stack.item_id)
            .ok_or_else(|| format!("unknown selected voxel item {}", stack.item_id))?;
        let maximum = definition
            .max_durability
            .ok_or_else(|| format!("selected voxel item {} is not durable", stack.item_id))?;
        if stack.damage.saturating_add(amount) >= maximum {
            self.slots[index] = None;
            Ok(true)
        } else {
            self.slots[index]
                .as_mut()
                .expect("selected stack remains present")
                .damage += amount;
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> VoxelItemRegistry {
        VoxelItemRegistry::from_json(
            include_str!("../../data/voxel_item_catalogue.json"),
            VOXEL_ITEM_CATALOGUE_TARGET_VERSION,
        )
        .unwrap()
    }

    fn item_id(name: &str) -> NamespacedId {
        NamespacedId::parse(&format!("minecraft:{}", name)).unwrap()
    }

    #[test]
    fn pinned_item_catalogue_resolves_source_ids_to_namespaced_runtime_ids() {
        let registry = registry();
        assert_eq!(registry.len(), 1152);
        assert_eq!(
            registry.resolve_source_item_id(22).unwrap().to_string(),
            "minecraft:cobblestone"
        );
        assert_eq!(
            registry.resolve_source_item_id(737).unwrap().to_string(),
            "minecraft:wooden_pickaxe"
        );
        assert_eq!(
            registry.resolve_source_item_id(762).unwrap().to_string(),
            "minecraft:netherite_pickaxe"
        );
        assert!(registry.resolve_source_item_id(u32::MAX).is_err());
    }

    #[test]
    fn item_catalogue_rejects_a_changed_source_blob_fingerprint() {
        let source = include_str!("../../data/voxel_item_catalogue.json");
        let changed = source.replace(
            PINNED_VOXEL_ITEMS_GIT_BLOB_SHA1,
            "0000000000000000000000000000000000000000",
        );
        assert!(
            VoxelItemRegistry::from_json(&changed, VOXEL_ITEM_CATALOGUE_TARGET_VERSION).is_err()
        );
    }

    #[test]
    fn item_catalogue_rejects_manifest_byte_drift_before_parsing() {
        let source = include_str!("../../data/voxel_item_catalogue.json");
        let changed = source.replacen("minecraft:stone", "minecraft:stonf", 1);
        assert!(VoxelItemRegistry::from_json(&changed, "1.19.2").is_err());
    }

    #[test]
    fn pinned_enchantment_registry_resolves_silk_touch_and_fortune() {
        let registry = registry();
        assert_eq!(registry.enchantment_count(), 39);
        assert_eq!(
            registry
                .enchantment_definition(&item_id("silk_touch"))
                .unwrap()
                .max_level,
            1
        );
        assert_eq!(
            registry
                .enchantment_definition(&item_id("fortune"))
                .unwrap()
                .max_level,
            3
        );
        assert!(
            registry
                .source_enchantments_blob_sha1()
                .eq_ignore_ascii_case(PINNED_VOXEL_ENCHANTMENTS_GIT_BLOB_SHA1)
        );
    }

    #[test]
    fn item_stack_enchantments_validate_categories_levels_and_exclusions() {
        let registry = registry();
        let mut pickaxe = ItemStack::new(item_id("diamond_pickaxe"), 1, 0, &registry).unwrap();
        pickaxe
            .add_enchantment(item_id("silk_touch"), 1, &registry)
            .unwrap();
        assert_eq!(pickaxe.enchantment_level(&item_id("silk_touch")), Some(1));
        assert!(
            pickaxe
                .add_enchantment(item_id("fortune"), 3, &registry)
                .is_err()
        );
        assert_eq!(pickaxe.enchantment_level(&item_id("silk_touch")), Some(1));
        assert!(
            pickaxe
                .add_enchantment(item_id("fortune"), 4, &registry)
                .is_err()
        );
        let mut stick = ItemStack::new(item_id("stick"), 1, 0, &registry).unwrap();
        assert!(
            stick
                .add_enchantment(item_id("silk_touch"), 1, &registry)
                .is_err()
        );
        assert!(stick.enchantments.is_empty());
        let encoded = serde_json::to_string(&pickaxe).unwrap();
        let restored: ItemStack = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored, pickaxe);
        restored.validate(&registry).unwrap();
    }

    #[test]
    fn material_speed_table_uses_the_exact_source_material_key() {
        let registry = registry();
        assert_eq!(
            registry.mining_speed(&item_id("wooden_pickaxe"), Some("mineable/pickaxe")),
            2.0
        );
        assert_eq!(
            registry.mining_speed(&item_id("iron_pickaxe"), Some("mineable/pickaxe")),
            6.0
        );
        assert_eq!(
            registry.mining_speed(&item_id("netherite_axe"), Some("mineable/axe")),
            9.0
        );
        assert_eq!(
            registry.mining_speed(&item_id("iron_pickaxe"), Some("mineable/axe")),
            1.0
        );
    }

    #[test]
    fn harvest_tool_resolution_checks_false_entries_and_returns_only_eligible_tools() {
        let registry = registry();
        let tools = BTreeMap::from([(737, true), (742, true), (747, false)]);
        let resolved = registry.resolve_harvest_tool_ids(&tools).unwrap();
        assert_eq!(resolved.len(), 2);
        assert!(resolved.contains(&item_id("wooden_pickaxe")));
        assert!(resolved.contains(&item_id("stone_pickaxe")));
        assert!(!resolved.contains(&item_id("golden_pickaxe")));
    }

    #[test]
    fn block_mining_source_ids_resolve_to_runtime_items_without_numeric_runtime_handles() {
        let registry = registry();
        let mining = BlockMiningProperties {
            hardness: Some(1.5),
            blast_resistance: Some(6.0),
            diggable: Some(true),
            harvest_tools: BTreeMap::from([(737, true), (742, true), (747, false)]),
            drop_item_numeric_ids: vec![22],
            material: Some("mineable/pickaxe".to_owned()),
        };
        let resolved = registry.resolve_block_mining_properties(&mining).unwrap();
        assert_eq!(resolved.hardness, Some(1.5));
        assert_eq!(resolved.material.as_deref(), Some("mineable/pickaxe"));
        assert!(resolved.harvest_tools.contains(&item_id("wooden_pickaxe")));
        assert!(resolved.harvest_tools.contains(&item_id("stone_pickaxe")));
        assert!(!resolved.harvest_tools.contains(&item_id("golden_pickaxe")));
        assert!(resolved.can_harvest_with(Some(&item_id("stone_pickaxe"))));
        assert!(!resolved.can_harvest_with(Some(&item_id("golden_pickaxe"))));
        assert!(!resolved.can_harvest_with(None));
        assert_eq!(resolved.drop_items, vec![item_id("cobblestone")]);

        let no_eligible_tools = BlockMiningProperties {
            harvest_tools: BTreeMap::from([(747, false)]),
            ..BlockMiningProperties::default()
        };
        let resolved = registry
            .resolve_block_mining_properties(&no_eligible_tools)
            .unwrap();
        assert!(!resolved.can_harvest_with(Some(&item_id("golden_pickaxe"))));
        assert!(!resolved.can_harvest_with(None));
    }

    #[test]
    fn target_block_mining_semantics_preserve_absent_vs_required_harvest_tools() {
        let registry = registry();
        let dirt = registry
            .resolve_target_mining_properties(0.5, 0.5, true, None, &[15], "mineable/shovel")
            .unwrap();
        assert!(!dirt.requires_harvest_tool);
        assert!(dirt.can_harvest_with(None));

        let stone = registry
            .resolve_target_mining_properties(
                1.5,
                6.0,
                true,
                Some(&[737, 742, 747, 752, 757, 762]),
                &[22],
                "mineable/pickaxe",
            )
            .unwrap();
        assert!(stone.requires_harvest_tool);
        assert!(stone.can_harvest_with(Some(&item_id("wooden_pickaxe"))));
        assert!(!stone.can_harvest_with(Some(&item_id("wooden_shovel"))));
        assert!(!stone.can_harvest_with(None));

        let no_valid_tool = registry
            .resolve_target_mining_properties(1.5, 6.0, true, Some(&[]), &[22], "mineable/pickaxe")
            .unwrap();
        assert!(!no_valid_tool.can_harvest_with(None));
        assert!(!no_valid_tool.can_harvest_with(Some(&item_id("wooden_pickaxe"))));
    }

    #[test]
    fn inventory_slot_enchantment_requires_a_single_item_stack() {
        let registry = registry();
        let mut inventory = VoxelInventory::default();
        inventory
            .insert(&item_id("stone"), 2, 0, &registry)
            .unwrap();
        assert!(
            inventory
                .add_enchantment_to_slot(0, item_id("silk_touch"), 1, &registry,)
                .is_err()
        );
        assert!(inventory.slot(0).unwrap().enchantments.is_empty());

        inventory
            .insert(&item_id("diamond_pickaxe"), 1, 0, &registry)
            .unwrap();
        inventory
            .add_enchantment_to_slot(1, item_id("silk_touch"), 1, &registry)
            .unwrap();
        assert_eq!(
            inventory
                .slot(1)
                .unwrap()
                .enchantment_level(&item_id("silk_touch")),
            Some(1)
        );
        inventory.validate(&registry).unwrap();
    }

    #[test]
    fn inventory_insertion_merges_before_empty_slots_and_returns_remainder() {
        let registry = registry();
        let stone = item_id("stone");
        let mut inventory = VoxelInventory::new(2, 2).unwrap();
        assert_eq!(inventory.insert(&stone, 70, 0, &registry).unwrap(), 0);
        assert_eq!(inventory.slot(0).unwrap().count, 64);
        assert_eq!(inventory.slot(1).unwrap().count, 6);
        assert_eq!(inventory.insert(&stone, 60, 0, &registry).unwrap(), 2);
        assert_eq!(inventory.slot(0).unwrap().count, 64);
        assert_eq!(inventory.slot(1).unwrap().count, 64);
        assert!(inventory.select_hotbar_slot(1));
        assert_eq!(inventory.selected_stack().unwrap().count, 64);
        assert!(!inventory.select_hotbar_slot(2));
        assert_eq!(inventory.selected_hotbar_slot(), 1);
    }

    #[test]
    fn inventory_remove_is_all_or_nothing_and_durable_tools_break_cleanly() {
        let registry = registry();
        let stone = item_id("stone");
        let pickaxe = item_id("iron_pickaxe");
        let mut inventory = VoxelInventory::new(3, 2).unwrap();
        inventory.insert(&stone, 12, 0, &registry).unwrap();
        assert!(inventory.remove(&stone, 13, &registry).is_err());
        assert_eq!(inventory.slot(0).unwrap().count, 12);
        inventory.remove(&stone, 5, &registry).unwrap();
        assert_eq!(inventory.slot(0).unwrap().count, 7);
        inventory.insert(&pickaxe, 1, 249, &registry).unwrap();
        assert!(inventory.select_hotbar_slot(1));
        assert!(inventory.damage_selected_item(1, &registry).unwrap());
        assert!(inventory.selected_stack().is_none());
    }

    #[test]
    fn inventory_rejects_air_unknown_items_invalid_damage_and_invalid_hotbar() {
        let registry = registry();
        let mut inventory = VoxelInventory::default();
        assert!(inventory.insert(&item_id("air"), 1, 0, &registry).is_err());
        assert!(
            inventory
                .insert(&item_id("stone"), 1, 1, &registry)
                .is_err()
        );
        assert!(
            inventory
                .insert(&item_id("not_in_registry"), 1, 0, &registry)
                .is_err()
        );
        assert!(VoxelInventory::new(2, 3).is_err());
        assert!(VoxelInventory::new(0, 0).is_err());
    }
}
