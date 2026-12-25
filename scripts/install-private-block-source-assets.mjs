[Reading 536 lines from start (total: 536 lines, 0 remaining)]

#!/usr/bin/env node
/**
 * Stage exact owner v1.16 block model/texture files into Git-ignored local paths.
 * The source ZIP remains read-only; no vanilla or cross-block fallback is used.
 * Dry-run is the default. --apply is required to write local private files.
 */
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { pathToFileURL } from "node:url";

import {
  pngMetadata,
  readZipDirectory,
  readZipEntry,
} from "./audit_voxel_source_catalogue.mjs";

export const EXPECTED_SOURCE_ARCHIVE_SHA256 =
  "c1a720af75b16c3140f20cf384bb71e767d0a1461a34ac5be754bb6278b91119";

export const PRIVATE_MANIFEST_PATH =
  "imported_assets/blocks/owner-source-block-assets.json";

export const OWNER_SOURCE_BLOCK_ASSETS = Object.freeze([
  Object.freeze({
    source_path: "assets/models/block/oak_leaves.json",
    destination_path: "assets/models/block/oak_leaves.json",
    kind: "source_model",
    byte_size: 22718,
    sha256: "956cc9da8c572602a29e8873056e2e4680ed8d671e8986b8685681f144d5bf26",
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_leave.png",
    destination_path: "assets/textures/block/oak_leave.png",
    kind: "source_texture",
    byte_size: 53255,
    sha256: "171abafd4acd4795226adbc3b62acfb5490216b0eeabd1631a0d07fa971907a0",
    png: Object.freeze({ width: 236, height: 236, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_log.png",
    destination_path: "assets/textures/block/oak_log.png",
    kind: "source_texture",
    byte_size: 2176638,
    sha256: "2be8b71b744e0ce098bcfadf1ff7631993e7d59e7f2252130dc2a510230e6b1b",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 2 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_log_n.png",
    destination_path: "assets/textures/block/oak_log_n.png",
    kind: "source_texture",
    byte_size: 2601383,
    sha256: "07822ecdd079291cf87992996e8021480c6c5ad58507367ac25ad04df26e55d1",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_log_s.png",
    destination_path: "assets/textures/block/oak_log_s.png",
    kind: "source_texture",
    byte_size: 973927,
    sha256: "7621b4e83a36ea2c9459fd3b1ed42f4ad7f28bd3d409d9586d0c9a0c2e4ca9b3",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 2 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_log_top.png",
    destination_path: "assets/textures/block/oak_log_top.png",
    kind: "source_texture",
    byte_size: 2112271,
    sha256: "d586f2bad3fb9a8346a2507d36a622f29e8eea4aaa3fd13763cc1b045b83cdc9",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_log_top_n.png",
    destination_path: "assets/textures/block/oak_log_top_n.png",
    kind: "source_texture",
    byte_size: 2816311,
    sha256: "d104d9a6eb88dde635d1660bbb1727b3bc587a9290a8e772b4b14f8d5ac84ae6",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_log_top_s.png",
    destination_path: "assets/textures/block/oak_log_top_s.png",
    kind: "source_texture",
    byte_size: 692278,
    sha256: "f321b1fbdd1269fba620508098952289161ca8d3e55f6cb83ef258333b7620b0",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_planks.png",
    destination_path: "assets/textures/block/oak_planks.png",
    kind: "source_texture",
    byte_size: 6120117,
    sha256: "0180249d6208266e99bd0b2556a2d254ad09c07515317f7ec6385cfdbbdc4399",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 16, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_planks_n.png",
    destination_path: "assets/textures/block/oak_planks_n.png",
    kind: "source_texture",
    byte_size: 349224,
    sha256: "81cbaf1be8306790093b0f192bc711885a8a43164c3cf1af601d154daf9e3943",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 16, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/oak_planks_s.png",
    destination_path: "assets/textures/block/oak_planks_s.png",
    kind: "source_texture",
    byte_size: 1717233,
    sha256: "91265cbe35cc3128ec65a5a79f0bb431eedcbc54bed946d12456e615f5f62b54",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 16, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/sponge.png",
    destination_path: "assets/textures/block/sponge.png",
    kind: "source_texture",
    byte_size: 1187083,
    sha256: "707618037a06e009f97ce62c4fbfabddde90c5224f411e9299bd26ea2c5951e0",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/sponge_n.png",
    destination_path: "assets/textures/block/sponge_n.png",
    kind: "source_texture",
    byte_size: 3256396,
    sha256: "670a471c9d556d5d1a13ffa84b239cc24a96dfbef3ae90624841bb752f867f2e",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/sponge_s.png",
    destination_path: "assets/textures/block/sponge_s.png",
    kind: "source_texture",
    byte_size: 734669,
    sha256: "4c7149067591dab75d66612df1e4b4bb2c5e9b569097d47e5b6905f782741c4c",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/wet_sponge.png",
    destination_path: "assets/textures/block/wet_sponge.png",
    kind: "source_texture",
    byte_size: 1125101,
    sha256: "032215d150a0b64c07df6a6ed110f5553cb50f54fe65f38303f48c4b5ef961bd",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/wet_sponge_n.png",
    destination_path: "assets/textures/block/wet_sponge_n.png",
    kind: "source_texture",
    byte_size: 3256395,
    sha256: "e84474dec63c0bda21136f180219726c8d2a19419b856c805e17d37c85251925",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
  Object.freeze({
    source_path: "assets/textures/block/wet_sponge_s.png",
    destination_path: "assets/textures/block/wet_sponge_s.png",
    kind: "source_texture",
    byte_size: 954977,
    sha256: "b749c90110273d6adf25143158b298a852bad791f39844a65a9049531cee2919",
    png: Object.freeze({ width: 1024, height: 1024, bit_depth: 8, color_type: 6 }),
  }),
]);

function sha256(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function parseAndValidateOakLeavesModel(data) {
  let model;
  try {
    model = JSON.parse(data.toString("utf8").replace(/^\uFEFF/, ""));
  } catch (error) {
    throw new Error("Oak Leaves model JSON is invalid: " + error.message);
  }
  if (model.parent !== undefined && model.parent !== null) {
    throw new Error("Oak Leaves source model must remain parentless");
  }
  if (!Array.isArray(model.elements) || model.elements.length !== 34) {
    throw new Error("Oak Leaves source model must contain exactly 34 elements");
  }
  const faceCount = model.elements.reduce((count, element) =>
    count + Object.keys(element.faces ?? {}).length, 0);
  if (faceCount !== 204) {
    throw new Error("Oak Leaves source model must contain exactly 204 declared faces");
  }
  if (model.textures?.["0"] !== "block/oak_leave" ||
      model.textures?.particle !== "block/oak_leave") {
    throw new Error("Oak Leaves source model must reference the exact block/oak_leave texture");
  }
  for (const [elementIndex, element] of model.elements.entries()) {
    for (const [faceName, face] of Object.entries(element.faces ?? {})) {
      if (typeof face.texture !== "string" || !face.texture) {
        throw new Error("Oak Leaves element " + elementIndex + " face " + faceName + " has no texture token");
      }
      if (face.texture.startsWith("#") && !Object.hasOwn(model.textures ?? {}, face.texture.slice(1))) {
        throw new Error("Oak Leaves element " + elementIndex + " face " + faceName +
          " has unresolved texture token " + face.texture);
      }
    }
  }
  return {
    parent: null,
    element_count: model.elements.length,
    face_count: faceCount,
    texture_variables: Object.keys(model.textures ?? {}).sort(),
    albedo_reference: model.textures["0"],
    particle_reference: model.textures.particle,
  };
}

function assertSafeRelativePath(relativePath) {
  if (typeof relativePath !== "string" || !relativePath ||
      path.posix.isAbsolute(relativePath) || path.win32.isAbsolute(relativePath) ||
      relativePath.split(/[\\/]+/).some(part => part === ".." || part === ".")) {
    throw new Error("Unsafe relative asset path: " + relativePath);
  }
  return relativePath;
}

function assertNoSymlinkPath(root, relativePath) {
  const realRoot = fs.realpathSync(root);
  const segments = assertSafeRelativePath(relativePath).split(/[\\/]+/).filter(Boolean);
  let current = realRoot;
  for (let index = 0; index < segments.length; index++) {
    current = path.join(current, segments[index]);
    const relative = path.relative(realRoot, current);
    if (relative.startsWith("..") || path.isAbsolute(relative)) {
      throw new Error("Destination escapes project root: " + relativePath);
    }
    if (!fs.existsSync(current)) continue;
    const stat = fs.lstatSync(current);
    if (stat.isSymbolicLink()) throw new Error("Symbolic links are not allowed in destination paths: " + current);
    if (index < segments.length - 1 && !stat.isDirectory()) {
      throw new Error("Destination parent is not a directory: " + current);
    }
  }
  return current;
}

function ensureDirectory(root, relativeDirectory) {
  let current = fs.realpathSync(root);
  for (const segment of assertSafeRelativePath(relativeDirectory).split(/[\\/]+/).filter(Boolean)) {
    current = path.join(current, segment);
    if (!fs.existsSync(current)) fs.mkdirSync(current);
    const stat = fs.lstatSync(current);
    if (!stat.isDirectory() || stat.isSymbolicLink()) {
      throw new Error("Unsafe destination directory: " + current);
    }
  }
}

export function buildBlockSourceAssetPlan({
  archivePath,
  projectRoot,
  expectedArchiveSha256 = EXPECTED_SOURCE_ARCHIVE_SHA256,
  assetSpecs = OWNER_SOURCE_BLOCK_ASSETS,
  force = false,
}) {
  const archiveInputPath = path.resolve(archivePath);
  const archiveInputStat = fs.lstatSync(archiveInputPath);
  if (!archiveInputStat.isFile() || archiveInputStat.isSymbolicLink()) {
    throw new Error("Source archive must be a regular non-symlink file");
  }
  const archiveReal = fs.realpathSync(archiveInputPath);
  const archiveStat = fs.statSync(archiveReal);
  const project = fs.realpathSync(projectRoot);
  if (!fs.statSync(project).isDirectory()) throw new Error("ProjectRoot must be a directory");

  const sourceArchiveSha256 = crypto.createHash("sha256");
  const fd = fs.openSync(archiveReal, "r");
  try {
    const size = fs.fstatSync(fd).size;
    const chunk = Buffer.alloc(1024 * 1024);
    let offset = 0;
    while (offset < size) {
      const count = fs.readSync(fd, chunk, 0, Math.min(chunk.length, size - offset), offset);
      if (count <= 0) throw new Error("Short read while hashing source archive");
      sourceArchiveSha256.update(chunk.subarray(0, count));
      offset += count;
    }
  } finally {
    fs.closeSync(fd);
  }
  const observedArchiveSha256 = sourceArchiveSha256.digest("hex");
  if (expectedArchiveSha256 &&
      observedArchiveSha256 !== expectedArchiveSha256.toLowerCase()) {
    throw new Error("Source archive SHA-256 mismatch: expected " +
      expectedArchiveSha256 + ", observed " + observedArchiveSha256);
  }

  const zip = readZipDirectory(archiveReal);
  try {
    const entryMap = new Map();
    for (const entry of zip.entries) {
      if (entryMap.has(entry.name)) throw new Error("Duplicate ZIP member path: " + entry.name);
      entryMap.set(entry.name, entry);
    }

    const names = new Set();
    const files = [];
    let oakLeavesModel = null;
    for (const rawSpec of assetSpecs) {
      const spec = { ...rawSpec };
      assertSafeRelativePath(spec.source_path);
      assertSafeRelativePath(spec.destination_path);
      if (names.has(spec.source_path) || names.has(spec.destination_path)) {
        throw new Error("Duplicate source or destination path in asset specification");
      }
      names.add(spec.source_path);
      names.add(spec.destination_path);
      const entry = entryMap.get(spec.source_path);
      if (!entry || entry.isDirectory) {
        throw new Error("Required owner source asset is missing from archive: " + spec.source_path);
      }
      const data = readZipEntry(zip, entry);
      if (data.length !== spec.byte_size) {
        throw new Error(spec.source_path + ": expected " + spec.byte_size +
          " bytes, observed " + data.length);
      }
      const digest = sha256(data);
      if (digest !== spec.sha256) {
        throw new Error(spec.source_path + ": SHA-256 mismatch: expected " +
          spec.sha256 + ", observed " + digest);
      }

      let textureMetadata = null;
      let modelMetadata = null;
      if (spec.kind === "source_texture") {
        textureMetadata = pngMetadata(data);
        if (!textureMetadata.valid_png) {
          throw new Error(spec.source_path + ": invalid PNG: " +
            (textureMetadata.error ?? "invalid dimensions"));
        }
        for (const field of ["width", "height", "bit_depth", "color_type"]) {
          if (textureMetadata[field] !== spec.png[field]) {
            throw new Error(spec.source_path + ": PNG " + field + " mismatch: expected " +
              spec.png[field] + ", observed " + textureMetadata[field]);
          }
        }
      } else if (spec.source_path === "assets/models/block/oak_leaves.json") {
        modelMetadata = parseAndValidateOakLeavesModel(data);
        oakLeavesModel = modelMetadata;
      } else {
        throw new Error("Unsupported private source asset kind: " + spec.kind);
      }

      const destination = assertNoSymlinkPath(project, spec.destination_path);
      let status = "install";
      if (fs.existsSync(destination)) {
        const stat = fs.lstatSync(destination);
        if (!stat.isFile() || stat.isSymbolicLink()) {
          throw new Error("Existing destination is not a regular file: " + spec.destination_path);
        }
        const existingHash = sha256(fs.readFileSync(destination));
        if (existingHash === digest) status = "already_present";
        else if (force) status = "replace";
        else throw new Error("Destination already contains different bytes: " +
          spec.destination_path);
      }
      files.push({
        source_path: spec.source_path,
        destination_path: spec.destination_path,
        kind: spec.kind,
        byte_size: data.length,
        sha256: digest,
        status,
        texture_metadata: textureMetadata ? {
          width: textureMetadata.width,
          height: textureMetadata.height,
          bit_depth: textureMetadata.bit_depth,
          color_type: textureMetadata.color_type,
          pixel_format: textureMetadata.pixel_format,
          has_alpha_channel: textureMetadata.has_alpha_channel,
          has_trns_chunk: textureMetadata.has_trns_chunk,
        } : null,
        model_metadata: modelMetadata,
        content: data,
      });
    }

    if (!oakLeavesModel) {
      throw new Error("The exact Oak Leaves source model must be part of this import plan");
    }
    return {
      source_archive: {
        file_name: path.basename(archiveReal),
        byte_size: archiveStat.size,
        sha256: observedArchiveSha256,
      },
      model_validation: oakLeavesModel,
      files,
      manifest_path: PRIVATE_MANIFEST_PATH,
      policy: {
        source_only: true,
        vanilla_texture_fallback: false,
        invented_or_cross_block_substitutions: false,
        missing_source_block_action: "omit_block",
        archive_scope_only_absence: true,
      },
    };
  } finally {
    fs.closeSync(zip.fd);
  }
}

function writeFileAtomically(destination, data, replaceExisting = false) {
  const temporary = destination + ".import-" + crypto.randomUUID() + ".tmp";
  const backup = destination + ".backup-" + crypto.randomUUID();
  let backedUp = false;
  try {
    fs.writeFileSync(temporary, data, { flag: "wx" });
    if (fs.existsSync(destination)) {
      if (!replaceExisting) throw new Error("Destination appeared after planning: " + destination);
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

export function applyBlockSourceAssetPlan(plan, projectRoot) {
  const project = fs.realpathSync(projectRoot);
  const installed = [];
  for (const file of plan.files) {
    const parent = path.posix.dirname(file.destination_path);
    ensureDirectory(project, parent);
    const destination = assertNoSymlinkPath(project, file.destination_path);
    if (file.status === "already_present") {
      installed.push({ ...file, content: undefined, status: "already_present" });
      continue;
    }
    writeFileAtomically(destination, file.content, file.status === "replace");
    installed.push({
      source_path: file.source_path,
      destination_path: file.destination_path,
      kind: file.kind,
      byte_size: file.byte_size,
      sha256: file.sha256,
      status: file.status === "replace" ? "replaced" : "installed",
      texture_metadata: file.texture_metadata,
      model_metadata: file.model_metadata,
    });
  }

  const manifest = {
    schema_version: 1,
    generated_by: "scripts/install-private-block-source-assets.mjs",
    visibility: "local_private_unreleased",
    source_archive: plan.source_archive,
    policy: plan.policy,
    model_validation: plan.model_validation,
    files: installed,
    omissions_observed_in_archive: [
      { block_id: "minecraft:oak_sapling", source_texture_present: false },
      { block_id: "minecraft:brown_mushroom", source_texture_present: false },
      { block_id: "minecraft:red_mushroom", source_texture_present: false },
    ],
    omission_scope: "the pinned v1.16 ZIP only; separate owner texture directory was not inventoried by this import",
    note: "No vanilla or cross-block fallback is permitted. Archive-only absences are not claimed as global owner-source absences until all owner source roots are inventoried.",
  };
  const manifestDirectory = path.posix.dirname(plan.manifest_path);
  ensureDirectory(project, manifestDirectory);
  const manifestPath = assertNoSymlinkPath(project, plan.manifest_path);
  writeFileAtomically(
    manifestPath,
    Buffer.from(JSON.stringify(manifest, null, 2) + "\n", "utf8"),
    true,
  );
  return { installed, manifest_path: plan.manifest_path, manifest };
}

function parseArguments(argv) {
  const options = { apply: false, force: false };
  for (let index = 0; index < argv.length; index++) {
    const token = argv[index];
    if (token === "--apply") options.apply = true;
    else if (token === "--force") options.force = true;
    else if (token.startsWith("--")) {
      const key = token.slice(2).replaceAll("-", "_");
      const value = argv[++index];
      if (!value || value.startsWith("--")) throw new Error("Missing value for " + token);
      options[key] = value;
    } else throw new Error("Unexpected argument: " + token);
  }
  if (typeof options.archive !== "string" || typeof options.project_root !== "string") {
    throw new Error("Required options: --archive <path> --project-root <path>");
  }
  if (options.force && !options.apply) throw new Error("--force requires --apply");
  return options;
}

async function main() {
  const options = parseArguments(process.argv.slice(2));
  const plan = buildBlockSourceAssetPlan({
    archivePath: options.archive,
    projectRoot: options.project_root,
    force: options.force,
  });
  console.log("Verified owner source archive SHA-256: " + plan.source_archive.sha256);
  console.log("Source-only private block asset plan:");
  for (const file of plan.files) {
    console.log("  " + file.status.padEnd(14) + file.source_path + " -> " +
      file.destination_path + " sha256=" + file.sha256);
  }
  console.log("No vanilla textures or cross-block substitutions are included.");
  if (!options.apply) {
    console.log("Dry run only. No destination files changed. Re-run with --apply to stage locally.");
    return;
  }
  const result = applyBlockSourceAssetPlan(plan, options.project_root);
  console.log("Installed/retained " + result.installed.length + " source assets.");
  console.log("Private manifest: " + result.manifest_path);
  console.log("The source model and texture bytes remain Git-ignored and local-only.");
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error?.stack ?? String(error));
    process.exitCode = 1;
  });
}

[executed on device: ACER (3296f2bb-3fc7-421b-990b-ab1f19b316d5)]