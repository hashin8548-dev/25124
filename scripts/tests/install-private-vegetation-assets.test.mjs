import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";

import {
  SOURCE_MODEL_PATHS,
  SOURCE_FLOWER_TEXTURES,
  applyVegetationAssetPlan,
  buildVegetationAssetPlan,
} from "../install-private-vegetation-assets.mjs";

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
  for (const [name, contentValue] of Object.entries(files)) {
    const fileName = Buffer.from(name, "utf8");
    const content = Buffer.from(contentValue);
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

function pngWithAlpha(width = 4, height = 4) {
  const data = Buffer.alloc(33);
  Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]).copy(data, 0);
  data.writeUInt32BE(13, 8);
  data.write("IHDR", 12, "ascii");
  data.writeUInt32BE(width, 16);
  data.writeUInt32BE(height, 20);
  data[24] = 8;
  data[25] = 6;
  data[26] = 0;
  data[27] = 0;
  data[28] = 0;
  return data;
}

function fixtureModel(texture, unresolvedFaceCount, elementCount) {
  const elements = Array.from({ length: elementCount }, (_, elementIndex) => {
    const missing = elementIndex < unresolvedFaceCount;
    return {
      from: [0, 0, 8],
      to: [16, 16, 8],
      rotation: { origin: [8, 8, 8], axis: "y", angle: 22.5, rescale: true },
      faces: {
        down: {
          texture: missing ? "#missing" : "#0",
          uv: missing ? [0, 0, 0, 0] : [0, 0, 16, 16],
        },
        up: { texture: "#0", uv: [0, 0, 16, 16] },
        north: { texture: "#0", uv: [0, 0, 16, 16], rotation: 90 },
        south: { texture: "#0", uv: [0, 0, 16, 16] },
        west: { texture: "#0", uv: [0, 0, 16, 16] },
        east: { texture: "#0", uv: [0, 0, 16, 16] },
      },
    };
  });
  return Buffer.from(JSON.stringify({
    parent: "block/block",
    textures: { "0": "block/" + texture },
    elements,
  }));
}

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "25124-vegetation-import-"));
  const projectRoot = path.join(root, "project");
  const sourceTextureRoot = path.join(root, "source-textures");
  fs.mkdirSync(projectRoot);
  fs.mkdirSync(sourceTextureRoot);
  const textures = Object.fromEntries(SOURCE_FLOWER_TEXTURES.map((name, index) => [
    "assets/minecraft/textures/block/" + name,
    pngWithAlpha(8 + index, 8 + index),
  ]));
  const archiveMembers = {
    ...textures,
    [SOURCE_MODEL_PATHS[0]]: fixtureModel("dandelion", 0, 47),
    [SOURCE_MODEL_PATHS[1]]: fixtureModel("poppy", 16, 26),
  };
  const archiveBytes = storedZip(archiveMembers);
  const archivePath = path.join(root, "source-assets.zip");
  fs.writeFileSync(archivePath, archiveBytes);
  const localTexture = textures["assets/minecraft/textures/block/dandelion.png"];
  fs.writeFileSync(path.join(sourceTextureRoot, "dandelion.png"), localTexture);
  return {
    root, projectRoot, sourceTextureRoot, archivePath,
    expectedArchiveSha256: crypto.createHash("sha256").update(archiveBytes).digest("hex"),
    archiveMembers,
  };
}

function cleanup(value) {
  fs.rmSync(value.root, { recursive: true, force: true });
}

test("private vegetation source plan is dry-run safe and prefers matching local texture copies", () => {
  const value = fixture();
  try {
    const plan = buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.expectedArchiveSha256,
    });
    assert.equal(plan.files.length, 10);
    assert.equal(plan.files.find(file => file.source_path.endsWith("/dandelion.png")).source_kind,
      "local_source_texture_root");
    assert.equal(plan.models[SOURCE_MODEL_PATHS[0]].element_count, 47);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[0]].face_count, 282);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[0]].zero_thickness_element_count, 47);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[0]].unresolved_local_texture_face_count, 0);
    const dandelionNorthFace = plan.models[SOURCE_MODEL_PATHS[0]].face_references.find(face => face.face === "north");
    assert.equal(dandelionNorthFace.uv_area, 256);
    assert.equal(dandelionNorthFace.uv_rotation_degrees, 90);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[1]].element_count, 26);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[1]].face_count, 156);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[1]].zero_thickness_element_count, 26);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[1]].unresolved_local_texture_face_count, 16);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[1]].degenerate_uv_face_count, 16);
    assert.equal(plan.models[SOURCE_MODEL_PATHS[1]].unresolved_local_texture_variables.includes("#missing"), true);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "imported_assets")), false);
  } finally {
    cleanup(value);
  }
});

