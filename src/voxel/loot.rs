use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::{BlockStateKey, ItemStack, NamespacedId, VoxelItemRegistry};

pub const VOXEL_LOOT_CATALOGUE_SCHEMA_VERSION: u32 = 1;
pub const PINNED_MINECRAFT_1_19_2_BLOCK_LOOT_TABLE_COUNT: usize = 869;
pub const PINNED_MINECRAFT_1_19_2_SUPPORTED_LOOT_TABLE_COUNT: usize = 745;
pub const PINNED_MINECRAFT_1_19_2_BLOCKED_LOOT_TABLE_COUNT: usize = 124;
/// FNV-1a-64 over the exact generated JSON bytes; source authenticity is anchored by the
/// official client SHA-256, while this hash detects manifest drift and accidental edits.
pub const PINNED_VOXEL_LOOT_CATALOGUE_FNV1A64: u64 = 0xf28beeb1808527a6;
pub const PINNED_MINECRAFT_1_19_2_CLIENT_SHA256: &str =
    "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db";
pub const PINNED_MINECRAFT_1_19_2_CLIENT_SHA1: &str = "055b30d860ead928cba3849ba920c88b6950b654";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LootCatalogueDocument {
    schema_version: u32,
    target_minecraft_version: String,
    source: LootCatalogueSource,
    summary: LootCatalogueSummary,
    entries: Vec<LootCatalogueEntry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LootCatalogueSource {
    #[serde(rename = "type")]
    kind: String,
    version: String,
    client_jar_sha256: String,
    client_download_sha1: String,
    entry_root: String,
    evaluation_context: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LootCatalogueSummary {
    block_loot_table_count: usize,
    supported_subset_count: usize,
    blocked_count: usize,
    numeric_item_ids_used_as_runtime_handles: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LootCatalogueEntry {
    block_id: String,
    source_path: String,
    source_sha256: String,
    status: String,
    #[serde(default)]
    table: Option<Value>,
    #[serde(default)]
    blocking_reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoxelLootDrop {
    pub item_id: NamespacedId,
    pub count: u32,
}

#[derive(Clone, Debug)]
struct LootEntry {
    source_path: String,
    source_sha256: String,
    table: Option<Value>,
    blocking_reasons: Vec<String>,
}

/// Pinned vanilla block loot tables with an explicit supported evaluator boundary.
#[derive(Clone, Debug, Default)]
pub struct VoxelLootRegistry {
    by_block: BTreeMap<NamespacedId, LootEntry>,
    target_version: String,
    source_client_sha256: String,
}

impl VoxelLootRegistry {
    pub fn from_json(
        source: &str,
        expected_target_version: &str,
        items: &VoxelItemRegistry,
    ) -> Result<Self, String> {
        if fnv1a64(source.as_bytes()) != PINNED_VOXEL_LOOT_CATALOGUE_FNV1A64 {
            return Err(
                "voxel loot catalogue bytes differ from the pinned generated manifest".to_owned(),
            );
        }
        let document: LootCatalogueDocument = serde_json::from_str(source)
            .map_err(|error| format!("could not parse voxel loot catalogue: {error}"))?;
        if document.schema_version != VOXEL_LOOT_CATALOGUE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported voxel loot catalogue schema {}; expected {}",
                document.schema_version, VOXEL_LOOT_CATALOGUE_SCHEMA_VERSION
            ));
        }
        if document.target_minecraft_version != expected_target_version
            || document.target_minecraft_version != "1.19.2"
        {
            return Err(format!(
                "voxel loot catalogue targets Minecraft {}, expected {}",
                document.target_minecraft_version, expected_target_version
            ));
        }
        if document.source.kind != "pinned_official_client_jar"
            || document.source.version != document.target_minecraft_version
            || !document
                .source
                .client_jar_sha256
                .eq_ignore_ascii_case(PINNED_MINECRAFT_1_19_2_CLIENT_SHA256)
            || !document
                .source
                .client_download_sha1
                .eq_ignore_ascii_case(PINNED_MINECRAFT_1_19_2_CLIENT_SHA1)
            || document.source.entry_root != "data/minecraft/loot_tables/blocks/"
            || document.source.evaluation_context
                != "player_mining_without_explosion; deterministic Silk Touch is supported by persisted item stacks; Fortune and stochastic bonus contexts remain blocked"
        {
            return Err(
                "voxel loot catalogue source provenance is incomplete or not pinned".to_owned(),
            );
        }
        if document.summary.numeric_item_ids_used_as_runtime_handles {
            return Err(
                "loot catalogue must not use numeric item IDs as runtime handles".to_owned(),
            );
        }
        if document.summary.block_loot_table_count != PINNED_MINECRAFT_1_19_2_BLOCK_LOOT_TABLE_COUNT
            || document.summary.supported_subset_count
                != PINNED_MINECRAFT_1_19_2_SUPPORTED_LOOT_TABLE_COUNT
            || document.summary.blocked_count != PINNED_MINECRAFT_1_19_2_BLOCKED_LOOT_TABLE_COUNT
        {
            return Err(
                "voxel loot catalogue counts differ from the audited pinned 1.19.2 disposition"
                    .to_owned(),
            );
        }

        let mut registry = Self {
            target_version: document.target_minecraft_version,
            source_client_sha256: document.source.client_jar_sha256,
            ..Self::default()
        };
        let mut supported = 0_usize;
        let mut blocked = 0_usize;
        for entry in document.entries {
            let block_id = NamespacedId::parse(&entry.block_id)?;
            if block_id.namespace() != "minecraft" || block_id.canonicalized()? != block_id {
                return Err(format!(
                    "loot table has a non-canonical target block ID {}",
                    block_id
                ));
            }
            let expected_path =
                format!("data/minecraft/loot_tables/blocks/{}.json", block_id.path());
            if entry.source_path != expected_path || !is_sha256(&entry.source_sha256) {
                return Err(format!("loot table provenance is invalid for {}", block_id));
            }
            let (table, blocking_reasons) = match entry.status.as_str() {
                "supported_subset" => {
                    let table = entry.table.ok_or_else(|| {
                        format!("supported loot table {} has no table payload", block_id)
                    })?;
                    if !entry.blocking_reasons.is_empty() {
                        return Err(format!(
                            "supported loot table {} also declares blockers",
                            block_id
                        ));
                    }
                    validate_supported_table(&table, &block_id, items)?;
                    supported += 1;
                    (Some(table), Vec::new())
                }
                "blocked" => {
                    if entry.table.is_some() || entry.blocking_reasons.is_empty() {
                        return Err(format!(
                            "blocked loot table {} has an invalid payload/disposition",
                            block_id
                        ));
                    }
                    blocked += 1;
                    (None, entry.blocking_reasons)
                }
                other => {
                    return Err(format!(
                        "loot table {} has unknown status '{}'",
                        block_id, other
                    ));
                }
            };
            if registry
                .by_block
                .insert(
                    block_id.clone(),
                    LootEntry {
                        source_path: entry.source_path,
                        source_sha256: entry.source_sha256,
                        table,
                        blocking_reasons,
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate block loot table for {}", block_id));
            }
        }
        if document.summary.block_loot_table_count != registry.by_block.len()
            || document.summary.supported_subset_count != supported
            || document.summary.blocked_count != blocked
            || registry.by_block.len() != supported + blocked
        {
            return Err(
                "voxel loot catalogue summary does not match its validated records".to_owned(),
            );
        }
        Ok(registry)
    }

    pub fn target_version(&self) -> &str {
        &self.target_version
    }

    pub fn source_client_sha256(&self) -> &str {
        &self.source_client_sha256
    }

    pub fn len(&self) -> usize {
        self.by_block.len()
    }

    pub fn supported_count(&self) -> usize {
        self.by_block
            .values()
            .filter(|entry| entry.table.is_some())
            .count()
    }

    pub fn is_supported(&self, block_id: &NamespacedId) -> bool {
        self.by_block
            .get(block_id)
            .is_some_and(|entry| entry.table.is_some())
    }

    pub fn blocking_reasons(&self, block_id: &NamespacedId) -> Option<&[String]> {
        self.by_block
            .get(block_id)
            .filter(|entry| entry.table.is_none())
            .map(|entry| entry.blocking_reasons.as_slice())
    }

    pub fn source_record(&self, block_id: &NamespacedId) -> Option<(&str, &str)> {
        self.by_block
            .get(block_id)
            .map(|entry| (entry.source_path.as_str(), entry.source_sha256.as_str()))
    }

    /// Evaluates the admitted deterministic subset in a player-mining context (no explosion).
    /// Deterministic Silk Touch match-tool alternatives are evaluated from persisted ItemStack
    /// enchantments. Loot tables outside the supported subset fail closed.
    pub fn evaluate_player_break(
        &self,
        state: &BlockStateKey,
        selected_tool: Option<&ItemStack>,
        items: &VoxelItemRegistry,
    ) -> Result<Vec<VoxelLootDrop>, String> {
        let entry = self
            .by_block
            .get(&state.block_id)
            .ok_or_else(|| format!("no pinned block loot table exists for {}", state.block_id))?;
        let table = entry.table.as_ref().ok_or_else(|| {
            format!(
                "block loot table for {} is blocked: {}",
                state.block_id,
                entry.blocking_reasons.join("; ")
            )
        })?;
        if !conditions_match(table.get("conditions"), state, selected_tool)? {
            return Ok(Vec::new());
        }
        let mut drops = Vec::new();
        for pool in table
            .get("pools")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("loot table for {} has no pools", state.block_id))?
        {
            if !conditions_match(pool.get("conditions"), state, selected_tool)? {
                continue;
            }
            let roots = pool
                .get("entries")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("loot pool for {} has no entries", state.block_id))?;
            let root = roots
                .first()
                .ok_or_else(|| format!("loot pool for {} is empty", state.block_id))?;
            if let Some(mut drop) = evaluate_entry(root, state, selected_tool, items)? {
                apply_drop_functions(&mut drop, pool.get("functions"), state, selected_tool)?;
                if drop.count > 0 {
                    drops.push(drop);
                }
            }
        }
        Ok(drops)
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

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_supported_table(
    table: &Value,
    block_id: &NamespacedId,
    items: &VoxelItemRegistry,
) -> Result<(), String> {
    if table.get("type").and_then(Value::as_str) != Some("minecraft:block") {
        return Err(format!(
            "supported loot table {} is not a block table",
            block_id
        ));
    }
    let pools = table
        .get("pools")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("supported loot table {} has no pool array", block_id))?;
    if pools.is_empty() {
        return Err(format!("supported loot table {} has no pools", block_id));
    }
    for pool in pools {
        if pool.get("rolls").and_then(Value::as_f64) != Some(1.0)
            || pool
                .get("bonus_rolls")
                .filter(|value| !value.is_null())
                .is_some_and(|value| value.as_f64() != Some(0.0))
        {
            return Err(format!(
                "supported loot table {} has non-fixed pool rolls",
                block_id
            ));
        }
        validate_conditions(pool.get("conditions"), block_id, items)?;
        if let Some(functions) = pool
            .get("functions")
            .and_then(Value::as_array)
            .filter(|functions| !functions.is_empty())
        {
            validate_functions(&Value::Array(functions.clone()), block_id, items)?;
        }
        let entries = pool
            .get("entries")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("supported loot table {} has no entries", block_id))?;
        if entries.len() != 1 {
            return Err(format!(
                "supported loot table {} has non-deterministic entry roots",
                block_id
            ));
        }
        validate_entry(&entries[0], block_id, items)?;
    }
    if table
        .get("functions")
        .and_then(Value::as_array)
        .is_some_and(|functions| !functions.is_empty())
    {
        return Err(format!(
            "supported loot table {} has unmodelled root functions",
            block_id
        ));
    }
    validate_conditions(table.get("conditions"), block_id, items)
}

