# AGENTS.md

hear records and checks computer audio for people and agents. This file covers
where things live, the contracts to preserve and how to verify a change.

## Layout

- `crates/hear-core`: everything about audio. It knows nothing about arguments,
  terminals or JSON framing.
  - `session.rs`, `target.rs`, `block.rs`: the capture contract every platform
    implements.
  - `native.rs`: the only module that names the capture library (cpal).
  - `replay.rs`: the deterministic source for tests, behind the `replay` feature.
  - `normalize.rs`, `levels.rs`, `writer.rs`, `publish.rs`, `record.rs`: source
    frames to 48 kHz PCM16, measurements, WAV files, safe publication, and the
    recorder that joins them.
- `src/`: the `hear` command. `cli.rs` parses, `commands/` adapts, `output.rs`
  prints every byte of text, JSON and events.
- `schemas/hear-v1.schema.json`: the public JSON contract. Tests validate real
  output against it, so change both together.
- `tests/`: the real binary run against the replay source.
  `tests/support` is shared by every integration test file.
- `scripts/test-host/`: live capture tests in a private PipeWire session.
- `docs/`: a separate Astro/ZueDocs workspace with its own Bun lockfile.
- `hear.ts`, `mac.ts`, `audio.ts`, `audio.test.ts`, `package.json`, `bun.lock`:
  the previous CLI, kept only until the Rust one is installed. Do not extend or
  match it.

## Contracts

- A session is armed when it opens. `ready` is announced before the first
  audible sample, so callers can start playback without sleeping.
- Positions are counted in frames. Seconds appear only in results.
- The realtime callback never blocks, allocates, logs or does I/O. A full buffer
  loses frames, and the loss is reported at its exact position.
- A recording is complete or it does not exist. Files are staged privately and
  published without replacing anything.
- Capture never widens. An unsupported or lost target is an error, and no input
  device is ever opened.
- Error codes, exit statuses and JSON fields are stable. Add, do not rename.

## Decisions

- cpal provides capture on all three systems through safe Rust. Its default
  streams follow a changed default device, so hear ends the session with
  `target_lost` instead. On macOS and Windows it opens the inputs of a device
  that has both directions, so hear refuses those devices.
- WAV writing uses hound and rate conversion uses rubato. Recording starts no
  other program.
- Automatic files hold 540 s in mono or 270 s in stereo, which keeps each under
  the 50 MiB limit of the model listener.
- `unsafe_code` is forbidden in both packages.

## Checking a change

Rust is built on Linux only, through boatparty when you work on a Mac:

```bash
boatparty run check-fast    # format and lint
boatparty run check         # also macOS and Windows lints and every test
boatparty run linux-smoke   # real capture from a private PipeWire session
boatparty run mac           # a macOS binary, then `boatparty fetch` it
```

On Linux run the `just` recipes of the same names. Building needs
`libpipewire-0.3-dev`, `libasound2-dev`, `libclang-dev` and `pkg-config`.

Test builds read `HEAR_TEST_SOURCE`, documented in `replay.rs`. Release builds
do not contain it. To measure an optimized build with it, use
`cargo build --release --features hear-core/replay --target-dir target/replay`.

The macOS binary links against generated stubs, so run `hear --version` on the
Mac before relying on it.

## Docs and releases

- `just docs-install`, `just docs-test` and `just docs-check` validate the docs,
  one after another. No local production build is needed.
- Only `docs/**` changes on `main` deploy the site. Keep
  `git.deploymentEnabled: false` in `docs/vercel.json`.
- `dist-workspace.toml` is the source for releases and
  `.github/workflows/release.yml` is generated from it. Change the first, run
  `dist generate` and commit both.
- To ship a release, follow `.agents/skills/release/SKILL.md`.
