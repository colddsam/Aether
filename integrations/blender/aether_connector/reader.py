# SPDX-License-Identifier: GPL-3.0-or-later
"""Describes a scene of Blender for Aether."""

import hashlib
import json

import bpy
from mathutils import Matrix

from . import convert, ids, lamps, materials, meshes, motion, movers, rigs

FORMAT = 4
STILL = {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}
# Objects of other kinds arrive as empty ones, which keep the place.
KNOWN_KINDS = meshes.SURFACES | {"EMPTY", "ARMATURE", "CAMERA", "LIGHT"}


class Cache:
    """What does not have to be read again, and which versions of meshes Aether has."""

    def __init__(self):
        self.clear()

    def clear(self):
        self.shapes = {}
        self.marks = {}
        self.clips = rigs.Reader()
        self.motion = motion.Cache()

    def sums(self):
        return {key: value[1] for key, value in self.shapes.items()}


class Index:
    """The things of a scene by their ID."""

    def __init__(self, scene):
        self.scene = scene
        self.file = ids.of_file(scene)
        every = [o for o in scene.objects if not o.get(ids.SKIP_KEY)]
        # Lights and cameras that are a part of another object, by that and their kind.
        self.parts = _find_parts(every)
        parts = set(self.parts.values())
        objects = [o for o in every if o not in parts]
        collections, self.above = [], {}

        def walk(parent):
            for child in parent.children:
                if child not in self.above:
                    self.above[child] = parent if parent != scene.collection else None
                    collections.append(child)
                    walk(child)

        walk(scene.collection)
        used = []
        for ob in objects:
            for slot in ob.material_slots:
                if slot.material and slot.material not in used:
                    used.append(slot.material)
        for things in (objects, collections, used):
            ids.ensure(things)
        self.objects = {ids.of(o): o for o in objects}
        self.collections = {ids.of(c): c for c in collections}
        self.materials = {ids.of(m): m for m in used}

    def bent_by(self, armature):
        return [o for o in self.objects.values() if meshes.armature_of(o) == armature]

    def rigs(self):
        """Everything with bones or shapes, by the ID of the skeleton."""
        out = {}
        for key, ob in self.objects.items():
            if ob.type == "ARMATURE":
                out[f"{key}/rig"] = (ob, self.bent_by(ob))
            elif meshes.has_shapes(ob) and not self.armature(ob):
                out[f"{key}/rig"] = (ob, [ob])
        return out

    def armature(self, ob):
        """The armature that bends an object, if it is shared, too."""
        armature = meshes.armature_of(ob)
        return armature if armature and ids.of(armature) in self.objects else None

    def rig_of(self, ob):
        armature = self.armature(ob)
        if armature:
            return f"{ids.of(armature)}/rig"
        return f"{ids.of(ob)}/rig" if meshes.has_shapes(ob) else None

    def parent(self, ob):
        """The parent, or the armature that bends an object from elsewhere."""
        armature, above = self.armature(ob), ob.parent
        while armature and above and above != armature:
            above = above.parent
        if armature and not above:
            return armature
        parent = ob.parent
        return parent if parent and ids.of(parent) in self.objects else None


def hangs_on_bone(ob):
    return bool(ob.parent and ob.parent.type == "ARMATURE" and ob.parent_type == "BONE"
                and ob.parent_bone in ob.parent.data.bones)


