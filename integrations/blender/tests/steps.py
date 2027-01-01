# SPDX-License-Identifier: GPL-3.0-or-later
"""Runs inside Blender for `crates/aether_agent/tests/blender_program.rs`: does one step for each
line that comes in, and answers with a line of JSON."""

import json
import pathlib
import sys
import time
import traceback

import bpy
from mathutils import Euler, Matrix, Vector

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import aether_connector as addon  # noqa: E402
from aether_connector import client, convert, ids, movers, pictures, reader, rigs, session  # noqa: E402

ADDRESS = pathlib.Path(sys.argv[sys.argv.index("--") + 1])
client.address_file = lambda: ADDRESS


def link(collection, name, data):
    ob = bpy.data.objects.new(name, data)
    collection.objects.link(ob)
    return ob


def curve(action, kind, path, index, keys):
    try:
        bag = next(c for k, _, c in rigs.bags(action) if k == kind)
    except StopIteration:
        bag = rigs._new_curves(action, kind, "x")
    made = bag.new(path, index=index)
    for frame, value in keys:
        made.keyframe_points.insert(frame, value).interpolation = "LINEAR"


def build(_):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    addon.register()
    scene = bpy.context.scene
    scene.render.fps = 24
    furniture = bpy.data.collections.new("Furniture")
    small = bpy.data.collections.new("Small")
    scene.collection.children.link(furniture)
    furniture.children.link(small)

    wood = bpy.data.materials.new("Wood")
    wood.use_nodes = True  # Needed before 5.0
    nodes, links = wood.node_tree.nodes, wood.node_tree.links
    image = bpy.data.images.new("Grain", 4, 2)
    image.pixels = [v / 31 if v % 4 != 3 else 1.0 for v in range(32)]
    image.pack()
    texture = nodes.new("ShaderNodeTexImage")
    texture.image = image
    shader = next(n for n in nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
    links.new(texture.outputs["Color"], shader.inputs["Base Color"])
    noise = nodes.new("ShaderNodeTexNoise")
    links.new(noise.outputs[0], shader.inputs["Roughness"])
    steel = bpy.data.materials.new("Steel")
    steel.use_nodes = True
    shader = next(n for n in steel.node_tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
    shader.inputs["Metallic"].default_value = 1.0
    shader.inputs["Base Color"].default_value = (0.1, 0.2, 0.3, 1)

    # Two quads and a triangle, with a loose edge.
    mesh = bpy.data.meshes.new("Table")
    places = [(0, 0, 0), (1, 0, 0), (2, 0, 0), (0, 1, 0), (1, 1, 0), (2, 1, 0), (0, 2, 1), (0, 3, 1)]
    mesh.from_pydata(places, [(6, 7)], [(0, 1, 4, 3), (1, 2, 5, 4), (3, 4, 6)])
    mesh.materials.append(wood)
    mesh.materials.append(steel)
    mesh.polygons[1].material_index = 1
    mesh.polygons[0].use_smooth = True
    layer = mesh.uv_layers.new(name="Map")
    for i, corner in enumerate(layer.data):
        corner.uv = (i / 11, 1 - i / 11)
    for edge in mesh.edges:
        ends = tuple(sorted(edge.vertices))
        edge.use_seam, edge.use_edge_sharp = ends == (1, 4), ends in {(1, 4), (0, 3)}
    table = link(furniture, "Table", mesh)
    small.objects.link(table)
    table.location, table.scale = (1, 2, 3), (1, -2, 0.5)
    table.rotation_euler = Euler((0.3, 0.2, 0.1))

    cube = bpy.data.meshes.new("Box")
    corners = [(x, y, z) for x in (0, 1) for y in (0, 1) for z in (0, 1)]
    cube.from_pydata(corners, [], [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6),
                                   (0, 2, 6, 4), (1, 5, 7, 3)])
    box = link(small, "Box", cube)
    box.modifiers.new("Bevel", "BEVEL").width = 0.1
    box.parent = table
    box.matrix_parent_inverse = Matrix.Translation((0, 0, 2)) @ Matrix.Rotation(0.4, 4, "X")

    # A column of two bones with a shape, bent by one of two actions, and a ball in its hand.
    bones = bpy.data.armatures.new("Arm")
    arm = link(scene.collection, "Arm", bones)
    arm.location = (5, 0, 0)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode="EDIT")
    upper = bones.edit_bones.new("Upper")
    upper.head, upper.tail, upper.roll = (0, 0, 0), (0, 0, 1), 0.3
    lower = bones.edit_bones.new("Lower")
    lower.head, lower.tail, lower.parent = (0, 0, 1), (0, 0.3, 2), upper
    bpy.ops.object.mode_set(mode="OBJECT")
    skin = bpy.data.meshes.new("Skin")
    points = [(x, y, z) for z in (0, 1, 2) for x, y in ((0, 0), (0.2, 0), (0.2, 0.2), (0, 0.2))]
    skin.from_pydata(points, [], [(a + r, (a + 1) % 4 + r, (a + 1) % 4 + r + 4, a + r + 4)
                                  for r in (0, 4) for a in range(4)])
    body = link(scene.collection, "Body", skin)
    body.location, body.scale = (5, 0.1, 0), (1, 1, 1.1)
    body.modifiers.new("Armature", "ARMATURE").object = arm
    for name, weights in (("Upper", (1, 0.5, 0)), ("Lower", (0, 0.5, 0.8))):
        group = body.vertex_groups.new(name=name)
        for ring, weight in enumerate(weights):
            if weight:
                group.add(list(range(4 * ring, 4 * ring + 4)), weight, "REPLACE")
    body.shape_key_add(name="Basis")
    wide = body.shape_key_add(name="Wide")
    wide.data[9].co.x += 0.5
    wide.value = 0.25
    bend = bpy.data.actions.new("Bend")
    path = 'pose.bones["Lower"].rotation_quaternion'
    turn = Euler((0.9, 0, 0.4)).to_quaternion()
    for i, (a, b) in enumerate(zip((1, 0, 0, 0), turn)):
        curve(bend, "OBJECT", path, i, [(1, a), (13, b)])
    curve(bend, "OBJECT", 'pose.bones["Upper"].location', 1, [(1, 0), (13, 0.5)])
    rigs._assign(arm, bend)
    nod = bpy.data.actions.new("Nod")
    nod.use_fake_user = True
    curve(nod, "OBJECT", 'pose.bones["Upper"].scale', 0, [(1, 1), (7, 2)])
    curve(nod, "KEY", 'key_blocks["Wide"].value', 0, [(1, 0), (7, 1)])
    ball = link(small, "Ball", None)
    ball.parent, ball.parent_type, ball.parent_bone = arm, "BONE", "Lower"
    ball.location = (0, 0.5, 0)
    bpy.context.view_layer.update()
    bpy.ops.ed.undo_push(message="start")
    return True


