# SPDX-License-Identifier: GPL-3.0-or-later
"""Lights and cameras. Aether measures the sun in watts per square metre, as Blender does, and
other lights in watts per steradian straight ahead. Its cameras know the angle from bottom to top,
or the height of what they see if they are orthographic.

An object of Aether can be a mesh and a light at once. In Blender, the light is then a child that
knows the ID of its owner."""

import math

import bpy

# Lights without a distance of their own end where they are this weak, as in EEVEE.
FAINT = 0.01
MOST = 1e9
MOST_RADIUS = 100.0
# ID of the object that a light or camera is a part of in Aether.
OWNER_KEY = "aether_lamp_of"
KINDS = {"SUN": "directional", "POINT": "point", "SPOT": "spot", "AREA": "area"}


def _is_same(a, b, tolerance=1e-5):
    return abs(a - b) <= tolerance * max(1.0, abs(a), abs(b))


def _own(ob, warn):
    """The settings of an object, which no other object shares."""
    if ob.data.users > 1:
        warn(f"{ob.name}: it shared its settings with other objects and has its own now")
        ob.data = ob.data.copy()
    return ob.data


# Lights.


def _factor(ob, light):
    """What Aether has for each watt of the power in Blender."""
    out = {"SUN": 1.0, "AREA": 1 / math.pi}.get(light.type, 1 / (4 * math.pi))
    # Exposure and lights by brightness instead of power came after 4.2.
    out *= 2 ** getattr(light, "exposure", 0.0)
    if not getattr(light, "normalize", True):
        out *= light.area(matrix_world=ob.matrix_world)
    return out


def _color(light):
    color = list(light.color)
    if getattr(light, "use_temperature", False):
        color = [a * b for a, b in zip(color, light.temperature_color)]
    return [max(0.0, c) for c in color]


def _has_nodes(light):
    """Whether nodes decide about more than the usual light does."""
    if not (light.use_nodes and light.node_tree):
        return False
    return any(
        node.bl_idname not in {"ShaderNodeOutputLight", "ShaderNodeEmission"}
        or (node.bl_idname == "ShaderNodeEmission"
            and (abs(node.inputs["Strength"].default_value - 1) > 1e-6
                 or any(abs(c - 1) > 1e-6 for c in node.inputs["Color"].default_value[:3])))
        for node in light.node_tree.nodes)


def _reach(intensity):
    return min(max(math.sqrt(intensity / FAINT), 1.0), 1000.0)


def _size(light):
    """Width, height and whether it is round."""
    height = light.size_y if light.shape in {"RECTANGLE", "ELLIPSE"} else light.size
    return light.size, height, light.shape in {"DISK", "ELLIPSE"}


def light_values(ob, light=None):
    """What Aether has for a light. `light` are its settings at another time."""
    light = light or ob.data
    color = _color(light)
    # Aether's colours end at 1, and what is above makes the light stronger.
    peak = max(1.0, *color)
    intensity = min(max(light.energy * _factor(ob, light) * peak, 0.0), MOST)
    kind = {"type": KINDS[light.type]}
    if light.type != "SUN":
        own = light.cutoff_distance if light.use_custom_distance else 0.0
        kind["range"] = own if own > 0 else _reach(intensity)
    if light.type == "SPOT":
        kind["angle_degrees"] = min(max(math.degrees(light.spot_size), 1.0), 180.0)
        kind["blend"] = min(max(light.spot_blend, 0.0), 1.0)
    elif light.type == "AREA":
        width, height, is_round = _size(light)
        kind["width"], kind["height"] = (min(max(v, 1e-4), 1e4) for v in (width, height))
        if is_round:
            kind["round"] = True
    out = {"kind": kind, "color": [c / peak for c in color], "intensity": intensity}
    # Only what is not as usual, as Aether writes it.
    if not light.use_shadow:
        out["casts_shadow"] = False
    if light.type in {"POINT", "SPOT"} and light.shadow_soft_size > 0:
        out["radius"] = min(light.shadow_soft_size, MOST_RADIUS)
    return out


