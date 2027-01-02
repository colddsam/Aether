"""Decides what an import changes, without asking Unreal anything.

Three versions of every field are compared: what both sides agreed on, what Aether sends, and what
is in the level. What changed on one side only wins. What changed on both sides is a conflict:
Unreal's version stays until somebody chooses.

What was agreed has two halves for each thing. `sent` is what came from Aether, and `had` is how
Unreal showed it then. They can differ, because importers round numbers and name assets.
"""

from collections import namedtuple

KEEP, TAKE = "unreal", "aether"
# Instead of a field, for things that one side deleted and the other changed.
WHOLE = "*"
# Instead of a value that was sent: nobody knows what both sides agreed on.
UNKNOWN = {"unknown": True}

Conflict = namedtuple("Conflict", "id field")


class Plan:
    def __init__(self):
        self.create = []    # IDs of new things
        self.change = {}    # ID: {field: new value}
        self.delete = []
        self.conflicts = []
        self.forget = []    # No longer linked, but left in the level
        self.sent = {}      # ID: {field: value}, once the plan was carried out
        self.edited = {}    # ID: fields that keep what `had` says, as they are edited in Unreal

    def is_empty(self):
        return not (self.create or self.change or self.delete)


def same(a, b):
    """Equal, apart from rounding."""
    if isinstance(a, bool) or isinstance(b, bool):
        return a is b
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return abs(a - b) <= 1e-3 + 1e-5 * max(abs(a), abs(b))
    if isinstance(a, (list, tuple)) and isinstance(b, (list, tuple)):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
    return a == b


def _choice(choices, id, field):
    return choices.get((id, field), choices.get((id, WHOLE)))


def _changed(old, new):
    """Fields that differ. One that only one of them has was added to the plugin since."""
    return {f for f in old.keys() & new.keys() if not same(old[f], new[f])}


def plan(agreed, incoming, current, choices=None, comparable=True):
    """What to do so that the level follows Aether without losing what was done in Unreal.

    agreed: {id: {"sent": fields, "had": fields}}; incoming and current: {id: fields}.
    choices: {(id, field or WHOLE): KEEP or TAKE}.
    comparable: whether values of both sides mean the same. Checksums of assets do not.
    """
    choices, out = {} if choices is None else choices, Plan()
    for id, theirs in incoming.items():
        known, ours = agreed.get(id), current.get(id)
        if known is None:
            if ours is None:
                out.create.append(id)
                out.sent[id] = dict(theirs)
                continue
            # It is there, but nobody knows since when. Every difference is a question.
            known = {"sent": {}, "had": {}}
            their_news = our_news = {f for f in theirs if f in ours}
        elif ours is None:
            # Deleted in Unreal. That holds, unless Aether changed it since.
            news, choice = _changed(known["sent"], theirs), _choice(choices, id, WHOLE)
            if news and choice == TAKE:
                out.create.append(id)
                out.sent[id] = dict(theirs)
            else:
                if news and choice != KEEP:
                    out.conflicts.append(Conflict(id, WHOLE))
                out.sent[id] = dict(theirs if choice == KEEP else known["sent"])
                out.edited[id] = set(known["had"])
            continue
        else:
            their_news = _changed(known["sent"], theirs)
            our_news = _changed(known["had"], ours)
            our_news |= {f for f, v in known["sent"].items() if v == UNKNOWN}
        sent, change, edited = dict(theirs), {}, set()
        for field in theirs:
            if field not in ours:
                # The actor has no such setting any more.
                edited.add(field)
            elif field not in known["sent"] and known["sent"]:
                change[field] = theirs[field]
            elif field not in their_news:
                if field in our_news:
                    edited.add(field)
            elif field not in our_news:
                change[field] = theirs[field]
            elif comparable and same(theirs[field], ours[field]):
                pass
            else:
                choice = _choice(choices, id, field)
                if choice == TAKE:
                    change[field] = theirs[field]
                    continue
                edited.add(field)
                if choice != KEEP:
                    out.conflicts.append(Conflict(id, field))
                    # Still to be asked next time.
                    sent[field] = known["sent"].get(field, UNKNOWN)
        if change:
            out.change[id] = change
        out.sent[id] = sent
        if edited:
            out.edited[id] = edited
    for id, known in agreed.items():
        if id in incoming or id not in current:
            continue
        is_edited, choice = bool(_changed(known["had"], current[id])), _choice(choices, id, WHOLE)
        if choice == TAKE or not is_edited:
            out.delete.append(id)
        elif choice == KEEP:
            out.forget.append(id)
        else:
            out.conflicts.append(Conflict(id, WHOLE))
            out.sent[id] = dict(known["sent"])
            out.edited[id] = set(known["had"])
    return out


def agree(agreed, done, current):
    """What to remember after a plan was carried out. `current` is the level as it is now."""
    out = {}
    for id, sent in done.sent.items():
        old = agreed.get(id, {}).get("had", {})
        edited = done.edited.get(id, set())
        had = {f: v for f, v in current.get(id, {}).items() if f not in edited}
        # Edits stay known as edits: they are compared with what was there before them.
        had.update({f: old[f] for f in edited if f in old})
        # What is not compared with Aether, such as added components, stays as it was at first.
        had.update({f: v for f, v in old.items() if f not in sent})
        out[id] = {"sent": sent, "had": had}
    return out
