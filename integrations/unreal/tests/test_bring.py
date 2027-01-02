"""New versions of a file in a level where things were changed, with a module that plays Unreal."""

import base64
import json
import os
import types
import unittest

import test_connector
from fake_unreal import AmbientSound, Character, PhysicsConstraintActor, SceneComponent, glb

WAVE = base64.b64encode(b"RIFF" + bytes(40)).decode()


class Aether:
    """A scene that writes files as `aether_interchange::export_for_unreal` does."""

    def __init__(self):
        self.things, self.sounds, self.scripts, self.others = {}, [], [], "0"
        self.materials = {"wood": "brown"}

    def add(self, id, label, **values):
        self.things[id] = {"label": label, "visible": True, "parent": None, "place": [0, 0, 0], **values}
        return self.things[id]

    def files(self, name="level"):
        scene, things, assets = [], [], {}
        for id, t in self.things.items():
            node = f"{t['label']}_{id}"
            parent = self.things.get(t["parent"])
            one = {"label": node, "place": t["place"],
                   "parent": parent and f"{parent['label']}_{t['parent']}"}
            one.update({k: t[k] for k in ("light", "camera", "clip") if k in t})
            if "mesh" in t:
                m = t.get("material", "wood")
                one.update({t.get("as", "mesh"): [node, t["mesh"]], "material": ["M_" + m, self.materials[m]]})
                assets[node] = {"id": f"mesh:{id}", "sum": t["mesh"], "uses": ["material:" + m]}
                assets["M_" + m] = {"id": "material:" + m, "sum": self.materials[m]}
            scene.append(one)
            parts = {k: t[k] for k in ("body", "joint", "character", "audio_source", "soft_body",
                                       "audio_listener", "script", "recording") if k in t}
            things.append({"id": id, "node": node, "label": t["label"], "visible": t["visible"], **parts})
        notes = {"format": 1, "name": name, "things": things, "assets": assets, "others": self.others,
                 "sounds": self.sounds, "scripts": self.scripts}
        return glb(scene=scene), json.dumps(notes).encode()


