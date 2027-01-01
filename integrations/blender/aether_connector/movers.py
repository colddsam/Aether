# SPDX-License-Identifier: GPL-3.0-or-later
"""What moves an object apart from its own keys: constraints, drivers, strips and parents. Aether
cannot hold those. It follows the movement, or takes over: then they are muted here, and noted on
the object, so that everything can be given back. Nothing is deleted."""

import json

import bpy

from . import convert, ids, lamps, motion, rigs

# What was muted, on the object.
NOTE = "aether_muted"
# The actions and settings from before. Blender keeps what such a property points to.
OLD = {"object": "aether_old_action", "data": "aether_old_data_action"}
OLD_DATA = "aether_old_data"
PLACE = ("location", "rotation_euler", "rotation_quaternion", "rotation_axis_angle", "scale")
LIGHT = ("energy", "color", "use_temperature", "normalize", "use_custom_distance",
         "cutoff_distance")


def note_of(ob):
    try:
        return json.loads(ob.get(NOTE) or "null")
    except ValueError:
        return None


def holds_parent(ob):
    """Whether Aether's keys make up for what the parent of an object does."""
    note = note_of(ob)
    return bool(note and note.get("parent") and ob.parent)


def _things(ob):
    return [(k, t) for k, t in (("object", ob), ("data", ob.data)) if t and t.animation_data]


def _drivers(ob):
    """Drivers that count: all of a light or camera, and those of the place of other things."""
    is_lamp = convert.is_lamp(ob)
    return [(which, d) for which, thing in _things(ob) for d in thing.animation_data.drivers
            if not d.mute and (is_lamp or (which == "object" and d.data_path in motion.MOVES))]


def _tracks(ob):
    is_lamp, out = convert.is_lamp(ob), []
    for which, thing in _things(ob):
        data = thing.animation_data
        for track in data.nla_tracks if data.use_nla else ():
            counts = is_lamp or (which == "object" and any(
                c.data_path in motion.MOVES for s in track.strips if s.action
                for _, _, curves in rigs.bags(s.action) for c in curves))
            if track.strips and not track.mute and counts:
                out.append((which, track))
    return out


def _is_partial(thing):
    data = thing.animation_data
    return data.action and (data.action_influence != 1 or data.action_blend_type != "REPLACE")


def _target(constraint):
    target = getattr(constraint, "target", None)
    return f"{constraint.name} ({target.name})" if target else constraint.name


def named(ob):
    """What moves an object now, apart from its parent, as the user knows it."""
    out = [_target(c) for c in ob.constraints if not c.mute]
    for _, driver in _drivers(ob):
        out.append(f"Driver of {driver.data_path.replace('_', ' ')}")
    out += [f"Strips ({track.name})" for _, track in _tracks(ob)]
    if convert.is_lamp(ob):
        out += [f"Action ({t.animation_data.action.name})" for _, t in _things(ob)
                if _is_partial(t)]
    return list(dict.fromkeys(out))


def active(ob, moves):
    """The same with its parent."""
    out = named(ob)
    if convert.is_lamp(ob):
        if moves.hangs_on_moving(ob) and not holds_parent(ob):
            out.append(f"Parent ({ob.parent.name})")
        if moves.needs_more(ob):
            out.append("Keys of a light with a colour temperature or brightness by size")
    return out


def _is_fixed(ob, moves):
    """Whether Aether cannot take over."""
    if any(t and (t.library or t.override_library) for t in (ob, ob.data)):
        return True
    # The keys of other things stay in Blender, so nothing could take the place of these.
    return not convert.is_lamp(ob) and (motion.has_keyed_place(ob) or bool(_tracks(ob)))


def describe(ob, moves):
    """For packages: what moves an object, and who decides, or None if only its keys do."""
    names, note = active(ob, moves), note_of(ob)
    if names:
        return {"by": names, "muted": False, "locked": _is_fixed(ob, moves)}
    if note:
        return {"by": note["by"], "muted": True, "locked": False}
    return None


def _numbers(thing, names):
    out = {}
    for name in names:
        value = getattr(thing, name, None)
        if value is not None:
            out[name] = list(value) if hasattr(value, "__len__") else value
    return out


