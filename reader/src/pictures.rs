//! Where a PDF page paints its pictures and its boxes of strong colour, found by reading its content
//! stream, so that dark pages can leave those as they are. The file is not trusted: the walk is held
//! to limits, past which only what it has found so far is known.
//!
//! Left as it is: a picture painted through a tiling pattern is not looked for, and is mapped with
//! the page; a picture with transparent parts keeps its whole box, the page's white showing through.

use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::{CStr, c_char, c_void};
use std::time::{Duration, Instant};

/// A side shorter than this, in points, is a rule, a bullet or a symbol set as a picture: ink.
pub const SMALLEST: f64 = 24.0;
/// Pictures covering more of a page than this, where the page looks like paper, are a scan of it,
/// and the page is mapped as a whole.
pub const SCAN_SHARE: f64 = 0.7;
/// How deep forms may draw forms, and how much a page may make us do.
/// A box filled in a strong colour is left alone from this height and width: about a line of text.
pub const LINE: f64 = 8.0;
/// The chroma, of 1, from which a fill counts as strong: half way up darkpage's scale of strength.
pub const STRONG_FILL: f64 = (crate::darkpage::STRONG.0 + crate::darkpage::STRONG.1) as f64 / 2.0;
/// Images this close, in points, are one picture cut into pieces.
const TOUCH: f64 = 1.0;
/// A page is paper if this much of it is light and weakly coloured.
const PAPER_SHARE: f64 = 0.7;
const PAPER_LUMA: u32 = 150;
const PAPER_CHROMA: u8 = 80;
const MOST_BOXES: usize = 2000;
/// A box of strong colour that would stand out less than this from dark paper (navy, maroon) is
/// mapped, and so lifted, unless it covers this much of the page: a slide keeps its ground.
const SEEN: f64 = 3.0;
const GROUND_SHARE: f64 = 0.25;
/// Weak paint over this much of a box hides it.
const HIDDEN: f64 = 0.5;
const MOST_SAVED: usize = 10_000;
const DEEPEST: usize = 8;
const MOST_OPERATORS: usize = 2_000_000;
const MOST_FORMS: usize = 500;
const MOST_PICTURES: usize = 1000;
const PATIENCE: Duration = Duration::from_millis(100);

type Ref = *const c_void;
type Callback = extern "C" fn(Ref, *mut c_void);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPDFPageGetDictionary(page: Ref) -> Ref;
    fn CGPDFContentStreamCreateWithPage(page: Ref) -> Ref;
    fn CGPDFContentStreamCreateWithStream(stream: Ref, resources: Ref, parent: Ref) -> Ref;
    fn CGPDFContentStreamRelease(content: Ref);
    fn CGPDFContentStreamGetResource(content: Ref, category: *const c_char, name: *const c_char) -> Ref;
    fn CGPDFOperatorTableCreate() -> Ref;
    fn CGPDFOperatorTableSetCallback(table: Ref, name: *const c_char, callback: Callback);
    fn CGPDFOperatorTableRelease(table: Ref);
    fn CGPDFScannerCreate(content: Ref, table: Ref, info: *mut c_void) -> Ref;
    fn CGPDFScannerScan(scanner: Ref) -> bool;
    fn CGPDFScannerStop(scanner: Ref);
    fn CGPDFScannerRelease(scanner: Ref);
    fn CGPDFScannerPopNumber(scanner: Ref, value: *mut f64) -> bool;
    fn CGPDFScannerPopName(scanner: Ref, value: *mut *const c_char) -> bool;
    fn CGPDFScannerPopStream(scanner: Ref, value: *mut Ref) -> bool;
    fn CGPDFObjectGetValue(object: Ref, kind: i32, value: *mut Ref) -> bool;
    fn CGPDFStreamGetDictionary(stream: Ref) -> Ref;
    fn CGPDFDictionaryGetName(dict: Ref, key: *const c_char, value: *mut *const c_char) -> bool;
    fn CGPDFDictionaryGetBoolean(dict: Ref, key: *const c_char, value: *mut u8) -> bool;
    fn CGPDFDictionaryGetArray(dict: Ref, key: *const c_char, value: *mut Ref) -> bool;
    fn CGPDFDictionaryGetDictionary(dict: Ref, key: *const c_char, value: *mut Ref) -> bool;
    fn CGPDFArrayGetCount(array: Ref) -> usize;
    fn CGPDFArrayGetNumber(array: Ref, index: usize, value: *mut f64) -> bool;
    fn CGPDFArrayGetName(array: Ref, index: usize, value: *mut *const c_char) -> bool;
    fn CGPDFArrayGetStream(array: Ref, index: usize, value: *mut Ref) -> bool;
    fn CGPDFDictionaryGetInteger(dict: Ref, key: *const c_char, value: *mut std::ffi::c_long) -> bool;
}

