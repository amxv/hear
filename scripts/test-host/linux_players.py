#!/usr/bin/env python3
"""Live test of hear now on Linux, with mpv and with players that misbehave.

usage: linux-session.sh python3 linux_players.py /absolute/path/to/hear [OUTPUT_DIR]

Needs mpv with its MPRIS plugin, python3-dbus and python3-gi. Prints one JSON line
per check and exits 1 if any check fails.
"""

import json
import os
import pathlib
import signal
import subprocess
import sys
import time

import audio
from harness import ENV, HEAR, OUT, check, done, run

FAKE = pathlib.Path(__file__).with_name("linux_player.py")
LOG = OUT / "calls"
PLUGINS = ["/usr/lib/mpv-mpris/mpris.so", "/etc/mpv/scripts/mpris.so", "/usr/share/mpv/scripts/mpris.so"]
SPOTIFY = {
    "PlaybackStatus": "Playing",
    "Position": 61_000_000,
    "Metadata": {
        "mpris:trackid": "/com/spotify/track/abc",
        "mpris:length": 200_000_000,
        "mpris:artUrl": "https://i.scdn.co/image/1",
        "xesam:title": "Title",
        "xesam:artist": ["One", "Two"],
        "xesam:album": "Album",
        "xesam:albumArtist": ["All"],
        "xesam:discNumber": 1,
        "xesam:trackNumber": 4,
        "xesam:url": "https://open.spotify.com/track/abc",
    },
}


def fake(name, env=ENV, **spec):
    player = subprocess.Popen(
        [sys.executable, FAKE, name, LOG, json.dumps(spec)], env=env, stdout=subprocess.PIPE, text=True
    )
    player.stdout.readline()
    return player


def stop(*players):
    for player in players:
        player.kill()
        player.wait()


def now(env=ENV):
    """Returns the exit status, the result and the seconds it took."""
    begun = time.monotonic()
    status, result = run("now", env=env)
    return status, result, round(time.monotonic() - begun, 3)


def until(state, title):
    """Waits until the only player is in this state with this track."""
    for _ in range(100):
        status, result, took = now()
        if status == 0 and [(player["state"], player["title"]) for player in result["players"]] == [(state, title)]:
            break
        time.sleep(0.05)
    return status, result, took


status, result, took = now()
check("no player", status == 0 and result["players"] == [] and result["limitedTo"] is None, result=result, seconds=took)

# A real player.
audio.write_tone(OUT / "tone.wav", 60, [1000, 1000])
tags = ["-metadata", "title=A title", "-metadata", "artist=Somebody", "-metadata", "album=An album"]
subprocess.run(["ffmpeg", "-v", "error", "-i", OUT / "tone.wav", *tags, OUT / "tone.flac"], check=True)
plugin = next(path for path in PLUGINS if os.path.exists(path))
control = OUT / "mpv.sock"
mpv = subprocess.Popen(
    ["mpv", "--no-config", "--no-video", "--no-terminal", f"--script={plugin}", f"--input-ipc-server={control}", OUT / "tone.flac"]
)


def tell(*command):
    subprocess.run(
        [sys.executable, "-c", "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(sys.argv[2].encode()); s.recv(4096)", control, json.dumps({"command": command}) + "\n"],
        check=True,
    )


status, result, took = until("playing", "A title")
time.sleep(1)
_, later, _ = now()
first, second = result["players"][0], later["players"][0]
check(
    "mpv playing",
    first["title"] == "A title"
    and first["artist"] == "Somebody"
    and first["album"] == "An album"
    and first["pid"] == mpv.pid
    and first["current"]
    and abs(first["durationSeconds"] - 60) < 0.1
    and 0.9 < second["positionSeconds"] - first["positionSeconds"] < 2,
    result=result,
    later=second["positionSeconds"],
    seconds=took,
)
_, listed = run("apps")
check("its process is one that hear apps lists", any(app["pid"] == mpv.pid for app in listed["apps"]), listed=listed)
tell("set_property", "pause", True)
_, result, _ = until("paused", "A title")
# mpv says that it is paused shortly before its position stops.
time.sleep(0.5)
_, settled, _ = now()
time.sleep(0.5)
_, again, _ = now()
check(
    "mpv paused",
    result["players"][0]["state"] == again["players"][0]["state"] == "paused"
    and result["players"][0]["title"] == "A title"
    and settled["players"][0]["positionSeconds"] == again["players"][0]["positionSeconds"],
    result=result,
    later=[answer["players"][0]["positionSeconds"] for answer in (settled, again)],
)
mpv.send_signal(signal.SIGSTOP)
status, error, took = now()
check("mpv frozen", status == 1 and error["code"] == "timeout" and took < 5, error=error, seconds=took)
interrupted = subprocess.Popen([HEAR, "now", "--json"], env=ENV, stderr=subprocess.PIPE, text=True)
time.sleep(0.5)
sent = time.monotonic()
interrupted.send_signal(signal.SIGINT)
interrupted.wait()
took = round(time.monotonic() - sent, 3)
check("Ctrl-C while a player hangs", interrupted.returncode == 130 and took < 0.5, seconds=took)
playing = fake("spotify", **SPOTIFY)
status, result, took = now()
check(
    "a frozen player beside one that plays",
    status == 0
    and [player["id"] for player in result["players"]] == ["spotify"]
    and result["players"][0]["current"]
    and [player["code"] for player in result["unavailable"]] == ["timeout"]
    and took < 5,
    result=result,
    seconds=took,
)
mpv.send_signal(signal.SIGCONT)
tell("set_property", "pause", False)
for _ in range(50):
    _, result, _ = now()
    if [player["state"] for player in result["players"]] == ["playing"] * 2:
        break
    time.sleep(0.05)
