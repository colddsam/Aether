# SPDX-License-Identifier: GPL-3.0-or-later
"""Coordinates and lists. Blender's Z is up and Aether's Y is."""

import base64

import numpy as np
from mathutils import Matrix, Quaternion, Vector

TO_AETHER = Matrix(((1, 0, 0, 0), (0, 0, 1, 0), (0, -1, 0, 0), (0, 0, 0, 1)))
TO_BLENDER = TO_AETHER.transposed()
TURN = TO_AETHER.to_quaternion()
BACK = TURN.conjugated()
STILL = Quaternion()


def position(v):
    return [v[0], v[2], -v[1]]


def rotation(q):
    return [q.x, q.z, -q.y, q.w]


def scale(v):
    return [v[0], v[2], v[1]]


def from_position(v):
    return Vector((v[0], -v[2], v[1]))


def from_rotation(q):
    return Quaternion((q[3], q[0], -q[2], q[1]))


def from_scale(v):
    return Vector((v[0], v[2], v[1]))


def is_lamp(ob):
    """Lights and cameras look along -Z of their own in both programs. So their axes stay as they
    are, while those of everything else are turned to have Y up."""
    return bool(ob) and ob.type in {"LIGHT", "CAMERA"}


def transform(place, turn, size, lamp=False, below=False):
    """`lamp` says whether it is the place of a light or camera, and `below` whether it is seen
    from one."""
    if not lamp and not below:
        return {"translation": position(place), "rotation": rotation(turn), "scale": scale(size)}
    turn = (STILL if below else TURN) @ turn @ (STILL if lamp else BACK)
    return {
        "translation": list(place) if below else position(place),
        "rotation": [turn.x, turn.y, turn.z, turn.w],
        "scale": list(size) if lamp else scale(size),
    }


def transform_of(matrix, lamp=False, below=False):
    return transform(*matrix.decompose(), lamp, below)


def parts_of(t, lamp=False, below=False):
    """Location, rotation and scale in Blender."""
    place, turn, size = t["translation"], t["rotation"], t["scale"]
    if not lamp and not below:
        return from_position(place), from_rotation(turn), from_scale(size)
    turn = Quaternion((turn[3], *turn[:3]))
    turn = (STILL if below else BACK) @ turn @ (STILL if lamp else TURN)
    return (Vector(place) if below else from_position(place), turn,
            Vector(size) if lamp else from_scale(size))


def matrix_of(t, lamp=False, below=False):
    return Matrix.LocRotScale(*parts_of(t, lamp, below))


def is_same(a, b, tolerance=1e-5):
    """Whether two transforms mean the same."""
    close = all(
        abs(x - y) <= tolerance for k in ("translation", "scale") for x, y in zip(a[k], b[k])
    )
    turn = abs(sum(x * y for x, y in zip(a["rotation"], b["rotation"])))
    return close and turn > 1 - tolerance * tolerance


def columns(matrix):
    """Twelve numbers: three columns and a translation, in Aether's coordinates."""
    m = TO_AETHER @ matrix @ TO_BLENDER
    return [m[row][column] for column in range(4) for row in range(3)]


def points(array):
    """Many positions at once."""
    return array.reshape(-1, 3)[:, (0, 2, 1)] * np.array((1, 1, -1), array.dtype)


def from_points(array):
    return array.reshape(-1, 3)[:, (0, 2, 1)] * np.array((1, -1, 1), array.dtype)


def pack(values, kind):
    array = np.asarray(values, dtype=kind).ravel()
    return base64.b64encode(array.tobytes()).decode("ascii")


def floats(values):
    return pack(np.nan_to_num(np.asarray(values, dtype="<f4")), "<f4")


def numbers(values):
    return pack(values, "<u4")


def unpack(text, kind):
    if isinstance(text, list):
        return np.array(text, dtype=kind)
    return np.frombuffer(base64.b64decode(text or ""), dtype=kind)


def from_floats(text):
    return unpack(text, "<f4")


def from_numbers(text):
    return unpack(text, "<u4")
