---
title: Scripts and agents
description: How a program starts hear, waits for it and reads its results.
order: 3
category: Start
summary: JSON results, events, raw samples, privacy and cleaning up.
---

Every command has a form for programs. `--json` prints one object, and `--events` prints one per line while something happens. The [JSON Schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json) defines all of them. Fields and error codes may be added but keep their names and meaning.

Agents can learn this page from the skill that comes with hear, see [Install](/docs/install#for-agents).

## One result

```bash
hear 2 --app MyGame --json
```

```json
{
  "schemaVersion": 1,
  "clips": [
    {
      "path": "/tmp/hear-f224895c44c206fc.wav",
      "bytes": 192044,
      "seconds": 2.0,
      "frames": 96000,
      "codec": "pcm_s16le",
      "sampleRate": 48000,
      "channels": 1,
      "tags": {},
      "startSeconds": 0.0
    }
  ],
  "target": { "kind": "application", "scope": "processTree", "name": "MyGame", "id": null, "pid": 324350, "backend": "pipewire" },
  "source": { "sampleRate": 48000, "channels": 2, "sampleFormat": "f32" },
  "requestedSeconds": 2.0,
  "seconds": 2.0,
  "frames": 96000,
  "levels": { "channels": [{ "peakDbfs": -12.25, "rmsDbfs": -15.26 }, { "peakDbfs": -12.25, "rmsDbfs": -15.26 }], "monoCancellation": false },
  "lostFrames": 0
}
```

`clips` is a list for every command that saves files, in order, also for a single file. A recording of more than 9 minutes without a name of your own has several. Each is under 50 MiB, so a tool or model with that limit can open them one after the other. `startSeconds` is where a clip begins in the whole recording, in the file it was cut from or in the watch. Lengths come from the saved audio, not from your request.

## A sound that you trigger

Start hear, wait for `ready`, then make the sound. No fixed delay is needed, and nothing after `ready` is missed:

```bash
hear 3 --app MyGame --events | while read -r event; do
  case "$event" in
    *'"event":"ready"'*) ./trigger-sound & ;;
    *'"event":"complete"'* | *'"event":"error"'*) echo "$event" ;;
  esac
done
```

The stream ends with exactly one `complete` or `error`. `complete` has the same fields as the result of `--json`. `hear wait`, `hear assert` and `hear watch` work the same way, and `hear monitor --json` prints events without the flag.

Silence can arrive up to a second late, on a Mac up to four, because hear first makes sure that the source is still there. All positions and lengths count the audio, so they stay exact. Do not time a sound by when its event arrives.

## True, false and unknown

```bash
hear assert --audible --within 5s --app MyGame --json
```

```json
{ "schemaVersion": 1, "assertion": "audible", "passed": false, "atSeconds": null, "seconds": 5.0, "channels": [{ "peakDbfs": null, "rmsDbfs": null }, { "peakDbfs": null, "rmsDbfs": null }], "target": { "kind": "application", "scope": "processTree", "name": "MyGame", "id": null, "pid": 324350, "backend": "pipewire" } }
```

Status 0 means true and 3 means false, both with this result on stdout. Status 1 means that hear cannot tell, because the application exited or audio was lost. A test should treat that as its own failure and not as silence.

## Errors

```json
{ "schemaVersion": 1, "code": "target_not_found", "message": "No running application is named \"Nope\"", "hint": "Start the application, or run `hear apps` to list those using audio. One that runs under another name can be chosen with --pid." }
```

With `--json` the error is on stderr, and with `--events` it is the last line on stdout. Decide by `code`. `message` and `hint` are for people. A failed command has saved nothing, unless `committed` lists files that were already finished.

## Several cuts at once

```bash
hear cut take.wav 0 1 a.wav 1 2 b.mp3 --json
```

One command makes up to eight files with a single FFmpeg process and saves all of them or none. Three cuts from a recording took 93 ms this way and 217 ms with three commands on one Linux machine.

## Samples in your own program

```bash
hear stream --app MyGame | ./my-analyzer
```

The pipe carries 48 kHz stereo, interleaved 32-bit little-endian floats and nothing else. There is no `ready` event. The first bytes mean that hear is listening. Close the pipe when you have enough: hear then ends with status 0. A reader that takes nothing for 5 seconds ends it with an error, because sound would be lost.

## Privacy

- The default output contains everything that plays, also calls and messages. Prefer `--app` where it is enough.
- hear records no microphone, opens no network connection and starts nothing that stays.
- `hear watch` listens until it is stopped. A program should start it only if its user asked for that, best with `--events`: then the watch ends when the program does.
- Recordings stay on the computer. What you do with a path afterwards, such as sending it to a model, is up to you, and the person who is recorded should know.
- Only `hear now` asks media players what they play. The first question to each one raises a prompt on a Mac.

## Cleaning up

hear never deletes a recording. Files without a name of your own are `hear-*.wav` in the temporary directory, readable only by you. Delete each one when you are done with it:

```bash
clip="$(hear 5 --json | jq --raw-output '.clips[0].path')"
rm "$clip"
```
