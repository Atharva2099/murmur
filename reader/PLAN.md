# Murmur Reader: project plan

A native macOS app, in Rust, that opens PDFs and DRM-free EPUBs and reads them aloud with Murmur's local voice. It highlights each sentence as it speaks, and clicking a sentence starts reading there. No cloud, no Electron, no Accessibility permission.

Murmur stays a standalone menu bar app. Both live in this repo, in separate folders, so one Claude Code session opened at the repo root can see both. **Nothing in this plan changes the code in `murmur/` or the installed Murmur app.**

```text
<repo root>/
├── murmur/    the original app: Cargo.toml, install.sh, src/
├── reader/    this app: PLAN.md, and later its own Cargo.toml, Cargo.lock, install.sh, src/
├── skills/
└── README.md
```

Each folder is its own Cargo package with its own lockfile. **Do not add a Cargo workspace at the root:** it would share one lockfile and one set of build settings, so a reader dependency could change Murmur's build.

## 1. Separation from Murmur

| | Murmur (unchanged) | Murmur Reader |
|---|---|---|
| Folder | `murmur/` | `reader/` |
| Release tags | `murmur-v…` | `reader-v…` |
| App | `~/Applications/Murmur.app` | `~/Applications/Murmur Reader.app` |
| Bundle ID | `local.murmur` | `local.murmur-reader` |
| Executable | `murmur` | `murmur-reader` |
| Data | `~/Library/Application Support/Murmur` | `~/Library/Application Support/Murmur Reader` |

- **Model and voices:** opened read-only from Murmur's folder, so the 63 MB is not duplicated. If they are missing, the app says so and does not download anything itself.
- **`install.sh`:** write a new one. Murmur's quits `local.murmur` and replaces `Murmur.app`, so it must not be copied and run with those values left in.
- **Signing:** ad-hoc with the hardened runtime. Murmur's keychain and certificate setup exists to preserve its Accessibility approval, which this app does not need.
- **Shared code:** copy it for now. Consider a shared crate beside the two folders only after milestone 3, if both apps are in regular use.

**Running both apps:** the reader claims the media keys only while it is playing or paused, and releases them on stop. In v1 the apps do not know about each other, so both can speak at once if you start both. Fixing that properly needs a small change in Murmur, so it is a later, separate decision.

## 2. What is reused

| Murmur code | Plan |
|---|---|
| `text.rs`, `alike.rs` | Copy as is, with tests |
| `Voice`, `seams`, `close_gaps` (`engine.rs`) | Copy; point the model path at Murmur's folder |
| `Player`, `on_main`, `give_back_memory`, `set_env` (`mac.rs`) | Copy; leave the Accessibility code behind |
| `dial.rs` | Copy in milestone 5; it calls Murmur's `ui`, so it needs small changes |
| Section and line word lists (`page.rs`) | Not used in v1, which skips no sections |
| Playback loop, `Engine` (`engine.rs`) | **Rewrite.** It is tied to Accessibility elements, windows and scrolling in other apps |
| Hotkey, pasteboard, scroll wheel, Accessibility code | Not used |

Keep these behaviours in the new loop: 8 seconds of speech made ahead (scaled by speed), clean drain at the end, unload after 2 minutes idle, and resume from the start of the current sentence after an unload.

## 3. Design

### Files
```text
reader/src/
├── main.rs      app, window, menu, shortcuts, media keys
├── ui.rs        playback bar, later the sidebar
├── reader.rs    playback loop: play, pause, next, back, jump, unload
├── voice.rs     speech, copied
├── audio.rs     audio output, copied
├── text.rs      copied
├── alike.rs     copied
├── layout.rs    pure logic: reading order, headers, hyphens, sentences
├── pdf.rs       PDFKit view, page capture, highlight, click to sentence
├── library.rs   milestone 3
├── epub.rs      milestone 4
└── dial.rs      milestone 5
```

### One document model
PDF and EPUB both produce the same thing, so the playback loop never needs to know which it is reading:

- **Sentence:** text to show, text to speak, pause after it, and one or more anchors.
- **PDF anchor:** page and character range. A sentence that crosses pages has two.
- **EPUB anchor:** chapter and character range, plus the `data-s` span it was given.

### Threads
- **Main thread:** all AppKit, PDFKit and WebKit calls.
- **PDF capture:** the main thread copies one page's text and positions into plain Rust data. Pages are captured as needed: the current one, a few ahead, and enough neighbours to spot repeated headers.
- **Background:** `layout.rs` works only on that plain data.
- **Voice thread:** the playback loop, speech and audio.

