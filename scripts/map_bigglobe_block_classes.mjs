import fs from "node:fs";
import zlib from "node:zlib";
import crypto from "node:crypto";
import path from "node:path";

const [classAuditPathArg, blockAssetsPathArg, yarnPathArg, outputPathArg] = process.argv.slice(2);
if (!classAuditPathArg || !blockAssetsPathArg || !yarnPathArg || !outputPathArg) {
  throw new Error("usage: node map_bigglobe_block_classes.mjs <class-audit.json> <block-assets.json> <yarn-tiny.gz> <output.json>");
}
const classAuditPath = path.resolve(classAuditPathArg);
const blockAssetsPath = path.resolve(blockAssetsPathArg);
const yarnPath = path.resolve(yarnPathArg);
const outputPath = path.resolve(outputPathArg);
const classAudit = JSON.parse(fs.readFileSync(classAuditPath, "utf8"));
const blockAssets = JSON.parse(fs.readFileSync(blockAssetsPath, "utf8"));
const yarnBytes = fs.readFileSync(yarnPath);
const yarnText = zlib.gunzipSync(yarnBytes).toString("utf8");
const lines = yarnText.split(/\r?\n/);

const classByIntermediary = new Map();
const officialToIntermediary = new Map();
const officialToNamed = new Map();
const intermediaryToNamed = new Map();
const intermediaryToOfficial = new Map();
const methodsByIntermediaryName = new Map();
const fieldsByIntermediaryName = new Map();

for (const line of lines) {
  const parts = line.split("\t");
  if (parts[0] === "CLASS" && parts.length >= 4) {
    const [, official, intermediary, named] = parts;
    const entry = { official, intermediary, named };
    classByIntermediary.set(intermediary, entry);
    officialToIntermediary.set(official, intermediary);
    officialToNamed.set(official, named);
    intermediaryToNamed.set(intermediary, named);
    intermediaryToOfficial.set(intermediary, official);
  } else if (parts[0] === "METHOD" && parts.length >= 6) {
    const [, officialOwner, officialDescriptor, officialName, intermediaryName, namedName] = parts;
    const intermediaryOwner = officialToIntermediary.get(officialOwner) ?? null;
    const ownerNamed = officialToNamed.get(officialOwner) ?? null;
    const entry = { officialOwner, intermediaryOwner, ownerNamed, officialDescriptor, officialName, intermediaryName, namedName };
    const values = methodsByIntermediaryName.get(intermediaryName) ?? [];
    values.push(entry);
    methodsByIntermediaryName.set(intermediaryName, values);
  } else if (parts[0] === "FIELD" && parts.length >= 6) {
    const [, officialOwner, officialDescriptor, officialName, intermediaryName, namedName] = parts;
    const intermediaryOwner = officialToIntermediary.get(officialOwner) ?? null;
    const ownerNamed = officialToNamed.get(officialOwner) ?? null;
    const entry = { officialOwner, intermediaryOwner, ownerNamed, officialDescriptor, officialName, intermediaryName, namedName };
    const values = fieldsByIntermediaryName.get(intermediaryName) ?? [];
    values.push(entry);
    fieldsByIntermediaryName.set(intermediaryName, values);
  }
}

