import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { assertIdentityPartitions, assertPinnedSourceHash, assertV4CatalogueInvariants, isFailClosedDynamic, wrapBehaviorDefinition } from "./voxel_catalogue_semantics_v4.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const paths = {
  catalogue: resolve(root, "data/voxel_block_catalogue.json"),
  vanilla: resolve(root, "target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json"),
  bigglobe: resolve(root, "target/voxel-catalogue-reference/bigglobe-block-semantics.json"),
  sourceAudit: resolve(root, "target/voxel-catalogue-reference/miejojo-source-pack-audit-v2.json"),
  materials: resolve(root, "data/blocks.json"),
};
const expected = {
  vanilla: "bdfc30d6d0c01a3f4def6aed5f79c7a2f7cc78ec98ce4d29243839f4d2e43496",
  bigglobe: "264180353b8397c51570d9f28997151fa389faf8d9c8caef413c89e3dbc0d42a",
  sourceAudit: "47d449e97274453031f59d8085136c8bcbc296bbdd3677afa4086163e723f5a2",
};

function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}
function sha256(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}
function requireHash(label, path) {
  const actual = sha256(path);
  assertPinnedSourceHash(label, actual, expected[label]);
  return actual;
}
function uniqueSorted(values) {
  return [...new Set(values)].sort();
}
function ns(namespace, path) {
  return { namespace, path };
}
function propertyValues(entry, name) {
  return entry.canonical_state?.properties?.[name]?.allowed_values ?? [];
}
function hasFamily(record, family) {
  return (record.behavior.source_class_capability_families ?? []).includes(family);
}
function hasInterface(record, family) {
  return (record.behavior.source_interface_capability_families ?? []).includes(family);
}
function hasHandler(record, family) {
  return (record.behavior.handler_families ?? []).includes(family);
}

const vanillaHash = requireHash("vanilla", paths.vanilla);
const bigglobeHash = requireHash("bigglobe", paths.bigglobe);
const sourceAuditHash = requireHash("sourceAudit", paths.sourceAudit);
const catalogue = readJson(paths.catalogue);
const catalogueBefore = structuredClone(catalogue);
const vanilla = readJson(paths.vanilla);
const bigglobe = readJson(paths.bigglobe);
const materials = readJson(paths.materials);

if (catalogue.schema_version !== 4) {
  throw new Error(`expected input catalogue v4, got ${catalogue.schema_version}`);
}
if (vanilla.blocks.length !== 933) throw new Error(`expected 933 vanilla records, got ${vanilla.blocks.length}`);
if (bigglobe.registered_blocks.length !== 61) throw new Error(`expected 61 Big Globe records, got ${bigglobe.registered_blocks.length}`);

const vanillaById = new Map(vanilla.blocks.map((record) => [record.block_id, record]));
const bigglobeById = new Map(bigglobe.registered_blocks.map((record) => [record.block_id, record]));
const vanillaIdList = catalogue.identity_inventory.minecraft_1_19_2_block_ids;
const bigglobeIdList = catalogue.identity_inventory.bigglobe_3_12_0_registered_block_ids;
const incompatibleIdList = catalogue.identity_inventory.incompatible_source_block_ids;
const vanillaIds = new Set(vanillaIdList);
const bigglobeIds = new Set(bigglobeIdList);
const incompatibleIds = new Set(incompatibleIdList);
assertIdentityPartitions({
  catalogue,
  vanillaIds: vanillaIdList,
  bigglobeIds: bigglobeIdList,
  incompatibleIds: incompatibleIdList,
  vanillaRecords: vanilla.blocks,
  bigglobeRecords: bigglobe.registered_blocks,
});
const counts = (entries) => {
  const result = {};
  for (const entry of entries) result[entry.status] = (result[entry.status] ?? 0) + 1;
  return result;
};
const statusBefore = counts(catalogue.entries);

