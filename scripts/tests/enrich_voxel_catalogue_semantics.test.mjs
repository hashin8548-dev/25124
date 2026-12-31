import test from "node:test";
import assert from "node:assert/strict";

import {
  assertV4CatalogueInvariants,
  isFailClosedDynamic,
  wrapBehaviorDefinition,
} from "../voxel_catalogue_semantics_v4.mjs";

test("static source behavior is represented by the schema-v4 wrapper", () => {
  assert.deepEqual(wrapBehaviorDefinition({ kind: "static" }), {
    disposition: "static",
    handler: { kind: "static" },
    blockers: [],
  });
});

test("blocked and composite handlers derive a sorted unique wrapper blocker list", () => {
  const handler = {
    kind: "composite",
    handlers: [
      { kind: "axis_oriented_placement", axis_property: "axis", allowed_axes: ["x", "y", "z"] },
      { kind: "blocked", dependencies: ["z-dependency", "a-dependency"] },
      { kind: "blocked", dependencies: ["a-dependency"] },
    ],
  };
  assert.deepEqual(wrapBehaviorDefinition(handler), {
    disposition: "blocked",
    handler,
    blockers: ["a-dependency", "z-dependency"],
  });
});

test("blocked handlers reject the obsolete singular dependency field", () => {
  assert.throws(
    () => wrapBehaviorDefinition({ kind: "blocked", dependency: "not-schema-v4" }),
    /dependencies array/,
  );
});

test("dynamic handlers without explicit blocked dependencies fail closed", () => {
  const entry = {
    source_behavior: { classification: "dynamic" },
    behavior_definition: {
      disposition: "implemented",
      handler: { kind: "axis_oriented_placement", axis_property: "axis", allowed_axes: ["x", "y", "z"] },
      blockers: [],
    },
  };
  assert.equal(isFailClosedDynamic(entry), false);
});

test("dynamic handlers with exact typed blockers are fail-closed", () => {
  const entry = {
    source_behavior: { classification: "dynamic" },
    behavior_definition: wrapBehaviorDefinition({
      kind: "composite",
      handlers: [
        { kind: "axis_oriented_placement", axis_property: "axis", allowed_axes: ["x", "y", "z"] },
        { kind: "blocked", dependencies: ["owner transaction is not implemented"] },
      ],
    }),
  };
  assert.equal(isFailClosedDynamic(entry), true);
});

test("unsupported source identities preserve the unsupported disposition", () => {
  assert.deepEqual(
    wrapBehaviorDefinition({ kind: "unsupported", reason: "source identity mismatch" }),
    {
      disposition: "unsupported",
      handler: { kind: "unsupported", reason: "source identity mismatch" },
      blockers: [],
    },
  );
});

test("schema-v4 identity and status partitions are invariant", () => {
  const before = {
    schema_version: 4,
    entries: [
      { block_id: "minecraft:stone", status: "unresolved" },
      { block_id: "minecraft:grass_path", status: "incompatible" },
    ],
  };
  const after = structuredClone(before);
  after.entries[0].behavior_definition = wrapBehaviorDefinition({ kind: "static" });
  after.entries[1].behavior_definition = wrapBehaviorDefinition({
    kind: "unsupported",
    reason: "source identity mismatch",
  });
  assert.equal(assertV4CatalogueInvariants(before, after), true);
});

test("schema downgrade, duplicate identities, and status promotion are rejected", () => {
  const before = {
    schema_version: 4,
    entries: [{ block_id: "minecraft:stone", status: "unresolved" }],
  };
  assert.throws(
    () => assertV4CatalogueInvariants(before, { ...before, schema_version: 3 }),
    /schema v4/,
  );
  assert.throws(
    () => assertV4CatalogueInvariants(before, {
      schema_version: 4,
      entries: [
        { block_id: "minecraft:stone", status: "unresolved" },
        { block_id: "minecraft:stone", status: "unresolved" },
      ],
    }),
    /duplicate block identities/,
  );
  assert.throws(
    () => assertV4CatalogueInvariants(before, {
      schema_version: 4,
      entries: [{ block_id: "minecraft:stone", status: "available" }],
    }),
    /mapping statuses changed|must not admit/,
  );
});
test("source SHA-256 pins reject mismatched reference bytes", async () => {
  const { assertPinnedSourceHash } = await import("../voxel_catalogue_semantics_v4.mjs");
  assert.equal(assertPinnedSourceHash("vanilla", "abc", "abc"), true);
  assert.throws(() => assertPinnedSourceHash("vanilla", "actual", "expected"), /SHA-256 mismatch/);
});

