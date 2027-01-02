import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  buildPreviewData,
  PreviewBuildError,
  serializeJson
} from "../build_voxel_block_preview_candidates.mjs";

const TARGET = {
  minecraft_version: "1.19.2",
  client_jar_sha1: "055b30d860ead928cba3849ba920c88b6950b654",
  client_jar_sha256: "e1ac65de9b471b6916cc457fdcff00c1bafac17027aa79100c4df893b3d956db",
  prismarine_blocks_sha256: "f2fb6606b46f192c0eabcada6ed227250507e13fc2a4713f82e8f9a3f060324f"
};
const FAMILY = {
  id: "pinned-minecraft-variant-model-closure",
  canonical_source: "pinned_minecraft_1_19_2_block_index",
  closure_status: "complete",
  selector_type: "variant",
  render_class: "opaque"
};
const digest = n => n.toString(16).padStart(64, "0");
const sha = (algorithm, bytes) => createHash(algorithm).update(bytes).digest("hex");
const gitBlobSha1 = bytes => createHash("sha1")
  .update(Buffer.concat([Buffer.from(`blob ${bytes.length}\0`), bytes])).digest("hex");

function mapSet(blockId, handle, maps) {
  return { block_id: blockId, family_id: FAMILY.id, owner_visual_approval: "approved", render_class: "opaque",
    owner_material: { material_handle: handle, maps: maps.map((map, index) => ({ ...map, blake3: digest(100 + index + maps.indexOf(map) * 1000) })) } };
}
function profileMaps(blockId) {
  if (blockId === "minecraft:oak_log") return [
    { texture_resource_id:"minecraft:block/oak_log",face_group:"side",role:"albedo",asset_path:"textures/block/oak_log.png" },
    { texture_resource_id:"minecraft:block/oak_log",face_group:"side",role:"normal",asset_path:"textures/block/oak_log_n.png" },
    { texture_resource_id:"minecraft:block/oak_log",face_group:"side",role:"specular",asset_path:"textures/block/oak_log_s.png" },
    { texture_resource_id:"minecraft:block/oak_log_top",face_group:"top",role:"albedo",asset_path:"textures/block/oak_log_top.png" },
    { texture_resource_id:"minecraft:block/oak_log_top",face_group:"top",role:"normal",asset_path:"textures/block/oak_log_top_n.png" },
    { texture_resource_id:"minecraft:block/oak_log_top",face_group:"top",role:"specular",asset_path:"textures/block/oak_log_top_s.png" }
  ];
  const id = blockId === "minecraft:oak_planks" ? "oak_planks" : "sponge";
  const textureId = `minecraft:block/${id}`;
  return ["albedo","normal","specular"].map(role => ({
    texture_resource_id:textureId,face_group:null,role,
    asset_path:`textures/block/${id}${role === "albedo" ? "" : role === "normal" ? "_n" : "_s"}.png`
  }));
}
function makeProfile(id) {
  const handle=id.slice("minecraft:".length);
  return mapSet(id,handle,profileMaps(id));
}
function makeCatalogue() {
  const entries = [];
  for (let i=0;i<911;i++) {
    const id = i===0 ? "minecraft:oak_log" : i===1 ? "minecraft:oak_planks" : i===2 ? "minecraft:sponge" : `minecraft:test_${String(i).padStart(4,"0")}`;
    const special = id==="minecraft:oak_log" || id==="minecraft:oak_planks" || id==="minecraft:sponge";
    entries.push({
      block_id:id,status:"unresolved",canonical_source:"pinned_minecraft_1_19_2_block_index",
      material_handle:null,definition:null,
      source_behavior:special ? {
        classification:id==="minecraft:oak_planks"?"static":"dynamic",
        source_class_name:id==="minecraft:oak_log"?"net.minecraft.block.PillarBlock":id==="minecraft:oak_planks"?"net.minecraft.block.Block":"net.minecraft.block.SpongeBlock"
      } : {classification:"static",source_class_name:"net.minecraft.block.Block"}
    });
  }
  for (let i=0;i<84;i++) {
    entries.push({
      block_id:`bigglobe:test_${String(i).padStart(3,"0")}`,
      status:i<80?"unresolved":i<83?"incompatible":"unsupported",
      canonical_source:i<61?"bigglobe_3_12_0_registered_block_reconciliation":i<82?"source_blockstate_override_2026_12_03":i===82?"supplied_source_blockstate_override_2026_12_03":"project_material_provenance_audit",
      material_handle:null,definition:null,source_behavior:null
    });
  }
  return {schema_version:4,target:{...TARGET},source_archive_sha256:digest(999),entries};
}
const chains = {
  "minecraft:block/oak_log":["minecraft:block/oak_log","minecraft:block/cube_column","minecraft:block/cube","minecraft:block/block"],
  "minecraft:block/oak_log_horizontal":["minecraft:block/oak_log_horizontal","minecraft:block/cube_column_horizontal","minecraft:block/block"],
  "minecraft:block/oak_planks":["minecraft:block/oak_planks","minecraft:block/cube_all","minecraft:block/cube","minecraft:block/block"],
  "minecraft:block/sponge":["minecraft:block/sponge","minecraft:block/cube_all","minecraft:block/cube","minecraft:block/block"]
};
function rootClosure(rootId, chain, textureIds) {
  return {
    root_model_id:rootId,parent_chain:[...chain],
    face_texture_bindings:textureIds.map((textureId,index)=>({
      element_index:0,face:["down","east","north","south","up","west"][index%6],
      resolved_texture:{resolved:true,material_usage_policy:"reference_only_owner_material_required",texture_id:textureId}
    }))
  };
}
function makeClosure(catalogue, catalogueBytes) {
  const blocks = catalogue.entries.slice(0,911).map((entry,index) => {
    const base = {block_id:entry.block_id,catalogue_status:entry.status,canonical_source:entry.canonical_source,
      closure_status:"complete",blockers:[],blockstate:{resource_path:`assets/minecraft/blockstates/${entry.block_id.split(":")[1]}.json`,sha256:digest(index+1)},
      model_applications:[],root_model_closures:[]};
    if (entry.block_id==="minecraft:oak_log") {
      base.model_applications = [
        {selector_type:"variant",selector:"axis=x",model_id:"minecraft:block/oak_log_horizontal",root_model_closure:"minecraft:block/oak_log_horizontal",application:{model:"minecraft:block/oak_log_horizontal",x:90,y:90}},
        {selector_type:"variant",selector:"axis=y",model_id:"minecraft:block/oak_log",root_model_closure:"minecraft:block/oak_log",application:{model:"minecraft:block/oak_log"}},
        {selector_type:"variant",selector:"axis=z",model_id:"minecraft:block/oak_log_horizontal",root_model_closure:"minecraft:block/oak_log_horizontal",application:{model:"minecraft:block/oak_log_horizontal",x:90}}
      ];
      base.root_model_closures=[
        rootClosure("minecraft:block/oak_log",chains["minecraft:block/oak_log"],["minecraft:block/oak_log","minecraft:block/oak_log_top"]),
        rootClosure("minecraft:block/oak_log_horizontal",chains["minecraft:block/oak_log_horizontal"],["minecraft:block/oak_log","minecraft:block/oak_log_top"])
      ];
    } else if (entry.block_id==="minecraft:oak_planks" || entry.block_id==="minecraft:sponge") {
      const id=entry.block_id;
      const root=`minecraft:block/${id.split(":")[1]}`;
      base.model_applications=[{selector_type:"variant",selector:"",model_id:root,root_model_closure:root,application:{model:root}}];
      base.root_model_closures=[rootClosure(root,chains[root],[root])];
    }
    return base;
  });
  const parent = new Map();
  for (const chain of Object.values(chains)) {
    for (let i=0;i<chain.length;i++) parent.set(chain[i],chain[i+1]??null);
  }
  const models=[...parent].map(([model_id,parent_model_id])=>({model_id,parent_model_id,unsupported_constructs:[]}));
  const sourceBytes=Buffer.from(catalogueBytes);
  return {
    format:"minecraft-block-model-closure-index",format_version:2,minecraft_version:"1.19.2",
    canonical_source_filter:"pinned_minecraft_1_19_2_block_index",
    vanilla_texture_usage_policy:"reference_only_owner_material_required",
    coverage:{catalogue_entry_count:995,source_identity_count:911,closure_status_counts:{complete:911,incomplete:0}},
    provenance:{
      catalogue:{schema_version:4,sha256:sha("sha256",sourceBytes),git_blob_sha1:gitBlobSha1(sourceBytes)},
      client_jar:{sha1:TARGET.client_jar_sha1,sha256:TARGET.client_jar_sha256}
    },
    blocks,models
  };
}
function makeInputs() {
  const catalogue=makeCatalogue();
  const catalogueBytes=Buffer.from(JSON.stringify(catalogue));
  const profiles=["minecraft:oak_log","minecraft:oak_planks","minecraft:sponge"].map(makeProfile);
  const ownerMaps=profiles.flatMap(profile=>profile.owner_material.maps);
  const sourcePins={
    target:{...TARGET},
    blockstates:["minecraft:oak_log","minecraft:oak_planks","minecraft:sponge"].map((block_id,index)=>({block_id,resource_id:block_id,blake3:digest(20+index)})),
    model_resources:[...new Set(Object.values(chains).flat())].map((resource_id,index)=>({resource_id,blake3:digest(40+index)})),
    owner_maps:ownerMaps.map(map=>({asset_path:map.asset_path,blake3:map.blake3}))
  };
  const materials={blocks:{
    oak_log:{textures:{face_variants:{
      side:{albedo:"textures/block/oak_log.png",normal:"textures/block/oak_log_n.png",specular:"textures/block/oak_log_s.png"},
      top:{albedo:"textures/block/oak_log_top.png",normal:"textures/block/oak_log_top_n.png",specular:"textures/block/oak_log_top_s.png"}
    }}},
    oak_planks:{textures:{albedo:"textures/block/oak_planks.png",normal:"textures/block/oak_planks_n.png",specular:"textures/block/oak_planks_s.png"}},
    sponge:{textures:{albedo:"textures/block/sponge.png",normal:"textures/block/sponge_n.png",specular:"textures/block/sponge_s.png"}}
  }};
  const archetypes={schema_version:2,policy:{preview_only:true,admission_effect:"none",vanilla_texture_usage:"reference_only_owner_material_required"},
    families:[FAMILY],profiles};
  return {catalogue,catalogueBytes,sourcePins,materials,archetypes,closure:makeClosure(catalogue,catalogueBytes)};
}
function build(overrides={}) {
  const inputs=makeInputs();
  Object.assign(inputs,overrides);
  return buildPreviewData({...inputs,assetsRoot:"/not-used",assetCheck:()=>({ok:true})});
}

