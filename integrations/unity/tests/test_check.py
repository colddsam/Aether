"""The script that starts Unity, without Unity."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import check  # noqa: E402

RESULTS = """<test-run><test-suite><test-suite>
<test-case name="Good" result="Passed"/>
<test-case name="Bad" result="Failed"><failure><message> no door </message></failure></test-case>
<test-case name="Skipped" result="Skipped"/></test-suite></test-suite></test-run>"""


class CheckTest(unittest.TestCase):
    def test_the_project_has_the_package_and_its_tests(self):
        with tempfile.TemporaryDirectory() as folder:
            project = Path(folder) / "project"
            check.make_project(project)
            manifest = json.loads((project / "Packages" / "manifest.json").read_text("utf-8"))
        source = manifest["dependencies"]["com.colddsam.aether"]
        self.assertTrue(Path(source.removeprefix("file:"), "package.json").is_file())
        self.assertEqual(manifest["testables"], ["com.colddsam.aether"])

    def test_unity_does_not_quit_before_the_tests(self):
        words = check.command("Unity", Path("project"))
        self.assertIn("-runTests", words)
        self.assertNotIn("-quit", words)

    def test_only_passed_tests_are_good(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "results.xml"
            path.write_text(RESULTS, "utf-8")
            results = check.read_results(path)
        self.assertEqual(results, {"Good": None, "Bad": "no door", "Skipped": "Skipped"})


if __name__ == "__main__":
    unittest.main()
