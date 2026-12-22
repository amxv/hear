#!/usr/bin/env python3
"""Test of hear now on a Mac, with players that this script builds.

usage: uv run --with jsonschema macos_players.py /absolute/path/to/hear [OUTPUT_DIR]

hear must be built with the replay feature, which lets HEAR_TEST_BUNDLES name other
players than Spotify and Music. This script asks neither of those two.

With HEAR_TEST_PROMPTS=1 macOS may ask whether the program that runs this may control
"hear test player", which someone has to answer within two minutes. It is meant to ask
only once per Mac: the player is signed with an identity that stays the same when it is
built again. Never give it another one, because every new identity is a new prompt.
The answer decides what is tested: Allow all states of a player, Don't Allow the
refusal. Without the variable no player is asked. Prints one JSON line per check and
exits 1 if any check fails.
"""

import json
import os
import pathlib
import plistlib
import signal
import subprocess
import time

from harness import ENV, HEAR, OUT, check, done, parse, run

HERE = pathlib.Path(__file__).parent
PERMISSION = """
ObjC.import('AppKit')
ObjC.bindFunction('AEDeterminePermissionToAutomateTarget', ['int', ['void *', 'unsigned int', 'unsigned int', 'bool']])
function run([pid]) {
  const target = $.NSAppleEventDescriptor.descriptorWithProcessIdentifier(Number(pid))
  return $.AEDeterminePermissionToAutomateTarget(target.aeDesc, 0x2a2a2a2a, 0x2a2a2a2a, false)
}"""
TRACK = {
    "state": "playing",
    "position": 61.5,
    "id": "spotify:track:abc",
    "name": 'A "title" é',
    "artist": "One",
    "album": "Album",
    "albumArtist": "All",
    "trackNumber": 4,
    "discNumber": 1,
    "duration": 200000,
    "spotifyUrl": "spotify:track:abc",
    "artworkUrl": "https://i.scdn.co/image/1",
}


def build():
    """Makes an application. The prompt shows the name of its program."""
    name, bundle = "hear test player", "dev.hear.test.player"
    contents = OUT / f"{name}.app/Contents"
    for part in ("MacOS", "Resources"):
        (contents / part).mkdir(parents=True)
    facts = {
        "CFBundleIdentifier": bundle,
        "CFBundleName": name,
        "CFBundleExecutable": name,
        "CFBundlePackageType": "APPL",
        "LSUIElement": True,
        "NSAppleScriptEnabled": True,
        "OSAScriptingDefinition": "player.sdef",
        "NSPrincipalClass": "TestApplication",
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(facts))
    (contents / "Resources/player.sdef").write_bytes((HERE / "macos_test_player.sdef").read_bytes())
    program = contents / "MacOS" / name
    subprocess.run(["swiftc", "-O", "-o", program, HERE / "macos_test_player.swift"], check=True)
    identity = f'-r=designated => identifier "{bundle}"'
    subprocess.run(["codesign", "--force", "--sign", "-", identity, contents.parent], check=True, capture_output=True)
    return name, bundle, program


def tell(**changes):
    """Changes what the players say. Values that are None are missing."""
    new = OUT / "state.new"
    new.write_text(json.dumps({key: value for key, value in {**TRACK, **changes}.items() if value is not None}))
    new.rename(OUT / "state.json")


def start():
    child = subprocess.Popen([PLAYER[2], OUT / "state.json"])
    time.sleep(1.5)
    return child


def now():
    begun = time.monotonic()
    status, result = run("now", env=ONLY)
    return status, result, round(time.monotonic() - begun, 3)


def permission(child):
    """0 is child, -1743 is refused and -1744 is not decided yet."""
    script = ["/usr/bin/osascript", "-l", "JavaScript", "-e", PERMISSION, str(child.pid)]
    return int(subprocess.check_output(script))


def scripts():
    listed = subprocess.check_output(["ps", "-axo", "command="], text=True)
    return [line for line in listed.split("\n") if "osascript" in line and "dev.hear.test" in line]


PLAYER = build()
ONLY = {**ENV, "HEAR_TEST_BUNDLES": f"{PLAYER[0]}={PLAYER[1]}"}
tell()
status, result, took = now()
check("a closed player is not started", status == 0 and result["players"] == [] and not scripts(), result=result, seconds=took)

