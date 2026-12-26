# AGENTS.md

hear records and checks computer audio for people and agents. This file covers
where things live, the contracts to preserve and how to verify a change.

## Layout

- `crates/hear-core`: everything about audio. It knows nothing about arguments,
  terminals or JSON framing.
  - `session.rs`, `target.rs`, `block.rs`: the capture contract every platform
    implements, including the rule for idle sources.
  - `catalog.rs`: outputs and applications, and how a name or ID finds one.
  - `native/`: the only place that names the capture library. `linux.rs`, `macos.rs`
    and `windows.rs` hold what is particular to one system, and the rest is shared.
    `reader.rs` passes audio on, `idle.rs` decides which silence is confirmed,
    `timeline.rs` finds what is missing and `holds.rs` whether hear was held up.
  - `replay.rs`: the deterministic source for tests, behind the `replay` feature.
  - `live.rs`: what live operations share: their observer, deadlines and how a
    loss, failure or cancellation ends them.
  - `levels.rs`, `analyze.rs`: level measurement, and the only definition of sound,
    quiet and clipping. Files and live audio both go through `Analyzer`.
  - `normalize.rs`, `record.rs`: source frames to 48 kHz, and recording a fixed
    length or until silence.
  - `listen.rs`: waiting, assertions and monitoring.
  - `history.rs`: the recent past of a watch in memory, and excerpts of it.
  - `stream.rs`, `pump.rs`: raw samples, and the bounded writer between hear and a
    pipe.
  - `sink.rs`, `writer.rs`, `publish.rs`: saving PCM as WAV files or through an
    encoder, and safe publication. Every command that saves captured audio uses
    `Destination` and `Sink`.
  - `media/`: `info`, `cut`, `convert`, decoding and compressed recording. Codec
    options are in `format.rs` only, and only this module starts FFmpeg.
  - `players/`: what media players say they play, with one file per system and
    `replay.rs` for tests. `player.js` is what `osascript` runs on a Mac.
  - `worker.rs`: waiting with a limit for a call that may never return.
- `src/`: the `hear` command. `cli.rs` parses, `commands/` adapts, `events.rs`
  defines the shapes of live commands, `text.rs` words the text for people and
  `output.rs` prints every byte.
- `src/control/`: how `status`, `last` and `stop` reach a running `watch`.
  `endpoint.rs` decides who owns it and who may use it, with one file per system
  family.
- `src/launcher.rs`: ends hear when the npm launcher that started it is gone.
- `skills/hear/SKILL.md`: the skill for agents that ships in every archive and in the
  npm package. It must stand alone: it is copied to machines without this repository.
- `schemas/hear-v1.schema.json`: the public JSON contract. Tests validate real
  output against it, so change both together.
- `tests/`: the real binary run against the replay source.
  `tests/support` is shared by every integration test file.
- `scripts/test-host/`: live capture tests. `harness.py` and `audio.py` serve every
  system, and the `linux` files run in a private PipeWire session.
  `windows_targets.py` runs on any Windows machine and lists what it could not
  verify without an audio output. The `macos` files play quiet tones on a Mac that
  someone uses. The `holds` files hold hear up and compare what it reports with what
  played. The `players` files test `hear now` with players of their own.
  `workflow.py` walks through all that an agent does, from `hear apps` to a clip.
  `watch_soak.py` compares a long watch with what played, frame by frame. Both run
  on Linux and on a Mac. `examples.py` runs every `hear` command in the README, the
  docs and the skill as it is written, on Linux.
- `scripts/licenses.py`, `licenses/`: the notices of linked code, and the texts that
  some crates leave out of what they publish.
- `scripts/check_release.py`: checks built or published archives and the npm package,
  and runs the program for this machine.
- `scripts/npm-apple-silicon.mjs`: changes the npm installer that dist generates, so
  that Apple silicon with Node under Rosetta works and an Intel Mac is refused.
  `.github/workflows/publish-npm.yml` runs it before it publishes.
- `scripts/bench/`: measurements to repeat on one machine. `live.py` measures how fast
  live commands react and what they use, `cuts.py` compares ways to cut.
- `docs/`: a separate Astro/ZueDocs workspace with its own Bun lockfile, published at
  https://hear.ashray.xyz. `docs/src/landing/` is the landing page, which has a design
  of its own.

## Contracts

- A session is armed when it opens. `ready` is announced before the first
  audible sample, so callers can start playback without sleeping.
