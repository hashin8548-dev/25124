import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import zlib from "node:zlib";
import { collectImplementedInterfaceOwners, resolveVanillaMethodMapping } from "./vanilla_method_mapping.mjs";
import { writeOrCheckStableJson } from "./vanilla_behavior_matrix_output.mjs";
import { readVanillaBehaviorSourceLock, verifyPinnedSourceInputFiles } from "./vanilla_behavior_source_inputs.mjs";

const argv = process.argv.slice(2);
const checkOutput = argv.includes("--check");
const positional = argv.filter((arg) => arg !== "--check");
const [repoArg, outputArg] = positional;
if (positional.length !== 2 || !repoArg || !outputArg) {
  throw new Error("usage: node audit_vanilla_block_semantics.mjs <repo-root> <output.json> [--check]");
}
const repo = path.resolve(repoArg);
const root = path.join(repo, "target", "voxel-catalogue-reference");
const classesPath = path.join(root, "vanilla-block-classes-full.json");
const manifestPath = path.join(root, "vanilla-block-class-extraction-manifest.json");
const yarnPath = path.join(root, "yarn-1.19.2-build28-tiny.gz");
const prismarinePath = path.join(root, "minecraft-data-1.19.2-blocks.json");
const reconciliationPath = path.join(root, "block-system-source-reconciliation.json");
const outputPath = path.resolve(outputArg);
const readJson = (p) => JSON.parse(fs.readFileSync(p, "utf8").replace(/^\uFEFF/, ""));
const sha256 = (p) => crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex");
const sourceInputLock = readVanillaBehaviorSourceLock();
verifyPinnedSourceInputFiles({
  projectRoot: repo,
  lock: sourceInputLock,
  inputKeys: [
    "class_audit",
    "class_extraction_manifest",
    "yarn_tiny",
    "prismarine_blocks",
    "block_system_source_reconciliation",
  ],
  expectedPaths: {
    class_audit: path.relative(repo, classesPath),
    class_extraction_manifest: path.relative(repo, manifestPath),
    yarn_tiny: path.relative(repo, yarnPath),
    prismarine_blocks: path.relative(repo, prismarinePath),
    block_system_source_reconciliation: path.relative(repo, reconciliationPath),
  },
});
const classAudit = readJson(classesPath);
const extractionManifest = readJson(manifestPath);
const prismarineBlocks = readJson(prismarinePath);
const reconciliation = readJson(reconciliationPath);
const tinyBytes = fs.readFileSync(yarnPath);
const tiny = zlib.gunzipSync(tinyBytes).toString("utf8").split(/\r?\n/);
const officialToNamed = new Map();
const methodMappings = [];
const fieldMappings = new Map();
for (const line of tiny) {
  const p = line.split("\t");
  if (p[0] === "CLASS" && p.length >= 4) officialToNamed.set(p[1], p[3].replaceAll("/", "."));
  else if (p[0] === "METHOD" && p.length >= 6) methodMappings.push({
    owner: p[1], descriptor: p[2], rawName: p[3], intermediary: p[4], named: p[5],
  });
  else if (p[0] === "FIELD" && p.length >= 6) fieldMappings.set(p[1] + "|" + p[3] + "|" + p[2], p[5]);
}
const classByName = new Map(classAudit.classes.map((entry) => [entry.class_name, entry]));
const namedClass = (name) => name ? (officialToNamed.get(name) ?? name) : null;
const blocksClass = classByName.get("cju");
if (!blocksClass) throw new Error("Pinned Block registry class cju not found");
const initializer = blocksClass.methods.find((method) => method.name === "<clinit>")?.bytecode_summary;
if (!initializer) throw new Error("Blocks registry class initializer was not parsed");
const isBlockMemo = new Map();
function extendsBlock(name, seen = new Set()) {
  if (name === "cjt") return true;
  if (!name || seen.has(name)) return false;
  if (isBlockMemo.has(name)) return isBlockMemo.get(name);
  seen.add(name);
  const entry = classByName.get(name);
  const value = Boolean(entry && extendsBlock(entry.superclass, seen));
  seen.delete(name);
  isBlockMemo.set(name, value);
  return value;
}
function lineage(name) {
  const out = [];
  const seen = new Set();
  let current = name;
  while (current && !seen.has(current)) {
    seen.add(current);
    if (current === "java.lang.Object") {
      out.push({ official_name: current, named_name: current, superclass_official_name: null, superclass_named_name: null, metadata_available: true });
      break;
    }
    const entry = classByName.get(current);
    out.push({
      official_name: current,
      named_name: namedClass(current),
      superclass_official_name: entry?.superclass ?? null,
      superclass_named_name: namedClass(entry?.superclass),
      metadata_available: Boolean(entry),
    });
    if (!entry || current === "java.lang.Object") break;
    current = entry.superclass;
  }
  return out;
}
function mappedMethod(owner, method) {
  const chain = lineage(owner);
  const ancestors = chain.slice(1).map((entry) => entry.official_name);
  const interfaceOwners = collectImplementedInterfaceOwners(owner, classByName).filter((name) =>
    classByName.get(name)?.methods.some((candidate) =>
      candidate.kind === "method" && candidate.name === method.name && candidate.descriptor === method.descriptor
    )
  );
  return resolveVanillaMethodMapping(methodMappings, owner, method, ancestors, interfaceOwners);
}
const lifecycleFamilies = {
  random_tick: new Set(["randomTick"]),
  scheduled_tick: new Set(["scheduledTick"]),
  neighbor_updates: new Set(["neighborUpdate", "getStateForNeighborUpdate", "onBlockAdded", "onStateReplaced"]),
  placement_and_support: new Set(["getPlacementState", "canPlaceAt", "canPlaceAtWithDirection", "canReplace", "onPlaced"]),
  interactive_use: new Set(["onUse", "onBlockBreakStart"]),
  entity_interaction: new Set(["onEntityCollision", "onSteppedOn", "onEntityLand", "onLandedUpon", "onLanding", "onDestroyedOnLanding", "getDamageSource", "getEntityPredicate"]),
  fluid_interaction: new Set(["getFluidState", "canBucketPlace", "receiveNeighborFluids", "tryFillWithFluid", "tryDrainWithFluid", "canFillWithFluid", "tryDrainFluid", "getBucketFillSound"]),
  redstone_interaction: new Set(["getWeakRedstonePower", "getStrongRedstonePower", "getComparatorOutput", "emitsRedstonePower", "hasComparatorOutput"]),
  block_entity_lifecycle: new Set(["createBlockEntity", "getTicker", "onSyncedBlockEvent", "getGameEventListener"]),
  fertilizable_growth: new Set(["isFertilizable", "canGrow", "grow"]),
  stainable_color: new Set(["getColor"]),
  degradable_state: new Set(["getDegradationLevel"]),
  sculk_spread: new Set(["spread", "shouldConvertToSpreadable", "spreadAtSamePosition"]),
  inventory_access: new Set(["getInventory"]),
};
const lifecycleNames = new Set(Object.values(lifecycleFamilies).flatMap((set) => [...set]));
const sourceClassCapabilityFamilies = new Map([
  ["net.minecraft.block.FallingBlock", ["gravity_falling_block"]],
  ["net.minecraft.block.SpreadableBlock", ["living_surface_spread"]],
  ["net.minecraft.block.LeavesBlock", ["leaf_distance_and_decay"]],
  ["net.minecraft.block.SaplingBlock", ["sapling_growth"]],
  ["net.minecraft.block.CropBlock", ["crop_growth"]],
  ["net.minecraft.block.StemBlock", ["crop_growth", "attached_fruit_support"]],
  ["net.minecraft.block.PillarBlock", ["axis_oriented_placement"]],
  ["net.minecraft.block.TorchBlock", ["support_attached_light_emitter"]],
  ["net.minecraft.block.WallTorchBlock", ["support_attached_light_emitter"]],
  ["net.minecraft.block.LanternBlock", ["support_attached_light_emitter"]],
  ["net.minecraft.block.FluidBlock", ["fluid_flow"]],
  ["net.minecraft.block.DoorBlock", ["two_block_interactive_structure"]],
  ["net.minecraft.block.DoubleBlockProperties", ["two_block_state_coordination"]],
  ["net.minecraft.block.AbstractCauldronBlock", ["fluid_container_interaction"]],
  ["net.minecraft.block.RedstoneLampBlock", ["redstone_controlled_light_state"]],
  ["net.minecraft.block.PressurePlateBlock", ["redstone_pressure_switch"]],
  ["net.minecraft.block.AbstractButtonBlock", ["redstone_button_switch"]],
  ["net.minecraft.block.TrapdoorBlock", ["interactive_trapdoor_state"]],
  ["net.minecraft.block.FenceBlock", ["neighbor_connected_geometry"]],
  ["net.minecraft.block.FenceGateBlock", ["interactive_gate_state"]],
  ["net.minecraft.block.StairsBlock", ["stateful_stair_geometry"]],
  ["net.minecraft.block.SlabBlock", ["stateful_slab_geometry"]],
  ["net.minecraft.block.WallBlock", ["neighbor_connected_geometry"]],
  ["net.minecraft.block.SignBlock", ["block_entity_text_interaction"]],
  ["net.minecraft.block.AbstractFurnaceBlock", ["block_entity_processing"]],
]);
const sourceInterfaceCapabilityFamilies = new Map([
  ["net.minecraft.block.BlockEntityProvider", ["block_entity_provider"]],
  ["net.minecraft.block.Fertilizable", ["fertilizable_growth"]],
  ["net.minecraft.block.FluidFillable", ["fluid_fillable"]],
  ["net.minecraft.block.Stainable", ["stainable_color"]],
  ["net.minecraft.block.LandingBlock", ["landing_behavior"]],
  ["net.minecraft.block.Degradable", ["degradable_state"]],
  ["net.minecraft.block.FluidDrainable", ["fluid_drainable"]],
  ["net.minecraft.block.SculkSpreadable", ["sculk_spread"]],
  ["net.minecraft.block.InventoryProvider", ["inventory_provider"]],
]);
const baseline = new Set(["cjt", "cvn"]);
const writes = initializer.field_accesses
  .filter((field) => field.opcode === "b3" && field.owner === "cju" && field.descriptor.startsWith("L"))
  .sort((a, b) => a.pc - b.pc);
