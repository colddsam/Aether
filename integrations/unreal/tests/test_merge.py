"""The comparison of three versions. It needs nothing of Unreal."""

import itertools
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
# Not as a part of the package, which asks for Unreal when it is loaded.
sys.path.insert(0, os.path.join(HERE, "..", "AetherConnector", "Content", "Python", "aether_connector"))

import merge  # noqa: E402
from merge import KEEP, TAKE, WHOLE, Conflict  # noqa: E402


def level(**fields):
    return {"a": {"place": [0.0, 0.0, 0.0], "label": "Barrel", **fields}}


def agreed(fields):
    return {id: {"sent": dict(f), "had": dict(f)} for id, f in fields.items()}


class Project:
    """An Aether scene and a level that follow each other through plans."""

    def __init__(self, start):
        self.theirs, self.ours, self.known = start, {}, {}

    def bring(self, **options):
        done = merge.plan(self.known, self.theirs, self.ours, **options)
        for id in done.create:
            self.ours[id] = dict(self.theirs[id])
        for id, fields in done.change.items():
            self.ours[id].update(fields)
        for id in done.delete:
            del self.ours[id]
        self.known = merge.agree(self.known, done, self.ours)
        return done


class Merge(unittest.TestCase):
    def test_each_side_alone_and_both(self):
        for theirs, ours in itertools.product([False, True], repeat=2):
            p = Project(level())
            p.bring()
            if theirs:
                p.theirs["a"]["place"] = [1.0, 0.0, 0.0]
            if ours:
                p.ours["a"]["place"] = [0.0, 2.0, 0.0]
            done = p.bring()
            expected = [0.0, 2.0, 0.0] if ours else [1.0, 0.0, 0.0] if theirs else [0.0, 0.0, 0.0]
            self.assertEqual(p.ours["a"]["place"], expected)
            self.assertEqual(done.conflicts, [Conflict("a", "place")] if theirs and ours else [])
            self.assertEqual(done.is_empty(), not theirs or ours)

    def test_different_fields_do_not_disturb_each_other(self):
        p = Project(level())
        p.bring()
        p.theirs["a"]["label"] = "Drum"
        p.ours["a"]["place"] = [5.0, 0.0, 0.0]
        self.assertEqual(p.bring().conflicts, [])
        self.assertEqual(p.ours["a"], {"label": "Drum", "place": [5.0, 0.0, 0.0]})

    def test_edits_in_unreal_stay_through_many_imports(self):
        p = Project(level())
        p.bring()
        p.ours["a"]["place"] = [5.0, 0.0, 0.0]
        for _ in range(3):
            self.assertTrue(p.bring().is_empty())
        # They are still known as edits when Aether changes the same thing much later.
        p.theirs["a"]["place"] = [9.0, 0.0, 0.0]
        self.assertEqual(p.bring().conflicts, [Conflict("a", "place")])
        self.assertEqual(p.ours["a"]["place"], [5.0, 0.0, 0.0])

    def test_a_conflict_waits_until_somebody_chooses(self):
        for choice, expected in ((KEEP, [5.0, 0.0, 0.0]), (TAKE, [9.0, 0.0, 0.0])):
            p = Project(level())
            p.bring()
            p.ours["a"]["place"], p.theirs["a"]["place"] = [5.0, 0.0, 0.0], [9.0, 0.0, 0.0]
            for _ in range(2):
                self.assertEqual(p.bring().conflicts, [Conflict("a", "place")])
            self.assertEqual(p.bring(choices={("a", "place"): choice}).conflicts, [])
            self.assertEqual(p.ours["a"]["place"], expected)
            self.assertEqual(p.bring().conflicts, [])
            # A later change of Aether is news again.
            p.theirs["a"]["place"] = [7.0, 0.0, 0.0]
            self.assertEqual(len(p.bring().conflicts), 1 if choice == KEEP else 0)

    def test_the_same_change_on_both_sides_is_no_conflict(self):
        p = Project(level())
        p.bring()
        p.ours["a"]["label"] = p.theirs["a"]["label"] = "Drum"
        self.assertEqual(p.bring().conflicts, [])
        p.theirs["a"]["label"] = "Keg"
        self.assertEqual(p.bring().conflicts, [])
        self.assertEqual(p.ours["a"]["label"], "Keg")

    def test_deleting_in_aether(self):
        for is_edited, choice in ((False, None), (True, None), (True, KEEP), (True, TAKE)):
            p = Project(level())
            p.bring()
            if is_edited:
                p.ours["a"]["label"] = "Mine"
            p.theirs = {}
            done = p.bring(choices={("a", WHOLE): choice} if choice else {})
            self.assertEqual("a" in p.ours, is_edited and choice != TAKE)
            self.assertEqual(done.conflicts, [Conflict("a", WHOLE)] if is_edited and not choice else [])
            self.assertEqual("a" in p.known, is_edited and not choice)

    def test_deleting_in_unreal(self):
        p = Project(level())
        p.bring()
        del p.ours["a"]
        for _ in range(2):
            self.assertTrue(p.bring().is_empty(), "it stays deleted")
        p.theirs["a"]["label"] = "Drum"
        for _ in range(2):
            self.assertEqual(p.bring().conflicts, [Conflict("a", WHOLE)])
        q = Project(level(label="Drum"))
        q.known = {id: {s: dict(f) for s, f in k.items()} for id, k in p.known.items()}
        self.assertEqual(p.bring(choices={("a", WHOLE): KEEP}).conflicts, [])
        self.assertEqual((p.ours, p.bring().conflicts), ({}, []))
        q.bring(choices={("a", WHOLE): TAKE})
        self.assertEqual(q.ours["a"]["label"], "Drum")
        self.assertTrue(q.bring().is_empty())

    def test_rounding_is_no_edit(self):
        p = Project(level(place=[100.0, 0.0, 33.333333]))
        p.bring()
        p.ours["a"]["place"] = [100.0004, 0.0, 33.3333]
        p.theirs["a"]["place"] = [200.0, 0.0, 33.333333]
        self.assertEqual(p.bring().conflicts, [])
        self.assertEqual(p.ours["a"]["place"][0], 200.0)
        self.assertFalse(merge.same(True, 1))

    def test_what_unreal_makes_of_a_value_is_no_edit(self):
        # The importer gives a light another unit than the one that was sent.
        known = {"a": {"sent": {"light": 10.0}, "had": {"light": 125.6}}}
        self.assertTrue(merge.plan(known, {"a": {"light": 10.0}}, {"a": {"light": 125.6}}).is_empty())

    def test_assets_are_compared_with_their_own_past_only(self):
        known = {"m": {"sent": {"content": "1"}, "had": {"content": "x"}}}
        plan = lambda new, now: merge.plan(known, {"m": {"content": new}}, {"m": {"content": now}},
                                           comparable=False)
        self.assertTrue(plan("1", "y").is_empty())
        self.assertEqual(plan("2", "x").change, {"m": {"content": "2"}})
        self.assertEqual(plan("y", "y").conflicts, [Conflict("m", "content")])

    def test_things_that_are_there_without_a_past_are_questions(self):
        done = merge.plan({}, level(label="Drum"), level())
        self.assertEqual(done.conflicts, [Conflict("a", "label")])
        known = merge.agree({}, done, level())
        self.assertEqual(merge.plan(known, level(label="Drum"), level()).conflicts, done.conflicts)

    def test_new_kinds_of_fields_are_taken_over(self):
        done = merge.plan(agreed(level()), level(visible=False), level(visible=True))
        self.assertEqual((done.change, done.conflicts), ({"a": {"visible": False}}, []))


if __name__ == "__main__":
    unittest.main()
