import test from "node:test";
import assert from "node:assert/strict";

import {
  DISPOSITIONS,
  findModelResourceCandidates,
  ModelResolver,
  canonicalProperties,
  classifyMissingTextureErrors,
  decodeDefaultState,
  namespacedId,
  parseProperties,
  modelAssetCategory,
  resolveAnimationSidecarTarget,
  expandTileSpec,
  parseVariantCondition,
  pngMetadata,
  validateReport,
  walkConditionValues,
} from "../audit_voxel_source_catalogue.mjs";

test("namespaced resource identifiers default to minecraft namespace", () => {
  assert.deepEqual(namespacedId("block/stone"), ["minecraft", "block/stone"]);
  assert.deepEqual(namespacedId("example:block/stone"), ["example", "block/stone"]);
});

test("Minecraft 1.19.2 default state IDs decode mixed-radix property values", () => {
  const oakLog = {
    minStateId: 10,
    maxStateId: 12,
    defaultState: 10,
    states: [{ name: "axis", type: "enum", values: ["y", "x", "z"] }],
  };
  assert.equal(decodeDefaultState(oakLog).status, "decoded");
  assert.deepEqual(decodeDefaultState(oakLog).properties, { axis: "y" });

  const grassBlock = {
    minStateId: 20,
    maxStateId: 21,
    defaultState: 21,
    states: [{ name: "snowy", type: "bool" }],
  };
  assert.deepEqual(decodeDefaultState(grassBlock).properties, { snowy: "false" });

  const lantern = {
    minStateId: 100,
    maxStateId: 103,
    defaultState: 103,
    states: [
      { name: "hanging", type: "bool" },
      { name: "waterlogged", type: "bool" },
    ],
  };
  assert.deepEqual(decodeDefaultState(lantern).properties, {
    hanging: "false",
    waterlogged: "false",
  });

  const oakLeaves = {
    minStateId: 200,
    maxStateId: 227,
    defaultState: 227,
    states: [
      { name: "distance", type: "int", values: ["1", "2", "3", "4", "5", "6", "7"] },
      { name: "persistent", type: "bool" },
      { name: "waterlogged", type: "bool" },
    ],
  };
  assert.deepEqual(decodeDefaultState(oakLeaves).properties, {
    distance: "7",
    persistent: "false",
    waterlogged: "false",
  });

  const tallGrass = {
    minStateId: 50,
    maxStateId: 51,
    defaultState: 51,
    states: [{ name: "half", type: "enum", values: ["upper", "lower"] }],
  };
  assert.deepEqual(decodeDefaultState(tallGrass).properties, { half: "lower" });
});

test("missing model parent diagnostics show same-basename paths as candidates without resolving them", () => {
  const sourceModels = new Map([
    ["block/stairs", { textures: { particle: "block/birch_planks" } }],
    ["block/other_stairs", {}],
    ["block/birch_stairs", { parent: "stairs", textures: { "0": "block/birch_planks" } }],
  ]);
  const vanillaModels = new Map([
    ["block/stairs", { parent: "block/block" }],
    ["block/inner_stairs", {}],
  ]);
  const candidates = findModelResourceCandidates("stairs", sourceModels, vanillaModels);
  assert.equal(candidates.length, 1);
  assert.equal(candidates[0].candidate_model_id, "block/stairs");
  assert.deepEqual(candidates[0].provenance, ["minecraft_1_19_2_target", "supplied_texture_source"]);
  assert.equal(candidates[0].status, "candidate_only_not_resolved");
  assert.equal(candidates[0].confidence, "basename_path_candidate_not_resolved");
});

test("a missing model parent remains a blocking dependency despite candidate suggestions", () => {
  const sourceModels = new Map([
    ["block/birch_stairs", { parent: "stairs", textures: { "0": "block/birch_planks" } }],
    ["block/stairs", { textures: { side: "block/birch_planks" } }],
  ]);
  const resolver = new ModelResolver(sourceModels, new Map());
  const result = resolver.resolve("block/birch_stairs");
  assert.ok(result.blocking_errors.some((error) => error === "missing model dependency stairs"));
  assert.equal(result.missing_model_candidates.length, 1);
  assert.equal(result.missing_model_candidates[0].candidate_model_id, "block/stairs");
  assert.equal(result.missing_model_candidates[0].status, "candidate_only_not_resolved");
});

