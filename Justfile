set shell := ["bash", "-eu", "-o", "pipefail", "-c"]
set positional-arguments

default:
    @just --list

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

check-fast:
    cargo fmt --all -- --check
    cargo clippy --workspace --locked --all-targets -- -D warnings

# The library and binary alone are also linted without the test-only replay
# source, the way releases build them, here and for macOS and Windows.
check: check-fast check-targets check-licenses
    cargo test --workspace --locked

# Write the notices of every linked crate. Run it after a change of Cargo.lock or
# of the toolchain, and look at what changed.
licenses:
    python3 scripts/licenses.py

check-licenses:
    python3 scripts/licenses.py --check

# The Windows tests are linted as well, because no test run here compiles them.
# DOCS_RS skips the capture library's Objective-C, which needs Apple's SDK.
check-targets:
    cargo clippy --workspace --locked -- -D warnings
    DOCS_RS=1 cargo clippy --workspace --locked --target aarch64-apple-darwin -- -D warnings
    cargo clippy --workspace --locked --target x86_64-pc-windows-msvc -- -D warnings
    cargo clippy --workspace --locked --all-targets --target x86_64-pc-windows-msvc -- -D warnings

# Record known tones from a private PipeWire session on Linux.
linux-smoke: build-release
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_smoke.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_targets.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_holds.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_live.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_watch.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_isolation.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/linux_players.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/workflow.py "$PWD/target/release/hear"
    scripts/test-host/linux-session.sh python3 scripts/test-host/examples.py "$PWD/target/release/hear"

# Measure the live commands and a watch of 30 minutes on Linux. Takes about 45 minutes.
linux-bench: build-release
    scripts/test-host/linux-session.sh python3 scripts/bench/live.py "$PWD/target/release/hear" "$(mktemp -d)"
    scripts/test-host/linux-session.sh python3 scripts/test-host/watch_soak.py "$PWD/target/release/hear"

# Cross-compile a macOS binary for testing on a Mac. See the script for its setup.
build-macos *args:
    scripts/build-macos.sh "$@"

build:
    cargo build --locked

build-release:
    cargo build --locked --release

run *args:
    cargo run -- "$@"

docs-install:
    cd docs && bun install --frozen-lockfile

docs-dev:
    cd docs && bun run dev

docs-check:
    cd docs && bun run check

docs-build:
    cd docs && bun run build

docs-test:
    cd docs && bun run test:vercel

# Check the archives and npm package in a directory, such as a downloaded release.
check-release directory:
    python3 scripts/check_release.py "{{ directory }}"

dist-plan:
    dist plan

dist-generate:
    dist generate

release-tag version:
    #!/usr/bin/env bash
    set -euo pipefail
    actual="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "hear"))')"
    if [[ "$actual" != "{{ version }}" ]]; then
      echo "Cargo.toml version is $actual, not {{ version }}" >&2
      exit 1
    fi
    git tag "v{{ version }}"
    git push origin "v{{ version }}"
