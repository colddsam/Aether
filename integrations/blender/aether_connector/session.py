# SPDX-License-Identifier: GPL-3.0-or-later
"""Exchanges with Aether, by button and live.

An exchange is a generator: it yields questions for the editor and goes on with the answers. So
the same code runs with a worker thread and, in tests, without one."""

import time
import urllib.parse

import bpy
from bpy.app.handlers import persistent

from . import client, convert, ids, reader, writer

QUIET = 0.3
STEP = 0.1
NEWS = 0.5
RETRY = 2.0
CALM_MODES = {"OBJECT", "POSE"}


class State:
    def __init__(self):
        self.cache = reader.Cache()
        self.worker = None
        self.job = None
        self.done = None
        self.is_live = False
        self.is_connected = False
        self.message = ""
        self.is_error = False
        self.warnings = []
        self.conflicts = []
        # IDs of objects that may have another mesh, or None for all of them.
        self.dirty = None
        self.changed_at = 0.0
        self.has_changes = False
        self.edits = 0
        self.next_news = 0.0
        self.serial = None
        self.is_applying = False


state = State()


def say(text, is_error=False):
    state.message, state.is_error = text, is_error
    manager = bpy.context.window_manager
    for window in manager.windows if manager else ():
        for area in window.screen.areas:
            if area.type == "VIEW_3D":
                area.tag_redraw()


def _empty(index):
    return {"format": reader.FORMAT, "file": {"id": index.file}}


def _take_dirty(everything):
    dirty = None if everything else state.dirty
    state.dirty, state.has_changes = set(), False
    return dirty


def send(choices=None, everything=True):
    """Hands the scene to Aether. Returns what happened there."""
    context = bpy.context
    index = reader.Index(context.scene)
    known = yield "known", _empty(index)
    dirty = _take_dirty(everything)
    try:
        # Something may have been deleted while waiting.
        index = reader.Index(context.scene)
        package = _quietly(reader.read, context, state.cache, known, index, dirty)
        if choices:
            package["choices"] = choices
        report = yield "push", package
    except BaseException:
        # What was not sent is still to be sent.
        state.dirty, state.has_changes = None, True
        raise
    known = yield "known", _empty(index)
    reader.remember(state.cache, package, known, report["conflicts"])
    state.warnings, state.conflicts = report["warnings"], report["conflicts"]
    return report


def fetch(wanted="shared", everything=True):
    """Takes over what changed in Aether. Returns how many things that were."""
    context = bpy.context
    index = reader.Index(context.scene)
    known = yield "known", _empty(index)
    for _ in range(5):
        edits = state.edits
        index = reader.Index(context.scene)
        # Here nothing is sent, so what is dirty stays so.
        dirty = None if everything or state.dirty is None else set(state.dirty)
        package = _quietly(reader.read, context, state.cache, known, index, dirty)
        if wanted != "shared":
            package["wanted"] = wanted
        answer = yield "pull", package
        if edits == state.edits:
            break
    else:
        raise client.Failure("The scene keeps changing. Try again when it is still.")
    news, warnings = answer["package"], []
    count = sum(len(news[k]) for k in ("collections", "materials", "rigs", "objects", "removed"))
    state.conflicts = answer["conflicts"]
    if not count:
        return 0
    index = reader.Index(context.scene)

    def warn(text):
        if text not in warnings:
            warnings.append(text)

    _quietly(writer.apply, context, index, news, warn)
    # What arrived is read again, because Blender may have changed names and numbers.
    keys = set(news["receipts"])
    changed = {o["id"] for o in news["objects"]}
    index = reader.Index(context.scene)
    back = _quietly(reader.read, context, state.cache, known, index, changed, keys, True)
    back["receipts"] = news["receipts"]
    yield "confirm", back
    known = yield "known", _empty(index)
    reader.remember(state.cache, back, known)
    state.warnings = news["warnings"] + warnings
    if any("driven" in o["fields"] for o in news["objects"]):
        # Another program moves it from now on, so its clips are others.
        yield from send(everything=False)
        state.warnings = warnings + state.warnings
    elif any(convert.is_lamp(index.objects.get(r["object"])) for r in news["rigs"]):
        # New keys can also change where a light is at the start, which Aether has to know.
        state.has_changes, state.changed_at = True, time.monotonic()
    return count


def resolve(key, side):
    """Decides about something that both sides changed."""
    keys = [key] if key else sorted({c["id"] for c in state.conflicts})
    report = yield from send({k: side for k in keys})
    if side == "aether":
        yield from fetch()
    return report


def lead(context, ob, aether, warn):
    """Lets one of both programs move an object, and passes that on with the next exchange."""
    done = _quietly(writer.lead, context, ob, aether, warn)
    if done:
        state.edits += 1
        state.has_changes, state.changed_at = True, time.monotonic()
    return done


def _quietly(work, *arguments):
    """Runs something that changes the scene without taking that for an edit of the user."""
    state.is_applying = True
    try:
        result = work(*arguments)
        bpy.context.view_layer.update()
        return result
    finally:
        state.is_applying = False


