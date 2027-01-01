# SPDX-License-Identifier: GPL-3.0-or-later
"""Materials with the Principled BSDF, as in glTF. Other nodes stay in Blender."""

import base64

import bpy
import numpy as np

from . import pictures

GLTF_GROUP = "glTF Material Output"
VALUES = (
    "base_color", "metallic", "roughness", "emissive", "emissive_strength", "normal_scale",
)


class Images:
    """The images of a package, each of them once."""

    def __init__(self):
        self.list = []
        self._numbers = {}

    def add(self, name, data):
        if data not in self._numbers:
            self._numbers[data] = len(self.list)
            file = base64.b64encode(data).decode("ascii")
            self.list.append({"name": name, "file": file})
        return self._numbers[data]

    def data(self, number):
        return base64.b64decode(self.list[number]["file"])


def principled(material):
    """The node that makes the surface, if it is the usual one."""
    tree = material.node_tree if material.use_nodes else None
    if not tree:
        return None
    outputs = [n for n in tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
    outputs.sort(key=lambda n: not n.is_active_output)
    for output in outputs:
        links = output.inputs["Surface"].links
        if links and links[0].from_node.bl_idname == "ShaderNodeBsdfPrincipled":
            return links[0].from_node
        break
    return None


def _source(socket):
    """What feeds a socket, past the dots that only guide lines."""
    link = socket.links[0] if socket and socket.links else None
    while link and link.from_node.bl_idname == "NodeReroute":
        inputs = link.from_node.inputs[0].links
        link = inputs[0] if inputs else None
    return (link.from_node, link.from_socket) if link else (None, None)


def _image(node):
    if node and node.bl_idname == "ShaderNodeTexImage":
        return node.image
    return None


def _channel(socket):
    """An image and the number of the channel that feeds a socket."""
    node, output = _source(socket)
    if node and node.bl_idname == "ShaderNodeSeparateColor" and node.mode == "RGB":
        names = [o.identifier for o in node.outputs]
        return _image(_source(node.inputs[0])[0]), names.index(output.identifier)
    # A grey image has the same in each channel.
    return _image(node), None


def _occlusion(tree):
    for node in tree.nodes:
        if node.bl_idname == "ShaderNodeGroup" and node.node_tree:
            is_it = node.node_tree.name.split(".")[0] in {GLTF_GROUP, "glTF Settings"}
            if is_it and "Occlusion" in node.inputs:
                return node.inputs["Occlusion"]
    return None


def read(material, images, warn):
    """The values of a material, without its ID and name."""
    out = {
        "base_color": list(material.diffuse_color)[:3],
        "metallic": material.metallic,
        "roughness": material.roughness,
        "emissive": [0.0, 0.0, 0.0],
        "emissive_strength": 1.0,
        "normal_scale": 1.0,
        "textures": {},
    }
    if not material.use_nodes or not material.node_tree:
        return out
    node = principled(material)
    if not node:
        warn(f"material {material.name}: only the Principled BSDF is shared")
        return out
    left = []

    def add(kind, image, data=None):
        try:
            out["textures"][kind] = images.add(image.name, data or pictures.file_of(image))
        except ValueError as error:
            warn(f"image {image.name}: {error}")

    def colour(kind, socket, name):
        value = list(socket.default_value)[:3]
        source, _ = _source(socket)
        if source and source.bl_idname == "ShaderNodeMix" and source.blend_type == "MULTIPLY":
            a, b = (next(i for i in source.inputs if i.identifier == n)
                    for n in ("A_Color", "B_Color"))
            if a.links and not b.links:
                value, source = list(b.default_value)[:3], _source(a)[0]
        elif source:
            if _image(source):
                value = [1.0, 1.0, 1.0]
        if source and _image(source):
            add(kind, _image(source))
        elif source:
            left.append(name)
        return value

    out["base_color"] = colour("base_color", node.inputs["Base Color"], "base colour")
    out["emissive"] = colour("emissive", node.inputs["Emission Color"], "emission")
    out["emissive_strength"] = node.inputs["Emission Strength"].default_value
    if out["emissive_strength"] == 0:
        # Both mean dark, and glTF says it with the colour.
        out["emissive"], out["emissive_strength"] = [0.0, 0.0, 0.0], 1.0
        out["textures"].pop("emissive", None)

    rough, metal = node.inputs["Roughness"], node.inputs["Metallic"]
    out["roughness"], out["metallic"] = rough.default_value, metal.default_value
    (rough_image, rough_channel), (metal_image, metal_channel) = _channel(rough), _channel(metal)
    for socket, image, name in ((rough, rough_image, "roughness"), (metal, metal_image, "metallic")):
        if socket.links and not image:
            left.append(name)
        elif image:
            out[name] = 1.0
    if rough_image or metal_image:
        # glTF keeps roughness in green and metallic in blue.
        is_packed = (rough_image is None or rough_channel == 1) and (
            metal_image is None or metal_channel == 2)
        both = {i for i in (rough_image, metal_image) if i}
        image = rough_image or metal_image
        if is_packed and len(both) == 1 and rough_image and metal_image:
            add("metallic_roughness", image)
        else:
            _pack(add, image, (rough_image, rough_channel), (metal_image, metal_channel), warn)

    source, _ = _source(node.inputs["Normal"])
    if source and source.bl_idname == "ShaderNodeNormalMap" and source.space == "TANGENT":
        image = _image(_source(source.inputs["Color"])[0])
        if image:
            add("normal", image)
            out["normal_scale"] = source.inputs["Strength"].default_value
        else:
            left.append("normal")
    elif source:
        left.append("normal")
    occlusion = _occlusion(material.node_tree)
    if occlusion and occlusion.links:
        image, _ = _channel(occlusion)
        if image:
            add("occlusion", image)
    if left:
        warn(f"material {material.name}: nodes that make {', '.join(left)} stay in Blender")
    for socket, name in (("Coat Weight", "coat"), ("Transmission Weight", "transmission")):
        socket = node.inputs.get(socket)
        if socket and (socket.links or socket.default_value > 0):
            warn(f"material {material.name}: Aether has no {name}")
    return out


def _pack(add, image, rough, metal, warn):
    """Puts roughness and metallic from different images into one."""
    sizes = {tuple(i.size) for i, _ in (rough, metal) if i}
    if len(sizes) != 1 or not all(sizes.copy().pop()):
        warn(f"image {image.name}: roughness and metallic need images of the same size")
        return
    width, height = sizes.pop()
    if max(width, height) > pictures.LARGEST:
        warn(f"image {image.name}: it is larger than {pictures.LARGEST} pixels")
        return
    pixels = np.full((height, width, 3), 255, np.uint8)
    for (source, channel), target in ((rough, 1), (metal, 2)):
        if source:
            pixels[:, :, target] = pictures.pixels_of(source)[:, :, channel or 0]
    add("metallic_roughness", image, pictures.png(pixels))


def _is_close(a, b):
    a, b = (v if isinstance(v, list) else [v] for v in (a, b))
    return all(abs(x - y) < 1e-5 for x, y in zip(a, b))


def write(material, new, images, warn):
    """Changes only what is different, so that all other nodes stay as they are."""
    if not material.use_nodes:
        material.use_nodes = True
    own = Images()
    old = read(material, own, lambda text: None)
    node = principled(material)
    if not node:
        if any(n.bl_idname == "ShaderNodeOutputMaterial" and n.inputs["Surface"].links
               for n in material.node_tree.nodes):
            warn(f"material {material.name}: its nodes are not the usual ones, so it was left alone")
            return
        tree = material.node_tree
        node = tree.nodes.new("ShaderNodeBsdfPrincipled")
        output = next((n for n in tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"), None)
        output = output or tree.nodes.new("ShaderNodeOutputMaterial")
        output.location = (300, 0)
        tree.links.new(node.outputs[0], output.inputs["Surface"])
        old = read(material, own, lambda text: None)
    tree = material.node_tree

    def data(source, table, kind):
        number = source["textures"].get(kind)
        return None if number is None else table.data(number)

    changed = {k for k in VALUES if not _is_close(old[k], new[k])}
    textures = {
        k for k in ("base_color", "metallic_roughness", "normal", "occlusion", "emissive")
        if data(old, own, k) != data(new, images, k)
    }

    def texture(kind, place):
        content = data(new, images, kind)
        if content is None:
            return None
        node = tree.nodes.new("ShaderNodeTexImage")
        name = images.list[new["textures"][kind]]["name"]
        node.image = pictures.load(name, content, kind in {"base_color", "emissive"})
        node.location = place
        return node

    def colour(kind, socket, place):
        if kind not in changed and kind not in textures:
            return
        value = (*new[kind], 1.0)
        source, _ = _source(socket)
        if kind in textures:
            for link in list(socket.links):
                tree.links.remove(link)
            source = texture(kind, place)
        elif source and not _image(source):
            # A factor of an image, which has a node of its own already.
            if source.bl_idname == "ShaderNodeMix":
                next(i for i in source.inputs if i.identifier == "B_Color").default_value = value
                return
            source = None
        if source and not _is_close(list(value[:3]), [1.0, 1.0, 1.0]):
            mix = tree.nodes.new("ShaderNodeMix")
            mix.data_type, mix.blend_type = "RGBA", "MULTIPLY"
            mix.location = (place[0] + 280, place[1])
            by = {i.identifier: i for i in mix.inputs}
            by["Factor_Float"].default_value = 1.0
            by["B_Color"].default_value = value
            tree.links.new(source.outputs["Color"], by["A_Color"])
            result = next(o for o in mix.outputs if o.identifier == "Result_Color")
            tree.links.new(result, socket)
        elif source:
            tree.links.new(source.outputs["Color"], socket)
        else:
            socket.default_value = value

    colour("base_color", node.inputs["Base Color"], (-620, 300))
    colour("emissive", node.inputs["Emission Color"], (-620, -300))
    if "emissive_strength" in changed or "emissive" in changed or "emissive" in textures:
        node.inputs["Emission Strength"].default_value = new["emissive_strength"]

    rough, metal = node.inputs["Roughness"], node.inputs["Metallic"]
    if "metallic_roughness" in textures:
        for socket in (rough, metal):
            for link in list(socket.links):
                tree.links.remove(link)
        source = texture("metallic_roughness", (-620, 0))
        if source:
            split = tree.nodes.new("ShaderNodeSeparateColor")
            split.location = (-280, 0)
            tree.links.new(source.outputs["Color"], split.inputs[0])
            tree.links.new(split.outputs[1], rough)
            tree.links.new(split.outputs[2], metal)
            if new["roughness"] != 1 or new["metallic"] != 1:
                warn(f"material {material.name}: factors of its roughness map were left out")
    for name, socket in (("roughness", rough), ("metallic", metal)):
        if name in changed or "metallic_roughness" in textures:
            socket.default_value = new[name]

    if "normal" in textures:
        for link in list(node.inputs["Normal"].links):
            tree.links.remove(link)
        source = texture("normal", (-620, -600))
        if source:
            bump = tree.nodes.new("ShaderNodeNormalMap")
            bump.location = (-280, -600)
            tree.links.new(source.outputs["Color"], bump.inputs["Color"])
            tree.links.new(bump.outputs["Normal"], node.inputs["Normal"])
    if "normal" in new["textures"] and ("normal" in textures or "normal_scale" in changed):
        source, _ = _source(node.inputs["Normal"])
        if source and "Strength" in source.inputs:
            source.inputs["Strength"].default_value = new["normal_scale"]

    if "occlusion" in textures:
        socket = _occlusion(tree)
        if socket is None and "occlusion" in new["textures"]:
            group = bpy.data.node_groups.get(GLTF_GROUP)
            if not group:
                group = bpy.data.node_groups.new(GLTF_GROUP, "ShaderNodeTree")
                group.interface.new_socket("Occlusion", in_out="INPUT", socket_type="NodeSocketFloat")
            holder = tree.nodes.new("ShaderNodeGroup")
            holder.node_tree, holder.location = group, (300, -300)
            socket = holder.inputs["Occlusion"]
        if socket:
            for link in list(socket.links):
                tree.links.remove(link)
            source = texture("occlusion", (-620, -900))
            if source:
                split = tree.nodes.new("ShaderNodeSeparateColor")
                split.location = (-280, -900)
                tree.links.new(source.outputs["Color"], split.inputs[0])
                tree.links.new(split.outputs[0], socket)
