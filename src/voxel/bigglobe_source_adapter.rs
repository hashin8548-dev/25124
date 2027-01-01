//! Parallel Big Globe 3.12.0 source identity descriptors.
//!
//! Big Globe rows are not part of the pinned vanilla model library. This adapter preserves
//! their independently reconciled registry bindings, per-asset source pins, partial state
//! observations and unresolved behavior evidence. It deliberately does not convert partial
//! observations into a StateDefinition or admit any block into BlockStateRegistry.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{LoadedBlockCatalogue, MappingStatus, NamespacedId};

const BIGGLOBE_NAMESPACE: &str = "bigglobe";
const BIGGLOBE_SOURCE: &str = "bigglobe_3_12_0_registered_block_reconciliation";
const BIGGLOBE_EXPECTED_IDENTITIES: usize = 61;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigGlobeBlockstateAssetPin {
    pub resource_path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigGlobeSourceIdentityDescriptor {
    pub block_id: NamespacedId,
    pub mapping_status: MappingStatus,
    pub canonical_source: String,
    pub registration_status: String,
    pub registration_method: String,
    pub registry_field_owner: String,
    pub registry_field_name: String,
    pub registry_field_descriptor: String,
    pub concrete_block_class: String,
    pub source_class_name: Option<String>,
    pub class_binding_status: String,
    pub class_superclass: Option<String>,
    pub source_custom_class: bool,
    pub blockstate_asset: Option<BigGlobeBlockstateAssetPin>,
    pub observed_state_variants: usize,
    pub observed_property_values: BTreeMap<String, BTreeSet<String>>,
    pub default_state_status: String,
    pub behavior_review_status: String,
    pub dynamic_method_evidence_count: usize,
    pub behavior_evidence_path: String,
    pub behavior_evidence_sha256: String,
    pub semantic_material_keys: Vec<String>,
    pub worldgen_source_reference_count: usize,
    pub blockers: Vec<String>,
}

impl BigGlobeSourceIdentityDescriptor {
    pub fn has_complete_state_contract(&self) -> bool {
        self.default_state_status == "verified"
    }

    pub fn has_reviewed_behavior_contract(&self) -> bool {
        self.behavior_review_status == "verified"
    }

    pub fn has_no_known_blockers(&self) -> bool {
        self.blockers.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BigGlobeSourceAdapterCoverage {
    pub identities: usize,
    pub verified_registry_bindings: usize,
    pub blockstate_asset_pins: usize,
    pub missing_blockstate_assets: usize,
    pub complete_state_contracts: usize,
    pub reviewed_behavior_contracts: usize,
    pub descriptors_without_known_blockers: usize,
}

/// Source-backed descriptor inventory for the separate Big Globe namespace.
#[derive(Clone, Debug, Default)]
pub struct BigGlobeSourceAdapter {
    descriptors: BTreeMap<NamespacedId, BigGlobeSourceIdentityDescriptor>,
}

impl BigGlobeSourceAdapter {
    pub fn from_catalogue(catalogue: &LoadedBlockCatalogue) -> Result<Self, String> {
        let mut descriptors = BTreeMap::new();

        for entry in &catalogue.ordered_entries {
            let block_id = NamespacedId::parse(&entry.block_id)?;
            if block_id.namespace() != BIGGLOBE_NAMESPACE {
                continue;
            }
            if entry.canonical_source != BIGGLOBE_SOURCE {
                return Err(format!(
                    "Big Globe identity '{block_id}' uses unexpected canonical source '{}'",
                    entry.canonical_source
                ));
            }

            let source = entry.source_pack_state.as_ref().ok_or_else(|| {
                format!("Big Globe identity '{block_id}' has no pinned registration record")
            })?;
            let kind = string_field(source, "kind", &block_id)?;
            if kind != "registered_bigglobe_3_12_0_block" {
                return Err(format!(
                    "Big Globe identity '{block_id}' has unsupported source record kind '{kind}'"
                ));
            }

            let registration_status = string_field(source, "registration_status", &block_id)?;
            let registration_method = string_field(source, "registration_method", &block_id)?;
            let registry_field_owner = string_field(source, "registry_field_owner", &block_id)?;
            let registry_field_name = string_field(source, "registry_field_name", &block_id)?;
            let registry_field_descriptor =
                string_field(source, "registry_field_descriptor", &block_id)?;
            let concrete_block_class = string_field(source, "concrete_block_class", &block_id)?;
            let class_binding_status = string_field(source, "class_binding_status", &block_id)?;
            let source_custom_class = bool_field(source, "source_custom_class", &block_id)?;
            let class_superclass = optional_string_field(source, "class_superclass", &block_id)?;
            let default_state_status = string_field(source, "default_state_status", &block_id)?;
            let behavior_review_status =
                string_field(source, "source_behavior_review_status", &block_id)?;
            let dynamic_method_evidence_count =
                usize_field(source, "dynamic_method_evidence_count", &block_id)?;

            if registration_status != "verified_register_call_and_field_binding" {
                return Err(format!(
                    "Big Globe identity '{block_id}' registration evidence is not verified"
                ));
            }
            if registry_field_name.trim().is_empty()
                || registry_field_owner.trim().is_empty()
                || registry_field_descriptor.trim().is_empty()
                || concrete_block_class.trim().is_empty()
            {
                return Err(format!(
                    "Big Globe identity '{block_id}' has incomplete registry field/class binding"
                ));
            }

            let blockstate_asset_present =
                bool_field(source, "blockstate_asset_present", &block_id)?;
            let blockstate_asset = if blockstate_asset_present {
                let resource_path = string_field(source, "blockstate_path", &block_id)?;
                let sha256 = string_field(source, "blockstate_sha256", &block_id)?;
                let expected_path =
                    format!("assets/bigglobe/blockstates/{}.json", block_id.path());
                if resource_path != expected_path {
                    return Err(format!(
                        "Big Globe identity '{block_id}' blockstate path '{resource_path}' differs from expected source namespace path '{expected_path}'"
                    ));
                }
                validate_sha256(&sha256, &format!("{block_id} blockstate"))?;
                Some(BigGlobeBlockstateAssetPin { resource_path, sha256 })
            } else {
                if optional_string_field(source, "blockstate_path", &block_id)?.is_some()
                    || optional_string_field(source, "blockstate_sha256", &block_id)?.is_some()
                {
                    return Err(format!(
                        "Big Globe identity '{block_id}' marks its blockstate asset absent but retains a path or digest"
                    ));
                }
                None
            };

            let observed_state_variants =
                array_field(source, "state_variants_observed", &block_id)?.len();
            let property_observations =
                object_field(source, "state_property_values_observed", &block_id)?;
            let mut observed_property_values = BTreeMap::new();
            for (name, values) in property_observations {
                let values = values.as_array().ok_or_else(|| {
                    format!(
                        "Big Globe identity '{block_id}' observed property '{name}' is not an array"
                    )
                })?;
                let mut domain = BTreeSet::new();
                for value in values {
                    let value = value.as_str().ok_or_else(|| {
                        format!(
                            "Big Globe identity '{block_id}' observed property '{name}' contains a non-string value"
                        )
                    })?;
                    if !domain.insert(value.to_owned()) {
                        return Err(format!(
                            "Big Globe identity '{block_id}' repeats observed {name}='{value}'"
                        ));
                    }
                }
                observed_property_values.insert(name.clone(), domain);
            }

            let behavior = entry.source_behavior.as_ref().ok_or_else(|| {
                format!("Big Globe identity '{block_id}' has no source behavior evidence record")
            })?;
            let source_class_name = behavior.source_class_name.clone();
            let behavior_evidence_path = behavior.evidence_path.clone();
            let behavior_evidence_sha256 = behavior.evidence_sha256.clone();
            validate_sha256(
                &behavior_evidence_sha256,
                &format!("{block_id} behavior evidence"),
            )?;

            let semantic_material_keys =
                string_array_field(source, "semantic_material_keys_observed", &block_id)?;
            let worldgen_source_reference_count =
                array_field(source, "worldgen_source_references", &block_id)?.len();

            let mut blockers = Vec::new();
            if entry.status != MappingStatus::Available && entry.status != MappingStatus::LocalOnly {
                blockers.push(format!(
                    "canonical mapping remains {:?}; no runtime admission",
                    entry.status
                ));
            }
            if blockstate_asset.is_none() {
                blockers.push("Big Globe blockstate asset is not pinned".to_owned());
            }
            if default_state_status != "verified" {
                blockers.push(format!(
                    "complete registered StateDefinition/default state is {default_state_status}"
                ));
            }
            if behavior_review_status != "verified" {
                blockers.push(format!(
                    "source class lifecycle/method/callsite review remains {behavior_review_status}"
                ));
            }
            if entry.definition.is_none() || entry.canonical_state.is_none() {
                blockers.push("canonical runtime definition and state schema are missing".to_owned());
            }
            if entry.material_handle.is_none() {
                blockers.push("owner-authored material handle is missing".to_owned());
            }
            if entry.target_semantics.is_none() {
                blockers.push("pinned target mining/light/physical semantics are missing".to_owned());
            }

            let descriptor = BigGlobeSourceIdentityDescriptor {
                block_id: block_id.clone(),
                mapping_status: entry.status,
                canonical_source: entry.canonical_source.clone(),
                registration_status,
                registration_method,
                registry_field_owner,
                registry_field_name,
                registry_field_descriptor,
                concrete_block_class,
                source_class_name,
                class_binding_status,
                class_superclass,
                source_custom_class,
                blockstate_asset,
                observed_state_variants,
                observed_property_values,
                default_state_status,
                behavior_review_status,
                dynamic_method_evidence_count,
                behavior_evidence_path,
                behavior_evidence_sha256,
                semantic_material_keys,
                worldgen_source_reference_count,
                blockers,
            };

            if descriptors.insert(block_id.clone(), descriptor).is_some() {
                return Err(format!("Big Globe source adapter repeats identity '{block_id}'"));
            }
        }

        if descriptors.len() != BIGGLOBE_EXPECTED_IDENTITIES {
            return Err(format!(
                "Big Globe source adapter found {} identities; expected {} pinned registry identities",
                descriptors.len(),
                BIGGLOBE_EXPECTED_IDENTITIES
            ));
        }

        Ok(Self { descriptors })
    }

    pub fn descriptor(
        &self,
        block_id: &NamespacedId,
    ) -> Option<&BigGlobeSourceIdentityDescriptor> {
        self.descriptors.get(block_id)
    }

    pub fn descriptors(
        &self,
    ) -> impl Iterator<Item = (&NamespacedId, &BigGlobeSourceIdentityDescriptor)> {
        self.descriptors.iter()
    }

    pub fn coverage(&self) -> BigGlobeSourceAdapterCoverage {
        let mut coverage = BigGlobeSourceAdapterCoverage {
            identities: self.descriptors.len(),
            ..BigGlobeSourceAdapterCoverage::default()
        };
        for descriptor in self.descriptors.values() {
            coverage.verified_registry_bindings +=
                (descriptor.registration_status == "verified_register_call_and_field_binding") as usize;
            coverage.blockstate_asset_pins += descriptor.blockstate_asset.is_some() as usize;
            coverage.missing_blockstate_assets += descriptor.blockstate_asset.is_none() as usize;
            coverage.complete_state_contracts += descriptor.has_complete_state_contract() as usize;
            coverage.reviewed_behavior_contracts +=
                descriptor.has_reviewed_behavior_contract() as usize;
            coverage.descriptors_without_known_blockers += descriptor.has_no_known_blockers() as usize;
        }
        coverage
    }
}

fn value_field<'a>(
    value: &'a Value,
    name: &str,
    block_id: &NamespacedId,
) -> Result<&'a Value, String> {
    value.get(name).ok_or_else(|| {
        format!("Big Globe identity '{block_id}' source record is missing field '{name}'")
    })
}

fn string_field(value: &Value, name: &str, block_id: &NamespacedId) -> Result<String, String> {
    value_field(value, name, block_id)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            format!("Big Globe identity '{block_id}' source field '{name}' must be a string")
        })
}

