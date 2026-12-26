---
name: murmur
description: Install, build, configure, verify, or troubleshoot Murmur — a local macOS menu bar read-aloud app — from https://github.com/Atharva2099/murmur.git. Use when a user asks to install Murmur, rebuild it, add custom pronunciations, or debug permissions and playback.
---

# Installing and Managing Murmur

Murmur is a lightweight Rust macOS menu bar app (`~/Applications/Murmur.app`) that reads selected text or the visible page aloud locally using Phonon 31M (`ptts` + Apple Accelerate).

## Prerequisites

- **macOS 14+** (Apple Silicon recommended; Intel builds work but are slower).
- **Xcode Command Line Tools** (`xcode-select -p`; install with `xcode-select --install` if missing).
- **Rust / Cargo** (`cargo --version`; usually at `$HOME/.cargo/bin`, add to `PATH` if not already set).
- **Disk space**: ~150 MB in `~/Library/Application Support/Murmur` for the verified Q8 model and three voices (`Everly`, `Hadley`, `Delia`).

## Install or Rebuild

1. Clone the repository (or `git pull` an existing checkout):
   ```sh
   git clone https://github.com/Atharva2099/murmur.git
   cd murmur/murmur
   ```
2. **Warn the user before running `./install.sh` on a rebuild.**
   - On first install, `./install.sh` downloads the model and voices (SHA-256 verified), builds the release binary, creates a local code-signing certificate in `~/Library/Application Support/Murmur/signing.keychain-db`, stores its password in the login keychain as `"Murmur signing"`, signs `Murmur.app` with the hardened runtime, and installs it to `~/Applications/Murmur.app`.
   - On subsequent rebuilds, macOS prompts the user for the `"Murmur signing"` login keychain password. Tell the user to click **Allow** (not *Always Allow*, so other programs cannot sign themselves as Murmur). The script blocks until they click.
3. Run the installer:
   ```sh
   ./install.sh
   ```
4. Launch the app:
   ```sh
   open ~/Applications/Murmur.app
   ```

## First-Time macOS Permission

Murmur needs Accessibility permission to read pages, listen for the global **⌥Esc** shortcut, and auto-scroll:

1. Press **⌥Esc** once (or open **System Settings → Privacy & Security → Accessibility**).
2. Enable **Murmur**.
3. Because `./install.sh` reuses the same local signing certificate leaf, this approval survives rebuilds. If it ever stops working after a reinstall, confirm the designated requirement hasn't changed with `codesign -d -r- ~/Applications/Murmur.app`.

## Verify Without Accessibility Permission

Agents usually cannot press global hotkeys or inspect other apps' windows, so verify the build offline from the repo's `murmur/` folder:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --locked
codesign --verify --strict ~/Applications/Murmur.app
echo "Testing Murmur offline." | ~/Applications/Murmur.app/Contents/MacOS/murmur render Everly /tmp/murmur-test.wav
afinfo /tmp/murmur-test.wav | grep duration
rm -f /tmp/murmur-test.wav
```

Then ask the user to press **⌥Esc** in a browser or app to verify live reading.

## Controls & Configuration

- **⌥Esc tap**: Read selection (phrase → selection only; single word → start there and continue) or start at the first visible paragraph if nothing is selected. Tap again on the same page to pause/resume; tap on a different tab/app to switch there; tap while `"Looking…"` is shown to cancel.
- **⌥Esc hold (0.45 s)**: Stop.
- **Speed**: Scroll on the speed button in the bar, click it to open the speed fan, or pick from the menu bar icon.
- **Media keys / AirPods**: Play/pause, next/previous sentence.
- **Menu bar icon**: Switch voices (`Everly`, `Hadley`, `Delia`), read clipboard, toggle auto-advance (`Keep going by itself`) and auto-scroll (`Scroll along`), or open pronunciations.
- **Custom pronunciations**: Edit `~/Library/Application Support/Murmur/words.txt` (one `Word = how to say it` entry per line, case-sensitive, `#` for comments).
- **Read a text file**: `open ~/Applications/Murmur.app --args /path/to/file.txt`.

## Troubleshooting

- **First press in Chromium browsers (Chrome, Helium, Arc, Brave) or Electron apps takes 2–5 s**: Normal on the first press — the browser builds its accessibility tree on demand. Murmur turns it back off when idle (2 min) or on quit.
- **`Option-Escape is taken by another app`**: Use the menu bar icon, or free `⌥Esc` in the conflicting app.
- **Slow build**: The first release build compiles `ptts` with LTO and takes ~2 minutes; incremental rebuilds are much faster.
- **Passwords**: Murmur intentionally refuses to read password fields and concealed clipboard items from password managers.

## Uninstall

```sh
osascript -e 'quit app id "local.murmur"' 2>/dev/null || true
rm -rf ~/Applications/Murmur.app "$HOME/Library/Application Support/Murmur"
security delete-generic-password -s "Murmur signing" 2>/dev/null || true
```