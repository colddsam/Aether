"""Runs the checks inside Unreal that need nobody to look at them.

    python integrations/unreal/check.py --editor "C:/Program Files/Epic Games/UE_5.8/Engine/Binaries/Win64/UnrealEditor-Cmd.exe"

Makes a new, empty project in a folder of its own, puts the plugin of this repository into it, and
runs `checks_inside.py`. The folder keeps the log and `results.json`, and is never deleted by this
script.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def make_project(folder):
    """Returns its file. The plugins that the connector needs are turned on by itself."""
    folder.mkdir(parents=True, exist_ok=True)
    plugin = folder / "Plugins" / "AetherConnector"
    shutil.copytree(HERE / "AetherConnector", plugin, ignore=shutil.ignore_patterns("__pycache__"))
    wanted = [{"Name": "AetherConnector", "Enabled": True}]
    project = folder / "AetherCheck.uproject"
    project.write_text(json.dumps({"FileVersion": 3, "Plugins": wanted}, indent=2), "utf-8")
    shutil.copytree(HERE / "tests" / "check", folder / "Check")
    return project


def command(editor, project):
    """The whole editor, since the importer needs more than a commandlet has."""
    script = (HERE / "checks_inside.py").as_posix()
    return [
        str(editor), str(project), f"-ExecutePythonScript={script}", "-unattended", "-nosplash",
        "-nop4", "-stdout", f"-abslog={project.parent / 'unreal.log'}",
    ]


def read_results(path):
    """Names of all checks, each with what went wrong or `None`, and the version of Unreal."""
    found = json.loads(path.read_text("utf-8"))
    return found["checks"], found["unreal"]


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--editor", type=Path, required=True, help="UnrealEditor-Cmd")
    parser.add_argument("--folder", type=Path, help="a folder that does not exist yet")
    args = parser.parse_args(arguments)
    if not args.editor.is_file():
        parser.error(f"{args.editor} is not there")
    folder = args.folder or Path(tempfile.mkdtemp(prefix="aether-unreal-")) / "project"
    if folder.exists():
        parser.error(f"{folder} exists already")
    project = make_project(folder)
    print(f"Unreal works in {folder}. The first time takes many minutes.", flush=True)
    environment = {**os.environ, "AETHER_CHECK": str(folder / "Check")}
    code = subprocess.run(command(args.editor, project), env=environment, check=False).returncode
    results = folder / "Check" / "results.json"
    if not results.is_file():
        print(f"Unreal ended with {code} and wrote no results. See {folder / 'unreal.log'}")
        return 2
    checks, version = read_results(results)
    print(f"Unreal {version}")
    for name, problem in checks.items():
        print(f"{'PASS' if problem is None else 'FAIL'}  {name}" + (f"\n{problem}" if problem else ""))
    return 0 if checks and not any(checks.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
