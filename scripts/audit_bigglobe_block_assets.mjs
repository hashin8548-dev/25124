import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import {
  ModelResolver,
  loadVanillaAssetsFromJar,
  modelApplications,
  pngMetadata,
  readZipDirectory,
  walkConditionValues,
} from "./audit_voxel_source_catalogue.mjs";

const [sourceRootArg, vanillaJarPathArg, classAuditPathArg, vanillaAuditPathArg, outputPathArg] = process.argv.slice(2);
if (!sourceRootArg || !vanillaJarPathArg || !classAuditPathArg || !vanillaAuditPathArg || !outputPathArg) {
  throw new Error("usage: node audit_bigglobe_block_assets.mjs <BigGlobe-root> <minecraft-client.jar> <class-audit.json> <vanilla-audit.json> <output.json>");
}

const sourceRoot = path.resolve(sourceRootArg);
const vanillaJarPath = path.resolve(vanillaJarPathArg);
const classAuditPath = path.resolve(classAuditPathArg);
const vanillaAuditPath = path.resolve(vanillaAuditPathArg);
const outputPath = path.resolve(outputPathArg);
const classAudit = JSON.parse(fs.readFileSync(classAuditPath, "utf8").replace(/^\uFEFF/, ""));
const vanillaAudit = JSON.parse(fs.readFileSync(vanillaAuditPath, "utf8").replace(/^\uFEFF/, ""));
const vanillaAssets = loadVanillaAssetsFromJar(vanillaJarPath);

function sha256File(filePath) {
  return crypto.createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
}
function collectFiles(root) {
  const result = [];
  function walk(directory) {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const full = path.join(directory, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (entry.isFile()) result.push(full);
    }
  }
  walk(root);
  return result.sort();
}
function relative(filePath) {
  return path.relative(sourceRoot, filePath).replaceAll("\\", "/");
}
function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, "utf8").replace(/^\uFEFF/, ""));
}
function addMapArray(map, key, value) {
  const values = map.get(key) ?? [];
  values.push(value);
  map.set(key, values);
}
function mapRole(filePath) {
  const stem = path.basename(filePath).toLowerCase().replace(/\.[^.]+$/, "");
  if (/(?:_n|_normal)$/.test(stem)) return "normal";
  if (/(?:_s|_specular)$/.test(stem)) return "specular";
  if (/(?:_e|_emissive)$/.test(stem)) return "emissive";
  if (/(?:_h|_height)$/.test(stem)) return "height";
  if (/(?:_ao|_occlusion)$/.test(stem)) return "ambient_occlusion";
  if (/(?:_r|_roughness)$/.test(stem)) return "roughness";
  if (/(?:_m|_metallic)$/.test(stem)) return "metallic";
  return "albedo_or_unclassified";
}
function pascalCase(value) {
  return value.split("_").map((part) => part ? part[0].toUpperCase() + part.slice(1) : "").join("");
}

const allFiles = collectFiles(sourceRoot);
const sourceTreeManifest = allFiles.map((filePath) => ({
  path: relative(filePath),
  byte_size: fs.statSync(filePath).size,
  sha256: sha256File(filePath),
}));
const treeHash = crypto.createHash("sha256");
for (const entry of sourceTreeManifest) {
  treeHash.update(entry.path + "\0" + entry.sha256 + "\n", "utf8");
}

const blockstateRoot = path.join(sourceRoot, "assets", "bigglobe", "blockstates");
const modelRoot = path.join(sourceRoot, "assets", "bigglobe", "models");
const textureRoot = path.join(sourceRoot, "assets", "bigglobe", "textures");
const blockstateFiles = collectFiles(blockstateRoot).filter((file) => file.endsWith(".json"));
const modelFiles = collectFiles(modelRoot).filter((file) => file.endsWith(".json"));
const textureFiles = collectFiles(textureRoot).filter((file) => /\.(png|mcmeta)$/i.test(file));

