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

---

Made with Gemini 4 Neon and Claude Opus 5.6.