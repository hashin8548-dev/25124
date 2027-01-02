#!/usr/bin/env node
/**
 * Compile canonical voxel records into deterministic per-block implementation
 * blueprints and reusable source-behavior cohorts. No catalogue admission.
 */
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { pathToFileURL } from "node:url";

export const FORMAT_NAME = "voxel-block-implementation-manifest";
export const FORMAT_VERSION = 1;
export const EXPECTED = Object.freeze({ catalogue: 995, vanilla: 933, bigglobe: 61, incompatible: 1, indexed: 911 });
const ID_RE = /^[a-z0-9_.-]+:[a-z0-9_./-]+$/;
const HASH_RE = /^[0-9a-f]{64}$/;
const STATUSES = new Set(["unresolved", "available", "local_only", "incompatible", "unsupported"]);
const DISPOSITIONS = new Set(["unclassified", "static", "implemented", "blocked", "unsupported"]);

export const ADAPTER_TEMPLATES = Object.freeze({
  axis_oriented_placement: ["axis_oriented_placement", "axis_oriented_placement", true, "placement_face_input_and_owner_commit"],
  gravity_falling_block: ["gravity_falling_block", "gravity", true, "scheduled_tick_and_atomic_owner_move"],
  living_surface_spread: ["living_surface_spread", "spreadable_surface", true, "random_tick_and_owner_transaction"],
  leaf_distance_and_decay: ["leaf_distance_and_decay", "leaf_distance_decay", true, "neighbor_propagation_and_decay_scheduler"],
  support_attached_light_emitter: ["support_attached_light_emitter", "plant_support", true, "attachment_face_and_neighbor_lifecycle"],
  crop_growth: ["crop_growth", "crop_growth", true, "growth_rng_and_fertilization"],
  attached_fruit_support: ["attached_fruit_support", null, false, "fruit_attachment_and_parent_lifecycle"],
  stateful_slab_geometry: ["stateful_slab_geometry", null, false, "verified_source_shape_evidence_and_owner_adapter"],
  stateful_stair_geometry: ["stateful_stair_geometry", null, false, "stair_shape_rotation_and_neighbor_recompute"],
  neighbor_connected_geometry: ["neighbor_connected_geometry", null, false, "six_direction_connection_recompute"],
  redstone_button_switch: ["redstone_button_switch", null, false, "press_release_ticks_and_redstone"],
  redstone_pressure_switch: ["redstone_pressure_switch", null, false, "entity_contact_redstone_and_release_ticks"],
  two_block_interactive_structure: ["two_block_interactive_structure", null, false, "paired_half_atomic_lifecycle"],
  interactive_trapdoor_state: ["interactive_trapdoor_state", null, false, "hinge_open_redstone_and_support_updates"],
  interactive_gate_state: ["interactive_gate_state", null, false, "gate_open_neighbor_and_redstone_updates"],
  block_entity_text_interaction: ["block_entity_text_interaction", null, false, "block_entity_text_storage_and_persistence"],
  block_entity_processing: ["block_entity_processing", null, false, "inventory_processing_and_persistence"],
  fluid_container_interaction: ["fluid_container_interaction", null, false, "fluid_transfer_and_container_state"],
  fluid_flow: ["fluid_flow", null, false, "fluid_solver_level_falling_and_neighbor_updates"],
  redstone_controlled_light_state: ["redstone_controlled_light_state", null, false, "redstone_signal_and_light_rebuild"],
  sapling_growth: ["sapling_growth", null, false, "tree_feature_generation_and_worldgen_seed"],
  block_entity_provider: ["block_entity_provider", null, false, "block_entity_storage_and_chunk_lifecycle"],
  fertilizable_growth: ["fertilizable_growth", null, false, "source_fertilization_and_growth_callbacks"],
  fluid_fillable: ["fluid_fillable", null, false, "fluid_fill_and_waterlogged_state"],
  fluid_drainable: ["fluid_drainable", null, false, "fluid_drain_and_waterlogged_state"],
  stainable_color: ["stainable_color", null, false, "source_color_state_and_color_provider"],
  landing_behavior: ["landing_behavior", null, false, "falling_entity_landing_and_damage"],
  degradable_state: ["degradable_state", null, false, "source_degradation_level_and_neighbor_updates"],
  sculk_spread: ["sculk_spread", null, false, "sculk_spread_scheduler_and_block_conversion"],
  inventory_provider: ["inventory_provider", null, false, "block_inventory_access_and_persistence"],
});

export class BlockCompilerError extends Error {
  constructor(message, code = "invalid_input") {
    super(message);
    this.name = "BlockCompilerError";
    this.code = code;
  }
}
function fail(message, code) { throw new BlockCompilerError(message, code); }
function invariant(ok, message, code) { if (!ok) fail(message, code); }
function object(value, label) {
  invariant(value !== null && typeof value === "object" && !Array.isArray(value), label + " must be an object");
  return value;
}
function array(value, label) {
  invariant(Array.isArray(value), label + " must be an array");
  return value;
}
function id(value, label) {
  invariant(typeof value === "string" && ID_RE.test(value), label + " must be a canonical namespaced ID");
  return value;
}
function sortedUnique(values, label) {
  array(values, label);
  invariant(values.every((v) => typeof v === "string" && v.length > 0 && v.trim() === v), label + " has invalid values");
  invariant(new Set(values).size === values.length, label + " has duplicates");
  return [...values].sort();
}
function counts(rows, selector) {
  const result = {};
  for (const row of rows) {
    const key = selector(row);
    result[key] = (result[key] || 0) + 1;
  }
  return Object.fromEntries(Object.entries(result).sort(([a], [b]) => a.localeCompare(b)));
}
export function sha256Hex(bytes) { return crypto.createHash("sha256").update(bytes).digest("hex"); }
export function gitBlobSha1(bytes) {
  return crypto.createHash("sha1").update(Buffer.concat([
    Buffer.from("blob " + bytes.length + "\0", "utf8"), bytes,
  ])).digest("hex");
}
function stable(value) {
  if (Array.isArray(value)) return value.map(stable);
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.keys(value).sort().map((key) => [key, stable(value[key])]));
  }
  return value;
}
export function serializeManifest(value) { return JSON.stringify(stable(value), null, 2) + "\n"; }