test("model parent candidate matching respects the requested namespace", () => {
  const sourceModels = new Map([
    ["block/stairs", {}],
    ["other:block/stairs", {}],
  ]);
  assert.deepEqual(findModelResourceCandidates("other:stairs", sourceModels, new Map()).map((x) => x.candidate_model_id), ["other:block/stairs"]);
  assert.deepEqual(findModelResourceCandidates("missing_model", new Map(), new Map()), []);
});
test("canonical property metadata separates allowed values from state-ID ordering", () => {
  const block = {
    minStateId: 0,
    maxStateId: 3,
    defaultState: 3,
    states: [
      { name: "hanging", type: "bool" },
      { name: "waterlogged", type: "bool" },
    ],
  };
  assert.deepEqual(canonicalProperties(block), {
    hanging: {
      type: "bool",
      allowed_values: ["false", "true"],
      default_value: "false",
      default_status: "decoded",
      state_id_value_order: ["true", "false"],
      property_index: 0,
    },
    waterlogged: {
      type: "bool",
      allowed_values: ["false", "true"],
      default_value: "false",
      default_status: "decoded",
      state_id_value_order: ["true", "false"],
      property_index: 1,
    },
  });
});

test("inconsistent state cardinality is unresolved instead of guessed", () => {
  const invalid = {
    minStateId: 0,
    maxStateId: 5,
    defaultState: 0,
    states: [{ name: "age", type: "int", values: ["0", "1", "2", "3"] }],
  };
  const result = decodeDefaultState(invalid);
  assert.equal(result.status, "unresolved");
  assert.match(result.reason, /cardinality product/);
  assert.deepEqual(result.properties, {});
});
test("variant conditions preserve alternatives and multiple properties", () => {
  assert.deepEqual(parseVariantCondition("facing=north|south,half=bottom"), {
    facing: ["north", "south"],
    half: ["bottom"],
  });
  assert.throws(() => parseVariantCondition("facing=north,facing=south"), /Duplicate/);
});

test("multipart AND/OR conditions are traversed as independent property constraints", () => {
  const values = [...walkConditionValues({
    AND: [
      { facing: ["north", "south"] },
      { OR: [{ east: "true" }, { west: "true" }] },
    ],
  })].sort((a, b) => (a[0] + a[1]).localeCompare(b[0] + b[1]));
  assert.deepEqual(values, [
    ["east", "true"],
    ["facing", "north"],
    ["facing", "south"],
    ["west", "true"],
  ]);
});

test("vanilla parent texture variables resolve after child inheritance", () => {
  const source = new Map([
    ["block/example", {
      parent: "block/cube_all",
      textures: { all: "#side", side: "block/stone" },
    }],
  ]);
  const vanilla = new Map([
    ["block/cube_all", {
      textures: { all: "#all" },
      elements: [{
        from: [0, 0, 0],
        to: [16, 16, 16],
        faces: {
          up: { texture: "#all" },
          down: { texture: "#all" },
        },
      }],
    }],
  ]);
  const model = new ModelResolver(source, vanilla).resolve("block/example");
  assert.deepEqual(model.errors, []);
  assert.equal(model.source, "source_pack");
  assert.equal(model.parent_chain.length, 2);
  assert.equal(model.faces.length, 2);
  assert.equal(model.faces[0].resolved_texture, "block/stone");
  assert.equal(model.faces[1].texture_archive_path, "assets/minecraft/textures/block/stone.png");
});

test("texture-variable cycles and missing parents are diagnostics, not fallback substitutions", () => {
  const source = new Map([
    ["block/cycle", { textures: { a: "#b", b: "#a" }, elements: [{ faces: { up: { texture: "#a" } } }] }],
    ["block/missing_parent", { parent: "block/not_found" }],
  ]);
  const resolver = new ModelResolver(source, new Map());
  assert.match(resolver.resolve("block/cycle").errors.join(" "), /texture-variable cycle/);
  assert.match(resolver.resolve("block/missing_parent").errors.join(" "), /missing model dependency/);

  const malformed = new ModelResolver(
    new Map(),
    new Map(),
    new Map([["block/broken_export", "invalid source JSON"]]),
  );
  assert.match(malformed.resolve("block/broken_export").errors.join(" "), /malformed source model/);
});

