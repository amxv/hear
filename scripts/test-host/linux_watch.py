#!/usr/bin/env python3
"""Live test of a watch and the commands that reach it, on PipeWire.

usage: linux-session.sh python3 linux_watch.py /absolute/path/to/hear [OUTPUT_DIR]

Every sample of the sound it plays is known, so each saved part is compared with
the original. Traces system calls with strace. With passwordless sudo it also
creates a second user for a moment, who must not reach the watch. Prints one JSON
line per check and exits 1 if any check fails.
"""

import array
import json
import os
import pathlib
import pty
import random
import re
import shutil
import signal
import socket
import subprocess
import tempfile
import threading
import time
import wave

from harness import ENV, HEAR, OUT, check, done, parse, run, start
from linux_graph import interrupt, play, released, rest, streams

RATE = 48000
SECONDS = 40
RUN = pathlib.Path(os.environ["XDG_RUNTIME_DIR"])
ENDPOINT = RUN / "hear"
SOCKET = ENDPOINT / "watch.sock"
LAST = b'{"protocol":1,"request":"last","frames":%d}\n'

# Noise that never repeats: any 8 frames of it tell their position.
source = random.Random(7)
NOISE = array.array("h", (source.randint(-8000, 8000) for _ in range(RATE * SECONDS * 2)))
noise = OUT / "noise.wav"
with wave.open(str(noise), "wb") as out:
    out.setnchannels(2)
    out.setsampwidth(2)
    out.setframerate(RATE)
    out.writeframes(NOISE.tobytes())
INDEX = {NOISE[n * 2 : n * 2 + 16].tobytes(): n for n in range(RATE * SECONDS - 8)}


def save(seconds):
    """Saves the last seconds. Returns their position in the noise minus their
    position in the watch, both in frames, and that in the watch."""
    status, report = run("last", str(seconds), "--stereo")
    if status:
        return report, None
    clip = report["clips"][0]
    with wave.open(clip["path"]) as reader:
        data = array.array("h", reader.readframes(reader.getnframes()))
    os.unlink(clip["path"])
    first = round(clip["startSeconds"] * RATE)
    at = INDEX.get(data[:16].tobytes())
    if len(data) != round(seconds * RATE) * 2 or at is None or data != NOISE[at * 2 : at * 2 + len(data)]:
        return "differs from what was played", first
    return at - first, first


def holds(seconds):
    for _ in range(400):
        if run("status")[1].get("availableSeconds", 0) >= seconds:
            return
        time.sleep(0.05)
    raise SystemExit(f"the watch never held {seconds} s")


