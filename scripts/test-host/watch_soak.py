#!/usr/bin/env python3
"""Lets a watch run for a long time and compares what it keeps with what played.

usage, on Linux: linux-session.sh python3 watch_soak.py /absolute/path/to/hear [OUTPUT_DIR]
usage, on a Mac: python3 watch_soak.py /absolute/path/to/hear [OUTPUT_DIR]

HEAR_SOAK_MINUTES (30) is how long it runs after its buffer of 60 s has filled. A
player repeats noise of a known length, so a frame that is lost, doubled or changed
at any time shows in the parts saved after it. On a Mac only this player is recorded,
and its noise is inaudible: 3 steps of 16 bits. Prints one JSON line per check, with
the use of the processor and memory over time, and exits 1 if any check fails.

One small program per processor notes when the machine itself stands still for a
moment, as a busy virtual machine does. Audio may be lost then and only then, and
the watch must report it. The player is held up as well, so its noise may continue
at another place after a loss, but only then.
"""

import array
import os
import pathlib
import random
import statistics
import subprocess
import sys
import threading
import time
import wave

from harness import HEAR, OUT, check, done, parse, run, start

sys.path.insert(0, str(pathlib.Path(__file__).parents[1] / "bench"))
from usage import usage

MAC = sys.platform == "darwin"
MINUTES = float(os.environ.get("HEAR_SOAK_MINUTES", 30))
RATE, BUFFER = 48000, 60
PERIOD = 47 * RATE  # shorter than the buffer, and no multiple of any block

source = random.Random(9)
loudest = 3 if MAC else 3000
noise = array.array("h", (source.randint(-loudest, loudest) for _ in range(PERIOD))).tobytes()
twice = noise * 3
sound = OUT / "noise.pcm"
sound.write_bytes(noise)


# Prints the time and the delay whenever a sleep of 10 ms takes over 30 ms longer.
STALLS = """
import os, sys, time
if hasattr(os, "sched_setaffinity"):
    os.sched_setaffinity(0, {int(sys.argv[1])})
while True:
    begun = time.monotonic()
    time.sleep(0.01)
    late = time.monotonic() - begun - 0.01
    if late > 0.03:
        print(begun, late, flush=True)
"""


def play_on(child):
    try:
        while True:
            child.stdin.write(noise)
    except (BrokenPipeError, ValueError):
        pass


if MAC:
    import macos_host

    before = macos_host.state()
    player = macos_host.play(macos_host.PLAYER, f"loop={sound}")
    target = ["--pid", str(player.pid)]
else:
    import linux_graph

    options = ["--device=hear_test", "--rate=48000", "--channels=1", "--format=s16le", "--latency-msec=1000"]
    player = subprocess.Popen(["pacat", *options], stdin=subprocess.PIPE)
    threading.Thread(target=play_on, args=(player,), daemon=True).start()
    target = []
time.sleep(2)
watchers = [
    subprocess.Popen([sys.executable, "-c", STALLS, str(index)], stdout=subprocess.PIPE, text=True)
    for index in range(1 if MAC else os.cpu_count())
]
child, ready = start("watch", "--buffer", str(BUFFER), *target, "--events")
begun = time.monotonic()
events = []
reader = threading.Thread(target=lambda: events.extend(parse(line) for line in child.stdout))
reader.start()
offsets, waits, wrong, short, costs = [], [], [], [], []


def save(seconds):
    asked = time.monotonic()
    status, report = run("last", str(seconds))
    waits.append(time.monotonic() - asked)
    if status:
        return short.append(report)
    clip = report["clips"][0]
    with wave.open(clip["path"]) as reader:
        data = reader.readframes(reader.getnframes())
    os.unlink(clip["path"])
    at = twice.find(data)
    if len(data) != seconds * RATE * 2 or at < 0:
        return wrong.append({"startSeconds": clip["startSeconds"], "bytes": len(data)})
    # The same for every part, unless the watch lost or doubled a frame before it.
    offsets.append((clip["startSeconds"], (at // 2 - round(clip["startSeconds"] * RATE)) % PERIOD))


end = BUFFER + MINUTES * 60
minute = 0
while time.monotonic() - begun < end:
    time.sleep(max(0, begun + (minute + 1) * 60 + 5 - time.monotonic()))
    minute += 1
    status, now = run("status")
    seconds, memory, written = usage(child.pid)
    costs.append((time.monotonic(), seconds, memory, written, now.get("availableSeconds")))
    for length in (1, 15, BUFFER):
        save(length)

for watcher in watchers:
    watcher.kill()
stalls = [
    (round(float(when) - begun, 2), round(float(late), 3))
    for watcher in watchers
    for when, late in (line.split() for line in watcher.communicate()[0].splitlines())
]
lost = [(event["atSeconds"], event["frames"] / RATE) for event in events if event["event"] == "loss"]
unexplained = [
    (when, length) for when, length in lost if not any(at - 0.2 < when < at + late + 0.2 for at, late in stalls)
]
check(
    "nothing is lost while the machine runs",
    not unexplained and all(report["code"] == "insufficient_history" and lost for report in short),
    losses=lost,
    unexplained=unexplained,
    machineStalls=sorted(stalls),
    refusedAfterLoss=len(short),
)
# Between two losses the noise must stay in step with the positions of the watch.
stretches = {}
for start_seconds, offset in offsets:
    stretches.setdefault(sum(when <= start_seconds for when, _ in lost), set()).add(offset)
at, processor, memory, written, available = zip(*costs)
steps = [(b - a) / (y - x) * 100 for a, b, x, y in zip(processor, processor[1:], at, at[1:])]
check(
    "every part is what played",
    not wrong and all(len(found) == 1 for found in stretches.values()) and len(offsets) + len(short) == 3 * minute,
    parts=len(offsets),
    stretches={losses: len(found) for losses, found in stretches.items()},
    wrong=wrong[:5],
    minutes=round((time.monotonic() - begun) / 60, 1),
    wraps=round((time.monotonic() - begun) / BUFFER, 1),
    secondsToSave={"median": round(statistics.median(waits), 3), "max": round(max(waits), 3)},
)
# Between the first and the last few minutes, because single values vary.
growth = statistics.median(memory[-5:]) - statistics.median(memory[:5])
check(
    "the history does not grow",
    max(available) == BUFFER and abs(growth) < 1024,
    availableSeconds=sorted(set(available)),
    memoryKiB=memory,
    growthKiB=growth,
    cpuPercent={"median": round(statistics.median(steps), 2), "max": round(max(steps), 2)} if steps else None,
    writtenKiB=written[-1] // 1024,
)
asked = time.monotonic()
status, stopped = run("stop")
took = time.monotonic() - asked
child.wait(timeout=10)
reader.join()
err = child.stderr.read()
left = subprocess.check_output(["ps", "-axo", "comm="], text=True).splitlines().count(HEAR)
check(
    "stop",
    status == 0 and took < 1 and child.returncode == 0 and events[-1]["event"] == "complete" and err == "" and left == 0,
    seconds=round(took, 3),
    processesLeft=left,
    result=stopped,
)
if MAC:
    macos_host.stop(player)
    macos_host.check_unchanged(before)
else:
    check("no capture is left", linux_graph.released(), streams=linux_graph.streams())
    player.kill()
    player.wait()
done()
