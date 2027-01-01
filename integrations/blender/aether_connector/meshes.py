# SPDX-License-Identifier: GPL-3.0-or-later
"""Meshes with their UV map, seams, sharp edges, weights and shapes."""

import bpy
import numpy as np

from . import convert

SEAM, SHARP, SMOOTH = 2, 4, 8
FULL = 65535
SURFACES = {"MESH", "CURVE", "SURFACE", "FONT", "META"}


def armature_modifier(ob):
    for modifier in ob.modifiers:
        if modifier.type == "ARMATURE" and modifier.object and modifier.use_vertex_groups:
            return modifier
    return None


def armature_of(ob):
    """The armature that bends a mesh."""
    if ob.type != "MESH":
        return None
    modifier = armature_modifier(ob)
    if modifier:
        return modifier.object
    if ob.parent and ob.parent.type == "ARMATURE" and ob.parent_type == "ARMATURE":
        return ob.parent
    return None


def has_result(ob):
    """Whether modifiers make another mesh than the one that can be edited."""
    if ob.type != "MESH":
        return True
    return any(m.show_viewport and m.type != "ARMATURE" for m in ob.modifiers)


def has_shapes(ob):
    keys = ob.data.shape_keys if ob.type == "MESH" else None
    return bool(keys and keys.use_relative and len(keys.key_blocks) > 1 and not has_result(ob))


def _get(items, name, kind, width=1):
    values = np.empty(len(items) * width, kind)
    items.foreach_get(name, values)
    return values


def read(ob, depsgraph, warn):
    """The shape of an object for a package, or None if it has no surface."""
    if not has_result(ob):
        return _read(ob, ob.data, warn, False)
    # The bones bend it in Aether, so they must not do that here as well.
    bends = [m for m in ob.modifiers if m.type == "ARMATURE" and m.show_viewport]
    try:
        for modifier in bends:
            modifier.show_viewport = False
        if bends:
            depsgraph.update()
        evaluated = ob.evaluated_get(depsgraph)
        mesh = evaluated.to_mesh(preserve_all_data_layers=True, depsgraph=depsgraph)
        if not mesh:
            return None
        if ob.type == "MESH" and ob.data.shape_keys:
            warn(f"{ob.name}: its modifiers need the shapes as they are, so they do not move")
        shape = _read(ob, mesh, warn, True)
        evaluated.to_mesh_clear()
        return shape
    finally:
        for modifier in bends:
            modifier.show_viewport = True
        if bends:
            depsgraph.update()


def _read(ob, mesh, warn, is_result):
    count = len(mesh.vertices)
    keys = mesh.shape_keys if not is_result else None
    basis = keys.key_blocks[0].data if keys else mesh.vertices
    positions = _get(basis, "co", np.float32, 3)
    sizes = _get(mesh.polygons, "loop_total", np.int32)
    corners = _get(mesh.loops, "vertex_index", np.int32)
    data = {
        "positions": convert.floats(convert.points(positions)),
        "face_sizes": convert.numbers(sizes),
        "face_verts": convert.numbers(corners),
    }
    layers = mesh.uv_layers
    layer = next((u for u in layers if u.active_render), layers.active)
    if layer and len(corners):
        data["uvs"] = convert.floats(_get(layer.data, "uv", np.float32, 2))
    if len(mesh.edges):
        pairs = np.sort(_get(mesh.edges, "vertices", np.int32, 2).reshape(-1, 2), axis=1)
        flags = _get(mesh.edges, "use_seam", bool) * SEAM
        flags = flags + _get(mesh.edges, "use_edge_sharp", bool) * SHARP
        wanted = (flags != 0) | _get(mesh.edges, "is_loose", bool)
        pairs, flags = pairs[wanted], flags[wanted]
        order = np.lexsort((pairs[:, 1], pairs[:, 0]))
        if len(order):
            data["edges"] = convert.numbers(pairs[order])
            if flags.any():
                data["edge_flags"] = convert.numbers(flags[order])
    smooth = _get(mesh.polygons, "use_smooth", bool)
    if smooth.any():
        data["face_flags"] = convert.numbers(smooth * SMOOTH)
    if mesh.has_custom_normals:
        warn(f"{ob.name}: custom normals stay in Blender")
    if len(mesh.color_attributes):
        warn(f"{ob.name}: vertex colours stay in Blender")

    shape = {"data": data, "is_result": is_result}
    slots = _get(mesh.polygons, "material_index", np.int32)
    if slots.any():
        last = max(len(ob.material_slots) - 1, 0)
        shape["slots"] = convert.numbers(np.clip(slots, 0, last))
    ties = {}
    armature = armature_of(ob)
    if armature:
        names = {b.name for b in armature.data.bones}
        groups = [g.name if g.name in names else None for g in ob.vertex_groups]
        joints, bones, weights = _weights(mesh, groups, armature)
        shape["joints"] = joints
        ties["bones"], ties["weights"] = convert.numbers(bones), convert.numbers(weights)
        way = armature.matrix_world.inverted_safe() @ ob.matrix_world
        shape["to_rig"] = convert.columns(way)
    if keys and len(keys.key_blocks) > 1:
        if keys.use_relative:
            shape["shapes"], ties["shapes"] = _shapes(keys)
            shape.setdefault("to_rig", [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0])
        else:
            warn(f"{ob.name}: only relative shape keys are shared")
    if ties:
        data["ties"] = ties
    return shape if count else None


