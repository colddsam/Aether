"""Runs the checks inside Unity that need nobody to look at them.

    python integrations/unity/check.py --unity "C:/Program Files/Unity/Hub/Editor/6000.3.1f1/Editor/Unity.exe"

Makes a new, empty project in a folder of its own, puts the package of this repository into it, and
runs its tests without windows, in the built-in render pipeline. Unity needs a license on this computer. The folder keeps the log and
`results.xml`, and is never deleted by this script.
"""

import argparse
import json
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ElementTree
from pathlib import Path

PACKAGE = Path(__file__).resolve().parent / "com.colddsam.aether"


def make_project(folder):
    """Only the package and what its tests need."""
    (folder / "Assets").mkdir(parents=True)
    (folder / "Packages").mkdir()
    wanted = {
        "com.colddsam.aether": "file:" + PACKAGE.as_posix(),
        "com.unity.test-framework": "1.6.0",
    }
    manifest = {"dependencies": wanted, "testables": ["com.colddsam.aether"]}
    (folder / "Packages" / "manifest.json").write_text(json.dumps(manifest, indent=2), "utf-8")


def command(unity, folder):
    """`-quit` must not be there, or Unity ends before the tests do."""
    return [
        str(unity), "-batchmode", "-projectPath", str(folder), "-runTests", "-testPlatform",
        "EditMode", "-testResults", str(folder / "results.xml"), "-logFile", str(folder / "unity.log"),
    ]


def read_results(path):
    """Names of all tests, each with what went wrong or `None`."""
    results = {}
    for case in ElementTree.parse(path).getroot().iter("test-case"):
        message = case.find("failure/message")
        is_good = case.get("result") == "Passed"
        text = "" if message is None else (message.text or "").strip()
        results[case.get("name")] = None if is_good else text or case.get("result")
    return results


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--unity", type=Path, required=True, help="Unity's program")
    parser.add_argument("--folder", type=Path, help="a folder that does not exist yet")
    args = parser.parse_args(arguments)
    if not args.unity.is_file():
        parser.error(f"{args.unity} is not there")
    folder = args.folder or Path(tempfile.mkdtemp(prefix="aether-unity-")) / "project"
    if folder.exists():
        parser.error(f"{folder} exists already")
    make_project(folder)
    print(f"Unity works in {folder}. The first time takes some minutes.", flush=True)
    code = subprocess.run(command(args.unity, folder), check=False).returncode
    results = folder / "results.xml"
    if not results.is_file():
        print(f"Unity ended with {code} and ran no tests. See {folder / 'unity.log'}")
        return 2
    cases = read_results(results)
    for name, problem in cases.items():
        print(f"{'PASS' if problem is None else 'FAIL'}  {name}" + (f": {problem}" if problem else ""))
    return 0 if cases and not any(cases.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