test("pinned Minecraft 1.19.2 ModelLoader built-in generated/entity models are not reported as missing JSON dependencies", () => {
  const vanillaModels = new Map([
    ["item/generated", { parent: "builtin/generated" }],
    ["item/entity", { parent: "builtin/entity" }],
  ]);
  const resolver = new ModelResolver(new Map(), vanillaModels);
  const generated = resolver.resolve("item/generated");
  assert.deepEqual(generated.blocking_errors, []);
  assert.equal(generated.source, "minecraft_1.19.2");
  assert.equal(generated.parent_chain.at(0), "builtin/generated");
  assert.equal(generated.source_chain[0], "minecraft_1.19.2_builtin");
  assert.equal(generated.builtin_model_kind, null);
  const builtinGenerated = resolver.resolve("builtin/generated");
  assert.deepEqual(builtinGenerated.blocking_errors, []);
  assert.equal(builtinGenerated.source, "minecraft_1.19.2_builtin");
  assert.equal(builtinGenerated.builtin_model_kind, "minecraft_1_19_2_model_loader_builtin_generated_item");
  assert.equal(builtinGenerated.builtin_model_geometry_status, "engine_generated_special_model_not_a_json_model_resource");
  assert.equal(builtinGenerated.effective_elements.length, 0);
  const builtinEntity = resolver.resolve("builtin/entity");
  assert.deepEqual(builtinEntity.blocking_errors, []);
  assert.equal(builtinEntity.builtin_model_kind, "minecraft_1_19_2_model_loader_builtin_entity");
});
test("missing texture variables on geometry-degenerate faces are preserved as non-blocking placeholders", () => {
  const result = classifyMissingTextureErrors(
    ["missing texture variable #missing in block/crossed"],
    {},
    [{ element_index: 0, face: "east", texture_token: "#missing", uv: [0, 0, 16, 16] }],
    [{ from: [0, 0, 0], to: [0, 16, 0] }],
  );
  assert.equal(result.raw_errors.length, 1);
  assert.deepEqual(result.blocking_errors, []);
  assert.equal(result.non_blocking_texture_diagnostics[0].kind, "missing_texture_on_geometry_degenerate_face_placeholder");
  assert.equal(result.non_blocking_texture_diagnostics[0].references[0].geometry_status, "degenerate");
});

test("missing texture variables on renderable or unverified faces remain blocking", () => {
  const visible = classifyMissingTextureErrors(
    ["missing texture variable #missing in block/cube"],
    {},
    [{ element_index: 0, face: "north", texture_token: "#missing", uv: [0, 0, 16, 16] }],
    [{ from: [0, 0, 0], to: [16, 16, 16] }],
  );
  assert.equal(visible.blocking_errors.length, 1);
  assert.equal(visible.non_blocking_texture_diagnostics[0].kind, "missing_texture_on_renderable_or_unverified_face");
  const unknown = classifyMissingTextureErrors(
    ["missing texture variable #missing in block/unknown"],
    {},
    [{ element_index: 4, face: "up", texture_token: "#missing", uv: null }],
    [],
  );
  assert.equal(unknown.blocking_errors.length, 1);
  assert.equal(unknown.non_blocking_texture_diagnostics[0].references[0].geometry_status, "unknown");
});

test("indirect missing variables and unused auxiliary particle references remain explicit", () => {
  const indirect = classifyMissingTextureErrors(
    ["missing texture variable #missing in block/chain"],
    { side: "#missing" },
    [{ element_index: 0, face: "east", texture_token: "#side", uv: [0, 0, 16, 16] }],
    [{ from: [0, 0, 0], to: [0, 16, 0] }],
  );
  assert.equal(indirect.non_blocking_texture_diagnostics[0].missing_variable, "missing");
  const particle = classifyMissingTextureErrors(
    ["missing texture variable #missing in block/particle"],
    { particle: "#missing" },
    [],
    [],
  );
  assert.equal(particle.blocking_errors.length, 0);
  assert.equal(particle.non_blocking_texture_diagnostics[0].kind, "unresolved_auxiliary_particle_texture_variable");
});
test("PNG header metadata preserves dimensions, channel format and alpha evidence", () => {
  const bytes = Buffer.alloc(33);
  Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]).copy(bytes, 0);
  bytes.writeUInt32BE(13, 8);
  bytes.write("IHDR", 12, "ascii");
  bytes.writeUInt32BE(1024, 16);
  bytes.writeUInt32BE(512, 20);
  bytes[24] = 8;
  bytes[25] = 6;
  assert.deepEqual(pngMetadata(bytes), {
    valid_png: true,
    width: 1024,
    height: 512,
    bit_depth: 8,
    color_type: 6,
    pixel_format: "rgba",
    has_alpha_channel: true,
    has_trns_chunk: false,
    interlace_method: 0,
    compression_method: 0,
    filter_method: 0,
  });
});

