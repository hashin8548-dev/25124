import test from "node:test";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {buildCatalogue,buildPreviewCandidate} from "../build_voxel_block_preview_candidates.mjs";
const archetype={id:"static-preview",preview_only:true,collision_shape_id:"physics_sandbox:full_cube",
 match:{status:"unresolved",source_behavior_classification:"static",source_class_names:["net.minecraft.block.Block"],behavior_disposition:"static",behavior_handler_kind:"static",canonical_state_properties:"empty"},
 render:{render_class:"opaque",geometry:{kind:"full_cube"},culling:"opaque_full_face"},
 candidate_physics:{collision:{kind:"full_cube"},selection:{kind:"same_as_collision"},occlusion:{full_faces:["down","up","north","south","west","east"]},support:{kind:"none"},physical:{friction:0.6,restitution:0,density_kg_m3:null}}};
const entry=()=>({block_id:"minecraft:stone",status:"unresolved",
 source_behavior:{classification:"static",source_class_name:"net.minecraft.block.Block"},
 behavior_definition:{disposition:"static",handler:{kind:"static"},blockers:[]},
 canonical_state:{defaults_status:"decoded",properties:{},default_properties:{}},
 target_semantics:{emitted_block_light:0,block_light_filter:15,hardness:1.5,blast_resistance:6,diggable:true,harvest_tool_item_ids:null,drop_item_numeric_ids:[22],material:"mineable/pickaxe"}});
const material={textures:{albedo:"textures/block/stone.png",normal:"textures/block/stone_n.png"}};
test("builds a non-admissive preview from exact owner maps",()=>{
 const e=entry(),r=buildPreviewCandidate({entry:e,material,materialHandle:"stone",archetype,exists:()=>true});
 assert.equal(r.skip,undefined);assert.equal(r.definition.capabilities.model.default_texture.albedo,"textures/block/stone.png");assert.equal(e.status,"unresolved");
});
test("rejects dynamic and stateful blocks",()=>{
 const dynamic=entry();dynamic.source_behavior.classification="dynamic";
 assert.match(buildPreviewCandidate({entry:dynamic,material,materialHandle:"stone",archetype,exists:()=>true}).skip,/classification/);
 const stateful=entry();stateful.canonical_state.properties={axis:{}};
 assert.match(buildPreviewCandidate({entry:stateful,material,materialHandle:"stone",archetype,exists:()=>true}).skip,/state domain/);
});
test("rejects missing source textures without fallback",()=>{
 const r=buildPreviewCandidate({entry:entry(),material,materialHandle:"stone",archetype,exists:()=>false});
 assert.match(r.skip,/missing or outside/);
});

test("does not duplicate IDs already owned by the candidate supplement",()=>{
 const catalogue={schema_version:4,entries:[{block_id:"minecraft:stone",status:"unresolved"}],
  shapes:[{shape_id:"physics_sandbox:full_cube"}]};
 const materials={blocks:{stone:{textures:{albedo:"textures/block/stone.png"}}}};
 const archetypes={schema_version:1,policy:{preview_only:true,admission_effect:"none"},archetypes:[{
  id:"static-preview",preview_only:true,collision_shape_id:"physics_sandbox:full_cube",
  match:{status:"unresolved",source_behavior_classification:"static",source_class_names:["net.minecraft.block.Block"],behavior_disposition:"static",canonical_state_properties:"empty"},
  render:{render_class:"opaque",geometry:{kind:"full_cube"},culling:"opaque_full_face"},
  candidate_physics:{collision:{kind:"full_cube"},selection:{kind:"same_as_collision"},
   occlusion:{full_faces:["down","up","north","south","west","east"]},support:{kind:"none"},
   physical:{friction:0.6,restitution:0,density_kg_m3:null}}
 }]};
 const result=buildCatalogue({catalogue,materials,archetypes,existingCandidateIds:new Set(["minecraft:stone"])});
 assert.deepEqual(result.generated,[]);
 assert.equal(result.skipped[0].reason,"already in candidate supplement");
 assert.equal(catalogue.entries[0].status,"unresolved");
 assert.equal(catalogue.entries[0].definition,undefined);
});


