//! The home page, the book button in the title bar and its menu. Like the bar, they show what they
//! are told and send back what was asked for; they decide nothing. All of their looks are in the
//! `style` block below. Nothing here moves or is see-through, so Reduce Motion and Reduce
//! Transparency have nothing to turn off.

use crate::bar::Pill;
use crate::library;
use crate::theme;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Everything about how it looks and what it says. Restyle here.
pub mod style {
    use objc2::rc::Retained;
    use crate::theme;
    use objc2_app_kit::NSColor;

    // ---- Page. Sizes are in points. ----
    /// Space at the window's sides.
    pub const PAD: f64 = 24.0;
    /// The same in a narrow window.
    pub const PAD_NARROW: f64 = 16.0;
    /// Narrower than this, search goes under the title.
    pub const NARROW: f64 = 560.0;
    /// The widest the cards are spread; a wider window gets margins.
    pub const CONTENT: f64 = 1320.0;
    /// Space above the title.
    pub const TOP: f64 = 16.0;
    /// Height of a header row, and the gap under the header.
    pub const ROW: f64 = 32.0;
    pub const UNDER_HEADER: f64 = 12.0;
    /// Widths of the search field and the Add button (the second when narrow).
    pub const SEARCH: f64 = 240.0;
    pub const ADD: f64 = 112.0;
    pub const ADD_NARROW: f64 = 40.0;
    /// Height of a section's heading, and space after a section.
    pub const HEADING: f64 = 28.0;
    pub const SECTION: f64 = 20.0;
    /// Height of the line for progress and errors.
    pub const MESSAGE: f64 = 28.0;

    // ---- Grid cards ----
    /// Narrowest and widest a card gets.
    pub const CARD_MIN: f64 = 140.0;
    pub const CARD_MAX: f64 = 190.0;
    /// Gaps between cards, across and down.
    pub const GAP: f64 = 16.0;
    pub const ROW_GAP: f64 = 12.0;
    /// Room inside a card around its cover.
    pub const INSET: f64 = 10.0;
    /// Height of the cover's box for a width of 1.
    pub const COVER_SHAPE: f64 = 1.35;
    /// Room under the cover for the title (two lines), progress text and bar.
    pub const CARD_TEXT: f64 = 76.0;
    /// Corner radii of a card and of a cover.
    pub const RADIUS: f64 = 10.0;
    pub const COVER_RADIUS: f64 = 4.0;
    /// Thickness of the progress bar, and of the keyboard focus ring.
    pub const BAR: f64 = 3.0;
    pub const RING: f64 = 3.0;

    // ---- The "continue reading" card ----
    pub const WIDE: f64 = 164.0;
    pub const WIDE_MAX: f64 = 640.0;
    pub const WIDE_COVER: f64 = 104.0;
    pub const WIDE_COVER_NARROW: f64 = 72.0;
    pub const RESUME: (f64, f64) = (96.0, 30.0);

    // ---- The empty state ----
    /// Size of the drop area, its corner radius and dashes.
    pub const DROP: (f64, f64) = (420.0, 240.0);
    pub const DROP_RADIUS: f64 = 16.0;
    pub const DASH: (f64, f64) = (6.0, 5.0);
    pub const DROP_ICON: f64 = 44.0;

    // ---- Title bar and book menu ----
    /// Height of the items, and the room the window's three buttons take.
    pub const TITLE_HEIGHT: f64 = 28.0;
    pub const TRAFFIC_LIGHTS: f64 = 84.0;
    pub const HOME_BUTTON: f64 = 28.0;
    /// Widest the book button gets, and the narrowest.
    pub const BOOK_MAX: f64 = 360.0;
    pub const BOOK_MIN: f64 = 60.0;
    /// In full screen the title bar is hidden, so a button floats in the top left corner: its size,
    /// and its gap from the window's edges.
    pub const CORNER: (f64, f64) = (92.0, 30.0);
    pub const CORNER_GAP: f64 = 16.0;
    /// Small cover in the menu, and the longest title there, in characters.
    pub const MENU_COVER: (f64, f64) = (22.0, 30.0);
    pub const MENU_TITLE: usize = 48;
    /// Most books in the menu.
    pub const RECENT: usize = 12;

    // ---- Fonts, in points ----
    pub const TITLE_SIZE: f64 = 24.0;
    pub const HEADING_SIZE: f64 = 13.0;
    pub const BOOK_SIZE: f64 = 13.0;
    pub const WIDE_SIZE: f64 = 17.0;
    pub const DETAIL_SIZE: f64 = 11.0;
    pub const PLACEHOLDER_SIZE: f64 = 12.0;

    // ---- SF Symbols ----
    pub const ADD_SYMBOL: &str = "plus";
    pub const HOME_SYMBOL: &str = "house";
    pub const CHEVRON: &str = "chevron.down";
    pub const DROP_SYMBOL: &str = "book.closed";

    // ---- Wording ----
    pub const LIBRARY: &str = "Library";
    pub const SEARCH_HINT: &str = "Search title, site or file name";
    pub const ADD_TITLE: &str = "Add book";
    pub const LINK_TITLE: &str = "Add article";
    pub const LINK_SYMBOL: &str = "link";
    pub const LINK_HINT: &str = "Paste a link";
    pub const LINK_ADD: &str = "Add";
    pub const COPY_LINK: &str = "Copy Link";
    pub const AGAIN: &str = "Fetch Again";
    pub const ORIGINAL: &str = "Open Original in Browser";
    pub const CONTINUE: &str = "Continue reading";
    pub const ALL: &str = "All books";
    pub const ALL_BOTH: &str = "All books and articles";
    pub const RESUME_TITLE: &str = "Resume";
    pub const EMPTY: &str = "Add a PDF or paste a link to start";
    pub const EMPTY_HINT: &str = "Drop files here, or";
    pub const NO_MATCH: &str = "No books match";
    pub const OPEN: &str = "Open";
    pub const SHOW: &str = "Show in Finder";
    pub const REMOVE: &str = "Remove from Library…";
    pub const OPEN_FILE: &str = "Open File…";
    pub const HOME: &str = "Home";
    pub const MISSING: &str = "File missing";
    pub const ADDING: &str = "Adding…";
    pub const NOT_ADDED: &str = "Not added to the library: it cannot be written.";
    pub const UNREADABLE: &str = "The library cannot be read";
    pub const NEWER: &str = "This library is from a newer version, so it is left as it is. Files still open.";
    pub const REMOVE_ASK: &str = "Remove";
    pub const REMOVE_EXPLAINED: &str = "The library's copy and its cover are moved to the Trash. The original file is not touched.";
    pub const REMOVE_YES: &str = "Remove";
    pub const CANCEL: &str = "Cancel";
    pub const BOOKS: &str = "Books";

    /// "Page 21 of 352", or what is known.
    pub fn progress(page: usize, pages: usize, begun: bool) -> String {
        match (begun, pages) {
            (_, 0) => "Not opened yet".into(),
            (false, 1) => "1 page".into(),
            (false, n) => format!("{n} pages"),
            (true, n) => format!("Page {page} of {n}"),
        }
    }

    // ---- Colours: the theme's, which follow light, dark and increased contrast. ----
    pub fn background() -> Retained<NSColor> {
        theme::ground()
    }
    pub fn card() -> Retained<NSColor> {
        theme::paper()
    }
    pub fn hover() -> Retained<NSColor> {
        theme::dynamic(|p| p.ink, 0.08)
    }
    pub fn text() -> Retained<NSColor> {
        theme::ink()
    }
    pub fn bright() -> Retained<NSColor> {
        theme::head()
    }
    pub fn detail() -> Retained<NSColor> {
        theme::quiet()
    }
    pub fn line() -> Retained<NSColor> {
        theme::line()
    }
    pub fn placeholder() -> Retained<NSColor> {
        theme::dynamic(|p| p.ink, 0.06)
    }
    pub fn track() -> Retained<NSColor> {
        theme::dynamic(|p| p.ink, 0.12)
    }
    pub fn filled() -> Retained<NSColor> {
        theme::accent()
    }
    pub fn ring() -> Retained<NSColor> {
        NSColor::keyboardFocusIndicatorColor()
    }
    pub fn error() -> Retained<NSColor> {
        theme::error()
    }
}

