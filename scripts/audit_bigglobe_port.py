#!/usr/bin/env python3
"""Build/check the Big Globe 3.12.0 source-resource parity ledger.

Reads the extracted source tree only. Writes the manifest/report into this repo.
"""
from __future__ import annotations
import argparse
import hashlib
import json
import re
import subprocess
from collections import Counter, defaultdict, deque
from pathlib import Path

# The extracted source root is supplied explicitly at invocation time.
ID_RE = re.compile(r"(?P<tag>#)?(?P<id>[a-z0-9_.-]+:[a-z0-9_./-]+)(?:\[(?P<state>[^\]]+)\])?")
STATE_RE = re.compile(r"^\s*([a-z0-9_.-]+)\s*=\s*([^,\]]+)\s*$")
MATERIAL_CONTEXT = re.compile(r"block|state|fluid|material|surface|under|filler|ore|host|replace|sediment|palette", re.I)

TYPE_CLASS = {
    "bigglobe:script": "builderb0y.bigglobe.features.ScriptedFeature",
    "bigglobe:natural_tree": "builderb0y.bigglobe.features.NaturalTreeFeature",
    "bigglobe:artificial_tree": "builderb0y.bigglobe.features.ArtificialTreeFeature",
    "bigglobe:overworld_flower_entry": "builderb0y.bigglobe.features.flowers.FlowerEntryFeature",
    "bigglobe:overworld_flower_group": "builderb0y.bigglobe.features.flowers.FlowerGroupFeature",
    "bigglobe:nether_flower": "builderb0y.bigglobe.features.flowers.NetherFlowerFeature",
    "bigglobe:overworld_ore": "builderb0y.bigglobe.features.ores.OverworldOreFeature",
    "bigglobe:nether_ore": "builderb0y.bigglobe.features.ores.NetherOreFeature",
    "bigglobe:overworld_rock_layer_entry": "builderb0y.bigglobe.features.rockLayers.OverworldRockLayerEntryFeature",
    "bigglobe:nether_rock_layer_entry": "builderb0y.bigglobe.features.rockLayers.NetherRockLayerEntryFeature",
    "bigglobe:overworld_rock_layer_group": "builderb0y.bigglobe.features.rockLayers.RockLayerGroupFeature",
    "bigglobe:nether_rock_layer_group": "builderb0y.bigglobe.features.rockLayers.RockLayerGroupFeature",
    "bigglobe:lake": "builderb0y.bigglobe.structures.LakeStructure",
    "bigglobe:mega_tree": "builderb0y.bigglobe.structures.megaTree.MegaTreeStructure",
    "bigglobe:underground_pocket": "builderb0y.bigglobe.structures.UndergroundPocketStructure",
    "bigglobe:scripted": "builderb0y.bigglobe.structures.scripted.ScriptedStructure",
}
REGISTRY_CLASS = {
    "world_preset": "builderb0y.bigglobe.chunkgen.BigGlobeOverworldChunkGenerator",
    "bigglobe_overworld_biome_layout": "builderb0y.bigglobe.settings.BiomeLayout$OverworldBiomeLayout",
    "bigglobe_end_biome_layout": "builderb0y.bigglobe.settings.BiomeLayout$EndBiomeLayout",
    "bigglobe_nether_biome": "builderb0y.bigglobe.settings.NetherSettings",
    "bigglobe_overworld_caves": "builderb0y.bigglobe.settings.OverworldCaveSettings",
    "bigglobe_overworld_caverns": "builderb0y.bigglobe.settings.OverworldCavernSettings",
    "bigglobe_script_structure_placement": "builderb0y.bigglobe.structures.scripted.StructurePlacementScript",
    "structure": "builderb0y.bigglobe.structures.BigGlobeStructure",
}
def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for b in iter(lambda: f.read(1024 * 1024), b""):
            h.update(b)
    return h.hexdigest()
def load(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))
def strings(value, path="$"):
    if isinstance(value, dict):
        for k, v in value.items():
            yield from strings(v, path + "." + str(k))
    elif isinstance(value, list):
        for i, v in enumerate(value):
            yield from strings(v, path + "[" + str(i) + "]")
    elif isinstance(value, str):
        yield path, value
