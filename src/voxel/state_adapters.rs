//! Generic state-interaction adapters for registered block families.
//!
//! These adapters bind canonical property domains to the existing owner-plus-ledger commit
//! boundary. They intentionally do not claim redstone propagation, timed releases, fluid
//! placement, or fluid simulation; those remain separate lifecycle integrations.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    BlockBehaviorOwnerScope, BlockBehaviorScheduler, BlockBehaviorTrigger,
    VoxelBehaviorCommitResult, BlockPosition, BlockRayHit, BlockStateKey,
    BlockStateRegistry, LoadedBlockCatalogue, MappingStatus, NamespacedId,
    SourceBehaviorClassification, VoxelEditLedger, VoxelTargetStateChange, VoxelWorldOwner,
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


#[derive(Clone, Debug, PartialEq, Eq)]
enum SourceBlockUseKind {
    SingleBoolean { toggle_property: String },
    PairedBoolean {
        half_property: String,
        lower_value: String,
        upper_value: String,
        toggle_property: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceBlockUseDescriptor {
    block_id: NamespacedId,
    mapping_status: MappingStatus,
    source_class_name: String,
    evidence_path: String,
    evidence_sha256: String,
    kind: SourceBlockUseKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceBlockUseAdapterCoverage {
    pub block_identities: usize,
    pub paired_door_identities: usize,
    pub fence_gate_identities: usize,
    pub trapdoor_identities: usize,
}

/// Source-backed use interactions for doors, fence gates and trapdoors.
///
/// It indexes the exact 1.19.2 source-class cohorts and onUse evidence. Door halves are
/// synchronized with one owner+ledger batch commit; gate/trapdoor state changes use the same
/// owner transaction boundary. It does not implement placement/survival, neighbor updates,
/// powered redstone, pressure-plate occupancy, button release timers or bucket fluid transfer.
#[derive(Clone, Debug, Default)]
pub struct SourceBlockUseAdapter {
    descriptors: BTreeMap<NamespacedId, SourceBlockUseDescriptor>,
}

impl SourceBlockUseAdapter {
    pub fn from_catalogue(catalogue: &LoadedBlockCatalogue) -> Result<Self, String> {
        const REVIEW: &str = "verified_pinned_1_19_2_class_superclass_and_implemented_interface_mapping";
        let mut descriptors = BTreeMap::new();

        for entry in &catalogue.ordered_entries {
            let Some(evidence) = entry.source_behavior.as_ref() else { continue };
            let Some(source_class_name) = evidence.source_class_name.as_deref() else { continue };
            let kind = match source_class_name {
                "net.minecraft.block.DoorBlock" => {
                    if !evidence.source_class_capability_families.iter()
                        .any(|family| family == "two_block_interactive_structure")
                    {
                        return Err(format!(
                            "{} DoorBlock source evidence is missing the two-block structure capability",
                            entry.block_id
                        ));
                    }
                    SourceBlockUseKind::PairedBoolean {
                        half_property: "half".to_owned(),
                        lower_value: "lower".to_owned(),
                        upper_value: "upper".to_owned(),
                        toggle_property: "open".to_owned(),
                    }
                }
                "net.minecraft.block.FenceGateBlock" => {
                    if !evidence.source_class_capability_families.iter()
                        .any(|family| family == "interactive_gate_state")
                    {
                        return Err(format!(
                            "{} FenceGateBlock source evidence is missing the gate-state capability",
                            entry.block_id
                        ));
                    }
                    SourceBlockUseKind::SingleBoolean {
                        toggle_property: "open".to_owned(),
                    }
                }
                "net.minecraft.block.TrapdoorBlock" => {
                    if !evidence.source_class_capability_families.iter()
                        .any(|family| family == "interactive_trapdoor_state")
                    {
                        return Err(format!(
                            "{} TrapdoorBlock source evidence is missing the trapdoor-state capability",
                            entry.block_id
                        ));
                    }
                    SourceBlockUseKind::SingleBoolean {
                        toggle_property: "open".to_owned(),
                    }
                }
                _ => continue,
            };

            if evidence.classification != SourceBehaviorClassification::Dynamic
                || !evidence.handler_families.iter().any(|family| family == "interactive_use")
                || !evidence.lifecycle_method_names.iter().any(|method| method == "onUse")
                || evidence.review_status != REVIEW
            {
                return Err(format!(
                    "{} source use interaction is not backed by the reviewed dynamic onUse evidence",
                    entry.block_id
                ));
            }

            let canonical = entry.canonical_state.as_ref().ok_or_else(|| {
                format!("{} source use interaction has no canonical state descriptor", entry.block_id)
            })?;
            if canonical.defaults_status != "decoded" {
                return Err(format!(
                    "{} source use interaction canonical defaults are not decoded",
                    entry.block_id
                ));
            }
            let open_domain = canonical.properties.get("open")
                .map(|property| property.allowed_values.iter().cloned().collect::<BTreeSet<_>>())
                .unwrap_or_default();
            if open_domain != boolean_domain() {
                return Err(format!(
                    "{} source onUse interaction requires an exact boolean 'open' property",
                    entry.block_id
                ));
            }
            if let SourceBlockUseKind::PairedBoolean {
                half_property,
                lower_value,
                upper_value,
                ..
            } = &kind
            {
                let half_domain = canonical.properties.get(half_property)
                    .map(|property| property.allowed_values.iter().cloned().collect::<BTreeSet<_>>())
                    .unwrap_or_default();
                if half_domain != BTreeSet::from([lower_value.clone(), upper_value.clone()]) {
                    return Err(format!(
                        "{} door source state does not declare exact lower/upper halves",
                        entry.block_id
                    ));
                }
            }

            let block_id = NamespacedId::parse(&entry.block_id)?;
            let descriptor = SourceBlockUseDescriptor {
                block_id: block_id.clone(),
                mapping_status: entry.status,
                source_class_name: source_class_name.to_owned(),
                evidence_path: evidence.evidence_path.clone(),
                evidence_sha256: evidence.evidence_sha256.clone(),
                kind,
            };
            if descriptors.insert(block_id.clone(), descriptor).is_some() {
                return Err(format!("source block-use adapter repeats identity '{block_id}'"));
            }
        }

        Ok(Self { descriptors })
    }

    pub fn coverage(&self) -> SourceBlockUseAdapterCoverage {
        let mut coverage = SourceBlockUseAdapterCoverage {
            block_identities: self.descriptors.len(),
            ..SourceBlockUseAdapterCoverage::default()
        };
        for descriptor in self.descriptors.values() {
            match &descriptor.kind {
                SourceBlockUseKind::PairedBoolean { .. } => coverage.paired_door_identities += 1,
                SourceBlockUseKind::SingleBoolean { .. }
                    if descriptor.source_class_name == "net.minecraft.block.FenceGateBlock" =>
                {
                    coverage.fence_gate_identities += 1;
                }
                SourceBlockUseKind::SingleBoolean { .. }
                    if descriptor.source_class_name == "net.minecraft.block.TrapdoorBlock" =>
                {
                    coverage.trapdoor_identities += 1;
                }
                _ => {}
            }
        }
        coverage
    }

    pub fn supports(&self, block_id: &NamespacedId) -> bool {
        self.descriptors.contains_key(block_id)
    }

    /// Returns None for blocks outside these three exact source cohorts. A matching descriptor
    /// must also pass live mapping admission and owner registry canonicalization before use.
    pub fn use_target(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        ledger: &mut VoxelEditLedger,
    ) -> Result<Option<VoxelBehaviorCommitResult>, String> {
        let Some(descriptor) = self.descriptors.get(&target.state.block_id) else {
            return Ok(None);
        };
        if !matches!(descriptor.mapping_status, MappingStatus::Available | MappingStatus::LocalOnly) {
            return Err(format!(
                "{} source use behavior is not admitted ({:?}); source class={} evidence={}#{}",
                descriptor.block_id,
                descriptor.mapping_status,
                descriptor.source_class_name,
                descriptor.evidence_path,
                descriptor.evidence_sha256
            ));
        }

        let epoch = owner.read_epoch()?;
        if epoch.world_id() != target.world_id
            || epoch.world_revision() != target.world_revision
            || epoch.owner_epoch_sequence() != target.owner_epoch_sequence
        {
            return Err("source use target belongs to a stale owner epoch".to_owned());
        }
        let canonical_target = epoch.registry().canonicalize(&target.state)?;
        if canonical_target != target.state {
            return Err("source use target state is not canonical in the owner registry".to_owned());
        }

        let commit = match &descriptor.kind {
            SourceBlockUseKind::SingleBoolean { toggle_property } => {
                ensure_boolean_value(&target.state, toggle_property)?;
                owner.toggle_target_boolean_property_with_ledger(target, toggle_property, ledger)?
            }
            SourceBlockUseKind::PairedBoolean {
                half_property,
                lower_value,
                upper_value,
                toggle_property,
            } => {
                ensure_boolean_value(&target.state, toggle_property)?;
                self.toggle_paired_state(
                    owner,
                    target,
                    &epoch,
                    half_property,
                    lower_value,
                    upper_value,
                    toggle_property,
                    ledger,
                )?
            }
        };
        Ok(Some(commit))
    }

    fn toggle_paired_state(
        &self,
        owner: &VoxelWorldOwner,
        target: &BlockRayHit,
        epoch: &super::VoxelWorldEpoch,
        half_property: &str,
        lower_value: &str,
        upper_value: &str,
        toggle_property: &str,
        ledger: &mut VoxelEditLedger,
    ) -> Result<VoxelBehaviorCommitResult, String> {
        let current_chunk = epoch.region().source_chunk(target.source_chunk_coord)
            .ok_or_else(|| "paired door source chunk is unavailable".to_owned())?;
        if current_chunk.chunk_revision() != target.chunk_revision {
            return Err("paired door target source chunk revision is stale".to_owned());
        }
        let current_target = epoch
            .region()
            .get_block_state(target.position)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "paired door target position is outside the owner region".to_owned())?;
        if epoch.registry().canonicalize(&current_target)? != target.state {
            return Err("paired door target state changed after the hit was captured".to_owned());
        }

        let half = target.state.properties.get(half_property)
            .map(String::as_str)
            .ok_or_else(|| format!("{} target has no '{half_property}' half property", target.state.block_id))?;
        let (sibling_y, expected_sibling_half) = if half == lower_value {
            (
                target.position.y.checked_add(1)
                    .ok_or_else(|| "paired door upper-half Y coordinate overflowed".to_owned())?,
                upper_value,
            )
        } else if half == upper_value {
            (
                target.position.y.checked_sub(1)
                    .ok_or_else(|| "paired door lower-half Y coordinate underflowed".to_owned())?,
                lower_value,
            )
        } else {
            return Err(format!(
                "{} target has unsupported '{half_property}' value '{half}'",
                target.state.block_id
            ));
        };
        let sibling_position = BlockPosition { y: sibling_y, ..target.position };
        let sibling_raw = epoch
            .region()
            .get_block_state(sibling_position)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "paired door half is outside the owner region".to_owned())?;
        let sibling_state = epoch.registry().canonicalize(&sibling_raw)?;
        if sibling_state.block_id != target.state.block_id {
            return Err(format!(
                "paired door at {:?} requires matching {} at {:?}, found {}",
                target.position, target.state.block_id, sibling_position, sibling_state.block_id
            ));
        }
        if sibling_state.properties.get(half_property).map(String::as_str)
            != Some(expected_sibling_half)
        {
            return Err(format!(
                "paired door at {:?} has no correctly oriented {:?} partner at {:?}",
                target.position, expected_sibling_half, sibling_position
            ));
        }

        let mut target_shared = target.state.properties.clone();
        target_shared.remove(half_property);
        let mut sibling_shared = sibling_state.properties.clone();
        sibling_shared.remove(half_property);
        if target_shared != sibling_shared {
            return Err(format!(
                "paired door halves at {:?} and {:?} disagree on shared state",
                target.position, sibling_position
            ));
        }

        let target_next = toggle_boolean_state(&target.state, toggle_property)?;
        let sibling_next = toggle_boolean_state(&sibling_state, toggle_property)?;
        let mut sibling_hit = target.clone();
        sibling_hit.position = sibling_position;
        sibling_hit.state = sibling_state;
        let changes = [
            VoxelTargetStateChange { target: target.clone(), next_state: target_next },
            VoxelTargetStateChange { target: sibling_hit, next_state: sibling_next },
        ];
        owner.update_target_state_batch_with_ledger(&changes, ledger)
    }
}

fn ensure_boolean_value(state: &BlockStateKey, property: &str) -> Result<(), String> {
    match state.property(property) {
        Some("false" | "true") => Ok(()),
        _ => Err(format!(
            "{} has no canonical false/true value for '{property}'",
            state.block_id
        )),
    }
}

fn toggle_boolean_state(state: &BlockStateKey, property: &str) -> Result<BlockStateKey, String> {
    ensure_boolean_value(state, property)?;
    let mut properties = state.properties.clone();
    let current = properties.get(property).map(String::as_str).unwrap_or("false");
    properties.insert(
        property.to_owned(),
        if current == "true" { "false" } else { "true" }.to_owned(),
    );
    BlockStateKey::new(state.block_id.clone(), properties)
}



#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceTickBehaviorDescriptor {
    pub block_id: NamespacedId,
    pub mapping_status: MappingStatus,
    pub source_class_name: String,
    pub evidence_path: String,
    pub evidence_sha256: String,
    pub source_random_tick: bool,
    pub source_scheduled_tick: bool,
    pub handler_random_tick: bool,
    pub handler_scheduled_tick: bool,
    pub behavior_registerable: bool,
    pub blockers: Vec<String>,
}

