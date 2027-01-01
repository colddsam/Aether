# SPDX-License-Identifier: GPL-3.0-or-later
"""What changes while time passes. Everything is described as it is at the start of its movement,
so that it does not matter which frame is shown. Lights and cameras also get a clip.

Most have plain keys, which are read from their curves. For constraints, drivers and parents that
move, Blender has to go through the frames once."""

import hashlib
import math

import bpy
from mathutils import Matrix

from . import convert, ids, lamps, movers, rigs

MOVES = {"location", "rotation_euler", "rotation_quaternion", "rotation_axis_angle", "scale",
         "delta_location", "delta_rotation_euler", "delta_rotation_quaternion", "delta_scale"}
BONE = "Lamp"
# Actions that Aether made for a light or camera, by its ID.
LAMP_KEY = "aether_lamp"
MOST_FRAMES = 100_000
# Rounding while Blender works out places.
NOISE = 2e-5


def curves_of(thing):
    """The curves that change a thing, by path and index."""
    data = thing.animation_data if thing else None
    if not data or not data.action:
        return {}
    slot, out = getattr(data, "action_slot", None), {}
    if hasattr(data, "action_slot") and slot is None:
        return {}
    for _, own, curves in rigs.bags(data.action):
        if slot is None or own.handle == slot.handle:
            for curve in curves:
                if not curve.mute and not (curve.group and curve.group.mute):
                    out.setdefault(curve.data_path, {})[curve.array_index] = curve
    return out


def _is_mixed(thing):
    """Whether more than the curves of one action changes it."""
    data = thing.animation_data if thing else None
    if not data:
        return False
    has_strips = data.use_nla and any(t.strips and not t.mute for t in data.nla_tracks)
    is_partial = data.action and (data.action_influence != 1 or data.action_blend_type != "REPLACE")
    return bool(has_strips or is_partial or any(not d.mute for d in data.drivers))


def _parts(ob):
    """An object with the data that can change by itself."""
    keys = getattr(ob.data, "shape_keys", None)
    return [t for t in (ob, ob.data, keys) if t]


def _is_animated(ob):
    return any(_is_mixed(t) or curves_of(t) for t in _parts(ob))


class Keyed:
    """A thing as its curves have it at one frame, whichever frame is shown."""

    def __init__(self, thing, curves, frame):
        self.__dict__.update(_thing=thing, _curves=curves, _frame=frame)

    def __getattr__(self, name):
        value, own = getattr(self._thing, name), self._curves.get(name)
        if not own or isinstance(value, str):
            return value
        if hasattr(value, "__len__"):
            value = value.copy() if hasattr(value, "copy") else list(value)
            for index, curve in own.items():
                value[index] = curve.evaluate(self._frame)
            return value
        value = own[0].evaluate(self._frame)
        return bool(round(value)) if isinstance(getattr(self._thing, name), bool) else value


def span(ob):
    """The first and last frame of the actions that change an object, or None."""
    actions = [t.animation_data.action for t in (ob, ob.data) if t and curves_of(t)]
    if not actions:
        return None
    return min(a.frame_range[0] for a in actions), max(a.frame_range[1] for a in actions)


def at_start(ob, frame=None):
    """The object with its keyed values from the start of its action."""
    curves = curves_of(ob)
    if not any(path in curves for path in MOVES | {"hide_viewport"}):
        return ob
    return Keyed(ob, curves, span(ob)[0] if frame is None else frame)


def data_at(ob, frame):
    curves = curves_of(ob.data)
    return Keyed(ob.data, curves, frame) if curves else ob.data


def has_keyed_place(ob):
    return any(path in MOVES for path in curves_of(ob))


def _targets(ob):
    """Other objects that decide where this one is."""
    out = [ob.parent]
    for c in (c for c in ob.constraints if not c.mute):
        out += [getattr(c, "target", None), getattr(c, "pole_target", None)]
        if c.type == "ARMATURE":
            out += [t.target for t in c.targets]
    for thing in _parts(ob):
        drivers = thing.animation_data.drivers if thing.animation_data else ()
        for driver in (d for d in drivers if not d.mute):
            for variable in driver.driver.variables:
                out += [t.id for t in variable.targets]
    return [t for t in out if isinstance(t, bpy.types.Object)]


def _all_behind(ob):
    """An object with everything that decides where it is."""
    out, left = [], [ob]
    while left:
        now = left.pop()
        if now not in out:
            out.append(now)
            left += _targets(now)
    return out


def _simple(thing):
    """The plain values of something, to notice changes."""
    out = []
    for p in thing.bl_rna.properties:
        if p.type in {"BOOLEAN", "INT", "FLOAT", "STRING", "ENUM"}:
            value = getattr(thing, p.identifier)
            out.append((p.identifier, tuple(value) if getattr(p, "is_array", False) else value))
    return repr(out)


