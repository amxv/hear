#!/usr/bin/env bash
# Cross-compiles a macOS binary on the Linux sandbox for testing on a Mac.
# Release archives are built natively in GitHub Actions instead.
#
# usage: build-macos.sh [aarch64-apple-darwin|x86_64-apple-darwin] [CARGO ARGS...]
#
# The capture library contains one Objective-C file, so this needs Apple's
# headers: run scripts/send-macos-sdk.sh on the Mac once per sandbox. clang links
# as it does on a Mac, with the Rust toolchain's own lld, which signs ARM
# binaries ad hoc.
set -euo pipefail
cd "$(dirname "$0")/.."

target="${1:-aarch64-apple-darwin}"
shift || true
archive="$HOME/.hear-build/macos-sdk.tar.xz"
if [[ ! -f "$archive" ]]; then
  echo "This sandbox has no macOS SDK. On the Mac, run scripts/send-macos-sdk.sh." >&2
  exit 3
fi

# Unpacked outside the home: thousands of small files slow every restore.
work=/tmp/hear-macos
if [[ ! -f "$work/sdk/SDKSettings.json" || "$archive" -nt "$work/sdk" ]]; then
  rm -rf "$work"
  mkdir -p "$work/sdk" "$work/bin"
  tar -xJf "$archive" -C "$work/sdk"
  touch "$work/sdk"
fi
export SDKROOT="$work/sdk"

# The library's build script calls clang and ar as they are on a Mac.
printf '#!/bin/sh\nexec /usr/bin/clang -target "%s" -isysroot "%s" "$@"\n' \
  "${target/aarch64/arm64}" "$SDKROOT" >"$work/bin/clang"
printf '#!/bin/sh\nexec llvm-ar "$@"\n' >"$work/bin/ar"
chmod +x "$work/bin/clang" "$work/bin/ar"

rustup target add "$target" >/dev/null 2>&1
key="$(tr a-z- A-Z_ <<<"$target")"
lld="$(dirname "$(rustc --print target-libdir)")/bin/gcc-ld/ld64.lld"
export "CARGO_TARGET_${key}_LINKER=$work/bin/clang"
# Without a recent linker version clang passes options that lld refuses.
export "CARGO_TARGET_${key}_RUSTFLAGS=-Clink-arg=--ld-path=$lld -Clink-arg=-mlinker-version=1000"
PATH="$work/bin:$PATH" cargo build --locked --release --target "$target" "$@"
echo "target/$target/release/hear"
