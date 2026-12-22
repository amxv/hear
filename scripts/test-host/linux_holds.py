#!/usr/bin/env python3
"""Live test of sound that hear misses because it is held up, and of pauses that
must not be taken for that.

usage: linux-session.sh python3 linux_holds.py /absolute/path/to/hear [OUTPUT_DIR]

Takes the processor away from the one thread of hear that receives audio, which
needs sudo without a password and four processors, and stops hear as a whole.
Prints one JSON line per check and exits 1 if any check fails.
"""

import json
import os
import pathlib
import re
import signal
import subprocess
import sys
import threading
import time

import audio
from harness import HEAR, OUT, check, done, finish, parse, run, start

SESSION = pathlib.Path(os.environ["HEAR_SESSION_DIR"])
RATE = audio.RATE
noise = audio.Noise(OUT / "noise.wav", 60)
audio.write_tone(OUT / "short.wav", 0.4, [1000, 1000])
# Keeps a processor from everyone else on it.
HOG = "import sys, time; end = time.monotonic() + float(sys.argv[1])\nwhile time.monotonic() < end: pass"
FREE, OWN, TAKEN = {0, 1}, {2}, {3}


def play():
    # PipeWire works in blocks of 512 frames then, about 11 ms.
    player = subprocess.Popen(["paplay", "--device=hear_test", "--latency-msec=60", OUT / "noise.wav"])
    time.sleep(0.5)
    return player


def stop(player):
    player.kill()
    player.wait()


def freeze(child, seconds):
    """Holds up only the thread of hear that receives audio."""
    for task in pathlib.Path(f"/proc/{child.pid}/task").iterdir():
        receives = "data-loop" in (task / "comm").read_text()
        os.sched_setaffinity(int(task.name), TAKEN if receives else OWN)
    time.sleep(0.1)
    hog = ["sudo", "-n", "chrt", "--fifo", "98", "taskset", "--cpu-list", "3", sys.executable, "-c", HOG]
    subprocess.run([*hog, str(seconds)], check=True)


def suspend(child, seconds):
    """Holds up all of hear, as Ctrl-Z does."""
    child.send_signal(signal.SIGSTOP)
    time.sleep(seconds)
    child.send_signal(signal.SIGCONT)


def lost(error):
    """The milliseconds that an error says were lost."""
    found = re.search(r"lost (\d+) frames", error.get("message", ""))
    return found and round(int(found[1]) * 1000 / RATE)


ways = [("hear", suspend)]
if len(os.sched_getaffinity(0)) >= 4 and subprocess.run(["sudo", "-n", "true"], capture_output=True).returncode == 0:
    ways.append(("the receiving thread", freeze))
    # Nothing else may run on the processor that is taken away.
    for name in ("pipewire", "wireplumber", "pipewire-pulse"):
        for task in pathlib.Path(f"/proc/{(SESSION / f'{name}.pid').read_text().strip()}/task").iterdir():
            os.sched_setaffinity(int(task.name), FREE)
    os.sched_setaffinity(0, FREE)
else:
    print(json.dumps({"skipped": "holding up one thread, which needs four processors and sudo without a password"}))