/// A book, as plain data.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// The file's name, for searching.
    pub name: String,
    pub page: usize,
    pub pages: usize,
    pub progress: f64,
    /// It has been opened.
    pub begun: bool,
    pub missing: bool,
    /// The picture of its first page, or an article's lead picture, if there is one.
    pub cover: Option<PathBuf>,
    /// An article's address, empty for a file; its site and minutes of listening.
    pub url: String,
    pub site: String,
    pub minutes: usize,
}

impl Item {
    fn detail(&self) -> String {
        if self.missing {
            return style::MISSING.into();
        }
        if self.url.is_empty() {
            return style::progress(self.page, self.pages, self.begun);
        }
        // The time first, so that only a long site name is cut off.
        let left = if self.progress > 0.0 { " left" } else { "" };
        let site = if self.site.is_empty() { String::new() } else { format!(" \u{b7} {}", self.site) };
        format!("{} min{left}{site}", self.minutes)
    }
}

/// What to show. Books come most recently opened first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub books: Vec<Item>,
    /// An article is on its way, and can be called off.
    pub fetching: bool,
    /// Progress of a slow import.
    pub status: Option<String>,
    pub error: Option<String>,
}

/// What was asked for.
#[derive(Debug)]
pub enum Command {
    Open(String),
    /// A link typed or pasted.
    Link(String),
    CancelFetch,
    CopyLink(String),
    Original(String),
    /// An article to be fetched anew from its address.
    Again(String),
    Add,
    Reveal(String),
    Remove(String),
}

/// What a card's menu offers: an article also its link.
fn card_menu(article: bool) -> Vec<(&'static str, Sel)> {
    let mut entries = vec![(style::OPEN, sel!(menuOpen:)), (style::SHOW, sel!(menuShow:)), (style::REMOVE, sel!(menuRemove:))];
    if article {
        entries.splice(1..1, [(style::COPY_LINK, sel!(menuCopy:)), (style::ORIGINAL, sel!(menuOriginal:)), (style::AGAIN, sel!(menuAgain:))]);
    }
    entries
}

/// How many cards go across `width` points, and how wide each is.
fn columns(width: f64) -> (usize, f64) {
    use style::*;
    let n = (((width + GAP) / (CARD_MIN + GAP)).floor() as usize).max(1);
    (n, ((width - GAP * (n - 1) as f64) / n as f64).min(CARD_MAX).floor())
}

/// Where an arrow key goes from card `at` of `count`, where `first` is the first of the grid (the
/// cards before it stand alone) and `across` how many are in a row.
fn arrow(at: usize, count: usize, first: usize, across: usize, key: u16) -> usize {
    let last = count.saturating_sub(1);
    match key {
        123 => at.saturating_sub(1),
        124 => (at + 1).min(last),
        126 if at >= first + across => at - across,
        126 if at >= first => first.saturating_sub(1),
        126 => at.saturating_sub(1),
        125 if at < first => (at + 1).min(last),
        // Down to a shorter last row lands on its end.
        125 if (at - first) / across < (last - first) / across => (at + across).min(last),
        _ => at,
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(name), Some(&ns(label)))
}

/// The name VoiceOver reads.
fn describe(view: &NSView, label: &str) {
    let _: () = unsafe { msg_send![view, setAccessibilityLabel: &*ns(label)] };
}

fn font(size: f64, bold: bool) -> Retained<NSFont> {
    let weight = unsafe { if bold { NSFontWeightSemibold } else { NSFontWeightRegular } };
    NSFont::systemFontOfSize_weight(size, weight)
}

/// A line of text, cut short with an ellipsis after `lines`.
fn label(mtm: MainThreadMarker, size: f64, bold: bool, colour: &NSColor, lines: isize) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(ns_string!(""), mtm);
    t.setFont(Some(&font(size, bold)));
    t.setTextColor(Some(colour));
    t.setMaximumNumberOfLines(lines);
    let cell: Option<Retained<AnyObject>> = unsafe { msg_send![&*t, cell] };
    if let Some(c) = cell {
        unsafe {
            // Wrapped by word, or cut at the end when there is only one line.
            let _: () = msg_send![&*c, setLineBreakMode: if lines == 1 { 4usize } else { 0 }];
            let _: () = msg_send![&*c, setTruncatesLastVisibleLine: true];
        }
    }
    t
}

fn rounded(r: NSRect, radius: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius)
}

// ---- Views ----

thread_local!(static ROOT: OnceCell<Retained<Root>> = const { OnceCell::new() });

fn root() -> Option<Retained<Root>> {
    ROOT.with(|r| r.get().cloned())
}

define_class!(
    // SAFETY: NSButton allows subclasses, and this has no Drop.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    /// A button that takes the keyboard whether or not the system's full keyboard access is on.
    struct KeyButton;

    impl KeyButton {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                36 | 76 | 49 => unsafe { self.performClick(None) },
                _ => {
                    if let Some(r) = root() {
                        if !r.key(event, Some(1)) {
                            let _: () = unsafe { msg_send![super(self), keyDown: event] };
                        }
                    }
                }
            }
        }
    }
);

fn button(mtm: MainThreadMarker, title: &str, target: &AnyObject, action: Sel, label: &str) -> Retained<KeyButton> {
    let b: Retained<KeyButton> = unsafe { msg_send![super(KeyButton::alloc(mtm).set_ivars(())), initWithFrame: NSRect::ZERO] };
    b.setTitle(&ns(title));
    b.setBezelStyle(NSBezelStyle::Push);
    unsafe {
        b.setTarget(Some(target));
        b.setAction(Some(action));
    }
    describe(&b, label);
    b
}

/// The button most likely wanted, in the theme's colours. AppKit tints a button only in the key
/// window, and in any other draws it grey, where the theme's words would not read: so only then.
fn primary(button: &NSButton, title: &str, key: bool) {
    if !key {
        button.setBezelColor(None);
        return button.setTitle(&ns(title));
    }
    button.setBezelColor(Some(&theme::button()));
    let (font, colour) = (NSFont::systemFontOfSize(NSFont::systemFontSize()), theme::button_ink());
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let values: [&AnyObject; 2] = [&font, &colour];
    let words = unsafe { NSAttributedString::new_with_attributes(&ns(title), &NSDictionary::from_slices(&keys, &values)) };
    button.setAttributedTitle(&words);
}

struct CardData {
    /// Its place in the order of the keyboard.
    slot: usize,
    wide: bool,
    item: Item,
    hover: Cell<bool>,
    focused: Cell<bool>,
    resume: OnceCell<Retained<NSButton>>,
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CardData]
    /// One book: cover, title and how far it has been read.
    struct Card;

    impl Card {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            self.paint();
        }

        // The whole card is one target, but for its button.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, at: NSPoint) -> Option<Retained<NSView>> {
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: at] };
            hit.map(|h| if h.downcast_ref::<NSButton>().is_some() { h } else { Retained::into_super(self.retain_self()) })
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            if at.x >= 0.0 && at.y >= 0.0 && at.x <= b.size.width && at.y <= b.size.height {
                self.open();
            }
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
                36 | 76 | 49 => self.open(),
                _ => {
                    let used = root().is_some_and(|r| r.key(event, Some(2 + self.ivars().slot)));
                    if !used {
                        let _: () = unsafe { msg_send![super(self), keyDown: event] };
                    }
                }
            }
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            Some(self.context_menu())
        }

        #[unsafe(method(resume:))]
        fn resume(&self, _sender: Option<&AnyObject>) {
            self.open();
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn press(&self) -> Bool {
            self.open();
            Bool::YES
        }

        #[unsafe(method(accessibilityPerformShowMenu))]
        fn show_menu(&self) -> Bool {
            let at = NSPoint::new(self.bounds().size.width / 2.0, self.bounds().size.height / 2.0);
            self.context_menu().popUpMenuPositioningItem_atLocation_inView(None, at, Some(self));
            Bool::YES
        }
    }
);

