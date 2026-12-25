import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";

import {
  OWNER_SOURCE_BLOCK_ASSETS,
  PRIVATE_MANIFEST_PATH,
  applyBlockSourceAssetPlan,
  buildBlockSourceAssetPlan,
} from "../install-private-block-source-assets.mjs";

function sha256(data) {
  return crypto.createHash("sha256").update(data).digest("hex");
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function storedZip(files) {
  const localParts = [];
  const centralParts = [];
  let offset = 0;
  for (const [name, value] of Object.entries(files)) {
    const fileName = Buffer.from(name, "utf8");
    const content = Buffer.from(value);
    const crc = crc32(content);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0, 6);
    local.writeUInt16LE(0, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(content.length, 18);
    local.writeUInt32LE(content.length, 22);
    local.writeUInt16LE(fileName.length, 26);
    local.writeUInt16LE(0, 28);
    localParts.push(local, fileName, content);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0, 8);
    central.writeUInt16LE(0, 10);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(content.length, 20);
    central.writeUInt32LE(content.length, 24);
    central.writeUInt16LE(fileName.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset, 42);
    centralParts.push(central, fileName);
    offset += local.length + fileName.length + content.length;
  }
  const centralDirectory = Buffer.concat(centralParts);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(0, 4);
  end.writeUInt16LE(0, 6);
  const count = Object.keys(files).length;
  end.writeUInt16LE(count, 8);
  end.writeUInt16LE(count, 10);
  end.writeUInt32LE(centralDirectory.length, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(0, 20);
  return Buffer.concat([...localParts, centralDirectory, end]);
}

function png(width, height, bitDepth, colorType) {
  const data = Buffer.alloc(33);
  Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]).copy(data, 0);
  data.writeUInt32BE(13, 8);
  data.write("IHDR", 12, "ascii");
  data.writeUInt32BE(width, 16);
  data.writeUInt32BE(height, 20);
  data[24] = bitDepth;
  data[25] = colorType;
  data[26] = 0;
  data[27] = 0;
  data[28] = 0;
  return data;
}

function oakLeavesModel() {
  const faces = Object.fromEntries(
    ["down", "up", "north", "south", "west", "east"].map(face => [
      face,
      { texture: "#0", uv: [0, 0, 16, 16] },
    ]),
  );
  return Buffer.from(JSON.stringify({
    parent: null,
    textures: { "0": "block/oak_leave", particle: "block/oak_leave" },
    elements: Array.from({ length: 34 }, (_, index) => ({
      from: [0, index % 16, 0],
      to: [16, (index % 16) + 1, 16],
      faces,
    })),
  }));
}

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "25124-private-source-blocks-"));
  const projectRoot = path.join(root, "project");
  fs.mkdirSync(projectRoot);
  const contents = {};
  let model = oakLeavesModel();

  for (const spec of OWNER_SOURCE_BLOCK_ASSETS) {
    if (spec.kind === "source_model") {
      contents[spec.source_path] = model;
    } else {
      contents[spec.source_path] = png(
        spec.png.width,
        spec.png.height,
        spec.png.bit_depth,
        spec.png.color_type,
      );
    }
  }

  const archiveBytes = storedZip(contents);
  const archivePath = path.join(root, "owner-source.zip");
  fs.writeFileSync(archivePath, archiveBytes);
  const assetSpecs = OWNER_SOURCE_BLOCK_ASSETS.map(spec => ({
    ...spec,
    byte_size: contents[spec.source_path].length,
    sha256: sha256(contents[spec.source_path]),
  }));
  return {
    root,
    projectRoot,
    archivePath,
    contents,
    assetSpecs,
    archiveSha256: sha256(archiveBytes),
  };
}

function cleanup(value) {
  fs.rmSync(value.root, { recursive: true, force: true });
}

