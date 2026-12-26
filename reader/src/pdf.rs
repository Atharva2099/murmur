//! Opening a PDF and copying its pages, one at a time, into plain data. The command line and the
//! app share the document, so a file is only opened once.

use crate::cover;
use crate::layout::{Page, Rect};
use crate::reader;
use crate::sections::{self, Entry};
use objc2::{AnyThread, rc::Retained, rc::autoreleasepool};
use objc2_core_foundation::CGAffineTransform;
use objc2_foundation::{NSRange, NSString, NSURL};
use objc2_pdf_kit::{PDFActionGoTo, PDFDisplayBox, PDFDocument, PDFOutline, PDFPage};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The most lines of an outline looked at, the deepest followed, and the longest spent on it: a
/// file can claim an outline of any size, or one that goes round in a circle.
const OUTLINE: usize = 5_000;
const DEEPEST: u8 = 8;
const PATIENCE: Duration = Duration::from_millis(300);
/// PDFKit itself takes minutes over some outlines, in calls that cannot be cut short, so the app
/// has a child process read it, and gives that this long and this much to say.
const APART: Duration = Duration::from_secs(3);
const SAID: u64 = 2 << 20;

/// The child's side: "level page y title", a line each.
pub fn say_outline(file: &Path) -> i32 {
    let Ok(doc) = Document::open(file) else { return 1 };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for e in doc.outline() {
        let y = e.y.map_or("-".into(), |y| format!("{y:.1}"));
        if writeln!(out, "{} {} {y} {}", e.level, e.page, sections::tidy(&e.title)).is_err() {
            return 1;
        }
    }
    i32::from(out.flush().is_err())
}

fn heard(line: &str) -> Option<Entry> {
    let mut parts = line.splitn(4, ' ');
    let level = parts.next()?.parse().ok()?;
    let page = parts.next()?.parse().ok()?;
    let y = parts.next()?.parse().ok();
    Some(Entry { title: parts.next()?.into(), level, page, y })
}

/// A file's outline, read by `exe` run again. Nothing if it takes too long.
pub fn outline_apart(exe: &Path, file: &Path) -> Vec<Entry> {
    let said = cover::run(exe, &[cover::COMMAND.as_ref(), "outline".as_ref(), file.as_os_str()], APART, SAID);
    said.filter(|s| s.0 == 0).map_or_else(Vec::new, |s| String::from_utf8_lossy(&s.1).lines().filter_map(heard).collect())
}

/// More characters than any printed page has. A file that claims more is cut off rather than
/// left to take minutes and gigabytes.
pub const MOST: usize = 200_000;

#[derive(Clone)]
pub struct Document(Retained<PDFDocument>);

/// A page part way through being copied.
pub struct Capture {
    pub index: usize,
    most: usize,
    page: Option<(Retained<PDFPage>, Retained<NSString>, CGAffineTransform)>,
    pub out: Page,
}

/// From the page's own unrotated space to the page as displayed, which is what `layout` sees.
pub fn to_shown(t: CGAffineTransform, r: Rect) -> Rect {
    let at = |x: f64, y: f64| (t.a * x + t.c * y + t.tx, t.b * x + t.d * y + t.ty);
    let (a, b) = (at(r.x0, r.y0), at(r.x1, r.y1));
    Rect { x0: a.0.min(b.0), y0: a.1.min(b.1), x1: a.0.max(b.0), y1: a.1.max(b.1) }
}

/// The way back. A transform that cannot be undone (a broken page box) leaves the rect as it is.
pub fn to_page(t: CGAffineTransform, r: Rect) -> Rect {
    let det = t.a * t.d - t.b * t.c;
    if !det.is_normal() {
        return r;
    }
    let inverse = CGAffineTransform {
        a: t.d / det,
        b: -t.b / det,
        c: -t.c / det,
        d: t.a / det,
        tx: (t.c * t.ty - t.d * t.tx) / det,
        ty: (t.b * t.tx - t.a * t.ty) / det,
    };
    to_shown(inverse, r)
}