if (catalogue.entries.length !== 995
  || vanillaIds.size !== 933
  || bigglobeIds.size !== 61
  || incompatibleIds.size !== 1) {
  throw new Error("expected disjoint identity denominator 933 vanilla + 61 Big Globe + 1 incompatible");
}
const identityUnion = new Set([...vanillaIds, ...bigglobeIds, ...incompatibleIds]);
if (identityUnion.size !== catalogue.entries.length
  || catalogue.entries.some((entry) => !identityUnion.has(entry.block_id))) {
  throw new Error("catalogue identity entries contain duplicates, overlap, or an unpartitioned ID");
}

function sourceBehaviorEvidence(record) {
  const behavior = record.behavior;
  return {
    classification: behavior.classification,
    handler_families: [...behavior.handler_families],
    source_class_capability_families: [...behavior.source_class_capability_families],
    source_interface_capability_families: [...behavior.source_interface_capability_families],
    lifecycle_method_names: uniqueSorted(
      behavior.lifecycle_method_overrides.map((method) => method.named_method_name),
    ),
    lifecycle_method_count: behavior.lifecycle_method_overrides.length,
    unresolved_method_candidate_count: behavior.unmapped_method_candidates.length,
    source_class_name: record.concrete_class.named_name,
    review_status: "verified_against_pinned_minecraft_1_19_2_class_behavior_matrix",
    evidence_path: "target/voxel-catalogue-reference/minecraft-1.19.2-block-behavior-matrix.json",
    evidence_sha256: vanillaHash,
  };
}

function sourceTargetSemantics(record) {
  const target = record.target_capabilities;
  const harvestTools = target.harvest_tools === null
    ? null
    : Object.entries(target.harvest_tools)
        .filter(([, allowed]) => allowed === true)
        .map(([itemId]) => Number(itemId))
        .sort((a, b) => a - b);
  return {
    emitted_block_light: target.emitted_block_light,
    block_light_filter: target.block_light_filter,
    hardness: target.hardness,
    blast_resistance: target.blast_resistance,
    diggable: target.diggable,
    harvest_tool_item_ids: harvestTools,
    // Prismarine encodes an empty/no-drop result as numeric item ID 0 (minecraft:air).
    // Preserve the raw source value in the hashed audit record, but never treat air as a drop.
    drop_item_numeric_ids: target.drop_item_numeric_ids.filter((itemId) => itemId !== 0),
    material: target.material,
    collision_selection_status: target.collision_selection_status,
    physical_properties_status: target.friction_restitution_density_status,
  };
}

function behaviorDependency(record, reasons) {
  const methodNames = uniqueSorted(record.behavior.lifecycle_method_overrides.map((m) => m.named_method_name));
  const unresolved = record.behavior.unmapped_method_candidates.length;
  const labels = [
    ...reasons,
    `source handler families: ${(record.behavior.handler_families ?? []).join(", ") || "none"}`,
  ];
  if (unresolved > 0) labels.push(`${unresolved} specialized source method mapping candidates remain unresolved`);
  if (methodNames.length > 0) labels.push("source lifecycle callbacks are not yet wired to the fixed-step world owner and persistence scheduler");
  return labels.join("; ");
}