test("emits exactly the three source-closed, owner-approved render-only entries",()=>{
  const result=build();
  assert.deepEqual(result.manifest.entries.map(x=>x.block_id),["minecraft:oak_log","minecraft:oak_planks","minecraft:sponge"]);
  assert.equal(result.manifest.schema_version,1);
  assert.deepEqual(Object.keys(result.manifest).sort(),["entries","policy","schema_version","target"]);
  assert.deepEqual(Object.keys(result.manifest.policy).sort(),["admission_effect","contexts","preview_only"]);
  assert.equal(result.manifest.entries[0].model_resources.length,6);
  assert.deepEqual(result.manifest.entries[0].variants.map(v=>v.selector.axis),["x","y","z"]);
  for(const entry of result.manifest.entries) {
    assert.equal(entry.status,"unresolved");
    assert.equal(entry.render_class,"opaque");
    assert.equal(Object.hasOwn(entry,"capabilities"),false);
    assert.equal(Object.hasOwn(entry,"collision"),false);
    assert.equal(Object.hasOwn(entry,"physics"),false);
  }
});

test("diagnostics cover all 995 canonical identities exactly once and separate 911/84 coverage",()=>{
  const result=build();
  assert.equal(result.diagnostics.rows.length,995);
  assert.equal(new Set(result.diagnostics.rows.map(x=>x.block_id)).size,995);
  assert.equal(result.diagnostics.coverage.indexed,911);
  assert.equal(result.diagnostics.coverage.outside_index,84);
  assert.equal(result.diagnostics.coverage.complete,911);
  assert.equal(result.diagnostics.coverage.preview_profiles_emitted,3);
  assert.equal(result.diagnostics.rows.filter(x=>x.closure_status==="out_of_index_scope").length,84);
  assert.ok(result.diagnostics.rows.filter(x=>!x.model_index_covered).every(x=>x.blockers.some(b=>b.code==="closure_out_of_index_scope")));
});