- Positions are counted in frames. Seconds appear only in results.
- The library's realtime callback never waits for hear. A reader thread moves
  audio into a queue of several seconds. If that fills, frames are lost and the
  loss is reported at its position.
- The default output is resolved once, when the session opens. A later change of
  default does not move the recording. A removed device ends it.
- On PipeWire a running stream is linked only a moment after hear opens. An
  application that plays is therefore waited for before `ready`, so that a sound
  played on `ready` is complete.
- An idle target delivers silence, so positions follow the clock. That silence
  reaches only as far as the target was confirmed alive and quiet and the audio
  service answered, and never over a time in which hear itself was held up. A target
  that is gone is `target_lost`, and one that cannot be confirmed runs into the time
  limit. When sound returns after a longer doubt, the gap is reported as lost.
- A source that starts, or plays again after idle time, may mark a break of unknown
  length first, as WASAPI does. That is no loss, but only at the very start or once
  a check confirmed the idle time. Any other break is a loss, also after a stall.
- An assertion has a verdict only if every frame it covers was measured. Lost
  audio, a lost target and a damaged file are errors, never a verdict.
- A command without an end writes through `Pump`, so a blocked reader cannot hold
  up capture or Ctrl-C. A stream that would lose audio ends with an error. A
  monitor drops old levels instead, and never a loss.
- A watch keeps audio in memory only, and an excerpt never contains a gap: a loss
  discards what came before it. An excerpt is fixed when it is asked for, and no
  client can hold up the recording.
- One watch per user. The system's lock on `watch.lock` decides who owns the
  endpoint, never the presence of a file. A live owner is never displaced, and
  one whose files are gone ends itself.
- `watch --events` ends when the reader of its output is gone, so a crashed agent
  leaves no recorder that nobody sees. `hangup.rs` notices it without waiting for
  an event. An agent that wants the watch to outlive it runs `hear watch` without
  `--events` and uses `hear status`.
- No request to a watch carries a path. The client writes what it receives.
- macOS does not report a refused recording permission: a refused tap delivers
  zeros. The macOS adapter therefore proves the permission before a session
  opens, and refuses with `access_denied`. A running tap also goes on with zeros
  after its output disappeared or its application moved to another output, so
  digital silence is held back until a check confirms it. An application that
  plays on an output hear does not record ends with `unsupported`.
- Only `hear now` asks media players. `tests/now.rs` runs every other command and
  fails if one does, or if a new command is missing there. No player is ever
  started: macOS addresses it by process ID and Linux by its unique bus name,
  because asking by name would start it.
- `hear now` says that nothing plays only if every open player answered. One that
  did not is an error, unless another one is playing. All players together have 4.5
  seconds.
- hear must not hold up what it records. On macOS a second tap can keep an
  application from starting to play, so one is opened rarely and never while an
  application may be about to start.
- On macOS and Linux opening and listing give up after a time limit and on Ctrl-C.
  While a permission prompt waits on a Mac, no program that newly uses audio gets an
  answer. On Linux the library waits for ever for a PipeWire server that hangs.
- Sound that hear missed because it was held up is a loss, at its place and with its
  length. hear finds it itself, from the time in every packet. If it was held for
  0.1 s or longer while nothing arrived, that time is a loss too, because nobody can
  say what a quiet target did meanwhile.
- Silence can reach a command late: up to a second when the target has been quiet for
  long, on macOS up to about four seconds after a sound. Limits and results count
  frames, never the time of arrival. The one limit on the clock is the stall limit in
  `live.rs`, and the macOS adapter does not compile if it could hold silence longer.
- The library reads every process of the machine to tell whether one application
  plays. That is most of what waiting on a quiet application costs, so checks get
  rarer the longer it is quiet. Silence still waits for the next check. On macOS the
  library also looks 20 times a second for an application that has not used audio
  yet, which costs about 3 % of a core and cannot be changed from outside.
- An application is one process and its children, pinned by process ID and start
  time. A name must match exactly one running application. If none has it, it may
  be that of one program inside an application: the library lists a program that
  another one from its folder started only as part of that one.
- A recording is complete or it does not exist. Files are staged privately and
  published without replacing anything.
- Capture never widens. An unsupported or lost target is an error, and no input
  device is ever opened.
- What ships is what `dist` builds: the program, `LICENSE`, `THIRD-PARTY-LICENSES.txt`,
  `README.md` and `SKILL.md`. Links in the last two are complete addresses, because
  they are read outside the repository. An example that is documented runs.
