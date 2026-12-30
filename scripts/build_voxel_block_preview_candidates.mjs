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
export function buildPreviewCandidate({entry,material,materialHandle,archetype,exists=existsSync}){
 const m=archetype.match??{};
 if(!archetype.preview_only||archetype.collision_shape_id!=="physics_sandbox:full_cube")return {skip:"archetype is not preview-only"};
 if(entry.status!==m.status)return {skip:"status mismatch"};
 if(entry.definition||entry.material_handle)return {skip:"definition already exists"};
 if(entry.source_behavior?.classification!==m.source_behavior_classification)return {skip:"behavior classification mismatch"};
 if(!m.source_class_names?.includes(entry.source_behavior?.source_class_name))return {skip:"source class mismatch"};
 if(entry.behavior_definition?.disposition!==m.behavior_disposition||entry.behavior_definition?.handler?.kind!=="static")return {skip:"source behavior is not static"};
 if(entry.canonical_state?.defaults_status!=="decoded")return {skip:"canonical defaults not decoded"};
 if(m.canonical_state_properties==="empty"&&Object.keys(entry.canonical_state?.properties??{}).length)return {skip:"stateful block requires a variant archetype"};
 if(!entry.target_semantics)return {skip:"target semantics missing"};
 const textures=material?.textures;
 if(!textures?.albedo)return {skip:"owner albedo missing"};
 if(textures.face_variants)return {skip:"face variants require a dedicated archetype"};
 const maps={};
 for(const field of TEXTURE_FIELDS){
  const value=textures[field];if(value==null)continue;
  const absolute=safeAsset(value);
  if(!absolute||!exists(absolute))return {skip:"owner map missing or outside assets root: "+field+"="+value};
  maps[field]=value.replaceAll("\\\\","/");
 }
 if(!maps.albedo)return {skip:"owner albedo missing"};
 const parts=String(entry.block_id).split(":");
 if(parts.length!==2||!parts[0]||!parts[1])return {skip:"invalid namespaced block id"};
 const t=entry.target_semantics;
 return {materialHandle,definition:{
  block_id:{namespace:parts[0],path:parts[1]},
  properties:{...(entry.canonical_state.default_properties??{})},
  capabilities:{
   model:{geometry:archetype.render.geometry,face_textures:{},default_texture:maps,face_uv:{},culling:archetype.render.culling},
   model_variants:[],render_class:archetype.render.render_class,
   collision:archetype.candidate_physics.collision,selection:archetype.candidate_physics.selection,
   occlusion:archetype.candidate_physics.occlusion,physical:archetype.candidate_physics.physical,
   interactions:{breakable:Boolean(t.diggable),placeable:true,replaceable:false},
   fluid:null,waterloggable:false,light:{emitted:t.emitted_block_light,filter:t.block_light_filter},
   support:archetype.candidate_physics.support,
   mining:{hardness:t.hardness,blast_resistance:t.blast_resistance,diggable:t.diggable,
    harvest_tool_item_ids:t.harvest_tool_item_ids??null,drop_item_numeric_ids:[...(t.drop_item_numeric_ids??[])],source_material:t.material},
   behavior:entry.behavior_definition,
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
    " from exact owner project texture maps. Full-cube render, collision, selection and occlusion are provisional preview assumptions, not source-verified runtime semantics. Catalogue status remains unresolved; this descriptor is not production-registerable.";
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
