"""Joints of Aether as physics constraints, and physics constraints as joints of Aether. Like
`engine`, this asks Unreal, and has not run inside it yet.

Unreal works out where a constraint holds both of its bodies anew when a level starts, from where
the constraint is. So both bodies are always held at the same point. Ropes, rods and springs hold
theirs at two points, and get bars that nobody sees in between:

    rod      other o=======o actor          a ball at each end
    rope     other o===o===o actor          two halves, so that the ends can come closer
    spring   other o=======> actor          slides along the bar, and a drive pulls it back
"""

import json
import math

import unreal

from . import engine

PART = "joint"
# What a rope, rod or spring is like in Aether. Bars and balls do not tell.
VALUE = "AetherJoint:"
# In centimetres.
TINY = 0.1
THICK = 0.05
# Shares of the mass of the actor. Much lighter bars would shake.
BAR_MASS = 0.1


def vector(v, factor=1.0):
    """Aether measures in metres with Y up, and Unreal in centimetres with Z up."""
    return unreal.Vector(v[0] * factor, v[2] * factor, v[1] * factor)


def back(v, factor=1.0):
    return [round(v.x * factor, 5), round(v.z * factor, 5), round(v.y * factor, 5)]


def _xyz(v):
    return (v.x, v.y, v.z)


def _between(a, b):
    return [y - x for x, y in zip(a, b)]


def _length(v):
    return math.sqrt(sum(x * x for x in v))


def ends(actor, other, value):
    """Where a rope, rod or spring holds the other body and its own, in the level."""
    at = unreal.MathLibrary.transform_location
    own = at(actor.get_actor_transform(), vector(value["anchor"], 100.0))
    far = vector(value["other_anchor"], 100.0)
    return _xyz(at(other.get_actor_transform(), far) if other is not None else far), _xyz(own)


def knee(far, own, length):
    """Where the halves of a rope of this length meet: below the middle of its ends."""
    line = _between(far, own)
    apart = _length(line)
    middle = [(a + b) / 2 for a, b in zip(far, own)]
    deep = math.sqrt(max(length * length - apart * apart, 0.0)) / 2
    way = (0.0, 0.0, -1.0)
    if apart > TINY:
        along = [x / apart for x in line]
        # A rope that hangs straight down folds to the side.
        way = way if abs(along[2]) < 0.99 else (1.0, 0.0, 0.0)
        share = sum(a * b for a, b in zip(way, along))
        way = [w - share * a for w, a in zip(way, along)]
    size = _length(way)
    return tuple(m + deep * w / size for m, w in zip(middle, way))


# ---- from Aether ----


def _component(actor):
    return actor.get_component_by_class(unreal.PhysicsConstraintComponent)


def _hold(joint, own, other, turns):
    """Ties two actors together at a point. None is the world."""
    linear, angular = unreal.LinearConstraintMotion, unreal.AngularConstraintMotion
    for set_limit in (joint.set_linear_x_limit, joint.set_linear_y_limit, joint.set_linear_z_limit):
        set_limit(linear.LCM_LOCKED, 0.0)
    way = angular.ACM_FREE if turns else angular.ACM_LOCKED
    for set_limit in (joint.set_angular_swing1_limit, joint.set_angular_swing2_limit,
                      joint.set_angular_twist_limit):
        set_limit(way, 0.0)
    joint.set_editor_property("constraint_actor1", own)
    joint.set_editor_property("constraint_actor2", other)


def _offset(joint, roll):
    """Limits are the same to both sides. This is how far their middle is turned."""
    instance = joint.get_editor_property("constraint_instance")
    instance.set_editor_property("angular_rotation_offset", unreal.Rotator(roll=roll, pitch=0.0, yaw=0.0))
    joint.set_editor_property("constraint_instance", instance)


def _put(actor, place, along):
    """Somewhere in the level, with its X along a direction, and as large as it is."""
    turn = unreal.MathLibrary.make_rot_from_x(unreal.Vector(*along))
    actor.root_component.set_world_location_and_rotation(unreal.Vector(*place), turn, False, True)
    actor.root_component.set_world_scale3d(unreal.Vector(1.0, 1.0, 1.0))


