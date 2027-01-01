import crypto from "node:crypto";

export function verifyVanillaBehaviorMatrixBytes(bytes, {
  expectedSha256,
  expectedRows = 933,
} = {}) {
  const data = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes);
  const actualSha256 = crypto.createHash("sha256").update(data).digest("hex");
  const issues = [];
  if (!/^[a-f0-9]{64}$/i.test(expectedSha256 ?? "")) {
    issues.push("expected_sha256_missing_or_invalid");
  } else if (actualSha256 !== expectedSha256.toLowerCase()) {
    issues.push("matrix_sha256_mismatch");
  }

  let matrix = null;
  try {
    matrix = JSON.parse(data.toString("utf8"));
  } catch {
    issues.push("matrix_json_invalid");
  }
  if (!matrix) {
    return { passed: false, actual_sha256: actualSha256, issues };
  }

  if (matrix.schema_version !== 1 ||
      matrix.inventory_kind !== "minecraft_1_19_2_vanilla_block_behavior_classification") {
    issues.push("matrix_identity_invalid");
  }
  const blocks = matrix.blocks;
  if (!Array.isArray(blocks)) {
    issues.push("blocks_array_missing");
    return { passed: false, actual_sha256: actualSha256, issues };
  }

  const ids = blocks.map((block) => block?.block_id);
  const uniqueIds = new Set(ids);
  if (blocks.length !== expectedRows) issues.push("block_row_count_mismatch");
  if (uniqueIds.size !== ids.length) issues.push("duplicate_block_ids");
  if (ids.some((id) => typeof id !== "string" || !/^minecraft:[a-z0-9_]+$/.test(id))) {
    issues.push("invalid_or_unqualified_block_id");
  }

  const classifications = { static: 0, dynamic: 0, unresolved: 0 };
  let unmappedMethodCandidates = 0;
  let ambiguousMethodCandidates = 0;
  let nonSourceOnlyRows = 0;
  for (const block of blocks) {
    const classification = block?.behavior?.classification;
    if (!Object.hasOwn(classifications, classification)) {
      issues.push("invalid_behavior_classification");
    } else {
      classifications[classification]++;
    }
    if (block?.runtime_status !== "audited_source_semantics_only_not_admitted_to_runtime_registry") {
      nonSourceOnlyRows++;
    }
    const unmapped = block?.behavior?.unmapped_method_candidates;
    if (!Array.isArray(unmapped)) {
      issues.push("unmapped_method_candidates_missing");
    } else {
      unmappedMethodCandidates += unmapped.length;
      ambiguousMethodCandidates += unmapped.filter((item) => item.mapping_resolution === "ambiguous_mapping").length;
    }
  }
  if (nonSourceOnlyRows > 0) issues.push("runtime_admission_boundary_changed");
  if (Object.values(classifications).reduce((sum, value) => sum + value, 0) !== blocks.length) {
    issues.push("classification_partition_incomplete");
  }

  const summary = matrix.summary ?? {};
  if (summary.block_registry_records !== expectedRows) issues.push("registry_record_count_mismatch");
  if (summary.unique_registered_block_ids !== expectedRows) issues.push("unique_registry_id_count_mismatch");
  if (summary.static_blocks !== classifications.static ||
      summary.dynamic_blocks !== classifications.dynamic ||
      summary.unresolved_blocks !== classifications.unresolved) {
    issues.push("classification_summary_mismatch");
  }
  const computedUnmappedBlocks = blocks.filter((block) =>
    (block?.behavior?.unmapped_method_candidates?.length ?? 0) > 0
  ).length;
  if (summary.blocks_with_unmapped_method_mapping_candidates !== computedUnmappedBlocks) {
    issues.push("unmapped_mapping_summary_mismatch");
  }
  if (summary.unmapped_specialized_method_mapping_candidates !== unmappedMethodCandidates) {
    issues.push("unmapped_mapping_candidate_count_mismatch");
  }

  return {
    passed: issues.length === 0,
    expected_sha256: expectedSha256 ?? null,
    actual_sha256: actualSha256,
    expected_rows: expectedRows,
    rows: blocks.length,
    unique_ids: uniqueIds.size,
    classifications,
    unmapped_method_candidates: unmappedMethodCandidates,
    ambiguous_method_candidates: ambiguousMethodCandidates,
    runtime_admission_changes: nonSourceOnlyRows,
    issues,
  };
}
