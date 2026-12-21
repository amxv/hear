# hear

Record what your computer is playing, from a terminal or an agent.

```sh
hear                      # record the next 10 seconds, print the file path
hear 5 --json             # record 5 seconds, print one JSON object
hear record 30 take.wav   # record 30 seconds to take.wav
hear 3 --events           # say when the source is ready, then record
```

hear is being rebuilt as a native Rust program and has no release yet. Today it
records the default output to WAV. Editing, app selection, live tools and
playback details come next.

## Recording

Recordings run from 0.01 to 1200 seconds, in seconds or `[HH:]MM:SS`. They are
48 kHz PCM16 WAV, mono unless you pass `--stereo`. No other program is needed.

Without an output path, files go to the temporary directory, readable only by
you, and stay there until you remove them. Recordings longer than 9 minutes
(4.5 minutes in stereo) are split into consecutive files, each under 50 MiB, so
an audio-capable model can open every one. A path you name always gets one file.
hear never replaces an existing file.

A recording stays on the output that was the default when it started. It either
finishes completely or saves nothing. Silence, lost audio, a removed output and
Ctrl-C all end it with a specific error.

## For scripts and agents

`--json` prints one object on stdout, or one error on stderr. `--events` prints
one JSON object per line on stdout: `ready` when the source is armed, then
`complete` or `error`. Start playback after `ready` and it will be in the file,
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
| 130 | Interrupted |

## Platform support

| Platform | Default output | One app |
|---|---|---|
| Linux with PipeWire | Tested on Ubuntu 24.04 with virtual outputs | Not yet |
| macOS 14.2 or later | Compiles, capture untested | Not yet |
| Windows | Compiles, capture untested | Not yet |

Linux needs PipeWire 0.3.65 or later, which current desktop distributions
include. hear finds it when you record, and says so if it is missing.

## Development

See [AGENTS.md](AGENTS.md) for the layout and commands.

## License

Apache-2.0