const blockRegs = [];
let previousPc = -1;
for (const field of writes) {
  const strings = initializer.string_loads.filter((entry) => entry.pc > previousPc && entry.pc < field.pc);
  const id = strings.at(-1)?.value ?? null;
  const constructions = initializer.new_classes
    .filter((entry) => entry.pc > previousPc && entry.pc < field.pc && extendsBlock(entry.class_name));
  const factories = initializer.method_invocations
    .filter((entry) => entry.owner === "cju" && entry.pc > previousPc && entry.pc < field.pc)
    .map((entry) => ({ ...entry, returnClass: entry.descriptor.slice(entry.descriptor.lastIndexOf(")") + 1) }))
    .filter((entry) => entry.returnClass?.startsWith("L") && extendsBlock(entry.returnClass.slice(1, -1)));
  const concrete = constructions.at(-1)?.class_name ??
    factories.filter((entry) => entry.descriptor !== "(Ljava/lang/String;Lcjt;)Lcjt;").at(-1)?.returnClass.slice(1, -1) ??
    field.descriptor.slice(1, -1);
  const fieldNamed = fieldMappings.get("cju|" + field.name + "|" + field.descriptor) ?? null;
  blockRegs.push({
    block_id: id ? "minecraft:" + id : null,
    static_field_official_name: field.name,
    static_field_named_name: fieldNamed,
    concrete_class_official_name: concrete,
    concrete_class_named_name: namedClass(concrete),
    concrete_class_resolution: constructions.length ? "new_block_subclass_instruction" :
      factories.some((entry) => entry.descriptor !== "(Ljava/lang/String;Lcjt;)Lcjt;") ? "block_factory_return_type" : "base_class_field_descriptor",
    direct_new_class_candidates: constructions.map((entry) => entry.class_name),
  });
  previousPc = field.pc;
}
const canonicalById = new Map(reconciliation.minecraft_1_19_2_blocks.map((block) => [block.block_id, block]));
const targetById = new Map(prismarineBlocks.map((block) => ["minecraft:" + block.name, block]));
const registeredIds = new Set();
const blocks = [];
const unresolved = [];
for (const registration of blockRegs) {
  const id = registration.block_id;
  const target = id ? targetById.get(id) : null;
  const canonical = id ? canonicalById.get(id) : null;
  if (!id || registeredIds.has(id)) {
    unresolved.push({ block_id: id, reason: !id ? "registration_identity_unresolved" : "duplicate_registry_identity", registration });
    continue;
  }
  registeredIds.add(id);
  const concrete = registration.concrete_class_official_name;
  const chain = lineage(concrete);
  const owners = chain.map((entry) => entry.official_name).filter((name) => classByName.has(name) && !baseline.has(name));
  const overrides = [];
  const unmappedOverrides = [];
  for (const owner of owners) {
    const entry = classByName.get(owner);
    for (const method of entry.methods.filter((candidate) => candidate.kind === "method" && candidate.code_length > 0)) {
      const mapping = mappedMethod(owner, method);
      if (mapping.named_name && lifecycleNames.has(mapping.named_name)) {
        overrides.push({
          declaring_class_official_name: owner,
          declaring_class_named_name: namedClass(owner),
          raw_method_name: method.name,
          named_method_name: mapping.named_name,
          descriptor: method.descriptor,
          mapping_resolution: mapping.resolution,
          mapping_owner: mapping.mapped_by_owner,
          code_length: method.code_length,
        });
      } else if (!mapping.named_name && method.kind === "method" &&
        methodMappings.some((candidate) => candidate.rawName === method.name && candidate.descriptor === method.descriptor)) {
        unmappedOverrides.push({
          owner,
          method: method.name,
          descriptor: method.descriptor,
          mapping_resolution: mapping.resolution,
        });
      }
    }
  }
  const families = [...new Set(overrides.flatMap((override) =>
    Object.entries(lifecycleFamilies).filter(([, names]) => names.has(override.named_method_name)).map(([family]) => family)
  ))].sort();
  const sourceClassFamilies = [...new Set(chain.flatMap((entry) => sourceClassCapabilityFamilies.get(entry.named_name) ?? []))].sort();
  const implementedInterfaces = collectImplementedInterfaceOwners(concrete, classByName);
  const missingImplementedInterfaceMetadata = implementedInterfaces.filter((name) => !classByName.has(name));
  const sourceInterfaceFamilies = [...new Set(implementedInterfaces.flatMap((name) =>
    sourceInterfaceCapabilityFamilies.get(namedClass(name)) ?? []
  ))].sort();
  const classResolved = Boolean(concrete && extendsBlock(concrete) && chain.length > 0 && chain.every((entry) => entry.metadata_available) && chain.at(-1).official_name === "java.lang.Object");
  const classification = !target || !canonical || !classResolved ? "unresolved" : (families.length || sourceClassFamilies.length || sourceInterfaceFamilies.length) ? "dynamic" : "static";
  if (!target || !canonical || !classResolved) {
    unresolved.push({
      block_id: id,
      reason: !target ? "identifier_missing_from_pinned_block_data" : !canonical ? "identifier_missing_from_unified_canonical_registry" : "concrete_class_hierarchy_incomplete",
      concrete_class: concrete,
      lineage: chain,
    });
  }
  blocks.push({
    block_id: id,
    provenance: "minecraft_1_19_2_compiled_Blocks_registry_and_class_hierarchy",
    canonical_identity: target && canonical ? {
      numeric_id: target.id,
      default_state_id: target.defaultState,
      min_state_id: target.minStateId,
      max_state_id: target.maxStateId,
      state_count: target.maxStateId - target.minStateId + 1,
      decoded_default_properties: Object.fromEntries(canonical.properties.map((property) => [property.name, property.default_value])),
      state_properties: canonical.properties,
    } : null,
    concrete_class: {
      official_name: concrete,
      named_name: namedClass(concrete),
      class_resolution_status: classResolved ? "resolved" : "unresolved",
      selection_source: registration.concrete_class_resolution,
      inheritance_chain: chain,
    },
    behavior: {
      classification,
      handler_families: families,
      lifecycle_method_overrides: overrides,
      source_class_capability_families: sourceClassFamilies,
      implemented_interface_hierarchy_metadata_complete: missingImplementedInterfaceMetadata.length === 0,
      missing_implemented_interface_metadata: missingImplementedInterfaceMetadata,
      implemented_interfaces: implementedInterfaces.map((name) => ({
        official_name: name,
        named_name: namedClass(name),
      })),
      source_interface_capability_families: sourceInterfaceFamilies,
      unmapped_method_candidates: unmappedOverrides,
      evidence: "mapped lifecycle overrides using exact class, superclass, then verified implemented-interface signatures; specialized superclass/interface capability families; AbstractBlock/Block baseline hooks excluded",
    },
    target_capabilities: {
      emitted_block_light: canonical?.emitted_light ?? null,
      block_light_filter: canonical?.filtered_light ?? null,
      hardness: canonical?.mining_hardness ?? null,
      blast_resistance: canonical?.blast_resistance ?? null,
      diggable: canonical?.diggable ?? null,
      harvest_tools: target?.harvestTools ?? null,
      drop_item_numeric_ids: target?.drops ?? [],
      material: target?.material ?? null,
      coarse_bounding_box_classification: target?.boundingBox ?? null,
      collision_selection_status: "not_resolved_from_coarse_boundingBox_value",
      friction_restitution_density_status: "not_available_from_this_registry_and_prismarine_block_identity_record",
    },
    model_dependencies: canonical?.model_dependency ?? null,
    source_pack_visual_state_review: canonical?.source_override_visual_state_coverage ?? null,
    runtime_status: "audited_source_semantics_only_not_admitted_to_runtime_registry",
  });
}
const targetMissing = prismarineBlocks.map((block) => "minecraft:" + block.name).filter((id) => !registeredIds.has(id));
const summary = {
  minecraft_version: "1.19.2",
  client_jar_sha256: reconciliation.target.minecraft_client_jar_sha256,
  extracted_class_count: classAudit.class_file_count,
  blocks_registry_static_field_writes: writes.length,
  block_registry_records: blockRegs.length,
  unique_registered_block_ids: registeredIds.size,
  canonical_pinned_target_blocks: prismarineBlocks.length,
  target_blocks_missing_from_compiled_registry: targetMissing.length,
  static_blocks: blocks.filter((block) => block.behavior.classification === "static").length,
  dynamic_blocks: blocks.filter((block) => block.behavior.classification === "dynamic").length,
  unresolved_blocks: blocks.filter((block) => block.behavior.classification === "unresolved").length,
  unique_concrete_block_classes: new Set(blocks.map((block) => block.concrete_class.official_name)).size,
  blocks_with_behavior_handlers: blocks.filter((block) =>
    block.behavior.handler_families.length ||
    block.behavior.source_class_capability_families.length ||
    block.behavior.source_interface_capability_families.length
  ).length,
  blocks_emitting_block_light: blocks.filter((block) => (block.target_capabilities.emitted_block_light ?? 0) > 0).length,
  blocks_filtering_block_light: blocks.filter((block) => (block.target_capabilities.block_light_filter ?? 15) < 15).length,
  block_definitions_with_state_properties: blocks.filter((block) => (block.canonical_identity?.state_properties.length ?? 0) > 0).length,
  blocks_with_source_class_capability_families: blocks.filter((block) => block.behavior.source_class_capability_families.length > 0).length,
  blocks_with_source_interface_capability_families: blocks.filter((block) => block.behavior.source_interface_capability_families.length > 0).length,
  blocks_with_incomplete_interface_hierarchy_metadata: blocks.filter((block) => !block.behavior.implemented_interface_hierarchy_metadata_complete).length,
  behavior_overrides_mapped_through_parent_class_signatures: blocks.reduce((total, block) => total + block.behavior.lifecycle_method_overrides.filter((method) => method.mapping_resolution === "inherited_signature_mapping").length, 0),
  behavior_overrides_mapped_through_implemented_interface_signatures: blocks.reduce((total, block) => total + block.behavior.lifecycle_method_overrides.filter((method) => method.mapping_resolution === "implemented_interface_signature_mapping").length, 0),
  blocks_with_unmapped_method_mapping_candidates: blocks.filter((block) => block.behavior.unmapped_method_candidates.length > 0).length,
  unmapped_specialized_method_mapping_candidates: blocks.reduce((total, block) => total + block.behavior.unmapped_method_candidates.length, 0),
  unresolved_records: unresolved.length,
};
if (writes.length !== 933 || blockRegs.length !== 933 || registeredIds.size !== 933) {
  throw new Error("Pinned Blocks registry identity extraction must yield exactly 933 unique block IDs");
}