def _sign(ob, extra):
    """A checksum of all that decides how an object moves."""
    total = hashlib.sha256(repr(extra).encode())

    def add(value):
        total.update(repr(value).encode())

    for one in _all_behind(ob):
        add((one.name, one.parent_type, one.parent_bone, one.rotation_mode))
        add([tuple(r) for r in one.matrix_parent_inverse])
        add([tuple(r) for r in basis(at_start(one))])
        add([_simple(c) for c in one.constraints])
        for thing in _parts(one):
            curves = [c for by in curves_of(thing).values() for c in by.values()]
            total.update(rigs._signature(curves, "").encode())
            data = thing.animation_data
            if not data:
                continue
            add((data.use_nla, data.action_influence, data.action_blend_type))
            for strip in (s for t in data.nla_tracks if not t.mute for s in t.strips):
                add(_simple(strip))
                if strip.action:
                    total.update(rigs._action_signature(strip.action).encode())
            for driver in data.drivers:
                add((driver.data_path, driver.array_index, driver.mute, driver.driver.type,
                     driver.driver.expression))
                for target in (t for v in driver.driver.variables for t in v.targets):
                    add(_simple(target))
                    try:
                        add(str(target.id.path_resolve(target.data_path)))
                    except (AttributeError, ValueError):
                        pass
        if one.type == "ARMATURE":
            keyed = {rigs.bone_of(path) for path in curves_of(one)}
            add([(b.name, [tuple(r) for r in b.bone.matrix_local],
                  None if b.name in keyed else [tuple(r) for r in b.matrix_basis],
                  [_simple(c) for c in b.constraints]) for b in one.pose.bones])
        elif one.type == "CURVE":
            add([[tuple(p.co) for p in (*s.points, *s.bezier_points)] for s in one.data.splines])
    if ob.data:
        add(_simple(ob.data))
    return total.hexdigest()


def turn_of(ob):
    if ob.rotation_mode == "QUATERNION":
        return ob.rotation_quaternion.normalized()
    if ob.rotation_mode == "AXIS_ANGLE":
        angle, *axis = ob.rotation_axis_angle
        return Matrix.Rotation(angle, 3, axis).to_quaternion()
    return ob.rotation_euler.to_quaternion()


def has_deltas(ob):
    return ob.delta_location.length > 0 or any(ob.delta_rotation_euler) or any(
        s != 1 for s in ob.delta_scale) or abs(ob.delta_rotation_quaternion.w) != 1


def basis(ob):
    """The place from the numbers of an object alone."""
    if isinstance(ob, bpy.types.Object):
        return ob.matrix_basis.copy()
    turn = turn_of(ob)
    if ob.rotation_mode == "QUATERNION":
        turn = ob.delta_rotation_quaternion.normalized() @ turn
    elif ob.rotation_mode != "AXIS_ANGLE":
        turn = ob.delta_rotation_euler.to_quaternion() @ turn
    size = [a * b for a, b in zip(ob.scale, ob.delta_scale)]
    return Matrix.LocRotScale(ob.location + ob.delta_location, turn, size)


class Cache:
    """Movements that Blender worked out before."""

    def __init__(self):
        self.known = {}


