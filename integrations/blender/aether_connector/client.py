# SPDX-License-Identifier: GPL-3.0-or-later
"""Talks to the Aether editor on this computer. Nothing here may touch `bpy`, because it runs on
a thread of its own."""

import http.client
import json
import os
import pathlib
import queue
import sys
import threading

PROTOCOL = 1
SLOWEST = 130


class Failure(Exception):
    """With a message for the user."""


def address_file():
    """Where the editor writes its port and key while its link is on."""
    if sys.platform == "win32":
        folder = pathlib.Path(os.environ.get("LOCALAPPDATA", ""))
    elif sys.platform == "darwin":
        folder = pathlib.Path.home() / "Library"
    else:
        folder = pathlib.Path.home() / ".local" / "share"
    return folder / "Aether" / "blender-link.json"


def ask(path, body=None):
    """Sends one request and returns the answer. Raises Failure."""
    try:
        address = json.loads(address_file().read_text("utf-8"))
        port, key, protocol = int(address["port"]), str(address["key"]), address["protocol"]
    except (OSError, ValueError, KeyError, TypeError):
        raise Failure("Aether is not there. Turn on File > Blender link in Aether.") from None
    if protocol != PROTOCOL:
        raise Failure("This add-on does not fit this version of Aether.")
    # Always this computer, and past any proxy.
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=SLOWEST)
    try:
        data = None if body is None else json.dumps(body, allow_nan=False).encode("utf-8")
        headers = {"X-Aether-Key": key}
        if data is not None:
            headers["Content-Type"] = "application/json"
        connection.request("GET" if data is None else "POST", f"/blender/v1/{path}", data, headers)
        response = connection.getresponse()
        content = response.read()
    except ValueError as error:
        raise Failure(f"Something in the scene is not a number: {error}") from None
    except (OSError, http.client.HTTPException):
        raise Failure("Aether does not answer. Is it still open, and its link on?") from None
    finally:
        connection.close()
    try:
        answer = json.loads(content)
    except ValueError:
        answer = {}
    if response.status != 200:
        raise Failure(answer.get("error") or f"Aether refused with status {response.status}")
    return answer


class Worker:
    """Asks on a thread, so that Blender does not wait."""

    def __init__(self):
        self._questions, self.answers = queue.Queue(), queue.Queue()
        self._thread = threading.Thread(target=self._run, name="aether", daemon=True)
        self._thread.start()

    def ask(self, path, body=None):
        self._questions.put((path, body))

    def _run(self):
        while (question := self._questions.get()) is not None:
            try:
                self.answers.put((ask(*question), None))
            except Failure as failure:
                self.answers.put((None, failure))
            except Exception as error:  # The thread has to go on, whatever happened.
                self.answers.put((None, Failure(f"{type(error).__name__}: {error}")))

    def stop(self):
        self._questions.put(None)
        self._thread.join(timeout=2)
