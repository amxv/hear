#!/usr/bin/env python3
"""Live test of waiting, sound-triggered recording, monitoring, assertions, raw
streaming and a watch on a Mac.

usage: uv run --with jsonschema macos_live.py /absolute/path/to/hear [OUTPUT_DIR]

See macos_host.py for what it does to a Mac someone uses. It records only its own
player. Playback starts on a signal from hear, never after a fixed time. Prints
one JSON line per check and exits 1 if any check fails.
"""

import array
import subprocess
import threading
import time

import audio
from harness import ENV, HEAR, OUT, check, done, parse, run, start
from macos_host import PLAYER, QUIET, check_unchanged, go, interrupt, note_steps, play, rest, state, stop

RATE = audio.RATE
# A tone starts this much after its player says so, and is noticed soon after.
SOON = 0.3
# hear vouches for silence after a sound at most this late, see macos.rs.
LATE = 4.5


def names(events):
    return [event["event"] for event in events]


def quiet_player(*after):
    """An application that is quiet until `go`, then plays 1.5 s."""
    return play(PLAYER, "line=1", "tone=1000,1.5", *after)


before = state()

# Waiting for a sound that starts on ready, and for one that never comes.
player = quiet_player("rest=30")
child, _ = start("wait", "--pid", str(player.pid), "--events")
begun = time.monotonic()
played = go(player)
events, err = rest(child)
heard = time.monotonic()
stop(player)
last = events[-1]
check(
    "wait",
    names(events) == ["sound", "complete"]
    and abs(last["atSeconds"] - (played - begun)) < SOON
    and heard - played < SOON
    and abs(last["channels"][0]["peakDbfs"] - QUIET) < 0.5
    and err == "",
    playedAt=round(played - begun, 3),
    wallSeconds=round(heard - begun, 3),
    result=last,
)

# Zeros that hear does not vouch for yet must not hold up the sound after them.
player = play(PLAYER, "zero=2.5", "tone=1000,3", "rest=30")
steps = note_steps(player)
child, _ = start("wait", "--pid", str(player.pid), "--events")
events, _ = rest(child)
heard = time.monotonic()
stop(player)
check(
    "wait for an application that plays silence first",
    names(events) == ["sound", "complete"] and heard - steps[0] < SOON,
    noticedAfter=round(heard - steps[0], 3) if steps else None,
    result=events[-1],
)

player = play(PLAYER, "rest=30")
begun = time.monotonic()
status, error = run("wait", "--timeout", "3", "--pid", str(player.pid))
took = time.monotonic() - begun
check(
    "wait for nothing",
    status == 1 and error["code"] == "timeout" and 3 <= took < 3 + LATE,
    result=error,
    wallSeconds=round(took, 2),
)
stop(player)

# One sound, however long, with 250 ms before it and the silence after it. An
# application may stop its output or go on with zeros.
for silence, after in ((1, "rest=30"), (1, "zero=30"), (3, "zero=30")):
    path = OUT / f"sound-{silence}-{after[:4]}.wav"
    player = quiet_player(after)
    child, _ = start("record", "--until-silence", str(silence), str(path), "--pid", str(player.pid), "--events")
    time.sleep(0.5)  # for the pre-roll
    played = go(player)
    events, err = rest(child)
    took = time.monotonic() - played
    stop(player)
    last = events[-1]
    if last["event"] != "complete":
        check(f"record until {silence} s of silence, then {after}", False, result=last)
        continue
    data = audio.read(last["clips"][0]["path"])[0]
    first = audio.onset(data, 0.005)
    end = len(data) - audio.onset(data[::-1], 0.005)
    check(
        f"record until {silence} s of silence, then {after}",
        names(events) == ["sound", "quiet", "complete"][: 2 + (silence >= 0.5)]
        and abs(first - 12000) < 480
        and abs(end - first - 1.5 * RATE) < 0.1 * RATE
        and abs(len(data) - end - silence * RATE) < 960
        and abs(audio.level(data[first + 4800 : first + 52800], 1000) - QUIET) < 0.5
        and took < 1.5 + max(silence, LATE) + 0.5,
        events=names(events),
        preRollFrames=first,
        soundSeconds=round((end - first) / RATE, 3),
        tailSeconds=round((len(data) - end) / RATE, 3),
        wallSeconds=round(took, 2),
    )

# Levels while a sound begins and ends.
player = quiet_player("rest=30")
child, ready = start("monitor", "--pid", str(player.pid), "--json")
lines = []
reader = threading.Thread(target=lambda: lines.extend(child.stdout))
reader.start()
go(player)
time.sleep(1.5 + LATE)
seconds = interrupt(child)
reader.join()
stop(player)
events = [parse(line) for line in lines]
levels = [event for event in events if event["event"] == "level"]
steps = [b["atSeconds"] - a["atSeconds"] for a, b in zip(levels, levels[1:])]
sounds = [event["atSeconds"] for event in events if event["event"] == "sound"]
quiets = [event["atSeconds"] for event in events if event["event"] == "quiet"]
check(
    "monitor",
    ready["event"] == "ready"
    and len(sounds) == 1
    and abs(quiets[-1] - sounds[0] - 1.5) < 0.1
    and min(steps) >= 0.25
    and any(event["audible"] and abs(event["channels"][0]["peakDbfs"] - QUIET) < 0.5 for event in levels)
    and events[-1]["code"] == "interrupted"
    and child.returncode == 130
    and seconds < 1,
    sound=sounds,
    quiet=quiets,
    levels=len(levels),
    smallestStep=round(min(steps), 3),
    last=events[-1],
    seconds=seconds,
)

