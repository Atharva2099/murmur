# Murmur Reader: project plan

A native macOS app, in Rust, that opens PDFs, web articles and DRM-free EPUBs and reads them aloud with Murmur's local voice. It highlights each sentence as it speaks, and clicking a sentence starts reading there. No cloud, no Electron, no Accessibility permission.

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

**Running both apps:** the reader claims the media keys only while it is playing or paused, and releases them on stop. It takes them only once something has really been heard, and gives them back at the end, on Esc, on the library page and on quitting. Now Playing says only "Murmur Reader". Test runs never claim them. In v1 the apps do not know about each other, so both can speak at once if you start both. Fixing that properly needs a small change in Murmur, so it is a later, separate decision.

## 2. What is reused

| Murmur code | Plan |
|---|---|
| `text.rs`, `alike.rs` | Copy as is, with tests |
| `Voice`, `seams`, `close_gaps` (`engine.rs`) | Copy; point the model path at Murmur's folder |
| `Player`, `on_main`, `give_back_memory`, `set_env` (`mac.rs`) | Copy; leave the Accessibility code behind |
| `dial.rs` | Copy in milestone 6; it calls Murmur's `ui`, so it needs small changes |
| Section and line word lists (`page.rs`) | Not used in v1, which skips no sections |
| Playback loop, `Engine` (`engine.rs`) | **Rewrite.** It is tied to Accessibility elements, windows and scrolling in other apps |
| Hotkey, pasteboard, scroll wheel, Accessibility code | Not used |

Keep these behaviours in the new loop: 8 seconds of speech made ahead (scaled by speed), clean drain at the end, unload after 2 minutes idle, and resume from the start of the current sentence after an unload.

## 3. Design