test("preserves the 991/3/1 catalogue status partition and blocks every non-Unresolved row",()=>{
  const result=build();
  assert.deepEqual(result.diagnostics.coverage.canonical_status_counts,{unresolved:991,incompatible:3,unsupported:1});
  const ineligible=result.diagnostics.rows.filter(x=>x.canonical_status!=="unresolved");
  assert.equal(ineligible.length,4);
  assert.ok(ineligible.every(x=>x.preview_eligibility==="blocked"&&x.blockers.some(b=>b.code==="canonical_status_ineligible")));
});

test("incomplete closure produces a blocker and does not fabricate a preview",()=>{
  const inputs=makeInputs();
  const target=inputs.closure.blocks.find(x=>x.block_id==="minecraft:sponge");
  target.closure_status="incomplete";
  target.blockers=["missing_model"];
  inputs.closure.coverage.closure_status_counts={complete:910,incomplete:1};
  const result=build(inputs);
  assert.equal(result.manifest.entries.length,2);
  const diagnostic=result.diagnostics.rows.find(x=>x.block_id==="minecraft:sponge");
  assert.equal(diagnostic.preview_eligibility,"blocked");
  assert.ok(diagnostic.blockers.some(b=>b.code==="model_closure_incomplete"));
});



test("emits model dependency, tint and shade diagnostics for unprofiled canonical rows",()=>{
  const inputs=makeInputs();
  const profiled=new Set(inputs.archetypes.profiles.map(profile=>profile.block_id));
  const target=inputs.closure.blocks.find(block=>!profiled.has(block.block_id));
  assert.ok(target,"the closure fixture must include an indexed non-preview row");
  const sourceDiagnostics={
    missing_resources:[{
      kind:"model",
      resource_id:"minecraft:block/missing_dependency",
      resource_path:"assets/minecraft/models/block/missing_dependency.json"
    }],
    parent_cycles:[{
      root_model_id:"minecraft:block/cyclic_dependency",
      cycle:["minecraft:block/cyclic_dependency","minecraft:block/cyclic_parent","minecraft:block/cyclic_dependency"]
    }],
    texture_variable_errors:[{
      root_model_id:"minecraft:block/unresolved_texture",
      texture_variable_chain:["#all","#missing"]
    }],
    unsupported_constructs:[
      {
        construct:"face.tintindex",
        resource_path:"assets/minecraft/models/block/unsupported.json",
        element_index:0,
        face:"up"
      },
      {
        construct:"element.shade_false",
        resource_path:"assets/minecraft/models/block/unsupported.json",
        element_index:1
      }
    ]
  };
  const sourceBlocker={code:"model_dependency_unresolved",detail:"fixture source blocker"};
  target.closure_status="incomplete";
  target.blockers=[sourceBlocker];
  target.diagnostics=sourceDiagnostics;
  inputs.closure.coverage.closure_status_counts={complete:910,incomplete:1};

  const first=build(inputs),second=build(inputs);
  const diagnostic=first.diagnostics.rows.find(row=>row.block_id===target.block_id);
  assert.equal(first.manifest.entries.length,3,"unprofiled source failures must not alter the approved preview allowlist");
  assert.equal(diagnostic.preview_eligibility,"blocked");
  assert.ok(diagnostic.blockers.some(blocker=>blocker.code==="owner_visual_approval_missing"));
  assert.ok(diagnostic.blockers.some(blocker=>blocker.code==="model_closure_incomplete"));
  assert.ok(diagnostic.blockers.some(blocker=>blocker.code==="source_closure_blocker"
    && blocker.source_blocker.code==="model_dependency_unresolved"));

  for(const [category,code] of [
    ["missing_resources","source_missing_resource"],
    ["parent_cycles","source_parent_cycle"],
    ["texture_variable_errors","source_texture_variable_error"],
    ["unsupported_constructs","source_unsupported_construct"]
  ]) {
    assert.ok(diagnostic.blockers.some(blocker=>blocker.code===code),
      `missing explicit ${category} blocker`);
  }
  assert.ok(diagnostic.blockers.some(blocker=>blocker.message.includes("face.tintindex")));
  assert.ok(diagnostic.blockers.some(blocker=>blocker.message.includes("element.shade_false")));

  const expected=Object.entries(sourceDiagnostics).flatMap(([category,items])=>
    items.map(detail=>({category,detail})));
  const actual=diagnostic.blockers
    .filter(blocker=>blocker.source_diagnostic)
    .map(blocker=>blocker.source_diagnostic);
  const sort=values=>values.slice().sort((left,right)=>
    JSON.stringify(left).localeCompare(JSON.stringify(right)));
  assert.deepEqual(sort(actual),sort(expected));
  assert.equal(first.diagnostics.rows.length,995);
  assert.ok(first.diagnostics.rows
    .filter(row=>row.preview_eligibility==="blocked")
    .every(row=>row.blockers.length>0),"every blocked canonical row must retain an explicit blocker");
  assert.equal(serializeJson(first.diagnostics),serializeJson(second.diagnostics));
});