impl Card {
    fn retain_self(&self) -> Retained<Card> {
        unsafe { Retained::retain(self as *const Card as *mut Card) }.expect("self")
    }

    fn open(&self) {
        if let Some(r) = root() {
            r.send(Command::Open(self.ivars().item.id.clone()));
        }
    }

    fn context_menu(&self) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        let Some(r) = root() else { return menu };
        let id = ns(&self.ivars().item.id);
        for (title, action) in card_menu(!self.ivars().item.url.is_empty()) {
            let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&ns(title), Some(action), ns_string!("")) };
            unsafe {
                item.setTarget(Some(&r));
                item.setRepresentedObject(Some(&id));
            }
        }
        menu
    }

    fn new(mtm: MainThreadMarker, frame: NSRect, slot: usize, wide: bool, item: Item) -> Retained<Card> {
        let data = CardData { slot, wide, item: item.clone(), hover: Cell::new(false), focused: Cell::new(false), resume: OnceCell::new() };
        let card: Retained<Card> = unsafe { msg_send![super(Card::alloc(mtm).set_ivars(data)), initWithFrame: frame] };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(&card), None) };
        card.addTrackingArea(&area);

        let title = label(mtm, if wide { style::WIDE_SIZE } else { style::BOOK_SIZE }, true, &style::bright(), 2);
        title.setFont(Some(&theme::serif(if wide { style::WIDE_SIZE } else { style::BOOK_SIZE })));
        title.setStringValue(&ns(&item.title));
        let detail = label(mtm, style::DETAIL_SIZE, false, &style::detail(), 1);
        detail.setStringValue(&ns(&item.detail()));
        let cover = card.cover_box();
        if wide {
            let x = cover.origin.x + cover.size.width + style::INSET * 1.5;
            let w = frame.size.width - x - style::INSET;
            title.setFrame(rect(x, style::INSET + 2.0, w, 44.0));
            detail.setFrame(rect(x, style::INSET + 50.0, w, 16.0));
            let (bw, bh) = style::RESUME;
            let resume = unsafe { NSButton::buttonWithTitle_target_action(&ns(style::RESUME_TITLE), Some(&card), Some(sel!(resume:)), mtm) };
            resume.setFrame(rect(x - 4.0, frame.size.height - style::INSET - bh, bw, bh));
            describe(&resume, &format!("{} {}", style::RESUME_TITLE, item.title));
            card.addSubview(&resume);
            let _ = card.ivars().resume.set(resume);
        } else {
            let w = frame.size.width - 2.0 * style::INSET;
            let y = cover.origin.y + cover.size.height + 6.0;
            title.setFrame(rect(style::INSET - 2.0, y, w + 4.0, 34.0));
            detail.setFrame(rect(style::INSET - 2.0, y + 36.0, w + 4.0, 15.0));
        }
        card.addSubview(&title);
        card.addSubview(&detail);
        if item.cover.is_none() && item.url.is_empty() {
            let words = label(mtm, style::PLACEHOLDER_SIZE, false, &style::detail(), 5);
            words.setStringValue(&ns(&item.title));
            words.setAlignment(NSTextAlignment::Center);
            words.setFrame(rect(cover.origin.x + 6.0, cover.origin.y + 10.0, cover.size.width - 12.0, cover.size.height - 20.0));
            card.addSubview(&words);
        }
        card.setAccessibilityElement(true);
        // The constant for this is in a part of AppKit not otherwise needed.
        let _: () = unsafe { msg_send![&*card, setAccessibilityRole: ns_string!("AXButton")] };
        describe(&card, &format!("{}, {}", item.title, item.detail()));
        card.setToolTip(Some(&ns(&item.title)));
        card
    }

    fn cover_box(&self) -> NSRect {
        let b = self.bounds().size;
        let i = style::INSET;
        if self.ivars().wide {
            let w = if b.width < style::NARROW / 1.6 { style::WIDE_COVER_NARROW } else { style::WIDE_COVER };
            rect(i, i, w, b.height - 2.0 * i)
        } else {
            let w = b.width - 2.0 * i;
            rect(i, i, w, (w * style::COVER_SHAPE).floor())
        }
    }

    fn paint(&self) {
        let data = self.ivars();
        let b = self.bounds();
        let edge = rect(style::RING / 2.0, style::RING / 2.0, b.size.width - style::RING, b.size.height - style::RING);
        if data.wide {
            style::card().setFill();
            rounded(edge, style::RADIUS).fill();
            style::line().setStroke();
            rounded(edge, style::RADIUS).stroke();
        }
        if data.hover.get() {
            style::hover().setFill();
            rounded(edge, style::RADIUS).fill();
        }
        let space = self.cover_box();
        let image = data.item.cover.as_deref().and_then(|p| root()?.image(p));
        let size = image.as_ref().map(|i| i.size()).filter(|s| s.width > 0.0 && s.height > 0.0);
        // Fitted into its box, standing on the box's floor.
        let shown = size.map_or(space, |s| {
            let k = (space.size.width / s.width).min(space.size.height / s.height);
            let (w, h) = (s.width * k, s.height * k);
            rect(space.origin.x + (space.size.width - w) / 2.0, space.origin.y + space.size.height - h, w, h)
        });
        let outline = rounded(shown, style::COVER_RADIUS);
        match image {
            Some(image) => {
                NSGraphicsContext::saveGraphicsState_class();
                outline.addClip();
                let _: () = unsafe {
                    msg_send![&*image, drawInRect: shown, fromRect: NSRect::ZERO, operation: NSCompositingOperation::SourceOver,
                        fraction: if data.item.missing { 0.35f64 } else { 1.0 }, respectFlipped: true, hints: None::<&AnyObject>]
                };
                NSGraphicsContext::restoreGraphicsState_class();
            }
            None if data.item.url.is_empty() => {
                style::placeholder().setFill();
                outline.fill();
            }
            None => {
                article_cover(&data.item, shown, &outline, data.wide);
            }
        }
        style::line().setStroke();
        outline.stroke();

        let (x, y, w) = if data.wide {
            let x = space.origin.x + space.size.width + style::INSET * 1.5;
            (x, style::INSET + 72.0, (b.size.width - x - style::INSET).min(360.0))
        } else {
            (style::INSET, b.size.height - style::INSET + 2.0, space.size.width)
        };
        style::track().setFill();
        rounded(rect(x, y, w, style::BAR), style::BAR / 2.0).fill();
        if data.item.begun && data.item.progress > 0.0 {
            style::filled().setFill();
            rounded(rect(x, y, (w * data.item.progress).max(style::BAR), style::BAR), style::BAR / 2.0).fill();
        }
        if data.focused.get() {
            style::ring().setStroke();
            let ring = rounded(edge, style::RADIUS);
            ring.setLineWidth(style::RING);
            ring.stroke();
        }
    }
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    /// What scrolls.
    struct Sheet;

    impl Sheet {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }
    }
);

struct Parts {
    title: Retained<NSTextField>,
    search: Retained<NSSearchField>,
    add: Retained<KeyButton>,
    scroll: Retained<NSScrollView>,
    sheet: Retained<Sheet>,
    continuing: Retained<NSTextField>,
    all: Retained<NSTextField>,
    nothing: Retained<NSTextField>,
    message: Retained<NSTextField>,
    icon: Retained<NSImageView>,
    empty: Retained<NSTextField>,
    hint: Retained<NSTextField>,
    empty_add: Retained<KeyButton>,
    link: Retained<KeyButton>,
    empty_link: Retained<KeyButton>,
    /// The row a link is pasted into, and what is wrong with it.
    field: Retained<NSTextField>,
    submit: Retained<KeyButton>,
    cancel: Retained<KeyButton>,
    problem: Retained<NSTextField>,
    stop: Retained<KeyButton>,
}

#[derive(Default)]
struct Shown {
    state: State,
    query: String,
    /// The cards there would be, in the keyboard's order: where each goes and which book it is.
    slots: Vec<(NSRect, usize)>,
    /// The first of the grid among them, and how many go across.
    first: usize,
    across: usize,
    /// Those made: only the ones near what is visible.
    cards: HashMap<usize, Retained<Card>>,
}

