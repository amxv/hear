---
title: Tested systems
description: Where hear was tried, what worked and what nobody has verified yet.
order: 5
category: Reference
summary: Systems, permissions and limits, with everything unverified named.
---

**Tested** means that someone ran hear there and compared the result with sound of known content. **Unverified** means that nobody has, so it may work or not. Nothing here is inferred from another system.

| System | Recording an output | Recording one application | Working with files |
|---|---|---|---|
| macOS 14.2 or later | Tested on macOS 27.2 with Apple silicon | Tested, on the default output only | Tested |
| Linux with PipeWire 0.3.65 or later | Tested on x86-64 | Tested on x86-64 | Tested |
| Windows 10 version 2004 or later | Unverified | Unverified, needs Windows 11 or Server 2022 | Tested on Windows Server 2025 |

This page describes hear 0.1.0 as of December 2026. Unless it says otherwise, the tests ran on builds made shortly before that release.

## Recording and live sound

| System | What is recorded | State | Tried on |
|---|---|---|---|
| macOS 14.2 or later | Default output, `--device` | Tested | macOS 27.2 on Apple silicon, built-in speakers and one display |
| | One application | Tested, on the default output only | The same. Another playing application was more than 140 dB down |
| | On an Intel Mac | Not supported | 0.1.0 is the last release with an Intel build. It recorded under Rosetta only |
| | macOS 14.2 to 26 | Unverified | |
| Linux, PipeWire 0.3.65 or later | Default output, `--device` | Tested | Ubuntu 24.04, Debian 12 and 13 on x86-64, with virtual outputs |
| | One application | Tested | The same. Another playing application was more than 170 dB down |
| | On ARM64 | Unverified on real hardware | Debian 12 under emulation. On an ARM64 server hear only started and read a file |
| Windows 10 version 2004 or later | Default output, `--device` | Unverified | |
| Windows 11, Server 2022 or later | One application | Unverified | On Windows Server 2025 recording a silent program starts, stops and notices its exit. No sound was ever recorded |
| Older Windows | One application | Refused as `unsupported` | By a unit test only |

On Linux no real sound card and no full desktop session was used. Recording from Bluetooth, HDMI and USB outputs is unverified on every system, and so is an output that is unplugged by hand. Outputs that disappeared were simulated on macOS and Linux.

## Limits on every system

- A recording stays on the output that it started with. If a player moves to another one, for example because you plug in headphones, the recording goes on and that player is missing from it. On a Mac, recording one application ends with an error instead.
- An application is one process and its children. A browser is recorded as a whole, not one tab.
- The capture library that hear builds on is young. It was first released in November 2026 and has one author, so hear is pinned to one version of it.

## Limits on macOS

- An application is recorded on the default output only.
- Outputs at other rates than 48 kHz or with more than two channels are unverified.
- When recording begins, macOS can take about 0.2 seconds to let an application begin to play.
- A sound shorter than about three seconds that an application plays on another output can go unnoticed.

## Limits on Linux

- hear needs glibc 2.34 and, to record, PipeWire 0.3.65 with a session manager such as WirePlumber. Ubuntu 22.10, Debian 12 and later have them. PipeWire is looked for only when you record, so everything else also works on Ubuntu 22.04. Other session managers are unverified, and a PulseAudio server without PipeWire is not supported.
- One application in Flatpak, or in another sandbox with its own process IDs, cannot be recorded alone. hear says so. Record the output instead. This was tested with an imitated sandbox.
- On an output with more than two channels, recording one application takes only its front left and right channels. Recording the output takes all of them.
- An application that opened its stream but never started it, such as a player that was opened paused, cannot be told from one that plays where hear cannot listen. A recording of it fails unless it begins to play within half a second. Once it has played, it can be paused for as long as you like.
- An application that opens a new stream can lose the first few milliseconds of it, fewer than 10 in our tests. On a machine that was busy with other work, 43 ms were missing in 3 of about 460 starts.
- hear trusts the process ID that an application reports to PipeWire. A program that reports a false one is recorded as the other.
- A patchbay such as Helvum can link more sources to a running recording.
- Before PipeWire 0.3.76, a mute or volume set on hear in a mixer also applies to later recordings.

## Limits on Windows

- When the audio service stops or restarts, a recording ends with `broken_source`.
- Closing the console window during a recording saves nothing, but can leave a private folder named `.hear-` and random letters beside the output. This follows from the code and was not tried.
- A program that ends the npm launcher of `hear` does not end hear itself. Use the program from the archive there.
- While one media player hangs, Windows answers no question about any player, and `hear now` fails with `timeout`.

## Permissions

