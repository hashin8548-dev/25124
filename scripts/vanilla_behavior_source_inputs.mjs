import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const DEFAULT_SOURCE_INPUT_LOCK = path.join(HERE, "vanilla_behavior_source_inputs.lock.json");
export const SHA256_PATTERN = /^[a-f0-9]{64}$/i;

export function readVanillaBehaviorSourceLock(lockPath = DEFAULT_SOURCE_INPUT_LOCK) {
  const lock = JSON.parse(fs.readFileSync(lockPath, "utf8"));
  if (lock.schema_version !== 1 || lock.minecraft_version !== "1.19.2") {
    throw new Error("unsupported vanilla behavior source-input lock identity");
  }
  if (!SHA256_PATTERN.test(lock.expected_behavior_matrix?.sha256 ?? "")) {
    throw new Error("source-input lock has no valid expected behavior-matrix SHA-256");
  }
  if (!Number.isSafeInteger(lock.expected_behavior_matrix?.registry_record_count) ||
      lock.expected_behavior_matrix.registry_record_count <= 0) {
    throw new Error("source-input lock has no valid expected registry record count");
  }
  for (const [name, input] of Object.entries(lock.inputs ?? {})) {
    if (!input.path || typeof input.path !== "string") throw new Error(name + ": missing output path");
    if (input.sha256 !== null && !SHA256_PATTERN.test(input.sha256 ?? "")) {
      throw new Error(name + ": malformed SHA-256 pin");
    }
  }
  return lock;
}

export function sha256Hex(bytes) {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

function resolveContainedPath(projectRoot, relativePath) {
  const root = path.resolve(projectRoot);
  const resolved = path.resolve(root, relativePath);
  const relative = path.relative(root, resolved);
  if (!relative || relative === "." || relative.startsWith(".." + path.sep) ||
      relative === ".." || path.isAbsolute(relative)) {
    throw new Error("source-input path escapes or aliases the repository root: " + relativePath);
  }
  return resolved;
}

function readRegularFile(projectRoot, relativePath) {
  const filePath = resolveContainedPath(projectRoot, relativePath);
  if (!fs.existsSync(filePath)) return { exists: false, filePath };
  const stat = fs.lstatSync(filePath);
  if (stat.isSymbolicLink() || !stat.isFile()) {
    throw new Error("source-input destination is not a regular file: " + relativePath);
  }
  const bytes = fs.readFileSync(filePath);
  return { exists: true, filePath, bytes, sha256: sha256Hex(bytes) };
}

function writeNewFile(filePath, bytes, expectedSha256) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  const temporaryPath = filePath + ".source-input.tmp";
  let createdTemporary = false;
  try {
    fs.writeFileSync(temporaryPath, bytes, { flag: "wx" });
    createdTemporary = true;
    try {
      fs.linkSync(temporaryPath, filePath);
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      const current = readRegularFile(path.dirname(filePath), path.basename(filePath));
      if (!current.exists || current.sha256 !== expectedSha256) {
        throw new Error("refusing to overwrite a concurrently created or mismatched source input: " + filePath);
      }
    }
  } finally {
    if (createdTemporary && fs.existsSync(temporaryPath)) fs.unlinkSync(temporaryPath);
  }
}

async function fetchBytes(url, allowedHost, maxBytes, fetchImpl) {
  const parsed = new URL(url);
  if (parsed.protocol !== "https:" || parsed.hostname !== allowedHost) {
    throw new Error("source URL is not the pinned HTTPS host: " + url);
  }
  const response = await fetchImpl(url, { redirect: "error" });
  if (!response?.ok) throw new Error("source fetch failed (" + (response?.status ?? "no response") + "): " + url);
  if (response.url) {
    const finalUrl = new URL(response.url);
    if (finalUrl.protocol !== "https:" || finalUrl.hostname !== allowedHost) {
      throw new Error("source response escaped its pinned HTTPS host: " + response.url);
    }
  }
  const bytes = Buffer.from(await response.arrayBuffer());
  if (bytes.length === 0 || bytes.length > maxBytes) {
    throw new Error("source byte size outside pinned bounds (" + bytes.length + "): " + url);
  }
  return bytes;
}

function inspectGeneratedInput(projectRoot, input) {
  const local = readRegularFile(projectRoot, input.path);
  if (!local.exists) {
    return { status: "blocked_generated_input_missing", path: input.path, expected_sha256: input.sha256 };
  }
  if (local.sha256 !== input.sha256) {
    return {
      status: "blocked_hash_mismatch",
      path: input.path,
      expected_sha256: input.sha256,
      observed_sha256: local.sha256,
    };
  }
  return { status: "verified", path: input.path, sha256: local.sha256, verification: "pinned_generated_output" };
}