const blockstateNames = new Set(blockstateFiles.map((file) => path.basename(file, ".json")));
const registryStrings = new Set(classAudit.registered_block_registry_class?.string_constants ?? []);
function registrationsFromMethod(method, methodName) {
  const summary = method?.bytecode_summary;
  if (!summary) return [];
  const calls = summary.method_invocations.filter((entry) =>
    entry.owner === "builderb0y.bigglobe.blocks.BigGlobeBlocks" && entry.name === "register"
  );
  const records = [];
  let previousCallPc = -1;
  for (const call of calls) {
    const stringLoad = summary.string_loads
      .filter((entry) => entry.pc > previousCallPc && entry.pc < call.pc)
      .at(-1) ?? null;
    const constructor = summary.new_classes
      .filter((entry) => entry.pc > previousCallPc && entry.pc < call.pc)
      .at(0) ?? null;
    const factory = summary.method_invocations
      .filter((entry) => entry.pc > previousCallPc && entry.pc < call.pc && entry.name === "newPottedPlant")
      .at(-1) ?? null;
    const fieldWrite = summary.field_accesses.find((entry) =>
      entry.opcode === "b3" &&
      entry.owner === "builderb0y.bigglobe.blocks.BigGlobeBlocks" &&
      entry.pc > call.pc
    ) ?? null;
    const fieldRead = summary.field_accesses
      .filter((entry) => entry.opcode === "b2" && entry.pc > previousCallPc && entry.pc < call.pc &&
        entry.owner === "builderb0y.bigglobe.blocks.BigGlobeBlocks$VanillaBlocks")
      .at(-1) ?? null;
    const field = fieldWrite ?? fieldRead;
    const fieldDescriptor = field?.descriptor ?? null;
    const descriptorClass = fieldDescriptor?.startsWith("L")
      ? fieldDescriptor.slice(1, -1).replaceAll("/", ".")
      : null;
    const constructorClass = constructor?.class_name ?? descriptorClass;
    records.push({
      block_id: stringLoad?.value ? "bigglobe:" + stringLoad.value : null,
      registration_method: methodName,
      string_load_pc: stringLoad?.pc ?? null,
      constructor_pc: constructor?.pc ?? null,
      constructor_class: constructorClass,
      constructor_source: constructor ? "new_instruction" : factory ? "newPottedPlant_factory_return_type" : "field_descriptor",
      factory_method: factory?.name ?? null,
      register_call_pc: call.pc,
      registry_field_owner: field?.owner ?? null,
      registry_field_name: field?.name ?? null,
      registry_field_descriptor: fieldDescriptor,
      registration_status: stringLoad?.value && field ? "verified_register_call_and_field_binding" : "incomplete_registration_evidence",
    });
    previousCallPc = call.pc;
  }
  return records;
}
const registryMethods = classAudit.registered_block_registry_class?.methods ?? [];
const registrationRecords = [
  ...registrationsFromMethod(registryMethods.find((method) => method.name === "<clinit>"), "<clinit>"),
  ...registrationsFromMethod(registryMethods.find((method) => method.name === "init"), "init"),
];
const registeredNames = new Set(registrationRecords.filter((entry) => entry.block_id).map((entry) => entry.block_id.slice("bigglobe:".length)));
const registeredBlockIds = [...registeredNames].sort().map((name) => "bigglobe:" + name);
const orphanBlockstateNames = [...blockstateNames].filter((name) => !registeredNames.has(name)).sort();
const registeredWithoutBlockstate = registeredBlockIds.filter((blockId) => !blockstateNames.has(blockId.slice("bigglobe:".length)));

const fieldBindings = new Map();
for (const registryClass of classAudit.classes.filter((entry) =>
  entry.class_name === "builderb0y.bigglobe.blocks.BigGlobeBlocks" ||
  entry.class_name === "builderb0y.bigglobe.blocks.BigGlobeBlocks$VanillaBlocks"
)) {
  for (const field of registryClass.fields ?? []) {
    const id = field.name.toLowerCase();
    if (blockstateNames.has(id)) addMapArray(fieldBindings, id, {
      class_name: registryClass.class_name,
      field_name: field.name,
      descriptor: field.descriptor,
    });
  }
}

const blockModels = new Map();
const modelPaths = new Map();
const modelParseErrors = new Map();
for (const filePath of modelFiles) {
  const rel = path.relative(modelRoot, filePath).replaceAll("\\", "/").replace(/\.json$/, "");
  const modelId = "bigglobe:" + rel;
  modelPaths.set(modelId, relative(filePath));
  try {
    blockModels.set(modelId, readJson(filePath));
  } catch (error) {
    modelParseErrors.set(modelId, String(error));
  }
}

