# SPDX-License-Identifier: GPL-3.0-or-later
"""Bones and animation clips. All that depends on the version of Blender's actions is here."""

import hashlib
import math
import re

import bpy
import numpy as np
from mathutils import Euler, Matrix, Quaternion, Vector

from . import convert

# Actions that Aether replaced. They are kept, but not shared.
BACKUP_KEY = "aether_backup"
MADE_KEY = "aether_made"
_BONE = re.compile(r'pose\.bones\["((?:[^"\\]|\\.)*)"\]\.(\w+)')
_OF_BONES = {"translation", "rotation", "scale", "weight"}
_SHAPE = re.compile(r'key_blocks\["((?:[^"\\]|\\.)*)"\]\.value')


def bags(action):
    """The curves of an action with the kind of thing that they move."""
    if hasattr(action, "layers"):  # 4.4 and later
        kinds = {slot.handle: slot for slot in action.slots}
        for layer in action.layers:
            for strip in layer.strips:
                for bag in strip.channelbags:
                    slot = kinds.get(bag.slot_handle)
                    if slot:
                        yield slot.target_id_type, slot, bag.fcurves
    else:
        yield action.id_root, None, action.fcurves


def _new_curves(action, kind, name):
    if hasattr(action, "layers"):
        slot = action.slots.new(id_type=kind, name=name)
        layer = action.layers[0] if action.layers else action.layers.new("Layer")
        strip = layer.strips[0] if layer.strips else layer.strips.new(type="KEYFRAME")
        return strip.channelbag(slot, ensure=True).fcurves
    action.id_root = kind
    return action.fcurves


def bone_of(path):
    """The bone that a curve moves, if it does."""
    found = _BONE.match(path)
    return bpy.utils.unescape_identifier(found[1]) if found else None


def _kind_of(thing):
    for kind, name in (("Key", "KEY"), ("Light", "LIGHT"), ("Camera", "CAMERA")):
        if isinstance(thing, getattr(bpy.types, kind)):
            return name
    return "OBJECT"


def _assign(thing, action):
    data = thing.animation_data or thing.animation_data_create()
    data.action = action
    if action and hasattr(data, "action_slot"):
        slots = [s for s in action.slots if s.target_id_type in {_kind_of(thing), "UNSPECIFIED"}]
        if data.action_slot is None and slots:
            data.action_slot = slots[0]


def _state(thing):
    data = thing.animation_data
    if not data:
        return None
    return data.action, getattr(data, "action_slot", None), data.use_nla


def _restore(thing, state):
    if state is None:
        thing.animation_data_clear()
        return
    data = thing.animation_data
    data.action = state[0]
    if state[0] and state[1]:
        data.action_slot = state[1]
    data.use_nla = state[2]


def _bone_curves(action, names):
    """Curves that move bones, by bone and property, if all those bones are there."""
    for kind, _, curves in bags(action):
        if kind not in {"OBJECT", "UNSPECIFIED"}:
            continue
        out = {}
        for curve in curves:
            found = _BONE.match(curve.data_path)
            if found and not curve.mute:
                name = bpy.utils.unescape_identifier(found[1])
                out.setdefault((name, found[2]), {})[curve.array_index] = curve
        if out and all(name in names for name, _ in out):
            return out
    return {}


def _shape_curves(action, names):
    for kind, _, curves in bags(action):
        if kind not in {"KEY", "UNSPECIFIED"}:
            continue
        out = {}
        for curve in curves:
            found = _SHAPE.match(curve.data_path)
            if found and not curve.mute:
                out[bpy.utils.unescape_identifier(found[1])] = curve
        if out and all(name in names for name in out):
            return out
    return {}


def ordered(armature):
    """The bones with each parent before its children."""
    out = []

    def add(bone):
        out.append(bone)
        for child in bone.children:
            add(child)

    for bone in armature.data.bones:
        if not bone.parent:
            add(bone)
    return out


def _rest(bone):
    if bone.parent:
        return bone.parent.matrix_local.inverted_safe() @ bone.matrix_local
    return bone.matrix_local.copy()


