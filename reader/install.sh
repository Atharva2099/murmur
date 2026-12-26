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
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# Drawn by icon/icon.py and kept in the repo.
cp icon/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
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
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>LSApplicationCategoryType</key><string>public.app-category.books</string>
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

# The process ids of every copy of the user's that is running, wherever it was started from. Only
# an executable inside a "Murmur Reader.app" counts: not Murmur, and not a developer's run from
# target/release.
running() {
  ps -xo pid=,comm= | sed -n 's|^ *\([0-9][0-9]*\) .*/Murmur Reader\.app/Contents/MacOS/murmur-reader$|\1|p'
}
# Waits up to about ten seconds for every copy to be gone.
gone() {
  tries=0
  while [ -n "$(running)" ]; do
    tries=$((tries + 1))
    if [ "$tries" -gt 20 ]; then return 1; fi
    sleep 0.5
  done
}
was_running=
if [ -n "$(running)" ]; then
  was_running=yes
  echo "Quitting Murmur Reader"
  # Asked nicely first. It saves its place either way. In the background, because macOS can hold
  # the request up to ask whether it is allowed, and the wait below must not hang on that.
  osascript -e 'with timeout of 10 seconds' -e 'quit app id "local.murmur-reader"' -e 'end timeout' >/dev/null 2>&1 &
  asking=$!
  quit=yes
  gone || quit=
  # Only the request made here; reaped at once, so that the shell says nothing of it.
  { kill "$asking" && wait "$asking"; } 2>/dev/null || true
  if [ -z "$quit" ]; then
    for pid in $(running); do
      # Through env, so that it is the program and not the shell's own.
      env kill -TERM "$pid" 2>/dev/null || true
    done
    if ! gone; then
      echo "Murmur Reader is still running (process $(running | tr '\n' ' ')). Quit it and run this again; nothing was installed." >&2
      exit 1
    fi
  fi
fi

dest="$HOME/Applications/Murmur Reader.app"
# Hidden neighbours of the destination, so that both swaps are renames within one folder.
new="$HOME/Applications/.Murmur Reader.new.$$"
old="$HOME/Applications/.Murmur Reader.old.$$"
had=
if [ -d "$dest" ]; then had=yes; fi
# Whatever is not wanted goes to a temporary folder, which macOS empties in time.
aside() {
  if [ -e "$1" ]; then mv "$1" "$(mktemp -d)/Murmur Reader.app"; fi
}
# The new app goes back to where it was built, however far it had got, and the old one back into
# its place. What cannot be moved is left, and said.
restore() {
  if [ -e "$new" ]; then
    if [ -e "$app" ]; then aside "$new" || true; else mv "$new" "$app" || true; fi
  elif [ ! -e "$app" ]; then
    mv "$dest" "$app" || true
  fi
  if [ -d "$old" ]; then
    aside "$dest" || true
    mv "$old" "$dest" || true
  fi
}
# Gives up: says why and what is left where, and reopens a copy if one was quit for this.
fail() {
  trap '' INT TERM HUP
  restore
  left=
  if [ -d "$old" ]; then
    left="$old"
    state="The app installed before could not be put back; it is at $old."
  elif [ -n "$had" ] && [ -d "$dest" ]; then
    left="$dest"
    state="The app installed before is at $dest, as it was."
  elif [ -d "$app" ]; then
    left="$app"
    state="Nothing was installed; the new build is at $PWD/$app."
  elif [ -d "$dest" ]; then
    left="$dest"
    state="The new build could not be moved back; it is at $dest."
  else
    state="Nothing was installed; the new build is at $new."
  fi
  echo "$1 $state" >&2
  if [ -n "$was_running" ] && [ -n "$left" ]; then
    echo "Opening it again from $left" >&2
    open "$left" || true
  fi
  exit 1
}
mkdir -p "$HOME/Applications" || fail "Install failed."
trap 'fail "Install interrupted."' INT TERM HUP
# Moved, not copied: a second copy left here would turn up in Spotlight and "Open With" beside the
# installed one, and could be the one opened.
if ! mv "$app" "$new"; then fail "Install failed."; fi
if [ -d "$dest" ] && ! mv "$dest" "$old"; then fail "Install failed."; fi
if ! mv "$new" "$dest"; then fail "Install failed."; fi
# Checked where it now is, while the old one can still be put back.
if ! codesign --verify --strict "$dest"; then fail "The new app failed its signature check after the move."; fi
trap - INT TERM HUP
aside "$old" || true
echo "Installed Murmur Reader $version at $dest"
if [ ! -d "$HOME/Library/Application Support/Murmur/voices" ]; then
  echo "Note: Murmur's voice model was not found; install Murmur too, or there is nothing to read aloud with."
fi
if [ -n "$was_running" ]; then
  open "$dest"
else
  echo "Open it with: open \"$dest\""
fi
