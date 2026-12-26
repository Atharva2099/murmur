//! The home page, the book button in the title bar and its menu. They show what they are told and
//! send back what was asked for; what goes where is decided in browse.rs. All of their looks are
//! in the `style` block below. Nothing here moves or is see-through, so Reduce Motion and Reduce
//! Transparency have nothing to turn off.

use crate::bar::Pill;
use crate::browse::{self, Pick, Prefs};
use crate::history;
use crate::raindrop;
use crate::shelf::{self, Entry, Filter, From, Shelf};
use crate::sidebar::{self, Act, Look, Sheet, Word};
use crate::theme;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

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
    /// Height of a header row.
    pub const ROW: f64 = 32.0;
    /// Widths of the search field and the empty page's Add button.
    pub const SEARCH: f64 = 240.0;
    pub const ADD: f64 = 112.0;
    /// The sidebar's width, its foot, and a row of the list.
    pub const SIDE: f64 = 190.0;
    pub const FOOT: f64 = 36.0;
    pub const LIST_ROW: f64 = 34.0;
    /// The buttons of the header, and the Connect panel.
    pub const ICON: f64 = 32.0;
    pub const PANEL: f64 = 132.0;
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
    pub const COVER_RADIUS: f64 = 4.0;
    /// Thickness of the progress bar.
    pub const BAR: f64 = 3.0;

    // ---- The "continue reading" card ----
    pub const WIDE: f64 = 164.0;
    pub const WIDE_MAX: f64 = 640.0;
    pub const WIDE_COVER: f64 = 104.0;
    pub const WIDE_COVER_NARROW: f64 = 72.0;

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
    /// Each of Back and Forward, and the size of their chevrons.
    pub const NAV_BUTTON: f64 = 28.0;
    pub const NAV_SYMBOL: f64 = 13.0;
    /// Their gap from the window's left edge on the full screen home page.
    pub const NAV_EDGE: f64 = 8.0;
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
    pub const BACK_SYMBOL: &str = "chevron.left";
    pub const FORWARD_SYMBOL: &str = "chevron.right";
    pub const SEARCH_SYMBOL: &str = "magnifyingglass";
    pub const LIST_SYMBOL: &str = "list.bullet";
    pub const GRID_SYMBOL: &str = "square.grid.2x2";
    pub const SIDE_SYMBOL: &str = "sidebar.left";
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
    pub const CONTINUE: &str = "Continue reading";
    pub const ALL: &str = "All books";
    pub const RESUME_TITLE: &str = "Resume";
    pub const EMPTY: &str = "Add a PDF or paste a link to start";
    pub const EMPTY_HINT: &str = "Drop files here, or";
    pub const NO_MATCH: &str = "No books match";
    pub const OPEN_FILE: &str = "Open File…";
    pub const HOME: &str = "Home";
    pub const BACK: &str = "Back";
    pub const FORWARD: &str = "Forward";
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
    pub const SEARCH_ALL: &str = "Search everything";
    pub const CONNECT: &str = "Connect";
    pub const CONNECT_WHAT: &str = "Shows your Raindrop here. Nothing in Raindrop is changed.";
    pub const GET_TOKEN: &str = "Get your token";
    pub const TOKEN_HOW: &str = "Create an app there, open it, and copy its Test token.";
    pub const TOKEN_HINT: &str = "Test token";
    pub const CONNECTING: &str = "Connecting\u{2026}";
    pub const NOT_A_TOKEN: &str = "That does not look like a token.";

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
        theme::home()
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
        theme::home_accent()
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

/// The library and Raindrop as one list, with what is needed to draw an entry of it.
#[derive(Default)]
pub struct Listing {
    pub shelf: Shelf,
    /// What the library knows of its own, by id.
    pub books: HashMap<String, Item>,
    /// Where Raindrop's covers are kept.
    pub dir: Option<PathBuf>,
    pub refused: HashSet<String>,
    pub local: bool,
}

impl Listing {
    fn item(&self, e: &Entry) -> Option<&Item> {
        self.books.get(e.book.as_deref()?)
    }

    pub fn find(&self, key: &str) -> Option<&Entry> {
        self.shelf.entries.iter().find(|e| e.key() == key)
    }

    fn face(&self, at: usize, busy: &HashSet<String>) -> Face {
        let e = &self.shelf.entries[at];
        let item = self.item(e);
        let how = shelf::open(e, &self.refused, self.local);
        let remote = self.dir.as_deref().filter(|_| !e.cover.is_empty()).map(|d| raindrop::cover_file(d, &e.cover)).filter(|p| p.exists() || item.is_none_or(|i| i.cover.is_none()));
        let fetching = e.book.is_none() && busy.contains(&e.link);
        let local = item.map(Item::detail);
        let detail = if e.from == From::Here { local.unwrap_or_default() } else { browse::detail(e, &how, local.as_deref(), fetching) };
        let title = match item {
            Some(i) if e.from == From::Here => i.title.clone(),
            _ => e.title.clone(),
        };
        let file = e.kind == shelf::Kind::Book;
        Face {
            key: e.key(),
            picture: remote.or_else(|| item.and_then(|i| i.cover.clone())),
            // With no picture: a file's card has its title in it, anything else is painted.
            painted: (!file).then(|| (e.link.clone(), if e.from == From::Here { item.map_or_else(String::new, |i| i.site.clone()) } else { e.detail.clone() })),
            mark: if e.from == From::Here && e.kind == shelf::Kind::Book { None } else { browse::mark(e, &how) },
            starred: e.starred,
            progress: e.progress,
            begun: e.begun,
            missing: item.is_some_and(|i| i.missing),
            tags: e.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "),
            site: if e.from == From::Here && file { item.map_or_else(String::new, Item::detail) } else { e.detail.clone() },
            menu: {
                let mut menu = browse::menu(e);
                if self.refused.contains(&e.link) {
                    menu.insert(1, browse::Pick::AsArticle);
                }
                menu
            },
            tint: tint(&e.link),
            title,
            detail,
        }
    }
}

/// What to show.
#[derive(Clone, Default)]
pub struct State {
    pub listing: Rc<Listing>,
    /// A fetch is on its way and can be called off, and what is said at the foot of the window.
    pub fetching: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    /// Links being fetched because their entry was opened.
    pub busy: HashSet<String>,
    pub connected: bool,
    pub raindrop: raindrop::State,
}

impl PartialEq for State {
    fn eq(&self, o: &State) -> bool {
        Rc::ptr_eq(&self.listing, &o.listing) && (self.fetching, &self.status, &self.error, &self.busy, self.connected, &self.raindrop) == (o.fetching, &o.status, &o.error, &o.busy, o.connected, &o.raindrop)
    }
}

/// What was asked for.
#[derive(Debug)]
pub enum Command {
    /// An entry, by its key.
    Open(String),
    Pick(Pick, String),
    /// A link typed or pasted.
    Link(String),
    CancelFetch,
    Add,
    /// The pictures of the cards near what is visible.
    Covers(Vec<String>),
    /// How the page is to be next time.
    Prefs(String),
    SyncNow,
    Forget,
    /// Its `Debug` does not print it.
    Connect(raindrop::Token),
    CancelConnect,
    GetToken,
    /// Another view was chosen; this is the page as it was before.
    Went(history::Page),
}