fn optional_string_field(
    value: &Value,
    name: &str,
    block_id: &NamespacedId,
) -> Result<Option<String>, String> {
    match value.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_str().map(|value| Some(value.to_owned())).ok_or_else(|| {
            format!("Big Globe identity '{block_id}' optional field '{name}' must be a string")
        }),
    }
}

fn bool_field(value: &Value, name: &str, block_id: &NamespacedId) -> Result<bool, String> {
    value_field(value, name, block_id)?
        .as_bool()
        .ok_or_else(|| {
            format!("Big Globe identity '{block_id}' source field '{name}' must be boolean")
        })
}

fn usize_field(value: &Value, name: &str, block_id: &NamespacedId) -> Result<usize, String> {
    value_field(value, name, block_id)?
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| {
            format!("Big Globe identity '{block_id}' source field '{name}' must be a non-negative integer")
        })
}

fn object_field<'a>(
    value: &'a Value,
    name: &str,
    block_id: &NamespacedId,
) -> Result<&'a serde_json::Map<String, Value>, String> {
    value_field(value, name, block_id)?
        .as_object()
        .ok_or_else(|| {
            format!("Big Globe identity '{block_id}' source field '{name}' must be an object")
        })
}

fn array_field<'a>(
    value: &'a Value,
    name: &str,
    block_id: &NamespacedId,
) -> Result<&'a Vec<Value>, String> {
    value_field(value, name, block_id)?
        .as_array()
        .ok_or_else(|| {
            format!("Big Globe identity '{block_id}' source field '{name}' must be an array")
        })
}

fn string_array_field(
    value: &Value,
    name: &str,
    block_id: &NamespacedId,
) -> Result<Vec<String>, String> {
    array_field(value, name, block_id)?
        .iter()
        .map(|value| {
            value.as_str().map(str::to_owned).ok_or_else(|| {
                format!(
                    "Big Globe identity '{block_id}' source field '{name}' contains a non-string value"
                )
            })
        })
        .collect()
}

fn validate_sha256(value: &str, label: &str) -> Result<(), String> {
    if value.len() != 64
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(format!("{label} must contain an exact 64-character hexadecimal SHA-256"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_digest_validation_rejects_malformed_hashes() {
        assert!(validate_sha256(&"a".repeat(64), "fixture").is_ok());
        assert!(validate_sha256(&"g".repeat(64), "fixture").is_err());
        assert!(validate_sha256(&"a".repeat(63), "fixture").is_err());
    }

    #[test]
    fn namespace_asset_path_is_block_identity_derived() {
        let id = NamespacedId::parse("bigglobe:charred_slab").unwrap();
        assert_eq!(
            format!("assets/bigglobe/blockstates/{}.json", id.path()),
            "assets/bigglobe/blockstates/charred_slab.json"
        );
    }
}