fn validate_entry(
    entry: &Value,
    block_id: &NamespacedId,
    items: &VoxelItemRegistry,
) -> Result<(), String> {
    if entry
        .get("weight")
        .filter(|weight| !weight.is_null())
        .is_some_and(|weight| weight.as_f64() != Some(1.0))
    {
        return Err(format!("loot table {} uses weighted entries", block_id));
    }
    if entry
        .get("quality")
        .filter(|quality| !quality.is_null())
        .is_some_and(|quality| quality.as_f64() != Some(0.0))
    {
        return Err(format!(
            "loot table {} uses non-zero entry quality",
            block_id
        ));
    }
    validate_conditions(entry.get("conditions"), block_id, items)?;
    match entry.get("type").and_then(Value::as_str) {
        Some("minecraft:item") => {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("loot item in {} has no name", block_id))?;
            let item_id = NamespacedId::parse(name)?;
            if items.definition(&item_id).is_none() {
                return Err(format!(
                    "loot table {} references unknown item {}",
                    block_id, item_id
                ));
            }
            if let Some(functions) = entry
                .get("functions")
                .and_then(Value::as_array)
                .filter(|functions| !functions.is_empty())
            {
                validate_functions(&Value::Array(functions.clone()), block_id, items)?;
            }
        }
        Some("minecraft:alternatives") => {
            let children = entry
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("alternatives entry in {} has no children", block_id))?;
            if children.is_empty() {
                return Err(format!("alternatives entry in {} is empty", block_id));
            }
            for child in children {
                validate_entry(child, block_id, items)?;
            }
            if entry
                .get("functions")
                .and_then(Value::as_array)
                .is_some_and(|functions| !functions.is_empty())
            {
                return Err(format!(
                    "alternatives entry in {} has unmodelled functions",
                    block_id
                ));
            }
        }
        other => {
            return Err(format!(
                "loot table {} uses unsupported entry type {:?}",
                block_id, other
            ));
        }
    }
    Ok(())
}

