#!/usr/bin/env bash
# Build a universal OpenTorrent.app in target/bundle.
# Usage: scripts/bundle-macos.sh [--universal]
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d '"' -f2)
OUT=target/bundle/OpenTorrent.app

if [[ "${1:-}" == "--universal" ]]; then
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  BIN=target/universal-opentorrent
  lipo -create -output "$BIN" \
    target/aarch64-apple-darwin/release/opentorrent \
    target/x86_64-apple-darwin/release/opentorrent
else
  cargo build --release
  BIN=target/release/opentorrent
fi

rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
cp "$BIN" "$OUT/Contents/MacOS/opentorrent"
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$OUT/Contents/Info.plist"
if [[ -f packaging/macos/OpenTorrent.icns ]]; then
  cp packaging/macos/OpenTorrent.icns "$OUT/Contents/Resources/"
fi
# Ad-hoc signature so the app starts on Apple silicon. Use a Developer ID to distribute.
codesign --force --deep --sign - "$OUT"
echo "Built $OUT"
