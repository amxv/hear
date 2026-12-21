#!/usr/bin/env bash
# Run on a Mac: gives the boatparty sandbox the macOS SDK that build-macos.sh
# needs, as one archive in the sandbox's home, where it survives restarts.
# It holds the C headers and library stubs of this Mac's selected Xcode, about
# 20 MB, without Swift. Needed once per sandbox and never committed.
set -euo pipefail
cd "$(dirname "$0")/.."
archive="$(mktemp -t hear-macos-sdk)"
trap 'rm -f "$archive"' EXIT
sdk="$(cd "$(xcrun --sdk macosx --show-sdk-path)" && pwd -P)"
tar -C "$sdk" --no-xattrs --no-fflags -cJf "$archive" \
  --exclude '*.swift*' --exclude 'usr/lib/swift*' --exclude 'usr/share' \
  --exclude 'usr/include/c++' --exclude 'System/Library/PrivateFrameworks' \
  SDKSettings.json System usr
boatparty pipe -- sh -c 'mkdir -p ~/.hear-build && cat > ~/.hear-build/macos-sdk.tar.xz' <"$archive"
echo "Sent the macOS $(xcrun --sdk macosx --show-sdk-version) SDK."
