import test from "node:test";
import assert from "node:assert/strict";
import {
  ADAPTER_TEMPLATES,
  buildBlockImplementationManifest,
  gitBlobSha1,
  serializeManifest,
  sha256Hex,
} from "../generate_voxel_block_implementations.mjs";

function fixture() {
  const vanillaIds = Array.from({ length: 933 }, (_, i) => "minecraft:block_" + String(i).padStart(3, "0"));
  const bigglobeIds = Array.from({ length: 61 }, (_, i) => "bigglobe:custom_" + String(i).padStart(2, "0"));
  const incompatibleIds = ["minecraft:grass_path"];
  const allIds = [...vanillaIds, ...bigglobeIds, ...incompatibleIds];
  const target = {
    minecraft_version: "1.19.2",
    client_jar_sha1: "055b30d860ead928cba3849ba920c88b6950b654",
    client_jar_sha256: "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db",
    prismarine_blocks_sha256: "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f",
  };
  const entries = allIds.map((blockId, index) => {
    const isVanilla = index < 933;
    const isPinned = isVanilla && index < 911;
    const isBigglobe = index >= 933 && index < 994;
    const isIncompatible = index === 994;
    const isStatic = isVanilla && index < 194;
    const family = index === 194 ? "axis_oriented_placement"
      : index === 195 ? "stateful_slab_geometry"
        : "neighbor_connected_geometry";
    const status = index === 990 || index === 991 || index === 992 ? "incompatible"
      : isIncompatible ? "unsupported" : "unresolved";
    const classification = isBigglobe ? "unresolved"
      : isIncompatible ? "incompatible"
        : isStatic ? "static" : "dynamic";
    const families = isStatic || isBigglobe || isIncompatible ? [] : [family];
    const blockerText = blockId + ": source lifecycle integration required";
    const handler = isStatic ? { kind: "static" }
      : isIncompatible ? { kind: "unsupported", reason: "source identity mismatch" }
        : isBigglobe ? { kind: "blocked", dependencies: ["custom source semantics unresolved"] }
          : { kind: "blocked", dependencies: [blockerText] };
    const disposition = isStatic ? "static"
      : isIncompatible ? "unsupported" : "blocked";
    const source = isBigglobe ? "bigglobe_3_12_0_registered_block_reconciliation"
      : isIncompatible ? "source_blockstate_override_2026_12_03"
        : isPinned ? "pinned_minecraft_1_19_2_block_index"
          : "source_blockstate_override_2026_12_03";
    return {
      block_id: blockId,
      status,
      reason: "source-backed test record",
      canonical_source: source,
      canonical_evidence: "fixture",
      material_handle: index < 6 ? "material_" + index : null,
      collision_shape_id: null,
      definition: index < 6 ? {
        block_id: blockId,
        properties: {},
        capabilities: {
          collision: { kind: "full_cube" },
          selection: { kind: "same_as_collision" },
          physical: { friction: 0.6, restitution: 0.0, density_kg_m3: null },
          behavior: handler,
        },
      } : null,
      canonical_state: isVanilla ? {
        properties: index === 194 ? {
          axis: { default_value: "y", allowed_values: ["x", "y", "z"] },
        } : index === 195 ? {
          type: { default_value: "bottom", allowed_values: ["bottom", "top", "double"] },
        } : {},
      } : null,
      source_behavior: {
        classification,
        source_class_capability_families: families,
        source_interface_capability_families: [],
        handler_families: isStatic ? [] : ["placement_and_support"],
        lifecycle_method_names: isStatic ? [] : ["getPlacementState"],
        lifecycle_method_count: isStatic ? 0 : 1,
        unresolved_method_candidate_count: 0,
        source_class_name: isStatic ? "net.minecraft.block.Block" : isBigglobe ? null : "net.minecraft.block.TestFamily",
        review_status: "verified_fixture",
        evidence_path: isBigglobe ? "target/bigglobe.json" : "target/vanilla.json",
        evidence_sha256: "b".repeat(64),
      },
      target_semantics: isVanilla ? {
        emitted_block_light: 0,
        block_light_filter: 15,
        hardness: 1,
        blast_resistance: 1,
        diggable: true,
        harvest_tool_item_ids: null,
        drop_item_numeric_ids: [],
        material: "solid",
        collision_selection_status: "not_resolved_from_coarse_boundingBox_value",
        physical_properties_status: "unavailable",
      } : null,
      behavior_definition: {
        disposition,
        handler,
        blockers: disposition === "blocked" ? handler.dependencies : [],
      },
    };
  });
  const catalogue = {
    schema_version: 4,
    catalogue_id: "voxel:test",
    target,
    source_archive_sha256: "a".repeat(64),
    shapes: [],
    entries,
    identity_inventory: {
      minecraft_1_19_2_block_ids: vanillaIds,
      bigglobe_3_12_0_registered_block_ids: bigglobeIds,
      incompatible_source_block_ids: incompatibleIds,
      evidence: {},
    },
  };
  const canonicalBytes = Buffer.from(JSON.stringify(catalogue), "utf8");
  const supplementEntries = vanillaIds.slice(0, 11).map((blockId, index) => ({
    block_id: blockId,
    status: "unresolved",
    canonical_source: "pinned_minecraft_1_19_2_block_index",
    material_handle: "material_" + index,
    definition: entries[index].definition ?? {
      block_id: blockId,
      properties: {},
      capabilities: {
        collision: { kind: "full_cube" },
        selection: { kind: "same_as_collision" },
        physical: { friction: 0.6, restitution: 0.0, density_kg_m3: null },
        behavior: entries[index].behavior_definition.handler,
      },
    },
  }));
  const supplement = {
    schema_version: 1,
    target: { minecraft_version: target.minecraft_version, client_jar_sha1: target.client_jar_sha1 },
    entries: supplementEntries,
  };
  const projectMaterials = {
    blocks: Object.fromEntries(Array.from({ length: 17 }, (_, index) => ["material_" + index, {
      textures: {
        albedo: "textures/" + index + ".png",
        normal: "textures/" + index + "_n.png",
        specular: "textures/" + index + "_s.png",
      },
    }])),
  };
  const closureRows = entries.slice(0, 911).map((entry) => ({
    block_id: entry.block_id,
    catalogue_status: entry.status,
    canonical_source: entry.canonical_source,
    blockstate: { resource_path: "assets/minecraft/blockstates/" + entry.block_id.split(":")[1] + ".json", sha256: "c".repeat(64) },
    model_applications: [{ selector: {}, model_id: "minecraft:block/cube_all", weight: 1 }],
    root_model_closures: [{ root_model_id: "minecraft:block/cube_all", parent_chain: ["minecraft:block/cube_all"] }],
    closure_status: "complete",
    blockers: [],
  }));
  const closureIndex = {
    format: "minecraft-block-model-closure-index",
    format_version: 2,
    minecraft_version: "1.19.2",
    canonical_source_filter: "pinned_minecraft_1_19_2_block_index",
    provenance: {
      catalogue: {
        schema_version: 4,
        sha256: sha256Hex(canonicalBytes),
        git_blob_sha1: gitBlobSha1(canonicalBytes),
      },
      client_jar: { sha1: target.client_jar_sha1, sha256: target.client_jar_sha256 },
    },
    coverage: { source_identity_count: 911, unique_model_count: 1, unique_texture_count: 0 },
    models: [{
      model_id: "minecraft:block/cube_all",
      resource_path: "assets/minecraft/models/block/cube_all.json",
      sha256: "9".repeat(64),
      parent_model_id: null,
      has_elements: false,
      elements: null,
      model_metadata: {},
      textures: {},
      unsupported_constructs: [],
    }],
    textures: [],
    blocks: closureRows,
  };
  return { catalogue, canonicalBytes, supplement, projectMaterials, closureIndex, entries };
}

