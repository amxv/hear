#!/usr/bin/env python3
"""Live test of target selection and idle sources on PipeWire.

usage: linux-session.sh python3 linux_targets.py /absolute/path/to/hear [OUTPUT_DIR]

Prints one JSON line per check and exits 1 if any check fails.
"""

import array
import os
import pathlib
import random
import resource
import shutil
import signal
import subprocess
import time
import wave

import audio
from harness import OUT, check, done, finish, run, start

SESSION = pathlib.Path(os.environ["HEAR_SESSION_DIR"])
# Copies of one player under different names, as two applications. It chooses
# its mode by its name, so it needs these options.
PLAY = ["--playback", "--file-format=wav"]
WANTED, OTHER = OUT / "wanted-app", OUT / "other-app"
for program in (WANTED, OTHER):
    shutil.copy(shutil.which("paplay"), program)

audio.write_tone(OUT / "wanted.wav", 6, [1000, 1000])
audio.write_tone(OUT / "other.wav", 6, [2300, 2300])
audio.write_tone(OUT / "short.wav", 1, [1000, 1000])


def play(program, path, sink="hear_test"):
    player = subprocess.Popen([program, *PLAY, f"--device={sink}", str(path)])
    time.sleep(0.4)
    return player


def stop(*players):
    for player in players:
        player.kill()
        player.wait()


def levels(clip, begin=0.5, end=1.5):
    data = audio.read(clip["path"])[0]
    part = data[int(begin * audio.RATE) : int(end * audio.RATE)]
    return {hz: round(audio.level(part, hz), 1) for hz in (1000, 2300)}


status, listed = run("devices")
ids = {device["id"]: device["default"] for device in listed.get("devices", [])}
# A test host may have devices of its own.
check("devices", status == 0 and ids["hear_test"] and not ids["hear_other"], listed=listed)

players = [play(WANTED, OUT / "wanted.wav"), play(OTHER, OUT / "other.wav", "hear_other")]
status, listed = run("apps")
apps = {app["name"]: app for app in listed["apps"]}
check(
    "apps",
    status == 0
    and {"wanted-app", "other-app"} <= set(apps)
    and apps["wanted-app"]["playing"]
    and apps["wanted-app"]["pid"] == players[0].pid,
    listed=listed,
)
status, report = run("record", "2", str(OUT / "device.wav"), "--device", "hear_other")
found = levels(report["clips"][0]) if status == 0 else {}
check(
    "chosen device",
    status == 0 and abs(found[2300] + 8) < 1 and found[1000] < -48 and report["target"]["kind"] == "device",
    levels=found,
    result=report,
)
stop(*players)

# Both applications play to the same output.
players = [play(WANTED, OUT / "wanted.wav"), play(OTHER, OUT / "other.wav")]
for name, selector in (("app", ["--app", "Wanted-App"]), ("pid", ["--pid", str(players[0].pid)])):
    status, report = run("record", "2", str(OUT / f"{name}.wav"), *selector)
    found = levels(report["clips"][0]) if status == 0 else {}
    check(
        f"one application by {name}",
        status == 0
        and abs(found[1000] + 8) < 1
        and found[2300] < found[1000] - 40
        and report["target"]["pid"] == players[0].pid
        and report["target"]["name"] == "wanted-app",
        levels=found,
        target=report.get("target"),
    )
players.append(play(WANTED, OUT / "other.wav"))
status, error = run("1", "--app", "wanted-app")
check(
    "two applications with one name",
    status == 1
    and error["code"] == "ambiguous_target"
    and {app["pid"] for app in error["candidates"]} == {players[0].pid, players[2].pid},
    error=error,
)
stop(*players)
# A launcher in the folder of the program that it starts, as in a development build.
launcher = OUT / "launcher-app"
shutil.copy(shutil.which("timeout"), launcher)
parent = subprocess.Popen([launcher, "30", WANTED, *PLAY, "--device=hear_test", OUT / "wanted.wav"])
time.sleep(0.5)
own = int(subprocess.check_output(["pgrep", "-P", str(parent.pid)]))
_, listed = run("apps")
found = {name: run("record", "0.5", str(OUT / f"by-{name}.wav"), "--app", name) for name in ("wanted-app", "launcher-app")}
check(
    "a program that its launcher started has its own name",
    [report.get("target", {}).get("pid") for _, report in found.values()] == [own, parent.pid]
    and all(status == 0 for status, _ in found.values())
    and [app["pid"] for app in listed["apps"]] == [parent.pid],
    listed=listed,
    results=found,
)
stop(parent)
subprocess.run(["pkill", "-x", "wanted-app"])
status, error = run("1", "--app", "wanted-app")
check("no such application", status == 1 and error["code"] == "target_not_found", error=error)