function validateCatalogue(catalogue) {
  object(catalogue, "canonical catalogue");
  invariant(catalogue.schema_version === 4, "canonical catalogue must use schema v4");
  const rows = array(catalogue.entries, "canonical catalogue entries");
  invariant(rows.length === EXPECTED.catalogue, "canonical catalogue must contain exactly 995 entries");
  const inventory = object(catalogue.identity_inventory, "identity_inventory");
  const toSet = (values, label, expected) => {
    const items = sortedUnique(values, label);
    invariant(items.length === expected, label + " must contain " + expected + " identities");
    for (const item of items) id(item, label);
    return new Set(items);
  };
  const vanilla = toSet(inventory.minecraft_1_19_2_block_ids, "vanilla IDs", EXPECTED.vanilla);
  const bigglobe = toSet(inventory.bigglobe_3_12_0_registered_block_ids, "Big Globe IDs", EXPECTED.bigglobe);
  const incompatible = toSet(inventory.incompatible_source_block_ids, "incompatible IDs", EXPECTED.incompatible);
  for (const item of vanilla) invariant(!bigglobe.has(item) && !incompatible.has(item), "identity partition overlap at " + item);
  for (const item of bigglobe) invariant(!incompatible.has(item), "identity partition overlap at " + item);
  const union = new Set([...vanilla, ...bigglobe, ...incompatible]);
  invariant(union.size === EXPECTED.catalogue, "identity partition union must contain 995 IDs");
  const byId = new Map();
  for (const [index, row] of rows.entries()) {
    object(row, "canonical entry " + index);
    id(row.block_id, "canonical entry " + index + ".block_id");
    invariant(!byId.has(row.block_id), "duplicate canonical ID " + row.block_id, "duplicate_identity");
    invariant(union.has(row.block_id), "canonical ID absent from identity inventory: " + row.block_id);
    invariant(STATUSES.has(row.status), "invalid mapping status for " + row.block_id);
    byId.set(row.block_id, row);
  }
  invariant(byId.size === union.size && [...union].every((item) => byId.has(item)),
    "canonical entries do not exactly cover identity inventory");
  return { vanilla, bigglobe, incompatible, byId };
}

function validateBehavior(entry) {
  const source = object(entry.source_behavior, entry.block_id + ".source_behavior");
  const wrapper = object(entry.behavior_definition, entry.block_id + ".behavior_definition");
  invariant(["static", "dynamic", "unresolved", "incompatible"].includes(source.classification),
    "invalid source behavior classification for " + entry.block_id);
  invariant(DISPOSITIONS.has(wrapper.disposition), "invalid behavior disposition for " + entry.block_id);
  const handler = object(wrapper.handler, entry.block_id + ".behavior_definition.handler");
  invariant(typeof handler.kind === "string", "missing handler kind for " + entry.block_id);
  const blockers = sortedUnique(wrapper.blockers ?? [], entry.block_id + ".behavior_definition.blockers");
  if (wrapper.disposition === "blocked") invariant(blockers.length > 0, "blocked behavior has no blockers for " + entry.block_id);
  if (wrapper.disposition === "static" || wrapper.disposition === "implemented") {
    invariant(blockers.length === 0, "non-blocked behavior has blockers for " + entry.block_id);
  }
  return {
    source,
    wrapper,
    handler,
    blockers,
    classFamilies: sortedUnique(source.source_class_capability_families ?? [], entry.block_id + ".class families"),
    interfaceFamilies: sortedUnique(source.source_interface_capability_families ?? [], entry.block_id + ".interface families"),
    handlerFamilies: sortedUnique(source.handler_families ?? [], entry.block_id + ".handler families"),
    methods: sortedUnique(source.lifecycle_method_names ?? [], entry.block_id + ".lifecycle methods"),
  };
}

function requireDigestValue(value, label) {
  invariant(typeof value === "string" && HASH_RE.test(value), label + " must be a lowercase SHA-256 digest");
  return value;
}

