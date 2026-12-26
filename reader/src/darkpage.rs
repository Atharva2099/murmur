//! Dark PDF pages. PDFKit is given a page class of our own, which in the dark draws the page into
//! a bitmap, turns its lightness round between paper and ink, pictures left as they are, and draws
//! that. PDFKit draws from several threads at once, so nothing here touches the window.

use crate::pictures;
use crate::theme;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, ClassType, Encoding, RefEncode, define_class, msg_send};
use objc2_core_foundation::CGAffineTransform;
use objc2_app_kit::NSColorSpace;
use objc2_foundation::{NSArray, NSData, NSPoint, NSRect, NSSize};
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument, PDFDocumentDelegate, PDFPage};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

/// Whether pages are drawn dark now.
static DARK: AtomicBool = AtomicBool::new(false);
/// The key, by its address, under which a page keeps the boxes it leaves alone.
static KEPT: u8 = 0;
/// The longer side of the small picture a page is judged by to be paper or not, in pixels.
const GLANCE: f64 = 64.0;
/// How much of a highlighter's colour is laid on dark paper: enough to tell its hue, and little
/// enough for light ink to read on it.
const HIGHLIGHT: f32 = 0.27;
/// The largest bitmap one drawing takes (64 MB); past it, it is drawn coarser.
const MOST_PIXELS: f64 = 16e6;

/// The setting is for dark appearance only.
pub fn wanted(setting: bool, dark_appearance: bool) -> bool {
    setting && dark_appearance
}

pub fn dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// True if it changed.
pub fn set_dark(on: bool) -> bool {
    DARK.swap(on, Ordering::Relaxed) != on
}

// ---- The colours ----

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The lumas a strong colour is drawn within: bright enough to stand on the paper (3:1 and more),
/// and not so bright as to lose its hue.
const VIVID: (f32, f32) = (150.0, 210.0);
/// The chroma, of 1, at which a colour starts to count as strong, and at which it wholly does.
/// Below, it is a tint, most likely behind words, and goes dark with the grey it is near.
pub const STRONG: (f32, f32) = (0.25, 0.75);

/// Lightness turned round between paper (for white) and ink (for black), hue kept. A strong colour
/// keeps a middle or bright lightness of its own instead.
pub fn map(pixel: [u8; 3], paper: [u8; 3], ink: [u8; 3]) -> [u8; 3] {
    let (p, paper, ink) = (pixel.map(f32::from), paper.map(f32::from), ink.map(f32::from));
    let grey = luma(p);
    let chroma = (p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])) / 255.0;
    let (light, deep) = (luma(ink), luma(paper));
    let mut to = light + (deep - light) * grey / 255.0;
    // Eased, so that a gradient shows no edge where colour begins to count.
    let x = ((chroma - STRONG.0) / (STRONG.1 - STRONG.0)).clamp(0.0, 1.0);
    to += x * x * (3.0 - 2.0 * x) * (grey.clamp(VIVID.0, VIVID.1) - to);
    let t = ((light - to) / (light - deep)).clamp(0.0, 1.0);
    let base: [f32; 3] = std::array::from_fn(|i| ink[i] + (paper[i] - ink[i]) * t);
    let off = p.map(|v| v - grey);
    // As much of the colour as there is room for, in all three alike, which keeps the hue.
    let room = (0..3).fold(1.0f32, |s, i| match off[i] {
        o if o > 0.5 => s.min((255.0 - base[i]) / o),
        o if o < -0.5 => s.min(base[i] / -o),
        _ => s,
    });
    std::array::from_fn(|i| (base[i] + off[i] * room).round().clamp(0.0, 255.0) as u8)
}