def bones_of(armature):
    bones = ordered(armature)
    numbers = {b.name: i for i, b in enumerate(bones)}
    return [{
        "name": b.name,
        "parent": numbers[b.parent.name] if b.parent else None,
        "rest": convert.transform_of(_rest(b)),
    } for b in bones]


def _needs_pose(armature):
    """Whether curves alone do not say where the bones are."""
    if any(p.constraints for p in armature.pose.bones):
        return True
    data = armature.animation_data
    if data and any(d.data_path.startswith("pose.bones") for d in data.drivers):
        return True
    return any(
        b.parent and (not b.use_inherit_rotation or b.inherit_scale != "FULL")
        or not b.use_local_location for b in armature.data.bones
    )


def _signature(curves, extra):
    total = hashlib.sha256(repr(extra).encode())
    for curve in curves:
        points = curve.keyframe_points
        total.update(repr((curve.data_path, curve.array_index, curve.extrapolation,
                           [(m.type, m.mute) for m in curve.modifiers])).encode())
        for name, width in (("co", 2), ("handle_left", 2), ("handle_right", 2)):
            values = np.empty(len(points) * width, np.float32)
            points.foreach_get(name, values)
            total.update(values.tobytes())
        total.update("".join(p.interpolation for p in points).encode())
    return total.hexdigest()


class Reader:
    """Reads clips, and remembers those that did not change."""

    def __init__(self):
        self._known = {}

    def clear(self):
        self._known.clear()

    def read(self, scene, owner, meshes, warn):
        """Clips of an armature with the meshes that it bends, or of a mesh with shapes."""
        is_armature = owner.type == "ARMATURE"
        bones = {b.name for b in owner.data.bones} if is_armature else set()
        keys = [m.data.shape_keys for m in meshes if m.data.shape_keys]
        shapes = {b.name for k in keys for b in k.key_blocks[1:]}
        clips, active = [], None
        rate = scene.render.fps / scene.render.fps_base
        for action in bpy.data.actions:
            if action.get(BACKUP_KEY) or action.library:
                continue
            moved = _bone_curves(action, bones)
            weights = _shape_curves(action, shapes)
            if not moved and not weights:
                continue
            first, last = action.frame_range
            curves = [c for by in moved.values() for c in by.values()] + list(weights.values())
            has_pose = bool(moved) and _needs_pose(owner)
            rest = [(b.name, [round(v, 6) for row in b.matrix_local for v in row])
                    for b in owner.data.bones] if is_armature else []
            modes = [p.rotation_mode for p in owner.pose.bones] if is_armature else []
            constraints = [
                (p.name, [(c.type, c.influence, c.mute) for c in p.constraints])
                for p in owner.pose.bones if p.constraints
            ] if is_armature else []
            sign = _signature(curves, (action.name, rate, first, last, rest, modes, constraints))
            key = (owner.session_uid, action.session_uid)
            known = self._known.get(key)
            if not known or known[0] != sign:
                count = max(1, math.ceil(last - first - 1e-3) + 1)
                if count > 100_000:
                    warn(f"clip {action.name}: it is too long")
                    continue
                frames = [min(first + i, last) for i in range(count)]
                times = [(f - first) / rate for f in frames]
                channels = []
                if has_pose:
                    channels = _from_pose(scene, owner, action, frames, times)
                elif moved:
                    channels = _from_curves(owner, moved, frames, times)
                channels += _from_shapes(weights, frames, times)
                known = self._known[key] = (sign, {"name": action.name, "channels": channels})
            clips.append(known[1])
            things = [owner, *keys]
            if any(t.animation_data and t.animation_data.action == action for t in things):
                active = active or action.name
        return clips, active


def _channel(target, what, times, values, rest, noise=1e-6):
    """A channel, shortened to one key if nothing moves, or None if it is as at rest."""
    values = np.asarray(values, np.float32)
    if np.abs(values - values[0]).max() < noise:
        if rest is not None and np.abs(values[0] - np.asarray(rest, np.float32)).max() < noise:
            return None
        times, values = times[:1], values[:1]
    return {
        "target": target,
        "property": what,
        "curve": "linear",
        "times": convert.floats(times),
        "values": convert.floats(values),
    }