test("preserves exact dependency, tint-index and shade=false closure blockers",()=>{
  const inputs=makeInputs();
  const target=inputs.closure.blocks.find(x=>x.block_id==="minecraft:sponge");
  const sourceBlockers=[
    {category:"missing_resource",kind:"model",resource_id:"minecraft:block/missing_dependency",resource_path:"assets/minecraft/models/block/missing_dependency.json"},
    {category:"unsupported_construct",construct:"face.tintindex",resource_path:"assets/minecraft/models/block/sponge.json",element_index:0,face:"up"},
    {category:"unsupported_construct",construct:"element.shade_false",resource_path:"assets/minecraft/models/block/sponge.json",element_index:1}
  ];
  target.closure_status="incomplete";
  target.blockers=sourceBlockers;
  inputs.closure.coverage.closure_status_counts={complete:910,incomplete:1};

  const first=build(inputs),second=build(inputs);
  const diagnostic=first.diagnostics.rows.find(x=>x.block_id==="minecraft:sponge");
  const preserved=diagnostic.blockers
    .filter(blocker=>blocker.code==="source_closure_blocker")
    .map(blocker=>blocker.source_blocker)
    .sort((left,right)=>JSON.stringify(left).localeCompare(JSON.stringify(right)));

  assert.equal(first.manifest.entries.length,2);
  assert.equal(diagnostic.preview_eligibility,"blocked");
  assert.deepEqual(preserved,sourceBlockers.slice().sort((left,right)=>JSON.stringify(left).localeCompare(JSON.stringify(right))));
  assert.ok(diagnostic.blockers.some(blocker=>blocker.message.includes("missing_dependency")));
  assert.ok(diagnostic.blockers.some(blocker=>blocker.message.includes("face.tintindex")));
  assert.ok(diagnostic.blockers.some(blocker=>blocker.message.includes("element.shade_false")));
  assert.equal(first.diagnostics.rows.length,995);
  assert.equal(first.diagnostics.rows.filter(row=>row.preview_eligibility==="preview_ready").length,2);
  assert.ok(first.diagnostics.rows
    .filter(row=>row.preview_eligibility==="blocked")
    .every(row=>row.blockers.length>0),"every blocked canonical row must retain an explicit reason");
  assert.equal(serializeJson(first.diagnostics),serializeJson(second.diagnostics));
});