const ARRAY: i32 = 7;
const STREAM: i32 = 9;

/// a b c d e f, as PDF writes them.
type Matrix = [f64; 6];
const SAME: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `first`, then `then`.
fn times(first: Matrix, then: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = first;
    let [g, h, i, j, k, l] = then;
    [a * g + b * i, a * h + b * j, c * g + d * i, c * h + d * j, e * g + f * i + k, e * h + f * j + l]
}

/// x0, y0, x1, y1.
type Bounds = [f64; 4];
const EVERYWHERE: Bounds = [-1e9, -1e9, 1e9, 1e9];
const NOWHERE: Bounds = [1e9, 1e9, -1e9, -1e9];

fn with(b: Bounds, m: Matrix, x: f64, y: f64) -> Bounds {
    let (x, y) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
}

fn around(m: Matrix, [x0, y0, x1, y1]: Bounds) -> Bounds {
    [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].into_iter().fold(NOWHERE, |b, (x, y)| with(b, m, x, y))
}

fn both(a: Bounds, b: Bounds) -> Bounds {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn area(b: Bounds) -> f64 {
    (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0)
}

/// An image as painted: the box it covers, as far as the clip lets it show, and its shorter side.
#[derive(Clone, Copy, Debug)]
pub struct Painted {
    shows: Bounds,
    side: f64,
}

/// What a page paints that may be left alone.
#[derive(Default)]
pub struct Found {
    images: Vec<Painted>,
    /// Boxes filled in a strong colour, and the colour.
    boxes: Vec<(Bounds, [f64; 3])>,
}

/// The area covered by any of the boxes.
fn union(boxes: &[Bounds]) -> f64 {
    let mut xs: Vec<f64> = boxes.iter().flat_map(|b| [b[0], b[2]]).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    let mut by_height: Vec<&Bounds> = boxes.iter().collect();
    by_height.sort_by(|a, b| a[1].total_cmp(&b[1]));
    xs.windows(2).map(|x| {
        let (mut top, mut tall) = (f64::MIN, 0.0);
        for b in by_height.iter().filter(|b| b[0] <= x[0] && b[2] >= x[1]) {
            tall += (b[3] - b[1].max(top)).max(0.0);
            top = top.max(b[3]);
        }
        tall * (x[1] - x[0])
    }).sum()
}

/// Boxes that touch or overlap, made into one around them.
fn merged(mut boxes: Vec<Bounds>) -> Vec<Bounds> {
    let near = |a: &Bounds, b: &Bounds| a[0] <= b[2] + TOUCH && b[0] <= a[2] + TOUCH && a[1] <= b[3] + TOUCH && b[1] <= a[3] + TOUCH;
    let mut out: Vec<Bounds> = vec![];
    // From the bottom, so that strips join in one pass.
    boxes.sort_by(|a, b| a[1].total_cmp(&b[1]));
    for mut b in boxes {
        while let Some(i) = out.iter().position(|o| near(o, &b)) {
            let o = out.swap_remove(i);
            b = [b[0].min(o[0]), b[1].min(o[1]), b[2].max(o[2]), b[3].max(o[3])];
        }
        out.push(b);
    }
    out
}

/// Whether a small picture of a page, in pixels of any channel order, looks like paper with words on
/// it, however yellowed: a scan, then, and not a picture that fills the page.
pub fn paper(pixels: &[[u8; 3]]) -> bool {
    let pale = |p: &&[u8; 3]| {
        let luma = (u32::from(p[0]) + 2 * u32::from(p[1]) + u32::from(p[2])) / 4;
        let chroma = p.iter().max().unwrap_or(&0) - p.iter().min().unwrap_or(&0);
        luma > PAPER_LUMA && chroma < PAPER_CHROMA
    };
    pixels.iter().filter(pale).count() as f64 >= PAPER_SHARE * pixels.len() as f64
}

/// The boxes of a page that keep their own colours. `is_paper` is asked only of a page that is
/// mostly pictures.
pub fn kept(found: &Found, page: NSRect, is_paper: impl FnOnce() -> bool) -> Vec<NSRect> {
    let page = [page.origin.x, page.origin.y, page.origin.x + page.size.width, page.origin.y + page.size.height];
    let shown: Vec<(Bounds, f64)> = found.images.iter().map(|p| (both(p.shows, page), p.side)).filter(|p| area(p.0) > 0.0).collect();
    let all: Vec<Bounds> = shown.iter().map(|p| p.0).collect();
    let scan = union(&all) > SCAN_SHARE * area(page) && is_paper();
    let mut keep: Vec<Bounds> = vec![];
    if !scan {
        // A piece that is large enough stays so whatever its shape; small ones only together.
        keep = merged(all).into_iter().filter(|b| (b[2] - b[0]).min(b[3] - b[1]) >= SMALLEST).collect();
        keep.retain(|b| shown.iter().any(|p| area(both(p.0, *b)) > 0.0));
    }
    // A box of colour is kept however large: a slide, say.
    let paper = crate::theme::rgb(crate::theme::DARK.paper).map(|v| f64::from(v) / 255.0);
    keep.extend(found.boxes.iter().map(|&(b, c)| (both(b, page), c)).filter(|&(b, c)| area(b) > 0.0 && (area(b) >= GROUND_SHARE * area(page) || contrast(c, paper) >= SEEN)).map(|(b, _)| b));
    keep.iter().map(|b| NSRect::new(NSPoint::new(b[0], b[1]), NSSize::new(b[2] - b[0], b[3] - b[1]))).collect()
}

/// As WCAG measures it, of sRGB.
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let light = |c: [f64; 3]| {
        let [r, g, b] = c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    light(a).max(light(b)) / light(a).min(light(b))
}

#[derive(Clone, Copy)]
struct Graphics {
    matrix: Matrix,
    clip: Bounds,
    /// The fill colour's components, 0 for a space not followed, and the colour, where known.
    parts: usize,
    fill: Option<[f64; 3]>,
}

struct Walk {
    table: Ref,
    now: Graphics,
    saved: Vec<Graphics>,
    /// The box of the path being built, and whether it is to clip.
    path: Bounds,
    clips: bool,
    /// The path's upright rectangles.
    rects: Vec<Bounds>,
    /// How many states were saved before this stream began: its Q cannot reach past them.
    floor: usize,
    /// The content stream being read and the resources it names things in.
    content: Ref,
    resources: Ref,
    depth: usize,
    operators: usize,
    forms: usize,
    until: Instant,
    found: Found,
    /// A limit was reached: the walk stops with what it has.
    spent: bool,
}

/// The walk, unless it has gone on long enough.
fn walk<'a>(scanner: Ref, info: *mut c_void) -> Option<&'a mut Walk> {
    let w = unsafe { &mut *info.cast::<Walk>() };
    w.operators += 1;
    if w.operators > MOST_OPERATORS || w.found.images.len() >= MOST_PICTURES || (w.operators % 64 == 0 && Instant::now() >= w.until) {
        w.spent = true;
    }
    if w.spent {
        unsafe { CGPDFScannerStop(scanner) };
        return None;
    }
    Some(w)
}

/// The operator's numbers, in the order written.
fn numbers<const N: usize>(scanner: Ref) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    for v in out.iter_mut().rev() {
        if !unsafe { CGPDFScannerPopNumber(scanner, v) } || !v.is_finite() {
            return None;
        }
    }
    Some(out)
}

