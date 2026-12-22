#!/usr/bin/env python3
"""Live test of what hear does to the PipeWire graph, and what the graph can do
to a recording.

usage: linux-session.sh python3 linux_isolation.py /absolute/path/to/hear [OUTPUT_DIR]

Reads the links of the graph as well as the saved samples. The last checks stop
parts of the session, so each run needs a session of its own. Prints one JSON
line per check and exits 1 if any check fails.
"""

import array
import json
import math
import os
import pathlib
import random
import signal
import subprocess
import sys
import threading
import time
import wave

import audio
from harness import ENV, HEAR, OUT, check, done, finish, parse, run, start

SESSION = pathlib.Path(os.environ["HEAR_SESSION_DIR"])
WANTED, OTHER = 1000, 2300
for hz in (WANTED, OTHER):
    audio.write_tone(OUT / f"{hz}.wav", 60, [hz, hz])


def shell(command):
    return subprocess.run(command, shell=True, capture_output=True, text=True).stdout.strip()


def play(hz, sink="hear_test", env=None):
    player = subprocess.Popen(["paplay", f"--device={sink}", str(OUT / f"{hz}.wav")], env=env)
    time.sleep(0.5)
    return player


def stop(*players):
    for player in players:
        player.kill()
        player.wait()


def graph():
    """Names of the nodes, and the links as (from, to) pairs of names."""
    found = {}
    for item in json.loads(subprocess.check_output(["pw-dump"])):
        found.setdefault(item["type"].rsplit(":", 1)[-1], []).append(item)
    props = lambda item: (item.get("info") or {}).get("props") or {}
    names = {item["id"]: props(item).get("node.name", "") for item in found.get("Node", [])}
    links = [
        (props(item).get("link.output.node"), props(item).get("link.input.node"), item["id"])
        for item in found.get("Link", [])
    ]
    own = [
        item["id"]
        for item in found.get("Node", [])
        if props(item).get("media.class") == "Stream/Input/Audio" and is_hear(names[item["id"]])
    ]
    return {
        "nodes": sorted(names.values()),
        "links": sorted({(names.get(a), names.get(b)) for a, b, _ in links}, key=str),
        "own": own,
        "own_links": [link for _, node, link in links if node in own],
        "sources": sorted({names.get(a) for a, node, _ in links if node in own}),
        "default": shell("pactl get-default-sink"),
    }


def is_hear(name):
    return name == "hear" or name.startswith("cspa-")


def levels(path, begin, end):
    part = audio.read(path)[0][int(begin * audio.RATE) : int(end * audio.RATE)]
    return {hz: round(audio.level(part, hz), 1) for hz in (WANTED, OTHER)} if part else None


def only_wanted(found):
    return found is not None and abs(found[WANTED] + 8) < 1 and found[OTHER] < found[WANTED] - 40


def clicks(samples, hz=WANTED):
    """Seconds at which a steady sine is interrupted. Three samples in a row of a
    sine fulfil an equation that any jump breaks."""
    turn = 2 * math.cos(math.tau * hz / audio.RATE)
    found = []
    for i in range(1, len(samples) - 1):
        if abs(samples[i + 1] - turn * samples[i] + samples[i - 1]) > 0.002:
            if not found or i / audio.RATE - found[-1] > 0.02:
                found.append(round(i / audio.RATE, 3))
    return found