const pillarArchetype={
 id:"pillar-axis-owner-pbr-preview",preview_only:true,collision_shape_id:"physics_sandbox:full_cube",
 match:{
  status:"unresolved",source_behavior_classification:"dynamic",
  source_class_names:["net.minecraft.block.PillarBlock"],behavior_disposition:"blocked",behavior_handler_kind:"composite",
  required_source_class_capability_families:["axis_oriented_placement"],required_handler_kinds:["axis_oriented_placement"],
  require_blocked_handler:true,canonical_state_properties:{axis:{allowed_values:["x","y","z"],default_value:"y"}}
 },
 render:{
  render_class:"opaque",geometry:{kind:"full_cube"},culling:"opaque_full_face",
  texture_binding:{kind:"face_variants",faces:{down:"top",up:"top",north:"side",south:"side",west:"side",east:"side"}},
  model_variants:[
   {when:{axis:"x"},transform:{x_rotation_degrees:90,y_rotation_degrees:90}},
   {when:{axis:"y"},transform:{x_rotation_degrees:0,y_rotation_degrees:0}},
   {when:{axis:"z"},transform:{x_rotation_degrees:90,y_rotation_degrees:0}}
  ]
 },
 candidate_physics:{
  collision:{kind:"full_cube"},selection:{kind:"same_as_collision"},
  occlusion:{full_faces:["down","up","north","south","west","east"]},
  support_faces:{full_faces:["down","up","north","south","west","east"]},
  support:{kind:"none"},physical:{friction:0.6,restitution:0,density_kg_m3:null}
 }
};
const oakLogEntry=()=>({
 block_id:"minecraft:oak_log",status:"unresolved",
 source_behavior:{classification:"dynamic",source_class_name:"net.minecraft.block.PillarBlock",source_class_capability_families:["axis_oriented_placement"]},
 behavior_definition:{disposition:"blocked",handler:{kind:"composite",handlers:[
  {kind:"axis_oriented_placement",axis_property:"axis",allowed_axes:["x","y","z"]},
  {kind:"blocked",dependencies:["owner axis placement not yet integrated"]}
 ]},blockers:["owner axis placement not yet integrated"]},
 canonical_state:{defaults_status:"decoded",properties:{axis:{allowed_values:["x","y","z"],default_value:"y"}},default_properties:{axis:"y"}},
 target_semantics:{emitted_block_light:0,block_light_filter:15,hardness:2,blast_resistance:2,diggable:true,harvest_tool_item_ids:null,drop_item_numeric_ids:[104],material:"mineable/axe"}
});
const oakLogMaterial={textures:{
 albedo:"textures/block/oak_log.png",normal:"textures/block/oak_log_n.png",specular:"textures/block/oak_log_s.png",
 face_variants:{
  side:{albedo:"textures/block/oak_log.png",normal:"textures/block/oak_log_n.png",specular:"textures/block/oak_log_s.png"},
  top:{albedo:"textures/block/oak_log_top.png",normal:"textures/block/oak_log_top_n.png",specular:"textures/block/oak_log_top_s.png"}
 }
}};
test("builds oak log axis variants from pinned state and owner face maps without unblocking behavior",()=>{
 const entry=oakLogEntry();
 const result=buildPreviewCandidate({entry,material:oakLogMaterial,materialHandle:"oak_log",archetype:pillarArchetype,exists:()=>true});
 assert.equal(result.skip,undefined);
 const def=result.definition;
 assert.deepEqual(def.properties.axis,{allowed_values:["x","y","z"],default_value:"y"});
 assert.equal(def.capabilities.model_variants.length,3);
 assert.deepEqual(def.capabilities.model_variants.map(v=>v.when.axis),["x","y","z"]);
 assert.deepEqual(def.capabilities.model_variants.map(v=>[v.transform.x_rotation_degrees,v.transform.y_rotation_degrees]),[[90,90],[0,0],[90,0]]);
 assert.equal(def.capabilities.model.face_textures.down.albedo,"textures/block/oak_log_top.png");
 assert.equal(def.capabilities.model.face_textures.up.albedo,"textures/block/oak_log_top.png");
 assert.equal(def.capabilities.model.face_textures.north.albedo,"textures/block/oak_log.png");
 assert.equal(def.capabilities.behavior.kind,"composite");
 assert.equal(entry.status,"unresolved");
});
test("rejects pillar preview if the source axis handler is not explicitly blocked",()=>{
 const entry=oakLogEntry();
 entry.behavior_definition.handler.handlers=entry.behavior_definition.handler.handlers.filter(h=>h.kind!=="blocked");
 const result=buildPreviewCandidate({entry,material:oakLogMaterial,materialHandle:"oak_log",archetype:pillarArchetype,exists:()=>true});
 assert.match(result.skip,/blocked handler/);
});


