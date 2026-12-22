#!/usr/bin/env python3
"""Measures how fast live commands react and what they cost while they run.

usage, on Linux: linux-session.sh python3 live.py /absolute/path/to/hear OUTPUT_DIR
usage, on a Mac: python3 live.py /absolute/path/to/hear OUTPUT_DIR

HEAR_BENCH_SECONDS (20) is how long each cost is measured and HEAR_BENCH_TRIALS
(10) how often each reaction. The files of scripts/test-host play the sound. On a
Mac hear records only the test's own quiet player, and the default output for a
few seconds without saving it.

Prints one JSON object. Numbers from different machines do not compare.
"""

import json
import os
import pathlib
import platform
import statistics
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).parents[1] / "test-host"))
import audio
from harness import ENV, HEAR, OUT, parse
from usage import usage

MAC = sys.platform == "darwin"
if MAC:
    import macos_host as host
else:
    import linux_graph as host

SECONDS = float(os.environ.get("HEAR_BENCH_SECONDS", 20))
TRIALS = int(os.environ.get("HEAR_BENCH_TRIALS", 10))
SETTLE = 4
RATE = audio.RATE


def children(pid):
    listed = subprocess.check_output(["ps", "-axo", "pid=,ppid="], text=True)
    return sum(line.split()[1] == str(pid) for line in listed.splitlines())


class Player:
    """An application that stays open and plays a tone when told to.

    macOS knows an application only once it has used audio. A new one has not. A
    silent one plays zeros, as many players do while they are paused."""

    def __init__(self, seconds, state="quiet"):
        if MAC:
            before = {"new": [], "quiet": ["zero=0.3"], "silent": ["zero=600"]}[state]
            self.child = host.play(host.PLAYER, *before, "line=1", f"tone=1000,{seconds}", "rest=600")
            if state == "quiet":
                self.child.stdout.readline()
        else:
            tone = OUT / f"tone-{seconds}.wav"
            if not tone.exists():
                audio.write_tone(tone, seconds, [1000, 1000], amplitude=0.02)
            script = f"read; paplay --device=hear_test {tone}; sleep 600"
            self.child = subprocess.Popen(["bash", "-c", script], stdin=subprocess.PIPE, text=True)
            time.sleep(0.2)
        self.target = ["--pid", str(self.child.pid)]

    def play(self):
        told = time.monotonic()
        if MAC:
            host.go(self.child)
        else:
            self.child.stdin.write("\n")
            self.child.stdin.flush()
        return told

    def stop(self):
        if not MAC:
            subprocess.run(["pkill", "-P", str(self.child.pid)])
        self.child.kill()
        self.child.wait()


class Command:
    """A running command whose lines are read and timed."""

    def __init__(self, *args, read=True):
        self.begun = time.monotonic()
        self.child = subprocess.Popen(
            [HEAR, *args], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0
        )
        self.arrived = []
        self.events = []
        self.ready = threading.Event()
        self.reader = threading.Thread(target=self.follow if "--events" in args or "--json" in args else self.drain)
        if read:
            self.reader.start()
            assert self.ready.wait(20), f"{args} never became ready"

    def follow(self):
        lines = os.fdopen(os.dup(self.child.stdout.fileno()), "rb")
        for line in lines:
            self.arrived.append(time.monotonic())
            self.events.append(parse(line))
            self.ready.set()

    def drain(self):
        while self.child.stdout.read(65536):
            self.arrived.append(time.monotonic())
            self.ready.set()

    def interrupt(self):
        seconds = host.interrupt(self.child)
        if self.reader.is_alive():
            self.reader.join()
        return seconds


def spread(values, digits=1):
    values = sorted(values)
    return {
        "median": round(statistics.median(values), digits),
        "min": round(values[0], digits),
        "max": round(values[-1], digits),
        "all": [round(value, digits) for value in values],
    }


def cost(command, seconds=SECONDS):
    """What a command uses over a while, once it has settled."""
    time.sleep(SETTLE)
    first, begun = usage(command.child.pid), time.monotonic()
    time.sleep(seconds)
    last, took = usage(command.child.pid), time.monotonic() - begun
    result = {
        "cpuPercent": round((last[0] - first[0]) / took * 100, 2),
        "memoryMiB": round(last[1] / 1024, 1),
        "memoryGrowthKiB": last[1] - first[1],
        "writtenKiBPerSecond": round((last[2] - first[2]) / took / 1024, 1),
        "childProcesses": children(command.child.pid),
        "seconds": round(took, 1),
    }
    losses = [event for event in command.events if event["event"] == "loss"]
    if command.events:
        result["losses"] = len(losses)
    levels = [
        at for at, event in zip(command.arrived, command.events) if event["event"] == "level" and at > begun
    ]
    arrivals = levels if command.events else [at for at in command.arrived if at > begun]
    steps = [(b - a) * 1000 for a, b in zip(arrivals, arrivals[1:])]
    if steps:
        result["cadenceMs"] = {"median": round(statistics.median(steps), 1), "max": round(max(steps), 1)}
    return result