pub fn transform(page: &PDFPage) -> CGAffineTransform {
    unsafe { page.transformForBox(PDFDisplayBox::CropBox) }
}

impl Document {
    /// Opens a file, which may still need its password.
    pub fn load(path: &Path) -> Result<Document, String> {
        let name = path.display();
        let mut head = [0; 1024];
        let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).map_err(|e| format!("cannot read {name}: {e}"))?;
        // Readers allow junk before the header, but only a little.
        if !head[..n].windows(5).any(|w| w == b"%PDF-") {
            return Err(format!("{name} is not a PDF"));
        }
        let full = std::fs::canonicalize(path).map_err(|e| format!("cannot read {name}: {e}"))?;
        let full = full.to_str().ok_or_else(|| format!("{name}: the path is not valid text"))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(full));
        let doc = unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &url) };
        doc.map(Document).ok_or_else(|| format!("{name} is damaged and cannot be opened"))
    }

    /// Opens a file for the command line, which has no way to ask for a password.
    pub fn open(path: &Path) -> Result<Document, String> {
        let doc = Document::load(path)?;
        if doc.locked() {
            return Err(format!("{} needs a password", path.display()));
        }
        if doc.pages() == 0 {
            return Err(format!("{} is damaged: it has no pages", path.display()));
        }
        Ok(doc)
    }

    pub fn locked(&self) -> bool {
        unsafe { self.0.isLocked() }
    }

    pub fn unlock(&self, password: &NSString) -> bool {
        unsafe { self.0.unlockWithPassword(password) }
    }

    pub fn raw(&self) -> &PDFDocument {
        &self.0
    }

    pub fn pages(&self) -> usize {
        unsafe { self.0.pageCount() }
    }

    pub fn page(&self, index: usize) -> Option<Retained<PDFPage>> {
        // PDFKit raises for an index past the end.
        if index >= self.pages() {
            return None;
        }
        unsafe { self.0.pageAtIndex(index) }
    }

    /// The file's own list of contents, as far as it can be followed. Lines that point nowhere
    /// are left out; what is under them still counts.
    pub fn outline(&self) -> Vec<Entry> {
        let until = Instant::now() + PATIENCE;
        let mut out = vec![];
        autoreleasepool(|_| {
            let Some(root) = (unsafe { self.0.outlineRoot() }) else { return };
            // Each with its children still to come: the next one, and how many there are.
            let count = |o: &PDFOutline| unsafe { o.numberOfChildren() }.min(OUTLINE);
            let n = count(&root);
            let mut stack = vec![(root, 0, n)];
            let mut seen = 0;
            while let Some(top) = stack.last_mut() {
                if top.1 >= top.2 {
                    stack.pop();
                    continue;
                }
                if seen >= OUTLINE || Instant::now() >= until {
                    break;
                }
                seen += 1;
                let child = unsafe { top.0.childAtIndex(top.1) };
                top.1 += 1;
                let level = (stack.len() - 1) as u8;
                let Some(child) = child else { continue };
                if let Some(entry) = self.entry(&child, level) {
                    out.push(entry);
                }
                if level + 1 < DEEPEST {
                    let n = count(&child);
                    stack.push((child, 0, n));
                }
            }
        });
        out
    }

    fn entry(&self, line: &PDFOutline, level: u8) -> Option<Entry> {
        let label = unsafe { line.label() }?;
        // Only as much as will be shown: a title can be as long as its file.
        let title = if label.length() > 1000 { label.substringToIndex(1000) } else { label }.to_string();
        let to = unsafe { line.destination() }.or_else(|| {
            let action = unsafe { line.action() }?;
            Some(unsafe { action.downcast_ref::<PDFActionGoTo>()?.destination() })
        })?;
        let page = unsafe { to.page() }?;
        let index = unsafe { self.0.indexForPage(&page) };
        if index >= self.pages() {
            return None;
        }
        // "Unspecified" is the largest number there is.
        let p = unsafe { to.point() };
        let y = (p.y.is_finite() && p.y.abs() < 1e6).then(|| {
            let x = if p.x.is_finite() && p.x.abs() < 1e6 { p.x } else { 0.0 };
            to_shown(transform(&page), Rect { x0: x, y0: p.y, x1: x, y1: p.y }).y0
        });
        Some(Entry { title, level, page: index + 1, y })
    }

    /// The page at `index` (0-based). A page PDFKit cannot load comes out empty.
    pub fn capture(&self, index: usize) -> Page {
        self.capture_at_most(index, MOST)
    }

    /// As `capture`, reading no more than `most` characters of the page.
    fn capture_at_most(&self, index: usize, most: usize) -> Page {
        let mut c = self.begin_at_most(index, most);
        c.advance(None);
        c.out
    }

    pub fn begin(&self, index: usize) -> Capture {
        self.begin_at_most(index, MOST)
    }

    fn begin_at_most(&self, index: usize, most: usize) -> Capture {
        let mut out = Page { number: index + 1, width: 0.0, height: 0.0, text: vec![], boxes: vec![], dropped: 0, small: vec![] };
        let page = autoreleasepool(|_| unsafe {
            let page = self.page(index)?;
            let t = transform(&page);
            let crop = page.boundsForBox(PDFDisplayBox::CropBox);
            let (x, y, w, h) = (crop.origin.x, crop.origin.y, crop.size.width, crop.size.height);
            let shown = to_shown(t, Rect { x0: x, y0: y, x1: x + w, y1: y + h });
            (out.width, out.height) = (shown.x1 - shown.x0, shown.y1 - shown.y0);
            let string = page.string()?;
            Some((page, string, t))
        });
        Capture { index, most, page, out }
    }
}