class Bring(test_connector.Editor):
    # Only the setting of the other tests, not the tests themselves.
    def setUp(self):
        super().setUp()
        self.scene = Aether()
        self.scene.add("1", "Barrel", mesh="round", place=[100, 0, 0])
        self.scene.add("2", "Lid", mesh="flat", parent="1")
        self.scene.add("3", "Lamp", light=5)
        self.versions = 0

    def send(self, name="level", entry="fetch"):
        data, notes = self.scene.files(name)
        self.put(name + ".aether.json", notes)
        path = self.put(name + ".glb", data)
        # Files that are written within the same moment look alike.
        self.versions += 1
        os.utime(path, (self.versions * 10, self.versions * 10))
        self.said.clear()
        self.connector.run(entry)
        self.assertFalse([p for p in self.level.assets if "Incoming" in p], self.said)
        self.assertEqual(len({a.label for a in self.level.actors}), len(self.level.actors))

    def conflicts(self):
        start = "Aether: level: changed on both sides, so Unreal's stays: "
        return [text[len(start):] for _, text in self.said if text.startswith(start)]

    def place(self, label):
        t = self.level.called(label).root_component.transform.translation
        return [t.x, t.y, t.z]

    def move(self, label, *to):
        t = self.level.called(label).root_component.transform.translation
        t.x, t.y, t.z = to

    def test_edits_in_unreal_survive_a_new_version(self):
        self.send()
        barrel, lid = self.level.called("Barrel"), self.level.called("Lid")
        self.assertIs(lid.parent, barrel)
        # A component, a tag, another material, and another place for the lid.
        barrel.components.append(SceneComponent("Smoke"))
        barrel.values["tags"].append("explosive")
        gold = self.level.add("Material", "/Game/Mine/Gold", "gold")
        barrel.root_component.materials[0] = gold
        self.move("Lid", 0, 0, 7)
        self.level.called("Lamp").root_component.values["attenuation_radius"] = 5.0
        # Aether changes other things of the same actors, and the shape of the barrel.
        self.scene.things["1"].update(label="Drum", place=[300, 0, 0], mesh="square")
        self.scene.things["3"]["light"] = 8
        self.scene.add("4", "Box", mesh="cube", parent="2")
        self.send()
        self.assertEqual(self.conflicts(), [])
        self.assertIs(self.level.called("Drum"), barrel)
        self.assertEqual(self.place("Drum"), [300, 0, 0])
        self.assertEqual(barrel.root_component.values["static_mesh"].content, "square")
        self.assertIs(barrel.root_component.materials[0], gold)
        self.assertEqual(barrel.components[1].name, "Smoke")
        self.assertIn("explosive", barrel.values["tags"])
        self.assertEqual(self.place("Lid"), [0, 0, 7])
        self.assertIs(self.level.called("Box").parent, lid)
        lamp = self.level.called("Lamp").root_component.values
        self.assertAlmostEqual(lamp["intensity"], 8 * 12.566)
        self.assertEqual(lamp["attenuation_radius"], 5.0)
        # Nothing new: nothing happens.
        self.send()
        self.assertIn("0 new, 0 changed, 0 deleted", self.said[0][1])

    def test_conflicts_wait_for_a_choice(self):
        for entry, expected in (("keep", [0, 5, 0]), ("take", [901, 0, 0])):
            self.send()
            self.move("Barrel", 0, 5, 0)
            self.scene.things["1"]["place"] = [900 + (entry == "take"), 0, 0]
            self.send()
            self.assertEqual(self.conflicts(), ["Barrel: where it is"])
            self.assertEqual(self.place("Barrel"), [0, 5, 0])
            self.connector.run("conflicts")
            self.assertEqual(self.level.selected, [self.level.called("Barrel")])
            self.level.selected = [self.level.called("Lamp")]
            self.connector.run(entry)
            self.assertIn("have no conflicts", self.said[-1][1])
            self.level.selected = [self.level.called("Barrel")]
            self.connector.run(entry)
            self.assertEqual(self.place("Barrel"), expected)
            self.connector.run("conflicts")
            self.assertIn("no conflicts", self.said[-1][1])
            self.send()
            self.assertEqual((self.conflicts(), self.place("Barrel")), ([], expected))

    def test_giving_up_everything_is_asked_first(self):
        self.send()
        self.move("Barrel", 0, 5, 0)
        self.scene.things["1"]["place"] = [900, 0, 0]
        self.send()
        self.level.selected = []
        for entry in ("take", "replace"):
            self.connector.run(entry)
            self.assertEqual(self.place("Barrel"), [0, 5, 0])
        self.assertEqual(len(self.level.questions), 2)
        self.move("Lid", 1, 2, 3)
        self.level.answer = "YES"
        self.connector.run("replace")
        self.assertEqual((self.place("Barrel"), self.place("Lid")), ([900, 0, 0], [0, 0, 0]))

    def test_assets_that_were_edited_stay(self):
        self.send()
        wood = "/Game/Aether/level/M_wood"
        barrel = self.level.called("Barrel").root_component
        for is_saved in (True, False):
            self.level.edit(wood, "painted", is_saved)
            self.scene.things["1"]["mesh"] += "er"
            self.send()
            self.assertEqual(self.conflicts(), [], "only Unreal changed the material")
            self.assertEqual(self.level.assets[wood].content, "painted")
            self.assertEqual(barrel.values["static_mesh"].content, self.scene.things["1"]["mesh"])
        self.scene.materials["wood"] = "black"
        self.scene.add("4", "Box", mesh="cube")
        self.send()
        self.assertEqual(self.conflicts(), ["M_wood: its content"])
        self.assertEqual(self.level.assets[wood].content, "painted")
        # New things use the one that stayed.
        box = self.level.called("Box").root_component
        self.assertIs(box.materials[0], self.level.assets[wood])
        self.level.selected = [self.level.called("Box")]
        self.connector.run("take")
        self.assertEqual(self.level.assets[wood].content, "painted", "it is an older version now")
        for root in (box, barrel):
            self.assertEqual(root.materials[0].content, "black")
        self.send()
        self.assertEqual(self.conflicts(), [])

    def test_deleting_on_either_side(self):
        self.send()
        mine = self.put_actor("Mine", "Mine", "M")
        mine.parent = self.level.called("Lid")
        self.level.called("Lamp").components.append(SceneComponent("Moths"))
        for id in ("2", "3"):
            del self.scene.things[id]
        self.send()
        # The lid goes, but not what hung on it. The lamp has something that Aether does not know.
        self.assertEqual({a.label for a in self.level.actors}, {"Mine", "Lamp", "Barrel"})
        self.assertEqual(self.conflicts(), ["Lamp: one side deleted it, and the other changed it"])
        self.level.destroy_actor(self.level.called("Barrel"))
        self.send()
        self.assertEqual(len(self.conflicts()), 1, "only the lamp")
        self.scene.things["1"]["place"] = [1, 1, 1]
        self.send()
        self.assertEqual(len(self.conflicts()), 2)
        self.assertEqual(len(self.level.actors), 2, "it stays deleted")
        self.level.selected, self.level.answer = [], "YES"
        self.connector.run("take")
        self.assertEqual({a.label for a in self.level.actors}, {"Mine", "Barrel"})

    def test_actors_of_the_first_plugin_are_taken_over(self):
        old = self.level.spawn(type(self).Mesh, "Barrel")
        old.values["tags"].append("AetherFile:level")
        old.components.append(SceneComponent("Smoke"))
        rest = self.level.spawn(type(self).Mesh, "Gone")
        rest.values["tags"].append("AetherFile:level")
        self.move("Barrel", 0, 5, 0)
        self.send()
        self.assertIs(self.level.called("Barrel"), old)
        self.assertEqual(self.place("Barrel"), [0, 5, 0])
        self.assertIn("Barrel: where it is", self.conflicts())
        self.assertTrue(any("Gone: it came with an older import" in text for _, text in self.said))
        del self.scene.things["1"]
        self.scene.things["2"]["parent"] = None
        self.send()
        self.assertIs(self.level.called("Barrel"), old, "the smoke is the user's")

    def test_files_without_notes_go_by_names(self):
        scene = [{"label": "Tree", "place": [1, 0, 0]}, {"label": "Tree", "place": [2, 0, 0]}, {"label": "Hut"}]
        self.put("wood.glb", glb(scene=scene))
        self.connector.run("fetch")
        trees = self.level.actors[:2]
        self.move("Hut", 0, 0, 9)
        scene[1]["place"] = [3, 0, 0]
        self.put("wood.glb", glb(scene=scene + [{"label": "Well"}]))
        self.connector.run("fetch")
        self.assertEqual(self.level.actors[:2], trees)
        self.assertEqual([a.root_component.transform.translation.x for a in trees], [1, 3])
        self.assertEqual(self.place("Hut"), [0, 0, 9])

    def test_other_levels_and_copies_are_left_alone(self):
        self.send()
        twin = self.level.spawn(type(self).Mesh, "My copy")
        twin.values["tags"] = list(self.level.called("Barrel").values["tags"])
        self.level.actors.insert(0, self.level.actors.pop())
        self.scene.things["1"]["place"] = [4, 0, 0]
        self.send()
        self.assertEqual((self.place("Barrel"), self.place("My copy")), ([4, 0, 0], [0, 0, 0]))
        first = self.level.actors
        self.level.actors, self.level.name = [], "Other"
        self.send()
        self.assertEqual(len(self.level.actors), 3)
        self.level.actors, self.level.name = first, "Harbor"
        self.send()
        self.assertIn("0 new, 0 changed", self.said[0][1])

    def test_an_asset_that_cannot_be_moved_is_kept_and_named(self):
        self.level.fails_at = "/Game/Aether/level/Barrel_1"
        data, notes = self.scene.files()
        self.put("level.aether.json", notes)
        self.put("level.glb", data)
        self.connector.run("fetch")
        self.assertTrue(any("could not move" in text for _, text in self.said))
        mesh = self.level.called("Barrel").root_component.values["static_mesh"]
        self.assertIs(self.level.assets[mesh.path], mesh)

    def test_a_mesh_that_gets_bones_is_another_kind(self):
        self.send()
        self.scene.things["1"].update({"as": "skin", "mesh": "moving"})
        self.send()
        self.assertTrue(any("another kind of thing" in text for _, text in self.said), self.said)
        old = self.level.called("Barrel")
        self.level.destroy_actor(old)
        self.level.selected, self.level.answer = [], "YES"
        self.scene.things["1"]["label"] = "Snake"
        self.send()
        self.connector.run("take")
        snake = self.level.called("Snake").root_component
        self.assertEqual(snake.values["skeletal_mesh_asset"].content, "moving")
        self.assertIs(self.level.called("Lid").parent, None, "only Aether's changes come over")

    def test_parts_of_a_game(self):
        s = self.scene
        s.sounds.append({"name": "Creak", "file": WAVE})
        s.scripts.append({"name": "Open", "source": {"type": "code", "code": "fn start() {}"}})
        hinge = {"kind": {"type": "revolute", "axis": [0, 1, 0], "limits": [-90, 10]}, "other": "1",
                 "anchor": [1, 2, 3], "other_anchor": [0, 0, 0], "compliance": 0, "damping": 0}
        source = {"sound": {"type": "file", "sound": 0}, "volume": 0.5, "pitch": 1, "looped": True,
                  "autoplay": False, "spatial": True, "min_distance": 1, "max_distance": 11,
                  "doppler": 1, "reverb": 0}
        s.add("5", "Door", mesh="door", body={"kind": "dynamic", "mass": 20}, joint=hinge,
              audio_source=source, script=0, parent="1")
        person = {"radius": 0.4, "height": 2, "max_slope_degrees": 30, "step_height": 0.2,
                  "gravity_scale": 1, "push_mass": 10}
        s.add("6", "Walker", character=person, soft_body={"mass": 1}, audio_listener={"volume": 1})
        self.send()
        door = self.level.called("Door")
        part = {type(a): a for a in self.level.actors if a.parent in (door, self.level.called("Walker"))}
        joint = part[PhysicsConstraintActor].root_component
        self.assertIs(joint.values["constraint_actor1"], door)
        self.assertIs(joint.values["constraint_actor2"], self.level.called("Barrel"))
        place = joint.transform.translation
        self.assertEqual((place.x, place.y, place.z), (100, 300, 200), "metres with Y up to centimetres with Z up")
        twist = joint.part("twist_limit")
        self.assertEqual((twist["twist_motion"], twist["twist_limit_degrees"]), ("ACM_LIMITED", 50))
        self.assertEqual(joint.values["constraint_instance"].values["angular_rotation_offset"].roll, -40)
        sound = part[AmbientSound].root_component.values
        self.assertTrue(sound["sound"].values["looping"])
        self.assertEqual(sound["attenuation_overrides"].values["falloff_distance"], 1000)
        self.assertEqual(part[Character].root_component.values["capsule_half_height"], 100)
        body = door.root_component.values["body_instance"].values
        self.assertEqual((body["simulate_physics"], body["mass_in_kg_override"]), (True, 20))
        texts = " ".join(text for _, text in self.said)
        for text in ("script runs in Aether only", "soft body stays stiff"):
            self.assertIn(text, texts)
        # Somebody makes it quieter, and Aether changes the walker, the script and the joint.
        sound["volume_multiplier"] = 0.1
        person["height"] = 3
        s.scripts[0]["source"]["code"] = "fn stop() {}"
        del s.things["5"]["joint"]
        self.send()
        self.assertEqual(self.conflicts(), [])
        self.assertEqual(sound["volume_multiplier"], 0.1)
        self.assertEqual(part[Character].root_component.values["capsule_half_height"], 150)
        self.assertNotIn(part[PhysicsConstraintActor], self.level.actors)
        self.assertIn("script runs in Aether only", " ".join(text for _, text in self.said))
        source["volume"] = 0.9
        self.send()
        self.assertEqual(self.conflicts(), ["Door: audio source"])
        self.assertEqual(sound["volume_multiplier"], 0.1)
        del s.things["5"], s.things["6"]
        self.send()
        self.assertIn(door, self.level.actors, "its sound was edited")

    def group(self, label):
        """The joints of a thing from the other end to its own, and the bars between."""
        found = {a.label: a for a in self.level.actors if a.label.startswith(label + " joint")}
        numbers = [f"{label} joint {n}" for n in (1, 3)] + [label + " joint"]
        return ([found[n] for n in numbers if n in found],
                [found[n] for n in (f"{label} joint {n}" for n in (2, 4)) if n in found])

    def tie(self, length=None, rope=False, **values):
        kind = {"type": "distance", "length": length, "rope": rope}
        return {"kind": kind, "other": "1", "anchor": [0, 0, 0], "other_anchor": [0, 0, 0],
                "compliance": 0, "damping": 0, **values}

    def check_chain(self, label, *places):
        """Each body is held by the one before it, at these places."""
        joints, bars = self.group(label)
        bodies = [self.level.called("Barrel"), *bars, self.level.called(label)]
        self.assertEqual(len(joints), len(places))
        for number, (joint, place) in enumerate(zip(joints, places)):
            root, at = joint.root_component, joint.get_actor_location()
            for a, b in zip((at.x, at.y, at.z), place):
                self.assertAlmostEqual(a, b, places=3)
            self.assertIs(root.values["constraint_actor2"], bodies[number])
            self.assertIs(root.values["constraint_actor1"], bodies[number + 1])
            self.assertEqual(root.part("twist_limit")["twist_motion"], "ACM_FREE")
        for bar in bars:
            values = bar.root_component.values
            self.assertEqual((values["response"], values["gravity"], bar.values["hidden"]), ("ECR_IGNORE", False, True))
            self.assertTrue(values["body_instance"].values["simulate_physics"])
        return joints, bars

    def test_ropes_rods_and_springs(self):
        # The barrel is at 100 cm, and this 4 m beside it.
        bucket = self.scene.add("5", "Bucket", mesh="b", place=[500, 0, 0], joint=self.tie(5, True),
                                body={"kind": "dynamic", "mass": 20})
        self.send()
        # Two halves of 2.5 m whose ends are 4 m apart meet 1.5 m below.
        _, bars = self.check_chain("Bucket", (100, 0, 0), (300, 0, -150), (500, 0, 0))
        self.assertEqual([b.root_component.transform.scale3d.x for b in bars], [2.5, 2.5])
        self.assertEqual(bars[0].root_component.get_mass(), 2)
        before = list(self.level.actors)
        self.send()
        self.assertIn("0 new, 0 changed", self.said[0][1])
        self.assertEqual(self.level.actors, before)
        # It follows when one end moves.
        bucket["place"] = [100, 0, -500]
        self.send()
        self.check_chain("Bucket", (100, 0, 0), (100, 0, -250), (100, 0, -500))
        self.assertEqual(self.conflicts(), [])
        self.send()
        self.assertIn("0 new, 0 changed", self.said[0][1])
        # A rod that is as long as it starts.
        bucket["joint"] = self.tie()
        self.send()
        joints, _ = self.check_chain("Bucket", (100, 0, 0), (100, 0, -500))
        self.assertEqual(joints[-1].root_component.part("linear_limit")["x_motion"], "LCM_LOCKED")
        # A spring of 1000 newtons per metre that wants to be 1 m longer.
        bucket["joint"] = self.tie(6, compliance=0.001, damping=2)
        self.send()
        joints, _ = self.check_chain("Bucket", (100, 0, 0), (100, 0, -500))
        drive = joints[-1].root_component.part("linear_drive")
        self.assertEqual(joints[-1].root_component.part("linear_limit")["x_motion"], "LCM_FREE")
        self.assertEqual((drive["target"], drive["acceleration"]), ((100, 0, 0), False))
        self.assertAlmostEqual(drive["params"][0], 1000)
        self.assertEqual(drive["params"][1], 40)
        # From a spring to a weld, and to nothing.
        bucket["joint"] = {**self.tie(), "kind": {"type": "fixed"}}
        self.send()
        self.assertEqual([len(part) for part in self.group("Bucket")], [1, 0])
        del bucket["joint"]
        self.send()
        self.assertEqual(self.group("Bucket"), ([], []))
        self.assertEqual(len(self.level.actors), 4)

    def test_ropes_with_odd_lengths(self):
        s = self.scene
        s.add("5", "Tight", mesh="b", place=[500, 0, 0], joint=self.tie(1, True))
        s.add("6", "Ball", mesh="b", place=[100, 0, 0], joint=self.tie(0))
        s.add("7", "Folded", mesh="b", place=[100, 0, 0], joint=self.tie(2, True))
        s.add("8", "Point", mesh="b", place=[100, 0, 0], joint=self.tie(2))
        s.add("9", "World", mesh="b", place=[0, 0, 0], joint=self.tie(other=None, other_anchor=[0, 3, 0]))
        self.send()
        self.check_chain("Tight", (100, 0, 0), (300, 0, 0), (500, 0, 0))
        self.check_chain("Ball", (100, 0, 0))
        self.check_chain("Folded", (100, 0, 0), (100, 0, -100), (100, 0, 0))
        self.assertEqual(self.group("Point"), ([], []))
        joints, _ = self.group("World")
        self.assertIsNone(joints[0].root_component.values["constraint_actor2"])
        self.assertEqual(joints[0].get_actor_location().z, 300)
        texts = " ".join(text for _, text in self.said)
        for text in ("Tight: its rope starts longer", "Point: both ends"):
            self.assertIn(text, texts)

    def test_joints_go_back_as_they_came(self):
        hinge = {"kind": {"type": "revolute", "axis": [0, 1, 0], "limits": [20, 80]}, "other": "1",
                 "anchor": [0, 1, 0], "other_anchor": [0, 0, 0], "compliance": 0, "damping": 0}
        body = {"kind": "dynamic", "mass": 20}
        self.scene.add("5", "Door", mesh="d", place=[300, 0, 0], joint=hinge, body=body)
        self.scene.add("6", "Bucket", mesh="b", place=[500, 0, 0], joint=self.tie(5, True), body=body)
        self.send()
        found, tools, left = self.connector.parts.to_aether(self.level.actors)
        guid = {a.label: a.values["actor_guid"].text for a in self.level.actors}
        self.assertEqual((len(tools), left), (6, 0))
        rope, door = found[guid["Bucket"]], found[guid["Door"]]
        self.assertEqual(rope["kind"], {"type": "distance", "length": 5, "rope": True})
        self.assertEqual((rope["other"], door["other"]), (guid["Barrel"],) * 2)
        self.assertEqual(door["kind"], {"type": "revolute", "axis": [0, 1, 0], "limits": [20, 80]})
        self.assertEqual(door["anchor"], [0, 1, 0])

    def shown(self, label):
        root = self.level.called(label).root_component
        return root.values["static_mesh"].content, [m.content for m in root.materials]

    def test_undo_takes_back_actors_and_assets(self):
        self.send()
        before = {a.label for a in self.level.actors}
        s = self.scene
        s.things["1"].update(mesh="square", place=[300, 0, 0])
        s.materials["wood"] = "black"
        s.add("4", "Box", mesh="cube")
        del s.things["3"]
        self.send()
        self.assertEqual(self.shown("Barrel"), ("square", ["black"]))
        self.assertEqual(self.shown("Lid"), ("flat", ["black"]), "it uses the material too")
        self.assertIn(("good", "Aether: level: 3 older versions of assets are kept for undo. Clean up old "
                       "versions deletes them"), self.said)
        self.level.undo()
        self.assertEqual({a.label for a in self.level.actors}, before)
        self.assertEqual((self.shown("Barrel"), self.place("Barrel")), (("round", ["brown"]), [100, 0, 0]))
        # The next version knows that, and nothing counts as an edit.
        s.things["2"]["place"] = [0, 0, 9]
        self.send()
        self.assertEqual(self.conflicts(), [])
        self.assertTrue(any("was undone" in text for _, text in self.said))
        self.assertEqual({a.label for a in self.level.actors}, {"Barrel", "Lid", "Box"})
        self.assertEqual((self.shown("Barrel"), self.place("Barrel")), (("square", ["black"]), [300, 0, 0]))
        self.send()
        self.assertIn("0 new, 0 changed, 0 deleted", self.said[0][1])
        self.assertFalse(any("was undone" in text for _, text in self.said))

    def test_edits_after_undo_are_kept(self):
        self.send()
        self.level.undo()
        self.assertEqual(self.level.actors, [], "the first import can be undone as well")
        self.send()
        for number in range(1, 4):
            self.scene.things["1"]["place"] = [number, 0, 0]
            self.send()
        self.assertEqual(len(self.level.steps), 1, "Unreal forgets the others when assets are deleted")
        self.level.undo()
        self.assertEqual(self.place("Barrel"), [2, 0, 0])
        self.move("Lid", 0, 0, 5)
        self.scene.things["1"]["place"] = [8, 0, 0]
        self.send()
        self.assertEqual((self.conflicts(), self.place("Barrel"), self.place("Lid")), ([], [8, 0, 0], [0, 0, 5]))

    def test_old_versions_are_deleted_when_asked(self):
        self.connector.run("clean_up")
        self.assertIn("no older versions", self.said[-1][1])
        self.send()
        blueprint = self.level.add("Material", "/Game/Mine/Fancy", "m", [self.level.assets["/Game/Aether/level/M_wood"]])
        for content in ("black", "white"):
            self.scene.materials["wood"] = content
            self.send()
        self.assertEqual(blueprint.uses[0].content, "brown", "only undo needs to know")
        self.connector.run("clean_up")
        self.assertEqual(blueprint.uses[0].content, "brown", "the answer was no")
        self.level.answer = "YES"
        self.level.edit("/Game/Aether/level/v2/M_wood", "scratched")
        self.connector.run("clean_up")
        self.assertEqual(blueprint.uses[0].content, "white")
        self.assertTrue(any("it was changed since" in text for _, text in self.said))
        left = [a.content for p, a in self.level.assets.items() if "M_wood" in p and a.content]
        self.assertEqual(sorted(left), ["scratched", "white"])
        self.send()
        self.assertEqual((self.conflicts(), self.said[0][1]), ([], "Aether: level: 0 new, 0 changed, 0 deleted"))
        # What was undone must not come back through this.
        self.scene.materials["wood"] = "green"
        self.send()
        self.level.undo()
        self.connector.run("clean_up")
        self.assertEqual(self.shown("Barrel")[1], ["white"])
        self.assertTrue(any("last import was undone" in text for _, text in self.said))

    def unload(self, label):
        actor = self.level.called(label)
        self.level.actors.remove(actor)
        self.level.away.append(actor)
        return actor

    def test_actors_that_are_not_loaded_are_not_deleted(self):
        self.level.partition = True
        self.send()
        lamp = self.unload("Lamp")
        self.scene.things["1"]["place"] = [7, 0, 0]
        self.send()
        self.assertEqual((self.conflicts(), self.level.away), ([], [lamp]), "nothing is wanted of it")
        self.assertEqual(len(self.level.actors), 2)
        # Aether changes it, so it is loaded.
        self.scene.things["3"]["light"] = 9
        self.send()
        self.assertEqual(self.level.away, [])
        self.assertIn(lamp, self.level.actors)
        self.assertAlmostEqual(lamp.root_component.values["intensity"], 9 * 12.566)
        # Unreal does not do it. Then the change waits for somebody who does.
        self.unload("Lamp")
        self.level.loads = False
        self.scene.things["3"]["light"] = 11
        for _ in range(2):
            self.send()
            self.assertEqual((self.conflicts(), self.level.away), ([], [lamp]))
            self.assertTrue(any("Lamp: it is not loaded, so its changes wait" in text for _, text in self.said))
        self.connector.run("fetch")
        self.assertIn("nothing new", self.said[-1][1])
        self.level.actors.append(self.level.away.pop())
        self.connector.run("fetch")
        self.assertAlmostEqual(lamp.root_component.values["intensity"], 11 * 12.566)
        self.said.clear()
        self.connector.run("fetch")
        self.assertIn("nothing new", self.said[-1][1])
        # Deleted in Aether while it is away, and really deleted.
        self.unload("Lamp")
        del self.scene.things["3"]
        self.send()
        self.assertEqual(self.level.away, [lamp])
        self.level.away = []
        self.send()
        self.assertEqual(self.conflicts(), [])
        self.assertEqual({a.label for a in self.level.actors}, {"Barrel", "Lid"})

    def test_sublevels_that_are_closed(self):
        self.send()
        lamp = self.level.called("Lamp")
        is_open = [True]
        package = "/Game/Lights"
        self.level.streaming_levels = [types.SimpleNamespace(
            is_level_loaded=lambda: is_open[0], get_world_asset_package_fname=lambda: package)]
        lamp.home = package + ".Lights"
        self.send()
        is_open[0] = False
        self.level.actors.remove(lamp)
        self.scene.things["3"]["light"] = 9
        self.send()
        self.assertEqual((self.conflicts(), len(self.level.actors)), ([], 2))
        self.assertTrue(any("Lamp: it is not loaded" in text for _, text in self.said))
        # The same level, open and without the lamp: now somebody deleted it.
        is_open[0] = True
        self.send()
        self.assertEqual(len(self.conflicts()), 1)

    def test_soft_bodies_play_their_recording(self):
        flag = self.scene.add("5", "Flag", mesh="cloth", soft_body={"mass": 1}, recording="Flag_5_Soft",
                              clip=["Flag_5_Soft", "waves"], **{"as": "skin"})
        self.send()
        root = self.level.called("Flag").root_component

        def clip():
            return root.values["animation_data"].values["anim_to_play"].content

        self.assertEqual((clip(), root.values["animation_data"].values["saved_looping"]), ("waves", False))
        self.assertIn(("bad", "Aether: level: Flag: its soft body plays a recording, and reacts to nothing in Unreal"),
                      self.said)
        self.send()
        self.assertIn("0 new, 0 changed", self.said[0][1])
        # Somebody lets it repeat, and the wind turns.
        root.values["animation_data"].values["saved_looping"] = True
        flag.update(mesh="cloth 2", clip=["Flag_5_Soft", "storm"])
        self.scene.others = "1"
        self.send()
        self.assertEqual(self.conflicts(), [])
        self.assertEqual((clip(), root.values["skeletal_mesh_asset"].content), ("storm", "cloth 2"))
        self.assertIs(root.values["animation_data"].values["anim_to_play"].uses[0], root.values["skeletal_mesh_asset"])
        self.assertTrue(root.values["animation_data"].values["saved_looping"])
        self.level.undo()
        self.assertEqual((clip(), root.values["skeletal_mesh_asset"].content), ("waves", "cloth"))

    def test_which_files_are_versions_of_each_other(self):
        data, notes = self.scene.files("Town")
        for stem, count in (("Town", 3), ("Town 2", 3), ("Village", 6)):
            self.put(stem + ".aether.json", notes)
            self.put(stem + ".glb", data)
            self.connector.run("fetch")
            self.assertEqual(len(self.level.actors), count, stem)

    def test_notes_that_aether_wrote_are_understood(self):
        # Aether's own tests write the same file.
        with open(os.path.join(test_connector.HERE, "game.aether.json"), "rb") as file:
            data = file.read()
        notes = json.loads(data)
        scene = [{"label": t["node"]} for t in notes["things"]]
        for one in scene:
            if one["label"] in notes["assets"]:
                one.update(mesh=[one["label"], "m"], material=["M_" + one["label"], "x"])
        self.put("game.aether.json", data)
        self.put("game.glb", glb(scene=scene))
        self.connector.run("fetch")
        self.assertIn("new, 0 changed", self.said[0][1])
        kinds = {type(a) for a in self.level.actors}
        self.assertLessEqual({PhysicsConstraintActor, AmbientSound, Character}, kinds)
        self.assertFalse(self.level.called("Hidden").values["hidden"] is False)

    def test_damaged_notes_change_nothing(self):
        self.send()
        before = list(self.level.actors)
        data, notes = self.scene.files()
        good = json.loads(notes)
        for bad in (b"{", b"[]", b'{"format": 2}', json.dumps({**good, "things": good["things"] * 2}).encode(),
                    json.dumps({**good, "sounds": [{"name": "x", "file": "AAAA"}]}).encode()):
            self.put("level.aether.json", bad)
            self.versions += 1
            os.utime(self.put("level.glb", data), (self.versions * 10,) * 2)
            self.said.clear()
            self.connector.run("fetch")
            self.assertEqual([kind for kind, _ in self.said], ["bad"], bad[:40])
            self.assertEqual(self.level.actors, before)

    from fake_unreal import StaticMeshActor as Mesh


# The tests of the other file run there.
for name in [n for n in dir(test_connector.Editor) if n.startswith("test_")]:
    if name not in vars(Bring):
        setattr(Bring, name, None)
del name

if __name__ == "__main__":
    unittest.main()
