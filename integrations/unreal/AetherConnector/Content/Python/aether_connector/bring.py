"""Brings a new version of a file into the open level, and keeps what was changed in Unreal.

Unreal imports the file into a folder of its own first, as new actors: the twins of those that are
there already. Comparing an actor with its twin needs no knowledge of how Unreal converts things.
Then `merge` decides, and only what Aether changed is copied over. New twins stay, others go.
"""

import os
from collections import Counter

from . import engine, files, merge, parts

ROOT = "/Game/Aether/"
# Parts that Unreal has nothing for, in words.
ONLY_IN_AETHER = {
    "soft_body": "its soft body stays stiff in Unreal",
    "audio_listener": "Unreal hears through the camera, and not from here",
    "script": "its script runs in Aether only. The text is kept with the import",
}


class TakeAll(dict):
    """Aether's version of everything."""

    def get(self, _key, _usual=None):
        return merge.TAKE


class Result:
    def __init__(self):
        self.new = self.changed = self.deleted = 0
        self.conflicts, self.warnings = [], []


def state_path(name):
    """Inside the project's content, so that it goes along with version control."""
    return os.path.join(engine.content_folder(), "Aether", ".state", name + ".json")


def _twins_by_id(twins, notes, warnings):
    """Finds out which thing of the notes each new actor is."""
    nodes = {thing["node"]: thing for thing in notes["things"]} if notes else {}
    found, seen = {}, Counter()
    for twin in twins:
        label = engine.label_of(twin)
        thing = nodes.pop(label, None)
        if thing is None:
            # Files of other programs only have names.
            seen[label] += 1
            number = f"#{seen[label]}" if seen[label] > 1 else ""
            found[f"node:{label}{number}"] = twin
        else:
            found[thing["id"]] = twin
    if notes and notes["things"] and len(nodes) == len(notes["things"]):
        raise engine.Problem("the new actors have other names than expected, so nothing was changed")
    for thing in nodes.values():
        warnings.append(f"{thing['label']}: Unreal made no actor for it")
    return found, {thing["id"] for thing in nodes.values()}


def _wanted_parts(thing, notes):
    """What the notes say about a thing beyond the .glb file."""
    out = {"label": thing["label"], "visible": thing["visible"]}
    body = thing.get("body")
    is_moving = bool(body) and body.get("kind") == "dynamic"
    out["body"] = [is_moving, body.get("mass") if is_moving else None]
    for part in parts.KINDS:
        out[part] = thing.get(part)
    source = thing.get("audio_source")
    if source:
        sound = source["sound"]
        number = sound.get("sound", sound.get("rendered"))
        # Numbers mean something else in the next file.
        sound = {k: v for k, v in sound.items() if k not in ("sound", "rendered")}
        file = None if number is None else files.sound_name(notes["sounds"][number])
        out["audio_source"] = dict(source, sound=sound, file=file)
    for part in ONLY_IN_AETHER:
        out[part] = thing.get(part)
    if thing.get("script") is not None:
        out["script"] = notes["scripts"][thing["script"]]
    return out


class _Assets:
    """The assets of an import, and where they belong."""

    def __init__(self, staging, folder, notes, state, whole):
        known = notes["assets"] if notes else {}
        others = notes["others"] if notes else whole
        self.staged, self.final, self.sums, taken = {}, {}, {}, set(state["paths"].values())
        for path, kind in engine.assets_in(staging):
            name = path.rsplit("/", 1)[-1]
            asset = known.get(name, {"id": "other:" + path[len(staging):].lstrip("/"), "sum": others})
            # A mesh that gets bones becomes another kind of asset, which cannot replace the old one.
            id = f"{asset['id']}:{kind}"
            self.staged[id], self.sums[id] = path, {"content": asset["sum"]}
            final = state["paths"].get(id)
            if final is None:
                final = folder + path[len(staging):]
                while final in taken or engine.asset_kind(final) not in (None, kind):
                    final += "_2"
                taken.add(final)
            self.final[id] = final
        self.of_path = {path: id for id, path in {**state["paths"], **self.final}.items()}
        self.of_path.update({path: id for id, path in self.staged.items()})

    def id_of(self, path):
        """Assets that did not come from Aether keep their path."""
        return self.of_path.get(path, path)

    def contents(self):
        dirty = engine.unsaved()
        return {id: {"content": engine.fingerprint(path, dirty)}
                for id, path in self.final.items() if engine.asset_kind(path)}

    def carry_out(self, plan, warnings):
        """Returns whether nothing that is needed is left in the folder for incoming assets."""
        before, touched, is_clean = engine.unsaved(), [], True
        for id, staged in self.staged.items():
            final = self.final[id]
            if id in plan.create:
                is_done = engine.move_asset(staged, final)
            elif id in plan.change:
                is_done = engine.replace_asset(final, staged) and engine.move_asset(staged, final)
            else:
                # New actors use the one that is there.
                is_done = engine.replace_asset(staged, final)
            if is_done:
                touched.append(final)
                continue
            is_clean = False
            warnings.append(f"Unreal could not move {staged} to {final}. Both are still there")
            if id in plan.create or id in plan.change:
                self.final[id] = staged
        # Others also change when something that they use is replaced.
        edited = {self.final[id] for id in plan.edited if id in self.final}
        now = engine.unsaved()
        engine.save([p for p in dict.fromkeys(touched)
                     if p not in edited and p not in before and p in now or
                     p in {self.final[i] for i in (*plan.create, *plan.change)}])
        return is_clean


