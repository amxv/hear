---
title: Command reference
description: Commands, options, machine output, error codes and exit statuses.
order: 4
category: Reference
summary: Every command, its options, what it prints and every error code.
---

| Command | What it does |
|---|---|
| [`hear record`](#hear-record) | Records what plays, for a fixed time or until silence. `hear` and `hear 5` are short forms. |
| [`hear wait`](#hear-wait) | Returns when a sound begins. |
| [`hear assert`](#hear-assert) | Tests for sound or clipping, live or in a file. |
| [`hear monitor`](#hear-monitor) | Prints levels while sound plays. |
| [`hear stream`](#hear-stream) | Writes raw samples to a pipe. |
| [`hear watch`](#hear-watch), [`last`](#hear-last), [`status`, `stop`](#hear-status-and-hear-stop) | Keep the last minute in memory and save parts of it. |
| [`hear devices`, `hear apps`](#hear-devices-and-hear-apps) | List what can be recorded. |
| [`hear now`](#hear-now) | Shows the track and position of media players. |
| [`hear info`](#hear-info), [`cut`](#hear-cut), [`convert`](#hear-convert) | Work with files. |

`hear COMMAND --help` prints the options of one command.

## Choosing what to listen to

`record`, `wait`, `assert`, `monitor`, `stream` and `watch` listen to the default output unless you choose something else. Only one of these can be given:

| Option | What hear listens to |
|---|---|
| `--device ID` | One output, with an ID from `hear devices` |
| `--app NAME` | The application with this name, and its child processes |
| `--pid PID` | This process and its children |

- **Outputs.** hear stays on the output it started with, also if the default changes meanwhile. If that output goes away, the command ends with `target_lost`.
- **Names.** The name must match exactly one running application, in any letter case. If two match, the error lists their process IDs.
- **Quiet applications.** An application can be chosen before it plays. The time until it does is silence. On Linux, one that opened its audio paused and never played, such as `mpv --pause`, cannot be recorded until it plays.
- **Programs inside others.** A program that another one started, such as a game behind its launcher, can be chosen by its own name even if `hear apps` lists only the launcher. Then only that program and its children are recorded.
- **An application that exits** ends the command with `target_lost`.
- **On a Mac** an application is recorded on the default output only. If it plays on another one, the command fails with `unsupported`.

## hear record

```text
hear record [OPTIONS] [DURATION] [OUTPUT]
hear record [OPTIONS] --until-silence SECONDS [OUTPUT]
```

`hear` alone is the same as `hear record 10`, and `hear 5` is the same as `hear record 5`.

| Argument | Meaning |
|---|---|
| `DURATION` | Seconds or `[HH:]MM:SS`, from 0.01 to 1200. The default is 10. |
| `OUTPUT` | A file to create. Its extension chooses the [format](#formats). An existing file is never replaced. |
| `--stereo` | Keep two channels instead of mixing down to mono. |
| `--device`, `--app`, `--pid` | Choose [what to record](#choosing-what-to-listen-to). |
| `--json` | Print one JSON object when done. |
| `--events` | Print a `ready` event first and `complete` or `error` last. |
| `--until-silence SECONDS` | Start with a sound and stop after this much silence. |
| `--timeout SECONDS` | With `--until-silence`, give up after this time. The default is 60. |
| `--threshold-db DBFS` | With `--until-silence`, the level above which [sound](#sound-quiet-and-clipping) begins. The default is -50. |

Without `OUTPUT`, the recording goes to the temporary directory as `hear-*.wav`, and one longer than 9 minutes (4.5 minutes in stereo) is split into consecutive files with no missing audio. hear never deletes a recording.

Recordings are 48 kHz WAV files with 16-bit samples unless `OUTPUT` says otherwise. A recording finishes completely or saves nothing. One that contains only silence, loses audio or is stopped with Ctrl-C saves nothing.

With `--until-silence`, the file starts 250 ms before the sound, or at the beginning if there is less than that, and ends with the silence you asked for. The timeout covers all of it: if the silence is not complete by then, nothing is saved, and the error says whether and when sound began. Pauses shorter than the silence stay in the recording.

## hear wait

```text
hear wait [--sound] [--timeout SECONDS] [--threshold-db DBFS] [--device ID | --app NAME | --pid PID] [--json | --events]
```

Waits until [sound](#sound-quiet-and-clipping) begins and prints when that was, in seconds since hear started listening. Nothing is saved. If no sound begins within the timeout, 60 seconds unless you choose another, the command fails with `timeout`.

## hear assert

```text
hear assert --audible [--within SECONDS] [--threshold-db DBFS] [--device ID | --app NAME | --pid PID] [--json | --events]
hear assert --no-clipping [--within SECONDS] [--device ID | --app NAME | --pid PID] [--json | --events]
hear assert FILE --audible [--threshold-db DBFS] [--json]
hear assert FILE --no-clipping [--json]
```

Tests one statement and prints the verdict with the measured levels. The exit status is 0 when it is true and 3 when it is false.

Without `FILE`, hear listens to live sound until the answer is certain, for at most 5 seconds or the time of `--within`. With `FILE`, it tests the whole file, which needs FFmpeg.

A verdict always rests on audio that was measured. If the source is lost, audio is missing or FFmpeg reports damage in the file, the command fails with status 1 instead. FFmpeg does not notice every damage. With version 6.1 some damaged FLAC files still get a verdict, which then rests on the part that could be decoded.

## hear monitor

```text
hear monitor [--threshold-db DBFS] [--device ID | --app NAME | --pid PID] [--json]
```

```bash
hear monitor
```

Prints the peak and RMS level of every channel until you press Ctrl-C or the program that reads the output closes it. Levels come at most four times per second. While nothing changes they are repeated only every 5 seconds.

With `--json`, every line is an event: `ready` first, then `level`, `sound`, `quiet` and `loss`, and an `error` at the end. After lost audio the measurements start over, so `sound` or `quiet` is reported again. A reader that falls far behind misses the oldest levels and changes, never a loss.

## hear stream

```text
hear stream [--format f32le] [--device ID | --app NAME | --pid PID]
```

Writes raw samples to a pipe for your own program: 48,000 Hz stereo as interleaved little-endian 32-bit floats, 8 bytes per frame, with no header. A mono source is on both channels. There is no `ready` event: the first bytes arrive once hear is listening. Silence is sent as zeros.

Closing the pipe ends hear with status 0. Raw samples cannot mark a gap, so lost audio ends the stream with an error, as does a reader that takes nothing for 5 seconds.

This keeps the next second of sound as raw samples:

```bash
hear stream | head -c 384000 > second.f32
```

## hear watch

```text
hear watch [--buffer SECONDS] [--device ID | --app NAME | --pid PID] [--json | --events]
```

Listens and keeps the last 60 seconds in memory, or as much as `--buffer` says, from 1 to 300 seconds. While it runs, `hear last` saves sound that has already played. It ends with Ctrl-C or `hear stop`.

- A watch never writes sound to disk by itself. What it holds is gone when it ends.
- Only the user who started it can reach it, through a private local socket or, on Windows, a named pipe. It opens no network port.
- Each user can run one. A second one fails with `already_watching` and does not disturb the first.
- If audio is lost, everything before the gap is discarded, so saved sound never hides one. With `--events` the loss is reported.
- If the application or output goes away, the watch ends with an error.
- With `--events` it ends, with status 0, as soon as the program that reads its output closes the pipe or exits. A crashed script or agent leaves no recorder behind. On Windows this takes up to a second, and event lines can start with spaces, which JSON allows.
- Without `--events` nothing depends on a reader. Start it that way, in the background if you like, when the watch should outlive the program that starts it, then follow it with `hear status` and end it with `hear stop`. Closing the terminal it runs in ends it, also if it was started with `nohup`.

Commands reach the watch through a [folder](/docs/install#update-and-remove) that belongs to you alone.

The history takes 11 MiB of memory per minute. Of a source with more than two channels, it keeps the first two.

## hear last

```text
hear last DURATION [OUTPUT] [--stereo] [--json]
```

Saves the most recent sound of the running watch, up to the moment you run it, from 0.01 to 300 seconds. `OUTPUT` and the files without it work as for `hear record`. The watch goes on.

If the watch does not hold that much yet, the command fails with `insufficient_history`, and `availableSeconds` says how much there is. Nothing is saved then, or if nothing played in that time. In the result, `startSeconds` is the position since the watch began, so two parts can be put in relation.

## hear status and hear stop

```text
hear status [--json]
hear stop [--json]
```

`hear status` shows whether a watch is running, what it listens to and how much can be saved. No watch is an answer, not an error. `hear stop` ends the watch and returns once nothing is captured any more. Without a watch it fails with `not_watching`, as `hear last` does. What played before a watch began cannot be saved.

## Sound, quiet and clipping

`wait`, `record --until-silence`, `monitor` and `assert` measure the original channels in steps of 20 ms, for live sound and files alike.

- **Sound** begins when any channel is above the threshold for 40 ms. The threshold is an RMS level, -50 dBFS unless you set `--threshold-db`. Shorter clicks do not count.
- **Quiet** is every channel 5 dB or more below the threshold. `monitor` and events report it after half a second.
- **Clipping** is three samples in a row at digital full scale in one channel. It is a sign of distortion and does not find every kind: sound that was distorted first and turned down later passes.

A level of `null` is digital silence.

Sound arrives at once, but silence can arrive late, because hear first makes sure that a quiet source is still there. It asks less often the longer the source is quiet, up to once a second. On a Mac silence can arrive up to about four seconds after a sound. All times, lengths and limits count the audio itself, so they stay exact, but a command that ends with silence returns later, `hear stream` pauses before it sends the silence in one piece, and `hear last` ends with the newest audio that is certain.

## hear devices and hear apps

```text
hear devices [--json]
hear apps [--json]
```

These list the outputs with the IDs `--device` takes, and the applications that use audio with their process IDs. Neither records anything. `--app` and `--pid` also accept a running application that has not used audio yet and is not in the list.

A program that was started by another one in the same folder, or in a folder above or below, is listed as part of that one. `--app` takes the names in this list first. If none matches, it looks for a single program of that name inside the listed applications, and one that uses audio goes before others.

## hear now

```text
hear now [--json]
```

Asks the open media players for their state, track and position. It is the only command that asks a player, and it never starts one, controls one or downloads a cover. The answer takes at most 5 seconds, also when a player hangs.

| System | Players |
|---|---|
| macOS | Spotify and Music |
| Windows | Every player that the media controls of Windows show |
| Linux | Every player that supports MPRIS, as most players and browsers do |

- The current player comes first and has `current` set to `true`: the only one that is playing, or if none is, the only one that is paused, or else the only one that is stopped. If several qualify, none is current and the choice is yours.
- No open player is an answer with an empty list, not an error. On a Mac `limitedTo` names the only players that can be asked, so an empty list there does not mean that nothing plays.
- What a player does not tell is `null`. Spotify's identifier and the link to the cover come from Spotify on macOS and Linux only, and Windows does not tell the process.
- If a player does not answer while another one is playing, it is listed under `unavailable`. If none is playing, the command fails, because nobody knows then whether something plays.
- On Windows a player that hangs can hold up the media controls themselves. hear then hears from no player and fails with `timeout`.
- A player tells what it plays, not whether it can be heard. Use `hear assert --audible` for that.

A `pid` in the result can be used with `--pid` to record that player.

On a Mac, the first question to each player makes macOS ask whether the app that runs hear, usually your terminal, may control it. Until that is answered hear fails with `access_denied`, and so it does if you refuse. You can change the answer in System Settings, Privacy & Security, Automation. macOS has no permission for reading only.

## hear info

```text
hear info FILE [--json]
```

Shows the length, size, format and tags of the first audio stream in a file. The exact number of frames is known for lossless audio only. For other formats `frames` is `null`.

## hear cut

```text
hear cut FILE START END [OUTPUT] [--json]
hear cut FILE START END OUTPUT START END OUTPUT ... [--json]
```

Saves one part of a file, or up to eight in one command. Times are seconds or `[HH:]MM:SS` with decimals, and a part includes its start but not its end. Without `OUTPUT`, a single part becomes a private WAV file in the temporary directory.

- A part that reaches past the end of the file is shorter, and the reported length says so. A part that starts after the end is an error.
- One command for several parts is faster than one for each, because it starts FFmpeg once. Three cuts from a recording took 93 ms this way and 217 ms with three commands on one Linux machine.
- Nothing is saved until every part is complete. If another program creates one of the outputs in the last moment, its file stays and the error lists what was saved before.
- Cuts from compressed files start on the exact sample, except WebM, which can be up to 8 ms early.
- If FFmpeg reports damage in the file, the result has its complaint as `warning`, and `hear convert` does the same. FFmpeg does not notice every damage, for example in some FLAC files.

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

Successful commands print to stdout. Errors go to stderr, except with `--events` and `monitor --json`, where the last line on stdout is the error. Times in events are seconds since `ready`. Saved files are always in the `clips` list, in order. [Scripts and agents](/docs/scripts-and-agents) shows results and events. The [JSON Schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json) describes every field and error code.

## Error codes

| Code | Meaning | What to do |
|---|---|---|
| `access_denied` | The system does not let hear record, or ask a player. | On a Mac, [allow it](/docs/install#permission-on-a-mac). A program should ask its user and not try again before that. |
| `target_not_found` | No such application, process or output. | Look at `hear apps` or `hear devices`. |
| `ambiguous_target` | Several applications have the name. They are in `candidates`. | Use `--pid`. |
| `target_lost` | The application exited or the output went away. | Start again when it is back. |
| `silence` | The recording has only digital silence, or its channels cancel each other in mono. | Check that playback runs on this output. The hint says when `--stereo` helps. |
| `timeout` | What hear waited for did not happen in time. If sound began, `soundAtSeconds` says when. | Allow more time with `--timeout`. |
| `discontinuity` | Audio was lost, mostly because the computer was too busy. | Record again. |
| `unsupported` | This system, or this application on it, cannot do what was asked. | Follow the hint. Often the whole output can be recorded instead. |
| `missing_dependency` | [FFmpeg](/docs/install#ffmpeg) or one of its encoders is missing, or on Linux the PipeWire library. | Install it, or record to WAV if it was FFmpeg. |
| `no_frames` | The source opened but delivered no audio at all. | Check the output. On Linux check that WirePlumber runs. |
| `broken_source` | The audio service, a watch or a file failed. | Follow the hint. A damaged file can end here too. |
| `output_exists` | The file you named exists already. | Choose a new name. |
| `incomplete_publication` | Some files of a command were saved and others not. | `committed` lists the finished ones. |
| `io_error` | A file or pipe could not be read or written. | Check the path and the disk space. |
| `not_watching` | No watch is running. | What already played cannot be saved. |
| `already_watching` | You already run a watch. | Use it, or end it with `hear stop`. |
| `insufficient_history` | The watch does not hold that much. | Ask for `availableSeconds` at most. |
| `invalid_input` | An argument is wrong or a file cannot be used. Status 2. | Follow the hint. |
| `interrupted` | The command was stopped. Status 130. | |
| `internal` | A fault in hear. | Please [report it](https://github.com/amxv/hear/issues). |

A false assertion is a result and not an error, so `negative_verdict`, which the schema also names, is never printed.

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | Success |
| 1 | Failure |
| 2 | Invalid arguments |
| 3 | An assertion was tested and is false |
| 130 | Interrupted. Nothing was saved. |