fn action(pick: Pick) -> Sel {
    match pick {
        Pick::Open => sel!(menuOpen:),
        Pick::Browser => sel!(menuBrowser:),
        Pick::CopyLink => sel!(menuCopy:),
        Pick::Original => sel!(menuOriginal:),
        Pick::Again => sel!(menuAgain:),
        Pick::AsArticle => sel!(menuAsArticle:),
        Pick::Show => sel!(menuShow:),
        Pick::Remove => sel!(menuRemove:),
        Pick::RemoveLocal => sel!(menuRemoveLocal:),
    }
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

/// A word was pressed.
pub fn act(act: Act) {
    if let Some(r) = root() {
        r.act(act);
    }
}

/// Tab and arrows from a word. True if used.
pub fn word_key(word: &Word, event: &NSEvent) -> bool {
    root().is_some_and(|r| r.word_key(word, event))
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

/// What one card shows.
#[derive(Clone, Debug)]
struct Face {
    key: String,
    /// Which cover colour, for a painted one.
    tint: usize,
    title: String,
    detail: String,
    /// A file to draw, which may not be there yet.
    picture: Option<PathBuf>,
    /// The link and site to paint a cover from; None for a file, whose card says its title.
    painted: Option<(String, String)>,
    mark: Option<(&'static str, &'static str)>,
    starred: bool,
    progress: f64,
    begun: bool,
    missing: bool,
    tags: String,
    site: String,
    menu: Vec<Pick>,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Grid,
    Wide,
    List,
}

struct CardData {
    /// Its place in the order of the keyboard.
    slot: usize,
    shape: Shape,
    face: Face,
    hover: Cell<bool>,
    focused: Cell<bool>,
    title: OnceCell<Retained<NSTextField>>,
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CardData]
    /// One entry: cover, title and how far it has been read.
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
            // The second click of a double-click is not a second opening.
            if event.clickCount() <= 1 && at.x >= 0.0 && at.y >= 0.0 && at.x <= b.size.width && at.y <= b.size.height {
                self.open();
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) {
            self.lit(true);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            self.lit(false);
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

/// Which of the cover colours is a link's own: the same every time (FNV-1a, then well mixed).
fn tint(link: &str) -> usize {
    let mut h = link.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    (h % theme::COVERS.len() as u64) as usize
}

/// The colours of a grid's cards: each its own, moved on where the one to the left or above has it.
fn apart<'a>(links: impl Iterator<Item = &'a str>, across: usize) -> Vec<usize> {
    let across = across.max(1);
    let mut out: Vec<usize> = vec![];
    for (n, link) in links.enumerate() {
        let left = (n % across > 0).then(|| out[n - 1]);
        let above = (n >= across).then(|| out[n - across]);
        let mut c = tint(link);
        while Some(c) == left || Some(c) == above {
            c = (c + 1) % theme::COVERS.len();
        }
        out.push(c);
    }
    out
}

/// The card of something with no picture: its site and title on a colour that is its link's own.
fn painted_cover(colour: usize, site: &str, title: &str, at: NSRect, outline: &NSBezierPath, shape: Shape) {
    theme::colour(theme::COVERS[colour % theme::COVERS.len()]).setFill();
    outline.fill();
    if shape == Shape::List {
        return;
    }
    let wide = shape == Shape::Wide;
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
    words(&site.to_uppercase(), font(if wide { 7.0 } else { 9.0 }, true), 0.75, rect(at.origin.x + inset, at.origin.y + inset, w, if wide { 10.0 } else { 26.0 }));
    let top = if wide { 22.0 } else { 40.0 };
    // Room is left at the foot for the mark.
    words(title, theme::serif(size), 1.0, rect(at.origin.x + inset, at.origin.y + top, w, (h - top + inset - 18.0).max(0.0)));
}

impl Card {
    fn retain_self(&self) -> Retained<Card> {
        unsafe { Retained::retain(self as *const Card as *mut Card) }.expect("self")
    }

    fn open(&self) {
        if let Some(r) = root() {
            r.send(Command::Open(self.ivars().face.key.clone()));
        }
    }

    /// Under the pointer the title takes the accent; nothing else changes.
    fn lit(&self, on: bool) {
        self.ivars().hover.set(on);
        if let Some(t) = self.ivars().title.get() {
            t.setTextColor(Some(&*if on { theme::home_accent() } else { theme::head() }));
        }
        self.setNeedsDisplay(true);
    }

    fn context_menu(&self) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        let Some(r) = root() else { return menu };
        let key = ns(&self.ivars().face.key);
        for &pick in &self.ivars().face.menu {
            let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&ns(pick.title()), Some(action(pick)), ns_string!("")) };
            unsafe {
                item.setTarget(Some(&r));
                item.setRepresentedObject(Some(&key));
            }
        }
        menu
    }

    fn new(mtm: MainThreadMarker, frame: NSRect, slot: usize, shape: Shape, face: Face) -> Retained<Card> {
        let data = CardData { slot, shape, face: face.clone(), hover: Cell::new(false), focused: Cell::new(false), title: OnceCell::new() };
        let card: Retained<Card> = unsafe { msg_send![super(Card::alloc(mtm).set_ivars(data)), initWithFrame: frame] };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(&card), None) };
        card.addTrackingArea(&area);
        let wide = shape == Shape::Wide;
        if shape != Shape::List {
            let size = if wide { style::WIDE_SIZE } else { style::BOOK_SIZE };
            let title = label(mtm, size, true, &theme::head(), 2);
            title.setFont(Some(&theme::serif(size)));
            title.setStringValue(&ns(&face.title));
            let detail = label(mtm, style::DETAIL_SIZE, false, &theme::home_quiet(), 1);
            detail.setStringValue(&ns(&face.detail));
            let cover = card.cover_box();
            let (x, y, w) = if wide {
                let x = cover.origin.x + cover.size.width + style::INSET * 1.5;
                (x, style::INSET + 2.0, frame.size.width - x - style::INSET)
            } else {
                (style::INSET - 2.0, cover.origin.y + cover.size.height + 6.0, frame.size.width - 2.0 * style::INSET + 4.0)
            };
            // The detail follows the title, whether that takes one line or two.
            let one = sidebar::width(&face.title, &theme::serif(size)) <= w - 6.0;
            let line = if wide { 22.0 } else { 17.0 };
            let tall = if one { line } else { 2.0 * line };
            title.setFrame(rect(x, y, w, tall));
            detail.setFrame(rect(x, y + tall + 2.0, w, 16.0));
            if wide {
                // A word, not a button: the whole area opens it.
                let resume = label(mtm, 13.0, true, &theme::home_accent(), 1);
                resume.setStringValue(&ns(style::RESUME_TITLE));
                resume.setFrame(rect(x + 14.0, frame.size.height - style::INSET - 20.0, 100.0, 18.0));
                card.addSubview(&resume);
            }
            card.addSubview(&title);
            card.addSubview(&detail);
            let _ = card.ivars().title.set(title);
            if face.painted.is_none() && !face.picture.as_ref().is_some_and(|p| p.exists()) {
                let words = label(mtm, style::PLACEHOLDER_SIZE, false, &theme::home_quiet(), 5);
                words.setStringValue(&ns(&face.title));
                words.setAlignment(NSTextAlignment::Center);
                words.setFrame(rect(cover.origin.x + 6.0, cover.origin.y + 10.0, cover.size.width - 12.0, cover.size.height - 20.0));
                card.addSubview(&words);
            }
        }
        card.setAccessibilityElement(true);
        // The constant for this is in a part of AppKit not otherwise needed.
        let _: () = unsafe { msg_send![&*card, setAccessibilityRole: ns_string!("AXButton")] };
        let resume = if wide { "Resume " } else { "" };
        let mut said = format!("{resume}{}, {}", face.title, face.detail);
        if face.starred {
            said.push_str(", starred");
        }
        if let Some((_, what)) = face.mark {
            said.push_str(", ");
            said.push_str(what);
        }
        describe(&card, &said);
        card.setToolTip(Some(&ns(&face.title)));
        card
    }

    fn cover_box(&self) -> NSRect {
        let b = self.bounds().size;
        let i = style::INSET;
        match self.ivars().shape {
            Shape::List => rect(i, 4.0, 20.0, b.height - 8.0),
            Shape::Wide => {
                let w = if b.width < style::NARROW / 1.6 { style::WIDE_COVER_NARROW } else { style::WIDE_COVER };
                rect(i, i, w, b.height - 2.0 * i)
            }
            Shape::Grid => {
                let w = b.width - 2.0 * i;
                rect(i, i, w, (w * style::COVER_SHAPE).floor())
            }
        }
    }

    fn paint(&self) {
        let data = self.ivars();
        let face = &data.face;
        let b = self.bounds();
        let space = self.cover_box();
        let image = face.picture.as_deref().and_then(|p| root()?.image(p));
        let size = image.as_ref().map(|i| i.size()).filter(|s| s.width > 0.0 && s.height > 0.0);
        // A file's page stands on the box's floor, whole; a picture from the web fills the box.
        let fill = face.painted.is_some() || data.shape == Shape::List;
        let shown = size.filter(|_| !fill).map_or(space, |s| {
            let k = (space.size.width / s.width).min(space.size.height / s.height);
            let (w, h) = (s.width * k, s.height * k);
            rect(space.origin.x + (space.size.width - w) / 2.0, space.origin.y + space.size.height - h, w, h)
        });
        let outline = rounded(shown, style::COVER_RADIUS);
        match (image, &face.painted) {
            (Some(image), _) => {
                NSGraphicsContext::saveGraphicsState_class();
                outline.addClip();
                let drawn = match size.filter(|_| fill) {
                    Some(s) => {
                        let k = (shown.size.width / s.width).max(shown.size.height / s.height);
                        let (w, h) = (s.width * k, s.height * k);
                        rect(shown.origin.x + (shown.size.width - w) / 2.0, shown.origin.y + (shown.size.height - h) / 2.0, w, h)
                    }
                    None => shown,
                };
                let _: () = unsafe {
                    msg_send![&*image, drawInRect: drawn, fromRect: NSRect::ZERO, operation: NSCompositingOperation::SourceOver,
                        fraction: if face.missing { 0.35f64 } else { 1.0 }, respectFlipped: true, hints: None::<&AnyObject>]
                };
                NSGraphicsContext::restoreGraphicsState_class();
            }
            (None, None) => {
                style::placeholder().setFill();
                outline.fill();
            }
            (None, Some((_, site))) => painted_cover(face.tint, site, &face.title, shown, &outline, data.shape),
        }
        if data.shape == Shape::List {
            return self.paint_line();
        }
        style::line().setStroke();
        outline.stroke();
        let dot = |name: &str, x: f64, y: f64, colour: &NSColor| {
            NSColor::blackColor().colorWithAlphaComponent(0.6).setFill();
            NSBezierPath::bezierPathWithOvalInRect(rect(x, y, 19.0, 19.0)).fill();
            sidebar::symbol(name, x + 4.0, y + 4.0, 11.0, colour);
        };
        if let Some((name, _)) = face.mark {
            dot(name, shown.origin.x + shown.size.width - 24.0, shown.origin.y + shown.size.height - 24.0, &NSColor::whiteColor());
        }
        if face.starred {
            dot("star.fill", shown.origin.x + shown.size.width - 24.0, shown.origin.y + 5.0, &theme::home_accent());
        }

        let (x, y, w) = if data.shape == Shape::Wide {
            let x = space.origin.x + space.size.width + style::INSET * 1.5;
            sidebar::symbol("play.fill", x + 2.0, b.size.height - style::INSET - 16.0, 10.0, &theme::home_accent());
            (x + 2.0, style::INSET + 72.0, (b.size.width - x - style::INSET).min(360.0))
        } else {
            (style::INSET, b.size.height - style::INSET + 2.0, space.size.width)
        };
        if face.begun || data.shape == Shape::Wide {
            style::track().setFill();
            rounded(rect(x, y, w, style::BAR), style::BAR / 2.0).fill();
        }
        if face.begun && face.progress > 0.0 {
            style::filled().setFill();
            rounded(rect(x, y, (w * face.progress).max(style::BAR), style::BAR), style::BAR / 2.0).fill();
        }
        if data.focused.get() {
            theme::home_accent().setStroke();
            let ring = rounded(rect(shown.origin.x - 2.0, shown.origin.y - 2.0, shown.size.width + 4.0, shown.size.height + 4.0), style::COVER_RADIUS + 2.0);
            ring.setLineWidth(2.0);
            ring.stroke();
        }
    }

    /// The words of a row of the list: title, site, tags.
    fn paint_line(&self) {
        let data = self.ivars();
        let face = &data.face;
        let width = self.bounds().size.width;
        let start = 40.0;
        let star = if face.starred { 18.0 } else { 0.0 };
        let room = width - start - 8.0;
        let title = if room > 420.0 { (room * 0.55).floor() } else { room };
        let serif = theme::serif(style::BOOK_SIZE);
        let colour = if data.hover.get() { theme::home_accent() } else { theme::head() };
        sidebar::draw(&face.title, &serif, &colour, rect(start, 8.0, title - star - 12.0, 18.0));
        let used = sidebar::width(&face.title, &serif).min(title - star - 12.0);
        if face.starred {
            sidebar::symbol("star.fill", start + used + 6.0, 12.0, 10.0, &theme::home_accent());
        }
        if room > 420.0 {
            let small = sidebar::font(style::DETAIL_SIZE, false);
            let site = if face.detail == "Fetching\u{2026}" { &face.detail } else { &face.site };
            let each = ((room - title) / 2.0).floor();
            sidebar::draw(site, &small, &theme::home_quiet(), rect(start + title, 10.0, each - 8.0, 15.0));
            sidebar::draw(&face.tags, &small, &theme::home_quiet(), rect(start + title + each, 10.0, each, 15.0));
        }
        if data.focused.get() {
            theme::home_accent().setFill();
            NSBezierPath::fillRect(rect(start, 27.0, used, 1.5));
        }
    }
}

