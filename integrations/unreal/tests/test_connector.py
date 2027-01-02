"""The plugin with a module that only plays Unreal. It shows that our own steps are right, not that
Unreal does what we expect of it. Run it with `python -m unittest discover integrations/unreal/tests`.
"""

import json
import os
import sys
import tempfile
import types
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "AetherConnector", "Content", "Python"))
sys.path.insert(0, HERE)

import fake_unreal  # noqa: E402
from fake_unreal import Actor, Thing, glb  # noqa: E402

HOUSE = [{"label": "Wall", "mesh": ["Wall", "w"], "material": ["Brick", "b"]}, {"label": "Door"}]


class Editor(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.saved, self.said, self.ticks, self.menu = room.name, [], [], []
        self.level = fake_unreal.Level(os.path.join(room.name, "Content"))
        u = fake_unreal.module(self.level, self.saved, self.said, self.ticks, self.menu)
        u.GLTFExporter = types.SimpleNamespace(export_to_gltf=self.export)
        for name in [n for n in sys.modules if n.startswith("aether_connector")]:
            del sys.modules[name]
        sys.modules["unreal"] = self.unreal = u
        import aether_connector
        self.connector = aether_connector
        aether_connector.start()
        self.inbox = aether_connector.folder(aether_connector.FROM_AETHER)
        self.outbox = aether_connector.folder(aether_connector.TO_AETHER)

    def export(self, world, path, options, chosen):
        self.exported = chosen
        with open(path, "wb") as file:
            file.write(glb())
        return Thing(warnings=["a shader was too complex"], errors=[])

    def put(self, name, data):
        path = os.path.join(self.inbox, name)
        with open(path, "wb") as file:
            file.write(data)
        return path

    def test_every_entry_of_the_menu_does_something(self):
        self.assertEqual(len(self.menu), len(self.connector.ACTIONS))
        for entry in self.menu:
            name = entry.code.split("'")[1]
            self.assertIn(name, self.connector.ACTIONS)
            compile(entry.code, "entry", "exec")

    def put_actor(self, *args, **body):
        actor = Actor(*args, **body)
        actor.level = self.level
        self.level.actors.append(actor)
        return actor

    def test_files_go_into_folders_of_their_own(self):
        self.put_actor("Mine", "Mine", "M")
        self.put("house.glb", glb(scene=HOUSE))
        self.put("tree & co.glb", glb(scene=HOUSE))
        self.connector.run("fetch")
        self.assertEqual(len(self.level.actors), 5)
        self.assertIn("/Game/Aether/house/Wall", self.level.assets)
        self.assertIn("/Game/Aether/tree___co/Wall", self.level.assets)
        self.assertTrue(self.level.imports[0][2]["is_automated"])
        self.connector.run("fetch")
        self.assertEqual(len(self.level.imports), 2, "nothing changed")
        self.put("house.glb", glb(scene=HOUSE + [{"label": "Roof"}]))
        before = list(self.level.actors)
        self.connector.run("fetch")
        self.assertEqual(self.level.actors[:5], before, "those that were there stay the same actors")
        self.assertEqual(len(self.level.actors), 6)
        self.assertIn(("good", "Aether: house: 1 new, 0 changed, 0 deleted"), self.said)

    def test_what_fails_changes_nothing(self):
        self.put("house.glb", glb(scene=HOUSE))
        self.connector.run("fetch")
        before, assets = list(self.level.actors), set(self.level.assets)
        self.level.works = False
        self.put("house.glb", glb(scene=HOUSE[:1]))
        self.put("half.glb", glb()[:15])
        self.put("text.glb", b"hello, this is no model")
        self.connector.run("fetch")
        self.assertEqual(self.level.actors, before)
        self.assertEqual([kind for kind, _ in self.said[-3:]], ["bad"] * 3)
        # A name that this version of Unreal does not have.
        del self.unreal.InterchangeManager.create_source_data
        self.put("house.glb", glb(scene=[]))
        self.connector.run("fetch")
        self.assertIn("does not work as expected", self.said[-1][1])
        self.assertEqual(self.level.actors, before)
        self.assertLessEqual(assets, set(self.level.assets))

    def test_files_are_imported_once_they_are_complete(self):
        self.connector.run("watch")
        tick, clock = self.ticks[0], [100.0]
        self.connector.time = types.SimpleNamespace(monotonic=lambda: clock[0])

        def later(seconds):
            clock[0] += seconds
            tick(0.01)

        later(2)
        self.put("house.glb", glb(scene=HOUSE))
        later(0.1)
        self.assertEqual(self.level.imports, [], "only once a second")
        later(1)
        self.put("house.glb", glb(scene=HOUSE + HOUSE[1:]))
        later(1)
        self.assertEqual(self.level.imports, [], "it still grew")
        later(1)
        later(1)
        self.assertEqual(len(self.level.imports), 1)
        self.connector.run("watch")
        self.assertEqual(self.ticks, [])

    def test_a_level_is_sent_with_its_list(self):
        barrel = Actor("StaticMeshActor_1", "Fass für Öl", "0123456789ABCDEF0123456789ABCDEF",
                       simulate_physics=True, override_mass=True, mass_in_kg_override=20.0)
        lamp = Actor("PointLight_0", "Lamp", "FEDCBA9876543210FEDCBA9876543210")
        copy = Actor("Copy", "Copy", lamp.values["actor_guid"].text)
        door = Actor("StaticMeshActor_3", "Door", "0" * 31 + "3", simulate_physics=True, override_mass=False)
        hinge, wobbly = (fake_unreal.PhysicsConstraintActor(name, name, name) for name in ("Hinge", "Wobbly"))
        # Somebody made it the other way round: the door is the second one.
        root = hinge.root_component
        root.transform = fake_unreal.Transform((100, 200, 300))
        root.transform.rotation = fake_unreal.Vector(0, 0, 1)
        root.values.update(constraint_actor1=lamp, constraint_actor2=door)
        root.values["constraint_instance"].values["angular_rotation_offset"].roll = -40.0
        for axis in "xyz":
            getattr(root, f"set_linear_{axis}_limit")("LCM_LOCKED", 0)
        root.set_angular_swing1_limit("ACM_LOCKED", 0)
        root.set_angular_swing2_limit("ACM_LOCKED", 0)
        root.set_angular_twist_limit("ACM_LIMITED", 50)
        root.values["constraint_actor1"] = barrel
        barrel.root_component.values["body_instance"].values["simulate_physics"] = False
        wobbly.root_component.values.update(constraint_actor1=door)
        self.level.actors += [barrel, lamp, copy, door, hinge, wobbly]
        ends = self.connector.parts.to_aether(self.level.actors)[0]
        barrel.root_component.values["body_instance"].values["simulate_physics"] = True
        root.values.update(constraint_actor1=door, constraint_actor2=barrel)
        root.values["constraint_instance"].values["angular_rotation_offset"].roll = 40.0
        self.assertEqual(ends, self.connector.parts.to_aether(self.level.actors)[0])
        self.connector.run("send")
        self.assertEqual(sorted(os.listdir(self.outbox)), ["Harbor.actors.json", "Harbor.glb"])
        self.assertEqual(os.listdir(os.path.dirname(self.outbox)).count("to-aether"), 1)
        self.assertFalse([n for n in os.listdir(os.path.dirname(self.outbox)) if n.startswith(".new")])
        with open(os.path.join(self.outbox, "Harbor.actors.json"), encoding="utf-8") as file:
            found = json.load(file)
        # Aether's own tests read the same file.
        with open(os.path.join(HERE, "level.actors.json"), encoding="utf-8") as file:
            self.assertEqual(found, json.load(file))
        self.assertEqual(self.exported, {barrel, lamp, copy, door}, "no constraints")
        self.assertIn(("bad", "Aether: a shader was too complex"), self.said)

        self.assertIn(("bad", "Aether: these stay in Unreal: 1 joints"), self.said)

        # Not all of it is loaded.
        self.level.partition, self.level.away = True, [Actor("Far", "Far", "F")]
        self.connector.run("send")
        with open(os.path.join(self.outbox, "Harbor.actors.json"), encoding="utf-8") as file:
            self.assertIs(json.load(file)["whole"], False)
        self.assertTrue(any("1 actors are not loaded" in text for _, text in self.said))

        self.connector.run("send_selected")
        self.assertIn("nothing is selected", self.said[-1][1])
        self.level.selected = [lamp]
        self.connector.run("send_selected")
        self.assertEqual(self.exported, {lamp})

    def test_datasmith_goes_through_unreal(self):
        self.put("plant.udatasmith", b"<DatasmithUnrealScene/>")
        self.connector.run("datasmith")
        self.assertIn("turn on the plugin", self.said[-1][1])
        ended = []
        result = types.SimpleNamespace(import_succeed=True, imported_actors=[1, 2, 3])
        scene = types.SimpleNamespace(import_scene=lambda _: result, destroy_scene=lambda: ended.append(1))
        self.unreal.DatasmithSceneElement = types.SimpleNamespace(
            construct_datasmith_scene_from_file=lambda _: scene)
        self.connector.run("datasmith")
        self.assertIn("3 actors", self.said[-1][1])
        result.import_succeed = False
        self.connector.run("datasmith")
        self.assertEqual(self.said[-1][0], "bad")
        self.assertEqual(ended, [], "Unreal does that itself after an import")


if __name__ == "__main__":
    unittest.main()
