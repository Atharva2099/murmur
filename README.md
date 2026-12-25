# Murmur

A lightweight macOS menu bar app that reads what you're looking at aloud, completely locally.

## Why it exists

Reading long papers, blog posts, docs, or chat threads on a screen gets tiring, but most read-aloud tools either stay locked to one browser, read navbars and footnotes aloud, send your text to a cloud API, or sit heavy in memory.

Murmur stays out of your way until you want to listen:

- **Reads what you picked, or what's on screen.** Select a passage to hear just that, select one word to start there and keep going, or select nothing to start at the first paragraph in view — never off-screen text above where you scrolled.
- **Skips the clutter.** Drops navigation, ads, sidebars, code blocks, and footnote markers, and says numbers, units, versions, and lookalike words (*resume*, *read*, *lead*) the way a person would.
- **Stays with you.** A small floating bar shows the current sentence, a thin line marks the paragraph on screen, and the page scrolls along unless you scroll away to look at something else.
- **One shortcut.** Tap **⌥Esc** to read, pause, or resume; hold to stop; tap on another tab or app to switch there. Works with media keys and AirPods.
- **Local and light.** Runs [Phonon 31M](https://huggingface.co/gradium/phonon-31m-en) on CPU with Apple Accelerate (~4.6 MB app, ~25 MB idle after unloading the model, zero cloud calls, never reads passwords).

## Install

Requires macOS 14+ (Apple Silicon recommended) and a Rust toolchain.

```sh
git clone https://github.com/Atharva2099/murmur.git
cd murmur/murmur
./install.sh
```

Using a coding agent? Point it at [`skills/murmur/SKILL.md`](skills/murmur/SKILL.md) to handle building, installing, permissions, and troubleshooting.

## Murmur Reader

A companion app in [`reader/`](reader/): it opens a PDF or a web article and reads it aloud on the Mac, marking the sentence being spoken. It uses Murmur's voice, so install Murmur first.

```sh
cd murmur/reader
./install.sh
```

This puts Murmur Reader in `~/Applications`, quitting any copy that is running.

Keys, with a document open:

- Space plays or pauses. Left and Right step a sentence back or on. Esc stops. [ and ] change the speed.
- Option-Up and Option-Down go to the previous or next section.
- Cmd-O opens a file, Cmd-Shift-N adds an article from a link, Cmd-Shift-H goes to the library.
- Cmd-+, Cmd-- and Cmd-0 change the size.
- Cmd-Shift-D switches between dark and white PDF pages when the app is dark. View > Appearance follows the Mac, or stays light or dark.

Media keys and AirPods work while something is being read or is paused: play and pause, and next or previous sentence (a double or triple squeeze). Before anything has been played, and after Esc, at the end, on the library page or with no document, they are left to your other apps. Now Playing shows only "Murmur Reader", never what you are reading. If the headphones disconnect, or the Mac goes to sleep, reading pauses.

The library (copies of your files, saved articles and your places in them) is in `~/Library/Application Support/Murmur Reader`.

---

Made with Gemini 4 Neon and Claude Opus 5.6.