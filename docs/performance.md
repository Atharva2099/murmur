# Performance of Murmur Reader

What was made faster or smaller, how it was measured, and where each claim comes from. Only finished work is listed as a gain. Numbers in brackets like [1] point to the sources at the end.

**State:** 25 December 2026. The changes below are made but not yet released. More are being built (see [Not finished](#not-finished)).

## Summary

| | Before | After | Change |
|---|---|---|---|
| Processor time to open a 352-page book | 7.4 s | 3.2–3.3 s | **2.3 times less** |
| Icon file | 2,150,899 bytes | 1,455,757 bytes | **32% smaller**, same pixels |
| Highest memory in the test run | 278 MB | 239–250 MB | about 10% less, not yet certain |

"Before" is commit [`93d1f5a`][base], measured once. "After" was measured three times. [1] [2]

## 1. No text recognition on pages that already have text

**What was wrong.** When a page came on screen, PDFKit ran Apple's Vision model for reading documents on a picture of it. It did this even for books whose text is already in the file. The reader never used the result.

**Evidence**

- A profile of the reader opening the book shows `-[PDFView visiblePagesChanged:]` calling `+[PDFPageAnalyzerV2 analyzePage:withBox:requestTypes:]`, which runs `VNRecognizeDocumentsRequest`. Another thread was compiling a model at the same time. That the two belong together is inferred. [3]
- Another developer reported the same calls, on iPadOS 26.6, in August 2026. They found about 20 MB and 2.7 threads left behind for each document, and that the same switch stops it. Apple had not replied when we read it. [4]
- Apple describes text recognition in PDFs as something done on demand, page by page, as the user interacts with it. It was introduced for scanned pages without text. The session mentions no way to turn it off. [5]

**The change.** `Ui::no_page_analysis` in `reader/src/ui.rs` sends `setDocumentAnalysisEnabled: false` to the page view when the view is made ([where that is][view]).

**Gain in the reader** [1] [2]

| Stage | Before, 1 run | After, 3 runs |
|---|---|---|
| Processor time, book open | 7.41 s | 3.28, 3.21, 3.19 s |
| Processor time, whole run | 8.58 s | 4.42, 4.93, 4.88 s |
| Memory, book open | 236 MB | 203, 212, 209 MB |
| Memory, speaking | 270 MB | 228, 242, 244 MB |
| Memory, voice unloaded | 139 MB | 101, 114, 144 MB |
| Memory, back on the home page | 155 MB | 103, 122, 124 MB |
| Memory, highest | 278 MB | 239, 249, 250 MB |

**Gain in the page view alone.** Two separate tests used a bare `PDFView` in a window that was never shown. Their raw output was not kept, so these figures support the ones above and do not stand by themselves.

| Test | Analysis on | Analysis off |
|---|---|---|
| Page 1, 8 seconds | 3.00 and 3.40 s, 75 and 81 MB | 0.10 and 0.13 s, 64 and 64 MB |
| Going through 8 pages | 3.26 and 3.51 s | 0.41 and 0.54 s |

**How sure this is**

- *Processor time:* sure. Every run agrees, and so do both separate tests.
- *Memory:* likely, size uncertain. "Before" is one run, and the "after" runs differ by up to 43 MB at one stage. Earlier runs of the old version, timed another way, came down to 118–120 MB once the voice was unloaded. That is within the "after" range, so no saving is claimed for that stage. The bare page view suggests 11–17 MB.
- *Everyday use:* the gain may be smaller than 4 seconds. macOS keeps compiled models for an installed app, and the test copies had none, so they paid the full price each time.

**What it costs.** Words on scanned pages can no longer be selected with the mouse. The switch is not in Apple's public headers, so the reader checks that it exists before using it. If Apple removes it, the old behaviour returns and nothing breaks.

## 2. A smaller icon with the same pixels

**What was wrong.** `iconutil` stores the 256 and 512 pixel pictures twice: once as themselves and once as the double-size version of the picture below (`ic08` and `ic13`, `ic09` and `ic14`). [6] In our file, each pair was the same size to the byte: 93,555 and 346,360.

**The change.** `packed` in `reader/icon/icon.py` stores each picture once and compresses it harder, without loss.

**Evidence.** The old and new icons were drawn at 11 sizes from 16 to 512 points, at normal and double resolution. The largest difference in all 22 pictures was 0 of 255. [7] This was done with `NSImage`. The Finder and the Dock have not been checked by eye.

**What it does not do.** The icon is a file on disk. It does not make the app faster or lower its memory.

## Method

- **Machine:** Apple M1 (4 fast and 4 efficient cores), 8 GB of memory, macOS 27.2.1 (26B131).
- **Book:** Sutton and Barto, *Reinforcement Learning: An Introduction*, 352 pages. It is not in this repository.
- **Memory** is the physical footprint given by `footprint`: memory the app has written to, including what macOS has compressed. Unchanged file data does not count. [8]
- **Processor time** is the total given by `ps`, over all cores. It is not waiting time.
- **Runs** follow a fixed script: open, speak, pause, unload the voice, go home. [9] The voice is unloaded after 4 seconds instead of 120 to keep runs short.
- **Noise:** the Mac was doing other work during the runs, and runs 2 and 3 of "after" ran together.

## Claims that did not hold

These came up during the work and were dropped when checked.

| Claim | What was found |
|---|---|
| Unloading the voice frees only 12 MB | The reading was taken before the unload. It frees about 130 MB. |
| Going home costs about 3 s of processor time | Not reproduced. It costs 0.1–0.2 s in the runs above. |
| The whole app can be 10 times better | Not found. The page view alone did about 25 times less work on page 1. Opening a book as a whole improved 2.3 times. |

## Not finished

None of these is a gain yet:

- letting go of the book after two minutes on the home page;
- keeping letter positions in half the space;
- loading the voice when the pointer reaches Play;
- starting sentences with numbers at once;
- a smaller working memory for the voice;
- a limit on memory for covers;
- reading the book's text away from the thread that draws the window;
- a small tokenizer of our own instead of the general library.

## Sources

1. [`performance/before.txt`](performance/before.txt): the run of the old version.
2. [`performance/after.txt`](performance/after.txt): the three runs of the new one.
3. [`performance/profile.txt`](performance/profile.txt): the calls, taken from a `sample` profile.
4. Apple Developer Forums, [PDFKit leaks a Vision document-analysis pipeline per rendered PDFDocument on iPadOS 26](https://developer.apple.com/forums/thread/841562), August 2026. A developer's report, not a statement by Apple.
5. Apple, [What's new in PDFKit](https://developer.apple.com/videos/play/wwdc2022/10089/), WWDC22 session 10089.
6. [Apple Icon Image format](https://en.wikipedia.org/wiki/Apple_Icon_Image_format), Wikipedia, and relikd's [icns analysis](https://relikd.github.io/icns-analysis/). Both give 256 pixels for `ic08` and `ic13`, and 512 for `ic09` and `ic14`.
7. [`performance/icon.swift`](performance/icon.swift): the comparison. Run it with the old and the new icon.
8. Apple, [iOS Memory Deep Dive](https://developer.apple.com/videos/play/wwdc2018/416/), WWDC18 session 416.
9. [`performance/stages.sh`](performance/stages.sh): the script.

[base]: https://github.com/Atharva2099/murmur/commit/93d1f5a
[view]: https://github.com/Atharva2099/murmur/blob/93d1f5a/reader/src/ui.rs#L5710
