import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";

const [repoArg, outputArg] = process.argv.slice(2);
if (!repoArg || !outputArg) {
  throw new Error("usage: node build_voxel_block_source_ledger.mjs <repo-root> <output.json>");
}

const repo = path.resolve(repoArg);
const refRoot = path.join(repo, "target", "voxel-catalogue-reference");
const outputPath = path.resolve(outputArg);

function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, "utf8").replace(/^\uFEFF/, ""));
}
function sha256(filePath) {
  return crypto.createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
}
function compactImage(image) {
  if (!image) return null;
  return {
    archive_path: image.archive_path,
    actual_format: image.actual_format,
    decoded_width: image.decoded_width,
    decoded_height: image.decoded_height,
    decoded_pixel_format: image.decoded_pixel_format,
    source_bit_depth: image.source_bit_depth,
    source_color_type: image.source_color_type,
    source_has_alpha_channel: image.source_has_alpha_channel,
    source_has_trns_chunk: image.source_has_trns_chunk,
    alpha_has_transparency: image.alpha_has_transparency,
    alpha_min_decoded_8bit: image.alpha_min_decoded_8bit,
    alpha_max_decoded_8bit: image.alpha_max_decoded_8bit,
    transparent_pixel_count: image.transparent_pixel_count,
    partial_alpha_pixel_count: image.partial_alpha_pixel_count,
    opaque_pixel_count: image.opaque_pixel_count,
    decoded_pixel_hash_bgra8: image.decoded_pixel_hash_bgra8,
    perceptual_dhash64: image.perceptual_dhash64,
    color_metadata: image.color_metadata,
    decode_status: image.decode_status,
  };
}

const sourceAuditPath = path.join(refRoot, "miejojo-source-pack-audit-v2.json");
const imageAuditPath = path.join(refRoot, "source-image-decode.json");
const bigGlobeAssetsPath = path.join(refRoot, "bigglobe-block-assets.json");
const bigGlobeSemanticsPath = path.join(refRoot, "bigglobe-block-semantics.json");
const bigGlobeClassAuditPath = path.join(refRoot, "bigglobe-block-classes.json");
const targetBlocksPath = path.join(refRoot, "minecraft-data-1.19.2-blocks.json");
const vanillaBehaviorPath = path.join(refRoot, "minecraft-1.19.2-block-behavior-matrix.json");
const bigGlobeManifestPath = path.join(repo, "data", "bigglobe_port_manifest.json");

const sourceAudit = readJson(sourceAuditPath);
const imageAudit = readJson(imageAuditPath);
const bigGlobeAssets = readJson(bigGlobeAssetsPath);
const bigGlobeSemantics = readJson(bigGlobeSemanticsPath);
const bigGlobeClassAudit = readJson(bigGlobeClassAuditPath);
const targetBlocksSupplement = readJson(targetBlocksPath);
const vanillaBehavior = readJson(vanillaBehaviorPath);
const bigGlobeManifest = readJson(bigGlobeManifestPath);

if (sourceAudit.source_archive.sha256 !== "c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119") {
  throw new Error("Source archive hash differs from the approved private texture source");
}
if (imageAudit.source_archive_sha256 !== sourceAudit.source_archive.sha256) {
  throw new Error("Image-decoder audit does not match the approved source archive");
}
if (!sourceAudit.summary.all_archive_entries_have_one_disposition) {
  throw new Error("Source archive audit did not validate complete entry disposition coverage");
}

const imageByPath = new Map((imageAudit.images ?? []).map((image) => [image.archive_path, image]));
const assetByPath = new Map(sourceAudit.archive_entries.map((entry) => [entry.archive_path, entry]));
const bigGlobeRegistrationById = new Map(
  (bigGlobeSemantics.registered_blocks ?? []).map((entry) => [entry.block_id, entry])
);
const bigGlobeStateById = new Map(
  (bigGlobeAssets.blockstates ?? []).map((entry) => [entry.block_id, entry])
);
const bigGlobeAssetRegistrationById = new Map(
  (bigGlobeAssets.registration_reconciliation.registered_blocks ?? []).map((entry) => [entry.block_id, entry])
);
const targetBlocksById = new Map(
  (sourceAudit.reconciliation.canonical_target_blocks ?? []).map((entry) => [entry.block_id, entry])
);
if (vanillaBehavior.summary.minecraft_version !== "1.19.2" ||
    vanillaBehavior.summary.client_jar_sha256 !== sourceAudit.target_reference.client_jar_sha256 ||
    vanillaBehavior.summary.canonical_pinned_target_blocks !== 933 ||
    vanillaBehavior.summary.unique_registered_block_ids !== 933 ||
    vanillaBehavior.summary.unresolved_blocks !== 0 ||
    vanillaBehavior.blocks.length !== 933) {
  throw new Error("Vanilla behavior matrix is not a fully reconciled match for the pinned Minecraft 1.19.2 client JAR");
}
const vanillaBehaviorById = new Map(vanillaBehavior.blocks.map((block) => [block.block_id, block]));
if (vanillaBehaviorById.size !== 933 ||
    [...targetBlocksById.keys()].some((blockId) => !vanillaBehaviorById.has(blockId))) {
  throw new Error("Vanilla behavior matrix does not cover the complete canonical target block registry");
}
const targetBlockModelsById = new Map();
for (const modelUsage of sourceAudit.reconciliation.vanilla_blockstate_model_usage ?? []) {
  for (const usage of modelUsage.usages ?? []) {
    const records = targetBlockModelsById.get(usage.block_id) ?? [];
    records.push({ ...usage, resolved_model_id: modelUsage.model_id });
    targetBlockModelsById.set(usage.block_id, records);
  }
}

