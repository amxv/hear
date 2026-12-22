---
title: Install
description: Install hear, allow it to record and find out what each system needs.
order: 1
category: Start
summary: npm or a single program, permission on a Mac, FFmpeg, updates and removal.
---

## With npm

```bash
npm install --global @amxv/hear
hear --version
```

The package downloads the program for your system from the GitHub release of the same version. It needs Node only to install and to start hear.

npm 12 and later do not run this step of a package unless you allow it. The first `hear` then fetches the program instead, which is what the second line is for. If you needed `sudo` to install, use it for that line too, or hear ends with `EACCES`.

The `hear` command that npm installs is a small launcher that waits for the real program. Ctrl-C and stopping the launcher work as usual on a Mac and on Linux. On Windows, ending the launcher from another program leaves hear running until it is done. A program that starts and stops hear itself is better served by the archive.

## Without npm

Every [release](https://github.com/amxv/hear/releases) has one archive for each system:

| System | Archive |
|---|---|
| Mac with Apple silicon | `hear-aarch64-apple-darwin.tar.xz` |
| Mac with Intel | `hear-x86_64-apple-darwin.tar.xz` |
| Linux on x86-64 | `hear-x86_64-unknown-linux-gnu.tar.xz` |
| Linux on ARM64 | `hear-aarch64-unknown-linux-gnu.tar.xz` |
| Windows on x86-64 | `hear-x86_64-pc-windows-msvc.zip` |

For example, on Linux:

```bash
name=hear-x86_64-unknown-linux-gnu
curl -fLO "https://github.com/amxv/hear/releases/latest/download/$name.tar.xz"
curl -fLO "https://github.com/amxv/hear/releases/latest/download/$name.tar.xz.sha256"
sha256sum --check "$name.tar.xz.sha256"
tar -xJf "$name.tar.xz"
install -D "$name/hear" ~/.local/bin/hear
```

On a Mac use `shasum --algorithm 256 --check`. Download with `curl` as shown, not with a browser: the programs carry no Apple developer signature, and macOS blocks such a program if it comes from a browser. The checksum shows that the download is complete. With the [GitHub CLI](https://cli.github.com), `gh attestation verify "$name.tar.xz" --repo amxv/hear` also shows that it was built from this repository.

Each archive holds the program, the license, the notices of the code it links, the README and the skill for agents. The program needs no other runtime.

## What each system needs

| System | To run | To record |
|---|---|---|
| macOS | 14.2 | [Permission](#permission-on-a-mac) for the app that runs hear |
| Linux | glibc 2.34, as in Ubuntu 22.04 and Debian 12 | PipeWire 0.3.65 with a session manager, as in Ubuntu 22.10 and Debian 12 |
| Windows | Windows 10 version 2004 | One application needs Windows 11 or Server 2022. Recording on Windows is [untested](/docs/support) |

Recording to WAV, watching and measuring live sound need nothing else. These need [FFmpeg](https://ffmpeg.org) with ffprobe on your `PATH`:

- `hear info`, `hear cut` and `hear convert`
- `hear assert` with a file, also a WAV file
- recording to any format but WAV

Without it they fail with `missing_dependency` before they do anything. hear never installs it.

## Permission on a Mac

macOS gives the permission to record sound to the app that runs hear, usually your terminal, and not to hear.

1. Open System Settings, Privacy & Security, Screen & System Audio Recording.
2. Under **System Audio Recording Only**, click +, and add your terminal.
3. Run `hear 3` while something plays.

macOS asks by itself only if the app declares why it records system audio. Many do not, among them Terminal, Ghostty, Zed and goldengoose, so add them by hand. Until then hear fails with `access_denied` before it records anything. If a prompt does appear, answer it soon: while it is open, no other program can begin to use audio.

An app that may already record the screen can record whole outputs, but not one application with `--app` or `--pid`.

The first `hear now` for each player raises a second kind of prompt: whether your terminal may control Spotify or Music. No other command causes it.

## For agents

The archive and the npm package contain `SKILL.md`, which teaches an agent to use hear with care. Put it in a folder named `hear` where your agent looks for skills:

```bash
mkdir -p ~/.agents/skills/hear
cp "$(npm root --global)/@amxv/hear/SKILL.md" ~/.agents/skills/hear/
```

## Update and remove

```bash
npm install --global @amxv/hear@latest
npm uninstall --global @amxv/hear
```

hear never looks for updates and installs nothing that runs in the background. Two kinds of files can remain:

- Recordings without a name of your own, `hear-*.wav` in the temporary directory. A recording that was killed, or cut off by closing its Windows console, can leave a private folder named `.hear-` and random letters beside its output. You can delete them.
- The folder through which commands reach a watch. It holds no sound. It is `$XDG_RUNTIME_DIR/hear` or `/run/user/UID/hear` on Linux, `~/Library/Application Support/hear` on a Mac and `%LOCALAPPDATA%\hear` on Windows. The empty `watch.lock` stays there on purpose between watches.
