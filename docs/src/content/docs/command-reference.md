---
title: Command reference
description: Commands, options, machine output and exit statuses.
order: 2
category: Reference
summary: Every command hear has today and what it prints.
---

## hear record

```text
hear record [OPTIONS] [DURATION] [OUTPUT]
```

`hear` alone is the same as `hear record 10`, and `hear 5` is the same as `hear record 5`.

| Argument | Meaning |
|---|---|
| `DURATION` | Seconds or `[HH:]MM:SS`, from 0.01 to 1200. The default is 10. |
| `OUTPUT` | A file to create. Its extension chooses the [format](#formats). An existing file is never replaced. |
| `--stereo` | Keep two channels instead of mixing down to mono. |
| `--device ID` | Record this output instead of the default. |
| `--app NAME` | Record only the application with this name. |
| `--pid PID` | Record only this process and its children. |
| `--json` | Print one JSON object when done. |
| `--events` | Print a `ready` event, then `complete` or `error`. |

Without `OUTPUT`, recordings longer than 9 minutes (4.5 minutes in stereo) are split into consecutive files with no missing audio.

An application can be chosen before it plays. The time until it does is silence in the file, and the recording ends on schedule. The name must match exactly one running application, in any letter case. If two match, the error lists their process IDs. When the application exits, the recording ends with `target_lost` and nothing is saved.

## hear devices and hear apps

```text
hear devices [--json]
hear apps [--json]
```

These list the outputs with the IDs `--device` takes, and the applications that use audio with their process IDs. Neither records anything. `--app` and `--pid` also accept a running application that has not used audio yet and is not in the list.

## hear info

```text
hear info FILE [--json]
```

Shows the length, size, format and tags of the first audio stream in a file. The exact number of frames is known for lossless audio only.

## hear cut

```text
hear cut FILE START END [OUTPUT] [--json]
hear cut FILE START END OUTPUT START END OUTPUT ... [--json]
```

Saves one part of a file, or up to eight in one command. Times are seconds or `[HH:]MM:SS` with decimals, and a part includes its start but not its end. Without `OUTPUT`, a single part becomes a private WAV file in the temporary directory.

- A part that reaches past the end of the file is shorter, and the reported length says so. A part that starts after the end is an error.
- Nothing is saved until every part is complete. If another program creates one of the outputs in the last moment, its file stays and the error lists what was saved before.
- Cuts from compressed files start on the exact sample, except WebM, which can be up to 8 ms early.
- If FFmpeg reports damage in the file, the result has a `warning`.

## hear convert

```text
hear convert FILE OUTPUT [--json]
```

Saves the first audio stream of a file in the format the extension names, with its title, artist and similar tags where the format has a place for them.

## Formats

| Extension | Contents |
|---|---|
| `wav` | 16-bit PCM |
| `aiff` | 16-bit PCM |
| `flac` | FLAC, lossless |
| `mp3` | MP3 at 192 kbit/s |
| `m4a`, `aac` | AAC at 192 kbit/s |
| `ogg` | Vorbis |
| `opus`, `webm` | Opus |

Recording to WAV needs no other program. Everything else needs FFmpeg, which comes with ffprobe. hear uses the one on your `PATH` and never downloads it. An MP3 is reported a few hundredths of a second longer than its source, because the format adds padding.

## Machine output

Successful commands print to stdout. Errors go to stderr, except with `--events`, where the last line on stdout is the error. Saved files are always in the `clips` list, in order. The [JSON Schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json) describes every field and error code.

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | Success |
| 1 | Failure |
| 2 | Invalid arguments |
| 130 | Interrupted. Nothing was saved. |
