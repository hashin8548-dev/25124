//! Source-backed state-to-model geometry diagnostics for the complete canonical catalogue.
//!
//! The pinned Minecraft 1.19.2 closure index covers only the vanilla blockstate partition.
//! Every catalogue identity receives a descriptor, but only indexed, closure-complete and
//! render-supported rows can resolve source geometry. This module never derives collision,
//! selection, occlusion, physics, behavior or admission from model data.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{
    BlockPosition, BlockStateKey, LoadedBlockCatalogue, MappingStatus,
    MinecraftBlockModelLibrary, MinecraftSourceBlockstate, MinecraftSourceResolvedModel,
    NamespacedId,
};

const PINNED_VANILLA_SOURCE: &str = "pinned_minecraft_1_19_2_block_index";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceBlockstateGeometryDescriptor {
    pub block_id: NamespacedId,
    pub mapping_status: MappingStatus,
    pub canonical_source: String,
    /// True only when the exact blockstate identity exists in the pinned 1.19.2 closure index.
    pub model_indexed: bool,
    pub state_domains: BTreeMap<String, BTreeSet<String>>,
    pub default_properties: BTreeMap<String, String>,
    /// Absent for identities outside the pinned blockstate/model index.
    pub blockstate_sha256: Option<String>,
    /// Absent for identities outside the pinned blockstate/model index.
    pub resource_path: Option<String>,
    pub closure_complete: bool,
    pub model_application_count: usize,
    /// Canonical-state/default and dependency-closure blockers.
    pub blockers: Vec<String>,
    /// Render implementation blockers distinct from complete source dependency closure.
    /// Examples include tint-indexed faces and shade=false elements.
    pub render_blockers: Vec<String>,
}

impl SourceBlockstateGeometryDescriptor {
    pub fn resolve_properties(
        &self,
        state: &BlockStateKey,
    ) -> Result<BTreeMap<String, String>, String> {
        if state.block_id != self.block_id {
            return Err(format!(
                "source geometry descriptor for '{}' cannot resolve '{}'",
                self.block_id, state.block_id
            ));
        }
        let mut properties = self.default_properties.clone();
        for (name, value) in &state.properties {
            let domain = self.state_domains.get(name).ok_or_else(|| {
                format!("{} has no canonical '{name}' property", self.block_id)
            })?;
            if !domain.contains(value) {
                return Err(format!(
                    "{} does not allow {name}='{value}'",
                    self.block_id
                ));
            }
            properties.insert(name.clone(), value.clone());
        }
        for (name, domain) in &self.state_domains {
            let value = properties.get(name).ok_or_else(|| {
                format!(
                    "{} has no canonical default for property '{name}'",
                    self.block_id
                )
            })?;
            if !domain.contains(value) {
                return Err(format!(
                    "{} default {name}='{value}' is outside the canonical state domain",
                    self.block_id
                ));
            }
        }
        Ok(properties)
    }

