#!/usr/bin/env python3
"""Runs every documented example on Linux.

usage: linux-session.sh python3 examples.py /absolute/path/to/hear [OUTPUT_DIR]

Takes the shell examples of the README, the docs pages and the agent skill, and
runs each `hear` command among them as it is written, in a directory that holds
nothing but the files it reads. Applications with the names in the examples play
tones meanwhile. A command that a new example adds is run without a change here.
An example that lost audio runs once more if stalls.py measured that the machine
stalled at that moment, and both outcomes are printed. Any other loss fails. Without
sudo nothing is measured. Needs jq and FFmpeg. Prints one JSON line per example and
exits 1 if any fails.
"""

import array
import json
import math
import os
import pathlib
import re
import shutil
import signal
import subprocess
import threading
import time

import audio
from harness import ENV, HEAR, OUT, check, done, parse, run

ROOT = pathlib.Path(__file__).parents[2]
PAGES = [ROOT / "README.md", ROOT / "skills/hear/SKILL.md", *sorted((ROOT / "docs/src/content/docs").glob("*.md"))]
APPS = ["Music", "MyGame"]
RATE = audio.RATE
# Stand-ins for programs of the reader.
TOOLS = {
    "my-analyzer": "#!/bin/sh\nhead -c 1000000 | wc -c\n",
    "trigger-sound": "#!/bin/sh\nexec paplay --device=hear_test $CHIME\n",
}


class Players(threading.Thread):
    """Applications that play a steady tone, or one with long pauses."""

    def __init__(self):
        super().__init__(daemon=True)
        self.pauses = self.over = False
        self.children = []
        for name in APPS:
            program = OUT / "apps" / name
            program.parent.mkdir(exist_ok=True)
            shutil.copy(shutil.which("pacat"), program)
            options = ["--device=hear_test", f"--rate={RATE}", "--channels=1", "--format=s16le", "--latency-msec=200"]
            self.children.append(subprocess.Popen([program, *options], stdin=subprocess.PIPE))

    def run(self):
        size, position = RATE // 50, 0
        while not self.over:
            # A second of sound every six seconds.
            quiet = self.pauses and position // RATE % 6
            block = array.array(
                "h", (0 if quiet else round(3000 * math.sin(math.tau * 440 * n / RATE)) for n in range(position, position + size))
            )
            position += size
            for child in self.children:
                child.stdin.write(block.tobytes())
                child.stdin.flush()

    def stop(self):
        self.over = True
        self.join()
        for child in self.children:
            child.kill()


def examples():
    """The commands of each page. A small script is one example, other lines are one each."""
    for page in PAGES:
        for block in re.findall(r"^```(?:bash|sh)\n(.*?)^```", page.read_text(), re.M | re.S):
            if not re.search(r"^hear\b|\$\(hear\b", block, re.M):
                continue
            lines = [block] if "\ndone" in block or "$(hear" in block else re.findall(r"^hear\b.*", block, re.M)
            for line in lines:
                yield page.relative_to(ROOT), line if "\n" in line else line.split(" #")[0].strip()