function validateClosure(catalogue, rawSha256, rawBlobSha1, closure, identity) {
  object(closure, "model closure index");
  invariant(closure.format === "minecraft-block-model-closure-index" && closure.format_version === 2,
    "model closure index must be format v2");
  invariant(closure.minecraft_version === catalogue.target.minecraft_version, "model closure Minecraft version mismatch");
  invariant(closure.canonical_source_filter === "pinned_minecraft_1_19_2_block_index", "model closure source filter mismatch");
  const provenance = object(closure.provenance, "model closure provenance");
  const cataloguePin = object(provenance.catalogue, "model closure catalogue provenance");
  invariant(cataloguePin.schema_version === catalogue.schema_version, "model closure catalogue schema mismatch");
  invariant(cataloguePin.sha256 === rawSha256, "model closure catalogue SHA-256 mismatch");
  invariant(cataloguePin.git_blob_sha1 === rawBlobSha1, "model closure catalogue Git blob SHA-1 mismatch");
  const jar = object(provenance.client_jar, "model closure client JAR provenance");
  invariant(jar.sha1 === catalogue.target.client_jar_sha1, "model closure client JAR SHA-1 mismatch");
  invariant(jar.sha256 === catalogue.target.client_jar_sha256, "model closure client JAR SHA-256 mismatch");

  const expectedIds = [...identity.byId.values()]
    .filter((row) => row.canonical_source === "pinned_minecraft_1_19_2_block_index")
    .map((row) => row.block_id).sort();
  invariant(expectedIds.length === EXPECTED.indexed, "expected exactly 911 pinned vanilla model-index rows");
  const rows = array(closure.blocks, "model closure blocks");
  invariant(rows.length === EXPECTED.indexed, "model closure must contain 911 rows");
  const byId = new Map();
  for (const [index, row] of rows.entries()) {
    object(row, "model closure row " + index);
    id(row.block_id, "model closure row " + index + ".block_id");
    invariant(!byId.has(row.block_id), "duplicate model closure ID " + row.block_id, "duplicate_closure_identity");
    const canonical = identity.byId.get(row.block_id);
    invariant(canonical, "model closure contains unknown canonical ID " + row.block_id);
    invariant(canonical.canonical_source === "pinned_minecraft_1_19_2_block_index",
      "model closure row is outside pinned vanilla source: " + row.block_id);
    invariant(row.canonical_source === canonical.canonical_source, "model closure source mismatch for " + row.block_id);
    invariant(row.catalogue_status === canonical.status, "model closure status mismatch for " + row.block_id);
    invariant(row.closure_status === "complete" || row.closure_status === "incomplete",
      "invalid model closure status for " + row.block_id);
    object(row.blockstate, row.block_id + ".blockstate");
    array(row.model_applications, row.block_id + ".model_applications");
    array(row.root_model_closures, row.block_id + ".root_model_closures");
    array(row.blockers, row.block_id + ".blockers");
    byId.set(row.block_id, row);
  }
  invariant(byId.size === expectedIds.length && expectedIds.every((item) => byId.has(item)),
    "model closure does not exactly cover 911 canonical pinned vanilla IDs");

  const models = array(closure.models, "model closure models");
  const modelById = new Map();
  for (const [index, model] of models.entries()) {
    object(model, "model closure models[" + index + "]");
    const modelId = id(model.model_id, "model closure models[" + index + "].model_id");
    invariant(!modelById.has(modelId), "duplicate model template " + modelId);
    requireDigestValue(model.sha256, modelId + ".sha256");
    invariant(typeof model.resource_path === "string"
      && model.resource_path.startsWith("assets/")
      && model.resource_path.endsWith(".json")
      && !model.resource_path.split("/").includes(".."),
    modelId + " has an invalid pinned model resource path");
    invariant(typeof model.has_elements === "boolean", modelId + ".has_elements must be boolean");
    if (model.has_elements) array(model.elements, modelId + ".elements");
    else invariant(model.elements == null, modelId + " has elements data while has_elements is false");
    object(model.model_metadata ?? {}, modelId + ".model_metadata");
    object(model.textures ?? {}, modelId + ".textures");
    array(model.unsupported_constructs ?? [], modelId + ".unsupported_constructs");
    if (model.parent_model_id != null) id(model.parent_model_id, modelId + ".parent_model_id");
    modelById.set(modelId, model);
  }
  invariant(modelById.size === closure.coverage?.unique_model_count,
    "model closure unique_model_count differs from model template table");
  for (const model of modelById.values()) {
    if (model.parent_model_id != null) {
      invariant(modelById.has(model.parent_model_id),
        model.model_id + " parent model is missing from pinned model template table: " + model.parent_model_id);
    }
  }

  const textures = array(closure.textures, "model closure textures");
  const textureById = new Map();
  for (const [index, texture] of textures.entries()) {
    object(texture, "model closure textures[" + index + "]");
    const textureId = id(texture.texture_id, "model closure textures[" + index + "].texture_id");
    invariant(!textureById.has(textureId), "duplicate source texture template " + textureId);
    requireDigestValue(texture.sha256, textureId + ".sha256");
    invariant(Number.isSafeInteger(texture.byte_length) && texture.byte_length > 0,
      textureId + " has an invalid texture byte length");
    invariant(texture.png_signature_valid === true, textureId + " is not a validated PNG source texture");
    invariant(texture.material_usage_policy === "reference_only_owner_material_required",
      textureId + " has an unexpected source texture policy");
    invariant(typeof texture.resource_path === "string"
      && texture.resource_path.startsWith("assets/")
      && texture.resource_path.endsWith(".png")
      && !texture.resource_path.split("/").includes(".."),
    textureId + " has an invalid source texture resource path");
    textureById.set(textureId, texture);
  }
  invariant(textureById.size === closure.coverage?.unique_texture_count,
    "model closure unique_texture_count differs from texture template table");

  for (const row of byId.values()) {
    for (const application of row.model_applications) {
      id(application.model_id, row.block_id + ".model application ID");
      invariant(modelById.has(application.model_id),
        row.block_id + " references missing source model " + application.model_id);
    }
    for (const root of row.root_model_closures) {
      const rootId = id(root.root_model_id, row.block_id + ".root model ID");
      invariant(modelById.has(rootId), row.block_id + " root model is absent: " + rootId);
      const chain = array(root.parent_chain, row.block_id + ".model parent chain");
      invariant(chain.includes(rootId), row.block_id + " model parent chain omits root model " + rootId);
      for (const parentId of chain) {
        id(parentId, row.block_id + ".model parent chain ID");
        invariant(modelById.has(parentId), row.block_id + " model parent chain references missing model " + parentId);
      }
      for (const faceBinding of root.face_texture_bindings ?? []) {
        const resolved = faceBinding.resolved_texture;
        if (resolved?.resolved) {
          id(resolved.texture_id, row.block_id + ".resolved face texture ID");
          invariant(textureById.has(resolved.texture_id),
            row.block_id + " resolved face texture is absent: " + resolved.texture_id);
        }
      }
      for (const binding of root.effective_texture_bindings ?? []) {
        const resolved = binding.resolved;
        if (resolved?.resolved) {
          id(resolved.texture_id, row.block_id + ".resolved model texture ID");
          invariant(textureById.has(resolved.texture_id),
            row.block_id + " resolved model texture is absent: " + resolved.texture_id);
        }
      }
    }
  }
  const unsupported = {};
  let modelsWithElements = 0;
  let modelsWithUnsupportedConstructs = 0;
  for (const model of models) {
    if (model.has_elements) modelsWithElements++;
    if (model.unsupported_constructs.length > 0) modelsWithUnsupportedConstructs++;
    for (const item of model.unsupported_constructs) {
      const construct = item.construct ?? "unknown";
      unsupported[construct] = (unsupported[construct] ?? 0) + 1;
    }
  }
  return {
    byId,
    models: [...modelById.values()].sort((a, b) => a.model_id.localeCompare(b.model_id)),
    textures: [...textureById.values()].sort((a, b) => a.texture_id.localeCompare(b.texture_id)),
    modelStats: {
      model_count: modelById.size,
      models_with_elements: modelsWithElements,
      models_with_unsupported_constructs: modelsWithUnsupportedConstructs,
      unsupported_construct_counts: Object.fromEntries(Object.entries(unsupported).sort(([a], [b]) => a.localeCompare(b))),
      texture_count: textureById.size,
    },
  };
}

