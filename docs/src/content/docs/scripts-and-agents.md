---
title: Scripts and agents
description: How a program or an agent starts hear, waits for it and reads its results.
order: 3
category: Start
summary: The skill for agents, JSON results, events, errors, privacy and cleaning up.
---

Every command has a form for programs. `--json` prints one object. `--events` prints one object per line while something happens, and `ready` tells you when hear is listening. The [JSON Schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json) defines all of them. The examples on this page are wrapped to be readable: hear prints each object on one line. Fields and error codes may be added but keep their names and meaning.

## Give hear to an agent

An agent that can run shell commands can use hear. It needs three things:

1. **The command**, on the computer whose sound is wanted. See [Install](/docs/install).
2. **Permission on a Mac**, for the app that the agent runs in, such as the terminal or editor. The agent cannot give it to itself. Until you [allow it](/docs/install#permission-on-a-mac), recordings fail with `access_denied`.
3. **The skill**, a `SKILL.md` that comes with hear and teaches the commands, how to read the results and what to ask you first. [Copy it](/docs/install#for-agents) to where your agent looks for skills.

An agent that cannot open audio can still wait for a sound, test whether there is one, and read levels and lengths. To judge how something sounds, pass the file to a model that listens. A recording without a name of your own is split into files under 50 MiB, so a tool with that limit can open every one.

To build your own integration, give your agent these pages as plain Markdown. Add `.md` to the address of any page, or read [llms.txt](https://hear.ashray.xyz/llms.txt) for the list and [llms-full.txt](https://hear.ashray.xyz/llms-full.txt) for everything.

## Which command to use

| You want | Command |
|---|---|
| The next seconds of sound | `hear 5 --app MyGame --json` |
| A sound that you trigger | `hear 3 --app MyGame --events` |
| One sound of unknown length | `hear record --until-silence 2s --json` |
| To know when a sound begins | `hear wait --app MyGame --json` |
| To test for sound or clipping | `hear assert --audible --app MyGame --json` |
| Something that has already played | `hear last 15 --json`, while a `hear watch` runs |
| Raw samples in your own program | `hear stream --app MyGame` |
| The track a player is on | `hear now --json` |

The [command reference](/docs/command-reference) describes each one.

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
  "target": {
    "kind": "application",
    "scope": "processTree",
    "name": "MyGame",
    "id": null,
    "pid": 324350,
    "backend": "pipewire"
  },
  "source": { "sampleRate": 48000, "channels": 2, "sampleFormat": "f32" },
  "requestedSeconds": 2.0,
  "seconds": 2.0,
  "frames": 96000,
  "levels": {
    "channels": [
      { "peakDbfs": -12.25, "rmsDbfs": -15.26 },
      { "peakDbfs": -12.25, "rmsDbfs": -15.26 }
    ],
    "monoCancellation": false
  },
  "lostFrames": 0
}
```

- `clips` is a list for every command that saves files, in order, also for a single file.
- `startSeconds` is where a clip begins: in the whole recording, in the file it was cut from or in the watch.
- `seconds` and `frames` come from the saved audio, not from your request.
- `levels` are those of the original channels. `null` is digital silence.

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

The first event says what hear listens to:

```json
{
  "schemaVersion": 1,
  "event": "ready",
  "target": {
    "kind": "application",
    "scope": "processTree",
    "name": "MyGame",
    "id": null,
    "pid": 324350,
    "backend": "pipewire"
  },
  "source": { "sampleRate": 48000, "channels": 2, "sampleFormat": "f32" },
  "output": { "sampleRate": 48000, "channels": 1 },
  "requestedSeconds": 3.0
}
```

The last one is always a single `complete` or `error`. `complete` has the same fields as the result of `--json`, with the files in `clips`. Between them can be events such as `sound` and `quiet`, so skip the ones you do not need.

`hear wait`, `hear assert` and `hear watch` work the same way. `hear monitor --json` prints events without the flag. `hear stream` has no `ready` event: its first bytes mean that hear is listening.

Do not time a sound by when its event arrives. Silence can reach you [a few seconds late](/docs/command-reference#sound-quiet-and-clipping), but all positions and lengths in the events count the audio and stay exact.

## True, false and unknown

```bash
hear assert --audible --within 5s --app MyGame --json
```

```json
{
  "schemaVersion": 1,
  "assertion": "audible",
  "passed": false,
  "atSeconds": null,
  "seconds": 5.0,
  "channels": [
    { "peakDbfs": null, "rmsDbfs": null },
    { "peakDbfs": null, "rmsDbfs": null }
  ],
  "target": {
    "kind": "application",
    "scope": "processTree",
    "name": "MyGame",
    "id": null,
    "pid": 324350,
    "backend": "pipewire"
  }
}
```

| Exit status | Meaning | A test should |
|---|---|---|
| 0 | True | pass |
| 3 | False | fail |
| 1 | hear cannot tell, because the application exited or audio was lost | report an error of its own, not silence |

"Audible" says only that something sounded. Whether it was the right sound takes a recording and someone who listens.

## Errors

```json
{
  "schemaVersion": 1,
  "code": "target_not_found",
  "message": "No running application is named \"Nope\"",
  "hint": "Start the application, or run `hear apps` to list those using audio. One that runs under another name can be chosen with --pid."
}
```

With `--json` the error is on stderr. With `--events` it is the last line on stdout. Decide by `code`: `message` and `hint` are for people. The reference lists [every code](/docs/command-reference#error-codes). A failed command has saved nothing, unless `committed` lists files that were already finished.

## Samples in your own program

```bash
hear stream --app MyGame | ./my-analyzer
```

The pipe carries 48 kHz stereo as interleaved 32-bit little-endian floats and nothing else. Close it when you have enough, and hear ends with status 0. The [reference](/docs/command-reference#hear-stream) says what happens to a slow reader and to lost audio.

## Privacy

- The default output contains everything that plays, also calls and messages. Prefer `--app` where it is enough.
- hear records no microphone, opens no network connection and starts nothing that stays.
- `hear watch` listens until it is stopped. A program should start it only if its user asked for that, best with `--events`: then the watch ends when the program does.
- Recordings stay on the computer. What you do with a file afterwards, such as sending it to a model, is up to you, and the person who is recorded should know.
- Only `hear now` asks media players what they play. The first question to each one raises a prompt on a Mac.

## Cleaning up

hear never deletes a recording. Files without a name of your own are `hear-*.wav` in the temporary directory, readable only by you. Delete each one when you are done with it:

```bash
clip="$(hear 5 --json | jq --raw-output '.clips[0].path')"
rm "$clip"
```