def _channels(name, poses, times, rest, kinds=(False, False), noise=1e-6):
    """Three channels from one matrix or triple for each time. `kinds` is for lights."""
    places, turns, sizes = [], [], []
    before = Quaternion(rest[1])
    for place, turn, size in poses:
        turn = turn.normalized()
        if turn.dot(before) < 0:
            turn.negate()
        before = turn
        now = convert.transform(place, turn, size, *kinds)
        places.append(now["translation"])
        turns.append(now["rotation"])
        sizes.append(now["scale"])
    rest = convert.transform(*rest, *kinds)
    made = (
        _channel(name, "translation", times, places, rest["translation"], noise),
        _channel(name, "rotation", times, turns, rest["rotation"], noise),
        _channel(name, "scale", times, sizes, rest["scale"], noise),
    )
    return [c for c in made if c]


def _from_curves(armature, moved, frames, times):
    out = []
    for name in sorted({name for name, _ in moved}):
        pose, bone = armature.pose.bones[name], armature.data.bones[name]
        place, turn, size = _rest(bone).decompose()

        def values(what, default):
            curves = moved.get((name, what), {})
            return [
                [curves[i].evaluate(f) if i in curves else v for i, v in enumerate(default)]
                for f in frames
            ]

        mode = pose.rotation_mode
        if mode == "QUATERNION":
            turns = [Quaternion(v) for v in values("rotation_quaternion", (1, 0, 0, 0))]
        elif mode == "AXIS_ANGLE":
            turns = [Quaternion(v[1:], v[0]) for v in values("rotation_axis_angle", (0, 0, 1, 0))]
        else:
            turns = [Euler(v, mode).to_quaternion() for v in values("rotation_euler", (0, 0, 0))]
        places = [Vector(v) for v in values("location", (0, 0, 0))]
        sizes = [Vector(v) for v in values("scale", (1, 1, 1))]
        poses = [
            (place + turn @ p, turn @ (t if t.magnitude > 1e-6 else Quaternion()), s)
            for p, t, s in zip(places, turns, sizes)
        ]
        out += _channels(name, poses, times, (place, turn, size))
    return out


def _from_pose(scene, armature, action, frames, times):
    """Plays the action and looks where constraints and drivers put the bones."""
    state, frame, subframe = _state(armature), scene.frame_current, scene.frame_subframe
    layer = bpy.context.view_layer
    try:
        _assign(armature, action)
        armature.animation_data.use_nla = False
        poses = {b.name: [] for b in armature.data.bones}
        for now in frames:
            whole = math.floor(now)
            scene.frame_set(whole, subframe=now - whole)
            evaluated = armature.evaluated_get(bpy.context.evaluated_depsgraph_get())
            for bone in evaluated.pose.bones:
                matrix = bone.matrix
                if bone.parent:
                    matrix = bone.parent.matrix.inverted_safe() @ matrix
                poses[bone.name].append(matrix.decompose())
    finally:
        _restore(armature, state)
        scene.frame_set(frame, subframe=subframe)
        layer.update()
    out = []
    for name, own in poses.items():
        out += _channels(name, own, times, _rest(armature.data.bones[name]).decompose())
    return out


def _from_shapes(curves, frames, times):
    out = []
    for name, curve in sorted(curves.items()):
        values = [[curve.evaluate(f)] for f in frames]
        out.append(_channel(name, "weight", times, values, None))
    return out


# Taking over from Aether.


