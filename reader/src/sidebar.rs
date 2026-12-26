//! Words that can be picked: the sidebar's rows and tags, and the kinds under the header. No box,
//! fill or border: a picked one is bright, the pointer makes a name bright, and the keyboard
//! underlines it.

use crate::browse::{self, Glyph, Row};
use crate::home;
use crate::shelf::{Filter, Kind};
use crate::theme;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::Cell;

/// What pressing a word asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    View(Filter),
    Fold(i64),
    Kind(Option<Kind>),
    More,
    Connect,
    Sync,
    /// Tries once more to take the token out of the Keychain.
    Forget,
    Widen,
    GetToken,
}

#[derive(Clone, Debug)]
pub enum Look {
    /// A row of the sidebar.
    Row { glyph: Glyph, count: usize, depth: usize, folded: Option<bool> },
    /// A word, of this size, quiet until picked or pointed at.
    Word(f64),
}

pub struct WordData {
    pub act: Act,
    name: String,
    look: Look,
    pub selected: bool,
    /// In the sidebar, where arrows go from one to the next.
    pub side: bool,
    hover: Cell<bool>,
    focused: Cell<bool>,
}

pub const ROW: f64 = 27.0;
const ICON: f64 = 14.0;

pub fn font(size: f64, medium: bool) -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(size, unsafe { if medium { NSFontWeightMedium } else { NSFontWeightRegular } })
}

fn attributes(font: &NSFont, colour: &NSColor) -> Retained<NSDictionary<NSString, AnyObject>> {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [font, colour, &style];
    NSDictionary::from_slices(&keys, &values)
}

/// How wide a line of text is.
pub fn width(text: &str, font: &NSFont) -> f64 {
    let a = attributes(font, &theme::ink());
    unsafe { NSString::from_str(text).sizeWithAttributes(Some(&a)) }.width.ceil()
}

/// Draws one line in `r`, cut short with an ellipsis.
pub fn draw(text: &str, font: &NSFont, colour: &NSColor, r: NSRect) {
    let a = attributes(font, colour);
    let options = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::TruncatesLastVisibleLine;
    unsafe { NSString::from_str(text).drawWithRect_options_attributes_context(r, options, Some(&a), None) };
}

/// A symbol in one colour, fitted into a square at `x`, `y`.
pub fn symbol(name: &str, x: f64, y: f64, side: f64, colour: &NSColor) {
    let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None) else { return };
    let config = NSImageSymbolConfiguration::configurationWithHierarchicalColor(colour);
    let image = image.imageWithSymbolConfiguration(&config).unwrap_or(image);
    let size = image.size();
    let k = side / size.width.max(size.height).max(1.0);
    let (w, h) = (size.width * k, size.height * k);
    let at = NSRect::new(NSPoint::new(x + (side - w) / 2.0, y + (side - h) / 2.0), NSSize::new(w, h));
    let _: () = unsafe { msg_send![&*image, drawInRect: at, fromRect: NSRect::ZERO, operation: NSCompositingOperation::SourceOver, fraction: 1.0f64, respectFlipped: true, hints: None::<&AnyObject>] };
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WordData]
    pub struct Word;

    impl Word {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.paint();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            if at.x < 0.0 || at.y < 0.0 || at.x > b.size.width || at.y > b.size.height {
                return;
            }
            // The chevron, left of the dot, folds.
            if let (Look::Row { depth, folded: Some(_), .. }, Act::View(Filter::Folder(f))) = (&self.ivars().look, &self.ivars().act)
                && at.x < indent(*depth)
            {
                return home::act(Act::Fold(*f));
            }
            home::act(self.ivars().act.clone());
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) {
            self.ivars().hover.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            self.ivars().hover.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first(&self) -> Bool {
            self.ivars().focused.set(true);
            self.setNeedsDisplay(true);
            self.scrollRectToVisible(self.bounds());
            Bool::YES
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first(&self) -> Bool {
            self.ivars().focused.set(false);
            self.setNeedsDisplay(true);
            Bool::YES
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                36 | 76 | 49 => home::act(self.ivars().act.clone()),
                // Left folds, Right unfolds.
                code @ (123 | 124) if matches!(self.ivars().look, Look::Row { folded: Some(f), .. } if f == (code == 124)) => {
                    if let Act::View(Filter::Folder(f)) = self.ivars().act {
                        home::act(Act::Fold(f));
                    }
                }
                _ => {
                    if !home::word_key(self, event) {
                        let _: () = unsafe { msg_send![super(self), keyDown: event] };
                    }
                }
            }
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> Bool {
            home::act(self.ivars().act.clone());
            Bool::YES
        }
    }
);

