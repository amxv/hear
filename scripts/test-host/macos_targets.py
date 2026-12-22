#!/usr/bin/env python3
"""Live test of outputs, applications and permissions on a Mac.

usage: uv run --with jsonschema macos_targets.py /absolute/path/to/hear [OUTPUT_DIR]

See macos_host.py for what it does to a Mac someone uses. It records whole
outputs for a second or two at most and deletes that at once. A second output is
used if there is one.

Prints one JSON line per check and exits 1 if any check fails.
"""

import plistlib
import resource
import shutil
import signal
import subprocess
import time

import audio
from harness import ENV, HEAR, OUT, check, done, finish, parse, run, start
from macos_host import OTHER, PLAYER, QUIET, check_unchanged, note_steps, play, state, stop


def levels(clip, begin=0.5, end=1.5):
    data = audio.read(clip["path"])[0]
    part = data[int(begin * audio.RATE) : int(end * audio.RATE)]
    return {hz: round(audio.level(part, hz), 1) for hz in (1000, 2300)}


def is_code(error, code, status):
    return status == 1 and error.get("code") == code and error.get("target") is not None


def wait_for(child, limit=10):
    """Waits for hear and returns its last event and the seconds it took."""
    sent = time.monotonic()
    last, _ = finish(child)
    return last, round(time.monotonic() - sent, 3)


before = state()
status, listed = run("devices")
ids = [device["id"] for device in listed.get("devices", [])]
check(
    "devices",
    status == 0 and listed["devices"][0]["default"] and ids[0] == before["defaultOutput"],
    listed=listed,
)
second = ids[1] if len(ids) > 1 else None

# Two applications on the same output.
players = [play(PLAYER, "tone=1000,30"), play(OTHER, "tone=2300,30")]
status, listed = run("apps")
apps = {app["pid"]: app for app in listed["apps"]}
check(
    "apps",
    status == 0 and all(apps[player.pid]["playing"] for player in players),
    listed=[apps.get(player.pid) for player in players],
)
for name, selector in (("name", ["--app", "Wanted-App"]), ("pid", ["--pid", str(players[0].pid)])):
    status, report = run("record", "2", str(OUT / f"by-{name}.wav"), *selector)
    found = levels(report["clips"][0]) if status == 0 else {}
    check(
        f"one application by {name}",
        status == 0
        and abs(found[1000] - QUIET) < 1
        and found[2300] < found[1000] - 40
        and report["target"]["pid"] == players[0].pid
        and report["frames"] == 2 * audio.RATE,
        levels=found,
        result=report if status else None,
    )
players.append(play(PLAYER, "tone=1000,30"))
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
shutil.copy(PLAYER, launcher)
parent = subprocess.Popen([launcher, "run", PLAYER, "play", "tone=1000,30"], stdout=subprocess.PIPE, text=True)
parent.stdout.readline()
own = int(subprocess.check_output(["pgrep", "-P", str(parent.pid)]))
listed = [app["pid"] for app in run("apps")[1]["apps"]]
status, report = run("record", "1", str(OUT / "launched.wav"), "--app", "wanted-app")
check(
    "a program that its launcher started has its own name",
    status == 0 and report["target"]["pid"] == own and parent.pid in listed and own not in listed,
    result=report,
)
subprocess.run(["kill", str(own)])
parent.wait()
status, error = run("1", "--app", "wanted-app")
check("no such application", status == 1 and error["code"] == "target_not_found", error=error)

# The default output holds whatever else plays, so keep it short and measure
# only the test tone.
player = play(PLAYER, "tone=1000,30")
status, report = run("record", "1.6", str(OUT / "default.wav"))
found = levels(report["clips"][0]) if status == 0 else {}
(OUT / "default.wav").unlink(missing_ok=True)
check(
    "default output",
    status == 0 and found[1000] > QUIET - 3 and report["target"]["id"] == before["defaultOutput"],
    tone=found.get(1000),
    code=report.get("code"),
)
if second:
    status, report = run("record", "2", str(OUT / "second.wav"), "--device", second)
    check("a quiet second output", is_code(report, "silence", status), error=report)
    stop(player)
    player = play(PLAYER, f"device={second}", "tone=1000,30")
    status, report = run("record", "2", str(OUT / "second.wav"), "--device", second)
    found = levels(report["clips"][0]) if status == 0 else {}
    check(
        "chosen output",
        status == 0 and abs(found[1000] - QUIET) < 1 and report["target"]["kind"] == "device",
        levels=found,
        code=report.get("code"),
    )
    status, error = run("5", "--pid", str(player.pid))
    check("an application on another output is not silence", is_code(error, "unsupported", status), error=error)
    stop(player)
    player = play(PLAYER, "tone=1000,1.5", f"device={second}", "tone=1000,30")
    status, error = run("record", "8", str(OUT / "moved.wav"), "--pid", str(player.pid))
    check("an application that moves to another output", is_code(error, "unsupported", status), error=error)