struct Parts {
    title: Retained<NSTextField>,
    search: Retained<NSSearchField>,
    /// The header's buttons.
    find: Retained<KeyButton>,
    shape: Retained<KeyButton>,
    link: Retained<KeyButton>,
    add: Retained<KeyButton>,
    toggle: Retained<KeyButton>,
    /// The kinds under the header.
    chips: Retained<Sheet>,
    side: Retained<NSScrollView>,
    side_sheet: Retained<Sheet>,
    /// The line at the sidebar's foot, and what lies under the sidebar when it is over the content.
    foot: Retained<Sheet>,
    cover: Retained<Cover>,
    scroll: Retained<NSScrollView>,
    sheet: Retained<Sheet>,
    continuing: Retained<NSTextField>,
    all: Retained<NSTextField>,
    nothing: Retained<NSTextField>,
    widen: Retained<Sheet>,
    message: Retained<NSTextField>,
    icon: Retained<NSImageView>,
    empty: Retained<NSTextField>,
    hint: Retained<NSTextField>,
    empty_add: Retained<KeyButton>,
    empty_link: Retained<KeyButton>,
    /// The row a link is pasted into, and what is wrong with it.
    field: Retained<NSTextField>,
    submit: Retained<KeyButton>,
    cancel: Retained<KeyButton>,
    problem: Retained<NSTextField>,
    stop: Retained<KeyButton>,
    /// The Connect panel.
    what: Retained<NSTextField>,
    get: Retained<Sheet>,
    how: Retained<NSTextField>,
    token: Retained<NSSecureTextField>,
    connect: Retained<KeyButton>,
    dismiss: Retained<KeyButton>,
    said: Retained<NSTextField>,
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    /// The ground under the sidebar when it lies over the content.
    struct Cover;

    impl Cover {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let b = self.bounds();
            style::background().setFill();
            NSBezierPath::fillRect(b);
            style::line().setFill();
            NSBezierPath::fillRect(rect(b.size.width - 1.0, 0.0, 1.0, b.size.height));
        }

        // Presses on it do not reach the cards behind.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {}
    }
);

#[derive(Default)]
struct Shown {
    state: State,
    query: String,
    /// The cards there would be, in the keyboard's order: where each goes and which entry it is.
    slots: Vec<(NSRect, usize)>,
    /// The first of the grid among them, and how many go across.
    first: usize,
    across: usize,
    /// Those made: only the ones near what is visible.
    cards: HashMap<usize, Retained<Card>>,
    /// The covers last asked for.
    wanted: Vec<String>,
    /// The cover colour of each slot.
    tints: Vec<usize>,
    /// The words of the sidebar and of the chips.
    words: Vec<Retained<Word>>,
    chips: Vec<Retained<Word>>,
}

struct Data {
    /// Back and Forward, shown in full screen, where the title bar with its own is hidden.
    nav: OnceCell<[Retained<NSButton>; 2]>,
    full: Cell<bool>,
    /// The row for a link is open.
    linking: Cell<bool>,
    /// The Connect panel: open, and waiting for an answer.
    panel: Cell<bool>,
    waiting: Cell<bool>,
    searching: Cell<bool>,
    /// The sidebar lies over the content.
    over: Cell<bool>,
    all_tags: Cell<bool>,
    prefs: RefCell<Prefs>,
    send: Box<dyn Fn(Command)>,
    parts: OnceCell<Parts>,
    shown: RefCell<Shown>,
    /// Covers decoded, the latest used at the end.
    images: RefCell<Vec<(PathBuf, Retained<NSImage>)>>,
}