def send(choices):
    return session.run(session.send(choices))


def fetch(wanted):
    return session.run(session.fetch(wanted or "shared")), session.state.warnings


def resolve(what):
    return session.run(session.resolve(*what))


def _place(ob):
    bpy.context.view_layer.update()
    # Lights and cameras look along -Z in both programs, so their own axes are not turned.
    own = Matrix() if ob.type in {"LIGHT", "CAMERA"} else convert.TO_BLENDER
    return [v for row in convert.TO_AETHER @ ob.matrix_world @ own for v in row]


def _settings(data):
    if isinstance(data, bpy.types.Camera):
        return {"lens": data.lens, "near": data.clip_start, "far": data.clip_end,
                "dof": data.dof.use_dof, "type": data.type, "scale": data.ortho_scale}
    out = {"type": data.type, "energy": data.energy, "color": list(data.color),
           "shadow": [data.use_shadow, data.shadow_soft_size]}
    if data.type == "SPOT":
        out["spot"] = [data.spot_size, data.spot_blend]
    if data.type == "AREA":
        out["area"] = [data.shape, data.size, data.size_y]
    if data.type != "SUN":
        out["distance"] = data.cutoff_distance if data.use_custom_distance else None
    return out


def look(_):
    """What a test wants to know about everything."""
    out = {}
    for ob in bpy.context.scene.objects:
        one = out[ob.name] = {
            "matrix": _place(ob),
            "place": reader.place_of(ob, ob.parent, bpy.context.evaluated_depsgraph_get()),
            "parent": ob.parent.name if ob.parent else None,
            "bone": ob.parent_bone,
            "collections": sorted(c.name for c in ob.users_collection),
            "modifiers": [m.type for m in ob.modifiers],
            "materials": [s.material.name if s.material else None for s in ob.material_slots],
            "skip": bool(ob.get(ids.SKIP_KEY)),
        }
        if ob.type in {"LIGHT", "CAMERA"}:
            ahead = ob.matrix_world.to_3x3() @ Vector((0, 0, -1))
            one["ahead"] = convert.position(ahead.normalized())
            one["data"] = _settings(ob.data)
        if ob.type == "MESH":
            mesh = ob.data
            one["points"] = [list(convert.position(v.co)) for v in mesh.vertices]
            one["faces"] = [list(p.vertices) for p in mesh.polygons]
            one["slots"] = [p.material_index for p in mesh.polygons]
            one["smooth"] = [p.use_smooth for p in mesh.polygons]
            one["uv"] = [list(c.uv) for c in mesh.uv_layers[0].data] if mesh.uv_layers else []
            one["edges"] = sorted([*sorted(e.vertices), e.use_seam, e.use_edge_sharp]
                                  for e in mesh.edges if e.use_seam or e.use_edge_sharp or e.is_loose)
            one["shapes"] = [k.name for k in mesh.shape_keys.key_blocks] if mesh.shape_keys else []
            one["groups"] = [sorted((ob.vertex_groups[g.group].name, round(g.weight, 3))
                                    for g in v.groups) for v in mesh.vertices]
    nodes = {m.name: sorted(n.bl_idname for n in m.node_tree.nodes)
             for m in bpy.data.materials if m.node_tree}
    return {"objects": out, "nodes": nodes, "actions": sorted(a.name for a in bpy.data.actions)}