const modelGraphById = new Map(
  (sourceAudit.reconciliation.source_pack_model_graph ?? []).map((entry) => [entry.model_id, entry])
);
const modelRootUsageById = new Map();
function addModelRootUsage(modelId, usage) {
  const records = modelRootUsageById.get(modelId) ?? [];
  records.push(usage);
  modelRootUsageById.set(modelId, records);
}
for (const state of sourceAudit.reconciliation.source_blockstates ?? []) {
  for (const application of state.model_applications ?? []) {
    addModelRootUsage(application.model, {
      block_id: state.block_id,
      provenance: "supplied_texture_source_blockstate",
      condition: application.condition,
      x_rotation_degrees: application.x_rotation_degrees,
      y_rotation_degrees: application.y_rotation_degrees,
      uvlock: application.uvlock,
      weight: application.weight,
    });
  }
}
for (const modelUsage of sourceAudit.reconciliation.vanilla_blockstate_model_usage ?? []) {
  for (const usage of modelUsage.usages ?? []) {
    addModelRootUsage(modelUsage.model_id, {
      block_id: usage.block_id,
      provenance: "minecraft_1_19_2_blockstate",
      overridden_by_source_pack: usage.overridden_by_source_pack,
      condition: usage.condition,
      x_rotation_degrees: usage.x_rotation_degrees,
      y_rotation_degrees: usage.y_rotation_degrees,
      uvlock: usage.uvlock,
      weight: usage.weight,
    });
  }
}
for (const usage of sourceAudit.reconciliation.source_item_model_usage ?? []) {
  addModelRootUsage(usage.model_id, {
    block_id: null,
    item_model_path: usage.item_model_path,
    provenance: "supplied_texture_source_item_model",
  });
}const modelRootIds = new Set(modelRootUsageById.keys());
const blockstateParentConsumerIds = new Set(
  (sourceAudit.reconciliation.blockstate_model_parent_consumers ?? []).map((entry) => entry.model_id)
);
const itemModelParentConsumerIds = new Set(
  (sourceAudit.reconciliation.item_model_parent_consumers ?? []).map((entry) => entry.model_id)
);
const blockstateParentConsumersById = new Map(
  (sourceAudit.reconciliation.blockstate_model_parent_consumers ?? []).map((entry) => [entry.model_id, entry.consumers])
);
const itemModelParentConsumersById = new Map(
  (sourceAudit.reconciliation.item_model_parent_consumers ?? []).map((entry) => [entry.model_id, entry.consumers])
);const modelParentIds = new Set();
for (const rootId of modelRootIds) {
  const root = modelGraphById.get(rootId);
  for (const candidate of root?.parent_chain ?? []) {
    if (candidate !== rootId) modelParentIds.add(candidate);
  }
}
const suppliedBlockModelAssets = sourceAudit.archive_entries.filter((entry) =>
  entry.source_role === "block_model" &&
  entry.archive_path.startsWith("assets/models/block/") &&
  entry.archive_path.endsWith(".json")
);
const suppliedBlockModelDependencyLedger = suppliedBlockModelAssets.map((entry) => {
  const modelId = entry.archive_path.slice("assets/models/".length, -".json".length);
  const graph = modelGraphById.get(modelId) ?? null;
  const directUsage = modelRootUsageById.get(modelId) ?? [];
  const isRoot = modelRootIds.has(modelId);
  const blockConsumers = blockstateParentConsumersById.get(modelId) ?? [];
  const itemConsumers = itemModelParentConsumersById.get(modelId) ?? [];
  const isBlockstateParent = blockConsumers.length > 0;
  const isItemModelParent = itemConsumers.length > 0;
  const isParentTemplate = !isRoot && (isBlockstateParent || isItemModelParent);
  const role = isRoot ? "model_root" :
    isBlockstateParent && isItemModelParent ? "shared_blockstate_and_item_model_parent_template" :
    isBlockstateParent ? "blockstate_parent_template_only" :
    isItemModelParent ? "item_model_parent_template_only" :
    "not_reachable_from_blockstate_or_item_model_roots";
  const blockingErrors = graph?.blocking_errors ?? graph?.errors ?? [];
  const rawErrors = graph?.raw_errors ?? graph?.errors ?? [];
  const diagnostics = graph?.non_blocking_texture_diagnostics ?? [];
  const diagnosticCounts = {};
  for (const diagnostic of diagnostics) diagnosticCounts[diagnostic.kind] = (diagnosticCounts[diagnostic.kind] ?? 0) + 1;
  const allBlockConsumersResolve = isBlockstateParent && blockConsumers.every((consumer) => consumer.blocking_errors.length === 0);
  const allItemConsumersResolve = isItemModelParent && itemConsumers.every((consumer) => consumer.blocking_errors.length === 0);
  const contextualTextureParameters = isParentTemplate &&
    blockingErrors.length > 0 &&
    blockingErrors.every((error) => error.startsWith("missing texture variable #")) &&
    (!isBlockstateParent || allBlockConsumersResolve) &&
    (!isItemModelParent || allItemConsumersResolve);
  const contextualErrors = contextualTextureParameters ? blockingErrors : [];
  const effectiveBlockingErrors = contextualTextureParameters ? [] : blockingErrors;
  const modelMappingStatus = contextualTextureParameters
    ? "parameterized_parent_template_resolved_by_all_consuming_roots"
    : effectiveBlockingErrors.length > 0
      ? "blocking_model_or_renderable_texture_dependency"
      : isParentTemplate
        ? "resolved_parent_template"
        : isRoot
          ? "resolved_model_root"
          : "not_referenced_by_blockstate_or_item_model_root";
  return {
    model_id: modelId,
    source_path: entry.archive_path,
    byte_size: entry.byte_size,
    sha256: entry.sha256,
    source_disposition: entry.primary_disposition,
    model_category: entry.model_category ?? "unknown_model_category",
    graph_role: role,
    direct_root_usage_count: directUsage.length,
    direct_root_block_ids: [...new Set(directUsage.map((usage) => usage.block_id).filter(Boolean))].sort(),
    direct_root_item_models: [...new Set(directUsage.map((usage) => usage.item_model_path).filter(Boolean))].sort(),
    direct_root_usage_provenance: [...new Set(directUsage.map((usage) => usage.provenance))].sort(),
    blockstate_parent_consumers: blockConsumers,
    item_model_parent_consumers: itemConsumers,
    all_blockstate_parent_consumers_resolve: isBlockstateParent ? allBlockConsumersResolve : null,
    all_item_model_parent_consumers_resolve: isItemModelParent ? allItemConsumersResolve : null,
    parent_chain: graph?.parent_chain ?? [],
    source_chain: graph?.source_chain ?? [],
    inherited_texture_variables: graph?.texture_variables ?? {},
    resolved_texture_variables: graph?.resolved_texture_variables ?? {},
    texture_paths: graph?.texture_paths ?? [],
    effective_element_count: graph?.effective_elements?.length ?? 0,
    face_count: graph?.faces?.length ?? 0,
    raw_errors: rawErrors,
    blocking_errors: effectiveBlockingErrors,
    missing_model_candidates: graph?.missing_model_candidates ?? [],
    contextual_template_errors: contextualErrors,
    non_blocking_texture_diagnostics: diagnostics,
    non_blocking_texture_diagnostic_counts: diagnosticCounts,
    model_mapping_status: modelMappingStatus,
  };
});
const sourceAssets = sourceAudit.archive_entries.map((entry) => {
  const decoded = imageByPath.get(entry.archive_path);
  return {
    archive_path: entry.archive_path,
    byte_size: entry.byte_size,
    compressed_byte_size: entry.compressed_byte_size,
    extension: entry.extension,
    sha256: entry.sha256,
    crc32: entry.crc32,
    source_role: entry.source_role,
    model_category: entry.model_category ?? null,
    image_category: entry.image_category ?? null,
    primary_disposition: entry.primary_disposition,
    disposition_reason: entry.disposition_reason,
    image_header_metadata: entry.image,
    decoded_image_verification: compactImage(decoded),
    decode_status: decoded?.decode_status ?? (entry.image ? "not_decoded_or_not_png" : null),
  };
});

