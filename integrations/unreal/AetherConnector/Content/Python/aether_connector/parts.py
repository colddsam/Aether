"""Joints, characters and sounds of Aether in Unreal. Each is made of actors of its own that hang on
the thing they belong to, so nothing is added to actors of yours. Like `engine`, this asks Unreal,
and has not run inside it yet."""

import os
import tempfile

import unreal

from . import engine, files, joints

KINDS = ("joint", "character", "audio_source")
TAG = "AetherPart:"


def _tag(name, id, part):
    return f"{TAG}{name}|{id}|{part}"


def _find(name, id, part):
    return next(iter(engine.with_tag(_tag(name, id, part))), None)


def _joint_group(name, id):
    """All actors of a joint. Ropes, rods and springs have several, with numbers."""
    first = _find(name, id, joints.PART)
    if first is None:
        return []
    more = (_find(name, id, f"{joints.PART}.{number}") for number in range(1, 5))
    return [first, *(actor for actor in more if actor is not None)]


def read(name, id):
    """How Unreal shows each part, or None. This only has to change when somebody edits it."""
    out = {}
    for part in KINDS:
        actors = _joint_group(name, id) if part == joints.PART else [_find(name, id, part)]
        out[part] = None if None in actors or not actors else [
            value for actor in actors for value in (engine.place_of(actor), *SETTINGS[part](actor))]
    return out


def _settings(component, names):
    return [engine.simple(engine.get(component, name)) for name in names]


def _joint_settings(actor):
    joint = actor.get_component_by_class(unreal.PhysicsConstraintComponent)
    return [] if joint is None else _settings(joint, ["constraint_instance"])


def _character_settings(actor):
    capsule = actor.get_component_by_class(unreal.CapsuleComponent)
    movement = actor.get_component_by_class(unreal.CharacterMovementComponent)
    return (_settings(capsule, ["capsule_radius", "capsule_half_height"])
            + _settings(movement, ["max_step_height", "gravity_scale", "walkable_floor_angle"]))


def _audio_settings(actor):
    component = actor.get_component_by_class(unreal.AudioComponent)
    return _settings(component, ["sound", "volume_multiplier", "pitch_multiplier", "auto_activate",
                                 "allow_spatialization", "override_attenuation", "attenuation_overrides"])


SETTINGS = {"joint": _joint_settings, "character": _character_settings, "audio_source": _audio_settings}


def remove(name, id):
    for part in KINDS:
        actor = _find(name, id, part)
        engine.remove(_joint_group(name, id) if part == joints.PART else [] if actor is None else [actor])


def _make(name, id, part, kind, actor):
    made = engine.spawn(kind, actor)
    engine.add_tag(made, _tag(name, id, part))
    made.set_actor_label(f"{engine.label_of(actor)} {part.replace('_source', '').replace('.', ' ')}")
    return made


@engine.explained
def apply(name, id, part, actor, value, other, sounds, folder):
    """Makes, changes or removes a part, and returns what is different in Unreal."""
    if part == joints.PART:
        return _apply_joint(name, id, actor, value, other)
    old = _find(name, id, part)
    if value is None:
        engine.remove([old] if old is not None else [])
        return []
    kind = {"character": unreal.Character, "audio_source": unreal.AmbientSound}[part]
    made = old if old is not None else _make(name, id, part, kind, actor)
    made.modify()
    if part == "character":
        return _apply_character(made, value)
    return _apply_audio(made, value, sounds, folder)


def _apply_joint(name, id, actor, value, other):
    old = _joint_group(name, id)
    is_simple = value is not None and joints.is_simple(value)
    was_simple = len(old) == 1 and not any(t.startswith(joints.VALUE) for t in engine.tags(old[0]))
    if is_simple:
        if not was_simple:
            engine.remove(old)
            old = [_make(name, id, joints.PART, unreal.PhysicsConstraintActor, actor)]
        old[0].modify()
        return joints.apply_simple(old[0], actor, value, other)
    engine.remove(old)
    if value is None:
        return []

    def make(kind, number):
        return _make(name, id, f"{joints.PART}.{number}" if number else joints.PART, kind, actor)

    return joints.build(actor, value, other, make)


