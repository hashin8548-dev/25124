//! Source-backed state-to-model geometry adapter for the indexed vanilla cohort.
//!
//! Canonical property domains/defaults drive the selectors in MinecraftBlockModelLibrary.
//! Variant, multipart, weighted application, inheritance, rotation, UV and texture references
//! remain source-derived; no collision or gameplay shape is inferred from a model-family label.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    BlockPosition, BlockStateKey, LoadedBlockCatalogue, MappingStatus,
    MinecraftBlockModelLibrary, MinecraftSourceResolvedModel, NamespacedId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceBlockstateGeometryDescriptor {
    pub block_id: NamespacedId,
    pub mapping_status: MappingStatus,
    pub canonical_source: String,
    pub state_domains: BTreeMap<String, BTreeSet<String>>,
    pub default_properties: BTreeMap<String, String>,
    pub blockstate_sha256: String,
    pub resource_path: String,
    pub closure_complete: bool,
    pub model_application_count: usize,
    pub blockers: Vec<String>,
}

impl SourceBlockstateGeometryDescriptor {
    pub fn resolve_properties(&self, state: &BlockStateKey) -> Result<BTreeMap<String, String>, String> {
        if state.block_id != self.block_id {
            return Err(format!(
                "source geometry descriptor for '{}' cannot resolve '{}'",
                self.block_id, state.block_id
            ));
        }
        let mut properties = self.default_properties.clone();
        for (name, value) in &state.properties {
            let domain = self.state_domains.get(name)
                .ok_or_else(|| format!("{} has no canonical '{name}' property", self.block_id))?;
            if !domain.contains(value) {
                return Err(format!("{} does not allow {name}='{value}'", self.block_id));
            }
            properties.insert(name.clone(), value.clone());
        }
        for (name, domain) in &self.state_domains {
            let value = properties.get(name).ok_or_else(|| {
                format!("{} has no canonical default for property '{name}'", self.block_id)
            })?;
            if !domain.contains(value) {
                return Err(format!("{} default {name}='{value}' is outside the canonical state domain", self.block_id));
            }
        }
        Ok(properties)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceBlockstateGeometryCoverage {
    pub indexed_identities: usize,
    pub complete_model_closures: usize,
    pub incomplete_model_closures: usize,
    pub model_applications: usize,
    pub outside_model_index: usize,
}

/// Batch adapter covering every source blockstate in the pinned model-closure library.
///
/// This is a render-geometry contract, not runtime admission: exact project materials still
/// have to be supplied by the caller, while collision/selection and behavior retain their
/// independent canonical evidence requirements.
#[derive(Clone, Debug, Default)]
pub struct SourceBlockstateGeometryAdapter {
    descriptors: BTreeMap<NamespacedId, SourceBlockstateGeometryDescriptor>,
    outside_model_index: Vec<String>,
}

impl SourceBlockstateGeometryAdapter {
    pub fn from_catalogue(
        catalogue: &LoadedBlockCatalogue,
        library: &MinecraftBlockModelLibrary,
    ) -> Result<Self, String> {
        let mut descriptors = BTreeMap::new();
        let mut outside_model_index = Vec::new();

        for entry in &catalogue.ordered_entries {
            let block_id = NamespacedId::parse(&entry.block_id)?;
            let Some(blockstate) = library.blockstate(&block_id) else {
                outside_model_index.push(entry.block_id.clone());
                continue;
            };
            if entry.canonical_source != "pinned_minecraft_1_19_2_block_index" {
                return Err(format!(
                    "model library indexed '{}' outside the pinned vanilla 1.19.2 source partition",
                    block_id
                ));
            }
            let canonical = entry.canonical_state.as_ref().ok_or_else(|| {
                format!("{block_id} indexed source blockstate has no canonical state domain")
            })?;
            let state_domains = canonical.properties.iter().map(|(name, property)| {
                (name.clone(), property.allowed_values.iter().cloned().collect::<BTreeSet<_>>())
            }).collect::<BTreeMap<_, _>>();
            if state_domains != blockstate.state_domains {
                return Err(format!(
                    "indexed source blockstate state domain disagrees with canonical catalogue for '{block_id}'"
                ));
            }

            let mut blockers = Vec::new();
            if canonical.defaults_status != "decoded" {
                blockers.push("canonical default state is not decoded".to_owned());
            }
            let property_names: BTreeSet<_> = state_domains.keys().cloned().collect();
            let default_names: BTreeSet<_> = canonical.default_properties.keys().cloned().collect();
            if property_names != default_names {
                blockers.push("canonical defaults do not cover the exact state-property domain".to_owned());
            }
            for (name, value) in &canonical.default_properties {
                if !state_domains.get(name).is_some_and(|values| values.contains(value)) {
                    blockers.push(format!("canonical default {name}='{value}' is outside its state domain"));
                }
            }
            if blockstate.default_properties.as_ref().is_some_and(|defaults| {
                defaults != &canonical.default_properties
            }) {
                return Err(format!(
                    "indexed source blockstate default values disagree with canonical catalogue for '{block_id}'"
                ));
            }
            if !blockstate.closure_complete {
                blockers.extend(blockstate.blockers.iter().map(|value| {
                    format!("source model closure: {value}")
                }));
            }

            let descriptor = SourceBlockstateGeometryDescriptor {
                block_id: block_id.clone(),
                mapping_status: entry.status,
                canonical_source: entry.canonical_source.clone(),
                state_domains,
                default_properties: canonical.default_properties.clone(),
                blockstate_sha256: blockstate.sha256.clone(),
                resource_path: blockstate.resource_path.clone(),
                closure_complete: blockstate.closure_complete,
                model_application_count: blockstate.applications.len(),
                blockers,
            };
            if descriptors.insert(block_id.clone(), descriptor).is_some() {
                return Err(format!("source geometry adapter repeats '{block_id}'"));
            }
        }

        if descriptors.len() != library.blockstate_count() {
            return Err(format!(
                "source geometry adapter indexed {} identities but model library contains {}",
                descriptors.len(),
                library.blockstate_count()
            ));
        }
        outside_model_index.sort();
        Ok(Self { descriptors, outside_model_index })
    }

    pub fn descriptor(&self, block_id: &NamespacedId) -> Option<&SourceBlockstateGeometryDescriptor> {
        self.descriptors.get(block_id)
    }

    pub fn descriptors(&self) -> impl Iterator<Item = (&NamespacedId, &SourceBlockstateGeometryDescriptor)> {
        self.descriptors.iter()
    }

    pub fn outside_model_index(&self) -> &[String] {
        &self.outside_model_index
    }

    pub fn coverage(&self) -> SourceBlockstateGeometryCoverage {
        let mut coverage = SourceBlockstateGeometryCoverage {
            indexed_identities: self.descriptors.len(),
            outside_model_index: self.outside_model_index.len(),
            ..SourceBlockstateGeometryCoverage::default()
        };
        for descriptor in self.descriptors.values() {
            if descriptor.closure_complete {
                coverage.complete_model_closures += 1;
            } else {
                coverage.incomplete_model_closures += 1;
            }
            coverage.model_applications += descriptor.model_application_count;
        }
        coverage
    }

    /// Resolve all selected source model applications for one canonical block state.
    /// Model quads and source texture IDs are returned without assigning owner materials.
    pub fn resolve_source_geometry(
        &self,
        state: &BlockStateKey,
        position: BlockPosition,
        library: &MinecraftBlockModelLibrary,
    ) -> Result<Vec<MinecraftSourceResolvedModel>, String> {
        let descriptor = self.descriptors.get(&state.block_id).ok_or_else(|| {
            format!("'{}' is outside the pinned source blockstate model index", state.block_id)
        })?;
        if !descriptor.closure_complete {
            return Err(format!(
                "source geometry for '{}' is blocked: {}",
                state.block_id,
                descriptor.blockers.join("; ")
            ));
        }
        let blockstate = library.blockstate(&descriptor.block_id).ok_or_else(|| {
            format!("pinned source model library lost blockstate '{}'", descriptor.block_id)
        })?;
        if blockstate.sha256 != descriptor.blockstate_sha256 {
            return Err(format!(
                "source blockstate '{}' changed after geometry adapter construction",
                descriptor.block_id
            ));
        }
        let properties = descriptor.resolve_properties(state)?;
        library.resolve_material_batches(&descriptor.block_id, &properties, position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_descriptor_resolves_canonical_defaults_and_overrides() {
        let descriptor = SourceBlockstateGeometryDescriptor {
            block_id: NamespacedId::parse("minecraft:test_stairs").unwrap(),
            mapping_status: MappingStatus::Unresolved,
            canonical_source: "fixture".to_owned(),
            state_domains: BTreeMap::from([
                ("half".to_owned(), BTreeSet::from(["bottom".to_owned(), "top".to_owned()])),
                ("facing".to_owned(), BTreeSet::from(["north".to_owned(), "south".to_owned()])),
            ]),
            default_properties: BTreeMap::from([
                ("half".to_owned(), "bottom".to_owned()),
                ("facing".to_owned(), "north".to_owned()),
            ]),
            blockstate_sha256: "0".repeat(64),
            resource_path: "assets/minecraft/blockstates/test_stairs.json".to_owned(),
            closure_complete: true,
            model_application_count: 4,
            blockers: Vec::new(),
        };
        let state = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("half".to_owned(), "top".to_owned())],
        ).unwrap();
        let resolved = descriptor.resolve_properties(&state).unwrap();
        assert_eq!(resolved["half"], "top");
        assert_eq!(resolved["facing"], "north");
    }

    #[test]
    fn geometry_descriptor_rejects_out_of_domain_state_values() {
        let descriptor = SourceBlockstateGeometryDescriptor {
            block_id: NamespacedId::parse("minecraft:test_block").unwrap(),
            mapping_status: MappingStatus::Unresolved,
            canonical_source: "fixture".to_owned(),
            state_domains: BTreeMap::from([(
                "axis".to_owned(),
                BTreeSet::from(["x".to_owned(), "y".to_owned(), "z".to_owned()]),
            )]),
            default_properties: BTreeMap::from([("axis".to_owned(), "y".to_owned())]),
            blockstate_sha256: "0".repeat(64),
            resource_path: "assets/minecraft/blockstates/test_block.json".to_owned(),
            closure_complete: true,
            model_application_count: 1,
            blockers: Vec::new(),
        };
        let state = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("axis".to_owned(), "north".to_owned())],
        ).unwrap();
        assert!(descriptor.resolve_properties(&state).is_err());
    }
}