fn validate_conditions(
    conditions: Option<&Value>,
    block_id: &NamespacedId,
    items: &VoxelItemRegistry,
) -> Result<(), String> {
    let Some(conditions) = conditions else {
        return Ok(());
    };
    let conditions = conditions
        .as_array()
        .ok_or_else(|| format!("conditions in {} are not an array", block_id))?;
    for condition in conditions {
        match condition.get("condition").and_then(Value::as_str) {
            Some("minecraft:survives_explosion") => {}
            Some("minecraft:match_tool") => {
                let predicate = condition
                    .get("predicate")
                    .and_then(Value::as_object)
                    .ok_or_else(|| {
                        format!("match_tool in {} lacks a predicate object", block_id)
                    })?;
                if predicate
                    .keys()
                    .any(|key| key != "items" && key != "enchantments")
                {
                    return Err(format!(
                        "match_tool in {} contains unsupported predicate keys",
                        block_id
                    ));
                }
                let item_values = predicate.get("items");
                let enchantment_values = predicate.get("enchantments");
                if item_values.is_none() && enchantment_values.is_none() {
                    return Err(format!(
                        "match_tool in {} has no supported item/enchantment predicate",
                        block_id
                    ));
                }
                let items_ok = if let Some(value) = item_values {
                    let values = value.as_array().ok_or_else(|| {
                        format!("match_tool items in {} are not an array", block_id)
                    })?;
                    for item in values {
                        let item_name = item.as_str().ok_or_else(|| {
                            format!("match_tool item in {} is not a string", block_id)
                        })?;
                        let item_id = NamespacedId::parse(item_name)?;
                        if items.definition(&item_id).is_none() {
                            return Err(format!(
                                "match_tool in {} references unknown item {}",
                                block_id, item_id
                            ));
                        }
                    }
                    true
                } else {
                    true
                };
                let enchantments_ok = if let Some(value) = enchantment_values {
                    let enchantments = value.as_array().ok_or_else(|| {
                        format!("match_tool enchantments in {} are not an array", block_id)
                    })?;
                    for enchantment in enchantments {
                        if enchantment.get("enchantment").and_then(Value::as_str)
                            != Some("minecraft:silk_touch")
                        {
                            return Err(format!(
                                "match_tool in {} references an unsupported enchantment",
                                block_id
                            ));
                        }
                        let levels = enchantment
                            .get("levels")
                            .and_then(Value::as_object)
                            .ok_or_else(|| {
                                format!("match_tool Silk Touch levels in {} are invalid", block_id)
                            })?;
                        for bound in ["min", "max"] {
                            if let Some(level) = levels.get(bound) {
                                if level.as_u64() != Some(1) {
                                    return Err(format!(
                                        "match_tool Silk Touch level in {} is outside the supported range",
                                        block_id
                                    ));
                                }
                            }
                        }
                    }
                    true
                } else {
                    true
                };
                if !items_ok || !enchantments_ok {
                    return Err(format!(
                        "match_tool in {} exceeds the supported item/Silk Touch predicate",
                        block_id
                    ));
                }
            }
            Some("minecraft:block_state_property") => {
                let block = condition
                    .get("block")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("block_state_property in {} has no block", block_id))?;
                if block != block_id.to_string() {
                    return Err(format!(
                        "block_state_property in {} has a foreign block identity",
                        block_id
                    ));
                }
                let properties = condition
                    .get("properties")
                    .and_then(Value::as_object)
                    .ok_or_else(|| {
                        format!(
                            "block_state_property in {} has no property object",
                            block_id
                        )
                    })?;
                if properties.iter().any(|(_, value)| value.as_str().is_none()) {
                    return Err(format!(
                        "block_state_property in {} has non-string property values",
                        block_id
                    ));
                }
            }
            Some("minecraft:inverted") => {
                let term = condition
                    .get("term")
                    .ok_or_else(|| format!("inverted condition in {} has no term", block_id))?;
                validate_conditions(Some(&Value::Array(vec![term.clone()])), block_id, items)?;
            }
            Some("minecraft:alternative") => {
                let terms = condition
                    .get("terms")
                    .and_then(Value::as_array)
                    .ok_or_else(|| format!("alternative condition in {} has no terms", block_id))?;
                if terms.is_empty() {
                    return Err(format!("alternative condition in {} is empty", block_id));
                }
                for term in terms {
                    validate_conditions(Some(&Value::Array(vec![term.clone()])), block_id, items)?;
                }
            }
            other => {
                return Err(format!(
                    "loot condition {:?} in {} is not supported",
                    other, block_id
                ));
            }
        }
    }
    Ok(())
}