struct Data {
    /// The row for a link is open.
    linking: std::cell::Cell<bool>,
    send: Box<dyn Fn(Command)>,
    parts: OnceCell<Parts>,
    shown: RefCell<Shown>,
    /// Covers decoded, the latest used at the end.
    images: RefCell<Vec<(PathBuf, Retained<NSImage>)>>,
}

/// Decoded covers kept: more than a wide window shows.
const IMAGES: usize = 72;

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Data]
    struct Root;

    impl Root {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(setFrameSize:))]
        fn set_size(&self, size: NSSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.layout_parts();
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            style::background().setFill();
            NSBezierPath::fillRect(self.bounds());
            if self.ivars().shown.try_borrow().is_ok_and(|s| s.state.books.is_empty()) {
                let path = rounded(self.drop_area(), style::DROP_RADIUS);
                let dashes = [style::DASH.0, style::DASH.1];
                unsafe { path.setLineDash_count_phase(dashes.as_ptr(), 2, 0.0) };
                path.setLineWidth(1.5);
                style::line().setStroke();
                path.stroke();
            }
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.key(event, None) {
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(add:))]
        fn add(&self, _sender: Option<&AnyObject>) {
            self.send(Command::Add);
        }

        #[unsafe(method(link:))]
        fn link(&self, _sender: Option<&AnyObject>) {
            self.link_row(true);
        }
        #[unsafe(method(submit:))]
        fn submit(&self, _sender: Option<&AnyObject>) {
            let Some(p) = self.ivars().parts.get() else { return };
            self.send(Command::Link(p.field.stringValue().to_string()));
        }
        #[unsafe(method(cancelLink:))]
        fn cancel_link(&self, _sender: Option<&AnyObject>) {
            self.link_row(false);
        }
        #[unsafe(method(stopFetch:))]
        fn stop_fetch(&self, _sender: Option<&AnyObject>) {
            self.send(Command::CancelFetch);
        }
        /// ⌘V with nothing being typed into: a single link on the pasteboard is taken as one to add.
        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            let text = NSPasteboard::generalPasteboard().stringForType(unsafe { NSPasteboardTypeString });
            if let Some(link) = text.and_then(|t| one_link(&t.to_string())) {
                self.send(Command::Link(link));
            }
        }
        #[unsafe(method(scrolled:))]
        fn scrolled(&self, _note: &NSNotification) {
            // A card scrolled from under the pointer is not told. AppKit can call this from inside a
            // change of ours, so it asks rather than insists.
            let cards: Vec<Retained<Card>> = self.ivars().shown.try_borrow().map(|s| s.cards.values().cloned().collect()).unwrap_or_default();
            for card in cards {
                if card.ivars().hover.replace(false) {
                    card.setNeedsDisplay(true);
                }
            }
            self.realize();
        }

        #[unsafe(method(controlTextDidChange:))]
        fn typed(&self, _note: &NSNotification) {
            self.searched();
        }

        #[unsafe(method(search:))]
        fn search(&self, _sender: Option<&AnyObject>) {
            self.searched();
        }

        // Tab, Down and Return in the search field.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, control: &NSControl, _text: &NSText, command: Sel) -> Bool {
            // Return and Esc in the link's row.
            if self.ivars().parts.get().is_some_and(|p| std::ptr::eq(control, &**p.field as &NSControl)) {
                if command == sel!(insertNewline:) {
                    if let Some(p) = self.ivars().parts.get() {
                        self.send(Command::Link(p.field.stringValue().to_string()));
                    }
                } else if command == sel!(cancelOperation:) {
                    self.link_row(false);
                } else {
                    return Bool::NO;
                }
                return Bool::YES;
            }
            let count = self.ivars().shown.borrow().slots.len();
            if command == sel!(insertTab:) {
                self.focus(1);
            } else if command == sel!(insertBacktab:) {
                self.focus(1 + count);
            } else if command == sel!(moveDown:) && count > 0 {
                self.focus(2);
            } else if command == sel!(insertNewline:) && count > 0 {
                let shown = self.ivars().shown.borrow();
                let book = shown.slots.get(shown.first).map(|s| shown.state.books[s.1].id.clone());
                drop(shown);
                if let Some(id) = book {
                    self.send(Command::Open(id));
                }
            } else {
                return Bool::NO;
            }
            Bool::YES
        }

        #[unsafe(method(menuOpen:))]
        fn menu_open(&self, sender: &NSMenuItem) {
            if let Some(id) = represented(sender) {
                self.send(Command::Open(id));
            }
        }
        #[unsafe(method(menuCopy:))]
        fn menu_copy(&self, sender: &NSMenuItem) {
            if let Some(id) = represented(sender) {
                self.send(Command::CopyLink(id));
            }
        }
        #[unsafe(method(menuAgain:))]
        fn menu_again(&self, sender: &NSMenuItem) {
            if let Some(id) = represented(sender) {
                self.send(Command::Again(id));
            }
        }
        #[unsafe(method(menuOriginal:))]
        fn menu_original(&self, sender: &NSMenuItem) {
            if let Some(id) = represented(sender) {
                self.send(Command::Original(id));
            }
        }
        #[unsafe(method(menuShow:))]
        fn menu_show(&self, sender: &NSMenuItem) {
            if let Some(id) = represented(sender) {
                self.send(Command::Reveal(id));
            }
        }
        #[unsafe(method(menuRemove:))]
        fn menu_remove(&self, sender: &NSMenuItem) {
            if let Some(id) = represented(sender) {
                self.send(Command::Remove(id));
            }
        }
    }
);

/// The book a menu item stands for.
pub fn represented(item: &NSMenuItem) -> Option<String> {
    item.representedObject()?.downcast_ref::<NSString>().map(|s| s.to_string())
}

/// The text as a link, if it is one http or https link and nothing else.
pub fn one_link(text: &str) -> Option<String> {
    let t = text.trim();
    let low = t.to_ascii_lowercase();
    ((low.starts_with("http://") || low.starts_with("https://")) && t.len() <= 2000 && !t.contains(char::is_whitespace)).then(|| t.to_string())
}

/// The card of an article with no picture: its site and title on a colour that is the site's own.
fn article_cover(item: &Item, at: NSRect, outline: &NSBezierPath, wide: bool) {
    // The same site always gets the same one.
    let hash = item.site.bytes().chain(item.url.bytes().take(if item.site.is_empty() { 60 } else { 0 })).fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    theme::colour(theme::COVERS[hash as usize % theme::COVERS.len()]).setFill();
    outline.fill();
    let inset = if wide { 8.0 } else { 12.0 };
    let words = |text: &str, font: Retained<NSFont>, alpha: f64, r: NSRect| {
        let colour = NSColor::whiteColor().colorWithAlphaComponent(alpha);
        let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
        let values: [&AnyObject; 2] = [&font, &colour];
        let attributes = NSDictionary::from_slices(&keys, &values);
        let options = NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::TruncatesLastVisibleLine;
        unsafe { ns(text).drawWithRect_options_attributes_context(r, options, Some(&attributes), None) };
    };
    let (w, h) = (at.size.width - 2.0 * inset, at.size.height - 2.0 * inset);
    let size = if wide { 10.0 } else { 15.0 };
    words(&item.site.to_uppercase(), font(if wide { 7.0 } else { 9.0 }, true), 0.75, rect(at.origin.x + inset, at.origin.y + inset, w, if wide { 10.0 } else { 26.0 }));
    let top = if wide { 22.0 } else { 40.0 };
    words(&item.title, theme::serif(size), 1.0, rect(at.origin.x + inset, at.origin.y + top, w, (h - top + inset).max(0.0)));
}

