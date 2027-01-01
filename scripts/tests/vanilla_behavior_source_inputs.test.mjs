import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  acquirePinnedPublicInput,
  acquireSidecarVerifiedInput,
  acquireVanillaBehaviorSourceInputs,
  readVanillaBehaviorSourceLock,
  sha256Hex,
  verifyPinnedSourceInputFiles,
} from "../vanilla_behavior_source_inputs.mjs";

function temporaryRoot() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "vanilla-source-inputs-"));
}
function fakeResponse(bytes, url) {
  const value = Buffer.from(bytes);
  return {
    ok: true,
    status: 200,
    url,
    arrayBuffer: async () => value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength),
  };
}

test("source lock pins Prismarine and the sidecar-verified Yarn build-28 artifact while owner reconciliation remains open", () => {
  const lock = readVanillaBehaviorSourceLock();
  const prismarine = lock.inputs.prismarine_blocks;
  assert.equal(prismarine.git_commit, "895d57aa998b20b6a991faae10188f0a00966ecf");
  assert.equal(prismarine.git_blob_sha1, "26c376ebf3595f8ea6548838d534b50289df78be");
  assert.equal(prismarine.sha256, "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f");
  assert.equal(prismarine.block_records, 933);
  assert.deepEqual(prismarine.numeric_id_range, [0, 932]);
  const yarn = lock.inputs.yarn_tiny;
  assert.equal(yarn.version, "1.19.2+build.28");
  assert.equal(yarn.url, "https://maven.fabricmc.net/net/fabricmc/yarn/1.19.2%2Bbuild.28/yarn-1.19.2%2Bbuild.28-tiny.gz");
  assert.equal(yarn.checksum_url, "https://maven.fabricmc.net/net/fabricmc/yarn/1.19.2%2Bbuild.28/yarn-1.19.2%2Bbuild.28-tiny.gz.sha256");
  assert.equal(yarn.allowed_host, "maven.fabricmc.net");
  assert.equal(yarn.sha256, "175f60102f4807fe1b046aec48b58e0b3bb53441b9e50c3d57596bef2c8f2ec5");
  assert.equal(yarn.digest_status, "pinned_verified_source_lock");
  assert.equal(yarn.verification_report_head, "fcd7f8ba18a8cf7f093cb675309e99c818172c3d");
  assert.match(yarn.provenance_note, /official Fabric Maven artifact/);
  assert.match(yarn.provenance_note, /official \.sha256 sidecar/);
  assert.equal(lock.inputs.block_system_source_reconciliation.sha256, null);
  assert.equal(lock.inputs.block_system_source_reconciliation.digest_status, "blocked_owner_recovery");
  assert.equal(lock.expected_behavior_matrix.sha256, "bdfc30d6d0c01a3f4def6aed5f79c7a2f7cc78ec98ce4d29243839f4d2e43496");
});

