#!/usr/bin/env node
/**
 * Install the owner's private Dandelion/Poppy source assets into Git-ignored local
 * runtime paths. The source ZIP is read-only. Dry-run is the default; --apply is required.
 *
 * Texture files are taken from the existing local source-texture directory when present.
 * When a local copy and the exact source-archive entry both exist, their hashes must match.
 * No private asset bytes are committed by this tool.
 */
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { pathToFileURL } from "node:url";

import { pngMetadata, readZipDirectory, readZipEntry } from "./audit_voxel_source_catalogue.mjs";

export const EXPECTED_SOURCE_ARCHIVE_SHA256 =
  "C1A720AF75B16C3140F20CF384BB71E767D0A1461A34AC5BE754BB6278B91119";

export const SOURCE_MODEL_PATHS = Object.freeze([
  "assets/models/block/dandelion.json",
  "assets/models/block/poppy.json",
]);

export const SOURCE_FLOWER_TEXTURES = Object.freeze([
  "dandelion.png",
  "dandelion2.png",
  "dandelionstem.png",
  "dandelionleave1.png",
  "dandelionleave2.png",
  "grass.png",
  "poppy.png",
  "poppyleave.png",
]);

export const EXPECTED_SOURCE_MODEL_STRUCTURE = Object.freeze({
  "assets/models/block/dandelion.json": Object.freeze({
    element_count: 47,
    face_count: 282,
    zero_thickness_element_count: 47,
    unresolved_local_texture_face_count: 0,
  }),
  "assets/models/block/poppy.json": Object.freeze({
    element_count: 26,
    face_count: 156,
    zero_thickness_element_count: 26,
    unresolved_local_texture_face_count: 16,
  }),
});

const MANIFEST_RELATIVE_PATH = "imported_assets/vegetation/source-asset-manifest.json";
const DESTINATION_BY_SOURCE = new Map([
  ...SOURCE_MODEL_PATHS.map(source => [source, source]),
  ...SOURCE_FLOWER_TEXTURES.map(name => [
    "assets/minecraft/textures/block/" + name,
    "assets/textures/block/" + name,
  ]),
]);