impl Root {
    fn link_row(&self, open: bool) {
        let Some(p) = self.ivars().parts.get() else { return };
        let was = self.ivars().linking.replace(open);
        if !was || !open {
            p.field.setStringValue(ns_string!(""));
            p.problem.setStringValue(ns_string!(""));
        }
        self.layout_parts();
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(if open { &p.field as &NSResponder } else { self }));
        }
    }

    fn send(&self, c: Command) {
        (self.ivars().send)(c);
    }

    fn image(&self, path: &Path) -> Option<Retained<NSImage>> {
        let found = {
            let mut images = self.ivars().images.borrow_mut();
            images.iter().position(|(p, _)| p == path).map(|i| images.remove(i).1)
        };
        let image = match found {
            Some(i) => i,
            None => NSImage::initWithContentsOfFile(NSImage::alloc(), &ns(path.to_str()?))?,
        };
        let mut images = self.ivars().images.borrow_mut();
        if images.len() >= IMAGES {
            images.remove(0);
        }
        images.push((path.into(), image.clone()));
        Some(image)
    }

    fn drop_area(&self) -> NSRect {
        let b = self.bounds().size;
        let (w, h) = (style::DROP.0.min(b.width - 2.0 * style::PAD_NARROW), style::DROP.1.min(b.height - 2.0 * style::PAD_NARROW));
        rect(((b.width - w) / 2.0).floor(), ((b.height - h) / 2.0).floor().max(style::TOP + style::ROW), w, h)
    }

    fn searched(&self) {
        let Some(parts) = self.ivars().parts.get() else { return };
        let query = parts.search.stringValue().to_string();
        if self.ivars().shown.borrow().query != query {
            self.ivars().shown.borrow_mut().query = query;
            self.layout_parts();
            parts.scroll.contentView().scrollToPoint(NSPoint::ZERO);
            parts.scroll.reflectScrolledClipView(&parts.scroll.contentView());
            self.realize();
        }
    }

    /// Places everything for the size there is now.
    ///
    /// AppKit answers some changes at once, by calling back into here (a shorter list moves the
    /// scroll), so what is to be shown is worked out first and `shown` let go before any view is
    /// touched.
    fn layout_parts(&self) {
        let Some(p) = self.ivars().parts.get() else { return };
        use style::*;
        let size = self.bounds().size;
        let narrow = size.width < NARROW;
        let pad = if narrow { PAD_NARROW } else { PAD };
        let content = (size.width - 2.0 * pad).min(CONTENT).max(1.0);
        let left = ((size.width - content) / 2.0).floor();
        // The card with the keyboard, to give it back.
        let had = self.focused_book();

        let (empty, message, failed, last, none, old, y, back) = {
            let mut guard = self.ivars().shown.borrow_mut();
            let shown = &mut *guard;
            let query = shown.query.trim();
            let found: Vec<usize> = (0..shown.state.books.len()).filter(|&i| library::matches(query, &shown.state.books[i].title, &shown.state.books[i].name) || library::matches(query, &shown.state.books[i].site, "")).collect();
            // The last one opened, unless something is being looked for.
            let last = if query.is_empty() { shown.state.books.iter().position(|b| b.begun && !b.missing) } else { None };
            shown.slots.clear();
            let old: Vec<Retained<Card>> = shown.cards.drain().map(|c| c.1).collect();
            let mut y = 0.0;
            if let Some(book) = last {
                shown.slots.push((rect(left, y + HEADING, content.min(WIDE_MAX), WIDE), book));
                y += HEADING + WIDE + SECTION;
            }
            shown.first = shown.slots.len();
            let all = y;
            y += HEADING;
            let (across, width) = columns(content);
            shown.across = across;
            let height = INSET + ((width - 2.0 * INSET) * COVER_SHAPE).floor() + CARD_TEXT;
            for (n, &book) in found.iter().enumerate() {
                let (row, column) = (n / across, n % across);
                shown.slots.push((rect(left + column as f64 * (width + GAP), y + row as f64 * (height + ROW_GAP), width, height), book));
            }
            y += found.len().div_ceil(across) as f64 * (height + ROW_GAP) + SECTION;
            let back = had.and_then(|(wide, id)| {
                let at = shown.slots.iter().enumerate().position(|(k, s)| (k < shown.first) == wide && shown.state.books[s.1].id == id);
                at.or_else(|| shown.slots.iter().position(|s| shown.state.books[s.1].id == id))
            });
            let message = shown.state.error.clone().or_else(|| shown.state.status.clone());
            (shown.state.books.is_empty(), message, shown.state.error.is_some(), last, (found.is_empty(), all), old, y, back)
        };

        for card in old {
            card.removeFromSuperview();
        }
        let linking = self.ivars().linking.get();
        let fetching = self.ivars().shown.borrow().state.fetching;
        for v in [&**p.search as &NSView, &p.add, &p.link, &p.scroll] {
            v.setHidden(empty);
        }
        for v in [&**p.field as &NSView, &p.submit, &p.cancel] {
            v.setHidden(!linking);
        }
        p.problem.setHidden(!linking || p.problem.stringValue().length() == 0);
        for v in [&**p.icon as &NSView, &p.empty, &p.hint, &p.empty_add, &p.empty_link] {
            v.setHidden(!empty);
        }
        let add = if narrow { ADD_NARROW } else { ADD };
        p.add.setTitle(&ns(if narrow { "" } else { ADD_TITLE }));
        p.add.setImagePosition(if narrow { NSCellImagePosition::ImageOnly } else { NSCellImagePosition::ImageLeading });
        p.link.setTitle(&ns(if narrow { "" } else { LINK_TITLE }));
        p.link.setImagePosition(if narrow { NSCellImagePosition::ImageOnly } else { NSCellImagePosition::ImageLeading });
        let wide = if narrow { add } else { add + 8.0 };
        let buttons = add + wide + 8.0;
        p.title.setFrame(rect(left, TOP, content - buttons - 8.0, ROW));
        p.add.setFrame(rect(left + content - add, TOP, add, ROW));
        p.link.setFrame(rect(left + content - buttons, TOP, wide, ROW));
        let header = if narrow && !empty {
            p.search.setFrame(rect(left, TOP + ROW + 8.0, content, 28.0));
            TOP + 2.0 * ROW + 8.0 + UNDER_HEADER
        } else {
            p.search.setFrame(rect(left + content - buttons - 12.0 - SEARCH.min(content - buttons - 120.0), TOP + 2.0, SEARCH.min(content - buttons - 120.0), 28.0));
            TOP + ROW + UNDER_HEADER
        };
        // The link's row goes under the header, and at the top when there is nothing else.
        let top = if empty { TOP } else { header - UNDER_HEADER + 8.0 };
        let row = if content < 420.0 { content } else { content.min(560.0) };
        let x = if empty { left + (content - row) / 2.0 } else { left };
        p.field.setFrame(rect(x, top + 4.0, row - 148.0, 24.0));
        p.submit.setFrame(rect(x + row - 142.0, top, 62.0, ROW));
        p.cancel.setFrame(rect(x + row - 78.0, top, 78.0, ROW));
        p.problem.setFrame(rect(x + 2.0, top + ROW + 2.0, row, 16.0));
        let header = if linking && !empty { top + ROW + 24.0 } else { header };
        let foot = if message.is_some() { MESSAGE } else { 0.0 };
        p.message.setHidden(message.is_none());
        p.message.setStringValue(&ns(message.as_deref().unwrap_or("")));
        p.message.setTextColor(Some(&*if failed { error() } else { detail() }));
        p.message.setFrame(rect(pad, size.height - foot + 6.0, size.width - 2.0 * pad, 16.0));
        p.stop.setHidden(!fetching || message.is_none());
        p.stop.setFrame(rect(size.width - pad - 70.0, size.height - foot + 3.0, 70.0, 22.0));

        let area = self.drop_area();
        let middle = area.origin.y + area.size.height / 2.0;
        p.icon.setFrame(rect(area.origin.x, middle - 80.0, area.size.width, DROP_ICON));
        p.empty.setFrame(rect(area.origin.x + 8.0, middle - 24.0, area.size.width - 16.0, 24.0));
        p.hint.setFrame(rect(area.origin.x + 8.0, middle + 6.0, area.size.width - 16.0, 18.0));
        let both = area.origin.x + (area.size.width - 2.0 * ADD - 16.0) / 2.0;
        p.empty_add.setFrame(rect(both, middle + 34.0, ADD, ROW));
        p.empty_link.setFrame(rect(both + ADD + 8.0, middle + 34.0, ADD + 8.0, ROW));

        p.continuing.setHidden(last.is_none());
        p.continuing.setFrame(rect(left, 4.0, content, 18.0));
        let (nothing, all) = none;
        let articles = self.ivars().shown.borrow().state.books.iter().any(|b| !b.url.is_empty());
        p.all.setStringValue(&NSString::from_str(if articles { style::ALL_BOTH } else { style::ALL }));
        p.all.setHidden(nothing);
        p.all.setFrame(rect(left, all + 4.0, content, 18.0));
        p.nothing.setHidden(!nothing);
        p.nothing.setFrame(rect(left, all + 40.0, content, 20.0));
        p.scroll.setFrame(rect(0.0, header, size.width, (size.height - header - foot).max(0.0)));
        let visible = p.scroll.contentSize().height;
        p.sheet.setFrame(rect(0.0, 0.0, size.width, y.max(visible)));
        self.setNeedsDisplay(true);
        self.realize();
        if let Some(k) = back {
            self.focus(2 + k);
        }
    }

    /// Makes the cards near what is visible, and drops the rest.
    fn realize(&self) {
        let Some(p) = self.ivars().parts.get() else { return };
        let clip = p.scroll.contentView().bounds();
        let (top, bottom) = (clip.origin.y - clip.size.height / 2.0, clip.origin.y + clip.size.height * 1.5);
        let holder = self.window().and_then(|w| w.firstResponder());
        let (gone, wanted) = {
            let Ok(mut guard) = self.ivars().shown.try_borrow_mut() else { return };
            let shown = &mut *guard;
            let near = |k: usize| shown.slots.get(k).is_some_and(|s| s.0.origin.y + s.0.size.height >= top && s.0.origin.y <= bottom);
            let mut gone = vec![];
            shown.cards.retain(|&k, card| {
                let held = holder.as_ref().is_some_and(|h| std::ptr::eq(&**h as *const NSResponder, (&***card as &NSResponder) as *const _));
                let keep = near(k) || held;
                if !keep {
                    gone.push(card.clone());
                }
                keep
            });
            let wanted: Vec<(usize, NSRect, bool, Item)> = (0..shown.slots.len())
                .filter(|&k| near(k) && !shown.cards.contains_key(&k))
                .map(|k| (k, shown.slots[k].0, k < shown.first, shown.state.books[shown.slots[k].1].clone()))
                .collect();
            (gone, wanted)
        };
        for card in gone {
            card.removeFromSuperview();
        }
        for (k, frame, wide, item) in wanted {
            let card = Card::new(self.mtm(), frame, k, wide, item);
            // Kept before it is shown, so that a call back from showing it does not make another.
            let new = self.ivars().shown.try_borrow_mut().is_ok_and(|mut s| {
                let new = s.slots.get(k).is_some_and(|slot| slot.0 == frame) && !s.cards.contains_key(&k);
                if new {
                    s.cards.insert(k, card.clone());
                }
                new
            });
            if new {
                p.sheet.addSubview(&card);
            }
        }
    }

    /// Which card has the keyboard: whether it is the wide one, and its book.
    fn focused_book(&self) -> Option<(bool, String)> {
        let holder = self.window()?.firstResponder()?;
        let card = holder.downcast_ref::<Card>()?;
        Some((card.ivars().wide, card.ivars().item.id.clone()))
    }

    /// Gives the keyboard to the search field (0), the Add button (1) or card `n - 2`.
    fn focus(&self, n: usize) {
        let Some(p) = self.ivars().parts.get() else { return };
        let Some(window) = self.window() else { return };
        if self.ivars().shown.borrow().state.books.is_empty() {
            window.makeFirstResponder(Some(&p.empty_add));
            return;
        }
        let count = self.ivars().shown.borrow().slots.len();
        match n % (count + 2) {
            0 => {
                window.makeFirstResponder(Some(&p.search));
            }
            1 => {
                window.makeFirstResponder(Some(&p.add));
            }
            k => {
                let Some(frame) = self.ivars().shown.borrow().slots.get(k - 2).map(|s| s.0) else { return };
                // With its heading, when it is in the first row.
                let top = (frame.origin.y - style::HEADING).max(0.0);
                p.sheet.scrollRectToVisible(rect(frame.origin.x, top, frame.size.width, frame.origin.y + frame.size.height - top));
                self.realize();
                let card = self.ivars().shown.borrow().cards.get(&(k - 2)).cloned();
                if let Some(c) = card {
                    window.makeFirstResponder(Some(&c));
                }
            }
        }
    }

    /// Tab and arrows, from the place in the ring of whatever has the keyboard. True if used.
    fn key(&self, event: &NSEvent, at: Option<usize>) -> bool {
        let held = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option;
        if event.modifierFlags().intersects(held) {
            return false;
        }
        let code = event.keyCode();
        let (count, first, across) = {
            let s = self.ivars().shown.borrow();
            (s.slots.len(), s.first, s.across)
        };
        match code {
            48 => {
                let back = event.modifierFlags().contains(NSEventModifierFlags::Shift);
                let ring = count + 2;
                let next = match at {
                    Some(n) => (n + if back { ring - 1 } else { 1 }) % ring,
                    None => {
                        if back { ring - 1 } else { 0 }
                    }
                };
                self.focus(next);
            }
            123..=126 if count > 0 => match at {
                Some(n) if n >= 2 => self.focus(2 + arrow(n - 2, count, first, across.max(1), code)),
                _ => self.focus(2),
            },
            _ => return false,
        }
        true
    }
}