function validateSupplement(catalogue, supplement, identity) {
  object(supplement, "candidate supplement");
  invariant(supplement.schema_version === 1, "candidate supplement must use schema v1");
  invariant(supplement.target?.minecraft_version === catalogue.target.minecraft_version
    && supplement.target?.client_jar_sha1 === catalogue.target.client_jar_sha1,
  "candidate supplement target mismatch");
  const rows = array(supplement.entries, "candidate supplement entries");
  const overlays = new Map();
  for (const [index, row] of rows.entries()) {
    object(row, "candidate supplement entry " + index);
    id(row.block_id, "candidate supplement entry " + index + ".block_id");
    invariant(!overlays.has(row.block_id), "duplicate candidate overlay ID " + row.block_id);
    const canonical = identity.byId.get(row.block_id);
    invariant(canonical, "candidate overlay references unknown ID " + row.block_id);
    invariant(row.status === canonical.status && row.canonical_source === canonical.canonical_source,
      "candidate overlay changes identity provenance or status for " + row.block_id);
    overlays.set(row.block_id, row);
  }
  return overlays;
}

function materialSummary(entry, overlay, projectMaterials) {
  const handle = overlay?.material_handle ?? entry.material_handle ?? null;
  if (handle == null) return { handle: null, configured: false, roles_by_face_group: [] };
  const material = projectMaterials.blocks?.[handle];
  if (!material) return { handle, configured: false, roles_by_face_group: [] };
  const textures = material.textures ?? {};
  const groups = new Map();
  const add = (group, maps) => {
    if (!maps || typeof maps !== "object" || Array.isArray(maps)) return;
    const roles = Object.keys(maps).filter((key) =>
      ["albedo", "normal", "specular", "roughness", "metallic", "height", "ambient_occlusion", "emissive"].includes(key)
      && typeof maps[key] === "string" && maps[key].length > 0).sort();
    if (roles.length) groups.set(group ?? null, roles);
  };
  add(null, textures);
  for (const [group, maps] of Object.entries(textures.face_variants ?? {}).sort(([a], [b]) => a.localeCompare(b))) add(group, maps);
  return {
    handle,
    configured: true,
    pbr_format: textures.pbr_format ?? null,
    roles_by_face_group: [...groups.entries()]
      .sort(([a], [b]) => String(a ?? "").localeCompare(String(b ?? "")))
      .map(([face_group, roles]) => ({ face_group, roles })),
  };
}

function adapterPlan(sourceClass, classFamilies, interfaceFamilies) {
  const families = sortedUnique([...classFamilies, ...interfaceFamilies], "implementation family IDs");
  if (sourceClass === "static") {
    return { primary_template: "static_block", family_ids: families,
      adapters: [{ family_id: "static", template: "static_block", rust_handler: "static", contract: true }] };
  }
  if (sourceClass === "unresolved" || sourceClass === "incompatible") {
    return { primary_template: "source_unresolved", family_ids: families, adapters: [] };
  }
  const adapters = families.map((family) => {
    const spec = ADAPTER_TEMPLATES[family];
    return spec
      ? { family_id: family, template: spec[0], rust_handler: spec[1], contract: spec[2], integration: spec[3] }
      : { family_id: family, template: family, rust_handler: null, contract: false, integration: "source_family_requires_runtime_adapter" };
  });
  const missing = adapters.some((item) => !item.contract);
  return {
    primary_template: missing ? "composite_source_family" : adapters.length === 1 ? adapters[0].template : "composite_existing_handlers",
    family_ids: families,
    adapters,
  };
}

function buildStateShapePlan(blockId, familyIds) {
  const blockers = [];
  if (familyIds.includes("stateful_slab_geometry")) {
    blockers.push(
      "state-specific geometry requires a verified pinned source behavior/shape artifact; class-family metadata is descriptive only",
    );
  }
  return { plans: [], blockers };
}