check(
    "two players at once are a choice",
    len(result["players"]) == 2 and not any(player["current"] for player in result["players"]),
    result=result,
)
stop(mpv)
status, result, took = now()
expected = {
    "name": "Spotify Player",
    "id": "spotify",
    "provider": "mpris",
    "pid": playing.pid,
    "current": True,
    "state": "playing",
    "title": "Title",
    "artist": "One, Two",
    "album": "Album",
    "albumArtist": "All",
    "trackNumber": 4,
    "discNumber": 1,
    "positionSeconds": 61,
    "durationSeconds": 200,
    "url": "https://open.spotify.com/track/abc",
    "artworkUrl": "https://i.scdn.co/image/1",
    "spotifyUri": "spotify:track:abc",
}
check("mpv closed, and Spotify's details", result["players"] == [expected], result=result, seconds=took)
stop(playing)

empty = fake("bare.NoIdentity")
status, result, _ = now()
check(
    "a player that tells nothing",
    status == 0 and result["players"][0]["name"] == "bare.NoIdentity" and result["players"][0]["state"] == "stopped",
    result=result,
)
stop(empty)

# No other command asks. The player notes every call.
player = fake("spotify", **SPOTIFY)
LOG.unlink(missing_ok=True)
tone = subprocess.Popen(["paplay", "--device=hear_test", str(OUT / "tone.wav")])
time.sleep(0.4)
watch = subprocess.Popen([HEAR, "watch"], env=ENV)
time.sleep(1.5)
statuses = {}
for args in (
    ["record", "1", str(OUT / "take.wav")],
    ["1", "--app", "paplay"],
    ["wait"],
    ["assert", "--audible"],
    ["last", "1"],
    ["status"],
    ["stop"],
    ["devices"],
    ["apps"],
    ["info", str(OUT / "take.wav")],
    ["cut", str(OUT / "take.wav"), "0", "0.5"],
    ["convert", str(OUT / "take.wav"), str(OUT / "take.flac")],
):
    command = " ".join(args[:1])
    statuses[command], result = run(*args)
    for clip in result.get("clips", []):
        path = pathlib.Path(clip["path"])
        if path.name.startswith("hear-"):
            path.unlink()
watch.wait()
for command in ("monitor", "stream"):
    child = subprocess.Popen([HEAR, command], env=ENV, stdout=subprocess.PIPE)
    child.stdout.read(8)
    child.stdout.close()
    statuses[command] = child.wait(timeout=10)
quiet = not LOG.exists()
now()
check(
    "no other command asks a player",
    quiet and set(statuses.values()) == {0} and LOG.read_text().count("GetAll") == 1,
    statuses=statuses,
    calls=LOG.read_text().split("\n"),
)
stop(player, tone)

# A bus that starts a player on demand and forbids asking another one.
services = OUT / "services"
services.mkdir()
started = OUT / "started"
(services / "sleeping.service").write_text(
    f"[D-BUS Service]\nName=org.mpris.MediaPlayer2.sleeping\nExec=/usr/bin/touch {started}\n"
)
(OUT / "bus.conf").write_text(
    f"""<busconfig><type>session</type><listen>unix:path={OUT}/bus</listen>
<servicedir>{services}</servicedir>
<policy context="default"><allow send_destination="*"/><allow eavesdrop="true"/><allow own="*"/>
<deny send_destination="org.mpris.MediaPlayer2.secret" send_interface="org.freedesktop.DBus.Properties"/></policy>
</busconfig>"""
)
bus = subprocess.Popen(["dbus-daemon", f"--config-file={OUT}/bus.conf", "--nofork"])
while not (OUT / "bus").exists():
    time.sleep(0.02)
env = {**ENV, "DBUS_SESSION_BUS_ADDRESS": f"unix:path={OUT}/bus"}
status, result, _ = now(env)
check("a closed player is not started", status == 0 and result["players"] == [] and not started.exists(), result=result)
secret = fake("secret", env=env, **SPOTIFY)
status, error, _ = now(env)
check("a refused player", status == 1 and error["code"] == "access_denied", error=error)
bus.send_signal(signal.SIGSTOP)
status, error, took = now(env)
check("a frozen D-Bus", status == 1 and error["code"] == "timeout" and took < 5, error=error, seconds=took)
bus.send_signal(signal.SIGCONT)
stop(secret, bus)
status, error, _ = now({**ENV, "DBUS_SESSION_BUS_ADDRESS": f"unix:path={OUT}/none"})
check("no D-Bus session", status == 1 and error["code"] == "unsupported", error=error)
done()