// ---- The page, from outside ----

pub struct Home(Retained<Root>);

impl Home {
    /// The window has become the key one, or stopped being it.
    pub fn key(&self, key: bool) {
        if let Some(p) = self.0.ivars().parts.get() {
            primary(&p.empty_add, style::ADD_TITLE, key);
            primary(&p.submit, style::LINK_ADD, key);
        }
    }

    /// Over the whole of `parent`, above what is in it already.
    pub fn new(mtm: MainThreadMarker, parent: &NSView, send: Box<dyn Fn(Command)>) -> Home {
        let data = Data { linking: Default::default(), send, parts: OnceCell::new(), shown: RefCell::default(), images: RefCell::default() };
        let frame = parent.bounds();
        let root: Retained<Root> = unsafe { msg_send![super(Root::alloc(mtm).set_ivars(data)), initWithFrame: frame] };
        root.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);

        let title = label(mtm, style::TITLE_SIZE, true, &style::bright(), 1);
        title.setStringValue(&ns(style::LIBRARY));
        let search = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), NSRect::ZERO);
        search.setPlaceholderString(Some(&ns(style::SEARCH_HINT)));
        describe(&search, style::SEARCH_HINT);
        let _: () = unsafe { msg_send![&*search, setDelegate: &*root] };
        unsafe {
            search.setTarget(Some(&root));
            search.setAction(Some(sel!(search:)));
        }
        let add = button(mtm, style::ADD_TITLE, &root, sel!(add:), style::ADD_TITLE);
        add.setImage(symbol(style::ADD_SYMBOL, style::ADD_TITLE).as_deref());

        let sheet: Retained<Sheet> = unsafe { msg_send![super(Sheet::alloc(mtm).set_ivars(())), initWithFrame: NSRect::ZERO] };
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::ZERO);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setDocumentView(Some(&sheet));
        let clip = scroll.contentView();
        clip.setPostsBoundsChangedNotifications(true);
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(&root, sel!(scrolled:), Some(NSViewBoundsDidChangeNotification), Some(&clip));
        }

        let heading = |words: &str| {
            let t = label(mtm, style::HEADING_SIZE, true, &style::detail(), 1);
            t.setStringValue(&ns(words));
            sheet.addSubview(&t);
            t
        };
        let (continuing, all, nothing) = (heading(style::CONTINUE), heading(style::ALL), heading(style::NO_MATCH));
        nothing.setAlignment(NSTextAlignment::Center);

        let message = label(mtm, style::DETAIL_SIZE, false, &style::detail(), 1);
        message.setAlignment(NSTextAlignment::Center);
        let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), NSRect::ZERO);
        icon.setImage(symbol(style::DROP_SYMBOL, style::EMPTY).as_deref());
        let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(style::DROP_ICON * 0.8, unsafe { NSFontWeightRegular });
        icon.setSymbolConfiguration(Some(&config));
        icon.setContentTintColor(Some(&style::detail()));
        let centred = |words: &str, size: f64, bold: bool, colour: &NSColor| {
            let t = label(mtm, size, bold, colour, 1);
            t.setStringValue(&ns(words));
            t.setAlignment(NSTextAlignment::Center);
            t
        };
        let empty = centred(style::EMPTY, style::WIDE_SIZE, true, &style::bright());
        empty.setFont(Some(&theme::serif(style::WIDE_SIZE)));
        let hint = centred(style::EMPTY_HINT, style::HEADING_SIZE, false, &style::detail());
        let empty_add = button(mtm, style::ADD_TITLE, &root, sel!(add:), style::ADD_TITLE);

        let link = button(mtm, style::LINK_TITLE, &root, sel!(link:), style::LINK_TITLE);
        link.setImage(symbol(style::LINK_SYMBOL, style::LINK_TITLE).as_deref());
        let empty_link = button(mtm, style::LINK_TITLE, &root, sel!(link:), style::LINK_TITLE);
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::ZERO);
        field.setPlaceholderString(Some(&ns(style::LINK_HINT)));
        field.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
        field.setUsesSingleLineMode(true);
        describe(&field, style::LINK_HINT);
        let _: () = unsafe { msg_send![&*field, setDelegate: &*root] };
        let submit = button(mtm, style::LINK_ADD, &root, sel!(submit:), style::LINK_ADD);
        let cancel = button(mtm, style::CANCEL, &root, sel!(cancelLink:), style::CANCEL);
        let problem = label(mtm, style::DETAIL_SIZE, false, &style::error(), 1);
        let stop = button(mtm, style::CANCEL, &root, sel!(stopFetch:), style::CANCEL);
        stop.setControlSize(NSControlSize::Small);
        for v in [&**title as &NSView, &search, &add, &scroll, &message, &icon, &empty, &hint, &empty_add, &link, &empty_link, &field, &submit, &cancel, &problem, &stop] {
            root.addSubview(v);
        }
        let _ = root.ivars().parts.set(Parts { title, search, add, scroll, sheet, continuing, all, nothing, message, icon, empty, hint, empty_add, link, empty_link, field, submit, cancel, problem, stop });
        parent.addSubview(&root);
        ROOT.with(|r| {
            let _ = r.set(root.clone());
        });
        root.layout_parts();
        Home(root)
    }

    pub fn show(&self, state: State) {
        if self.0.ivars().shown.borrow().state == state {
            return;
        }
        // A cover drawn again is read again.
        self.0.ivars().shown.borrow_mut().state = state;
        self.0.layout_parts();
    }

    pub fn set_hidden(&self, hidden: bool) {
        self.0.setHidden(hidden);
    }

    /// Where the keyboard starts: the page itself, so that nothing is being typed into.
    /// Opens the row for a link, ready for typing.
    pub fn add_link(&self) {
        self.0.link_row(true);
    }

    /// Says what is wrong with the link in the row, opening it if need be.
    pub fn link_problem(&self, text: &str, link: &str) {
        self.0.link_row(true);
        if let Some(p) = self.0.ivars().parts.get() {
            p.problem.setStringValue(&ns(text));
            p.field.setStringValue(&ns(link));
        }
        self.0.layout_parts();
    }

    pub fn close_link(&self) {
        if self.0.ivars().linking.get() {
            self.0.link_row(false);
        }
    }

    pub fn take_keys(&self) {
        if let Some(w) = self.0.window() {
            w.makeFirstResponder(Some(&self.0));
        }
    }

    /// For test pictures: searches, and gives card `focus` the keyboard.
    pub fn script(&self, search: &str, focus: Option<usize>) {
        if let Some(p) = self.0.ivars().parts.get() {
            p.search.setStringValue(&ns(search));
            self.0.searched();
        }
        if let Some(n) = focus {
            self.0.focus(2 + n);
        }
    }

    /// For test runs: puts the keyboard in the search field and types.
    pub fn type_search(&self, text: &str) {
        let (Some(p), Some(w)) = (self.0.ivars().parts.get(), self.0.window()) else { return };
        w.makeFirstResponder(Some(&p.search));
        if let Some(editor) = w.firstResponder() {
            let _: () = unsafe { msg_send![&*editor, insertText: &*ns(text)] };
        }
    }

    /// For test runs: scrolls to the end of the list.
    pub fn to_bottom(&self) {
        let Some(p) = self.0.ivars().parts.get() else { return };
        self.0.displayIfNeeded();
        let y = (p.sheet.frame().size.height - p.scroll.contentSize().height).max(0.0);
        p.scroll.contentView().scrollToPoint(NSPoint::new(0.0, y));
        p.scroll.reflectScrolledClipView(&p.scroll.contentView());
        self.0.displayIfNeeded();
    }

    /// For test runs: scrolls down the list a step at a time, drawing each, then searches. Gives
    /// the slowest step and search in milliseconds, and the most cards there were at once.
    pub fn exercise(&self) -> (f64, f64, usize) {
        let Some(p) = self.0.ivars().parts.get() else { return (0.0, 0.0, 0) };
        let (mut slowest, mut most, mut y) = (0.0f64, 0, 0.0);
        let height = p.sheet.frame().size.height - p.scroll.contentSize().height;
        while y <= height {
            let start = std::time::Instant::now();
            p.scroll.contentView().scrollToPoint(NSPoint::new(0.0, y));
            p.scroll.reflectScrolledClipView(&p.scroll.contentView());
            self.0.displayIfNeeded();
            slowest = slowest.max(start.elapsed().as_secs_f64() * 1000.0);
            most = most.max(self.0.ivars().shown.borrow().cards.len());
            y += 120.0;
        }
        let mut search = 0.0f64;
        for q in ["a", "an", "zzzz", ""] {
            let start = std::time::Instant::now();
            self.script(q, None);
            self.0.displayIfNeeded();
            search = search.max(start.elapsed().as_secs_f64() * 1000.0);
        }
        (slowest, search, most)
    }
}