const imageByTexturePath = imageByPath;
const textureFamilies = (sourceAudit.reconciliation.block_texture_families ?? []).map((family) => ({
  ...family,
  maps: Object.fromEntries(Object.entries(family.maps).map(([role, maps]) => [
    role,
    maps.map((map) => ({
      ...map,
      decoded_image_verification: compactImage(imageByTexturePath.get(map.source_path)),
    })),
  ])),
}));

const suppliedItemModelDependencyLedger = (sourceAudit.reconciliation.source_item_model_usage ?? []).map((usage) => {
  const graph = modelGraphById.get(usage.model_id) ?? null;
  const blockingErrors = graph?.blocking_errors ?? graph?.errors ?? ["item model root graph node is absent"];
  const rawErrors = graph?.raw_errors ?? graph?.errors ?? blockingErrors;
  const specialModelDependencies = (graph?.parent_chain ?? [])
    .map((modelId) => modelGraphById.get(modelId) ?? null)
    .filter((entry) => entry?.builtin_model_kind)
    .map((entry) => ({
      model_id: entry.model_id,
      builtin_model_kind: entry.builtin_model_kind,
      geometry_status: entry.builtin_model_geometry_status,
      source: entry.source,
    }));
  return {
    item_model_id: usage.model_id,
    source_path: usage.item_model_path,
    provenance: usage.provenance,
    source_sha256: assetByPath.get(usage.item_model_path)?.sha256 ?? null,
    parent_chain: graph?.parent_chain ?? [],
    source_chain: graph?.source_chain ?? [],
    texture_variables: graph?.texture_variables ?? {},
    resolved_texture_variables: graph?.resolved_texture_variables ?? {},
    texture_paths: graph?.texture_paths ?? [],
    face_count: graph?.faces?.length ?? 0,
    faces: graph?.faces ?? [],
    element_count: graph?.element_count ?? 0,
    raw_errors: rawErrors,
    blocking_errors: blockingErrors,
    missing_model_candidates: graph?.missing_model_candidates ?? [],
    non_blocking_texture_diagnostics: graph?.non_blocking_texture_diagnostics ?? [],
    missing_model_candidates: graph?.missing_model_candidates ?? [],
    special_model_dependencies: specialModelDependencies,
    dependency_status: blockingErrors.length > 0
      ? "blocking_item_model_or_texture_dependency"
      : "item_model_root_resolves_without_blocking_errors",
  };
});
const sourceBlockstates = (sourceAudit.reconciliation.source_blockstates ?? []).map((state) => ({
  ...state,
  provenance: "supplied_texture_source",
  source_compatibility_status: state.disposition,
  runtime_registration_status: "not_admitted_to_shared_runtime_registry",
  note: "Source resource identity/property compatibility/model resolution is audited; this does not establish a complete production model, collision, selection, lighting or behavior implementation.",
}));

const sourceBlockstateById = new Map(sourceBlockstates.map((state) => [state.block_id, state]));

function collectConditionValues(usages) {
  const values = new Map();
  for (const usage of usages ?? []) {
    const condition = usage.condition ?? {};
    for (const [property, raw] of Object.entries(condition)) {
      const candidates = Array.isArray(raw) ? raw : [raw];
      const set = values.get(property) ?? new Set();
      for (const value of candidates) set.add(String(value));
      values.set(property, set);
    }
  }
  return values;
}