/// Maps BGRX rows in place, leaving the `keep` boxes (x0, y0, x1, y1 in pixels, from the top).
fn map_pixels(data: &mut [u8], width: usize, row: usize, keep: &[[usize; 4]], paper: [u8; 3], ink: [u8; 3]) {
    // A page is few colours in long runs: each is worked out once and remembered.
    let mut known = [(u32::MAX, [0u8; 4]); 1 << 12];
    let (mut last, mut out) = (u32::MAX, [0u8; 4]);
    let mut spans: Vec<(usize, usize)> = vec![];
    for (y, line) in data.chunks_exact_mut(row).enumerate() {
        spans.clear();
        spans.extend(keep.iter().filter(|k| (k[1]..k[3]).contains(&y)).map(|k| (k[0], k[2])));
        spans.sort_unstable();
        let pixels = line.as_chunks_mut::<4>().0;
        let mut from = 0;
        for &(a, b) in spans.iter().chain([&(width, width)]) {
            if a > from {
                for px in &mut pixels[from..a] {
                    // The fourth byte is unused, so it can mark an empty place.
                    let now = u32::from_le_bytes([px[0], px[1], px[2], 0]);
                    if now != last {
                        let slot = &mut known[(now.wrapping_mul(0x9E37_79B1) >> 20) as usize];
                        if slot.0 != now {
                            let [r, g, b] = map([px[2], px[1], px[0]], paper, ink);
                            *slot = (now, [b, g, r, 255]);
                        }
                        (last, out) = *slot;
                    }
                    *px = out;
                }
            }
            from = from.max(b);
        }
    }
}

/// The band a highlighter leaves on dark paper.
fn band(colour: [u8; 3], paper: [u8; 3]) -> [u8; 3] {
    std::array::from_fn(|i| (f32::from(paper[i]) + HIGHLIGHT * (f32::from(colour[i]) - f32::from(paper[i]))).round() as u8)
}

/// Lays a band into BGRX rows, the lighter of the two winning, so that light words stay light.
fn lay(data: &mut [u8], row: usize, [x0, y0, x1, y1]: [usize; 4], [r, g, b]: [u8; 3]) {
    for line in data.chunks_exact_mut(row).skip(y0).take(y1.saturating_sub(y0)) {
        for px in line.as_chunks_mut::<4>().0[x0..x1.max(x0)].iter_mut() {
            (px[0], px[1], px[2]) = (px[0].max(b), px[1].max(g), px[2].max(r));
        }
    }
}

// ---- Drawing ----

/// Stand-ins for CoreGraphics' own types, named as the runtime names them.
#[repr(C)]
pub struct CgContext([u8; 0]);
#[repr(C)]
pub struct PdfPageRef([u8; 0]);

/// CoreGraphics' colour, named as the runtime names it.
#[repr(C)]
pub struct CgColour([u8; 0]);
unsafe impl RefEncode for CgColour {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
}
unsafe impl RefEncode for CgContext {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGContext", &[]));
}
unsafe impl RefEncode for PdfPageRef {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGPDFPage", &[]));
}

pub type Ref = *const c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: Ref;
    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *const CgColour;
    fn CGColorSpaceCreateWithName(name: Ref) -> Ref;
    fn CGColorSpaceRelease(space: Ref);
    pub fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bits: usize, row: usize, space: Ref, info: u32) -> Ref;
    fn CGBitmapContextGetData(context: Ref) -> *mut u8;
    fn CGBitmapContextGetBytesPerRow(context: Ref) -> usize;
    pub fn CGBitmapContextCreateImage(context: Ref) -> Ref;
    pub fn CGContextRelease(context: Ref);
    fn CGContextGetClipBoundingBox(context: Ref) -> NSRect;
    fn CGContextGetUserSpaceToDeviceSpaceTransform(context: Ref) -> CGAffineTransform;
    fn CGRectApplyAffineTransform(rect: NSRect, t: CGAffineTransform) -> NSRect;
    fn CGAffineTransformInvert(t: CGAffineTransform) -> CGAffineTransform;
    fn CGContextSaveGState(context: Ref);
    fn CGContextRestoreGState(context: Ref);
    fn CGContextConcatCTM(context: Ref, t: CGAffineTransform);
    pub fn CGContextScaleCTM(context: Ref, x: f64, y: f64);
    fn CGContextTranslateCTM(context: Ref, x: f64, y: f64);
    pub fn CGContextSetRGBFillColor(context: Ref, r: f64, g: f64, b: f64, a: f64);
    pub fn CGContextFillRect(context: Ref, rect: NSRect);
    fn CGContextSetInterpolationQuality(context: Ref, quality: i32);
    fn CGContextDrawImage(context: Ref, rect: NSRect, image: Ref);
    fn objc_getAssociatedObject(object: Ref, key: *const u8) -> *const NSData;
    fn objc_setAssociatedObject(object: Ref, key: *const u8, value: *const NSData, policy: usize);
    fn CGImageRelease(image: Ref);
}