test("rejects catalogue and closure status disagreement",()=>{
  const inputs=makeInputs();
  inputs.closure.blocks[1].catalogue_status="incompatible";
  assert.throws(()=>build(inputs),/closure catalogue status differs/);
});

test("owner map digest mismatch fails closed for the affected profile",()=>{
  const inputs=makeInputs();
  inputs.archetypes.profiles[0].owner_material.maps[0].blake3=digest(7777);
  const result=build(inputs);
  assert.equal(result.manifest.entries.length,2);
  assert.ok(result.diagnostics.rows.find(x=>x.block_id==="minecraft:oak_log").blockers.some(b=>b.code==="owner_map_digest_mismatch"));
});

test("missing owner PBR role fails closed",()=>{
  const inputs=makeInputs();
  inputs.archetypes.profiles[1].owner_material.maps=inputs.archetypes.profiles[1].owner_material.maps.filter(x=>x.role!=="normal");
  const result=build(inputs);
  assert.equal(result.manifest.entries.length,2);
  assert.ok(result.diagnostics.rows.find(x=>x.block_id==="minecraft:oak_planks").blockers.length>0);
});

test("cross-block owner asset aliases are rejected",()=>{
  const inputs=makeInputs();
  const spongeAlbedo=inputs.archetypes.profiles[2].owner_material.maps[0];
  spongeAlbedo.asset_path=inputs.archetypes.profiles[1].owner_material.maps[0].asset_path;
  const result=build(inputs);
  assert.ok(result.diagnostics.rows.find(x=>x.block_id==="minecraft:sponge").blockers.length>0);
});