- Every crate that a program links has a license that `scripts/licenses.py` accepts and
  a notice in `THIRD-PARTY-LICENSES.txt`. `just licenses` writes that file and
  `just check` fails if it is out of date.
- One FFmpeg process makes all parts of a cut, and WAV files are read without
  ffprobe. FFmpeg gets argument lists and may open local files only.
- Error codes, exit statuses and JSON fields are stable. Add, do not rename.
  `--events` ends with one `complete` or `error`, and `complete` carries the fields
  of the `--json` result.

## Decisions

- [capture-system-or-process-audio](https://crates.io/crates/capture-system-or-process-audio)
  1.4.2 provides capture on all three systems, pinned to an exact version. Its
  public crate is safe Rust. It captures one app or a chosen output, identifies
  processes by ID and start time, and refuses a scope it cannot provide instead
  of recording more. PipeWire is loaded at run time, so hear starts without it.
  - Its fallbacks to PulseAudio and ScreenCaptureKit are off: one backend per
    system, no silent switch and no screen recording permission. On Linux it still
    asked PulseAudio for a default output, so hear also hides that library from it.
  - It is new (first released in November 2026) and has one author. Read the
    source of every update before changing the pin.
  - Its macOS part contains Objective-C, so building for a Mac needs Apple's SDK.
  - On macOS it taps an application only on the default output, and swallows the
    error when macOS refuses to add a process that begins to play later. macOS
    refuses that when hear's terminal has only the screen recording permission,
    so applications need the system audio one.
  - It fixes the properties of its PipeWire streams, among them a low latency that
    made other listeners hear a click. PipeWire takes better ones from the
    environment, which safe code cannot change in a running process. So on Linux
    `main` first replaces the process with itself, before any thread, signal handler
    or lock. `native/linux.rs` lists the properties and why each is there.
  - On PipeWire and Core Audio it does not notice when hear is held up and misses
    sound. `timeline.rs` compares the time in the packets with the frames
    received. An output runs evenly, so what is missing there is lost, on PipeWire
    in whole blocks. An application may pause, so there `holds.rs` looks for the
    reason. On Linux the kernel tells how long the thread that receives the audio
    had to wait for a processor (`receiver.rs`). PipeWire wakes it once per block and
    not during a pause, so a wait as long as the gap explains it. Everywhere a thread
    of hear that wakes up 100 times a second notices when the whole process was held.
    Without such a reason the gap is a pause. `support.md` states what that can miss.
  - On Windows it reports a break when WASAPI flags one or an output's position
    jumps, without a length. hear adds the length from the times in the packets, but
    only if it was held up, because nobody has measured there how even they are.
  - It lists a PipeWire stream that was opened but never started as playing. hear
    cannot tell it from one that plays through ports it cannot link, so such an
    application is an error until it plays.
  - It recognizes a PipeWire stream by the process ID its application reports, and
    never forgets an ID. hear therefore refuses applications in sandboxes with
    their own process IDs, and stops when a stranger receives a known ID.
- Rejected: cpal 0.18.2 has no app capture, follows a changed default output,
  opens the microphone of a macOS output that has one, and links PipeWire and
  ALSA into the binary. flexaudio 0.8.2 also links PipeWire, matches apps by process
  ID alone, captures one process rather than its tree on macOS, and brings
  microphone and noise removal code.
- interprocess gives a watch its local socket or named pipe and the identity of the
  other end, in safe Rust on all three systems. Its pipes have no time limits, and
  without blocking they mistake "nothing yet" for the end, so `link.rs` uses
  blocking threads everywhere.
- On Windows the pipe has a random name, kept in the user's local application data.
  Any user can create a pipe with a known name and wait for clients.
- On macOS the reader thread runs with audio priority through
  audio_thread_priority. The library queues only 40 ms. Without it, 3 of 30
  recordings lost a packet on a busy Mac, and with it none of 30 beside them did.
- WAV writing uses hound and rate conversion uses rubato. Recording to WAV starts
  no other program.
- hear fills idle time itself. The capture library can do it (`silence_on_idle`),
  but it does not notice a dead audio service and drops time when it falls behind.
- On Windows, `windows-service` watches that the audio service still runs as the
  same process. WASAPI does not tell: once the service stopped or restarted, an
  open stream delivers silence and processes are still listed.
- On Windows, `thread-priority` raises the thread that empties the library's
  queue of 40 ms. On a runner with two processors, 4 of 43 captures lost audio at
  normal priority and none of 86 at a raised one.
- FFmpeg runs without `-xerror`. With it, FFmpeg 6.1 stops at damaged input and
  still reports success, which leaves a short file. Without it the rest is
  decoded and hear passes the complaint on as `warning`.
- Cuts use `aresample=async=1:first_pts=0`, so audio that begins later than its
  file keeps its place. On other files it changes no sample.
- Players are asked through public interfaces only. macOS has none for the media
  session of any program, so hear asks single players through `osascript`: it needs
  no unsafe code, and a child can be ended when a player hangs. Every further player
  costs its users one more prompt.
- On Linux zbus talks D-Bus in safe Rust, without libdbus. Every question has a
  connection and a thread of its own, so a player that hangs holds up nobody. On
  Windows the WinRT methods of `windows` are safe functions, in the version that the
  capture library already uses. There Windows itself stops answering while a player
  with a session is suspended, before hear can ask the others.
- lofty reads the tags of WAV files, to save an ffprobe per file.
- Automatic files hold 540 s in mono or 270 s in stereo, which keeps each under
  the 50 MiB limit of the model listener.
- npm starts hear through a Node launcher that dist generates. It waits and passes on
  no signal, so stopping it left a recorder that nobody saw. hear looks for its
  launcher four times a second, only when it runs from the npm package. On Windows
  safe code cannot ask for the parent, so there the docs name the limit.
- The npm package does not verify checksums, only HTTPS. That is dist's installer.
- `min-glibc-version` is set by hand. dist assumes 2.31 and would let npm install a
  program that cannot start.
- The notices come from a script of our own instead of cargo-about, which knows neither
  the standard library nor the npm launcher. Of several licenses hear takes MIT, whose
  short text names the authors. audio_thread_priority is under MPL-2.0, which asks for
  a link to its source and would ask for our changes, so never patch it.
- `unsafe_code` is forbidden in both packages.
- A closed pipe ends `stream` and `monitor` with success, because closing it is how
  a reader says it has enough. `monitor` repeats unchanged levels every 5 s, since
  only a write finds out that the reader is gone.
- File assertions decode through FFmpeg into AU, whose header states the rate and
  channels, so no ffprobe is needed.

## Checking a change

Rust is built on Linux only, through boatparty when you work on a Mac:

```bash
boatparty run check-fast    # format and lint
boatparty run check         # also macOS and Windows lints and every test
boatparty run linux-smoke   # real capture, live commands and the graph, on private PipeWire
boatparty run mac           # a macOS binary, then `boatparty fetch` it
```

The Windows job in `.github/workflows/ci.yml` is the only place where the Windows
binary is linked and run. There is no Windows machine with an audio output yet.

On a Mac, `scripts/test-host/macos_targets.py`, `macos_holds.py` and `macos_live.py`
test the fetched binary. macOS holds the program that runs them responsible, so that
program needs the system audio permission. Never leave a permission prompt open.
`macos_players.py` needs a binary with the replay feature. With
`HEAR_TEST_PROMPTS=1` it can raise a prompt, so agree on that first, and never give
its player a new identity: each one is a new prompt.

On Linux run the `just` recipes of the same names. No audio library is needed to
build. The file tests need FFmpeg with its usual encoders. Two checks of
`linux-smoke` need sudo without a password and are skipped without it.

A Linux binary needs the glibc of the system it was built on, and on an older one
the loader warns on stderr at every start. Releases are built on Ubuntu 22.04, so
test on older systems with a binary built there.

Test builds read `HEAR_TEST_SOURCE`, documented in `replay.rs`. Release builds
do not contain it. To measure an optimized build with it, use
`cargo build --release --features hear-core/replay --target-dir target/replay`.

Before the first `boatparty run mac` on a new sandbox, run
`scripts/send-macos-sdk.sh` on the Mac. It copies Apple's headers from Xcode.

## Docs and releases

- `just docs-install`, `just docs-test` and `just docs-check` validate the docs,
  one after another. No local production build is needed.
- Only `docs/**` changes on `main` deploy the site. Keep
  `git.deploymentEnabled: false` in `docs/vercel.json`.
- `dist-workspace.toml` is the source for releases and
  `.github/workflows/release.yml` is generated from it. Change the first, run
  `dist generate` and commit both.
- To ship a release, follow `.agents/skills/release/SKILL.md`.