def _bar(made, start, end, mass):
    """An unseen body that touches nothing."""
    line = _between(start, end)
    _put(made, [(a + b) / 2 for a, b in zip(start, end)], line)
    made.root_component.set_world_scale3d(unreal.Vector(max(_length(line), 1.0) / 100.0, THICK, THICK))
    made.set_actor_hidden_in_game(True)
    made.set_is_temporarily_hidden_in_editor(True)
    body = made.get_component_by_class(unreal.StaticMeshComponent)
    body.set_mobility(unreal.ComponentMobility.MOVABLE)
    body.set_editor_property("static_mesh", engine.load("/Engine/BasicShapes/Cube"))
    body.set_collision_enabled(unreal.CollisionEnabled.PHYSICS_ONLY)
    body.set_collision_response_to_all_channels(unreal.CollisionResponseType.ECR_IGNORE)
    body.set_mass_override_in_kg("", mass, True)
    body.set_enable_gravity(False)
    body.set_angular_damping(1.0)
    body.set_simulate_physics(True)


def is_simple(value):
    """Whether one constraint is enough."""
    return value["kind"]["type"] != "distance"


def apply_simple(made, actor, value, other):
    """A weld, hinge or ball. Returns what is different in Unreal."""
    lost, kind, joint = [], value["kind"], _component(made)
    root = made.root_component
    root.set_relative_location(vector(value["anchor"], 100.0), False, True)
    root.set_world_scale3d(unreal.Vector(1.0, 1.0, 1.0))
    _hold(joint, actor, other, kind["type"] == "spherical")
    middle = 0.0
    if kind["type"] == "revolute":
        # Unreal's hinges turn around their own X.
        root.set_relative_rotation(unreal.MathLibrary.make_rot_from_x(vector(kind["axis"])), False, True)
        motion, limits = unreal.AngularConstraintMotion, kind.get("limits")
        half = 0.0
        if limits:
            half, middle = (limits[1] - limits[0]) / 2, (limits[0] + limits[1]) / 2
        joint.set_angular_twist_limit(motion.ACM_LIMITED if limits else motion.ACM_FREE, half)
    _offset(joint, middle)
    if value.get("other") and other is None:
        lost.append("what its joint is tied to is not in the level, so it hangs on the world")
    if value.get("compliance", 0) > 0:
        lost.append("its joint does not give way in Unreal")
    return lost


def build(actor, value, other, make):
    """A rope, rod or spring. `make(kind, number)` gives its actors, and number 0 is the joint at
    the actor itself. Returns what is different in Unreal."""
    if value.get("other") and other is None:
        return ["what its rope, rod or spring is tied to is not in the level, so it was left out"]
    lost, kind = [], value["kind"]
    far, own = ends(actor, other, value)
    apart = _length(_between(far, own))
    length = apart if kind.get("length") is None else kind["length"] * 100.0
    give, is_rope = value.get("compliance", 0), kind.get("rope", False)
    if apart < TINY and (length < TINY or not is_rope):
        if length >= TINY:
            return ["both ends of its rod or spring are at the same point, so it was left out"]
        # Nothing between the ends is a ball.
        joint = make(unreal.PhysicsConstraintActor, 0)
        _put(joint, own, (1.0, 0.0, 0.0))
        _hold(_component(joint), actor, other, True)
        _remember(joint, value)
        return []
    points = [far, own]
    if is_rope:
        points.insert(1, knee(far, own, max(length, apart)))
        if apart > length + TINY:
            lost.append("its rope starts longer than it may be, and keeps that length")
        if give > 0:
            lost.append("its rope does not give way in Unreal")
    elif give == 0 and abs(length - apart) > TINY:
        lost.append("its rod starts with another length than its own, and keeps that")
    mass = actor.root_component.get_mass() if hasattr(actor.root_component, "get_mass") else 0.0
    mass = mass if mass > 0.0 else 1.0
    bars = []
    for number, (start, end) in enumerate(zip(points, points[1:])):
        bars.append(make(unreal.StaticMeshActor, 2 * number + 2))
        _bar(bars[-1], start, end, mass * BAR_MASS)
    # Each body is held by the one before it.
    bodies = [other, *bars, actor]
    for number, place in enumerate(points):
        is_last = number == len(points) - 1
        holder = make(unreal.PhysicsConstraintActor, 0 if is_last else 2 * number + 1)
        # Away from the other body, so that more is longer.
        _put(holder, place, _between(points[max(number - 1, 0)], points[max(number, 1)]))
        joint = _component(holder)
        _hold(joint, bodies[number + 1], bodies[number], True)
        if is_last:
            _remember(holder, value)
            if give > 0 and not is_rope:
                lost += _spring(joint, length - apart, give, value.get("damping", 0) * mass)
    return lost