### PDF
- Display with `PDFView`.
- Put one- and two-column pages in reading order. Remove running headers, footers and page numbers only when they repeat across pages. Rejoin words hyphenated across lines and pages.
- **When unsure, read the text.** v1 does not skip captions, tables or references, because a wrong guess silently drops real text.
- **Equations:** one on its own line is spoken as "equation" and stays highlighted on the page; neighbouring equation lines count as one. Short inline maths is read as best it can be. This is an exception to reading everything, and it is announced, never silent.
- **Figures:** loose labels inside a diagram or chart are spoken once as "figure", and the caption is still read. The skipped labels go on the removed list. Tables, and anything not clearly a figure, are read as text.
- Highlight using PDFKit's `highlightedSelections`. Build a custom overlay only if that proves inadequate.
- Click a sentence to start there. With text selected, Space reads just the selection. Dragging to select must not start playback.
- Password-protected files prompt for the password, which is never saved.
- Until OCR exists, pages with no text layer say so clearly.

### Library
- Import copies the file to `library/<sha256>.<ext>`; importing the same file again opens the existing copy. Originals are never touched.
- `index.json`, written to a temporary file and then renamed, so a crash cannot leave it half written. No SQLite.
- **Saved position:** page or chapter, character offset, and a short text snippet. Never only a sentence number, which shifts when extraction improves. On opening, look for the snippet near the offset, then fall back to the start of the page or chapter.

### EPUB
- EPUB 2 and 3. Files with DRM are refused with a clear message.
- Read ZIP entries in place; reject absolute and `..` paths; cap the size of each entry and the total.
- Remove scripts, frames, objects, event handlers and external URLs, then wrap sentences in `<span data-s="N">`.
- Equations follow the same rule as in PDFs: a displayed `<math>` block is spoken as "equation".
- Show in a `WKWebView` with page JavaScript off, a strict content policy, and all outside navigation blocked. Serve images through a private URL scheme rather than embedding them as base64.
- The reader's own small script runs in an isolated content world to highlight, scroll and report clicks.

### Controls
Space: play or pause · ← →: previous or next sentence · `[` `]`: speed · ⌘O: open · ⌘F: find · ⌘\\: sidebar

If you scroll away while it is reading, following stops and a "Back to reading" button appears.

## 4. Milestones

Each one ends with something you can judge. Stop at a failed check and rethink before moving on.

### 1. PDF extraction test
A command-line tool, with no app window: `murmur-reader extract file.pdf` prints the sentences in reading order with page numbers. It can also list everything it removed or replaced, so missing text is easy to spot.

- Collect about 10 of your real PDFs: single-column and two-column papers, a book, slides, and something messy. Put them in `reader/samples/`, which git ignores.
- Check that PDFKit's text and its character positions line up. Everything else depends on this.
- Unit tests for reading order, headers, equations, hyphens and sentences that cross pages, using invented page data.

**Done when:** you have read the output and would be happy to listen to at least 8 of the 10, with no body text missing in those 8. If not, look at another extraction library before building any UI.

### 2. Bare reader
Open one PDF in a window, click a sentence, hear it, see it highlighted. Includes the new playback loop, a plain playback bar with play, back, next, speed and voice, the shortcuts, media keys, follow-along scrolling, password prompt, and `install.sh`.

**Done when:** you can listen to a whole paper without a wrong highlight, stuck playback or an audio glitch, including after a 2-minute pause, and Murmur still installs and works as before.

### 3. Library
Drag and drop, "Open With", sidebar with search by title, the contents list, and saved positions.

**Done when:** you can quit mid-sentence, reopen, and continue at that sentence, and importing a file twice gives one entry.

### 4. EPUB
Parser, locked-down view, highlighting, click to read, contents, and font size. Follows the system's light or dark mode.

**Done when:** three real EPUBs read correctly, hostile test files are rejected or cleaned, and no network requests are made.

### 5. Polish
Do these in the order you miss them: OCR for scanned pages, Murmur's speed dial, find in EPUBs, covers, sepia and font choice, Liquid Glass, and support for Reduce Motion, Reduce Transparency and Increase Contrast.

## 5. Rules
1. The app makes no network requests.
2. Imported files are untrusted: malformed ones give an error, not a crash.
3. Pure logic has unit tests, including the playback loop's unload and drain states.
4. Memory and app size are **measured, not promised**. Record both at the end of milestones 2 and 4, counting WebKit's helper processes, and set targets from those numbers.

## 6. Not in v1
Web articles, RSS, browser handoff, automatic skipping of captions, tables or references, renaming, filter chips, notes, sync, and any change to Murmur. The shared document model leaves room for web articles later.

## 7. Starting the build
Work on a branch and merge to `main` once the bare reader (milestone 2) works. Open Claude Code at the repo root and say:

> Read `reader/PLAN.md`. Use `murmur/` as a read-only reference and work only in `reader/`. Build milestone 1 only, then stop so I can check the output.
