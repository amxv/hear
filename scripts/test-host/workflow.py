#!/usr/bin/env python3
"""The whole workflow of an agent with hear, on a live system.

usage, on Linux: linux-session.sh python3 workflow.py /absolute/path/to/hear [OUTPUT_DIR]
usage, on a Mac: python3 workflow.py /absolute/path/to/hear [OUTPUT_DIR]

Finds an application, records it from `ready` on while another one plays, asserts
that its sound came, takes the three notes out of the recording and checks the
clips with code that is not hear's. No step waits for a fixed time. On a Mac the
player is quiet, and the program that runs this must be allowed to record system
audio. Prints one JSON line per check and exits 1 if any check fails.
"""

import array
import math
import shutil
import subprocess
import sys

import audio
from harness import OUT, check, done, parse, run, start

RATE = audio.RATE
NOTES, INTERFERER = (440, 1320, 660), 2500
SECONDS, STEP = 0.5, 0.75  # of a note, and from one note to the next
NAME = "hear-workflow-notes"


class LinuxPlayer:
    """A program with an open stream that plays what it is sent."""

    def __init__(self, name):
        program = OUT / name
        shutil.copy(shutil.which("pacat"), program)
        options = ["--device=hear_test", "--rate=48000", "--channels=1", "--format=s16le", "--latency-msec=40"]
        self.child = subprocess.Popen([program, *options], stdin=subprocess.PIPE)

    def play(self, notes, seconds, step):
        frames = [
            round(0.3 * 32767 * math.sin(math.tau * note * n / RATE)) if n < seconds * RATE else 0
            for note in notes
            for n in range(round(step * RATE))
        ]
        self.child.stdin.write(array.array("h", frames).tobytes())
        self.child.stdin.flush()

    def stop(self):
        self.child.kill()
        self.child.wait()


class MacPlayer:
    """A program that opens its output for each note."""

    def __init__(self, name):
        import macos_host

        self.host = macos_host
        self.program = OUT / name
        shutil.copy(macos_host.PLAYER, self.program)
        steps = [step for note in NOTES for step in (f"tone={note},{SECONDS}", f"rest={STEP - SECONDS}")]
        # The interferer is told to play first and for longer than the recording.
        if name != NAME:
            steps = [f"tone={INTERFERER},30"]
        # macOS lists an application only once it has opened an output.
        self.child = macos_host.play(self.program, "zero=0.3", "line=1", *steps, "rest=60")
        self.child.stdout.readline()

    def play(self, *_):
        self.host.go(self.child)

    def stop(self):
        self.host.stop(self.child)


Player = MacPlayer if sys.platform == "darwin" else LinuxPlayer
player, other = Player(NAME), Player("hear-workflow-other")

# 1. Which applications could be recorded?
for _ in range(50):
    _, listed = run("apps")
    found = [app for app in listed["apps"] if NAME in app["name"]]
    if found:
        break
check("discovery", len(found) == 1 and found[0]["pid"] == player.child.pid, found=found)
name = found[0]["name"]

# 2. The recording is armed before anything plays.
other.play([INTERFERER], 9, 9)
take = OUT / "take.wav"
child, ready = start("record", "5", str(take), "--app", name, "--events")
player.play(NOTES, SECONDS, STEP)
events = [ready, *(parse(line) for line in child.communicate(timeout=60)[0].splitlines())]
check(
    "armed on ready, then recorded",
    [event["event"] for event in events] == ["ready", "complete"] and ready["target"]["pid"] == player.child.pid,
    ready=ready,
    result=events[-1],
)
if events[-1]["event"] != "complete":
    done()

# 3. Did the sound come through, and when?
status, verdict = run("assert", str(take), "--audible")
check("assert that it is audible", status == 0 and verdict["passed"] and verdict["atSeconds"] is not None, result=verdict)
status, clean = run("assert", str(take), "--no-clipping")
check("assert that nothing clips", status == 0 and clean["passed"], result=clean)
status, quiet = run("assert", "--audible", "--within", "1", "--app", name)
check("a quiet application fails the assertion", status == 3 and quiet["passed"] is False, result=quiet)

# 4. One command takes the three notes out of the recording.
begins = [verdict["atSeconds"] + index * STEP for index in range(len(NOTES))]
if sys.platform == "darwin":
    # Every note opens the output again, so find each one in what is left.
    begins = [verdict["atSeconds"]]
    while len(begins) < len(NOTES):
        rest = OUT / f"rest-{len(begins)}.wav"
        after = begins[-1] + SECONDS + 0.1
        run("cut", str(take), str(after), "5", str(rest))
        begins.append(after + run("assert", str(rest), "--audible")[1]["atSeconds"])
clips = [OUT / f"note-{index}.wav" for index in range(len(NOTES))]
ranges = [str(part) for at, clip in zip(begins, clips) for part in (round(at, 3), round(at + 0.45, 3), clip)]
status, cut = run("cut", str(take), *ranges)
check("three cuts in one command", status == 0 and len(cut["clips"]) == len(NOTES), result=cut)

# 5. Each clip holds its note alone, by measurements that share no code with hear.
for note, clip in zip(NOTES, clips):
    data = audio.read(clip)[0]
    middle = data[RATE // 20 : RATE * 2 // 5]
    levels = {hz: round(audio.level(middle, hz), 1) for hz in (*NOTES, INTERFERER)}
    rest = max(level for hz, level in levels.items() if hz != note)
    decoded = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", clip, "-f", "s16le", "-"], capture_output=True, check=True
    )
    status, info = run("info", str(clip))
    check(
        f"the clip with {note} Hz",
        levels[note] - rest > 40
        and len(decoded.stdout) == len(data) * 2
        and not decoded.stderr
        and (info["codec"], info["sampleRate"], info["channels"]) == ("pcm_s16le", RATE, 1),
        levels=levels,
        seconds=info["seconds"],
        path=str(clip),
    )
player.stop()
other.stop()
for path in OUT.glob("hear-workflow-*"):
    path.unlink()
done()