def locate(data_root, p):
    rel = p.relative_to(data_root)
    namespace = rel.parts[0]
    parts = list(rel.parts[1:])
    kind = "resource"
    if "tags" in parts:
        i = parts.index("tags")
        if "worldgen" not in parts[i + 1:]:
            return None
        j = parts.index("worldgen", i + 1)
        registry = parts[j + 1]
        tail = parts[j + 2:]
        kind = "tag"
    elif "worldgen" in parts:
        i = parts.index("worldgen")
        registry = parts[i + 1]
        tail = parts[i + 2:]
    elif "dimension_type" in parts:
        i = parts.index("dimension_type")
        registry = "dimension_type"
        tail = parts[i + 1:]
    elif "bigglobe_wood_palettes" in parts:
        i = parts.index("bigglobe_wood_palettes")
        registry = "bigglobe_wood_palettes"
        tail = parts[i + 1:]
    else:
        return None
    rid = namespace + ":" + "/".join(tail)
    if rid.endswith(".json"):
        rid = rid[:-5]
    return namespace, registry, rid, kind
def class_for(registry, data, root):
    typ = data.get("type") if isinstance(data, dict) else None
    name = TYPE_CLASS.get(typ) or REGISTRY_CLASS.get(registry)
    if not name:
        return None, "unmapped"
    file = root.joinpath(*name.split(".")).with_suffix(".class")
    if file.exists():
        return name, "classfile_present"
    return name, "candidate_classfile_missing"
def subsystem(registry, rel):
    p = rel.lower()
    if registry == "world_preset": return "world-recipe-and-fields"
    if registry == "dimension_type": return "dimension-generation"
    if registry == "biome": return "biome-registry"
    if registry.endswith("biome_layout") or registry == "bigglobe_nether_biome": return "biome-layout-resolver"
    if registry in ("bigglobe_overworld_caves", "bigglobe_overworld_caverns"): return "underground-3d-generation"
    if registry == "bigglobe_skylands": return "skylands-generation"
    if registry == "bigglobe_script_structure_placement": return "structure-placement"
    if registry == "bigglobe_wood_palettes": return "wood-palette-selection"
    if registry == "structure_set": return "structure-placement-and-ownership"
    if registry == "structure": return "structure-geometry-and-ownership"
    if registry == "configured_feature":
        if "lake" in p or "waterfall" in p or "ice" in p: return "water-and-surface-decorators"
        if "tree" in p: return "trees-and-vegetation"
        if "flower" in p or "mushroom" in p: return "ground-cover"
        if "ore" in p: return "ore-generation"
        if "rock_layer" in p: return "geological-strata"
        if "cave" in p or "cavern" in p or "geode" in p or "pocket" in p: return "underground-3d-generation"
        return "configured-feature-scheduler"
    if registry in ("configured_feature", "biome", "structure", "structure_set"): return registry
    return registry + "-resource"
