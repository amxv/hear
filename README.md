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

hear is being rebuilt as a native Rust program and has no release yet. Today it
records outputs and applications, watches and tests live sound, keeps what you
just heard, asks media players for their track, and cuts and converts files.

## Recording

Recordings run from 0.01 to 1200 seconds, in seconds or `[HH:]MM:SS`. They are
48 kHz PCM16 WAV, mono unless you pass `--stereo`. No other program is needed.
Name an output such as `take.mp3` to record in another format through
[FFmpeg](https://ffmpeg.org).

Without an output path, files go to the temporary directory, readable only by
you, and stay there until you remove them. Recordings longer than 9 minutes
(4.5 minutes in stereo) are split into consecutive files, each under 50 MiB, so
an audio-capable model can open every one. A path you name always gets one file.
hear never replaces an existing file.

A recording stays on the output that was the default when it started. It either
finishes completely or saves nothing. Silence, lost audio, a removed output and
Ctrl-C all end it with a specific error.

### Choosing what to record

```sh
hear devices              # outputs and their IDs
hear apps                 # applications using audio
hear 5 --device ID
hear 5 --app Music
hear 5 --pid 4217
```

`--app` and `--pid` record one application with its child processes and nothing
else. The application may be quiet when you start: the time until it plays is
silence in the file. If it exits, the recording ends with `target_lost`. Silence
always means that nothing was played. When hear cannot be sure, it fails.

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
[command reference](docs/src/content/docs/command-reference.md) defines sound,
quiet and clipping.

## What you just heard

```sh
hear watch                                # keep the last minute in memory
hear last 15                              # save the last 15 seconds of it
hear status                               # what is watched, and how much it holds
hear stop
```

A watch runs only while you leave it open and writes no sound to disk by itself.
Other commands reach it through a socket that only you can use, or a named pipe
on Windows. Nothing listens on the network.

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

These read any audio or video file that your FFmpeg can and write wav, mp3, m4a,
aac, flac, ogg, opus, webm and aiff. One command can cut up to eight parts with a
single FFmpeg process, which is faster than a command for each. If one part
fails, none is saved.

## For scripts and agents

`--json` prints one object on stdout, or one error on stderr. `--events` prints
one JSON object per line on stdout: `ready` when the source is armed, and
`complete` or `error` at the end. Start playback after `ready` and it will be in the file,
with no fixed sleep.

```json
{"schemaVersion":1,"event":"ready","target":{"kind":"defaultOutput","scope":"deviceMix","name":"Built-in Audio","id":"alsa_output.pci-0000_00_1f.3.analog-stereo","pid":null,"backend":"pipewire"},"source":{"sampleRate":48000,"channels":2,"sampleFormat":"f32"},"output":{"sampleRate":48000,"channels":1},"requestedSeconds":3.0}
```

Files are always listed in order in `clips`, even when there is one. The exact
shapes are in [schemas/hear-v1.schema.json](schemas/hear-v1.schema.json).

| Exit status | Meaning |
|---|---|
| 0 | Success |
| 1 | Failure |
| 2 | Invalid arguments |
| 3 | An assertion was tested and is false |
| 130 | Interrupted |

## Platform support

| Platform | Default output | One app |
|---|---|---|
| Linux with PipeWire | Tested on Ubuntu 24.04, Debian 12 and 13 with virtual outputs | Tested on the same systems |
| macOS 14.2 or later | Tested on macOS 27.2 with Apple silicon | Tested on macOS 27.2 with Apple silicon, default output only |
| Windows 10 version 2004 or later | Capture untested | Needs Windows 11 or Server 2022. Starts and stops on Server 2025, sound and isolation untested |

| Platform | `hear now` |
|---|---|
| Linux | Tested on Ubuntu 24.04 with mpv and with simulated players, among them Spotify's metadata |
| macOS | Spotify tested while paused on macOS 27.2 with Apple silicon, every other state with a simulated player. Music untested |
| Windows 10 version 1809 or later | Tested on Windows Server 2025 with simulated players. While one hangs, none can be asked |

FFmpeg and ffprobe are looked for only by the commands that need them.

### Linux

hear needs glibc 2.34 and, to record, PipeWire 0.3.65 with a session manager such
as WirePlumber. Ubuntu 22.10, Debian 12 and later have them. PipeWire is looked
for when you record, so everything else works without it, also on Ubuntu 22.04.
The ARM64 binary was tested under emulation on Debian 12.

- Recording changes nothing for others: other programs keep playing to the same
  outputs without a click.
- One application in Flatpak, or in another sandbox with its own process IDs,
  cannot be recorded alone. hear says so. Record the output instead.
- On an output with more than two channels, recording one application takes only
  its front left and right channels. Recording the output takes all of them.
- hear trusts the process ID that an application reports to PipeWire. A program
  that reports a false one is recorded as the other.
- A patchbay such as Helvum can link more sources to a running recording.
- Before PipeWire 0.3.76, a mute or volume set on hear in a mixer also applies to
  later recordings.

## Development

See [AGENTS.md](AGENTS.md) for the layout and commands.

## License

Apache-2.0
