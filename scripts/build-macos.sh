#!/usr/bin/env bash
# Cross-compiles a runnable macOS binary on Linux for testing on a Mac.
# Release archives are built natively in GitHub Actions instead.
#
# usage: build-macos.sh [aarch64-apple-darwin|x86_64-apple-darwin] [CARGO ARGS...]
#
# hear has no C sources and its macOS bindings are pure Rust, so only linking
# needs Apple's libraries, and only the names they export. This script links
# with the Rust toolchain's own lld against text stubs it writes from the
# symbols the program asks for, so no Apple SDK is involved. A symbol assigned
# to the wrong library links here and fails when the program starts: run
# `hear --version` on the Mac first. lld signs the result ad hoc.
set -euo pipefail
cd "$(dirname "$0")/.."

target="${1:-aarch64-apple-darwin}"
shift || true
# Core Audio process taps, which record system audio, need macOS 14.2.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.2}"
rustup target add "$target" >/dev/null 2>&1

stubs="$PWD/target/macos-stubs/$target"
mkdir -p "$stubs"
log="$stubs/link.log"
key="$(tr a-z- A-Z_ <<<"$target")"
export SDKROOT="$stubs" # rustc looks for an SDK and warns without one
export "CARGO_TARGET_${key}_LINKER=rust-lld"
export "CARGO_TARGET_${key}_RUSTFLAGS=-Clinker-flavor=ld64.lld -Lnative=$stubs -Clink-arg=-F$stubs -Clink-arg=--error-limit=0"

python3 scripts/macos-stubs.py "$stubs" </dev/null
cargo clean --release --target "$target" --package hear 2>/dev/null # links again
if ! cargo build --locked --release --target "$target" "$@" >"$log" 2>&1; then
  python3 scripts/macos-stubs.py "$stubs" <"$log"
  cargo build --locked --release --target "$target" "$@"
fi
echo "target/$target/release/hear"