// ---- The title bar and the book menu ----

/// Home, the current book and its page, after the window's three buttons.
pub struct TitleBar {
    holder: Retained<NSTitlebarAccessoryViewController>,
    view: Retained<NSView>,
    home: Retained<NSButton>,
    book: Retained<NSButton>,
    page: Retained<NSTextField>,
}

impl TitleBar {
    /// `go_home` and `menu` are sent to `target`.
    pub fn new(mtm: MainThreadMarker, window: &NSWindow, target: &AnyObject, go_home: Sel, menu: Sel) -> TitleBar {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 200.0, style::TITLE_HEIGHT));
        let home = unsafe { NSButton::buttonWithTitle_target_action(ns_string!(""), Some(target), Some(go_home), mtm) };
        home.setBordered(false);
        home.setImage(symbol(style::HOME_SYMBOL, style::HOME).as_deref());
        home.setImagePosition(NSCellImagePosition::ImageOnly);
        home.setToolTip(Some(&ns(style::HOME)));
        describe(&home, style::HOME);
        let book = unsafe { NSButton::buttonWithTitle_target_action(ns_string!(""), Some(target), Some(menu), mtm) };
        book.setBordered(false);
        book.setFont(Some(&font(style::BOOK_SIZE, true)));
        book.setImage(symbol(style::CHEVRON, style::BOOKS).as_deref());
        book.setImagePosition(NSCellImagePosition::ImageTrailing);
        book.setImageHugsTitle(true);
        book.setSymbolConfiguration(Some(&NSImageSymbolConfiguration::configurationWithPointSize_weight(9.0, unsafe { NSFontWeightSemibold })));
        let _: () = unsafe { msg_send![&*book, setLineBreakMode: 4usize] };
        let page = label(mtm, style::DETAIL_SIZE, false, &style::detail(), 1);
        home.setContentTintColor(Some(&style::detail()));
        book.setContentTintColor(Some(&style::bright()));
        for v in [&**home as &NSView, &book, &page] {
            view.addSubview(v);
        }
        let holder: Retained<NSTitlebarAccessoryViewController> = unsafe { msg_send![NSTitlebarAccessoryViewController::alloc(mtm), init] };
        holder.setView(&view);
        holder.setLayoutAttribute(NSLayoutAttribute::Leading);
        window.addTitlebarAccessoryViewController(&holder);
        // Both: the holder's own flag does not take before the window is on screen.
        holder.setHidden(true);
        view.setHidden(true);
        TitleBar { holder, view, home, book, page }
    }

    pub fn show(&self, title: &str, page: &str, window: f64) {
        use style::*;
        self.page.setStringValue(&ns(page));
        self.page.sizeToFit();
        let number = self.page.frame().size.width.ceil();
        if self.book.title().to_string() != title {
            self.book.setTitle(&ns(title));
            self.book.setToolTip(Some(&ns(title)));
            describe(&self.book, &format!("{}: {title}", style::BOOKS));
        }
        let fit = self.book.intrinsicContentSize().width.ceil() + 4.0;
        let room = window - TRAFFIC_LIGHTS - HOME_BUTTON - number - 24.0;
        let book = fit.min(BOOK_MAX).min(room.max(BOOK_MIN));
        let h = TITLE_HEIGHT;
        self.home.setFrame(rect(0.0, 0.0, HOME_BUTTON, h));
        self.book.setFrame(rect(HOME_BUTTON + 4.0, 0.0, book, h));
        self.page.setFrame(rect(HOME_BUTTON + 4.0 + book + 10.0, ((h - 14.0) / 2.0).floor(), number, 14.0));
        let width = HOME_BUTTON + 4.0 + book + 10.0 + number + 4.0;
        self.view.setFrameSize(NSSize::new(width, self.view.frame().size.height.max(h)));
        self.holder.setHidden(false);
        self.view.setHidden(false);
    }

    pub fn hide(&self) {
        self.holder.setHidden(true);
        self.view.setHidden(true);
    }

    /// The book button, for the menu to hang from.
    pub fn anchor(&self) -> &NSView {
        &self.book
    }
}