export async function acquirePinnedPublicInput({ projectRoot, input, fetchImpl = globalThis.fetch, checkOnly = false }) {
  if (!SHA256_PATTERN.test(input.sha256 ?? "")) {
    return { status: "blocked_sha256_pin_missing", path: input.path, reason: "no immutable expected SHA-256 in source lock" };
  }
  const local = readRegularFile(projectRoot, input.path);
  if (local.exists) {
    if (local.sha256 !== input.sha256) {
      return {
        status: "blocked_hash_mismatch",
        path: input.path,
        expected_sha256: input.sha256,
        observed_sha256: local.sha256,
        overwrite: "refused",
      };
    }
    return { status: "verified", path: input.path, sha256: local.sha256, verification: "existing_bytes_match_lock" };
  }
  if (checkOnly) {
    return { status: "blocked_input_missing", path: input.path, expected_sha256: input.sha256 };
  }
  const bytes = await fetchBytes(input.url, input.allowed_host, input.max_bytes, fetchImpl);
  const observed = sha256Hex(bytes);
  if (observed !== input.sha256) {
    return {
      status: "blocked_download_hash_mismatch",
      path: input.path,
      expected_sha256: input.sha256,
      observed_sha256: observed,
      write: "refused",
    };
  }
  const filePath = resolveContainedPath(projectRoot, input.path);
  writeNewFile(filePath, bytes, input.sha256);
  return { status: "verified", path: input.path, sha256: observed, verification: "downloaded_bytes_match_lock" };
}

function parseSha256Sidecar(bytes, label) {
  const text = bytes.toString("utf8").trim();
  const match = text.match(/^([a-f0-9]{64})(?:\s+\*?[^\s]+)?$/i);
  if (!match) throw new Error("invalid SHA-256 sidecar format: " + label);
  return match[1].toLowerCase();
}

export async function acquireSidecarVerifiedInput({
  projectRoot,
  input,
  fetchImpl = globalThis.fetch,
  allowUpstreamSidecar = false,
  checkOnly = false,
}) {
  if (SHA256_PATTERN.test(input.sha256 ?? "")) {
    return acquirePinnedPublicInput({ projectRoot, input, fetchImpl, checkOnly });
  }
  const local = readRegularFile(projectRoot, input.path);
  if (!allowUpstreamSidecar) {
    return {
      status: "blocked_sha256_pin_missing",
      path: input.path,
      observed_sha256: local.exists ? local.sha256 : null,
      checksum_url: input.checksum_url,
      reason: "public artifact exists, but its exact SHA-256 has not yet been frozen into the repository lock",
    };
  }
  const sidecar = await fetchBytes(input.checksum_url, input.allowed_host, 256, fetchImpl);
  const upstreamSha256 = parseSha256Sidecar(sidecar, input.checksum_url);
  let bytes;
  if (local.exists) {
    bytes = local.bytes;
  } else if (checkOnly) {
    return {
      status: "blocked_input_missing",
      path: input.path,
      upstream_sha256: upstreamSha256,
      pin_required: true,
    };
  } else {
    bytes = await fetchBytes(input.url, input.allowed_host, input.max_bytes, fetchImpl);
  }
  const observed = sha256Hex(bytes);
  if (observed !== upstreamSha256) {
    return {
      status: "blocked_upstream_sidecar_mismatch",
      path: input.path,
      upstream_sha256: upstreamSha256,
      observed_sha256: observed,
      write: "refused",
    };
  }
  if (!local.exists) {
    writeNewFile(resolveContainedPath(projectRoot, input.path), bytes, observed);
  }
  return {
    status: "verified_upstream_sidecar_unpinned",
    path: input.path,
    sha256: observed,
    upstream_sha256: upstreamSha256,
    verification: "official_maven_sha256_sidecar",
    pin_required: true,
  };
}

function inspectOwnerControlledInput(projectRoot, input) {
  const local = readRegularFile(projectRoot, input.path);
  if (!SHA256_PATTERN.test(input.sha256 ?? "")) {
    return {
      status: local.exists ? "blocked_owner_bytes_present_unpinned" : "blocked_owner_recovery",
      path: input.path,
      observed_sha256: local.exists ? local.sha256 : null,
      reason: "owner-controlled source reconciliation must be recovered and its exact digest approved in the source lock",
    };
  }
  if (!local.exists) {
    return { status: "blocked_owner_recovery", path: input.path, expected_sha256: input.sha256 };
  }
  if (local.sha256 !== input.sha256) {
    return {
      status: "blocked_hash_mismatch",
      path: input.path,
      expected_sha256: input.sha256,
      observed_sha256: local.sha256,
      overwrite: "refused",
    };
  }
  return { status: "verified", path: input.path, sha256: local.sha256, verification: "owner_bytes_match_explicit_lock" };
}

