#!/usr/bin/env node
/**
 * Read-only Miejojo block-pack audit against Minecraft 1.19.2.
 * Writes only to target/ (ignored by Git); never extracts or mutates either archive.
 * Every ZIP member, including directory markers, receives one primary disposition.
 */
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import zlib from "node:zlib";
import { pathToFileURL } from "node:url";

export const DISPOSITIONS = Object.freeze([
  "mapped_canonical_block_or_dependency",
  "reused_verified_project_asset",
  "non_block_asset",
  "unresolved_or_missing_dependency",
  "incompatible_with_target_version",
]);

const TARGET_VERSION = "1.19.2";
const EOCD = 0x06054b50;
const CENTRAL = 0x02014b50;
const LOCAL = 0x04034b50;

function readAt(fd, size, offset) {
  const buffer = Buffer.alloc(size);
  const read = fs.readSync(fd, buffer, 0, size, offset);
  if (read !== size) throw new Error("Short ZIP read at " + offset + ": " + read + "/" + size);
  return buffer;
}

export function readZipDirectory(filePath) {
  const fd = fs.openSync(filePath, "r");
  try {
    const fileSize = fs.fstatSync(fd).size;
    const tailSize = Math.min(fileSize, 22 + 0xffff);
    const tail = readAt(fd, tailSize, fileSize - tailSize);
    let eocdOffset = -1;
    for (let i = tail.length - 22; i >= 0; i--) {
      if (tail.readUInt32LE(i) === EOCD) { eocdOffset = i; break; }
    }
    if (eocdOffset < 0) throw new Error(filePath + ": ZIP end-of-central-directory not found");
    const totalEntries = tail.readUInt16LE(eocdOffset + 10);
    const centralSize = tail.readUInt32LE(eocdOffset + 12);
    const centralOffset = tail.readUInt32LE(eocdOffset + 16);
    if (totalEntries === 0xffff || centralSize === 0xffffffff || centralOffset === 0xffffffff) {
      throw new Error(filePath + ": ZIP64 archive is not supported by this audit tool");
    }
    const central = readAt(fd, centralSize, centralOffset);
    const entries = [];
    let cursor = 0;
    for (let index = 0; index < totalEntries; index++) {
      if (central.readUInt32LE(cursor) !== CENTRAL) {
        throw new Error(filePath + ": malformed central-directory entry " + index);
      }
      const flags = central.readUInt16LE(cursor + 8);
      const method = central.readUInt16LE(cursor + 10);
      const crc = central.readUInt32LE(cursor + 16);
      const compressedSize = central.readUInt32LE(cursor + 20);
      const byteSize = central.readUInt32LE(cursor + 24);
      const nameLength = central.readUInt16LE(cursor + 28);
      const extraLength = central.readUInt16LE(cursor + 30);
      const commentLength = central.readUInt16LE(cursor + 32);
      const externalAttributes = central.readUInt32LE(cursor + 38);
      const localOffset = central.readUInt32LE(cursor + 42);
      const name = central.subarray(cursor + 46, cursor + 46 + nameLength).toString("utf8");
      const isDirectory = name.endsWith("/") || ((externalAttributes >>> 16) & 0xf000) === 0x4000;
      entries.push({ name, isDirectory, flags, method, crc, compressedSize, byteSize, localOffset });
      cursor += 46 + nameLength + extraLength + commentLength;
    }
    if (cursor > central.length) throw new Error(filePath + ": central-directory bounds overflow");
    return { fd, fileSize, entries };
  } catch (error) {
    fs.closeSync(fd);
    throw error;
  }
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

export function readZipEntry(index, entry) {
  if (entry.isDirectory) return Buffer.alloc(0);
  const header = readAt(index.fd, 30, entry.localOffset);
  if (header.readUInt32LE(0) !== LOCAL) throw new Error(entry.name + ": malformed local ZIP header");
  const nameLength = header.readUInt16LE(26);
  const extraLength = header.readUInt16LE(28);
  const dataOffset = entry.localOffset + 30 + nameLength + extraLength;
  const compressed = readAt(index.fd, entry.compressedSize, dataOffset);
  let data;
  if (entry.method === 0) data = compressed;
  else if (entry.method === 8) data = zlib.inflateRawSync(compressed);
  else throw new Error(entry.name + ": unsupported ZIP compression method " + entry.method);
  if (data.length !== entry.byteSize) {
    throw new Error(entry.name + ": expanded size differs from central-directory size");
  }
  if (crc32(data) !== entry.crc) throw new Error(entry.name + ": CRC32 mismatch");
  return data;
}

function sha256Buffer(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function sha256File(filePath) {
  return new Promise((resolve, reject) => {
    const hash = crypto.createHash("sha256");
    const stream = fs.createReadStream(filePath);
    stream.on("data", chunk => hash.update(chunk));
    stream.on("error", reject);
    stream.on("end", () => resolve(hash.digest("hex")));
  });
}

function parseJson(buffer, label) {
  try { return JSON.parse(buffer.toString("utf8").replace(/^\uFEFF/, "")); }
  catch (error) { throw new Error(label + ": invalid JSON: " + error.message); }
}

export function modelAssetCategory(archivePath) {
  if (typeof archivePath !== "string") throw new TypeError("Model archive path must be a string");
  if (archivePath.startsWith("assets/models/block/")) return "block_model";
  if (archivePath.startsWith("assets/models/item/")) return "item_model";
  return "other_model";
}

export function resolveAnimationSidecarTarget(sidecarPath, sourceArchivePaths, vanillaTexturePaths) {
  const suffix = ".mcmeta";
  if (typeof sidecarPath !== "string" || !sidecarPath.endsWith(suffix)) {
    throw new Error("Animation sidecar path must end in .mcmeta");
  }
  const sourceTexturePath = sidecarPath.slice(0, -suffix.length);
  if (sourceArchivePaths.has(sourceTexturePath)) {
    return {
      status: "source_pack_texture",
      texture_path: sourceTexturePath,
      provenance: "supplied_texture_source",
    };
  }
  const vanillaTexturePath = sourceTexturePath.replace(/^assets\/textures\//, "assets/minecraft/textures/");
  if (vanillaTexturePaths.has(vanillaTexturePath)) {
    return {
      status: "pinned_minecraft_texture",
      texture_path: vanillaTexturePath,
      provenance: "minecraft_1_19_2_target",
    };
  }
  return {
    status: "missing_texture",
    texture_path: null,
    provenance: null,
  };
}
export function namespacedId(value) {
  const index = value.indexOf(":");
  return index < 0 ? ["minecraft", value] : [value.slice(0, index), value.slice(index + 1)];
}

export function parseVariantCondition(value) {
  const result = {};
  if (!value) return result;
  for (const item of value.split(",")) {
    const separator = item.indexOf("=");
    if (separator <= 0) throw new Error("Invalid blockstate variant condition: " + value);
    const key = item.slice(0, separator);
    if (Object.hasOwn(result, key)) throw new Error("Duplicate variant property " + key);
    result[key] = item.slice(separator + 1).split("|");
  }
  return result;
}

export function* walkConditionValues(condition) {
  if (Array.isArray(condition)) {
    for (const child of condition) yield* walkConditionValues(child);
  } else if (condition && typeof condition === "object") {
    for (const [key, value] of Object.entries(condition)) {
      if (key === "OR" || key === "AND") yield* walkConditionValues(value);
      else for (const item of (Array.isArray(value) ? value : String(value).split("|"))) {
        yield [key, String(item)];
      }
    }
  }
}

export function* modelApplications(blockstate) {
  for (const [condition, application] of Object.entries(blockstate.variants ?? {})) {
    for (const app of (Array.isArray(application) ? application : [application])) {
      if (app && typeof app.model === "string") yield [parseVariantCondition(condition), app];
    }
  }
  for (const part of (blockstate.multipart ?? [])) {
    for (const app of (Array.isArray(part.apply) ? part.apply : [part.apply])) {
      if (app && typeof app.model === "string") yield [part.when ?? {}, app];
    }
  }
}

export function pngMetadata(data) {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  if (data.length < 33 || !data.subarray(0, 8).equals(signature) || data.toString("ascii", 12, 16) !== "IHDR") {
    return { valid_png: false, error: "missing PNG signature or initial IHDR" };
  }
  const width = data.readUInt32BE(16);
  const height = data.readUInt32BE(20);
  const bitDepth = data[24];
  const colorType = data[25];
  let hasTransparencyChunk = false;
  let cursor = 8;
  while (cursor + 12 <= data.length) {
    const length = data.readUInt32BE(cursor);
    const kind = data.toString("ascii", cursor + 4, cursor + 8);
    const end = cursor + 12 + length;
    if (end > data.length) break;
    if (kind === "tRNS") hasTransparencyChunk = true;
    if (kind === "IEND") break;
    cursor = end;
  }
  return {
    valid_png: width > 0 && height > 0,
    width,
    height,
    bit_depth: bitDepth,
    color_type: colorType,
    pixel_format: ({ 0: "grayscale", 2: "rgb", 3: "indexed", 4: "grayscale_alpha", 6: "rgba" })[colorType] ?? ("unknown_" + colorType),
    has_alpha_channel: colorType === 4 || colorType === 6,
    has_trns_chunk: hasTransparencyChunk,
    interlace_method: data[28],
    compression_method: data[26],
    filter_method: data[27],
  };
}

function modelResourceKey(value) {
  const pair = namespacedId(value);
  return pair[0] === "minecraft" ? pair[1] : pair[0] + ":" + pair[1];
}

function legacyTexturePath(canonicalPath) {
  return canonicalPath.replace(/^assets\/minecraft\/textures\//, "assets/textures/");
}

export function findModelResourceCandidates(modelId, sourceModels, vanillaModels) {
  const requested = modelResourceKey(modelId);
  const separator = requested.indexOf(":");
  const namespace = separator < 0 ? "minecraft" : requested.slice(0, separator);
  const resourcePath = separator < 0 ? requested : requested.slice(separator + 1);
  const basename = resourcePath.split("/").at(-1);
  if (!basename) return [];
  const candidates = new Map();
  const collect = (models, provenance) => {
    for (const rawId of models.keys()) {
      const candidate = modelResourceKey(rawId);
      const candidateSeparator = candidate.indexOf(":");
      const candidateNamespace = candidateSeparator < 0 ? "minecraft" : candidate.slice(0, candidateSeparator);
      const candidatePath = candidateSeparator < 0 ? candidate : candidate.slice(candidateSeparator + 1);
      if (candidateNamespace !== namespace || candidatePath === resourcePath ||
          candidatePath.split("/").at(-1) !== basename) continue;
      const record = candidates.get(candidate) ?? {
        candidate_model_id: candidate,
        candidate_namespace: candidateNamespace,
        candidate_resource_path: candidatePath,
        provenance: [],
        confidence: "basename_path_candidate_not_resolved",
        status: "candidate_only_not_resolved",
      };
      if (!record.provenance.includes(provenance)) record.provenance.push(provenance);
      candidates.set(candidate, record);
    }
  };
  collect(sourceModels, "supplied_texture_source");
  collect(vanillaModels, "minecraft_1_19_2_target");
  return [...candidates.values()]
    .map((candidate) => ({ ...candidate, provenance: candidate.provenance.sort() }))
    .sort((a, b) =>
      a.candidate_resource_path.split("/").length - b.candidate_resource_path.split("/").length ||
      a.candidate_model_id.localeCompare(b.candidate_model_id)
    );
}
export function classifyMissingTextureErrors(errors, textures, faces, elements) {
  const rawErrors = [...new Set(errors ?? [])].sort();
  const blockingErrors = [];
  const diagnostics = [];
  const textureErrors = rawErrors.filter((error) => error.startsWith("missing texture variable #"));
  const resolvesToMissing = (alias) => {
    let name = alias;
    const visited = new Set();
    while (name && !visited.has(name)) {
      visited.add(name);
      if (!Object.hasOwn(textures ?? {}, name)) return name;
      const value = textures[name];
      if (typeof value !== "string") return name;
      if (value.startsWith("#")) name = value.slice(1);
      else return null;
    }
    return null;
  };
  const missingParticleTarget = textures?.particle ? resolvesToMissing("particle") : null;
  for (const error of rawErrors) {
    if (!error.startsWith("missing texture variable #")) {
      blockingErrors.push(error);
      continue;
    }
    const match = /^missing texture variable #([^ ]+) in (.+)$/.exec(error);
    if (!match) {
      blockingErrors.push(error);
      continue;
    }
    const missingName = match[1];
    const references = [];
    for (const face of faces ?? []) {
      const token = String(face.texture_token ?? "");
      if (!token.startsWith("#")) continue;
      let name = token.slice(1);
      const visited = new Set();
      let resolvedMissing = null;
      while (name && !visited.has(name)) {
        visited.add(name);
        if (!Object.hasOwn(textures ?? {}, name)) {
          resolvedMissing = name;
          break;
        }
        const value = textures[name];
        if (typeof value !== "string") {
          resolvedMissing = name;
          break;
        }
        if (value.startsWith("#")) name = value.slice(1);
        else break;
      }
      if (resolvedMissing !== missingName) continue;
      const element = elements?.[face.element_index];
      const from = element?.from;
      const to = element?.to;
      let geometryArea = null;
      if (Array.isArray(from) && Array.isArray(to) && from.length === 3 && to.length === 3) {
        const dx = Math.abs(Number(to[0]) - Number(from[0]));
        const dy = Math.abs(Number(to[1]) - Number(from[1]));
        const dz = Math.abs(Number(to[2]) - Number(from[2]));
        const areas = { north: dx * dy, south: dx * dy, east: dy * dz, west: dy * dz, up: dx * dz, down: dx * dz };
        geometryArea = areas[face.face] ?? null;
      }
      const uv = face.uv;
      const uvArea = Array.isArray(uv) && uv.length === 4
        ? Math.abs((Number(uv[2]) - Number(uv[0])) * (Number(uv[3]) - Number(uv[1])))
        : null;
      references.push({
        element_index: face.element_index,
        face: face.face,
        texture_token: token,
        geometry_area: geometryArea,
        geometry_status: geometryArea === null ? "unknown" : geometryArea <= 1e-8 ? "degenerate" : "non_degenerate",
        uv_area: uvArea,
        uv_status: uvArea === null ? "default_or_unspecified_uv" : uvArea <= 1e-8 ? "degenerate_uv" : "non_degenerate_uv",
      });
    }
    if (references.length === 0) {
      diagnostics.push({
        kind: missingName === "particle" || missingParticleTarget === missingName ? "unresolved_auxiliary_particle_texture_variable" : "unused_missing_texture_variable",
        missing_variable: missingName,
        model_id: match[2],
        references: [],
        blocks_geometry_rendering: false,
      });
    } else if (references.some((reference) => reference.geometry_status !== "degenerate")) {
      blockingErrors.push(error);
      diagnostics.push({
        kind: "missing_texture_on_renderable_or_unverified_face",
        missing_variable: missingName,
        model_id: match[2],
        references,
        blocks_geometry_rendering: true,
      });
    } else {
      diagnostics.push({
        kind: "missing_texture_on_geometry_degenerate_face_placeholder",
        missing_variable: missingName,
        model_id: match[2],
        references,
        blocks_geometry_rendering: false,
      });
    }
  }
  const uniqueBlocking = [...new Set(blockingErrors)].sort();
  return {
    raw_errors: rawErrors,
    errors: uniqueBlocking,
    blocking_errors: uniqueBlocking,
    non_blocking_texture_diagnostics: diagnostics,
    missing_texture_variable_error_count: textureErrors.length,
    missing_texture_variable_blocking_count: uniqueBlocking.filter((error) => error.startsWith("missing texture variable #")).length,
    missing_texture_variable_non_blocking_count: diagnostics.length,
  };
}
export class ModelResolver {
  constructor(sourceModels, vanillaModels, sourceModelParseErrors = new Map()) {
    this.sourceModels = sourceModels;
    this.vanillaModels = vanillaModels;
    this.sourceModelParseErrors = sourceModelParseErrors;
    this.effectiveCache = new Map();
    this.cache = new Map();
  }

  loadEffective(modelId, stack = []) {
    const key = modelResourceKey(modelId);
    if (stack.includes(key)) return {
      effective: null,
      errors: ["parent cycle: " + [...stack, key].join(" -> ")],
      source: null,
    };
    if (this.effectiveCache.has(key)) return this.effectiveCache.get(key);
    if (this.sourceModelParseErrors.has(key)) {
      const result = {
        effective: null,
        errors: ["malformed source model " + key + ": " + this.sourceModelParseErrors.get(key)],
        source: "source_pack",
      };
      this.effectiveCache.set(key, result);
      return result;
    }
    const raw = this.sourceModels.get(key) ?? (key.indexOf(":") < 0 ? this.vanillaModels.get(key) : undefined);
    const source = this.sourceModels.has(key) ? "source_pack" : "minecraft_1.19.2";
    if (!raw) {
      const builtinModelKinds = {
        "builtin/generated": "minecraft_1_19_2_model_loader_builtin_generated_item",
        "builtin/entity": "minecraft_1_19_2_model_loader_builtin_entity",
      };
      const builtinKind = builtinModelKinds[key];
      if (builtinKind) {
        const result = {
          effective: {
            texture_variables: {},
            display_transforms: {},
            effective_elements: [],
            parent: null,
            parent_chain: [key],
            source_chain: ["minecraft_1.19.2_builtin"],
            ambient_occlusion: false,
            gui_light: "side",
            builtin_model_kind: builtinKind,
            builtin_model_geometry_status: "engine_generated_special_model_not_a_json_model_resource",
          },
          errors: [],
          source: "minecraft_1.19.2_builtin",
        };
        this.effectiveCache.set(key, result);
        return result;
      }
      const result = {
        effective: null,
        errors: ["missing model dependency " + key],
        source: null,
        missing_model_candidates: findModelResourceCandidates(key, this.sourceModels, this.vanillaModels),
      };
      this.effectiveCache.set(key, result);
      return result;
    }

    const errors = [];
    const missingModelCandidates = [];
    let parent = null;
    if (raw.parent) {
      const loaded = this.loadEffective(raw.parent, [...stack, key]);
      parent = loaded.effective;
      errors.push(...loaded.errors);
      missingModelCandidates.push(...(loaded.missing_model_candidates ?? []));
    }
    // Merge raw expressions first: parents such as cube_all expect child variables to resolve #all.
    const textures = { ...(parent?.texture_variables ?? {}), ...(raw.textures ?? {}) };
    const display = { ...(parent?.display_transforms ?? {}), ...(raw.display ?? {}) };
    const elements = raw.elements ?? parent?.effective_elements ?? [];
    const effective = {
      texture_variables: textures,
      display_transforms: display,
      effective_elements: elements,
      parent: raw.parent ?? null,
      parent_chain: [...(parent?.parent_chain ?? []), key],
      source_chain: [...(parent?.source_chain ?? []), source],
      ambient_occlusion: raw.ambientocclusion ?? parent?.ambient_occlusion ?? null,
      gui_light: raw.gui_light ?? parent?.gui_light ?? null,
    };
    const result = { effective, errors: [...new Set(errors)].sort(), source, missing_model_candidates: missingModelCandidates };
    this.effectiveCache.set(key, result);
    return result;
  }

  resolve(modelId) {
    const key = modelResourceKey(modelId);
    if (this.cache.has(key)) return this.cache.get(key);
    const loaded = this.loadEffective(key);
    const errors = [...loaded.errors];
    const effective = loaded.effective;
    if (!effective) {
      const result = {
        model_id: key, source: null, parent: null, parent_chain: [key],
        texture_variables: {}, resolved_texture_variables: {}, texture_paths: [],
        faces: [], effective_elements: [], element_count: 0, element_rotations: [],
        display_transforms: {}, ambient_occlusion: null, gui_light: null, raw_errors: errors, errors, blocking_errors: errors, non_blocking_texture_diagnostics: [],
        missing_model_candidates: loaded.missing_model_candidates ?? [],
      };
      this.cache.set(key, result);
      return result;
    }

    const textures = effective.texture_variables;
    const resolveVariable = (name, variableStack = []) => {
      if (variableStack.includes(name)) {
        errors.push("texture-variable cycle in " + key + ": " + [...variableStack, name].join(" -> "));
        return null;
      }
      const value = textures[name];
      if (value === undefined) {
        errors.push("missing texture variable #" + name + " in " + key);
        return null;
      }
      return value.startsWith("#") ? resolveVariable(value.slice(1), [...variableStack, name]) : value;
    };
    const resolvedVariables = Object.fromEntries(
      Object.keys(textures).sort().map(name => [name, resolveVariable(name)])
    );
    const texturePaths = new Set();
    const texturePathFor = value => {
      const pair = namespacedId(value);
      return "assets/" + pair[0] + "/textures/" + pair[1].replace(/^textures\//, "") + ".png";
    };
    for (const value of Object.values(resolvedVariables)) {
      if (value) texturePaths.add(texturePathFor(value));
    }

    const faces = [];
    for (const [elementIndex, element] of effective.effective_elements.entries()) {
      for (const [faceName, face] of Object.entries(element.faces ?? {})) {
        const token = String(face.texture ?? "");
        const resolved = token.startsWith("#") ? resolveVariable(token.slice(1)) : token;
        const archivePath = resolved ? texturePathFor(resolved) : null;
        if (archivePath) texturePaths.add(archivePath);
        faces.push({
          element_index: elementIndex,
          face: faceName,
          texture_token: token,
          resolved_texture: resolved,
          texture_archive_path: archivePath,
          uv: face.uv ?? null,
          rotation: face.rotation ?? 0,
          cullface: face.cullface ?? null,
          tintindex: face.tintindex ?? null,
          element_rotation: element.rotation ?? null,
        });
      }
    }
    const textureDiagnostics = classifyMissingTextureErrors(errors, textures, faces, effective.effective_elements);
    const result = {
      model_id: key,
      source: loaded.source,
      parent: effective.parent,
      parent_chain: effective.parent_chain,
      source_chain: effective.source_chain,
      texture_variables: textures,
      resolved_texture_variables: resolvedVariables,
      texture_paths: [...texturePaths].sort(),
      faces,
      effective_elements: effective.effective_elements,
      element_count: effective.effective_elements.length,
      element_rotations: effective.effective_elements.flatMap((element, index) =>
        element.rotation ? [{ element_index: index, rotation: element.rotation }] : []
      ),
      display_transforms: effective.display_transforms,
      ambient_occlusion: effective.ambient_occlusion,
      gui_light: effective.gui_light,
      builtin_model_kind: effective.builtin_model_kind ?? null,
      builtin_model_geometry_status: effective.builtin_model_geometry_status ?? null,
      missing_model_candidates: loaded.missing_model_candidates ?? [],
      raw_errors: textureDiagnostics.raw_errors,
      errors: textureDiagnostics.blocking_errors,
      blocking_errors: textureDiagnostics.blocking_errors,
      non_blocking_texture_diagnostics: textureDiagnostics.non_blocking_texture_diagnostics,
    };
    this.cache.set(key, result);
    return result;
  }
}

export function decodeDefaultState(block) {
  const states = block?.states ?? [];
  const valueOrders = {};
  let expectedStateCount = 1;
  for (const state of states) {
    const values = state.type === "bool" ? ["true", "false"] : (state.values ?? []).map(String);
    if (values.length === 0) {
      return { status: "unresolved", reason: "property has no enumerable values: " + state.name, properties: {}, value_orders: {} };
    }
    valueOrders[state.name] = values;
    expectedStateCount *= values.length;
  }
  const minStateId = Number(block?.minStateId);
  const maxStateId = Number(block?.maxStateId);
  const defaultState = Number(block?.defaultState);
  if (!Number.isInteger(minStateId) || !Number.isInteger(maxStateId) || !Number.isInteger(defaultState)) {
    return { status: "unresolved", reason: "missing or non-integer state ID bounds/default", properties: {}, value_orders: valueOrders };
  }
  const declaredStateCount = maxStateId - minStateId + 1;
  if (declaredStateCount !== expectedStateCount) {
    return {
      status: "unresolved",
      reason: "property cardinality product " + expectedStateCount + " differs from state ID span " + declaredStateCount,
      properties: {},
      value_orders: valueOrders,
    };
  }
  if (defaultState < minStateId || defaultState > maxStateId) {
    return { status: "unresolved", reason: "default state ID is outside the declared state range", properties: {}, value_orders: valueOrders };
  }
  let offset = defaultState - minStateId;
  const properties = {};
  for (let index = states.length - 1; index >= 0; index--) {
    const state = states[index];
    const values = valueOrders[state.name];
    const valueIndex = offset % values.length;
    offset = Math.floor(offset / values.length);
    properties[state.name] = values[valueIndex];
  }
  if (offset !== 0) {
    return { status: "unresolved", reason: "default state mixed-radix decode left a non-zero remainder", properties: {}, value_orders: valueOrders };
  }
  return {
    status: "decoded",
    reason: null,
    properties,
    value_orders: valueOrders,
    state_count: declaredStateCount,
    default_state_id: defaultState,
  };
}

export function canonicalProperties(block) {
  const decoded = decodeDefaultState(block);
  return Object.fromEntries((block?.states ?? []).map((state, index) => [
    state.name,
    {
      type: state.type ?? null,
      allowed_values: state.type === "bool" ? ["false", "true"] : (state.values ?? []).map(String),
      default_value: decoded.status === "decoded" ? decoded.properties[state.name] ?? null : null,
      default_status: decoded.status,
      state_id_value_order: decoded.value_orders[state.name] ?? [],
      property_index: index,
    },
  ]));
}

export function parseProperties(text) {
  const properties = {};
  const lines = String(text).replace(/^\uFEFF/, "").split(/\r?\n/);
  for (const [index, rawLine] of lines.entries()) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#") || line.startsWith("!")) continue;
    const separator = line.search(/[=:]/);
    if (separator <= 0) {
      throw new Error("Invalid properties entry on line " + (index + 1) + ": " + rawLine);
    }
    const key = line.slice(0, separator).trim();
    const value = line.slice(separator + 1).trim();
    if (!key) throw new Error("Empty properties key on line " + (index + 1));
    if (Object.hasOwn(properties, key)) {
      throw new Error("Duplicate properties key on line " + (index + 1) + ": " + key);
    }
    properties[key] = value;
  }
  return properties;
}

export function expandTileSpec(specification) {
  if (typeof specification !== "string" || !specification.trim()) {
    throw new Error("Connected-texture tiles must be a non-empty numeric tile list");
  }
  const result = [];
  const seen = new Set();
  for (const token of specification.trim().split(/[\s,]+/).filter(Boolean)) {
    let first;
    let last;
    const range = /^(\d+)-(\d+)$/.exec(token);
    if (range) {
      first = Number(range[1]);
      last = Number(range[2]);
    } else if (/^\d+$/.test(token)) {
      first = Number(token);
      last = first;
    } else {
      throw new Error("Unsupported connected-texture tile token: " + token);
    }
    if (!Number.isSafeInteger(first) || !Number.isSafeInteger(last) || first < 0 || last < first) {
      throw new Error("Invalid connected-texture tile range: " + token);
    }
    if (last - first > 4096) throw new Error("Connected-texture tile range is too large: " + token);
    for (let tile = first; tile <= last; tile++) {
      if (seen.has(tile)) throw new Error("Duplicate connected-texture tile index: " + tile);
      seen.add(tile);
      result.push(tile);
    }
  }
  return result;
}
function assertArchiveDispositions(entries) {
  const paths = new Set();
  for (const entry of entries) {
    if (paths.has(entry.archive_path)) throw new Error("Duplicate ZIP member path: " + entry.archive_path);
    paths.add(entry.archive_path);
    if (!DISPOSITIONS.includes(entry.primary_disposition)) {
      throw new Error("Invalid/missing primary disposition for " + entry.archive_path);
    }
  }
  if (paths.size !== entries.length) throw new Error("Archive member accounting is incomplete");
}

export function readJsonMap(index, entries, filter, keyForEntry) {
  const result = new Map();
  for (const entry of entries) {
    if (!filter(entry.name)) continue;
    result.set(keyForEntry(entry.name), parseJson(readZipEntry(index, entry), entry.name));
  }
  return result;
}

export function loadVanillaAssetsFromJar(clientJarPath) {
  const index = readZipDirectory(path.resolve(clientJarPath));
  try {
    const blockstates = readJsonMap(
      index, index.entries,
      name => name.startsWith("assets/minecraft/blockstates/") && name.endsWith(".json"),
      name => name,
    );
    const models = readJsonMap(
      index, index.entries,
      name => /^assets\/minecraft\/models\/.+\.json$/.test(name),
      name => name.slice("assets/minecraft/models/".length, -5),
    );
    return { blockstates, models };
  } finally {
    fs.closeSync(index.fd);
  }
}
export async function audit({ archivePath, projectRoot, vanillaClientPath, prismarinePath }) {
  const archive = path.resolve(archivePath);
  const root = path.resolve(projectRoot);
  const vanillaJar = path.resolve(vanillaClientPath);
  const prismarineFile = path.resolve(prismarinePath);
  const prismarineBytes = fs.readFileSync(prismarineFile);
  const prismarine = JSON.parse(prismarineBytes.toString("utf8"));
  const canonical = new Map(prismarine.map(block => [block.name, block]));

  const vanillaIndex = readZipDirectory(vanillaJar);
  let vanillaBlockstates;
  let vanillaModels;
  let vanillaBlockTexturePaths;
  try {
    vanillaBlockstates = readJsonMap(
      vanillaIndex, vanillaIndex.entries,
      name => name.startsWith("assets/minecraft/blockstates/") && name.endsWith(".json"),
      name => name,
    );
    vanillaModels = readJsonMap(
      vanillaIndex, vanillaIndex.entries,
      name => /^assets\/minecraft\/models\/.+\.json$/.test(name),
      name => name.slice("assets/minecraft/models/".length, -5),
    );
    vanillaBlockTexturePaths = new Set(
      vanillaIndex.entries
        .filter(entry => !entry.isDirectory && /^assets\/minecraft\/textures\/block\/.+\.png$/.test(entry.name))
        .map(entry => entry.name)
    );
  } finally {
    fs.closeSync(vanillaIndex.fd);
  }

  const projectTextures = new Map();
  const projectTextureDir = path.join(root, "assets", "textures", "block");
  if (fs.existsSync(projectTextureDir)) {
    for (const name of fs.readdirSync(projectTextureDir).sort()) {
      if (!name.toLowerCase().endsWith(".png")) continue;
      projectTextures.set(name, sha256Buffer(fs.readFileSync(path.join(projectTextureDir, name))));
    }
  }

  const pack = readZipDirectory(archive);
  const sourceEntries = [];
  const sourceModels = new Map();
  const sourceModelParseErrors = new Map();
  const sourceModelArchivePaths = new Map();
  const sourceBlockstates = new Map();
  const sourceBlockstateParseErrors = new Map();
  const animationMetadata = new Map();
  const animationParseErrors = new Map();
  const connectedTextureMetadata = new Map();
  const connectedTextureParseErrors = new Map();
  const archiveFilePaths = new Set();
  try {
    for (const entry of pack.entries) {
      const data = readZipEntry(pack, entry);
      if (!entry.isDirectory) archiveFilePaths.add(entry.name);
      const hash = entry.isDirectory ? null : sha256Buffer(data);
      const record = {
        archive_path: entry.name,
        byte_size: entry.byteSize,
        compressed_byte_size: entry.compressedSize,
        compression_method: entry.method,
        extension: path.extname(entry.name).toLowerCase(),
        is_directory: entry.isDirectory,
        crc32: entry.crc.toString(16).padStart(8, "0"),
        sha256: hash,
        source_role: entry.isDirectory ? "directory_marker" : "non_block_resource",
        image: null,
      };
      if (!entry.isDirectory && entry.name.toLowerCase().endsWith(".png")) {
        record.source_role = "image";
        record.image = pngMetadata(data);
        if (entry.name.startsWith("assets/optifine/ctm/")) record.image_category = "connected_texture";
        else if (entry.name.startsWith("assets/textures/block/")) record.image_category = "block_texture";
        else if (entry.name.startsWith("assets/textures/item/")) record.image_category = "item_texture";
        else record.image_category = "other_image";
      } else if (!entry.isDirectory && entry.name.startsWith("assets/optifine/ctm/") && entry.name.endsWith(".properties")) {
        record.source_role = "connected_texture_definition";
        try {
          connectedTextureMetadata.set(entry.name, parseProperties(data.toString("utf8")));
        } catch (error) {
          record.parse_error = entry.name + ": " + error.message;
          connectedTextureParseErrors.set(entry.name, error.message);
        }
      } else if (!entry.isDirectory && entry.name.endsWith(".mcmeta")) {
        record.source_role = "animation_metadata";
        try {
          animationMetadata.set(entry.name, parseJson(data, entry.name));
        } catch (error) {
          record.parse_error = error.message;
          animationParseErrors.set(entry.name, error.message);
        }
      } else if (!entry.isDirectory && /^assets\/blockstates\/.+\.json$/.test(entry.name)) {
        record.source_role = "blockstate_definition";
        const blockId = path.basename(entry.name, ".json");
        try {
          sourceBlockstates.set(blockId, parseJson(data, entry.name));
        } catch (error) {
          record.parse_error = error.message;
          sourceBlockstateParseErrors.set(blockId, error.message);
        }
      } else if (!entry.isDirectory && /^assets\/models\/.+\.json$/.test(entry.name)) {
        record.model_category = modelAssetCategory(entry.name);
        record.source_role = record.model_category;
        const modelPath = entry.name.slice("assets/models/".length, -5);
        sourceModelArchivePaths.set(modelPath, entry.name);
        try {
          sourceModels.set(modelPath, parseJson(data, entry.name));
        } catch (error) {
          record.parse_error = error.message;
          sourceModelParseErrors.set(modelPath, error.message);
        }
      }
      sourceEntries.push(record);
    }
  } finally {
    fs.closeSync(pack.fd);
  }

  const connectedTextureImageUsage = new Map();
  const connectedTextureSourceTilePaths = new Set();
  const connectedTextureRelationships = [];
  const sourceEntryByPath = new Map(sourceEntries.map(entry => [entry.archive_path, entry]));
  for (const entry of sourceEntries.filter(entry => entry.source_role === "connected_texture_definition")) {
    const properties = connectedTextureMetadata.get(entry.archive_path) ?? {};
    const parseError = connectedTextureParseErrors.get(entry.archive_path) ?? null;
    let tileIndices = [];
    let tileParseError = null;
    try {
      tileIndices = expandTileSpec(properties.tiles);
    } catch (error) {
      tileParseError = error.message;
    }
    const directory = path.posix.dirname(entry.archive_path);
    const matchBlocks = (properties.matchBlocks ?? "").split(/\s+/).filter(Boolean);
    const connectBlocks = (properties.connectBlocks ?? "").split(/\s+/).filter(Boolean);
    const matchTiles = (properties.matchTiles ?? "").split(/\s+/).filter(Boolean);
    const normalizeBlockToken = token => namespacedId(token)[1];
    const normalizedMatchBlocks = [...new Set(matchBlocks.map(normalizeBlockToken))];
    const normalizedConnectBlocks = [...new Set(connectBlocks.map(normalizeBlockToken))];
    const unknownMatchBlocks = normalizedMatchBlocks.filter(name => !canonical.has(name));
    const unknownConnectBlocks = normalizedConnectBlocks.filter(name => !canonical.has(name));
    const resolvedMatchTiles = matchTiles.map(token => {
      let name = token;
      if (name.includes(":")) name = namespacedId(name)[1];
      name = name.replace(/^textures\/block\//, "").replace(/^block\//, "").replace(/\.png$/i, "");
      const sourcePath = "assets/textures/block/" + name + ".png";
      const vanillaPath = "assets/minecraft/textures/block/" + name + ".png";
      if (archiveFilePaths.has(sourcePath)) {
        connectedTextureSourceTilePaths.add(sourcePath);
        return { token, status: "source_pack_texture", source_path: sourcePath };
      }
      if (vanillaBlockTexturePaths.has(vanillaPath)) {
        return { token, status: "pinned_minecraft_texture", source_path: vanillaPath };
      }
      return { token, status: "missing_texture", source_path: null };
    });
    const tileRecords = tileIndices.map(tileIndex => {
      const base = directory + "/" + tileIndex;
      const expected = {
        albedo: base + ".png",
        normal: base + "_n.png",
        specular: base + "_s.png",
      };
      const maps = {};
      const missingMaps = [];
      for (const [role, sourcePath] of Object.entries(expected)) {
        const sourceEntry = sourceEntryByPath.get(sourcePath);
        if (sourceEntry?.image?.valid_png) {
          maps[role] = {
            source_path: sourcePath,
            sha256: sourceEntry.sha256,
            dimensions: [sourceEntry.image.width, sourceEntry.image.height],
            byte_size: sourceEntry.byte_size,
          };
          const usages = connectedTextureImageUsage.get(sourcePath) ?? [];
          usages.push({ config_path: entry.archive_path, tile_index: tileIndex, map_role: role });
          connectedTextureImageUsage.set(sourcePath, usages);
        } else {
          maps[role] = null;
          missingMaps.push(role);
        }
      }
      const dimensions = Object.values(maps).filter(Boolean).map(map => map.dimensions.join("x"));
      const dimensionsConsistent = new Set(dimensions).size <= 1;
      return {
        tile_index: tileIndex,
        maps,
        missing_maps: missingMaps,
        dimensions_consistent: dimensionsConsistent,
        status: missingMaps.length === 0 && dimensionsConsistent ? "verified_complete_tile_maps" : "incomplete_or_mismatched_tile_maps",
      };
    });
    const missingMatchTiles = resolvedMatchTiles.filter(tile => tile.status === "missing_texture");
    const missingTileMapCount = tileRecords.filter(tile => tile.status !== "verified_complete_tile_maps").length;
    const unsupportedMethod = !["ctm_compact", "overlay"].includes(properties.method);
    const status = parseError || tileParseError || unsupportedMethod || tileIndices.length === 0 ||
      missingTileMapCount > 0 || unknownMatchBlocks.length > 0 || unknownConnectBlocks.length > 0 ||
      missingMatchTiles.length > 0
      ? "unresolved_ctm_dependency"
      : "verified_connected_texture_relationship";
    connectedTextureRelationships.push({
      config_path: entry.archive_path,
      config_sha256: entry.sha256,
      properties,
      method: properties.method ?? null,
      match_blocks: normalizedMatchBlocks.map(name => ({
        block_id: "minecraft:" + name,
        target_definition_present: canonical.has(name),
      })),
      connect_blocks: normalizedConnectBlocks.map(name => ({
        block_id: "minecraft:" + name,
        target_definition_present: canonical.has(name),
      })),
      match_tiles: resolvedMatchTiles,
      tile_indices: tileIndices,
      tiles: tileRecords,
      missing_match_tiles: missingMatchTiles,
      unknown_match_block_ids: unknownMatchBlocks.map(name => "minecraft:" + name),
      unknown_connect_block_ids: unknownConnectBlocks.map(name => "minecraft:" + name),
      parse_error: parseError,
      tile_parse_error: tileParseError,
      status,
    });
  }
  const connectedTextureConfigByPath = new Map(
    connectedTextureRelationships.map(relationship => [relationship.config_path, relationship])
  );
  for (const entry of sourceEntries.filter(entry => entry.source_role === "animation_metadata")) {
    entry.animation_target = resolveAnimationSidecarTarget(
      entry.archive_path,
      archiveFilePaths,
      vanillaBlockTexturePaths,
    );
  }
  const sourceStateReports = new Map();
  const modelUsage = new Map();
  const allModelRoots = new Set();
  const allBlockstateIds = new Set([...sourceBlockstates.keys(), ...sourceBlockstateParseErrors.keys()]);
  for (const blockId of [...allBlockstateIds].sort()) {
    const blockstate = sourceBlockstates.get(blockId) ?? {};
    const blockstateParseError = sourceBlockstateParseErrors.get(blockId);
    const target = canonical.get(blockId);
    const vanillaStatePath = "assets/minecraft/blockstates/" + blockId + ".json";
    const targetExists = Boolean(target && vanillaBlockstates.has(vanillaStatePath));
    const properties = canonicalProperties(target);
    const constraints = [];
    const modelRefs = new Set();
    const modelApplicationRecords = [];
    const errors = blockstateParseError ? [blockstateParseError] : [];
    for (const [condition, application] of modelApplications(blockstate)) {
      for (const [name, value] of walkConditionValues(condition)) {
        constraints.push({ property: name, value });
        const property = properties[name];
        if (!property) errors.push("unknown target property " + name);
        else if (!property.allowed_values.includes(value)) {
          errors.push("unsupported " + name + "=" + value + "; allowed=" + property.allowed_values.join(","));
        }
      }
      const modelId = modelResourceKey(application.model);
      modelRefs.add(modelId);
      modelApplicationRecords.push({
        condition,
        model: modelId,
        x_rotation_degrees: application.x ?? 0,
        y_rotation_degrees: application.y ?? 0,
        uvlock: application.uvlock ?? false,
        weight: application.weight ?? 1,
      });
      if (!modelUsage.has(modelId)) modelUsage.set(modelId, new Set());
      modelUsage.get(modelId).add(blockId);
    }
    let disposition = "mapped_canonical_block_or_dependency";
    if (blockstateParseError) {
      disposition = "unresolved_or_missing_dependency";
    } else if (!targetExists || errors.length) {
      disposition = "incompatible_with_target_version";
      if (!targetExists) errors.push("no matching Minecraft 1.19.2 block definition and official blockstate");
    }
    for (const model of modelRefs) allModelRoots.add(model);
    sourceStateReports.set(blockId, {
      block_id: "minecraft:" + blockId,
      source_blockstate_path: "assets/blockstates/" + blockId + ".json",
      official_target_blockstate_path: targetExists ? vanillaStatePath : null,
      canonical_definition: target ? {
        numeric_id: target.id,
        default_state_id: target.defaultState,
        state_id_range: [target.minStateId, target.maxStateId],
        properties,
        bounding_box: target.boundingBox,
        transparent: target.transparent,
        emitted_light: target.emitLight,
        filtered_light: target.filterLight,
      } : null,
      variants_count: Object.keys(blockstate.variants ?? {}).length,
      multipart_count: (blockstate.multipart ?? []).length,
      property_constraints: constraints,
      model_applications: modelApplicationRecords,
      model_refs: [...modelRefs].sort(),
      disposition,
      confidence: targetExists && errors.length === 0 ? "high" : "low",
      errors: [...new Set(errors)].sort(),
    });
  }

  const vanillaBlockstateModelUsage = new Map();
  for (const [blockstatePath, blockstate] of vanillaBlockstates) {
    const blockName = path.basename(blockstatePath, ".json");
    
    for (const [condition, application] of modelApplications(blockstate)) {
      const modelId = modelResourceKey(application.model);
      allModelRoots.add(modelId);
      const usages = vanillaBlockstateModelUsage.get(modelId) ?? [];
      usages.push({
        block_id: "minecraft:" + blockName,
        overridden_by_source_pack: sourceBlockstates.has(blockName),
        condition,
        model_id: modelId,
        x_rotation_degrees: application.x ?? 0,
        y_rotation_degrees: application.y ?? 0,
        uvlock: application.uvlock ?? false,
        weight: application.weight ?? 1,
      });
      vanillaBlockstateModelUsage.set(modelId, usages);
    }
  }
  const blockstateModelRoots = new Set(allModelRoots);
  const itemModelRoots = new Set();
  const itemModelUsage = new Map();
  for (const entry of sourceEntries.filter(entry => entry.model_category === "item_model")) {
    const modelId = entry.archive_path.slice("assets/models/".length, -5);
    itemModelRoots.add(modelId);
    allModelRoots.add(modelId);
    itemModelUsage.set(modelId, {
      item_model_path: entry.archive_path,
      model_id: modelId,
      provenance: "supplied_texture_source_item_model",
    });
  }
  const resolver = new ModelResolver(sourceModels, vanillaModels, sourceModelParseErrors);
  const resolvedModels = new Map();
  const dependencyQueue = [...allModelRoots];
  const visited = new Set();
  while (dependencyQueue.length) {
    const modelId = dependencyQueue.pop();
    if (visited.has(modelId)) continue;
    visited.add(modelId);
    const resolved = resolver.resolve(modelId);
    resolvedModels.set(modelId, resolved);
    if (resolved.parent) dependencyQueue.push(modelResourceKey(resolved.parent));
    if (resolved.errors.length) {
      for (const blockId of modelUsage.get(modelId) ?? []) {
        const record = sourceStateReports.get(blockId);
        if (!record) continue;
        record.errors = [...new Set([...record.errors, ...resolved.errors])].sort();
        record.disposition = "unresolved_or_missing_dependency";
        record.confidence = "low";
      }
    }
  }

  function collectModelReachability(roots) {
    const reached = new Set();
    const queue = [...roots];
    while (queue.length) {
      const modelId = queue.pop();
      if (reached.has(modelId)) continue;
      reached.add(modelId);
      const resolved = resolvedModels.get(modelId) ?? resolver.resolve(modelId);
      if (resolved.parent) queue.push(modelResourceKey(resolved.parent));
    }
    return reached;
  }
  const blockstateVisited = collectModelReachability(blockstateModelRoots);
  const itemVisited = collectModelReachability(itemModelRoots);
  const blockstateParentConsumers = new Map();
  for (const rootId of blockstateModelRoots) {
    const rootModel = resolvedModels.get(rootId);
    for (const ancestorId of rootModel?.parent_chain ?? []) {
      if (ancestorId === rootId) continue;
      const consumers = blockstateParentConsumers.get(ancestorId) ?? [];
      consumers.push({
        root_model_id: rootId,
        block_ids: [
          ...([... (modelUsage.get(rootId) ?? [])].map(blockId => "minecraft:" + blockId)),
          ...(vanillaBlockstateModelUsage.get(rootId) ?? []).map(usage => usage.block_id),
        ],
        blocking_errors: rootModel?.errors ?? [],
      });
      blockstateParentConsumers.set(ancestorId, consumers);
    }
  }
  const itemModelParentConsumers = new Map();
  for (const rootId of itemModelRoots) {
    const rootModel = resolvedModels.get(rootId);
    for (const ancestorId of rootModel?.parent_chain ?? []) {
      if (ancestorId === rootId) continue;
      const consumers = itemModelParentConsumers.get(ancestorId) ?? [];
      consumers.push({
        root_model_id: rootId,
        item_model_path: itemModelUsage.get(rootId)?.item_model_path ?? null,
        blocking_errors: rootModel?.errors ?? [],
      });
      itemModelParentConsumers.set(ancestorId, consumers);
    }
  }
  const usedBlockstateModelPaths = new Set();
  const usedItemModelPaths = new Set();
  for (const modelId of blockstateVisited) {
    const sourcePath = sourceModelArchivePaths.get(modelId);
    if (sourcePath) usedBlockstateModelPaths.add(sourcePath);
  }
  for (const modelId of itemVisited) {
    const sourcePath = sourceModelArchivePaths.get(modelId);
    if (sourcePath) usedItemModelPaths.add(sourcePath);
  }
  const referencedTextures = new Set();
  for (const model of resolvedModels.values()) {
    for (const texturePath of model.texture_paths) referencedTextures.add(texturePath);
  }
  const referencedSourceTextures = new Set(connectedTextureSourceTilePaths);
  for (const texturePath of referencedTextures) {
    const legacyPath = legacyTexturePath(texturePath);
    if (archiveFilePaths.has(legacyPath)) referencedSourceTextures.add(legacyPath);
    if (archiveFilePaths.has(texturePath)) referencedSourceTextures.add(texturePath);
  }
  const referencedMcmeta = new Set();
  for (const texturePath of referencedSourceTextures) referencedMcmeta.add(texturePath + ".mcmeta");

  const usedSourceModelPaths = new Set([...usedBlockstateModelPaths, ...usedItemModelPaths]);

  const projectHashes = new Map();
  for (const [name, hash] of projectTextures) {
    if (!projectHashes.has(hash)) projectHashes.set(hash, []);
    projectHashes.get(hash).push(name);
  }
  const duplicateHashes = new Map();
  for (const entry of sourceEntries) {
    if (!entry.sha256) continue;
    if (!duplicateHashes.has(entry.sha256)) duplicateHashes.set(entry.sha256, []);
    duplicateHashes.get(entry.sha256).push(entry.archive_path);
  }

  const dispositionByPath = new Map();
  for (const entry of sourceEntries) {
    const sourcePath = entry.archive_path;
    if (entry.is_directory) {
      dispositionByPath.set(sourcePath, ["non_block_asset", "ZIP directory marker"]);
    } else if (entry.source_role === "blockstate_definition") {
      const state = sourceStateReports.get(path.basename(sourcePath, ".json"));
      dispositionByPath.set(sourcePath, [
        state.disposition,
        state.errors.length ? state.errors.join("; ") : "canonical Minecraft 1.19.2 blockstate mapping",
      ]);
    } else if (entry.model_category === "block_model" || entry.model_category === "item_model" || entry.model_category === "other_model") {
      const modelPath = sourcePath.slice("assets/models/".length, -5);
      const resolved = resolvedModels.get(modelPath);
      if (entry.parse_error) {
        dispositionByPath.set(sourcePath, ["unresolved_or_missing_dependency", entry.parse_error]);
      } else if (usedBlockstateModelPaths.has(sourcePath)) {
        const parentConsumers = blockstateParentConsumers.get(modelPath) ?? [];
        const isDirectRoot = blockstateModelRoots.has(modelPath);
        const everyConsumerResolves = parentConsumers.length > 0 &&
          parentConsumers.every(consumer => consumer.blocking_errors.length === 0);
        if (!isDirectRoot && everyConsumerResolves && (resolved?.errors.length ?? 0) > 0 &&
            resolved.errors.every(error => error.startsWith("missing texture variable #"))) {
          dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "parameterized parent template; all consuming blockstate roots resolve its variables"]);
        } else if (resolved?.errors.length) {
          dispositionByPath.set(sourcePath, ["unresolved_or_missing_dependency", resolved.errors.join("; ")]);
        } else {
          dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", isDirectRoot ? "reachable blockstate root model" : "resolved parent dependency of a blockstate root"]);
        }
      } else if (usedItemModelPaths.has(sourcePath)) {
        const parentConsumers = itemModelParentConsumers.get(modelPath) ?? [];
        const isDirectItemRoot = itemModelRoots.has(modelPath);
        const everyItemConsumerResolves = parentConsumers.length > 0 &&
          parentConsumers.every(consumer => consumer.blocking_errors.length === 0);
        if (!isDirectItemRoot && everyItemConsumerResolves && (resolved?.errors.length ?? 0) > 0 &&
            resolved.errors.every(error => error.startsWith("missing texture variable #"))) {
          dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "parameterized parent template; all consuming item models resolve its variables"]);
        } else if (resolved?.errors.length) {
          dispositionByPath.set(sourcePath, ["unresolved_or_missing_dependency", resolved.errors.join("; ")]);
        } else {
          dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", isDirectItemRoot ? "reachable item-model root" : "resolved parent dependency of a supplied item model"]);
        }
      } else {
        dispositionByPath.set(sourcePath, ["non_block_asset", "not reachable from supplied/vanilla blockstate or supplied item-model roots"]);
      }
    } else if (entry.source_role === "connected_texture_definition") {
      const relationship = connectedTextureConfigByPath.get(sourcePath);
      if (entry.parse_error || !relationship || relationship.status !== "verified_connected_texture_relationship") {
        dispositionByPath.set(sourcePath, ["unresolved_or_missing_dependency", entry.parse_error ?? "connected-texture configuration has unresolved tile/block dependencies"]);
      } else {
        dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "verified connected-texture configuration with " + relationship.tiles.length + " complete tile/map sets"]);
      }
    } else if (entry.source_role === "image" && sourcePath.startsWith("assets/optifine/ctm/")) {
      const usages = connectedTextureImageUsage.get(sourcePath) ?? [];
      if (usages.length) {
        dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "referenced by connected-texture configuration: " + [...new Set(usages.map(usage => usage.config_path))].join(", ")]);
      } else {
        dispositionByPath.set(sourcePath, ["non_block_asset", "connected-texture image not referenced by a parsed configuration"]);
      }
    } else if (entry.source_role === "image" && sourcePath.startsWith("assets/textures/block/")) {
      const reused = projectHashes.get(entry.sha256);
      if (reused?.length) {
        dispositionByPath.set(sourcePath, ["reused_verified_project_asset", "byte-identical to project raw texture(s): " + reused.join(", ")]);
      } else if (referencedSourceTextures.has(sourcePath)) {
        dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "referenced by a source-pack/vanilla-resolved model"]);
      } else {
        dispositionByPath.set(sourcePath, ["non_block_asset", "orphan block texture not referenced by a supplied blockstate model graph"]);
      }
    } else if (entry.source_role === "animation_metadata") {
      if (entry.parse_error) {
        dispositionByPath.set(sourcePath, ["unresolved_or_missing_dependency", entry.parse_error]);
      } else if (referencedMcmeta.has(sourcePath)) {
        dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "animation metadata sidecar for a referenced texture"]);
      } else if (entry.animation_target?.status === "pinned_minecraft_texture") {
        dispositionByPath.set(sourcePath, ["mapped_canonical_block_or_dependency", "animation metadata overrides an existing pinned Minecraft 1.19.2 texture: " + entry.animation_target.texture_path]);
      } else if (archiveFilePaths.has(sourcePath.slice(0, -".mcmeta".length))) {
        dispositionByPath.set(sourcePath, ["non_block_asset", "animation sidecar belongs to an unreferenced texture"]);
      } else {
        dispositionByPath.set(sourcePath, ["unresolved_or_missing_dependency", "animation sidecar has no paired texture"]);
      }
    } else {
      dispositionByPath.set(sourcePath, ["non_block_asset", "non-block resource role: " + entry.source_role]);
    }
  }

  const entriesWithDisposition = sourceEntries.map(entry => {
    const disposition = dispositionByPath.get(entry.archive_path);
    return { ...entry, primary_disposition: disposition?.[0], disposition_reason: disposition?.[1] };
  });
  assertArchiveDispositions(entriesWithDisposition);
  const dispositionCounts = Object.fromEntries(DISPOSITIONS.map(key => [
    key, entriesWithDisposition.filter(entry => entry.primary_disposition === key).length,
  ]));

  const aliasGroups = [...duplicateHashes.entries()]
    .filter(([, paths]) => paths.length > 1)
    .map(([sha256, paths]) => ({ sha256, archive_paths: [...paths].sort() }));
  const textureGroups = new Map();
  for (const entry of entriesWithDisposition) {
    if (!entry.image?.valid_png) continue;
    const stem = path.basename(entry.archive_path, ".png");
    if (!textureGroups.has(stem)) textureGroups.set(stem, []);
    textureGroups.get(stem).push({
      path: entry.archive_path,
      size: [entry.image.width, entry.image.height],
      sha256: entry.sha256,
    });
  }
  function textureMapRole(sourcePath) {
    const stem = path.basename(sourcePath, ".png");
    if (/(?:_n|_normal)$/.test(stem)) return "normal";
    if (/(?:_s|_specular)$/.test(stem)) return "specular";
    if (/(?:_e|_emissive)$/.test(stem)) return "emissive";
    if (/(?:_h|_height)$/.test(stem)) return "height";
    if (/(?:_ao|_occlusion)$/.test(stem)) return "ambient_occlusion";
    if (/(?:_r|_roughness)$/.test(stem)) return "roughness";
    if (/(?:_m|_metallic)$/.test(stem)) return "metallic";
    return "albedo";
  }
  const blockTextureFamilyMap = new Map();
  for (const entry of entriesWithDisposition.filter(entry =>
    entry.source_role === "image" && entry.archive_path.startsWith("assets/textures/block/")
  )) {
    let family = path.basename(entry.archive_path, ".png");
    const role = textureMapRole(entry.archive_path);
    if (role !== "albedo") family = family.replace(/(?:_n|_normal|_s|_specular|_e|_emissive|_h|_height|_ao|_occlusion|_r|_roughness|_m|_metallic)$/, "");
    const record = blockTextureFamilyMap.get(family) ?? {
      texture_family: family,
      maps: {},
      duplicate_map_roles: [],
    };
    const maps = record.maps[role] ?? [];
    maps.push({
      source_path: entry.archive_path,
      sha256: entry.sha256,
      byte_size: entry.byte_size,
      dimensions: entry.image?.valid_png ? [entry.image.width, entry.image.height] : null,
      alpha_channel: entry.image?.has_alpha_channel ?? null,
      has_trns_chunk: entry.image?.has_trns_chunk ?? null,
      disposition: entry.primary_disposition,
      referenced_by_model_or_ctm: referencedSourceTextures.has(entry.archive_path),
    });
    record.maps[role] = maps;
    if (maps.length > 1) record.duplicate_map_roles.push(role);
    blockTextureFamilyMap.set(family, record);
  }
  const blockTextureFamilies = [...blockTextureFamilyMap.values()].sort((a, b) => a.texture_family.localeCompare(b.texture_family)).map(family => {
    const roles = Object.keys(family.maps).sort();
    const allMaps = Object.values(family.maps).flat();
    const dimensionValues = allMaps.filter(map => map.dimensions).map(map => map.dimensions.join("x"));
    const requiredMapsPresent = Boolean(family.maps.albedo?.length);
    return {
      ...family,
      map_roles_present: roles,
      dimensions_consistent: new Set(dimensionValues).size <= 1,
      referenced_by_model_or_ctm: allMaps.some(map => map.referenced_by_model_or_ctm),
      family_status: family.duplicate_map_roles.length || !requiredMapsPresent
        ? "ambiguous_map_family_requires_review"
        : allMaps.some(map => map.referenced_by_model_or_ctm)
          ? "mapped_or_referenced_source_family"
          : "unreferenced_source_texture_family_requires_review",
    };
  });  const alternateResolutions = Object.fromEntries([...textureGroups.entries()].filter(([, items]) =>
    new Set(items.map(item => item.size.join("x"))).size > 1
  ));
  const canonicalTargetBlocks = [...canonical.values()].sort((a, b) => a.name.localeCompare(b.name)).map(block => ({
    block_id: "minecraft:" + block.name,
    numeric_id: block.id,
    default_state_id: block.defaultState,
    state_id_range: [block.minStateId, block.maxStateId],
    properties: Object.entries(canonicalProperties(block)).map(([name, value]) => ({ name, ...value })),
    target_blockstate_present: vanillaBlockstates.has("assets/minecraft/blockstates/" + block.name + ".json"),
    bounding_box: block.boundingBox,
    mining_hardness: block.hardness,
    blast_resistance: block.resistance,
    diggable: block.diggable,
    material_tags: block.material,
    stack_size: block.stackSize,
    harvest_tools: block.harvestTools ?? null,
    drop_item_numeric_ids: block.drops ?? [],
    transparent: block.transparent,
    emitted_light: block.emitLight,
    filtered_light: block.filterLight,
    default_state_properties: decodeDefaultState(block).properties,
    defaults_status: decodeDefaultState(block).status,
    defaults_validation_reason: decodeDefaultState(block).reason,
  }));

  const report = {
    schema_version: 1,
    generated_by: "scripts/audit_voxel_source_catalogue.mjs",
    source_archive: {
      path: archive,
      file_name: path.basename(archive),
      byte_size: fs.statSync(archive).size,
      sha256: await sha256File(archive),
      entry_count_including_directories: pack.entries.length,
      non_directory_file_count: pack.entries.filter(entry => !entry.isDirectory).length,
      license_status: "user_confirmed_original_unreleased_work_authorized_for_internal_25124_integration",
      archive_notice_status: "no_readme_license_licence_notice_or_pack_mcmeta_entry_found",
      usage_authorization: "The user confirmed authorship and authorized internal 25124 integration; the local archive is a read-only private source.",
      redistribution_permitted: false,
      redistribution_boundary: "No public or external distribution of source assets or derivatives without explicit user authorization.",
    },
    target_reference: {
      minecraft_version: TARGET_VERSION,
      authority: "Mojang pinned client JAR for official blockstates/models/textures",
      client_jar_path: vanillaJar,
      client_jar_byte_size: fs.statSync(vanillaJar).size,
      client_jar_sha256: await sha256File(vanillaJar),
      client_download_url: "https://piston-data.mojang.com/v1/objects/055b30d860ead928cba3849ba920c88b6950b654/client.jar",
      client_expected_sha1: "055b30d860ead928cba3849ba920c88b6950b654",
      prismarine_blocks_path: prismarineFile,
      prismarine_blocks_sha256: sha256Buffer(prismarineBytes),
      prismarine_role: "supplementary block/property/bounds metadata; not a replacement for the Mojang JAR",
      vanilla_blockstate_count: vanillaBlockstates.size,
      vanilla_block_model_count: vanillaModels.size,
      prismarine_block_count: canonical.size,
      official_vanilla_blockstate_names_missing_from_prismarine: [...vanillaBlockstates.keys()].map(name => path.basename(name, ".json")).filter(name => !canonical.has(name)).sort(),
    },
    summary: {
      archive_entries_total: entriesWithDisposition.length,
      archive_files_non_directory: sourceEntries.filter(entry => !entry.is_directory).length,
      primary_disposition_counts: dispositionCounts,
      source_blockstate_ids: sourceStateReports.size,
      source_blockstate_compatible: [...sourceStateReports.values()].filter(record => record.disposition === "mapped_canonical_block_or_dependency").length,
      source_blockstate_incompatible: [...sourceStateReports.values()].filter(record => record.disposition === "incompatible_with_target_version").length,
      source_blockstate_unresolved: [...sourceStateReports.values()].filter(record => record.disposition === "unresolved_or_missing_dependency").length,
      source_model_files: sourceModels.size + sourceModelParseErrors.size,
      source_block_model_files: sourceEntries.filter(entry => entry.archive_path.startsWith("assets/models/block/") && entry.archive_path.endsWith(".json")).length,
      source_item_model_files: sourceEntries.filter(entry => entry.model_category === "item_model").length,
      source_other_model_files: sourceEntries.filter(entry => entry.model_category === "other_model").length,
      source_models_reachable_from_blockstates: usedSourceModelPaths.size,
      source_models_reachable_from_item_models: usedItemModelPaths.size,
      source_item_model_root_count: itemModelRoots.size,
      source_model_files_reachable_from_either_root: usedSourceModelPaths.size,
      resolved_model_dependency_graph_nodes: resolvedModels.size,
      source_texture_files_referenced: referencedSourceTextures.size,
      animation_sidecars: animationMetadata.size,
      connected_texture_configurations: connectedTextureRelationships.length,
      connected_texture_images: sourceEntries.filter(entry => entry.image_category === "connected_texture").length,
      connected_texture_relationships_verified: connectedTextureRelationships.filter(relationship => relationship.status === "verified_connected_texture_relationship").length,
      connected_texture_relationships_unresolved: connectedTextureRelationships.filter(relationship => relationship.status !== "verified_connected_texture_relationship").length,
      connected_texture_tile_sets: connectedTextureRelationships.reduce((total, relationship) => total + relationship.tiles.length, 0),
      block_texture_families: blockTextureFamilies.length,
      block_texture_families_with_albedo_normal_specular: blockTextureFamilies.filter(family => family.maps.albedo?.length && family.maps.normal?.length && family.maps.specular?.length).length,
      block_texture_families_referenced_by_model_or_ctm: blockTextureFamilies.filter(family => family.referenced_by_model_or_ctm).length,
      byte_identical_alias_groups: aliasGroups.length,
      alternate_resolution_groups: Object.keys(alternateResolutions).length,
      all_archive_entries_have_one_disposition: true,
    },
    reconciliation: {
      source_blockstates: [...sourceStateReports.values()].sort((a, b) => a.block_id.localeCompare(b.block_id)),
      source_pack_model_graph: [...resolvedModels.values()].sort((a, b) => a.model_id.localeCompare(b.model_id)),
      canonical_target_blocks: canonicalTargetBlocks,
      byte_identical_aliases: aliasGroups,
      alternate_resolutions: alternateResolutions,
      animation_metadata: Object.fromEntries([...animationMetadata.entries()].sort()),
      connected_texture_relationships: connectedTextureRelationships,
      block_texture_families: blockTextureFamilies,
      vanilla_blockstate_model_usage: [...vanillaBlockstateModelUsage.entries()].map(([model_id, usages]) => ({ model_id, usages })).sort((a, b) => a.model_id.localeCompare(b.model_id)),
      source_item_model_usage: [...itemModelUsage.values()].sort((a, b) => a.model_id.localeCompare(b.model_id)),
      blockstate_model_parent_consumers: [...blockstateParentConsumers.entries()].map(([model_id, consumers]) => ({ model_id, consumers })).sort((a, b) => a.model_id.localeCompare(b.model_id)),
      item_model_parent_consumers: [...itemModelParentConsumers.entries()].map(([model_id, consumers]) => ({ model_id, consumers })).sort((a, b) => a.model_id.localeCompare(b.model_id)),
    },
    archive_entries: entriesWithDisposition,
    limitations: [
      "Prismarine property domains are supplementary to the pinned Mojang JAR. Numeric default state IDs are decoded against declared state property ordering and must still be validated by focused source fixtures.",
      "The source pack is labelled v1.16; target compatibility is checked against Minecraft 1.19.2 block IDs and property domains, not assumed.",
      "The inventory resolves source overrides and vanilla 1.19.2 blockstate model dependencies. Connected-texture configurations are inventoried separately; runtime CTM rendering support is not implied.",
      "The exact decoded image/color-space report is maintained separately by scripts/audit_voxel_source_images.ps1; no ICC color transform is applied to the source pixel hash.",
      "Pack assets remain read-only and are not copied, compiled, committed, packaged, or redistributed.",
      "A JSON model declaration does not prove a working renderer or visual acceptance.",
    ],
  };
  return report;
}

