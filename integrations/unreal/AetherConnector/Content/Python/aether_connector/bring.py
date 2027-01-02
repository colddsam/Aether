"""Brings a new version of a file into the open level, and keeps what was changed in Unreal.

Unreal imports the file into a folder of its own first, as new actors: the twins of those that are
there already. Comparing an actor with its twin needs no knowledge of how Unreal converts things.
Then `merge` decides, and only what Aether changed is copied over. Of new twins copies stay, since
copies can be undone.

Unreal cannot undo changes of assets, and forgets all that it could undo when one is deleted, as the
twins of assets are. So a new version of an asset gets a place of its own, and after all else actors
change over to it. That can be undone, until the next import.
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


RECORDED = "its soft body plays a recording, and reacts to nothing in Unreal"


def _stays(part, thing):
    return RECORDED if part == "soft_body" and thing.get("recording") else ONLY_IN_AETHER[part]


class TakeAll(dict):
    """Aether's version of everything."""

    def get(self, _key, _usual=None):
        return merge.TAKE


class Result:
    def __init__(self):
        self.new = self.changed = self.deleted = 0
        # Older versions of assets that are still there.
        self.old = 0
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
        self.staged, self.final, self.sums, self.uses = {}, {}, {}, {}
        self.folder, self.version, self.old = f"{folder}/v{state['version'] + 1}", state["version"], dict(state["old"])
        self.rest = {}
        taken = {*state["paths"].values(), *self.old}
        # Kinds are not in the notes.
        names = {}
        for path, kind in engine.assets_in(staging):
            name = path.rsplit("/", 1)[-1]
            asset = known.get(name, {"id": "other:" + path[len(staging):].lstrip("/"), "sum": others})
            # A mesh that gets bones becomes another kind of asset, which cannot replace the old one.
            id = f"{asset['id']}:{kind}"
            self.staged[id], self.sums[id] = path, {"content": asset["sum"]}
            self.rest[id], self.uses[id] = path[len(staging):], asset.get("uses", [])
            names[asset["id"]] = id
            final = state["paths"].get(id)
            if final is None:
                final = folder + path[len(staging):]
                while final in taken or engine.asset_kind(final) not in (None, kind):
                    final += "_2"
                taken.add(final)
            self.final[id] = final
        self.uses = {id: {names[n] for n in used if n in names} for id, used in self.uses.items()}
        # Meshes with bones, and clips for them, only fit the skeleton that came with them.
        others = {id for id in self.staged if id.startswith("other:")}
        for id in self.staged:
            if id.endswith(":SkeletalMesh") and id not in others:
                self.uses[id] |= others
        self.of_path = {path: id for path, (id, _) in self.old.items()}
        self.of_path.update({path: id for id, path in {**state["paths"], **self.final}.items()})
        self.of_path.update({path: id for id, path in self.staged.items()})

    def clip(self, name):
        """Unreal puts the name of the mesh before that of a clip, or something after it."""
        found = [path for id, path in self.staged.items()
                 if id.endswith(":AnimSequence") and name in path.rsplit("/", 1)[-1]]
        return found[0] if found else None

    def id_of(self, path):
        """Assets that did not come from Aether keep their path."""
        return self.of_path.get(path, path)

    def contents(self):
        dirty = engine.unsaved()
        return {id: {"content": engine.fingerprint(path, dirty)}
                for id, path in self.final.items() if engine.asset_kind(path)}

    def _renewed(self, plan):
        """All that need a new version: also what uses something with one, as it would go on
        showing the old one. What was edited in Unreal stays."""
        out = set(plan.change)
        while True:
            more = {id for id, uses in self.uses.items()
                    if uses & out and id not in out and id not in plan.create and id not in plan.edited}
            if not more:
                return out
            out |= more

    def carry_out(self, plan, warnings):
        """Returns whether nothing that is needed is left in the folder for incoming assets."""
        before, new, is_clean = engine.unsaved(), [], True
        renewed = self._renewed(plan)
        for id, staged in self.staged.items():
            old = self.final[id]
            # Actors that are new use the one that is there, if it did not change.
            final = self.folder + self.rest[id] if id in renewed else old
            is_moved = id in renewed or id in plan.create
            if not (engine.move_asset(staged, final) if is_moved else engine.replace_asset(staged, final)):
                is_clean = False
                warnings.append(f"Unreal could not move {staged} to {final}. Both are still there")
                if is_moved:
                    final = staged
            if final != old:
                self.final[id] = final
                self.of_path[final] = id
                if id in renewed:
                    self.old[old] = [id, engine.fingerprint(old, before)]
            if is_moved:
                new.append(final)
        if renewed:
            self.version += 1
            for id in plan.edited.keys() & self.uses.keys():
                if self.uses[id] & renewed:
                    name = self.final[id].rsplit("/", 1)[-1]
                    warnings.append(f"{name}: it was edited in Unreal, and uses older versions of other "
                                    "assets until you clean up old versions")
        engine.save(new)
        return is_clean

    def newest(self):
        """{path of an older version: path of the newest}, where there is one."""
        return {path: self.final[id] for path, (id, _) in self.old.items()
                if id in self.final and path != self.final[id]}


