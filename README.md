# hear

Listen to a short sample of what's playing on your Mac. Run `hear` to capture the next ten seconds. The first line gives the absolute file path. The next lines show file size, duration, codec, sample rate, channels and a Spotify snapshot.

```sh
hear now
hear 5 --json
hear record 30 session.wav
hear cut session.wav 0:03.5 0:08 hook.m4a
hear convert hook.m4a hook.mp3
hear info hook.mp3
```

For an agent with native audio support, run `hear 8 --json` and pass the returned `path` to `listen_audio`. The JSON includes exact bytes and a readable size. Temporary recordings use WAV or, when a WAV would exceed 50 MiB, MP3. Capture lengths range from 0.01 to 1200 seconds. Explicit output names always determine the format. Files stay on disk until cleaned up by you or the system.

## Setup

Requires macOS 14.2 or later, Bun, FFmpeg and ffprobe on PATH. From this checkout run

```sh
bun install --frozen-lockfile --ignore-scripts
mkdir -p ~/.local/bin
ln -s "$PWD/hear.ts" ~/.local/bin/hear
bun test
```

Put ~/.local/bin on PATH. The tests use generated tones. For a live check, play something and run `hear 3`.

## What gets captured

[AudioTee](https://github.com/makeusabrew/audiotee) uses Core Audio to capture all apps playing on the default output, including notifications and calls. Capture is on demand, 48 kHz mono, with no microphone or background service. If playback yields silence, check System Settings → Privacy & Security → Screen & System Audio Recording → System Audio Recording Only for the app running the command. Completely silent captures return an error.

Spotify desktop metadata uses local macOS Automation permission. It reflects the player's state near capture start, even if paused or playing elsewhere. The artist credit is the text Spotify exposes and can omit collaborators. The CLI reports this snapshot separately from the file's own tags. Capture also works with Spotify closed or unavailable.

## Editing

Cut times are absolute start and end positions in seconds or [HH:]MM:SS with optional decimals. FFmpeg re-encodes the first audio stream. Lossy formats can report extra duration from encoder padding. Use WAV for precise intermediate cuts. Supported outputs include WAV, MP3, M4A, AAC, FLAC, OGG, Opus, WebM and AIFF. Existing paths are never overwritten.

Append `--json` for structured output. Errors go to stderr with a nonzero exit code.
