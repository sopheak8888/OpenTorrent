#!/usr/bin/env bash
# Build OpenTorrent.app and pack it in a DMG with an Applications link.
# Usage: scripts/make-dmg.sh [--universal]
set -euo pipefail
cd "$(dirname "$0")/.."

bash scripts/bundle-macos.sh "${1:-}"

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d '"' -f2)
STAGE=target/dmg-stage
DMG=target/OpenTorrent-$VERSION.dmg

rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R target/bundle/OpenTorrent.app "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "OpenTorrent $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
rm -rf "$STAGE"
echo "Built $DMG"
