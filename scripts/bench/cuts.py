#!/usr/bin/env python3
"""Compares ways to cut three clips from one file, on one machine.

usage: cuts.py /absolute/path/to/hear [--trials N] [--original COMMAND...]

Cuts three 2 s stereo WAV files out of 120 s of FLAC noise with one hear
command, three hear commands, one FFmpeg process and three FFmpeg processes.
--original adds another CLI, called three times as COMMAND cut FILE START END
OUTPUT --json. The order rotates between trials. Every method must give the same
samples. Also converts long takes to MP3 to show the length FFmpeg adds.

Prints one JSON object. Numbers from different machines do not compare.
"""

import argparse
import hashlib
import json
import os
import pathlib
import platform
import statistics
import subprocess
import tempfile
import time
import wave

parser = argparse.ArgumentParser()
parser.add_argument("hear")
parser.add_argument("--trials", type=int, default=12)
parser.add_argument("--original", nargs=argparse.REMAINDER)
options = parser.parse_args()

STARTS = [2.25, 62.25, 115.75]
FFMPEG = ["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-abort_on", "empty_output"]


def run(command):
    """Runs a command. Returns wall and CPU milliseconds and peak memory of its largest process."""
    begun = time.perf_counter()
    child = subprocess.Popen([str(part) for part in command], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    complaint = child.stderr.read()
    _, status, usage = os.wait4(child.pid, 0)
    wall = (time.perf_counter() - begun) * 1000
    child.returncode = os.waitstatus_to_exitcode(status)
    if child.returncode:
        raise SystemExit(f"{command}: {complaint.decode()}")
    return wall, (usage.ru_utime + usage.ru_stime) * 1000, usage.ru_maxrss


def samples(path):
    with wave.open(str(path), "rb") as clip:
        assert clip.getnframes() == 96000, f"{path}: {clip.getnframes()} frames"
        return hashlib.sha256(clip.readframes(96000)).hexdigest()


with tempfile.TemporaryDirectory(prefix="hear-bench-") as root:
    root = pathlib.Path(root)
    track = root / "source.flac"
    noise = "anoisesrc=r=48000:d=120:seed=123:a=0.1"
    run([*FFMPEG, "-f", "lavfi", "-i", noise, "-sample_fmt", "s16", "-ac", "2", track])
    outputs = [root / f"{index}.wav" for index in range(len(STARTS))]
    cuts = [(start, start + 2, out) for start, out in zip(STARTS, outputs)]
    seek = [["-ss", start, "-t", 2, "-i", track] for start in STARTS]
    write = [["-map", f"{index}:a:0", "-c:a", "pcm_s16le", out] for index, out in enumerate(outputs)]
    methods = {
        "hear, one command": [[options.hear, "cut", track, *sum(map(list, cuts), []), "--json"]],
        "hear, three commands": [[options.hear, "cut", track, *cut, "--json"] for cut in cuts],
        "FFmpeg, one process": [[*FFMPEG, *sum(seek, []), *sum(write, [])]],
        "FFmpeg, three processes": [
            [*FFMPEG, *inputs, "-map", "0:a:0", "-c:a", "pcm_s16le", out] for inputs, out in zip(seek, outputs)
        ],
    }
    if options.original:
        methods["original, three commands"] = [[*options.original, "cut", track, *cut, "--json"] for cut in cuts]
    names = list(methods)
    trials = {name: [] for name in names}
    first = {}
    expected = None
    for trial in range(-1, options.trials):
        for offset in range(len(names)):
            name = names[(trial + 1 + offset) % len(names)]
            wall, cpu, memory = zip(*[run(command) for command in methods[name]])
            result = {"wallMs": round(sum(wall), 2), "cpuMs": round(sum(cpu), 2), "peakRssKb": max(memory)}
            if trial < 0:
                first[name] = result
            else:
                trials[name].append(result)
            found = [samples(out) for out in outputs]
            expected = expected or found
            assert found == expected, f"{name} gave other samples"
            for out in outputs:
                out.unlink()
    left = sorted(path.name for path in root.iterdir())
    assert left == ["source.flac"], left

    padding = []
    for seconds in (547, 1199, 1200):
        take, mp3 = root / "take.wav", root / "take.mp3"
        tone = f"sine=frequency=330:sample_rate=48000:duration={seconds}"
        run([*FFMPEG, "-f", "lavfi", "-i", tone, take])
        child = subprocess.run([options.hear, "convert", take, mp3, "--json"], capture_output=True, check=True)
        clip = json.loads(child.stdout)["clips"][0]
        padding.append({"seconds": seconds, "mp3Seconds": clip["seconds"], "mp3Bytes": clip["bytes"]})
        take.unlink()
        mp3.unlink()


def version(command):
    return subprocess.run(command, capture_output=True, text=True).stdout.splitlines()[0]


def summary(name):
    column = lambda key: [result[key] for result in trials[name]]
    return {
        "medianMs": round(statistics.median(column("wallMs")), 2),
        "maxMs": max(column("wallMs")),
        "firstMs": first[name]["wallMs"],
        "medianCpuMs": round(statistics.median(column("cpuMs")), 2),
        "peakRssKb": max(column("peakRssKb")),
        "commands": len(methods[name]),
        "wallMs": column("wallMs"),
    }


print(
    json.dumps(
        {
            "system": platform.platform(),
            "processors": os.cpu_count(),
            "hear": version([options.hear, "--version"]),
            "ffmpeg": version(["ffmpeg", "-version"]),
            "trials": options.trials,
            "methods": {name: summary(name) for name in names},
            "samples": expected,
            "padding": padding,
        },
        indent=2,
    )
)
