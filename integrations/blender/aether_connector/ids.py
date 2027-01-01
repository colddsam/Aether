# SPDX-License-Identifier: GPL-3.0-or-later
"""Names that stay the same when a thing is renamed. They are saved in the .blend file."""

import hashlib
import uuid

import bpy

KEY = "aether_id"
FILE_KEY = "aether_file"
# Things with this property are not shared, such as copies for comparison.
SKIP_KEY = "aether_skip"

# By the number that a thing keeps during a session. Undo may take a property away again, and a
# thing with a new ID would look like another one.
_known = {}


def forget():
    _known.clear()


def new():
    return uuid.uuid4().hex


def _key(thing):
    return thing.session_uid


def of(thing):
    """The ID of something, or None if it has none yet."""
    if thing.library:
        text = f"{thing.library.filepath}\n{type(thing).__name__}\n{thing.name}"
        return "library-" + hashlib.sha256(text.encode()).hexdigest()[:32]
    return thing.get(KEY)


def give(thing, value):
    thing[KEY] = value
    _known[_key(thing)] = value


def ensure(things):
    """Gives every thing an ID of its own. Copies in Blender copy the ID, too."""
    owners = {}
    for thing in things:
        if thing.library:
            continue
        known = _known.get(_key(thing))
        if known and thing.get(KEY) != known:
            thing[KEY] = known
        value = thing.get(KEY)
        if isinstance(value, str) and 0 < len(value) <= 100:
            owners.setdefault(value, []).append(thing)
        else:
            give(thing, new())
    for value, same in owners.items():
        # The original is the one that had it before, or else the one with the plainest name.
        same.sort(key=lambda t: (_known.get(_key(t)) != value, len(t.name), t.name))
        give(same[0], value)
        for copy in same[1:]:
            give(copy, new())


def of_file(scene):
    """The ID of a scene. Each scene of a file is linked on its own."""
    value = scene.get(FILE_KEY)
    others = [s for s in bpy.data.scenes if s != scene and s.get(FILE_KEY) == value]
    is_copy = any(len(s.name) < len(scene.name) for s in others)
    if not isinstance(value, str) or not value or is_copy:
        value = scene[FILE_KEY] = new()
    return value


def find(things, value):
    return next((t for t in things if of(t) == value), None)
