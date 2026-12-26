---
title: Changelog
description: Release notes for hear.
order: 6
category: Reference
summary: User-facing release history.
---

## Unreleased

- hear needs a Mac with Apple silicon. There are no more builds for Intel Macs.

## 0.1.0 (2026-12-22)

The first [release](https://github.com/amxv/hear/releases/tag/v0.1.0).

- Record the default output to WAV with `hear`, `hear SECONDS` and `hear record`, with JSON and event output.
- Record one output with `--device`, or one application with `--app` or `--pid`. List them with `hear devices` and `hear apps`.
- Record straight to MP3, M4A, FLAC and other formats with FFmpeg.
- Describe, cut and convert files with `hear info`, `hear cut` and `hear convert`. One command cuts up to eight parts.
- Wait for a sound with `hear wait`, or record from a sound until silence with `hear record --until-silence`.
- Test live sound or a file with `hear assert`, watch levels with `hear monitor` and pipe raw samples with `hear stream`.
- Show the track and position of open media players with `hear now`: Spotify and Music on a Mac, and every player that uses the system's media controls on Windows and Linux.
- Keep the last minute of sound in memory with `hear watch` and save what you just heard with `hear last 15`. See it with `hear status` and end it with `hear stop`.
- Install with npm as `@amxv/hear` or from an archive for macOS, Linux and Windows. Both contain a skill that teaches agents to use hear.