const blockstates = new Map();
const blockstatePaths = new Map();
const blockstateParseErrors = new Map();
for (const filePath of blockstateFiles) {
  const name = path.basename(filePath, ".json");
  const blockId = "bigglobe:" + name;
  blockstatePaths.set(blockId, relative(filePath));
  try {
    blockstates.set(blockId, readJson(filePath));
  } catch (error) {
    blockstateParseErrors.set(blockId, String(error));
  }
}

const classFiles = collectFiles(path.join(sourceRoot, "builderb0y", "bigglobe")).filter((file) => file.endsWith(".class"));
const classFileBuffers = classFiles.map((filePath) => ({ path: relative(filePath), bytes: fs.readFileSync(filePath) }));
const textureMap = new Map();
const textureInventory = [];
for (const filePath of textureFiles) {
  const rel = relative(filePath);
  textureMap.set(rel, filePath);
}
for (const filePath of textureFiles) {
  const rel = relative(filePath);
  const bytes = fs.readFileSync(filePath);
  const extension = path.extname(filePath).toLowerCase();
  const isPng = extension === ".png";
  const isMcmeta = extension === ".mcmeta";
  const metadata = isPng ? pngMetadata(bytes) : null;
  const basename = path.basename(filePath).replace(/\.mcmeta$/i, "").replace(/\.png$/i, "");
  const classReferences = classFileBuffers
    .filter((entry) => entry.bytes.indexOf(Buffer.from(basename, "utf8")) >= 0)
    .map((entry) => entry.path);
  const textureCategory = isMcmeta ? "animation_metadata" :
    rel.includes("/textures/block/") ? "block_texture" :
    rel.includes("/textures/item/") ? "item_texture" : "other_texture";
  let semanticRole = isPng ? mapRole(filePath) : "animation_metadata";
  if (rel.endsWith("/soul_lava_flowing.png")) semanticRole = "fluid_flow_texture_candidate";
  if (rel.endsWith("/overgrown_podzol_side_snowy.png")) semanticRole = "snowy_overlay_candidate";
  textureInventory.push({
    source_path: rel,
    byte_size: bytes.length,
    sha256: crypto.createHash("sha256").update(bytes).digest("hex"),
    extension,
    texture_category: textureCategory,
    map_role: semanticRole,
    image_metadata: metadata,
    class_string_references: classReferences,
  });
}
const textureInventoryByPath = new Map(textureInventory.map((entry) => [entry.source_path, entry]));
const animationRelationships = [];
for (const metadataEntry of textureInventory.filter((entry) => entry.texture_category === "animation_metadata")) {
  const pairedTexturePath = metadataEntry.source_path.replace(/\.mcmeta$/i, "");
  const pairedTexture = textureInventoryByPath.get(pairedTexturePath) ?? null;
  let parsed = null;
  let parseError = null;
  try {
    parsed = readJson(path.join(sourceRoot, metadataEntry.source_path));
  } catch (error) {
    parseError = String(error);
  }
  const animation = parsed?.animation ?? {};
  const image = pairedTexture?.image_metadata;
  const frameWidth = Number(animation.width ?? image?.width ?? 0);
  const frameHeight = Number(animation.height ?? frameWidth);
  const availableFrames = frameWidth > 0 && frameHeight > 0 && image?.valid_png
    ? Math.floor(image.width / frameWidth) * Math.floor(image.height / frameHeight)
    : null;
  const declaredFrames = Array.isArray(animation.frames) ? animation.frames : null;
  animationRelationships.push({
    metadata_path: metadataEntry.source_path,
    metadata_sha256: metadataEntry.sha256,
    paired_texture_path: pairedTexturePath,
    paired_texture_exists: pairedTexture !== null,
    paired_texture_sha256: pairedTexture?.sha256 ?? null,
    paired_texture_dimensions: image?.valid_png ? image.width + "x" + image.height : null,
    frame_width: frameWidth || null,
    frame_height: frameHeight || null,
    available_frame_count: availableFrames,
    declared_frame_sequence: declaredFrames,
    declared_sequence_length: declaredFrames?.length ?? availableFrames,
    frametime_ticks: animation.frametime ?? 1,
    interpolate: animation.interpolate ?? false,
    parse_error: parseError,
  });
}const vanillaTextureIndex = readZipDirectory(vanillaJarPath);
const vanillaTexturePaths = new Set(
  vanillaTextureIndex.entries
    .filter((entry) => !entry.isDirectory && entry.name.startsWith("assets/minecraft/textures/"))
    .map((entry) => entry.name)
);
fs.closeSync(vanillaTextureIndex.fd);