def read_light(ob, warn, light=None):
    light = light or ob.data
    if light.energy < 0:
        warn(f"{ob.name}: a light that takes light away is dark in Aether")
    if _has_nodes(light):
        warn(f"{ob.name}: what its nodes do stays in Blender")
    return light_values(ob, light)


def _type_of(values):
    return next(k for k, v in KINDS.items() if v == values["kind"]["type"])


def new_light(name, values):
    return bpy.data.lights.new(name, _type_of(values))


def _write_size(light, new):
    width, height, is_round = new["width"], new["height"], new.get("round", False)
    is_even = _is_same(width, height, 1e-6)
    wide, even = ("ELLIPSE", "DISK") if is_round else ("RECTANGLE", "SQUARE")
    if light.shape not in {wide, even} or (light.shape == even and not is_even):
        light.shape = even if is_even else wide
    light.size = width
    if light.shape == wide:
        light.size_y = height


def write_light(ob, new, warn):
    """Changes only what differs."""
    peak = max(1.0, *new["color"])
    color, intensity = [c / peak for c in new["color"]], new["intensity"] * peak
    kind = new["kind"]
    if ob.data.type != _type_of(new):
        _own(ob, warn).type = _type_of(new)
    now = light_values(ob)
    if not all(_is_same(a, b) for a, b in zip(now["color"], color)):
        light = _own(ob, warn)
        if getattr(light, "use_temperature", False):
            light.use_temperature = False
        light.color = color
    now = now["kind"]
    if kind["type"] == "spot":
        if not _is_same(now["angle_degrees"], kind["angle_degrees"]):
            _own(ob, warn).spot_size = math.radians(kind["angle_degrees"])
        if not _is_same(now["blend"], kind["blend"]):
            _own(ob, warn).spot_blend = kind["blend"]
    elif kind["type"] == "area" and not (
            _is_same(now["width"], kind["width"]) and _is_same(now["height"], kind["height"])
            and now.get("round", False) == kind.get("round", False)):
        _write_size(_own(ob, warn), kind)
    if not _is_same(light_values(ob)["intensity"], intensity, 1e-6):
        light = _own(ob, warn)
        factor = _factor(ob, light) * max(1.0, *_color(light))
        if factor > 0:
            light.energy = intensity / factor
    if "range" in kind and not _is_same(light_values(ob)["kind"]["range"], kind["range"]):
        light = _own(ob, warn)
        light.use_custom_distance, light.cutoff_distance = True, kind["range"]
    if ob.data.use_shadow != new.get("casts_shadow", True):
        _own(ob, warn).use_shadow = not ob.data.use_shadow
    radius = new.get("radius", 0.0)
    if kind["type"] in {"point", "spot"} and not _is_same(
            light_values(ob).get("radius", 0.0), radius):
        _own(ob, warn).shadow_soft_size = radius


# Cameras.


def _film(camera, scene):
    """Half the height of the picture at a lens of 1 mm."""
    is_upright = camera.sensor_fit == "VERTICAL"
    size = camera.sensor_height if is_upright else camera.sensor_width
    return size / 2 * _upright(camera, scene)


def _upright(camera, scene):
    """The height of the picture for each unit of the side that the camera measures."""
    render = scene.render
    width = render.resolution_x * render.pixel_aspect_x
    height = render.resolution_y * render.pixel_aspect_y
    is_upright = camera.sensor_fit == "VERTICAL"
    if camera.sensor_fit == "AUTO":
        is_upright = height > width
    return 1.0 if is_upright else height / width


def _angle(camera, scene):
    angle = 2 * math.degrees(math.atan(_film(camera, scene) / camera.lens))
    return min(max(angle, 1.0), 170.0)


def camera_values(camera, scene):
    near = max(camera.clip_start, 0.001)
    out = {"fov_y_degrees": _angle(camera, scene), "near": near,
           "far": max(camera.clip_end, near * 1.001)}
    if camera.type == "ORTHO":
        out["ortho_height"] = min(max(camera.ortho_scale * _upright(camera, scene), 1e-3), 1e6)
    return out


