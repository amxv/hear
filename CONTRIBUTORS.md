# Contributor and maintainer notes

## Prerequisites

- Rust from `rust-toolchain.toml` (installed automatically by rustup)
- `just`
- Bun for documentation work
- `dist` 0.32.0 when changing or inspecting release configuration
- GitHub repository admin access for release/npm/Vercel setup

## Development

```bash
just check-fast
just check
just build
./target/debug/hear --help
```

The full Rust check runs the formatter, strict Clippy for Linux, macOS and Windows, then every test in the workspace. See `AGENTS.md` for native capture tests.

## Docs

The documentation is a workspace of its own in `docs/`:

```bash
just docs-install
just docs-check
just docs-dev
```

A push to `main` that changes `docs/**` deploys the site, and nothing else does. The docs site maintenance page explains how and why.

## Releases

`dist-workspace.toml` is the source and `.github/workflows/release.yml` is generated from it:

```bash
dist plan
dist generate
```

A release consists of an archive with a checksum and an attestation for each of five systems, and of the npm package `@amxv/hear`, which downloads the matching archive. `publish = false` keeps both crates off crates.io.

Pushing a version tag publishes. Follow `.agents/skills/release/SKILL.md` and never push a tag for any other reason.

## Licenses of dependencies

Every archive and the npm package contain `THIRD-PARTY-LICENSES.txt`, with the notices of the linked crates, the Rust standard library and the npm launcher. `just licenses` writes it from `Cargo.lock`, on Linux, and `just check` fails if it is out of date. Run it after every change of a dependency or of the Rust version.

The script stops at a license it does not know or a crate without a text. Then decide whether hear may ship that code under Apache-2.0, and say so in `scripts/licenses.py`.

## Before the first release

Nothing has been published yet, but the README and the docs site already describe the released hear. The owner decides on the launch. It then takes these steps, in this order:

1. **Names.** Confirm that the npm scope `@amxv` belongs to the owner and that `hear` is free in it.
2. **Visibility.** Make the repository public. The npm package and the documented downloads fetch release files without signing in, and GitHub attests builds of private repositories only on its Enterprise plan.
3. **npm token.** Store `NPM_TOKEN` as a GitHub Actions secret. The first publication needs a token that may write to the whole scope, because the package does not exist yet.
4. **Release.** Follow the release skill, then install the published package on each system.
