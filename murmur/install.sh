#!/bin/sh
# Builds Murmur, fetches the voice model once, installs to ~/Applications.
set -eu
cd "$(dirname "$0")"
PATH="$HOME/.cargo/bin:$PATH"
data="$HOME/Library/Application Support/Murmur"
hf=https://huggingface.co/gradium
model=$hf/phonon-31m-en/resolve/92741c5b07d085ff840e26fea8ce43110b87852f
voice=$hf/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices
# Keeps a file only if it is byte for byte the one expected.
get() {
  if [ ! -s "$2" ]; then
    curl -fL --proto '=https' --proto-redir '=https' --progress-bar "$1" -o "$2.tmp"
    mv "$2.tmp" "$2"
  fi
  echo "$3  $2" | shasum -a 256 -c - >/dev/null 2>&1 || { rm -f "$2" "$2.tmp"; echo "Wrong contents, deleted: $2. Run this again." >&2; exit 1; }
}

mkdir -p "$data/model" "$data/voices"
chmod 700 "$data"
get "$model/config.json" "$data/model/config.json" b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85
get "$model/tokenizer.json" "$data/model/tokenizer.json" 691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936
get "$model/model.q8.gguf" "$data/model/model.q8.gguf" a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae
get "$voice/vjFyp2BcCyTlUmYb.safetensors" "$data/voices/Everly.safetensors" 958ea94da14f46dd48c7f64adac11ed2ad2aa45f7ccd165dfebab5272664402e
get "$voice/bXwrkHhURL1VFJdG.safetensors" "$data/voices/Hadley.safetensors" a879938aa9a2df0a8220bdadef88137929f71e887bd91e7db205bd5fa11661d2
get "$voice/nGzMHMPAWGaJFHOo.safetensors" "$data/voices/Delia.safetensors" a0c3dcb91b2247eca56536be9ae8e8becc1c807b1136c5fe101552d6a155b24a

cargo build --release --locked
# Made and signed here, so the installed copy is only replaced by one that works.
app=target/Murmur.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp target/release/murmur "$app/Contents/MacOS/murmur"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.murmur</string>
<key>CFBundleName</key><string>Murmur</string>
<key>CFBundleExecutable</key><string>murmur</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.3.2</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>LSUIElement</key><true/>
<!-- Stops the allocator hoarding freed blocks: a third less memory while reading, and almost none after. -->
<key>LSEnvironment</key><dict><key>MallocLargeCache</key><string>0</string></dict>
</dict></plist>
PLIST
# macOS ties the Accessibility approval to the signature. A fixed local certificate, in a keychain
# of its own, keeps one approval valid across rebuilds. Its password is in the login keychain with
# no program trusted to read it, so macOS asks each time: choose Allow, not Always Allow, or any
# program could sign itself as Murmur.
keys="$data/signing.keychain-db"
item="Murmur signing"
tmp=""
trap 'rm -rf "${tmp:-}"; security lock-keychain "$keys" 2>/dev/null || true' EXIT
if [ -f "$keys" ]; then
  pass=$(security find-generic-password -s "$item" -w)
else
  pass=$(openssl rand -hex 24)
  tmp=$(mktemp -d)
  chmod 700 "$tmp"
  cat > "$tmp/c.cnf" <<'CNF'
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=Murmur Local Signing
[ext]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
CNF
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -config "$tmp/c.cnf" -keyout "$tmp/k.pem" -out "$tmp/c.pem" 2>/dev/null
  printf '%s\n' "$pass" | /usr/bin/openssl pkcs12 -export -inkey "$tmp/k.pem" -in "$tmp/c.pem" -out "$tmp/c.p12" -passout stdin
  # Passwords go over stdin so they never appear in process arguments.
  security -i >/dev/null <<EOF
create-keychain -p "$pass" "$keys"
import "$tmp/c.p12" -k "$keys" -P "$pass" -T /usr/bin/codesign
set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$keys"
set-keychain-settings -t 60 -l "$keys"
add-generic-password -U -a murmur -s "$item" -w "$pass" -T ""
EOF
  rm -rf "$tmp"
  tmp=""
fi
chmod 600 "$keys"
security -i >/dev/null <<EOF
unlock-keychain -p "$pass" "$keys"
EOF
id=$(security find-identity -p codesigning "$keys" | awk '/Murmur Local Signing/ {print $2; exit}')
# The hardened runtime keeps other programs from loading code into this one.
codesign --force --options runtime --sign "$id" --keychain "$keys" "$app"
codesign --verify --strict "$app"
osascript -e 'quit app id "local.murmur"' 2>/dev/null || true
mkdir -p "$HOME/Applications"
dest="$HOME/Applications/Murmur.app"
old="$HOME/Applications/Murmur.app.old"
rm -rf "$old"
[ -d "$dest" ] && mv "$dest" "$old"
if mv "$app" "$dest"; then
  rm -rf "$old"
else
  [ -d "$old" ] && mv "$old" "$dest"
  exit 1
fi
echo "Installed $dest"