impl Capture {
    /// Copies characters until the page is done (true) or `until` has passed.
    pub fn advance(&mut self, until: Option<Instant>) -> bool {
        let Some((page, string, t)) = &self.page else { return true };
        let out = &mut self.out;
        // A book is hundreds of thousands of calls; drain what they leave behind page by page.
        autoreleasepool(|_| unsafe {
            let end = string.length().min(self.most);
            out.dropped = string.length() - end;
            // One selection per character. `characterBoundsAtIndex` would be quicker, but its indices
            // skip the line breaks the string has (and more), so its boxes slide along the page.
            for i in out.text.len()..end {
                if i % 32 == 0 && until.is_some_and(|u| Instant::now() >= u) {
                    return false;
                }
                let unit = string.characterAtIndex(i);
                out.text.push(unit);
                if matches!(unit, 9 | 10 | 13 | 32) {
                    out.boxes.push(Rect::default());
                    continue;
                }
                let r = autoreleasepool(|_| page.selectionForRange(NSRange::new(i, 1)).map(|s| s.boundsForPage(page)));
                let r = r.map(|r| Rect { x0: r.origin.x, y0: r.origin.y, x1: r.origin.x + r.size.width, y1: r.origin.y + r.size.height });
                out.boxes.push(r.map_or(Rect::default(), |r| to_shown(*t, r)));
            }
            true
        })
    }
}

/// The pages handed over together at most, and the longest one waits for company.
const BATCH: usize = 32;
const HELD: Duration = Duration::from_millis(100);
/// How often a page part way through looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(5);

#[derive(Default)]
struct Shared {
    /// The index of the page wanted first.
    focus: AtomicUsize,
    stop: AtomicBool,
}

/// An open file's pages being copied on a thread of its own, from a second copy of the document
/// which never leaves that thread. Dropping this stops it; it is never waited for.
pub struct Copying(Arc<Shared>);

impl Copying {
    /// Hands `give` every page with its index, a few at a time, those around the focus at once.
    /// `give(None)` if the file cannot be opened there with `count` pages: they are then to be
    /// copied some other way. None if there is no thread to be had.
    pub fn start(path: &Path, count: usize, focus: usize, mut give: impl FnMut(Option<Vec<(usize, Page)>>) + Send + 'static) -> Option<Copying> {
        let shared = Arc::new(Shared { focus: focus.into(), ..Shared::default() });
        let (theirs, path) = (shared.clone(), path.to_path_buf());
        let thread = std::thread::Builder::new().name("copying".into()).spawn(move || {
            user_initiated();
            let last = autoreleasepool(|_| copy(&path, count, &theirs, &mut give));
            if !last.is_empty() {
                give(Some(last));
            }
        });
        thread.is_ok().then_some(Copying(shared))
    }