def usage(pid):
    """Processor seconds and resident MiB of a process."""
    fields = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    ticks = (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    return ticks, int(fields[21]) * os.sysconf("SC_PAGE_SIZE") / 2**20


def alive(pid):
    return pathlib.Path(f"/proc/{pid}").exists()


# Overlapping parts across several wraps, while one client never reads and
# others die with their samples half read.
child, ready = start("watch", "--buffer", "4", "--events")
player = play(noise)
holds(4)
time.sleep(0.5)
stalled = socket.socket(socket.AF_UNIX)
stalled.connect(str(SOCKET))
stalled.sendall(LAST % (4 * RATE))
stalled.recv(1)
offsets, positions, waits = [], [], []
begun = time.monotonic()
while time.monotonic() - begun < 18:
    dying = socket.socket(socket.AF_UNIX)
    dying.connect(str(SOCKET))
    dying.sendall(LAST % (4 * RATE))
    dying.recv(1000)
    dying.close()
    parts = []

    def one(seconds):
        asked = time.monotonic()
        parts.append((*save(seconds), time.monotonic() - asked))

    threads = [threading.Thread(target=one, args=(s,)) for s in (4, 1.25, 0.1)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    time.sleep(0.2)
    offsets += [part[0] for part in parts]
    positions += [part[1] for part in parts]
    waits += [part[2] for part in parts]
player.kill()
player.wait()
check(
    "parts are exact across wraps",
    len(set(map(str, offsets))) == 1 and isinstance(offsets[0], int) and max(positions) - min(positions) > 3 * 4 * RATE
    # The stalled client is given up after 5 s, and only then are others served.
    and 3 < max(waits) < 8
    and sorted(waits)[len(waits) // 2] < 0.5,
    parts=len(offsets),
    offsets=sorted(set(map(str, offsets))),
    wraps=round((max(positions) - min(positions)) / (4 * RATE), 1),
    longestWaitSeconds=round(max(waits), 2),
    medianSeconds=round(sorted(waits)[len(waits) // 2], 3),
    ready=ready,
)
stalled.close()

status, second = run("watch")
during = streams()
check(
    "a second watch",
    status == 1 and second["code"] == "already_watching" and len(during) == 1 and child.poll() is None,
    result=second,
    streams=during,
)

# Stop returns once nothing is captured any more.
begun = time.monotonic()
status, stopped = run("stop")
took = time.monotonic() - begun
left = streams()
events, err = rest(child)
check(
    "stop",
    status == 0
    and left == []
    and child.returncode == 0
    and events[-1]["event"] == "complete"
    and events[-1]["seconds"] == stopped["seconds"]
    and not SOCKET.exists()
    and run("status")[1] == {"schemaVersion": 1, "watching": False}
    and err == "",
    seconds=round(took, 3),
    streams=left,
    result=stopped,
)

child, _ = start("watch", "--events")
time.sleep(1)
seconds = interrupt(child)
events, _ = rest(child)
check(
    "Ctrl-C",
    child.returncode == 130 and seconds < 1 and events[-1]["code"] == "interrupted" and released() and not SOCKET.exists(),
    seconds=seconds,
)

# Nobody reads the events any more, and nothing plays that could cause one.
child, _ = start("watch", "--events")
holds(0.5)
begun = time.monotonic()
child.stdout.close()
status = child.wait(timeout=10)
took = time.monotonic() - begun
left = streams()
check(
    "the reader of the events is gone",
    status == 0 and took < 1 and left == [] and not SOCKET.exists() and child.stderr.read() == "",
    seconds=round(took, 3),
    streams=left,
)

# The same after its reader was killed instead of closing anything.
reader = subprocess.Popen(
    ["python3", "-c", "import subprocess, sys; subprocess.Popen(sys.argv[1:], stdout=subprocess.PIPE).stdout.read()", HEAR, "watch", "--events"],
    env=ENV,
)
holds(0.5)
watch = run("status")[1]["pid"]
begun = time.monotonic()
reader.kill()
reader.wait()
while alive(watch) and time.monotonic() - begun < 5:
    time.sleep(0.01)
took = time.monotonic() - begun
check("the reader of the events is killed", took < 1 and released(), seconds=round(took, 3))

# A plain watch belongs to its terminal, not to the program that started it.
subprocess.run(["bash", "-c", '"$0" watch >/dev/null 2>&1 &', HEAR], env=ENV, check=True)
holds(1)
_, state = run("status")
during = streams()
run("stop")
check(
    "a plain watch in the background",
    state["watching"] is True and len(during) == 1 and released(),
    heldSeconds=state["availableSeconds"],
)
pid, terminal = pty.fork()
if pid == 0:
    os.execve(HEAR, [HEAR, "watch"], ENV)
shown = b""
while b"hear stop" not in shown:
    shown += os.read(terminal, 4096)
holds(0.5)
during = streams()
begun = time.monotonic()
os.close(terminal)
_, status = os.waitpid(pid, 0)
took = time.monotonic() - begun
check(
    "closing the terminal of a plain watch",
    os.waitstatus_to_exitcode(status) == 130 and took < 1 and len(during) == 1 and released() and not SOCKET.exists(),
    seconds=round(took, 3),
    exitStatus=os.waitstatus_to_exitcode(status),
    shown=shown.decode().splitlines(),
)

# Death without any chance to clean up, then a new start in the same place.
child, _ = start("watch", "--events")
holds(0.5)
child.kill()
child.wait()
stale = SOCKET.exists()
gone = released()
found = [run("status")[1]["watching"], run("last", "0.1")[1]["code"], run("stop")[1]["code"]]
child, _ = start("watch", "--events")
player = play(noise)
holds(1)
time.sleep(0.5)
offset, _ = save(0.4)
player.kill()
player.wait()
check(
    "a new watch after SIGKILL",
    stale and gone and found == [False, "not_watching", "not_watching"] and isinstance(offset, int),
    staleSocketLeft=stale,
    captureReleased=gone,
    betweenThem=found,
    offset=offset,
)

# After it was suspended, a watch either finds first that audio stayed away for too
# long and ends, or that sound was missed. Then it goes on, reports all of the gap and
# starts its history again.
player = play(noise)
child.send_signal(signal.SIGSTOP)
time.sleep(7)
child.send_signal(signal.SIGCONT)
time.sleep(1.5)
_, state = run("status")
if state["watching"]:
    run("stop")
player.kill()
player.wait()
events, _ = rest(child)
missed = sum(event["frames"] for event in events if event["event"] == "loss") / RATE
check(
    "a watch that was suspended for 7 s",
    released()
    and (
        6.8 < missed < 7.5 and state["availableSeconds"] < 3
        if state["watching"]
        else events[-1]["code"] == "broken_source"
    ),
    missedSeconds=missed,
    state=state,
    end=events[-1],
)

# What a watch opens and writes, from start to stop, with no save between.
before = sorted(str(path) for path in OUT.iterdir())
trace = OUT / "trace.txt"
child = subprocess.Popen(
    ["strace", "-f", "-y", "-qq", "-e", "trace=%file,%network,write,writev,pwrite64,pwritev", "-o", str(trace), HEAR, "watch", "--buffer", "2", "--events"],
    env=ENV,
    stdout=subprocess.PIPE,
    text=True,
)
parse(child.stdout.readline())
player = play(noise)
holds(2)
time.sleep(3)
watch = run("status")[1]["pid"]
descriptors = [os.readlink(entry) for entry in pathlib.Path(f"/proc/{watch}/fd").iterdir() if entry.is_symlink()]
run("stop")
player.kill()
player.wait()
child.communicate(timeout=10)
calls = trace.read_text().splitlines()
opened = {
    match[1]
    for call in calls
    if (match := re.search(r'open(?:at)?\([^"]*"([^"]+)", [^)]*(?:O_WRONLY|O_RDWR|O_CREAT)', call)) and " = -1 " not in call
}
written = {
    match[1]
    for call in calls
    if (match := re.search(r"p?write(?:v|64)?\(\d+<([^>]*)>", call)) and match[1].startswith("/")
}
families = {match[1] for call in calls if (match := re.search(r"socket\((AF_\w+)", call))}
# Threads name themselves through /proc.
regular = [path for path in opened | written if not path.startswith(("/dev/", "/memfd:", "/proc/"))]
check(
    "a watch alone writes no audio and opens no network",
    regular == [str(ENDPOINT / "watch.lock")]
    and str(ENDPOINT / "watch.lock") not in written
    and families == {"AF_UNIX"}
    and sorted(str(path) for path in OUT.iterdir() if path != trace) == before,
    openedForWriting=sorted(opened),
    writtenTo=sorted(written),
    socketFamilies=sorted(families),
    calls=len(calls),
    descriptors=sorted({re.sub(r"\d+", "N", name) for name in descriptors}),
)

# A real second user, first as anyone, then with every permission in its way
# removed, so that only the check of the peer is left.
if subprocess.run(["sudo", "-n", "true"], capture_output=True).returncode:
    print(json.dumps({"check": "a second user", "skipped": "needs passwordless sudo"}), flush=True)
else:
    other = "hear-test-other"
    room = pathlib.Path(tempfile.mkdtemp(prefix="hear-other-", dir="/tmp"))
    subprocess.run(["sudo", "useradd", "--no-create-home", other], check=True)
    try:
        shutil.copy(HEAR, room / "hear")
        room.chmod(0o755)
        own = room / "run"
        subprocess.run(["sudo", "install", "-d", "-m", "700", "-o", other, str(own)], check=True)

        def as_other(runtime, *command):
            wanted = {"XDG_RUNTIME_DIR": str(runtime), "TMPDIR": str(own)}
            env = [f"{key}={value}" for key, value in wanted.items()]
            return subprocess.run(
                ["sudo", "-n", "-u", other, "env", "-C", "/", *env, *command], capture_output=True, text=True, timeout=30
            )

        def ask(runtime):
            answers = {}
            for command in (["status"], ["last", "0.1"], ["stop"], ["watch"]):
                result = as_other(runtime, str(room / "hear"), *command, "--json")
                try:
                    value = parse(result.stdout or result.stderr)
                except json.JSONDecodeError:
                    raise SystemExit(f"{command}: {result}") from None
                answers[command[0]] = value.get("code", value.get("watching"))
            return answers

        child, _ = start("watch", "--events")
        holds(0.5)
        separate = ask(own)
        shut = ask(RUN)
        parents = [RUN.parent, RUN]
        modes = [path.stat().st_mode & 0o777 for path in parents]
        for path in parents:
            path.chmod(0o711)
        reachable = ask(RUN)
        ENDPOINT.chmod(0o777)
        SOCKET.chmod(0o777)
        (ENDPOINT / "watch.lock").chmod(0o666)
        opened_up = ask(RUN)
        knock = """
import socket, sys
answers = []
for request in ("status", "stop", 'last","frames":4800,"x":"'):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(8)
    s.connect(sys.argv[1])
    try:
        s.sendall(('{"protocol":1,"request":"%s"}\\n' % request).encode())
        answers.append(len(s.recv(1000)))
    except ConnectionError:
        answers.append(0)
print(answers)
"""
        raw = as_other(RUN, "python3", "-c", knock, str(SOCKET))
        ENDPOINT.chmod(0o700)
        for path, mode in zip(parents, modes):
            path.chmod(mode)
        _, state = run("status")
        check(
            "a second user",
            separate["status"] is False
            and separate["last"] == separate["stop"] == "not_watching"
            and all(value not in (True, "already_watching") for value in shut.values())
            and set(reachable.values()) == {"access_denied"}
            and set(opened_up.values()) == {"access_denied"}
            and raw.stdout.strip() == "[0, 0, 0]"
            and child.poll() is None
            and state["watching"] is True
            and state["pid"] == child.pid,
            inItsOwnDirectory=separate,
            atTheWatch=shut,
            withOpenParents=reachable,
            withEverythingOpen=opened_up,
            bytesFromTheSocket=raw.stdout.strip() or raw.stderr,
            stillWatching=state,
        )
        run("stop")
        rest(child)
    finally:
        subprocess.run(["sudo", "userdel", other], check=False)
        subprocess.run(["sudo", "rm", "-rf", str(room)], check=False)

# What a watch costs, briefly.
child, _ = start("watch", "--events")
player = play(noise)
time.sleep(2)
(cpu, _), begun = usage(child.pid), time.monotonic()
time.sleep(8)
(more, memory), took = usage(child.pid), time.monotonic() - begun
player.kill()
player.wait()
_, stopped = run("stop")
rest(child)
check(
    "cost of a watch",
    released() and not alive(stopped["pid"]),
    processorPercent=round((more - cpu) / took * 100, 2),
    residentMiB=round(memory, 1),
    heldSeconds=round(stopped["seconds"], 1),
)
trace.unlink()
done()