function buildVanillaBehavior(record, entry) {
  if (record.behavior.classification === "static") {
    return {
      behavior: { kind: "static" },
      support: { kind: "none" },
      persistence: {
        persist_pending_ticks: false,
        behavior_payload_version: null,
        random_tick_policy: "none",
        scheduled_tick_policy: { kind: "none" },
      },
    };
  }

  const families = record.behavior.source_class_capability_families ?? [];
  const handlers = [];
  let support = { kind: "none" };
  const states = entry.canonical_state?.properties ?? {};
  const axisValues = uniqueSorted(states.axis?.allowed_values ?? []);
  const lifecycleMethods = uniqueSorted(
    record.behavior.lifecycle_method_overrides.map((method) => method.named_method_name),
  );
  const sourceInterfaces = record.behavior.source_interface_capability_families ?? [];
  const sourceHandlers = record.behavior.handler_families ?? [];
  const axisPlacementIsComplete = families.length === 1
    && families[0] === "axis_oriented_placement"
    && JSON.stringify(axisValues) === JSON.stringify(["x", "y", "z"])
    && sourceInterfaces.length === 0
    && sourceHandlers.every((family) => family === "placement_and_support")
    && sourceHandlers.includes("placement_and_support")
    && JSON.stringify(lifecycleMethods) === JSON.stringify(["getPlacementState"])
    && record.behavior.unmapped_method_candidates.length === 0;
  if (axisPlacementIsComplete) {
    return {
      behavior: {
        kind: "axis_oriented_placement",
        axis_property: "axis",
        allowed_axes: axisValues,
      },
      support: { kind: "none" },
      persistence: {
        persist_pending_ticks: false,
        behavior_payload_version: null,
        random_tick_policy: "none",
        scheduled_tick_policy: { kind: "none" },
      },
    };
  }

  if (families.includes("axis_oriented_placement")) {
    const axes = states.axis?.allowed_values ?? [];
    if (axes.length > 0) {
      handlers.push({
        kind: "axis_oriented_placement",
        axis_property: "axis",
        allowed_axes: axes.filter((axis) => ["x", "y", "z"].includes(axis)),
      });
    } else {
      handlers.push({
        kind: "blocked",
        dependencies: ["source axis-orientation callback exists but no canonical axis property was verified"],
      });
    }
  }
  if (families.includes("gravity_falling_block")) {
    handlers.push({ kind: "gravity", maximum_fall_distance: 512 });
  }
  if (families.includes("living_surface_spread")) {
    const snowy = states.snowy ? "snowy" : null;
    handlers.push({
      kind: "spreadable_surface",
      reversion_block_id: ns("minecraft", "dirt"),
      snowy_property: snowy,
      spread_light_threshold: 9,
      revert_light_threshold: 4,
      cover_opacity_threshold: 2,
      attempts_per_tick: 4,
    });
  }
  if (families.includes("leaf_distance_and_decay")) {
    handlers.push({
      kind: "leaf_distance_decay",
      distance_property: "distance",
      persistent_property: "persistent",
      maximum_distance: 7,
    });
  }
  if (families.includes("support_attached_light_emitter")) {
    support = { kind: "attached_face" };
    handlers.push({ kind: "plant_support", support });
  }
  if (families.includes("crop_growth")) {
    const age = states.age?.allowed_values ?? [];
    const numericAges = age.map(Number).filter(Number.isInteger);
    if (numericAges.length > 0) {
      handlers.push({
        kind: "crop_growth",
        age_property: "age",
        maximum_age: Math.max(...numericAges),
        minimum_light: 9,
        soil: { kind: "block_tag", tag: ns("minecraft", "farmland") },
      });
    }
  }

  const unresolvedFamilies = (record.behavior.source_class_capability_families ?? [])
    .filter((family) => ![
      "axis_oriented_placement",
      "gravity_falling_block",
      "living_surface_spread",
      "leaf_distance_and_decay",
      "support_attached_light_emitter",
      "crop_growth",
    ].includes(family));
  const reasons = [
    "source behavior is represented as a candidate handler but its lifecycle is not yet integrated with the authoritative owner",
    ...(unresolvedFamilies.length ? [`unmapped source class families: ${unresolvedFamilies.join(", ")}`] : []),
    ...(hasHandler(record, "fluid_interaction") ? ["fluid fill/drain and waterlogged transitions are not integrated with the fluid owner"] : []),
    ...(hasHandler(record, "block_entity_lifecycle") ? ["block-entity persistence and lifecycle are not implemented in the voxel owner"] : []),
    ...(hasHandler(record, "interactive_use") || hasHandler(record, "redstone_interaction")
      ? ["interactive/redstone state transitions are outside the current runtime contract"]
      : []),
    ...(hasHandler(record, "scheduled_tick") && !families.includes("gravity_falling_block")
      ? ["source scheduled-tick ordering and per-handler delays require a dedicated source-backed scheduler"]
      : []),
  ];
  const blocker = {
    kind: "blocked",
    dependencies: [behaviorDependency(record, reasons)],
  };
  const behavior = handlers.length
    ? { kind: "composite", handlers: [...handlers, blocker] }
    : blocker;

  const randomTicks = hasHandler(record, "random_tick") ? "source_random_tick" : "none";
  const scheduledTicks = families.includes("gravity_falling_block")
    ? { kind: "source_scheduled_tick", delay_ticks: 2 }
    : { kind: "none" };
  const persistPendingTicks = families.includes("gravity_falling_block");
  return {
    behavior,
    support,
    persistence: {
      persist_pending_ticks: persistPendingTicks,
      behavior_payload_version: persistPendingTicks ? 1 : null,
      random_tick_policy: randomTicks,
      scheduled_tick_policy: scheduledTicks,
    },
  };
}