def _weights(mesh, groups, armature):
    """The four strongest bones of each vertex. An empty name stands for no bone."""
    used, lists = {}, []
    deforms = {b.name for b in armature.data.bones if b.use_deform}
    names = [n if n in deforms else None for n in groups]
    for vertex in mesh.vertices:
        own = [
            (g.weight, g.group) for g in vertex.groups
            if g.weight > 0 and g.group < len(names) and names[g.group]
        ]
        own.sort(key=lambda w: (-w[0], w[1]))
        lists.append(own[:4])
    joints = []

    def number(name):
        if name not in used:
            used[name] = len(joints)
            joints.append(name)
        return used[name]

    bones = np.zeros((len(lists), 4), np.uint32)
    weights = np.zeros((len(lists), 4), np.uint32)
    for i, own in enumerate(lists):
        total = sum(w for w, _ in own)
        parts = [int(w / total * FULL) for w, _ in own] if own else []
        if not parts or not parts[0]:
            bones[i, 0], weights[i, 0] = number(""), FULL
            continue
        parts[0] += FULL - sum(parts)
        for k, (part, (_, group)) in enumerate(zip(parts, own)):
            if part:
                bones[i, k], weights[i, k] = number(names[group]), part
    return joints, bones, weights


def _shapes(keys):
    infos, shapes = [], []
    animated = set()
    if keys.animation_data and keys.animation_data.drivers:
        animated = {d.data_path for d in keys.animation_data.drivers}
    for number, block in enumerate(keys.key_blocks[1:]):
        path = f'key_blocks["{bpy.utils.escape_identifier(block.name)}"].value'
        rest = 0.0 if block.mute or path in animated else block.value
        infos.append({"name": block.name, "rest": rest})
        own = _get(block.data, "co", np.float32, 3)
        base = _get((block.relative_key or keys.key_blocks[0]).data, "co", np.float32, 3)
        by = convert.points(own - base)
        moved = np.flatnonzero(np.abs(by).max(axis=1) > 1e-7)
        shapes.append({
            "morph": number,
            "verts": convert.numbers(moved),
            "shifts": convert.floats(by[moved]),
        })
    return infos, shapes


# Taking over a mesh from Aether.


class _New:
    """The lists of a shape, in Blender's coordinates."""

    def __init__(self, shape):
        data = shape["data"]
        self.positions = convert.from_points(convert.from_floats(data["positions"]))
        self.sizes = convert.from_numbers(data["face_sizes"]).astype(np.int32)
        self.corners = convert.from_numbers(data["face_verts"]).astype(np.int32)
        self.uvs = convert.from_floats(data.get("uvs"))
        self.edges = convert.from_numbers(data.get("edges")).astype(np.int32).reshape(-1, 2)
        self.edge_flags = convert.from_numbers(data.get("edge_flags"))
        self.face_flags = convert.from_numbers(data.get("face_flags"))
        self.slots = convert.from_numbers(shape.get("slots"))
        self.joints = shape.get("joints") or []
        self.shapes = shape.get("shapes") or []
        ties = data.get("ties") or {}
        self.bones = convert.from_numbers(ties.get("bones")).reshape(-1, 4)
        self.weights = convert.from_numbers(ties.get("weights")).reshape(-1, 4)
        self.shifts = ties.get("shapes") or []


def _is_same_form(mesh, new):
    return (
        len(mesh.vertices) == len(new.positions)
        and len(mesh.polygons) == len(new.sizes)
        and len(mesh.loops) == len(new.corners)
        and np.array_equal(_get(mesh.polygons, "loop_total", np.int32), new.sizes)
        and np.array_equal(_get(mesh.loops, "vertex_index", np.int32), new.corners)
    )


def write(ob, shape, warn):
    """Replaces the mesh of an object. As much as possible of the old one is kept."""
    new = _New(shape)
    if ob.data.users > 1 or ob.data.library:
        # Others that share the mesh were not edited.
        ob.data = ob.data.copy()
    mesh = ob.data
    is_same = _is_same_form(mesh, new)
    keys_animation = None
    if mesh.shape_keys and (not is_same or not new.shapes):
        if mesh.shape_keys.animation_data:
            keys_animation = mesh.shape_keys.animation_data.action
        ob.shape_key_clear()
    if is_same:
        mesh.vertices.foreach_set("co", new.positions.ravel())
    else:
        if len(mesh.uv_layers) > 1 or len(mesh.color_attributes):
            warn(f"{ob.name}: it has new faces, so other UV maps and vertex colours are gone")
        name = mesh.uv_layers.active.name if mesh.uv_layers.active else "UVMap"
        _build(mesh, new, name)
    _marks(mesh, new)
    if new.shapes:
        _write_shapes(ob, new, keys_animation)
    if new.joints:
        _write_weights(ob, new)
    mesh.update()


