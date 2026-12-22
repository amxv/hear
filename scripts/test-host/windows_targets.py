#!/usr/bin/env python3
"""Live test of a hear binary on Windows.

usage: python -X utf8 windows_targets.py C:\\absolute\\path\\to\\hear.exe [OUTPUT_DIR]

Prints one JSON line per check and exits 1 if any check fails. What needs an
audio output is listed as unverified on a machine without one, never as
passed. HEAR_TEST_SERVICE=1 also stops and restarts the Windows Audio service,
which needs an administrator and silences the machine for a moment.
"""

import json
import os
import pathlib
import shutil
import signal
import subprocess
import time

import audio
from harness import ENV, HEAR, OUT, check, done, finish, parse, run, start

ENV.update(TMP=str(OUT), TEMP=str(OUT))
SOURCE = pathlib.Path(__file__).with_name("player.cs")
COMPILER = pathlib.Path(os.environ["WINDIR"], r"Microsoft.NET\Framework64\v4.0.30319\csc.exe")
WANTED, OTHER = OUT / "wanted-app.exe", OUT / "other-app.exe"
subprocess.run([COMPILER, "/nologo", f"/out:{WANTED}", SOURCE], check=True)
shutil.copy(WANTED, OTHER)
audio.write_tone(OUT / "wanted.wav", 6, [1000, 1000])
audio.write_tone(OUT / "other.wav", 6, [2300, 2300])
audio.write_tone(OUT / "short.wav", 1, [1000, 1000])


def unverified(name, **facts):
    print(json.dumps({"check": name, "unverified": True, **facts}), flush=True)


def play(program, *args):
    player = subprocess.Popen([program, *map(str, args)])
    time.sleep(1)
    return player


def stop(*players):
    for player in players:
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(player.pid)], capture_output=True)
        player.wait()


def levels(clip, begin=0.5, end=1.5):
    data = audio.read(clip["path"])[0]
    part = data[int(begin * audio.RATE) : int(end * audio.RATE)]
    return {hz: round(audio.level(part, hz), 1) for hz in (1000, 2300)}


def separated(found):
    return bool(found) and found[1000] > -30 and found[2300] < found[1000] - 40


usage = subprocess.run([HEAR, "--help"], capture_output=True, text=True)
check("help", usage.returncode == 0 and "hear [SECONDS]" in usage.stdout)

status, listed = run("devices")
check("devices", status == 0, listed=listed)
outputs = listed.get("devices", [])
default = next((device for device in outputs if device["default"]), None)

player = play(WANTED)
status, listed = run("apps")
check("apps", status == 0, listed=listed)
status, error = run("1", "--device", "{0.0.0.00000000}.{none}")
check("no such device", status == 1 and error["code"] == "target_not_found", error=error)
status, error = run("1", "--app", "no-such-app")
check("no such application", status == 1 and error["code"] == "target_not_found", error=error)
if not default:
    status, error = run("1")
    check("no output", status == 1 and error["code"] == "target_not_found", error=error)

# An application that plays nothing. This needs the audio service, no output.
begun = time.monotonic()
status, error = run("7", "--app", "Wanted-App")
elapsed = time.monotonic() - begun
armed = error["code"] == "silence"
check(
    "an application that never plays is silence, on schedule",
    status == 1 and armed and error["target"]["pid"] == player.pid and abs(elapsed - 7) < 1,
    error=error,
    wallSeconds=round(elapsed, 3),
)
second = play(WANTED)
status, error = run("1", "--app", "wanted-app")
check(
    "two applications with one name",
    status == 1
    and error["code"] == "ambiguous_target"
    and {app["pid"] for app in error["candidates"]} == {player.pid, second.pid},
    error=error,
)
stop(second)