/// An opaque sRGB bitmap in the screen's own order, which it copies fastest: blue, green, red and
/// one unused.
pub fn bitmap(w: usize, h: usize) -> Ref {
    unsafe {
        // sRGB, not the target's space: the window draws into a recording context, which has no
        // space to ask for. Kept pictures may so differ a shade from how they look in white.
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        // kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little.
        let context = CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, 0, space, 6 | 2 << 12);
        CGColorSpaceRelease(space);
        context
    }
}

define_class!(
    // SAFETY: PDFPage is made to be subclassed, for drawing above all, and this has no Drop.
    #[unsafe(super(PDFPage))]
    pub struct DarkPage;

    impl DarkPage {
        // What PDFKit lays under the page, which shows until the page is drawn. Not public: were it
        // to go, the page would only flash white first.
        #[unsafe(method(pageBackgroundColorHint))]
        fn under(&self) -> *const CgColour {
            if dark() {
                static PAPER: LazyLock<usize> = LazyLock::new(|| {
                    let [r, g, b] = theme::rgb(theme::DARK.paper).map(|v| f64::from(v) / 255.0);
                    // Made once and kept.
                    unsafe { CGColorCreateSRGB(r, g, b, 1.0) as usize }
                });
                *PAPER as *const CgColour
            } else {
                unsafe { msg_send![super(self), pageBackgroundColorHint] }
            }
        }

        // PDFKit draws notes in layers of its own over the page, black on black in the dark. Told
        // there are none it leaves them out, and they are drawn into the page here and mapped with
        // it. Links and fields are found and used as before.
        #[unsafe(method(displaysAnnotations))]
        fn displays(&self) -> bool {
            !dark() && unsafe { msg_send![super(self), displaysAnnotations] }
        }

        #[unsafe(method(drawWithBox:toContext:))]
        fn draw(&self, which: PDFDisplayBox, context: *mut CgContext) {
            if !dark() || context.is_null() || !self.draw_dark(which, context.cast_const().cast()) {
                self.draw_as_is(which, context);
            }
        }
    }
);

impl DarkPage {
    fn draw_as_is(&self, which: PDFDisplayBox, context: *mut CgContext) {
        let _: () = unsafe { msg_send![super(self), drawWithBox: which, toContext: context] };
    }