def build(ob, bones):
    """Fills a new armature. `ob` has to be in the view layer."""
    layer = bpy.context.view_layer
    before = layer.objects.active
    if before and before.mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")
    layer.objects.active = ob
    bpy.ops.object.mode_set(mode="EDIT")
    try:
        made, matrices = [], []
        for bone in bones:
            new = ob.data.edit_bones.new(bone["name"])
            matrix = convert.matrix_of(bone["rest"])
            if bone["parent"] is not None:
                new.parent = made[bone["parent"]]
                matrix = matrices[bone["parent"]] @ matrix
            made.append(new)
            matrices.append(matrix)
        for i, new in enumerate(made):
            # glTF and Aether have no ends of bones, so they reach to the next one.
            ends = [(matrices[k].translation - matrices[i].translation).length
                    for k, b in enumerate(bones) if b["parent"] == i]
            length = max([e for e in ends if e > 1e-4], default=0)
            if not length and new.parent:
                length = new.parent.length / 2
            new.tail = new.head + Vector((0, length or 0.1, 0))
            place, turn, _ = matrices[i].decompose()
            new.matrix = Matrix.LocRotScale(place, turn, None)
            new.length = length or 0.1
    finally:
        bpy.ops.object.mode_set(mode="OBJECT")
        layer.objects.active = before


def _samples(channel, rate):
    """Times and values with straight lines between them, and whether they jump instead."""
    times = convert.from_floats(channel["times"])
    values = convert.from_floats(channel["values"])
    width = {"rotation": 4, "translation": 3, "scale": 3, "light_color": 3}.get(
        channel["property"], 1)
    if channel["curve"] == "cubic":
        values = values.reshape(len(times), 3, width)
        out_times, out = [], []
        for i in range(len(times) - 1):
            length = times[i + 1] - times[i]
            steps = max(1, round(length * rate))
            for s in np.arange(steps) / steps:
                a, b, c, d = 2 * s**3 - 3 * s**2 + 1, s**3 - 2 * s**2 + s, -2 * s**3 + 3 * s**2, s**3 - s**2
                out_times.append(times[i] + s * length)
                out.append(a * values[i, 1] + b * length * values[i, 2]
                           + c * values[i + 1, 1] + d * length * values[i + 1, 0])
        return [*out_times, times[-1]], [*out, values[-1, 1]], False
    values = values.reshape(len(times), width)
    if channel["curve"] != "linear" or channel["property"] != "rotation":
        return list(times), list(values), channel["curve"] == "step"
    # Blender blends the four numbers, which is only the same for small turns.
    out_times, out = [], []
    for i in range(len(times)):
        if i:
            a, b = (Quaternion(convert.from_rotation(values[k])) for k in (i - 1, i))
            steps = max(1, round((times[i] - times[i - 1]) * rate))
            if steps > 1 and a.rotation_difference(b).angle > 0.2:
                for s in np.arange(1, steps) / steps:
                    out_times.append(times[i - 1] + s * (times[i] - times[i - 1]))
                    out.append(np.array(convert.rotation(a.slerp(b, s))))
        out_times.append(times[i])
        out.append(values[i])
    return out_times, out, False


def _write_curve(curves, path, index, frames, values, jumps):
    curve = curves.new(path, index=index)
    curve.keyframe_points.add(len(frames))
    pairs = np.empty(2 * len(frames), np.float32)
    pairs[0::2], pairs[1::2] = frames, values
    curve.keyframe_points.foreach_set("co", pairs)
    for point in curve.keyframe_points:
        point.interpolation = "CONSTANT" if jumps else "LINEAR"
    curve.update()


def _replace(scene, name, things, warn):
    """Makes an empty action. One with that name is kept as a backup. Returns what used that, and
    where it began."""
    old = bpy.data.actions.get(name)
    first = scene.frame_start
    users = [t for t in things if old and t.animation_data and t.animation_data.action == old]
    if old:
        first = old.frame_range[0]
        is_used = old.users - int(old.use_fake_user) > len(users)
        is_ours = not is_used and old.get(MADE_KEY) == _action_signature(old)
        for thing in users:
            thing.animation_data.action = None
        if is_ours:
            bpy.data.actions.remove(old)
        else:
            old.name = f"{name} (before Aether)"
            old[BACKUP_KEY] = True
            old.use_fake_user = True
            warn(f"clip {name}: the old one is kept as {old.name}")
    action = bpy.data.actions.new(name)
    action.use_fake_user = True
    return action, users, first


