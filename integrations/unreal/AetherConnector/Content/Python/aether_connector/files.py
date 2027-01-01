"""Files of the exchange folder. Knows nothing of Unreal."""

import contextlib
import json
import os
import shutil
import struct
import tempfile

LIST_FORMAT = 1


class Problem(Exception):
    """Something the user has to know, in words for them."""


def stem(path):
    return os.path.splitext(os.path.basename(path))[0]


def check_glb(path):
    """Refuses files that are damaged or not complete yet."""
    size = os.path.getsize(path)
    with open(path, "rb") as file:
        head = file.read(12)
    if len(head) < 12 or head[:4] != b"glTF":
        raise Problem("this is no .glb file")
    version, length = struct.unpack("<II", head[4:])
    if version != 2 or length != size:
        raise Problem("the file is damaged, or not complete yet")


def write_json(path, value):
    with open(path, "w", encoding="utf-8", newline="\n") as file:
        json.dump(value, file, ensure_ascii=False, indent=1)


def actor_list(actors):
    """What Aether has to know about actors beyond the .glb file. `actors` are dictionaries with
    id, name and label, and for those that fall also simulates and mass."""
    seen, out = set(), []
    for actor in actors:
        # Copies of old levels can have the same IDs twice. Aether refuses that.
        if not actor["id"] or actor["id"] in seen:
            continue
        seen.add(actor["id"])
        one = {key: actor[key] for key in ("id", "name", "label")}
        if actor.get("simulates"):
            one["simulates"] = True
            if actor.get("mass"):
                one["mass"] = actor["mass"]
        out.append(one)
    return {"format": LIST_FORMAT, "actors": out}


@contextlib.contextmanager
def new_files(target):
    """A folder beside `target` for files that are not ready yet."""
    path = tempfile.mkdtemp(prefix=".new-", dir=os.path.dirname(target))
    try:
        yield path
    finally:
        shutil.rmtree(path, ignore_errors=True)


class Watch:
    """Tells which files of a folder are new or changed."""

    PAUSE = 1.0

    def __init__(self, folder, end):
        self.folder, self.end = folder, end
        self.done, self.last, self.next = {}, {}, 0.0

    def _now(self):
        out = {}
        for entry in os.scandir(self.folder):
            if entry.name.lower().endswith(self.end) and entry.is_file():
                state = entry.stat()
                out[entry.path] = (state.st_mtime_ns, state.st_size)
        return out

    def _take(self, paths, now):
        for path in paths:
            self.done[path] = now[path]
        return sorted(paths)

    def changed(self):
        """All files that were not returned yet as they are now."""
        now = self._now()
        return self._take([p for p in now if self.done.get(p) != now[p]], now)

    def settled(self, time):
        """The same, but looks once a second only, and waits until a file no longer grows."""
        if time < self.next:
            return []
        self.next = time + self.PAUSE
        now, last = self._now(), self.last
        self.last = now
        return self._take([p for p in now if self.done.get(p) != now[p] and last.get(p) == now[p]], now)