extern "C" fn save(s: Ref, info: *mut c_void) {
    if let Some(w) = walk(s, info) {
        if w.saved.len() < MOST_SAVED {
            w.saved.push(w.now);
        } else {
            // Past here a Q would restore the wrong state.
            w.spent = true;
        }
    }
}

extern "C" fn restore(s: Ref, info: *mut c_void) {
    if let Some(w) = walk(s, info) {
        if w.saved.len() > w.floor {
            w.now = w.saved.pop().unwrap_or(w.now);
        }
    }
}

extern "C" fn concat(s: Ref, info: *mut c_void) {
    if let (Some(w), Some(m)) = (walk(s, info), numbers::<6>(s)) {
        w.now.matrix = times(m, w.now.matrix);
    }
}

fn point(w: &mut Walk, x: f64, y: f64) {
    w.path = with(w.path, w.now.matrix, x, y);
}

/// m and l.
extern "C" fn one(s: Ref, info: *mut c_void) {
    if let (Some(w), Some([x, y])) = (walk(s, info), numbers(s)) {
        point(w, x, y);
    }
}

/// v and y.
extern "C" fn two(s: Ref, info: *mut c_void) {
    if let (Some(w), Some([a, b, c, d])) = (walk(s, info), numbers(s)) {
        point(w, a, b);
        point(w, c, d);
    }
}