class Stalls(threading.Thread):
    """When the machine held up a processor, by stalls.py."""

    def __init__(self):
        super().__init__(daemon=True)
        self.found = []
        self.child = subprocess.Popen(
            ["sudo", "-n", "chrt", "--fifo", "99", "python3", pathlib.Path(__file__).with_name("stalls.py")],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        self.measures = bool(self.child.stdout.readline())
        self.start()

    def run(self):
        for line in self.child.stdout:
            self.found.append(json.loads(line))

    def behind(self, facts):
        """The stalls that explain the loss which ended a command, if that is what failed."""
        lost = re.search(r"lost (?:(\d+) frames)?", facts["stdout"] + facts["stderr"])
        if not lost:
            return []
        time.sleep(0.1)
        # hear ends with the first loss. Starting and ending take a moment besides.
        begin = facts["ended"] - int(lost[1] or 0) / RATE - 0.5
        return [stall for stall in self.found if begin < stall["end"] < facts["ended"] + stall["held"]]

    def stop(self):
        self.child.stdin.close()
        self.child.wait()


def prepare(folder, command):
    """Makes the files a command reads and leaves out those it creates."""
    words = [word for word in command.split() if re.fullmatch(r"[\w-]+\.\w+", word)]
    reads = {"cut": words[:1], "convert": words[:1], "info": words, "assert": words}.get((command.split() + [""])[1], [])
    for name in reads:
        shutil.copy(OUT / "fixtures" / name, folder / name)


def shell(folder, command, limit=60):
    began = time.monotonic()
    child = subprocess.run(["bash", "-c", command], cwd=folder, env=env, capture_output=True, timeout=limit)
    return child, round(time.monotonic() - began, 2)


def interrupted(folder, command):
    """A command without an end, stopped with Ctrl-C after two seconds."""
    child = subprocess.Popen(
        ["bash", "-c", f"exec {command}"], cwd=folder, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    time.sleep(2)
    child.send_signal(signal.SIGINT)
    return child, child.communicate(timeout=10)


def attempt(command, folder):
    """Runs an example in a directory of its own. Returns whether it worked, and the facts."""
    folder.mkdir()
    prepare(folder, command)
    if command.startswith("hear monitor"):
        child, (out, err) = interrupted(folder, command)
        passed, took = child.returncode == 130 and out, 2
    else:
        child, took = shell(folder, command)
        out, err = child.stdout, child.stderr
        passed = child.returncode == 0
    if passed and ("--json" in command or "--events" in command) and "$(" not in command:
        events = [parse(line) for line in out.splitlines()]
        passed = events and events[-1].get("event") in (None, "complete")
    facts = {"status": child.returncode, "seconds": took, "ended": round(time.monotonic(), 3)}
    if not passed:
        facts |= {"stdout": out.decode(errors="replace")[-600:], "stderr": err.decode()[-600:]}
    return passed, facts


fixtures = OUT / "fixtures"
fixtures.mkdir()
audio.write_tone(fixtures / "take.wav", 30, [440, 440])
audio.write_tone(OUT / "chime.wav", 1, [880, 880])
long = ["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=440:r=48000:d=240"]
subprocess.run([*long, fixtures / "mix.flac"], check=True)
tools = OUT / "bin"
tools.mkdir()
(tools / "hear").symlink_to(HEAR)
for name, text in TOOLS.items():
    (tools / name).write_text(text)
    (tools / name).chmod(0o755)
env = {**ENV, "PATH": f"{tools}:{os.environ['PATH']}", "CHIME": str(OUT / "chime.wav")}

stalls = Stalls()
players = Players()
players.start()
for _ in range(100):
    if {app["name"] for app in run("apps")[1]["apps"]} >= set(APPS):
        break
    time.sleep(0.1)

# One watch serves every example that needs one.
heard = open(OUT / "watch.jsonl", "w+")
watch = subprocess.Popen([HEAR, "watch", "--events"], env=ENV, stdout=heard)
seen = set()
for page, written in examples():
    if written in seen or "\n" not in written and written.split()[1:2] in (["watch"], ["stop"]):
        continue
    seen.add(written)
    command = re.sub(r"--device ID\b", "--device hear_test", written)
    command = re.sub(r"--pid \d+", f"--pid {players.children[0].pid}", command)
    command = command.replace("./", "")
    if command.startswith("hear last"):
        while run("status")[1]["availableSeconds"] < 15:
            time.sleep(0.5)
    players.pauses = "--until-silence" in command
    passed, facts = attempt(command, OUT / f"example-{len(seen)}")
    if not passed and (held := stalls.behind(facts)):
        # hear said so as it should, which is no fault of the example.
        first = facts | {"stalls": held}
        passed, facts = attempt(command, OUT / f"example-{len(seen)}-again")
        facts["firstLostAudio"] = first
    check(f"{page}: {written.splitlines()[0]}", passed, **facts)

for command in ("watch", "stop"):
    check(f"hear {command}", any(command in written for _, written in examples()))
status, stopped = run("stop")
status = status or watch.wait(timeout=5)
heard.seek(0)
losses = [event for event in map(parse, heard) if event["event"] == "loss"]
check("the watch ends", status == 0, result=stopped, losses=losses)
players.stop()
stalls.stop()
check("stalls of the machine", True, measured=stalls.measures, count=len(stalls.found))
# Recordings without a name are the reader's to delete.
for path in OUT.glob("hear-*.wav"):
    path.unlink()
done()