    /// Whether source quads can be emitted without inventing missing state or render semantics.
    pub fn source_render_geometry_ready(&self) -> bool {
        self.model_indexed
            && self.closure_complete
            && self.blockers.is_empty()
            && self.render_blockers.is_empty()
            && self.blockstate_sha256.is_some()
            && self.resource_path.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceBlockstateGeometryCoverage {
    /// Number of canonical identities represented by descriptors (must equal 995).
    pub described_identities: usize,
    /// Number of identities actually present in the pinned blockstate index (must equal 911).
    pub indexed_identities: usize,
    pub complete_model_closures: usize,
    pub incomplete_model_closures: usize,
    pub model_applications: usize,
    /// Number of canonical identities absent from the pinned blockstate index (must equal 84).
    pub outside_model_index: usize,
    /// Number of descriptors that cannot currently emit source-render geometry.
    pub render_blocked_identities: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SourceBlockstateGeometryAdapter {
    descriptors: BTreeMap<NamespacedId, SourceBlockstateGeometryDescriptor>,
    outside_model_index: Vec<String>,
}

impl SourceBlockstateGeometryAdapter {
    /// Build one explicit descriptor per canonical identity.
    ///
    /// Rows outside the pinned source index are retained as blocked descriptors with no
    /// fabricated blockstate path or hash. Indexed rows are reconciled against canonical
    /// property domains/defaults and the exact closure-library pins.
    pub fn from_catalogue(
        catalogue: &LoadedBlockCatalogue,
        library: &MinecraftBlockModelLibrary,
    ) -> Result<Self, String> {
        let mut descriptors = BTreeMap::new();
        let mut outside_model_index = Vec::new();
        let mut indexed_count = 0usize;

        for entry in &catalogue.ordered_entries {
            let block_id = NamespacedId::parse(&entry.block_id)?;
            let canonical = entry.canonical_state.as_ref();
            let Some(blockstate) = library.blockstate(&block_id) else {
                outside_model_index.push(entry.block_id.clone());

                let state_domains = canonical
                    .map(|state| {
                        state
                            .properties
                            .iter()
                            .map(|(name, property)| {
                                (
                                    name.clone(),
                                    property.allowed_values.iter().cloned().collect(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let default_properties = canonical
                    .map(|state| state.default_properties.clone())
                    .unwrap_or_default();
                let mut blockers = vec![format!(
                    "identity is outside the pinned Minecraft 1.19.2 blockstate/model index (canonical_source='{}')",
                    entry.canonical_source
                )];
                if canonical.is_none() {
                    blockers.push("canonical state-domain descriptor is absent".to_owned());
                }
                let render_blockers = vec![
                    "no pinned source blockstate/model geometry is available for this identity"
                        .to_owned(),
                ];
                let descriptor = SourceBlockstateGeometryDescriptor {
                    block_id: block_id.clone(),
                    mapping_status: entry.status,
                    canonical_source: entry.canonical_source.clone(),
                    model_indexed: false,
                    state_domains,
                    default_properties,
                    blockstate_sha256: None,
                    resource_path: None,
                    closure_complete: false,
                    model_application_count: 0,
                    blockers,
                    render_blockers,
                };
                if descriptors.insert(block_id.clone(), descriptor).is_some() {
                    return Err(format!("source geometry adapter repeats '{block_id}'"));
                }
                continue;
            };

            indexed_count += 1;
            if entry.canonical_source != PINNED_VANILLA_SOURCE {
                return Err(format!(
                    "model library indexed '{}' outside the pinned vanilla 1.19.2 source partition",
                    block_id
                ));
            }
            let canonical = canonical.ok_or_else(|| {
                format!("{block_id} indexed source blockstate has no canonical state domain")
            })?;
            let state_domains = canonical
                .properties
                .iter()
                .map(|(name, property)| {
                    (
                        name.clone(),
                        property.allowed_values.iter().cloned().collect::<BTreeSet<_>>(),
                    )
                })
                .collect::<BTreeMap<_, _>>();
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
            let default_names: BTreeSet<_> =
                canonical.default_properties.keys().cloned().collect();
            if property_names != default_names {
                blockers.push(
                    "canonical defaults do not cover the exact state-property domain".to_owned(),
                );
            }
            for (name, value) in &canonical.default_properties {
                if !state_domains
                    .get(name)
                    .is_some_and(|values| values.contains(value))
                {
                    blockers.push(format!(
                        "canonical default {name}='{value}' is outside its state domain"
                    ));
                }
            }
            match blockstate.default_properties.as_ref() {
                Some(defaults) if defaults == &canonical.default_properties => {}
                Some(_) => {
                    return Err(format!(
                        "indexed source blockstate default values disagree with canonical catalogue for '{block_id}'"
                    ));
                }
                None => blockers.push(
                    "pinned source blockstate has no verified default property map".to_owned(),
                ),
            }
            blockers.extend(
                blockstate
                    .default_state_blockers
                    .iter()
                    .map(|value| format!("source default state: {value}")),
            );
            if !blockstate.closure_complete {
                if blockstate.blockers.is_empty() {
                    blockers.push(
                        "source model dependency closure is incomplete without a detailed blocker"
                            .to_owned(),
                    );
                } else {
                    blockers.extend(blockstate.blockers.iter().map(|value| {
                        format!("source model closure: {value}")
                    }));
                }
            }

            let render_blockers =
                collect_render_blockers(library, blockstate, &canonical.default_properties);
            let descriptor = SourceBlockstateGeometryDescriptor {
                block_id: block_id.clone(),
                mapping_status: entry.status,
                canonical_source: entry.canonical_source.clone(),
                model_indexed: true,
                state_domains,
                default_properties: canonical.default_properties.clone(),
                blockstate_sha256: Some(blockstate.sha256.clone()),
                resource_path: Some(blockstate.resource_path.clone()),
                closure_complete: blockstate.closure_complete,
                model_application_count: blockstate.applications.len(),
                blockers,
                render_blockers,
            };
            if descriptors.insert(block_id.clone(), descriptor).is_some() {
                return Err(format!("source geometry adapter repeats '{block_id}'"));
            }
        }

        if indexed_count != library.blockstate_count() {
            return Err(format!(
                "source geometry adapter reconciled {indexed_count} catalogue identities but model library contains {} blockstates",
                library.blockstate_count()
            ));
        }
        if descriptors.len() != catalogue.ordered_entries.len() {
            return Err(format!(
                "source geometry adapter described {} of {} canonical identities",
                descriptors.len(),
                catalogue.ordered_entries.len()
            ));
        }
        outside_model_index.sort();
        Ok(Self {
            descriptors,
            outside_model_index,
        })
    }

    pub fn descriptor(
        &self,
        block_id: &NamespacedId,
    ) -> Option<&SourceBlockstateGeometryDescriptor> {
        self.descriptors.get(block_id)
    }

    pub fn descriptors(
        &self,
    ) -> impl Iterator<Item = (&NamespacedId, &SourceBlockstateGeometryDescriptor)> {
        self.descriptors.iter()
    }

    pub fn outside_model_index(&self) -> &[String] {
        &self.outside_model_index
    }

    pub fn coverage(&self) -> SourceBlockstateGeometryCoverage {
        let mut coverage = SourceBlockstateGeometryCoverage {
            described_identities: self.descriptors.len(),
            outside_model_index: self.outside_model_index.len(),
            ..SourceBlockstateGeometryCoverage::default()
        };
        for descriptor in self.descriptors.values() {
            if descriptor.model_indexed {
                coverage.indexed_identities += 1;
                if descriptor.closure_complete {
                    coverage.complete_model_closures += 1;
                } else {
                    coverage.incomplete_model_closures += 1;
                }
                coverage.model_applications += descriptor.model_application_count;
            }
            if !descriptor.source_render_geometry_ready() {
                coverage.render_blocked_identities += 1;
            }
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
            format!(
                "'{}' has no canonical source-geometry descriptor",
                state.block_id
            )
        })?;
        if !descriptor.model_indexed {
            return Err(format!(
                "source geometry for '{}' is blocked: {}",
                state.block_id,
                descriptor.blockers.join("; ")
            ));
        }
        if !descriptor.closure_complete || !descriptor.blockers.is_empty() {
            return Err(format!(
                "source geometry for '{}' is blocked: {}",
                state.block_id,
                descriptor.blockers.join("; ")
            ));
        }
        let blockstate = library.blockstate(&descriptor.block_id).ok_or_else(|| {
            format!(
                "pinned source model library lost blockstate '{}'",
                descriptor.block_id
            )
        })?;
        if descriptor.blockstate_sha256.as_deref() != Some(blockstate.sha256.as_str()) {
            return Err(format!(
                "source blockstate '{}' changed after geometry adapter construction",
                descriptor.block_id
            ));
        }
        if descriptor.resource_path.as_deref() != Some(blockstate.resource_path.as_str()) {
            return Err(format!(
                "source blockstate '{}' resource path changed after geometry adapter construction",
                descriptor.block_id
            ));
        }
        let properties = descriptor.resolve_properties(state)?;
        library.resolve_material_batches(&descriptor.block_id, &properties, position)
    }
}

fn collect_render_blockers(
    library: &MinecraftBlockModelLibrary,
    blockstate: &MinecraftSourceBlockstate,
    default_properties: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut blockers = BTreeSet::new();
    match library.matching_applications(&blockstate.block_id, default_properties) {
        Ok(applications) if applications.is_empty() => {
            blockers.insert(
                "canonical default state selects no pinned source model application".to_owned(),
            );
        }
        Ok(_) => {}
        Err(error) => {
            blockers.insert(format!(
                "canonical default state cannot select pinned source applications: {error}"
            ));
        }
    }
    for application in &blockstate.applications {
        let mut next = Some(application.root_model_closure.clone());
        let mut visited = BTreeSet::new();
        while let Some(model_id) = next {
            if !visited.insert(model_id.clone()) {
                blockers.insert(format!(
                    "model parent cycle while checking render support at '{model_id}'"
                ));
                break;
            }
            let Some(pin) = library.model_pin(&model_id) else {
                blockers.insert(format!(
                    "pinned model '{model_id}' is missing while checking render support"
                ));
                break;
            };
            for construct in &pin.unsupported_constructs {
                if is_render_blocking_construct(construct) {
                    blockers.insert(format!(
                        "model '{model_id}' has unsupported render construct {}",
                        compact_json(construct)
                    ));
                }
            }
            next = pin.parent_model_id.clone();
        }

        // Exercise the real inheritance/texture/geometry parser for every application root,
        // including weighted alternatives that a single world-position seed would not select.
        match library.resolve_model(&application.root_model_closure) {
            Ok(model) => {
                if let Err(error) = model.emit_material_batches() {
                    blockers.insert(format!(
                        "model '{}' cannot produce complete CPU material batches: {error}",
                        application.model_id
                    ));
                }
            }
            Err(error) => {
                blockers.insert(format!(
                    "model '{}' cannot resolve its pinned inheritance/geometry closure: {error}",
                    application.model_id
                ));
            }
        }
    }
    blockers.into_iter().collect()
}

fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "<unserializable source diagnostic>".to_owned())
}

fn is_render_blocking_construct(value: &Value) -> bool {
    let Some(construct) = value.get("construct").and_then(Value::as_str) else {
        return true;
    };
    match construct {
        // These fields do not alter world-space block quads. In particular, invalid cullface
        // metadata is deliberately ignored by the unresolved render lane, which never culls
        // neighboring blocks from source cullface hints.
        "face.invalid_cullface"
        | "model.ambientocclusion_not_boolean"
        | "model.invalid_gui_light"
        | "model.display"
        | "model.credit" => false,
        "face.tintindex" | "element.shade_false" => true,
        _ if construct.starts_with("face.")
            || construct.starts_with("element.")
            || construct.starts_with("model_application.")
            || construct.starts_with("model.") =>
        {
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use crate::{
        config::RuntimeConfig,
        voxel::{
            CatalogueLoadContext, MINECRAFT_1_19_2_BLOCKSTATE_COUNT,
            MINECRAFT_1_19_2_MODEL_COUNT, MINECRAFT_1_19_2_TEXTURE_COUNT,
            load_placeable_block_catalogue,
        },
    };

    use super::*;

    fn source_fixture() -> (LoadedBlockCatalogue, MinecraftBlockModelLibrary) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let config = RuntimeConfig::load(
            root.join("data"),
            root.join("assets"),
            root.join("worlds")
                .join("voxel-overworld-25124")
                .join("world.json"),
        )
        .expect("the project runtime config must load");
        let source = fs::read_to_string(config.paths.data_dir.join("voxel_block_catalogue.json"))
            .expect("the canonical block catalogue must exist");
        let catalogue = load_placeable_block_catalogue(
            &source,
            CatalogueLoadContext {
                project_root: config.paths.project_root.clone(),
                data_root: config.paths.data_dir.clone(),
                project_materials: &config.blocks,
                assets_root: &config.paths.assets_dir,
            },
        )
        .expect("the canonical placeable catalogue must load");
        let library = MinecraftBlockModelLibrary::load_implementation_manifest(
            &root.join("target/voxel-catalogue-reference/voxel_block_implementation_manifest.json"),
        )
        .expect("the pinned Minecraft 1.19.2 model closure manifest must be generated by CI");
        (catalogue, library)
    }

    #[test]
    fn geometry_descriptor_resolves_canonical_defaults_and_overrides() {
        let descriptor = SourceBlockstateGeometryDescriptor {
            block_id: NamespacedId::parse("minecraft:test_stairs").unwrap(),
            mapping_status: MappingStatus::Unresolved,
            canonical_source: "fixture".to_owned(),
            model_indexed: true,
            state_domains: BTreeMap::from([
                (
                    "half".to_owned(),
                    BTreeSet::from(["bottom".to_owned(), "top".to_owned()]),
                ),
                (
                    "facing".to_owned(),
                    BTreeSet::from(["north".to_owned(), "south".to_owned()]),
                ),
            ]),
            default_properties: BTreeMap::from([
                ("half".to_owned(), "bottom".to_owned()),
                ("facing".to_owned(), "north".to_owned()),
            ]),
            blockstate_sha256: Some("0".repeat(64)),
            resource_path: Some("assets/minecraft/blockstates/test_stairs.json".to_owned()),
            closure_complete: true,
            model_application_count: 4,
            blockers: Vec::new(),
            render_blockers: Vec::new(),
        };
        let state = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("half".to_owned(), "top".to_owned())],
        )
        .unwrap();
        let resolved = descriptor.resolve_properties(&state).unwrap();
        assert_eq!(resolved["half"], "top");
        assert_eq!(resolved["facing"], "north");
        assert!(descriptor.source_render_geometry_ready());
    }

    #[test]
    fn geometry_descriptor_rejects_out_of_domain_state_values() {
        let descriptor = SourceBlockstateGeometryDescriptor {
            block_id: NamespacedId::parse("minecraft:test_block").unwrap(),
            mapping_status: MappingStatus::Unresolved,
            canonical_source: "fixture".to_owned(),
            model_indexed: true,
            state_domains: BTreeMap::from([(
                "axis".to_owned(),
                BTreeSet::from(["x".to_owned(), "y".to_owned(), "z".to_owned()]),
            )]),
            default_properties: BTreeMap::from([("axis".to_owned(), "y".to_owned())]),
            blockstate_sha256: Some("0".repeat(64)),
            resource_path: Some("assets/minecraft/blockstates/test_block.json".to_owned()),
            closure_complete: true,
            model_application_count: 1,
            blockers: Vec::new(),
            render_blockers: Vec::new(),
        };
        let state = BlockStateKey::new(
            descriptor.block_id.clone(),
            [("axis".to_owned(), "north".to_owned())],
        )
        .unwrap();
        assert!(descriptor.resolve_properties(&state).is_err());
    }

    #[test]
    fn minecraft_model_adapter_describes_all_995_canonical_identities() {
        let (catalogue, library) = source_fixture();
        assert_eq!(library.blockstate_count(), MINECRAFT_1_19_2_BLOCKSTATE_COUNT);
        assert_eq!(library.model_count(), MINECRAFT_1_19_2_MODEL_COUNT);
        assert_eq!(library.texture_count(), MINECRAFT_1_19_2_TEXTURE_COUNT);

        let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library)
            .expect("all catalogue identities must receive a source-geometry disposition");
        let coverage = adapter.coverage();
        assert_eq!(coverage.described_identities, 995);
        assert_eq!(coverage.indexed_identities, 911);
        assert_eq!(coverage.outside_model_index, 84);
        assert_eq!(coverage.indexed_identities + coverage.outside_model_index, 995);
        assert_eq!(adapter.descriptors().count(), 995);
        assert_eq!(adapter.outside_model_index().len(), 84);

        let mut unresolved = 0usize;
        let mut incompatible = 0usize;
        let mut unsupported = 0usize;
        let mut available = 0usize;
        let mut local_only = 0usize;
        for entry in &catalogue.ordered_entries {
            match entry.status {
                MappingStatus::Unresolved => unresolved += 1,
                MappingStatus::Incompatible => incompatible += 1,
                MappingStatus::Unsupported => unsupported += 1,
                MappingStatus::Available => available += 1,
                MappingStatus::LocalOnly => local_only += 1,
            }
            let block_id = NamespacedId::parse(&entry.block_id).unwrap();
            let descriptor = adapter
                .descriptor(&block_id)
                .expect("every canonical identity must be described");
            assert_eq!(descriptor.mapping_status, entry.status, "{}", entry.block_id);
            assert_eq!(descriptor.canonical_source, entry.canonical_source, "{}", entry.block_id);
            if descriptor.model_indexed {
                assert!(descriptor.blockstate_sha256.as_ref().is_some_and(|sha| sha.len() == 64));
                assert!(descriptor.resource_path.as_deref().is_some_and(|path| {
                    path.starts_with("assets/") && path.ends_with(".json")
                }));
            } else {
                assert!(!descriptor.closure_complete, "{}", entry.block_id);
                assert!(descriptor.blockstate_sha256.is_none(), "{}", entry.block_id);
                assert!(descriptor.resource_path.is_none(), "{}", entry.block_id);
                assert!(!descriptor.blockers.is_empty(), "{}", entry.block_id);
                assert!(!descriptor.render_blockers.is_empty(), "{}", entry.block_id);
            }
            if !descriptor.render_blockers.is_empty() {
                assert!(!descriptor.source_render_geometry_ready(), "{}", entry.block_id);
            }
        }
        assert_eq!(unresolved, 991);
        assert_eq!(incompatible, 3);
        assert_eq!(unsupported, 1);
        assert_eq!(available, 0);
        assert_eq!(local_only, 0);
    }

    #[test]
    fn minecraft_model_adapter_resolves_source_default_states_without_material_admission() {
        let (catalogue, library) = source_fixture();
        let adapter = SourceBlockstateGeometryAdapter::from_catalogue(&catalogue, &library).unwrap();
        let mut resolved_ids = 0usize;
        let mut total_quads = 0usize;
        let position = BlockPosition { x: 7, y: 64, z: 11 };

        for (block_id, descriptor) in adapter.descriptors() {
            if descriptor.mapping_status != MappingStatus::Unresolved
                || !descriptor.source_render_geometry_ready()
            {
                continue;
            }
            let state = BlockStateKey::simple(&block_id.to_string()).unwrap();
            let resolved = adapter
                .resolve_source_geometry(&state, position, &library)
                .unwrap_or_else(|error| panic!("{} source geometry failed: {error}", block_id));
            total_quads += resolved
                .iter()
                .flat_map(|model| &model.material_batches)
                .map(|batch| batch.quads.len())
                .sum::<usize>();
            resolved_ids += 1;
        }

        assert!(resolved_ids > 0, "no unresolved canonical identity has render-supported source geometry");
        assert!(total_quads > 0, "render-supported source geometry emitted no quads");
    }

    #[test]
    fn minecraft_model_render_blockers_distinguish_geometry_from_dependency_closure() {
        assert!(is_render_blocking_construct(&serde_json::json!({
            "construct": "face.tintindex",
            "element_index": 0,
            "face": "up"
        })));
        assert!(is_render_blocking_construct(&serde_json::json!({
            "construct": "element.shade_false",
            "element_index": 0
        })));
        assert!(!is_render_blocking_construct(&serde_json::json!({
            "construct": "face.invalid_cullface",
            "element_index": 0,
            "face": "up"
        })));
        assert!(!is_render_blocking_construct(&serde_json::json!({
            "construct": "model.invalid_gui_light"
        })));
    }
}