def _remember(actor, value):
    text = json.dumps({k: v for k, v in value.items() if k != "other"}, separators=(",", ":"))
    actor.set_editor_property("tags", [*actor.get_editor_property("tags"), unreal.Name(VALUE + text)])


def _spring(joint, longer, give, damping):
    """Newtons for each metre are as many as kilograms for each square second, which is what Unreal
    counts in."""
    joint.set_linear_x_limit(unreal.LinearConstraintMotion.LCM_FREE, 0.0)
    joint.set_linear_position_drive(True, False, False)
    joint.set_linear_velocity_drive(True, False, False)
    joint.set_linear_position_target(unreal.Vector(longer, 0.0, 0.0))
    joint.set_linear_drive_params(1.0 / give, damping, 0.0)
    if not hasattr(joint, "set_linear_drive_acceleration_mode"):
        return ["its spring may be stiffer or softer in this version of Unreal"]
    joint.set_linear_drive_acceleration_mode(False)
    return []


def is_out_of_place(first, last, actor, value, other):
    """Whether its ends are no longer where the actors are."""
    if value.get("other") and other is None:
        return False
    far, own = ends(actor, other, value)
    return any(_length(_between(_xyz(a.get_actor_location()), b)) > TINY
               for a, b in ((first, far), (last, own)))


# ---- to Aether ----


def _simulates(actor):
    body = engine.get(engine.get(actor, "root_component"), "body_instance") if actor is not None else None
    return body is not None and bool(engine.get(body, "simulate_physics"))


def _kind(joint):
    """What a constraint is in Aether, or None."""
    instance = engine.get(joint, "constraint_instance")
    profile = engine.get(instance, "profile_instance")
    line, cone, twist = (engine.get(profile, n) for n in ("linear_limit", "cone_limit", "twist_limit"))
    linear, angular = unreal.LinearConstraintMotion, unreal.AngularConstraintMotion
    if any(engine.get(line, n) != linear.LCM_LOCKED for n in ("x_motion", "y_motion", "z_motion")):
        return None
    swings = {engine.get(cone, "swing1_motion"), engine.get(cone, "swing2_motion")}
    turn = engine.get(twist, "twist_motion")
    if swings == {angular.ACM_FREE} and turn == angular.ACM_FREE:
        return {"type": "spherical"}
    if swings != {angular.ACM_LOCKED}:
        return None
    if turn == angular.ACM_LOCKED:
        return {"type": "fixed"}
    out = {"type": "revolute", "axis": [0.0, 1.0, 0.0]}
    if turn == angular.ACM_LIMITED:
        half = engine.get(twist, "twist_limit_degrees")
        middle = engine.get(instance, "angular_rotation_offset").roll
        out["limits"] = [round(max(middle - half, -180.0), 3), round(min(middle + half, 180.0), 3)]
    return out


def _local(actor, place):
    if actor is None:
        return back(place, 0.01)
    to = unreal.MathLibrary.inverse_transform_location
    return back(to(actor.get_actor_transform(), place), 0.01)


def _tagged(actor, start):
    return next((t[len(start):] for t in engine.tags(actor) if t.startswith(start)), None)


def to_aether(constraint, part_tag):
    """Which actor a constraint belongs to, which other one it holds (None is the world), and the
    joint. None for the actor if Aether has nothing like it."""
    joint = _component(constraint)
    own, other = engine.get(joint, "constraint_actor1"), engine.get(joint, "constraint_actor2")
    known = _tagged(constraint, VALUE)
    if known is not None:
        # The bars lead to the other actor.
        first = engine.with_tag(f"{_tagged_whole(constraint, part_tag)}.1")
        if first:
            other = engine.get(_component(first[0]), "constraint_actor2")
        return own, other, json.loads(known)
    kind, sign = _kind(joint), 1
    if kind is None:
        return None, None, None
    if not _simulates(own):
        own, other, sign = other, own, -1
    if not _simulates(own):
        return None, None, None
    place = constraint.get_actor_location()
    if kind["type"] == "revolute":
        turn = unreal.MathLibrary.inverse_transform_direction
        kind["axis"] = back(turn(own.get_actor_transform(), constraint.get_actor_forward_vector()))
        if sign < 0 and "limits" in kind:
            kind["limits"] = [-kind["limits"][1], -kind["limits"][0]]
    return own, other, {"kind": kind, "anchor": _local(own, place), "other_anchor": [0.0, 0.0, 0.0]}


def _tagged_whole(actor, start):
    return next((t for t in engine.tags(actor) if t.startswith(start)), "")
