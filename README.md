<p align="center">
  <img src="docs/art/banner.jpg" alt="Murmur: birds lift off an open book in a field at dusk and gather into a flock shaped like a sound wave" width="100%">
</p>

<p align="center">
  <b>Your Mac reads to you, in a voice that runs on your Mac.</b><br>
  Two small native apps, written in Rust. No cloud voice, no account.
</p>

<p align="center">
  <a href="#murmur">Murmur</a> &nbsp;·&nbsp;
  <a href="#murmur-reader">Murmur Reader</a> &nbsp;·&nbsp;
  <a href="#install">Install</a> &nbsp;·&nbsp;
  <a href="#keys">Keys</a> &nbsp;·&nbsp;
  <a href="docs/performance.md">Performance</a>
</p>

| | What it is | Best for |
|---|---|---|
| [**Murmur**](#murmur) | A menu bar app that reads whatever is on your screen | Web pages, chats, docs, anything you can select |
| [**Murmur Reader**](#murmur-reader) | A library and reader for PDFs and web articles | Books, papers and long reads you come back to |

# Murmur

A lightweight macOS menu bar app that reads what you're looking at aloud, completely locally.

Reading long papers, blog posts, docs, or chat threads on a screen gets tiring, but most read-aloud tools either stay locked to one browser, read navbars and footnotes aloud, send your text to a cloud API, or sit heavy in memory. Murmur stays out of your way until you want to listen:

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

<p align="center">
  <img src="docs/art/night.jpg" alt="A starling stands on an open book in front of the moon and sings; its voice becomes a flock of birds" width="100%">
</p>

# Murmur Reader

A companion app in [`reader/`](reader/): it opens a PDF or a web article and reads it aloud on the Mac, marking the sentence being spoken. It uses Murmur's voice, so install Murmur first.

```sh
cd murmur/reader
./install.sh
```

This puts Murmur Reader in `~/Applications`, quitting any copy that is running.

<p align="center">
  <img src="docs/pictures/home.png" alt="The library: covers of books and saved articles, with folders and tags at the side" width="860">
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/pictures/dark.png" alt="A page of Walden on a dark background with the sentence being read marked in amber"></td>
    <td width="50%"><img src="docs/pictures/light.png" alt="The same page in light colours with the sentence marked in yellow"></td>
  </tr>
  <tr>
    <td><b>Follows the voice.</b> The sentence being spoken is marked and kept in view. PDF pages turn dark with your Mac.</td>
    <td><b>Or stays white.</b> Light, dark, or whatever the Mac is doing.</td>
  </tr>
  <tr>
    <td><img src="docs/pictures/article.png" alt="A web article in the reading view with a picture and the playback bar"></td>
    <td><img src="docs/pictures/sections.png" alt="A PDF with its list of sections open at the right edge"></td>
  </tr>
  <tr>
    <td><b>Articles without the clutter.</b> Paste a link and get the text, pictures and tables, ready to listen to.</td>
    <td><b>Glide between sections.</b> Every section is a tick at the edge of the window, with a soft click as you pass it.</td>
  </tr>
</table>

### Keys

| Key | What it does |
|---|---|
| Space | Play or pause |
| ← → | A sentence back or on |
| Esc | Stop |
| [ ] | Slower or faster |
| ⌥↑ ⌥↓ | Previous or next section |
| ⌘[ ⌘] | Back and forward, also with a two-finger swipe, a mouse's side buttons or the arrows at the top left |
| ⌘O | Open a file |
| ⇧⌘N | Add an article from a link |
| ⇧⌘H | Go to the library |
| ⌘+ ⌘- ⌘0 | Text and page size |
| ⇧⌘D | Dark or white PDF pages, when the app is dark |

Back and Forward work as in a browser: between folders, searches, books and articles, and to where you were before following a link or jumping to a section. View > Appearance follows the Mac, or stays light or dark.

### Headphones and media keys

Media keys and AirPods work while something is being read or is paused: play and pause, and next or previous sentence (a double or triple squeeze). Before anything has been played, and after Esc, at the end, on the library page or with no document, they are left to your other apps. Now Playing shows only "Murmur Reader", never what you are reading. If the headphones disconnect, or the Mac goes to sleep, reading pauses.

### Raindrop

<img src="docs/pictures/folder.png" alt="A Raindrop folder in the library, with its saved links as covers" width="420" align="right">

The home page can show your [Raindrop.io](https://raindrop.io) folders, tags, stars and links, and read the articles in them aloud. Click "Connect Raindrop…" at the bottom of the sidebar and paste a Test token from Raindrop's settings (Integrations, create an app, open it). It only reads: nothing in your Raindrop is changed. The token is kept in your Mac's Keychain. Once connected, the app contacts Raindrop to stay up to date and fetches cover pictures from the sites they are on.

<br clear="right">

### Your files

The library (copies of your files, saved articles and your places in them) is in `~/Library/Application Support/Murmur Reader`.

How fast it is, and how that was measured: [docs/performance.md](docs/performance.md).

---

<p align="center">
  <sub>Made with Gemini 4 Neon and Claude Opus 5.6.<br>
  The banners are digital paintings made with Python code (<a href="docs/art">how</a>). The pictures show a made-up library.</sub>
</p>