/// Decoded covers kept: more than a wide window shows.
const IMAGES: usize = 128;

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
            self.layout_parts(false);
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            style::background().setFill();
            NSBezierPath::fillRect(self.bounds());
            if self.ivars().parts.get().is_some_and(|p| !p.icon.isHidden()) {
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
        #[unsafe(method(findPressed:))]
        fn find_pressed(&self, _sender: Option<&AnyObject>) {
            self.search_open(!self.ivars().searching.get());
        }
        #[unsafe(method(shapePressed:))]
        fn shape_pressed(&self, _sender: Option<&AnyObject>) {
            let list = !self.ivars().prefs.borrow().list;
            self.set_list(list);
        }
        #[unsafe(method(togglePressed:))]
        fn toggle_pressed(&self, _sender: Option<&AnyObject>) {
            self.toggle_sidebar();
        }
        #[unsafe(method(connectPressed:))]
        fn connect_pressed(&self, _sender: Option<&AnyObject>) {
            self.connect();
        }
        #[unsafe(method(dismissPressed:))]
        fn dismiss_pressed(&self, _sender: Option<&AnyObject>) {
            self.dismiss();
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
                if card.ivars().hover.get() {
                    card.lit(false);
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

        // Tab, Down, Return and Esc in the fields.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, control: &NSControl, _text: &NSText, command: Sel) -> Bool {
            let Some(p) = self.ivars().parts.get() else { return Bool::NO };
            let is = |f: &NSControl| std::ptr::eq(control, f);
            // Return and Esc in the link's row and the token's.
            if is(&p.field) || is(&p.token) {
                let link = is(&p.field);
                if command == sel!(insertNewline:) {
                    if link {
                        self.send(Command::Link(p.field.stringValue().to_string()));
                    } else {
                        self.connect();
                    }
                } else if command == sel!(cancelOperation:) {
                    if link {
                        self.link_row(false);
                    } else {
                        self.dismiss();
                    }
                } else {
                    return Bool::NO;
                }
                return Bool::YES;
            }
            let count = self.ivars().shown.borrow().slots.len();
            if command == sel!(insertTab:) {
                self.focus(1);
            } else if command == sel!(insertBacktab:) {
                self.focus(2 + count);
            } else if command == sel!(cancelOperation:) && p.search.stringValue().length() == 0 {
                self.search_open(false);
            } else if command == sel!(moveDown:) && count > 0 {
                self.focus(2);
            } else if command == sel!(insertNewline:) && count > 0 {
                let key = {
                    let shown = self.ivars().shown.borrow();
                    shown.slots.get(shown.first).map(|s| shown.state.listing.shelf.entries[s.1].key())
                };
                if let Some(key) = key {
                    self.send(Command::Open(key));
                }
            } else {
                return Bool::NO;
            }
            Bool::YES
        }

        #[unsafe(method(menuOpen:))]
        fn menu_open(&self, sender: &NSMenuItem) {
            self.picked(Pick::Open, sender);
        }
        #[unsafe(method(menuBrowser:))]
        fn menu_browser(&self, sender: &NSMenuItem) {
            self.picked(Pick::Browser, sender);
        }
        #[unsafe(method(menuCopy:))]
        fn menu_copy(&self, sender: &NSMenuItem) {
            self.picked(Pick::CopyLink, sender);
        }
        #[unsafe(method(menuAgain:))]
        fn menu_again(&self, sender: &NSMenuItem) {
            self.picked(Pick::Again, sender);
        }
        #[unsafe(method(menuAsArticle:))]
        fn menu_as_article(&self, sender: &NSMenuItem) {
            self.picked(Pick::AsArticle, sender);
        }

        #[unsafe(method(menuOriginal:))]
        fn menu_original(&self, sender: &NSMenuItem) {
            self.picked(Pick::Original, sender);
        }
        #[unsafe(method(menuShow:))]
        fn menu_show(&self, sender: &NSMenuItem) {
            self.picked(Pick::Show, sender);
        }
        #[unsafe(method(menuRemove:))]
        fn menu_remove(&self, sender: &NSMenuItem) {
            self.picked(Pick::Remove, sender);
        }
        #[unsafe(method(menuRemoveLocal:))]
        fn menu_remove_local(&self, sender: &NSMenuItem) {
            self.picked(Pick::RemoveLocal, sender);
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

impl Root {
    fn picked(&self, pick: Pick, sender: &NSMenuItem) {
        if let Some(key) = represented(sender) {
            self.send(Command::Pick(pick, key));
        }
    }

    fn link_row(&self, open: bool) {
        let Some(p) = self.ivars().parts.get() else { return };
        let was = self.ivars().linking.replace(open);
        if !was || !open {
            p.field.setStringValue(ns_string!(""));
            p.problem.setStringValue(ns_string!(""));
        }
        if open {
            self.ivars().panel.set(false);
        }
        self.layout_parts(false);
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(if open { &p.field as &NSResponder } else { self }));
        }
    }

    fn panel(&self, open: bool) {
        let Some(p) = self.ivars().parts.get() else { return };
        self.ivars().panel.set(open);
        self.ivars().waiting.set(false);
        self.ivars().over.set(false);
        if open {
            self.ivars().linking.set(false);
        }
        // Nothing of a token stays behind.
        p.token.setStringValue(ns_string!(""));
        p.said.setStringValue(ns_string!(""));
        self.layout_parts(false);
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(if open { &p.token as &NSResponder } else { self }));
        }
    }

    /// Closes the panel, calling off a Connect in hand.
    fn dismiss(&self) {
        if self.ivars().waiting.get() {
            self.send(Command::CancelConnect);
        }
        self.panel(false);
    }

    /// Takes the token out of the field, which is emptied at once.
    fn connect(&self) {
        let Some(p) = self.ivars().parts.get() else { return };
        if self.ivars().waiting.get() {
            return;
        }
        let token = raindrop::Token::new(&p.token.stringValue().to_string());
        p.token.setStringValue(ns_string!(""));
        let Some(token) = token else { return self.answered(style::NOT_A_TOKEN) };
        self.ivars().waiting.set(true);
        p.said.setStringValue(&ns(style::CONNECTING));
        self.layout_parts(false);
        self.send(Command::Connect(token));
    }

    /// What is wrong, in the panel, which waits for another try.
    fn answered(&self, problem: &str) {
        let Some(p) = self.ivars().parts.get() else { return };
        self.ivars().waiting.set(false);
        p.said.setStringValue(&ns(problem));
        self.layout_parts(false);
        // It had the keyboard until it was disabled.
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(&p.token));
        }
    }

    fn search_open(&self, open: bool) {
        let Some(p) = self.ivars().parts.get() else { return };
        self.ivars().searching.set(open);
        if !open {
            p.search.setStringValue(ns_string!(""));
            self.searched();
        }
        self.layout_parts(false);
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(if open { &p.search as &NSResponder } else { self }));
        }
    }

    fn remember(&self) {
        let text = self.ivars().prefs.borrow().save();
        self.send(Command::Prefs(text));
    }

    fn set_list(&self, list: bool) {
        self.ivars().prefs.borrow_mut().list = list;
        self.remember();
        self.layout_parts(false);
    }

    fn toggle_sidebar(&self) {
        if self.bounds().size.width < browse::DOCK_FROM {
            self.ivars().over.set(!self.ivars().over.get());
        } else {
            let mut prefs = self.ivars().prefs.borrow_mut();
            prefs.hidden = !prefs.hidden;
            drop(prefs);
            self.ivars().over.set(false);
            self.remember();
        }
        self.layout_parts(false);
    }

    /// The page as it is now, to come back to.
    fn page(&self) -> history::Page {
        let prefs = self.ivars().prefs.borrow().clone();
        let anchor = self.anchor();
        let scroll = self.ivars().parts.get().map_or(0.0, |p| p.scroll.contentView().bounds().origin.y);
        let query = self.ivars().shown.borrow().query.clone();
        history::Page { view: prefs.view, kind: prefs.kind, query, anchor, scroll, focus: self.focused_book() }
    }

    /// Puts the page back as it was, before it is drawn.
    fn restore(&self, was: &history::Page) {
        let Some(p) = self.ivars().parts.get() else { return };
        {
            let mut prefs = self.ivars().prefs.borrow_mut();
            (prefs.view, prefs.kind) = (was.view.clone(), was.kind);
        }
        self.ivars().over.set(false);
        self.ivars().searching.set(!was.query.is_empty());
        p.search.setStringValue(&ns(&was.query));
        self.ivars().shown.borrow_mut().query.clone_from(&was.query);
        self.arrange(true, None);
        // How far down: by the card that was at the top, if it is still there.
        let to = {
            let shown = self.ivars().shown.borrow();
            was.anchor.as_ref().and_then(|(key, offset)| {
                let slot = shown.slots.iter().skip(shown.first).find(|s| shown.state.listing.shelf.entries[s.1].key() == *key)?;
                Some(slot.0.origin.y - offset)
            })
        };
        let clip = p.scroll.contentView();
        let most = (p.sheet.frame().size.height - clip.bounds().size.height).max(0.0);
        clip.scrollToPoint(NSPoint::new(0.0, to.unwrap_or(was.scroll).clamp(0.0, most)));
        p.scroll.reflectScrolledClipView(&clip);
        self.realize();
        let card = was.focus.as_ref().and_then(|(wide, key)| {
            let shown = self.ivars().shown.borrow();
            shown.cards.values().find(|c| (c.ivars().shape == Shape::Wide) == *wide && c.ivars().face.key == *key).cloned()
        });
        if let Some(w) = self.window() {
            match card {
                Some(c) => w.makeFirstResponder(Some(&c)),
                None => w.makeFirstResponder(Some(self)),
            };
        }
    }

    fn act(&self, act: Act) {
        let mut top = false;
        // Choosing another view, or widening a search, is somewhere to come back from.
        let went = match &act {
            Act::View(view) => *view != self.ivars().prefs.borrow().view,
            Act::Widen => self.ivars().prefs.borrow().view != Filter::All,
            _ => false,
        };
        let went = went.then(|| self.page());
        match act {
            Act::View(view) => {
                let mut prefs = self.ivars().prefs.borrow_mut();
                top = prefs.view != view;
                prefs.view = view;
                prefs.kind = None;
                drop(prefs);
                self.ivars().over.set(false);
            }
            Act::Kind(kind) => {
                top = self.ivars().prefs.borrow().kind != kind;
                self.ivars().prefs.borrow_mut().kind = kind;
            }
            Act::Widen => {
                top = true;
                let mut prefs = self.ivars().prefs.borrow_mut();
                prefs.view = Filter::All;
                prefs.kind = None;
            }
            Act::Fold(f) => {
                let mut prefs = self.ivars().prefs.borrow_mut();
                if !prefs.toggled.remove(&f) {
                    prefs.toggled.insert(f);
                }
                drop(prefs);
                self.remember();
            }
            Act::More => self.ivars().all_tags.set(!self.ivars().all_tags.get()),
            Act::Connect => return self.panel(true),
            Act::Sync => return self.send(Command::SyncNow),
            Act::Forget => return self.send(Command::Forget),
            Act::GetToken => return self.send(Command::GetToken),
        }
        self.layout_parts(top);
        if let Some(before) = went {
            self.send(Command::Went(before));
        }
    }

    fn word_key(&self, word: &Word, event: &NSEvent) -> bool {
        let code = event.keyCode();
        let (words, chips, count) = {
            let s = self.ivars().shown.borrow();
            (s.words.clone(), s.chips.clone(), s.slots.len())
        };
        let side = word.ivars().side;
        let among = if side { &words } else { &chips };
        let at = among.iter().position(|w| std::ptr::eq(&**w, word));
        let Some(window) = self.window() else { return false };
        match code {
            48 => {
                let back = event.modifierFlags().contains(NSEventModifierFlags::Shift);
                self.focus(if back { 1 } else if count > 0 { 2 } else { 0 });
            }
            123..=126 => {
                let Some(at) = at else { return false };
                if !side && code == 125 {
                    self.focus(2);
                    return true;
                }
                let next = browse::step(at, among.len(), code == 124 || code == 125);
                window.makeFirstResponder(Some(&among[next]));
            }
            53 => {
                self.ivars().over.set(false);
                self.layout_parts(false);
            }
            _ => return false,
        }
        true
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

    /// Where the content is: from the sidebar's edge to the window's.
    fn region(&self) -> (f64, f64) {
        let width = self.bounds().size.width;
        let (docked, _) = browse::sidebar(width, self.ivars().prefs.borrow().hidden, self.ivars().over.get());
        let from = if docked { style::SIDE } else { 0.0 };
        (from, (width - from).max(1.0))
    }

    fn drop_area(&self) -> NSRect {
        let b = self.bounds().size;
        let (x, width) = self.region();
        let (w, h) = (style::DROP.0.min(width - 2.0 * style::PAD_NARROW), style::DROP.1.min(b.height - 2.0 * style::PAD_NARROW));
        rect(x + ((width - w) / 2.0).floor(), ((b.height - h) / 2.0).floor().max(style::TOP + style::ROW), w, h)
    }

    fn searched(&self) {
        let Some(parts) = self.ivars().parts.get() else { return };
        let query = parts.search.stringValue().to_string();
        if self.ivars().shown.borrow().query != query {
            self.ivars().shown.borrow_mut().query = query;
            self.layout_parts(true);
        }
    }

    /// The entry and place in the view of the first card seen in the grid, if scrolled down to it.
    fn anchor(&self) -> Option<(String, f64)> {
        let p = self.ivars().parts.get()?;
        let y = p.scroll.contentView().bounds().origin.y;
        let shown = self.ivars().shown.borrow();
        if y < 1.0 {
            return None;
        }
        let (rect, at) = shown.slots.iter().skip(shown.first).find(|s| s.0.origin.y + s.0.size.height > y)?;
        Some((shown.state.listing.shelf.entries.get(*at)?.key(), rect.origin.y - y))
    }

    /// Places everything for the size there is now. `top` goes back to the top of the list; else
    /// what was being looked at stays where it was, and so does the keyboard.
    ///
    /// AppKit answers some changes at once, by calling back into here (a shorter list moves the
    /// scroll), so what is to be shown is worked out first and `shown` let go before any view is
    /// touched.
    fn layout_parts(&self, top: bool) {
        let anchor = self.anchor();
        self.arrange(top, anchor);
    }

    fn arrange(&self, top: bool, anchor: Option<(String, f64)>) {
        let Some(p) = self.ivars().parts.get() else { return };
        use style::*;
        let size = self.bounds().size;
        let listing = self.ivars().shown.borrow().state.listing.clone();
        let (connected, state) = {
            let s = self.ivars().shown.borrow();
            (s.state.connected, s.state.raindrop.clone())
        };
        {
            let mut prefs = self.ivars().prefs.borrow_mut();
            // Before the first list has come, nothing is known to be gone.
            if !listing.shelf.entries.is_empty() {
                prefs.view = browse::valid(&prefs.view, &listing.shelf, connected);
            }
        }
        let prefs = self.ivars().prefs.borrow().clone();
        let (docked, side) = browse::sidebar(size.width, prefs.hidden, self.ivars().over.get());
        let x0 = if docked { SIDE } else { 0.0 };
        let area = (size.width - x0).max(1.0);
        let narrow = area < NARROW;
        let pad = if narrow { PAD_NARROW } else { PAD };
        let content = (area - 2.0 * pad).min(CONTENT).max(1.0);
        let left = x0 + ((area - content) / 2.0).floor();
        // What had the keyboard, to give it back.
        let had = self.focused_book();
        let had_word = self.window().and_then(|w| w.firstResponder()).and_then(|r| r.downcast_ref::<Word>().map(|w| (w.ivars().side, w.ivars().act.clone())));
        let panel = self.ivars().panel.get();
        let linking = self.ivars().linking.get();
        let (held_card, held_word) = (had.is_some(), had_word.is_some());

        let (empty, message, failed, last, found, kinds, height, old, back, bare) = {
            let mut guard = self.ivars().shown.borrow_mut();
            let shown = &mut *guard;
            let query = shown.query.clone();
            let (found, kinds) = browse::shown(&listing.shelf, &prefs.view, prefs.kind, &query);
            let missing = |e: &Entry| listing.item(e).is_some_and(|i| i.missing);
            let last = browse::continuing(&listing.shelf, &prefs.view, &query, missing).filter(|_| prefs.kind.is_none());
            shown.slots.clear();
            let old: Vec<Retained<Card>> = shown.cards.drain().map(|c| c.1).collect();
            let inner = left - x0;
            let mut y = 0.0;
            if let Some(at) = last {
                shown.slots.push((rect(inner - INSET, y + HEADING, content.min(WIDE_MAX), WIDE), at));
                y += HEADING + WIDE + SECTION;
            }
            shown.first = shown.slots.len();
            let all = y;
            if last.is_some() {
                y += HEADING;
            } else {
                y += 4.0;
            }
            // What is above is not said again below.
            let grid: Vec<usize> = found.iter().copied().filter(|&i| Some(i) != last).collect();
            if prefs.list {
                shown.across = 1;
                let wide = content.min(960.0);
                for (n, &at) in grid.iter().enumerate() {
                    shown.slots.push((rect(inner - INSET, y + n as f64 * LIST_ROW, wide + INSET, LIST_ROW), at));
                }
                y += grid.len() as f64 * LIST_ROW + SECTION;
            } else {
                // The covers, not the cards, line up with the header at both edges.
                let full = content + 2.0 * INSET;
                let (across, width) = columns(full);
                shown.across = across;
                let step = if across > 1 { (full - width) / (across - 1) as f64 } else { width + GAP };
                let height = INSET + ((width - 2.0 * INSET) * COVER_SHAPE).floor() + CARD_TEXT;
                for (n, &at) in grid.iter().enumerate() {
                    let (row, column) = (n / across, n % across);
                    shown.slots.push((rect((inner - INSET + column as f64 * step).round(), y + row as f64 * (height + ROW_GAP), width, height), at));
                }
                y += grid.len().div_ceil(across) as f64 * (height + ROW_GAP) + SECTION;
            }
            let links = shown.slots.iter().skip(shown.first).map(|s| listing.shelf.entries[s.1].link.as_str());
            let apart = apart(links, shown.across);
            shown.tints = shown.slots.iter().take(shown.first).map(|s| tint(&listing.shelf.entries[s.1].link)).chain(apart).collect();
            let back = had.and_then(|(wide, key)| {
                let same = |s: &(NSRect, usize)| listing.shelf.entries[s.1].key() == key;
                let at = shown.slots.iter().enumerate().position(|(k, s)| (k < shown.first) == wide && same(s));
                at.or_else(|| shown.slots.iter().position(same))
            });
            let message = shown.state.error.clone().or_else(|| shown.state.status.clone());
            (listing.shelf.entries.is_empty() && !panel, message, shown.state.error.is_some(), last.is_some(), (found.len(), all), kinds, y, old, back, grid.is_empty())
        };
        for card in old {
            card.removeFromSuperview();
        }
        let (found, all) = found;
        let query = self.ivars().shown.borrow().query.clone();
        let fetching = self.ivars().shown.borrow().state.fetching;
        let searching = self.ivars().searching.get() || !query.is_empty();
        let mtm = self.mtm();

        // ---- The header ----
        let toggle = !docked;
        let start = left + if toggle { ICON + 4.0 } else { 0.0 };
        p.toggle.setHidden(!toggle);
        // In full screen Back and Forward take the top left corner.
        let full = self.ivars().full.get();
        let lower = if full && !docked && left < 2.0 * NAV_BUTTON + 2.0 * NAV_EDGE + 6.0 { NAV_BUTTON + NAV_EDGE - 8.0 } else { 0.0 };
        let top_row = TOP + lower;
        if let Some(nav) = self.ivars().nav.get() {
            for (n, button) in nav.iter().enumerate() {
                button.setHidden(!full);
                button.setFrame(rect(NAV_EDGE + n as f64 * NAV_BUTTON, NAV_EDGE / 2.0, NAV_BUTTON, NAV_BUTTON));
            }
        }
        p.toggle.setFrame(rect(left - 6.0, top_row, ICON, ROW));
        for v in [&**p.find as &NSView, &p.shape, &p.link, &p.add, &p.scroll] {
            v.setHidden(empty);
        }
        let mut x = left + content + 11.0;
        for b in [&p.add, &p.link, &p.shape, &p.find] {
            x -= ICON;
            b.setFrame(rect(x, top_row, ICON, ROW));
            x -= 2.0;
        }
        let shape = if prefs.list { (GRID_SYMBOL, "Show as grid") } else { (LIST_SYMBOL, "Show as list") };
        p.shape.setImage(symbol(shape.0, shape.1).as_deref());
        p.shape.setToolTip(Some(&ns(shape.1)));
        describe(&p.shape, shape.1);
        p.title.setStringValue(&ns(&browse::title(&prefs.view, &listing.shelf)));
        let field = if searching && !empty && !narrow { SEARCH.min((x - start - 120.0).max(0.0)) } else { 0.0 };
        p.title.setFrame(rect(start - 2.0, top_row, (if empty { left + content } else { x - field - 8.0 } - start).max(1.0), ROW));
        p.search.setHidden(!searching || empty);
        let mut y = top_row + ROW + 6.0;
        if narrow {
            if searching && !empty {
                p.search.setFrame(rect(left, y, content, 28.0));
                y += 34.0;
            }
        } else {
            p.search.setFrame(rect(x - field - 2.0, top_row + 2.0, field, 28.0));
        }

        // ---- The kinds ----
        for v in p.chips.subviews() {
            v.removeFromSuperview();
        }
        let mut chips = vec![];
        if !empty && (kinds.len() > 1 || prefs.kind.is_some()) {
            let mut cx = 0.0;
            for kind in [None].into_iter().chain(kinds.iter().copied().map(Some)) {
                let name = browse::chip(kind);
                let w = sidebar::width(name, &sidebar::font(12.0, true)) + 2.0;
                if cx + w > content {
                    break;
                }
                let chip = Word::new(mtm, rect(cx, 0.0, w, 22.0), name, Act::Kind(kind), Look::Word(12.0), kind == prefs.kind, false);
                p.chips.addSubview(&chip);
                chips.push(chip);
                cx += w + 16.0;
            }
        }
        p.chips.setHidden(chips.is_empty());
        p.chips.setFrame(rect(left, y, content, 22.0));
        if !chips.is_empty() {
            y += 24.0;
        }

        // ---- The link's row, and the Connect panel ----
        let row = if content < 420.0 { content } else { content.min(560.0) };
        for v in [&**p.field as &NSView, &p.submit, &p.cancel] {
            v.setHidden(!linking);
        }
        p.problem.setHidden(!linking || p.problem.stringValue().length() == 0);
        if linking {
            let top = if empty { TOP + ROW + 8.0 } else { y + 4.0 };
            let lx = if empty { left + (content - row) / 2.0 } else { left };
            p.field.setFrame(rect(lx, top + 4.0, row - 148.0, 24.0));
            p.submit.setFrame(rect(lx + row - 142.0, top, 62.0, ROW));
            p.cancel.setFrame(rect(lx + row - 78.0, top, 78.0, ROW));
            p.problem.setFrame(rect(lx + 2.0, top + ROW + 2.0, row, 16.0));
            y = top + ROW + 24.0;
        }
        for v in [&**p.what as &NSView, &p.get, &p.how, &p.token, &p.connect, &p.dismiss, &p.said] {
            v.setHidden(!panel);
        }
        if panel {
            y += 6.0;
            p.what.setFrame(rect(left, y, content, 18.0));
            p.get.setFrame(rect(left + 2.0, y + 24.0, content, 22.0));
            p.how.setFrame(rect(left, y + 48.0, content, 16.0));
            p.token.setFrame(rect(left, y + 74.0, row - 180.0, 24.0));
            p.connect.setFrame(rect(left + row - 174.0, y + 70.0, 90.0, ROW));
            p.dismiss.setFrame(rect(left + row - 82.0, y + 70.0, 82.0, ROW));
            p.said.setFrame(rect(left, y + 106.0, content, 16.0));
            let waiting = self.ivars().waiting.get();
            p.token.setEnabled(!waiting);
            p.connect.setEnabled(!waiting);
            p.said.setTextColor(Some(&*if waiting { theme::home_quiet() } else { style::error() }));
            y += PANEL;
        }
        let header = y + 6.0;

        // ---- The foot of the window ----
        let foot = if message.is_some() { MESSAGE } else { 0.0 };
        p.message.setHidden(message.is_none());
        p.message.setStringValue(&ns(message.as_deref().unwrap_or("")));
        p.message.setTextColor(Some(&*if failed { style::error() } else { theme::home_quiet() }));
        p.message.setFrame(rect(x0 + pad, size.height - foot + 6.0, area - 2.0 * pad, 16.0));
        p.stop.setHidden(!fetching || message.is_none());
        p.stop.setFrame(rect(size.width - pad - 70.0, size.height - foot + 3.0, 70.0, 22.0));

        // ---- The empty state ----
        // While a first sync runs, only its progress line, on the bare ground.
        let getting = matches!(self.ivars().shown.borrow().state.raindrop, raindrop::State::Getting(..));
        p.empty.setHidden(!empty);
        for v in [&**p.icon as &NSView, &p.hint, &p.empty_add, &p.empty_link] {
            v.setHidden(!empty || getting);
        }
        // A first pull is said here too, where the list will be.
        match self.ivars().shown.borrow().state.raindrop {
            raindrop::State::Getting(got, of) => p.empty.setStringValue(&ns(&browse::getting(got, of))),
            _ => p.empty.setStringValue(&ns(style::EMPTY)),
        }
        let drop = self.drop_area();
        let middle = drop.origin.y + drop.size.height / 2.0;
        p.icon.setFrame(rect(drop.origin.x, middle - 80.0, drop.size.width, DROP_ICON));
        p.empty.setFrame(rect(drop.origin.x + 8.0, middle - 24.0, drop.size.width - 16.0, 24.0));
        p.hint.setFrame(rect(drop.origin.x + 8.0, middle + 6.0, drop.size.width - 16.0, 18.0));
        let both = drop.origin.x + (drop.size.width - 2.0 * ADD - 16.0) / 2.0;
        p.empty_add.setFrame(rect(both, middle + 34.0, ADD, ROW));
        p.empty_link.setFrame(rect(both + ADD + 8.0, middle + 34.0, ADD + 8.0, ROW));

        // ---- The list ----
        p.continuing.setHidden(!last);
        p.continuing.setFrame(rect(left - x0 - 2.0, 4.0, content, 18.0));
        p.all.setStringValue(&ns(if prefs.view == Filter::Reading { "Also being read" } else { "Everything else" }));
        p.all.setHidden(!last || bare);
        p.all.setFrame(rect(left - x0 - 2.0, all + 4.0, content, 18.0));
        let nothing = found == 0 && !empty;
        p.nothing.setHidden(!nothing);
        match self.ivars().shown.borrow().state.raindrop {
            raindrop::State::Getting(got, of) => p.nothing.setStringValue(&ns(&browse::getting(got, of))),
            _ => p.nothing.setStringValue(&ns(browse::nothing(&prefs.view, &query))),
        }
        p.nothing.setFrame(rect(left - x0, all + 40.0, content, 20.0));
        for v in p.widen.subviews() {
            v.removeFromSuperview();
        }
        let widen = browse::may_widen(&prefs.view, &query, found) && !empty;
        p.widen.setHidden(!widen);
        if widen {
            let w = sidebar::width(SEARCH_ALL, &sidebar::font(12.0, false)) + 2.0;
            p.widen.setFrame(rect(left - x0 + (content - w) / 2.0, all + 66.0, w, 22.0));
            p.widen.addSubview(&Word::new(mtm, rect(0.0, 0.0, w, 22.0), SEARCH_ALL, Act::Widen, Look::Word(12.0), true, false));
        }
        p.scroll.setFrame(rect(x0, header, area, (size.height - header - foot).max(0.0)));
        let visible = p.scroll.contentSize().height;
        let height = height.max(visible);
        p.sheet.setFrame(rect(0.0, 0.0, area, height));
        let clip = p.scroll.contentView();
        let to = if top {
            Some(0.0)
        } else {
            anchor.and_then(|(key, offset)| {
                let shown = self.ivars().shown.borrow();
                let slot = shown.slots.iter().skip(shown.first).find(|s| listing.shelf.entries[s.1].key() == key)?;
                Some((slot.0.origin.y - offset).clamp(0.0, height - visible))
            })
        };
        if let Some(to) = to {
            clip.scrollToPoint(NSPoint::new(0.0, to));
            p.scroll.reflectScrolledClipView(&clip);
        }

        // ---- The sidebar ----
        let all_tags = self.ivars().all_tags.get();
        let rows = browse::rows(&listing.shelf, connected, &prefs.toggled, all_tags);
        p.cover.setHidden(!side || docked);
        p.cover.setFrame(rect(0.0, 0.0, SIDE, size.height));
        p.side.setHidden(!side);
        let from = match (docked, full) {
            (true, false) => TOP - 6.0,
            (true, true) => NAV_BUTTON + NAV_EDGE,
            (false, _) => top_row + ROW + 2.0,
        };
        p.side.setFrame(rect(0.0, from, SIDE - 2.0, (size.height - from - FOOT).max(0.0)));
        let (words, tall) = sidebar::fill(mtm, &p.side_sheet, &rows, &prefs.view, SIDE - 2.0);
        p.side_sheet.setFrame(rect(0.0, 0.0, SIDE - 2.0, tall.max(p.side.contentSize().height)));
        let mut words = words;
        words.extend(self.fill_foot(p, &state, connected, side));
        let again = had_word.and_then(|(in_side, act)| {
            let list = if in_side { &words } else { &chips };
            list.iter().find(|w| w.ivars().act == act).cloned()
        });
        {
            let mut shown = self.ivars().shown.borrow_mut();
            shown.words = words;
            shown.chips = chips;
        }
        self.setNeedsDisplay(true);
        self.realize();
        // Given back without scrolling to it; if what had it is gone, the page takes the keys.
        let card = back.and_then(|k| self.ivars().shown.borrow().cards.get(&k).cloned());
        let lost = held_card && card.is_none() || held_word && again.is_none();
        if let Some(w) = self.window() {
            if let Some(word) = &again {
                w.makeFirstResponder(Some(word));
            } else if let Some(c) = card {
                w.makeFirstResponder(Some(&c));
            } else if lost {
                w.makeFirstResponder(Some(self));
            }
        }
    }

    /// The quiet line under the sidebar; returns its word.
    fn fill_foot(&self, p: &Parts, state: &raindrop::State, connected: bool, side: bool) -> Option<Retained<Word>> {
        let mtm = self.mtm();
        for v in p.foot.subviews() {
            v.removeFromSuperview();
        }
        p.foot.setHidden(!side);
        p.foot.setFrame(rect(0.0, self.bounds().size.height - style::FOOT, style::SIDE - 2.0, style::FOOT));
        if !side {
            return None;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (text, act) = match browse::foot(state, connected, now, utc_offset(now)) {
            Some(t) => (t, match state {
                raindrop::State::Refused => Act::Connect,
                raindrop::State::Kept => Act::Forget,
                _ => Act::Sync,
            }),
            None => ("Connect Raindrop\u{2026}".into(), Act::Connect),
        };
        let size = if connected { 11.0 } else { 12.0 };
        let word = Word::new(mtm, rect(18.0, 2.0, style::SIDE - 24.0, 32.0), &text, act, Look::Word(size), false, true);
        word.setToolTip(Some(&ns(&text)));
        p.foot.addSubview(&word);
        Some(word)
    }

    /// Only how the sync stands has changed: the cards, and what is under the pointer, stay.
    fn sync_changed(&self) {
        let Some(p) = self.ivars().parts.get() else { return };
        let (state, connected, side) = {
            let s = self.ivars().shown.borrow();
            (s.state.raindrop.clone(), s.state.connected, !p.side.isHidden())
        };
        // SAFETY: only compared, and nothing is kept.
        let in_foot = |w: &Word| unsafe { w.superview() }.is_some_and(|v| std::ptr::eq(&*v, &**p.foot));
        let held = self.window().and_then(|w| w.firstResponder()).and_then(|r| r.downcast_ref::<Word>().map(in_foot));
        let others: Vec<Retained<Word>> = self.ivars().shown.borrow().words.iter().filter(|w| !in_foot(w)).cloned().collect();
        let mut words = others;
        let word = self.fill_foot(p, &state, connected, side);
        words.extend(word.clone());
        self.ivars().shown.borrow_mut().words = words;
        if held == Some(true)
            && let (Some(window), Some(word)) = (self.window(), word)
        {
            window.makeFirstResponder(Some(&word));
        }
    }

    /// Makes the cards near what is visible, drops the rest, and says which covers are wanted.
    fn realize(&self) {
        let Some(p) = self.ivars().parts.get() else { return };
        let clip = p.scroll.contentView().bounds();
        let (top, bottom) = (clip.origin.y - clip.size.height / 2.0, clip.origin.y + clip.size.height * 1.5);
        let holder = self.window().and_then(|w| w.firstResponder());
        let list = self.ivars().prefs.borrow().list;
        let (gone, wanted, covers) = {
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
            let listing = shown.state.listing.clone();
            let in_view: Vec<usize> = (0..shown.slots.len()).filter(|&k| near(k)).collect();
            let covers = browse::covers_wanted(in_view.iter().map(|&k| listing.shelf.entries[shown.slots[k].1].cover.as_str()));
            let covers = (covers != shown.wanted).then(|| {
                shown.wanted.clone_from(&covers);
                covers
            });
            let wanted: Vec<(usize, NSRect, Shape, Face)> = in_view
                .into_iter()
                .filter(|k| !shown.cards.contains_key(k))
                .map(|k| {
                    let shape = if k < shown.first { Shape::Wide } else if list { Shape::List } else { Shape::Grid };
                    let mut face = listing.face(shown.slots[k].1, &shown.state.busy);
                    face.tint = shown.tints.get(k).copied().unwrap_or(face.tint);
                    (k, shown.slots[k].0, shape, face)
                })
                .collect();
            (gone, wanted, covers)
        };
        if let Some(covers) = covers {
            self.send(Command::Covers(covers));
        }
        for card in gone {
            card.removeFromSuperview();
        }
        for (k, frame, shape, face) in wanted {
            let card = Card::new(self.mtm(), frame, k, shape, face);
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

    /// Which card has the keyboard: whether it is the wide one, and its entry.
    fn focused_book(&self) -> Option<(bool, String)> {
        let holder = self.window()?.firstResponder()?;
        let card = holder.downcast_ref::<Card>()?;
        Some((card.ivars().shape == Shape::Wide, card.ivars().face.key.clone()))
    }

    /// Gives the keyboard to the search field (0), the Add button (1), card `n - 2`, or after the
    /// last card to the sidebar.
    fn focus(&self, n: usize) {
        let Some(p) = self.ivars().parts.get() else { return };
        let Some(window) = self.window() else { return };
        if !p.empty.isHidden() {
            window.makeFirstResponder(Some(&p.empty_add));
            return;
        }
        let count = self.ivars().shown.borrow().slots.len();
        let side = !p.side.isHidden();
        match n % (count + 2 + usize::from(side)) {
            0 => {
                if !self.ivars().searching.get() {
                    self.search_open(true);
                }
                window.makeFirstResponder(Some(&p.search));
            }
            1 => {
                window.makeFirstResponder(Some(&p.add));
            }
            k if k < count + 2 => {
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
            _ => {
                let word = {
                    let s = self.ivars().shown.borrow();
                    s.words.iter().find(|w| w.ivars().selected).or_else(|| s.words.first()).cloned()
                };
                if let Some(word) = word {
                    window.makeFirstResponder(Some(&word));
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
        let (count, first, across, chip) = {
            let s = self.ivars().shown.borrow();
            (s.slots.len(), s.first, s.across, s.chips.iter().find(|w| w.ivars().selected).cloned())
        };
        match code {
            48 => {
                let back = event.modifierFlags().contains(NSEventModifierFlags::Shift);
                let ring = count + 2 + usize::from(self.ivars().parts.get().is_some_and(|p| !p.side.isHidden()));
                let next = match at {
                    Some(n) => (n + if back { ring - 1 } else { 1 }) % ring,
                    None => {
                        if back { ring - 1 } else { 0 }
                    }
                };
                self.focus(next);
            }
            // Up from the top row is to the kinds.
            126 if chip.is_some() && at.is_some_and(|n| n >= 2 && (n - 2 == 0 || (first == 0 && n - 2 < across))) => {
                if let (Some(w), Some(chip)) = (self.window(), chip) {
                    w.makeFirstResponder(Some(&chip));
                }
            }
            123..=126 if count > 0 => match at {
                Some(n) if n >= 2 => self.focus(2 + arrow(n - 2, count, first, across.max(1), code)),
                _ => self.focus(2),
            },
            53 if self.ivars().over.get() => self.toggle_sidebar(),
            _ => return false,
        }
        true
    }
}

/// Seconds to add to UTC for the time here.
fn utc_offset(at: u64) -> i64 {
    #[repr(C)]
    struct Tm {
        fields: [std::ffi::c_int; 9],
        offset: std::ffi::c_long,
        zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const std::ffi::c_long, out: *mut Tm) -> *mut Tm;
    }
    let time = at as std::ffi::c_long;
    let mut out = Tm { fields: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: both point to values of the shapes the C library reads and writes.
    unsafe { localtime_r(&time, &mut out) };
    out.offset as i64
}

// ---- The page, from outside ----

pub struct Home(Retained<Root>);

impl Home {
    /// The window has become the key one, or stopped being it.
    pub fn key(&self, key: bool) {
        if let Some(p) = self.0.ivars().parts.get() {
            primary(&p.empty_add, style::ADD_TITLE, key);
            primary(&p.submit, style::LINK_ADD, key);
            primary(&p.connect, style::CONNECT, key);
        }
    }

    /// Over the whole of `parent`, above what is in it already.
    pub fn new(mtm: MainThreadMarker, parent: &NSView, prefs: Prefs, send: Box<dyn Fn(Command)>) -> Home {
        let data = Data { nav: OnceCell::new(), full: Default::default(), linking: Default::default(), panel: Default::default(), waiting: Default::default(), searching: Default::default(), over: Default::default(), all_tags: Default::default(), prefs: RefCell::new(prefs), send, parts: OnceCell::new(), shown: RefCell::default(), images: RefCell::default() };
        let frame = parent.bounds();
        let root: Retained<Root> = unsafe { msg_send![super(Root::alloc(mtm).set_ivars(data)), initWithFrame: frame] };
        root.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);

        let title = label(mtm, style::TITLE_SIZE, true, &theme::head(), 1);
        title.setFont(Some(&theme::serif(style::TITLE_SIZE)));
        let search = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), NSRect::ZERO);
        search.setPlaceholderString(Some(&ns(style::SEARCH_HINT)));
        describe(&search, style::SEARCH_HINT);
        let _: () = unsafe { msg_send![&*search, setDelegate: &*root] };
        unsafe {
            search.setTarget(Some(&root));
            search.setAction(Some(sel!(search:)));
        }
        let icon_button = |name: &str, label: &str, action: Sel| {
            let b = button(mtm, "", &root, action, label);
            b.setBordered(false);
            b.setImage(symbol(name, label).as_deref());
            b.setImagePosition(NSCellImagePosition::ImageOnly);
            b.setContentTintColor(Some(&theme::home_quiet()));
            b.setToolTip(Some(&ns(label)));
            b
        };
        let find = icon_button(style::SEARCH_SYMBOL, "Search", sel!(findPressed:));
        let shape = icon_button(style::LIST_SYMBOL, "Show as list", sel!(shapePressed:));
        let link = icon_button(style::LINK_SYMBOL, style::LINK_TITLE, sel!(link:));
        let add = icon_button(style::ADD_SYMBOL, style::ADD_TITLE, sel!(add:));
        let toggle = icon_button(style::SIDE_SYMBOL, "Sidebar", sel!(togglePressed:));

        let scroller = || {
            let sheet = sidebar::sheet(mtm);
            let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::ZERO);
            scroll.setDrawsBackground(false);
            scroll.setDocumentView(Some(&sheet));
            (scroll, sheet)
        };
        let (scroll, sheet) = scroller();
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        // With no scroller to be seen.
        let (side, side_sheet) = scroller();
        let clip = scroll.contentView();
        clip.setPostsBoundsChangedNotifications(true);
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(&root, sel!(scrolled:), Some(NSViewBoundsDidChangeNotification), Some(&clip));
        }

        let heading = |words: &str| {
            let t = label(mtm, style::HEADING_SIZE, true, &theme::home_quiet(), 1);
            t.setStringValue(&ns(words));
            sheet.addSubview(&t);
            t
        };
        let (continuing, all, nothing) = (heading(style::CONTINUE), heading(style::ALL), heading(style::NO_MATCH));
        nothing.setAlignment(NSTextAlignment::Center);
        let widen = sidebar::sheet(mtm);
        sheet.addSubview(&widen);

        let message = label(mtm, style::DETAIL_SIZE, false, &theme::home_quiet(), 1);
        message.setAlignment(NSTextAlignment::Center);
        let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm), NSRect::ZERO);
        icon.setImage(symbol(style::DROP_SYMBOL, style::EMPTY).as_deref());
        let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(style::DROP_ICON * 0.8, unsafe { NSFontWeightRegular });
        icon.setSymbolConfiguration(Some(&config));
        icon.setContentTintColor(Some(&theme::home_quiet()));
        let words = |text: &str, size: f64, bold: bool, colour: &NSColor| {
            let t = label(mtm, size, bold, colour, 1);
            t.setStringValue(&ns(text));
            t
        };
        let centred = |text: &str, size: f64, bold: bool, colour: &NSColor| {
            let t = words(text, size, bold, colour);
            t.setAlignment(NSTextAlignment::Center);
            t
        };
        let empty = centred(style::EMPTY, style::WIDE_SIZE, true, &theme::head());
        empty.setFont(Some(&theme::serif(style::WIDE_SIZE)));
        let hint = centred(style::EMPTY_HINT, style::HEADING_SIZE, false, &theme::home_quiet());
        let empty_add = button(mtm, style::ADD_TITLE, &root, sel!(add:), style::ADD_TITLE);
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

        let what = words(style::CONNECT_WHAT, 13.0, false, &theme::head());
        let get = sidebar::sheet(mtm);
        let width = sidebar::width(style::GET_TOKEN, &sidebar::font(12.0, true)) + 2.0;
        get.addSubview(&Word::new(mtm, rect(0.0, 0.0, width, 22.0), style::GET_TOKEN, Act::GetToken, Look::Word(12.0), true, false));
        let how = words(style::TOKEN_HOW, style::DETAIL_SIZE, false, &theme::home_quiet());
        let token = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), NSRect::ZERO);
        token.setPlaceholderString(Some(&ns(style::TOKEN_HINT)));
        token.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
        token.setUsesSingleLineMode(true);
        describe(&token, style::TOKEN_HINT);
        let _: () = unsafe { msg_send![&*token, setDelegate: &*root] };
        let connect = button(mtm, style::CONNECT, &root, sel!(connectPressed:), style::CONNECT);
        let dismiss = button(mtm, style::CANCEL, &root, sel!(dismissPressed:), style::CANCEL);
        let said = label(mtm, style::DETAIL_SIZE, false, &style::error(), 1);

        let chips = sidebar::sheet(mtm);
        let foot = sidebar::sheet(mtm);
        let cover: Retained<Cover> = unsafe { msg_send![super(Cover::alloc(mtm).set_ivars(())), initWithFrame: NSRect::ZERO] };
        for v in [&**title as &NSView, &search, &find, &shape, &link, &add, &chips, &scroll, &message, &icon, &empty, &hint, &empty_add, &empty_link, &field, &submit, &cancel, &problem, &stop, &what, &get, &how, &token, &connect, &dismiss, &said, &cover, &side, &foot, &toggle] {
            root.addSubview(v);
        }
        let _ = root.ivars().parts.set(Parts { title, search, find, shape, link, add, toggle, chips, side, side_sheet, foot, cover, scroll, sheet, continuing, all, nothing, widen, message, icon, empty, hint, empty_add, empty_link, field, submit, cancel, problem, stop, what, get, how, token, connect, dismiss, said });
        parent.addSubview(&root);
        ROOT.with(|r| {
            let _ = r.set(root.clone());
        });
        root.layout_parts(false);
        Home(root)
    }

    pub fn show(&self, state: State) {
        if self.0.ivars().shown.borrow().state == state {
            return;
        }
        // Noted while the old list still says which card was where.
        let anchor = self.0.anchor();
        let only_sync = {
            let shown = self.0.ivars().shown.borrow();
            let mut as_now = shown.state.clone();
            as_now.raindrop = state.raindrop.clone();
            // With no cards there is nothing to keep, and the middle may have progress to say.
            as_now == state && !shown.cards.is_empty()
        };
        self.0.ivars().shown.borrow_mut().state = state;
        if only_sync {
            return self.0.sync_changed();
        }
        self.0.arrange(false, anchor);
    }

    /// The covers thread has dropped its list: what is in view is asked for again.
    pub fn want_covers_again(&self) {
        self.0.ivars().shown.borrow_mut().wanted.clear();
        self.0.realize();
    }

    pub fn place(&self) -> history::Page {
        self.0.page()
    }

    pub fn restore(&self, was: &history::Page) {
        self.0.restore(was);
    }

    /// Back and Forward of the page's own, for full screen.
    pub fn add_nav(&self, target: &AnyObject, go_back: Sel, go_forward: Sel) {
        let mtm = self.0.mtm();
        let nav = [chevron(mtm, style::BACK_SYMBOL, style::BACK, target, go_back), chevron(mtm, style::FORWARD_SYMBOL, style::FORWARD, target, go_forward)];
        for button in &nav {
            button.setHidden(true);
            self.0.addSubview(button);
        }
        let _ = self.0.ivars().nav.set(nav);
    }

    pub fn nav(&self, back: Option<&str>, forward: Option<&str>) {
        if let Some([b, f]) = self.0.ivars().nav.get() {
            point(b, style::BACK, back);
            point(f, style::FORWARD, forward);
        }
    }

    pub fn full(&self, full: bool) {
        if self.0.ivars().full.replace(full) != full {
            self.0.layout_parts(false);
        }
    }

    pub fn sidebar_shown(&self) -> bool {
        let over = self.0.ivars().over.get();
        browse::sidebar(self.0.bounds().size.width, self.0.ivars().prefs.borrow().hidden, over).1
    }

    pub fn set_hidden(&self, hidden: bool) {
        self.0.setHidden(hidden);
    }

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
        self.0.layout_parts(false);
    }

    pub fn close_link(&self) {
        if self.0.ivars().linking.get() {
            self.0.link_row(false);
        }
    }

    /// Where the keyboard starts: the page itself, so that nothing is being typed into.
    pub fn take_keys(&self) {
        if let Some(w) = self.0.window() {
            w.makeFirstResponder(Some(&self.0));
        }
    }

    pub fn connect_panel(&self) {
        self.0.panel(true);
    }

    /// The answer to a Connect: none closes the panel.
    pub fn connect_answer(&self, problem: Option<&str>) {
        if !self.0.ivars().panel.get() || !self.0.ivars().waiting.get() {
            return;
        }
        match problem {
            Some(text) => self.0.answered(text),
            None => self.0.panel(false),
        }
    }

    pub fn toggle_sidebar(&self) {
        self.0.toggle_sidebar();
    }

    /// A cover has arrived.
    pub fn covers_came(&self) {
        let cards: Vec<Retained<Card>> = self.0.ivars().shown.borrow().cards.values().cloned().collect();
        for c in cards {
            c.setNeedsDisplay(true);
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
        self.0.search_open(true);
        let Some(w) = self.0.window() else { return };
        if let Some(editor) = w.firstResponder() {
            let _: () = unsafe { msg_send![&*editor, insertText: &*ns(text)] };
        }
    }

    /// For test runs: one step of `shot --home`. False if it is not one of the page's.
    pub fn step(&self, name: &str, arg: &str) -> bool {
        let filter = |v: &str| match v.split_once(':').unwrap_or((v, "")) {
            ("unsorted", _) => Filter::Unsorted,
            ("starred", _) => Filter::Starred,
            ("reading", _) => Filter::Reading,
            ("here", _) => Filter::Here,
            ("folder", id) => Filter::Folder(id.parse().unwrap_or(0)),
            ("tag", t) => Filter::Tag(t.into()),
            _ => Filter::All,
        };
        match name {
            "view" => self.0.act(Act::View(filter(arg))),
            "kind" => self.0.act(Act::Kind([shelf::Kind::Article, shelf::Kind::Book, shelf::Kind::Link, shelf::Kind::Video, shelf::Kind::Picture].into_iter().find(|&k| browse::chip(Some(k)).eq_ignore_ascii_case(arg)))),
            "fold" => self.0.act(Act::Fold(arg.parse().unwrap_or(0))),
            "more" => self.0.act(Act::More),
            "widen" => self.0.act(Act::Widen),
            "list" => self.0.set_list(true),
            "grid" => self.0.set_list(false),
            "search" => {
                self.0.search_open(!arg.is_empty());
                self.script(arg, None);
            }
            "sidebar" => self.0.toggle_sidebar(),
            "connect" => self.0.panel(true),
            "token" => {
                if let Some(p) = self.0.ivars().parts.get() {
                    p.token.setStringValue(&ns(arg));
                    self.0.connect();
                }
            }
            "cancel" => self.0.dismiss(),
            "focus" => self.0.focus(arg.parse().unwrap_or(0)),
            "scroll" => {
                if let Some(p) = self.0.ivars().parts.get() {
                    p.scroll.contentView().scrollToPoint(NSPoint::new(0.0, arg.parse().unwrap_or(0.0)));
                    p.scroll.reflectScrolledClipView(&p.scroll.contentView());
                }
            }
            "open" => {
                let key = {
                    let s = self.0.ivars().shown.borrow();
                    s.slots.get(arg.parse().unwrap_or(0)).map(|x| s.state.listing.shelf.entries[x.1].key())
                };
                if let Some(key) = key {
                    self.0.send(Command::Open(key));
                }
            }
            _ => return false,
        }
        true
    }

    /// For test runs: how the page stands.
    pub fn report(&self) -> String {
        let Some(p) = self.0.ivars().parts.get() else { return String::new() };
        let held = self.0.window().and_then(|w| w.firstResponder()).map_or_else(String::new, |r| {
            r.downcast_ref::<Card>().map(|c| format!("card {}", c.ivars().face.title)).or_else(|| r.downcast_ref::<Word>().map(|w| format!("word {:?}", w.ivars().act))).unwrap_or_else(|| r.class().name().to_string_lossy().into_owned())
        });
        let y = p.scroll.contentView().bounds().origin.y;
        let s = self.0.ivars().shown.borrow();
        let first: Vec<String> = s.slots.iter().skip(s.first).filter(|x| x.0.origin.y + x.0.size.height > y).take(2).map(|x| format!("{} at {:.0}", s.state.listing.shelf.entries[x.1].title, x.0.origin.y - y)).collect();
        format!("view {:?}, title {}, {} slots, {} cards, scroll {y:.0} [{}], search {:?}, keyboard {held}, panel {} \"{}\", sidebar {}", self.0.ivars().prefs.borrow().view, p.title.stringValue(), s.slots.len(), s.cards.len(), first.join(", "), s.query, self.0.ivars().panel.get(), p.said.stringValue(), !p.side.isHidden())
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
    /// the average and slowest step and the slowest search in milliseconds, and the most cards there
    /// were at once.
    pub fn exercise(&self) -> (f64, f64, f64, usize) {
        let Some(p) = self.0.ivars().parts.get() else { return (0.0, 0.0, 0.0, 0) };
        let (mut slowest, mut all, mut steps, mut most, mut y) = (0.0f64, 0.0, 0.0, 0, 0.0);
        let height = p.sheet.frame().size.height - p.scroll.contentSize().height;
        // At most 600 steps, however long the list.
        let by = (height / 600.0).max(120.0);
        while y <= height {
            let start = std::time::Instant::now();
            // Drained at each step, as the run loop does between real scrolls.
            objc2::rc::autoreleasepool(|_| {
                p.scroll.contentView().scrollToPoint(NSPoint::new(0.0, y));
                p.scroll.reflectScrolledClipView(&p.scroll.contentView());
                self.0.displayIfNeeded();
            });
            let took = start.elapsed().as_secs_f64() * 1000.0;
            slowest = slowest.max(took);
            all += took;
            steps += 1.0;
            most = most.max(self.0.ivars().shown.borrow().cards.len());
            y += by;
        }
        let mut search = 0.0f64;
        for q in ["a", "an", "zzzz", ""] {
            let start = std::time::Instant::now();
            self.script(q, None);
            self.0.displayIfNeeded();
            search = search.max(start.elapsed().as_secs_f64() * 1000.0);
        }
        (all / f64::max(steps, 1.0), slowest, search, most)
    }
}

// ---- The title bar and the book menu ----

define_class!(
    // SAFETY: NSButton allows subclasses, and this has no Drop.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    /// A bare symbol that is brighter under the pointer.
    struct Quiet;

    impl Quiet {
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) {
            if self.isEnabled() {
                self.setContentTintColor(Some(&style::bright()));
            }
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            self.setContentTintColor(Some(&style::detail()));
        }
    }
);

