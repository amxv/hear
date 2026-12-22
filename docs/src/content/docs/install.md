---
title: Install
description: Install hear, allow it to record and see what your system needs.
order: 1
category: Start
summary: npm or a single program, permission on a Mac, FFmpeg, updates and removal.
---

## With npm

```bash
npm i -g @amxv/hear
hear --version
```

This installs the program for your system from the [GitHub release](https://github.com/amxv/hear/releases) of the same version. If the second line prints a version, hear is installed. On a Mac, [allow your terminal to record](#permission-on-a-mac) next. Then make a [first recording](/docs/quickstart).

### If npm warns about an install script

Newer versions of npm warn that the install script of `@amxv/hear` is not covered by `allowScripts`. You can ignore the warning. The script only downloads the program, and hear downloads it at its first start if the script did not run.

| Version | What npm does |
|---|---|
| npm 10 | Runs the script without a warning. |
| npm 11 | Can warn, but still runs the script. |
| npm 12 | Blocks the script. The first `hear` command downloads the program, so run `hear --version` once while you are online. |

This was tried with npm 10.9.11, 11.21.3 and 12.2.3 on a Mac.

With npm 12, the first start has to write to the folder of the package. If you needed `sudo` to install, run `sudo hear --version` once, or hear ends with `EACCES`.

To download the program during the installation, for example into a container image, allow the script by name:

```bash
npm i -g @amxv/hear --allow-scripts=@amxv/hear
```

Use this line and not the one in npm's warning, which leaves out what to install.

## Permission on a Mac

macOS gives the permission to record sound to the app that runs hear, usually your terminal, and not to hear itself.

1. Open System Settings, Privacy & Security, Screen & System Audio Recording.
2. Under **System Audio Recording Only**, click + and add your terminal.
3. Run `hear 3` while something plays.

Until then hear fails with `access_denied` before it records anything. macOS asks by itself only if the app declares why it records system audio. Many do not, among them Terminal, Ghostty, Zed and goldengoose, so add them by hand. If a prompt does appear, answer it soon: while it is open, no other program can begin to use audio.

An app that may already record the screen can record whole outputs, but not one application with `--app` or `--pid`.

The first [`hear now`](/docs/command-reference#hear-now) for each player raises another prompt: whether your terminal may control Spotify or Music. No other command causes it.

## FFmpeg

Recording to WAV, watching and measuring live sound need no other program. These need [FFmpeg](https://ffmpeg.org) with ffprobe on your `PATH`:

- recording to any format but WAV
- `hear info`, `hear cut` and `hear convert`
- `hear assert` with a file, also a WAV file

Without it they fail with `missing_dependency` before they do anything. hear never installs it.

## What each system needs

| System | To run | To record |
|---|---|---|
| macOS | 14.2 | [Permission](#permission-on-a-mac) for the app that runs hear |
| Linux | glibc 2.34, as in Ubuntu 22.04 and Debian 12 | PipeWire 0.3.65 with a session manager, as in Ubuntu 22.10 and Debian 12 |
| Windows | Windows 10 version 2004 | Nothing more for an output. One application needs Windows 11 or Server 2022. Recording on Windows is [untested](/docs/support) |

## For agents

The npm package and the archives contain `SKILL.md`, which teaches an agent to use hear with care. Put it in a folder named `hear` where your agent looks for skills:

```bash
mkdir -p ~/.agents/skills/hear
cp "$(npm root -g)/@amxv/hear/SKILL.md" ~/.agents/skills/hear/
```

## Without npm

Every [release](https://github.com/amxv/hear/releases) has one archive for each system. The program in it needs no Node or other runtime.

| System | Archive |
|---|---|
| Mac with Apple silicon | `hear-aarch64-apple-darwin.tar.xz` |
| Mac with Intel | `hear-x86_64-apple-darwin.tar.xz` |
| Linux on x86-64 | `hear-x86_64-unknown-linux-gnu.tar.xz` |
| Linux on ARM64 | `hear-aarch64-unknown-linux-gnu.tar.xz` |
| Windows on x86-64 | `hear-x86_64-pc-windows-msvc.zip` |

On Linux:

```bash
name=hear-x86_64-unknown-linux-gnu
curl -fLO "https://github.com/amxv/hear/releases/latest/download/$name.tar.xz"
curl -fLO "https://github.com/amxv/hear/releases/latest/download/$name.tar.xz.sha256"
sha256sum --check "$name.tar.xz.sha256"
tar -xJf "$name.tar.xz"
install -D "$name/hear" ~/.local/bin/hear
```

On a Mac:

```bash
name=hear-aarch64-apple-darwin
curl -fLO "https://github.com/amxv/hear/releases/latest/download/$name.tar.xz"
curl -fLO "https://github.com/amxv/hear/releases/latest/download/$name.tar.xz.sha256"
shasum --algorithm 256 --check "$name.tar.xz.sha256"
tar -xJf "$name.tar.xz"
mkdir -p ~/.local/bin
install "$name/hear" ~/.local/bin/hear
```

The check must print `OK`. On a Mac it also warns about one improperly formatted line, which is the empty line at the end of the file. `~/.local/bin` has to be on your `PATH`.

- **Do not download the Mac archive with a browser.** The programs carry no Apple developer signature, and macOS blocks such a program if it comes from a browser.
- **To verify where a program was built**, run `gh attestation verify "$name.tar.xz" --repo amxv/hear` with the [GitHub CLI](https://cli.github.com).
- **Use the archive on Windows if a program of yours starts and stops hear.** The `hear` command from npm is a small launcher that waits for the real program. On a Mac and on Linux, stopping the launcher stops hear. On Windows, ending it from another program leaves hear running until it is done.

## Update and remove

```bash
npm i -g @amxv/hear@latest
npm uninstall -g @amxv/hear
```

With npm 12, run `hear --version` after an update too, as after the installation. hear never looks for updates and installs nothing that runs in the background.

Two kinds of files can remain, and you can delete both:

- **Recordings** without a name of your own, `hear-*.wav` in the temporary directory. A recording that was killed, or cut off by closing its Windows console, can leave a private folder named `.hear-` and random letters beside its output.
- **The folder through which commands reach a [watch](/docs/command-reference#hear-watch).** It holds no sound. It is `$XDG_RUNTIME_DIR/hear` or `/run/user/UID/hear` on Linux, `~/Library/Application Support/hear` on a Mac and `%LOCALAPPDATA%\hear` on Windows. The empty `watch.lock` stays there on purpose between watches, so delete it only after you remove hear.