function sourceStateVisualCoverage(block, sourceOverride, vanillaUsages) {
  if (!sourceOverride) return null;
  const targetConditions = collectConditionValues(vanillaUsages);
  const sourceConditions = collectConditionValues(sourceOverride.model_applications ?? []);
  const sourceApplications = sourceOverride.model_applications ?? [];
  const allUnconditional = sourceApplications.length > 0 &&
    sourceApplications.every((application) =>
      !application.condition || Object.keys(application.condition).length === 0
    );
  const uniqueModels = [...new Set(sourceApplications.map((application) => application.model))].sort();
  const transformedAlternativeCount = new Set(sourceApplications.map((application) =>
    JSON.stringify({
      model: application.model,
      x: application.x_rotation_degrees ?? 0,
      y: application.y_rotation_degrees ?? 0,
      uvlock: application.uvlock ?? false,
    })
  )).size;
  const properties = (block.properties ?? []).map((property) => {
    const targetVariants = [...(targetConditions.get(property.name) ?? [])].sort();
    const sourceVariants = [...(sourceConditions.get(property.name) ?? [])].sort();
    const uncovered = targetVariants.filter((value) => !sourceVariants.includes(value));
    const sourceConsumesProperty = sourceVariants.length > 0;
    const propertyStatus = targetVariants.length === 0
      ? "no_target_vanilla_visual_variant_condition"
      : sourceConsumesProperty && uncovered.length === 0
        ? "source_override_covers_target_visual_variant_values"
        : sourceConsumesProperty
          ? "source_override_covers_only_some_target_visual_variant_values"
          : allUnconditional && transformedAlternativeCount > 1
            ? "unconditional_model_randomization_does_not_consume_target_state_property"
            : "unconditional_model_does_not_consume_target_state_property";
    return {
      property: property.name,
      target_allowed_values: property.allowed_values,
      target_vanilla_visual_variant_values: targetVariants,
      source_override_visual_variant_values: sourceVariants,
      target_visual_variant_values_not_conditioned_by_source: uncovered,
      target_has_visual_model_variants: targetVariants.length > 0,
      source_override_consumes_visual_property: sourceConsumesProperty,
      coverage_status: propertyStatus,
    };
  });
  const unrepresented = properties.filter((property) =>
    property.coverage_status === "source_override_covers_only_some_target_visual_variant_values"
  );
  const unconditional = properties.filter((property) =>
    property.coverage_status === "unconditional_model_does_not_consume_target_state_property" ||
    property.coverage_status === "unconditional_model_randomization_does_not_consume_target_state_property"
  );
  const randomizedUnconditional = unconditional.some((property) =>
    property.coverage_status === "unconditional_model_randomization_does_not_consume_target_state_property"
  );
  return {
    source_blockstate_id: sourceOverride.block_id,
    target_property_count: properties.length,
    source_model_application_count: sourceApplications.length,
    source_unique_model_ids: uniqueModels,
    source_distinct_transformed_model_alternative_count: transformedAlternativeCount,
    source_applications_all_unconditional: allUnconditional,
    source_applications_use_weighted_or_transformed_alternatives: allUnconditional && transformedAlternativeCount > 1,
    properties,
    source_override_visual_variant_coverage_status: unrepresented.length > 0
      ? "source_override_missing_some_target_visual_model_variants"
      : unconditional.length > 0
        ? randomizedUnconditional
          ? "unconditional_randomized_models_do_not_consume_target_visual_state"
          : "unconditional_model_does_not_consume_target_visual_state"
        : "no_missing_target_visual_model_variants_detected",
    properties_with_missing_target_visual_variants: unrepresented.map((property) => property.property),
    target_visual_properties_not_consumed_by_source: unconditional.map((property) => property.property),
    requires_semantic_review: unconditional.length > 0 || unrepresented.length > 0,
  };
}
function resolveBlockModelUsage(usages) {
  const records = (usages ?? []).map((usage) => {
    const model = modelGraphById.get(usage.resolved_model_id) ?? null;
    return {
      model_id: usage.resolved_model_id,
      provenance: usage.provenance ?? null,
      overridden_by_source_pack: usage.overridden_by_source_pack ?? false,
      condition: usage.condition ?? null,
      weight: usage.weight ?? 1,
      x_rotation_degrees: usage.x_rotation_degrees ?? 0,
      y_rotation_degrees: usage.y_rotation_degrees ?? 0,
      uvlock: usage.uvlock ?? false,
      model_source: model?.source ?? "unresolved_model_source",
      parent_chain: model?.parent_chain ?? [],
      blocking_errors: model?.blocking_errors ?? model?.errors ?? ["resolved model graph node is absent"],
    };
  });
  const blockers = records.filter((record) => record.blocking_errors.length > 0);
  const uniqueBlockingModelIds = [...new Set(blockers.map((record) => record.model_id))].sort();
  return {
    model_root_count: records.length,
    unique_model_root_count: new Set(records.map((record) => record.model_id)).size,
    model_roots_from_source_pack: records.filter((record) => record.model_source === "source_pack").length,
    blocking_model_root_count: uniqueBlockingModelIds.length,
    blocking_model_root_ids: uniqueBlockingModelIds,
    blocking_model_errors: [...new Set(blockers.flatMap((record) => record.blocking_errors))].sort(),
    render_dependency_status: records.length === 0
      ? "no_model_root_usage_recorded"
      : blockers.length > 0
        ? "blocking_model_or_renderable_texture_dependency"
        : "all_model_roots_resolved_without_blocking_errors",
    model_root_evidence: records,
  };
}
const vanillaBlocks = (sourceAudit.reconciliation.canonical_target_blocks ?? []).map((block) => {
  const usage = targetBlockModelsById.get(block.block_id) ?? [];
  const sourceOverride = sourceBlockstateById.get(block.block_id) ?? null;
  const modelDependency = resolveBlockModelUsage(usage);
  const behaviorEvidence = vanillaBehaviorById.get(block.block_id) ?? null;
  const modelDependencyStatus = sourceOverride && sourceOverride.disposition === "mapped_canonical_block_or_dependency" ? "source_pack_override_models_resolved" :
    sourceOverride ? "source_pack_override_models_unresolved_or_incompatible" :
    usage.length > 0 ? "official_blockstate_models_resolved" : "no_model_application_found";
  return {
    ...block,
    provenance: "minecraft_1_19_2_target",
    canonical_identity_status: "verified_against_pinned_prismarine_data_and_mojang_client_jar",
    model_dependency_status: modelDependencyStatus,
    source_pack_blockstate_override: sourceOverride,
    source_override_visual_state_coverage: sourceStateVisualCoverage(block, sourceOverride, usage),
    model_usage: usage,
    model_dependency: modelDependency,
    behavior_evidence_status: behaviorEvidence ? "verified_against_pinned_minecraft_1_19_2_compiled_block_registry_and_class_hierarchy" : "unresolved_missing_vanilla_behavior_evidence",
    vanilla_behavior_evidence: behaviorEvidence,
    runtime_registration_status: "not_admitted_to_shared_runtime_registry",
    capability_completion_status: "target_identity_and_visual_source_audited_runtime_semantics_not_yet_complete",
    target_semantic_evidence: {
      breakability: { diggable: block.diggable, hardness: block.mining_hardness, harvest_tools: block.harvest_tools, drop_item_numeric_ids: block.drop_item_numeric_ids },
      lighting: { emitted_block_light: block.emitted_light, light_filter: block.filtered_light },
      material_classification: block.material_tags,
      blast_resistance: block.blast_resistance,
      source_bounds_classification: block.bounding_box,
      bounds_limitation: "Minecraft-data boundingBox is a coarse classification, not an exact collision or selection shape.",
      physical_property_limitation: "Hardness and blast resistance do not establish friction, restitution or density.",
      dynamic_behavior_classification: "Not inferred from state names or material tags; requires pinned source behavior audit and runtime handler registration.",
    },
    explicitly_unresolved_runtime_capabilities: [
      "collision_shape",
      "selection_shape",
      "occlusion_semantics",
      "placement_and_replaceability",
      "support_and_soil_requirements",
      "dynamic_behaviors_and_tick_semantics",
      "block_light_runtime_integration",
      "persistence_and_streaming",
    ],
  };
});