@engine.explained
def refresh(name, id, actor, value, other):
    """Ropes, rods and springs lie between two actors, so they follow when one of them moves."""
    group = _joint_group(name, id)
    first = _find(name, id, f"{joints.PART}.1")
    if first is not None and joints.is_out_of_place(first, group[0], actor, value, other):
        _apply_joint(name, id, actor, value, other)


def _apply_character(made, value):
    capsule = made.get_component_by_class(unreal.CapsuleComponent)
    capsule.set_capsule_size(value["radius"] * 100.0, value["height"] * 50.0)
    movement = made.get_component_by_class(unreal.CharacterMovementComponent)
    movement.set_editor_property("max_step_height", value["step_height"] * 100.0)
    movement.set_editor_property("gravity_scale", value["gravity_scale"])
    movement.set_walkable_floor_angle(value["max_slope_degrees"])
    return ["its character is an actor of its own beside it. Put the mesh into it, or use its values"]


def to_aether(actors):
    """Joints by the ID of the actor that has them, the actors that only make joints, and how many
    constraints stay behind."""
    owners = {engine.path_of(actor): actor for actor in actors}
    found, tools, stay = {}, [], 0
    for actor in actors:
        own = [tag for tag in engine.tags(actor) if tag.startswith(TAG)]
        if any("." in tag.rsplit("|", 1)[1] for tag in own):
            tools.append(actor)
            continue
        if not isinstance(actor, unreal.PhysicsConstraintActor):
            continue
        tools.append(actor)
        owner, other, joint = joints.to_aether(actor, TAG)
        known = {engine.path_of(a) for a in (owner, other) if a is not None}
        # Aether has one joint for each thing.
        if owner is None or not known <= owners.keys() or engine.id_of(owner) in found:
            stay += 1
            continue
        if other is not None:
            joint["other"] = engine.id_of(other)
        found[engine.id_of(owner)] = joint
    return found, tools, stay


def bring_sounds(wanted, sounds, folder):
    """New assets come before everything that can be undone."""
    for value in wanted:
        if value is not None and value["file"] is not None:
            _sound(sounds[value["file"]], value["looped"], folder + "/Sounds")


def _apply_audio(made, value, sounds, folder):
    lost, sound = [], None
    if value["file"] is None:
        lost.append("its sound is synthesized, and came without a file")
    else:
        sound = _sound(sounds[value["file"]], value["looped"], folder + "/Sounds")
        if sound is None:
            lost.append("Unreal could not import its sound")
    component = made.get_component_by_class(unreal.AudioComponent)
    near, far = value["min_distance"] * 100.0, value["max_distance"] * 100.0
    fades = unreal.SoundAttenuationSettings()
    for name, setting in (("attenuate", value["spatial"]), ("spatialize", value["spatial"]),
                          ("attenuation_shape_extents", unreal.Vector(near, 0.0, 0.0)),
                          ("falloff_distance", max(far - near, 1.0))):
        fades.set_editor_property(name, setting)
    for name, setting in (("sound", sound), ("volume_multiplier", value["volume"]),
                          ("pitch_multiplier", value["pitch"]), ("auto_activate", value["autoplay"]),
                          ("allow_spatialization", value["spatial"]), ("override_attenuation", True),
                          ("attenuation_overrides", fades)):
        component.set_editor_property(name, setting)
    return lost


def _sound(info, looped, folder):
    """Names say what is inside, so a file is imported once, and never replaces another."""
    name = files.sound_name(info) + ("_loop" if looped else "")
    path = f"{folder}/{name}"
    if not engine.asset_kind(path):
        data, end = files.sound_data(info)
        with tempfile.TemporaryDirectory() as room:
            source = os.path.join(room, name + end)
            with open(source, "wb") as file:
                file.write(data)
            task = unreal.AssetImportTask()
            for key, value in (("filename", source), ("destination_path", folder),
                               ("destination_name", name), ("automated", True), ("save", False)):
                task.set_editor_property(key, value)
            unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
        sound = engine.load(path)
        if sound is None:
            return None
        sound.set_editor_property("looping", looped)
        engine.save([path])
    return engine.load(path)
