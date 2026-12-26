//! What an imported PDF says about itself, and a picture of its first page. CoreGraphics and ImageIO
//! only, which may be called from any thread, so none of this holds up the window.

use objc2_core_foundation::CGAffineTransform;
use objc2_foundation::{NSRect, NSString};
use std::ffi::{CStr, OsStr, OsString, c_char, c_int, c_void};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The largest a cover is drawn, in pixels: twice the biggest it is shown, for Retina.
pub const WIDEST: f64 = 320.0;
pub const TALLEST: f64 = 440.0;

type Ref = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(alloc: Ref, path: *const u8, len: isize, directory: u8) -> Ref;
    fn CFRelease(object: Ref);
    fn CFNumberCreate(alloc: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFDictionaryCreate(alloc: Ref, keys: *const Ref, values: *const Ref, count: isize, key_calls: Ref, value_calls: Ref) -> Ref;
    static kCFBooleanTrue: Ref;
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPDFDocumentCreateWithURL(url: Ref) -> Ref;
    fn CGPDFDocumentRelease(doc: Ref);
    fn CGPDFDocumentIsEncrypted(doc: Ref) -> bool;
    fn CGPDFDocumentIsUnlocked(doc: Ref) -> bool;
    fn CGPDFDocumentUnlockWithPassword(doc: Ref, password: *const c_char) -> bool;
    fn CGPDFDocumentGetNumberOfPages(doc: Ref) -> usize;
    fn CGPDFDocumentGetPage(doc: Ref, number: usize) -> Ref;
    fn CGPDFDocumentGetInfo(doc: Ref) -> Ref;
    fn CGPDFDictionaryGetString(dict: Ref, key: *const c_char, value: *mut Ref) -> bool;
    fn CGPDFStringCopyTextString(string: Ref) -> *const NSString;
    fn CGPDFPageGetBoxRect(page: Ref, which: c_int) -> NSRect;
    fn CGPDFPageGetRotationAngle(page: Ref) -> c_int;
    fn CGPDFPageGetDrawingTransform(page: Ref, which: c_int, into: NSRect, rotate: c_int, keep: bool) -> CGAffineTransform;
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGColorSpaceRelease(space: Ref);
    fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bits: usize, row: usize, space: Ref, info: u32) -> Ref;
    fn CGBitmapContextCreateImage(context: Ref) -> Ref;
    fn CGContextRelease(context: Ref);
    fn CGContextSetRGBFillColor(context: Ref, r: f64, g: f64, b: f64, a: f64);
    fn CGContextFillRect(context: Ref, rect: NSRect);
    fn CGContextScaleCTM(context: Ref, x: f64, y: f64);
    fn CGContextConcatCTM(context: Ref, t: CGAffineTransform);
    fn CGContextDrawPDFPage(context: Ref, page: Ref);
    fn CGImageRelease(image: Ref);
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithURL(url: Ref, options: Ref) -> Ref;
    fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
    static kCGImageSourceThumbnailMaxPixelSize: Ref;
    static kCGImageSourceCreateThumbnailWithTransform: Ref;
    fn CGImageDestinationCreateWithURL(url: Ref, kind: *const NSString, count: usize, options: Ref) -> Ref;
    fn CGImageDestinationAddImage(to: Ref, image: Ref, properties: Ref);
    fn CGImageDestinationFinalize(to: Ref) -> bool;
}

const CROP_BOX: c_int = 1;
/// kCGImageAlphaNoneSkipLast.
const OPAQUE: u32 = 5;

#[derive(Debug, PartialEq)]
pub struct Info {
    /// 0 if it is locked.
    pub pages: usize,
    pub title: Option<String>,
    pub locked: bool,
}

struct Doc(Ref);

impl Drop for Doc {
    fn drop(&mut self) {
        unsafe { CGPDFDocumentRelease(self.0) }
    }
}

fn url(path: &Path) -> Option<Ref> {
    let bytes = path.as_os_str().as_bytes();
    let url = unsafe { CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, 0) };
    (!url.is_null()).then_some(url)
}

