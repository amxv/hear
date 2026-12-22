---
title: Quickstart
description: Record what your computer is playing and use the file.
order: 2
category: Start
summary: Make a first recording, choose what to record, and save, cut and check sound.
---

First [install hear](/docs/install) and, on a Mac, [allow your terminal to record](/docs/install#permission-on-a-mac).

## Record

Play something, then run:

```bash
hear 5
```

After five seconds hear prints the path of a WAV file and what is in it:

```text
/tmp/hear-f224895c44c206fc.wav
5.000 s · 468.8 KiB · 48000 Hz · mono · pcm_s16le · peak -12.3 dBFS
```

The file is in the temporary directory, and only you can read it. A recording can be up to 20 minutes long. To keep a recording somewhere else, name the file. The extension chooses the format, and every format but WAV needs [FFmpeg](/docs/install#ffmpeg):

```bash
hear record 30 take.wav
hear record 30 take.mp3
```

hear never replaces a file and never deletes a recording, so remove what you no longer need.

## Choose what to record

By default hear records everything that plays on the default output, also calls and messages. Name one application to leave out the rest:

```bash
hear apps
hear 5 --app Music
```

`hear apps` lists the applications that use audio. The one you name must run, but it may be quiet when you start: the time until it plays is silence in the file.

A recording stays on the output that was the default when it started. If you plug in headphones meanwhile, what then plays in them is not recorded. To record another output, look up its ID first:

```bash
hear devices
hear 5 --device ID
```

## Record one whole sound

If you do not know when a sound begins or how long it is, let silence end the recording:

```bash
hear record --until-silence 3s
```

hear waits up to a minute for the whole thing. The file begins 250 ms before the sound and ends after three seconds of silence.

A program can also start hear first and make the sound once hear is listening. [Scripts and agents](/docs/scripts-and-agents#a-sound-that-you-trigger) shows how.

## Save what you just heard

Some sounds cannot be repeated. Leave a watch running in one terminal:

```bash
hear watch
```

It hears everything that plays and keeps the last minute in memory only. When something worth keeping has played, save the last 15 seconds from another terminal:

```bash
hear last 15 chime.wav
```

End the watch with Ctrl-C, or from anywhere:

```bash
hear stop
```

## Cut and convert

These commands need FFmpeg:

```bash
hear cut take.wav 0:05 0:12 hook.mp3
hear convert take.wav take.flac
```

## Check a sound

```bash
hear assert --audible --within 5s --app MyGame
hear assert take.wav --no-clipping
```

The exit status is 0 if the statement is true and 3 if it is false. Status 1 means that hear could not tell. Testing a file needs FFmpeg.

## See what is playing

```bash
hear now
```

This prints the track and position of the open media players, on a Mac those of Spotify and Music. The first time, macOS asks whether your terminal may control the player.

## If it fails

Every failure prints what went wrong and usually a hint. A failed recording saves nothing. These are the common ones:

| What happens | What to do |
|---|---|
| hear may not record on a Mac | [Allow your terminal to record system audio](/docs/install#permission-on-a-mac). |
| The recording contains only silence | Check that something is playing, and that it plays on the output marked as default in `hear devices`. |
| No running application has the name | Start the application, or look up its name with `hear apps`. |
| The application plays on another output, on a Mac | Make that output the default, or record the whole output with `--device`. |
| The application runs in a sandbox, on Linux | One from Flatpak cannot be recorded alone. Record the output instead. |
| The source lost audio | The computer was too busy. Close other programs and record again. |
| FFmpeg was not found | [Install FFmpeg](/docs/install#ffmpeg), or record to WAV. |
| `EACCES` at the first start | See [npm's install script](/docs/install#if-npm-warns-about-an-install-script). |

[Tested systems](/docs/support) lists the limits of each system. For anything else, open an [issue](https://github.com/amxv/hear/issues).
