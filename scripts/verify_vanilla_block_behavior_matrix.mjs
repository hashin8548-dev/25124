#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { readVanillaBehaviorSourceLock } from "./vanilla_behavior_source_inputs.mjs";
import { verifyVanillaBehaviorMatrixBytes } from "./vanilla_behavior_matrix_verification.mjs";

const lock = readVanillaBehaviorSourceLock();
const matrixPath = process.argv[2] ?? lock.expected_behavior_matrix.path;
const bytes = fs.readFileSync(path.resolve(matrixPath));
const result = verifyVanillaBehaviorMatrixBytes(bytes, {
  expectedSha256: lock.expected_behavior_matrix.sha256,
  expectedRows: lock.expected_behavior_matrix.registry_record_count,
});
process.stdout.write(JSON.stringify({ matrix_path: matrixPath, ...result }, null, 2) + "\n");
if (!result.passed) process.exitCode = 1;
