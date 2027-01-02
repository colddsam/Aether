"""The script that starts Unreal, without Unreal."""

import ast
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

import check  # noqa: E402


class CheckTest(unittest.TestCase):
    def test_the_project_has_the_plugin_and_the_scene(self):
        with tempfile.TemporaryDirectory() as room:
            project = check.make_project(Path(room) / "project")
            plugin = json.loads(project.read_text("utf-8"))["Plugins"][0]["Name"]
            self.assertTrue((project.parent / "Plugins" / plugin / (plugin + ".uplugin")).is_file())
            found = sorted(os.listdir(project.parent / "Check"))
            self.assertEqual(found, ["first.aether.json", "first.glb", "second.aether.json", "second.glb"])
            words = check.command("UnrealEditor-Cmd", project)
        script = next(w for w in words if w.startswith("-ExecutePythonScript=")).split("=", 1)[1]
        ast.parse(Path(script).read_text("utf-8"))

    def test_results_are_read(self):
        with tempfile.TemporaryDirectory() as room:
            path = Path(room) / "results.json"
            path.write_text(json.dumps({"unreal": "5.8", "checks": {"a": None, "b": "no"}}), "utf-8")
            self.assertEqual(check.read_results(path), ({"a": None, "b": "no"}, "5.8"))


if __name__ == "__main__":
    unittest.main()