class Motion:
    """Where the things of a scene are at their start, and the clips of lights and cameras."""

    def __init__(self, context, index, cache, warn, reads=True):
        """Without `reads`, it only knows what moves what, which takes no time."""
        self.context, self.scene, self.index = context, context.scene, index
        self.warn, self.cache = warn, cache
        self.places, self.lamps, self._moves = {}, {}, {}
        rate = self.scene.render.fps / self.scene.render.fps_base
        render = self.scene.render
        self.rate = rate
        self._extra = (rate, self.scene.frame_start, self.scene.frame_end, render.resolution_x,
                       render.resolution_y, render.pixel_aspect_x, render.pixel_aspect_y)
        if not reads:
            return
        others, moving = {}, {}
        for key, ob in index.objects.items():
            if convert.is_lamp(ob):
                if not any(_is_animated(o) for o in _all_behind(ob)):
                    continue
                if self.is_simple(ob):
                    self._from_curves(key, ob)
                else:
                    moving[key] = ob
            elif not self._is_plain(ob) and any(_is_animated(o) for o in _all_behind(ob)):
                others[key] = ob
        # Where parents are has to be known before what hangs on them.
        self._sample(others, lambda ob: [self.scene.frame_start], self._note_place)
        self._sample(moving, self._frames, self._note_lamp)

    def _is_plain(self, ob):
        from . import reader
        return reader.is_plain(ob, self.index.parent(ob)) and not _is_mixed(ob)

    def _stands(self, ob):
        """Whether what a light hangs on is always where Aether has it."""
        known = self._moves.get(ob)
        if known is None:
            above = self.index.parent(ob)
            known = not has_keyed_place(ob) and (
                self._is_plain(ob) or not any(_is_animated(o) for o in _all_behind(ob)))
            known = known and (not above or convert.is_lamp(above) or self._stands(above))
            self._moves[ob] = known
        return known

    def needs_more(self, ob):
        """Whether the curves of a light say less than what it looks like."""
        light = ob.data
        return bool(curves_of(light)) and ob.type == "LIGHT" and (
            not getattr(light, "normalize", True) or getattr(light, "use_temperature", False))

    def hangs_on_moving(self, ob):
        """Whether what a light or camera hangs on moves it in a way that Aether does not know."""
        parent = self.index.parent(ob)
        if parent != ob.parent:
            # It is not shared.
            return any(_is_animated(o) for o in _all_behind(ob.parent)) if ob.parent else False
        return bool(parent) and not convert.is_lamp(parent) and not self._stands(parent)

    def is_simple(self, ob):
        """Whether nothing but its own curves moves a light or camera."""
        return (self._is_plain(ob) and not _is_mixed(ob.data) and not self.needs_more(ob)
                and not self.hangs_on_moving(ob))

    def _frames(self, ob):
        own = span(ob)
        # What others do goes on for the whole scene.
        is_own = own and (self.is_own(ob) or movers.holds_parent(ob))
        first, last = own if is_own else (self.scene.frame_start,
                                                           self.scene.frame_end)
        return self._steps(ob, first, last)

    def first_frame(self, ob):
        """Where the clip of a light or camera begins."""
        return self._frames(ob)[0]

    def is_own(self, ob):
        """Whether only its actions, and not its parents or targets, let a light change."""
        return not any(_is_animated(o) for o in _all_behind(ob)[1:]) and not any(
            _is_mixed(t) for t in _parts(ob))

    def _steps(self, ob, first, last):
        count = max(1, math.ceil(last - first - 1e-3) + 1)
        if count > MOST_FRAMES:
            self.warn(f"{ob.name}: its movement is too long")
            count = 1
        return [min(first + i, last) for i in range(count)]

    def _kinds(self, ob):
        return convert.is_lamp(ob), convert.is_lamp(self.index.parent(ob))

    def _name(self, ob):
        for thing in (ob, ob.data):
            if curves_of(thing):
                return thing.animation_data.action.name
        return f"{ob.name} movement"

    def _values(self, ob, data):
        if ob.type == "LIGHT":
            return lamps.light_values(ob, data)
        return lamps.camera_values(data, self.scene)

    def _clip(self, name, frames, poses, values, kinds, noise):
        times = [(f - frames[0]) / self.rate for f in frames]
        channels = rigs._channels(BONE, poses, times, poses[0], kinds, noise)
        settings = [lamps.settings_of(v) for v in values]
        for what, rest in settings[0].items():
            rows = [s.get(what, rest) for s in settings]
            channel = rigs._channel(BONE, what, times, rows, rest, 1e-6 * max(1, *map(abs, rest)))
            channels += [channel] if channel else []
        return {"name": name, "channels": channels}

    def _from_curves(self, key, ob):
        from . import reader
        parent, own = self.index.parent(ob), span(ob)
        clips, active = [], None
        if own:
            active = self._name(ob)
            clips = [self._read_keys(ob, parent, active, self._steps(ob, *own))]
            clips = [c for c in clips if c["channels"]]
        if clips:
            clips += self._spare(key, ob, parent, active)
        data = data_at(ob, own[0]) if own else ob.data
        place = reader.place_of(ob, parent, None)
        self.lamps[key] = (place, self._values(ob, data), clips, active if clips else None)

    def _read_keys(self, ob, parent, name, frames):
        from . import reader
        curves, settings = curves_of(ob), curves_of(ob.data)
        way, poses, values = reader.way_of(ob), [], []
        for frame in frames:
            poses.append((way @ basis(Keyed(ob, curves, frame))).decompose())
            values.append(self._values(ob, Keyed(ob.data, settings, frame)))
        return self._clip(name, frames, poses, values, self._kinds(ob), 1e-6)

    def _spare(self, key, ob, parent, active):
        """Clips from Aether that do not play now."""
        out = []
        for action in bpy.data.actions:
            if action.get(LAMP_KEY) != key or action.name == active or action.get(rigs.BACKUP_KEY):
                continue
            before = [(t, rigs._state(t)) for t in (ob, ob.data)]
            try:
                for thing in (ob, ob.data):
                    rigs._assign(thing, action)
                frames = self._steps(ob, *action.frame_range)
                out.append(self._read_keys(ob, parent, action.name, frames))
            finally:
                for thing, state in before:
                    rigs._restore(thing, state)
        return out

    # What only Blender can work out.

    def _base(self, ob, depsgraph):
        """Where that is which an object hangs on, as Aether has it."""
        from . import reader
        parent = self.index.parent(ob)
        if not parent:
            return Matrix()
        seen = parent.evaluated_get(depsgraph)
        if convert.is_lamp(parent):
            return seen.matrix_world.copy()
        place = self.places.get(ids.of(parent)) or reader.place_of(
            parent, self.index.parent(parent), depsgraph)
        out = self._base(parent, depsgraph) @ convert.matrix_of(place, *self._kinds(parent))
        if parent == ob.parent and reader.hangs_on_bone(ob):
            out = out @ seen.pose.bones[ob.parent_bone].matrix
        return out

    def _sample(self, things, frames_of, note):
        stale = {}
        for key, ob in things.items():
            sign = _sign(ob, (self._extra, span(ob), movers.holds_parent(ob)))
            known = self.cache.known.get(key)
            if known and known[0] == sign:
                note(key, ob, *known[1:])
            else:
                stale[key] = (ob, sign, frames_of(ob), [], [])
        if not stale:
            return
        scene = self.scene
        shown, subframe = scene.frame_current, scene.frame_subframe
        try:
            for frame in sorted({f for _, _, frames, *_ in stale.values() for f in frames}):
                whole = math.floor(frame)
                scene.frame_set(whole, subframe=frame - whole)
                depsgraph = self.context.evaluated_depsgraph_get()
                for ob, _, frames, poses, values in stale.values():
                    if len(poses) < len(frames) and frames[len(poses)] == frame:
                        seen = ob.evaluated_get(depsgraph)
                        place = self._base(ob, depsgraph).inverted_safe() @ seen.matrix_world
                        poses.append(place.decompose())
                        if convert.is_lamp(ob):
                            values.append(self._values(seen, seen.data))
        finally:
            scene.frame_set(shown, subframe=subframe)
            self.context.view_layer.update()
        for key, (ob, sign, frames, poses, values) in stale.items():
            self.cache.known[key] = (sign, frames, poses, values)
            note(key, ob, frames, poses, values)

    def _note_place(self, key, ob, frames, poses, values):
        self.places[key] = convert.transform(*poses[0], *self._kinds(ob))

    def _note_lamp(self, key, ob, frames, poses, values):
        kinds = self._kinds(ob)
        clip = self._clip(self._name(ob), frames, poses, values, kinds, NOISE)
        clips = [clip] if clip["channels"] else []
        place = convert.transform(*poses[0], *kinds)
        active = clip["name"] if clips else None
        self.lamps[key] = (place, values[0], clips, active)

    def rigs(self):
        """Clips of lights and cameras by the ID of their skeleton."""
        return {f"{key}/rig": (key, *rest) for key, rest in self.lamps.items() if rest[2]}