def _find_parts(objects):
    """Lights and cameras that Aether has in the same entity as their parent. Those that were
    moved away from it, or that carry something themselves, are objects of their own."""
    marked = [o for o in objects if convert.is_lamp(o) and o.get(lamps.OWNER_KEY) and not o.library]
    if not marked:
        return {}
    # Copies of the parent need an ID of their own first.
    ids.ensure([o for o in objects if o not in marked])
    shared, out = set(objects), {}
    marked.sort(key=lambda o: o.parent is None or ids.of(o.parent) != o[lamps.OWNER_KEY])
    done = {}
    for ob in marked:
        owner, known = ob.parent, done.get(ob[lamps.OWNER_KEY])
        fits = (
            owner in shared and owner not in marked and owner.type != ob.type
            and ob.parent_type == "OBJECT" and not ob.children and not ob.constraints
            and (owner, ob.type) not in out
            and not motion.curves_of(ob) and not motion.curves_of(ob.data)
            # A copy of both belongs to the copy.
            and (ids.of(owner) == ob[lamps.OWNER_KEY] or known)
            and convert.is_same(place_of(ob, owner, None), STILL, 1e-4))
        if fits:
            done[ob[lamps.OWNER_KEY]] = True
            ob[lamps.OWNER_KEY] = ids.of(owner)
            out[owner, ob.type] = ob
        else:
            del ob[lamps.OWNER_KEY]
            if ids.KEY in ob:
                del ob[ids.KEY]
    return out


def is_plain(ob, parent):
    """Whether the place follows from the numbers of the object alone."""
    return parent == ob.parent and all(c.mute for c in ob.constraints) and ob.parent_type in {
        "OBJECT", "ARMATURE", "BONE"}


def way_of(ob):
    """What lies between the parent, or the start of its bone, and the numbers of an object."""
    way = ob.matrix_parent_inverse.copy() if ob.parent else Matrix()
    if ob.parent and hangs_on_bone(ob):
        # Blender measures from the end of the bone.
        way = Matrix.Translation((0, ob.parent.data.bones[ob.parent_bone].length, 0)) @ way
    return way


def place_of(ob, parent, depsgraph):
    """Where an object is, seen from its parent or from the start of the bone it hangs on. If it
    has keys, that is where they begin."""
    kinds = convert.is_lamp(ob), convert.is_lamp(parent)
    if is_plain(ob, parent):
        way, now = way_of(ob), motion.at_start(ob)
        if way == Matrix() and not motion.has_deltas(now):
            return convert.transform(now.location, motion.turn_of(now), now.scale, *kinds)
        return convert.transform_of(way @ motion.basis(now), *kinds)
    here = ob.evaluated_get(depsgraph).matrix_world
    if not parent:
        return convert.transform_of(here, *kinds)
    above = parent.evaluated_get(depsgraph).matrix_world
    if parent == ob.parent and hangs_on_bone(ob):
        above = above @ parent.evaluated_get(depsgraph).pose.bones[ob.parent_bone].matrix
    return convert.transform_of(above.inverted_safe() @ here, *kinds)


def is_visible(ob, layer):
    if "hide_viewport" in motion.curves_of(ob):
        return not motion.at_start(ob).hide_viewport and not ob.hide_get(view_layer=layer)
    return ob.name in layer.objects and ob.visible_get(view_layer=layer)


