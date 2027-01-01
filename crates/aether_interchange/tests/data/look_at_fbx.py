"""Opens FBX files in Blender and tells what is in them, as one line of JSON for each."""
import json
import sys

import bpy
from mathutils import Matrix

for path in sys.argv[sys.argv.index("--") + 1:]:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=path)
    scene = bpy.context.scene
    out = {"lights": {}, "cameras": [], "meshes": {}}

    def look(when):
        graph = bpy.context.evaluated_depsgraph_get()
        for item in bpy.data.objects:
            if item.type != "MESH":
                continue
            shown = item.evaluated_get(graph)
            # Y is up in Aether.
            places = [shown.matrix_world @ v.co for v in shown.to_mesh().vertices]
            places = [(p.x, p.z, -p.y) for p in places]
            out["meshes"].setdefault(item.name, {})[when] = [
                [f(p[i] for p in places) for i in range(3)] for f in (min, max)]

    for item in bpy.data.objects:
        if item.type == "LIGHT":
            out["lights"][item.name] = item.data.type
        elif item.type == "CAMERA":
            out["cameras"].append(item.name)
    for rig in (item for item in bpy.data.objects if item.type == "ARMATURE"):
        rig.data.pose_position = "REST"
    look("rest")
    for rig in (item for item in bpy.data.objects if item.type == "ARMATURE"):
        rig.data.pose_position = "POSE"
        for action in bpy.data.actions:
            slots = [slot for slot in action.slots if slot.target_id_type == "OBJECT"]
            if not slots:
                continue
            rig.animation_data_create().action = action
            rig.animation_data.action_slot = slots[0]
            # Bones without keys would keep what the last action did to them.
            for bone in rig.pose.bones:
                bone.matrix_basis = Matrix()
            end = action.frame_range[1]
            scene.frame_set(int(end), subframe=end - int(end))
            # Names are like "Arm|Arm|Bend|BaseLayer".
            look(next((p for p in reversed(action.name.split("|")) if p != "BaseLayer"), ""))
    print("LOOK " + json.dumps(out), flush=True)
