#!/usr/bin/env python3
"""Test of hear now on Windows, with players that use the system's media controls.

usage: python -X utf8 windows_players.py C:\\absolute\\path\\to\\hear.exe [OUTPUT_DIR]

Prints one JSON line per check and exits 1 if any check fails. Close all other
players first.
"""

import ctypes
import json
import os
import pathlib
import subprocess
import time

from harness import ENV, OUT, check, done, run

ENV.update(TMP=str(OUT), TEMP=str(OUT))
SCRIPT = pathlib.Path(__file__).with_name("windows_player.ps1")
SHELL = pathlib.Path(os.environ["WINDIR"], r"System32\WindowsPowerShell\v1.0\powershell.exe")
TRACK = {
    "state": "Playing",
    "title": "Title é",
    "artist": "One",
    "album": "Album",
    "albumArtist": "All",
    "track": 4,
    "position": 61.5,
    "duration": 200,
}


def player():
    command = [SHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", SCRIPT]
    return subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)


def show(child, **said):
    child.stdin.write(json.dumps(said) + "\n")
    child.stdin.flush()
    line = child.stdout.readline()
    assert line == "shown\n", f"the player said {line!r} and ended with {child.poll()}"
    time.sleep(1)


def now():
    begun = time.monotonic()
    status, result = run("now")
    return status, result, round(time.monotonic() - begun, 3)


def suspend(child, freeze=True):
    system = ctypes.WinDLL("ntdll")
    handle = ctypes.c_void_p(int(child._handle))
    (system.NtSuspendProcess if freeze else system.NtResumeProcess)(handle)


status, result, took = now()
check("no player", status == 0 and result["players"] == [], result=result, seconds=took)

first = player()
show(first, **TRACK)
status, result, took = now()
time.sleep(1)
_, later, _ = now()
found = result["players"][0] if status == 0 and result["players"] else {}
moved = later["players"][0]["positionSeconds"] - found["positionSeconds"] if found else None
check(
    "playing, with every detail",
    found
    and [found[key] for key in ("title", "artist", "album", "albumArtist", "trackNumber", "state")]
    == ["Title é", "One", "Album", "All", 4, "playing"]
    and found["provider"] == "mediaControls"
    and found["current"]
    and found["durationSeconds"] == 200
    and 62 < found["positionSeconds"] < 70
    and 0.9 < moved < 2.5,
    result=result,
    moved=moved,
    seconds=took,
)
show(first, **{**TRACK, "state": "Paused"})
_, result, _ = now()
found = result["players"][0]
check(
    "paused, where it was",
    found["state"] == "paused" and found["positionSeconds"] == 61.5 and found["title"] == "Title é",
    result=result,
)
show(first, state="Playing", title="Only a title")
_, result, _ = now()
found = result["players"][0]
check(
    "details missing",
    found["title"] == "Only a title" and [found[key] for key in ("artist", "album", "trackNumber")] == [None] * 3,
    result=result,
)
show(first, **{**TRACK, "state": "Stopped"})
_, result, _ = now()
check("stopped", result["players"][0]["state"] == "stopped" and result["players"][0]["title"] is None, result=result)

show(first, **TRACK)
second = player()
show(second, **{**TRACK, "title": "Another"})
_, result, _ = now()
check(
    "two players at once are a choice",
    {found["title"] for found in result["players"]} == {"Title é", "Another"}
    and not any(found["current"] for found in result["players"]),
    result=result,
)
show(second, **{**TRACK, "title": "Another", "state": "Paused"})
_, result, _ = now()
check(
    "the one that plays is current",
    [(found["title"], found["current"]) for found in result["players"]] == [("Title é", True), ("Another", False)],
    result=result,
)
suspend(second)
status, result, took = now()
# Windows itself hangs then, so the other player can stay hidden.
found = [(player["title"], player["current"]) for player in result.get("players", [])]
check(
    "a frozen player beside one that plays",
    took < 5 and (("Title é", True) in found or result.get("code") == "timeout"),
    hidden=("Title é", True) not in found,
    result=result,
    seconds=took,
)
suspend(second, False)
second.kill()
second.wait()

suspend(first)
status, result, took = now()
# Windows itself may answer for a player, with what it last heard.
answered = status == 0 and result["players"][0]["title"] == "Title é"
check("a frozen player", took < 5 and (answered or result.get("code") == "timeout"), status=status, result=result, seconds=took)
suspend(first, False)
first.kill()
first.wait()
for _ in range(20):
    status, result, _ = now()
    if status == 0 and not result["players"]:
        break
    time.sleep(0.5)
check("closed", status == 0 and result["players"] == [], result=result)
done()