function bigglobeEvidence(record) {
  return {
    source_behavior: {
      classification: "unresolved",
      handler_families: [],
      source_class_capability_families: [],
      source_interface_capability_families: [],
      lifecycle_method_names: [],
      lifecycle_method_count: record.dynamic_method_evidence?.length ?? 0,
      unresolved_method_candidate_count: 0,
      source_class_name: record.concrete_block_class ?? record.named_constructor_class ?? null,
      review_status: record.source_behavior_review_status
        ?? "custom_source_class_and_default_state_semantics_not_resolved",
      evidence_path: "target/voxel-catalogue-reference/bigglobe-block-semantics.json",
      evidence_sha256: bigglobeHash,
    },
    target_semantics: null,
    behavior_definition: wrapBehaviorDefinition({
      kind: "blocked",
      dependencies: ["Big Globe custom block constructor/state/default behavior requires source class and call-site resolution"],
    }),
  };
}

function incompatibleEvidence() {
  return {
    source_behavior: {
      classification: "incompatible",
      handler_families: [],
      source_class_capability_families: [],
      source_interface_capability_families: [],
      lifecycle_method_names: [],
      lifecycle_method_count: 0,
      unresolved_method_candidate_count: 0,
      source_class_name: null,
      review_status: "source_override_identity_or_state_is_incompatible_with_pinned_target_1_19_2",
      evidence_path: "target/voxel-catalogue-reference/miejojo-source-pack-audit-v2.json",
      evidence_sha256: sourceAuditHash,
    },
    target_semantics: null,
    behavior_definition: wrapBehaviorDefinition({
      kind: "unsupported",
      reason: "source-only block identity or state domain is incompatible with the pinned Minecraft 1.19.2 target",
    }),
  };
}

const vanillaCoverage = new Set();
const bigglobeCoverage = new Set();
for (const entry of catalogue.entries) {
  if (vanillaIds.has(entry.block_id)) {
    const record = vanillaById.get(entry.block_id);
    if (!record) throw new Error(`missing vanilla behavior record ${entry.block_id}`);
    const source_behavior = sourceBehaviorEvidence(record);
    const target_semantics = sourceTargetSemantics(record);
    const descriptor = buildVanillaBehavior(record, entry);
    entry.source_behavior = source_behavior;
    entry.target_semantics = target_semantics;
    entry.behavior_definition = wrapBehaviorDefinition(descriptor.behavior);
    if (entry.definition) {
      const capability = entry.definition.capabilities;
      capability.light = {
        emitted: target_semantics.emitted_block_light,
        filter: target_semantics.block_light_filter,
      };
      capability.support = descriptor.support;
      capability.mining = {
        hardness: target_semantics.hardness,
        blast_resistance: target_semantics.blast_resistance,
        diggable: target_semantics.diggable,
        harvest_tool_item_ids: target_semantics.harvest_tool_item_ids,
        drop_item_numeric_ids: target_semantics.drop_item_numeric_ids,
        source_material: target_semantics.material,
      };
      capability.behavior = descriptor.behavior;
      capability.persistence = descriptor.persistence;
      capability.waterloggable = hasInterface(record, "fluid_fillable")
        && hasInterface(record, "fluid_drainable")
        && Boolean(entry.canonical_state?.properties?.waterlogged);
    }
    vanillaCoverage.add(entry.block_id);
  } else if (bigglobeIds.has(entry.block_id)) {
    const record = bigglobeById.get(entry.block_id);
    if (!record) throw new Error(`missing Big Globe behavior record ${entry.block_id}`);
    Object.assign(entry, bigglobeEvidence(record));
    bigglobeCoverage.add(entry.block_id);
  } else if (incompatibleIds.has(entry.block_id)) {
    Object.assign(entry, incompatibleEvidence());
  } else {
    throw new Error(`catalogue entry has no source identity partition: ${entry.block_id}`);
  }
}
if (vanillaCoverage.size !== 933) throw new Error(`vanilla behavior coverage ${vanillaCoverage.size}/933`);
if (bigglobeCoverage.size !== 61) throw new Error(`Big Globe behavior disposition coverage ${bigglobeCoverage.size}/61`);