/// A chevron for Back or Forward, with nowhere to go until it is told.
fn chevron(mtm: MainThreadMarker, name: &str, label: &str, target: &AnyObject, action: Sel) -> Retained<NSButton> {
    let button: Retained<Quiet> = unsafe { msg_send![Quiet::alloc(mtm), initWithFrame: rect(0.0, 0.0, style::NAV_BUTTON, style::TITLE_HEIGHT)] };
    unsafe {
        button.setTarget(Some(target));
        button.setAction(Some(action));
    }
    button.setTitle(ns_string!(""));
    button.setBordered(false);
    button.setImage(symbol(name, label).as_deref());
    button.setImagePosition(NSCellImagePosition::ImageOnly);
    button.setSymbolConfiguration(Some(&NSImageSymbolConfiguration::configurationWithPointSize_weight(style::NAV_SYMBOL, unsafe { NSFontWeightMedium })));
    button.setContentTintColor(Some(&style::detail()));
    button.setEnabled(false);
    describe(&button, label);
    let watch = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect;
    let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, watch, Some(&button), None) };
    button.addTrackingArea(&area);
    Retained::into_super(button)
}

/// Where a chevron goes to, for its tooltip and its label; none is nowhere.
fn point(button: &NSButton, word: &str, to: Option<&str>) {
    let text = to.map_or_else(|| word.to_string(), |to| format!("{word} to {to}"));
    button.setEnabled(to.is_some());
    if to.is_none() {
        button.setContentTintColor(Some(&style::detail()));
    }
    button.setToolTip(Some(&ns(&text)));
    describe(button, &text);
}