function compile(f = fixture()) {
  return buildBlockImplementationManifest({
    catalogue: f.catalogue,
    canonicalBytes: f.canonicalBytes,
    supplement: f.supplement,
    projectMaterials: f.projectMaterials,
    closureIndex: f.closureIndex,
    supplementSha256: "d".repeat(64),
    materialsSha256: "e".repeat(64),
    closureSha256: "f".repeat(64),
  });
}

test("compiler emits one deterministic blueprint for all 995 canonical identities", () => {
  const manifest = compile();
  assert.equal(manifest.format, "voxel-block-implementation-manifest");
  assert.equal(manifest.coverage.generated_blueprints, 995);
  assert.equal(manifest.blocks.length, 995);
  assert.equal(new Set(manifest.blocks.map((block) => block.block_id)).size, 995);
  assert.deepEqual(manifest.coverage.source_partitions, {
    minecraft_vanilla: 933,
    bigglobe_custom: 61,
    incompatible_source: 1,
  });
  assert.deepEqual(manifest.coverage.canonical_statuses, {
    incompatible: 3,
    unresolved: 991,
    unsupported: 1,
  });
  assert.equal(manifest.coverage.model_closure.complete, 911);
  assert.equal(manifest.coverage.source_model_library.model_count, 1);
  assert.equal(manifest.source_model_library.models[0].model_id, "minecraft:block/cube_all");
  assert.equal(manifest.coverage.canonical_statuses_unchanged, true);
  assert.equal(serializeManifest(manifest), serializeManifest(compile()));
});