const manifestRowsById = new Map();
for (const row of bigGlobeManifest.material_manifest ?? []) {
  const id = row.source_block_id;
  const bucket = manifestRowsById.get(id) ?? {
    source_block_id: id,
    semantic_material_keys: [],
    roles: [],
    source_state_property_variants: [],
    source_references: [],
    target_manifest_registration_fields: [],
    source_record_count: 0,
  };
  bucket.source_record_count++;
  if (!bucket.semantic_material_keys.includes(row.semantic_material_key)) bucket.semantic_material_keys.push(row.semantic_material_key);
  if (!bucket.roles.includes(row.role)) bucket.roles.push(row.role);
  const stateProps = row.source_state_properties ?? {};
  if (!bucket.source_state_property_variants.some((candidate) => JSON.stringify(candidate) === JSON.stringify(stateProps))) {
    bucket.source_state_property_variants.push(stateProps);
  }
  bucket.source_references.push(...(row.source_references ?? []));
  if (row.target_block_id) bucket.target_manifest_registration_fields.push(row.target_block_id);
  manifestRowsById.set(id, bucket);
}

const worldgenManifestIdentifiers = [...manifestRowsById.values()].sort((a, b) => a.source_block_id.localeCompare(b.source_block_id)).map((entry) => {
  const blockId = entry.source_block_id;
  const namespaceSeparator = blockId.indexOf(":");
  const namespace = namespaceSeparator >= 0 ? blockId.slice(0, namespaceSeparator) : null;
  const targetVanilla = namespace === "minecraft" ? targetBlocksById.get(blockId) ?? null : null;
  const customRegistration = namespace === "bigglobe" ? bigGlobeRegistrationById.get(blockId) ?? null : null;
  const customState = namespace === "bigglobe" ? bigGlobeStateById.get(blockId) ?? null : null;
  let identityStatus;
  let classification;
  if (namespace === "minecraft") {
    identityStatus = targetVanilla ? "verified_vanilla_block" : "not_in_pinned_vanilla_block_registry";
    classification = targetVanilla ? "vanilla_block_state" : "non_block_or_unresolved_vanilla_identifier";
  } else if (namespace === "bigglobe") {
    identityStatus = customRegistration ? "verified_registered_bigglobe_block" : "not_registered_as_bigglobe_block";
    classification = customRegistration ? "bigglobe_block_state" : "non_block_bigglobe_resource_or_unresolved_identifier";
  } else {
    identityStatus = "unresolved_namespace_or_identifier";
    classification = "unresolved_identifier";
  }
  return {
    ...entry,
    namespace,
    classification,
    identity_status: identityStatus,
    target_vanilla_block: targetVanilla ? {
      behavior_classification: vanillaBehaviorById.get(targetVanilla.block_id)?.behavior.classification ?? "unresolved",
      behavior_handler_families: vanillaBehaviorById.get(targetVanilla.block_id)?.behavior.handler_families ?? [],
      source_class_capability_families: vanillaBehaviorById.get(targetVanilla.block_id)?.behavior.source_class_capability_families ?? [],
      block_id: targetVanilla.block_id,
      numeric_id: targetVanilla.numeric_id,
      default_state_id: targetVanilla.default_state_id,
      properties: targetVanilla.properties,
      emitted_light: targetVanilla.emitted_light,
      filtered_light: targetVanilla.filtered_light,
    } : null,
    bigglobe_registration: customRegistration,
    bigglobe_blockstate_asset: customState,
    source_reference_count: entry.source_references.length,
    unique_source_paths: [...new Set(entry.source_references.map((reference) => reference.source_path))].sort(),
    semantic_material_keys: entry.semantic_material_keys.sort(),
    roles: entry.roles.sort(),
  };
});

const registeredBigGlobeBlocks = (bigGlobeSemantics.registered_blocks ?? []).map((block) => ({
  ...block,
  source_blockstate_asset: bigGlobeStateById.get(block.block_id) ?? null,
  registration_asset_record: bigGlobeAssetRegistrationById.get(block.block_id) ?? null,
  worldgen_manifest_usage: manifestRowsById.get(block.block_id) ?? null,
  provenance: "bigglobe_3_12_0_compiled_registration_and_resource_tree",
  behavior_completion_status: "source_class_and_registration_audited_runtime_behavior_not_yet_implemented",
  explicitly_unresolved_runtime_capabilities: [
    "collision_shape_runtime",
    "selection_shape_runtime",
    "occlusion_and_render_culling",
    "light_propagation_runtime",
    "neighbor_and_scheduled_updates",
    "support_and_placement_rules",
    "persistence_and_streaming",
  ],
}));

const unregisteredBigGlobeBlockstateAssets = bigGlobeAssets.registration_reconciliation.orphan_blockstate_assets ?? [];
const registeredWithoutBigGlobeBlockstate = bigGlobeAssets.registration_reconciliation.registered_without_blockstate ?? [];
const manifestIds = [...manifestRowsById.keys()];
const vanillaManifestIds = manifestIds.filter((id) => id.startsWith("minecraft:"));
const validVanillaManifestIds = vanillaManifestIds.filter((id) => targetBlocksById.has(id));
const nonBlockVanillaManifestIds = vanillaManifestIds.filter((id) => !targetBlocksById.has(id));
const bigGlobeManifestIds = manifestIds.filter((id) => id.startsWith("bigglobe:"));
const registeredBigGlobeManifestIds = bigGlobeManifestIds.filter((id) => bigGlobeRegistrationById.has(id));
const nonRegisteredBigGlobeManifestIds = bigGlobeManifestIds.filter((id) => !bigGlobeRegistrationById.has(id));

const familyDispositionCounts = {};
for (const family of textureFamilies) {
  familyDispositionCounts[family.family_status] = (familyDispositionCounts[family.family_status] ?? 0) + 1;
}
const assetDispositionCounts = sourceAudit.summary.primary_disposition_counts;
const auditInputs = [
  sourceAuditPath,
  imageAuditPath,
  bigGlobeAssetsPath,
  bigGlobeSemanticsPath,
  bigGlobeClassAuditPath,
  targetBlocksPath,
  vanillaBehaviorPath,
  bigGlobeManifestPath,
];

