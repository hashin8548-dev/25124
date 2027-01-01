import fs from "node:fs";
import path from "node:path";

export function serializeStableJson(value) {
  return JSON.stringify(value, null, 2) + "\n";
}

export function writeOrCheckStableJson(outputPath, value, { check = false } = {}) {
  const contents = serializeStableJson(value);
  if (check) {
    if (!fs.existsSync(outputPath)) {
      throw new Error("expected deterministic output is missing: " + outputPath);
    }
    const actual = fs.readFileSync(outputPath, "utf8");
    if (actual !== contents) {
      throw new Error("deterministic output byte mismatch: " + outputPath);
    }
    return { checked: true, bytes: Buffer.byteLength(contents, "utf8") };
  }
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  const temporaryPath = outputPath + ".tmp";
  fs.writeFileSync(temporaryPath, contents, "utf8");
  fs.renameSync(temporaryPath, outputPath);
  return { checked: false, bytes: Buffer.byteLength(contents, "utf8") };
}