# Others who listen to the same output hear nothing of a capture.
for kind in ("device", "app"):
    player = play(WANTED)
    before = graph()
    heard = OUT / f"heard-{kind}.raw"
    listener = subprocess.Popen(
        ["parec", "--device=hear_test.monitor", "--format=s16le", "--rate=48000", "--channels=2", "--raw"],
        stdout=heard.open("wb"),
    )
    time.sleep(1.5)
    selector = ["--device", "hear_test"] if kind == "device" else ["--pid", str(player.pid)]
    statuses = [run("record", "0.8", str(OUT / f"{kind}-{i}.wav"), *selector)[0] for i in range(5)]
    time.sleep(0.5)
    stop(listener)
    samples = array.array("h", heard.read_bytes()[: heard.stat().st_size // 4 * 4])
    heard_left = [value / 32768 for value in samples[::2]]
    begin = audio.onset(heard_left, 0.2)
    steady = heard_left[begin + 9600 : -4800] if begin is not None else []
    interrupted = clicks(steady)
    check(
        f"a listener hears nothing of a capture by {kind}",
        statuses == [0] * 5 and len(steady) > 4 * audio.RATE and not interrupted,
        clicks=interrupted,
        seconds=round(len(steady) / audio.RATE, 1),
    )

    # hear adds one stream, linked to its target alone, and leaves no trace.
    child, _ = start("record", "2", str(OUT / f"{kind}.wav"), *selector, "--events")
    time.sleep(0.7)
    during = graph()
    last, _ = finish(child)
    time.sleep(0.3)
    after = graph()
    source = "hear_test" if kind == "device" else "paplay"
    check(
        f"the graph around a capture by {kind}",
        last["event"] == "complete"
        and len(during["own"]) == 1
        and during["sources"] == [source]
        and [node for node in during["nodes"] if not is_hear(node)] == before["nodes"]
        and [link for link in during["links"] if not is_hear(link[1])] == before["links"]
        and all(after[part] == before[part] for part in ("nodes", "links", "default")),
        before=before["links"],
        during=during["links"],
        after=after["links"],
        error=last if last["event"] == "error" else None,
    )
    stop(player)

# An application opens and closes streams in child processes while another does
# the same. Only the first is ever linked.
loop = "while :; do timeout 0.7 paplay --device={sink} {file}; sleep 0.1; done"
crowd = [
    subprocess.Popen(["bash", "-c", loop.format(sink="hear_test", file=OUT / f"{hz}.wav")], start_new_session=True)
    for hz in (WANTED, OTHER, OTHER)
]
time.sleep(0.5)
child, _ = start("record", "8", str(OUT / "churn.wav"), "--pid", str(crowd[0].pid), "--events")
last, _ = finish(child)
for player in crowd:
    os.killpg(player.pid, signal.SIGKILL)
    player.wait()
data = audio.read(OUT / "churn.wav")[0] if last["event"] == "complete" else []
rounds = []
for second in range(len(data) // audio.RATE):
    part = data[second * audio.RATE : (second + 1) * audio.RATE]
    power = sum(value * value for value in part) / len(part)
    # The tone alone is at -11 dB. It starts anew with every stream, so its parts
    # can cancel each other in a measurement of one frequency.
    rounds.append({"all": round(10 * math.log10(max(power, 1e-12)), 1), OTHER: round(audio.level(part, OTHER), 1)})
check(
    "streams that come and go",
    len(rounds) == 8 and all(-20 < found["all"] < -10 and found[OTHER] < -45 for found in rounds),
    levels=rounds,
    result=last if last["event"] == "error" else None,
)

# Attempts to move the recording, also remembered for the next one.
players = [play(WANTED), play(OTHER, "hear_other")]
child, _ = start("record", "3", str(OUT / "moved.wav"), "--device", "hear_test", "--events")
time.sleep(0.5)
output = shell("pactl list short source-outputs | cut -f1")
subprocess.run(["pactl", "move-source-output", output, "hear_other.monitor"], capture_output=True)
for own in graph()["own"]:
    subprocess.run(["pw-metadata", str(own), "target.object", "hear_other"], capture_output=True)
subprocess.run(["pactl", "set-source-output-volume", output, "10%"], capture_output=True)
subprocess.run(["pactl", "set-source-output-mute", output, "1"], capture_output=True)
time.sleep(0.5)
moved = graph()["sources"]
last, _ = finish(child)
time.sleep(1.5)
status, again = run("record", "1", str(OUT / "again.wav"), "--device", "hear_test")
found = [
    levels(OUT / "moved.wav", 2, 2.9) if last["event"] == "complete" else None,
    levels(OUT / "again.wav", 0.1, 0.9) if status == 0 else None,
]
check(
    "a mixer cannot move or mute a recording",
    moved == ["hear_test"] and all(map(only_wanted, found)),
    sources=moved,
    levels=found,
    results=[found for found in (last, again) if "code" in found],
)

# Settings for PipeWire's own tools do not redirect a recording.
path = OUT / "steered.wav"
status, report = run(
    "record", "1", str(path), "--device", "hear_test", env={**ENV, "PIPEWIRE_NODE": "hear_other", "PIPEWIRE_QUANTUM": "64/48000"}
)
found = levels(path, 0.1, 0.9) if status == 0 else None
check("the environment cannot redirect a recording", only_wanted(found), levels=found)

# Sound that plays while hear is held up is lost. PipeWire's own blocks may cover
# shorter times than these.
missed = []
for kind, selector in (("device", ["--device", "hear_test"]), ("app", ["--pid", str(players[0].pid)])):
    for pause in (0.3, 0.3, 2):
        child, _ = start("record", "2", str(OUT / "held.wav"), *selector, "--events")
        time.sleep(0.6)
        child.send_signal(signal.SIGSTOP)
        time.sleep(pause)
        child.send_signal(signal.SIGCONT)
        last, _ = finish(child)
        missed.append([kind, pause, last.get("code", last["event"]), last.get("message")])
        (OUT / "held.wav").unlink(missing_ok=True)
check("sound missed by a held process is reported", all(code == "discontinuity" for _, _, code, _ in missed), runs=missed)

# The same for every live command, with noise in which any 8 frames tell their
# position, so that a hidden gap would show.
source = random.Random(7)
noise = array.array("h", (source.randint(-8000, 8000) for _ in range(audio.RATE * 60 * 2)))
where = {noise[n * 2 : n * 2 + 16].tobytes(): n for n in range(audio.RATE * 60 - 8)}
with wave.open(str(OUT / "noise.wav"), "wb") as out:
    out.setnchannels(2)
    out.setsampwidth(2)
    out.setframerate(audio.RATE)
    out.writeframes(noise.tobytes())


def jumps(samples):
    """How often stereo samples of the noise leave their order."""
    offsets, at = [], 0
    while at < len(samples) // 2 - 8:
        found = where.get(samples[at * 2 : at * 2 + 16].tobytes())
        if found is not None and (not offsets or offsets[-1] != found - at):
            offsets.append(found - at)
        at += 1 if found is None else 16
    return len(offsets) - 1


def hold(child, seconds):
    child.send_signal(signal.SIGSTOP)
    time.sleep(seconds)
    child.send_signal(signal.SIGCONT)


stop(*players)
noisy = subprocess.Popen(["paplay", "--device=hear_test", str(OUT / "noise.wav")])
time.sleep(0.5)
child, _ = start("watch", "--device", "hear_test", "--events")
time.sleep(3)
hold(child, 0.5)
time.sleep(2.5)
status, early = run("last", "4", str(OUT / "early.wav"), "--stereo")
status_late, late = run("last", "2", str(OUT / "late.wav"), "--stereo")
time.sleep(1)
_, stopped = run("stop")
events = [parse(line) for line in child.communicate(timeout=10)[0].splitlines()]
losses = [event for event in events if event["event"] == "loss"]
data = []
if status_late == 0:
    with wave.open(str(OUT / "late.wav"), "rb") as file:
        data = array.array("h", file.readframes(file.getnframes()))
check(
    "a watch drops what came before missed sound",
    len(losses) == 1
    and abs(losses[0]["atSeconds"] - 3) < 0.3
    and abs(losses[0]["frames"] / audio.RATE - 0.5) < 0.1
    and status == 1
    and early["code"] == "insufficient_history"
    and status_late == 0
    and len(data) == 2 * 2 * audio.RATE
    and jumps(data) == 0
    and events[-1]["event"] == "complete",
    losses=losses,
    early=early,
    late=late if status_late else jumps(data),
)

child = subprocess.Popen(
    [HEAR, "stream", "--device", "hear_test"], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE
)
received = [child.stdout.read(8)]
reader = threading.Thread(target=lambda: received.append(child.stdout.read()))
reader.start()
time.sleep(1.5)
hold(child, 0.5)
status = child.wait(timeout=5)
reader.join()
data = b"".join(received)
values = array.array("f", data[: len(data) // 8 * 8])
steps = array.array("h", (round(value * 32768) for value in values))
said = child.stderr.read().decode()
check(
    "a stream ends at missed sound",
    status == 1 and "lost" in said and len(steps) > 2 * audio.RATE and jumps(steps) == 0,
    seconds=len(steps) / 2 / audio.RATE,
    jumps=jumps(steps),
    stderr=said,
)
stop(noisy)

# The only sound plays while hear is held up. Nobody may say that it was quiet.
found = {}
for name, command in (
    ("wait", ["wait", "--timeout", "3"]),
    ("assert", ["assert", "--audible", "--within", "3s"]),
    ("until silence", ["record", "--until-silence", "1s", "--timeout", "3", str(OUT / "unheard.wav")]),
):
    child, _ = start(*command, "--device", "hear_test", "--events")
    time.sleep(0.5)
    child.send_signal(signal.SIGSTOP)
    subprocess.run(["timeout", "0.6", "paplay", "--device=hear_test", str(OUT / "1000.wav")])
    time.sleep(0.2)
    child.send_signal(signal.SIGCONT)
    last, _ = finish(child)
    found[name] = [child.returncode, last.get("code", last)]
check(
    "sound that was missed is neither absent nor heard",
    all(result == [1, "discontinuity"] for result in found.values()),
    results=found,
)
players = [play(WANTED), play(OTHER, "hear_other")]

# hear starts itself again at the beginning. Names, arguments and Ctrl-C survive.
link = OUT / "höre zu"
link.symlink_to(HEAR)
path = OUT / "ein Ton.wav"
child = subprocess.run(
    [link, "record", "0.5", str(path), "--device", "hear_test", "--json"], env=ENV, capture_output=True, text=True
)
report = parse(child.stdout or child.stderr)
child = subprocess.Popen([link, "20", "--events"], env=ENV, stdout=subprocess.PIPE, text=True)
parse(child.stdout.readline())
handled = pathlib.Path(f"/proc/{child.pid}/cmdline").read_bytes().split(b"\0")[0].decode()
child.send_signal(signal.SIGINT)
last = parse(child.communicate(timeout=5)[0])
check(
    "started through a link",
    report.get("clips", [{}])[0].get("path") == str(path) and handled == str(link) and last["code"] == "interrupted"
    and child.returncode == 130,
    result=report,
    handled=handled,
    last=last,
)

# A recording that has lost its link is not silence.
for back in (False, True):
    child, _ = start("8", "--device", "hear_test", "--events")
    time.sleep(1)
    cut = graph()
    for link in cut["own_links"]:
        subprocess.run(["pw-link", "-d", str(link)], check=True)
    sent = time.monotonic()
    if back:
        time.sleep(1.5)
        for side in ("FL", "FR"):
            subprocess.run(["pw-link", f"hear_test:monitor_{side}", f"hear:input_{side}"], check=True)
    last, _ = finish(child)
    check(
        "a cut link is an error" if not back else "a link that comes back leaves a gap",
        last.get("code") == ("discontinuity" if back else "broken_source"),
        error=last,
        seconds=round(time.monotonic() - sent, 2),
    )
stop(*players)

# An output with six channels, and a program that names none of its channels.
module = shell("pactl load-module module-null-sink sink_name=six channels=6 channel_map=surround-51")
time.sleep(0.3)


def raw(name, tones):
    path = OUT / f"{name}.raw"
    frames = range(8 * audio.RATE)
    cycle = [[round(12000 * math.sin(math.tau * hz * i / audio.RATE)) for i in range(480)] for hz in tones]
    path.write_bytes(array.array("h", [side[i % 480] for i in frames for side in cycle]).tobytes())
    return path


def pacat(path, channels, sink):
    count = len(channels.split(","))
    player = subprocess.Popen(
        ["pacat", "--playback", "--raw", "--rate=48000", "--format=s16le", f"--channels={count}"]
        + [f"--channel-map={channels}", f"--device={sink}", str(path)]
    )
    time.sleep(0.5)
    return player


centre = raw("centre", [OTHER, OTHER, WANTED, OTHER, OTHER, OTHER])
player = pacat(centre, "front-left,front-right,front-center,lfe,rear-left,rear-right", "six")
found = {}
for kind, selector in (("device", ["--device", "six"]), ("app", ["--pid", str(player.pid)])):
    path = OUT / f"six-{kind}.wav"
    status, report = run("record", "1", str(path), *selector)
    found[kind] = levels(path, 0.1, 0.9) if status == 0 else report
stop(player)
check("surround sound", all(isinstance(value, dict) and WANTED in value for value in found.values()), levels=found)
player = pacat(raw("unnamed", [WANTED, WANTED]), "aux0,aux1", "hear_test")
status, error = run("2", "--pid", str(player.pid))
check(
    "a program hear cannot link is not silence",
    status == 1 and error["code"] == "no_frames",
    error=error,
)
stop(player)
subprocess.run(["pactl", "unload-module", module], check=True)

# A process ID that is used again by a stranger.
REUSE = """
import os, pwd, sys
wanted, user, command = int(sys.argv[1]), pwd.getpwnam(sys.argv[2]), sys.argv[3:]
for _ in range(200):
    with open("/proc/sys/kernel/ns_last_pid", "w") as last:
        last.write(str(wanted - 1))
    child = os.fork()
    if child == 0:
        if os.getpid() != wanted:
            os._exit(1)
        os.setgid(user.pw_gid)
        os.setuid(user.pw_uid)
        os.execvp(command[0], command)
    if child == wanted:
        print("reused", flush=True)
    if os.waitpid(child, 0)[0] == wanted:
        break
"""
if subprocess.run(["sudo", "-n", "true"], capture_output=True).returncode == 0:
    parent = subprocess.Popen(
        ["bash", "-c", f"paplay --device=hear_test {OUT / '1000.wav'} & echo $!; wait; sleep 30"],
        stdout=subprocess.PIPE,
        text=True,
    )
    reused = int(parent.stdout.readline())
    time.sleep(0.5)
    child, _ = start("record", "5", str(OUT / "reused.wav"), "--pid", str(parent.pid), "--events")
    time.sleep(1)
    os.kill(reused, signal.SIGKILL)
    time.sleep(0.5)
    user = shell("id -un")
    stranger = subprocess.Popen(
        ["sudo", "-n", "--preserve-env=PULSE_SERVER,XDG_RUNTIME_DIR", sys.executable, "-c", REUSE]
        + [str(reused), user, "paplay", "--device=hear_test", str(OUT / "2300.wav")],
        stdout=subprocess.PIPE,
        text=True,
    )
    happened = stranger.stdout.readline().strip()
    time.sleep(1)
    sources = graph()
    last, _ = finish(child)
    subprocess.run(["sudo", "-n", "pkill", "-x", "paplay"])
    stop(parent)
    if happened:
        check(
            "a reused process ID",
            last.get("code") == "target_lost",
            links=sources["links"],
            result=last,
        )
    else:
        print(json.dumps({"skipped": "a reused process ID, which this host gave to nobody"}))

    # A sandbox with process IDs of its own, like Flatpak.
    inside = subprocess.Popen(
        ["sudo", "-n", "unshare", "--pid", "--fork", "--mount-proc", "sudo", "-n", "-u", user, "env"]
        + [f"PULSE_SERVER={os.environ['PULSE_SERVER']}", "paplay", "--device=hear_test", str(OUT / "1000.wav")],
    )
    time.sleep(1)
    _, listed = run("apps")
    confined = shell("pgrep -n -x paplay")
    status, error = run("1", "--pid", confined or "1")
    subprocess.run(["sudo", "-n", "pkill", "-x", "paplay"])
    inside.wait()
    if confined:
        check(
            "an application in a sandbox is refused",
            status == 1 and error["code"] == "unsupported" and not listed["apps"],
            error=error,
            listed=listed["apps"],
        )
    else:
        print(json.dumps({"skipped": "an application in a sandbox, which this host cannot start"}))
else:
    print(json.dumps({"skipped": "reused process ID and sandbox, which need sudo without a password"}))

# The output goes away and another takes its name.
module = shell("pactl load-module module-null-sink sink_name=twin")
time.sleep(0.4)
child, _ = start("10", "--device", "twin", "--events")
time.sleep(0.5)
subprocess.run(["pactl", "unload-module", module], check=True)
module = shell("pactl load-module module-null-sink sink_name=twin")
player = play(OTHER, "twin")
last, _ = finish(child)
stop(player)
subprocess.run(["pactl", "unload-module", module], check=True)
check("an output replaced by its namesake", last.get("code") in ("target_lost", "broken_source"), error=last)

# Without its library, only capture is missing.
missing = {**ENV, "CSPA_PIPEWIRE_SO": "libmissing.so"}
source = OUT / "file.wav"
audio.write_tone(source, 1, [WANTED, WANTED])
results = [
    subprocess.run([HEAR, *args], env=missing, capture_output=True, text=True)
    for args in (["record", "--help"], ["info", str(source), "--json"], ["devices", "--json"], ["1", "--json"])
]
errors = [parse(result.stderr) for result in results[2:]]
check(
    "without the PipeWire library, files still work",
    [result.returncode for result in results] == [0, 0, 1, 1]
    and all(error["code"] == "missing_dependency" for error in errors),
    error=errors[-1],
)

# PipeWire's library complains on stderr, which has to stay one JSON object.
status, error = run("devices", env={**ENV, "PIPEWIRE_CONFIG_DIR": "/missing"})
check("a broken PipeWire installation", status == 1 and error["code"] == "unsupported", error=error)

# A restricted session.
socket = pathlib.Path(os.environ["XDG_RUNTIME_DIR"]) / "pipewire-0"
mode = socket.stat().st_mode & 0o777
socket.chmod(0)
refused = [run("devices"), run("apps"), run("1")]
socket.chmod(mode)
check(
    "a session that refuses access",
    all(status == 1 and error["code"] == "access_denied" for status, error in refused),
    error=refused[-1][1],
)

# A server that hangs, first during a capture and then before one.
server = int((SESSION / "pipewire.pid").read_text())
child, _ = start("20", "--device", "hear_test", "--events")
time.sleep(0.5)
os.kill(server, signal.SIGSTOP)
sent = time.monotonic()
last, _ = finish(child)
during = round(time.monotonic() - sent, 1)
sent = time.monotonic()
status, error = run("1")
before = round(time.monotonic() - sent, 1)
os.kill(server, signal.SIGCONT)
check(
    "a server that hangs",
    last.get("code") == "broken_source" and error["code"] == "broken_source" and during < 8 and before < 12,
    during=last,
    before=error,
    seconds=[during, before],
)
time.sleep(1)

# Nothing links a new stream without a session manager.
player = play(WANTED)
os.kill(int((SESSION / "wireplumber.pid").read_text()), signal.SIGTERM)
time.sleep(0.5)
# PulseAudio's library, which hear must not use, complains about such a display.
status, error = run("1", "--device", "hear_test", env={**ENV, "DISPLAY": ":77"})
stop(player)
check("no session manager", status == 1 and error["code"] == "no_frames", error=error)
done()