/// The way back to the library in full screen, where macOS hides the title bar.
pub struct Corner(Pill);

impl Corner {
    pub fn new(mtm: MainThreadMarker, parent: &NSView, target: &AnyObject, go_home: Sel) -> Corner {
        let (w, h) = style::CORNER;
        let pill = Pill::new(mtm, w, h, h / 2.0);
        let button = unsafe { NSButton::buttonWithTitle_target_action(&ns(style::LIBRARY), Some(target), Some(go_home), mtm) };
        button.setBordered(false);
        button.setFont(Some(&font(crate::bar::style::TEXT_SIZE, false)));
        button.setImage(symbol(style::HOME_SYMBOL, style::LIBRARY).as_deref());
        button.setImagePosition(NSCellImagePosition::ImageLeading);
        button.setImageHugsTitle(true);
        button.setContentTintColor(Some(&style::text()));
        button.setFrame(rect(0.0, 0.0, w, h));
        button.setToolTip(Some(&ns(style::HOME)));
        describe(&button, style::LIBRARY);
        pill.add(&button);
        let height = parent.bounds().size.height;
        pill.outer.setFrame(rect(style::CORNER_GAP, height - style::CORNER_GAP - h, w, h));
        pill.outer.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMinYMargin);
        parent.addSubview(&pill.outer);
        Corner(pill)
    }

    pub fn show(&self, on: bool) {
        self.0.show(on);
    }
}

/// The recent books, the current one ticked, then Open File and Home.
pub fn book_menu(mtm: MainThreadMarker, books: &[Item], current: Option<&str>, target: &AnyObject, pick: Sel, open: Option<Sel>, home: Option<Sel>) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    fill_menu(mtm, &menu, books, current, target, pick, open, home);
    menu
}

#[allow(clippy::too_many_arguments)]
pub fn fill_menu(mtm: MainThreadMarker, menu: &NSMenu, books: &[Item], current: Option<&str>, target: &AnyObject, pick: Sel, open: Option<Sel>, home: Option<Sel>) {
    menu.removeAllItems();
    let add = |title: &str, action: Sel| {
        let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&ns(title), Some(action), ns_string!("")) };
        unsafe { item.setTarget(Some(target)) };
        item
    };
    for b in books.iter().filter(|b| !b.missing).take(style::RECENT) {
        let mut title: String = b.title.chars().take(style::MENU_TITLE).collect();
        if title.len() < b.title.len() {
            title.push('…');
        }
        let item = add(&title, pick);
        unsafe { item.setRepresentedObject(Some(&ns(&b.id))) };
        let progress = b.detail();
        if item.respondsToSelector(sel!(setSubtitle:)) {
            let _: () = unsafe { msg_send![&*item, setSubtitle: &*ns(&progress)] };
        } else {
            item.setTitle(&ns(&format!("{title} ({progress})")));
        }
        let small = b.cover.as_deref().and_then(Path::to_str).and_then(|p| NSImage::initWithContentsOfFile(NSImage::alloc(), &ns(p)));
        if let Some(image) = small.or_else(|| symbol(style::DROP_SYMBOL, "")) {
            let s = image.size();
            let (w, h) = style::MENU_COVER;
            let k = (w / s.width.max(1.0)).min(h / s.height.max(1.0));
            image.setSize(NSSize::new(s.width * k, s.height * k));
            item.setImage(Some(&image));
            // From macOS 27 pictures in menus are left out unless they are asked for.
            if item.respondsToSelector(sel!(setPreferredImageVisibility:)) {
                let _: () = unsafe { msg_send![&*item, setPreferredImageVisibility: 1isize] };
            }
        }
        item.setState(if current == Some(b.id.as_str()) { NSControlStateValueOn } else { NSControlStateValueOff });
    }
    if open.is_some() || home.is_some() {
        if menu.numberOfItems() > 0 {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        if let Some(a) = open {
            add(style::OPEN_FILE, a);
        }
        if let Some(a) = home {
            add(style::HOME, a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_web_link_is_taken_from_the_pasteboard() {
        assert_eq!(one_link(" https://a.example/x?y=1\n").as_deref(), Some("https://a.example/x?y=1"));
        for no in ["a.example/x", "file:///etc/hosts", "javascript:alert(1)", "https://a.example/ https://b.example/", "see https://a.example/"] {
            assert_eq!(one_link(no), None, "{no}");
        }
    }

    #[test]
    fn columns_fit_the_width() {
        assert_eq!(columns(328.0), (2, 156.0));
        assert_eq!(columns(1320.0).0, 8);
        assert_eq!(columns(100.0), (1, 100.0));
        for w in 140..1400 {
            let (n, each) = columns(f64::from(w));
            assert!(n as f64 * each + (n - 1) as f64 * style::GAP <= f64::from(w) && each <= style::CARD_MAX, "{w}");
        }
    }

    #[test]
    fn arrows_move_about_the_grid() {
        // One card above a grid of seven, three across: 0 | 1 2 3 | 4 5 6 | 7
        let go = |at, key| arrow(at, 8, 1, 3, key);
        assert_eq!((go(0, 125), go(0, 126), go(0, 123), go(0, 124)), (1, 0, 0, 1));
        assert_eq!((go(1, 126), go(3, 126), go(5, 126), go(7, 126)), (0, 0, 2, 4));
        assert_eq!((go(2, 125), go(5, 125), go(6, 125), go(7, 125), go(4, 125)), (5, 7, 7, 7, 7));
        assert_eq!((go(7, 124), go(1, 123)), (7, 0));
    }

    #[test]
    fn an_article_card_can_be_fetched_again() {
        let titles = |a| card_menu(a).into_iter().map(|e| e.0).collect::<Vec<_>>();
        assert_eq!(titles(true), [style::OPEN, style::COPY_LINK, style::ORIGINAL, style::AGAIN, style::SHOW, style::REMOVE]);
        assert_eq!(titles(false), [style::OPEN, style::SHOW, style::REMOVE]);
    }

    #[test]
    fn progress_is_worded() {
        assert_eq!(style::progress(21, 352, true), "Page 21 of 352");
        assert_eq!((style::progress(1, 352, false), style::progress(1, 0, false)), ("352 pages".into(), "Not opened yet".into()));
    }
}