fn validate_functions(
    functions: &Value,
    block_id: &NamespacedId,
    items: &VoxelItemRegistry,
) -> Result<(), String> {
    let functions = functions
        .as_array()
        .ok_or_else(|| format!("functions in {} are not an array", block_id))?;
    for function in functions {
        validate_conditions(function.get("conditions"), block_id, items)?;
        match function.get("function").and_then(Value::as_str) {
            Some("minecraft:explosion_decay") => {}
            Some("minecraft:set_count") => {
                let count = function
                    .get("count")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| format!("set_count in {} is not a constant", block_id))?;
                if !count.is_finite() || count < 0.0 || count > 64.0 || count.fract() != 0.0 {
                    return Err(format!(
                        "set_count in {} is outside integer stack bounds",
                        block_id
                    ));
                }
                if function
                    .get("add")
                    .is_some_and(|add| add.as_bool().is_none())
                {
                    return Err(format!("set_count add flag in {} is invalid", block_id));
                }
            }
            Some("minecraft:limit_count") => {
                let limit = function
                    .get("limit")
                    .and_then(Value::as_object)
                    .ok_or_else(|| format!("limit_count in {} has no limit object", block_id))?;
                for bound in ["min", "max"] {
                    if let Some(value) = limit.get(bound) {
                        let number = value.as_f64().ok_or_else(|| {
                            format!("limit_count in {} has invalid {}", block_id, bound)
                        })?;
                        if !number.is_finite()
                            || number < 0.0
                            || number > 64.0
                            || number.fract() != 0.0
                        {
                            return Err(format!(
                                "limit_count in {} exceeds integer stack bounds",
                                block_id
                            ));
                        }
                    }
                }
            }
            other => {
                return Err(format!(
                    "loot function {:?} in {} is not supported",
                    other, block_id
                ));
            }
        }
    }
    Ok(())
}

