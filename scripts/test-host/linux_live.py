#!/usr/bin/env python3
"""Live test of waiting, sound-triggered recording, monitoring, assertions and
raw streaming on PipeWire.

usage: linux-session.sh python3 linux_live.py /absolute/path/to/hear [OUTPUT_DIR]

Playback always starts on a signal from hear, never after a fixed time. Prints
one JSON line per check and exits 1 if any check fails.
"""

import array
import json
import signal
import subprocess
import threading
import time
import wave

import audio
from harness import ENV, HEAR, OUT, check, done, parse, run, start

RATE = audio.RATE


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


def raw(*args):
    return subprocess.Popen([HEAR, "stream", *args], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def interrupt(child):
    """Presses Ctrl-C. Returns how long hear took to end."""
    sent = time.monotonic()
    child.send_signal(signal.SIGINT)
    child.wait(timeout=10)
    return round(time.monotonic() - sent, 3)


tone, late, faint = OUT / "tone.wav", OUT / "late.wav", OUT / "faint.wav"
audio.write_tone(tone, 1.5, [1000, 1700])
# PipeWire can play 20 ms after ready, too soon for 250 ms of pre-roll.
audio.write_tone(late, 2, [1000, 1700], lead=0.5)
audio.write_tone(faint, 1.5, [1000, 1700], amplitude=0.001)
clipped = OUT / "clipped.wav"
with wave.open(str(clipped), "wb") as out:
    out.setnchannels(2)
    out.setsampwidth(2)
    out.setframerate(RATE)
    # One second of quiet square wave, with four full samples on the right.
    left = right = [round(3000 * (1 if (n // 48) % 2 else -1)) for n in range(RATE)]
    right = right[:24000] + [32767] * 4 + right[24004:]
    out.writeframes(array.array("h", [v for pair in zip(left, right) for v in pair]).tobytes())

# Waiting for a sound that starts on ready.
child, ready = start("wait", "--events")
begun = time.monotonic()
player = play(tone)
events, err = rest(child)
took = time.monotonic() - begun
player.wait()
last = events[-1]
check(
    "wait",
    [event["event"] for event in events] == ["sound", "complete"]
    and child.returncode == 0
    and 0 < last["atSeconds"] < 1
    and 0.02 <= last["seconds"] - last["atSeconds"] <= 0.06
    and abs(last["channels"][0]["peakDbfs"] + 8) < 0.5
    and err == "",
    result=last,
    wallSeconds=round(took, 3),
)

child, _ = start("wait", "--timeout", "3", "--events")
player = play(faint)
events, _ = rest(child)
player.wait()
check("wait for more than a faint sound", child.returncode == 1 and events[-1]["code"] == "timeout", result=events[-1])

# One sound, however long, with 250 ms before and 1 s after it.
for flags, channels in (([], 1), (["--stereo"], 2)):
    child, _ = start("record", "--until-silence", "1s", str(OUT / f"sound-{channels}.wav"), "--events", *flags)
    player = play(late)
    events, err = rest(child)
    player.wait()
    last = events[-1]
    if last["event"] != "complete":
        check(f"record until silence, {channels} channel", False, result=last, stderr=err)
        continue
    data = audio.read(last["clips"][0]["path"])
    first = audio.onset(data[0], 0.02)
    end = len(data[0]) - audio.onset(data[0][::-1], 0.02)
    levels = [
        {hz: round(audio.level(channel[first + 4800 : first + 52800], hz), 1) for hz in (1000, 1700)}
        for channel in data
    ]
    check(
        f"record until silence, {channels} channel",
        [event["event"] for event in events] == ["sound", "quiet", "complete"]
        and abs(first - 12000) < 48
        and abs(end - first - 1.5 * RATE) < 48
        and abs(len(data[0]) - end - RATE) < 48
        and abs(last["clips"][0]["startSeconds"] - (last["soundAtSeconds"] - 0.25)) < 0.001
        and abs(levels[0][1000] - (-14 if channels == 1 else -8)) < 0.5,
        preRollFrames=first,
        soundFrames=end - first,
        tailFrames=len(data[0]) - end,
        levels=levels,
        result=last,
    )

# An application that stays open but plays nothing more is silence as well.
script = f"read; paplay --device=hear_test {late}; sleep 30"
player = subprocess.Popen(["bash", "-c", script], stdin=subprocess.PIPE)
child, _ = start("record", "--until-silence", "3s", str(OUT / "app.wav"), "--pid", str(player.pid), "--events")
player.stdin.write(b"\n")
player.stdin.flush()
events, err = rest(child)
subprocess.run(["pkill", "-P", str(player.pid)])
player.kill()
player.wait()
last = events[-1]
check(
    "record one application until it goes quiet",
    last["event"] == "complete"
    and abs(last["seconds"] - 0.25 - 1.5 - 3) < 0.002
    and last["target"]["pid"] == player.pid,
    result=last,
)

# The first samples say that the stream is armed.
child = raw()
received = [child.stdout.read(8)]
player = play(tone)
begun = time.monotonic()
while time.monotonic() - begun < 3:
    received.append(child.stdout.read1(65536))
during = streams()
child.stdout.close()
status = child.wait(timeout=5)
player.wait()
data = b"".join(received)
values = array.array("f", data[: len(data) // 8 * 8])
sides = [values[0::2], values[1::2]]
first = audio.onset(sides[0], 0.02)
levels = [
    {hz: round(audio.level(side[first + 4800 : first + 52800], hz), 1) for hz in (1000, 1700)} for side in sides
]
stderr = child.stderr.read().decode()
check(
    "stream",
    abs(levels[0][1000] + 8) < 0.5
    and abs(levels[1][1700] + 8) < 0.5
    and levels[0][1700] < -60
    and levels[1][1000] < -60
    and abs(len(sides[0]) / RATE - 3) < 0.3
    and status == 0
    and stderr == ""
    and len(during) == 1
    and released(),
    frames=len(sides[0]),
    strayBytes=len(data) % 8,
    levels=levels,
    status=status,
    stderr=stderr,
)

child = raw()
child.stdout.read(8)
begun = time.monotonic()
status = child.wait(timeout=20)
check(
    "stream to a reader that never reads",
    status == 1 and b"stopped reading" in child.stderr.read() and released(),
    seconds=round(time.monotonic() - begun, 2),
)
child.stdout.close()

for name, reads in (("reads", True), ("never reads", False)):
    child = raw()
    child.stdout.read(8)
    received = []
    if reads:
        reader = threading.Thread(target=lambda: received.append(child.stdout.read()))
        reader.start()
    time.sleep(1.5)
    seconds = interrupt(child)
    if reads:
        reader.join()
    check(
        f"Ctrl-C on a stream whose reader {name}",
        child.returncode == 130 and seconds < 1 and (not reads or len(received[0]) % 8 == 0) and released(),
        seconds=seconds,
    )
    child.stdout.close()

# Levels while a sound begins and ends.
child, ready = start("monitor", "--json")
lines = []
reader = threading.Thread(target=lambda: lines.extend(child.stdout))
reader.start()
play(tone).wait()
time.sleep(1.5)
seconds = interrupt(child)
reader.join()
events = [parse(line) for line in lines]
levels = [event for event in events if event["event"] == "level"]
loud = [event for event in levels if event["audible"]]
steps = [b["atSeconds"] - a["atSeconds"] for a, b in zip(levels, levels[1:])]
sounds = [event["atSeconds"] for event in events if event["event"] == "sound"]
quiets = [event["atSeconds"] for event in events if event["event"] == "quiet"]
check(
    "monitor",
    ready["event"] == "ready"
    and len(sounds) == 1
    and abs(quiets[-1] - sounds[0] - 1.5) < 0.01
    and min(steps) >= 0.25
    and any(abs(event["channels"][0]["peakDbfs"] + 8) < 0.1 for event in loud)
    and events[-1]["code"] == "interrupted"
    and child.returncode == 130
    and seconds < 1
    and released(),
    sound=sounds,
    quiet=quiets,
    levels=len(levels),
    smallestStep=round(min(steps), 3),
    last=events[-1],
    seconds=seconds,
)

# Assertions: true, false and impossible to tell.
child, _ = start("assert", "--audible", "--within", "5s", "--events")
player = play(tone)
events, _ = rest(child)
player.wait()
check("assert audible", child.returncode == 0 and events[-1]["passed"], result=events[-1])

begun = time.monotonic()
status, verdict = run("assert", "--audible", "--within", "2s")
check(
    "assert audible while nothing plays",
    status == 3 and verdict["passed"] is False and verdict["seconds"] == 2 and time.monotonic() - begun < 3.5,
    result=verdict,
    seconds=round(time.monotonic() - begun, 2),
)

child, _ = start("assert", "--no-clipping", "--within", "4", "--events")
player = play(clipped)
events, _ = rest(child)
player.wait()
last = events[-1]
check(
    "assert no clipping",
    child.returncode == 3 and last["passed"] is False and last["channels"][1]["peakDbfs"] == 0
    and last["channels"][0]["peakDbfs"] < -20,
    result=last,
)
child, _ = start("assert", "--no-clipping", "--within", "2", "--events")
player = play(tone)
events, _ = rest(child)
player.wait()
check("assert no clipping of a clean sound", child.returncode == 0 and events[-1]["passed"], result=events[-1])

player = subprocess.Popen(["sleep", "60"])
child, _ = start("assert", "--audible", "--within", "20", "--pid", str(player.pid), "--events")
player.kill()
player.wait()
events, _ = rest(child)
check(
    "a lost application gives no verdict",
    child.returncode == 1 and events[-1]["code"] == "target_lost",
    result=events[-1],
)
done()