def take(context, index, ob, moves, place, warn):
    """Lets Aether decide where an object is. What moved it until now is muted, and its movement
    becomes an action. `place` puts an object somewhere, seen from its parent."""
    names = active(ob, moves)
    if not names:
        return False
    if _is_fixed(ob, moves):
        warn(f"{ob.name}: Aether cannot take over, because keys or a library move it")
        return False
    from . import reader
    key, parent, is_lamp = ids.of(ob), index.parent(ob), convert.is_lamp(ob)
    depsgraph = context.evaluated_depsgraph_get()
    there, values, clips, name = moves.lamps.get(key) or (
        reader.place_of(ob, parent, depsgraph), None, [], None)
    clip = next((c for c in clips if c["name"] == name), None)
    first = moves.first_frame(ob)
    if clip and ob.type == "LIGHT" and not getattr(ob.data, "use_custom_distance", True):
        # Its reach follows from its power, here as well.
        clip = {**clip, "channels": [c for c in clip["channels"] if c["property"] != "light_range"]}
    # Taken over again: what was noted first is how it was.
    note = note_of(ob) or {"by": [], "constraints": [], "drivers": [], "tracks": [],
                           "place": _numbers(ob, PLACE), "actions": {}, "parent": False}
    note["by"] = list(dict.fromkeys(note["by"] + names))
    uses_data = clip and any(c["property"] not in {"translation", "rotation", "scale"}
                             for c in clip["channels"])
    uses_data = uses_data or any(which == "data" for which, _ in _drivers(ob) + _tracks(ob))
    if is_lamp and uses_data and ob.data.users > 1:
        # Others that share the settings go on as before.
        if not ob.get(OLD_DATA):
            ob[OLD_DATA] = ob.data
        ob.data = ob.data.copy()
    if is_lamp and moves.hangs_on_moving(ob):
        note["parent"] = True
    if is_lamp and ob.type == "LIGHT" and (uses_data or moves.needs_more(ob)):
        note.setdefault("light", _numbers(ob.data, LIGHT))
    for constraint in ob.constraints:
        if not constraint.mute:
            constraint.mute = True
            note["constraints"].append(constraint.name)
    for which, driver in _drivers(ob):
        driver.mute = True
        note["drivers"].append([which, driver.data_path, driver.array_index])
    for which, track in _tracks(ob):
        track.mute = True
        note["tracks"].append([which, track.name])
    if is_lamp:
        _put_away(ob, note)
    ob[NOTE] = json.dumps(note)
    if values and ob.type == "LIGHT" and "light" in note:
        if getattr(ob.data, "use_temperature", False):
            ob.data.use_temperature = False
        if not getattr(ob.data, "normalize", True):
            ob.data.normalize = True
    if values:
        # A muted driver leaves behind what it said last.
        if ob.type == "LIGHT":
            lamps.write_light(ob, values, warn)
        else:
            lamps.write_camera(ob, context.scene, values, warn)
    context.view_layer.update()
    if clip:
        action = bpy.data.actions.get(name)
        if action and _others(action, ob):
            # Other things go on with the old one.
            clip = {**clip, "name": f"{ob.name} movement"}
        motion.write_clips(context, index, ob, there, [clip], warn, moves, first)
    if not motion.has_keyed_place(ob):
        place(ob, there)
    warn(f"{ob.name}: muted, because Aether moves it now: {', '.join(names)}. Give it back in "
         "the Aether tab")
    return True


def _others(action, ob):
    """Whether something else plays an action, too."""
    noted = sum(ob.get(name) == action for name in OLD.values())
    return action.users - int(action.use_fake_user) > noted


def _put_away(ob, note):
    """Takes the actions off, and notes which they were."""
    for which, thing in (("object", ob), ("data", ob.data)):
        data = thing.animation_data
        if which in note["actions"]:
            continue
        if not data:
            note["actions"][which] = None
            continue
        own = {"influence": data.action_influence, "blend": data.action_blend_type,
               "after": data.action_extrapolation}
        if data.action:
            ob[OLD[which]] = data.action
            own["name"] = data.action.name
            slot = getattr(data, "action_slot", None)
            own["slot"] = slot.identifier if slot else None
            own["backup"] = bool(data.action.get(rigs.BACKUP_KEY))
        note["actions"][which] = own
        data.action = None
        data.action_influence, data.action_blend_type = 1.0, "REPLACE"


def give_back(context, ob, warn):
    """Undoes `take`. What Aether did is kept as an action that nothing uses."""
    note = note_of(ob)
    if not note:
        return False
    for which, thing in _things(ob):
        action = thing.animation_data.action
        if action and action.get(motion.LAMP_KEY):
            thing.animation_data.action = None
            if not action.get(rigs.BACKUP_KEY):
                action.name = f"{action.name} (from Aether)"
                action[rigs.BACKUP_KEY] = True
            action.use_fake_user = True
    if ob.get(OLD_DATA):
        ob.data = ob[OLD_DATA]
    things = {"object": ob, "data": ob.data}
    lost = []
    for name in note["constraints"]:
        constraint = ob.constraints.get(name)
        if constraint:
            constraint.mute = False
        else:
            lost.append(name)
    for which, path, number in note["drivers"]:
        data = things[which].animation_data if things[which] else None
        driver = data.drivers.find(path, index=number) if data else None
        if driver:
            driver.mute = False
        else:
            lost.append(f"driver of {path}")
    for which, name in note["tracks"]:
        data = things[which].animation_data if things[which] else None
        track = data.nla_tracks.get(name) if data else None
        if track:
            track.mute = False
        else:
            lost.append(name)
    for name, value in (note.get("light") or {}).items():
        setattr(ob.data, name, value)
    for name, value in note["place"].items():
        setattr(ob, name, value)
    for which, own in note["actions"].items():
        thing, action = things[which], ob.get(OLD[which])
        if not thing:
            continue
        data = thing.animation_data or thing.animation_data_create()
        if own is None:
            if not data.action and not data.drivers and not data.nla_tracks:
                thing.animation_data_clear()
            continue
        if action:
            if not own["backup"] and action.get(rigs.BACKUP_KEY):
                del action[rigs.BACKUP_KEY]
            if action.name != own["name"] and not bpy.data.actions.get(own["name"]):
                action.name = own["name"]
            data.action = action
            slots = getattr(action, "slots", None)
            if slots is not None and own.get("slot"):
                data.action_slot = slots.get(own["slot"]) or data.action_slot
        elif own.get("name"):
            lost.append(f"action {own['name']}")
        data.action_influence = own["influence"]
        data.action_blend_type, data.action_extrapolation = own["blend"], own["after"]
    for name in (NOTE, OLD_DATA, *OLD.values()):
        if name in ob:
            del ob[name]
    if lost:
        warn(f"{ob.name}: {', '.join(lost)} cannot be given back, because it is gone")
    context.view_layer.update()
    return True


def lead(context, index, ob, aether, moves, place, warn):
    """Lets one of both programs decide. Returns whether anything changed."""
    return take(context, index, ob, moves, place, warn) if aether else give_back(context, ob, warn)


def hold_of(ob, depsgraph):
    """What lies between the world and the numbers of an object at a time."""
    seen = ob.evaluated_get(depsgraph)
    return seen.matrix_world @ seen.matrix_basis.inverted_safe()


