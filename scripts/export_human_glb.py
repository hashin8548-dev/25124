#!/usr/bin/env python3
"""Export the authored human rig to GLB and emit a machine-checkable rig manifest.

Run with:
  blender --background --python scripts/export_human_glb.py
The exporter preserves Blender's source-space Z-up convention. Bevy applies the configured
rig-space conversion, so the JSON action matrices and imported GLB bone locals share a basis.
"""

import json
import struct
from pathlib import Path

import bpy

ROOT = Path(__file__).resolve().parents[1]
MODEL_DIR = ROOT / "assets" / "models" / "entities" / "human"
BLEND_PATH = MODEL_DIR / "human.blend"
CONFIG_PATH = ROOT / "data" / "entity_data" / "human" / "controller.json"
OUTPUT_PATH = MODEL_DIR / "human.glb"
MANIFEST_PATH = MODEL_DIR / "human_model_manifest.json"


def read_glb_json(path: Path) -> dict:
    data = path.read_bytes()
    if len(data) < 20:
        raise RuntimeError(f"GLB is too small: {len(data)} bytes")
    magic, version, total_length = struct.unpack_from("<4sII", data, 0)
    if magic != b"glTF" or version != 2 or total_length != len(data):
        raise RuntimeError("Exported file is not a valid GLB 2.0 container")
    chunk_length, chunk_type = struct.unpack_from("<II", data, 12)
    if chunk_type != 0x4E4F534A or 20 + chunk_length > len(data):
        raise RuntimeError("GLB is missing its JSON chunk")
    return json.loads(data[20:20 + chunk_length].decode("utf-8").rstrip(" \t\r\n\0"))


def matrix_rows(matrix):
    return [[float(matrix[row][column]) for column in range(4)] for row in range(4)]


def expose_collection_path(layer_collection, target_collection):
    """Unhide the target collection and every view-layer ancestor containing it."""
    if layer_collection.collection == target_collection:
        layer_collection.exclude = False
        layer_collection.hide_viewport = False
        target_collection.hide_viewport = False
        target_collection.hide_select = False
        return True

    for child in layer_collection.children:
        if expose_collection_path(child, target_collection):
            layer_collection.exclude = False
            layer_collection.hide_viewport = False
            layer_collection.collection.hide_viewport = False
            layer_collection.collection.hide_select = False
            return True
    return False