extern "C" fn curve(s: Ref, info: *mut c_void) {
    if let (Some(w), Some([a, b, c, d, e, f])) = (walk(s, info), numbers(s)) {
        point(w, a, b);
        point(w, c, d);
        point(w, e, f);
    }
}

extern "C" fn rectangle(s: Ref, info: *mut c_void) {
    if let (Some(walk), Some([x, y, w, h])) = (walk(s, info), numbers(s)) {
        point(walk, x, y);
        point(walk, x + w, y);
        point(walk, x, y + h);
        point(walk, x + w, y + h);
        // Turned by anything but quarters, it is no upright box.
        let [a, b, c, d, ..] = walk.now.matrix;
        let upright = (b.abs() < 1e-6 && c.abs() < 1e-6) || (a.abs() < 1e-6 && d.abs() < 1e-6);
        if upright && walk.rects.len() < MOST_BOXES {
            walk.rects.push(around(walk.now.matrix, [x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)]));
        }
    }
}

extern "C" fn clip(s: Ref, info: *mut c_void) {
    if let Some(w) = walk(s, info) {
        w.clips = true;
    }
}

/// Every operator that ends a path.
extern "C" fn ends(s: Ref, info: *mut c_void) {
    if let Some(w) = walk(s, info) {
        if w.clips && w.path != NOWHERE {
            w.now.clip = both(w.now.clip, w.path);
        }
        (w.path, w.clips) = (NOWHERE, false);
        w.rects.clear();
    }
}

/// Every operator that fills what it ends.
extern "C" fn fills(s: Ref, info: *mut c_void) {
    if let Some(w) = walk(s, info) {
        if let Some(c) = w.now.fill {
            for &r in &w.rects {
                let shows = both(r, w.now.clip);
                if !strong(c) {
                    w.found.boxes.retain(|&(b, _)| area(both(shows, b)) < HIDDEN * area(b));
                } else if (shows[2] - shows[0]).min(shows[3] - shows[1]) >= LINE && w.found.boxes.len() < MOST_BOXES {
                    w.found.boxes.push((shows, c));
                }
            }
        }
    }
    ends(s, info);
}

/// The colour of a fill of these components: 1 grey, 3 red green blue, 4 the inks of print.
fn shade(c: &[f64]) -> Option<[f64; 3]> {
    match *c {
        [v] => Some([v; 3]),
        [r, g, b] => Some([r, g, b]),
        [c, m, y, k] => Some([c, m, y].map(|v| (1.0 - v) * (1.0 - k))),
        _ => None,
    }
}

fn strong(rgb: [f64; 3]) -> bool {
    rgb.iter().fold(0.0, |m: f64, &v| m.max(v)) - rgb.iter().fold(1.0, |m: f64, &v| m.min(v)) >= STRONG_FILL
}

fn set_fill(w: &mut Walk, parts: usize, c: &[f64]) {
    (w.now.parts, w.now.fill) = (parts, shade(c));
}

extern "C" fn grey(s: Ref, info: *mut c_void) {
    if let (Some(w), Some(c)) = (walk(s, info), numbers::<1>(s)) {
        set_fill(w, 1, &c);
    }
}

extern "C" fn rgb(s: Ref, info: *mut c_void) {
    if let (Some(w), Some(c)) = (walk(s, info), numbers::<3>(s)) {
        set_fill(w, 3, &c);
    }
}

extern "C" fn cmyk(s: Ref, info: *mut c_void) {
    if let (Some(w), Some(c)) = (walk(s, info), numbers::<4>(s)) {
        set_fill(w, 4, &c);
    }
}

/// sc and scn, in whatever space cs chose.
extern "C" fn colour(s: Ref, info: *mut c_void) {
    let Some(w) = walk(s, info) else { return };
    let parts = w.now.parts;
    let mut c = [0.0; 4];
    let whole = c[..parts].iter_mut().rev().all(|v| unsafe { CGPDFScannerPopNumber(s, v) });
    set_fill(w, parts, if whole { &c[..parts] } else { &[] });
}

