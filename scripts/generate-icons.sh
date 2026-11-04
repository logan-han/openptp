#!/usr/bin/env bash
# Regenerates every app icon from packaging/icon/app-icon.svg.
#
#   1. Renders the SVG to packaging/icon/app-icon-1024.png with the Tauri CLI's built-in SVG
#      renderer (resvg), so nothing beyond `pnpm install` is needed.
#   2. Runs `tauri icon` on that PNG to rebuild src-tauri/icons (PNG sizes, .icns, .ico).
#   3. Removes the Android, iOS and Windows Store outputs, which OpenPTP doesn't ship.
#
# Usage: scripts/generate-icons.sh
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

svg="packaging/icon/app-icon.svg"
png="packaging/icon/app-icon-1024.png"
icons="src-tauri/icons"

if [[ ! -f "$svg" ]]; then
  echo "error: $svg not found" >&2
  exit 1
fi
if [[ ! -x node_modules/.bin/tauri ]]; then
  echo "error: the Tauri CLI isn't installed; run pnpm install first" >&2
  exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Rendering $svg"
pnpm exec tauri icon "$svg" --png 1024 --output "$tmp" >/dev/null
mv "$tmp/1024x1024.png" "$png"

echo "Generating $icons from $png"
pnpm exec tauri icon "$png" --output "$icons"
rm -rf "$icons/android" "$icons/ios" "$icons"/Square*Logo.png "$icons/StoreLogo.png"

echo "Done. Icons in $icons:"
ls -1 "$icons"