def disposition(registry, rel, rid, kind):
    p = rel.lower().replace("\\", "/")
    tests = []
    reason = "No source-equivalent target producer or scheduler was verified for this resource."
    status = "Missing"
    if registry == "world_preset":
        status, reason = "Adapted", "The 74-layer Overworld field adjunct is implemented, but the target heightfield and environmental graph are not the complete source generator."
        tests = ["terrain::generation::big_globe_fields::tests::*"]
    elif registry == "dimension_type":
        status, reason = "Blocked", "No multi-dimension generator/runtime adapter exists in the current target architecture."
    elif registry == "biome":
        reason = "Only the target's three generic climate profiles exist; the 28 source biome definitions are not resolved."
    elif registry.endswith("biome_layout") or registry == "bigglobe_nether_biome":
        reason = "The inherited source selector tree, restrictions, precedence and surface overrides are not implemented."
    elif registry in ("bigglobe_overworld_caves", "bigglobe_overworld_caverns"):
        reason = "No deterministic 3D cave/cavern volume producer is integrated into TerrainChunkData."
    elif registry == "bigglobe_skylands":
        reason = "No Skylands generator exists; default-preset reachability is separately recorded and not inferred as support."
    elif registry == "bigglobe_wood_palettes":
        reason = "Vegetation currently emits Oak-only approximations and does not resolve source biome tags through WoodPalette."
    elif registry == "bigglobe_script_structure_placement":
        reason = "The source scripted structure placement interpreter and stable structure-start ownership are absent."
    elif registry == "structure_set" and "lake" in p:
        status, reason = "Adapted", "Random-spread lake placement exists; source overlap/structure-accessor ordering remains unproven."
        tests = ["terrain::generation::big_globe_lake_tests::*"]
    elif registry == "structure" and "lake" in p:
        status, reason = "Adapted", "Lake basin/water output exists in the shared chunk worker; structure-piece and overlap parity is incomplete."
        tests = ["terrain::generation::big_globe_lake_tests::*"]
    elif registry == "configured_feature" and ("water_lake" in p or p.endswith("/overworld/ice.json") or "occasional_waterfall" in p):
        status, reason = "Adapted", "Selected lake/water feature invocation, RNG and render/source records are present; persistent block-state, volume and total ordering parity are incomplete."
        tests = ["terrain::generation::big_globe_lake_tests::*"]
    elif registry == "configured_feature" and ("trees/natural/oak" in p or p.endswith("/oak.json")):
        status, reason = "Adapted", "Oak-only tree geometry exists; source palettes, other trees and complete feature decorators are absent."
        tests = ["terrain::generation::vegetation::tests::*", "terrain::vegetation_render::tests::*"]
    elif registry == "configured_feature" and ("vanilla_flower_entries" in p or "vanilla_mushroom_entries" in p):
        status, reason = "Adapted", "Dandelion/Poppy/mushroom approximations exist; source weighted groups and complete selector predicates are absent."
        tests = ["terrain::generation::vegetation::tests::*"]
    elif registry == "configured_feature" and ("rock_layers/vanilla_rocks_entries" in p or "rock_layers/vanilla_deepslate_entries" in p or "rock_layers/bedrock" in p):
        status, reason = "Adapted", "Data-driven target depth profiles exist; source rock center/thickness grids and variation weighting are not equivalent."
        tests = ["terrain::generation::tests::rock_profiles_select_each_geological_material_by_depth_and_preserve_bedrock_boundary"]
    elif kind == "tag" and ("surface_decorators" in p or "water_lake_surface" in p):
        status, reason = "Adapted", "Source tag membership is inventoried; only selected decorators are executed, and complete SortedFeatureTag ordering/write arbitration is not implemented."
        tests = ["terrain::generation::big_globe_lake_tests::*"]
    return status, reason, tests
def snapshot(root):
    def git(*args):
        try:
            return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()
        except Exception:
            return None
    status = git("status", "--porcelain") or ""
    upstream = git("rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}")
    ahead_behind = git("rev-list", "--left-right", "--count", "@{upstream}...HEAD") if upstream else "not configured"
    return {"head": git("rev-parse", "HEAD"), "branch": git("branch", "--show-current"),
            "working_tree_dirty": bool(status), "working_tree_entries": len(status.splitlines()),
            "ahead_behind_upstream": ahead_behind}