test("compiler groups the same source class and family into one reusable cohort", () => {
  const manifest = compile();
  const axis = manifest.blocks.find((block) => block.block_id === "minecraft:block_194");
  const slab = manifest.blocks.find((block) => block.block_id === "minecraft:block_195");
  assert.equal(axis.adapter_plan.adapters[0].rust_handler, "axis_oriented_placement");
  assert.equal(axis.adapter_plan.adapters[0].contract, true);
  assert.equal(slab.adapter_plan.adapters[0].template, "stateful_slab_geometry");
  assert.equal(slab.adapter_plan.adapters[0].rust_handler, null);
  assert.equal(slab.adapter_plan.adapters[0].contract, false);
  assert.notEqual(axis.implementation_cohort_id, slab.implementation_cohort_id);
});

test("slab families remain descriptive until source-pinned geometry evidence is available", () => {
  const manifest = compile();
  const slabs = manifest.blocks.filter((block) =>
    block.adapter_plan.family_ids.includes("stateful_slab_geometry")
  );
  assert.equal(slabs.length, 1);
  const slab = slabs[0];
  assert.deepEqual(slab.state_shape_plan, []);
  assert.deepEqual(
    slab.state_shape_blockers,
    ["state-specific geometry requires a verified pinned source behavior/shape artifact; class-family metadata is descriptive only"],
  );
  assert.ok(slab.blockers.includes("state shape: state-specific geometry requires a verified pinned source behavior/shape artifact; class-family metadata is descriptive only"));
  const adapter = slab.adapter_plan.adapters.find((item) => item.family_id === "stateful_slab_geometry");
  assert.equal(adapter.rust_handler, null);
  assert.equal(adapter.contract, false);
  assert.equal(adapter.integration, "verified_source_shape_evidence_and_owner_adapter");
});

test("candidate overlays add source descriptors and project map roles without changing canonical status", () => {
  const manifest = compile();
  const row = manifest.blocks.find((block) => block.block_id === "minecraft:block_000");
  assert.equal(row.canonical_status, "unresolved");
  assert.equal(row.source_descriptor.overlay_applied, true);
  assert.equal(row.source_descriptor.present, true);
  assert.equal(row.material_source.configured, true);
  assert.deepEqual(row.material_source.roles_by_face_group[0].roles, ["albedo", "normal", "specular"]);
  assert.equal(row.readiness.collision, "unverified");
  assert.equal(row.readiness.selection, "unverified");
  assert.equal(row.readiness.physical, "unverified");
  assert.ok(row.blockers.includes("collision geometry is present but its exact source collision evidence is unresolved"));
  assert.ok(row.blockers.includes("selection geometry is present but its exact source selection evidence is unresolved"));
  assert.ok(row.blockers.includes("physical profile is present but its source/owner provenance is unresolved"));
  assert.equal(row.readiness.ready_for_runtime_admission, false);
});

test("only explicit verification evidence advances shape and physical readiness", () => {
  const f = fixture();
  f.catalogue.entries[0].target_semantics.collision_selection_status =
    "full_cube_outline_and_collision_verified_selection_same_as_collision";
  f.catalogue.entries[0].target_semantics.physical_properties_status =
    "owner_authored_project_physical_profile_verified";
  const manifest = compile(f);
  const row = manifest.blocks.find((block) => block.block_id === "minecraft:block_000");
  assert.equal(row.readiness.collision, "verified");
  assert.equal(row.readiness.selection, "verified");
  assert.equal(row.readiness.physical, "verified");
  assert.ok(!row.blockers.some((item) => item.includes("exact source collision evidence")));
  assert.ok(!row.blockers.some((item) => item.includes("exact source selection evidence")));
  assert.ok(!row.blockers.some((item) => item.includes("source/owner provenance")));
});

