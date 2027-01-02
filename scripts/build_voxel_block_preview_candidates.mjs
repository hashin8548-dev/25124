#!/usr/bin/env node
/**
 * Deterministic source-closure -> render-only preview manifest builder.
 *
 * The output is deliberately not a candidate catalogue overlay. It contains no
 * gameplay, collision, selection, occlusion, support, physics, mining,
 * interaction, light, tick, lifecycle, or registry fields.
 */
import { createHash } from "node:crypto";
import {
  existsSync, lstatSync, mkdirSync, openSync, readFileSync, realpathSync,
  renameSync, closeSync, writeFileSync
} from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const EXPECTED_CATALOGUE_ROWS = 995;
const EXPECTED_INDEXED_ROWS = 911;
const MAX_PREVIEW_ENTRIES = 3;
const MAX_MODEL_RESOURCES = 10;
const OWNER_TEXTURE_POLICY = "reference_only_owner_material_required";
const DEFAULT_CLOSURE = "target/voxel-catalogue-reference/minecraft_block_model_closures.json";
const DEFAULT_MANIFEST = "data/voxel_block_render_previews.json";
const DEFAULT_DIAGNOSTICS = "target/voxel-catalogue-reference/voxel_block_preview_diagnostics.json";
const HASH_RE = /^[0-9a-f]{64}$/;
const ROLES = new Set(["albedo", "normal", "specular"]);
const RENDER_CLASSES = new Set(["opaque", "cutout", "double_sided_cutout"]);
const CONTEXTS = ["preview", "editor", "offscreen"];

export class PreviewBuildError extends Error {
  constructor(message, code = "invalid_input") {
    super(message);
    this.name = "PreviewBuildError";
    this.code = code;
  }
}

function fail(message, code) {
  throw new PreviewBuildError(message, code);
}

function invariant(condition, message, code) {
  if (!condition) fail(message, code);
}

function stableValue(value) {
  if (Array.isArray(value)) return value.map(stableValue);
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.keys(value).sort().map(key => [key, stableValue(value[key])]));
  }
  return value;
}

