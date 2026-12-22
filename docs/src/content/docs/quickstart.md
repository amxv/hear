---
title: Quickstart
description: Record what your computer is playing and use the file.
order: 1
category: Start
summary: Make a first recording and hand it to a script or agent.
---

hear has no release yet. Build it from the [repository](https://github.com/amxv/hear) to try it.

## Record

Play something, then run:

```bash
hear 5
```

The first line is the path of a WAV file with the next five seconds of computer sound. Files made this way are private to you and stay in the temporary directory until you remove them.

Name the file to keep it somewhere else:

```bash
hear record 30 take.wav
```

Name one application to leave out everything else. `hear apps` lists those using audio:

```bash
hear 5 --app Music
```

## Cut and convert

These commands need [FFmpeg](https://ffmpeg.org):

```bash
hear cut take.wav 0:05 0:12 hook.mp3
hear convert take.wav take.flac
```

## Record a sound you trigger

A short sound can finish before recording starts. With `--events`, hear says when it is listening:

```bash
hear 3 --events
```

Wait for the line with `"event":"ready"`, make the sound, then read the file paths from the `complete` line.

If you do not know how long the sound is, let silence end the recording:

```bash
hear record --until-silence 2s --events
```

## Save what you just heard

Some sounds cannot be repeated. Leave a watch running in one terminal:

```bash
hear watch
```

It keeps the last minute in memory only. When something worth keeping has played, save the last 15 seconds from another terminal:

```bash
hear last 15 chime.wav
```

End the watch with Ctrl-C or `hear stop`.

## See what is playing

```bash
hear now
```

This prints the track and position of the open media players. No other command asks them.

## Check a sound

```bash
hear assert --audible --within 5s --app Game
hear assert take.wav --no-clipping
```

The exit status is 0 if the statement is true and 3 if it is false. Any other status means hear could not tell.

## If it fails

Every failure prints what went wrong and what to do next. The most common one is a recording of pure silence: check that something is playing on the default output. On a Mac, an `access_denied` error means that your terminal may not record system audio, and the hint says where to allow it.

On Linux, recording needs PipeWire 0.3.65 or later, which Ubuntu 22.10 and Debian 12 were the first to include. An application installed with Flatpak cannot be recorded alone, so record the output it plays to. [Tested systems](/docs/support) lists what was tried on each system and what nobody has verified yet.