/// Where a row's dot or icon starts.
fn indent(depth: usize) -> f64 {
    18.0 + 13.0 * depth.min(6) as f64
}

impl Word {
    pub fn new(mtm: MainThreadMarker, frame: NSRect, name: &str, act: Act, look: Look, selected: bool, side: bool) -> Retained<Word> {
        let count = match &look {
            Look::Row { count, .. } => Some(*count),
            Look::Word(_) => None,
        };
        let data = WordData { act, name: name.into(), look, selected, side, hover: Cell::new(false), focused: Cell::new(false) };
        let word: Retained<Word> = unsafe { msg_send![super(Word::alloc(mtm).set_ivars(data)), initWithFrame: frame] };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(&word), None) };
        word.addTrackingArea(&area);
        word.setAccessibilityElement(true);
        let say = count.map_or_else(|| name.to_string(), |n| format!("{name}, {n}"));
        let role = if matches!(word.ivars().act, Act::View(_) | Act::Kind(_)) { "AXRadioButton" } else { "AXButton" };
        unsafe {
            let _: () = msg_send![&*word, setAccessibilityRole: &*NSString::from_str(role)];
            let _: () = msg_send![&*word, setAccessibilityLabel: &*NSString::from_str(&say)];
            let _: () = msg_send![&*word, setAccessibilitySelected: selected];
            if matches!(word.ivars().act, Act::View(_) | Act::Kind(_)) {
                let value = NSNumber::new_bool(selected);
                let _: () = msg_send![&*word, setAccessibilityValue: &*value];
            }
        }
        word
    }

    fn paint(&self) {
        let d = self.ivars();
        let b = self.bounds();
        let lit = d.selected || d.hover.get();
        let line = |x: f64, y: f64, w: f64| {
            if d.focused.get() {
                theme::home_accent().setFill();
                NSBezierPath::fillRect(NSRect::new(NSPoint::new(x, y), NSSize::new(w, 1.5)));
            }
        };
        match &d.look {
            Look::Word(size) => {
                let f = font(*size, d.selected);
                // The one word that leads out of the app looks like a link.
                let colour = if d.act == Act::GetToken {
                    theme::home_accent()
                } else if lit {
                    theme::head()
                } else {
                    theme::home_quiet()
                };
                let w = width(&d.name, &f).min(b.size.width);
                // A long one, in room for two lines, goes on to the second.
                let two = b.size.height >= 30.0 && width(&d.name, &f) > b.size.width;
                let h = if two { 2.0 * (size + 4.0) } else { size + 5.0 };
                let y = ((b.size.height - h) / 2.0).floor();
                let r = NSRect::new(NSPoint::new(0.0, y), NSSize::new(b.size.width, h));
                if two {
                    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
                    let values: [&AnyObject; 2] = [&f, &colour];
                    let a = NSDictionary::from_slices(&keys, &values);
                    let options = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::TruncatesLastVisibleLine;
                    unsafe { NSString::from_str(&d.name).drawWithRect_options_attributes_context(r, options, Some(&a), None) };
                } else {
                    draw(&d.name, &f, &colour, r);
                }
                line(0.0, y + h + 1.0, w);
                if d.act == Act::GetToken && d.hover.get() {
                    theme::home_accent().setFill();
                    NSBezierPath::fillRect(NSRect::new(NSPoint::new(0.0, y + h), NSSize::new(w, 1.0)));
                }
            }
            Look::Row { glyph, count, depth, folded } => {
                let x = indent(*depth);
                let mid = (b.size.height / 2.0).floor();
                match glyph {
                    Glyph::Symbol(name) => symbol(name, x, mid - ICON / 2.0, ICON, &*if d.selected { theme::home_accent() } else { theme::home_quiet() }),
                    Glyph::Dot(c) => {
                        let dark = theme::kind(&self.effectiveAppearance()).0;
                        let p = theme::pick(dark, false);
                        theme::colour(browse::legible(c, p.home, p.home_quiet)).setFill();
                        NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(x + 3.5, mid - 3.5), NSSize::new(7.0, 7.0))).fill();
                    }
                }
                if let Some(folded) = folded
                    && (*folded || d.hover.get() || d.focused.get())
                {
                    symbol(if *folded { "chevron.right" } else { "chevron.down" }, x - 12.0, mid - 4.0, 8.0, &theme::home_quiet());
                }
                let f = font(13.0, d.selected);
                let number = count.to_string();
                let small = font(11.0, false);
                let room = if lit { width(&number, &small) + 8.0 } else { 0.0 };
                let tx = x + ICON + 8.0;
                let w = (b.size.width - tx - 12.0 - room).max(1.0);
                let colour = if lit { theme::head() } else { theme::home_ink() };
                draw(&d.name, &f, &colour, NSRect::new(NSPoint::new(tx, mid - 9.0), NSSize::new(w, 18.0)));
                if lit {
                    draw(&number, &small, &theme::home_quiet(), NSRect::new(NSPoint::new(b.size.width - room - 4.0, mid - 7.0), NSSize::new(room, 14.0)));
                }
                line(tx, mid + 10.0, width(&d.name, &f).min(w));
            }
        }
    }
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    /// What scrolls, here and in the content.
    pub struct Sheet;

    impl Sheet {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }
    }
);

