//! Data-driven adapter for source-classified static blocks.
//! It resolves canonical state domains and pinned source model batches without inventing
//! collision, selection, physics or owner-material semantics and without changing admission.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    BehaviorDisposition, BlockBehaviorHandler, BlockPosition, BlockStateKey, CollisionShape,
    LoadedBlockCatalogue, MappingStatus, MinecraftBlockModelLibrary,
    MinecraftSourceResolvedModel, NamespacedId, PhysicalProperties, SelectionShape,
    SourceBehaviorClassification,
};

const PINNED_VANILLA_SOURCE: &str = "pinned_minecraft_1_19_2_block_index";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StaticBlockModelSourceStatus {
    IndexedComplete { resource_path: String, sha256: String, application_count: usize },
    IndexedIncomplete { resource_path: String, sha256: String, application_count: usize, blockers: Vec<String> },
    OutsideModelIndex,
    LibraryUnavailable,
    MissingIndexedBlockstate,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StaticBlockMiningProfile {
    pub hardness: f32,
    pub blast_resistance: f32,
    pub diggable: bool,
    pub harvest_tool_item_ids: Option<Vec<u32>>,
    pub drop_item_numeric_ids: Vec<u32>,
    pub material: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticBlockLightProfile {
    pub emitted_block_light: u8,
    pub block_light_filter: u8,
}

/// Immutable per-identity descriptor for a source-static block.
#[derive(Clone, Debug, PartialEq)]
pub struct StaticBlockRuntimeDescriptor {
    pub block_id: NamespacedId,
    pub mapping_status: MappingStatus,
    pub canonical_source: String,
    pub numeric_state_id: u32,
    pub default_state_id: u32,
    pub state_id_range: [u32; 2],
    pub property_domains: BTreeMap<String, BTreeSet<String>>,
    pub default_properties: BTreeMap<String, String>,
    pub model_source: StaticBlockModelSourceStatus,
    pub material_handle: Option<String>,
    pub mining: Option<StaticBlockMiningProfile>,
    pub light: Option<StaticBlockLightProfile>,
    pub collision: Option<CollisionShape>,
    pub selection: Option<SelectionShape>,
    pub physical: Option<PhysicalProperties>,
    pub collision_selection_evidence: Option<String>,
    pub physical_properties_evidence: Option<String>,
    pub blockers: Vec<String>,
}

impl StaticBlockRuntimeDescriptor {
    /// Apply only explicit canonical defaults; reject undeclared properties and values.
    pub fn resolve_properties(&self, state: &BlockStateKey) -> Result<BTreeMap<String, String>, String> {
        if state.block_id != self.block_id {
            return Err(format!("static adapter for '{}' cannot resolve '{}'", self.block_id, state.block_id));
        }
        let mut properties = self.default_properties.clone();
        for (name, value) in &state.properties {
            let allowed = self.property_domains.get(name)
                .ok_or_else(|| format!("{} does not declare property '{name}'", self.block_id))?;
            if !allowed.contains(value) {
                return Err(format!("{} does not allow {name}='{value}'", self.block_id));
            }
            properties.insert(name.clone(), value.clone());
        }
        for (name, allowed) in &self.property_domains {
            let value = properties.get(name).ok_or_else(|| {
                format!("{} requires property '{name}', but no canonical default exists", self.block_id)
            })?;
            if !allowed.contains(value) {
                return Err(format!("{} canonical default {name}='{value}' is outside its source domain", self.block_id));
            }
        }
        Ok(properties)
    }

    pub fn has_complete_source_model(&self) -> bool {
        matches!(&self.model_source, StaticBlockModelSourceStatus::IndexedComplete { .. })
    }

    pub fn has_no_known_blockers(&self) -> bool {
        self.blockers.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaticBlockAdapterCoverage {
    pub identities: usize,
    pub indexed_model_sources: usize,
    pub complete_model_sources: usize,
    pub owner_material_bindings: usize,
    pub target_mining_light_profiles: usize,
    pub collision_descriptors: usize,
    pub selection_descriptors: usize,
    pub physical_descriptors: usize,
    pub descriptors_without_known_blockers: usize,
}

/// Data-driven adapter for the complete static source-class cohort. It leaves catalogue
/// registration untouched. Model batches retain exact source texture IDs until an explicit
/// owner-material resolver binds them.
#[derive(Clone, Debug, Default)]
pub struct StaticBlockAdapter {
    descriptors: BTreeMap<NamespacedId, StaticBlockRuntimeDescriptor>,
}

impl StaticBlockAdapter {
    pub fn from_catalogue(
        catalogue: &LoadedBlockCatalogue,
        model_library: Option<&MinecraftBlockModelLibrary>,
    ) -> Result<Self, String> {
        let mut descriptors = BTreeMap::new();
        for entry in &catalogue.ordered_entries {
            let Some(evidence) = entry.source_behavior.as_ref() else { continue };
            if evidence.classification != SourceBehaviorClassification::Static { continue; }

            let block_id = NamespacedId::parse(&entry.block_id)?;
            let behavior = entry.behavior_definition.as_ref()
                .ok_or_else(|| format!("{block_id} source-static entry has no behavior definition"))?;
            if behavior.disposition != BehaviorDisposition::Static
                || !matches!(&behavior.handler, BlockBehaviorHandler::Static)
                || !behavior.blockers.is_empty()
            {
                return Err(format!("{block_id} source-static classification disagrees with its runtime behavior definition"));
            }

            let canonical = entry.canonical_state.as_ref()
                .ok_or_else(|| format!("{block_id} source-static entry has no canonical state domain"))?;
            if canonical.defaults_status != "decoded" {
                return Err(format!("{block_id} source-static defaults are not decoded"));
            }
            let mut property_domains = BTreeMap::new();
            for (name, property) in &canonical.properties {
                let values: BTreeSet<_> = property.allowed_values.iter().cloned().collect();
                if values.is_empty() || values.len() != property.allowed_values.len() {
                    return Err(format!("{block_id} property '{name}' has an empty or duplicated domain"));
                }
                property_domains.insert(name.clone(), values);
            }
            let property_names: BTreeSet<_> = property_domains.keys().cloned().collect();
            let default_names: BTreeSet<_> = canonical.default_properties.keys().cloned().collect();
            if property_names != default_names {
                return Err(format!("{block_id} decoded defaults do not exactly cover the canonical property domain"));
            }
            for (name, value) in &canonical.default_properties {
                if !property_domains.get(name).is_some_and(|domain| domain.contains(value)) {
                    return Err(format!("{block_id} default {name}='{value}' is outside its canonical domain"));
                }
            }

            let model_source = resolve_model_source(
                &block_id, &entry.canonical_source, &property_domains,
                &canonical.default_properties, model_library,
            )?;
            let collision = entry.definition.as_ref()
                .map(|definition| definition.capabilities.collision.clone())
                .or_else(|| entry.collision_shape_id.as_ref().and_then(|shape_id| {
                    NamespacedId::parse(shape_id).ok()
                        .and_then(|id| catalogue.shape_definitions.get(&id).cloned())
                }));
            let selection = entry.definition.as_ref()
                .map(|definition| definition.capabilities.selection.clone());
            let physical = entry.definition.as_ref()
                .map(|definition| definition.capabilities.physical);
            let mining = entry.target_semantics.as_ref().map(|target| StaticBlockMiningProfile {
                hardness: target.hardness,
                blast_resistance: target.blast_resistance,
                diggable: target.diggable,
                harvest_tool_item_ids: target.harvest_tool_item_ids.clone(),
                drop_item_numeric_ids: target.drop_item_numeric_ids.clone(),
                material: target.material.clone(),
            });
            let light = entry.target_semantics.as_ref().map(|target| StaticBlockLightProfile {
                emitted_block_light: target.emitted_block_light,
                block_light_filter: target.block_light_filter,
            });
            let collision_selection_evidence = entry.target_semantics.as_ref()
                .map(|target| target.collision_selection_status.clone());
            let physical_properties_evidence = entry.target_semantics.as_ref()
                .map(|target| target.physical_properties_status.clone());

            let mut blockers = Vec::new();
            if !matches!(entry.status, MappingStatus::Available | MappingStatus::LocalOnly) {
                blockers.push(format!("canonical mapping status remains {:?}", entry.status));
            }
            if !matches!(&model_source, StaticBlockModelSourceStatus::IndexedComplete { .. }) {
                blockers.push(model_source_blocker(&model_source));
            }
            if entry.material_handle.is_none() {
                blockers.push("owner-authored material handle is missing".to_owned());
            }
            if collision.is_none() { blockers.push("source collision descriptor is missing".to_owned()); }
            if selection.is_none() { blockers.push("source selection descriptor is missing".to_owned()); }
            if physical.is_none() { blockers.push("owner physical-property descriptor is missing".to_owned()); }
            if mining.is_none() || light.is_none() {
                blockers.push("pinned target mining/light semantics are missing".to_owned());
            }
            if collision_selection_evidence.as_deref().is_none_or(|value| !explicitly_verified(value)) {
                blockers.push("collision/selection source evidence is not verified".to_owned());
            }
            if physical_properties_evidence.as_deref().is_none_or(|value| !explicitly_verified(value)) {
                blockers.push("physical-property source evidence is not verified".to_owned());
            }

            let descriptor = StaticBlockRuntimeDescriptor {
                block_id: block_id.clone(),
                mapping_status: entry.status,
                canonical_source: entry.canonical_source.clone(),
                numeric_state_id: canonical.numeric_id,
                default_state_id: canonical.default_state_id,
                state_id_range: canonical.state_id_range,
                property_domains,
                default_properties: canonical.default_properties.clone(),
                model_source,
                material_handle: entry.material_handle.clone(),
                mining,
                light,
                collision,
                selection,
                physical,
                collision_selection_evidence,
                physical_properties_evidence,
                blockers,
            };
            if descriptors.insert(block_id.clone(), descriptor).is_some() {
                return Err(format!("static adapter encountered duplicate identity '{block_id}'"));
            }
        }
        Ok(Self { descriptors })
    }

    pub fn descriptor(&self, block_id: &NamespacedId) -> Option<&StaticBlockRuntimeDescriptor> {
        self.descriptors.get(block_id)
    }

    pub fn descriptors(&self) -> impl Iterator<Item = (&NamespacedId, &StaticBlockRuntimeDescriptor)> {
        self.descriptors.iter()
    }

    pub fn coverage(&self) -> StaticBlockAdapterCoverage {
        let mut coverage = StaticBlockAdapterCoverage {
            identities: self.descriptors.len(),
            ..StaticBlockAdapterCoverage::default()
        };
        for descriptor in self.descriptors.values() {
            match &descriptor.model_source {
                StaticBlockModelSourceStatus::IndexedComplete { .. } => {
                    coverage.indexed_model_sources += 1;
                    coverage.complete_model_sources += 1;
                }
                StaticBlockModelSourceStatus::IndexedIncomplete { .. } => {
                    coverage.indexed_model_sources += 1;
                }
                _ => {}
            }
            coverage.owner_material_bindings += descriptor.material_handle.is_some() as usize;
            coverage.target_mining_light_profiles += (descriptor.mining.is_some() && descriptor.light.is_some()) as usize;
            coverage.collision_descriptors += descriptor.collision.is_some() as usize;
            coverage.selection_descriptors += descriptor.selection.is_some() as usize;
            coverage.physical_descriptors += descriptor.physical.is_some() as usize;
            coverage.descriptors_without_known_blockers += descriptor.has_no_known_blockers() as usize;
        }
        coverage
    }

    /// Resolve exact source selectors, inheritance and CPU geometry batches for one static state.
    /// Returned albedo IDs still require explicit owner-material binding.
    pub fn resolve_source_models(
        &self,
        state: &BlockStateKey,
        position: BlockPosition,
        model_library: &MinecraftBlockModelLibrary,
    ) -> Result<Vec<MinecraftSourceResolvedModel>, String> {
        let descriptor = self.descriptors.get(&state.block_id)
            .ok_or_else(|| format!("'{}' has no source-static runtime descriptor", state.block_id))?;
        let source_sha = match &descriptor.model_source {
            StaticBlockModelSourceStatus::IndexedComplete { sha256, .. } => sha256,
            _ => return Err(format!(
                "source model resolution for '{}' is blocked: {}",
                state.block_id, model_source_blocker(&descriptor.model_source)
            )),
        };
        let blockstate = model_library.blockstate(&descriptor.block_id)
            .ok_or_else(|| format!("pinned model library has no blockstate for '{}'", descriptor.block_id))?;
        if &blockstate.sha256 != source_sha {
            return Err(format!("source blockstate '{}' changed after adapter construction", descriptor.block_id));
        }
        let properties = descriptor.resolve_properties(state)?;
        model_library.resolve_material_batches(&descriptor.block_id, &properties, position)
    }
}

fn resolve_model_source(
    block_id: &NamespacedId,
    canonical_source: &str,
    property_domains: &BTreeMap<String, BTreeSet<String>>,
    default_properties: &BTreeMap<String, String>,
    model_library: Option<&MinecraftBlockModelLibrary>,
) -> Result<StaticBlockModelSourceStatus, String> {
    let Some(library) = model_library else {
        return Ok(StaticBlockModelSourceStatus::LibraryUnavailable);
    };
    let Some(blockstate) = library.blockstate(block_id) else {
        return Ok(if canonical_source == PINNED_VANILLA_SOURCE {
            StaticBlockModelSourceStatus::MissingIndexedBlockstate
        } else {
            StaticBlockModelSourceStatus::OutsideModelIndex
        });
    };
    if &blockstate.state_domains != property_domains {
        return Err(format!("source model state domain disagrees with canonical catalogue for '{block_id}'"));
    }
    if blockstate.default_properties.as_ref().is_some_and(|values| values != default_properties) {
        return Err(format!("source model default state disagrees with canonical catalogue for '{block_id}'"));
    }
    if blockstate.closure_complete {
        Ok(StaticBlockModelSourceStatus::IndexedComplete {
            resource_path: blockstate.resource_path.clone(),
            sha256: blockstate.sha256.clone(),
            application_count: blockstate.applications.len(),
        })
    } else {
        Ok(StaticBlockModelSourceStatus::IndexedIncomplete {
            resource_path: blockstate.resource_path.clone(),
            sha256: blockstate.sha256.clone(),
            application_count: blockstate.applications.len(),
            blockers: blockstate.blockers.clone(),
        })
    }
}

fn model_source_blocker(source: &StaticBlockModelSourceStatus) -> String {
    match source {
        StaticBlockModelSourceStatus::IndexedComplete { .. } => String::new(),
        StaticBlockModelSourceStatus::IndexedIncomplete { blockers, .. } => {
            format!("pinned blockstate/model closure is incomplete: {}", blockers.join("; "))
        }
        StaticBlockModelSourceStatus::OutsideModelIndex => {
            "identity is outside the pinned model index and requires its separate source resolver".to_owned()
        }
        StaticBlockModelSourceStatus::LibraryUnavailable => "pinned source model library is unavailable".to_owned(),
        StaticBlockModelSourceStatus::MissingIndexedBlockstate => {
            "pinned vanilla identity has no indexed source blockstate".to_owned()
        }
    }
}

fn explicitly_verified(value: &str) -> bool {
    let normalized = value.to_ascii_lowercase();
    let tokens: BTreeSet<_> = normalized
        .split(|character: char| !character.is_ascii_alphabetic())
        .filter(|token| !token.is_empty())
        .collect();
    tokens.contains("verified")
        && !["not", "unverified", "unresolved", "unavailable", "missing", "pending"]
            .iter().any(|token| tokens.contains(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor() -> StaticBlockRuntimeDescriptor {
        StaticBlockRuntimeDescriptor {
            block_id: NamespacedId::parse("minecraft:test_block").unwrap(),
            mapping_status: MappingStatus::Unresolved,
            canonical_source: PINNED_VANILLA_SOURCE.to_owned(),
            numeric_state_id: 1,
            default_state_id: 1,
            state_id_range: [1, 3],
            property_domains: BTreeMap::from([(
                "axis".to_owned(),
                BTreeSet::from(["x".to_owned(), "y".to_owned(), "z".to_owned()]),
            )]),
            default_properties: BTreeMap::from([("axis".to_owned(), "y".to_owned())]),
            model_source: StaticBlockModelSourceStatus::OutsideModelIndex,
            material_handle: None,
            mining: None,
            light: None,
            collision: None,
            selection: None,
            physical: None,
            collision_selection_evidence: None,
            physical_properties_evidence: None,
            blockers: vec!["fixture".to_owned()],
        }
    }

    #[test]
    fn state_resolution_uses_only_canonical_domains_and_defaults() {
        let descriptor = descriptor();
        let state = BlockStateKey::simple("minecraft:test_block").unwrap();
        assert_eq!(
            descriptor.resolve_properties(&state).unwrap(),
            BTreeMap::from([("axis".to_owned(), "y".to_owned())])
        );
        let explicit = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("axis".to_owned(), "x".to_owned())],
        ).unwrap();
        assert_eq!(descriptor.resolve_properties(&explicit).unwrap()["axis"], "x");
    }

    #[test]
    fn state_resolution_rejects_unknown_properties_values_and_identities() {
        let descriptor = descriptor();
        let unknown = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("waterlogged".to_owned(), "true".to_owned())],
        ).unwrap();
        assert!(descriptor.resolve_properties(&unknown).is_err());
        let invalid = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("axis".to_owned(), "north".to_owned())],
        ).unwrap();
        assert!(descriptor.resolve_properties(&invalid).is_err());
        let foreign = BlockStateKey::simple("minecraft:other_block").unwrap();
        assert!(descriptor.resolve_properties(&foreign).is_err());
    }
}