def build(source, project):
    data_root = source / "data"
    blocks = load(project / "data" / "blocks.json").get("blocks", {})
    files = []
    for p in data_root.rglob("*.json"):
        loc = locate(data_root, p)
        if loc:
            files.append((p, loc))
    raw = {}
    parsed = {}
    records = []
    for p, (ns, registry, rid, kind) in sorted(files, key=lambda x: x[0].as_posix().lower()):
        key = registry + "|" + rid
        data = load(p)
        parsed[key] = data
        raw.setdefault(rid, []).append(key)
        cls, cls_status = class_for(registry, data, source)
        rel = p.relative_to(data_root).as_posix()
        records.append({
            "resource_key": key, "resource_id": rid, "namespace": ns, "registry": registry,
            "kind": kind, "source_path": rel, "source_sha256": sha(p),
            "source_type_id": data.get("type") if isinstance(data, dict) else None,
            "implementation_class": cls, "implementation_class_resolution": cls_status,
            "target_subsystem": subsystem(registry, rel),
            "source_reachable_from_default_preset": False,
            "reachability_method": "literal JSON reference graph; dynamic script/class references may be missing",
            "dependency_ids": [], "dependency_resource_keys": [], "tag_memberships": [],
            "material_dependencies": [], "validation_status": "Missing",
            "status_reason": "", "validation_tests": []
        })
    bykey = {r["resource_key"]: r for r in records}
    all_ids = set(raw)
    edges = defaultdict(set)
    materials = {}
    for r in records:
        data = parsed[r["resource_key"]]
        deps = set()
        if r["kind"] == "tag" and isinstance(data, dict):
            for i, item in enumerate(data.get("values", [])):
                value = item.get("id") if isinstance(item, dict) else item
                if not isinstance(value, str):
                    continue
                is_tag = value.startswith("#")
                rid = value[1:] if is_tag else value
                if rid in all_ids:
                    for target in raw[rid]:
                        bykey[target]["tag_memberships"].append({
                            "tag_resource_key": r["resource_key"], "declared_index": i,
                            "member_id": value, "member_is_tag": is_tag,
                            "ordering_note": "Declared JSON index only; SortedFeatureTag comparator not established here."
                        })
        for jpath, text in strings(data):
            refs = list(ID_RE.finditer(text))
            for m in refs:
                rid = m.group("id")
                if rid in all_ids:
                    deps.add(("#" if m.group("tag") else "") + rid)
                    edges[r["resource_key"]].update(raw[rid])
            if MATERIAL_CONTEXT.search(jpath) or ("script" in jpath.lower() and ("Block(" in text or "BlockState" in text)):
                for m in refs:
                    if m.group("tag"):
                        continue
                    rid = m.group("id")
                    if rid in all_ids and not MATERIAL_CONTEXT.search(jpath):
                        continue
                    ns, path = rid.split(":", 1)
                    props = {}
                    if m.group("state"):
                        for prop in m.group("state").split(","):
                            sm = STATE_RE.match(prop)
                            if sm:
                                props[sm.group(1)] = sm.group(2).strip()
                    semantic = rid
                    if props:
                        semantic += "[" + ",".join(k + "=" + props[k] for k in sorted(props)) + "]"
                    role = "worldgen_material"
                    if "fluid" in jpath.lower() or path in ("water", "lava"): role = "fluid"
                    elif "ore" in jpath.lower() or "ore" in path: role = "ore"
                    elif any(s in path for s in ("leaves","leaf","fern","flower","mushroom","grass","sugar_cane","cactus","kelp","vine","bamboo","chorus","fungus")): role = "plant_or_foliage"
                    elif any(s in path for s in ("stone","netherrack","basalt","blackstone","granite","diorite","andesite","calcite","tuff","dripstone","bedrock")): role = "rock_or_boundary"
                    elif any(s in path for s in ("sand","gravel","clay","mud","dirt","podzol","nylium")): role = "sediment_or_soil"
                    entry = materials.setdefault(semantic, {
                        "semantic_material_key": semantic, "source_block_id": rid,
                        "source_state_properties": props, "role": role,
                        "target_block_id": path if ns == "minecraft" and path in blocks else None,
                        "target_registered": bool(ns == "minecraft" and path in blocks),
                        "registration_status": "registered" if ns == "minecraft" and path in blocks else "unresolved",
                        "source_references": []
                    })
                    ref = {"resource_key": r["resource_key"], "source_path": r["source_path"], "json_path": jpath}
                    if ref not in entry["source_references"]:
                        entry["source_references"].append(ref)
        r["dependency_ids"] = sorted(deps)
        r["dependency_resource_keys"] = sorted(edges[r["resource_key"]])
    roots = [r["resource_key"] for r in records if r["registry"] == "world_preset"]
    reachable = set(roots)
    q = deque(roots)
    while q:
        item = q.popleft()
        for dep in edges.get(item, ()):
            if dep not in reachable:
                reachable.add(dep)
                q.append(dep)
    for r in records:
        r["source_reachable_from_default_preset"] = r["resource_key"] in reachable
        status, reason, tests = disposition(r["registry"], r["source_path"].split("/", 1)[-1], r["resource_id"], r["kind"])
        r["validation_status"], r["status_reason"], r["validation_tests"] = status, reason, tests
        r["material_dependencies"] = sorted(k for k, v in materials.items() if any(x["resource_key"] == r["resource_key"] for x in v["source_references"]))
    byreg = defaultdict(Counter)
    for r in records:
        byreg[r["registry"]][r["validation_status"]] += 1
    metadata = load(source / "fabric.mod.json") if (source / "fabric.mod.json").exists() else {}
    return {
        "schema_version": 1,
        "manifest_kind": "source_resource_coverage_and_conservative_parity_ledger",
        "source": {
            "product": "Big Globe", "version": metadata.get("version", "3.12.0 expected"),
            "minecraft_version": "1.19.2", "loader": "Fabric",
            "extracted_root": "external extracted source tree (absolute path omitted)",
            "total_json_in_data_tree": sum(1 for _ in data_root.rglob("*.json")),
            "selected_worldgen_dimension_palette_resources": len(records),
            "implementation_surface": "1450 compiled Big Globe .class files; no .java sources in extracted tree"
        },
        "target": {
            **snapshot(project),
            "generation_entrypoint": "WorldGeneration::NaturalTerrain -> TerrainParameters -> generation::generate_chunk -> TerrainChunkData"
        },
        "coverage": {
            "resource_records": len(records),
            "statically_reachable_from_default_preset": sum(r["source_reachable_from_default_preset"] for r in records),
            "status_counts": dict(Counter(r["validation_status"] for r in records)),
            "status_counts_by_registry": {k: dict(v) for k, v in sorted(byreg.items())},
            "reachability_caveat": "Literal JSON identifiers only; class registration and dynamic script lookups may reveal additional edges."
        },
        "material_manifest": sorted(materials.values(), key=lambda x: x["semantic_material_key"]),
        "resources": sorted(records, key=lambda x: (x["registry"], x["resource_id"], x["source_path"]))
    }
