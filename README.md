# hear

Record what your computer is playing, from a terminal or an agent.

```sh
hear                      # record the next 10 seconds, print the file path
hear 5 --json             # record 5 seconds, print one JSON object
hear 5 --app Music        # record only what one application plays
hear record 30 take.mp3   # record 30 seconds to take.mp3
hear wait --app Music     # wait until an application makes a sound
hear cut mix.flac 1:05 1:12 hook.wav
```

It records outputs and single applications, waits for and tests live sound, keeps
what you just heard, and cuts and converts files. Everything happens on your
computer: hear opens no microphone, sends nothing anywhere and runs only while a
command runs.

## Install

```sh
npm install --global @amxv/hear
hear --version
```

Or unpack the archive for your system from the
[releases](https://github.com/amxv/hear/releases) and put `hear` on your `PATH`. It
is one program that needs no Node, Bun or other runtime. Recording to WAV works
right away. Other formats, and cutting, converting and testing files, use
[FFmpeg](https://ffmpeg.org) if it is installed. On a Mac, first allow your terminal
to [record system audio](#permission-on-a-mac).

The [installation page](https://github.com/amxv/hear/blob/main/docs/src/content/docs/install.md)
has the requirements of each system, checksums and updates.

## Recording

Recordings run from 0.01 to 1200 seconds, in seconds or `[HH:]MM:SS`. They are
48 kHz PCM16 WAV, mono unless you pass `--stereo`. No other program is needed.
Name an output such as `take.mp3` to record in another format through FFmpeg.

Without an output path, files go to the temporary directory, readable only by
you. hear never deletes a recording, so remove what you no longer need. One longer
than 9 minutes (4.5 minutes in stereo) is split into consecutive files, each under
50 MiB, so an audio-capable model can open every one. A path you name always gets
one file, and an existing file is never replaced.

A recording stays on the output that was the default when it started. It either
finishes completely or saves nothing. Silence, lost audio, a removed output and
Ctrl-C all end it with a specific error.

### Choosing what to record

```sh
hear devices              # outputs and their IDs
hear apps                 # applications using audio
hear 5 --device ID
hear 5 --app Music
hear 5 --pid 4217          # a process and its children
```

`--app` and `--pid` record one application with its child processes and nothing
else. The application may be quiet when you start: the time until it plays is
silence in the file. If it exits, the recording ends with `target_lost`. If hear
notices that it missed sound, because the computer was too busy or you stopped it
with Ctrl-Z, it fails and does not show silence there. The
[few cases it cannot notice](https://github.com/amxv/hear/blob/main/docs/src/content/docs/support.md#when-hear-misses-sound)
are documented.

On a Mac an application is recorded on the default output only. If it plays on
another one, the recording ends with an error within a few seconds.

### Permission on a Mac

macOS decides by the app that runs hear, usually your terminal. Many terminals
never show the prompt. Then open System Settings, Privacy & Security, Screen &
System Audio Recording, and add the terminal under **System Audio Recording
Only**. Screen recording permission alone is enough for `hear` and `--device`,
but not for `--app` and `--pid`. Without permission hear fails with
`access_denied` before it starts. If a prompt does appear, answer it soon: until
then macOS lets no other program begin to use audio.

## Live sound

```sh
hear wait --timeout 60                    # until sound begins
hear record --until-silence 3s            # one sound, however long it is
hear assert --audible --within 5s         # exit status 0 if true, 3 if false
hear assert take.wav --no-clipping
hear monitor                              # levels while sound plays
hear stream | my-analyzer                 # raw 48 kHz stereo f32le samples
```

Live sound and files are measured the same way: on the original channels, with a
threshold you can set. A lost source or missing audio is an error and never
counts as silence. The
[command reference](https://github.com/amxv/hear/blob/main/docs/src/content/docs/command-reference.md)
defines sound, quiet and clipping.

## What you just heard

```sh
hear watch                                # keep the last minute in memory
hear last 15                              # save the last 15 seconds of it
hear status                               # what is watched, and how much it holds
hear stop
```

A watch hears everything that plays, so start it only when you mean to. It runs
only while you leave it open and writes no sound to disk by itself. Other commands
reach it through a socket that only you can use, or a named pipe on Windows.
Nothing listens on the network.

## What a player is playing

```sh
hear now                                  # track and position of open players
```

On a Mac hear can ask Spotify and Music. The first time, macOS asks whether your
terminal may control the player. On Windows hear asks every player in the system's
media controls, and on Linux every one that supports MPRIS. It never starts or
controls a player, and no other command asks one.

If several players play at once, all are listed and none is marked as current. No
open player is an answer. A player that does not answer is an error unless another
one is playing.

## Files

```sh
hear info take.wav
hear cut mix.flac 1:05 1:12.5 hook.mp3
hear cut mix.flac 0 2 a.wav 1:05 1:07 b.wav 3:20 3:22 c.wav
hear convert take.wav take.mp3
```

These need FFmpeg. They read any audio or video file that it can and write wav,
mp3, m4a, aac, flac, ogg, opus, webm and aiff. One command can cut up to eight
parts with a single FFmpeg process, which is faster than a command for each. If
one part fails, none is saved.

## For scripts and agents

`--json` prints one object on stdout, or one error on stderr. `--events` prints
one JSON object per line on stdout: `ready` when the source is armed, and
`complete` or `error` at the end. Make a sound after `ready` and it is in the file,
with no fixed sleep:

```sh
hear 3 --events | while read -r event; do
  case "$event" in
    *'"event":"ready"'*) ./trigger-sound & ;;
    *'"event":"complete"'* | *'"event":"error"'*) echo "$event" ;;
  esac
done
```

Files are always listed in order in `clips`, even when there is one.
[Scripts and agents](https://github.com/amxv/hear/blob/main/docs/src/content/docs/scripts-and-agents.md)
shows the output of each command, and the
[JSON Schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json)
defines it.

An agent learns all this from `SKILL.md`, which comes with every archive and with
the npm package. Copy it into a folder named `hear` where your agent looks for
skills:

```sh
mkdir -p ~/.agents/skills/hear
cp "$(npm root --global)/@amxv/hear/SKILL.md" ~/.agents/skills/hear/
```

| Exit status | Meaning |
|---|---|
| 0 | Success |
| 1 | Failure |
| 2 | Invalid arguments |
| 3 | An assertion was tested and is false |
| 130 | Interrupted |

## Platform support

| Platform | Recording | One app |
|---|---|---|
| Linux with PipeWire 0.3.65 or later | Tested | Tested |
| macOS 14.2 or later | Tested on macOS 27.2 with Apple silicon | Tested, default output only |
| Windows 10 version 2004 or later | Untested | Needs Windows 11 or Server 2022, untested |

[Tested systems](https://github.com/amxv/hear/blob/main/docs/src/content/docs/support.md) lists the exact systems,
permissions, commands and players that were tried, the limits of each system, and
what nobody has verified yet.

## Development

See [AGENTS.md](https://github.com/amxv/hear/blob/main/AGENTS.md) for the layout and commands.

## License

Apache-2.0. The notices of the code that hear links are in
[THIRD-PARTY-LICENSES.txt](https://github.com/amxv/hear/blob/main/THIRD-PARTY-LICENSES.txt),
which every archive and the npm package contain.