const output = {
  schema_version: 1,
  ledger_kind: "25124_block_source_to_catalogue_reconciliation",
  generated_by: "scripts/build_voxel_block_source_ledger.mjs",
  generated_at: new Date().toISOString(),
  target: {
    minecraft_version: sourceAudit.target_reference.minecraft_version,
    minecraft_client_jar_sha1: sourceAudit.target_reference.client_expected_sha1,
    minecraft_client_jar_sha256: sourceAudit.target_reference.client_jar_sha256,
    prismarine_blocks_sha256: sourceAudit.target_reference.prismarine_blocks_sha256,
  },
  phase_status: {
    phase_a_catalogue_source_audit: "source_reconciliation_checkpoint_not_runtime_acceptance",
    phase_a_block_behavior_system: "not_complete",
    phase_a_player_editing_and_persistence: "not_complete",
    phase_a_gameplay_acceptance: "not_performed",
    phase_a_exit_gate: "not_passed",
    phase_b_bigglobe_generation: "deferred",
  },
  provenance_categories: {
    supplied_texture_source: {
      archive_path: sourceAudit.source_archive.path,
      archive_sha256: sourceAudit.source_archive.sha256,
      user_authorization: sourceAudit.source_archive.usage_authorization,
      private_distribution_boundary: sourceAudit.source_archive.redistribution_boundary,
      archive_entry_count: sourceAudit.source_archive.entry_count_including_directories,
      non_directory_file_count: sourceAudit.source_archive.non_directory_file_count,
    },
    minecraft_1_19_2_target: {
      client_jar_path: sourceAudit.target_reference.client_jar_path,
      client_jar_sha256: sourceAudit.target_reference.client_jar_sha256,
      canonical_block_count: vanillaBlocks.length,
      behavior_matrix_sha256: sha256(vanillaBehaviorPath),
      behavior_matrix_block_count: vanillaBehavior.summary.unique_registered_block_ids,
      official_blockstate_resource_count: sourceAudit.target_reference.vanilla_blockstate_count,
      official_model_resource_count: sourceAudit.target_reference.vanilla_block_model_count,
    },
    bigglobe_3_12_0_source: {
      source_tree_path: bigGlobeAssets.source.root_path,
      source_tree_sha256: bigGlobeAssets.source.source_tree_sha256,
      extracted_source_only: true,
      original_container_archive_found: bigGlobeAssets.source.original_container_archive_found_in_downloads_nexusmods_search,
      registered_custom_block_count: registeredBigGlobeBlocks.length,
      blockstate_asset_count: bigGlobeAssets.registration_reconciliation.blockstate_asset_count,
    },
  },
  summary: {
    supplied_source_archive: {
      entries: sourceAudit.summary.archive_entries_total,
      files: sourceAudit.summary.archive_files_non_directory,
      dispositions: assetDispositionCounts,
      image_records_decoded: imageAudit.summary.images_decoded,
      image_decode_failures: imageAudit.summary.decode_failures,
      decoded_pixel_duplicate_groups: imageAudit.summary.decoded_pixel_duplicate_groups,
      near_duplicate_candidates: imageAudit.summary.near_duplicate_candidates,
      block_texture_families: textureFamilies.length,
      block_texture_family_dispositions: familyDispositionCounts,
      block_texture_families_with_albedo_normal_specular: sourceAudit.summary.block_texture_families_with_albedo_normal_specular,
      connected_texture_configurations: sourceAudit.summary.connected_texture_configurations,
      connected_texture_tile_sets: sourceAudit.summary.connected_texture_tile_sets,
      connected_texture_image_files: sourceAudit.summary.connected_texture_images,
      connected_texture_relationships_verified: sourceAudit.summary.connected_texture_relationships_verified,
      source_blockstate_overrides: sourceAudit.summary.source_blockstate_ids,
      source_blockstate_compatible: sourceAudit.summary.source_blockstate_compatible,
      source_blockstate_incompatible: sourceAudit.summary.source_blockstate_incompatible,
      source_blockstate_unresolved: sourceAudit.summary.source_blockstate_unresolved,
      supplied_block_model_files: suppliedBlockModelDependencyLedger.length,
      supplied_block_models_reachable_as_blockstate_roots: suppliedBlockModelDependencyLedger.filter((entry) => entry.graph_role === "model_root" && entry.direct_root_usage_provenance.some((value) => value === "supplied_texture_source_blockstate" || value === "minecraft_1_19_2_blockstate")).length,
      supplied_block_models_reachable_only_as_parent_templates: suppliedBlockModelDependencyLedger.filter((entry) => entry.graph_role.includes("parent_template")).length,
      supplied_block_models_not_reachable_from_blockstate_or_item_roots: suppliedBlockModelDependencyLedger.filter((entry) => entry.graph_role === "not_reachable_from_blockstate_or_item_model_roots").length,
      supplied_blockstate_root_models_with_blocking_errors: suppliedBlockModelDependencyLedger.filter((entry) => entry.graph_role === "model_root" && entry.direct_root_usage_provenance.some((value) => value === "supplied_texture_source_blockstate" || value === "minecraft_1_19_2_blockstate") && entry.blocking_errors.length > 0).length,
      supplied_parent_templates_with_contextual_texture_parameters: suppliedBlockModelDependencyLedger.filter((entry) => entry.contextual_template_errors.length > 0).length,
      source_item_model_roots: sourceAudit.summary.source_item_model_root_count,
      source_item_models_with_blocking_dependencies: suppliedItemModelDependencyLedger.filter((entry) => entry.blocking_errors.length > 0).length,
      source_item_models_with_nonblocking_placeholders: suppliedItemModelDependencyLedger.filter((entry) => entry.non_blocking_texture_diagnostics.length > 0).length,
      source_item_models_using_engine_special_models: suppliedItemModelDependencyLedger.filter((entry) => entry.special_model_dependencies.length > 0).length,
      source_item_models_with_missing_parent_candidates: suppliedItemModelDependencyLedger.filter((entry) => entry.missing_model_candidates.length > 0).length,
      source_item_model_missing_parent_candidate_links: suppliedItemModelDependencyLedger.reduce((total, entry) => total + entry.missing_model_candidates.length, 0),
      supplied_block_model_nonblocking_degenerate_face_placeholders: suppliedBlockModelDependencyLedger.reduce((total, entry) => total + (entry.non_blocking_texture_diagnostic_counts.missing_texture_on_geometry_degenerate_face_placeholder ?? 0), 0),
      supplied_block_models_with_missing_parent_candidates: suppliedBlockModelDependencyLedger.filter((entry) => entry.missing_model_candidates.length > 0).length,
      supplied_block_model_missing_parent_candidate_links: suppliedBlockModelDependencyLedger.reduce((total, entry) => total + entry.missing_model_candidates.length, 0),
    },
    minecraft_1_19_2: {
      canonical_vanilla_blocks: vanillaBlocks.length,
      blocks_with_official_state_model_usage: vanillaBlocks.filter((block) => block.model_usage.length > 0).length,
      blocks_with_source_pack_model_roots: vanillaBlocks.filter((block) => block.model_dependency.model_roots_from_source_pack > 0).length,
      blocks_with_blocking_model_root_dependencies: vanillaBlocks.filter((block) => block.model_dependency.blocking_model_root_count > 0).length,
      blocks_with_only_resolved_model_roots: vanillaBlocks.filter((block) => block.model_dependency.model_root_count > 0 && block.model_dependency.blocking_model_root_count === 0).length,
      unique_blocking_model_root_ids: [...new Set(vanillaBlocks.flatMap((block) => block.model_dependency.blocking_model_root_ids))].length,
      blocks_with_stair_model_family_blockers: vanillaBlocks.filter((block) => block.block_id.endsWith("_stairs") && block.model_dependency.blocking_model_root_count > 0).length,
      blocks_with_malformed_piston_parent_chain_blockers: vanillaBlocks.filter((block) => block.model_dependency.model_root_evidence.some((root) => root.blocking_errors.some((error) => error.includes("malformed source model block/piston_extended")))).length,
      blocks_with_non_stair_model_blockers: vanillaBlocks.filter((block) => block.model_dependency.blocking_model_root_count > 0 && !block.block_id.endsWith("_stairs")).length,
      blocks_with_source_pack_blockstate_overrides: vanillaBlocks.filter((block) => block.source_pack_blockstate_override !== null).length,
      blocks_with_any_model_application: vanillaBlocks.filter((block) => block.model_usage.length > 0 || block.source_pack_blockstate_override !== null).length,
      source_pack_overrides_resolved: vanillaBlocks.filter((block) => block.model_dependency_status === "source_pack_override_models_resolved").length,
      source_pack_overrides_unresolved_or_incompatible: vanillaBlocks.filter((block) => block.model_dependency_status === "source_pack_override_models_unresolved_or_incompatible").length,
      source_overrides_missing_target_visual_model_variants: vanillaBlocks.filter((block) => block.source_override_visual_state_coverage?.source_override_visual_variant_coverage_status === "source_override_missing_some_target_visual_model_variants").length,
      source_overrides_with_unconditional_stateful_visuals: vanillaBlocks.filter((block) => block.source_override_visual_state_coverage?.target_visual_properties_not_consumed_by_source.length > 0).length,
      source_overrides_with_unconditional_randomized_stateful_visuals: vanillaBlocks.filter((block) => block.source_override_visual_state_coverage?.target_visual_properties_not_consumed_by_source.length > 0 && block.source_override_visual_state_coverage?.source_applications_use_weighted_or_transformed_alternatives === true).length,
      source_pack_blockstates_outside_target_registry: sourceBlockstates.filter((state) => !targetBlocksById.has(state.block_id)).length,
      blocks_with_decoded_default_state: vanillaBlocks.filter((block) => block.defaults_status === "decoded").length,
      blocks_with_nonempty_state_properties: vanillaBlocks.filter((block) => block.properties.length > 0).length,
      source_classified_static_blocks: vanillaBehavior.summary.static_blocks,
      source_classified_dynamic_blocks: vanillaBehavior.summary.dynamic_blocks,
      source_classified_unresolved_blocks: vanillaBehavior.summary.unresolved_blocks,
      unique_concrete_vanilla_block_classes: vanillaBehavior.summary.unique_concrete_block_classes,
      blocks_with_compiled_lifecycle_or_class_capability_evidence: vanillaBehavior.summary.blocks_with_behavior_handlers,
      blocks_with_vanilla_source_class_capability_families: vanillaBehavior.summary.blocks_with_source_class_capability_families,
      blocks_with_vanilla_source_interface_capability_families: vanillaBehavior.summary.blocks_with_source_interface_capability_families,
      blocks_with_incomplete_vanilla_interface_hierarchy_metadata: vanillaBehavior.summary.blocks_with_incomplete_interface_hierarchy_metadata,
      total_mapped_vanilla_lifecycle_overrides_through_interface_signatures: vanillaBehavior.summary.behavior_overrides_mapped_through_implemented_interface_signatures,
      total_mapped_vanilla_lifecycle_overrides_through_parent_signatures: vanillaBehavior.summary.behavior_overrides_mapped_through_parent_class_signatures,
      blocks_with_unmapped_vanilla_method_mapping_candidates: vanillaBehavior.summary.blocks_with_unmapped_method_mapping_candidates,
      unmapped_vanilla_specialized_method_mapping_candidates: vanillaBehavior.summary.unmapped_specialized_method_mapping_candidates,
      blocks_with_declared_mining_hardness: vanillaBlocks.filter((block) => Number.isFinite(block.mining_hardness)).length,
      non_diggable_blocks: vanillaBlocks.filter((block) => block.diggable === false).length,
      blocks_with_tool_harvest_requirements: vanillaBlocks.filter((block) => block.harvest_tools !== null).length,
      blocks_emitting_block_light: vanillaBlocks.filter((block) => block.emitted_light > 0).length,
      maximum_emitted_block_light: Math.max(...vanillaBlocks.map((block) => block.emitted_light ?? 0)),
      blocks_filtering_block_light: vanillaBlocks.filter((block) => block.filtered_light < 15).length,
      blocks_with_nonempty_drop_tables: vanillaBlocks.filter((block) => block.drop_item_numeric_ids.length > 0).length,
      source_manifest_vanilla_ids: vanillaManifestIds.length,
      source_manifest_valid_vanilla_block_ids: validVanillaManifestIds.length,
      source_manifest_nonblock_or_unresolved_vanilla_ids: nonBlockVanillaManifestIds.length,
    },
    bigglobe_3_12_0: {
      custom_registered_blocks: registeredBigGlobeBlocks.length,
      registered_custom_blocks_with_blockstate_assets: registeredBigGlobeBlocks.filter((block) => block.source_blockstate_asset !== null).length,
      registered_custom_blocks_missing_blockstate_assets: registeredWithoutBigGlobeBlockstate.length,
      orphan_blockstate_assets_without_registration: unregisteredBigGlobeBlockstateAssets.length,
      source_manifest_bigglobe_ids: bigGlobeManifestIds.length,
      source_manifest_bigglobe_ids_verified_registered_blocks: registeredBigGlobeManifestIds.length,
      source_manifest_nonblock_or_unregistered_bigglobe_ids: nonRegisteredBigGlobeManifestIds.length,
      registered_bigglobe_blocks_not_in_material_manifest: registeredBigGlobeBlocks.filter((block) => !manifestRowsById.has(block.block_id)).length,
      source_material_state_property_rows: (bigGlobeManifest.material_manifest ?? []).filter((row) => Object.keys(row.source_state_properties ?? {}).length > 0).length,
    },
  },
  inputs: auditInputs.map((filePath) => ({
    path: path.relative(repo, filePath).replaceAll("\\", "/"),
    byte_size: fs.statSync(filePath).size,
    sha256: sha256(filePath),
  })),
  source_archive_entries: sourceAssets,
  supplied_texture_block_families: textureFamilies,
  connected_texture_relationships: sourceAudit.reconciliation.connected_texture_relationships,
  supplied_source_blockstate_overrides: sourceBlockstates,
  supplied_source_item_model_roots: sourceAudit.reconciliation.source_item_model_usage ?? [],
  supplied_source_item_model_dependency_ledger: suppliedItemModelDependencyLedger,
  supplied_block_model_dependency_ledger: suppliedBlockModelDependencyLedger,
  minecraft_1_19_2_behavior_matrix: {
    provenance: "pinned_Minecraft_1_19_2_client_compiled_Blocks_registry_and_class_hierarchy",
    acceptance_status: vanillaBehavior.acceptance_status ?? "complete_source_classification",
    summary: vanillaBehavior.summary,
    limitations: vanillaBehavior.limitations,
  },
  minecraft_1_19_2_blocks: vanillaBlocks,
  bigglobe_registered_blocks: registeredBigGlobeBlocks,
  bigglobe_unregistered_blockstate_assets: unregisteredBigGlobeBlockstateAssets,
  bigglobe_registered_blocks_without_state_assets: registeredWithoutBigGlobeBlockstate,
  bigglobe_worldgen_manifest_identifiers: worldgenManifestIdentifiers,
  bigglobe_unregistered_manifest_identifiers: nonRegisteredBigGlobeManifestIds,
  reconciliation_notes: [
    "Texture-family references and archive dispositions describe source assets and resource reachability, not runtime registration or visual acceptance.",
    "The pinned Minecraft block identity/default-state ledger describes the 1.19.2 target; collision, selection, occlusion, placement, support, dynamic behavior and persistence remain separate implementation obligations.",
    "Vanilla static/dynamic behavior classifications are derived from exact compiled 1.19.2 block-class lineage, mapped lifecycle overrides and explicitly listed specialized class families. Unmapped method-signature candidates remain recorded per block and are not assigned guessed handlers.",
    "Big Globe block registration is derived from its compiled 3.12.0 class registration calls and resource tree. Class-name or model presence alone is not proof that a behavior handler has been ported.",
    "The existing Big Globe material manifest mixes vanilla block IDs, registered custom blocks, wood-family keys and other resource identifiers. Each identifier is kept distinct and classified against the target block registry and actual Big Globe registration evidence.",
    "Four Big Globe blockstate resources have no registration evidence; one registered custom block has no blockstate resource. Neither condition is silently resolved.",
    "Unreferenced texture families remain inventory entries with an explicit manual-review disposition. They are not silently dropped or mapped to a similarly named block.",
  ],
};