def write(context, index, ob, new, warn, moves):
    """Takes over clips of a light or camera."""
    names = movers.active(ob, moves)
    if names:
        warn(f"{ob.name}: {', '.join(names)} moves it in Blender, so its clips stay as they are "
             "there")
        return
    write_clips(context, index, ob, new["bones"][0]["rest"], new["clips"], warn, moves)


def write_clips(context, index, ob, rest, clips, warn, moves, first=None):
    """Makes actions from clips, which begin at the frame `first` or where the old ones did. If what it hangs on moves, the keys make up for that, since
    Aether has it standing still."""
    from . import reader
    scene = context.scene
    kinds = convert.is_lamp(ob), convert.is_lamp(index.parent(ob))
    way = reader.way_of(ob).inverted_safe()
    shown, subframe = scene.frame_current, scene.frame_subframe

    def moving(frame):
        whole = math.floor(frame)
        scene.frame_set(whole, subframe=frame - whole)
        depsgraph = context.evaluated_depsgraph_get()
        return movers.hold_of(ob, depsgraph).inverted_safe() @ moves._base(ob, depsgraph)

    back = moving if movers.holds_parent(ob) else lambda frame: way
    try:
        for clip in clips:
            rigs.write_lamp(scene, ob, clip, rest, kinds, back, ids.of(ob), warn,
                            movers.holds_parent(ob), first)
    finally:
        if movers.holds_parent(ob):
            scene.frame_set(shown, subframe=subframe)