test("the complete source identity partition validates 933 + 61 + 1 references", async () => {
  const { assertIdentityPartitions } = await import("../voxel_catalogue_semantics_v4.mjs");
  const vanillaIds = Array.from({ length: 933 }, (_, index) => "minecraft:block_" + index);
  const bigglobeIds = Array.from({ length: 61 }, (_, index) => "bigglobe:block_" + index);
  const incompatibleIds = ["minecraft:legacy_incompatible"];
  const allIds = [...vanillaIds, ...bigglobeIds, ...incompatibleIds];
  const catalogue = {
    schema_version: 4,
    entries: allIds.map((block_id) => ({ block_id, status: block_id === incompatibleIds[0] ? "incompatible" : "unresolved" })),
  };
  assert.equal(assertIdentityPartitions({
    catalogue,
    vanillaIds,
    bigglobeIds,
    incompatibleIds,
    vanillaRecords: vanillaIds.map((block_id) => ({ block_id })),
    bigglobeRecords: bigglobeIds.map((block_id) => ({ block_id })),
  }), true);
});

test("source identity partition rejects missing references and duplicate source IDs", async () => {
  const { assertIdentityPartitions } = await import("../voxel_catalogue_semantics_v4.mjs");
  const vanillaIds = Array.from({ length: 933 }, (_, index) => "minecraft:block_" + index);
  const bigglobeIds = Array.from({ length: 61 }, (_, index) => "bigglobe:block_" + index);
  const incompatibleIds = ["minecraft:legacy_incompatible"];
  const allIds = [...vanillaIds, ...bigglobeIds, ...incompatibleIds];
  const args = {
    catalogue: { schema_version: 4, entries: allIds.map((block_id) => ({ block_id, status: "unresolved" })) },
    vanillaIds,
    bigglobeIds,
    incompatibleIds,
    vanillaRecords: vanillaIds.map((block_id) => ({ block_id })),
    bigglobeRecords: bigglobeIds.map((block_id) => ({ block_id })),
  };
  assert.throws(() => assertIdentityPartitions({ ...args, vanillaRecords: args.vanillaRecords.slice(1) }), /do not exactly cover/);
  assert.throws(() => assertIdentityPartitions({
    ...args,
    bigglobeRecords: [...args.bigglobeRecords, args.bigglobeRecords[0]],
  }), /duplicate references/);
});

test("schema-v4 wrapper enforces Rust's exact tagged handler variants", () => {
  assert.throws(
    () => wrapBehaviorDefinition({ kind: "invented_handler" }),
    /unsupported typed behavior handler kind/,
  );
  assert.throws(
    () => wrapBehaviorDefinition({
      kind: "composite",
      handlers: [
        { kind: "composite", handlers: [{ kind: "static" }] },
        { kind: "blocked", dependencies: ["owner lifecycle"] },
      ],
    }),
    /nested composite/,
  );
  assert.throws(
    () => wrapBehaviorDefinition({ kind: "blocked", dependencies: ["owner", "owner"] }),
    /must be unique/,
  );
  assert.throws(
    () => wrapBehaviorDefinition({ kind: "blocked", dependencies: [" owner "] }),
    /trimmed string/,
  );
});

test("schema-v4 catalogue invariants validate wrapper and source-classification parity", () => {
  const before = {
    schema_version: 4,
    entries: [
      {
        block_id: "minecraft:stone",
        status: "unresolved",
        source_behavior: { classification: "static" },
        behavior_definition: { disposition: "static", handler: { kind: "static" }, blockers: [] },
      },
      {
        block_id: "bigglobe:example",
        status: "unresolved",
        source_behavior: { classification: "unresolved" },
        behavior_definition: wrapBehaviorDefinition({
          kind: "blocked",
          dependencies: ["Big Globe source review"],
        }),
      },
    ],
  };
  assert.equal(assertV4CatalogueInvariants(before, structuredClone(before)), true);
  const broken = structuredClone(before);
  broken.entries[0].behavior_definition = wrapBehaviorDefinition({
    kind: "blocked",
    dependencies: ["wrong classification"],
  });
  assert.throws(() => assertV4CatalogueInvariants(before, broken), /static source behavior/);
});