// Coarse Dirt already has a source-backed schema-v4 descriptor. Never synthesize model, collision,
// selection, or physical fields here; a missing descriptor is a failed source-evidence gate.
const coarseDirt = catalogue.entries.find((entry) => entry.block_id === "minecraft:coarse_dirt");
if (!coarseDirt) throw new Error("missing minecraft:coarse_dirt catalogue record");
const coarseDirtMaterial = materials.blocks?.coarse_dirt;
if (!coarseDirt.definition || coarseDirt.material_handle !== "coarse_dirt" || !coarseDirtMaterial) {
  throw new Error("schema-v4 Coarse Dirt runtime descriptor/material binding is incomplete; refusing to synthesize unverified physical/render fields");
}
if (coarseDirt.behavior_definition?.disposition !== "static"
  || coarseDirt.behavior_definition?.handler?.kind !== "static"
  || coarseDirt.definition.capabilities?.behavior?.kind !== "static") {
  throw new Error("Coarse Dirt static behavior wrapper/handler does not match the source-derived descriptor");
}
if (coarseDirt.reason?.includes("no runtime definition") || coarseDirt.reason?.includes("no material_handle")) {
  coarseDirt.reason = "Coarse Dirt has a canonical runtime definition and owner coarse_dirt material binding. Candidate-specific production GPU readback and independent review remain outstanding. Physical contact parameters remain source-unavailable; preserve Unresolved status.";
}
catalogue.schema_version = 4;
assertV4CatalogueInvariants(catalogueBefore, catalogue);
const statusAfter = counts(catalogue.entries);
if (JSON.stringify(statusBefore) !== JSON.stringify(statusAfter)) {
  throw new Error(`mapping statuses changed: before=${JSON.stringify(statusBefore)} after=${JSON.stringify(statusAfter)}`);
}
if (catalogue.entries.some((entry) => entry.status === "available" || entry.status === "local_only")) {
  throw new Error("semantic enrichment must not admit or promote a catalogue entry");
}

writeFileSync(paths.catalogue, JSON.stringify(catalogue, null, 2) + "\n", "utf8");
process.stdout.write(JSON.stringify({
  schema_version: catalogue.schema_version,
  entries: catalogue.entries.length,
  vanilla_behavior_records: vanillaCoverage.size,
  bigglobe_behavior_dispositions: bigglobeCoverage.size,
  incompatible_source_dispositions: incompatibleIds.size,
  defined_runtime_descriptors: catalogue.entries.filter((entry) => entry.definition).length,
  dynamic_behaviors_fail_closed: catalogue.entries
    .filter((entry) => entry.source_behavior?.classification === "dynamic")
    .every(isFailClosedDynamic),
  coarse_dirt_descriptor_present: Boolean(coarseDirt.definition),
  status_counts: statusAfter,
  source_hashes: { vanilla: vanillaHash, bigglobe: bigglobeHash, source_audit: sourceAuditHash },
  catalogue_sha256: sha256(paths.catalogue),
}, null, 2) + "\n");