test("model source roles preserve block, item and other resource categories", () => {
  assert.equal(modelAssetCategory("assets/models/block/oak_log.json"), "block_model");
  assert.equal(modelAssetCategory("assets/models/item/oak_log.json"), "item_model");
  assert.equal(modelAssetCategory("assets/models/entity/chest.json"), "other_model");
});

test("animation metadata resolves against source images or pinned vanilla texture overrides", () => {
  const source = new Set(["assets/textures/block/lantern_side.png"]);
  const vanilla = new Set(["assets/minecraft/textures/block/lava_flow.png", "assets/minecraft/textures/block/lava_still.png"]);
  assert.deepEqual(
    resolveAnimationSidecarTarget("assets/textures/block/lantern_side.png.mcmeta", source, vanilla),
    { status: "source_pack_texture", texture_path: "assets/textures/block/lantern_side.png", provenance: "supplied_texture_source" },
  );
  assert.deepEqual(
    resolveAnimationSidecarTarget("assets/textures/block/lava_flow.png.mcmeta", source, vanilla),
    { status: "pinned_minecraft_texture", texture_path: "assets/minecraft/textures/block/lava_flow.png", provenance: "minecraft_1_19_2_target" },
  );
  assert.equal(resolveAnimationSidecarTarget("assets/textures/block/lava_flow_n.png.mcmeta", source, vanilla).status, "missing_texture");
  assert.throws(() => resolveAnimationSidecarTarget("assets/textures/block/lava_flow.png", source, vanilla), /must end in .mcmeta/);
});
test("OptiFine properties parse exact keys and reject duplicate or malformed entries", () => {
  assert.deepEqual(parseProperties("# config\nmatchBlocks=stone oak_planks sand\nmethod: overlay\ntiles = 0-2, 4\nconnectBlocks=sand"), {
    matchBlocks: "stone oak_planks sand",
    method: "overlay",
    tiles: "0-2, 4",
    connectBlocks: "sand",
  });
  assert.throws(() => parseProperties("tiles=0-4\ntiles=0-16"), /Duplicate properties key/);
  assert.throws(() => parseProperties("not-a-property"), /Invalid properties entry/);
});

test("connected-texture tile ranges expand inclusively and preserve numeric order", () => {
  assert.deepEqual(expandTileSpec("0-4"), [0, 1, 2, 3, 4]);
  assert.deepEqual(expandTileSpec("0-2, 4, 6-7"), [0, 1, 2, 4, 6, 7]);
  assert.deepEqual(expandTileSpec("16"), [16]);
  assert.throws(() => expandTileSpec("4-0"), /Invalid connected-texture tile range/);
  assert.throws(() => expandTileSpec("0-2, 2"), /Duplicate connected-texture tile/);
  assert.throws(() => expandTileSpec("0;1"), /Unsupported connected-texture tile token/);
});
test("inventory validation requires each distinct archive member to have one known disposition", () => {
  const entries = DISPOSITIONS.map((primary_disposition, index) => ({
    archive_path: "assets/example/" + index,
    primary_disposition,
  }));
  const report = {
    archive_entries: entries,
    summary: {
      archive_entries_total: entries.length,
      primary_disposition_counts: Object.fromEntries(DISPOSITIONS.map(key => [key, 1])),
    },
  };
  assert.equal(validateReport(report), undefined);
  assert.throws(() => validateReport({
    ...report,
    archive_entries: [...entries, entries[0]],
    summary: { ...report.summary, archive_entries_total: entries.length + 1 },
  }), /Duplicate/);
  assert.throws(() => validateReport({
    ...report,
    archive_entries: entries.slice(1),
  }), /count/);
});