export function validateReport(report) {
  assertArchiveDispositions(report.archive_entries);
  const count = Object.values(report.summary.primary_disposition_counts).reduce((a, b) => a + b, 0);
  if (count !== report.summary.archive_entries_total) throw new Error("Disposition counts do not equal archive entry count");
  if (report.summary.archive_entries_total !== report.archive_entries.length) throw new Error("Summary count does not match inventory rows");
}

async function main() {
  const args = {};
  for (let i = 2; i < process.argv.length; i++) {
    if (process.argv[i].startsWith("--")) args[process.argv[i].slice(2)] = process.argv[++i];
  }
  for (const key of ["archive", "project-root", "vanilla-client", "prismarine-blocks", "output"]) {
    if (!args[key]) throw new Error("Missing required option --" + key);
  }
  const report = await audit({
    archivePath: args.archive,
    projectRoot: args["project-root"],
    vanillaClientPath: args["vanilla-client"],
    prismarinePath: args["prismarine-blocks"],
  });
  validateReport(report);
  const output = path.resolve(args.output);
  fs.mkdirSync(path.dirname(output), { recursive: true });
  const temporary = output + ".tmp";
  fs.writeFileSync(temporary, JSON.stringify(report, null, 2) + "\n", "utf8");
  fs.renameSync(temporary, output);
  console.log(JSON.stringify(report.summary, null, 2));
  console.log("source archive SHA-256: " + report.source_archive.sha256);
  console.log("manifest: " + output);
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error?.stack ?? String(error));
    process.exitCode = 1;
  });
}

