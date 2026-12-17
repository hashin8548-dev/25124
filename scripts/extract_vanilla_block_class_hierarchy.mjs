import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { readZipDirectory, readZipEntry } from "./audit_voxel_source_catalogue.mjs";

const [jarArg, sourceRootArg, classAuditArg, manifestArg] = process.argv.slice(2);
if (!jarArg || !sourceRootArg || !classAuditArg || !manifestArg) {
  throw new Error("usage: node extract_vanilla_block_class_hierarchy.mjs <client.jar> <source-root> <class-audit.json> <manifest.json>");
}
const jarPath = path.resolve(jarArg);
const sourceRoot = path.resolve(sourceRootArg);
const classRoot = path.join(sourceRoot, "builderb0y", "bigglobe", "blocks");
const classAuditPath = path.resolve(classAuditArg);
const manifestPath = path.resolve(manifestArg);
const classAudit = JSON.parse(fs.readFileSync(classAuditPath, "utf8"));
const manifest = fs.existsSync(manifestPath)
  ? JSON.parse(fs.readFileSync(manifestPath, "utf8"))
  : {
      minecraft_client_jar_sha256: crypto.createHash("sha256").update(fs.readFileSync(jarPath)).digest("hex"),
      seed_registry_class: "cju",
      entries: [],
    };
if (manifest.minecraft_client_jar_sha256 !== crypto.createHash("sha256").update(fs.readFileSync(jarPath)).digest("hex")) {
  throw new Error("Pinned Minecraft client JAR hash mismatch");
}
const already = new Set(manifest.entries.filter(entry => entry.status === "extracted").map(entry => entry.class_name));
const classNames = new Set();
for (const entry of classAudit.classes ?? []) {
  if (entry.superclass) classNames.add(entry.superclass);
  for (const iface of entry.interfaces ?? []) classNames.add(iface);
}
const additions = [];
const zip = readZipDirectory(jarPath);
try {
  for (const className of [...classNames].sort()) {
    if (already.has(className)) continue;
    if (!/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(className)) continue;
    const entryName = className + ".class";
    const entry = zip.entries.find(candidate => candidate.name === entryName);
    if (!entry) continue;
    const bytes = readZipEntry(zip, entry);
    const fileName = className + ".class";
    const outputPath = path.join(classRoot, fileName);
    fs.writeFileSync(outputPath, bytes);
    const record = {
      class_name: className,
      entry: entryName,
      status: "extracted",
      byte_size: bytes.length,
      sha256: crypto.createHash("sha256").update(bytes).digest("hex"),
      staging_path: outputPath,
      extraction_reason: "superclass_or_interface_of_a_class_referenced_by_the_vanilla_Block_registry",
    };
    manifest.entries.push(record);
    additions.push(record);
    already.add(className);
  }
} finally {
  fs.closeSync(zip.fd);
}
const unique = new Map(manifest.entries.map(entry => [entry.class_name, entry]));
manifest.entries = [...unique.values()].sort((a, b) => a.class_name.localeCompare(b.class_name));
manifest.summary = {
  extracted_class_files: manifest.entries.filter(entry => entry.status === "extracted").length,
  cumulative_superclasses_and_interfaces: manifest.entries.filter(entry => entry.extraction_reason).length,
  newly_extracted_this_pass: additions.length,
};
fs.mkdirSync(path.dirname(manifestPath), { recursive: true });
fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", "utf8");
process.stdout.write(JSON.stringify(manifest.summary, null, 2) + "\n");
