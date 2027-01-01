"""Uses a download of Aether like somebody who has just unpacked it.

check_download.py check <ARCHIVE> <EXPORTS>  Export the example for every platform, start the
                                             editor, and play the game of this platform
check_download.py play <EXPORTED GAME>       Only play a game, which another computer exported

The programs do not get to see any tools of this computer, such as compilers.
"""

import base64
import itertools
import json
import os
import platform
import queue
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import zipfile
from pathlib import Path

TARGETS = {
    "windows-x64": "*.zip",
    "linux-x64": "*.tar.gz",
    "linux-arm64": "*.tar.gz",
    "macos-universal": "*.zip",
    "web-wasm": "*.zip",
    "android-apk": "*.apk",
    "android-aab": "*.aab",
    "ios-project": "game/*.xcodeproj/project.pbxproj",
}
SYSTEM = platform.system()
SECONDS = 10
# Processors draw the pictures on most of these computers, which takes time.
PATIENCE = 300


def bare_environment():
    env = dict(os.environ)
    for name in list(env):
        if name.startswith(("ANDROID_", "JAVA_HOME", "CARGO", "RUST")):
            del env[name]
    if SYSTEM == "Windows":
        root = env["SYSTEMROOT"]
        env["PATH"] = f"{root}\\System32;{root}"
    else:
        env["PATH"] = "/usr/bin:/bin"
    return env


def unpack(archive, folder):
    """With the usual programs, since they decide what users get."""
    folder.mkdir(parents=True)
    if SYSTEM == "Darwin" and archive.suffix == ".zip":
        subprocess.run(["ditto", "-x", "-k", archive, folder], check=True)
    elif SYSTEM != "Windows" and archive.suffix == ".zip":
        subprocess.run(["unzip", "-q", archive, "-d", folder], check=True)
    elif archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as file:
            file.extractall(folder)
    elif SYSTEM == "Windows":
        with tarfile.open(archive) as file:
            file.extractall(folder, filter="data")
    else:
        subprocess.run(["tar", "-xzf", archive, "-C", folder], check=True)


def only(folder, pattern):
    found = [p for p in folder.glob(pattern) if p.is_file()]
    if len(found) != 1:
        sys.exit(f"Expected one {pattern} in {folder}, found {found}")
    return found[0]


def play(game, env):
    """Lets a game play by itself, and checks what it reports."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        folder = Path(folder) / "My Games äö"
        unpack(game, folder)
        if SYSTEM == "Windows":
            program = only(folder, "**/*.exe")
        elif SYSTEM == "Darwin":
            program = only(folder, "*.app/Contents/MacOS/*")
        else:
            pak = only(folder, "**/*.aetherpak")
            program = only(pak.parent, pak.stem)
        if not os.access(program, os.X_OK):
            sys.exit(f"{program} cannot be started")
        command = [str(program), "--soak-test", str(SECONDS), "--size", "640x360"]
        # Not in the folder of the game: it has to find its files anyway.
        run = subprocess.run(
            command, env=env, cwd=tempfile.gettempdir(), stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, encoding="utf-8", errors="replace", timeout=PATIENCE,
        )
    print(run.stderr)
    lines = [line for line in run.stdout.splitlines() if "{" in line]
    reports = [json.loads(line[line.index("{"):]) for line in lines]
    print("\n".join(lines[:1] + lines[-2:]))
    problems = [r for r in reports if r.get("errors") or r.get("panics")]
    if run.returncode != 0 or not reports or problems:
        sys.exit(f"The game failed with code {run.returncode}: {problems}")
    if not any("summary" in line for line in lines):
        sys.exit("The game did not play to the end")
    print(f"{game.name} works", flush=True)


def start_editor(aether, env, picture):
    """Opens the example in the editor and has it draw a picture, through its MCP server."""
    program = aether / ("aether_editor.exe" if SYSTEM == "Windows" else "aether_editor")
    command = [str(program), "--mcp-stdio", str(aether / "examples" / "coin_hunt.aether")]
    editor = subprocess.Popen(
        command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8"
    )
    answers = queue.Queue()

    def listen():
        for line in editor.stdout:
            answers.put(json.loads(line))
        answers.put(None)

    threading.Thread(target=listen, daemon=True).start()

    def send(message):
        editor.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        editor.stdin.flush()

    numbers = itertools.count(1)

    def ask(method, params):
        """Asks again while the editor is too busy to answer. It gives up on each request after 30
        seconds, and slow computers need longer to start it. Only for requests that change nothing.
        """
        end = time.monotonic() + PATIENCE
        while True:
            number = next(numbers)
            send({"id": number, "method": method, "params": params})
            while True:
                answer = answers.get(timeout=PATIENCE)
                if answer is None:
                    sys.exit("The editor closed")
                if answer.get("id") == number:
                    break
            if "error" not in answer and not answer["result"].get("isError"):
                return answer["result"]
            if "did not answer within" not in json.dumps(answer) or time.monotonic() > end:
                sys.exit(f"The editor failed: {answer}")
            print("The editor is still busy", flush=True)

    try:
        client = {"name": "check", "version": "1"}
        about = {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client}
        ask("initialize", about)
        send({"method": "notifications/initialized"})
        ask("tools/call", {"name": "scene_inspect", "arguments": {}})
        size = {"width": 640, "height": 360}
        result = ask("tools/call", {"name": "viewport_capture", "arguments": size})
        image = next(c["data"] for c in result["content"] if c["type"] == "image")
        picture.write_bytes(base64.b64decode(image))
        print("The editor works", flush=True)
    finally:
        editor.kill()
        editor.wait()


def check(archive, exports):
    env = bare_environment()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        folder = Path(folder) / "Aether äö"
        unpack(archive, folder)
        aether = folder / "aether"
        program = aether / ("aether.exe" if SYSTEM == "Windows" else "aether")
        scene = aether / "examples" / "coin_hunt.aether"

        def run(*arguments):
            subprocess.run([str(program), *map(str, arguments)], env=env, check=True)

        run("targets")
        for target, pattern in TARGETS.items():
            print(f"::group::{target}", flush=True)
            run("build", "--target", target, "--release", "--out", exports, scene)
            only(exports / target, pattern)
            print("::endgroup::", flush=True)
        # Games that report how they run, for this computer and for others to play.
        for target in ["windows-x64", "linux-x64", "linux-arm64", "macos-universal"]:
            options = ["--release", "--telemetry", "--out", exports / "test"]
            run("build", "--target", target, *options, scene)
        start_editor(aether, env, exports / "editor.png")
    own = {"Windows": "windows-x64", "Darwin": "macos-universal", "Linux": "linux-x64"}[SYSTEM]
    play(only(exports / "test" / own, TARGETS[own]), env)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    match sys.argv[1:]:
        case ["check", archive, exports]:
            exports = Path(exports).absolute()
            exports.mkdir(parents=True, exist_ok=True)
            check(Path(archive).absolute(), exports)
        case ["play", game]:
            play(Path(game).absolute(), bare_environment())
        case _:
            sys.exit(__doc__)