export function verifyPinnedSourceInputFiles({
  projectRoot,
  lock = readVanillaBehaviorSourceLock(),
  inputKeys = Object.keys(lock.inputs ?? {}),
  expectedPaths = {},
} = {}) {
  if (!projectRoot) throw new Error("projectRoot is required");
  const verified = [];
  const failures = [];
  for (const key of inputKeys) {
    const input = lock.inputs?.[key];
    if (!input) {
      failures.push(key + ": input is absent from the source lock");
      continue;
    }
    if (!SHA256_PATTERN.test(input.sha256 ?? "")) {
      failures.push(key + ": exact SHA-256 is not pinned");
      continue;
    }
    const lockedPath = resolveContainedPath(projectRoot, input.path);
    if (expectedPaths[key]) {
      const consumerPath = resolveContainedPath(projectRoot, expectedPaths[key]);
      if (consumerPath !== lockedPath) {
        failures.push(key + ": source-lock path does not match the audit consumer path");
        continue;
      }
    }
    const local = readRegularFile(projectRoot, input.path);
    if (!local.exists) {
      failures.push(key + ": exact source bytes are missing at " + input.path);
      continue;
    }
    if (local.sha256 !== input.sha256) {
      failures.push(key + ": SHA-256 mismatch (expected " + input.sha256 + ", observed " + local.sha256 + ")");
      continue;
    }
    verified.push({ input: key, path: input.path, sha256: local.sha256 });
  }
  if (failures.length > 0) {
    throw new Error("vanilla behavior source inputs are not fully pinned and verified: " + failures.join("; "));
  }
  return { verified };
}

export async function acquireVanillaBehaviorSourceInputs({
  projectRoot,
  lock = readVanillaBehaviorSourceLock(),
  fetchImpl = globalThis.fetch,
  allowUpstreamSidecar = false,
  checkOnly = false,
} = {}) {
  if (!projectRoot) throw new Error("projectRoot is required");
  const inputs = {};
  inputs.class_audit = inspectGeneratedInput(projectRoot, lock.inputs.class_audit);
  inputs.class_extraction_manifest = inspectGeneratedInput(projectRoot, lock.inputs.class_extraction_manifest);
  inputs.yarn_tiny = await acquireSidecarVerifiedInput({
    projectRoot,
    input: lock.inputs.yarn_tiny,
    fetchImpl,
    allowUpstreamSidecar,
    checkOnly,
  });
  inputs.prismarine_blocks = await acquirePinnedPublicInput({
    projectRoot,
    input: lock.inputs.prismarine_blocks,
    fetchImpl,
    checkOnly,
  });
  inputs.block_system_source_reconciliation = inspectOwnerControlledInput(
    projectRoot,
    lock.inputs.block_system_source_reconciliation,
  );

  const blockers = Object.entries(inputs)
    .filter(([, result]) => result.status !== "verified")
    .map(([input, result]) => ({ input, status: result.status, path: result.path }));
  return {
    schema_version: 1,
    minecraft_version: lock.minecraft_version,
    expected_behavior_matrix: lock.expected_behavior_matrix,
    matrix_ready: blockers.length === 0,
    inputs,
    blockers,
  };
}

export function writeSourceInputReport(projectRoot, report, reportPath = "target/voxel-catalogue-reference/vanilla-behavior-source-inputs-report.json") {
  const outputPath = resolveContainedPath(projectRoot, reportPath);
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  const contents = JSON.stringify(report, null, 2) + "\n";
  const temporaryPath = outputPath + ".tmp";
  fs.writeFileSync(temporaryPath, contents, "utf8");
  fs.renameSync(temporaryPath, outputPath);
  return reportPath;
}

function parseCli(argv) {
  const positional = [];
  const options = { allowUpstreamSidecar: false, checkOnly: false, requireMatrixReady: false, reportPath: undefined };
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    if (arg === "--allow-upstream-sidecar") options.allowUpstreamSidecar = true;
    else if (arg === "--check") options.checkOnly = true;
    else if (arg === "--require-matrix-ready") options.requireMatrixReady = true;
    else if (arg === "--report") {
      if (!argv[index + 1]) throw new Error("--report requires a repository-relative output path");
      options.reportPath = argv[++index];
    } else if (arg.startsWith("--")) {
      throw new Error("unknown option: " + arg);
    } else positional.push(arg);
  }
  if (positional.length !== 1) {
    throw new Error("usage: node scripts/acquire_vanilla_behavior_source_inputs.mjs <repo-root> [--allow-upstream-sidecar] [--check] [--require-matrix-ready] [--report <relative-path>]");
  }
  return { projectRoot: positional[0], ...options };
}

async function main() {
  const options = parseCli(process.argv.slice(2));
  const lock = readVanillaBehaviorSourceLock();
  const report = await acquireVanillaBehaviorSourceInputs({ ...options, lock });
  const reportPath = writeSourceInputReport(options.projectRoot, report, options.reportPath);
  process.stdout.write(JSON.stringify({ report_path: reportPath, ...report }, null, 2) + "\n");
  if (report.blockers.some((item) => item.status.startsWith("blocked_hash_mismatch") ||
      item.status === "blocked_download_hash_mismatch" ||
      item.status === "blocked_upstream_sidecar_mismatch")) {
    process.exitCode = 1;
  } else if (options.requireMatrixReady && !report.matrix_ready) {
    process.exitCode = 2;
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    process.stderr.write(String(error?.stack ?? error) + "\n");
    process.exitCode = 1;
  });
}
