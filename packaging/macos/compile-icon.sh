#!/bin/sh
# Compile native appearance variants; retain the pack's ICNS for older macOS.
set -eu
resources="${1:?Expected a resources output directory}"
mkdir -p -- "$resources"
# actool caches relative output arguments across worktrees; give it a unique path.
resources="$(CDPATH= cd -- "$resources" && pwd -P)"
trap 'rm -f -- "$resources/icon-info.plist"' EXIT HUP INT TERM
xcrun actool packaging/macos/MashCord.icon \
  --compile "$resources" --platform macosx --target-device mac \
  --minimum-deployment-target 13.0 --app-icon MashCord \
  --output-partial-info-plist "$resources/icon-info.plist"
cp packaging/macos/MashCord.icns "$resources/MashCord.icns"