def frozen(send):
    """Runs hear while osascript is stopped, as if a player hung, then calls `send`."""
    child = subprocess.Popen(
        [HEAR, "now", "--json"],
        env=ONLY,
        stderr=subprocess.PIPE,
        text=True,
    )
    begun = time.monotonic()
    while not (found := subprocess.run(["pgrep", "-P", str(child.pid)], capture_output=True, text=True).stdout.split()):
        assert child.poll() is None, "osascript ended before it could be stopped"
    os.kill(int(found[0]), signal.SIGSTOP)
    if send:
        time.sleep(0.5)
        begun = time.monotonic()
        child.send_signal(send)
    _, error = child.communicate(timeout=10)
    return child.returncode, parse(error), round(time.monotonic() - begun, 3)


status, error, took = frozen(None)
check("no answer", status == 1 and error["code"] == "timeout" and took < 5 and not scripts(), error=error, seconds=took)
status, error, took = frozen(signal.SIGINT)
check("Ctrl-C while nothing answers", status == 130 and took < 0.5 and not scripts(), error=error, seconds=took)
if os.environ.get("HEAR_TEST_PROMPTS") != "1":
    print(json.dumps({"check": "players that answer or are refused", "unverified": True, "reason": "may need a prompt"}))
    done()

child = start()
before = permission(child)
if before == -1744:
    status, error, took = now()
    waited = time.monotonic()
    while permission(child) == -1744 and time.monotonic() - waited < 120:
        time.sleep(0.5)
    # An answer within hear's limit already gives a result.
    check(
        "the prompt",
        took < 5 and (status == 0 or error["code"] == "access_denied") and permission(child) != -1744,
        error=error,
        seconds=took,
        answeredAfter=round(took + time.monotonic() - waited, 1),
    )
if permission(child) != 0:
    status, error, took = now()
    check("a refused player", status == 1 and error["code"] == "access_denied" and took < 2, error=error, seconds=took)
    child.kill()
    child.wait()
    print(json.dumps({"check": "players that answer", "unverified": True, "reason": "macOS refuses them"}))
    done()

status, result, took = now()
expected = {
    "name": PLAYER[0],
    "id": PLAYER[1],
    "provider": "appleEvents",
    "pid": child.pid,
    "current": True,
    "state": "playing",
    "title": TRACK["name"],
    "artist": "One",
    "album": "Album",
    "albumArtist": "All",
    "trackNumber": 4,
    "discNumber": 1,
    "positionSeconds": 61.5,
    "durationSeconds": 200,
    "url": "https://open.spotify.com/track/abc",
    "artworkUrl": "https://i.scdn.co/image/1",
    "spotifyUri": "spotify:track:abc",
}
check("playing, with every detail", status == 0 and result["players"] == [expected], result=result, seconds=took)
tell(state="paused", artist=None, album="", trackNumber=0, artworkUrl=None, spotifyUrl="spotify:local:a:b:c:200")
_, result, _ = now()
player = result["players"][0]
check(
    "paused, with details missing",
    player["state"] == "paused"
    and [player[key] for key in ("artist", "album", "trackNumber", "artworkUrl", "url")] == [None] * 5,
    result=result,
)
tell(state="stopped")
_, result, _ = now()
check("stopped", result["players"][0]["state"] == "stopped" and result["players"][0]["title"] is None, result=result)
tell()

child.send_signal(signal.SIGSTOP)
status, error, took = now()
check("a frozen player", status == 1 and error["code"] == "timeout" and took < 5 and not scripts(), error=error, seconds=took)
asking = subprocess.Popen([HEAR, "now", "--json"], env=ONLY, stderr=subprocess.PIPE, text=True)
time.sleep(1)
sent = time.monotonic()
asking.send_signal(signal.SIGINT)
asking.wait()
took = round(time.monotonic() - sent, 3)
check("Ctrl-C while a player hangs", asking.returncode == 130 and took < 0.5 and not scripts(), seconds=took)
child.send_signal(signal.SIGCONT)
child.kill()
child.wait()
status, result, _ = now()
check("closed again", status == 0 and result["players"] == [], result=result)
done()