function buildStatePropertyAdapter(definition, canonicalState, blockId) {
  const empty = {
    scope: "declared_property_state_interaction_only",
    set_handler: null,
    set_batch_handler: null,
    multi_target_state_handler: null,
    boolean_toggle_handler: null,
    waterlogged_transition: null,
    declared_properties: [],
    boolean_properties: [],
    excluded_properties: [],
  };
  if (!definition || typeof definition !== "object") {
    return { descriptor: "missing", ...empty };
  }
  const properties = object(definition.properties ?? {}, blockId + ".runtime descriptor properties");
  const canonicalProperties = canonicalState?.properties == null
    ? {}
    : object(canonicalState.properties, blockId + ".canonical state properties");
  const declared = [];
  const excluded = [];

  for (const [name, rawProperty] of Object.entries(properties).sort(([a], [b]) => a.localeCompare(b))) {
    const property = object(rawProperty, blockId + ".runtime property " + name);
    const allowedValues = sortedUnique(property.allowed_values, blockId + ".runtime property " + name + ".allowed_values");
    invariant(allowedValues.length > 0, blockId + ".runtime property " + name + " has an empty allowed-values domain");
    invariant(typeof property.default_value === "string"
      && property.default_value.length > 0
      && property.default_value.trim() === property.default_value,
    blockId + ".runtime property " + name + " must declare an explicit default value");
    invariant(allowedValues.includes(property.default_value),
      blockId + ".runtime property " + name + " default is outside its allowed-values domain");

    const canonicalProperty = canonicalProperties[name];
    if (!canonicalProperty) {
      excluded.push({ name, reason: "property_not_declared_by_canonical_state" });
      continue;
    }
    object(canonicalProperty, blockId + ".canonical property " + name);
    const canonicalValues = sortedUnique(
      canonicalProperty.allowed_values,
      blockId + ".canonical property " + name + ".allowed_values",
    );
    invariant(canonicalValues.length > 0, blockId + ".canonical property " + name + " has an empty allowed-values domain");
    invariant(typeof canonicalProperty.default_value === "string"
      && canonicalProperty.default_value.length > 0
      && canonicalProperty.default_value.trim() === canonicalProperty.default_value,
    blockId + ".canonical property " + name + " must declare an explicit default value");
    invariant(canonicalValues.includes(canonicalProperty.default_value),
      blockId + ".canonical property " + name + " default is outside its allowed-values domain");
    invariant(["bool", "enum", "int"].includes(canonicalProperty.type),
      blockId + ".canonical property " + name + " has an invalid property type");

    if (JSON.stringify(allowedValues) !== JSON.stringify(canonicalValues)
      || property.default_value !== canonicalProperty.default_value) {
      excluded.push({ name, reason: "runtime_descriptor_differs_from_canonical_domain_or_default" });
      continue;
    }
    declared.push({
      name,
      property_type: canonicalProperty.type,
      default_value: property.default_value,
      allowed_values: allowedValues,
    });
  }

  const booleanDomain = ["false", "true"];
  const booleans = declared
    .filter((property) => property.property_type === "bool"
      && JSON.stringify(property.allowed_values) === JSON.stringify(booleanDomain))
    .map((property) => property.name);
  const capabilities = object(definition.capabilities ?? {}, blockId + ".runtime descriptor capabilities");
  let waterloggedTransition = null;
  if (capabilities.waterloggable === true) {
    const property = declared.find((item) => item.name === "waterlogged");
    invariant(property
      && property.property_type === "bool"
      && JSON.stringify(property.allowed_values) === JSON.stringify(booleanDomain),
    blockId + " declares waterloggable=true without an exact canonical boolean waterlogged property");
    waterloggedTransition = {
      handler: "set_waterlogged_target_with_ledger",
      property: "waterlogged",
      default_value: property.default_value,
      allowed_values: [...property.allowed_values],
    };
  }

  return {
    descriptor: "present",
    scope: empty.scope,
    set_handler: declared.length ? "set_target_property_with_ledger" : null,
    set_batch_handler: declared.length ? "set_target_properties_with_ledger" : null,
    multi_target_state_handler: declared.length ? "update_target_state_batch_with_ledger" : null,
    boolean_toggle_handler: booleans.length ? "toggle_target_boolean_property_with_ledger" : null,
    waterlogged_transition: waterloggedTransition,
    declared_properties: declared,
    boolean_properties: booleans,
    excluded_properties: excluded,
  };
}