/// The document, and whether it can be read without asking for a password.
fn open(path: &Path) -> Option<(Doc, bool)> {
    let url = url(path)?;
    let doc = unsafe { CGPDFDocumentCreateWithURL(url) };
    unsafe { CFRelease(url) };
    if doc.is_null() {
        return None;
    }
    let doc = Doc(doc);
    let empty: &CStr = c"";
    let open = unsafe { !CGPDFDocumentIsEncrypted(doc.0) || CGPDFDocumentIsUnlocked(doc.0) || CGPDFDocumentUnlockWithPassword(doc.0, empty.as_ptr()) };
    Some((doc, open))
}

/// None if it is damaged or has no pages.
pub fn inspect(path: &Path) -> Option<Info> {
    let (doc, open) = open(path)?;
    if !open {
        return Some(Info { pages: 0, title: None, locked: true });
    }
    let pages = unsafe { CGPDFDocumentGetNumberOfPages(doc.0) };
    if pages == 0 {
        return None;
    }
    let title = objc2::rc::autoreleasepool(|_| unsafe {
        let info = CGPDFDocumentGetInfo(doc.0);
        let mut value: Ref = std::ptr::null();
        if info.is_null() || !CGPDFDictionaryGetString(info, c"Title".as_ptr(), &mut value) {
            return None;
        }
        // A CFString, which is an NSString.
        let text = CGPDFStringCopyTextString(value);
        let title = text.as_ref().filter(|t| t.length() < 2000).map(|t| t.to_string());
        if !text.is_null() {
            CFRelease(text.cast());
        }
        title
    });
    Some(Info { pages, title, locked: false })
}

/// Draws the first page into a PNG at `to`. False for a locked or broken file.
pub fn render(path: &Path, to: &Path) -> bool {
    // An article's cover is its lead picture.
    if path.parent().and_then(Path::extension).is_some_and(|e| e == "article") {
        return picture(path, to);
    }
    let Some((doc, true)) = open(path) else { return false };
    unsafe {
        let page = CGPDFDocumentGetPage(doc.0, 1);
        if page.is_null() {
            return false;
        }
        let r = CGPDFPageGetBoxRect(page, CROP_BOX);
        let turned = CGPDFPageGetRotationAngle(page).rem_euclid(180) == 90;
        let (w, h) = if turned { (r.size.height, r.size.width) } else { (r.size.width, r.size.height) };
        if !(w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0) {
            return false;
        }
        let scale = (WIDEST / w).min(TALLEST / h);
        let (px, py) = ((w * scale).round().clamp(16.0, WIDEST), (h * scale).round().clamp(16.0, TALLEST));
        let space = CGColorSpaceCreateDeviceRGB();
        let context = CGBitmapContextCreate(std::ptr::null_mut(), px as usize, py as usize, 8, 0, space, OPAQUE);
        CGColorSpaceRelease(space);
        if context.is_null() {
            return false;
        }
        CGContextSetRGBFillColor(context, 1.0, 1.0, 1.0, 1.0);
        CGContextFillRect(context, NSRect::new(Default::default(), objc2_foundation::NSSize::new(px, py)));
        // Scaled here: the drawing transform only ever shrinks a page.
        CGContextScaleCTM(context, scale, scale);
        let into = NSRect::new(Default::default(), objc2_foundation::NSSize::new(w, h));
        CGContextConcatCTM(context, CGPDFPageGetDrawingTransform(page, CROP_BOX, into, 0, true));
        CGContextDrawPDFPage(context, page);
        let image = CGBitmapContextCreateImage(context);
        CGContextRelease(context);
        if image.is_null() {
            return false;
        }
        write_png(image, to)
    }
}

/// Written beside, then renamed, so that half a picture is never read. Releases the image.
pub(crate) unsafe fn write_png(image: Ref, to: &Path) -> bool {
    unsafe {
        let temporary = to.with_extension("tmp");
        let done = url(&temporary).is_some_and(|out| {
            let kind = NSString::from_str("public.png");
            let dest = CGImageDestinationCreateWithURL(out, &*kind, 1, std::ptr::null());
            CFRelease(out);
            if dest.is_null() {
                return false;
            }
            CGImageDestinationAddImage(dest, image, std::ptr::null());
            let done = CGImageDestinationFinalize(dest);
            CFRelease(dest);
            done
        });
        CGImageRelease(image);
        done && std::fs::rename(&temporary, to).is_ok()
    }
}

