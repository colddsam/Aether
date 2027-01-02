"""Exchanges levels with the Aether engine through a folder of the project."""

import os
import time

from . import bring, engine, files, merge, parts

FROM_AETHER = "from-aether"
TO_AETHER = "to-aether"
ENTRIES = [
    ("fetch", "Import from Aether", "Imports all new and changed .glb files in the exchange folder. "
     "Keeps what you changed in Unreal"),
    ("watch", "Import by itself, on or off", "Imports files as soon as Aether has written them"),
    ("conflicts", "Show conflicts", "Lists what was changed on both sides, and selects it"),
    ("keep", "Keep Unreal's version", "Settles the conflicts of the selected actors, or all if "
     "nothing is selected"),
    ("take", "Take Aether's version", "Settles the conflicts of the selected actors, or all if "
     "nothing is selected"),
    ("replace", "Replace everything with Aether's version", "Imports all files again and overwrites "
     "what you changed in Unreal"),
    ("clean_up", "Clean up old versions", "Deletes the versions of assets that newer imports have "
     "replaced. They are kept for undo"),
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


def _report(name, result):
    text = f"{result.new} new, {result.changed} changed, {result.deleted} deleted"
    engine.say(f"Aether: {name}: {text}")
    for warning in result.warnings:
        engine.say(f"Aether: {name}: {warning}", is_bad=True)
    if result.old:
        engine.say(f"Aether: {name}: {result.old} older versions of assets are kept for undo. Clean up "
                   "old versions deletes them")
    for conflict in result.conflicts:
        engine.say(f"Aether: {name}: changed on both sides, so Unreal's stays: {conflict}", is_bad=True)


def _take(paths, choices=None):
    for path in paths:
        name = files.stem(path)
        try:
            files.check_glb(path)
            result = bring.bring(path, choices)
        except (engine.Problem, files.Problem, OSError) as problem:
            # One bad file must not keep the others out.
            engine.say(f"Aether: {name}: {problem}", is_bad=True)
            continue
        _report(name, result)


def _fetch():
    changed = _watch.changed()
    # What could not be changed before, because it was not loaded.
    changed += [path for path in bring.ready() if path not in changed]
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
    chosen = engine.chosen_actors(only_selected)
    joints, tools, left = parts.to_aether(chosen)
    shown = [actor for actor in chosen if actor not in tools]
    away, levels = (0, []) if only_selected else engine.missing()
    with files.new_files(target) as new:
        name, warnings = engine.export_level(new, shown, only_selected or bool(tools))
        files.check_glb(os.path.join(new, name + ".glb"))
        actors = files.actor_list([engine.describe(actor) for actor in shown], joints, not (away or levels))
        files.write_json(os.path.join(new, name + ".actors.json"), actors)
        # The list first, since Aether looks at it when the other file changes.
        for end in (".actors.json", ".glb"):
            os.replace(os.path.join(new, name + end), os.path.join(target, name + end))
    stay = ([f"{left} joints"] if left else []) + engine.staying(shown)
    if stay:
        warnings.append("these stay in Unreal: " + ", ".join(stay))
    if away:
        warnings.append(f"{away} actors are not loaded, so they are not in the file. Aether keeps what it has of them")
    if levels:
        warnings.append("these levels are not loaded, so they are not in the file: " + ", ".join(levels))
    for warning in warnings:
        engine.say(f"Aether: {warning}", is_bad=True)
    engine.say(f"Aether: wrote {os.path.join(target, name + '.glb')}")


def _show_conflicts():
    found, ids = bring.conflicts(), {}
    for name, _, id, field in found:
        ids.setdefault(name, set()).add(id)
        engine.say(f"Aether: {name}: {bring.describe(bring.label(name, id), field)}")
    engine.select(ids)
    engine.say(f"Aether: {len(found)} conflicts" if found else "Aether: no conflicts")


def _choose(side):
    found = bring.conflicts()
    if not found:
        engine.say("Aether: no conflicts")
        return
    chosen = bring.of_selection(found) if engine.has_selection() else found
    if not chosen:
        engine.say("Aether: the selected actors have no conflicts")
        return
    if side == merge.TAKE and not engine.has_selection() and not engine.ask(
            "Aether", f"Give up Unreal's version of all {len(found)} conflicts?"):
        return
    for name, result in bring.choose(chosen, side).items():
        _report(name, result)


def _replace_all():
    paths = files.Watch(folder(FROM_AETHER), ".glb").changed()
    if paths and engine.ask("Aether", "Import all files again, and give up everything that was changed "
                            "in Unreal on what came from Aether?"):
        _take(paths, bring.TakeAll())


def _clean_up():
    count = bring.count_old()
    if not count:
        engine.say("Aether: there are no older versions of assets")
    elif engine.ask("Aether", f"Delete {count} older versions of assets? What still uses them gets the newest "
                    "ones. This cannot be undone, and imports before it cannot be undone afterwards"):
        done, warnings = bring.clean_up()
        for warning in warnings:
            engine.say(f"Aether: {warning}", is_bad=True)
        engine.say(f"Aether: deleted {done} older versions of assets")


def _datasmith_files():
    found = files.Watch(folder(FROM_AETHER), ".udatasmith").changed()
    if not found:
        engine.say(f"Aether: no .udatasmith files in {folder(FROM_AETHER)}")
    for path in found:
        count = engine.import_datasmith(path, files.stem(path))
        engine.say(f"Aether: {files.stem(path)}: {count} actors. Datasmith is for things that do not move: "
                   "characters, clips and physics come with the .glb files of Aether")


ACTIONS = {
    "fetch": _fetch,
    "watch": _toggle,
    "conflicts": _show_conflicts,
    "keep": lambda: _choose(merge.KEEP),
    "take": lambda: _choose(merge.TAKE),
    "replace": _replace_all,
    "clean_up": _clean_up,
    "send": lambda: _send_level(False),
    "send_selected": lambda: _send_level(True),
    "datasmith": _datasmith_files,
    "open": lambda: engine.show_folder(folder(FROM_AETHER)),
}