def report(m):
    c, s, t = m["coverage"], m["source"], m["target"]
    lines = [
        "# Big Globe 3.12.0 source audit and parity ledger", "",
        "This report is generated from the read-only extracted resource tree. It is an inventory and conservative parity classification, not a completion claim.", "",
        "## Snapshot", "",
        "- Source: Big Globe " + str(s["version"]) + " / Minecraft " + s["minecraft_version"] + " / " + s["loader"],
        "- JSON files in extracted data tree: " + str(s["total_json_in_data_tree"]),
        "- Selected worldgen, dimension-type, wood-palette and worldgen-tag records: " + str(s["selected_worldgen_dimension_palette_resources"]),
        "- Implementation: " + s["implementation_surface"],
        "- Target HEAD: " + str(t["head"]) + " (" + str(t["branch"]) + ")",
        "- Dirty working tree: " + str(t["working_tree_dirty"]) + "; " + str(t["working_tree_entries"]) + " status entries; upstream divergence: " + str(t["ahead_behind_upstream"]), "",
        "## Coverage", "",
        "- Records: " + str(c["resource_records"]),
        "- Literal-reference reachable from default preset: " + str(c["statically_reachable_from_default_preset"]), "",
        "| Status | Count |", "|---|---:|"
    ]
    for status in ("Exact", "Adapted", "Blocked", "Missing"):
        lines.append("| " + status + " | " + str(c["status_counts"].get(status, 0)) + " |")
    lines += ["", "### By registry", "", "| Registry | Exact | Adapted | Blocked | Missing | Total |", "|---|---:|---:|---:|---:|---:|"]
    for registry, counts in c["status_counts_by_registry"].items():
        vals = [counts.get(x, 0) for x in ("Exact", "Adapted", "Blocked", "Missing")]
        lines.append("| " + registry + " | " + " | ".join(map(str, vals + [sum(vals)])) + " |")
    lines += [
        "", "## Implementation status", "",
        "| Area | Current implementation evidence | Classification |", "|---|---|---|",
        "| Terrain grid | 1 m cells, 128 x 128 chunk, continuous heightfield; save-format-7 migration | Preserve; not a source-height parity claim |",
        "| Overworld field stack | 74-layer field adjunct with raw erosion/snow, hilliness, cliffs, shelf, temperature, source final top and snow chance | Adapted; foliage, moisture and magicalness fields remain absent |",
        "| Biomes/layout | Three generic target profiles; no 28-biome inherited source selector | Missing |",
        "| Surface/geology | Target surface and depth-profile selection; lake mud/clay | Adapted; full source strata selector not ported |",
        "| Water | Same-worker lakes/ocean, waterfall source-cell records, render-only ice/lily and sugar-cane attempts | Adapted; overlap order, persistent block state, vertical volume/solver handoff missing |",
        "| Vegetation | Deterministic Oak-only geometry, Dandelion/Poppy/mushrooms, chunk ownership | Adapted; biome WoodPalette and remaining tree/plant profiles missing |",
        "| Caves/caverns/ores/structures | No general 3D feature/volume channel or source structures/ore producers | Missing |",
        "| Nether/End/Skylands | No complete dimension-specific terrain/layout/feature runtime | Blocked / Missing as classified per resource |",
        "| Canonical material adapter | Candidate source material/state keys in JSON only; no complete namespaced adapter | Missing |",
        "", "## Resource-level ledger", "",
        "Every selected resource has a record in data/bigglobe_port_manifest.json, including source path, SHA-256, registry ID, type, class-file resolution, literal dependencies, tag membership/order index, material references, static reachability, target subsystem, status and rationale.",
        "The JSON tag index is the declared resource order only. It is not asserted to equal runtime order where SortedFeatureTag applies a comparator.",
        "", "## Material/state manifest", "",
        "The JSON contains candidate material/state keys found in JSON resource strings and script text, linked to their source resource paths and target catalogue registration status. This is not bytecode-complete: script-generated block references and class constants may add dependencies. Unresolved keys are retained and are never mapped to arbitrary fallbacks.",
        "", "## Determinism and chunk ownership findings", "",
        "- The current target does not expose a general 3D feature/volume record for caves, caverns, ores and arbitrary structures.",
        "- Lake structure overlap/order and structure accessor arbitration are not proven equivalent to Big Globe.",
        "- Full feature execution ordering and random-call behavior must be audited from source class implementations; tag indices alone are insufficient.",
        "- Water and vegetation outputs are not persistent source block states and do not include every vanilla support/obstruction/collision rule.",
        "- Static reachability is a literal-JSON graph; dynamic lookups in compiled scripts/classes may add edges.",
        "", "## Reproduction", "",
        "From the project root run:", "",
        "    python scripts/audit_bigglobe_port.py --source-root \"<path-to-extracted-Big-Globe-3.12.0>\"",
        "    python scripts/audit_bigglobe_port.py --source-root \"<path-to-extracted-Big-Globe-3.12.0>\" --check",
        "", "The audit tool reads the extracted source only and writes the two target report files. It does not modify the source archive.", "",
        "**Acceptance state: not complete.** Missing/blocked resources remain enumerated in the machine-readable manifest.", ""
    ]
    return "\n".join(lines)
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--source-root", type=Path, required=True)
    ap.add_argument("--project-root", type=Path, default=Path(__file__).resolve().parents[1])
    ap.add_argument("--check", action="store_true")
    args = ap.parse_args()
    source = args.source_root.resolve()
    project = args.project_root.resolve()
    manifest_path = project / "data" / "bigglobe_port_manifest.json"
    report_path = project / "docs" / "bigglobe-port-audit.md"
    m = build(source, project)
    if args.check:
        if not manifest_path.exists():
            print("manifest missing: " + str(manifest_path))
            return 2
        old = json.loads(manifest_path.read_text(encoding="utf-8"))
        expected = {x["resource_key"] for x in m["resources"]}
        actual = {x["resource_key"] for x in old.get("resources", [])}
        missing, stale = sorted(expected - actual), sorted(actual - expected)
        if missing or stale:
            print("source coverage mismatch: missing=" + str(len(missing)) + " stale=" + str(len(stale)))
            for x in missing[:30]: print("MISSING " + x)
            for x in stale[:30]: print("STALE " + x)
            return 1
        print("source coverage OK: " + str(len(expected)) + " records")
        return 0
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    report_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(json.dumps(m, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    report_path.write_text(report(m), encoding="utf-8")
    print("resources=" + str(m["coverage"]["resource_records"]))
    print("reachable=" + str(m["coverage"]["statically_reachable_from_default_preset"]))
    print("status=" + json.dumps(m["coverage"]["status_counts"], sort_keys=True))
    print("materials=" + str(len(m["material_manifest"])))
    return 0
if __name__ == "__main__":
    raise SystemExit(main())