/// A smaller copy of a picture, as a PNG. False for what ImageIO cannot read, an SVG say.
fn picture(path: &Path, to: &Path) -> bool {
    let Some(from) = url(path) else { return false };
    unsafe {
        let source = CGImageSourceCreateWithURL(from, std::ptr::null());
        CFRelease(from);
        if source.is_null() {
            return false;
        }
        let size: i32 = TALLEST as i32;
        let number = CFNumberCreate(std::ptr::null(), 3, (&raw const size).cast());
        let keys = [kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceThumbnailMaxPixelSize, kCGImageSourceCreateThumbnailWithTransform];
        let values = [kCFBooleanTrue, number, kCFBooleanTrue];
        let options = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), values.as_ptr(), 3, (&raw const kCFTypeDictionaryKeyCallBacks).cast(), (&raw const kCFTypeDictionaryValueCallBacks).cast());
        CFRelease(number);
        let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options);
        CFRelease(options);
        CFRelease(source);
        !image.is_null() && write_png(image, to)
    }
}

// ---- In a process of its own ----
//
// A PDF can be made to take for ever, or to bring down whatever reads it. So a file not yet known
// is looked at and drawn by this same program run again, which is killed if it takes too long.

/// The hidden command that does it.
pub const COMMAND: &str = "cover-child";
pub const INSPECT_LIMIT: Duration = Duration::from_secs(5);
pub const RENDER_LIMIT: Duration = Duration::from_secs(8);
/// The most a child may say, and the largest picture it may leave.
const MOST_SAID: u64 = 16 * 1024;
const LARGEST: u64 = 2 << 20;
/// What a child exits with for a file that is no PDF to be read.
const BROKEN: i32 = 3;

#[derive(Debug, PartialEq)]
pub enum Looked {
    Found(Info),
    Broken,
    /// It took too long, or the child failed: nothing is known.
    Unknown,
}

/// Runs `exe` with nothing in its environment and only its output joined to us, for at most
/// `limit`, and always waits for it. None if it did not start, was killed or said too much.
pub fn run(exe: &Path, args: &[&OsStr], limit: Duration, most: u64) -> Option<(i32, Vec<u8>)> {
    let mut child = Command::new(exe).args(args).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    // Read as it is said: a child with much to say would otherwise wait at a full pipe. Past the
    // most, the pipe is shut on it.
    let out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut said = vec![];
        out.take(most + 1).read_to_end(&mut said).map(|_| said)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let said = reader.join().ok()?.ok()?;
    let code = status?.code()?;
    (said.len() as u64 <= most).then_some((code, said))
}

fn parse(said: &[u8]) -> Option<Info> {
    let text = std::str::from_utf8(said).ok()?;
    let (first, title) = text.split_once('\n')?;
    let (pages, locked) = first.split_once(' ')?;
    Some(Info { pages: pages.parse().ok()?, locked: locked == "1", title: (!title.is_empty()).then(|| title.into()) })
}

/// `inspect`, in a child.
pub fn look(exe: &Path, file: &Path) -> Looked {
    match run(exe, &[COMMAND.as_ref(), "inspect".as_ref(), file.as_os_str()], INSPECT_LIMIT, MOST_SAID) {
        Some((0, said)) => parse(&said).map_or(Looked::Unknown, Looked::Found),
        Some((BROKEN, _)) => Looked::Broken,
        _ => Looked::Unknown,
    }
}

/// `render`, in a child. Nothing is left behind unless it is a picture of a sensible size.
pub fn draw(exe: &Path, file: &Path, to: &Path) -> bool {
    let done = run(exe, &[COMMAND.as_ref(), "render".as_ref(), file.as_os_str(), to.as_os_str()], RENDER_LIMIT, MOST_SAID).is_some_and(|r| r.0 == 0);
    let mut head = [0; 8];
    let good = done
        && std::fs::metadata(to).is_ok_and(|m| m.len() <= LARGEST)
        && std::fs::File::open(to).and_then(|mut f| f.read_exact(&mut head)).is_ok()
        && head == *b"\x89PNG\r\n\x1a\n";
    if !good {
        let _ = std::fs::remove_file(to);
        let _ = std::fs::remove_file(to.with_extension("tmp"));
    }
    good
}