test("owner assets still represented by LFS pointers are rejected",()=>{
  const inputs=makeInputs();
  const result=buildPreviewData({...inputs,assetsRoot:"/unused",assetCheck:()=>({ok:false,code:"owner_asset_lfs_pointer",message:"Git LFS pointer"})});
  assert.equal(result.manifest.entries.length,0);
  assert.ok(result.diagnostics.rows.find(x=>x.block_id==="minecraft:oak_log").blockers.some(b=>b.code==="owner_asset_lfs_pointer"));
});

test("vanilla texture references never become owner maps",()=>{
  const inputs=makeInputs();
  inputs.archetypes.profiles[2].owner_material.maps[0].texture_resource_id="minecraft:block/wet_sponge";
  const result=build(inputs);
  assert.equal(result.manifest.entries.length,2);
  assert.ok(result.diagnostics.rows.find(x=>x.block_id==="minecraft:sponge").blockers.length>0);
  assert.equal(result.manifest.entries.some(x=>x.block_id==="minecraft:sponge"),false);
});

test("model resources must have exact pinned parent edges",()=>{
  const inputs=makeInputs();
  inputs.closure.models.find(x=>x.model_id==="minecraft:block/oak_log").parent_model_id="minecraft:block/block";
  const result=build(inputs);
  assert.equal(result.manifest.entries.length,2);
  assert.ok(result.diagnostics.rows.find(x=>x.block_id==="minecraft:oak_log").blockers.length>0);
});

test("source provenance is pinned to exact catalogue bytes",()=>{
  const inputs=makeInputs();
  inputs.closure.provenance.catalogue.sha256=digest(812);
  assert.throws(()=>build(inputs),/catalogue SHA-256 does not match/);
});

test("malformed closure format and incomplete index coverage are rejected",()=>{
  const malformed=makeInputs();
  malformed.closure.format_version=99;
  assert.throws(()=>build(malformed),PreviewBuildError);
  const incomplete=makeInputs();
  incomplete.closure.blocks.pop();
  assert.throws(()=>build(incomplete),/exactly 911 identities/);
});

test("Wet Sponge and unapproved identities are never admitted to the preview profile set",()=>{
  const inputs=makeInputs();
  assert.equal(inputs.archetypes.profiles.some(x=>x.block_id==="minecraft:wet_sponge"),false);
  assert.deepEqual(inputs.archetypes.profiles.map(x=>x.block_id).sort(),["minecraft:oak_log","minecraft:oak_planks","minecraft:sponge"]);
});

test("diagnostics serialization and manifest serialization are deterministic",()=>{
  const first=build(),second=build();
  assert.equal(serializeJson(first.manifest),serializeJson(second.manifest));
  assert.equal(serializeJson(first.diagnostics),serializeJson(second.diagnostics));
});

test("builder leaves all input documents unchanged",()=>{
  const inputs=makeInputs();
  const before=JSON.stringify(inputs);
  build(inputs);
  assert.equal(JSON.stringify(inputs),before);
});

test("diagnostics remain deterministic and complete when one profile fails",()=>{
  const inputs=makeInputs();
  inputs.archetypes.profiles[0].owner_material.maps[0].blake3=digest(3333);
  const first=build(inputs),second=build(inputs);
  assert.equal(first.diagnostics.rows.length,995);
  assert.equal(serializeJson(first.diagnostics),serializeJson(second.diagnostics));
  assert.equal(first.manifest.entries.length,2);
});

test("source status, IDs and preview manifest stay render-only",()=>{
  const result=build();
  assert.equal(result.manifest.entries.some(x=>x.block_id==="minecraft:wet_sponge"),false);
  assert.equal(result.manifest.policy.preview_only,true);
  assert.equal(result.manifest.policy.admission_effect,"none");
  assert.deepEqual(result.manifest.policy.contexts,["preview","editor","offscreen"]);
  assert.equal(result.manifest.entries.some(x=>Object.hasOwn(x,"status")&&x.status!=="unresolved"),false);
});