def export():
    if not BLEND_PATH.is_file():
        raise FileNotFoundError(BLEND_PATH)
    if not CONFIG_PATH.is_file():
        raise FileNotFoundError(CONFIG_PATH)

    config = json.loads(CONFIG_PATH.read_text(encoding="utf-8"))
    expected_bones = {bone["name"] for bone in config["bones"]}
    expected_parents = {bone["name"]: bone["parent"] for bone in config["bones"]}
    bpy.ops.wm.open_mainfile(filepath=str(BLEND_PATH))

    if not hasattr(bpy.ops.export_scene, "gltf"):
        try:
            bpy.ops.preferences.addon_enable(module="io_scene_gltf2")
        except Exception as exc:
            raise RuntimeError("Blender glTF 2.0 exporter is unavailable") from exc
    if not hasattr(bpy.ops.export_scene, "gltf"):
        raise RuntimeError("Blender glTF 2.0 exporter is still unavailable after add-on enable")

    armatures = [obj for obj in bpy.data.objects if obj.type == "ARMATURE"]
    if not armatures:
        raise RuntimeError("The human Blender file contains no armature object")

    ranked = sorted(
        armatures,
        key=lambda obj: len(expected_bones.intersection({bone.name for bone in obj.data.bones})),
        reverse=True,
    )
    armature = ranked[0]
    actual_bones = {bone.name for bone in armature.data.bones}
    missing = sorted(expected_bones - actual_bones)
    if missing:
        raise RuntimeError(
            "The authored armature does not contain all controller bones: " + ", ".join(missing)
        )

    hierarchy_mismatches = []
    for bone_name, expected_parent in expected_parents.items():
        actual_parent = armature.data.bones[bone_name].parent
        actual_parent_name = actual_parent.name if actual_parent else None
        if actual_parent_name != expected_parent:
            hierarchy_mismatches.append(
                f"{bone_name}: expected parent {expected_parent!r}, got {actual_parent_name!r}"
            )
    if hierarchy_mismatches:
        raise RuntimeError(
            "The authored armature hierarchy differs from controller.json: "
            + "; ".join(hierarchy_mismatches)
        )

    meshes = [
        obj for obj in bpy.data.objects
        if obj.type == "MESH"
        and any(
            modifier.type == "ARMATURE" and modifier.object == armature
            for modifier in obj.modifiers
        )
    ]
    if not meshes:
        raise RuntimeError("No mesh object is bound to the selected human armature")

    # Blender's glTF exporter requires the skin armature to be the mesh parent.
    # Parent the skinned meshes in-memory and retain their evaluated world transforms;
    # this export-only change does not write back to the source .blend file.
    for obj in meshes:
        world_matrix = obj.matrix_world.copy()
        obj.parent = armature
        obj.matrix_parent_inverse = armature.matrix_world.inverted()
        obj.matrix_world = world_matrix

    # Source mesh objects share names with several deform joints (Head, Torso,
    # Arm_L/R, Leg_L/R). Prefix mesh node names during export so runtime name-based
    # animation binding can only resolve the actual skeleton joints.
    mesh_names = [
        {"source_name": obj.name, "export_name": f"Mesh_{obj.name}"}
        for obj in meshes
    ]
    for obj, name in zip(meshes, mesh_names, strict=True):
        obj.name = name["export_name"]

    active_object = bpy.context.object
    if active_object and active_object.mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")
    bpy.ops.object.select_all(action="DESELECT")

    # The source .blend intentionally stores its deformation armature in a hidden
    # collection. Clearing only Object.hide flags is insufficient: Blender still
    # reports the object as invisible and refuses to select it while any ancestor
    # LayerCollection is excluded or hidden. Expose the armature's collection path
    # for this export process only; the source .blend is never saved.
    view_layer = bpy.context.view_layer
    for collection in armature.users_collection:
        if not expose_collection_path(view_layer.layer_collection, collection):
            raise RuntimeError(
                f"Armature collection '{collection.name}' is not present in the active view layer"
            )
        collection.hide_viewport = False
        collection.hide_select = False

    if armature.hide_get(view_layer=view_layer):
        armature.hide_set(False, view_layer=view_layer)
    if armature.hide_viewport:
        armature.hide_viewport = False
    if armature.hide_select:
        armature.hide_select = False

    armature.select_set(True, view_layer=view_layer)
    for obj in meshes:
        obj.select_set(True)
    bpy.context.view_layer.objects.active = armature
    bpy.context.view_layer.update()
    if not armature.visible_get(view_layer=view_layer) or not armature.select_get(view_layer=view_layer):
        raise RuntimeError(
            "The authored armature could not be made visible and selected for glTF export: "
            f"visible={armature.visible_get(view_layer=view_layer)}, "
            f"selected={armature.select_get(view_layer=view_layer)}, "
            f"hidden={armature.hide_get(view_layer=view_layer)}, "
            f"collection_hidden={[collection.name for collection in armature.users_collection if collection.hide_viewport]}"
        )

    # Capture the actual export inputs before the glTF operator mutates selection.
    view_layer_objects = bpy.context.view_layer.objects
    mesh_diagnostics = []
    for obj in meshes:
        modifier_diagnostics = [
            {
                "type": modifier.type,
                "object": modifier.object.name if modifier.type == "ARMATURE" and modifier.object else None,
                "show_viewport": bool(modifier.show_viewport),
                "show_render": bool(modifier.show_render),
            }
            for modifier in obj.modifiers
        ]
        weighted_groups = set()
        weighted_vertices = 0
        positive_weight_count = 0
        for vertex in obj.data.vertices:
            has_weight = False
            for assignment in vertex.groups:
                if assignment.weight > 1.0e-8:
                    group = obj.vertex_groups[assignment.group]
                    weighted_groups.add(group.name)
                    positive_weight_count += 1
                    has_weight = True
            weighted_vertices += int(has_weight)
        mesh_diagnostics.append({
            "name": obj.name,
            "parent": obj.parent.name if obj.parent else None,
            "vertex_count": len(obj.data.vertices),
            "vertex_group_names": [group.name for group in obj.vertex_groups],
            "weighted_group_names": sorted(weighted_groups),
            "weighted_vertex_count": weighted_vertices,
            "positive_weight_count": positive_weight_count,
            "modifiers": modifier_diagnostics,
        })
    source_diagnostic = {
        "armature_object": armature.name,
        "armature_selected_before_export": bool(armature.select_get()),
        "armature_in_view_layer": view_layer_objects.get(armature.name) == armature,
        "armature_visible": bool(armature.visible_get()),
        "armature_hidden": bool(armature.hide_get()),
        "armature_hide_viewport": bool(armature.hide_viewport),
        "armature_hide_render": bool(armature.hide_render),
        "armature_hide_select": bool(armature.hide_select),
        "armature_collections": [collection.name for collection in armature.users_collection],
        "active_object": bpy.context.view_layer.objects.active.name
            if bpy.context.view_layer.objects.active else None,
        "bones": [
            {
                "name": bone.name,
                "parent": bone.parent.name if bone.parent else None,
                "use_deform": bool(bone.use_deform),
            }
            for bone in armature.data.bones
        ],
        "meshes": mesh_diagnostics,
    }
    print("HUMAN_RIG_SOURCE_DIAGNOSTIC=" + json.dumps(source_diagnostic, sort_keys=True))

    operator = bpy.ops.export_scene.gltf
    available = set(operator.get_rna_type().properties.keys())
    options = {
        "filepath": str(OUTPUT_PATH),
        "export_format": "GLB",
        "use_selection": True,
        "export_skins": True,
        "export_def_bones": False,
        "export_rest_position_armature": True,
        "export_leaf_bone": False,
        "export_animations": False,
        "export_yup": False,
        "export_apply": False,
        "export_cameras": False,
        "export_lights": False,
        "export_materials": "EXPORT",
        "export_image_format": "AUTO",
    }
    kwargs = {key: value for key, value in options.items() if key in available}
    required = {"filepath", "export_format", "use_selection", "export_skins"}
    unsupported = sorted(required - set(kwargs))
    if unsupported:
        raise RuntimeError("Blender exporter lacks required options: " + ", ".join(unsupported))
    result = operator(**kwargs)
    if "FINISHED" not in result or not OUTPUT_PATH.is_file():
        raise RuntimeError(f"Blender glTF export did not finish successfully: {result}")

    gltf = read_glb_json(OUTPUT_PATH)
    gltf_nodes = gltf.get("nodes", [])
    node_names = [node.get("name") for node in gltf_nodes if node.get("name")]
    node_name_counts = {name: node_names.count(name) for name in expected_bones}
    missing_nodes = sorted(name for name, count in node_name_counts.items() if count == 0)
    duplicate_nodes = sorted(name for name, count in node_name_counts.items() if count > 1)

    if missing_nodes or duplicate_nodes:
        skin_summaries = []
        for skin in gltf.get("skins", []):
            joint_indices = skin.get("joints", [])
            skin_summaries.append({
                "name": skin.get("name"),
                "joint_count": len(joint_indices),
                "joint_names": [
                    gltf_nodes[index].get("name")
                    for index in joint_indices
                    if isinstance(index, int) and 0 <= index < len(gltf_nodes)
                ],
                "skeleton": skin.get("skeleton"),
            })
        diagnostic = {
            "armature_object": armature.name,
            "armature_bone_count": len(armature.data.bones),
            "armature_selected": bool(armature.select_get()),
            "mesh_objects": mesh_names,
            "export_options": kwargs,
            "gltf_node_count": len(gltf_nodes),
            "gltf_node_names": node_names,
            "gltf_skins": skin_summaries,
            "scene_roots": gltf.get("scenes", []),
        }
        print("HUMAN_GLTF_DIAGNOSTIC=" + json.dumps(diagnostic, sort_keys=True))

    if missing_nodes:
        raise RuntimeError(
            "Exported GLB is missing controller bone nodes: "
            + ", ".join(missing_nodes)
            + "; actual node names were printed in HUMAN_GLTF_DIAGNOSTIC"
        )
    if duplicate_nodes:
        raise RuntimeError(
            "Exported GLB contains ambiguous controller node names: "
            + ", ".join(duplicate_nodes)
        )
    if not gltf.get("skins"):
        raise RuntimeError("Exported GLB contains no glTF skin; the model would not deform")

    manifest = {
        "schema_version": 1,
        "blender_version": bpy.app.version_string,
        "source_blend": str(BLEND_PATH.relative_to(ROOT)).replace("\\", "/"),
        "output_glb": str(OUTPUT_PATH.relative_to(ROOT)).replace("\\", "/"),
        "glb_bytes": OUTPUT_PATH.stat().st_size,
        "armature_object": armature.name,
        "mesh_objects": mesh_names,
        "expected_controller_bones": sorted(expected_bones),
        "armature_bones": [
            {
                "name": bone.name,
                "parent": bone.parent.name if bone.parent else None,
                "use_deform": bool(bone.use_deform),
                "head_local": [float(value) for value in bone.head_local],
                "tail_local": [float(value) for value in bone.tail_local],
                "matrix_local_rows": matrix_rows(bone.matrix_local),
            }
            for bone in armature.data.bones
        ],
        "gltf_nodes": [
            {
                "name": node.get("name"),
                "translation": node.get("translation"),
                "rotation": node.get("rotation"),
                "scale": node.get("scale"),
                "children": node.get("children", []),
            }
            for node in gltf.get("nodes", [])
            if node.get("name") in expected_bones
        ],
        "skin_joint_counts": [len(skin.get("joints", [])) for skin in gltf["skins"]],
    }
    MANIFEST_PATH.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(
        "Human model export complete: "
        f"{OUTPUT_PATH} ({manifest['glb_bytes']} bytes), "
        f"{len(manifest['gltf_nodes'])} mapped glTF bone nodes"
    )


if __name__ == "__main__":
    export()