# Raw samples until the reader goes away. Silence arrives late, but whole.
player = quiet_player("zero=30")
child = subprocess.Popen(
    [HEAR, "stream", "--pid", str(player.pid)], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE
)
received = [child.stdout.read(8)]
begun = time.monotonic()
played = go(player) - begun
while time.monotonic() - begun < played + 1.5 + LATE + 2:
    received.append(child.stdout.read1(65536))
elapsed = time.monotonic() - begun
child.stdout.close()
status = child.wait(timeout=10)
data = b"".join(received)
values = array.array("f", data[: len(data) // 8 * 8])
left, right = values[0::2], values[1::2]
first = audio.onset(left, 0.005)
end = len(left) - audio.onset(left[::-1], 0.005)
check(
    "stream",
    status == 0
    and child.stderr.read() == b""
    and abs(first / RATE - played) < SOON
    and abs(end - first - 1.5 * RATE) < 0.1 * RATE
    and left == right
    and abs(audio.level(left[first + 4800 : first + 52800], 1000) - QUIET) < 0.5
    and abs(len(left) / RATE - elapsed) < 1,
    status=status,
    soundAt=round(first / RATE, 3),
    playedAt=round(played, 3),
    soundSeconds=round((end - first) / RATE, 3),
    streamSeconds=round(len(left) / RATE, 2),
    wallSeconds=round(elapsed, 2),
)
stop(player)

# Assertions: true, false and impossible to tell.
player = quiet_player("rest=30")
child, _ = start("assert", "--audible", "--within", "5s", "--pid", str(player.pid), "--events")
go(player)
events, _ = rest(child)
check("assert audible", child.returncode == 0 and events[-1]["passed"], result=events[-1])
stop(player)

for name, step in (("is quiet", "rest=30"), ("plays silence", "zero=30")):
    player = play(PLAYER, step)
    begun = time.monotonic()
    status, verdict = run("assert", "--audible", "--within", "2s", "--pid", str(player.pid))
    took = time.monotonic() - begun
    stop(player)
    check(
        f"assert audible while the application {name}",
        status == 3 and verdict["passed"] is False and verdict["seconds"] == 2 and took < 2 + LATE,
        result=verdict,
        wallSeconds=round(took, 2),
    )

player = play(PLAYER, "tone=1000,30")
status, verdict = run("assert", "--no-clipping", "--within", "1", "--pid", str(player.pid))
check("assert no clipping", status == 0 and verdict["passed"], result=verdict)
stop(player)

listed = run("devices")[1]["devices"]
if len(listed) > 1:
    player = play(PLAYER, f"device={listed[1]['id']}", "tone=1000,30")
    status, error = run("assert", "--audible", "--within", "3", "--pid", str(player.pid))
    check(
        "sound on another output gives no verdict",
        status == 1 and error["code"] == "unsupported",
        result=error,
    )
    stop(player)

# A watch keeps what played, for as long as it runs.
player = quiet_player("zero=60")
child, ready = start("watch", "--buffer", "8", "--pid", str(player.pid), "--events")
begun = time.monotonic()
status, early = run("last", "8")
status_early = status
go(player)
time.sleep(1.5 + LATE)
status, watching = run("status")
status_last, saved = run("last", "5", str(OUT / "last.wav"))
data = audio.read(saved["clips"][0]["path"])[0] if status_last == 0 else [0.0]
first, end = audio.onset(data, 0.005), len(data) - (audio.onset(data[::-1], 0.005) or 0)
check(
    "watch, status and last",
    ready["event"] == "ready"
    and status_early == 1
    and early["code"] == "insufficient_history"
    and status == 0
    and watching["watching"]
    and watching["target"]["pid"] == player.pid
    and len(data) == 5 * RATE
    and first is not None
    and 0 < end - first < 1.6 * RATE
    and abs(saved["clips"][0]["startSeconds"] + 5 - (time.monotonic() - begun)) < LATE + 1,
    early=early,
    status=watching,
    soundSeconds=first is not None and round((end - first) / RATE, 3),
    result=saved,
)
second_status, second = run("watch")
begun = time.monotonic()
status, stopped = run("stop")
took = time.monotonic() - begun
events, err = rest(child)
check(
    "a second watch, and stop",
    second_status == 1
    and second["code"] == "already_watching"
    and status == 0
    and took < 2
    and child.returncode == 0
    and events[-1]["event"] == "complete"
    and stopped["losses"] == 0
    and run("status")[1] == {"schemaVersion": 1, "watching": False},
    second=second["code"],
    seconds=round(took, 3),
    result=stopped,
)

child, _ = start("watch", "--pid", str(player.pid), "--events")
begun = time.monotonic()
child.stdout.close()
status = child.wait(timeout=10)
took = time.monotonic() - begun
check(
    "a watch whose reader goes away",
    status == 0 and took < 1.5 and child.stderr.read() == "" and run("status")[1]["watching"] is False,
    seconds=round(took, 3),
    status=status,
)
child, _ = start("watch", "--pid", str(player.pid), "--events")
time.sleep(1)
stop(player)
events, _ = rest(child)
check(
    "a watch whose application exits",
    child.returncode == 1 and events[-1]["code"] == "target_lost",
    result=events[-1],
)

check_unchanged(before)
done()
