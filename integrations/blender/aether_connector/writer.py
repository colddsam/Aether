# SPDX-License-Identifier: GPL-3.0-or-later
"""Takes over what changed in Aether. Everything that Aether does not know stays as it is."""

import bpy
from mathutils import Matrix

from . import convert, ids, lamps, materials, meshes, motion, movers, reader, rigs


def lead(context, ob, aether, warn):
    """Lets Aether or Blender move an object, as the user chose here."""
    index = reader.Index(context.scene)
    empty = {"images": [], "rigs": []}
    work = _Work(context, index, empty, warn)
    return movers.lead(context, index, ob, aether, work.moves(), work._place, warn)


def apply(context, index, package, warn):
    """Brings the scene up to date with a package."""
    work = _Work(context, index, package, warn)
    for collection in package["collections"]:
        work.collection(collection)
    for material in package["materials"]:
        work.material(material)
    objects = package["objects"]
    made = {o["id"] for o in objects if work.make(o)}
    # Before anything is put somewhere, it has to be free to go there.
    for ob in objects:
        work.lead(ob)
    # Parents may come after their children in Blender, but all of them are there now.
    for ob in objects:
        work.parent(ob, ob["id"] in made)
    for ob in objects:
        work.content(ob, ob["id"] in made)
    for rig in package["rigs"]:
        work.rig(rig)
    for key in package["removed"]:
        work.remove(key)
    context.view_layer.update()


