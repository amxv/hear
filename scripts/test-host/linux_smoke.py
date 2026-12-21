#!/usr/bin/env python3
"""Live smoke test of a hear binary against a controlled PipeWire session.

usage: linux-session.sh python3 linux_smoke.py /absolute/path/to/hear [OUTPUT_DIR]

Runs the binary as a child process, plays known tones after its ready event
and measures the saved files independently. Prints one JSON line per check and
exits 1 if any check fails.
"""

import json
import os
import pathlib
import signal
import subprocess
import sys
import tempfile
import time

import audio

HEAR = sys.argv[1]
OUT = pathlib.Path(sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="hear-smoke-"))
SESSION = pathlib.Path(os.environ["HEAR_SESSION_DIR"])
ENV = {**os.environ, "TMPDIR": str(OUT)}
failures = 0


def check(name, passed, **facts):
    global failures
    failures += not passed
    print(json.dumps({"check": name, "passed": bool(passed), **facts}), flush=True)


def start(*args):
    child = subprocess.Popen([HEAR, *args], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    return child, json.loads(child.stdout.readline())


def finish(child):
    out, err = child.communicate(timeout=30)
    return json.loads(out.splitlines()[-1]) if out else None, err


def play(path, sink="hear_test"):
    # Not pw-play: on a null sink, PipeWire 1.0.5 silences it when another
    # client changes the latency of the graph.
    return subprocess.Popen(["paplay", f"--device={sink}", str(path)])


def nodes():
    """Names of the capture streams currently in the graph."""
    dump = json.loads(subprocess.check_output(["pw-dump"]))
    props = [(o.get("info") or {}).get("props") or {} for o in dump]
    return [p.get("node.name") for p in props if p.get("media.class") == "Stream/Input/Audio"]


OUT.mkdir(parents=True, exist_ok=True)
tone = OUT / "tone.wav"
audio.write_tone(tone, 1.5, [1000, 1700])

# The tone starts only after the ready event and must be in the file.
for channels, flags in ((2, ["--stereo"]), (1, [])):
    child, ready = start("record", "3", str(OUT / f"capture-{channels}.wav"), "--events", *flags)
    children = subprocess.run(["pgrep", "-P", str(child.pid)], capture_output=True, text=True).stdout.split()
    started = time.monotonic()
    player = play(tone)
    done, err = finish(child)
    elapsed = time.monotonic() - started
    player.wait()
    name = f"tone, {channels} channel"
    if done["event"] != "complete":
        check(name, False, result=done, stderr=err)
        continue
    clip = done["clips"][0]
    data = audio.read(clip["path"])
    begin = audio.onset(data[0])
    if begin is None:
        check(name, False, result=done)
        continue
    steady = [channel[begin + 9600 : begin + 57600] for channel in data]
    levels = [{hz: round(audio.level(channel, hz), 1) for hz in (1000, 1700)} for channel in steady]
    # Amplitude 0.4 is -8 dBFS. Mono averages both channels: 6 dB lower each.
    expected = [(1000, 1700)] if channels == 1 else [(1000,), (1700,)]
    present = -14 if channels == 1 else -8
    right = all(
        abs(found[hz] - present) < 1 if hz in wanted else found[hz] < present - 40
        for found, wanted in zip(levels, expected)
        for hz in (1000, 1700)
    )
    check(
        name,
        ready["event"] == "ready"
        and right
        and len(data[0]) == clip["frames"] == 144000
        and 2.5 < elapsed < 4
        and not children
        and err == "",
        source=done["source"],
        target=done["target"],
        onsetSeconds=round(begin / audio.RATE, 3),
        levels=levels,
        reported=done["levels"],
        wallSeconds=round(elapsed, 2),
        childProcesses=len(children),
    )

child = subprocess.run([HEAR, "1", "--json"], env=ENV, capture_output=True, text=True)
error = json.loads(child.stderr)
check("nothing playing", child.returncode == 1 and error["code"] == "silence", error=error)

child, _ = start("30", "--events")
time.sleep(0.5)
during = nodes()
sent = time.monotonic()
child.send_signal(signal.SIGINT)
last, _ = finish(child)
took = time.monotonic() - sent
time.sleep(0.3)
check(
    "interrupt releases the stream",
    child.returncode == 130 and last["code"] == "interrupted" and took < 1 and len(during) == 1 and not nodes(),
    during=during,
    after=nodes(),
    seconds=round(took, 3),
)

# The recording stays on the output that was the default when it started.
other = OUT / "other.wav"
audio.write_tone(other, 5, [2300, 2300])
audio.write_tone(tone, 5, [1000, 1700])
child, ready = start("record", "3", str(OUT / "pinned.wav"), "--stereo", "--events")
time.sleep(0.5)
subprocess.run(["pactl", "set-default-sink", "hear_other"], check=True)
time.sleep(0.3)
# Only now: the session moves players from the old default to the new one.
players = [play(tone), play(other, "hear_other")]
done, _ = finish(child)
[player.kill() for player in players]
late = [channel[96000:139200] for channel in audio.read(OUT / "pinned.wav")] if done["event"] == "complete" else []
levels = [{hz: round(audio.level(channel, hz), 1) for hz in (1000, 1700, 2300)} for channel in late]
check(
    "changed default leaves the recording in place",
    late and ready["target"]["id"] == "hear_test" and levels[0][1000] > -9 and levels[1][1700] > -9
    and all(level[2300] < -48 for level in levels),
    target=done.get("target"),
    levels=levels,
)

module = subprocess.check_output(["pactl", "load-module", "module-null-sink", "sink_name=hear_gone"], text=True).strip()
subprocess.run(["pactl", "set-default-sink", "hear_gone"], check=True)
time.sleep(0.5)
child, ready = start("30", "--events")
time.sleep(0.5)
sent = time.monotonic()
subprocess.run(["pactl", "unload-module", module], check=True)
last, _ = finish(child)
check(
    "removed device stops capture",
    ready["target"]["id"] == "hear_gone" and child.returncode == 1 and last["code"] == "target_lost",
    error=last,
    seconds=round(time.monotonic() - sent, 3),
)
subprocess.run(["pactl", "set-default-sink", "hear_test"], check=True)
time.sleep(0.5)

missing = {**ENV, "CSPA_PIPEWIRE_SO": "libmissing.so"}
child = subprocess.run([HEAR, "1", "--json"], env=missing, capture_output=True, text=True)
error = json.loads(child.stderr)
usage = subprocess.run([HEAR, "--help"], env=missing, capture_output=True, text=True)
check(
    "missing PipeWire library",
    child.returncode == 1 and error["code"] == "missing_dependency" and usage.returncode == 0,
    error=error,
)

child, _ = start("30", "--events")
time.sleep(0.5)
os.kill(int((SESSION / "pipewire.pid").read_text()), signal.SIGTERM)
sent = time.monotonic()
last, _ = finish(child)
check(
    "lost server stops capture",
    child.returncode == 1 and last["code"] in ("target_lost", "broken_source"),
    error=last,
    seconds=round(time.monotonic() - sent, 3),
)

child = subprocess.run([HEAR, "1", "--json"], env=ENV, capture_output=True, text=True)
error = json.loads(child.stderr)
check("no server", child.returncode == 1 and error["code"] == "unsupported", error=error)

left = [p.name for p in OUT.iterdir() if p.name.startswith((".hear-", "hear-"))]
check("nothing left behind", not left, left=left)
sys.exit(failures > 0)