def reactions(target, state="quiet"):
    """Starts, takes and stops, the first one apart."""
    ready, late, found, stop = [], [], [], []
    for trial in range(TRIALS + 1):
        path = OUT / f"take-{trial}.wav"
        player = Player(2, state)
        command = Command("record", "2", str(path), "--events", *(target or player.target))
        told = player.play()
        command.child.wait()
        command.reader.join()
        assert command.events[-1]["event"] == "complete", command.events[-1]
        ready.append((command.arrived[0] - command.begun) * 1000)
        late.append((command.arrived[-1] - command.arrived[0] - 2) * 1000)
        data = audio.read(path)[0]
        path.unlink()
        # The tone is told apart from anything else on a shared output by its level.
        first = audio.onset(data, 0.005)
        found.append((first / RATE - (told - command.arrived[0])) * 1000)
        command = Command("monitor", "--json", *(target or player.target))
        stop.append(command.interrupt() * 1000)
        player.stop()
        if not MAC:
            assert host.released()
    return {
        "firstSpawnToReadyMs": round(ready[0], 1),
        "spawnToReadyMs": spread(ready[1:]),
        "triggerToMarkerMs": spread(found[1:]),
        "lastFrameToResultMs": spread(late[1:]),
        "stopToReleaseMs": spread(stop[1:]),
    }


def stalled(*args):
    """A command whose output nobody reads."""
    command = Command(*args, read=False)
    command.child.stdout.read(8)
    begun, peak, cpu = time.monotonic(), 0, 0
    while command.child.poll() is None and time.monotonic() - begun < SETTLE + SECONDS:
        try:
            cpu, memory, _ = usage(command.child.pid)
            peak = max(peak, memory)
        except (AssertionError, FileNotFoundError, ProcessLookupError, IndexError):
            break
        time.sleep(0.05)
    lasted = time.monotonic() - begun
    status = command.child.poll()
    if status is None:
        command.interrupt()
    command.child.stdout.close()
    command.child.wait()
    return {
        "endedAfterSeconds": round(lasted, 1) if status is not None else None,
        "status": command.child.returncode,
        "peakMemoryMiB": round(peak / 1024, 1),
        "cpuSeconds": round(cpu, 3),
    }


results = {}
long = SETTLE * 2 + SECONDS + 5
results["reactions, one application"] = reactions(None)
if MAC:
    results["reactions, one new application"] = reactions(None, "new")
else:
    results["reactions, output"] = reactions(["--device", "hear_test"])

for name, args in {
    "monitor": ["monitor", "--json"],
    "wait": ["wait", "--events", "--timeout", "600", "--threshold-db", "-10"],
    "record": ["record", "600", str(OUT / "cost.wav"), "--events"],
    "stream": ["stream"],
    "watch": ["watch", "--buffer", "10", "--events"],
}.items():
    for state in ("new", "quiet", "silent", "playing") if MAC else ("quiet", "playing"):
        player = Player(long, "quiet" if state == "playing" else state)
        command = Command(*args, *player.target)
        if state == "playing":
            player.play()
        results[f"{name}, one application, {state}"] = cost(command)
        command.interrupt()
        player.stop()
    if MAC and name in ("monitor", "watch", "record", "wait"):
        continue
    player = Player(long)
    command = Command(*args)
    if not MAC:
        player.play()
    results[f"{name}, output"] = cost(command, 3 if MAC else SECONDS)
    command.interrupt()
    player.stop()

for args in (["stream"], ["monitor", "--json"]):
    player = Player(long)
    player.play()
    results[f"{args[0]}, never read"] = stalled(*args, *player.target)
    player.stop()

left = [line for line in subprocess.check_output(["ps", "-axo", "comm="], text=True).splitlines() if line == HEAR]
results["processes left"] = len(left)

print(
    json.dumps(
        {
            "system": platform.platform(),
            "processors": os.cpu_count(),
            "load": os.getloadavg(),
            "hear": subprocess.check_output([HEAR, "--version"], text=True).strip(),
            "secondsPerCost": SECONDS,
            "trials": TRIALS,
            "results": results,
        },
        indent=2,
    )
)