    pub fn look_at(&self, focus: usize) {
        self.0.focus.store(focus, Ordering::Relaxed);
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

/// Without this a new thread may be left to the slow cores.
fn user_initiated() {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
    }
    // QOS_CLASS_USER_INITIATED. A refusal only means a slower copy.
    unsafe { pthread_set_qos_class_self_np(0x19, 0) };
}

/// Gives back the last pages rather than hand them over: that starts the layout of the whole book,
/// and by then this second document and all it holds should be gone.
fn copy(path: &Path, count: usize, shared: &Shared, give: &mut impl FnMut(Option<Vec<(usize, Page)>>)) -> Vec<(usize, Page)> {
    let stopped = || shared.stop.load(Ordering::Relaxed);
    let wanted = || shared.focus.load(Ordering::Relaxed).min(count.saturating_sub(1));
    let Some(doc) = Document::load(path).ok().filter(|d| !d.locked() && d.pages() == count) else {
        give(None);
        return vec![];
    };
    let mut have = vec![false; count];
    let (mut batch, mut given, mut focus) = (vec![], Instant::now(), wanted());
    while let Some(i) = reader::next_capture(&have, focus) {
        let page = autoreleasepool(|_| {
            let mut c = doc.begin(i);
            while !c.advance(Some(Instant::now() + LOOK)) {
                if stopped() {
                    return None;
                }
                // A slow page does not keep those already here, one of which may now be wanted.
                if !batch.is_empty() && (wanted() != focus || given.elapsed() >= HELD) {
                    give(Some(std::mem::take(&mut batch)));
                    given = Instant::now();
                }
            }
            Some(c.out)
        });
        let Some(page) = page.filter(|_| !stopped()) else { return vec![] };
        have[i] = true;
        batch.push((i, page));
        let now = wanted();
        let turned = std::mem::replace(&mut focus, now) != now;
        // A first layout waits for the pages around the focus.
        let due = turned || reader::window(focus, count).contains(&i) || batch.len() >= BATCH || given.elapsed() >= HELD;
        if due && have.contains(&false) {
            give(Some(std::mem::take(&mut batch)));
            given = Instant::now();
        }
    }
    batch
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// A PDF of `texts.len()` pages, one of them turned and cropped.
    fn made(name: &str, texts: &[&str]) -> PathBuf {
        let n = texts.len();
        let kids: String = (0..n).map(|i| format!("{} 0 R ", 4 + 2 * i)).collect();
        let mut pdf = format!("%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[{kids}]/Count {n}>>endobj\n3 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n");
        for (i, text) in texts.iter().enumerate() {
            let turn = if i == 1 { "/Rotate 90/CropBox[20 30 500 760]" } else { "" };
            let text = format!("BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
            pdf += &format!(
                "{} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]{turn}/Contents {} 0 R/Resources<</Font<</F1 3 0 R>>>>>>endobj\n{} 0 obj<</Length {}>>stream\n{text}\nendstream endobj\n",
                4 + 2 * i, 5 + 2 * i, 5 + 2 * i, text.len()
            );
        }
        pdf += "trailer<</Root 1 0 R>>\n%%EOF\n";
        let path = std::env::temp_dir().join(format!("murmur-reader-{name}-{}.pdf", std::process::id()));
        std::fs::write(&path, pdf).unwrap();
        path
    }

    fn bits(p: &Page) -> (usize, [u64; 2], Vec<u16>, Vec<[u64; 4]>, usize) {
        let boxes = p.boxes.iter().map(|b| [b.x0, b.y0, b.x1, b.y1].map(f64::to_bits)).collect();
        (p.number, [p.width, p.height].map(f64::to_bits), p.text.clone(), boxes, p.dropped)
    }

    /// Every page from a thread of its own is the page copied here in slices, to the bit.
    fn same_apart(path: &Path, focus: usize) {
        let doc = Document::open(path).unwrap();
        let count = doc.pages();
        let (tell, told) = mpsc::channel();
        let copying = Copying::start(path, count, focus, move |pages| tell.send(pages).unwrap());
        let mut apart: Vec<Option<Page>> = (0..count).map(|_| None).collect();
        // The channel closes when the thread is done.
        for (n, (i, p)) in told.iter().flat_map(Option::unwrap).enumerate() {
            assert!(n > 0 || i == focus.min(count - 1), "page {i} came before the one looked at");
            assert!(apart[i].replace(p).is_none(), "page {i} came twice");
        }
        drop(copying);
        for (i, p) in apart.iter().enumerate() {
            let mut c = doc.begin(i);
            // Short slices, as the window takes them; one already over would copy nothing.
            while !c.advance(Some(Instant::now() + Duration::from_millis(1))) {}
            assert_eq!(p.as_ref().map(bits), Some(bits(&c.out)), "page index {i}");
        }
    }

    #[test]
    fn a_page_from_the_copying_thread_is_the_same_page() {
        let long = "Words to be copied one at a time. ".repeat(4);
        let texts: Vec<&str> = (0..40).map(|i| if i == 2 { "" } else { &long }).collect();
        let path = made("apart", &texts);
        same_apart(&path, 30);
        std::fs::remove_file(&path).unwrap();
    }

    /// `MURMUR_READER_SAMPLE=book.pdf cargo test --release -- --ignored`
    #[test]
    #[ignore]
    fn a_sample_copies_the_same_on_the_copying_thread() {
        same_apart(Path::new(&std::env::var("MURMUR_READER_SAMPLE").expect("set MURMUR_READER_SAMPLE to a PDF")), 0);
    }

    #[test]
    fn a_slow_page_does_not_keep_the_one_before_it() {
        // Lines close together: what runs off the page is not read.
        let slow = vec!["Words. ".repeat(12); 700].join(") Tj 0 -0.9 Td (");
        let texts: Vec<&str> = (0..40).map(|i| if i == 30 { slow.as_str() } else { "Words." }).collect();
        let path = made("slow", &texts);
        let (tell, told) = mpsc::channel();
        let _copying = Copying::start(&path, 40, 0, move |pages| tell.send(pages).unwrap());
        let sent: Vec<Vec<usize>> = told.iter().map(|p| p.unwrap().iter().map(|p| p.0).collect()).collect();
        std::fs::remove_file(&path).unwrap();
        let of = |page| sent.iter().position(|s| s.contains(&page)).unwrap();
        assert!(of(29) < of(30), "{sent:?}");
    }

    #[test]
    fn a_file_that_is_not_as_on_screen_is_not_copied_apart() {
        let path = made("other", &["One page."]);
        let (tell, told) = mpsc::channel();
        let _copying = Copying::start(&path, 2, 0, move |pages| tell.send(pages.is_none()).unwrap());
        assert_eq!(told.iter().collect::<Vec<_>>(), [true]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_page_past_the_cap_says_how_much_it_lost() {
        let text = "BT /F1 12 Tf 72 700 Td (A first sentence. A second one.) Tj ET";
        let pdf = format!(
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
             3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n\
             4 0 obj<</Length {}>>stream\n{text}\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n\
             trailer<</Root 1 0 R>>\n%%EOF\n",
            text.len()
        );
        let path = std::env::temp_dir().join(format!("murmur-reader-cap-{}.pdf", std::process::id()));
        std::fs::write(&path, pdf).unwrap();
        let doc = Document::open(&path).unwrap();
        let (whole, cut) = (doc.capture(0), doc.capture_at_most(0, 10));
        std::fs::remove_file(&path).unwrap();
        assert!(whole.text.len() > 25 && whole.dropped == 0);
        assert_eq!((cut.text.len(), cut.boxes.len(), cut.dropped), (10, 10, whole.text.len() - 10));
        assert_eq!(crate::layout::layout(&[cut]).cut, [(1, whole.text.len() - 10)]);
    }
}