def _build(mesh, new, uv_name):
    mesh.clear_geometry()
    mesh.vertices.add(len(new.positions))
    mesh.vertices.foreach_set("co", new.positions.ravel())
    if len(new.edges):
        mesh.edges.add(len(new.edges))
        mesh.edges.foreach_set("vertices", new.edges.ravel())
    if len(new.sizes):
        mesh.loops.add(len(new.corners))
        mesh.loops.foreach_set("vertex_index", new.corners)
        mesh.polygons.add(len(new.sizes))
        starts = np.concatenate(([0], np.cumsum(new.sizes)[:-1])).astype(np.int32)
        mesh.polygons.foreach_set("loop_start", starts)
    mesh.update(calc_edges=bool(len(new.sizes)), calc_edges_loose=bool(len(new.edges)))
    if len(new.uvs) and not mesh.uv_layers:
        mesh.uv_layers.new(name=uv_name, do_init=False)


def _marks(mesh, new):
    """UV map, smooth faces, slots, seams and sharp edges."""
    faces = len(mesh.polygons)
    if len(new.uvs):
        layer = next((u for u in mesh.uv_layers if u.active_render), None)
        layer = layer or mesh.uv_layers.new(name="UVMap", do_init=False)
        layer.data.foreach_set("uv", new.uvs)
    if faces:
        flags = new.face_flags if len(new.face_flags) else np.zeros(faces, np.uint32)
        mesh.polygons.foreach_set("use_smooth", (flags & SMOOTH) != 0)
        slots = new.slots if len(new.slots) else np.zeros(faces, np.uint32)
        mesh.polygons.foreach_set("material_index", slots.astype(np.int32))
    if not len(mesh.edges):
        return
    pairs = np.sort(_get(mesh.edges, "vertices", np.int32, 2).reshape(-1, 2), axis=1)
    flags = np.zeros(len(pairs), np.uint32)
    if len(new.edge_flags):
        width = np.int64(len(mesh.vertices))
        number = pairs[:, 0] * width + pairs[:, 1]
        order = np.argsort(number)
        ends = np.sort(new.edges, axis=1)
        wanted = ends[:, 0] * width + ends[:, 1]
        found = np.minimum(np.searchsorted(number[order], wanted), len(order) - 1)
        is_there = number[order][found] == wanted
        flags[order[found[is_there]]] = new.edge_flags[is_there]
    mesh.edges.foreach_set("use_seam", (flags & SEAM) != 0)
    mesh.edges.foreach_set("use_edge_sharp", (flags & SHARP) != 0)


def _write_shapes(ob, new, animation):
    keys = ob.data.shape_keys
    if not keys:
        ob.shape_key_add(name="Basis", from_mix=False)
        keys = ob.data.shape_keys
    base = new.positions
    wanted = {s["name"] for s in new.shapes}
    for block in list(keys.key_blocks)[1:]:
        if block.name not in wanted:
            ob.shape_key_remove(block)
    keys.key_blocks[0].data.foreach_set("co", base.ravel())
    by_name = {keys.key_blocks[0].name: base}
    for info, shift in zip(new.shapes, sorted(new.shifts, key=lambda s: s["morph"])):
        block = keys.key_blocks.get(info["name"])
        if not block:
            block = ob.shape_key_add(name=info["name"], from_mix=False)
            block.value = info["rest"]
        start = by_name.get(block.relative_key.name, base)
        place = start.copy()
        by = convert.from_points(convert.from_floats(shift["shifts"]))
        place[convert.from_numbers(shift["verts"])] += by
        block.data.foreach_set("co", place.ravel())
        by_name[block.name] = place
    if animation:
        keys.animation_data_create().action = animation


def _write_weights(ob, new):
    count = len(new.positions)
    if not len(new.weights):
        # The whole mesh follows the first bone.
        new.weights = np.tile(np.array((FULL, 0, 0, 0), np.uint32), (count, 1))
        new.bones = np.zeros((count, 4), np.uint32)
    armature = armature_of(ob)
    old = {b.name for b in armature.data.bones} if armature else set()
    everything = list(range(count))
    for group in ob.vertex_groups:
        if group.name in old or group.name in new.joints:
            group.remove(everything)
    for number, name in enumerate(new.joints):
        if not name:
            continue
        group = ob.vertex_groups.get(name) or ob.vertex_groups.new(name=name)
        own = np.where(new.bones == number, new.weights, 0).sum(axis=1)
        for value in np.unique(own[own > 0]):
            group.add(np.flatnonzero(own == value).tolist(), float(value) / FULL, "REPLACE")
