"""Files of the exchange folder. Knows nothing of Unreal."""

import base64
import contextlib
import hashlib
import json
import os
import shutil
import struct
import tempfile

LIST_FORMAT = 2
NOTES_FORMAT = 1
STATE_FORMAT = 1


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
    """A file that is there already stays whole if something goes wrong."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + ".new", "w", encoding="utf-8", newline="\n") as file:
        json.dump(value, file, ensure_ascii=False, indent=1)
    os.replace(path + ".new", path)


def _read_json(path, newest, what):
    if not os.path.isfile(path):
        return None
    try:
        with open(path, encoding="utf-8") as file:
            out = json.load(file)
        number = out["format"]
    except (ValueError, KeyError, TypeError) as error:
        raise Problem(f"{what} {path} cannot be read ({error})") from error
    if number != newest:
        raise Problem(f"{what} {path} has format {number}, and this plugin knows {newest}. Use the "
                      "same version of Aether and the plugin")
    return out


def checksum(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()[:32]


def read_notes(path):
    """What Aether wrote beside a .glb file, or None. Other programs write no such file."""
    notes = _read_json(os.path.splitext(path)[0] + ".aether.json", NOTES_FORMAT, "the file")
    if notes is None:
        return None
    try:
        ids = [thing["id"] for thing in notes["things"]]
        nodes = [thing["node"] for thing in notes["things"]]
        is_good = len(set(ids)) == len(ids) and len(set(nodes)) == len(nodes) and "others" in notes
        is_good &= all(asset["id"] and asset["sum"] for asset in notes["assets"].values())
        for thing in notes["things"]:
            thing["label"], thing["visible"]
            is_good &= thing.get("script") is None or thing["script"] < len(notes["scripts"])
            sound = (thing.get("audio_source") or {"sound": {}})["sound"]
            is_good &= max(sound.get("sound") or 0, sound.get("rendered") or 0) <= len(notes["sounds"])
        for sound in notes["sounds"]:
            sound_data(sound)
    except (KeyError, TypeError, AttributeError, ValueError) as error:
        raise Problem(f"the notes beside it are damaged ({error})") from error
    if not is_good:
        raise Problem("the notes beside it are damaged")
    return notes


def family(stem, notes):
    """Files of one family are versions of each other. Agents never replace files, so `Town 2` is
    the next version of `Town`. Any other name that somebody chose stands for itself."""
    name = notes["name"] if notes else stem
    return name if stem.startswith(name + " ") and stem[len(name) + 1:].isdigit() else stem


def sound_data(sound):
    data = base64.b64decode(sound["file"], validate=True)
    for start, end in ((b"RIFF", ".wav"), (b"OggS", ".ogg")):
        if data.startswith(start):
            return data, end
    raise ValueError("a sound is neither .wav nor .ogg")


def sound_name(sound):
    """A name for Unreal that says what is inside."""
    clean = "".join(c if c.isascii() and c.isalnum() else "_" for c in sound["name"])[:40]
    return f"S_{clean}_{hashlib.sha256(sound['file'].encode()).hexdigest()[:10]}"


def read_state(path):
    """What both sides agreed on at the last import."""
    usual = {"format": STATE_FORMAT, "file": "", "assets": {}, "paths": {}, "levels": {},
             # Older versions of assets, which undo needs: {path: [ID, checksum]}.
             "old": {}, "version": 1}
    return _read_json(path, STATE_FORMAT, "the record of imports") or usual


def states(folder):
    names = sorted(os.listdir(folder)) if os.path.isdir(folder) else []
    return [os.path.join(folder, name) for name in names if name.endswith(".json")]


def actor_list(actors, joints=None, is_whole=True):
    """What Aether has to know about actors beyond the .glb file. `actors` are dictionaries with
    id, name and label, and for those that fall also simulates and mass. `joints` go by ID. If not
    all of the level was loaded, missing actors do not count as deleted."""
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
        if joints and actor["id"] in joints:
            one["joint"] = joints[actor["id"]]
        out.append(one)
    return {"format": LIST_FORMAT, "whole": is_whole, "actors": out}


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