function mapClassName(value) {
  if (!value) return null;
  const normalized = value.replaceAll(".", "/");
  const mapped = intermediaryToNamed.get(normalized);
  return mapped ? mapped.replaceAll("/", ".") : value;
}
function mapDescriptorIntermediary(descriptor) {
  return descriptor.replace(/Lnet\/minecraft\/class_\d+;/g, (token) => {
    const intermediary = token.slice(1, -1);
    const named = intermediaryToNamed.get(intermediary);
    return named ? "L" + named + ";" : token;
  });
}
function mapDescriptorOfficial(descriptor) {
  return descriptor.replace(/L([^;]+);/g, (token, official) => {
    const named = officialToNamed.get(official);
    return named ? "L" + named + ";" : token;
  });
}
function resolveMethod(rawName, descriptor) {
  if (!rawName?.startsWith("method_")) return {
    raw_name: rawName,
    named_name: rawName,
    mapping_status: "already_named_or_special",
    candidates: [],
  };
  const candidates = methodsByIntermediaryName.get(rawName) ?? [];
  const mappedDescriptor = mapDescriptorIntermediary(descriptor ?? "");
  const descriptorMatches = candidates.filter((candidate) =>
    mapDescriptorOfficial(candidate.officialDescriptor) === mappedDescriptor
  );
  const chosenPool = descriptorMatches.length > 0 ? descriptorMatches : candidates;
  const uniqueNames = [...new Set(chosenPool.map((candidate) => candidate.namedName))];
  return {
    raw_name: rawName,
    named_name: uniqueNames.length === 1 ? uniqueNames[0] : null,
    mapping_status: descriptorMatches.length === 1 ? "exact_descriptor_match" :
      uniqueNames.length === 1 ? "unique_intermediary_name" :
      candidates.length === 0 ? "no_yarn_mapping" : "ambiguous_mapping",
    mapped_descriptor: mappedDescriptor,
    candidates: chosenPool.map((candidate) => ({
      owner_intermediary: candidate.intermediaryOwner,
      owner_named: candidate.ownerNamed,
      named_name: candidate.namedName,
      official_descriptor: candidate.officialDescriptor,
      mapped_descriptor: mapDescriptorOfficial(candidate.officialDescriptor),
    })),
  };
}
function resolveField(rawName, descriptor) {
  if (!rawName?.startsWith("field_")) return {
    raw_name: rawName,
    named_name: rawName,
    mapping_status: "already_named_or_special",
    candidates: [],
  };
  const candidates = fieldsByIntermediaryName.get(rawName) ?? [];
  const mappedDescriptor = mapDescriptorIntermediary(descriptor ?? "");
  const descriptorMatches = candidates.filter((candidate) =>
    mapDescriptorOfficial(candidate.officialDescriptor) === mappedDescriptor
  );
  const chosenPool = descriptorMatches.length > 0 ? descriptorMatches : candidates;
  const uniqueNames = [...new Set(chosenPool.map((candidate) => candidate.namedName))];
  return {
    raw_name: rawName,
    named_name: uniqueNames.length === 1 ? uniqueNames[0] : null,
    mapping_status: descriptorMatches.length === 1 ? "exact_descriptor_match" :
      uniqueNames.length === 1 ? "unique_intermediary_name" :
      candidates.length === 0 ? "no_yarn_mapping" : "ambiguous_mapping",
    mapped_descriptor: mappedDescriptor,
    candidates: chosenPool.map((candidate) => ({
      owner_intermediary: candidate.intermediaryOwner,
      owner_named: candidate.ownerNamed,
      named_name: candidate.namedName,
      official_descriptor: candidate.officialDescriptor,
      mapped_descriptor: mapDescriptorOfficial(candidate.officialDescriptor),
    })),
  };
}
function mapClassEntry(entry) {
  return {
    ...entry,
    named_class: entry.class_name,
    named_superclass: mapClassName(entry.superclass),
    named_interfaces: (entry.interfaces ?? []).map(mapClassName),
    mapped_fields: (entry.fields ?? []).map((field) => ({
      ...field,
      named_name: resolveField(field.name, field.descriptor).named_name,
      mapping: resolveField(field.name, field.descriptor),
      named_descriptor: mapDescriptorIntermediary(field.descriptor ?? ""),
    })),
    mapped_methods: (entry.methods ?? []).map((method) => ({
      ...method,
      named_name: resolveMethod(method.name, method.descriptor).named_name,
      mapping: resolveMethod(method.name, method.descriptor),
      named_descriptor: mapDescriptorIntermediary(method.descriptor ?? ""),
    })),
  };
}