test("static families compile to the shared static adapter and Big Globe stays unresolved", () => {
  const manifest = compile();
  const staticRow = manifest.blocks.find((block) => block.block_id === "minecraft:block_000");
  const bigglobeRow = manifest.blocks.find((block) => block.block_id === "bigglobe:custom_00");
  assert.equal(staticRow.adapter_plan.primary_template, "static_block");
  assert.equal(bigglobeRow.source_behavior.classification, "unresolved");
  assert.equal(bigglobeRow.model_source, null);
  assert.equal(bigglobeRow.readiness.ready_for_runtime_admission, false);
});

test("missing collision, selection and physical data remain explicit blockers", () => {
  const manifest = compile();
  const row = manifest.blocks.find((block) => block.block_id === "minecraft:block_200");
  assert.ok(row.blockers.includes("collision geometry is missing"));
  assert.ok(row.blockers.includes("selection geometry is missing"));
  assert.ok(row.blockers.includes("physical profile is missing"));
});

test("slab family is not marked as a verified runtime contract", () => {
  assert.equal(ADAPTER_TEMPLATES.axis_oriented_placement[2], true);
  assert.equal(ADAPTER_TEMPLATES.stateful_slab_geometry[2], false);
  assert.equal(ADAPTER_TEMPLATES.stateful_slab_geometry[1], null);
  assert.equal(ADAPTER_TEMPLATES.stateful_slab_geometry[3], "verified_source_shape_evidence_and_owner_adapter");
  assert.equal(ADAPTER_TEMPLATES.stateful_stair_geometry[2], false);
});

test("duplicate canonical identities are rejected", () => {
  const f = fixture();
  f.catalogue.entries[1].block_id = f.catalogue.entries[0].block_id;
  assert.throws(() => compile(f), /duplicate canonical ID/);
});

test("model-library parent links and per-block model references must be closed", () => {
  const f = fixture();
  f.closureIndex.models[0].model_id = "minecraft:block/not_the_referenced_model";
  assert.throws(() => compile(f), /references missing source model/);
});

test("source model metadata and unsupported render constructs survive compilation", () => {
  const f = fixture();
  f.closureIndex.models[0].unsupported_constructs = [{
    construct: "face.tintindex",
    element_index: 0,
    face: "north",
  }];
  const manifest = compile(f);
  assert.deepEqual(
    manifest.source_model_library.models[0].unsupported_constructs,
    f.closureIndex.models[0].unsupported_constructs,
  );
  assert.equal(manifest.coverage.source_model_library.models_with_unsupported_constructs, 1);
});

test("closure catalogue digest mismatch is rejected", () => {
  const f = fixture();
  f.closureIndex.provenance.catalogue.sha256 = "0".repeat(64);
  assert.throws(() => compile(f), /catalogue SHA-256 mismatch/);
});

test("missing model closure rows are rejected instead of silently treated as complete", () => {
  const f = fixture();
  f.closureIndex.blocks.pop();
  assert.throws(() => compile(f), /must contain 911 rows/);
});

test("candidate overlays cannot promote a canonical mapping status", () => {
  const f = fixture();
  f.supplement.entries[0].status = "available";
  assert.throws(() => compile(f), /changes identity provenance or status/);
});

test("duplicate candidate overlays are rejected", () => {
  const f = fixture();
  f.supplement.entries.push(f.supplement.entries[0]);
  assert.throws(() => compile(f), /duplicate candidate overlay ID/);
});

test("canonical raw identity and source behavior objects remain unchanged", () => {
  const f = fixture();
  const before = JSON.stringify(f.catalogue);
  compile(f);
  assert.equal(JSON.stringify(f.catalogue), before);
});

test("non-canonical or malformed state property domains fail closed", () => {
  const f = fixture();
  f.catalogue.entries[194].canonical_state.properties.axis.allowed_values = ["x", "x"];
  assert.throws(() => compile(f), /duplicates/);
});