def write_lamp(scene, ob, clip, rest, kinds, back, key, warn, every_frame=False,
               first=None):
    """Makes an action from a clip of a light or camera. `rest` is its place without one, and
    `back` leads from what it hangs on to the numbers of the object at a frame. With
    `every_frame`, it gets a key for each, since that changes."""
    from . import lamps, motion
    rate, name = scene.render.fps / scene.render.fps_base, clip["name"]
    was_still = not (motion.curves_of(ob) or motion.curves_of(ob.data))
    action, users, before = _replace(scene, name, [ob, ob.data], warn)
    first = before if first is None else first
    action[motion.LAMP_KEY] = key
    has_slots = hasattr(action, "layers")
    moves = {c["property"]: _samples(c, rate) for c in clip["channels"]
             if c["property"] in {"translation", "rotation", "scale"}}
    settings = [c for c in clip["channels"] if c["property"] not in moves]
    if moves:
        curves = _new_curves(action, "OBJECT", ob.name)
        _write_moves(curves, ob, moves, rest, kinds, back, first, rate, every_frame)
    if settings:
        other = action
        if moves and not has_slots:
            other, more, _ = _replace(scene, f"{name} settings", [ob.data], warn)
            users += more
            other[motion.LAMP_KEY] = key
        if ob.data.users > 1:
            ob.data = ob.data.copy()
        curves = _new_curves(other, ob.type, ob.data.name)
        for channel in settings:
            paths = lamps.key_paths(ob, scene, channel["property"], warn)
            times, values, jumps = _samples(channel, rate)
            if channel["property"] == "camera_angle" and not jumps:
                times, values = _every_frame(times, values, rate)
            for path, index, value in paths:
                frames = [first + t * rate for t in times]
                _write_curve(curves, path, index, frames, [value(v) for v in values], jumps)
        other[MADE_KEY] = _action_signature(other)
        if users or was_still:
            _assign(ob.data, other)
    action[MADE_KEY] = _action_signature(action)
    if moves and (users or was_still):
        _assign(ob, action)


def _every_frame(times, values, rate):
    """More keys, for values that Blender blends in another form."""
    count = max(1, math.ceil((times[-1] - times[0]) * rate - 1e-3))
    steps = [min(times[0] + i / rate, times[-1]) for i in range(count + 1)]
    values = np.asarray(values)
    columns = [np.interp(steps, times, values[:, i]) for i in range(values.shape[1])]
    return steps, np.stack(columns, 1)


def _write_moves(curves, ob, moves, rest, kinds, back, first, rate, every_frame):
    times = sorted({float(t) for own, _, _ in moves.values() for t in own})
    jumps = all(j for _, _, j in moves.values()) and not every_frame
    if every_frame:
        count = max(1, math.ceil((times[-1] - times[0]) * rate - 1e-3))
        times = sorted({*times, *(min(times[0] + i / rate, times[-1]) for i in range(count))})
    parts = {}
    for what in ("translation", "rotation", "scale"):
        if what not in moves:
            parts[what] = [rest[what]] * len(times)
            continue
        own, values, is_step = moves[what]
        values = np.asarray(values, np.float64)
        for i in range(1, len(values)):
            if what == "rotation" and values[i] @ values[i - 1] < 0:
                values[i] *= -1
        if is_step:
            places = np.clip(np.searchsorted(own, times, "right") - 1, 0, len(own) - 1)
            parts[what] = [list(values[i]) for i in places]
        else:
            columns = [np.interp(times, own, values[:, i]) for i in range(values.shape[1])]
            parts[what] = [list(row) for row in np.stack(columns, 1)]
    frames = [first + t * rate for t in times]
    rows, mode = {"location": [], "scale": [], "turn": []}, ob.rotation_mode
    for i in range(len(times)):
        pose = {k: v[i] for k, v in parts.items()}
        pose["rotation"] = list(np.asarray(pose["rotation"]) / np.linalg.norm(pose["rotation"]))
        place, turn, size = (back(frames[i]) @ convert.matrix_of(pose, *kinds)).decompose()
        rows["location"].append(place)
        rows["scale"].append(size)
        if mode == "QUATERNION":
            if rows["turn"] and turn.dot(rows["turn"][-1]) < 0:
                turn.negate()
            rows["turn"].append(turn)
        elif mode == "AXIS_ANGLE":
            rows["turn"].append((turn.angle, *turn.axis))
        else:
            last = rows["turn"][-1:] or [ob.rotation_euler]
            rows["turn"].append(turn.to_euler(mode, last[0]))
    paths = {"QUATERNION": "rotation_quaternion", "AXIS_ANGLE": "rotation_axis_angle"}
    rows[paths.get(mode, "rotation_euler")] = rows.pop("turn")
    for path, all_rows in rows.items():
        for index in range(len(all_rows[0])):
            _write_curve(curves, path, index, frames, [r[index] for r in all_rows], jumps)