function buildBlock(entry, overlay, closure, projectMaterials, partition) {
  const effective = overlay ? { ...entry, ...overlay, block_id: entry.block_id, status: entry.status, canonical_source: entry.canonical_source } : entry;
  const behavior = validateBehavior(effective);
  const material = materialSummary(entry, overlay, projectMaterials);
  const state = effective.canonical_state ?? null;
  const properties = [];
  if (state?.properties) {
    for (const [name, property] of Object.entries(state.properties).sort(([a], [b]) => a.localeCompare(b))) {
      properties.push({ name, property_type: property.type ?? null,
        default_value: property.default_value ?? property.default ?? null,
        allowed_values: sortedUnique(property.allowed_values ?? [], entry.block_id + "." + name + " values") });
    }
  }
  const definition = effective.definition ?? null;
  const capabilities = definition?.capabilities ?? null;
  const propertyAdapter = buildStatePropertyAdapter(definition, state, entry.block_id);
  const plan = adapterPlan(behavior.source.classification, behavior.classFamilies, behavior.interfaceFamilies);
  const stateShape = buildStateShapePlan(entry.block_id, behavior.classFamilies);
  const isExplicitlyVerified = (value) => {
    if (typeof value !== "string") return false;
    const tokens = value.toLowerCase().split(/[^a-z]+/).filter(Boolean);
    return tokens.includes("verified") &&
      !tokens.some((token) => ["not", "unverified", "unresolved", "unavailable", "missing", "pending"].includes(token));
  };
  const collisionSelectionVerified = isExplicitlyVerified(
    effective.target_semantics?.collision_selection_status,
  );
  const physicalProfileVerified = isExplicitlyVerified(
    effective.target_semantics?.physical_properties_status,
  );
  const blockers = new Set();
  if (entry.status !== "available" && entry.status !== "local_only") blockers.add("canonical status: " + entry.status);
  if (!definition) blockers.add("runtime BlockStateDefinition is missing");
  if (!material.configured) blockers.add("project material binding is missing");
  if (!effective.target_semantics) blockers.add("target mining/light semantics are missing");
  if (!state) blockers.add("canonical state property domain is missing");
  if (partition === "minecraft_vanilla" && !closure) blockers.add("pinned model closure is missing");
  if (closure?.closure_status === "incomplete") {
    for (const item of closure.blockers) blockers.add("model closure blocker: " + JSON.stringify(item));
  }
  if (behavior.wrapper.disposition === "blocked") {
    for (const item of behavior.blockers) blockers.add("behavior blocker: " + item);
  } else if (behavior.wrapper.disposition === "unclassified") blockers.add("behavior is unclassified");
  else if (behavior.wrapper.disposition === "unsupported") blockers.add("behavior is unsupported");
  if (!capabilities?.collision) blockers.add("collision geometry is missing");
  else if (!collisionSelectionVerified) {
    blockers.add("collision geometry is present but its exact source collision evidence is unresolved");
  }
  if (!capabilities?.selection) blockers.add("selection geometry is missing");
  else if (!collisionSelectionVerified) {
    blockers.add("selection geometry is present but its exact source selection evidence is unresolved");
  }
  if (!capabilities?.physical) blockers.add("physical profile is missing");
  else if (!physicalProfileVerified) {
    blockers.add("physical profile is present but its source/owner provenance is unresolved");
  }
  if (behavior.source.classification === "dynamic" && plan.adapters.some((item) => !item.contract)) {
    blockers.add("one or more source families require a Rust runtime adapter");
  }
  if (behavior.source.classification === "dynamic" && behavior.methods.length) {
    blockers.add("source lifecycle callbacks are not fully integrated with the voxel owner");
  }
  for (const item of stateShape.blockers) blockers.add("state shape: " + item);

  const readiness = {
    canonical_status: entry.status,
    source_partition: partition,
    source_behavior: behavior.source.classification,
    model_closure: closure?.closure_status ?? (partition === "minecraft_vanilla" ? "missing" : "not_applicable"),
    descriptor: definition ? "present" : "missing",
    material: material.configured ? "present" : "missing",
    collision: !capabilities?.collision ? "missing" : collisionSelectionVerified ? "verified" : "unverified",
    selection: !capabilities?.selection ? "missing" : collisionSelectionVerified ? "verified" : "unverified",
    physical: !capabilities?.physical ? "missing" : physicalProfileVerified ? "verified" : "unverified",
    runtime_behavior: behavior.wrapper.disposition,
    ready_for_runtime_admission: blockers.size === 0,
  };
  return {
    block_id: entry.block_id,
    source_partition: partition,
    canonical_source: entry.canonical_source,
    canonical_status: entry.status,
    state_properties: properties,
    source_behavior: {
      classification: behavior.source.classification,
      source_class_name: behavior.source.source_class_name ?? null,
      source_class_capability_families: behavior.classFamilies,
      source_interface_capability_families: behavior.interfaceFamilies,
      handler_families: behavior.handlerFamilies,
      lifecycle_method_names: behavior.methods,
      lifecycle_method_count: behavior.source.lifecycle_method_count ?? behavior.methods.length,
      unresolved_method_candidate_count: behavior.source.unresolved_method_candidate_count ?? 0,
      review_status: behavior.source.review_status ?? null,
      evidence_path: behavior.source.evidence_path ?? null,
      evidence_sha256: behavior.source.evidence_sha256 ?? null,
    },
    target_semantics: effective.target_semantics ?? null,
    behavior_definition: { disposition: behavior.wrapper.disposition, handler: behavior.handler, blockers: behavior.blockers },
    adapter_plan: plan,
    state_property_adapter: propertyAdapter,
    state_shape_plan: stateShape.plans,
    state_shape_blockers: stateShape.blockers,
    model_source: closure ? {
      blockstate: closure.blockstate,
      closure_status: closure.closure_status,
      model_applications: closure.model_applications,
      root_model_closures: closure.root_model_closures,
      blockers: closure.blockers,
    } : null,
    material_source: material,
    source_descriptor: {
      present: Boolean(definition),
      definition,
      collision_shape_id: effective.collision_shape_id ?? null,
      overlay_applied: Boolean(overlay),
    },
    readiness,
    blockers: [...blockers].sort(),
  };
}

