"""Joints, characters and sounds of Aether in Unreal. Each is an actor of its own that hangs on
the thing it belongs to, so nothing is added to actors of yours. Like `engine`, this asks Unreal,
and has not run inside it yet."""

import os
import tempfile

import unreal

from . import engine, files

KINDS = ("joint", "character", "audio_source")
TAG = "AetherPart:"


def _tag(name, id, part):
    return f"{TAG}{name}|{id}|{part}"


def _find(name, id, part):
    return next(iter(engine.with_tag(_tag(name, id, part))), None)


def _vector(v, factor=1.0):
    """Aether measures in metres with Y up, and Unreal in centimetres with Z up."""
    return unreal.Vector(v[0] * factor, v[2] * factor, v[1] * factor)


def read(name, id):
    """How Unreal shows each part, or None. This only has to change when somebody edits it."""
    out = {}
    for part in KINDS:
        actor = _find(name, id, part)
        out[part] = None if actor is None else [engine.place_of(actor), *SETTINGS[part](actor)]
    return out


def _settings(component, names):
    return [engine.simple(engine.get(component, name)) for name in names]


def _joint_settings(actor):
    return _settings(actor.get_component_by_class(unreal.PhysicsConstraintComponent), ["constraint_instance"])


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
        if actor is not None:
            engine.remove([actor])


@engine.explained
def apply(name, id, part, actor, value, other, sounds, folder):
    """Makes, changes or removes a part, and returns what is different in Unreal."""
    old = _find(name, id, part)
    if value is None:
        engine.remove([old] if old is not None else [])
        return []
    if part == "joint" and value["kind"]["type"] == "distance":
        engine.remove([old] if old is not None else [])
        return ["ropes, rods and springs stay in Aether"]
    kind = {"joint": unreal.PhysicsConstraintActor, "character": unreal.Character,
            "audio_source": unreal.AmbientSound}[part]
    made = old if old is not None else engine.spawn(kind, actor)
    if old is None:
        engine.add_tag(made, _tag(name, id, part))
        made.set_actor_label(f"{engine.label_of(actor)} {part.replace('_source', '')}")
    made.modify()
    if part == "joint":
        return _apply_joint(made, actor, value, other)
    if part == "character":
        return _apply_character(made, value)
    return _apply_audio(made, value, sounds, folder)


def _apply_joint(made, actor, value, other):
    lost, kind = [], value["kind"]
    joint = made.get_component_by_class(unreal.PhysicsConstraintComponent)
    made.root_component.set_relative_location(_vector(value["anchor"], 100.0), False, True)
    linear, angular = unreal.LinearConstraintMotion, unreal.AngularConstraintMotion
    for set_limit in (joint.set_linear_x_limit, joint.set_linear_y_limit, joint.set_linear_z_limit):
        set_limit(linear.LCM_LOCKED, 0.0)
    swing = angular.ACM_FREE if kind["type"] == "spherical" else angular.ACM_LOCKED
    joint.set_angular_swing1_limit(swing, 0.0)
    joint.set_angular_swing2_limit(swing, 0.0)
    twist, angle = swing, 0.0
    if kind["type"] == "revolute":
        # Unreal's hinges turn around their own X.
        turned = unreal.MathLibrary.make_rot_from_x(_vector(kind["axis"]))
        made.root_component.set_relative_rotation(turned, False, True)
        limits = kind.get("limits")
        twist = angular.ACM_LIMITED if limits else angular.ACM_FREE
        if limits:
            angle = max(abs(limits[0]), abs(limits[1]))
            if abs(limits[0] + limits[1]) > 0.1:
                lost.append(f"its hinge opens up to {angle:g}\u00b0 to both sides in Unreal")
    joint.set_angular_twist_limit(twist, angle)
    joint.set_editor_property("constraint_actor1", actor)
    joint.set_editor_property("constraint_actor2", other)
    if value.get("other") and other is None:
        lost.append("what its joint is tied to is not in the level, so it hangs on the world")
    if value.get("compliance", 0) > 0:
        lost.append("its joint does not give way in Unreal")
    return lost


def _apply_character(made, value):
    capsule = made.get_component_by_class(unreal.CapsuleComponent)
    capsule.set_capsule_size(value["radius"] * 100.0, value["height"] * 50.0)
    movement = made.get_component_by_class(unreal.CharacterMovementComponent)
    movement.set_editor_property("max_step_height", value["step_height"] * 100.0)
    movement.set_editor_property("gravity_scale", value["gravity_scale"])
    movement.set_walkable_floor_angle(value["max_slope_degrees"])
    return ["its character is an actor of its own beside it. Put the mesh into it, or use its values"]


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