def _plan_assets(assets, state, choices):
    now = assets.contents()
    # An asset that was deleted comes back, since something may need it.
    agreed = {id: known for id, known in state["assets"].items() if id in now and id in assets.sums}
    if isinstance(choices, TakeAll):
        agreed = {}
    return agreed, merge.plan(agreed, assets.sums, now, choices, comparable=False)


def _nothing():
    """The record of a level that got nothing yet. `changed` are actors that bear the number of the
    import, and `before` is the record of the import before."""
    return {"number": 0, "changed": [], "things": {}, "actors": {}, "conflicts": [], "waiting": [], "before": None}


def _in_force(here, marks):
    """Returns the record of the import that the level shows, and whether the last one was undone.
    `marks` says which import last changed each actor."""
    known = [marks[id] for id in here["changed"] if id in marks]
    if here["before"] is None or not known or max(known) >= here["number"]:
        return here, False
    return {**here["before"], "before": None}, True


def _marks(actors, name):
    return {id: engine.mark_of(actor, name) for id, actor in actors.items()}


def _load_missing(here, actors, incoming, name, stem, is_all):
    """Finds actors that are only not loaded, so that they do not count as deleted, and asks for
    those that Aether changed. Returns the IDs of all that are still missing, and of those among
    them that wait for a change."""
    agreed, records = here["things"], here["actors"]
    away = engine.not_loaded({id: records[id] for id in agreed if id not in actors and id in records})

    def waiting():
        return {id for id in away if id not in incoming or merge.changed(agreed[id]["sent"], incoming[id])}

    wanted = set(away) if is_all else waiting()
    if wanted:
        engine.load_actors([records[id][1] for id in sorted(wanted)])
        found, _ = engine.linked(name, stem, records)
        actors.update({id: found[id] for id in away if id in found})
        away -= found.keys()
    return away, waiting()


