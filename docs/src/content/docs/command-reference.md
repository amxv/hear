---
title: Command reference
description: Commands, options, machine output and exit statuses.
order: 2
category: Reference
summary: Every command hear has today and what it prints.
---

## hear record

```text
hear record [OPTIONS] [DURATION] [OUTPUT]
```

`hear` alone is the same as `hear record 10`, and `hear 5` is the same as `hear record 5`.

| Argument | Meaning |
|---|---|
| `DURATION` | Seconds or `[HH:]MM:SS`, from 0.01 to 1200. The default is 10. |
| `OUTPUT` | A `.wav` file to create. An existing file is never replaced. |
| `--stereo` | Keep two channels instead of mixing down to mono. |
| `--json` | Print one JSON object when done. |
| `--events` | Print a `ready` event, then `complete` or `error`. |

`--device`, `--app` and `--pid` are reserved for choosing a source and report `unsupported` today.

Without `OUTPUT`, recordings longer than 9 minutes (4.5 minutes in stereo) are split into consecutive files with no missing audio.

## Machine output

Successful commands print to stdout. Errors go to stderr, except with `--events`, where the last line on stdout is the error. Files are always in the `clips` list, in order. The [JSON Schema](https://github.com/amxv/hear/blob/main/schemas/hear-v1.schema.json) describes every field and error code.

## Exit statuses

| Status | Meaning |
|---|---|
| 0 | Success |
| 1 | Failure |
| 2 | Invalid arguments |
| 130 | Interrupted. Nothing was saved. |