test("owner source allowlist is exact, unique and includes only the audited block assets", () => {
  assert.equal(OWNER_SOURCE_BLOCK_ASSETS.length, 17);
  assert.equal(OWNER_SOURCE_BLOCK_ASSETS.filter(x => x.kind === "source_model").length, 1);
  assert.equal(OWNER_SOURCE_BLOCK_ASSETS.filter(x => x.kind === "source_texture").length, 16);
  const sources = OWNER_SOURCE_BLOCK_ASSETS.map(x => x.source_path);
  const destinations = OWNER_SOURCE_BLOCK_ASSETS.map(x => x.destination_path);
  assert.equal(new Set(sources).size, sources.length);
  assert.equal(new Set(destinations).size, destinations.length);
  assert.equal(OWNER_SOURCE_BLOCK_ASSETS.every(x => x.source_path === x.destination_path), true);
  assert.equal(OWNER_SOURCE_BLOCK_ASSETS.some(x => /oak_sapling|brown_mushroom|red_mushroom/.test(x.source_path)), false);
});

test("an archive symlink is rejected before hashing or ZIP reads", (t) => {
  const value = fixture();
  try {
    const symlinkPath = path.join(value.root, "source-alias.zip");
    try {
      fs.symlinkSync(value.archivePath, symlinkPath, "file");
    } catch (error) {
      if (["EPERM", "EACCES", "ENOTSUP"].includes(error.code)) {
        t.skip("file symlinks are unavailable in this Windows environment");
        return;
      }
      throw error;
    }
    assert.throws(() => buildBlockSourceAssetPlan({
      archivePath: symlinkPath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.archiveSha256,
      assetSpecs: value.assetSpecs,
    }), /regular non-symlink file/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
  } finally {
    cleanup(value);
  }
});

test("source-only plan is dry-run safe and preserves source image metadata", () => {
  const value = fixture();
  try {
    const plan = buildBlockSourceAssetPlan({
      archivePath: value.archivePath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.archiveSha256,
      assetSpecs: value.assetSpecs,
    });
    assert.equal(plan.files.length, 17);
    assert.equal(plan.files.every(file => file.status === "install"), true);
    assert.equal(plan.model_validation.parent, null);
    assert.equal(plan.model_validation.element_count, 34);
    assert.equal(plan.model_validation.face_count, 204);
    assert.deepEqual(plan.model_validation.texture_variables, ["0", "particle"]);
    assert.equal(plan.policy.vanilla_texture_fallback, false);
    assert.equal(plan.policy.missing_source_block_action, "omit_block");
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "imported_assets")), false);
    const planks = plan.files.find(file => file.source_path.endsWith("oak_planks.png"));
    assert.equal(planks.texture_metadata.bit_depth, 16);
    assert.equal(planks.texture_metadata.pixel_format, "rgba");
  } finally {
    cleanup(value);
  }
});

test("apply installs exact private source bytes and emits a local-only manifest", () => {
  const value = fixture();
  try {
    const plan = buildBlockSourceAssetPlan({
      archivePath: value.archivePath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.archiveSha256,
      assetSpecs: value.assetSpecs,
    });
    const result = applyBlockSourceAssetPlan(plan, value.projectRoot);
    assert.equal(result.installed.length, 17);
    for (const file of result.installed) {
      const destination = path.join(value.projectRoot, file.destination_path);
      assert.deepEqual(fs.readFileSync(destination), value.contents[file.source_path]);
      assert.equal(sha256(fs.readFileSync(destination)), file.sha256);
    }
    const manifestPath = path.join(value.projectRoot, PRIVATE_MANIFEST_PATH);
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    assert.equal(manifest.visibility, "local_private_unreleased");
    assert.equal(manifest.files.length, 17);
    assert.equal(manifest.policy.vanilla_texture_fallback, false);
    assert.equal(manifest.omission_scope.includes("separate owner texture directory"), true);
    assert.equal(manifest.omissions_observed_in_archive.some(x => x.block_id === "minecraft:oak_sapling"), true);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets/textures/block/oak_sapling.png")), false);
  } finally {
    cleanup(value);
  }
});

