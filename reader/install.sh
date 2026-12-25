#!/bin/sh
# Builds Murmur Reader and installs it to ~/Applications. With --build it stops at the signed app.
set -eu
cd "$(dirname "$0")"
PATH="$HOME/.cargo/bin:$PATH"

# Cargo never deletes what it built before a setting changed. A clean build and its tests are about
# 800 MB; well past that the rest is old copies, and starting afresh takes a couple of minutes. The
# app itself is beside this folder and stays.
limit=1200 # MB
size=$(du -sm target/release 2>/dev/null | cut -f1)
if [ "${size:-0}" -gt "$limit" ]; then
  echo "Clearing ${size} MB of old build files"
  cargo clean --release
fi
cargo build --release --locked
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
# Made and signed here, so the installed copy is only replaced by one that works. The bundle holds
# the same few files every time, so they are written over rather than cleared out first.
app="target/Murmur Reader.app"
mkdir -p "$app/Contents/MacOS"
# A new file moved into place: macOS does not trust a signed program that was rewritten in place.
cp target/release/murmur-reader target/murmur-reader.new
mv -f target/murmur-reader.new "$app/Contents/MacOS/murmur-reader"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.murmur-reader</string>
<key>CFBundleName</key><string>Murmur Reader</string>
<key>CFBundleExecutable</key><string>murmur-reader</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSHighResolutionCapable</key><true/>
<!-- Stops the allocator hoarding freed blocks, as in Murmur. -->
<key>LSEnvironment</key><dict><key>MallocLargeCache</key><string>0</string></dict>
<!-- Offered under "Open With", never made the default for PDFs. -->
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeName</key><string>PDF document</string>
<key>CFBundleTypeRole</key><string>Viewer</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array><string>com.adobe.pdf</string></array>
</dict></array>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null
# Ad-hoc: this app needs no lasting privacy approval. The hardened runtime keeps other programs
# from loading code into it.
codesign --force --options runtime --sign - "$app"
codesign --verify --strict "$app"
if [ "${1:-}" = --build ]; then
  echo "Built $app"
  exit 0
fi

osascript -e 'quit app id "local.murmur-reader"' 2>/dev/null || true
mkdir -p "$HOME/Applications"
dest="$HOME/Applications/Murmur Reader.app"
# Hidden neighbours of the destination, so that both swaps are renames within one folder.
new="$HOME/Applications/.Murmur Reader.new.$$"
old="$HOME/Applications/.Murmur Reader.old.$$"
# Whatever is not wanted goes to a temporary folder, which macOS empties in time.
aside() {
  if [ -e "$1" ]; then mv "$1" "$(mktemp -d)/Murmur Reader.app"; fi
}
# Puts the old app back if it has been moved out of the way, whatever is in its place by now.
restore() {
  if [ -d "$old" ]; then
    aside "$dest"
    mv "$old" "$dest"
  fi
  aside "$new"
}
trap 'restore; exit 1' INT TERM HUP
if ! cp -R "$app" "$new"; then restore; exit 1; fi
if [ -d "$dest" ] && ! mv "$dest" "$old"; then restore; exit 1; fi
if ! mv "$new" "$dest"; then restore; exit 1; fi
trap - INT TERM HUP
aside "$old"
echo "Installed $dest"