def write_clip(scene, owner, meshes, clip, warn):
    """Makes an action from a clip. An action with that name is kept as a backup."""
    rate = scene.render.fps / scene.render.fps_base
    name = clip["name"]
    things = [owner, *(m.data.shape_keys for m in meshes if m.data.shape_keys)]
    action, users, first = _replace(scene, name, things, warn)
    if any(c["property"] not in _OF_BONES for c in clip["channels"]):
        warn(f"clip {name}: what it does to lights and cameras on bones stays in Aether")
    bones = [c for c in clip["channels"] if c["property"] in _OF_BONES - {"weight"}]
    shapes = [c for c in clip["channels"] if c["property"] == "weight"]
    if bones and owner.type == "ARMATURE":
        curves = _new_curves(action, "OBJECT", owner.name)
        for channel in bones:
            pose = owner.pose.bones.get(channel["target"])
            if not pose:
                warn(f"clip {name}: there is no bone {channel['target']}")
                continue
            _write_bone(curves, pose, owner.data.bones[pose.name], channel, first, rate)
    if shapes and (hasattr(action, "layers") or not bones):
        curves = _new_curves(action, "KEY", "Key")
        for channel in shapes:
            times, values, jumps = _samples(channel, rate)
            path = f'key_blocks["{bpy.utils.escape_identifier(channel["target"])}"].value'
            frames = [first + t * rate for t in times]
            _write_curve(curves, path, 0, frames, [v[0] for v in values], jumps)
    elif shapes:
        warn(f"clip {name}: before Blender 4.4, one action cannot move bones and shapes")
    action[MADE_KEY] = _action_signature(action)
    for thing in users or ([owner] if not (owner.animation_data and owner.animation_data.action)
                           and bones else []):
        _assign(thing, action)


def _action_signature(action):
    return _signature([c for _, _, curves in bags(action) for c in curves], "")


def _write_bone(curves, pose, bone, channel, first, rate):
    times, values, jumps = _samples(channel, rate)
    frames = [first + t * rate for t in times]
    path = f'pose.bones["{bpy.utils.escape_identifier(pose.name)}"].'
    place, turn, _ = _rest(bone).decompose()
    back = turn.inverted()
    kind = channel["property"]
    if kind == "translation":
        rows, path = [back @ (convert.from_position(v) - place) for v in values], path + "location"
    elif kind == "scale":
        rows, path = [convert.from_scale(v) for v in values], path + "scale"
    else:
        turns = [back @ convert.from_rotation(v).normalized() for v in values]
        for i in range(1, len(turns)):
            if turns[i].dot(turns[i - 1]) < 0:
                turns[i].negate()
        mode = pose.rotation_mode
        if mode == "QUATERNION":
            rows, path = turns, path + "rotation_quaternion"
        elif mode == "AXIS_ANGLE":
            rows = [(t.angle, *t.axis) for t in turns]
            path += "rotation_axis_angle"
        else:
            rows = []
            for t in turns:
                rows.append(t.to_euler(mode, rows[-1]) if rows else t.to_euler(mode))
            path += "rotation_euler"
    for index in range(len(rows[0])):
        _write_curve(curves, path, index, frames, [r[index] for r in rows], jumps)