const entryCount = output.source_archive_entries.length;
const uniqueArchivePaths = new Set(output.source_archive_entries.map((entry) => entry.archive_path));
if (entryCount !== sourceAudit.summary.archive_entries_total || uniqueArchivePaths.size !== entryCount) {
  throw new Error("Archive source ledger does not preserve one unique record per ZIP entry");
}
if (suppliedItemModelDependencyLedger.length !== sourceAudit.summary.source_item_model_root_count) {
  throw "Source item-model dependency ledger does not cover every source item-model root";
}
if (imageAudit.summary.images_decoded !== imageAudit.images.length || imageAudit.summary.decode_failures !== 0) {
  throw new Error("Image audit is incomplete or contains decode failures");
}
if (vanillaBlocks.length !== sourceAudit.target_reference.prismarine_block_count || vanillaBlocks.some((block) => block.vanilla_behavior_evidence === null)) {
  throw new Error("Canonical vanilla block ledger count differs from pinned target metadata");
}
if (vanillaBehavior.summary.static_blocks + vanillaBehavior.summary.dynamic_blocks !== vanillaBehavior.blocks.length || vanillaBehavior.summary.unresolved_blocks !== 0) {
  throw new Error("Vanilla behavior classification contains unclassified or unresolved block definitions");
}
if (registeredBigGlobeBlocks.length !== bigGlobeAssets.registration_reconciliation.registered_custom_block_count) {
  throw new Error("Big Globe registration ledger count differs from bytecode audit");
}
if (sourceAudit.summary.connected_texture_relationships_verified !== sourceAudit.summary.connected_texture_configurations) {
  throw new Error("Not all CTM configuration files have a verified relationship");
}

fs.mkdirSync(path.dirname(outputPath), { recursive: true });
const temporary = outputPath + ".tmp";
fs.writeFileSync(temporary, JSON.stringify(output, null, 2) + "\n", "utf8");
fs.renameSync(temporary, outputPath);
process.stdout.write(JSON.stringify({
  path: outputPath,
  byte_size: fs.statSync(outputPath).size,
  archive_entries: entryCount,
  image_records: imageAudit.images.length,
  vanilla_blocks: vanillaBlocks.length,
  bigglobe_registered_blocks: registeredBigGlobeBlocks.length,
  summary: output.summary,
}, null, 2) + "\n");