test("source identity inventory arrays are checked before Set deduplication", async () => {
  const { assertIdentityPartitions } = await import("../voxel_catalogue_semantics_v4.mjs");
  const vanillaIds = Array.from({ length: 933 }, (_, index) => "minecraft:block_" + index);
  const bigglobeIds = Array.from({ length: 61 }, (_, index) => "bigglobe:block_" + index);
  const incompatibleIds = ["minecraft:legacy_incompatible"];
  const catalogue = {
    schema_version: 4,
    entries: [...vanillaIds, ...bigglobeIds, ...incompatibleIds]
      .map((block_id) => ({ block_id, status: "unresolved" })),
  };
  const args = {
    catalogue,
    vanillaIds,
    bigglobeIds,
    incompatibleIds,
    vanillaRecords: vanillaIds.map((block_id) => ({ block_id })),
    bigglobeRecords: bigglobeIds.map((block_id) => ({ block_id })),
  };
  assert.throws(
    () => assertIdentityPartitions({ ...args, vanillaIds: [...vanillaIds, vanillaIds[0]] }),
    /duplicate identities/,
  );
});

test("the actual canonical schema-v4 catalogue validates every 995 handler wrapper", async () => {
  const fs = await import("node:fs");
  const path = new URL("../../data/voxel_block_catalogue.json", import.meta.url);
  const catalogue = JSON.parse(fs.readFileSync(path, "utf8"));
  assert.equal(catalogue.schema_version, 4);
  assert.equal(catalogue.entries.length, 995);
  assert.equal(assertV4CatalogueInvariants(catalogue, catalogue), true);
});

test("PlantSupport and CropGrowth support predicates follow the Rust BlockSupportRule schema", () => {
  const blocked = (handler) => wrapBehaviorDefinition({
    kind: "composite",
    handlers: [handler, { kind: "blocked", dependencies: ["owner lifecycle integration"] }],
  });
  assert.equal(blocked({ kind: "plant_support", support: { kind: "attached_face" } }).disposition, "blocked");
  assert.throws(
    () => blocked({ kind: "plant_support", support: { kind: "none" } }),
    /cannot use the none rule/,
  );
  assert.equal(blocked({
    kind: "crop_growth",
    age_property: "age",
    maximum_age: 7,
    minimum_light: 9,
    soil: { kind: "block_tag", tag: { namespace: "minecraft", path: "farmland" } },
  }).disposition, "blocked");
  assert.throws(
    () => blocked({
      kind: "crop_growth",
      age_property: "age",
      maximum_age: 7,
      minimum_light: 9,
      soil: { kind: "block_tag", tag: "not-namespaced" },
    }),
    /canonical namespaced ID/,
  );
});
test("composite support rules reject invalid AnyOf sentinels and excessive alternatives", () => {
  assert.throws(
    () => wrapBehaviorDefinition({
      kind: "plant_support",
      support: { kind: "any_of", rules: [{ kind: "none" }] },
    }),
    /cannot contain the none sentinel/,
  );
  assert.throws(
    () => wrapBehaviorDefinition({
      kind: "plant_support",
      support: { kind: "any_of", rules: Array.from({ length: 17 }, () => ({ kind: "attached_face" })) },
    }),
    /1..=16 alternatives/,
  );
});

test("runtime capabilities retain the raw canonical handler, not its wrapper", () => {
  const before = {
    schema_version: 4,
    entries: [{
      block_id: "minecraft:stone",
      status: "unresolved",
      source_behavior: { classification: "static" },
      behavior_definition: { disposition: "static", handler: { kind: "static" }, blockers: [] },
      definition: { capabilities: { behavior: { kind: "blocked", dependencies: ["wrong"] } } },
    }],
  };
  assert.throws(() => assertV4CatalogueInvariants(before, before), /runtime capability behavior differs/);
});
