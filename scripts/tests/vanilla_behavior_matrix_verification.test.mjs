import test from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import {
  serializeStableJson,
  writeOrCheckStableJson,
} from "../vanilla_behavior_matrix_output.mjs";
import { verifyVanillaBehaviorMatrixBytes } from "../vanilla_behavior_matrix_verification.mjs";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

function sampleMatrix(count = 3) {
  const blocks = [];
  const classes = ["static", "dynamic", "unresolved"];
  for (let index = 0; index < count; index++) {
    blocks.push({
      block_id: "minecraft:block_" + index,
      concrete_class: { class_resolution_status: "resolved" },
      behavior: {
        classification: classes[index % classes.length],
        handler_families: [],
        unmapped_method_candidates: index === 1
          ? [{ mapping_resolution: "ambiguous_mapping" }]
          : [],
      },
      runtime_status: "audited_source_semantics_only_not_admitted_to_runtime_registry",
    });
  }
  const unmappedCount = blocks.reduce((sum, row) => sum + row.behavior.unmapped_method_candidates.length, 0);
  const unmappedBlocks = blocks.filter((row) => row.behavior.unmapped_method_candidates.length > 0).length;
  const counts = { static: 0, dynamic: 0, unresolved: 0 };
  for (const block of blocks) counts[block.behavior.classification]++;
  return {
    schema_version: 1,
    inventory_kind: "minecraft_1_19_2_vanilla_block_behavior_classification",
    summary: {
      block_registry_records: count,
      unique_registered_block_ids: count,
      static_blocks: counts.static,
      dynamic_blocks: counts.dynamic,
      unresolved_blocks: counts.unresolved,
      blocks_with_unmapped_method_mapping_candidates: unmappedBlocks,
      unmapped_specialized_method_mapping_candidates: unmappedCount,
    },
    blocks,
  };
}

test("matrix verification proves exact row/identity coverage and keeps the source-only admission boundary", () => {
  const matrix = sampleMatrix(3);
  const bytes = Buffer.from(serializeStableJson(matrix));
  const digest = crypto.createHash("sha256").update(bytes).digest("hex");
  const result = verifyVanillaBehaviorMatrixBytes(bytes, { expectedSha256: digest, expectedRows: 3 });
  assert.equal(result.passed, true);
  assert.equal(result.rows, 3);
  assert.equal(result.unique_ids, 3);
  assert.equal(result.ambiguous_method_candidates, 1);
  assert.equal(result.runtime_admission_changes, 0);
});

test("matrix verification rejects a mismatched digest, duplicate ID and incomplete row count", () => {
  const matrix = sampleMatrix(3);
  matrix.blocks[2].block_id = matrix.blocks[1].block_id;
  const bytes = Buffer.from(serializeStableJson(matrix));
  const result = verifyVanillaBehaviorMatrixBytes(bytes, { expectedSha256: "f".repeat(64), expectedRows: 4 });
  assert.equal(result.passed, false);
  assert.ok(result.issues.includes("matrix_sha256_mismatch"));
  assert.ok(result.issues.includes("duplicate_block_ids"));
  assert.ok(result.issues.includes("block_row_count_mismatch"));
});

test("matrix verification rejects runtime admission and incomplete classification summaries", () => {
  const matrix = sampleMatrix(3);
  matrix.blocks[0].runtime_status = "available";
  matrix.summary.dynamic_blocks++;
  const bytes = Buffer.from(serializeStableJson(matrix));
  const digest = crypto.createHash("sha256").update(bytes).digest("hex");
  const result = verifyVanillaBehaviorMatrixBytes(bytes, { expectedSha256: digest, expectedRows: 3 });
  assert.equal(result.passed, false);
  assert.ok(result.issues.includes("runtime_admission_boundary_changed"));
  assert.ok(result.issues.includes("classification_summary_mismatch"));
});

test("deterministic JSON --check accepts identical bytes and refuses to replace drifted output", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "vanilla-matrix-output-"));
  const output = path.join(root, "matrix.json");
  try {
    const value = { z: 1, a: { fixed: true } };
    const written = writeOrCheckStableJson(output, value);
    assert.equal(written.checked, false);
    const original = fs.readFileSync(output, "utf8");
    const checked = writeOrCheckStableJson(output, value, { check: true });
    assert.equal(checked.checked, true);
    assert.equal(fs.readFileSync(output, "utf8"), original);
    assert.throws(
      () => writeOrCheckStableJson(output, { z: 2 }, { check: true }),
      /byte mismatch/,
    );
    assert.equal(fs.readFileSync(output, "utf8"), original);
    assert.throws(
      () => writeOrCheckStableJson(path.join(root, "missing.json"), value, { check: true }),
      /missing/,
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("the verifier accepts exactly 933 unique registry identities without implying runtime admission", () => {
  const matrix = sampleMatrix(933);
  const bytes = Buffer.from(serializeStableJson(matrix));
  const digest = crypto.createHash("sha256").update(bytes).digest("hex");
  const result = verifyVanillaBehaviorMatrixBytes(bytes, { expectedSha256: digest, expectedRows: 933 });
  assert.equal(result.passed, true);
  assert.equal(result.rows, 933);
  assert.equal(result.unique_ids, 933);
  assert.equal(result.runtime_admission_changes, 0);
});