def _plan_assets(assets, state, choices):
    now = assets.contents()
    # An asset that was deleted comes back, since something may need it.
    agreed = {id: known for id, known in state["assets"].items() if id in now and id in assets.sums}
    if isinstance(choices, TakeAll):
        agreed = {}
    return agreed, merge.plan(agreed, assets.sums, now, choices, comparable=False)


def bring(path, choices=None):
    """Imports a file. Without `choices`, conflicts keep what Unreal has."""
    choices, out = {} if choices is None else choices, Result()
    notes = files.read_notes(path)
    stem = files.stem(path)
    name = engine.asset_name(files.family(stem, notes))
    state = files.read_state(state_path(name))
    level = engine.level()
    here = state["levels"].get(level, {"things": {}, "actors": {}})
    staging = engine.free_folder(f"{ROOT}Incoming/{name}")
    twins = engine.import_glb(path, staging)
    is_clean = True
    try:
        by_id, missing = _twins_by_id(twins, notes, out.warnings)
        assets = _Assets(staging, ROOT + name, notes, state, files.checksum(path))
        twin_ids = {engine.path_of(twin): id for id, twin in by_id.items()}
        actors, legacy = engine.linked(name, stem, here["actors"])
        things = {thing["id"]: thing for thing in notes["things"]} if notes else {}
        for id in by_id:
            # The first version of this plugin only marked which file an actor came from.
            label = things[id]["label"] if id in things else id[5:]
            if id not in actors and label in legacy:
                actors[id] = legacy.pop(label)
        actor_ids = {engine.path_of(actor): id for id, actor in actors.items()}

        def read_all():
            out = {id: engine.read(a, actor_ids, assets.id_of) for id, a in actors.items()}
            for id, fields in out.items():
                fields.update(parts.read(name, id))
            return out

        agreed = known = here["things"]
        if not any(id in actors for id in agreed):
            # Another or an empty level, and not one in which all was deleted one by one.
            agreed = known = {}
        incoming = {}
        usual = {id: engine.read(twin, twin_ids, assets.id_of)["components"] for id, twin in by_id.items()}
        for id, twin in by_id.items():
            incoming[id] = engine.read(twin, twin_ids, assets.id_of)
            del incoming[id]["components"]
            if id in things:
                incoming[id].update(_wanted_parts(things[id], notes))
        for id in missing & agreed.keys():
            incoming[id] = agreed[id]["sent"]
        current = read_all()
        for id in current.keys() & incoming.keys() & agreed.keys():
            for part, text in ONLY_IN_AETHER.items():
                now = incoming[id].get(part)
                if now is not None and not merge.same(now, agreed[id]["sent"].get(part)):
                    out.warnings.append(f"{incoming[id]['label']}: {text}")
        if isinstance(choices, TakeAll):
            agreed = {id: known for id, known in agreed.items() if id not in incoming}
        plan = merge.plan(agreed, incoming, current, choices)
        agreed_assets, asset_plan = _plan_assets(assets, state, choices)

        # From here on the project changes.
        is_clean = False
        is_clean = assets.carry_out(asset_plan, out.warnings)
        with engine.transaction("Import from Aether"):
            _carry_out(plan, name, by_id, actors, actor_ids, incoming, agreed, notes, out)
        out.new, out.changed = len(plan.create), len(plan.change)
        out.deleted = len(plan.delete)
    finally:
        engine.remove([twin for twin in twins if not engine.is_linked(twin)])
        if is_clean:
            engine.drop_staging(staging)

    for id in plan.forget:
        engine.unlink(actors.pop(id))
    state["assets"].update(merge.agree(agreed_assets, asset_plan, assets.contents()))
    state["paths"].update(assets.final)
    conflicts = plan.conflicts + asset_plan.conflicts
    remembered = merge.agree(known, plan, read_all())
    for id in current.keys() & usual.keys() & remembered.keys() - known.keys():
        # It was there before anybody kept records: what the importer does not make is the user's.
        remembered[id]["had"]["components"] = usual[id]
    state["levels"][level] = {
        "things": remembered,
        "actors": {id: engine.path_of(actor) for id, actor in actors.items()},
        "conflicts": [list(c) for c in conflicts],
    }
    state["file"] = path
    files.write_json(state_path(name), state)
    labels = {id: f.get("label", id) for id, f in {**incoming, **current}.items()}
    labels.update({id: path.rsplit("/", 1)[-1] for id, path in assets.final.items()})
    out.conflicts = [describe(labels.get(c.id, c.id), c.field) for c in conflicts]
    for actor in legacy.values():
        out.warnings.append(f"{engine.label_of(actor)}: it came with an older import and is no longer "
                            "in the file. Delete it if you do not need it")
    return out