test("private asset apply installs only the allowlisted models and source textures plus a local manifest", () => {
  const value = fixture();
  try {
    const plan = buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.expectedArchiveSha256,
    });
    const result = applyVegetationAssetPlan(plan, value.projectRoot);
    assert.equal(result.installed.length, 10);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets/models/block/dandelion.json")), true);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets/models/block/poppy.json")), true);
    for (const name of SOURCE_FLOWER_TEXTURES) {
      const destination = path.join(value.projectRoot, "assets/textures/block", name);
      assert.deepEqual(fs.readFileSync(destination), value.archiveMembers["assets/minecraft/textures/block/" + name]);
    }
    const manifest = JSON.parse(fs.readFileSync(
      path.join(value.projectRoot, result.manifest_path), "utf8"
    ));
    assert.equal(manifest.visibility, "local_private_unreleased");
    assert.equal(manifest.files.length, 10);
    assert.equal(manifest.models[SOURCE_MODEL_PATHS[1]].unresolved_local_texture_variables.includes("#missing"), true);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "unrelated.png")), false);
  } finally {
    cleanup(value);
  }
});

test("a destination conflict is detected before any source asset is written", () => {
  const value = fixture();
  try {
    const conflictPath = path.join(value.projectRoot, "assets/textures/block/poppy.png");
    fs.mkdirSync(path.dirname(conflictPath), { recursive: true });
    fs.writeFileSync(conflictPath, Buffer.from("different local artwork"));
    assert.throws(() => buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.expectedArchiveSha256,
    }), /Destination already contains different bytes/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets/models/block/dandelion.json")), false);
    assert.equal(fs.existsSync(conflictPath), true);
  } finally {
    cleanup(value);
  }
});

test("local and archive copies with different bytes fail closed", () => {
  const value = fixture();
  try {
    fs.writeFileSync(path.join(value.sourceTextureRoot, "dandelion.png"), pngWithAlpha(99, 99));
    assert.throws(() => buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.expectedArchiveSha256,
    }), /Local and archive source copies differ/);
  } finally {
    cleanup(value);
  }
});

test("source archive fingerprint mismatch is rejected before import", () => {
  const value = fixture();
  try {
    assert.throws(() => buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: "00".repeat(32),
    }), /Source archive SHA-256 mismatch/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
  } finally {
    cleanup(value);
  }
});

test("force replacement uses the validated plan and preserves the new destination bytes", () => {
  const value = fixture();
  try {
    const destination = path.join(value.projectRoot, "assets/textures/block/poppy.png");
    fs.mkdirSync(path.dirname(destination), { recursive: true });
    fs.writeFileSync(destination, Buffer.from("old private map"));
    const plan = buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: value.expectedArchiveSha256,
      force: true,
    });
    const poppy = plan.files.find(file => file.destination_path.endsWith("/poppy.png"));
    assert.equal(poppy.status, "replace");
    applyVegetationAssetPlan(plan, value.projectRoot);
    assert.deepEqual(fs.readFileSync(destination), value.archiveMembers["assets/minecraft/textures/block/poppy.png"]);
    assert.equal(fs.readdirSync(path.dirname(destination)).some(name => name.includes(".backup-")), false);
  } finally {
    cleanup(value);
  }
});

test("source model structure drift is rejected before any asset import", () => {
  const value = fixture();
  try {
    const mismatchedMembers = {
      ...value.archiveMembers,
      [SOURCE_MODEL_PATHS[0]]: fixtureModel("dandelion", 0, 46),
    };
    const bytes = storedZip(mismatchedMembers);
    fs.writeFileSync(value.archivePath, bytes);
    const digest = crypto.createHash("sha256").update(bytes).digest("hex");
    assert.throws(() => buildVegetationAssetPlan({
      archivePath: value.archivePath,
      sourceTextureRoot: value.sourceTextureRoot,
      projectRoot: value.projectRoot,
      expectedArchiveSha256: digest,
    }), /element_count differs from the audited source model structure/);
    assert.equal(fs.existsSync(path.join(value.projectRoot, "assets")), false);
  } finally {
    cleanup(value);
  }
});