const mappedClassEntries = (classAudit.classes ?? []).map(mapClassEntry);
const classEntryByName = new Map(mappedClassEntries.map((entry) => [entry.class_name, entry]));
const familyByNamedClass = new Map([
  ["net.minecraft.block.FallingBlock", "gravity_block"],
  ["net.minecraft.block.SaplingBlock", "sapling"],
  ["net.minecraft.block.LeavesBlock", "leaves"],
  ["net.minecraft.block.SignBlock", "sign"],
  ["net.minecraft.block.WallSignBlock", "wall_sign"],
  ["net.minecraft.block.PressurePlateBlock", "pressure_plate"],
  ["net.minecraft.block.TrapdoorBlock", "trapdoor"],
  ["net.minecraft.block.StairsBlock", "stairs"],
  ["net.minecraft.block.SlabBlock", "slab"],
  ["net.minecraft.block.FenceBlock", "fence"],
  ["net.minecraft.block.FenceGateBlock", "fence_gate"],
  ["net.minecraft.block.DoorBlock", "door"],
  ["net.minecraft.block.PillarBlock", "axis_pillar"],
  ["net.minecraft.block.FlowerBlock", "flower"],
  ["net.minecraft.block.FlowerPotBlock", "potted_plant"],
  ["net.minecraft.block.BushBlock", "plant"],
  ["net.minecraft.block.DoublePlantBlock", "multi_block_plant"],
  ["net.minecraft.block.LiquidBlock", "fluid"],
  ["net.minecraft.block.AbstractCauldronBlock", "fluid_container"],
  ["net.minecraft.block.BuddingAmethystBlock", "budding_crystal"],
  ["net.minecraft.block.AmethystClusterBlock", "crystal_cluster"],
  ["net.minecraft.block.MagmaBlock", "magma"],
  ["net.minecraft.block.OreBlock", "ore"],
  ["net.minecraft.block.BlockWithEntity", "block_entity"],
  ["net.minecraft.block.Block", "base_block"],
]);
const registeredBlockSemantics = (blockAssets.registration_reconciliation?.registered_blocks ?? []).map((block) => {
  const constructorClass = block.concrete_block_class;
  const classEntry = constructorClass ? classEntryByName.get(constructorClass) ?? null : null;
  const namedConstructorClass = mapClassName(constructorClass);
  const namedSuperclass = classEntry ? mapClassName(classEntry.superclass) : null;
  const family = familyByNamedClass.get(namedConstructorClass) ??
    familyByNamedClass.get(namedSuperclass) ?? null;
  const methods = classEntry?.mapped_methods ?? [];
  const dynamicMethodNames = new Set([
    "randomTick", "scheduledTick", "neighborUpdate", "onPlaced", "onStateReplaced",
    "getPlacementState", "onUse", "onBlockBreakStart", "onEntityCollision", "onSteppedOn",
    "getTicker", "onBlockAdded", "onBroken", "onEntityLand", "onDestroyedOnLanding",
    "tryFillWithFluid", "getFluidState", "appendProperties", "getOutlineShape",
    "getCollisionShape", "getSidesShape", "onSyncedBlockEvent",
  ]);
  const dynamicEvidence = methods.filter((method) => dynamicMethodNames.has(method.named_name));
  return {
    ...block,
    named_constructor_class: namedConstructorClass,
    named_class_superclass: namedSuperclass,
    semantic_family_hint: family,
    source_custom_class: classEntry !== null,
    dynamic_method_evidence: dynamicEvidence.map((method) => ({
      raw_name: method.name,
      named_name: method.named_name,
      descriptor: method.descriptor,
      mapping_status: method.mapping?.mapping_status ?? null,
    })),
    source_behavior_review_status: classEntry
      ? "custom_class_requires_method_and_callsite_review"
      : family
        ? "vanilla_base_class_identified; inherited behavior contract still requires state/capability reconciliation"
        : "class_family_unresolved",
  };
});

const propertyConstants = classAudit.block_state_property_class ?? null;
const output = {
  schema_version: 1,
  mapping_source: {
    artifact: "net.fabricmc:yarn:1.19.2+build.28:v2",
    file_path: yarnPath,
    sha256: crypto.createHash("sha256").update(yarnBytes).digest("hex"),
    tiny_header: lines[0],
    namespaces: ["official", "intermediary", "named"],
    source_url: "https://maven.fabricmc.net/net/fabricmc/yarn/1.19.2%2Bbuild.28/yarn-1.19.2%2Bbuild.28-tiny.gz",
  },
  summary: {
    yarn_class_mappings: classByIntermediary.size,
    yarn_method_mappings: [...methodsByIntermediaryName.values()].reduce((sum, values) => sum + values.length, 0),
    source_custom_block_classes: mappedClassEntries.length,
    registered_bigglobe_blocks: registeredBlockSemantics.length,
    registered_blocks_with_named_constructor: registeredBlockSemantics.filter((entry) => entry.named_constructor_class !== entry.concrete_block_class).length,
    registered_blocks_with_custom_class_evidence: registeredBlockSemantics.filter((entry) => entry.source_custom_class).length,
    unresolved_class_families: registeredBlockSemantics.filter((entry) => !entry.semantic_family_hint).length,
  },
  block_state_constants_class: propertyConstants ? {
    ...propertyConstants,
    named_class: propertyConstants.class_name,
    named_superclass: mapClassName(propertyConstants.superclass),
    named_interfaces: (propertyConstants.interfaces ?? []).map(mapClassName),
    mapped_fields: (propertyConstants.fields ?? []).map((field) => ({
      ...field,
      named_descriptor: mapDescriptorIntermediary(field.descriptor ?? ""),
      mapping: resolveField(field.name, field.descriptor),
    })),
  } : null,
  custom_block_classes: mappedClassEntries,
  registered_blocks: registeredBlockSemantics,
};

fs.mkdirSync(path.dirname(outputPath), { recursive: true });
fs.writeFileSync(outputPath, JSON.stringify(output, null, 2) + "\n", "utf8");
process.stdout.write(JSON.stringify(output.summary, null, 2) + "\n");