    /// The boxes this page leaves alone, worked out once and kept on the page itself, so that they
    /// go when it does. Two threads may both work them out, to the same end.
    fn pictures(&self, which: PDFDisplayBox) -> Vec<NSRect> {
        let me: Ref = std::ptr::from_ref(self).cast();
        // Retained and autoreleased by the getter, so it outlives a setting by another thread.
        let known = unsafe { objc_getAssociatedObject(me, &KEPT).as_ref() };
        if let Some(data) = known {
            let v: Vec<f64> = data.to_vec().as_chunks::<8>().0.iter().map(|&b| f64::from_ne_bytes(b)).collect();
            return v.as_chunks::<4>().0.iter().map(|&[x, y, w, h]| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))).collect();
        }
        let raw: *const PdfPageRef = unsafe { msg_send![self, pageRef] };
        let page = unsafe { self.boundsForBox(PDFDisplayBox::CropBox) };
        let found = pictures::kept(&pictures::painted(raw.cast()), page, || self.looks_like_paper(which));
        let bytes: Vec<u8> = found.iter().flat_map(|r| [r.origin.x, r.origin.y, r.size.width, r.size.height]).flat_map(f64::to_ne_bytes).collect();
        // OBJC_ASSOCIATION_RETAIN.
        unsafe { objc_setAssociatedObject(me, &KEPT, &*NSData::with_bytes(&bytes), 0o1401) };
        found
    }

    fn looks_like_paper(&self, which: PDFDisplayBox) -> bool {
        let size = unsafe { CGRectApplyAffineTransform(self.boundsForBox(which), self.transformForBox(which)) }.size;
        let scale = GLANCE / size.width.max(size.height);
        if !(scale.is_finite() && scale > 0.0) {
            return true;
        }
        let (w, h) = (((size.width * scale) as usize).max(1), ((size.height * scale) as usize).max(1));
        let small = bitmap(w, h);
        if small.is_null() {
            return true;
        }
        unsafe {
            CGContextSetRGBFillColor(small, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(small, NSRect::new(NSPoint::ZERO, NSSize::new(w as f64, h as f64)));
            CGContextScaleCTM(small, scale, scale);
        }
        self.draw_as_is(which, small.cast_mut().cast());
        unsafe {
            let (data, row) = (CGBitmapContextGetData(small), CGBitmapContextGetBytesPerRow(small));
            let pixels: Vec<[u8; 3]> = std::slice::from_raw_parts(data, row * h).chunks_exact(row).flat_map(|l| l.as_chunks::<4>().0[..w].iter().map(|p| [p[0], p[1], p[2]])).collect();
            CGContextRelease(small);
            pictures::paper(&pixels)
        }
    }

    /// Draws the page's notes, its highlighters apart, and says where those lie and in what colour.
    fn notes(&self, which: PDFDisplayBox, context: Ref) -> Vec<(NSRect, [u8; 3])> {
        let mut bands = vec![];
        for note in unsafe { self.annotations() }.iter() {
            if !unsafe { note.shouldDisplay() } {
                continue;
            }
            match unsafe { note.r#type() }.map(|t| t.to_string()).as_deref() {
                Some("Popup") => {}
                Some("Highlight") => {
                    let colour = unsafe { note.color() }.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace());
                    let colour = colour.map_or([255, 255, 0], |c| [c.redComponent(), c.greenComponent(), c.blueComponent()].map(|v| (v * 255.0).round() as u8));
                    let at = unsafe { note.bounds() };
                    // Four corners a line, from the note's own origin.
                    let quads: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![&*note, quadrilateralPoints] };
                    let points: Vec<NSPoint> = quads.map_or_else(Vec::new, |all| all.iter().take(4000).map(|v| unsafe { msg_send![&*v, pointValue] }).collect());
                    let lines = points.as_chunks::<4>().0.iter().map(|q| {
                        let (xs, ys) = (q.map(|p| p.x), q.map(|p| p.y));
                        let low = |v: [f64; 4]| v.into_iter().fold(f64::MAX, f64::min);
                        let high = |v: [f64; 4]| v.into_iter().fold(f64::MIN, f64::max);
                        NSRect::new(NSPoint::new(at.origin.x + low(xs), at.origin.y + low(ys)), NSSize::new(high(xs) - low(xs), high(ys) - low(ys)))
                    });
                    let before = bands.len();
                    bands.extend(lines.map(|r| (r, colour)));
                    if bands.len() == before {
                        bands.push((at, colour));
                    }
                }
                _ => unsafe {
                    let _: () = msg_send![&*note, drawWithBox: which, inContext: context.cast::<CgContext>().cast_mut()];
                },
            }
        }
        bands
    }

    /// False if it cannot be done, having drawn nothing.
    fn draw_dark(&self, which: PDFDisplayBox, context: Ref) -> bool {
        let (clip, device) = unsafe { (CGContextGetClipBoundingBox(context), CGContextGetUserSpaceToDeviceSpaceTransform(context)) };
        // Pictures lie in the page's space, which may be turned and cropped.
        let turn = unsafe { self.transformForBox(which) };
        let area = unsafe { CGRectApplyAffineTransform(clip, device) };
        let x = area.origin.x.floor();
        let y = area.origin.y.floor();
        let (w, h) = ((area.origin.x + area.size.width).ceil() - x, (area.origin.y + area.size.height).ceil() - y);
        if !(x.is_finite() && y.is_finite() && w >= 1.0 && h >= 1.0 && w < 1e7 && h < 1e7) {
            return false;
        }
        let coarser = (MOST_PIXELS / (w * h)).sqrt().min(1.0);
        let (pw, ph) = ((w * coarser).ceil() as usize, (h * coarser).ceil() as usize);
        let own = bitmap(pw, ph);
        if own.is_null() {
            return false;
        }
        unsafe {
            CGContextSetRGBFillColor(own, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(own, NSRect::new(NSPoint::ZERO, NSSize::new(pw as f64, ph as f64)));
            CGContextScaleCTM(own, coarser, coarser);
            CGContextTranslateCTM(own, -x, -y);
            CGContextConcatCTM(own, device);
        }
        self.draw_as_is(which, own.cast_mut().cast());
        unsafe { CGContextSaveGState(own) };
        let bands = self.notes(which, own);
        unsafe { CGContextRestoreGState(own) };
        let pixels = |r: NSRect| {
            let r = unsafe { CGRectApplyAffineTransform(CGRectApplyAffineTransform(r, turn), device) };
            let px = |v: f64, most: usize| (v * coarser).round().clamp(0.0, most as f64) as usize;
            let (x0, x1) = (px(r.origin.x - x, pw), px(r.origin.x + r.size.width - x, pw));
            // Bitmap rows run from the top.
            let (y0, y1) = (px(r.origin.y - y, ph), px(r.origin.y + r.size.height - y, ph));
            [x0, ph - y1, x1, ph - y0]
        };
        let keep: Vec<[usize; 4]> = self.pictures(which).into_iter().map(pixels).collect();
        let paper = theme::rgb(theme::DARK.paper);
        let ink = theme::rgb(theme::DARK.ink);
        unsafe {
            let data = CGBitmapContextGetData(own);
            let row = CGBitmapContextGetBytesPerRow(own);
            if !data.is_null() {
                let data = std::slice::from_raw_parts_mut(data, row * ph);
                map_pixels(data, pw, row, &keep, paper, ink);
                for &(r, colour) in &bands {
                    lay(data, row, pixels(r), band(colour, paper));
                }
            }
            let image = CGBitmapContextCreateImage(own);
            CGContextRelease(own);
            if image.is_null() {
                return false;
            }
            CGContextSaveGState(context);
            CGContextConcatCTM(context, CGAffineTransformInvert(device));
            // All of the clip, not the page alone: PDFKit's tiles reach past the page, where they
            // are cut off, and a pixel left white along the edge showed as a pale line.
            let size = NSSize::new(pw as f64 / coarser, ph as f64 / coarser);
            // Pixel for pixel (kCGInterpolationNone), unless drawn coarser.
            if coarser == 1.0 {
                CGContextSetInterpolationQuality(context, 1);
            }
            CGContextDrawImage(context, NSRect::new(NSPoint::new(x, y), size), image);
            CGContextRestoreGState(context);
            CGImageRelease(image);
        }
        true
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    struct PageClasses;

    unsafe impl NSObjectProtocol for PageClasses {}

    unsafe impl PDFDocumentDelegate for PageClasses {
        #[unsafe(method(classForPage))]
        fn class_for_page(&self) -> &'static AnyClass {
            DarkPage::class()
        }
    }
);