class _Work:
    def __init__(self, context, index, package, warn):
        self.context, self.scene, self.layer = context, context.scene, context.view_layer
        self.index, self.warn = index, warn
        self.images = materials.Images()
        self.images.list = package["images"]
        self.rigs = {r["object"]: r for r in package["rigs"]}

    def is_locked(self, thing):
        if thing.library or thing.override_library:
            self.warn(f"{thing.name}: it comes from another file and was left alone")
            return True
        return False

    def collection(self, new):
        collection = self.index.collections.get(new["id"])
        is_new = collection is None
        if is_new:
            collection = bpy.data.collections.new(new["name"])
            ids.give(collection, new["id"])
            self.index.collections[new["id"]] = collection
        elif self.is_locked(collection):
            return
        if "name" in new["fields"]:
            collection.name = new["name"]
        if is_new or "parent" in new["fields"]:
            above = self.index.collections.get(new.get("parent")) or self.scene.collection
            for old in (self.scene.collection, *self.index.collections.values()):
                if collection.name in old.children and old != above:
                    old.children.unlink(collection)
            if collection.name not in above.children:
                above.children.link(collection)

    def material(self, new):
        material = self.index.materials.get(new["id"])
        if material is None:
            # It may be there without being used.
            material = ids.find(bpy.data.materials, new["id"])
        is_new = material is None
        if is_new:
            material = bpy.data.materials.new(new["name"])
            ids.give(material, new["id"])
        elif self.is_locked(material):
            return
        self.index.materials[new["id"]] = material
        if "name" in new["fields"]:
            material.name = new["name"]
        if is_new or "values" in new["fields"]:
            materials.write(material, new, self.images, self.warn)

    def make(self, new):
        """Adds an object if it is not there yet."""
        if new["id"] in self.index.objects:
            return False
        data, rig = None, self.rigs.get(new["id"])
        if new.get("mesh"):
            data = bpy.data.meshes.new(new["name"])
        elif rig and rig["bones"]:
            data = bpy.data.armatures.new(new["name"])
        elif new.get("light"):
            data = lamps.new_light(new["name"], new["light"])
        elif new.get("camera"):
            data = lamps.new_camera(new["name"])
        ob = bpy.data.objects.new(new["name"], data)
        ids.give(ob, new["id"])
        self.index.objects[new["id"]] = ob
        self._link(ob, new)
        if rig and rig["bones"] and not new.get("mesh"):
            rigs.build(ob, rig["bones"])
        return True

    def _link(self, ob, new):
        wanted = [self.index.collections[c] for c in new["collections"]
                  if c in self.index.collections]
        wanted = wanted or [self.scene.collection]
        for collection in wanted:
            if ob.name not in collection.objects:
                collection.objects.link(ob)
        for collection in (self.scene.collection, *self.index.collections.values()):
            if collection not in wanted and ob.name in collection.objects:
                collection.objects.unlink(ob)

    def parent(self, new, is_new):
        ob = self.index.objects[new["id"]]
        if self.is_locked(ob):
            return
        if not is_new and "parent" in new["fields"]:
            self._link(ob, new)
        above = self.index.objects.get(new.get("parent"))
        if is_new or "parent" in new["fields"]:
            bone = new.get("bone")
            is_there = self.index.parent(ob) == above and bone == (
                ob.parent_bone if reader.hangs_on_bone(ob) else None)
            if not is_there:
                ob.parent = above
                ob.matrix_parent_inverse = Matrix()
                ob.parent_type = "BONE" if bone else "OBJECT"
                if bone:
                    ob.parent_bone = bone
                    length = above.data.bones[bone].length if bone in above.data.bones else 0
                    ob.matrix_parent_inverse = Matrix.Translation((0, -length, 0))
            self._place(ob, new["transform"])
        elif "transform" in new["fields"]:
            self._place(ob, new["transform"])

    def lead(self, new):
        """Lets Aether or Blender move something that constraints, drivers or parents move."""
        ob = self.index.objects[new["id"]]
        if "driven" in new["fields"] and new.get("driven") and not self.is_locked(ob):
            movers.lead(self.context, self.index, ob, new["driven"]["muted"], self.moves(),
                        self._place, self.warn)

    def moves(self, reads=True):
        return motion.Motion(self.context, self.index, motion.Cache(), self.warn, reads)

    def _place(self, ob, new):
        parent = self.index.parent(ob)
        kinds = convert.is_lamp(ob), convert.is_lamp(parent)
        self.layer.update()
        depsgraph = self.context.evaluated_depsgraph_get()
        if convert.is_same(reader.place_of(ob, parent, depsgraph), new, 1e-6):
            return
        if motion.has_keyed_place(ob):
            self.warn(f"{ob.name}: it follows its keys in Blender, so its new place stays in "
                      "Aether; change its clip instead")
            return
        names = movers.active(ob, self.moves(reads=False))
        if names:
            self.warn(f"{ob.name}: {', '.join(names)} moves it in Blender, so its new place stays "
                      "in Aether")
            return
        if parent != ob.parent:
            # It is seen from the armature that bends it.
            ob.matrix_world = parent.matrix_world @ convert.matrix_of(new, *kinds)
            return
        way = reader.way_of(ob)
        if way != Matrix() or motion.has_deltas(ob):
            ob.matrix_basis = way.inverted_safe() @ convert.matrix_of(new, *kinds)
            return
        ob.location, turn, ob.scale = convert.parts_of(new, *kinds)
        if ob.rotation_mode == "QUATERNION":
            ob.rotation_quaternion = turn
        elif ob.rotation_mode == "AXIS_ANGLE":
            ob.rotation_axis_angle = (turn.angle, *turn.axis)
        else:
            ob.rotation_euler = turn.to_euler(ob.rotation_mode, ob.rotation_euler)

    def content(self, new, is_new):
        ob, fields = self.index.objects[new["id"]], new["fields"]
        if self.is_locked(ob):
            return
        if "name" in fields:
            ob.name = new["name"]
        if "visible" in fields and reader.is_visible(ob, self.layer) != new["visible"]:
            if new["visible"]:
                ob.hide_viewport = False
            if ob.name in self.layer.objects:
                ob.hide_set(not new["visible"], view_layer=self.layer)
            else:
                ob.hide_viewport = not new["visible"]
        if "light" in fields:
            self._lamp(ob, "LIGHT", "light", new.get("light"))
        if "camera" in fields:
            self._lamp(ob, "CAMERA", "camera", new.get("camera"))
        if "mesh" in fields and new.get("mesh"):
            ob = self._mesh(ob, new)
        if "materials" in fields and hasattr(ob.data, "materials"):
            for number, key in enumerate(new["materials"]):
                if len(ob.data.materials) <= number:
                    ob.data.materials.append(None)
                material = self.index.materials.get(key)
                if ob.material_slots[number].material != material:
                    ob.material_slots[number].material = material

    def _lamp(self, ob, kind, word, values):
        """Takes over the settings of a light or camera. Objects that are something else get a
        child for it."""
        if ob.type != kind:
            part = self.index.parts.get((ob, kind))
            if not values:
                if part:
                    del self.index.parts[ob, kind]
                    bpy.data.objects.remove(part)
                return
            ob = part or self._part(ob, kind, word, values)
        keyed = motion.curves_of(ob.data)
        if values and keyed:
            # Keys win over what is set.
            names = ", ".join(sorted(k.replace("_", " ") for k in keyed))
            self.warn(f"{ob.name}: {names} follow keys in Blender; change the clip instead")
        if not values:
            self.warn(f"{ob.name}: its {word} was removed in Aether, but stays in Blender")
        elif not self.is_locked(ob.data):
            if kind == "LIGHT":
                lamps.write_light(ob, values, self.warn)
            else:
                lamps.write_camera(ob, self.scene, values, self.warn)

    def _part(self, owner, kind, word, values):
        name = f"{'Lamp' if kind == 'LIGHT' else 'Camera'} of {owner.name}"
        data = lamps.new_light(name, values) if kind == "LIGHT" else lamps.new_camera(name)
        part = bpy.data.objects.new(name, data)
        for collection in owner.users_collection:
            collection.objects.link(part)
        part.parent = owner
        part.matrix_basis = convert.matrix_of(reader.STILL, True, convert.is_lamp(owner))
        part[lamps.OWNER_KEY] = ids.of(owner)
        self.index.parts[owner, kind] = part
        return part

    def _mesh(self, ob, new):
        if meshes.has_result(ob):
            # Modifiers cannot be undone, so the result goes beside the original.
            name = f"{ob.name} (Aether)"
            why = "is made by modifiers" if ob.type == "MESH" else f"is no mesh, but {ob.type}"
            if ob.type in meshes.SURFACES:
                copy = bpy.data.objects.new(name, bpy.data.meshes.new(name))
            else:
                self.warn(f"{ob.name}: it {why}, so the shape from Aether was left out")
                return ob
            copy[ids.SKIP_KEY] = True
            self.scene.collection.objects.link(copy)
            copy.matrix_world = ob.matrix_world
            meshes.write(copy, {**new["mesh"], "joints": [], "shapes": []}, self.warn)
            for slot in ob.material_slots:
                copy.data.materials.append(slot.material)
            self.warn(f"{ob.name}: its shape {why}, so the one from Aether is beside it as "
                      f"{copy.name}, which is not shared")
            return ob
        armature = self.index.objects.get((new.get("rig") or "").removesuffix("/rig"))
        is_bent = armature and armature.type == "ARMATURE" and new["mesh"].get("joints")
        if is_bent and meshes.armature_of(ob) != armature:
            modifier = ob.modifiers.new("Armature", "ARMATURE")
            modifier.object = armature
        meshes.write(ob, new["mesh"], self.warn)
        return ob

    def rig(self, new):
        owner = self.index.objects.get(new["object"])
        if not owner or self.is_locked(owner):
            return
        if convert.is_lamp(owner):
            motion.write(self.context, self.index, owner, new, self.warn, self.moves())
            return
        if owner.type == "ARMATURE":
            old = {b["name"]: b for b in rigs.bones_of(owner)}
            is_same = len(old) == len(new["bones"]) and all(
                b["name"] in old and convert.is_same(old[b["name"]]["rest"], b["rest"], 1e-4)
                for b in new["bones"])
            if "bones" in new["fields"] and not is_same:
                self.warn(f"{owner.name}: its bones were changed in Aether. Those in Blender stay "
                          "as they are, because controls may hang on them")
            bent = self.index.bent_by(owner)
        elif owner.type == "MESH":
            bent = [owner]
            if any(b["name"] for b in new["bones"]):
                self.warn(f"{owner.name}: its bones stay in Aether, because an object of Blender "
                          "is either a mesh or an armature")
        else:
            return
        for clip in new["clips"]:
            rigs.write_clip(self.scene, owner, bent, clip, self.warn)

    def remove(self, key):
        ob = self.index.objects.get(key)
        if ob:
            if self.is_locked(ob):
                return
            for kind in ("LIGHT", "CAMERA"):
                part = self.index.parts.pop((ob, kind), None)
                if part:
                    bpy.data.objects.remove(part)
            children = [(c, c.matrix_world.copy()) for c in ob.children]
            del self.index.objects[key]
            bpy.data.objects.remove(ob)
            for child, place in children:
                child.matrix_world = place
            return
        collection = self.index.collections.get(key)
        if collection and not self.is_locked(collection):
            above = self.index.above.get(collection) or self.scene.collection
            for child in list(collection.children):
                if child.name not in above.children:
                    above.children.link(child)
            for ob in list(collection.objects):
                if ob.name not in above.objects:
                    above.objects.link(ob)
            del self.index.collections[key]
            bpy.data.collections.remove(collection)
