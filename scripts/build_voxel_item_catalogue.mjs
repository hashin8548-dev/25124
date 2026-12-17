#!/usr/bin/env node
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const projectRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const sourceRoot = resolve(projectRoot, "target/voxel-catalogue-reference/prismarine/data/pc/1.19.2");
const outputPath = resolve(projectRoot, "data/voxel_item_catalogue.json");
const pins = {
  "items.json": "6a535ac8736674d0d132d5042dd0ab8408bb491a",
  "materials.json": "409d30e4cdeafb0d995b8cc0b396ef0de62239b2",
  "enchantments.json": "478207bcedc17282e557355a715180974678bdb8",
};

function gitBlobSha1(bytes) {
  const header = Buffer.from("blob " + bytes.length + "\0", "utf8");
  return createHash("sha1").update(header).update(bytes).digest("hex");
}

function fnv1a64(bytes) {
  let hash = 0xcbf29ce484222325n;
  for (const byte of bytes) {
    hash ^= BigInt(byte);
    hash = BigInt.asUintN(64, hash * 0x100000001b3n);
  }
  return hash.toString(16).padStart(16, "0");
}

function readPinnedJson(name) {
  const bytes = readFileSync(resolve(sourceRoot, name));
  const actual = gitBlobSha1(bytes);
  if (actual !== pins[name]) {
    throw new Error(name + " Git blob SHA-1 mismatch: expected " + pins[name] + ", got " + actual);
  }
  return JSON.parse(bytes.toString("utf8"));
}

const items = readPinnedJson("items.json");
const materials = readPinnedJson("materials.json");
const enchantments = readPinnedJson("enchantments.json");
const byId = new Map();
const byName = new Map();
for (const item of items) {
  if (!Number.isSafeInteger(item.id) || item.id < 0 || typeof item.name !== "string" ||
      !item.name || byId.has(item.id) || byName.has(item.name)) {
    throw new Error("Invalid or duplicate item registry identity: " + JSON.stringify(item));
  }
  if (item.maxDurability !== undefined &&
      (!Number.isSafeInteger(item.maxDurability) || item.maxDurability < 0)) {
    throw new Error("Invalid maximum durability for item " + item.name);
  }
  byId.set(item.id, item);
  byName.set(item.name, item);
}

const speedsByItemId = new Map();
for (const [material, records] of Object.entries(materials)) {
  for (const [numericIdText, speed] of Object.entries(records)) {
    const numericId = Number(numericIdText);
    const item = byId.get(numericId);
    if (!item || !Number.isFinite(speed) || speed <= 0) {
      throw new Error("Invalid material mining-speed reference " + material + "/" + numericIdText);
    }
    const speeds = speedsByItemId.get(numericId) ?? {};
    speeds[material] = speed;
    speedsByItemId.set(numericId, speeds);
  }
}

const entries = items.map((item) => ({
  id: "minecraft:" + item.name,
  numeric_id: item.id,
  display_name: item.displayName,
  max_stack_size: item.stackSize,
  ...(item.maxDurability > 0 ? { max_durability: item.maxDurability } : {}),
  enchant_categories: [...(item.enchantCategories ?? [])],
  repair_with: (item.repairWith ?? []).map((name) => {
    if (!byName.has(name)) throw new Error(item.name + " references unknown repair item " + name);
    return "minecraft:" + name;
  }),
  dig_speed_by_material: speedsByItemId.get(item.id) ?? {},
}));

const enchantmentEntries = enchantments.map((enchantment) => ({
  id: "minecraft:" + enchantment.name,
  numeric_id: enchantment.id,
  display_name: enchantment.displayName,
  max_level: enchantment.maxLevel,
  category: enchantment.category,
  exclude: (enchantment.exclude ?? []).map((name) => "minecraft:" + name),
  treasure_only: enchantment.treasureOnly,
  curse: enchantment.curse,
}));

const document = {
  schema_version: 2,
  target_minecraft_version: "1.19.2",
  source: {
    repository: "PrismarineJS/minecraft-data",
    ref: "master",
    items_path: "data/pc/1.19.2/items.json",
    items_git_blob_sha1: pins["items.json"],
    materials_path: "data/pc/1.19.2/materials.json",
    materials_git_blob_sha1: pins["materials.json"],
    enchantments_path: "data/pc/1.19.2/enchantments.json",
    enchantments_git_blob_sha1: pins["enchantments.json"],
    authority: "Pinned version-specific item/material/enchantment metadata. Numeric registry IDs remain source reconciliation evidence only; runtime identities and persisted stacks use canonical namespaced IDs.",
  },
  summary: {
    item_count: entries.length,
    unique_numeric_ids: byId.size,
    unique_namespaced_ids: byName.size,
    mining_speed_assignments: [...speedsByItemId.values()].reduce((count, speeds) => count + Object.keys(speeds).length, 0),
    tool_items_with_speed_data: speedsByItemId.size,
    enchantment_count: enchantmentEntries.length,
    air_item_id: "minecraft:air",
  },
  entries,
  enchantments: enchantmentEntries,
};

const output = Buffer.from(JSON.stringify(document, null, 2) + "\n", "utf8");
const itemFnv = fnv1a64(output);
if (process.argv.includes("--check")) {
  const current = readFileSync(outputPath);
  if (!current.equals(output)) {
    console.error("data/voxel_item_catalogue.json differs from pinned source generation");
    process.exitCode = 1;
  } else {
    console.log("item catalogue is current");
  }
} else {
  writeFileSync(outputPath, output);
  console.log("wrote data/voxel_item_catalogue.json");
}
console.log(JSON.stringify({
  item_count: entries.length,
  enchantment_count: enchantmentEntries.length,
  mining_speed_assignments: document.summary.mining_speed_assignments,
  sha256: createHash("sha256").update(output).digest("hex"),
  fnv1a64: itemFnv,
}, null, 2));
