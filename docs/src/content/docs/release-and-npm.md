---
title: Releases
description: How a release of hear is built, checked and published.
order: 7
category: For maintainers
summary: The parts of a release, its one configuration file and the check of the result.
---

For maintainers. To install hear, see [Install](/docs/install).

## What a release contains

[dist](https://axodotdev.github.io/cargo-dist/) builds everything from `dist-workspace.toml`:

- one archive for each of four systems, with the program, the license, the notices of the code it links, the README and `SKILL.md`
- a SHA-256 file beside each archive, and a GitHub attestation of where it was built
- the npm package `@amxv/hear`, which downloads the matching archive when it is installed, or at the first start if [npm blocks its script](/docs/install#if-npm-warns-about-an-install-script)

`.github/workflows/release.yml` is generated. Change `dist-workspace.toml`, run `dist generate` and commit both. `.github/workflows/publish-npm.yml` publishes the npm package. Before that, `scripts/npm-apple-silicon.mjs` makes its installer ask a Mac for its chip, because Node reports Intel when it runs under Rosetta. The configuration is one path: npm and archives. There is no install script of our own, no updater and no publication to crates.io.

## Where the programs are built

GitHub's runners build each program on its own system. The Linux ones use Ubuntu 22.04, so that they run with glibc 2.34 and later, and the npm package refuses older systems. PipeWire is loaded when hear records and is not a dependency. The Mac programs need Apple's SDK, which the runners have. They carry no Apple developer signature.

## Checking the result

```bash
python3 scripts/check_release.py DIRECTORY
```

This checks downloaded artifacts: checksums, contents, a notice for every linked crate, the system each program is built for, the glibc it needs, and that no private path or test-only code got in. It also runs the program that fits the machine. `scripts/test-host/examples.py` runs every example of this documentation with a given program on Linux.

The steps of a release are in the repository, in `.agents/skills/release/SKILL.md`.