/// cs. Only device and ICC spaces are followed.
extern "C" fn space(s: Ref, info: *mut c_void) {
    let Some(w) = walk(s, info) else { return };
    let mut name = std::ptr::null();
    if !unsafe { CGPDFScannerPopName(s, &mut name) } {
        return;
    }
    let parts = match unsafe { CStr::from_ptr(name) }.to_bytes() {
        b"DeviceGray" => 1,
        b"DeviceRGB" => 3,
        b"DeviceCMYK" => 4,
        _ => icc_parts(unsafe { CGPDFContentStreamGetResource(w.content, c"ColorSpace".as_ptr(), name) }),
    };
    set_fill(w, parts, &[]);
}

/// The components of an [/ICCBased stream] space, 0 for any other.
fn icc_parts(object: Ref) -> usize {
    let (mut array, mut kind, mut stream, mut n) = (std::ptr::null(), std::ptr::null(), std::ptr::null(), 0);
    if object.is_null() || !unsafe { CGPDFObjectGetValue(object, ARRAY, &mut array) && CGPDFArrayGetName(array, 0, &mut kind) } {
        return 0;
    }
    if unsafe { CStr::from_ptr(kind) }.to_bytes() != b"ICCBased" || !unsafe { CGPDFArrayGetStream(array, 1, &mut stream) } {
        return 0;
    }
    let dict = unsafe { CGPDFStreamGetDictionary(stream) };
    if dict.is_null() || !unsafe { CGPDFDictionaryGetInteger(dict, c"N".as_ptr(), &mut n) } {
        return 0;
    }
    usize::try_from(n).ok().filter(|n| [1, 3, 4].contains(n)).unwrap_or(0)
}

fn is_mask(dict: Ref) -> bool {
    let mut yes = 0;
    unsafe { CGPDFDictionaryGetBoolean(dict, c"ImageMask".as_ptr(), &mut yes) && yes != 0 || CGPDFDictionaryGetBoolean(dict, c"IM".as_ptr(), &mut yes) && yes != 0 }
}

/// An image fills the unit square of the matrix in force. A stencil is ink, not a picture.
fn paint(w: &mut Walk, dict: Ref) {
    if dict.is_null() || is_mask(dict) {
        return;
    }
    let m = w.now.matrix;
    w.found.images.push(Painted { shows: both(around(m, [0.0, 0.0, 1.0, 1.0]), w.now.clip), side: m[0].hypot(m[1]).min(m[2].hypot(m[3])) });
}

/// An inline image comes with EI.
extern "C" fn inline(s: Ref, info: *mut c_void) {
    let Some(w) = walk(s, info) else { return };
    let mut stream = std::ptr::null();
    if unsafe { CGPDFScannerPopStream(s, &mut stream) } && !stream.is_null() {
        paint(w, unsafe { CGPDFStreamGetDictionary(stream) });
    }
}

fn array<const N: usize>(dict: Ref, key: &CStr) -> Option<[f64; N]> {
    let mut a = std::ptr::null();
    if !unsafe { CGPDFDictionaryGetArray(dict, key.as_ptr(), &mut a) } || unsafe { CGPDFArrayGetCount(a) } != N {
        return None;
    }
    let mut out = [0.0; N];
    for (i, v) in out.iter_mut().enumerate() {
        if !unsafe { CGPDFArrayGetNumber(a, i, v) } || !v.is_finite() {
            return None;
        }
    }
    Some(out)
}

extern "C" fn draw(s: Ref, info: *mut c_void) {
    let Some(w) = walk(s, info) else { return };
    let mut name = std::ptr::null();
    if !unsafe { CGPDFScannerPopName(s, &mut name) } {
        return;
    }
    let object = unsafe { CGPDFContentStreamGetResource(w.content, c"XObject".as_ptr(), name) };
    let mut stream = std::ptr::null();
    if object.is_null() || !unsafe { CGPDFObjectGetValue(object, STREAM, &mut stream) } {
        return;
    }
    let dict = unsafe { CGPDFStreamGetDictionary(stream) };
    let mut kind = std::ptr::null();
    if dict.is_null() || !unsafe { CGPDFDictionaryGetName(dict, c"Subtype".as_ptr(), &mut kind) } {
        return;
    }
    match unsafe { CStr::from_ptr(kind) }.to_bytes() {
        b"Image" => paint(w, dict),
        b"Form" => form(w, stream, dict),
        _ => {}
    }
}