def bring(path, choices=None):
    """Imports a file. Without `choices`, conflicts keep what Unreal has."""
    choices, out = {} if choices is None else choices, Result()
    notes = files.read_notes(path)
    stem = files.stem(path)
    name = engine.asset_name(files.family(stem, notes))
    state = files.read_state(state_path(name))
    level = engine.level()
    here = state["levels"].get(level, _nothing())
    staging = engine.free_folder(f"{ROOT}Incoming/{name}")
    twins = engine.import_glb(path, staging)
    is_clean = True
    try:
        by_id, missing = _twins_by_id(twins, notes, out.warnings)
        assets = _Assets(staging, ROOT + name, notes, state, files.checksum(path))
        twin_ids = {engine.path_of(twin): id for id, twin in by_id.items()}
        actors, legacy = engine.linked(name, stem, here["actors"])
        here, is_undone = _in_force(here, _marks(actors, name))
        if is_undone:
            out.warnings.append("an import was undone, so this one is compared with what was there before it")
        things = {thing["id"]: thing for thing in notes["things"]} if notes else {}
        for id in by_id:
            # The first version of this plugin only marked which file an actor came from.
            label = things[id]["label"] if id in things else id[5:]
            if id not in actors and label in legacy:
                actors[id] = legacy.pop(label)

        for id, thing in things.items():
            clip = thing.get("recording")
            if clip and id in by_id and not engine.play(by_id[id], assets.clip(clip)):
                out.warnings.append(f"{thing['label']}: Unreal made no clip of how its soft body moves")
        incoming = {}
        usual = {id: engine.read(twin, twin_ids, assets.id_of)["components"] for id, twin in by_id.items()}
        for id, twin in by_id.items():
            incoming[id] = engine.read(twin, twin_ids, assets.id_of)
            del incoming[id]["components"]
            if id in things:
                incoming[id].update(_wanted_parts(things[id], notes))
        for id in missing & here["things"].keys():
            incoming[id] = here["things"][id]["sent"]

        away, waiting = _load_missing(here, actors, incoming, name, stem, isinstance(choices, TakeAll))
        for id in sorted(waiting):
            label = here["things"][id]["sent"].get("label", id)
            out.warnings.append(f"{label}: it is not loaded, so its changes wait. Load it and import again")
        incoming = {id: fields for id, fields in incoming.items() if id not in away}
        actor_ids = {engine.path_of(actor): id for id, actor in actors.items()}
        actor_ids.update({here["actors"][id][0]: id for id in away})

        def read_all():
            out = {id: engine.read(a, actor_ids, assets.id_of) for id, a in actors.items()}
            for id, fields in out.items():
                fields.update(parts.read(name, id))
            return out

        agreed = known = {id: both for id, both in here["things"].items() if id not in away}
        if not away and not any(id in actors for id in agreed):
            # Another or an empty level, and not one in which all was deleted one by one.
            agreed = known = {}
        current = read_all()
        for id in current.keys() & incoming.keys() & agreed.keys():
            for part in ONLY_IN_AETHER:
                now = incoming[id].get(part)
                if now is not None and not merge.same(now, agreed[id]["sent"].get(part)):
                    out.warnings.append(f"{incoming[id]['label']}: {_stays(part, things[id])}")
        if isinstance(choices, TakeAll):
            agreed = {id: known for id, known in agreed.items() if id not in incoming}
        plan = merge.plan(agreed, incoming, current, choices)
        agreed_assets, asset_plan = _plan_assets(assets, state, choices)

        # From here on the project changes. First all that cannot be undone, as it makes Unreal
        # forget what it could undo until then.
        is_clean = False
        is_clean = assets.carry_out(asset_plan, out.warnings)
        sounds = {files.sound_name(s): s for s in notes["sounds"]} if notes else {}
        parts.bring_sounds([fields.get("audio_source") for fields in incoming.values()], sounds, ROOT + name)
        if is_clean:
            engine.drop_staging(staging)
        with engine.transaction("Import from Aether"):
            is_changed = engine.use_instead(assets.newest())
            _carry_out(plan, name, by_id, actors, actor_ids, incoming, agreed, sounds, things, out)
            for id in plan.forget:
                engine.unlink(actors.pop(id))
            is_changed |= bool(plan.forget) or not plan.is_empty()
            if is_changed:
                changed = [id for id in plan.change if id in actors] or list(actors)[:1]
                for id in changed:
                    engine.mark(actors[id], name, here["number"] + 1)
        out.new, out.changed = len(plan.create), len(plan.change)
        out.deleted = len(plan.delete)
    finally:
        engine.remove(twins)

    state["assets"].update(merge.agree(agreed_assets, asset_plan, assets.contents()))
    state["paths"].update(assets.final)
    state["old"], state["version"] = assets.old, assets.version
    conflicts = plan.conflicts + asset_plan.conflicts
    remembered = merge.agree(known, plan, read_all())
    for id in current.keys() & usual.keys() & remembered.keys() - known.keys():
        # It was there before anybody kept records: what the importer does not make is the user's.
        remembered[id]["had"]["components"] = usual[id]
    remembered.update({id: here["things"][id] for id in away})
    now = {
        "number": here["number"], "changed": here["changed"], "before": here["before"],
        "things": remembered,
        "actors": {**{id: engine.record_of(actor) for id, actor in actors.items()},
                   **{id: here["actors"][id] for id in away}},
        "conflicts": [list(c) for c in conflicts] + [c for c in here["conflicts"] if c[0] in away],
        "waiting": sorted(waiting),
    }
    if is_changed:
        now.update(number=here["number"] + 1, changed=changed, before={**here, "before": None})
    state["levels"][level] = now
    state["file"] = path
    files.write_json(state_path(name), state)
    out.old = len(state["old"])
    labels = {id: f.get("label", id) for id, f in {**incoming, **current}.items()}
    labels.update({id: path.rsplit("/", 1)[-1] for id, path in assets.final.items()})
    out.conflicts = [describe(labels.get(c.id, c.id), c.field) for c in conflicts]
    for actor in legacy.values():
        out.warnings.append(f"{engine.label_of(actor)}: it came with an older import and is no longer "
                            "in the file. Delete it if you do not need it")
    return out