pub fn sheet(mtm: MainThreadMarker) -> Retained<Sheet> {
    unsafe { msg_send![super(Sheet::alloc(mtm).set_ivars(())), initWithFrame: NSRect::ZERO] }
}

/// Puts the sidebar's rows into `into`, `wide` across, and gives the words made and the height.
pub fn fill(mtm: MainThreadMarker, into: &NSView, rows: &[Row], selected: &Filter, wide: f64) -> (Vec<Retained<Word>>, f64) {
    for v in into.subviews() {
        v.removeFromSuperview();
    }
    let rect = |x: f64, y: f64, w: f64, h: f64| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let mut words = vec![];
    let mut y = 6.0;
    let add = |w: Retained<Word>, words: &mut Vec<Retained<Word>>| {
        into.addSubview(&w);
        words.push(w);
    };
    for row in rows {
        match row {
            Row::View { view, name, glyph, count, depth, folded } => {
                let look = Look::Row { glyph: glyph.clone(), count: *count, depth: *depth, folded: *folded };
                add(Word::new(mtm, rect(0.0, y, wide, ROW), name, Act::View(view.clone()), look, view == selected, true), &mut words);
                y += ROW;
            }
            Row::Heading(text) => {
                let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
                t.setFont(Some(&font(11.0, true)));
                t.setTextColor(Some(&theme::home_quiet()));
                t.setFrame(rect(16.0, y + 14.0, wide - 24.0, 15.0));
                into.addSubview(&t);
                y += 34.0;
            }
            Row::Tags(tags, more) => {
                let mut x = 18.0;
                let all = tags.iter().map(|t| (format!("#{t}"), Act::View(Filter::Tag(t.clone()))));
                for (text, act) in all.chain(more.then(|| ("more".to_string(), Act::More))) {
                    let picked = matches!(&act, Act::View(v) if v == selected);
                    let w = (width(&text, &font(12.0, true)) + 1.0).min(wide - 28.0);
                    if x + w > wide - 10.0 && x > 18.0 {
                        x = 18.0;
                        y += 21.0;
                    }
                    add(Word::new(mtm, rect(x, y, w, 21.0), &text, act, Look::Word(12.0), picked, true), &mut words);
                    x += w + 9.0;
                }
                y += 26.0;
            }
        }
    }
    (words, y + 8.0)
}