/// Back and Forward, then, while reading, Home, the current book and its page; after the
/// window's three buttons.
pub struct TitleBar {
    back: Retained<NSButton>,
    forward: Retained<NSButton>,
    holder: Retained<NSTitlebarAccessoryViewController>,
    view: Retained<NSView>,
    home: Retained<NSButton>,
    book: Retained<NSButton>,
    page: Retained<NSTextField>,
}

impl TitleBar {
    /// The actions, sent to `target`: Back, Forward, Home and the book menu.
    pub fn new(mtm: MainThreadMarker, window: &NSWindow, target: &AnyObject, [go_back, go_forward, go_home, menu]: [Sel; 4]) -> TitleBar {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, 2.0 * style::NAV_BUTTON + 4.0, style::TITLE_HEIGHT));
        let back = chevron(mtm, style::BACK_SYMBOL, style::BACK, target, go_back);
        let forward = chevron(mtm, style::FORWARD_SYMBOL, style::FORWARD, target, go_forward);
        forward.setFrame(rect(style::NAV_BUTTON, 0.0, style::NAV_BUTTON, style::TITLE_HEIGHT));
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
        for v in [&**back as &NSView, &forward, &home, &book, &page] {
            // Kept in the middle when the title bar makes the view taller.
            v.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin | NSAutoresizingMaskOptions::ViewMaxYMargin);
            view.addSubview(v);
        }
        let holder: Retained<NSTitlebarAccessoryViewController> = unsafe { msg_send![NSTitlebarAccessoryViewController::alloc(mtm), init] };
        holder.setView(&view);
        holder.setLayoutAttribute(NSLayoutAttribute::Leading);
        window.addTitlebarAccessoryViewController(&holder);
        let bar = TitleBar { back, forward, holder, view, home, book, page };
        bar.hide();
        bar
    }

    /// Where Back and Forward go to.
    pub fn nav(&self, back: Option<&str>, forward: Option<&str>) {
        point(&self.back, style::BACK, back);
        point(&self.forward, style::FORWARD, forward);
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
        let start = 2.0 * NAV_BUTTON + 4.0;
        let room = window - TRAFFIC_LIGHTS - start - HOME_BUTTON - number - 24.0;
        let book = fit.min(BOOK_MAX).min(room.max(BOOK_MIN));
        let h = TITLE_HEIGHT;
        let y = self.line_up();
        self.home.setFrame(rect(start, y, HOME_BUTTON, h));
        self.book.setFrame(rect(start + HOME_BUTTON + 4.0, y, book, h));
        self.page.setFrame(rect(start + HOME_BUTTON + 4.0 + book + 10.0, y + ((h - 14.0) / 2.0).floor(), number, 14.0));
        let width = start + HOME_BUTTON + 4.0 + book + 10.0 + number + 4.0;
        for v in [&**self.home as &NSView, &self.book, &self.page] {
            v.setHidden(false);
        }
        self.view.setFrameSize(NSSize::new(width, self.view.frame().size.height.max(h)));
        self.holder.setHidden(false);
    }

    /// Puts the chevrons on the title bar's middle line and says where the rest goes.
    fn line_up(&self) -> f64 {
        let y = ((self.view.frame().size.height - style::TITLE_HEIGHT) / 2.0).floor().max(0.0);
        for (n, v) in [&self.back, &self.forward].into_iter().enumerate() {
            v.setFrame(rect(n as f64 * style::NAV_BUTTON, y, style::NAV_BUTTON, style::TITLE_HEIGHT));
        }
        y
    }

    /// Only Back and Forward, as on the home page.
    pub fn hide(&self) {
        for v in [&**self.home as &NSView, &self.book, &self.page] {
            v.setHidden(true);
        }
        let h = self.view.frame().size.height.max(style::TITLE_HEIGHT);
        self.view.setFrameSize(NSSize::new(2.0 * style::NAV_BUTTON + 4.0, h));
        self.line_up();
        self.holder.setHidden(false);
    }

    /// The book button, for the menu to hang from.
    pub fn anchor(&self) -> &NSView {
        &self.book
    }
}

