"""The plugin with a module that only plays Unreal. It shows that our own steps are right, not that
Unreal does what we expect of it. Run it with `python -m unittest discover integrations/unreal/tests`.
"""

import contextlib
import json
import os
import struct
import sys
import tempfile
import types
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "AetherConnector", "Content", "Python"))


def glb(size=20):
    return b"glTF" + struct.pack("<II", 2, size) + bytes(size - 12)


class Thing:
    """Something with settings, as all objects in Unreal are."""

    def __init__(self, **values):
        self.values = values

    def get_editor_property(self, name):
        if name not in self.values:
            raise Exception(f"no property {name}")
        return self.values[name]

    def set_editor_property(self, name, value):
        self.values[name] = value


class Guid:
    def __init__(self, text):
        self.text = text

    def to_string(self):
        return self.text


class Actor(Thing):
    def __init__(self, name, label, guid, **body):
        root = Thing(body_instance=Thing(**body)) if body else Thing()
        super().__init__(tags=[], actor_guid=Guid(guid), root_component=root)
        self.name, self.label = name, label

    def get_name(self):
        return self.name

    def get_path_name(self):
        return "/Game/Level." + self.name

    def get_actor_label(self):
        return self.label


class Level:
    def __init__(self):
        self.actors, self.selected, self.imports, self.count = [], [], [], 0
        self.brings, self.works = 2, True

    def get_all_level_actors(self):
        return list(self.actors)

    def get_selected_level_actors(self):
        return list(self.selected)

    def destroy_actor(self, actor):
        self.actors.remove(actor)

    def import_scene(self, folder, source, settings):
        self.imports.append((folder, os.path.basename(source), dict(settings.values)))
        for _ in range(self.brings):
            self.count += 1
            self.actors.append(Actor(f"New_{self.count}", f"New {self.count}", str(self.count)))
        return self.works

    def get_editor_world(self):
        return types.SimpleNamespace(get_name=lambda: "Harbor")


class Editor(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.saved, self.level, self.said, self.ticks = room.name, Level(), [], []
        level, u = self.level, types.ModuleType("unreal")
        u.log = lambda text: self.said.append(("good", text))
        u.log_warning = lambda text: self.said.append(("bad", text))
        u.Paths = types.SimpleNamespace(
            project_saved_dir=lambda: self.saved, convert_relative_path_to_full=lambda p: p)
        u.EditorActorSubsystem = u.UnrealEditorSubsystem = object
        u.get_editor_subsystem = lambda _: level
        u.ImportAssetParameters = u.GLTFExportOptions = Thing
        u.InterchangeManager = types.SimpleNamespace(
            create_source_data=lambda path: path, get_interchange_manager_scripted=lambda: level)
        u.ScopedEditorTransaction = lambda _: contextlib.nullcontext()
        u.Name = str
        u.register_slate_post_tick_callback = lambda f: self.ticks.append(f) or f
        u.unregister_slate_post_tick_callback = self.ticks.remove
        u.GLTFExporter = types.SimpleNamespace(export_to_gltf=self.export)
        self.menu = []
        menu = types.SimpleNamespace(add_menu_entry=lambda _, entry: self.menu.append(entry))
        main = types.SimpleNamespace(add_sub_menu=lambda *_: menu)
        tools = types.SimpleNamespace(find_menu=lambda _: main, refresh_all_widgets=lambda: None)
        u.ToolMenus = types.SimpleNamespace(get=lambda: tools)
        u.MultiBlockType = types.SimpleNamespace(MENU_ENTRY=1)
        u.ToolMenuStringCommandType = types.SimpleNamespace(PYTHON=1)

        class Entry:
            def __init__(self, name, type):
                self.name = name

            def set_label(self, text):
                self.label = text

            def set_tool_tip(self, text):
                self.tip = text

            def set_string_command(self, kind, custom, code):
                self.code = code

        u.ToolMenuEntry = Entry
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

    def test_a_second_import_replaces_the_first(self):
        self.level.actors.append(Actor("Mine", "Mine", "M"))
        self.put("house.glb", glb())
        self.put("tree & co.glb", glb())
        self.connector.run("fetch")
        self.assertEqual(len(self.level.actors), 5)
        folders = [folder for folder, _, _ in self.level.imports]
        self.assertEqual(folders, ["/Game/Aether/house", "/Game/Aether/tree___co"])
        self.assertTrue(self.level.imports[0][2]["is_automated"])
        self.connector.run("fetch")
        self.assertEqual(len(self.level.imports), 2, "nothing changed")
        self.put("house.glb", glb(24))
        self.connector.run("fetch")
        names = [a.name for a in self.level.actors]
        self.assertEqual(names, ["Mine", "New_3", "New_4", "New_5", "New_6"])
        self.assertIn("in place of 2", self.said[-1][1])

    def test_what_fails_deletes_nothing(self):
        self.put("house.glb", glb())
        self.connector.run("fetch")
        before = list(self.level.actors)
        self.level.brings, self.level.works = 0, False
        self.put("house.glb", glb(24))
        self.put("half.glb", glb()[:15])
        self.put("text.glb", b"hello, this is no model")
        self.connector.run("fetch")
        self.assertEqual(self.level.actors, before)
        self.assertEqual([kind for kind, _ in self.said[-3:]], ["bad"] * 3)
        # A name that this version of Unreal does not have.
        del self.unreal.InterchangeManager.create_source_data
        self.put("house.glb", glb(28))
        self.connector.run("fetch")
        self.assertIn("does not work as expected", self.said[-1][1])
        self.assertEqual(self.level.actors, before)

    def test_files_are_imported_once_they_are_complete(self):
        self.connector.run("watch")
        tick, clock = self.ticks[0], [100.0]
        self.connector.time = types.SimpleNamespace(monotonic=lambda: clock[0])

        def later(seconds):
            clock[0] += seconds
            tick(0.01)

        later(2)
        self.put("house.glb", glb())
        later(0.1)
        self.assertEqual(self.level.imports, [], "only once a second")
        later(1)
        self.put("house.glb", glb(24))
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
        self.level.actors += [barrel, lamp, Actor("Copy", "Copy", lamp.values["actor_guid"].text)]
        self.connector.run("send")
        self.assertEqual(sorted(os.listdir(self.outbox)), ["Harbor.actors.json", "Harbor.glb"])
        self.assertEqual(os.listdir(os.path.dirname(self.outbox)).count("to-aether"), 1)
        self.assertFalse([n for n in os.listdir(os.path.dirname(self.outbox)) if n.startswith(".new")])
        with open(os.path.join(self.outbox, "Harbor.actors.json"), encoding="utf-8") as file:
            found = json.load(file)
        # Aether's own tests read the same file.
        with open(os.path.join(HERE, "level.actors.json"), encoding="utf-8") as file:
            self.assertEqual(found, json.load(file))
        self.assertEqual(self.exported, set())
        self.assertIn(("bad", "Aether: a shader was too complex"), self.said)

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