if armed:
    command = [HEAR, "30", "--pid", str(player.pid), "--events"]
    group = subprocess.CREATE_NEW_PROCESS_GROUP
    child = subprocess.Popen(command, env=ENV, stdout=-1, stderr=-1, text=True, creationflags=group)
    ready = parse(child.stdout.readline())
    time.sleep(1)
    sent = time.monotonic()
    child.send_signal(signal.CTRL_BREAK_EVENT)
    last, _ = finish(child)
    took = time.monotonic() - sent
    check(
        "interrupt ends a quiet capture",
        ready["event"] == "ready" and child.returncode == 130 and last["code"] == "interrupted" and took < 1,
        ready=ready,
        seconds=round(took, 3),
    )
    child = subprocess.Popen([HEAR, "stream", "--pid", str(player.pid)], env=ENV, stdout=-1, stderr=-1)
    begun = time.monotonic()
    received = len(child.stdout.read(3 * 48000 * 8))
    took = time.monotonic() - begun
    child.stdout.close()
    errors = child.stderr.read().decode()
    check(
        "a stream runs on time and ends with its reader",
        received == 3 * 48000 * 8 and 2.5 < took < 4 and child.wait(5) == 0 and not errors,
        seconds=round(took, 3),
        stderr=errors,
    )
    child, ready = start("watch", "--events", "--buffer", "5", "--pid", str(player.pid))
    time.sleep(2.5)
    _, state = run("status")
    status, error = run("last", "2")
    _, ended = run("stop")
    last, errors = finish(child)
    check(
        "a watch holds what its application played",
        ready["event"] == "ready"
        and state["watching"]
        and state["availableSeconds"] > 2
        and state["losses"] == 0
        and status == 1
        and error["code"] == "silence"
        and last["event"] == "complete"
        and last["pid"] == ended["pid"] == child.pid
        and child.returncode == 0,
        state=state,
        error=error,
        last=last,
    )
    child, _ = start("20", "--pid", str(player.pid), "--events")
    time.sleep(1.5)
    sent = time.monotonic()
    stop(player)
    last, _ = finish(child)
    took = time.monotonic() - sent
    check(
        "an application that exits is lost",
        child.returncode == 1 and last["code"] == "target_lost" and took < 1.5,
        error=last,
        seconds=round(took, 3),
    )
stop(player)

if default:
    status, error = run("7")
    check("an idle output is silence, on schedule", status == 1 and error["code"] == "silence", error=error)

    child, ready = start("record", "4", str(OUT / "late.wav"), "--events")
    time.sleep(1.5)
    player = play(WANTED, 0, OUT / "short.wav")
    last, _ = finish(child)
    stop(player)
    begin = audio.onset(audio.read(OUT / "late.wav")[0], 0.02) if last["event"] == "complete" else None
    check("a late sound on an idle output", begin and begin > 1.4 * audio.RATE, onset=begin, result=last)

    players = [play(WANTED, "child", 0, OUT / "wanted.wav"), play(OTHER, 0, OUT / "other.wav")]
    time.sleep(0.5)
    status, report = run("record", "2", str(OUT / "device.wav"), "--device", default["id"])
    found = levels(report["clips"][0]) if status == 0 else {}
    check("chosen device", status == 0 and min(found.values()) > -30, levels=found, result=report)
    stop(*players)
    # The parent is silent, its child plays, and an unrelated program too.
    for name, before in (("a child", ["child"]), ("the application", [])):
        players = [play(WANTED, *before, 0, OUT / "wanted.wav"), play(OTHER, 0, OUT / "other.wav")]
        status, report = run("record", "2", str(OUT / f"{name}.wav"), "--app", "wanted-app")
        found = levels(report["clips"][0]) if status == 0 else {}
        check(
            f"only {name} is recorded",
            separated(found) and report["target"]["pid"] == players[0].pid,
            levels=found,
            result=report,
        )
        stop(*players)

    player = play(WANTED, 6, OUT / "short.wav", 6, OUT / "short.wav")
    child, _ = start("record", "16", str(OUT / "idle.wav"), "--pid", str(player.pid), "--events")
    interferer = play(OTHER, 0, OUT / "other.wav")
    last, _ = finish(child)
    stop(player, interferer)
    times = None
    if last["event"] == "complete":
        data = audio.read(last["clips"][0]["path"])[0]
        first = audio.onset(data)
        again = first and audio.onset(data[first + 2 * audio.RATE :])
        times = again and [first / audio.RATE, (first + again) / audio.RATE + 2]
    check(
        "a quiet application keeps its place in time",
        times and 4 < times[0] < 6 and 6.9 < times[1] - times[0] < 7.5,
        onsets=times,
        result=last,
    )
else:
    unverified("output capture and application isolation", reason="this machine has no audio output")

if armed and os.environ.get("HEAR_TEST_SERVICE") == "1":
    player = play(WANTED)
    # Restarted at once, the service answers again but the stream is dead.
    for command in ("Stop", "Restart"):
        child, _ = start("20", "--pid", str(player.pid), "--events")
        time.sleep(1.5)
        service = ["powershell", "-NoProfile", "-Command", f"{command}-Service audiosrv -Force"]
        subprocess.run(service, check=True, capture_output=True)
        sent = time.monotonic()
        last, _ = finish(child)
        took = time.monotonic() - sent
        check(
            f"an audio service that did {command.lower()} is not silence",
            child.returncode == 1 and last["code"] == "broken_source" and took < 2,
            error=last,
            seconds=round(took, 3),
        )
        if command == "Stop":
            for args in (["devices"], ["apps"], ["1"]):
                status, error = run(*args)
                check(f"no audio service, {args[0]}", status == 1 and error["code"] == "unsupported", error=error)
            subprocess.run(["net", "start", "audiosrv"], check=True, capture_output=True)
    stop(player)
done()