# An application that is armed long before it plays, then pauses, longer each
# time than hear waits for a dead source.
sound = f"{WANTED} {' '.join(PLAY)} --device=hear_test {OUT / 'short.wav'}"
script = f"sleep 7; {sound}; sleep 6; {sound}; sleep 30"
player = subprocess.Popen(["bash", "-c", script])
time.sleep(0.2)
child, ready = start("record", "17", str(OUT / "idle.wav"), "--pid", str(player.pid), "--events")
begun = time.monotonic()
interferer = play(OTHER, OUT / "other.wav")
last, err = finish(child)
elapsed = time.monotonic() - begun
stop(interferer)
subprocess.run(["pkill", "-P", str(player.pid)])
stop(player)
if last["event"] == "complete":
    data = audio.read(last["clips"][0]["path"])[0]
    first = audio.onset(data)
    second = audio.onset(data[first + 2 * audio.RATE :])
    times = [first / audio.RATE, second and (first + second) / audio.RATE + 2]
    other = max(levels(last["clips"][0], begin, begin + 1)[2300] for begin in (0, 2, 4))
else:
    times, other = [None, None], None
check(
    "a quiet application keeps its place in time",
    None not in times
    and 6.6 < times[0] < 7.2
    and 6.9 < times[1] - times[0] < 7.5
    and other < -100
    and abs(elapsed - 17) < 0.6
    and last["frames"] == 17 * audio.RATE,
    onsets=times,
    wallSeconds=round(elapsed, 3),
    otherApplication=other,
    result=last if last["event"] == "error" else None,
)

# Whoever plays on ready loses nothing of the sound, whether the application has a
# stream open already or starts one now. Every few samples of noise are unique.
noise = random.Random(3)
sound = array.array("h", (noise.randint(-8000, 8000) for _ in range(audio.RATE // 2))).tobytes()
(OUT / "noise.pcm").write_bytes(sound)
streamer = OUT / "streaming-app"
shutil.copy(shutil.which("pacat"), streamer)
# In blocks of 512 frames. At 20 ms PipeWire takes 128, and then a processor that the
# host of a virtual machine takes away for 2 ms already loses one, which hear reports.
stream = f"{streamer} --device=hear_test --rate=48000 --channels=1 --format=s16le --latency-msec=60"
for name, command, trigger in (
    ("an open stream", stream.split(), sound),
    ("a new stream", ["bash", "-c", f"read; {stream} <{OUT / 'noise.pcm'}; sleep 30"], b"\n"),
):
    missing, results = [], []
    for trial in range(6):
        player = subprocess.Popen(command, stdin=subprocess.PIPE)
        time.sleep(0.5)
        path = OUT / f"start-{trial}.wav"
        path.unlink(missing_ok=True)
        child, _ = start("record", "1", str(path), "--pid", str(player.pid), "--events")
        player.stdin.write(trigger)
        player.stdin.flush()
        last, _ = finish(child)
        subprocess.run(["pkill", "-P", str(player.pid)])
        stop(player)
        if last["event"] != "complete":
            results.append(last)
            continue
        with wave.open(str(path)) as reader:
            data = reader.readframes(reader.getnframes())
        begin = next(at for at in range(0, len(data), 2) if data[at : at + 2] != b"\0\0")
        at = sound.find(data[begin + 2000 : begin + 2040])
        missing.append((at - 2000) // 2 if at >= 0 else None)
    # PipeWire may run a new stream for one block before anyone can link it.
    allowed = 512 if name == "a new stream" else 0
    check(
        f"the start of a sound that begins on ready, from {name}",
        not results and all(frames is not None and frames <= allowed for frames in missing),
        missingFrames=missing,
        errors=results,
    )

player = subprocess.Popen(["sleep", "60"])
before = resource.getrusage(resource.RUSAGE_CHILDREN)
begun = time.monotonic()
status, error = run("7", "--pid", str(player.pid))
elapsed = time.monotonic() - begun
after = resource.getrusage(resource.RUSAGE_CHILDREN)
cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
check(
    "an application that never plays is silence, on schedule",
    status == 1 and error["code"] == "silence" and 0 <= elapsed - 7 < 1.3,
    error=error,
    wallSeconds=round(elapsed, 3),
    cpuSeconds=round(cpu, 3),
)
stop(player)

for name, command in (
    ("playing", [WANTED, *PLAY, "--device=hear_test", OUT / "wanted.wav"]),
    ("quiet", ["sleep", "60"]),
):
    player = subprocess.Popen(command)
    time.sleep(0.4)
    child, _ = start("20", "--pid", str(player.pid), "--events")
    time.sleep(1.5)
    sent = time.monotonic()
    stop(player)
    last, _ = finish(child)
    check(
        f"a {name} application that exits is lost",
        child.returncode == 1 and last["code"] == "target_lost" and time.monotonic() - sent < 1,
        error=last,
        seconds=round(time.monotonic() - sent, 3),
    )

# A stopped audio service must not look like a quiet application.
player = subprocess.Popen(["sleep", "60"])
child, _ = start("20", "--pid", str(player.pid), "--events")
time.sleep(1.5)
os.kill(int((SESSION / "pipewire.pid").read_text()), signal.SIGTERM)
sent = time.monotonic()
last, _ = finish(child)
stop(player)
check(
    "a stopped audio service is not silence",
    child.returncode == 1 and last["code"] == "broken_source",
    error=last,
    seconds=round(time.monotonic() - sent, 3),
)
done()