export function serializeJson(value) {
  return JSON.stringify(stableValue(value), null, 2) + "\n";
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function gitBlobSha1(bytes) {
  return createHash("sha1").update(Buffer.concat([
    Buffer.from(`blob ${bytes.length}\0`, "utf8"), bytes
  ])).digest("hex");
}

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function requireObject(value, label) {
  invariant(isObject(value), `${label} must be an object`);
  return value;
}

function requireString(value, label) {
  invariant(typeof value === "string" && value.length > 0, `${label} must be a non-empty string`);
  return value;
}

function requireDigest(value, label) {
  invariant(typeof value === "string" && HASH_RE.test(value), `${label} must be a lowercase 64-hex BLAKE3 digest`);
  return value;
}

function uniqueIndex(rows, key, label) {
  invariant(Array.isArray(rows), `${label} must be an array`);
  const map = new Map();
  for (const [index, row] of rows.entries()) {
    requireObject(row, `${label}[${index}]`);
    const id = requireString(row[key], `${label}[${index}].${key}`);
    invariant(!map.has(id), `${label} contains duplicate ${key}: ${id}`, "duplicate_identity");
    map.set(id, row);
  }
  return map;
}

function sourceStatusCounts(entries) {
  return entries.reduce((counts, entry) => {
    counts[entry.status] = (counts[entry.status] ?? 0) + 1;
    return counts;
  }, {});
}

function parseSelector(value) {
  if (value === "") return {};
  const selector = {};
  for (const clause of value.split(",")) {
    const separator = clause.indexOf("=");
    invariant(separator > 0 && separator < clause.length - 1, `invalid source blockstate selector '${value}'`);
    const key = clause.slice(0, separator).trim();
    const item = clause.slice(separator + 1).trim();
    invariant(/^[a-z0-9_]+$/.test(key) && /^[a-z0-9_.-]+$/.test(item), `unsafe blockstate selector '${value}'`);
    invariant(!Object.hasOwn(selector, key), `duplicate selector key '${key}'`);
    selector[key] = item;
  }
  return selector;
}

function safeAssetPath(assetsRoot, assetPath) {
  invariant(typeof assetPath === "string" && assetPath.length > 0, "owner asset path is missing", "owner_asset_missing");
  invariant(!assetPath.includes("\\") && !isAbsolute(assetPath), `owner asset path is not a normalized relative path: ${assetPath}`, "unsafe_asset_path");
  const parts = assetPath.split("/");
  invariant(parts.every(part => part && part !== "." && part !== ".."), `owner asset path has unsafe segments: ${assetPath}`, "unsafe_asset_path");
  const root = realpathSync(assetsRoot);
  let cursor = root;
  for (const part of parts) {
    cursor = join(cursor, part);
    const stat = lstatSync(cursor);
    invariant(!stat.isSymbolicLink(), `owner asset path contains a symbolic link: ${assetPath}`, "unsafe_asset_path");
  }
  const real = realpathSync(cursor);
  const rel = relative(root, real);
  invariant(rel !== "" && !rel.startsWith("..") && !isAbsolute(rel), `owner asset path escapes assets root: ${assetPath}`, "unsafe_asset_path");
  invariant(lstatSync(real).isFile(), `owner asset is not a regular file: ${assetPath}`, "owner_asset_missing");
  const fd = openSync(real, "r");
  let header;
  try {
    const buffer = Buffer.alloc(96);
    const { readSync } = awaitlessFs();
    const count = readSync(fd, buffer, 0, buffer.length, 0);
    header = buffer.subarray(0, count).toString("utf8");
  } finally {
    closeSync(fd);
  }
  invariant(!header.startsWith("version https://git-lfs.github.com/spec/v1"), `owner asset is still a Git LFS pointer: ${assetPath}`, "owner_asset_lfs_pointer");
  return real;
}

// Kept in a tiny indirection so unit tests can inject asset checks without
// reading bytes. The production path still checks regular files and LFS stubs.
function awaitlessFs() {
  return { readSync: (fd, buffer, offset, length, position) => {
    // Node's synchronous read is imported through the module namespace below.
    return fsReadSync(fd, buffer, offset, length, position);
  }};
}
import { readSync as fsReadSync } from "node:fs";

function defaultAssetCheck(assetsRoot, map) {
  try {
    safeAssetPath(assetsRoot, map.asset_path);
    return { ok: true, digest: "pinned_for_w16_runtime_reverification" };
  } catch (error) {
    return { ok: false, code: error.code ?? "owner_asset_invalid", message: error.message };
  }
}

function verifyHeader({ catalogue, catalogueBytes, sourcePins, closure }) {
  requireObject(catalogue, "catalogue");
  requireObject(sourcePins, "source pin manifest");
  requireObject(closure, "model closure index");
  invariant(catalogue.schema_version === 4, "canonical catalogue schema_version must be 4");
  invariant(closure.format === "minecraft-block-model-closure-index" && closure.format_version === 2,
    "model closure input must be Minecraft closure-index format v2");
  invariant(closure.minecraft_version === "1.19.2", "model closure Minecraft version must be 1.19.2");
  invariant(closure.canonical_source_filter === "pinned_minecraft_1_19_2_block_index",
    "model closure source filter is not the pinned Minecraft 1.19.2 block index");
  invariant(closure.vanilla_texture_usage_policy === OWNER_TEXTURE_POLICY,
    "vanilla texture policy must remain reference-only");
  const target = requireObject(catalogue.target, "catalogue.target");
  const pinsTarget = requireObject(sourcePins.target, "sourcePins.target");
  invariant(target.minecraft_version === "1.19.2", "catalogue target Minecraft version mismatch");
  for (const key of ["minecraft_version", "client_jar_sha1", "client_jar_sha256", "prismarine_blocks_sha256"]) {
    invariant(target[key] === pinsTarget[key], `source pin target ${key} differs from canonical catalogue`);
  }
  invariant(closure.provenance?.client_jar?.sha1 === target.client_jar_sha1, "closure JAR SHA-1 provenance mismatch");
  invariant(closure.provenance?.client_jar?.sha256 === target.client_jar_sha256, "closure JAR SHA-256 provenance mismatch");
  invariant(closure.provenance?.catalogue?.schema_version === 4, "closure catalogue schema provenance mismatch");
  invariant(closure.provenance?.catalogue?.sha256 === sha256(catalogueBytes), "closure catalogue SHA-256 does not match current canonical bytes", "catalogue_provenance_mismatch");
  invariant(closure.provenance?.catalogue?.git_blob_sha1 === gitBlobSha1(catalogueBytes), "closure catalogue Git blob SHA-1 does not match current canonical bytes", "catalogue_provenance_mismatch");
  invariant(typeof catalogue.source_archive_sha256 === "string" && HASH_RE.test(catalogue.source_archive_sha256),
    "catalogue source_archive_sha256 is missing or malformed");
}

function verifyCatalogueAndIndex(catalogue, closure) {
  const entries = catalogue.entries;
  invariant(Array.isArray(entries) && entries.length === EXPECTED_CATALOGUE_ROWS,
    `canonical catalogue must contain exactly ${EXPECTED_CATALOGUE_ROWS} rows`);
  const byId = uniqueIndex(entries, "block_id", "catalogue.entries");
  const statuses = sourceStatusCounts(entries);
  invariant(statuses.unresolved === 991 && statuses.incompatible === 3 && statuses.unsupported === 1
    && Object.keys(statuses).length === 3, "canonical status partition differs from the pinned 991/3/1 baseline", "catalogue_status_drift");
  const sourceRows = entries.filter(row => row.canonical_source === closure.canonical_source_filter);
  invariant(sourceRows.length === EXPECTED_INDEXED_ROWS,
    `expected ${EXPECTED_INDEXED_ROWS} pinned Minecraft rows, found ${sourceRows.length}`);
  invariant(closure.coverage?.catalogue_entry_count === EXPECTED_CATALOGUE_ROWS, "closure catalogue coverage count mismatch");
  invariant(closure.coverage?.source_identity_count === EXPECTED_INDEXED_ROWS, "closure source identity count mismatch");
  invariant(closure.coverage?.closure_status_counts?.complete + closure.coverage?.closure_status_counts?.incomplete === EXPECTED_INDEXED_ROWS,
    "closure status coverage does not sum to 911");
  const closureRows = uniqueIndex(closure.blocks, "block_id", "closure.blocks");
  invariant(closureRows.size === EXPECTED_INDEXED_ROWS, "closure block list must contain exactly 911 identities");
  const sourceIds = new Set(sourceRows.map(row => row.block_id));
  invariant(closureRows.size === sourceIds.size && [...sourceIds].every(id => closureRows.has(id)),
    "closure rows do not exactly cover canonical pinned-Minecraft identities", "closure_coverage_mismatch");
  for (const [id, block] of closureRows) {
    const canonical = byId.get(id);
    invariant(canonical && canonical.status === block.catalogue_status,
      `closure catalogue status differs for ${id}`, "closure_coverage_mismatch");
    invariant(block.canonical_source === closure.canonical_source_filter,
      `closure canonical source differs for ${id}`, "closure_coverage_mismatch");
    invariant(["complete", "incomplete"].includes(block.closure_status),
      `closure status is invalid for ${id}`);
  }
  return { byId, closureRows, sourceIds, statuses };
}

function validateOwnerMaps(profile, canonical, sourcePins, materials, assetsRoot, assetCheck, globalAssetOwners) {
  const id = profile.block_id;
  const owner = requireObject(profile.owner_material, `${id}.owner_material`);
  const handle = requireString(owner.material_handle, `${id}.owner_material.material_handle`);
  if (canonical.material_handle != null) {
    invariant(canonical.material_handle === handle, `${id} canonical material handle conflicts with preview owner mapping`);
  }
  const material = materials.blocks?.[handle];
  invariant(isObject(material?.textures), `${id} owner material '${handle}' has no texture configuration`);
  const maps = owner.maps;
  invariant(Array.isArray(maps) && maps.length > 0, `${id} owner map list is empty`);
  const pins = uniqueIndex(sourcePins.owner_maps, "asset_path", "sourcePins.owner_maps");
  const roles = new Set();
  const textureGroups = new Map();
  const localPaths = new Set();
  for (const map of maps) {
    requireObject(map, `${id} owner map`);
    const textureId = requireString(map.texture_resource_id, `${id} owner map texture_resource_id`);
    const role = requireString(map.role, `${id} owner map role`);
    invariant(ROLES.has(role), `${id} unsupported owner map role '${role}'`);
    const faceGroup = map.face_group ?? null;
    invariant(faceGroup === null || (typeof faceGroup === "string" && /^[a-z0-9_]+$/.test(faceGroup)),
      `${id} owner face group is invalid`);
    const assetPath = requireString(map.asset_path, `${id} owner map asset_path`);
    invariant(!localPaths.has(assetPath), `${id} repeats owner asset path ${assetPath}`, "owner_map_alias");
    localPaths.add(assetPath);
    invariant(!globalAssetOwners.has(assetPath), `owner map path ${assetPath} is aliased across blocks`, "owner_map_alias");
    const pin = pins.get(assetPath);
    invariant(pin, `${id} owner map ${assetPath} is absent from source pin manifest`, "owner_map_pin_missing");
    const digest = requireDigest(pin.blake3, `${id} source pin ${assetPath}.blake3`);
    invariant(map.blake3 === digest, `${id} owner map ${assetPath} differs from source BLAKE3 pin`, "owner_map_digest_mismatch");
    const configuredGroup = faceGroup === null ? material.textures : material.textures.face_variants?.[faceGroup];
    invariant(isObject(configuredGroup), `${id} material ${handle} has no configured face group ${faceGroup}`);
    invariant(configuredGroup[role] === assetPath,
      `${id} owner map ${assetPath} differs from data/blocks.json ${handle} ${faceGroup ?? "default"} ${role} binding`,
      "owner_map_config_mismatch");
    const assetResult = assetCheck(assetsRoot, map);
    invariant(assetResult?.ok === true, assetResult?.message ?? `${id} owner map asset is unavailable: ${assetPath}`,
      assetResult?.code ?? "owner_asset_invalid");
    roles.add(`${textureId}\0${faceGroup ?? ""}\0${role}`);
    const groupKey = `${textureId}\0${faceGroup ?? ""}`;
    const groupRoles = textureGroups.get(groupKey) ?? new Set();
    groupRoles.add(role);
    textureGroups.set(groupKey, groupRoles);
  }
  for (const [groupKey, groupRoles] of textureGroups) {
    invariant(groupRoles.has("albedo"), `${id} owner texture group is missing albedo`);
    for (const role of ["normal", "specular"]) {
      const [textureId, faceGroup] = groupKey.split("\0");
      const config = faceGroup === "" ? material.textures : material.textures.face_variants?.[faceGroup];
      if (config?.[role] != null) invariant(groupRoles.has(role), `${id} owner texture ${textureId} group ${faceGroup || "default"} is missing ${role}`);
      else invariant(!groupRoles.has(role), `${id} owner texture ${textureId} group ${faceGroup || "default"} has unconfigured ${role}`);
    }
  }
  for (const map of maps) globalAssetOwners.set(map.asset_path, id);
  return maps.map(map => ({
    texture_resource_id: map.texture_resource_id,
    face_group: map.face_group ?? null,
    role: map.role,
    asset_path: map.asset_path,
    blake3: map.blake3
  }));
}

function validateTextureClosure(block, maps) {
  const bindings = [];
  for (const root of block.root_model_closures ?? []) {
    for (const face of root.face_texture_bindings ?? []) {
      const resolved = face.resolved_texture;
      invariant(resolved?.resolved === true, `${block.block_id} has an unresolved model face texture`, "model_texture_unresolved");
      invariant(resolved.material_usage_policy === OWNER_TEXTURE_POLICY,
        `${block.block_id} model texture usage policy is not reference-only`);
      const textureId = requireString(resolved.texture_id, `${block.block_id} resolved face texture ID`);
      const match = maps.filter(map => map.texture_resource_id === textureId && map.role === "albedo");
      invariant(match.length === 1, `${block.block_id} source face texture ${textureId} does not bind to exactly one owner albedo`, "owner_albedo_binding_missing");
      bindings.push({ textureId, faceGroup: match[0].face_group ?? null });
    }
  }
  invariant(bindings.length > 0, `${block.block_id} model closure has no resolved face textures`);
  return bindings;
}

function buildModelResources(block, sourcePins, modelById) {
  const pins = uniqueIndex(sourcePins.model_resources, "resource_id", "sourcePins.model_resources");
  const rootIds = new Set();
  for (const application of block.model_applications ?? []) {
    invariant(application.selector_type === "variant", `${block.block_id} uses unsupported multipart model applications`, "unsupported_blockstate_application");
    rootIds.add(application.model_id);
    invariant(application.root_model_closure === application.model_id,
      `${block.block_id} model application has mismatched root closure`);
  }
  invariant(rootIds.size > 0, `${block.block_id} has no model applications`);
  const resources = new Map();
  const closures = uniqueIndex(block.root_model_closures, "root_model_id", `${block.block_id}.root_model_closures`);
  for (const rootId of rootIds) {
    const closure = closures.get(rootId);
    invariant(closure, `${block.block_id} has no parent closure for model '${rootId}'`);
    const chain = closure.parent_chain;
    invariant(Array.isArray(chain) && chain.length > 0 && chain[0] === rootId,
      `${block.block_id} model '${rootId}' parent chain is malformed`);
    const visited = new Set();
    for (let index = 0; index < chain.length; index++) {
      const resourceId = chain[index];
      invariant(!visited.has(resourceId), `${block.block_id} model parent cycle at '${resourceId}'`);
      visited.add(resourceId);
      const model = modelById.get(resourceId);
      invariant(model, `${block.block_id} model '${resourceId}' is absent from closure model table`);
      invariant(Array.isArray(model.unsupported_constructs) && model.unsupported_constructs.length === 0,
        `${block.block_id} model '${resourceId}' has unsupported model constructs`, "model_construct_unsupported");
      const expectedParent = index + 1 < chain.length ? chain[index + 1] : null;
      invariant((model.parent_model_id ?? null) === expectedParent,
        `${block.block_id} model '${resourceId}' parent edge differs from closure chain`);
      const sourcePin = pins.get(resourceId);
      invariant(sourcePin, `${block.block_id} model '${resourceId}' has no source BLAKE3 pin`, "model_pin_missing");
      requireDigest(sourcePin.blake3, `${block.block_id} model pin ${resourceId}.blake3`);
      resources.set(resourceId, {
        resource_id: resourceId,
        blake3: sourcePin.blake3,
        parent_resource_id: expectedParent
      });
    }
  }
  invariant(resources.size <= MAX_MODEL_RESOURCES,
    `${block.block_id} requires ${resources.size} model resources, exceeding W16 cap ${MAX_MODEL_RESOURCES}`);
  return [...resources.values()].sort((a, b) => a.resource_id.localeCompare(b.resource_id));
}

function buildVariants(block) {
  const variants = (block.model_applications ?? []).map(application => {
    const transform = application.application ?? {};
    const x = transform.x ?? 0;
    const y = transform.y ?? 0;
    const weight = transform.weight ?? 1;
    invariant(Number.isInteger(x) && x >= 0 && x <= 360 && x % 90 === 0,
      `${block.block_id} model X rotation is invalid`);
    invariant(Number.isInteger(y) && y >= 0 && y <= 360 && y % 90 === 0,
      `${block.block_id} model Y rotation is invalid`);
    invariant(Number.isInteger(weight) && weight > 0, `${block.block_id} model application weight is invalid`);
    invariant(transform.model === application.model_id, `${block.block_id} model application ID differs from its parsed root`);
    return {
      selector: parseSelector(application.selector),
      model_resource_id: application.model_id,
      weight,
      transform: {
        x_rotation_degrees: x,
        y_rotation_degrees: y,
        mirror_u: false,
        uv_lock: transform.uvlock ?? false
      }
    };
  });
  variants.sort((a, b) => {
    const left = JSON.stringify(a.selector);
    const right = JSON.stringify(b.selector);
    return left.localeCompare(right) || a.model_resource_id.localeCompare(b.model_resource_id) || a.weight - b.weight;
  });
  return variants;
}

function buildProfile({profile, family, canonical, block, sourcePins, materials, assetsRoot, assetCheck, globalAssetOwners, modelById}) {
  const id = profile.block_id;
  invariant(profile.owner_visual_approval === "approved", `${id} has no owner visual approval`, "owner_visual_approval_missing");
  invariant(family && family.canonical_source === block.canonical_source && family.closure_status === block.closure_status,
    `${id} source closure does not match its configured family`);
  invariant(canonical.status === "unresolved", `${id} is not Unresolved and cannot be previewed`, "canonical_status_ineligible");
  invariant(canonical.definition == null, `${id} already has a canonical definition and is not eligible for this preview path`);
  invariant(profile.render_class === family.render_class && RENDER_CLASSES.has(profile.render_class),
    `${id} render class does not match its source family`);
  invariant(block.closure_status === "complete" && (block.blockers ?? []).length === 0,
    `${id} source blockstate/model closure is incomplete`, "model_closure_incomplete");
  const blockstatePin = uniqueIndex(sourcePins.blockstates, "block_id", "sourcePins.blockstates").get(id);
  invariant(blockstatePin && blockstatePin.resource_id === id,
    `${id} blockstate source pin is absent or mismatched`, "blockstate_pin_missing");
  requireDigest(blockstatePin.blake3, `${id} blockstate BLAKE3 pin`);
  const ownerMaps = validateOwnerMaps(profile, canonical, sourcePins, materials, assetsRoot, assetCheck, globalAssetOwners);
  validateTextureClosure(block, ownerMaps);
  const modelResources = buildModelResources(block, sourcePins, modelById);
  const variants = buildVariants(block);
  return {
    block_id: id,
    status: "unresolved",
    canonical_source: canonical.canonical_source,
    source_behavior_classification: canonical.source_behavior?.classification,
    source_class_name: canonical.source_behavior?.source_class_name,
    render_class: profile.render_class,
    blockstate: { resource_id: blockstatePin.resource_id, blake3: blockstatePin.blake3 },
    variants,
    model_resources: modelResources,
    owner_material: { material_handle: profile.owner_material.material_handle, maps: ownerMaps }
  };
}

function makeBlockers(items) {
  return items.sort((a, b) => a.code.localeCompare(b.code) || a.message.localeCompare(b.message));
}

function preserveSourceClosureDiagnostics(blockers, blockId, block) {
  for (const sourceBlocker of block?.blockers ?? []) {
    const normalized = stableValue(sourceBlocker);
    blockers.push({
      code: "source_closure_blocker",
      message: `${blockId} source closure blocker: ${JSON.stringify(normalized)}`,
      source_blocker: normalized
    });
  }

  const categories = [
    ["missing_resources", "source_missing_resource"],
    ["parent_cycles", "source_parent_cycle"],
    ["texture_variable_errors", "source_texture_variable_error"],
    ["unsupported_constructs", "source_unsupported_construct"]
  ];
  for (const [category, code] of categories) {
    const diagnostics = block?.diagnostics?.[category];
    if (!Array.isArray(diagnostics)) continue;
    for (const detail of diagnostics) {
      const normalized = stableValue(detail);
      const sourceDiagnostic = { category, detail: normalized };
      blockers.push({
        code,
        message: `${blockId} source ${category} diagnostic: ${JSON.stringify(normalized)}`,
        source_diagnostic: sourceDiagnostic
      });
    }
  }
}

export function buildPreviewData({
  catalogue,
  catalogueBytes,
  sourcePins,
  materials,
  archetypes,
  closure,
  assetsRoot = resolve(ROOT, "assets"),
  assetCheck = defaultAssetCheck
}) {
  invariant(Buffer.isBuffer(catalogueBytes), "catalogueBytes must be the exact canonical catalogue bytes");
  verifyHeader({ catalogue, catalogueBytes, sourcePins, closure });
  const { byId, closureRows, statuses } = verifyCatalogueAndIndex(catalogue, closure);
  invariant(archetypes.schema_version === 2, "preview archetypes schema_version must be 2");
  invariant(archetypes.policy?.preview_only === true && archetypes.policy?.admission_effect === "none",
    "preview archetype policy must remain non-admissive");
  invariant(archetypes.policy?.vanilla_texture_usage === OWNER_TEXTURE_POLICY,
    "preview archetype vanilla texture policy must remain reference-only");
  const families = uniqueIndex(archetypes.families, "id", "archetypes.families");
  const profiles = uniqueIndex(archetypes.profiles, "block_id", "archetypes.profiles");
  invariant(profiles.size === MAX_PREVIEW_ENTRIES, `exactly ${MAX_PREVIEW_ENTRIES} owner-approved preview profiles are expected`);
  const expectedProfileIds = ["minecraft:oak_log", "minecraft:oak_planks", "minecraft:sponge"];
  invariant(expectedProfileIds.every(id => profiles.has(id)) && [...profiles.keys()].every(id => expectedProfileIds.includes(id)),
    "preview profile allowlist differs from Oak Log, Oak Planks and Sponge");
  const modelById = uniqueIndex(closure.models, "model_id", "closure.models");
  const sourceCounts = {
    catalogue: catalogue.entries.length,
    indexed: closureRows.size,
    outside_index: catalogue.entries.length - closureRows.size,
    complete: [...closureRows.values()].filter(row => row.closure_status === "complete").length,
    incomplete: [...closureRows.values()].filter(row => row.closure_status === "incomplete").length
  };
  const diagnosticsRows = [];
  const manifestEntries = [];
  const globalAssetOwners = new Map();

  for (const canonical of [...catalogue.entries].sort((a, b) => a.block_id.localeCompare(b.block_id))) {
    const id = canonical.block_id;
    const block = closureRows.get(id);
    const profile = profiles.get(id);
    const blockers = [];
    if (canonical.status !== "unresolved") {
      blockers.push({ code: "canonical_status_ineligible", message: `canonical status is ${canonical.status}` });
    }
    if (!block) {
      blockers.push({ code: "closure_out_of_index_scope", message: `canonical source '${canonical.canonical_source}' is outside the pinned Minecraft model closure index` });
    } else {
      if (block.closure_status !== "complete" || (block.blockers ?? []).length > 0) {
        blockers.push({ code: "model_closure_incomplete", message: `source closure is ${block.closure_status} with ${(block.blockers ?? []).length} reported blockers` });
      }
      preserveSourceClosureDiagnostics(blockers, id, block);
    }
    if (!profile) {
      blockers.push({ code: "owner_visual_approval_missing", message: "no current owner visual-source approval profile exists for this identity" });
    } else if (block && block.closure_status === "complete" && canonical.status === "unresolved") {
      const ownerCheckpoint = new Map(globalAssetOwners);
      try {
        const family = families.get(profile.family_id);
        const entry = buildProfile({
          profile, family, canonical, block, sourcePins, materials, assetsRoot, assetCheck,
          globalAssetOwners, modelById
        });
        manifestEntries.push(entry);
      } catch (error) {
        globalAssetOwners.clear();
        for (const [assetPath, ownerId] of ownerCheckpoint) globalAssetOwners.set(assetPath, ownerId);
        blockers.push({ code: error.code ?? "preview_profile_invalid", message: error.message });
      }
    }
    const deduped = new Map(blockers.map(item => [`${item.code}\0${item.message}`, item]));
    const finalBlockers = makeBlockers([...deduped.values()]);
    diagnosticsRows.push({
      block_id: id,
      canonical_status: canonical.status,
      canonical_source: canonical.canonical_source,
      model_index_covered: Boolean(block),
      closure_status: block?.closure_status ?? "out_of_index_scope",
      owner_visual_approval: profile?.owner_visual_approval ?? "not_approved",
      preview_eligibility: finalBlockers.length === 0 && manifestEntries.some(entry => entry.block_id === id) ? "preview_ready" : "blocked",
      owner_map_integrity: profile ? "source_pin_and_path_checked; BLAKE3 bytes are reverified by the W16 Rust loader" : "not_applicable",
      blockers: finalBlockers
    });
  }

  manifestEntries.sort((a, b) => a.block_id.localeCompare(b.block_id));
  invariant(manifestEntries.length <= MAX_PREVIEW_ENTRIES, "manifest exceeds W16 maximum preview entries");

  const manifest = {
    schema_version: 1,
    target: {
      minecraft_version: catalogue.target.minecraft_version,
      client_jar_sha1: catalogue.target.client_jar_sha1,
      client_jar_sha256: catalogue.target.client_jar_sha256,
      prismarine_blocks_sha256: sourcePins.target.prismarine_blocks_sha256,
      source_archive_sha256: catalogue.source_archive_sha256
    },
    policy: {
      preview_only: true,
      admission_effect: "none",
      contexts: [...CONTEXTS]
    },
    entries: manifestEntries
  };
  const diagnosticDocument = {
    schema_version: 1,
    source: {
      closure_format: closure.format,
      closure_format_version: closure.format_version,
      canonical_source_filter: closure.canonical_source_filter,
      catalogue_git_blob_sha1: closure.provenance.catalogue.git_blob_sha1,
      client_jar_sha256: closure.provenance.client_jar.sha256,
      vanilla_texture_usage_policy: closure.vanilla_texture_usage_policy,
      owner_map_byte_integrity: "BLAKE3 is recomputed by the W16 Rust loader before preview loading"
    },
    coverage: {
      ...sourceCounts,
      preview_profiles_approved: profiles.size,
      preview_profiles_expected: expectedProfileIds.length,
      preview_profiles_emitted: manifestEntries.length,
      canonical_status_counts: statuses
    },
    rows: diagnosticsRows
  };
  invariant(diagnosticsRows.length === EXPECTED_CATALOGUE_ROWS, "diagnostics must contain all 995 canonical rows");
  invariant(new Set(diagnosticsRows.map(row => row.block_id)).size === EXPECTED_CATALOGUE_ROWS,
    "diagnostics contain duplicate canonical IDs");
  return { manifest, diagnostics: diagnosticDocument };
}

function readJson(path, label) {
  const bytes = readFileSync(path);
  const text = bytes.toString("utf8");
  invariant(!text.startsWith("version https://git-lfs.github.com/spec/v1"), `${label} is an unresolved Git LFS pointer`);
  try {
    return { value: JSON.parse(text), bytes };
  } catch (error) {
    fail(`${label} is not valid JSON: ${error.message}`, "json_parse_error");
  }
}

function resolveOutput(root, relativePath, label) {
  invariant(typeof relativePath === "string" && relativePath.length > 0 && !isAbsolute(relativePath),
    `${label} must be a relative path`);
  const result = resolve(root, relativePath);
  const rel = relative(root, result);
  invariant(rel && !rel.startsWith("..") && !isAbsolute(rel), `${label} escapes project root`);
  return result;
}

function writeAtomic(path, content) {
  mkdirSync(dirname(path), { recursive: true });
  const temporary = `${path}.tmp-${process.pid}`;
  writeFileSync(temporary, content, { flag: "wx" });
  renameSync(temporary, path);
}

function parseArguments(argv) {
  const options = {
    root: ROOT,
    closureIndex: DEFAULT_CLOSURE,
    manifestOutput: DEFAULT_MANIFEST,
    diagnosticsOutput: DEFAULT_DIAGNOSTICS,
    check: false
  };
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    if (arg === "--check") { options.check = true; continue; }
    const key = ({
      "--project-root": "root",
      "--closure-index": "closureIndex",
      "--manifest-output": "manifestOutput",
      "--diagnostics-output": "diagnosticsOutput"
    })[arg];
    if (!key || !argv[index + 1] || argv[index + 1].startsWith("--")) {
      fail(`unknown or incomplete argument '${arg}'`, "cli_argument_error");
    }
    options[key] = argv[++index];
  }
  return options;
}