impl SourceTickBehaviorDescriptor {
    pub fn can_schedule(&self, trigger: BlockBehaviorTrigger) -> bool {
        if !matches!(self.mapping_status, MappingStatus::Available | MappingStatus::LocalOnly)
            || !self.behavior_registerable
            || !self.blockers.is_empty()
        {
            return false;
        }
        match trigger {
            BlockBehaviorTrigger::RandomTick => self.source_random_tick && self.handler_random_tick,
            BlockBehaviorTrigger::ScheduledTick => self.source_scheduled_tick && self.handler_scheduled_tick,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceTickBehaviorAdapterCoverage {
    pub identities: usize,
    pub random_tick_identities: usize,
    pub scheduled_tick_identities: usize,
    pub identities_with_both_tick_kinds: usize,
    pub registerable_handlers: usize,
    pub admitted_random_tick_identities: usize,
    pub admitted_scheduled_tick_identities: usize,
}

/// Binds source-observed randomTick/scheduledTick methods to the bounded owner scheduler.
/// The authoritative world simulation supplies selected random positions and source delay
/// intervals. This adapter never guesses RNG state, random-tick frequency or scheduled delay.
#[derive(Clone, Debug, Default)]
pub struct SourceTickBehaviorAdapter {
    descriptors: BTreeMap<NamespacedId, SourceTickBehaviorDescriptor>,
}

impl SourceTickBehaviorAdapter {
    pub fn from_catalogue(catalogue: &LoadedBlockCatalogue) -> Result<Self, String> {
        const VERIFIED_REVIEW: &str =
            "verified_pinned_1_19_2_class_superclass_and_implemented_interface_mapping";
        let mut descriptors = BTreeMap::new();

        for entry in &catalogue.ordered_entries {
            let Some(evidence) = entry.source_behavior.as_ref() else { continue };
            if evidence.classification != SourceBehaviorClassification::Dynamic {
                continue;
            }
            let methods = &evidence.lifecycle_method_names;
            let families = &evidence.handler_families;
            let source_random_tick = families.iter().any(|family| family == "random_tick")
                && methods.iter().any(|method| method == "randomTick");
            let source_scheduled_tick = families.iter().any(|family| family == "scheduled_tick")
                && methods.iter().any(|method| method == "scheduledTick");
            if !source_random_tick && !source_scheduled_tick {
                continue;
            }

            let block_id = NamespacedId::parse(&entry.block_id)?;
            if evidence.review_status != VERIFIED_REVIEW {
                return Err(format!(
                    "{block_id} tick lifecycle methods are not bound to the verified pinned source class review"
                ));
            }
            if !valid_sha256(&evidence.evidence_sha256) {
                return Err(format!("{block_id} tick lifecycle evidence SHA-256 is malformed"));
            }

            let behavior = entry.behavior_definition.as_ref();
            let handler_random_tick = behavior.is_some_and(|definition| {
                definition.handler.supports_trigger(BlockBehaviorTrigger::RandomTick)
            });
            let handler_scheduled_tick = behavior.is_some_and(|definition| {
                definition.handler.supports_trigger(BlockBehaviorTrigger::ScheduledTick)
            });
            let behavior_registerable = behavior.is_some_and(|definition| definition.is_registerable());
            let mut blockers = Vec::new();
            if !matches!(entry.status, MappingStatus::Available | MappingStatus::LocalOnly) {
                blockers.push(format!("canonical mapping remains {:?}", entry.status));
            }
            if !behavior_registerable {
                blockers.push(
                    "typed behavior is blocked or incomplete; source tick method alone cannot authorize evaluation"
                        .to_owned()
                );
            }
            if source_random_tick && !handler_random_tick {
                blockers.push(
                    "source randomTick method has no matching registerable RandomTick handler"
                        .to_owned()
                );
            }
            if source_scheduled_tick && !handler_scheduled_tick {
                blockers.push(
                    "source scheduledTick method has no matching registerable ScheduledTick handler"
                        .to_owned()
                );
            }

            let descriptor = SourceTickBehaviorDescriptor {
                block_id: block_id.clone(),
                mapping_status: entry.status,
                source_class_name: evidence.source_class_name.clone().unwrap_or_default(),
                evidence_path: evidence.evidence_path.clone(),
                evidence_sha256: evidence.evidence_sha256.clone(),
                source_random_tick,
                source_scheduled_tick,
                handler_random_tick,
                handler_scheduled_tick,
                behavior_registerable,
                blockers,
            };
            if descriptors.insert(block_id.clone(), descriptor).is_some() {
                return Err(format!("source tick adapter repeats identity '{block_id}'"));
            }
        }

        Ok(Self { descriptors })
    }

    pub fn descriptor(&self, block_id: &NamespacedId) -> Option<&SourceTickBehaviorDescriptor> {
        self.descriptors.get(block_id)
    }

    pub fn descriptors(&self) -> impl Iterator<Item = (&NamespacedId, &SourceTickBehaviorDescriptor)> {
        self.descriptors.iter()
    }

    pub fn coverage(&self) -> SourceTickBehaviorAdapterCoverage {
        let mut coverage = SourceTickBehaviorAdapterCoverage {
            identities: self.descriptors.len(),
            ..SourceTickBehaviorAdapterCoverage::default()
        };
        for descriptor in self.descriptors.values() {
            coverage.random_tick_identities += descriptor.source_random_tick as usize;
            coverage.scheduled_tick_identities += descriptor.source_scheduled_tick as usize;
            coverage.identities_with_both_tick_kinds +=
                (descriptor.source_random_tick && descriptor.source_scheduled_tick) as usize;
            coverage.registerable_handlers += descriptor.behavior_registerable as usize;
            coverage.admitted_random_tick_identities +=
                descriptor.can_schedule(BlockBehaviorTrigger::RandomTick) as usize;
            coverage.admitted_scheduled_tick_identities +=
                descriptor.can_schedule(BlockBehaviorTrigger::ScheduledTick) as usize;
        }
        coverage
    }

    /// Enqueue a random tick position selected by the authoritative world random-tick sampler.
    pub fn schedule_random_tick(
        &self,
        scheduler: &mut BlockBehaviorScheduler,
        owner_scope: BlockBehaviorOwnerScope,
        current_tick: u64,
        position: BlockPosition,
        expected_state: BlockStateKey,
    ) -> Result<u64, String> {
        self.require_trigger(&expected_state, BlockBehaviorTrigger::RandomTick)?;
        scheduler.schedule_at(
            owner_scope, current_tick, position, expected_state,
            BlockBehaviorTrigger::RandomTick,
        )
    }

    /// Enqueue a source-specified delayed tick. delay_ticks must come from the pinned source
    /// policy; the adapter does not infer timing from a block-family or class name.
    pub fn schedule_scheduled_tick(
        &self,
        scheduler: &mut BlockBehaviorScheduler,
        owner_scope: BlockBehaviorOwnerScope,
        current_tick: u64,
        delay_ticks: u32,
        position: BlockPosition,
        expected_state: BlockStateKey,
    ) -> Result<u64, String> {
        self.require_trigger(&expected_state, BlockBehaviorTrigger::ScheduledTick)?;
        scheduler.schedule_after(
            owner_scope, current_tick, delay_ticks, position, expected_state,
        )
    }

    fn require_trigger(
        &self,
        state: &BlockStateKey,
        trigger: BlockBehaviorTrigger,
    ) -> Result<&SourceTickBehaviorDescriptor, String> {
        let descriptor = self.descriptors.get(&state.block_id).ok_or_else(|| {
            format!("'{}' has no reviewed source tick descriptor", state.block_id)
        })?;
        if !descriptor.can_schedule(trigger) {
            return Err(format!(
                "{} cannot schedule {:?}: {}",
                state.block_id, trigger, descriptor.blockers.join("; ")
            ));
        }
        Ok(descriptor)
    }
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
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
    #[test]
    fn paired_state_toggle_preserves_shared_properties_and_flips_only_open() {
        let lower = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_door").unwrap(),
            [
                ("facing".to_owned(), "east".to_owned()),
                ("half".to_owned(), "lower".to_owned()),
                ("hinge".to_owned(), "right".to_owned()),
                ("open".to_owned(), "false".to_owned()),
                ("powered".to_owned(), "false".to_owned()),
            ],
        ).unwrap();
        let upper = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_door").unwrap(),
            [
                ("facing".to_owned(), "east".to_owned()),
                ("half".to_owned(), "upper".to_owned()),
                ("hinge".to_owned(), "right".to_owned()),
                ("open".to_owned(), "false".to_owned()),
                ("powered".to_owned(), "false".to_owned()),
            ],
        ).unwrap();
        let next_lower = toggle_boolean_state(&lower, "open").unwrap();
        let next_upper = toggle_boolean_state(&upper, "open").unwrap();
        assert_eq!(next_lower.property("open"), Some("true"));
        assert_eq!(next_upper.property("open"), Some("true"));
        assert_eq!(next_lower.property("half"), Some("lower"));
        assert_eq!(next_upper.property("half"), Some("upper"));
        assert_eq!(next_lower.property("facing"), Some("east"));
        assert_eq!(next_upper.property("hinge"), Some("right"));
        assert_eq!(next_lower.property("powered"), Some("false"));
    }

    #[test]
    fn paired_state_toggle_rejects_missing_or_non_boolean_open_properties() {
        let no_open = BlockStateKey::simple("minecraft:oak_door").unwrap();
        assert!(toggle_boolean_state(&no_open, "open").is_err());
        let invalid = BlockStateKey::new(
            NamespacedId::parse("minecraft:oak_door").unwrap(),
            [("open".to_owned(), "unknown".to_owned())],
        ).unwrap();
        assert!(toggle_boolean_state(&invalid, "open").is_err());
    }

}