### Files
```text
reader/src/
├── main.rs      app, window, menu, shortcuts, media keys
├── ui.rs        reading window
├── media.rs     media keys, AirPods, Now Playing, and noticing lost headphones
├── theme.rs     the Starling colours, light and dark, and Charter
├── darkpage.rs  PDF pages and their notes drawn dark
├── pictures.rs  finds the pictures and coloured boxes of a PDF page, which keep their colours
├── bar.rs       playback bar, and its looks
├── home.rs      milestone 3: home page and book menu, and their looks
├── history.rs   Back and Forward: the places been to, and what counts as one (no AppKit)
├── sidebar.rs   the home page's sidebar and plain words that can be clicked
├── browse.rs    what the home page shows: views, filters, order, wording (no AppKit)
├── shelf.rs     the library and Raindrop joined into one list
├── raindrop.rs  the read-only Raindrop connection: sync, copy on disk, covers
├── keychain.rs  the Raindrop token in the Keychain
├── reader.rs    playback loop: play, pause, next, back, jump, unload
├── voice.rs     speech, copied
├── audio.rs     audio output, copied
├── text.rs      copied
├── alike.rs     copied
├── layout.rs    pure logic: reading order, headers, hyphens, sentences
├── pdf.rs       PDFKit view, page capture, highlight, click to sentence
├── library.rs   milestone 3
├── sections.rs  milestone 3: the sections of a document
├── glider.rs    milestone 3: the column of ticks and its list, and their looks
├── fetch.rs     milestone 4: the hidden fetch of a link and its pictures
├── article.js   milestone 4: finds the article in the fetched page
├── figures.js   milestone 4: finds the drawn figures to photograph in that page
├── article.rs   milestone 4: checks what was found, and writes our own page from it
├── web.rs       milestone 4: the locked-down page view
├── page.js      milestone 4: marks, scrolls and reports clicks in that view
├── article.css  milestone 4: how an article looks
├── epub.rs      milestone 5
└── dial.rs      milestone 6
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
Space: play or pause · ← →: previous or next sentence · `[` `]`: speed · ⌘O: open · ⌘F: find · ⇧⌘H: home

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
The reading view and playback bar from milestone 2 are approved: leave their look alone.

**Step 1: home page and book menu.** The app opens on a home page: continue reading, all books with covers and progress, search by title, drag and drop, and "Open With". While reading, a menu in the title bar switches books or goes home. Positions are saved. This replaces the sidebar.

**Step 2: section glider.** A thin column of ticks at the side of the page, one per section, with the current one brighter. Pointing at it opens the list of section names, with the current section coloured. Gliding over it with the pointer or scrolling moves through the sections, with a crisp, quiet click for each one passed, like a dial; letting go jumps there. The click can be turned off. Section names come from the PDF's own contents list; without one, from the book's printed contents pages matched to its headings; without those, from the headings alone. ⌥↑ and ⌥↓ go to the previous and next section.

**Done when:** you can quit mid-sentence, reopen, and continue at that sentence; importing a file twice gives one entry; and you can reach any section of a book in one glide.

### 4. Web articles
Reading blogs and articles like Safari's reader mode, from a pasted link. WebKit is used in two separate ways:

- **Fetching, hidden:** a `WKWebView` that is never shown loads the link once, with no logins and nothing kept afterwards (a non-persistent data store). Mozilla's Readability (`vendor/readability/`, version 0.6.0, unchanged), bundled with the app, finds the article. The view is then closed.
- **Reading, visible:** a second view shows only the cleaned, saved copy, as described under EPUB: page JavaScript off, no network, images from a private scheme.

What it finds is turned into plain data: paragraphs, headings, lists, quotes, code, tables, pictures and maths. Our own code writes the page shown from that data, so no HTML from the site is ever kept or shown. The article and its pictures are saved in the library, so it opens offline and keeps its place. Voice, bar, highlighting, click to read and the section glider work as they do for PDFs. Text size can be changed, and the page follows light or dark mode. PDFs do not use WebKit.

Pages behind a login or paywall may come through cut short: the app has no logins, and says so when an article looks cut off. A browser button that hands over the open page is a later step.

**Done when:** ten real articles from different sites read correctly; hostile pages are cleaned or refused; nothing is fetched except the link that was added and what its page needs; and WebKit's memory is measured and given back when the article is closed.

**Measured (25 December 2026):** with a Wikipedia article open the app used 158 MB, and WebKit's processes 83 MB more. After going home the app used 51 MB, and of WebKit only an idle 13 MB process was left until the app is quit. PDFs and the home page start none of it.

**Looks and figures (added after the first try, to match Safari's Reader):**

- The article sits on a card, in Charter, with a numbered table of contents beside it when the window is wide enough. The ticks stay.
- Figures drawn with HTML, SVG or a canvas are photographed while the page is fetched, light and at double size, and only their caption and whole sentences are read. The page needs a window for that: it is transparent, far off screen, takes no focus or clicks, and is closed with the fetch.
- That uses two private WebKit calls, each only if WebKit has it: one for double size, one so a hidden page still draws. Without them figures may fall back to their text.
- A figure with tabs shows only its first tab.
- "Fetch Again" replaces a saved article in one step and keeps the place. If the page now gives much less, the saved copy is kept.

### 5. EPUB
Parser and contents, shown in the view made for articles.

**Done when:** three real EPUBs read correctly, hostile test files are rejected or cleaned, and no network requests are made.

### Looks: Starling (done)
Colours from the icon, in light and dark: `theme.rs` has them all, and `article.css` repeats its share (a test compares the two). Charter for article text and book titles; the system font for everything else.

**Dark PDF pages:** each page is drawn as usual into a bitmap, its lightness is turned round between ink and paper, and that is shown. Pictures and strongly coloured boxes are found in the page's own instructions and left alone. A scan is mapped whole; a full-page colour picture is not. Notes and form fields are drawn into the same bitmap. White mode is PDFKit's own drawing, untouched.

- Known limits: transparent pictures sit on a white box; photos painted as a tiling pattern are mapped; typing into a form on a dark page is untested (switch to white pages if it misbehaves).
- Three undocumented calls (`pageBackgroundColorHint`, `enableBackgroundImages:`, `_setDrawsBackground:`) only prevent a white flash. The app works without them.

### Raindrop and the home page: step 1, reading only (done)
The user's Raindrop.io account is the place for saved links, folders, tags and stars, so that saving from a phone or browser shows up here. Raindrop stays in charge; the app shows it and keeps a copy for offline.

- **Nothing in Raindrop is changed:** the only request there is is a GET.
- **Token:** Raindrop's personal "Test token", pasted once into the home page, kept in the login Keychain, sent only to `https://api.raindrop.io` and never through a redirect. After Cancel, everything is as before Connect. Disconnect wins: a token that cannot be deleted is not used again, and the delete is retried at the next start.
- **Sync:** at start, on coming back to the window, every 5 minutes while it shows, and on demand. Raindrop has no "changed since", so each sync reads everything, up to 20,000 items at 100 requests a minute; above 1,000 items a full read is skipped for up to an hour when the counts, folders and newest page are unchanged. The list is replaced only by a whole one.
- **Opening:** links and articles are fetched and read here; when there is no article in them they open in the browser, remembered for 7 days. Videos, pictures and files open in the browser.
- **Kept here only:** books, places, the copy (`raindrop.json`) and small covers (`raindrop-covers/`, about 200 MB at most).
- **Looks:** true black in dark on the home page only; plain rows, no boxes. PDF and article pages keep their indigo.
- **Next:** step 2, starring, tagging, moving and adding from the Mac; step 3, highlights both ways.