/// Has a document make its pages of our class. To be called before any page is asked for.
pub fn attach(doc: &PDFDocument) {
    // The document does not keep its delegate, so it is kept here.
    thread_local!(static CLASSES: Retained<PageClasses> = unsafe { msg_send![PageClasses::alloc(), init] });
    CLASSES.with(|c| unsafe { doc.setDelegate(Some(ProtocolObject::from_ref(&**c))) });
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: [u8; 3] = [0x1F, 0x24, 0x34];
    const INK: [u8; 3] = [0xDA, 0xD7, 0xCD];

    fn to(c: [u8; 3]) -> [u8; 3] {
        map(c, PAPER, INK)
    }

    #[test]
    fn white_is_paper_black_is_ink_and_greys_run_evenly_between() {
        assert_eq!((to([255; 3]), to([0; 3])), (PAPER, INK));
        let reds: Vec<i32> = (0..=255).map(|v| i32::from(to([v; 3])[0])).collect();
        assert!(reds.windows(2).all(|w| w[0] >= w[1] && w[0] - w[1] <= 1));
        assert!((i32::from(to([128; 3])[1]) - (0xD7 + 0x24) / 2).abs() <= 2);
    }

    #[test]
    fn hues_are_kept_and_dark_colours_lightened() {
        let [r, g, b] = to([0, 0, 255]);
        assert!(b > 220 && r == g.max(r) && r < 170 && g < 170, "{r} {g} {b}");
        let [r, g, b] = to([255, 0, 0]);
        assert!(r > 220 && g < 150 && b < 150, "{r} {g} {b}");
        let [r, g, b] = to([0, 0, 128]);
        assert!(b > r && b > g && luma([r, g, b].map(f32::from)) > 140.0);
        let [r, g, b] = to([0, 128, 0]);
        assert!(g > r + 60 && g > b + 60);
    }

    /// As WCAG measures it.
    fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
        let light = |c: [u8; 3]| luma(c.map(|v| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        }));
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn strong_colours_stay_visible_and_tints_go_dark() {
        for r in (0..=255u16).step_by(15) {
            for g in (0..=255u16).step_by(15) {
                for b in (0..=255u16).step_by(15) {
                    let c = [r as u8, g as u8, b as u8];
                    if r.max(g).max(b) - r.min(g).min(b) >= 153 {
                        assert!(contrast(to(c), PAPER) >= 3.0, "{c:?} {:?}", to(c));
                    }
                }
            }
        }
        let [r, g, b] = to([255, 255, 0]);
        assert!(r > 200 && g > 200 && b < 60, "{r} {g} {b}");
        // A pale tint behind words: the ink still reads on it.
        for tint in [[255, 243, 200], [204, 222, 255], [220, 245, 220]] {
            assert!(contrast(to(tint), INK) >= 4.5, "{tint:?} {:?}", to(tint));
        }
    }

    #[test]
    fn gradients_stay_smooth() {
        let ends: [[u8; 3]; 8] = [[255, 255, 255], [0, 0, 0], [255, 255, 0], [0, 255, 255], [255, 128, 0], [0, 0, 255], [255, 0, 0], [0, 128, 0]];
        for a in ends {
            for b in ends {
                let line: Vec<[u8; 3]> = (0..=255i32).map(|k| to(std::array::from_fn(|i| (i32::from(a[i]) + (i32::from(b[i]) - i32::from(a[i])) * k / 255) as u8))).collect();
                let jump = line.windows(2).flat_map(|w| (0..3).map(move |i| w[0][i].abs_diff(w[1][i]))).max().unwrap();
                assert!(jump <= 8, "{a:?} to {b:?}: {jump}");
            }
        }
    }

    #[test]
    fn a_highlighter_leaves_a_band_of_its_hue_that_light_words_read_on() {
        for colour in [[255, 255, 0], [250, 204, 89], [0, 255, 0], [0, 255, 255], [255, 120, 200], [120, 180, 255]] {
            let b = band(colour, PAPER);
            assert!(contrast(INK, b) >= 4.5 && b != PAPER, "{colour:?} {b:?}");
        }
        let mut data = [PAPER[2], PAPER[1], PAPER[0], 0, INK[2], INK[1], INK[0], 0];
        lay(&mut data, 8, [0, 0, 2, 1], band([255, 255, 0], PAPER));
        assert_eq!((data[1], data[5]), (band([255, 255, 0], PAPER)[1], INK[1]));
    }

    #[test]
    fn pictures_are_stepped_over() {
        let mut data = vec![255u8; 4 * 4 * 3];
        map_pixels(&mut data, 4, 16, &[[1, 1, 3, 2], [2, 1, 3, 2]], PAPER, INK);
        for (i, px) in data.chunks(4).enumerate() {
            let kept = i == 5 || i == 6;
            let [r, g, b] = PAPER;
            assert_eq!(px[..3], if kept { [255; 3] } else { [b, g, r] }, "{i}");
        }
    }

    #[test]
    fn only_in_the_dark_and_switched_on() {
        assert!(wanted(true, true) && !wanted(false, true) && !wanted(true, false));
    }
}