stop(player)

# An application that is armed long before it plays, then pauses, each time
# longer than hear waits for a dead source.
player = play(PLAYER, "rest=7", "tone=1000,1", "rest=6", "tone=1000,1", "rest=30")
interferer = play(OTHER, "tone=2300,30")
steps = note_steps(player)
child, ready = start("record", "17", str(OUT / "idle.wav"), "--pid", str(player.pid), "--events")
begun = time.monotonic()
last, err = finish(child)
elapsed = time.monotonic() - begun
stop(player, interferer)
times, other = [None, None], None
played = [round(at - begun, 3) for at in steps[0:3:2]]
if last["event"] == "complete":
    data = audio.read(last["clips"][0]["path"])[0]
    first = audio.onset(data, 0.01)
    later = first and audio.onset(data[first + 2 * audio.RATE :], 0.01)
    times = [first and first / audio.RATE, later and (first + later) / audio.RATE + 2]
    other = max(levels(last["clips"][0], begin, begin + 1)[2300] for begin in (0, 2, 4))
check(
    "a quiet application keeps its place in time",
    None not in times
    and all(abs(heard - at) < 0.15 for heard, at in zip(times, played, strict=True))
    and other < -100
    # macOS calls an application playing for a while after it stopped, and hear
    # vouches for the silence at the end only after that.
    and -0.1 < elapsed - 17 < 2.5
    and last["frames"] == 17 * audio.RATE,
    onsets=times,
    played=played,
    wallSeconds=round(elapsed, 3),
    otherApplication=other,
    result=last if last["event"] == "error" else None,
)

# hear must not hold up the application it waits for. One that is held up starts
# only when hear ends. Without hear a start takes up to 0.7 s.
late = []
for _ in range(4):
    player = play(PLAYER, "rest=1.5", "tone=1000,1", "rest=30")
    begun, steps = time.monotonic(), note_steps(player)
    status, report = run("record", "3", str(OUT / f"late-{len(late)}.wav"), "--pid", str(player.pid))
    late.append(round(steps[0] - begun - 1.5, 3) if steps and status == 0 else None)
    stop(player)
check("an application starts on time while hear waits", None not in late and max(late) < 1.2, secondsLate=late)

# A paused player often keeps its output running with digital silence.
player = play(PLAYER, "zero=9", "tone=1000,1", "zero=30")
usage = resource.getrusage(resource.RUSAGE_CHILDREN)
status, report = run("record", "13", str(OUT / "paused.wav"), "--pid", str(player.pid))
spent = resource.getrusage(resource.RUSAGE_CHILDREN)
stop(player)
sound = []
if status == 0:
    data = audio.read(report["clips"][0]["path"])[0]
    sound = [i / audio.RATE for i, value in enumerate(data) if abs(value) > 0.01]
check(
    "a paused application that plays silence is recorded",
    status == 0 and 8 < sound[0] < 9.2 and 0.9 < sound[-1] - sound[0] < 1.1 and report["frames"] == 13 * audio.RATE,
    sound=[sound[0], sound[-1]] if sound else None,
    cpuSeconds=round(spent.ru_utime + spent.ru_stime - usage.ru_utime - usage.ru_stime, 3),
    code=report.get("code"),
)

# Many players open their output some time before the first sound.
player = play(PLAYER, "rest=1.5", "zero=4", "tone=1000,1", "rest=30")
status, report = run("record", "7", str(OUT / "early.wav"), "--pid", str(player.pid))
stop(player)
heard = audio.onset(audio.read(report["clips"][0]["path"])[0], 0.01) if status == 0 else None
check(
    "an application that begins with silence is recorded",
    heard is not None and 4.5 < heard / audio.RATE < 6.5,
    onset=heard and heard / audio.RATE,
    code=report.get("code"),
)