const resolver = new ModelResolver(blockModels, vanillaAssets.models, modelParseErrors);
const resolvedModels = new Map();
const modelUsage = new Map();
const textureUsage = new Map();
const blockstateReports = [];
const blockstateApplications = [];
const graphErrors = [];

for (const [blockId, blockstate] of [...blockstates.entries()].sort(([a], [b]) => a.localeCompare(b))) {
  let applications = [];
  try {
    applications = [...modelApplications(blockstate)];
  } catch (error) {
    graphErrors.push({ block_id: blockId, error: "blockstate model application parse failed: " + String(error) });
  }
  const propertyValueMap = new Map();
  const applicationReports = [];
  for (const [condition, application] of applications) {
    for (const [property, value] of walkConditionValues(condition ?? {})) addMapArray(propertyValueMap, property, String(value));
    const modelId = application.model;
    const resolved = resolver.resolve(modelId);
    resolvedModels.set(resolved.model_id, resolved);
    addMapArray(modelUsage, resolved.model_id, blockId);
    const modelRecord = {
      block_id: blockId,
      condition: condition ?? null,
      model_id: resolved.model_id,
      model_source: resolved.source === "source_pack" ? "bigglobe_mod" : resolved.source,
      x_rotation: application.x ?? 0,
      y_rotation: application.y ?? 0,
      uvlock: application.uvlock ?? false,
      weight: application.weight ?? 1,
      parent_chain: resolved.parent_chain,
      texture_paths: resolved.texture_paths,
      faces: resolved.faces,
      errors: resolved.errors,
    };
    applicationReports.push(modelRecord);
    blockstateApplications.push(modelRecord);
    for (const face of resolved.faces) {
      const texturePath = face.texture_archive_path;
      if (!texturePath) continue;
      const sourceExists = textureMap.has(texturePath);
      const vanillaExists = vanillaTexturePaths.has(texturePath);
      addMapArray(textureUsage, texturePath, {
        block_id: blockId,
        condition: condition ?? null,
        model_id: resolved.model_id,
        element_index: face.element_index,
        face: face.face,
        texture_token: face.texture_token,
        resolved_texture: face.resolved_texture,
        uv: face.uv,
        face_rotation: face.rotation,
        cullface: face.cullface,
        tintindex: face.tintindex,
        element_rotation: face.element_rotation,
        texture_source: sourceExists ? "bigglobe_mod" : vanillaExists ? "minecraft_1.19.2" : "missing",
      });
    }
    for (const error of resolved.errors) graphErrors.push({ block_id: blockId, model_id: resolved.model_id, error });
  }
  blockstateReports.push({
    block_id: blockId,
    source_path: blockstatePaths.get(blockId),
    sha256: sha256File(path.join(sourceRoot, blockstatePaths.get(blockId))),
    registered: registeredNames.has(blockId.slice("bigglobe:".length)),
    registry_field_bindings: fieldBindings.get(blockId.slice("bigglobe:".length)) ?? [],
    property_values_observed_in_model_conditions: Object.fromEntries([...propertyValueMap.entries()].map(([property, values]) => [property, [...new Set(values)].sort()])),
    model_application_count: applicationReports.length,
    model_applications: applicationReports,
    parse_errors: blockstateParseErrors.has(blockId) ? [blockstateParseErrors.get(blockId)] : [],
  });
}

const modelInventory = modelFiles.map((filePath) => {
  const rel = relative(filePath);
  const modelId = [...modelPaths.entries()].find(([, value]) => value === rel)?.[0] ?? null;
  const referencedBy = modelId ? modelUsage.get(modelId) ?? [] : [];
  return {
    model_id: modelId,
    source_path: rel,
    byte_size: fs.statSync(filePath).size,
    sha256: sha256File(filePath),
    model_category: rel.includes("/models/block/") ? "block_model" :
      rel.includes("/models/item/") ? "item_model" : "other_model",
    reachable_from_blockstate: referencedBy.length > 0,
    referenced_by_blockstates: [...new Set(referencedBy)].sort(),
    parse_error: modelId && modelParseErrors.has(modelId) ? modelParseErrors.get(modelId) : null,
  };
});