fn form(w: &mut Walk, stream: Ref, dict: Ref) {
    w.forms += 1;
    // A form that draws itself ends here.
    if w.depth >= DEEPEST || w.forms > MOST_FORMS || Instant::now() >= w.until {
        w.spent = true;
        return;
    }
    let mut resources = std::ptr::null();
    if !unsafe { CGPDFDictionaryGetDictionary(dict, c"Resources".as_ptr(), &mut resources) } {
        resources = w.resources;
    }
    if resources.is_null() {
        return;
    }
    let content = unsafe { CGPDFContentStreamCreateWithStream(stream, resources, w.content) };
    if content.is_null() {
        return;
    }
    let outer = (w.now, w.saved.len(), w.path, w.clips, w.content, w.resources, w.floor);
    let rects = std::mem::take(&mut w.rects);
    w.floor = outer.1;
    w.now.matrix = times(array(dict, c"Matrix").unwrap_or(SAME), w.now.matrix);
    if let Some(b) = array(dict, c"BBox") {
        w.now.clip = both(w.now.clip, around(w.now.matrix, b));
    }
    (w.path, w.clips, w.content, w.resources, w.depth) = (NOWHERE, false, content, resources, w.depth + 1);
    scan(w);
    w.depth -= 1;
    w.saved.truncate(outer.1);
    (w.now, w.path, w.clips, w.content, w.resources, w.floor, w.rects) = (outer.0, outer.2, outer.3, outer.4, outer.5, outer.6, rects);
    unsafe { CGPDFContentStreamRelease(content) };
}

fn scan(w: &mut Walk) {
    let (content, table) = (w.content, w.table);
    let scanner = unsafe { CGPDFScannerCreate(content, table, std::ptr::from_mut(w).cast()) };
    if !scanner.is_null() {
        unsafe {
            CGPDFScannerScan(scanner);
            CGPDFScannerRelease(scanner);
        }
    }
}

/// The resources a page names things in, which it may have from the tree above it.
fn page_resources(page: Ref) -> Ref {
    let mut node = unsafe { CGPDFPageGetDictionary(page) };
    for _ in 0..DEEPEST {
        let (mut found, mut parent) = (std::ptr::null(), std::ptr::null());
        if node.is_null() {
            break;
        }
        if unsafe { CGPDFDictionaryGetDictionary(node, c"Resources".as_ptr(), &mut found) } {
            return found;
        }
        if !unsafe { CGPDFDictionaryGetDictionary(node, c"Parent".as_ptr(), &mut parent) } {
            break;
        }
        node = parent;
    }
    std::ptr::null()
}