def _carry_out(plan, name, twins, actors, actor_ids, incoming, agreed, sounds, things, out):
    def warn(id, text):
        out.warnings.append(f"{incoming[id]['label']}: {text}")

    for id in plan.create:
        twin = twins.get(id)
        if twin is None:
            continue
        actors[id] = engine.copy_of(twin)
        actor_ids[engine.path_of(actors[id])] = id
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
                warn(id, _stays(field, things[id]))
            continue
        if field in parts.KINDS:
            if value is None and is_new:
                continue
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
    for id, actor in actors.items():
        joint = incoming.get(id, {}).get("joint")
        if joint is not None and "joint" not in plan.edited.get(id, ()):
            parts.refresh(name, id, actor, joint, actors.get(joint.get("other")))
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


def ready():
    """Files with changes that waited for actors which are loaded now."""
    out, level = [], engine.level()
    for path in files.states(os.path.dirname(state_path("x"))):
        state = files.read_state(path)
        here = state["levels"].get(level, _nothing())
        if here["waiting"] and os.path.isfile(state["file"]):
            found, _ = engine.linked(files.stem(path), "", here["actors"])
            if found.keys() & set(here["waiting"]):
                out.append(state["file"])
    return out


def count_old():
    return sum(len(files.read_state(path)["old"]) for path in files.states(os.path.dirname(state_path("x"))))


def clean_up():
    """Lets everything use the newest versions of assets, and deletes the older ones. This cannot be
    undone, and neither can what was done before it. Returns how many went, and what to tell."""
    done, warnings = 0, []
    for path in files.states(os.path.dirname(state_path("x"))):
        state, name = files.read_state(path), files.stem(path)
        here = state["levels"].get(engine.level(), _nothing())
        actors, _ = engine.linked(name, "", here["actors"])
        if _in_force(here, _marks(actors, name))[1]:
            warnings.append(f"{name}: its last import was undone. Import it again first, or redo it")
            continue
        before = engine.unsaved()
        for old, (id, content) in list(state["old"].items()):
            new = state["paths"].get(id)
            if engine.asset_kind(old) is not None:
                if engine.fingerprint(old, before) != content:
                    warnings.append(f"{old}: it was changed since, so it stays")
                    continue
                if engine.asset_kind(new) is None or not engine.replace_asset(old, new):
                    warnings.append(f"Unreal could not replace {old}")
                    continue
                done += 1
            del state["old"][old]
        # Assets of the user that now use the newest versions.
        engine.save(sorted(engine.unsaved() - before))
        for one in state["levels"].values():
            one["before"] = None
        files.write_json(path, state)
    return done, warnings
