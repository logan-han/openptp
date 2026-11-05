#!/usr/bin/env bash
# Regenerates every app icon from the sources in packaging/icon/.
#
# Sources:
#   generate.mjs           builds the SVGs below (Node built-ins only); change the design here
#   app-icon.svg           macOS master on the Big Sur grid (824 px tile, 100 px margins)
#   app-icon-linux.svg     the same art with the tile at about 90% of the canvas, for Linux
#   OpenPTP.icon/          draft Icon Composer document for macOS 26 and later (layers in
#                          Assets/); not bundled yet, because actool rejects it, so it needs
#                          re-saving in Apple's Icon Composer before it goes in bundle.icon
#   openptp-symbolic.svg   one-colour GNOME symbolic icon, drawn by hand on the 16 px grid
#
# Steps:
#   1. Runs generate.mjs, which rewrites app-icon.svg, app-icon-linux.svg and the two layers
#      in OpenPTP.icon/Assets/.
#   2. Runs `tauri icon` on app-icon.svg (the Tauri CLI renders SVGs with resvg, so nothing
#      beyond `pnpm install` is needed) and keeps icon.icns, the macOS app icon, plus its
#      1024 px image as packaging/icon/app-icon-1024.png for the README. icon.icns is the icon
#      on every macOS version; it follows the Big Sur grid, so macOS 26 and later show it
#      without a frame.
#   3. Runs `tauri icon` on app-icon-linux.svg and keeps the PNGs that the .deb, .rpm and
#      AppImage install under /usr/share/icons/hicolor (32x32, 64x64, 128x128, 128x128@2x and
#      icon.png at 512, which is also the window icon), plus icon.ico.
#   4. Leaves out everything else `tauri icon` makes: OpenPTP doesn't ship Android, iOS or
#      Windows Store builds.
#
# app-icon-linux.svg and openptp-symbolic.svg need no rendering: the deb and rpm "files" maps
# in src-tauri/tauri.conf.json install them as the hicolor scalable and symbolic icons.
#
# Usage: scripts/generate-icons.sh
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

src="packaging/icon"
icons="src-tauri/icons"

for file in "$src/generate.mjs" "$src/OpenPTP.icon/icon.json" "$src/openptp-symbolic.svg"; do
  if [[ ! -f "$file" ]]; then
    echo "error: $file not found" >&2
    exit 1
  fi
done
if [[ ! -x node_modules/.bin/tauri ]]; then
  echo "error: the Tauri CLI isn't installed; run pnpm install first" >&2
  exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# `tauri icon` lists every file it writes; show that only when it fails.
tauri_icon() {
  if ! pnpm exec tauri icon "$@" >"$tmp/tauri-icon.log" 2>&1; then
    cat "$tmp/tauri-icon.log" >&2
    echo "error: tauri icon $* failed" >&2
    exit 1
  fi
}

# Sorts the entries of an .icns by type (`tauri icon` writes them in a different order on each
# run, so an unchanged design would still change the file) and saves its 1024 px image.
finish_icns() {
  node - "$1" "$2" <<'EOF'
const fs = require("node:fs");
const [icns, png] = process.argv.slice(2);
const buf = fs.readFileSync(icns);
if (buf.toString("latin1", 0, 4) !== "icns" || buf.readUInt32BE(4) !== buf.length) {
  throw new Error(`${icns} isn't an icns file`);
}
const entries = [];
for (let pos = 8; pos < buf.length; ) {
  const length = buf.readUInt32BE(pos + 4);
  if (length < 8 || pos + length > buf.length) throw new Error(`${icns} has a damaged entry`);
  entries.push(buf.subarray(pos, pos + length));
  pos += length;
}
const type = (entry) => entry.toString("latin1", 0, 4);
entries.sort((a, b) => (type(a) < type(b) ? -1 : type(a) > type(b) ? 1 : 0));
fs.writeFileSync(icns, Buffer.concat([buf.subarray(0, 8), ...entries]));

// ic10 is the 512 pt @2x image: a 1024 px PNG.
const image = entries.find((entry) => type(entry) === "ic10")?.subarray(8);
if (!image || image.readUInt32BE(0) !== 0x89504e47 || image.readUInt32BE(16) !== 1024) {
  throw new Error(`${icns} has no 1024 px PNG`);
}
fs.writeFileSync(png, image);
EOF
}

echo "Building the SVGs with $src/generate.mjs"
node "$src/generate.mjs"

echo "Rendering the macOS icon from $src/app-icon.svg"
tauri_icon "$src/app-icon.svg" --output "$tmp/macos"

echo "Rendering the Linux icons from $src/app-icon-linux.svg"
tauri_icon "$src/app-icon-linux.svg" --output "$tmp/linux"

mkdir -p "$icons"
# Outputs of an earlier plain `tauri icon` run, if any.
rm -rf "$icons/android" "$icons/ios" "$icons"/Square*Logo.png "$icons/StoreLogo.png"
cp "$tmp/macos/icon.icns" "$icons/icon.icns"
finish_icns "$icons/icon.icns" "$src/app-icon-1024.png"
for file in 32x32.png 64x64.png 128x128.png 128x128@2x.png icon.png icon.ico; do
  cp "$tmp/linux/$file" "$icons/$file"
done

echo "Done. Icons in $icons:"
ls -1 "$icons"
echo "README picture: $src/app-icon-1024.png"