def poses(what):
    """Where the points of the body are while an action plays, in the world of Aether."""
    name, frames = what
    scene, arm, body = bpy.context.scene, bpy.data.objects["Arm"], bpy.data.objects["Body"]
    action = bpy.data.actions[name]
    rigs._assign(arm, action)
    has_shape = any(kind == "KEY" for kind, *_ in rigs.bags(action))
    if has_shape:
        rigs._assign(body.data.shape_keys, action)
    out = []
    for frame in frames:
        scene.frame_set(frame)
        evaluated = body.evaluated_get(bpy.context.evaluated_depsgraph_get())
        mesh = evaluated.to_mesh()
        out.append([list(convert.position(evaluated.matrix_world @ v.co)) for v in mesh.vertices])
        evaluated.to_mesh_clear()
    if has_shape:
        body.data.shape_keys.animation_data_clear()
        body.data.shape_keys.key_blocks[1].value = 0.25
    rigs._assign(arm, bpy.data.actions["Bend"])
    scene.frame_set(1)
    return out


def at(what):
    """Where lights and cameras are at some frames, and their settings there."""
    names, frames = what
    scene, out = bpy.context.scene, []
    shown = scene.frame_current
    for frame in frames:
        scene.frame_set(frame)
        depsgraph = bpy.context.evaluated_depsgraph_get()
        now = {}
        for name in names:
            ob = bpy.data.objects[name].evaluated_get(depsgraph)
            matrix = convert.TO_AETHER @ ob.matrix_world
            now[name] = {"matrix": [v for row in matrix for v in row], "data": _settings(ob.data)}
        out.append(now)
    scene.frame_set(shown)
    return out


def _animation(thing):
    data = thing.animation_data if thing else None
    if not data:
        return None
    return {"action": data.action.name if data.action else None,
            "influence": data.action_influence,
            "drivers": [[d.data_path, d.mute] for d in data.drivers],
            "tracks": [[t.name, t.mute] for t in data.nla_tracks]}


def control(names):
    """Everything that decides how objects move, to see that it is given back."""
    out = {}
    for name in names:
        ob = bpy.data.objects[name]
        out[name] = {
            "constraints": [[c.name, c.mute] for c in ob.constraints],
            "object": _animation(ob), "data": _animation(ob.data),
            "data name": ob.data.name if ob.data else None,
            "numbers": movers._numbers(ob, movers.PLACE),
            "note": movers.NOTE in ob,
        }
    return out


def pixels(name):
    """The colours of an image as an 8-bit file has them, the top row first."""
    return pictures.pixels_of(bpy.data.images[name])[:, :, :3].ravel().tolist()


def bones(name):
    """Heads and parents of the bones of an armature, in the world of Aether."""
    ob = bpy.data.objects[name]
    return {b.name: [b.parent.name if b.parent else None,
                     *convert.position(ob.matrix_world @ b.head_local)] for b in ob.data.bones}


def run(code):
    """Edits of the user."""
    exec(code, {"bpy": bpy, "session": session, "ids": ids})
    bpy.context.view_layer.update()
    return True


def live(seconds):
    """Lets the live link run. Without a window, Blender calls no timers."""
    if not session.state.is_live:
        session.go_live()
    end, said = time.monotonic() + seconds, []
    while time.monotonic() < end:
        session._tick()
        if not said or said[-1] != session.state.message:
            said.append(session.state.message)
        time.sleep(0.02)
    return said


def save(path):
    addon.save(path)
    return True


STEPS = {f.__name__: f for f in (build, send, fetch, resolve, look, poses, at, control, pixels, bones, run, live, save)}
print("\nREADY", flush=True)
for line in sys.stdin:
    try:
        name, argument = json.loads(line)
        answer = {"ok": STEPS[name](argument)}
    except Exception as error:
        traceback.print_exc()
        answer = {"error": f"{type(error).__name__}: {error}"}
    print("\nANSWER " + json.dumps(answer), flush=True)