fn conditions_match(
    conditions: Option<&Value>,
    state: &BlockStateKey,
    selected_tool: Option<&ItemStack>,
) -> Result<bool, String> {
    let Some(conditions) = conditions else {
        return Ok(true);
    };
    for condition in conditions
        .as_array()
        .ok_or_else(|| "loot conditions are not an array".to_owned())?
    {
        if !condition_matches(condition, state, selected_tool)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn condition_matches(
    condition: &Value,
    state: &BlockStateKey,
    selected_tool: Option<&ItemStack>,
) -> Result<bool, String> {
    match condition.get("condition").and_then(Value::as_str) {
        Some("minecraft:survives_explosion") => Ok(true),
        Some("minecraft:match_tool") => {
            let predicate = condition
                .get("predicate")
                .ok_or_else(|| "match_tool lacks predicate".to_owned())?;
            let Some(selected_tool) = selected_tool else {
                return Ok(false);
            };
            let selected_tool_string = selected_tool.item_id.to_string();
            let item_match =
                predicate
                    .get("items")
                    .and_then(Value::as_array)
                    .map_or(true, |items| {
                        items
                            .iter()
                            .any(|item| item.as_str() == Some(selected_tool_string.as_str()))
                    });
            let enchantment_match = predicate
                .get("enchantments")
                .and_then(Value::as_array)
                .map_or(true, |enchantments| {
                    enchantments.iter().all(|predicate| {
                        let Some(enchantment) =
                            predicate.get("enchantment").and_then(Value::as_str)
                        else {
                            return false;
                        };
                        let Ok(enchantment_id) = NamespacedId::parse(enchantment) else {
                            return false;
                        };
                        let Some(level) = selected_tool.enchantment_level(&enchantment_id) else {
                            return false;
                        };
                        let levels = predicate.get("levels");
                        levels.is_none_or(|levels| {
                            levels.get("min").map_or(true, |min| {
                                min.as_u64().is_some_and(|min| u64::from(level) >= min)
                            }) && levels.get("max").map_or(true, |max| {
                                max.as_u64().is_some_and(|max| u64::from(level) <= max)
                            })
                        })
                    })
                });
            Ok(item_match && enchantment_match)
        }
        Some("minecraft:block_state_property") => {
            let block = condition
                .get("block")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if block != state.block_id.to_string() {
                return Ok(false);
            }
            let properties = condition
                .get("properties")
                .and_then(Value::as_object)
                .ok_or_else(|| "block_state_property has no properties".to_owned())?;
            Ok(properties.iter().all(|(name, value)| {
                value
                    .as_str()
                    .is_some_and(|expected| state.property(name) == Some(expected))
            }))
        }
        Some("minecraft:inverted") => {
            let term = condition
                .get("term")
                .ok_or_else(|| "inverted condition has no term".to_owned())?;
            Ok(!condition_matches(term, state, selected_tool)?)
        }
        Some("minecraft:alternative") => {
            let terms = condition
                .get("terms")
                .and_then(Value::as_array)
                .ok_or_else(|| "alternative condition has no terms".to_owned())?;
            for term in terms {
                if condition_matches(term, state, selected_tool)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        other => Err(format!(
            "loot condition {:?} reached an evaluator that did not admit it",
            other
        )),
    }
}

fn apply_drop_functions(
    drop: &mut VoxelLootDrop,
    functions: Option<&Value>,
    state: &BlockStateKey,
    selected_tool: Option<&ItemStack>,
) -> Result<(), String> {
    let Some(functions) = functions else {
        return Ok(());
    };
    let functions = functions
        .as_array()
        .ok_or_else(|| "loot functions are not an array".to_owned())?;
    for function in functions {
        if !conditions_match(function.get("conditions"), state, selected_tool)? {
            continue;
        }
        match function.get("function").and_then(Value::as_str) {
            Some("minecraft:explosion_decay") => {}
            Some("minecraft:set_count") => {
                let raw = function
                    .get("count")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "set_count is not numeric".to_owned())?;
                if !raw.is_finite() || raw < 0.0 || raw > 64.0 || raw.fract() != 0.0 {
                    return Err("set_count is outside integer stack bounds".to_owned());
                }
                let count = raw as u32;
                drop.count = if function
                    .get("add")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    drop.count.saturating_add(count)
                } else {
                    count
                };
            }
            Some("minecraft:limit_count") => {
                let limit = function
                    .get("limit")
                    .and_then(Value::as_object)
                    .ok_or_else(|| "limit_count has no limit object".to_owned())?;
                if let Some(min) = limit.get("min") {
                    let raw = min
                        .as_f64()
                        .ok_or_else(|| "limit_count minimum is not numeric".to_owned())?;
                    if !raw.is_finite() || raw < 0.0 || raw > 64.0 || raw.fract() != 0.0 {
                        return Err(
                            "limit_count minimum is outside integer stack bounds".to_owned()
                        );
                    }
                    drop.count = drop.count.max(raw as u32);
                }
                if let Some(max) = limit.get("max") {
                    let raw = max
                        .as_f64()
                        .ok_or_else(|| "limit_count maximum is not numeric".to_owned())?;
                    if !raw.is_finite() || raw < 0.0 || raw > 64.0 || raw.fract() != 0.0 {
                        return Err(
                            "limit_count maximum is outside integer stack bounds".to_owned()
                        );
                    }
                    drop.count = drop.count.min(raw as u32);
                }
            }
            other => {
                return Err(format!(
                    "unadmitted loot function {:?} reached evaluator",
                    other
                ));
            }
        }
    }
    Ok(())
}

fn evaluate_entry(
    entry: &Value,
    state: &BlockStateKey,
    selected_tool: Option<&ItemStack>,
    items: &VoxelItemRegistry,
) -> Result<Option<VoxelLootDrop>, String> {
    if !conditions_match(entry.get("conditions"), state, selected_tool)? {
        return Ok(None);
    }
    match entry.get("type").and_then(Value::as_str) {
        Some("minecraft:alternatives") => {
            let children = entry
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| "alternatives entry has no children".to_owned())?;
            for child in children {
                if let Some(drop) = evaluate_entry(child, state, selected_tool, items)? {
                    return Ok(Some(drop));
                }
            }
            Ok(None)
        }
        Some("minecraft:item") => {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "item loot entry has no name".to_owned())?;
            let item_id = NamespacedId::parse(name)?;
            if items.definition(&item_id).is_none() {
                return Err(format!("loot entry references unknown item {}", item_id));
            }
            let mut count = 1_u32;
            if let Some(functions) = entry.get("functions").and_then(Value::as_array) {
                for function in functions {
                    if !conditions_match(function.get("conditions"), state, selected_tool)? {
                        continue;
                    }
                    match function.get("function").and_then(Value::as_str) {
                        Some("minecraft:explosion_decay") => {}
                        Some("minecraft:set_count") => {
                            let raw_count = function
                                .get("count")
                                .and_then(Value::as_f64)
                                .ok_or_else(|| "set_count is not a numeric constant".to_owned())?;
                            if !raw_count.is_finite()
                                || raw_count < 0.0
                                || raw_count > 64.0
                                || raw_count.fract() != 0.0
                            {
                                return Err(
                                    "set_count is outside integer item stack bounds".to_owned()
                                );
                            }
                            let next = raw_count as u32;
                            count = if function
                                .get("add")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                            {
                                count.saturating_add(next)
                            } else {
                                next
                            };
                        }
                        Some("minecraft:limit_count") => {
                            let limit = function
                                .get("limit")
                                .and_then(Value::as_object)
                                .ok_or_else(|| "limit_count has no limit object".to_owned())?;
                            if let Some(min) = limit.get("min") {
                                let min = min.as_f64().ok_or_else(|| {
                                    "limit_count minimum is not numeric".to_owned()
                                })?;
                                if !min.is_finite() || min < 0.0 || min > 64.0 || min.fract() != 0.0
                                {
                                    return Err(
                                        "limit_count minimum is outside integer stack bounds"
                                            .to_owned(),
                                    );
                                }
                                count = count.max(min as u32);
                            }
                            if let Some(max) = limit.get("max") {
                                let max = max.as_f64().ok_or_else(|| {
                                    "limit_count maximum is not numeric".to_owned()
                                })?;
                                if !max.is_finite() || max < 0.0 || max > 64.0 || max.fract() != 0.0
                                {
                                    return Err(
                                        "limit_count maximum is outside integer stack bounds"
                                            .to_owned(),
                                    );
                                }
                                count = count.min(max as u32);
                            }
                        }
                        other => {
                            return Err(format!(
                                "unadmitted loot function {:?} reached evaluator",
                                other
                            ));
                        }
                    }
                }
            }
            if count == 0 {
                Ok(None)
            } else {
                Ok(Some(VoxelLootDrop { item_id, count }))
            }
        }
        other => Err(format!(
            "unadmitted loot entry type {:?} reached evaluator",
            other
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registries() -> (VoxelItemRegistry, VoxelLootRegistry) {
        let items = VoxelItemRegistry::from_json(
            include_str!("../../data/voxel_item_catalogue.json"),
            "1.19.2",
        )
        .unwrap();
        let loot = VoxelLootRegistry::from_json(
            include_str!("../../data/voxel_loot_catalogue.json"),
            "1.19.2",
            &items,
        )
        .unwrap();
        (items, loot)
    }

    #[test]
    fn loot_catalogue_rejects_manifest_byte_drift_before_parsing() {
        let (items, _) = registries();
        let source = include_str!("../../data/voxel_loot_catalogue.json");
        let changed = source.replacen("minecraft:stone", "minecraft:stonf", 1);
        assert!(VoxelLootRegistry::from_json(&changed, "1.19.2", &items).is_err());
    }

    #[test]
    fn simple_block_loot_uses_exact_pinned_item_id_and_fixed_count() {
        let (items, loot) = registries();
        let granite = loot
            .evaluate_player_break(
                &BlockStateKey::simple("minecraft:granite").unwrap(),
                None,
                &items,
            )
            .unwrap();
        assert_eq!(
            granite,
            vec![VoxelLootDrop {
                item_id: NamespacedId::parse("minecraft:granite").unwrap(),
                count: 1
            }]
        );
        let dirt = loot
            .evaluate_player_break(
                &BlockStateKey::simple("minecraft:dirt").unwrap(),
                None,
                &items,
            )
            .unwrap();
        assert_eq!(
            dirt,
            vec![VoxelLootDrop {
                item_id: NamespacedId::parse("minecraft:dirt").unwrap(),
                count: 1
            }]
        );
    }

    #[test]
    fn stone_alternatives_choose_cobblestone_without_silk_touch() {
        let (items, loot) = registries();
        let stone = loot
            .evaluate_player_break(
                &BlockStateKey::simple("minecraft:stone").unwrap(),
                None,
                &items,
            )
            .unwrap();
        assert_eq!(
            stone,
            vec![VoxelLootDrop {
                item_id: NamespacedId::parse("minecraft:cobblestone").unwrap(),
                count: 1
            }]
        );
        let iron_ore = loot.evaluate_player_break(
            &BlockStateKey::simple("minecraft:iron_ore").unwrap(),
            None,
            &items,
        );
        assert!(iron_ore.is_err());
    }

    #[test]
    fn glass_requires_silk_touch_and_does_not_fabricate_a_drop() {
        let (items, loot) = registries();
        let glass = loot
            .evaluate_player_break(
                &BlockStateKey::simple("minecraft:glass").unwrap(),
                None,
                &items,
            )
            .unwrap();
        assert!(glass.is_empty());
    }

    #[test]
    fn silk_touch_enchantment_activates_only_the_pinned_match_tool_alternative() {
        let (items, loot) = registries();
        let mut tool = ItemStack::new(
            NamespacedId::parse("minecraft:diamond_pickaxe").unwrap(),
            1,
            0,
            &items,
        )
        .unwrap();
        tool.add_enchantment(
            NamespacedId::parse("minecraft:silk_touch").unwrap(),
            1,
            &items,
        )
        .unwrap();

        let glass = loot
            .evaluate_player_break(
                &BlockStateKey::simple("minecraft:glass").unwrap(),
                Some(&tool),
                &items,
            )
            .unwrap();
        assert_eq!(
            glass,
            vec![VoxelLootDrop {
                item_id: NamespacedId::parse("minecraft:glass").unwrap(),
                count: 1,
            }]
        );

        let stone = loot
            .evaluate_player_break(
                &BlockStateKey::simple("minecraft:stone").unwrap(),
                Some(&tool),
                &items,
            )
            .unwrap();
        assert_eq!(
            stone,
            vec![VoxelLootDrop {
                item_id: NamespacedId::parse("minecraft:stone").unwrap(),
                count: 1,
            }]
        );
    }

    #[test]
    fn blocked_or_unknown_loot_tables_fail_closed() {
        let (items, loot) = registries();
        let snow = loot.evaluate_player_break(
            &BlockStateKey::simple("minecraft:snow").unwrap(),
            None,
            &items,
        );
        assert!(snow.is_err());
        let unknown = loot.evaluate_player_break(
            &BlockStateKey::simple("test:unknown").unwrap(),
            None,
            &items,
        );
        assert!(unknown.is_err());
    }
}
