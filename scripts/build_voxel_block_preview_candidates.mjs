import {existsSync,readFileSync,writeFileSync} from "node:fs";
import {dirname,isAbsolute,relative,resolve} from "node:path";
import {fileURLToPath} from "node:url";
const ROOT=resolve(dirname(fileURLToPath(import.meta.url)),"..");
const DATA=resolve(ROOT,"data"),ASSETS=resolve(ROOT,"assets");
const CATALOGUE=resolve(DATA,"voxel_block_catalogue.json");
const MATERIALS=resolve(DATA,"blocks.json");
const ARCHETYPES=resolve(DATA,"voxel_block_preview_archetypes.json");
const TEXTURE_FIELDS=["albedo","normal","specular","roughness","metallic","height","ambient_occlusion","emissive","transparency_mask"];
const readJson=p=>JSON.parse(readFileSync(p,"utf8"));
function safeAsset(p){
 if(typeof p!=="string"||!p.trim()||isAbsolute(p))return null;
 const absolute=resolve(ASSETS,p),rel=relative(ASSETS,absolute);
 return !rel||rel.startsWith("..")||isAbsolute(rel)?null:absolute;
}
function sameValues(actual, expected) {
 if(!Array.isArray(actual)||!Array.isArray(expected)||actual.length!==expected.length)return false;
 const a=[...actual].sort(),e=[...expected].sort();
 return a.every((value,index)=>value===e[index]);
}
function sourceStateMatches(entry, expected) {
 const actual=entry.canonical_state?.properties??{};
 if(expected==="empty")return Object.keys(actual).length===0;
 if(!expected||typeof expected!=="object")return false;
 if(Object.keys(actual).length!==Object.keys(expected).length)return false;
 for(const [name,domain] of Object.entries(expected)){
  const property=actual[name];
  if(!property||!sameValues(property.allowed_values,domain.allowed_values))return false;
  if((property.default_value??null)!==(domain.default_value??null))return false;
  if((entry.canonical_state.default_properties??{})[name]!==domain.default_value)return false;
 }
 return true;
}
function sourceBehaviorMismatch(entry, match) {
 const evidence=entry.source_behavior??{},behavior=entry.behavior_definition??{},handler=behavior.handler??{};
 if(evidence.classification!==match.source_behavior_classification)return "source behavior classification mismatch";
 if(!match.source_class_names?.includes(evidence.source_class_name))return "source class mismatch";
 if(behavior.disposition!==match.behavior_disposition)return "source behavior disposition mismatch";
 if(handler.kind!==match.behavior_handler_kind)return "source behavior handler kind mismatch";
 const capabilities=evidence.source_class_capability_families??[];
 for(const family of match.required_source_class_capability_families??[])if(!capabilities.includes(family))return "source class capability missing: "+family;
 const handlers=handler.kind==="composite"?(handler.handlers??[]):[handler];
 for(const kind of match.required_handler_kinds??[])if(!handlers.some(item=>item.kind===kind))return "source behavior handler missing: "+kind;
 if(match.require_blocked_handler&&!handlers.some(item=>item.kind==="blocked"))return "source behavior lacks the required blocked handler";
 return null;
}
function resolveMaps(source, assetRoot, exists) {
 if(!source||typeof source!=="object")return {skip:"owner texture map group is missing"};
 const maps={};
 for(const field of TEXTURE_FIELDS){
  const value=source[field];if(value==null)continue;
  const absolute=safeAsset(value);
  if(!absolute||!exists(absolute))return {skip:"owner map missing or outside assets root: "+field+"="+value};
  maps[field]=value.replaceAll("\\\\","/");
 }
 if(!maps.albedo)return {skip:"owner albedo is absent"};
 return {maps};
}
function buildModel({entry,material,archetype,exists}) {
 const render=archetype.render??{},binding=render.texture_binding??{kind:"default"};
 const faceTextures={};
 let defaultTexture=null;
 if(binding.kind==="default"){
  if(material.textures?.face_variants)return {skip:"source face variants require a face-mapped archetype"};
  const resolved=resolveMaps(material.textures,ASSETS,exists);
  if(resolved.skip)return resolved;
  defaultTexture=resolved.maps;
 }else if(binding.kind==="face_variants"){
  for(const [face,group] of Object.entries(binding.faces??{})){
   const source=material.textures?.face_variants?.[group];
   const resolved=resolveMaps(source,ASSETS,exists);
   if(resolved.skip)return {skip:group+": "+resolved.skip};
   faceTextures[face]=resolved.maps;
  }
  if(Object.keys(faceTextures).length!==6)return {skip:"face-mapped archetype must resolve all six cube faces"};
 }else{
  return {skip:"unsupported texture binding kind: "+binding.kind};
 }
 const model={
  geometry:render.geometry,
  face_textures:faceTextures,
  default_texture:defaultTexture,
  face_uv:render.face_uv??{},
  culling:render.culling
 };
 if(!model.geometry||!model.culling)return {skip:"archetype is missing model geometry/culling"};
 const variants=(render.model_variants??[]).map(variant=>({
  when:variant.when??{},
  weight:variant.weight??1,
  transform:{
   x_rotation_degrees:variant.transform?.x_rotation_degrees??0,
   y_rotation_degrees:variant.transform?.y_rotation_degrees??0,
   mirror_u:variant.transform?.mirror_u??false,
   uv_lock:variant.transform?.uv_lock??false
  },
  model
 }));
 return {model,variants};
}
export function buildPreviewCandidate({entry,material,materialHandle,archetype,exists=existsSync}){
 const match=archetype.match??{};
 if(!archetype.preview_only||archetype.collision_shape_id!=="physics_sandbox:full_cube")return {skip:"archetype is not preview-only"};
 if(entry.status!==match.status)return {skip:"status mismatch"};
 if(entry.definition||entry.material_handle)return {skip:"definition already exists"};
 const behaviorMismatch=sourceBehaviorMismatch(entry,match);if(behaviorMismatch)return {skip:behaviorMismatch};
 if(entry.canonical_state?.defaults_status!=="decoded")return {skip:"canonical defaults not decoded"};
 if(!sourceStateMatches(entry,match.canonical_state_properties))return {skip:"canonical state domain does not match archetype"};
 if(!entry.target_semantics)return {skip:"target semantics missing"};
 const modelResult=buildModel({entry,material,archetype,exists});
 if(modelResult.skip)return modelResult;
 const properties={};
 for(const [name,property] of Object.entries(entry.canonical_state.properties??{})){
  properties[name]={allowed_values:[...property.allowed_values],default_value:property.default_value??null};
 }
 const t=entry.target_semantics,candidatePhysics=archetype.candidate_physics??{};
 return {materialHandle,definition:{
  block_id:{namespace:entry.block_id.split(":")[0],path:entry.block_id.split(":")[1]},
  properties,
  capabilities:{
   model:modelResult.model,
   model_variants:modelResult.variants,
   render_class:archetype.render.render_class,
   collision:candidatePhysics.collision,
   selection:candidatePhysics.selection,
   occlusion:candidatePhysics.occlusion,
   support_faces:candidatePhysics.support_faces,
   physical:candidatePhysics.physical,
   interactions:{breakable:Boolean(t.diggable),placeable:true,replaceable:false},
   fluid:null,waterloggable:false,
   light:{emitted:t.emitted_block_light,filter:t.block_light_filter},
   support:candidatePhysics.support,
   mining:{hardness:t.hardness,blast_resistance:t.blast_resistance,diggable:t.diggable,
    harvest_tool_item_ids:t.harvest_tool_item_ids??null,drop_item_numeric_ids:[...(t.drop_item_numeric_ids??[])],source_material:t.material},
   behavior:entry.behavior_definition.handler,
   persistence:{persist_pending_ticks:false,behavior_payload_version:null,random_tick_policy:"none",scheduled_tick_policy:{kind:"none"}}
  }
 }};
}
function counts(entries){const c={};for(const e of entries)c[e.status]=(c[e.status]??0)+1;return c;}
export function buildCatalogue({catalogue,materials,archetypes,existingCandidateIds=new Set()}){
 if(catalogue.schema_version!==4||archetypes.schema_version!==1)throw Error("schema mismatch");
 if(archetypes.policy?.preview_only!==true||archetypes.policy?.admission_effect!=="none")throw Error("preview policy must not admit blocks");
 const before=counts(catalogue.entries),byId=new Map(catalogue.entries.map(e=>[e.block_id,e]));
 const shapeIds=new Set((catalogue.shapes??[]).map(x=>x.shape_id)),generated=[],skipped=[];
 for(const archetype of archetypes.archetypes??[]){
  if(!archetype.preview_only||!shapeIds.has(archetype.collision_shape_id))throw Error("invalid archetype "+archetype.id);
  for(const [handle,material] of Object.entries(materials.blocks??{})){
   const id="minecraft:"+handle,e=byId.get(id);if(!e)continue;
   if(existingCandidateIds.has(id)){skipped.push({block_id:id,reason:"already in candidate supplement"});continue;}
   const result=buildPreviewCandidate({entry:e,material,materialHandle:handle,archetype});
   if(result.skip){skipped.push({block_id:id,reason:result.skip});continue;}
   e.material_handle=result.materialHandle;e.collision_shape_id=archetype.collision_shape_id;e.definition=result.definition;
   e.reason=(e.reason??"")+" Preview-only descriptor generated by "+archetype.id+
     " using the configured source model archetype and exact owner project texture maps. Collision, selection, occlusion and physical properties remain provisional preview assumptions, not complete source-verified runtime semantics. Catalogue status remains unresolved; this descriptor is not production-registerable.";
   generated.push(id);
  }
 }
 const after=counts(catalogue.entries);
 if(JSON.stringify(before)!==JSON.stringify(after))throw Error("candidate generation changed catalogue statuses");
 if(catalogue.entries.some(e=>e.status==="available"||e.status==="local_only"))throw Error("preview generation must never admit a block");
 return {generated,skipped,status_counts:after};
}
function main(){
 const catalogue=readJson(CATALOGUE),materials=readJson(MATERIALS),archetypes=readJson(ARCHETYPES);
 const supplementPath=resolve(DATA,"voxel_block_candidates.json");
 const supplement=readJson(supplementPath);
 const existing=new Set(supplement.entries.map(entry=>entry.block_id));
 const result=buildCatalogue({catalogue,materials,archetypes,existingCandidateIds:existing});
 const byId=new Map(catalogue.entries.map(entry=>[entry.block_id,entry]));
 for(const id of result.generated){
  if(existing.has(id))throw new Error("candidate already exists in supplement: "+id);
  const entry=byId.get(id);
  if(!entry)throw new Error("generated candidate missing from canonical catalogue: "+id);
  supplement.entries.push(entry);
  existing.add(id);
 }
 const targetKeys=["minecraft_version","client_jar_sha1","client_jar_sha256","prismarine_blocks_sha256"];
 const target=readJson(CATALOGUE).target;
 for(const key of targetKeys)if(supplement.target[key]!==target[key])throw new Error("candidate supplement target mismatch: "+key);
 const write=process.argv.includes("--write");
 if(write)writeFileSync(supplementPath,JSON.stringify(supplement,null,2)+"\n","utf8");
 process.stdout.write(JSON.stringify({mode:write?"write":"dry-run",...result,destination:"data/voxel_block_candidates.json",canonicalCatalogueModified:false},null,2)+"\n");
}
if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url))main();