function main(argv) {
  const options = parseArguments(argv);
  const root = realpathSync(resolve(options.root));
  const cataloguePath = resolveOutput(root, "data/voxel_block_catalogue.json", "catalogue path");
  const sourcePinPath = resolveOutput(root, "data/voxel_blockstate_sources.json", "source pin path");
  const materialPath = resolveOutput(root, "data/blocks.json", "material path");
  const archetypePath = resolveOutput(root, "data/voxel_block_preview_archetypes.json", "archetype path");
  const closurePath = resolveOutput(root, options.closureIndex, "closure index path");
  const manifestPath = resolveOutput(root, options.manifestOutput, "manifest output path");
  const diagnosticsPath = resolveOutput(root, options.diagnosticsOutput, "diagnostics output path");
  invariant(manifestPath !== cataloguePath && manifestPath !== sourcePinPath && manifestPath !== materialPath
    && manifestPath !== archetypePath && manifestPath !== closurePath,
    "manifest output path must not overwrite an input");
  invariant(diagnosticsPath !== manifestPath && diagnosticsPath !== cataloguePath && diagnosticsPath !== sourcePinPath
    && diagnosticsPath !== materialPath && diagnosticsPath !== archetypePath && diagnosticsPath !== closurePath,
    "diagnostics output path must not overwrite an input or manifest");

  const catalogue = readJson(cataloguePath, "canonical catalogue");
  const sourcePins = readJson(sourcePinPath, "source pin manifest");
  const materials = readJson(materialPath, "project material configuration");
  const archetypes = readJson(archetypePath, "preview archetypes");
  const closure = readJson(closurePath, "Minecraft model closure index");
  const result = buildPreviewData({
    catalogue: catalogue.value,
    catalogueBytes: catalogue.bytes,
    sourcePins: sourcePins.value,
    materials: materials.value,
    archetypes: archetypes.value,
    closure: closure.value,
    assetsRoot: resolveOutput(root, "assets", "assets root")
  });
  const manifestBytes = serializeJson(result.manifest);
  const diagnosticBytes = serializeJson(result.diagnostics);
  if (options.check) {
    invariant(existsSync(manifestPath), `manifest does not exist for --check: ${manifestPath}`);
    const committed = readFileSync(manifestPath, "utf8");
    invariant(committed === manifestBytes, "committed render preview manifest differs from deterministic source builder output", "manifest_drift");
  } else {
    writeAtomic(manifestPath, manifestBytes);
  }
  writeAtomic(diagnosticsPath, diagnosticBytes);
  process.stdout.write(`render preview builder: ${result.manifest.entries.length} profiles; ${result.diagnostics.rows.length} canonical diagnostics rows; ${options.check ? "manifest check passed" : "manifest written"}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`render preview builder failed [${error.code ?? "error"}]: ${error.message}\n`);
    process.exitCode = 1;
  }
}
