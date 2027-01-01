//! Generic state-interaction adapters for registered block families.
//!
//! These adapters bind canonical property domains to the existing owner-plus-ledger commit
//! boundary. They intentionally do not claim redstone propagation, timed releases, fluid
//! placement, or fluid simulation; those remain separate lifecycle integrations.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    VoxelBehaviorCommitResult, BlockRayHit, BlockStateRegistry, NamespacedId, VoxelEditLedger,
    VoxelWorldOwner,
};

fn boolean_domain() -> BTreeSet<String> {
    BTreeSet::from(["false".to_owned(), "true".to_owned()])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BooleanStateInteractionCoverage {
    pub block_identities: usize,
    pub boolean_properties: usize,
}

/// Indexes all explicit boolean state properties in the admitted registry.
///
/// This single family adapter supports boolean state reducers used by buttons, plates, doors,
/// gates, trapdoors, and waterlogged blocks where those identities are admitted. It changes
/// only the requested property; tick scheduling and redstone-network effects remain separate.
#[derive(Clone, Debug, Default)]
pub struct BooleanStateInteractionAdapter {
    properties: BTreeMap<NamespacedId, BTreeSet<String>>,
}

impl BooleanStateInteractionAdapter {
    pub fn from_registry(registry: &BlockStateRegistry) -> Result<Self, String> {
        let mut properties = BTreeMap::new();
        for definition in registry.definitions() {
            let boolean_names: BTreeSet<_> = definition.properties.iter()
                .filter(|(_, property)| property.allowed_values == boolean_domain())
                .map(|(name, _)| name.clone())
                .collect();
            if !boolean_names.is_empty() {
                properties.insert(definition.block_id.clone(), boolean_names);
            }
        }
        Ok(Self { properties })
    }

    pub fn coverage(&self) -> BooleanStateInteractionCoverage {
        BooleanStateInteractionCoverage {
            block_identities: self.properties.len(),
            boolean_properties: self.properties.values().map(BTreeSet::len).sum(),
        }
    }

    pub fn supports(&self, block_id: &NamespacedId, property: &str) -> bool {
        self.properties.get(block_id).is_some_and(|names| names.contains(property))
    }

    pub fn toggle(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        property: &str,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        self.ensure_property(target, property)?;
        owner.toggle_target_boolean_property_with_ledger(target, property, ledger)
    }

    pub fn set(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        property: &str,
        value: bool,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        self.ensure_property(target, property)?;
        owner.set_target_property_with_ledger(
            target,
            property,
            if value { "true" } else { "false" },
            ledger,
        )
    }

    fn ensure_property(&self, target: &BlockRayHit, property: &str) -> Result<(), String> {
        if !self.supports(&target.state.block_id, property) {
            return Err(format!(
                "boolean state adapter does not index {property} on {}",
                target.state.block_id
            ));
        }
        if !matches!(target.state.property(property), Some("true" | "false")) {
            return Err(format!(
                "target state for {} has no canonical boolean value for '{property}'",
                target.state.block_id
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaterloggedBlockAdapterCoverage {
    pub block_identities: usize,
}

/// Indexes admitted block definitions whose capabilities explicitly declare waterloggable=true.
///
/// Fill/drain only update the canonical waterlogged bit through VoxelWorldOwner's existing
/// atomic transaction. They do not create fluid, check bucket items, or propagate fluid levels.
#[derive(Clone, Debug, Default)]
pub struct WaterloggedBlockAdapter {
    block_ids: BTreeSet<NamespacedId>,
}

impl WaterloggedBlockAdapter {
    pub fn from_registry(registry: &BlockStateRegistry) -> Result<Self, String> {
        let mut block_ids = BTreeSet::new();
        for definition in registry.definitions() {
            if !definition.capabilities.waterloggable {
                continue;
            }
            let property = definition.properties.get("waterlogged").ok_or_else(|| {
                format!(
                    "{} declares waterloggable capability without a waterlogged property",
                    definition.block_id
                )
            })?;
            if property.allowed_values != boolean_domain() {
                return Err(format!(
                    "{} waterlogged property must have the exact false/true domain",
                    definition.block_id
                ));
            }
            block_ids.insert(definition.block_id.clone());
        }
        Ok(Self { block_ids })
    }

    pub fn coverage(&self) -> WaterloggedBlockAdapterCoverage {
        WaterloggedBlockAdapterCoverage {
            block_identities: self.block_ids.len(),
        }
    }

    pub fn supports(&self, block_id: &NamespacedId) -> bool {
        self.block_ids.contains(block_id)
    }

    pub fn fill(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        self.set_waterlogged(owner, target, true, ledger)
    }

    pub fn drain(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        self.set_waterlogged(owner, target, false, ledger)
    }

    fn set_waterlogged(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        value: bool,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        if !self.supports(&target.state.block_id) {
            return Err(format!(
                "waterlogged adapter does not index {}",
                target.state.block_id
            ));
        }
        owner.set_waterlogged_target_with_ledger(target, value, ledger)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel::{BlockStateDefinition, StatePropertyDefinition};

    #[test]
    fn boolean_adapter_indexes_only_exact_boolean_domains() {
        let mut registry = BlockStateRegistry::new();
        let mut definition = BlockStateDefinition::full_cube("minecraft:lever_fixture").unwrap();
        definition.properties.insert(
            "powered".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            ).unwrap(),
        );
        registry.register(definition).unwrap();

        let adapter = BooleanStateInteractionAdapter::from_registry(&registry).unwrap();
        assert!(adapter.supports(&NamespacedId::parse("minecraft:lever_fixture").unwrap(), "powered"));
        assert!(!adapter.supports(&NamespacedId::parse("minecraft:lever_fixture").unwrap(), "facing"));
        assert_eq!(adapter.coverage().boolean_properties, 1);
    }

    #[test]
    fn waterlogged_adapter_requires_explicit_capability_and_boolean_property() {
        let mut registry = BlockStateRegistry::new();
        let mut definition = BlockStateDefinition::full_cube("minecraft:fence_fixture").unwrap();
        definition.properties.insert(
            "waterlogged".to_owned(),
            StatePropertyDefinition::enumeration(
                ["false".to_owned(), "true".to_owned()],
                Some("false".to_owned()),
            ).unwrap(),
        );
        definition.capabilities.waterloggable = true;
        registry.register(definition).unwrap();

        let adapter = WaterloggedBlockAdapter::from_registry(&registry).unwrap();
        assert!(adapter.supports(&NamespacedId::parse("minecraft:fence_fixture").unwrap()));
        assert_eq!(adapter.coverage().block_identities, 1);
    }
}