const spongeArchetype={
 id:"sponge-blocked-cube-owner-pbr-preview",preview_only:true,collision_shape_id:"physics_sandbox:full_cube",
 match:{
  status:"unresolved",source_behavior_classification:"dynamic",
  source_class_names:["net.minecraft.block.SpongeBlock"],behavior_disposition:"blocked",
  behavior_handler_kind:"blocked",required_handler_kinds:["blocked"],require_blocked_handler:true,
  canonical_state_properties:"empty"
 },
 render:{render_class:"opaque",geometry:{kind:"full_cube"},culling:"opaque_full_face"},
 candidate_physics:{
  collision:{kind:"full_cube"},selection:{kind:"same_as_collision"},
  occlusion:{full_faces:["down","up","north","south","west","east"]},
  support_faces:{full_faces:["down","up","north","south","west","east"]},
  support:{kind:"none"},physical:{friction:0.6,restitution:0,density_kg_m3:null}
 }
};
const spongeEntry=()=>({
 block_id:"minecraft:sponge",status:"unresolved",
 source_behavior:{classification:"dynamic",source_class_name:"net.minecraft.block.SpongeBlock"},
 behavior_definition:{disposition:"blocked",handler:{kind:"blocked",dependencies:["source sponge neighbor-update/water-absorption lifecycle not integrated"]},blockers:["sponge lifecycle pending"]},
 canonical_state:{defaults_status:"decoded",properties:{},default_properties:{}},
 target_semantics:{emitted_block_light:0,block_light_filter:15,hardness:0.6,blast_resistance:0.6,diggable:true,harvest_tool_item_ids:null,drop_item_numeric_ids:[151],material:"mineable/hoe"}
});
const spongeMaterial={textures:{
 albedo:"textures/block/sponge.png",
 normal:"textures/block/sponge_n.png",
 specular:"textures/block/sponge_s.png"
}};
test("builds a Sponge source-model preview while preserving blocked lifecycle",()=>{
 const entry=spongeEntry();
 const result=buildPreviewCandidate({entry,material:spongeMaterial,materialHandle:"sponge",archetype:spongeArchetype,exists:()=>true});
 assert.equal(result.skip,undefined);
 assert.equal(result.definition.capabilities.model.default_texture.albedo,"textures/block/sponge.png");
 assert.equal(result.definition.capabilities.behavior.kind,"blocked");
 assert.equal(entry.status,"unresolved");
});
test("rejects Sponge when its source-blocked behavior descriptor is weakened",()=>{
 const entry=spongeEntry();
 entry.behavior_definition.handler.kind="static";
 const result=buildPreviewCandidate({entry,material:spongeMaterial,materialHandle:"sponge",archetype:spongeArchetype,exists:()=>true});
 assert.match(result.skip,/handler kind mismatch/);
});

test("committed candidate overlays serialize only their canonical behavior handler",()=>{
 const source=new URL("../../data/voxel_block_candidates.json",import.meta.url);
 const supplement=JSON.parse(readFileSync(source,"utf8"));
 for(const candidate of supplement.entries??[]){
  if(!candidate.definition)continue;
  assert.deepEqual(candidate.definition.capabilities.behavior,candidate.behavior_definition?.handler,
   candidate.block_id+" runtime behavior must equal the canonical handler");
 }
});
