---
name: hear
description: Record, test, cut and convert the audio a computer is playing, with the hear command. Use it when the user asks you to capture or listen to system sound or the sound of one application, to check that a program makes the right sound, to save something that just played, to find out which track is playing, or to inspect, cut or convert audio files.
license: Apache-2.0
compatibility: Needs the hear command (npm package @amxv/hear) on macOS 14.2 or later, or on Linux with PipeWire 0.3.65 or later. Recording on Windows is untested. Cutting, converting, testing files and formats other than WAV need FFmpeg.
---

# hear

`hear` records what a computer plays. It never records a microphone, sends nothing anywhere and runs only while a command runs. Run it on the computer whose sound is wanted.

## Respect the person

- Record only for a task the user gave you, and only as long as it needs. The default output contains everything that plays, also calls, private messages and other people's voices. Use `--app` whenever one application is enough.
- Do not start `hear watch` on your own. It keeps listening until it is stopped. Start it only if the user asked for it, say that it runs, and end it with `hear stop`.
- A recording stays on the computer until you pass it on. If you open it with a tool or a model that runs elsewhere, tell the user before you do.
- Delete recordings that nobody needs any more. hear never does. Files without a name of your own stay in the temporary directory.
- `hear now` tells which track the user is listening to. Ask it only when that is the question. On a Mac the first question to each player opens a permission prompt, so tell the user first.

## Record

```bash
hear 5 --json                              # the default output, into a temporary WAV
hear apps --json                           # names and process IDs that --app and --pid take
hear 5 --app Music --json                  # one application and its child processes
hear record 8 --device ID --stereo --json  # one output from `hear devices`
hear record 30 take.mp3 --json             # a file and format of your choice
```

Read the paths from `clips`. It is always a list: a recording over 9 minutes without a file name becomes several files under 50 MiB. Pass them to your listening tool one by one. If you have no tool for listening, say so and work with the measurements below. Never describe sound that you did not hear.

## Record a sound that you trigger

Never guess a delay. Start hear first, wait for its `ready` event, then make the sound at once:

```bash
hear 3 --app MyGame --events | while read -r event; do
  case "$event" in
    *'"event":"ready"'*) ./trigger-sound & ;;
    *'"event":"complete"'* | *'"event":"error"'*) echo "$event" ;;
  esac
done
```

Everything played after `ready` is in the file. If you do not know how long the sound is, let silence end the recording:

```bash
hear record --until-silence 2s --timeout 30 --app MyGame --json
```

The application must run already, but need not play yet. On Linux, one that opened its audio paused and never played, such as `mpv --pause`, cannot be recorded until it plays. Commands that end with silence return up to a second after it, on a Mac up to four seconds. The lengths they report are exact.

## Test sound without listening

```bash
hear wait --app MyGame --timeout 60 --json              # until a sound begins
hear assert --audible --within 5s --app MyGame --json
hear assert take.wav --audible --json
hear assert take.wav --no-clipping --json
```

An assertion exits with 0 if it is true and 3 if it is false. Both are results. Status 1 means that hear could not tell: never report it as silence or as a failed test. "Audible" says only that something sounded. To know whether it was the right sound, record it and listen.

## Work with files

```bash
hear info take.wav --json
hear cut take.wav 0:01 0:02.5 --json
hear cut take.wav 0 1 a.wav 1 2 b.wav 2 3 c.wav --json
hear convert take.wav take.mp3 --json
```

Times are positions in the file. Put up to eight parts in one `cut`, which is much faster than one command for each. If one part fails, none is saved. hear never replaces a file, so choose a new name.

## Save what just played

This works only while a watch that the user asked for is running:

```bash
hear status --json
hear last 15 --json
```

## Read samples in your own program

```bash
hear stream --app MyGame | head -c 384000 > second.f32
```

This is 48 kHz stereo, interleaved 32-bit little-endian floats without a header, here one second. There is no `ready` event. The first bytes are the sign that hear is listening.

## Find out what is playing

```bash
hear now --json
```

The entry with `"current":true` is the player to go by. If several play, none is current. `limitedTo` lists the only players hear can ask, on a Mac Spotify and Music, so an empty list there does not mean silence. This is a separate question: no recording contains it.

## When it fails

With `--json` an error is one object on stderr with `code`, `message` and `hint`. With `--events` it is the last line on stdout. Follow the hint.

| Code | What to do |
|---|---|
| `access_denied` | On a Mac the app you run in needs System Settings, Privacy & Security, Screen & System Audio Recording, **System Audio Recording Only**. Most terminals must be added there by hand. Ask the user, and do not retry until they did it. |
| `silence` | Nothing played. Check that playback runs, and that it runs on this output. |
| `target_not_found`, `ambiguous_target` | Look at `hear apps --json` and use `--pid`. A program that a launcher in its folder started is listed under the launcher, but `--app` takes its own name too. |
| `not_watching` | No watch runs, so what already played cannot be saved. Tell the user. Start `hear watch` only if they ask for it. |
| `target_lost` | The application or output went away. |
| `discontinuity` | The computer was too busy and audio was lost. Record again, and say so if it happens twice. |
| `missing_dependency` | FFmpeg is missing. Recording to WAV works without it. Ask before you install anything. |

An error means that nothing was saved, unless it lists files under `committed`. `hear COMMAND --help` shows every option, and the [command reference](https://github.com/amxv/hear/blob/main/docs/src/content/docs/command-reference.md) explains the results.