def read(context, cache, known, index=None, dirty=None, only=None, whole=False):
    """The scene as a package. `known` says which meshes Aether has, `dirty` which objects may
    have changed (all if None), and `only` leaves out everything else. `whole` keeps nothing
    back, for files."""
    scene, layer = context.scene, context.view_layer
    index = index or Index(scene)
    depsgraph = context.evaluated_depsgraph_get()
    warnings, images = [], materials.Images()

    def warn(text):
        if text not in warnings:
            warnings.append(text)

    moves = motion.Motion(context, index, cache.motion, warn)
    # Blender may have gone through other frames.
    depsgraph = context.evaluated_depsgraph_get()

    def wanted(key):
        return only is None or key in only

    out = {
        "format": FORMAT,
        "app": f"Blender {bpy.app.version_string}",
        "file": {
            "id": index.file,
            "name": scene.name if len(bpy.data.scenes) > 1 or not bpy.data.filepath
            else bpy.path.display_name_from_filepath(bpy.data.filepath),
            "path": bpy.data.filepath,
        },
        "collections": [], "materials": [], "rigs": [], "objects": [],
    }
    for key, collection in index.collections.items():
        if wanted(key):
            above = index.above[collection]
            out["collections"].append({
                "id": key, "name": collection.name, "parent": ids.of(above) if above else None,
            })
    for key, material in index.materials.items():
        if wanted(key):
            values = materials.read(material, images, warn)
            out["materials"].append({"id": key, "name": material.name, **values})
    for key, (owner, bent) in index.rigs().items():
        if wanted(key):
            clips, active = cache.clips.read(scene, owner, bent, warn)
            out["rigs"].append({
                "id": key,
                "object": ids.of(owner),
                "bones": rigs.bones_of(owner) if owner.type == "ARMATURE" else [],
                "clips": clips,
                "active": active,
            })
    for key, (owner, place, _, clips, active) in moves.rigs().items():
        if wanted(key):
            bones = [{"name": motion.BONE, "parent": None, "rest": place}]
            out["rigs"].append(
                {"id": key, "object": owner, "bones": bones, "clips": clips, "active": active})
    for key, ob in index.objects.items():
        if wanted(key):
            out["objects"].append(_object(key, ob, index, cache, known, dirty, whole, depsgraph,
                                          scene, layer, warn, moves))
    out["images"] = images.list
    if only is None:
        every = (index.objects, index.collections, index.materials, index.rigs(), moves.rigs())
        out["present"] = [key for part in every for key in part]
    out["warnings"] = warnings
    return out


def _object(key, ob, index, cache, known, dirty, whole, depsgraph, scene, layer, warn, moves):
    parent = index.parent(ob)
    if ob.type not in KNOWN_KINDS:
        warn(f"{ob.name}: only its place is shared")
    if ob.instance_type == "COLLECTION" and ob.instance_collection:
        warn(f"{ob.name}: instances of collections are not shared; make them real first")
    if motion.has_keyed_place(ob) and not convert.is_lamp(ob):
        warn(f"{ob.name}: its movement stays in Blender; those of lights, cameras, bones and "
             "shapes are shared")
    out = {
        "id": key,
        "name": ob.name,
        "parent": ids.of(parent) if parent else None,
        "bone": ob.parent_bone if parent and parent == ob.parent and hangs_on_bone(ob) else None,
        "transform": moves.places.get(key) or place_of(ob, parent, depsgraph),
        "visible": is_visible(ob, layer),
        "collections": [k for k, c in index.collections.items() if ob.name in c.objects],
        "materials": [ids.of(s.material) if s.material else "" for s in ob.material_slots],
        "rig": index.rig_of(ob),
    }
    driven = movers.describe(ob, moves)
    if driven:
        out["driven"] = driven
    for kind, word in (("LIGHT", "light"), ("CAMERA", "camera")):
        lamp = ob if ob.type == kind else index.parts.get((ob, kind))
        if not lamp:
            continue
        values = (lamps.read_light(lamp, warn) if kind == "LIGHT"
                  else lamps.read_camera(lamp, scene, warn))
        if lamp == ob and key in moves.lamps:
            out["transform"], values, *_ = moves.lamps[key]
        out[word] = values
    if ob.type not in meshes.SURFACES:
        return out
    if dirty is None or key in dirty or key not in cache.shapes:
        shape = meshes.read(ob, depsgraph, warn)
        text = json.dumps((shape, out["rig"]), sort_keys=True)
        cache.shapes[key] = (shape, hashlib.sha256(text.encode()).hexdigest())
    shape, total = cache.shapes[key]
    if not shape:
        return out
    mark = cache.marks.get(key)
    if not whole and mark and mark == (total, known.get(key)):
        out["same_mesh"] = True
    else:
        out["mesh"] = shape
    return out


def remember(cache, package, known, conflicts=()):
    """Notes which meshes of a package Aether has now."""
    left = {c["id"] for c in conflicts}
    for ob in package["objects"]:
        key = ob["id"]
        if ob.get("mesh") and key not in left and known.get(key):
            cache.marks[key] = (cache.shapes[key][1], known[key])
        elif ob.get("mesh"):
            cache.marks.pop(key, None)