const textureLedger = textureInventory.map((texture) => {
  const usages = textureUsage.get(texture.source_path) ?? [];
  let mappingStatus = "unreferenced_texture_asset";
  if (texture.texture_category === "animation_metadata") {
    const relation = animationRelationships.find((entry) => entry.metadata_path === texture.source_path);
    mappingStatus = relation?.paired_texture_exists ? "paired_animation_metadata" : "unpaired_animation_metadata";
  } else if (usages.length > 0) {
    mappingStatus = "mapped_by_resolved_model_face";
  } else if (texture.class_string_references.length > 0) {
    mappingStatus = "mapped_by_source_class_reference";
  } else if (texture.map_role === "fluid_flow_texture_candidate") {
    mappingStatus = "fluid_texture_candidate_requires_runtime_registration_verification";
  } else if (texture.map_role === "snowy_overlay_candidate") {
    mappingStatus = "unresolved_snowy_overlay_candidate";
  }
  return {
    ...texture,
    mapping_status: mappingStatus,
    verified_block_face_uses: usages,
    animation_relationship: animationRelationships.find((entry) =>
      entry.metadata_path === texture.source_path ||
      entry.paired_texture_path === texture.source_path
    ) ?? null,
  };
});
const registeredBlocks = registeredBlockIds.map((blockId) => {
  const name = blockId.slice("bigglobe:".length);
  const registration = registrationRecords.find((entry) => entry.block_id === blockId) ?? null;
  const concreteClass = registration?.constructor_class ?? null;
  const classEvidence = concreteClass
    ? classAudit.classes.find((entry) => entry.class_name === concreteClass) ?? null
    : null;
  const blockstate = blockstateReports.find((entry) => entry.block_id === blockId) ?? null;
  return {
    block_id: blockId,
    registration_evidence: registration,
    concrete_block_class: concreteClass,
    class_binding_status: classEvidence ? "source_custom_class" :
      concreteClass?.startsWith("net.minecraft.class_") ? "vanilla_intermediary_class_requires_mapping" :
      concreteClass ? "external_class" : "unresolved",
    class_superclass: classEvidence?.superclass ?? null,
    class_methods: classEvidence?.methods ?? [],
    blockstate_asset_present: blockstates.has(blockId),
    blockstate_path: blockstatePaths.get(blockId) ?? null,
    registry_field_bindings: fieldBindings.get(name) ?? [],
    model_application_count: blockstate?.model_application_count ?? 0,
    model_graph_errors: blockstate?.model_applications.flatMap((entry) => entry.errors.map((error) => ({
      model_id: entry.model_id,
      error,
    }))) ?? [],
  };
});


const orphanClassReferenceSearch = orphanBlockstateNames.map((name) => {
  const hits = [];
  const needle = Buffer.from(name, "utf8");
  for (const filePath of classFiles) {
    const bytes = fs.readFileSync(filePath);
    if (bytes.indexOf(needle) >= 0) hits.push(relative(filePath));
  }
  return {
    blockstate_asset_name: name,
    class_file_reference_count: hits.length,
    class_files: hits,
    registration_evidence: hits.length > 0 ? "class-file string reference found; inspect registration path" : "no class-file string reference found in builderb0y/bigglobe package",
  };
});

const blockClassSemantics = (classAudit.classes ?? []).map((entry) => ({
  class_name: entry.class_name,
  source_path: entry.path,
  sha256: entry.sha256,
  superclass: entry.superclass,
  interfaces: entry.interfaces,
  fields: entry.fields,
  methods: entry.methods,
  string_constants: entry.string_constants,
  class_references: entry.class_references,
}));