export function buildBlockImplementationManifest(input) {
  object(input, "compiler input");
  const catalogue = object(input.catalogue, "canonical catalogue");
  const identity = validateCatalogue(catalogue);
  invariant(Buffer.isBuffer(input.canonicalBytes), "exact canonical catalogue bytes are required");
  const rawSha = sha256Hex(input.canonicalBytes);
  const rawBlob = gitBlobSha1(input.canonicalBytes);
  const closureIndex = validateClosure(catalogue, rawSha, rawBlob, input.closureIndex, identity);
  const closureRows = closureIndex.byId;
  const overlays = validateSupplement(catalogue, input.supplement, identity);
  const materials = object(input.projectMaterials, "project materials");
  object(materials.blocks, "project materials.blocks");

  const partition = new Map();
  for (const item of identity.vanilla) partition.set(item, "minecraft_vanilla");
  for (const item of identity.bigglobe) partition.set(item, "bigglobe_custom");
  for (const item of identity.incompatible) partition.set(item, "incompatible_source");

  const statusesBefore = counts(catalogue.entries, (entry) => entry.status);
  const blocks = catalogue.entries.map((entry) => buildBlock(
    entry, overlays.get(entry.block_id) ?? null, closureRows.get(entry.block_id) ?? null,
    materials, partition.get(entry.block_id),
  )).sort((a, b) => a.block_id.localeCompare(b.block_id));

  const cohortsBySignature = new Map();
  for (const block of blocks) {
    const className = block.source_behavior.source_class_name ?? "unknown_source_class";
    const familyIds = block.adapter_plan.family_ids;
    const signature = block.source_behavior.classification === "static" ? "static"
      : block.source_behavior.classification === "unresolved" || block.source_behavior.classification === "incompatible"
        ? block.source_behavior.classification
        : className + "|" + familyIds.join(",");
    const cohortId = "cohort-" + sha256Hex(Buffer.from(signature, "utf8")).slice(0, 12);
    block.implementation_cohort_id = cohortId;
    const cohort = cohortsBySignature.get(signature) ?? {
      cohort_id: cohortId,
      signature,
      source_behavior: block.source_behavior.classification,
      source_class_name: block.source_behavior.source_class_name ?? null,
      family_ids: familyIds,
      adapter_templates: block.adapter_plan.adapters.map((item) => ({
        family_id: item.family_id, template: item.template, rust_handler: item.rust_handler, contract: item.contract,
      })),
      member_ids: [],
    };
    cohort.member_ids.push(block.block_id);
    cohortsBySignature.set(signature, cohort);
  }
  const cohorts = [...cohortsBySignature.values()]
    .map((item) => ({ ...item, member_ids: item.member_ids.sort(), member_count: item.member_ids.length }))
    .sort((a, b) => a.signature.localeCompare(b.signature));

  const familyMembers = new Map();
  for (const block of blocks) {
    for (const family of block.adapter_plan.family_ids) {
      const members = familyMembers.get(family) ?? [];
      members.push(block.block_id);
      familyMembers.set(family, members);
    }
  }
  const blockById = new Map(blocks.map((block) => [block.block_id, block]));
  const families = [...familyMembers.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([family, members]) => {
    const spec = ADAPTER_TEMPLATES[family];
    const runtimeAdapterMembers = members.filter((blockId) =>
      blockById.get(blockId).adapter_plan.adapters.some((adapter) =>
        adapter.family_id === family && adapter.contract));
    return {
      family_id: family,
      template: spec?.[0] ?? family,
      rust_handler: spec?.[1] ?? (runtimeAdapterMembers.length ? "set_waterlogged_target_with_ledger" : null),
      handler_contract_exists: Boolean(spec?.[2]) || runtimeAdapterMembers.length > 0,
      runtime_adapter_member_count: runtimeAdapterMembers.length,
      runtime_adapter_member_ids: runtimeAdapterMembers.sort(),
      integration_gate: spec?.[3] ?? (runtimeAdapterMembers.length
        ? "owner_target_state_transaction"
        : "source_family_requires_runtime_adapter"),
      member_count: members.length,
      member_ids: members.sort(),
    };
  });

  const closureComplete = blocks.filter((block) =>
    block.source_partition === "minecraft_vanilla" && block.model_source?.closure_status === "complete").length;
  const closureIncomplete = EXPECTED.indexed - closureComplete;
  const statusAfter = counts(catalogue.entries, (entry) => entry.status);
  invariant(JSON.stringify(statusAfter) === JSON.stringify(statusesBefore), "compiler changed canonical mapping statuses");
  invariant(blocks.length === EXPECTED.catalogue, "compiler failed to emit one blueprint per canonical ID");
  return {
    format: FORMAT_NAME,
    format_version: FORMAT_VERSION,
    generated_by: "scripts/generate_voxel_block_implementations.mjs",
    policy: {
      generated_intermediate_representation: true,
      admission_effect: "none",
      canonical_catalogue_mutation: "none",
      visual_approval: "owner_granted",
      source_semantics: "committed_pinned_evidence_only",
      missing_facts: "explicit_blockers_no_synthetic_physics_or_gameplay",
    },
    provenance: {
      canonical_catalogue: { schema_version: catalogue.schema_version, sha256: rawSha, git_blob_sha1: rawBlob },
      candidate_supplement: { entries: overlays.size, sha256: input.supplementSha256 ?? null },
      project_materials: { handles: Object.keys(materials.blocks).length, sha256: input.materialsSha256 ?? null },
      model_closure_index: {
        format: input.closureIndex.format,
        version: input.closureIndex.format_version,
        client_jar_sha1: input.closureIndex.provenance.client_jar.sha1,
        client_jar_sha256: input.closureIndex.provenance.client_jar.sha256,
        sha256: input.closureSha256 ?? null,
      },
    },
    coverage: {
      canonical_entries: blocks.length,
      source_partitions: {
        minecraft_vanilla: identity.vanilla.size,
        bigglobe_custom: identity.bigglobe.size,
        incompatible_source: identity.incompatible.size,
      },
      canonical_statuses: statusAfter,
      source_behavior_classifications: counts(blocks, (block) => block.source_behavior.classification),
      model_closure: {
        indexed_vanilla: EXPECTED.indexed,
        outside_model_index: EXPECTED.catalogue - EXPECTED.indexed,
        complete: closureComplete,
        incomplete: closureIncomplete,
      },
      source_model_library: closureIndex.modelStats,
      candidate_overlays: overlays.size,
      existing_descriptors: blocks.filter((block) => block.source_descriptor.present).length,
      state_property_update_blocks: blocks.filter((block) => block.state_property_adapter.set_handler !== null).length,
      atomic_state_property_batch_blocks: blocks.filter((block) => block.state_property_adapter.set_batch_handler !== null).length,
      multi_target_state_transaction_blocks: blocks.filter((block) => block.state_property_adapter.multi_target_state_handler !== null).length,
      boolean_property_toggle_blocks: blocks.filter((block) => block.state_property_adapter.boolean_toggle_handler !== null).length,
      waterlogged_state_transition_blocks: blocks.filter((block) => block.state_property_adapter.waterlogged_transition !== null).length,
      declared_runtime_state_properties: blocks.reduce((total, block) =>
        total + block.state_property_adapter.declared_properties.length, 0),
      declared_boolean_state_properties: blocks.reduce((total, block) =>
        total + block.state_property_adapter.boolean_properties.length, 0),
      project_material_bindings: blocks.filter((block) => block.material_source.configured).length,
      implementation_cohorts: cohorts.length,
      implementation_families: families.length,
      ready_for_runtime_admission: blocks.filter((block) => block.readiness.ready_for_runtime_admission).length,
      generated_blueprints: blocks.length,
      canonical_statuses_unchanged: true,
    },
    state_interaction_coverage: {
      declared_property_set_blocks: blocks.filter((block) => block.state_property_adapter.set_handler !== null).length,
      declared_properties: blocks.reduce((total, block) => total + block.state_property_adapter.declared_properties.length, 0),
      boolean_property_toggle_blocks: blocks.filter((block) => block.state_property_adapter.boolean_toggle_handler !== null).length,
      boolean_properties: blocks.reduce((total, block) => total + block.state_property_adapter.boolean_properties.length, 0),
      waterlogged_transition_blocks: blocks.filter((block) => block.state_property_adapter.waterlogged_transition !== null).length,
      waterlogged_transition_block_ids: blocks.filter((block) => block.state_property_adapter.waterlogged_transition !== null)
        .map((block) => block.block_id).sort(),
    },
    implementation_families: families,
    cohorts,
    source_model_library: {
      schema: "minecraft-model-closure-index/v2",
      models: closureIndex.models,
      textures: closureIndex.textures,
    },
    blocks,
  };
}

