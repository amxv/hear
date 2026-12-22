# hear

Record what your computer is playing, from a terminal or an agent.

```sh
hear 5                                # record 5 seconds and print the file path
hear 5 --app Music                    # record only what one application plays
hear record --until-silence 3s        # record one sound, however long it is
hear watch                            # keep the last minute in memory
hear last 15                          # save the last 15 seconds of it
hear assert take.wav --no-clipping    # exit status 0 if true, 3 if false
hear cut mix.flac 1:05 1:12 hook.wav  # save a part of a file
hear now                              # show what a media player is playing
```

Everything happens on your computer. hear opens no microphone, sends nothing
anywhere and runs only while a command runs. A recording that you do not name goes to
the temporary directory, and hear never deletes it.

**[Read the docs](https://hear.ashray.xyz/docs)** or start with the
[quickstart](https://hear.ashray.xyz/docs/quickstart).

## Install

```sh
npm i -g @amxv/hear
hear --version
```

Or download the program for your system from the
[releases](https://github.com/amxv/hear/releases). It needs no Node.
If npm warns about an install script, [hear still works](https://hear.ashray.xyz/docs/install#if-npm-warns-about-an-install-script).

- **On a Mac, allow your terminal to record first.** Open System Settings, Privacy &
  Security, Screen & System Audio Recording, and add it under **System Audio
  Recording Only**. Many terminals never ask by themselves.
- **For anything but WAV, install [FFmpeg](https://ffmpeg.org).** Recording to MP3 and
  other formats needs it, and so do reading, cutting, converting and testing files.
  Recording to WAV needs nothing else.

## Agents

A short sound can be over before a recorder has started. With `--events`, hear prints
`ready` when it is listening, and what plays after that is in the file:

```sh
hear 3 --events
```

`--json` prints one result with a [published schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json),
and errors have stable codes.

The npm package and every archive contain `SKILL.md`, which teaches an agent the
commands. Copy it to where your agent looks for skills:

```sh
mkdir -p ~/.agents/skills/hear
cp "$(npm root -g)/@amxv/hear/SKILL.md" ~/.agents/skills/hear/
```

[Scripts and agents](https://hear.ashray.xyz/docs/scripts-and-agents) has the script
that waits for `ready` and shows what hear prints.

## Systems

| System | Record an output | Record one application |
|---|---|---|
| macOS 14.2 or later | Tested on macOS 27.2 with Apple silicon | Tested, on the default output only |
| Linux with PipeWire 0.3.65 or later | Tested | Tested |
| Windows 10 version 2004 or later | **Untested** | **Untested**, needs Windows 11 or Server 2022 |

hear starts on Windows and works with files there, but nobody has recorded a real sound
with it yet. [Tested systems](https://hear.ashray.xyz/docs/support) lists what was tried,
the limits of each system and what is still unverified.

## Development

[AGENTS.md](https://github.com/amxv/hear/blob/main/AGENTS.md) describes the code and how
to check a change.

## License

Apache-2.0. The notices of the code that hear links are in
[THIRD-PARTY-LICENSES.txt](https://github.com/amxv/hear/blob/main/THIRD-PARTY-LICENSES.txt).