const relevantAssetFiles = [...blockstateFiles, ...modelFiles, ...textureFiles];
const output = {
  schema_version: 1,
  inventory_kind: "bigglobe_3_12_0_block_asset_and_registration_audit",
  source: {
    root_path: sourceRoot,
    version_label: "Big Globe 3.12.0 / Minecraft 1.19.2",
    read_only: true,
    private_unreleased_source: true,
    original_container_archive_found_in_downloads_nexusmods_search: false,
    source_tree_file_count: allFiles.length,
    source_tree_sha256: treeHash.digest("hex"),
    source_tree_manifest: sourceTreeManifest,
    class_file_count: classFiles.length,
    data_resource_file_count: collectFiles(path.join(sourceRoot, "data", "bigglobe")).length,
  },
  target_reference: {
    minecraft_version: vanillaAudit.target_reference?.minecraft_version ?? "1.19.2",
    client_jar_path: vanillaJarPath,
    client_jar_sha256: vanillaAudit.target_reference?.client_jar_sha256 ?? null,
    client_blockstate_count: vanillaAssets.blockstates.size,
    client_block_model_count: vanillaAssets.models.size,
  },
  registration_reconciliation: {
    registered_custom_block_count: registeredBlockIds.length,
    registered_custom_block_ids: registeredBlockIds,
    registered_blocks: registeredBlocks,
    blockstate_asset_count: blockstateFiles.length,
    orphan_blockstate_asset_count: orphanBlockstateNames.length,
    orphan_blockstate_assets: orphanBlockstateNames.map((name) => ({
      block_id_candidate: "bigglobe:" + name,
      source_path: blockstatePaths.get("bigglobe:" + name),
      sha256: sha256File(path.join(sourceRoot, blockstatePaths.get("bigglobe:" + name))),
      class_reference_search: orphanClassReferenceSearch.find((entry) => entry.blockstate_asset_name === name),
      disposition: "orphan_blockstate_asset_not_registered_by_inspected_source_classes",
    })),
    registered_without_blockstate: registeredWithoutBlockstate,
    registration_records: registrationRecords,
    registry_strings_not_blockstate_assets: [...registryStrings].filter((value) => !blockstateNames.has(value)).sort(),
    registry_class: classAudit.registered_block_registry_class,
    block_state_property_class: classAudit.block_state_property_class,
    block_class_semantics: blockClassSemantics,
  },
  summary: {
    registered_custom_blocks: registeredBlockIds.length,
    registered_blocks_with_blockstate: registeredBlockIds.length - registeredWithoutBlockstate.length,
    registered_blocks_missing_blockstate: registeredWithoutBlockstate.length,
    blockstate_assets: blockstateFiles.length,
    orphan_blockstate_assets: orphanBlockstateNames.length,
    model_files: modelFiles.length,
    block_model_files: modelInventory.filter((entry) => entry.model_category === "block_model").length,
    item_model_files: modelInventory.filter((entry) => entry.model_category === "item_model").length,
    block_models_reachable_from_blockstates: modelInventory.filter((entry) => entry.model_category === "block_model" && entry.reachable_from_blockstate).length,
    unreferenced_block_models: modelInventory.filter((entry) => entry.model_category === "block_model" && !entry.reachable_from_blockstate).length,
    texture_files: textureFiles.length,
    block_texture_pngs: textureLedger.filter((entry) => entry.texture_category === "block_texture" && entry.extension === ".png").length,
    block_texture_pngs_referenced_by_model_faces: textureLedger.filter((entry) => entry.texture_category === "block_texture" && entry.extension === ".png" && entry.mapping_status === "mapped_by_resolved_model_face").length,
    unreferenced_block_texture_pngs: textureLedger.filter((entry) => entry.texture_category === "block_texture" && entry.extension === ".png" && entry.mapping_status === "unreferenced_texture_asset").length,
    animation_metadata_sidecars: animationRelationships.length,
    paired_animation_metadata_sidecars: animationRelationships.filter((entry) => entry.paired_texture_exists).length,
    unpaired_animation_metadata_sidecars: animationRelationships.filter((entry) => !entry.paired_texture_exists).length,
    fluid_texture_candidates: textureLedger.filter((entry) => entry.map_role === "fluid_flow_texture_candidate").length,
    unresolved_snowy_overlay_candidates: textureLedger.filter((entry) => entry.mapping_status === "unresolved_snowy_overlay_candidate").length,
    model_graph_errors: graphErrors.length,
  },
  blockstates: blockstateReports,
  models: modelInventory,
  textures: textureLedger,
  animation_relationships: animationRelationships,
  source_to_catalogue_ledger: blockstateApplications,
  model_graph_errors: graphErrors,
  source_tree_relevant_assets: relevantAssetFiles.map((filePath) => relative(filePath)),
};

fs.mkdirSync(path.dirname(outputPath), { recursive: true });
fs.writeFileSync(outputPath, JSON.stringify(output, null, 2) + "\n", "utf8");
process.stdout.write(JSON.stringify(output.summary, null, 2) + "\n");