const output = {
  schema_version: 1,
  inventory_kind: "minecraft_1_19_2_vanilla_block_behavior_classification",
  generated_by: "scripts/audit_vanilla_block_semantics.mjs",
  sources: [
    { path: classesPath, sha256: sha256(classesPath) },
    { path: manifestPath, sha256: sha256(manifestPath) },
    { path: yarnPath, sha256: sha256(yarnPath) },
    { path: prismarinePath, sha256: sha256(prismarinePath) },
    { path: reconciliationPath, sha256: sha256(reconciliationPath) },
  ],
  summary,
  blocks,
  unresolved_records: unresolved,
  limitations: [
    "Static/dynamic classifications are source evidence from the pinned compiled block registry/class hierarchy, not runtime behavior registrations in the Rust game.",
    "Base Block and AbstractBlock default lifecycle methods are excluded from dynamic classification; specialized subclass/ancestor overrides and verified implemented-interface signatures determine reusable behavior families.",
    "Method mapping precedence is exact declaring class, superclass signatures, then implemented-interface signatures. Interface candidates require a complete interface hierarchy entry and a matching raw method name plus JVM descriptor declared by that interface.",
    "Unmapped or conflicting interface signatures remain unresolved; interface name alone is not used as a mapping.",
    "The coarse target boundingBox field does not define exact selection/collision shapes. State-dependent voxel geometry must be audited independently.",
    "Hardness and blast resistance do not determine friction, restitution or density.",
    "Block-light emission and block-light filtering are preserved as separate capabilities.",
    "A dynamic class may require more than one reusable runtime handler. This matrix identifies source-observed lifecycle families; it does not implement them.",
    "No runtime light propagation, growth, falling, player interaction, edit persistence, or gameplay acceptance is implied by this source audit.",
  ],
};
const writeResult = writeOrCheckStableJson(outputPath, output, { check: checkOutput });
const outputSha256 = crypto.createHash("sha256")
  .update(JSON.stringify(output, null, 2) + "\n", "utf8")
  .digest("hex");
process.stdout.write(JSON.stringify({
  path: outputPath,
  output_sha256: outputSha256,
  check: checkOutput,
  bytes: writeResult.bytes,
  summary,
}, null, 2) + "\n");