test("a changed archive member fails its pinned source hash before any installation", () => {
  const value = fixture();
  try {
    const changed = { ...value.contents, [OWNER_SOURCE_BLOCK_ASSETS[1].source_path]: png(12, 12, 8, 6) };
    const archiveBytes = storedZip(changed);
    fs.writeFileSync(value.archivePath, archiveBytes);
    assert.throws(() => buildBlockSourceAssetPlan({
      archivePath: value.archivePath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: sha256(archiveBytes),
      assetSpecs: value.assetSpecs,
    }), /SHA-256 mismatch/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
  } finally {
    cleanup(value);
  }
});

test("an absent allowlisted source entry fails closed instead of creating a placeholder", () => {
  const value = fixture();
  try {
    const missingPath = OWNER_SOURCE_BLOCK_ASSETS.at(-1).source_path;
    const changed = { ...value.contents };
    delete changed[missingPath];
    const archiveBytes = storedZip(changed);
    fs.writeFileSync(value.archivePath, archiveBytes);
    assert.throws(() => buildBlockSourceAssetPlan({
      archivePath: value.archivePath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: sha256(archiveBytes),
      assetSpecs: value.assetSpecs,
    }), /Required owner source asset is missing from archive/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
  } finally {
    cleanup(value);
  }
});

test("a destination conflict stops the entire plan before writing any source bytes", () => {
  const value = fixture();
  try {
    const conflict = path.join(value.projectRoot, "assets/textures/block/oak_leave.png");
    fs.mkdirSync(path.dirname(conflict), { recursive: true });
    fs.writeFileSync(conflict, Buffer.from("different owner-approved bytes"));
    assert.throws(() => buildBlockSourceAssetPlan({
      archivePath: value.archivePath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.archiveSha256,
      assetSpecs: value.assetSpecs,
    }), /Destination already contains different bytes/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets/models/block/oak_leaves.json")), false);
    assert.equal(fs.readFileSync(conflict, "utf8"), "different owner-approved bytes");
  } finally {
    cleanup(value);
  }
});

test("Oak Leaves model parent or texture identity drift is rejected", () => {
  const value = fixture();
  try {
    const alteredModel = {
      parent: "block/cube_all",
      textures: { "0": "block/oak_leave", particle: "block/oak_leave" },
      elements: JSON.parse(value.contents[OWNER_SOURCE_BLOCK_ASSETS[0].source_path].toString()).elements,
    };
    const modelBytes = Buffer.from(JSON.stringify(alteredModel));
    const changed = { ...value.contents, [OWNER_SOURCE_BLOCK_ASSETS[0].source_path]: modelBytes };
    const archiveBytes = storedZip(changed);
    fs.writeFileSync(value.archivePath, archiveBytes);
    const specs = value.assetSpecs.map(spec => spec.kind === "source_model"
      ? { ...spec, byte_size: modelBytes.length, sha256: sha256(modelBytes) }
      : spec);
    assert.throws(() => buildBlockSourceAssetPlan({
      archivePath: value.archivePath,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: sha256(archiveBytes),
      assetSpecs: specs,
    }), /must remain parentless/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
  } finally {
    cleanup(value);
  }
});

test("Oak Leaves configured albedo matches exact owner source path", () => {
  const config = JSON.parse(
    fs.readFileSync(new URL("../../data/blocks.json", import.meta.url), "utf8"),
  );
  const sourceTexture = OWNER_SOURCE_BLOCK_ASSETS.find(
    asset => asset.source_path === "assets/textures/block/oak_leave.png",
  );
  assert.ok(sourceTexture, "the exact owner Oak Leaves texture must remain allowlisted");
  assert.equal(
    config.blocks.oak_leaves.textures.albedo,
    sourceTexture.destination_path.replace(/^assets\\//, ""),
  );
});