# A child that begins to play while its parent is recorded.
parent = subprocess.Popen(["bash", "-c", f"{PLAYER} play tone=1000,4 & sleep 1.5; {OTHER} play tone=2300,2.5; wait"])
time.sleep(0.4)
status, report = run("record", "3", str(OUT / "tree.wav"), "--pid", str(parent.pid))
found = levels(report["clips"][0], 1.8, 2.8) if status == 0 else {}
check(
    "a child that joins later is recorded",
    status == 0 and abs(found[1000] - QUIET) < 1 and abs(found[2300] - QUIET) < 1,
    levels=found,
    code=report.get("code"),
)
parent.wait()

player = subprocess.Popen(["sleep", "60"])
begun = time.monotonic()
status, error = run("7", "--pid", str(player.pid))
elapsed = time.monotonic() - begun
check(
    "an application that never plays is silence, on schedule",
    is_code(error, "silence", status) and 0 <= elapsed - 7 < 1.3,
    error=error,
    wallSeconds=round(elapsed, 3),
)
stop(player)

for name, steps in (("playing", ["tone=1000,30"]), ("quiet", ["rest=30"])):
    player = play(PLAYER, *steps)
    child, _ = start("20", "--pid", str(player.pid), "--events")
    time.sleep(1)
    stop(player)
    last, seconds = wait_for(child)
    check(
        f"a {name} application that exits is lost",
        child.returncode == 1 and last["code"] == "target_lost" and seconds < 1,
        error=last,
        seconds=seconds,
    )

# An aggregate device stands for an output that is unplugged.
output = subprocess.Popen(
    [PLAYER, "aggregate", before["defaultOutput"]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
)
uid = output.stdout.readline().strip()
try:
    time.sleep(0.5)
    player = play(PLAYER, f"device={uid}", "tone=1000,30")
    child, ready = start("20", "--device", uid, "--events")
    time.sleep(1.5)
finally:
    output.communicate("", timeout=10)
last, seconds = wait_for(child)
stop(player)
check(
    "an output that disappears is lost",
    ready.get("event") == "ready" and child.returncode == 1 and last["code"] == "target_lost" and seconds < 3,
    ready=ready,
    error=last,
    seconds=seconds,
)

player = play(PLAYER, "tone=1000,30")
for name, sent, expected in (
    ("an interrupted recording", signal.SIGINT, 130),
    ("a terminated recording", signal.SIGTERM, 130),
    ("a killed recording", signal.SIGKILL, -signal.SIGKILL),
):
    child, _ = start("record", "20", str(OUT / "stopped.wav"), "--pid", str(player.pid), "--events")
    time.sleep(1)
    child.send_signal(sent)
    last, seconds = wait_for(child)
    check(
        f"{name} ends at once and saves nothing",
        child.returncode == expected and seconds < 1 and not (OUT / "stopped.wav").exists(),
        status=child.returncode,
        seconds=seconds,
        event=last,
    )
# A killed process cannot remove its private directory.
for path in OUT.glob(".hear-*"):
    shutil.rmtree(path)

# A terminal that may not record: an application without the usage text, which
# macOS refuses without asking. hear sees only zeros then.
bundle = OUT / "Refused.app/Contents"
(bundle / "MacOS").mkdir(parents=True)
shutil.copy(PLAYER, bundle / "MacOS/host")
with open(bundle / "Info.plist", "wb") as info:
    plistlib.dump(
        {"CFBundleIdentifier": "dev.hear.test.refused", "CFBundleExecutable": "host", "CFBundlePackageType": "APPL"},
        info,
    )
subprocess.run(["codesign", "--force", "--sign", "-", bundle.parent], check=True, capture_output=True)
for name, selector in (("application", ["--pid", str(player.pid)]), ("output", [])):
    child = subprocess.run(
        [PLAYER, "alone", bundle / "MacOS/host", "run", HEAR, "record", "2", OUT / "refused.wav", *selector, "--events"],
        env=ENV,
        capture_output=True,
        text=True,
        timeout=60,
    )
    events = [parse(line) for line in child.stdout.splitlines()]
    check(
        f"a refused {name} is an error before ready",
        child.returncode == 1 and len(events) == 1 and events[0].get("code") == "access_denied",
        events=events,
    )
stop(player)

check_unchanged(before)
done()