/// The child's side. It never touches AppKit, so it has no place in the Dock.
pub fn child(args: &[OsString]) -> i32 {
    #[repr(C)]
    struct Limit {
        now: u64,
        most: u64,
    }
    unsafe extern "C" {
        fn getdtablesize() -> c_int;
        fn close(fd: c_int) -> c_int;
        fn alarm(seconds: u32) -> u32;
        fn setrlimit(what: c_int, limit: *const Limit) -> c_int;
    }
    /// RLIMIT_FSIZE.
    const FILE_SIZE: c_int = 1;
    unsafe {
        // Whatever else was open in the parent is none of this one's business.
        for fd in 3..getdtablesize().min(4096) {
            close(fd);
        }
        // Should the parent go first, the child does not run on.
        alarm(RENDER_LIMIT.as_secs() as u32 + 2);
        setrlimit(FILE_SIZE, &Limit { now: LARGEST, most: LARGEST });
    }
    match args {
        [what, file] if what == "inspect" => match inspect(file.as_ref()) {
            Some(i) => {
                // Not `print!`, which panics when the app has quit and nobody is listening.
                use std::io::Write;
                let said = format!("{} {}\n{}", i.pages, u8::from(i.locked), i.title.unwrap_or_default());
                i32::from(std::io::stdout().write_all(said.as_bytes()).and_then(|()| std::io::stdout().flush()).is_err())
            }
            None => BROKEN,
        },
        // A file's own outline can take PDFKit minutes: see pdf.rs.
        [what, file] if what == "outline" => crate::pdf::say_outline(file.as_ref()),
        [what, file, to] if what == "render" => i32::from(!render(file.as_ref(), to.as_ref())),
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::{pdf, scratch};

    #[test]
    fn a_child_is_held_to_its_time_and_its_words() {
        let run = |exe: &str, args: &[&str], ms| run(exe.as_ref(), &args.iter().map(OsStr::new).collect::<Vec<_>>(), Duration::from_millis(ms), MOST_SAID);
        assert_eq!(run("/bin/echo", &["hi"], 5000), Some((0, b"hi\n".to_vec())));
        let start = Instant::now();
        assert_eq!(run("/bin/sleep", &["30"], 200), None);
        assert!(start.elapsed() < Duration::from_secs(5));
        // Says without end: stopped, not stored.
        assert_eq!(run("/usr/bin/yes", &[], 300), None);
        assert_eq!(run("/nonexistent", &[], 100), None);
        // Nothing of ours in its environment.
        assert_eq!(run("/usr/bin/env", &[], 5000), Some((0, vec![])));
        assert_eq!(look("/usr/bin/false".as_ref(), "x".as_ref()), Looked::Unknown);
        let dir = scratch("draw");
        let out = dir.join("a.png");
        std::fs::write(&out, "not a picture").unwrap();
        assert!(!draw("/usr/bin/true".as_ref(), "x".as_ref(), &out) && !out.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_child_says_is_read_back() {
        assert_eq!(parse(b"12 0\nA\nTitle"), Some(Info { pages: 12, locked: false, title: Some("A\nTitle".into()) }));
        assert_eq!(parse(b"0 1\n"), Some(Info { pages: 0, locked: true, title: None }));
        assert_eq!((parse(b""), parse(b"x 0\n")), (None, None));
    }

    #[test]
    fn reads_title_and_pages_and_draws_a_capped_cover() {
        let dir = scratch("cover");
        let path = dir.join("a.pdf");
        std::fs::write(&path, pdf("An Invented Title", "words")).unwrap();
        assert_eq!(inspect(&path), Some(Info { pages: 1, title: Some("An Invented Title".into()), locked: false }));
        let out = dir.join("a.png");
        assert!(render(&path, &out));
        let png = std::fs::read(&out).unwrap();
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert!(side(16) <= WIDEST as u32 && side(20) <= TALLEST as u32 && side(16) > 300);
        std::fs::write(&path, b"%PDF-1.4\nnothing else").unwrap();
        assert_eq!(inspect(&path), None);
        assert!(!render(&path, &out));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