/// The images and boxes of strong colour a `CGPDFPageRef` paints, in the page's own coordinates.
pub fn painted(page: *const c_void) -> Found {
    if page.is_null() {
        return Found::default();
    }
    let content = unsafe { CGPDFContentStreamCreateWithPage(page) };
    if content.is_null() {
        return Found::default();
    }
    let table = unsafe { CGPDFOperatorTableCreate() };
    let operators: [(&CStr, Callback); 29] = [
        (c"q", save), (c"Q", restore), (c"cm", concat), (c"Do", draw), (c"EI", inline),
        (c"m", one), (c"l", one), (c"v", two), (c"y", two), (c"c", curve), (c"re", rectangle),
        (c"W", clip), (c"W*", clip), (c"n", ends), (c"S", ends), (c"s", ends),
        (c"f", fills), (c"F", fills), (c"f*", fills), (c"B", fills), (c"B*", fills), (c"b", fills),
        (c"g", grey), (c"rg", rgb), (c"k", cmyk), (c"cs", space), (c"sc", colour), (c"scn", colour), (c"b*", fills),
    ];
    for (name, callback) in operators {
        unsafe { CGPDFOperatorTableSetCallback(table, name.as_ptr(), callback) };
    }
    // A fill starts black, in grey.
    let now = Graphics { matrix: SAME, clip: EVERYWHERE, parts: 1, fill: Some([0.0; 3]) };
    let mut w = Walk { table, now, saved: vec![], path: NOWHERE, clips: false, rects: vec![], floor: 0, content, resources: page_resources(page), depth: 0, operators: 0, forms: 0, until: Instant::now() + PATIENCE, found: Found::default(), spent: false };
    scan(&mut w);
    unsafe {
        CGPDFOperatorTableRelease(table);
        CGPDFContentStreamRelease(content);
    }
    w.found
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::msg_send;

    fn page() -> NSRect {
        NSRect::new(NSPoint::ZERO, NSSize::new(600.0, 800.0))
    }

    fn image(x: f64, y: f64, w: f64, h: f64) -> Painted {
        Painted { shows: [x, y, x + w, y + h], side: w.min(h) }
    }

    fn images(images: &[Painted], is_paper: bool) -> Vec<NSRect> {
        kept(&Found { images: images.to_vec(), boxes: vec![] }, page(), || is_paper)
    }

    #[test]
    fn small_images_are_ink_and_a_scan_is_mapped_whole() {
        assert_eq!(images(&[image(10.0, 10.0, 100.0, 50.0), image(0.0, 200.0, 400.0, 2.0), image(300.0, 300.0, 10.0, 10.0)], true).len(), 1);
        assert!(images(&[image(0.0, 0.0, 600.0, 800.0)], true).is_empty());
        // A picture over the whole page that is not paper keeps its colours.
        assert_eq!(images(&[image(0.0, 0.0, 600.0, 800.0)], false).len(), 1);
        // In strips too.
        assert!(images(&[image(0.0, 0.0, 600.0, 400.0), image(0.0, 400.0, 600.0, 300.0)], true).is_empty());
        // Only what is on the page.
        assert_eq!(images(&[image(-100.0, -100.0, 200.0, 200.0)], true)[0].size.width, 100.0);
    }

    #[test]
    fn thin_strips_are_one_picture_and_overlap_counts_once() {
        let strips: Vec<Painted> = (0..14).map(|i| image(100.0, 100.0 + 20.0 * f64::from(i), 400.0, 20.0)).collect();
        let got = images(&strips, true);
        assert_eq!((got.len(), got[0].size.height), (1, 280.0));
        // 40% of the page drawn twice is still 40%: no scan.
        assert_eq!(images(&[image(0.0, 0.0, 600.0, 320.0), image(0.0, 0.0, 600.0, 320.0)], true).len(), 1);
        assert_eq!(union(&[[0.0, 0.0, 2.0, 2.0], [1.0, 1.0, 3.0, 3.0]]), 7.0);
    }

    #[test]
    fn paper_is_light_and_weakly_coloured() {
        let page = |ground: [u8; 3], words: [u8; 3]| {
            let mut p = vec![ground; 90];
            p.extend([words; 10]);
            paper(&p)
        };
        // White, and yellowed with age.
        assert!(page([255; 3], [0; 3]) && page([225, 205, 165], [60, 50, 40]));
        // A night photograph, and a bright cover.
        assert!(!page([30, 35, 50], [255; 3]) && !page([240, 200, 30], [0; 3]));
    }

    /// A one-page file from its page's content and the objects it names, from number 5 on.
    pub fn file(content: &str, xobjects: &str, more: &[String]) -> Vec<u8> {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /XObject << {xobjects} >> >> >>"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R >>".into(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        objects.extend_from_slice(more);
        let mut out = String::from("%PDF-1.7\n");
        let mut at = vec![];
        for (n, o) in objects.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj\n{o}\nendobj\n", n + 1);
        }
        let xref = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1);
        for a in &at {
            out += &format!("{a:010} 00000 n \n");
        }
        out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", at.len() + 1);
        out.into_bytes()
    }

    fn found(name: &str, bytes: &[u8]) -> Vec<NSRect> {
        let dir = crate::library::tests::scratch(name);
        let path = dir.join("a.pdf");
        std::fs::write(&path, bytes).unwrap();
        let doc = crate::pdf::Document::open(&path).unwrap();
        let p = doc.page(0).unwrap();
        let raw: *const crate::darkpage::PdfPageRef = unsafe { msg_send![&*p, pageRef] };
        let out = kept(&painted(raw.cast()), page(), || true);
        std::fs::remove_dir_all(dir).unwrap();
        out
    }

    fn image_object(extra: &str) -> String {
        format!("<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {extra} /Length 1 >>\nstream\nx\nendstream")
    }

    fn form_object(extra: &str, content: &str) -> String {
        format!("<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] {extra} /Length {} >>\nstream\n{content}\nendstream", content.len())
    }

    fn rect(r: &NSRect) -> [f64; 4] {
        [r.origin.x, r.origin.y, r.size.width, r.size.height]
    }

    #[test]
    fn finds_images_through_forms_clips_and_inline_data_but_not_masks() {
        let content = "q 200 0 0 100 50 60 cm /Im Do Q /Fm Do q 100 0 0 100 10 500 cm /Ma Do Q \
            q 300 400 50 50 re W n 100 0 0 100 300 400 cm /Im Do Q q 40 0 0 40 400 700 cm BI /W 1 /H 1 /CS /G /BPC 8 ID x EI Q";
        let more = [image_object(""), form_object("/Matrix [1 0 0 1 100 200]", "q 100 0 0 100 0 0 cm /Im Do Q"), image_object("/ImageMask true")];
        let got = found("pictures", &file(content, "/Im 5 0 R /Fm 6 0 R /Ma 7 0 R", &more));
        assert_eq!(got.iter().map(rect).collect::<Vec<_>>(), [[50.0, 60.0, 200.0, 100.0], [100.0, 200.0, 100.0, 100.0], [300.0, 400.0, 50.0, 50.0], [400.0, 700.0, 40.0, 40.0]]);
    }

    #[test]
    fn a_forms_stray_q_reaches_no_state_of_the_page() {
        let more = [image_object(""), form_object("", "Q Q Q")];
        let content = "q 1 0 0 1 100 100 cm q 1 0 0 1 0 100 cm /Fm Do Q q 100 0 0 100 0 200 cm /Im Do Q Q";
        let got = found("formq", &file(content, "/Im 5 0 R /Fm 6 0 R", &more));
        assert_eq!(got.iter().map(rect).collect::<Vec<_>>(), [[100.0, 300.0, 100.0, 100.0]]);
    }

    #[test]
    fn boxes_of_strong_colour_are_kept_and_pale_grey_and_thin_ones_are_not() {
        let content = "1 1 0 rg 10 10 100 20 re f 0.8 0.87 1 rg 10 50 100 20 re f 0.5 g 10 90 100 20 re f \
            0 0 1 rg 10 130 100 2 re f 10 150 100 20 re S /DeviceCMYK cs 0 1 1 0 scn 10 200 100 20 re B \
            q 0 g Q 10 240 100 20 re f* /DeviceRGB cs 10 280 100 20 re f 1 0 0 rg 0 0 600 800 re f";
        let got = found("boxes", &file(content, "", &[]));
        assert_eq!(got.iter().map(|r| r.origin.y).collect::<Vec<_>>(), [10.0, 200.0, 240.0, 0.0]);
    }

    #[test]
    fn a_dark_box_is_lifted_unless_it_is_the_ground() {
        // Navy, maroon and pure blue bars; then a yellow one.
        let bars = "0 0 0.5 rg 10 10 100 20 re f 0.5 0 0 rg 10 50 100 20 re f 0 0 1 rg 10 90 100 20 re f 1 1 0 rg 10 130 100 20 re f";
        assert_eq!(found("bars", &file(bars, "", &[])).iter().map(|r| r.origin.y).collect::<Vec<_>>(), [130.0]);
        let slide = found("slide", &file("0 0 1 rg 0 0 600 800 re f", "", &[]));
        assert_eq!(slide.len(), 1);
    }

    #[test]
    fn weak_paint_over_a_box_drops_it() {
        // A blue ground whited out, and a white panel on an orange frame.
        let out = "0 0 1 rg 0 0 600 800 re f 1 g 0 0 600 800 re f";
        assert!(found("coverup", &file(out, "", &[])).is_empty());
        let frame = "1 0.6 0 rg 50 50 300 200 re f 1 g 60 60 280 180 re f";
        assert!(found("frame", &file(frame, "", &[])).is_empty());
        // A small pale label leaves the box.
        let label = "1 0.6 0 rg 50 50 300 200 re f 0.9 g 60 60 50 20 re f";
        assert_eq!(found("label", &file(label, "", &[])).len(), 1);
    }

    #[test]
    fn looping_and_broken_streams_end_with_no_pictures() {
        let start = Instant::now();
        // A form that draws itself twice over.
        let looping = [form_object("", "/Fm Do /Fm Do")];
        // What was found before the limit is kept.
        let more = [looping[0].clone(), image_object("")];
        assert_eq!(found("loop", &file("q 100 0 0 100 0 0 cm /Im Do Q /Fm Do", "/Fm 5 0 R /Im 6 0 R", &more)).len(), 1);
        assert!(found("broken", &file("q q cm Do 1 2 /Nothing Do ) ] >> Q Q Q Q", "", &[])).is_empty());
        assert!(found("long", &file(&"q Q ".repeat(MOST_OPERATORS), "", &[])).is_empty());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