def _carry_out(plan, name, twins, actors, actor_ids, incoming, agreed, notes, out):
    def warn(id, text):
        out.warnings.append(f"{incoming[id]['label']}: {text}")

    for id in plan.create:
        twin = twins.get(id)
        if twin is None:
            continue
        actors[id] = twin
        actor_ids[engine.path_of(twin)] = id
    for id, actor in actors.items():
        if id in incoming:
            engine.link(actor, name, id)
    changes = {id: dict(incoming[id]) for id in plan.create if id in twins}
    changes.update(plan.change)
    # Bodies come first, since nothing that stands still can hang on something that moves, and
    # joints last, since they need both of their bodies.
    order = {"kind": 0, "body": 1, "parent": 2, "place": 3, "joint": 5}
    steps = [(order.get(field, 4), id, field) for id, fields in changes.items() for field in fields]
    for _, id, field in sorted(steps, key=lambda step: step[0]):
        value, actor, is_new = incoming[id][field], actors[id], id in plan.create
        if field in ONLY_IN_AETHER:
            if value is not None:
                warn(id, ONLY_IN_AETHER[field])
            continue
        if field in parts.KINDS:
            if value is None and is_new:
                continue
            sounds = {files.sound_name(s): s for s in notes["sounds"]} if notes else {}
            other = actors.get(value.get("other")) if value else None
            for text in parts.apply(name, id, field, actor, value, other, sounds, ROOT + name):
                warn(id, text)
            continue
        if is_new and field not in ("label", "visible", "body", "parent", "place"):
            continue
        parent = actors.get((value or "|").rsplit("|", 1)[0]) if field == "parent" else None
        if not engine.apply(actor, twins.get(id), field, value, parent):
            warn(id, "it is another kind of thing in Aether now. To get that, delete it here and "
                 "choose to take Aether's" if field == "kind" else f"Unreal could not change its {field}")
            # It is still to be done.
            plan.sent[id][field] = agreed.get(id, {}).get("sent", {}).get(field, merge.UNKNOWN)
            plan.edited.setdefault(id, set()).add(field)
    for id in plan.delete:
        parts.remove(name, id)
        engine.remove([actors.pop(id)])


def describe(label, field):
    if field == merge.WHOLE:
        return f"{label}: one side deleted it, and the other changed it"
    what = {"content": "its content", "place": "where it is"}.get(field, field.replace("_", " "))
    return f"{label}: {what}"


def label(name, id):
    """What the user calls something with this ID."""
    state = files.read_state(state_path(name))
    known = state["levels"].get(engine.level(), {}).get("things", {}).get(id)
    return known["sent"].get("label", id) if known else state["paths"].get(id, id)


def conflicts():
    """What is open in this level: [(name, file, id, field)]."""
    out, level = [], engine.level()
    for path in files.states(os.path.dirname(state_path("x"))):
        state = files.read_state(path)
        for id, field in state["levels"].get(level, {}).get("conflicts", []):
            out.append((files.stem(path), state["file"], id, field))
    return out


def of_selection(found):
    """Those of the selected actors, and of the assets that they use."""
    used = {}
    for name in {name for name, *_ in found}:
        paths = files.read_state(state_path(name))["paths"]
        ids, assets = engine.selected(name)
        used[name] = ids | {id for id, path in paths.items() if path in assets}
    return [c for c in found if c[2] in used[c[0]]]


def choose(found, side):
    """Settles conflicts by importing their files once more. Gives the results by name."""
    results = {}
    for file in dict.fromkeys(file for _, file, _, _ in found):
        if not os.path.isfile(file):
            raise engine.Problem(f"{file} is no longer there. Export it from Aether again")
        choices = {(id, field): side for _, f, id, field in found if f == file}
        results[files.stem(file)] = bring(file, choices)
    return results