def run(job):
    """Runs an exchange to its end while Blender waits."""
    answer = None
    try:
        while True:
            question = job.send(answer)
            try:
                answer = client.ask(*question)
            except client.Failure as failure:
                question = job.throw(failure)
                answer = client.ask(*question)
    except StopIteration as end:
        return end.value


def start(job, done=None):
    """Runs an exchange while Blender goes on. `done` gets the result."""
    if state.job:
        raise client.Failure("The last exchange is still running.")
    if not state.worker:
        state.worker = client.Worker()
    state.job, state.done = job, done
    _advance(None, None)
    if not bpy.app.timers.is_registered(_tick):
        bpy.app.timers.register(_tick, first_interval=STEP)


def _advance(answer, failure):
    try:
        question = state.job.throw(failure) if failure else state.job.send(answer)
    except StopIteration as end:
        done, state.job, state.done = state.done, None, None
        state.is_connected = True
        if done:
            done(end.value)
    except client.Failure as problem:
        state.job, state.done = None, None
        state.is_connected = False
        state.next_news = time.monotonic() + RETRY
        say(str(problem), True)
    except Exception as problem:
        state.job, state.done = None, None
        say(f"{type(problem).__name__}: {problem}", True)
        # A live link must not fail again and again.
        state.is_live = False
        import traceback
        traceback.print_exc()
    else:
        state.worker.ask(*question)


def _news():
    query = urllib.parse.urlencode({
        "file": ids.of_file(bpy.context.scene), "app": f"Blender {bpy.app.version_string}"})
    return (yield f"news?{query}", None)


def describe(report):
    parts = [f"{report[k]} {k}" for k in ("added", "changed", "removed") if report[k]]
    if report["conflicts"]:
        parts.append(f"{len(report['conflicts'])} changed on both sides")
    return "Aether: " + (", ".join(parts) or "nothing new")


def _heard(news):
    """Fetches what is new, but each state of the scene only once."""
    if news["busy"] or not news["changes"] or news["serial"] == state.serial:
        if state.is_error:
            say("Live")
        return
    state.serial = news["serial"]
    start(fetch(everything=False), _fetched_live)


def _fetched_live(count):
    if count:
        bpy.ops.ed.undo_push(message="Update from Aether")
        say(f"From Aether: {count} things")


def next_step():
    """What the live link should do now, or None."""
    now = time.monotonic()
    screen = bpy.context.screen
    if bpy.context.mode not in CALM_MODES or (screen and screen.is_animation_playing):
        return None
    if state.has_changes and state.is_connected:
        if now - state.changed_at < QUIET:
            return None
        return send(everything=False), lambda report: say(describe(report))
    if now >= state.next_news:
        state.next_news = now + NEWS
        return _news(), _heard
    return None


def _tick():
    """Called by Blender on its main thread."""
    if state.worker:
        while not state.worker.answers.empty():
            answer, failure = state.worker.answers.get()
            if state.job:
                _advance(answer, failure)
    if state.is_live and not state.job:
        step = next_step()
        if step:
            start(*step)
    return STEP if state.job or state.is_live else None


def go_live():
    state.is_live = True
    state.dirty, state.has_changes, state.serial = None, True, None
    state.changed_at, state.next_news, state.is_connected = 0.0, 0.0, True
    say("Connecting")
    if not bpy.app.timers.is_registered(_tick):
        bpy.app.timers.register(_tick, first_interval=STEP)


def stop_live():
    state.is_live = False
    say("Live link is off")


def stop():
    """Ends everything when the add-on is switched off."""
    state.is_live = False
    if bpy.app.timers.is_registered(_tick):
        bpy.app.timers.unregister(_tick)
    if state.worker:
        state.worker.stop()
    state.__init__()


@persistent
def on_edit(scene, depsgraph):
    if state.is_applying or scene != bpy.context.scene:
        return
    state.edits += 1
    state.has_changes, state.changed_at = True, time.monotonic()
    if state.dirty is None:
        return
    data = set()
    for update in depsgraph.updates:
        thing = update.id.original
        if isinstance(thing, bpy.types.Object):
            # The place matters, too: weights are measured from the armature.
            state.dirty.add(thing.get(ids.KEY))
            if thing.type == "ARMATURE":
                data.add(thing.data)
        elif isinstance(thing, (bpy.types.Mesh, bpy.types.Curve, bpy.types.MetaBall,
                                bpy.types.Key, bpy.types.Armature)):
            data.add(getattr(thing, "user", thing) if isinstance(thing, bpy.types.Key) else thing)
        elif isinstance(thing, bpy.types.NodeTree):
            # Nodes of geometry can change any mesh.
            state.dirty = None
            return
    if data:
        for ob in scene.objects:
            bends = any(getattr(m, "object", None) and m.object.data in data for m in ob.modifiers)
            if ob.data in data or bends:
                state.dirty.add(ob.get(ids.KEY))


@persistent
def on_undo(scene, _=None):
    state.dirty, state.has_changes, state.changed_at = None, True, time.monotonic()
    state.edits += 1


@persistent
def on_load(*_):
    was_live = state.is_live
    ids.forget()
    state.cache.clear()
    state.job, state.done, state.is_live = None, None, False
    state.dirty, state.conflicts, state.warnings = None, [], []
    if was_live:
        say("Another file was opened, so the live link is off")