/// The way back to the library in full screen, where macOS hides the title bar.
pub struct Corner(Pill, Retained<NSButton>);

impl Corner {
    pub fn new(mtm: MainThreadMarker, parent: &NSView, target: &AnyObject, go_back: Sel, go_home: Sel) -> Corner {
        let (w, h) = style::CORNER;
        let nav = style::NAV_BUTTON;
        let pill = Pill::new(mtm, w + nav, h, h / 2.0);
        let back = chevron(mtm, style::BACK_SYMBOL, style::BACK, target, go_back);
        back.setFrame(rect(4.0, 0.0, nav, h));
        pill.add(&back);
        let button = unsafe { NSButton::buttonWithTitle_target_action(&ns(style::LIBRARY), Some(target), Some(go_home), mtm) };
        button.setBordered(false);
        button.setFont(Some(&font(crate::bar::style::TEXT_SIZE, false)));
        button.setImage(symbol(style::HOME_SYMBOL, style::LIBRARY).as_deref());
        button.setImagePosition(NSCellImagePosition::ImageLeading);
        button.setImageHugsTitle(true);
        button.setContentTintColor(Some(&style::text()));
        button.setFrame(rect(nav, 0.0, w, h));
        button.setToolTip(Some(&ns(style::HOME)));
        describe(&button, style::LIBRARY);
        pill.add(&button);
        let height = parent.bounds().size.height;
        pill.outer.setFrame(rect(style::CORNER_GAP, height - style::CORNER_GAP - h, w + nav, h));
        pill.outer.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMinYMargin);
        parent.addSubview(&pill.outer);
        Corner(pill, back)
    }

    pub fn show(&self, on: bool) {
        self.0.show(on);
    }

    pub fn nav(&self, back: Option<&str>) {
        point(&self.1, style::BACK, back);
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
    fn cover_colours_are_spread_and_not_side_by_side() {
        let mut each = [0usize; theme::COVERS.len()];
        let links: Vec<String> = (0..1000).map(|n| format!("https://site{}.example.invalid/p/{n}", n % 7)).collect();
        for l in &links {
            each[tint(l)] += 1;
        }
        assert!(each.iter().all(|&n| (120..215).contains(&n)), "{each:?}");
        for across in [1, 2, 3, 6] {
            let c = apart(links.iter().map(String::as_str), across);
            for (n, &x) in c.iter().enumerate() {
                assert!((n % across == 0 || x != c[n - 1] || across == 1) && (n < across || x != c[n - across]), "{across} {n}");
            }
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
    fn progress_is_worded() {
        assert_eq!(style::progress(21, 352, true), "Page 21 of 352");
        assert_eq!((style::progress(1, 352, false), style::progress(1, 0, false)), ("352 pages".into(), "Not opened yet".into()));
    }
}
