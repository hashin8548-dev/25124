import test from "node:test";
import assert from "node:assert/strict";
import {buildCatalogue,buildPreviewCandidate} from "../build_voxel_block_preview_candidates.mjs";
const archetype={id:"static-preview",preview_only:true,collision_shape_id:"physics_sandbox:full_cube",
 match:{status:"unresolved",source_behavior_classification:"static",source_class_names:["net.minecraft.block.Block"],behavior_disposition:"static",canonical_state_properties:"empty"},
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
 assert.match(buildPreviewCandidate({entry:stateful,material,materialHandle:"stone",archetype,exists:()=>true}).skip,/stateful/);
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