function sha256(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function isInside(root, candidate) {
  const relative = path.relative(root, candidate);
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
}

function assertNoSymlinkPath(root, relativePath, allowMissingLeaf = true) {
  const rootReal = fs.realpathSync(root);
  const segments = relativePath.split(/[\\/]+/).filter(Boolean);
  let current = rootReal;
  for (let index = 0; index < segments.length; index++) {
    current = path.join(current, segments[index]);
    if (!isInside(rootReal, current)) {
      throw new Error("Path escapes its configured root: " + relativePath);
    }
    if (!fs.existsSync(current)) {
      if (!allowMissingLeaf) throw new Error("Required path does not exist: " + current);
      continue;
    }
    const stat = fs.lstatSync(current);
    if (stat.isSymbolicLink()) {
      throw new Error("Symbolic links are not allowed in source/destination paths: " + current);
    }
    if (index < segments.length - 1 && !stat.isDirectory()) {
      throw new Error("A parent path is not a directory: " + current);
    }
  }
  return current;
}

function readLocalTexture(sourceRoot, fileName) {
  const sourcePath = path.join(sourceRoot, fileName);
  if (!fs.existsSync(sourcePath)) return null;
  const stat = fs.lstatSync(sourcePath);
  if (!stat.isFile() || stat.isSymbolicLink()) {
    throw new Error("Local source texture must be a regular non-symlink file: " + fileName);
  }
  const real = fs.realpathSync(sourcePath);
  if (!isInside(sourceRoot, real)) {
    throw new Error("Local source texture escapes SourceTextureRoot: " + fileName);
  }
  const data = fs.readFileSync(real);
  if (data.length === 0) throw new Error("Local source texture is empty: " + fileName);
  return { data, source_kind: "local_source_texture_root" };
}

function inspectModel(data, archivePath) {
  let model;
  try {
    model = JSON.parse(data.toString("utf8").replace(/^\uFEFF/, ""));
  } catch (error) {
    throw new Error(archivePath + ": invalid model JSON: " + error.message);
  }
  if (!Array.isArray(model.elements) || model.elements.length === 0) {
    throw new Error(archivePath + ": expected a non-empty elements array");
  }
  let faceCount = 0;
  let degenerateFaceCount = 0;
  let degenerateUvFaceCount = 0;
  let zeroThicknessElementCount = 0;
  let unresolvedLocalTextureFaceCount = 0;
  const rotations = [];
  const elements = [];
  const faceReferences = [];
  const unresolvedLocalTextureVariables = new Set();
  const declaredTextures = model.textures && typeof model.textures === "object" ? model.textures : {};
  const coordinates = [];
  const validFaces = new Set(["down", "up", "north", "south", "west", "east"]);
  for (const [elementIndex, element] of model.elements.entries()) {
    const bounds = {};
    for (const field of ["from", "to"]) {
      const value = element[field];
      if (!Array.isArray(value) || value.length !== 3 ||
          value.some(component => !Number.isFinite(Number(component)))) {
        throw new Error(archivePath + ": element " + elementIndex + " has invalid " + field);
      }
      bounds[field] = value.map(Number);
      coordinates.push(...bounds[field]);
    }
    const dimensions = bounds.from.map((value, axis) => bounds.to[axis] - value);
    if (dimensions.some(value => value < 0)) {
      throw new Error(archivePath + ": element " + elementIndex + " has a reversed from/to axis");
    }
    if (dimensions.some(value => value === 0)) zeroThicknessElementCount++;

    let elementRotation = null;
    if (element.rotation) {
      const rotation = element.rotation;
      if (!["x", "y", "z"].includes(rotation.axis) ||
          !Number.isFinite(Number(rotation.angle)) ||
          !Array.isArray(rotation.origin) || rotation.origin.length !== 3 ||
          rotation.origin.some(value => !Number.isFinite(Number(value)))) {
        throw new Error(archivePath + ": element " + elementIndex + " has invalid rotation");
      }
      elementRotation = {
        axis: rotation.axis,
        origin: rotation.origin.map(Number),
        angle_degrees: Number(rotation.angle),
        rescale: rotation.rescale === true,
      };
      rotations.push({ element_index: elementIndex, ...elementRotation });
    }

    elements.push({
      element_index: elementIndex,
      from: bounds.from,
      to: bounds.to,
      dimensions,
      zero_thickness_axes: dimensions
        .map((value, axis) => value === 0 ? ["x", "y", "z"][axis] : null)
        .filter(Boolean),
      rotation: elementRotation,
      shade: element.shade !== false,
    });

    for (const [faceName, face] of Object.entries(element.faces ?? {})) {
      const normalizedFaceName = faceName.toLowerCase();
      if (!validFaces.has(normalizedFaceName)) {
        throw new Error(archivePath + ": element " + elementIndex + " has unsupported face " + faceName);
      }
      if (!face || typeof face !== "object" || typeof face.texture !== "string" || !face.texture) {
        throw new Error(archivePath + ": element " + elementIndex + " face " + faceName + " has no texture token");
      }
      faceCount++;
      const token = face.texture;
      const unresolvedLocalTexture = token.startsWith("#") && !Object.hasOwn(declaredTextures, token.slice(1));
      if (unresolvedLocalTexture) {
        unresolvedLocalTextureVariables.add(token);
        unresolvedLocalTextureFaceCount++;
      }
      if (face.rotation !== undefined &&
          ![0, 90, 180, 270].includes(Number(face.rotation))) {
        throw new Error(archivePath + ": element " + elementIndex + " face " + faceName + " has unsupported UV rotation");
      }
      let uv = null;
      let uvArea = null;
      if (face.uv !== undefined) {
        if (!Array.isArray(face.uv) || face.uv.length !== 4 ||
            face.uv.some(value => !Number.isFinite(Number(value)))) {
          throw new Error(archivePath + ": element " + elementIndex + " face " + faceName + " has invalid UV rectangle");
        }
        uv = face.uv.map(Number);
        uvArea = Math.abs((uv[2] - uv[0]) * (uv[3] - uv[1]));
      }
      if (face.tintindex !== undefined && !Number.isInteger(Number(face.tintindex))) {
        throw new Error(archivePath + ": element " + elementIndex + " face " + faceName + " has invalid tintindex");
      }
      if (face.cullface !== undefined && !validFaces.has(String(face.cullface).toLowerCase())) {
        throw new Error(archivePath + ": element " + elementIndex + " face " + faceName + " has invalid cullface");
      }
      const dx = dimensions[0], dy = dimensions[1], dz = dimensions[2];
      const geometryArea = {
        north: dx * dy, south: dx * dy,
        east: dy * dz, west: dy * dz,
        up: dx * dz, down: dx * dz,
      }[normalizedFaceName];
      const geometryDegenerate = geometryArea <= 1e-8;
      const uvDegenerate = uvArea !== null && uvArea <= 1e-8;
      if (geometryDegenerate) degenerateFaceCount++;
      if (uvDegenerate) degenerateUvFaceCount++;
      faceReferences.push({
        element_index: elementIndex,
        face: normalizedFaceName,
        texture_token: token,
        local_texture_variable_status: token.startsWith("#")
          ? Object.hasOwn(declaredTextures, token.slice(1)) ? "declared_in_model" : "unresolved_locally"
          : "literal_resource",
        uv,
        uv_rotation_degrees: Number(face.rotation ?? 0),
        uv_area: uvArea,
        uv_degenerate: uvDegenerate,
        geometry_area: geometryArea,
        geometry_degenerate: geometryDegenerate,
        cullface: face.cullface ?? null,
        tintindex: face.tintindex ?? null,
      });
    }
  }
  return {
    element_count: model.elements.length,
    zero_thickness_element_count: zeroThicknessElementCount,
    face_count: faceCount,
    degenerate_face_count: degenerateFaceCount,
    degenerate_uv_face_count: degenerateUvFaceCount,
    unresolved_local_texture_face_count: unresolvedLocalTextureFaceCount,
    parent: typeof model.parent === "string" ? model.parent : null,
    declared_texture_variables: Object.keys(declaredTextures).sort(),
    unresolved_local_texture_variables: [...unresolvedLocalTextureVariables].sort(),
    element_rotations: rotations,
    elements,
    face_references: faceReferences,
    model_coordinate_bounds: coordinates.length
      ? { min: Math.min(...coordinates), max: Math.max(...coordinates) }
      : null,
    source_model_sha256: sha256(data),
    source_model_byte_size: data.length,
  };
}

function assertAlphaPng(data, label) {
  const metadata = pngMetadata(data);
  if (!metadata.valid_png) {
    throw new Error(label + ": invalid PNG: " + (metadata.error ?? "invalid dimensions"));
  }
  if (!metadata.has_alpha_channel && !metadata.has_trns_chunk) {
    throw new Error(label + ": expected an alpha-bearing source texture");
  }
  return metadata;
}

function ensureDirectory(root, relativeDirectory) {
  const segments = relativeDirectory.split(/[\\/]+/).filter(Boolean);
  let current = root;
  for (const segment of segments) {
    current = path.join(current, segment);
    if (!fs.existsSync(current)) fs.mkdirSync(current);
    const stat = fs.lstatSync(current);
    if (!stat.isDirectory() || stat.isSymbolicLink()) {
      throw new Error("Unsafe destination directory: " + current);
    }
  }
}

export function buildVegetationAssetPlan({
  archivePath,
  sourceTextureRoot,
  projectRoot,
  expectedArchiveSha256 = EXPECTED_SOURCE_ARCHIVE_SHA256,
  force = false,
}) {
  const archive = fs.realpathSync(archivePath);
  const archiveStat = fs.lstatSync(archive);
  if (!archiveStat.isFile() || archiveStat.isSymbolicLink()) {
    throw new Error("Source archive must be a regular non-symlink file");
  }
  const textureRoot = fs.realpathSync(sourceTextureRoot);
  if (!fs.statSync(textureRoot).isDirectory()) {
    throw new Error("SourceTextureRoot must be an existing directory");
  }
  const project = fs.realpathSync(projectRoot);
  if (!fs.statSync(project).isDirectory()) {
    throw new Error("ProjectRoot must be an existing directory");
  }

  const archiveHash = crypto.createHash("sha256");
  // The synchronous ZIP reader and archive hash use independent file handles.
  const fd = fs.openSync(archive, "r");
  try {
    const size = fs.fstatSync(fd).size;
    const chunk = Buffer.alloc(1024 * 1024);
    let offset = 0;
    while (offset < size) {
      const count = fs.readSync(fd, chunk, 0, Math.min(chunk.length, size - offset), offset);
      if (count <= 0) throw new Error("Short read while verifying source archive");
      archiveHash.update(chunk.subarray(0, count));
      offset += count;
    }
  } finally {
    fs.closeSync(fd);
  }
  const observedArchiveSha256 = archiveHash.digest("hex");
  if (expectedArchiveSha256 && observedArchiveSha256 !== expectedArchiveSha256.toLowerCase()) {
    throw new Error(
      "Source archive SHA-256 mismatch: expected " + expectedArchiveSha256 +
      ", observed " + observedArchiveSha256
    );
  }

  const zip = readZipDirectory(archive);
  try {
    const entries = new Map();
    for (const entry of zip.entries) {
      if (entries.has(entry.name)) throw new Error("Duplicate ZIP member path: " + entry.name);
      entries.set(entry.name, entry);
    }

    const contents = new Map();
    const modelSummaries = {};
    for (const sourcePath of SOURCE_MODEL_PATHS) {
      const entry = entries.get(sourcePath);
      if (!entry || entry.isDirectory) throw new Error("Required source model is missing: " + sourcePath);
      const data = readZipEntry(zip, entry);
      const summary = inspectModel(data, sourcePath);
      const expected = EXPECTED_SOURCE_MODEL_STRUCTURE[sourcePath];
      for (const [field, expectedValue] of Object.entries(expected)) {
        if (summary[field] !== expectedValue) {
          throw new Error(sourcePath + ": " + field + " differs from the audited source model structure; expected " + expectedValue + ", observed " + summary[field]);
        }
      }
      modelSummaries[sourcePath] = summary;
      contents.set(sourcePath, { data, source_kind: "read_only_source_archive" });
    }

    const files = [];
    for (const sourcePath of [...SOURCE_MODEL_PATHS, ...SOURCE_FLOWER_TEXTURES.map(
      name => "assets/minecraft/textures/block/" + name
    )]) {
      let item = contents.get(sourcePath);
      if (!item) {
        const fileName = path.posix.basename(sourcePath);
        const local = readLocalTexture(textureRoot, fileName);
        const archiveEntry = entries.get(sourcePath);
        const archived = archiveEntry && !archiveEntry.isDirectory
          ? readZipEntry(zip, archiveEntry)
          : null;
        if (local && archived && sha256(local.data) !== sha256(archived)) {
          throw new Error(
            "Local and archive source copies differ for " + fileName +
            "; refusing to choose or overwrite either source"
          );
        }
        if (local) item = local;
        else if (archived) item = { data: archived, source_kind: "read_only_source_archive" };
        else throw new Error("Required owner source texture is missing from both roots: " + fileName);
        const metadata = assertAlphaPng(item.data, fileName);
        item = {
          ...item,
          texture_metadata: {
            width: metadata.width,
            height: metadata.height,
            bit_depth: metadata.bit_depth,
            color_type: metadata.color_type,
            pixel_format: metadata.pixel_format,
            has_alpha_channel: metadata.has_alpha_channel,
            has_trns_chunk: metadata.has_trns_chunk,
          },
        };
      }
      const destination = DESTINATION_BY_SOURCE.get(sourcePath);
      if (!destination) throw new Error("No approved local destination for " + sourcePath);
      const destinationPath = assertNoSymlinkPath(project, destination);
      const digest = sha256(item.data);
      let status = "install";
      if (fs.existsSync(destinationPath)) {
        const existingStat = fs.lstatSync(destinationPath);
        if (!existingStat.isFile() || existingStat.isSymbolicLink()) {
          throw new Error("Existing destination is not a regular file: " + destination);
        }
        const existingHash = sha256(fs.readFileSync(destinationPath));
        if (existingHash === digest) status = "already_present";
        else if (force) status = "replace";
        else throw new Error(
          "Destination already contains different bytes: " + destination +
          " (use --force only after reviewing the conflict)"
        );
      }
      files.push({
        source_path: sourcePath,
        destination_path: destination,
        source_kind: item.source_kind,
        sha256: digest,
        byte_size: item.data.length,
        status,
        content: item.data,
        texture_metadata: item.texture_metadata ?? null,
      });
    }

    return {
      archive: {
        file_name: path.basename(archive),
        byte_size: archiveStat.size,
        sha256: observedArchiveSha256,
      },
      models: modelSummaries,
      unresolved_notes: [
        "The source models are copied byte-for-byte; no model geometry or texture reference is rewritten.",
        "Poppy contains source-reported #missing texture references. This installer preserves them unchanged; the renderer/importer must resolve them explicitly before candidate admission.",
        "These source models use multi-element geometry and are not equivalent to the generic crossed-plane fallback.",
      ],
      files,
      manifest_path: MANIFEST_RELATIVE_PATH,
    };
  } finally {
    fs.closeSync(zip.fd);
  }
}

function writeFileAtomically(destination, data, replaceExisting = false) {
  const parent = path.dirname(destination);
  if (!fs.existsSync(parent)) {
    throw new Error("Destination parent directory must be created and validated first: " + parent);
  }
  const temporary = destination + ".import-" + crypto.randomUUID() + ".tmp";
  const backup = destination + ".backup-" + crypto.randomUUID();
  let backedUp = false;
  try {
    fs.writeFileSync(temporary, data, { flag: "wx" });
    if (fs.existsSync(destination)) {
      if (!replaceExisting) {
        throw new Error("Destination appeared after planning; refusing to overwrite: " + destination);
      }
      fs.renameSync(destination, backup);
      backedUp = true;
    }
    try {
      fs.renameSync(temporary, destination);
    } catch (error) {
      if (backedUp && !fs.existsSync(destination)) {
        fs.renameSync(backup, destination);
        backedUp = false;
      }
      throw error;
    }
    if (backedUp) {
      fs.rmSync(backup, { force: true });
      backedUp = false;
    }
  } finally {
    if (fs.existsSync(temporary)) fs.rmSync(temporary, { force: true });
    if (backedUp && fs.existsSync(backup) && !fs.existsSync(destination)) {
      fs.renameSync(backup, destination);
    }
  }
}

export function applyVegetationAssetPlan(plan, projectRoot) {
  const project = fs.realpathSync(projectRoot);
  const installed = [];
  for (const file of plan.files) {
    const parent = path.dirname(file.destination_path);
    ensureDirectory(project, parent);
    const destination = assertNoSymlinkPath(project, file.destination_path);
    if (file.status === "already_present") {
      installed.push({ ...file, content: undefined, status: "already_present" });
      continue;
    }
    writeFileAtomically(destination, file.content, file.status === "replace");
    installed.push({ ...file, content: undefined, status: file.status === "replace" ? "replaced" : "installed" });
  }
  const manifest = {
    schema_version: 1,
    generated_by: "scripts/install-private-vegetation-assets.mjs",
    visibility: "local_private_unreleased",
    source_archive: plan.archive,
    models: plan.models,
    files: installed.map(({ content, ...file }) => file),
    unresolved_notes: plan.unresolved_notes,
  };
  const manifestDirectory = path.dirname(MANIFEST_RELATIVE_PATH);
  ensureDirectory(project, manifestDirectory);
  const manifestPath = assertNoSymlinkPath(project, MANIFEST_RELATIVE_PATH);
  writeFileAtomically(manifestPath, Buffer.from(JSON.stringify(manifest, null, 2) + "\n", "utf8"), true);
  return { installed, manifest_path: MANIFEST_RELATIVE_PATH, manifest };
}

function parseArguments(argv) {
  const options = { apply: false, force: false };
  for (let index = 0; index < argv.length; index++) {
    const token = argv[index];
    if (token === "--apply") options.apply = true;
    else if (token === "--force") options.force = true;
    else if (token.startsWith("--")) {
      const key = token.slice(2);
      const value = argv[++index];
      if (!value || value.startsWith("--")) throw new Error("Missing value for " + token);
      options[key.replaceAll("-", "_")] = value;
    } else throw new Error("Unexpected argument: " + token);
  }
  for (const key of ["archive", "source_texture_root", "project_root"]) {
    if (typeof options[key] !== "string") throw new Error("Missing required option --" + key.replaceAll("_", "-"));
  }
  if (options.force && !options.apply) throw new Error("--force requires --apply");
  return options;
}

async function main() {
  const options = parseArguments(process.argv.slice(2));
  const plan = buildVegetationAssetPlan({
    archivePath: options.archive,
    sourceTextureRoot: options.source_texture_root,
    projectRoot: options.project_root,
    force: options.force,
  });
  console.log("Verified source archive SHA-256: " + plan.archive.sha256);
  console.log("Planned private vegetation assets:");
  for (const file of plan.files) {
    console.log("  " + file.status.padEnd(14) + file.source_path + " -> " + file.destination_path +
      "  sha256=" + file.sha256);
  }
  for (const note of plan.unresolved_notes) console.log("NOTE: " + note);
  if (!options.apply) {
    console.log("Dry run only. No destination files were changed. Re-run with --apply to install locally.");
    return;
  }
  const result = applyVegetationAssetPlan(plan, options.project_root);
  console.log("Installed/retained " + result.installed.length + " private local source assets.");
  console.log("Private manifest: " + result.manifest_path);
  console.log("The imported assets remain under Git-ignored paths; do not publish them.");
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error?.stack ?? String(error));
    process.exitCode = 1;
  });
}