### Back and Forward (done)
A history like a browser's, kept in memory only, at most 100 places.

- **A place** is a home view (folder, tag, kind, search, scroll, focused card), a document, or a spot in a document that was left by a link, a contents entry or a section jump. Jumps within 2 seconds count as one. Typing, scrolling, folding and syncing add nothing.
- Places that no longer exist are passed over. A place counts only once it is on screen, so an abandoned or failed opening leaves the history where the screen is.
- Leaving a document by Back does what Home does: reading stops and the place is saved. Back inside a document never stops the voice.
- **Controls:** two chevrons in the title bar, the Go menu (⌘[, ⌘], and Home ⇧⌘H), mouse buttons 4 and 5, and a two-finger swipe when nothing under the pointer can scroll that way.

### Faster and smaller (done)
Measured in [docs/performance.md](../docs/performance.md), with what was tried and left out.

- **PDFKit's own text recognition is off**, through an undocumented switch that is checked first. Words on scanned pages cannot be selected.
- **Page text is copied on a thread of its own**, from its own `PDFDocument`; nothing of PDFKit's crosses threads. Locked files are still copied on the main thread.
- **A book is let go** after two minutes on the home page, unless something of it exists only in memory (a password, a filled-in form).
- **The voice loads when the pointer reaches Play**, and a sentence plays up to its first number while the rest is made.
- **`pieces.rs` is our own tokenizer**, for this voice's file only. A new voice with another kind of file needs it extended.

### 6. Polish
Do these in the order you miss them: OCR for scanned pages, Murmur's speed dial, find in EPUBs, covers, a choice of themes and fonts, Liquid Glass, and support for Reduce Motion.

## 5. Rules
1. The app goes online only to fetch an article the user has added or opened, and, once the user has connected Raindrop, to read their Raindrop and fetch its cover pictures. Nothing else makes a network request, and what is read aloud stays on the Mac.
2. Imported files are untrusted: malformed ones give an error, not a crash.
3. Pure logic has unit tests, including the playback loop's unload and drain states.
4. Memory and app size are **measured, not promised**. Record both at the end of milestones 2, 4 and 5, counting WebKit's helper processes, and set targets from those numbers.

## 6. Not in v1
RSS, browser handoff, automatic skipping of captions, tables or references, renaming, filter chips, notes, sync, and any change to Murmur.

## 7. Starting the build
Work on a branch and merge to `main` once the bare reader (milestone 2) works. Open Claude Code at the repo root and say:

> Read `reader/PLAN.md`. Use `murmur/` as a read-only reference and work only in `reader/`. Build milestone 1 only, then stop so I can check the output.