| System | State | Result |
|---|---|---|
| macOS | System audio recording allowed for the app that runs hear | Everything records |
| | Only screen recording allowed | Outputs record. `--app` and `--pid` fail with `access_denied` |
| | Refused | `access_denied` before `ready` |
| | Prompt not answered | `access_denied` after 60 seconds. Ctrl-C ends the wait |
| | Withdrawn while recording | Unverified |
| | Over SSH | Unverified |
| Linux | PipeWire refuses the user | `access_denied` |
| Windows | The application runs as administrator, hear does not | Unverified |

## Commands

| Commands | macOS | Linux | Windows |
|---|---|---|---|
| `record`, `devices`, `apps` | Tested | Tested | Listing tested without an output, recording unverified |
| `wait`, `record --until-silence`, `assert`, `monitor`, `stream` | Tested with one application | Tested | Tested with a simulated source |
| `watch`, `last`, `status`, `stop` | Tested with one application, for 30 minutes | Tested, for 30 minutes | Tested with a simulated source and a silent program |
| A second user who tries to reach a watch | Unverified | Tested, refused | Unverified |
| `info`, `cut`, `convert` | Tested with FFmpeg 7.1 | Tested with FFmpeg 6.1 | Tested on Windows Server 2025 |

## Media players

What `hear now` was tried with:

| System | Tested | Unverified |
|---|---|---|
| macOS | Spotify while paused. Every other state with a simulated player | Music, Spotify while playing, a refused prompt |
| Linux | mpv, and simulated players with Spotify's metadata | Spotify itself, browsers, players in Flatpak |
| Windows | Simulated players on Windows Server 2025 | Every real player, a refusal |

## Installation

| Way | Tested | Unverified |
|---|---|---|
| npm | The published 0.1.0 with npm 10, 11 and 12 on a Mac with Apple silicon. Linux x86-64 with npm 11 and 12 before the release, from a stand-in for the download server | Windows, Linux on ARM64 |
| Archive | The published 0.1.0 downloaded with `curl`, checked and started on a Mac with Apple silicon. Before the release, archives from the same build machines were unpacked and started on all five systems, and recorded on a Mac with Apple silicon and on Linux x86-64 | Archives that a browser downloaded |

## When hear misses sound

A computer can be so busy that sound goes by before hear gets it. The same happens if you stop hear with Ctrl-Z and continue it. hear compares the times that the audio system gives with the sound it received, and so finds what is missing. A recording then fails with `discontinuity`, and a watch forgets what came before. The error says where the loss is and how long. In our tests on a Mac and on Linux, hear reported every hold from 20 ms to one second. About 10 ms can be enough to lose sound, and 2 ms for an application that plays in the smallest blocks.

### What it cannot notice

An application may simply pause, so a gap in its sound alone proves no loss. hear takes it for a pause unless it finds that it was held up itself. In these cases it cannot tell, and silence can stand where something was played:


- **PipeWire itself stalls, on Linux.** Mostly your speakers then miss the same sound. In 2 of 12 such stalls that we caused, hear also missed one block that the output had, about 11 ms of one application.
- **hear stalls for less than 0.1 seconds while an application is quiet, or just as it pauses, goes on or is held up itself.** Sound of that moment can be missing. hear does not report this, because on a busy machine such stalls come with many pauses that lose nothing: we compared 461 pauses with the output, 15 had one, and nothing was missing from any of those. After a longer stall hear reports the time as lost, even if nothing was played.
- **The kernel does not say how long a thread waited, on Linux.** Common distributions do. Without `/proc/self/schedstat` hear notices only that it was held up as a whole.
- **A stall holds up only the part of hear that macOS calls for each block.** hear watches a thread of the same priority instead. We have not seen this happen.
- **Windows.** hear relies on Windows to mark a loss, and adds what the times say when it was held up. Nobody has tested this with sound.

### The first milliseconds

A recording of something that is already playing can begin with a few milliseconds of silence: one block on Linux, 11 ms in our tests and more with larger blocks, and up to 6 ms on a Mac.

## What live commands use

Measured once for each command on one Mac and one Linux machine, over 20 seconds each. The two differ too much to compare them with each other.

| While `wait`, `record`, `monitor`, `stream` or `watch` runs on | MacBook Air, macOS 27.2 | Virtual machine with 4 processors, Ubuntu 24.04 |
|---|---|---|
| An application that plays | 0.6 to 0.8 % of one processor core | 1.8 to 1.9 % |
| An application that is quiet | 1.2 to 1.4 % | 3.1 to 3.4 % |
| An application that sends silence, as many paused players do | 2.0 to 2.2 % | Not measured |
| An application that has not used audio since it was opened | 3.5 to 4.2 % | Not measured |
| An output | Not measured for long | 1.0 to 1.3 % |

They use 5 to 13 MB of memory. A watch adds 11 MB for each minute it keeps, and in a run of 30 minutes on each system that did not grow. They start no other program, and only `record` writes to disk. When none of them runs, nothing of hear is running.