player = play()
targets = {"device": ["--device", "hear_test"], "app": ["--pid", str(player.pid)]}
for way, hold in ways:
    for kind, selector in targets.items():
        runs = []
        for millis in (30, 60, 200, 600):
            child, _ = start("record", "2", str(OUT / "held.wav"), *selector, "--events")
            time.sleep(0.8)
            hold(child, millis / 1000)
            last, _ = finish(child)
            runs.append([millis, last.get("code", last["event"]), lost(last)])
            (OUT / "held.wav").unlink(missing_ok=True)
        # The machine may stall as well, and the first loss ends a recording. So one can
        # be shorter than the hold, but not all of them, and none much longer.
        check(
            f"{kind}: sound missed while {way} is held is a loss of that length",
            all(code == "discontinuity" and length and length - millis < 60 for millis, code, length in runs)
            and any(length - millis > -25 for millis, _, length in runs[2:]),
            runs=runs,
        )

    # The live commands agree.
    child, _ = start("watch", *targets["app"], "--events")
    time.sleep(2)
    hold(child, 0.4)
    time.sleep(1.5)
    status, early = run("last", "3", str(OUT / "early.wav"))
    path = OUT / f"after-{len(way)}.wav"
    status_late, late = run("last", "1", str(path), "--stereo")
    run("stop")
    events = [parse(line) for line in child.communicate(timeout=10)[0].splitlines()]
    losses = [event for event in events if event["event"] == "loss"]
    missing = noise.missing(audio.samples(path)) if status_late == 0 else None
    check(
        f"a watch drops what came before a hold of {way}",
        losses and early.get("code") == "insufficient_history" and missing == 0,
        losses=losses,
        early=early,
        late=late if status_late else missing,
    )
    child, _ = start("record", "--until-silence", "0.3", str(OUT / "silence.wav"), *targets["app"], "--events")
    time.sleep(1)
    hold(child, 0.6)
    last, _ = finish(child)
    check(f"a hold of {way} is not the silence that ends a recording", last.get("code") == "discontinuity", result=last)
    child, _ = start("monitor", *targets["app"], "--json")
    lines = []
    reader = threading.Thread(target=lambda: lines.extend(child.stdout))
    reader.start()
    time.sleep(1)
    hold(child, 0.4)
    time.sleep(1)
    child.send_signal(signal.SIGINT)
    child.wait(timeout=5)
    reader.join()
    seen = [event["event"] for event in map(parse, lines)]
    check(f"a monitor reports a hold of {way}", "loss" in seen and "quiet" not in seen, events=sorted(set(seen)))
stop(player)

# An application that is quiet, and then plays only while hear is stopped.
script = f"read; paplay --device=hear_test {OUT / 'short.wav'}; sleep 60"
results = {}
for name, command in (("wait", ["wait", "--timeout", "4"]), ("assert", ["assert", "--audible", "--within", "4s"])):
    player = subprocess.Popen(["bash", "-c", script], stdin=subprocess.PIPE)
    child, _ = start(*command, "--pid", str(player.pid), "--events")
    time.sleep(1.5)
    child.send_signal(signal.SIGSTOP)
    player.stdin.write(b"\n")
    player.stdin.flush()
    time.sleep(1)
    child.send_signal(signal.SIGCONT)
    last, _ = finish(child)
    results[name] = [child.returncode, last.get("code", last)]
    subprocess.run(["pkill", "-P", str(player.pid)])
    stop(player)
check(
    "sound that a quiet application played during a hold is not silence",
    all(result == [1, "discontinuity"] for result in results.values()),
    results=results,
)

# Pauses are pauses, also short ones, and also while the machine is busy.
script = f"while :; do paplay --device=hear_test {OUT / 'short.wav'}; sleep 0.0$((RANDOM % 10)); done"
for name, load in (("", 0), (" on a busy machine", 2)):
    busy = [subprocess.Popen(["sh", "-c", "while :; do :; done"]) for _ in range(load)]
    player = subprocess.Popen(["bash", "-c", script])
    time.sleep(0.3)
    child, _ = start("record", "12", str(OUT / "pauses.wav"), "--pid", str(player.pid), "--events")
    last, _ = finish(child)
    for process in busy:
        stop(process)
    subprocess.run(["pkill", "-P", str(player.pid)])
    stop(player)
    gaps = 0
    if last["event"] == "complete":
        data = audio.samples(OUT / "pauses.wav")
        silent = [not any(data[at : at + RATE // 100]) for at in range(0, len(data), RATE // 100)]
        gaps = sum(now and not before for before, now in zip(silent, silent[1:]))
        (OUT / "pauses.wav").unlink()
    check(f"short pauses of an application are no loss{name}", last["event"] == "complete" and gaps > 5, pauses=gaps, result=last)
done()
