//! The only file that touches PDFKit: open a document, copy one page at a time into plain data.

use crate::layout::{Page, Rect};
use objc2::{AnyThread, rc::Retained, rc::autoreleasepool};
use objc2_foundation::{NSRange, NSString, NSURL};
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument};
use std::io::Read;
use std::path::Path;

pub struct Document(Retained<PDFDocument>);

impl Document {
    pub fn open(path: &Path) -> Result<Document, String> {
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
        let doc = doc.ok_or_else(|| format!("{name} is damaged and cannot be opened"))?;
        if unsafe { doc.isLocked() } {
            return Err(format!("{name} needs a password"));
        }
        if unsafe { doc.pageCount() } == 0 {
            return Err(format!("{name} is damaged: it has no pages"));
        }
        Ok(Document(doc))
    }

    pub fn pages(&self) -> usize {
        unsafe { self.0.pageCount() }
    }

    /// The page at `index` (0-based). A page PDFKit cannot load comes out empty.
    pub fn capture(&self, index: usize) -> Page {
        let mut out = Page { number: index + 1, width: 0.0, height: 0.0, text: vec![], boxes: vec![] };
        // A book is hundreds of thousands of calls; drain what they leave behind page by page.
        autoreleasepool(|_| unsafe {
            let Some(page) = self.0.pageAtIndex(index) else { return };
            // Character boxes are in unrotated page space; this turns and shifts them to what is shown.
            let t = page.transformForBox(PDFDisplayBox::CropBox);
            let place = |x0: f64, y0: f64, x1: f64, y1: f64| {
                let at = |x: f64, y: f64| (t.a * x + t.c * y + t.tx, t.b * x + t.d * y + t.ty);
                let (a, b) = (at(x0, y0), at(x1, y1));
                Rect { x0: a.0.min(b.0), y0: a.1.min(b.1), x1: a.0.max(b.0), y1: a.1.max(b.1) }
            };
            let crop = page.boundsForBox(PDFDisplayBox::CropBox);
            let (x, y, w, h) = (crop.origin.x, crop.origin.y, crop.size.width, crop.size.height);
            let shown = place(x, y, x + w, y + h);
            (out.width, out.height) = (shown.x1 - shown.x0, shown.y1 - shown.y0);
            let Some(string) = page.string() else { return };
            // One selection per character. `characterBoundsAtIndex` would be quicker, but its indices
            // skip the line breaks the string has (and more), so its boxes slide along the page.
            for i in 0..string.length() {
                let unit = string.characterAtIndex(i);
                out.text.push(unit);
                if matches!(unit, 9 | 10 | 13 | 32) {
                    out.boxes.push(Rect::default());
                    continue;
                }
                let r = autoreleasepool(|_| page.selectionForRange(NSRange::new(i, 1)).map(|s| s.boundsForPage(&page)));
                out.boxes.push(r.map_or(Rect::default(), |r| place(r.origin.x, r.origin.y, r.origin.x + r.size.width, r.origin.y + r.size.height)));
            }
        });
        out
    }
}
