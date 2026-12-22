"""Plays quiet tones on a Mac and looks at its audio system.

Shared by the macOS live tests. They are meant for a Mac someone uses: they play
only these tones and change no setting. The program that runs them, such as the
terminal, must be allowed under System Settings, Privacy & Security, Screen &
System Audio Recording, System Audio Recording Only.
"""

import json
import pathlib
import shutil
import signal
import subprocess
import threading
import time

from harness import HEAR, OUT, check, parse

QUIET = -34  # dBFS of the player's tones
PLAYER, OTHER = OUT / "wanted-app", OUT / "other-app"
source = pathlib.Path(__file__).with_name("macos_player.swift")
subprocess.run(["swiftc", "-O", "-o", PLAYER, source], check=True)
shutil.copy(PLAYER, OTHER)


def play(program, *steps):
    """Starts a player and waits until its first step runs."""
    player = subprocess.Popen(
        [program, "play", *steps], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    )
    player.stdout.readline()
    return player


def go(player):
    """Ends a `line` step. Returns when the next step runs, and at which time."""
    player.stdin.write("\n")
    player.stdin.flush()
    player.stdout.readline()
    return time.monotonic()


def note_steps(player):
    """Collects when each further step of a player starts."""
    times = []

    def note():
        for _ in player.stdout:
            times.append(time.monotonic())

    threading.Thread(target=note, daemon=True).start()
    return times


def stop(*players):
    for player in players:
        player.kill()
        player.wait()


def rest(child):
    """Waits for hear. Returns its remaining events and its stderr."""
    out, err = child.communicate(timeout=60)
    return [parse(line) for line in out.splitlines()], err


def interrupt(child):
    """Presses Ctrl-C. Returns how long hear took to end."""
    sent = time.monotonic()
    child.send_signal(signal.SIGINT)
    child.wait(timeout=10)
    return round(time.monotonic() - sent, 3)


def state():
    """The default output, taps and aggregates. Someone may change the volume."""
    found = json.loads(subprocess.check_output([PLAYER, "state"], text=True))
    del found["volume"]
    return found


def check_unchanged(before):
    """Checks that no program runs on and that Core Audio is as it was."""
    after = state()
    programs = subprocess.check_output(["ps", "-axo", "comm="], text=True).split("\n")
    left = [program for program in programs if program == HEAR or program.startswith(str(OUT))]
    check(
        "no process, device or setting is left changed",
        after == before and not left,
        before=before,
        after=after,
        processes=left,
    )
