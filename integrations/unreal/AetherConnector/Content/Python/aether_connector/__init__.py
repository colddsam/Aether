"""Exchanges levels with the Aether engine through a folder of the project."""

import os
import time

from . import engine, files

FROM_AETHER = "from-aether"
TO_AETHER = "to-aether"
ENTRIES = [
    ("fetch", "Import from Aether", "Imports all new and changed .glb files in the exchange folder. "
     "Replaces what was imported from the same file before"),
    ("watch", "Import by itself, on or off", "Imports files as soon as Aether has written them"),
    ("send", "Send the level to Aether", "Writes the whole level as a .glb file"),
    ("send_selected", "Send the selection to Aether", "Writes the selected actors as a .glb file"),
    ("datasmith", "Import Datasmith files", "Imports .udatasmith files in the exchange folder with "
     "Unreal's own importer"),
    ("open", "Open the exchange folder", "Shows the folder that Aether exports to"),
]

_watch = None
_ticking = None


def folder(name):
    path = os.path.join(engine.saved_folder(), "Aether", name)
    os.makedirs(path, exist_ok=True)
    return path


def start():
    global _watch
    _watch = files.Watch(folder(FROM_AETHER), ".glb")
    engine.add_menu(ENTRIES)


def run(name):
    """What the entries of the menu do."""
    try:
        ACTIONS[name]()
    except (engine.Problem, files.Problem, OSError) as problem:
        engine.say(f"Aether: {problem}", is_bad=True)


def _take(paths):
    for path in paths:
        name = files.stem(path)
        try:
            files.check_glb(path)
            count, replaced = engine.import_glb(path, name)
        except (engine.Problem, files.Problem, OSError) as problem:
            # One bad file must not keep the others out.
            engine.say(f"Aether: {name}: {problem}", is_bad=True)
            continue
        text = f", in place of {replaced} from before" if replaced else ""
        engine.say(f"Aether: {name}: {count} actors{text}")


def _fetch():
    changed = _watch.changed()
    if not changed:
        engine.say(f"Aether: nothing new in {folder(FROM_AETHER)}")
    _take(changed)


def _watch_tick(_seconds):
    try:
        _take(_watch.settled(time.monotonic()))
    except Exception as problem:  # It would come back with every frame.
        _watch_stop()
        engine.say(f"Aether: no longer importing by itself: {problem}", is_bad=True)


def _watch_stop():
    global _ticking
    engine.stop_ticking(_ticking)
    _ticking = None


def _toggle():
    global _ticking
    if _ticking is not None:
        _watch_stop()
        engine.say("Aether: no longer importing by itself")
        return
    _ticking = engine.start_ticking(_watch_tick)
    engine.say(f"Aether: importing by itself from {folder(FROM_AETHER)}")


def _send_level(only_selected):
    target = folder(TO_AETHER)
    with files.new_files(target) as new:
        name, actors, warnings = engine.export_level(new, only_selected)
        files.check_glb(os.path.join(new, name + ".glb"))
        files.write_json(os.path.join(new, name + ".actors.json"), files.actor_list(actors))
        # The list first, since Aether looks at it when the other file changes.
        for end in (".actors.json", ".glb"):
            os.replace(os.path.join(new, name + end), os.path.join(target, name + end))
    for warning in warnings:
        engine.say(f"Aether: {warning}", is_bad=True)
    engine.say(f"Aether: wrote {os.path.join(target, name + '.glb')}")


def _datasmith_files():
    found = files.Watch(folder(FROM_AETHER), ".udatasmith").changed()
    if not found:
        engine.say(f"Aether: no .udatasmith files in {folder(FROM_AETHER)}")
    for path in found:
        count = engine.import_datasmith(path, files.stem(path))
        engine.say(f"Aether: {files.stem(path)}: {count} actors")


ACTIONS = {
    "fetch": _fetch,
    "watch": _toggle,
    "send": lambda: _send_level(False),
    "send_selected": lambda: _send_level(True),
    "datasmith": _datasmith_files,
    "open": lambda: engine.show_folder(folder(FROM_AETHER)),
}
