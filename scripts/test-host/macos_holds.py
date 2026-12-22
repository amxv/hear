#!/usr/bin/env python3
"""Live test of sound that hear misses on a Mac because it is held up, and of
pauses that must not be taken for that.

usage: uv run --with jsonschema macos_holds.py /absolute/path/to/hear [OUTPUT_DIR]

See macos_host.py for what it does to a Mac someone uses. Suspends only hear
itself, as Ctrl-Z does. It records the default output for two seconds at a time and saves
nothing of it. Prints one JSON line per check and exits 1 if any check fails.
"""

import re
import signal
import subprocess
import time

import audio
from harness import OUT, check, done, finish, parse, run, start
from macos_host import PLAYER, check_unchanged, go, play, stop, state

RATE = audio.RATE
noise = audio.Noise(OUT / "noise.pcm", 60, loudest=500, channels=1)


def hold(child, seconds):
    child.send_signal(signal.SIGSTOP)
    time.sleep(seconds)
    child.send_signal(signal.SIGCONT)


def lost(error):
    """The milliseconds that an error says were lost."""
    found = re.search(r"lost (\d+) frames", error.get("message", ""))
    return found and round(int(found[1]) * 1000 / RATE)


before = state()
player = play(PLAYER, f"loop={OUT / 'noise.pcm'}")
time.sleep(0.5)
app = ["--pid", str(player.pid)]

for kind, selector in (("app", app), ("output", [])):
    runs = []
    for millis in (20, 60, 100, 300, 1000):
        child, _ = start("record", "2", str(OUT / "held.wav"), *selector, "--events")
        time.sleep(0.8)
        hold(child, millis / 1000)
        last, _ = finish(child)
        (OUT / "held.wav").unlink(missing_ok=True)
        runs.append([millis, last.get("code", last["event"]), lost(last)])
    check(
        f"{kind}: sound missed while hear is held is a loss of that length",
        all(code == "discontinuity" and length and abs(length - millis) < 40 for millis, code, length in runs),
        runs=runs,
    )

path = OUT / "whole.wav"
status, report = run("record", "5", str(path), *app)
missing = noise.missing(audio.samples(path)) if status == 0 else None
check("a recording without a hold is whole", missing == 0, missing=missing, result=report)

child, _ = start("watch", *app, "--events")
time.sleep(2)
hold(child, 0.3)
time.sleep(1.5)
status, early = run("last", "3", str(OUT / "early.wav"))
path = OUT / "after.wav"
status_late, late = run("last", "1", str(path))
run("stop")
events = [parse(line) for line in child.communicate(timeout=10)[0].splitlines()]
losses = [event for event in events if event["event"] == "loss"]
missing = noise.missing(audio.samples(path)) if status_late == 0 else None
check(
    "a watch drops what came before a hold",
    len(losses) == 1 and early.get("code") == "insufficient_history" and missing == 0,
    losses=losses,
    early=early,
    late=late if status_late else missing,
)
stop(player)

# An application that is quiet, and then plays only while hear is stopped.
results = {}
for name, step in (("nothing", "line=1"), ("zeros", "zero=2")):
    player = play(PLAYER, step, "tone=1000,0.5", "rest=30")
    child, _ = start("wait", "--timeout", "4", "--pid", str(player.pid), "--events")
    time.sleep(1.2)
    child.send_signal(signal.SIGSTOP)
    if name == "nothing":
        go(player)
    else:
        player.stdout.readline()
    time.sleep(1.5)
    child.send_signal(signal.SIGCONT)
    last, _ = finish(child)
    results[name] = [child.returncode, last.get("code", last)]
    stop(player)
check(
    "sound that a quiet application played during a hold is not silence",
    all(result == [1, "discontinuity"] for result in results.values()),
    results=results,
)

# Pauses are pauses, within one process and between the children of one.
pauses = [step for rest in (0.05, 0.2, 0.6) for step in ("tone=1000,0.5", f"rest={rest}")]
script = f"while :; do {PLAYER} play tone=1000,0.4 >/dev/null; done"
for name, command in (("one process", [PLAYER, "play", *pauses, "tone=1000,30"]), ("children", ["bash", "-c", script])):
    player = subprocess.Popen(command, stdout=subprocess.DEVNULL)
    time.sleep(0.3)
    path = OUT / "pauses.wav"
    status, report = run("record", "6", str(path), "--pid", str(player.pid))
    gaps = 0
    if status == 0:
        data = audio.samples(path)
        silent = [not any(data[at : at + RATE // 100]) for at in range(0, len(data), RATE // 100)]
        gaps = sum(now and not earlier for earlier, now in zip(silent, silent[1:]))
        path.unlink()
    stop(player)
    subprocess.run(["pkill", "-f", str(PLAYER)])
    check(f"short pauses of {name} are no loss", status == 0 and gaps > 1, pauses=gaps, result=report)

check_unchanged(before)
done()