test("pinned public acquisition verifies bytes and never overwrites a different existing file", async () => {
  const root = temporaryRoot();
  try {
    const bytes = Buffer.from("exact source bytes\n");
    const digest = sha256Hex(bytes);
    const input = {
      path: "target/reference/data.json",
      url: "https://raw.githubusercontent.com/example/project/commit/data.json",
      allowed_host: "raw.githubusercontent.com",
      max_bytes: 1024,
      sha256: digest,
    };
    const fetchImpl = async (url) => fakeResponse(bytes, url);
    const acquired = await acquirePinnedPublicInput({ projectRoot: root, input, fetchImpl });
    assert.equal(acquired.status, "verified");
    assert.equal(fs.readFileSync(path.join(root, input.path)).toString("utf8"), bytes.toString("utf8"));

    const notCalled = async () => { throw new Error("existing pinned bytes should not be downloaded again"); };
    const reused = await acquirePinnedPublicInput({ projectRoot: root, input, fetchImpl: notCalled });
    assert.equal(reused.status, "verified");
    assert.equal(reused.verification, "existing_bytes_match_lock");

    fs.writeFileSync(path.join(root, input.path), "tampered");
    const mismatch = await acquirePinnedPublicInput({ projectRoot: root, input, fetchImpl });
    assert.equal(mismatch.status, "blocked_hash_mismatch");
    assert.equal(mismatch.overwrite, "refused");
    assert.equal(fs.readFileSync(path.join(root, input.path), "utf8"), "tampered");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("pinned downloader rejects changed upstream bytes and writes nothing", async () => {
  const root = temporaryRoot();
  try {
    const bytes = Buffer.from("not the pinned source");
    const input = {
      path: "target/reference/data.json",
      url: "https://raw.githubusercontent.com/example/project/commit/data.json",
      allowed_host: "raw.githubusercontent.com",
      max_bytes: 1024,
      sha256: "a".repeat(64),
    };
    const result = await acquirePinnedPublicInput({
      projectRoot: root,
      input,
      fetchImpl: async (url) => fakeResponse(bytes, url),
    });
    assert.equal(result.status, "blocked_download_hash_mismatch");
    assert.equal(fs.existsSync(path.join(root, input.path)), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("Yarn can be recovered against the official sidecar but remains explicitly unpinned", async () => {
  const root = temporaryRoot();
  try {
    const bytes = Buffer.from("tiny v1 fixture bytes");
    const digest = sha256Hex(bytes);
    const input = {
      path: "target/reference/yarn.tiny.gz",
      url: "https://maven.fabricmc.net/example/yarn.tiny.gz",
      checksum_url: "https://maven.fabricmc.net/example/yarn.tiny.gz.sha256",
      allowed_host: "maven.fabricmc.net",
      max_bytes: 1024,
      sha256: null,
    };
    let blockedFetches = 0;
    const blocked = await acquireSidecarVerifiedInput({
      projectRoot: root,
      input,
      fetchImpl: async () => { blockedFetches++; throw new Error("must not fetch"); },
    });
    assert.equal(blocked.status, "blocked_sha256_pin_missing");
    assert.equal(blockedFetches, 0);

    const fetchImpl = async (url) => url === input.checksum_url
      ? fakeResponse(digest, url)
      : fakeResponse(bytes, url);
    const result = await acquireSidecarVerifiedInput({
      projectRoot: root,
      input,
      fetchImpl,
      allowUpstreamSidecar: true,
    });
    assert.equal(result.status, "verified_upstream_sidecar_unpinned");
    assert.equal(result.sha256, digest);
    assert.equal(result.pin_required, true);
    assert.deepEqual(fs.readFileSync(path.join(root, input.path)), bytes);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("Yarn sidecar mismatch is fail-closed and does not write the artifact", async () => {
  const root = temporaryRoot();
  try {
    const bytes = Buffer.from("mapping payload");
    const input = {
      path: "target/reference/yarn.tiny.gz",
      url: "https://maven.fabricmc.net/example/yarn.tiny.gz",
      checksum_url: "https://maven.fabricmc.net/example/yarn.tiny.gz.sha256",
      allowed_host: "maven.fabricmc.net",
      max_bytes: 1024,
      sha256: null,
    };
    const result = await acquireSidecarVerifiedInput({
      projectRoot: root,
      input,
      allowUpstreamSidecar: true,
      fetchImpl: async (url) => fakeResponse("0".repeat(64), url),
    });
    assert.equal(result.status, "blocked_upstream_sidecar_mismatch");
    assert.equal(fs.existsSync(path.join(root, input.path)), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("source pipeline reports the owner reconciliation as blocked and never fabricates it", async () => {
  const root = temporaryRoot();
  try {
    const lock = {
      schema_version: 1,
      minecraft_version: "1.19.2",
      expected_behavior_matrix: { sha256: "b".repeat(64), registry_record_count: 1 },
      inputs: {
        class_audit: { path: "target/reference/classes.json", sha256: "a".repeat(64) },
        class_extraction_manifest: { path: "target/reference/manifest.json", sha256: "c".repeat(64) },
        yarn_tiny: {
          path: "target/reference/yarn.gz", sha256: null,
          checksum_url: "https://maven.fabricmc.net/yarn.sha256",
          url: "https://maven.fabricmc.net/yarn.gz",
          allowed_host: "maven.fabricmc.net", max_bytes: 1024,
        },
        prismarine_blocks: {
          path: "target/reference/blocks.json", sha256: "d".repeat(64),
          url: "https://raw.githubusercontent.com/example/blocks.json",
          allowed_host: "raw.githubusercontent.com", max_bytes: 1024,
        },
        block_system_source_reconciliation: {
          path: "target/reference/reconciliation.json", sha256: null,
        },
      },
    };
    const report = await acquireVanillaBehaviorSourceInputs({ projectRoot: root, lock, checkOnly: true });
    assert.equal(report.matrix_ready, false);
    assert.equal(report.inputs.block_system_source_reconciliation.status, "blocked_owner_recovery");
    assert.equal(fs.existsSync(path.join(root, lock.inputs.block_system_source_reconciliation.path)), false);
    assert.equal(report.inputs.yarn_tiny.status, "blocked_sha256_pin_missing");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("source acquisition rejects paths that escape the checkout root", async () => {
  const root = temporaryRoot();
  try {
    const input = {
      path: "../outside.bin",
      url: "https://raw.githubusercontent.com/example/data.bin",
      allowed_host: "raw.githubusercontent.com",
      max_bytes: 1024,
      sha256: "a".repeat(64),
    };
    await assert.rejects(
      acquirePinnedPublicInput({ projectRoot: root, input, fetchImpl: async () => { throw new Error("unreachable"); } }),
      /escapes or aliases/,
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("behavior audit prerequisite fails closed on unpinned, missing, mismatched or misrouted source bytes", () => {
  const root = temporaryRoot();
  try {
    const inputBytes = {
      classes: Buffer.from("class audit"),
      manifest: Buffer.from("seed manifest"),
      yarn: Buffer.from("tiny mappings"),
      prismarine: Buffer.from("prismarine registry"),
      reconciliation: Buffer.from("owner reconciliation"),
    };
    const lock = {
      inputs: Object.fromEntries(Object.entries(inputBytes).map(([key, bytes]) => [key, {
        path: "target/reference/" + key + ".bin",
        sha256: sha256Hex(bytes),
      }])),
    };
    for (const [key, bytes] of Object.entries(inputBytes)) {
      const filePath = path.join(root, lock.inputs[key].path);
      fs.mkdirSync(path.dirname(filePath), { recursive: true });
      fs.writeFileSync(filePath, bytes);
    }
    const expectedPaths = Object.fromEntries(Object.entries(lock.inputs).map(([key, input]) => [key, input.path]));
    const result = verifyPinnedSourceInputFiles({
      projectRoot: root,
      lock,
      inputKeys: Object.keys(inputBytes),
      expectedPaths,
    });
    assert.equal(result.verified.length, 5);

    lock.inputs.yarn.sha256 = null;
    assert.throws(
      () => verifyPinnedSourceInputFiles({ projectRoot: root, lock, inputKeys: Object.keys(inputBytes), expectedPaths }),
      /yarn: exact SHA-256 is not pinned/,
    );
    lock.inputs.yarn.sha256 = sha256Hex(Buffer.from("other"));
    assert.throws(
      () => verifyPinnedSourceInputFiles({ projectRoot: root, lock, inputKeys: Object.keys(inputBytes), expectedPaths }),
      /yarn: SHA-256 mismatch/,
    );
    lock.inputs.yarn.sha256 = sha256Hex(inputBytes.yarn);
    assert.throws(
      () => verifyPinnedSourceInputFiles({
        projectRoot: root,
        lock,
        inputKeys: Object.keys(inputBytes),
        expectedPaths: { ...expectedPaths, prismarine: "target/reference/wrong.bin" },
      }),
      /prismarine: source-lock path does not match/,
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});


test("strict Yarn acquisition uses the exact source-lock digest and rejects tampered artifact bytes", async () => {
  const root = temporaryRoot();
  try {
    const lock = readVanillaBehaviorSourceLock();
    const input = lock.inputs.yarn_tiny;
    assert.equal(input.sha256, "175f60102f4807fe1b046aec48b58e0b3bb53441b9e50c3d57596bef2c8f2ec5");
    assert.equal(input.digest_status, "pinned_verified_source_lock");
    const tampered = Buffer.from("tampered Yarn Tiny artifact bytes");
    const requested = [];
    const result = await acquireSidecarVerifiedInput({
      projectRoot: root,
      input,
      allowUpstreamSidecar: true,
      fetchImpl: async (url) => {
        requested.push(url);
        return fakeResponse(tampered, url);
      },
    });

    assert.equal(result.status, "blocked_download_hash_mismatch");
    assert.equal(result.expected_sha256, input.sha256);
    assert.equal(result.observed_sha256, sha256Hex(tampered));
    assert.equal(result.write, "refused");
    assert.deepEqual(requested, [input.url], "a pinned strict acquisition must use the lock, not sidecar-only fallback");
    assert.equal(fs.existsSync(path.join(root, input.path)), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("pinned Yarn does not make the behavior matrix ready while owner reconciliation is unrecovered", async () => {
  const root = temporaryRoot();
  try {
    const lock = readVanillaBehaviorSourceLock();
    const report = await acquireVanillaBehaviorSourceInputs({
      projectRoot: root,
      lock,
      checkOnly: true,
    });
    assert.equal(report.inputs.yarn_tiny.status, "blocked_input_missing");
    assert.equal(report.inputs.block_system_source_reconciliation.status, "blocked_owner_recovery");
    assert.equal(report.matrix_ready, false);
    assert.ok(report.blockers.some((item) =>
      item.input === "block_system_source_reconciliation" && item.status === "blocked_owner_recovery"
    ));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
