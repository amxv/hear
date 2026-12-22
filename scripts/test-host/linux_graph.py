"""Plays sound into the private PipeWire session and looks at its graph.

Shared by the Linux live tests.
"""

import json
import signal
import subprocess
import time

from harness import parse


def play(path):
    return subprocess.Popen(["paplay", "--device=hear_test", str(path)])


def streams():
    """The capture streams in the graph."""
    dump = json.loads(subprocess.check_output(["pw-dump"]))
    props = [(o.get("info") or {}).get("props") or {} for o in dump]
    return [p.get("node.name") for p in props if p.get("media.class") == "Stream/Input/Audio"]


def released():
    """Whether every capture stream is gone, allowing the graph a moment."""
    for _ in range(20):
        if not streams():
            return True
        time.sleep(0.05)
    return False


def rest(child):
    """Waits for hear. Returns its remaining events and its stderr."""
    out, err = child.communicate(timeout=60)
    return [parse(line) for line in out.splitlines()], err


def interrupt(child):
    """Presses Ctrl-C. Returns how long hear took to end."""
    sent = time.monotonic()
    child.send_signal(signal.SIGINT)
    child.wait(timeout=10)
    return round(time.monotonic() - sent, 3)
