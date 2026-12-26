# Performance of Murmur Reader

What was made faster or smaller, how it was measured, and where each claim comes from. Only finished work is listed as a gain. Numbers in brackets like [1] point to the sources at the end.

**State:** 26 December 2026. There were two rounds. Round 1 (sections 1 and 2) is in commits up to [`b7388e3`][r1]. Round 2 (sections 3 to 7) was measured against that commit.

## Summary

| | Before | After | Change |
|---|---|---|---|
| Processor time to open a 352-page book | 7.4 s | 3.2–3.3 s | **2.3 times less** [1] [2] |
| Longest time copying text held up the window | 29 ms | 0 ms | **gone** [10] |
| First page ready to click | 266–268 ms | 150–168 ms | **about 40% sooner** [10] |
| Whole book ready | 4.2–4.3 s | 2.5 s | **about 40% sooner** [10] |
| Some sentences with numbers, until heard | 1.1–1.6 s | 0.07–0.10 s | **about 15 times sooner** [10] |
| First press of Play, until heard | 553–626 ms | 334–346 ms | **about 40% sooner** [10] |
| Memory on the home page after reading | 124–141 MB | 83–85 MB | **about 35% less** [10] |
| Highest memory | 237–262 MB | 230–240 MB | slightly less |
| Program file | 6,247,936 bytes | 4,411,328 bytes | **29% smaller** |
| Icon file | 2,150,899 bytes | 1,455,757 bytes | **32% smaller**, same pixels |

The first and last rows are round 1, and their "before" is commit [`93d1f5a`][base]. The rest are round 2. "Highest memory" is a weak result: the ranges touch.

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

## 3. Copying a book's text away from the window

**What was wrong.** The text of every page was copied in slices on the thread that draws the window. One call into PDFKit cannot be cut short, so a slice could take 29 ms. That is longer than a frame, and scrolling could stutter while a book opened.

**The change.** `Copying` in `reader/src/pdf.rs` copies on a thread of its own, from its own copy of the document. The page being looked at still comes first. If that thread cannot open the file, the old way is used.

**Evidence.** Three openings each, one at a time. [10]

| | Before | After |
|---|---|---|
| First page ready to click | 266, 266, 268 ms | 151, 150, 168 ms |
| All pages copied | 3653, 3660, 3648 ms | 1848, 1870, 1896 ms |
| Whole book laid out | 4250, 4270, 4247 ms | 2457, 2473, 2491 ms |
| Longest slice | 29.0, 29.0, 28.9 ms | 0.0 ms |

**Is it safe?** PDFKit's documentation makes no promise about threads that we found. So no PDFKit object is shared between them, a test compares pages from both ways to the last bit, and books were opened about 550 times during scrolling, zooming, switching and quitting. None crashed in PDFKit.

**What it does not do.** Total processor time for opening is about the same. The work moved, it did not shrink.

## 4. Speech that starts sooner

**Sentences with numbers.** Pauses beside a number are shortened, so these sentences used to be made whole before any of it was played. Now what comes before the first number is played at once. Three sentences of the book, three times each: 1138–1615 ms before, 68–101 ms after. [10]

*This helps about a third of them.* In the book 1,854 of 6,749 sentences were held back, and 684 (37%) now start early. The others have a number too near the start, such as "2.9 Summary", and wait as before.

**The first press of Play.** The voice is loaded when the pointer reaches the button. In the runs above the pointer came 0.6 s before the press: 553–626 ms before, 334–346 ms after. Pressing Space without touching the button gains nothing.

## 5. Less memory

- **The book is let go** after two minutes on the home page, and comes back where it was. Books opened with a password, with a form filled in, or not in the library stay open.
- **Letter positions** are kept in half the space once a book is laid out.

Both builds side by side, three rounds [10]:

| Stage | Before | After |
|---|---|---|
| Book open | 232, 221, 236 MB | 206, 195, 187 MB |
| Speaking | 256, 244, 233 MB | 239, 223, 212 MB |
| Voice unloaded | 122, 113, 146 MB | 111, 103, 99 MB |
| Home page, book let go | 141, 124, 129 MB | 85, 83, 85 MB |
| Highest | 262, 252, 237 MB | 240, 231, 230 MB |

The home page figure is sure. The others lean the same way in every round, but runs of one build differ by up to 33 MB. Reopening a book that was let go costs a normal opening.

## 6. A smaller program

**What was wrong.** The voice needs text split into the pieces its model knows. A general library did that, and brought dozens of packages with it.

**The change.** `reader/src/pieces.rs` does the one kind of splitting this voice uses. The lockfile went from 154 packages to 105.

**Evidence.** Against the library: no difference in 493,331 texts split and 701,932 put back together. 40 sentences in 2 voices gave the same sound to the byte. That test is not in the repository, since it needs the library.

**On purpose, one difference.** If a document spells out one of the voice's control codes, the library passed it on as a command. Here it is read as plain text.

**What it costs.** A future voice whose splitter file has another shape is refused as damaged until this file is taught it.

## 7. Tried and left out

| Idea | Why not |
|---|---|
| Smaller working memory for the voice | 4 of 41 sentences came out different, and it used more memory |
| Limit on memory for covers | 53 MB against 44 MB without it |
| Building our own code for size | The program grew by 482 KB |

## Method

- **Machine:** Apple M1 (4 fast and 4 efficient cores), 8 GB of memory, macOS 27.2.1 (26B131).
- **Book:** Sutton and Barto, *Reinforcement Learning: An Introduction*, 352 pages. It is not in this repository.
- **Memory** is the physical footprint given by `footprint`: memory the app has written to, including what macOS has compressed. Unchanged file data does not count. [8]
- **Processor time** is the total given by `ps`, over all cores. It is not waiting time.
- **Runs** follow a fixed script: open, speak, pause, unload the voice, go home. [9] The voice is unloaded after 4 seconds instead of 120 to keep runs short.
- **Same screen:** a window on a screen with twice the pixels needs more memory. In round 2 the old version was built with one change, to open its test window on the same screen as the new one.
- **Noise:** in round 1 the Mac was doing other work during the runs, and runs 2 and 3 of "after" ran together.

## Claims that did not hold

These came up during the work and were dropped when checked.

| Claim | What was found |
|---|---|
| Unloading the voice frees only 12 MB | The reading was taken before the unload. It frees about 130 MB. |
| Going home costs about 3 s of processor time | Not reproduced. It costs 0.1–0.2 s in the runs above. |
| The whole app can be 10 times better | Not found. The page view alone did about 25 times less work on page 1. Opening a book as a whole improved 2.3 times. Some sentences with numbers start about 15 times sooner. |
| The copying thread causes peaks above 300 MB | Two such readings were seen once. Later ones came from the picture the test takes at its end. Read before it, the peak was 227–235 MB in 32 runs. |

## Not finished

- Sentences with a number near the start, and most numbered headings, still wait.
- Password-protected books are still copied on the window's thread.
- Not yet tried by hand: scrolling with a real trackpad while a book opens, and the pointer entering and leaving Play. The tests run out of sight, without a real pointer.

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
10. [`performance/round2.txt`](performance/round2.txt): all runs of round 2.

[r1]: https://github.com/Atharva2099/murmur/commit/b7388e3
[base]: https://github.com/Atharva2099/murmur/commit/93d1f5a
[view]: https://github.com/Atharva2099/murmur/blob/93d1f5a/reader/src/ui.rs#L5710