def read_camera(ob, scene, warn, camera=None):
    if ob.data.type not in {"PERSP", "ORTHO"}:
        warn(f"{ob.name}: it has a normal perspective in Aether")
    return camera_values(camera or ob.data, scene)


def new_camera(name):
    camera = bpy.data.cameras.new(name)
    # Without an end in Aether, things far away should not vanish here.
    camera.clip_end = 1000.0
    return camera


def write_camera(ob, scene, new, warn):
    """Changes only what differs. The far end stays if there is none in Aether."""
    height = new.get("ortho_height")
    if height is None and ob.data.type == "ORTHO":
        _own(ob, warn).type = "PERSP"
    elif height is not None:
        if ob.data.type != "ORTHO":
            _own(ob, warn).type = "ORTHO"
        if not _is_same(camera_values(ob.data, scene)["ortho_height"], height):
            camera = _own(ob, warn)
            camera.ortho_scale = height / _upright(camera, scene)
    if not _is_same(_angle(ob.data, scene), new["fov_y_degrees"]):
        camera = _own(ob, warn)
        camera.lens = _film(camera, scene) / math.tan(math.radians(new["fov_y_degrees"]) / 2)
        if not _is_same(_angle(camera, scene), new["fov_y_degrees"], 1e-3):
            warn(f"{ob.name}: Blender has no lens for so wide a view")
    if not _is_same(max(ob.data.clip_start, 0.001), new["near"], 1e-6):
        _own(ob, warn).clip_start = new["near"]
    if new.get("far") is not None and not _is_same(ob.data.clip_end, new["far"], 1e-6):
        _own(ob, warn).clip_end = new["far"]


# What changes with time.


def settings_of(values):
    """The numbers of a light or camera, by the names of their channels."""
    if "near" in values:
        names = {"fov_y_degrees": "camera_angle", "ortho_height": "camera_height",
                 "near": "camera_near", "far": "camera_far"}
        return {names[k]: [v] for k, v in values.items() if v is not None}
    names = {"range": "light_range", "angle_degrees": "light_angle", "blend": "light_blend",
             "width": "light_width", "height": "light_height"}
    out = {names[k]: [v] for k, v in values["kind"].items() if k in names}
    return {"light_color": values["color"], "light_intensity": [values["intensity"]], **out}


def key_paths(ob, scene, what, warn):
    """Where the values of a channel go, as a path and a function for each, or nothing."""
    data = ob.data
    if isinstance(data, bpy.types.Camera):
        if what == "camera_angle":
            film = _film(data, scene)
            return [("lens", 0, lambda v: film / math.tan(math.radians(v[0]) / 2))]
        scale = 1 / _upright(data, scene)
        return {"camera_height": [("ortho_scale", 0, lambda v: v[0] * scale)],
                "camera_near": [("clip_start", 0, lambda v: v[0])],
                "camera_far": [("clip_end", 0, lambda v: v[0])]}.get(what, [])
    if what == "light_color":
        if getattr(data, "use_temperature", False):
            _own(ob, warn).use_temperature = False
        return [("color", i, lambda v, i=i: v[i]) for i in range(3)]
    if what == "light_intensity":
        factor = _factor(ob, data) or 1.0
        return [("energy", 0, lambda v: v[0] / factor)]
    if what == "light_range" and data.type != "SUN":
        _own(ob, warn).use_custom_distance = True
        return [("cutoff_distance", 0, lambda v: v[0])]
    if data.type == "SPOT":
        return {"light_angle": [("spot_size", 0, lambda v: math.radians(v[0]))],
                "light_blend": [("spot_blend", 0, lambda v: v[0])]}.get(what, [])
    if data.type == "AREA" and what in {"light_width", "light_height"}:
        if data.shape in {"SQUARE", "DISK"}:
            light = _own(ob, warn)
            light.size_y = light.size
            light.shape = "RECTANGLE" if light.shape == "SQUARE" else "ELLIPSE"
        return [("size" if what == "light_width" else "size_y", 0, lambda v: v[0])]
    return []