function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, "utf8").replace(/^\uFEFF/, ""));
}
function parseArgs(argv) {
  const values = {};
  let check = false;
  for (let index = 0; index < argv.length; index++) {
    const item = argv[index];
    if (item === "--check") { check = true; continue; }
    if (!item.startsWith("--") || index + 1 >= argv.length) fail("invalid argument " + item);
    values[item.slice(2)] = argv[++index];
  }
  for (const key of ["project-root", "closure-index", "output"]) {
    if (!values[key]) fail("missing --" + key);
  }
  return { values, check };
}
function main(argv) {
  const parsed = parseArgs(argv);
  const root = path.resolve(parsed.values["project-root"]);
  const paths = {
    catalogue: path.resolve(root, parsed.values.catalogue ?? "data/voxel_block_catalogue.json"),
    supplement: path.resolve(root, parsed.values.supplement ?? "data/voxel_block_candidates.json"),
    materials: path.resolve(root, parsed.values.materials ?? "data/blocks.json"),
    closure: path.resolve(root, parsed.values["closure-index"]),
    output: path.resolve(root, parsed.values.output),
  };
  const canonicalBytes = fs.readFileSync(paths.catalogue);
  const supplementBytes = fs.readFileSync(paths.supplement);
  const materialsBytes = fs.readFileSync(paths.materials);
  const closureBytes = fs.readFileSync(paths.closure);
  const manifest = buildBlockImplementationManifest({
    catalogue: JSON.parse(canonicalBytes.toString("utf8").replace(/^\uFEFF/, "")),
    supplement: JSON.parse(supplementBytes.toString("utf8").replace(/^\uFEFF/, "")),
    projectMaterials: JSON.parse(materialsBytes.toString("utf8").replace(/^\uFEFF/, "")),
    closureIndex: JSON.parse(closureBytes.toString("utf8").replace(/^\uFEFF/, "")),
    canonicalBytes,
    supplementSha256: sha256Hex(supplementBytes),
    materialsSha256: sha256Hex(materialsBytes),
    closureSha256: sha256Hex(closureBytes),
  });
  const output = serializeManifest(manifest);
  if (parsed.check) {
    invariant(fs.existsSync(paths.output), "implementation manifest is missing", "check_missing");
    invariant(fs.readFileSync(paths.output, "utf8") === output,
      "implementation manifest differs from deterministic compiler output", "check_mismatch");
    process.stdout.write(JSON.stringify({ path: paths.output, check: "passed", ...manifest.coverage }, null, 2) + "\n");
    return;
  }
  fs.mkdirSync(path.dirname(paths.output), { recursive: true });
  fs.writeFileSync(paths.output + ".tmp", output, "utf8");
  fs.renameSync(paths.output + ".tmp", paths.output);
  process.stdout.write(JSON.stringify({
    path: paths.output,
    sha256: sha256Hex(Buffer.from(output, "utf8")),
    ...manifest.coverage,
  }, null, 2) + "\n");
}
if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  try { main(process.argv.slice(2)); }
  catch (error) {
    process.stderr.write((error.name ?? "Error") + ": " + error.message + "\n");
    process.exitCode = 1;
  }
}
