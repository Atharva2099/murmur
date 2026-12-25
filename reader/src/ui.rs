//! The window: PDFKit's view, the menu, clicks and arrow keys, the tint on the marked sentence,
//! and the work of copying pages and laying them out while the window stays live.
//!
//! AppKit calls back into this file from inside calls made by it, so `State` is only borrowed for
//! as long as it takes to read or change it, never across a call into AppKit.

use crate::audio::{self, Player};
use crate::bar::{self, Bar};
use crate::layout::{self, Page, Rect};
use crate::pdf::{self, Capture, Document};
use crate::play::{self, Cmd, Engine};
use crate::reader::{self, Book, Pos, Reader};
use crate::voice::{self, Voice};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{AnyThread, DefinedClass, Encoding, MainThreadMarker, MainThreadOnly, RefEncode, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_pdf_kit::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const NAME: &str = "Murmur Reader";
/// Main-thread time one slice of page copying takes, and the gap left after it for everything else.
const SLICE: Duration = Duration::from_millis(8);
const GAP: f64 = 0.004;
/// The longest a click waits, to see whether it is half of a double click.
const HOLD: f64 = 0.25;
/// A pointer that moved further than this was dragging, not clicking.
const STILL: f64 = 4.0;

// ---- Main thread ----

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(q: *const c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
}

fn on_main(f: impl FnOnce() + Send + 'static) {
    extern "C" fn run(p: *mut c_void) {
        let f = unsafe { Box::from_raw(p as *mut Box<dyn FnOnce() + Send>) };
        f()
    }
    let b: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(b).cast(), run) }
}

// ---- The voice thread ----

impl play::Speech for Voice {
    fn rate(&self) -> u32 {
        Voice::rate(self)
    }
    fn begin(&mut self, voice: &str, say: &str, seed: u64) -> Result<play::Chunks, String> {
        let stream = self.stream(voice, say, seed)?;
        Ok(Box::new(stream.map(|c| c.map_err(|e| e.to_string()))))
    }
}

impl play::Sound for Player {
    fn push(&self, id: usize, pcm: &[f32]) {
        Player::push(self, id, pcm)
    }
    fn left(&self) -> f32 {
        Player::left(self)
    }
    fn sentence(&self) -> Option<usize> {
        Player::sentence(self)
    }
    fn start(&self) -> bool {
        Player::start(self)
    }
    fn pause(&self) {
        Player::pause(self)
    }
    fn drain(&self) {
        Player::drain(self)
    }
    fn is_running(&self) -> bool {
        Player::is_running(self)
    }
    fn speed(&self, s: f32) {
        Player::speed(self, s)
    }
}

struct Mac {
    volume: f32,
}

impl play::World for Mac {
    type Voice = Voice;
    type Out = Player;
    fn voice(&mut self) -> Result<Voice, String> {
        Voice::load()
    }
    fn output(&mut self, rate: u32, speed: f32) -> Result<Player, String> {
        let p = Player::new(rate, speed)?;
        p.volume(self.volume);
        Ok(p)
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn freed(&mut self) {
        audio::give_back_memory();
    }
}

/// Starts the voice thread. It sleeps until told something.
fn voice_thread(volume: f32, speed: f32, voice: String) -> Sender<Cmd> {
    let (tx, rx) = channel();
    // For testing the unload without two minutes' wait.
    let unload = std::env::var("MURMUR_READER_UNLOAD").ok().and_then(|s| s.parse().ok()).map_or(play::UNLOAD, Duration::from_secs);
    std::thread::spawn(move || {
        let emit = |e| {
            on_main(move || {
                if let Some(u) = ui() {
                    u.event(e);
                }
            })
        };
        Engine::new(Mac { volume }, speed, voice, unload, emit).run(rx);
    });
    tx
}

// ---- State ----

/// What a hidden `shot` run does once the document is ready.
pub struct Shot {
    pub page: usize,
    /// Which of the sentences starting on the page, from 1; negative counts from the end.
    pub sentence: Option<isize>,
    pub zoom: f64,
    pub click: bool,
    /// A click at a point of the page, as displayed.
    pub at: Option<(f64, f64)>,
    pub keys: String,
    pub size: (f64, f64),
    pub dark: bool,
    pub light: bool,
    pub out: PathBuf,
    /// For the hidden `play` command.
    pub play: Option<Play>,
}

/// Plays, muted, from the sentence asked for, and does things at set times.
pub struct Play {
    pub seconds: f64,
    pub speed: f32,
    /// Start as soon as the first pages can be clicked, not when the whole book is laid out.
    pub early: bool,
    /// (seconds, what): a key as for `--keys`, `u` scroll away, `b` back to reading, `p` picture,
    /// `c` click the next sentence, `d` double click it, `o` open the file again.
    pub actions: Vec<(f64, char)>,
}

/// What was going on before a click: the mark, and whether it was being read.
struct Before {
    mark: Option<reader::Mark>,
    intent: reader::Intent,
}

#[derive(Default)]
struct State {
    doc: Option<Document>,
    /// A second copy of the file to copy pages from, dropped once all are copied: what PDFKit
    /// keeps for every character asked about goes with it.
    spare: Option<Document>,
    generation: u64,
    reader: Option<Reader>,
    pages: Vec<Option<Arc<Page>>>,
    partial: Option<Capture>,
    /// A window layout is on its way, or the whole document's has been sent.
    laying_window: bool,
    sent_full: bool,
    ticking: bool,
    /// The tint: page index and box, as displayed.
    tint: Vec<(usize, Rect)>,
    overlays: Vec<Retained<Overlay>>,
    /// Where the button went down, the click count, whether it was on a link, and what text was
    /// selected then.
    down: Option<(NSPoint, isize, bool, Option<String>)>,
    opened: Option<Instant>,
    clickable: bool,
    slowest: Duration,
    /// A click waiting out the double-click time.
    pending: Option<Pos>,
    /// The presses, and what the latest click changed.
    clicks: reader::Clicks<Before>,
    /// The wish in the reader came from a click or Space, so it is to be read when it can be.
    wish_plays: bool,
    /// The user has scrolled off to look at something else.
    away: bool,
    /// The page number reading is waiting for.
    need: Option<usize>,
    note: Option<String>,
}

struct Ui {
    window: Retained<Window>,
    view: Retained<PDFView>,
    empty: Retained<NSView>,
    notice: Retained<NSTextField>,
    target: Retained<Target>,
    shot: Option<Shot>,
    bar: Bar,
    voice_tx: Sender<Cmd>,
    /// How the playback loop last said things were.
    status: RefCell<play::Status>,
    /// Counts what has been sent, to drop news from before it.
    seq: Cell<u64>,
    /// What has been asked of the playback loop.
    intent: Cell<reader::Intent>,
    speed: Cell<f32>,
    voice: RefCell<String>,
    /// When a `play` run began, and when playing was last asked for.
    ran: Cell<Option<Instant>>,
    asked: Cell<Option<Instant>>,
    /// When the window last became key, in the time events are stamped with.
    keyed: Cell<f64>,
    state: RefCell<State>,
}

thread_local!(static UI: OnceCell<Rc<Ui>> = const { OnceCell::new() });

fn ui() -> Option<Rc<Ui>> {
    UI.with(|u| u.get().cloned())
}

/// Timings on stderr, for measuring.
fn timing(what: &str, since: Option<Instant>) {
    if let (Some(t), true) = (since, std::env::var_os("MURMUR_READER_TIMING").is_some()) {
        eprintln!("{what}: {} ms", t.elapsed().as_millis());
    }
}

// ---- Classes ----

define_class!(
    // SAFETY: NSWindow allows subclassing, and this has no Drop.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct Window;

    impl Window {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let kind = event.r#type();
            if kind == NSEventType::KeyDown {
                if ui().is_some_and(|u| u.key(event)) {
                    return;
                }
                // Up, Down, Page Up and Down, Home and End scroll the page: the user's doing.
                if matches!(event.keyCode(), 125 | 126 | 116 | 121 | 115 | 119) {
                    let _: () = unsafe { msg_send![super(self), sendEvent: event] };
                    ui().inspect(|u| u.user_scrolled());
                    return;
                }
            }
            if kind == NSEventType::LeftMouseDown {
                if let Some(u) = ui() {
                    u.down(event);
                }
            }
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            let Some(u) = ui() else { return };
            if kind == NSEventType::LeftMouseUp {
                u.up(event.locationInWindow());
            } else if kind == NSEventType::LeftMouseDown {
                // PDFKit may have followed the pointer itself and taken the button coming up.
                let now = NSApplication::sharedApplication(self.mtm()).currentEvent();
                if let Some(e) = now.filter(|e| e.r#type() == NSEventType::LeftMouseUp) {
                    u.up(e.locationInWindow());
                }
            }
        }

        #[unsafe(method(draggingEntered:))]
        fn entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dropped(info).is_some() { NSDragOperation::Copy } else { NSDragOperation::None }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            let Some(path) = dropped(info) else { return Bool::NO };
            // After the drag is over: an alert or password prompt would otherwise hold it open.
            on_main(move || {
                if let Some(u) = ui() {
                    u.open(&path);
                }
            });
            Bool::YES
        }
    }
);

fn dropped(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<PathBuf> {
    let text = info.draggingPasteboard().stringForType(unsafe { NSPasteboardTypeFileURL })?;
    let path = NSURL::URLWithString(&text)?.path()?.to_string();
    path.to_ascii_lowercase().ends_with(".pdf").then(|| path.into())
}

define_class!(
    // SAFETY: NSView allows subclassing, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = usize]
    /// The tint over one page. PDFKit keeps it on the page through scrolling, zoom and rotation.
    struct Overlay;

    impl Overlay {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            if let Some(u) = ui() {
                u.draw(self, *self.ivars());
            }
        }

        // Clicks, selection and links go to the page underneath.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _at: NSPoint) -> *const NSView {
            std::ptr::null()
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Target;

    impl Target {
        #[unsafe(method(open:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            if let Some(u) = ui() {
                u.choose();
            }
        }
        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| unsafe { u.view.zoomIn(None) });
        }
        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| unsafe { u.view.zoomOut(None) });
        }
        #[unsafe(method(actualSize:))]
        fn actual_size(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| unsafe { u.view.setScaleFactor(1.0) });
        }
        #[unsafe(method(zoomToFit:))]
        fn zoom_to_fit(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| unsafe { u.view.setAutoScales(true) });
        }
        #[unsafe(method(tick))]
        fn tick(&self) {
            if let Some(u) = ui() {
                u.tick();
            }
        }
        #[unsafe(method(playPause:))]
        fn play_pause(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.toggle());
        }
        #[unsafe(method(previousSentence:))]
        fn previous(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.arrow(false));
        }
        #[unsafe(method(nextSentence:))]
        fn next(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.arrow(true));
        }
        #[unsafe(method(slower:))]
        fn slower(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.set_speed(reader::preset(u.speed.get(), false)));
        }
        #[unsafe(method(faster:))]
        fn faster(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.set_speed(reader::preset(u.speed.get(), true)));
        }
        #[unsafe(method(stopReading:))]
        fn stop_reading(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.stop());
        }
        // A disabled item leaves its key to whatever is being typed into.
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> Bool {
            let playback = [sel!(playPause:), sel!(previousSentence:), sel!(nextSentence:), sel!(slower:), sel!(faster:), sel!(stopReading:)];
            let ours = item.action().is_some_and(|a| playback.contains(&a));
            Bool::new(!ours || ui().is_some_and(|u| u.keys_are_ours()))
        }
        /// The wait for a second click is over.
        #[unsafe(method(begin))]
        fn begin(&self) {
            ui().inspect(|u| u.begin());
        }
        /// A link has been followed.
        #[unsafe(method(linked))]
        fn linked(&self) {
            ui().inspect(|u| u.user_scrolled());
        }
        /// The user is scrolling the page.
        #[unsafe(method(live:))]
        fn live(&self, _note: &NSNotification) {
            ui().inspect(|u| u.user_scrolled());
        }
        #[unsafe(method(act))]
        fn act(&self) {
            ui().inspect(|u| u.act());
        }
        #[unsafe(method(scrolled:))]
        fn scrolled(&self, _note: &NSNotification) {
            if let Some(u) = ui() {
                u.title();
                u.kick();
            }
        }
        #[unsafe(method(moved:))]
        fn moved(&self, _note: &NSNotification) {
            if let Some(u) = ui() {
                u.title();
                u.redraw();
                u.kick();
            }
        }
        #[unsafe(method(script))]
        fn script(&self) {
            if let Some(u) = ui() {
                u.script();
            }
        }
        #[unsafe(method(snap))]
        fn snap(&self) {
            if let Some(u) = ui() {
                u.snap();
            }
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSApplicationDelegate for Target {
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            // One window, so the last one asked for.
            let path = urls.iter().filter_map(|u| u.path()).last();
            if let (Some(u), Some(p)) = (ui(), path) {
                u.open(Path::new(&p.to_string()));
            }
        }
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, visible: bool) -> bool {
            if !visible {
                ui().inspect(|u| u.window.makeKeyAndOrderFront(None));
            }
            true
        }
    }

    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowDidBecomeKey:))]
        fn keyed(&self, _note: &NSNotification) {
            ui().inspect(|u| u.keyed.set(NSProcessInfo::processInfo().systemUptime()));
        }
        #[unsafe(method(windowDidResize:))]
        fn resized(&self, _note: &NSNotification) {
            ui().inspect(|u| u.update_bar());
        }
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, _note: &NSNotification) {
            ui().inspect(|u| u.close());
        }
    }

    unsafe impl PDFPageOverlayViewProvider for Target {
        #[unsafe(method_id(pdfView:overlayViewForPage:))]
        fn overlay(&self, _view: &PDFView, page: &PDFPage) -> Option<Retained<NSView>> {
            new_overlay(self.mtm(), page)
        }
    }
);

fn new_overlay(mtm: MainThreadMarker, page: &PDFPage) -> Option<Retained<NSView>> {
    let u = ui()?;
    let doc = u.state.borrow().doc.clone()?;
    let index = unsafe { doc.raw().indexForPage(page) };
    let this = Overlay::alloc(mtm).set_ivars(index);
    let overlay: Retained<Overlay> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
    multiply(&overlay);
    let mut s = u.state.borrow_mut();
    s.overlays.retain(|o| o.window().is_some());
    s.overlays.push(overlay.clone());
    Some(Retained::into_super(overlay))
}

/// Mixes the overlay into the page under it as a highlighter does: white takes the colour and
/// black stays black.
fn multiply(overlay: &NSView) {
    overlay.setWantsLayer(true);
    // Core Animation's own way, without linking QuartzCore.
    let layer: Option<Retained<AnyObject>> = unsafe { msg_send![overlay, layer] };
    if let Some(layer) = layer {
        let filter = NSString::from_str("multiplyBlendMode");
        let _: () = unsafe { msg_send![&*layer, setCompositingFilter: &*filter] };
    }
}

// ---- Behaviour ----

impl Ui {
    fn alert(&self, message: &str) {
        if self.shot.is_some() {
            eprintln!("{message}");
            std::process::exit(1);
        }
        let alert = NSAlert::new(self.window.mtm());
        alert.setMessageText(ns_string!("Cannot open this file"));
        alert.setInformativeText(&NSString::from_str(message));
        alert.runModal();
    }

    /// Asks until the password opens the document or the user gives up. It is handed straight to
    /// PDFKit and the field emptied: never kept, never written anywhere.
    fn unlock(&self, doc: &Document, spare: Option<&Document>, name: &str) -> bool {
        if self.shot.is_some() {
            eprintln!("{name} needs a password");
            std::process::exit(1);
        }
        let mtm = self.window.mtm();
        let mut wrong = false;
        loop {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&format!("{name} is locked")));
            if wrong {
                alert.setInformativeText(ns_string!("That password did not work. Try again."));
            }
            alert.addButtonWithTitle(ns_string!("Unlock"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            let field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(240.0, 24.0)));
            alert.setAccessoryView(Some(&field));
            alert.layout();
            alert.window().setInitialFirstResponder(Some(&field));
            let answer = alert.runModal();
            let password = field.stringValue();
            let open = answer == NSAlertFirstButtonReturn && doc.unlock(&password);
            // While the password is at hand, and nowhere else.
            if let (true, Some(spare)) = (open, spare) {
                spare.unlock(&password);
            }
            field.setStringValue(ns_string!(""));
            if open || answer != NSAlertFirstButtonReturn {
                return open;
            }
            wrong = true;
        }
    }

    fn choose(&self) {
        let panel = NSOpenPanel::openPanel(self.window.mtm());
        let types = NSArray::from_retained_slice(&[NSString::from_str("pdf")]);
        // The newer way of saying this needs another framework linked.
        let _: () = unsafe { msg_send![&*panel, setAllowedFileTypes: &*types] };
        if panel.runModal() == NSModalResponseOK {
            if let Some(path) = panel.URL().and_then(|u| u.path()) {
                self.open(Path::new(&path.to_string()));
            }
        }
    }

    /// Replaces the document, or says why not and leaves the old one.
    fn open(&self, path: &Path) {
        let start = Instant::now();
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        self.window.makeKeyAndOrderFront(None);
        let doc = match Document::load(path) {
            Ok(d) => d,
            Err(e) => return self.alert(&e),
        };
        let spare = Document::load(path).ok();
        if doc.locked() && !self.unlock(&doc, spare.as_ref(), &name) {
            return;
        }
        if doc.pages() == 0 {
            return self.alert(&format!("{name} is damaged: it has no pages"));
        }
        // Only if it is as good as the one on screen; if not, that one does.
        let spare = spare.filter(|s| !s.locked() && s.pages() == doc.pages());
        self.forget();
        {
            let mut s = self.state.borrow_mut();
            s.doc = Some(doc.clone());
            s.spare = spare;
            s.reader = Some(Reader::new(s.generation, doc.pages()));
            s.pages = vec![None; doc.pages()];
            s.opened = Some(start);
        }
        self.empty.setHidden(true);
        self.view.setHidden(false);
        unsafe {
            self.view.setDocument(Some(doc.raw()));
            self.view.setAutoScales(true);
        }
        self.window.setTitle(&NSString::from_str(&name));
        self.window.makeFirstResponder(unsafe { self.view.documentView() }.as_deref().map(|v| &**v));
        self.follow();
        self.title();
        // A test run goes to its page at once, so that pages are copied from there.
        if let Some(s) = self.shot.as_ref().filter(|s| s.play.is_some()) {
            if let Some(page) = doc.page(s.page - 1) {
                unsafe { self.view.goToPage(&page) };
            }
        }
        self.kick();
    }

    /// Keeps the subtitle and the page copying up with scrolling.
    fn follow(&self) {
        let Some(clip) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()).map(|s| s.contentView()) else { return };
        clip.setPostsBoundsChangedNotifications(true);
        let center = NSNotificationCenter::defaultCenter();
        let name = unsafe { NSViewBoundsDidChangeNotification };
        unsafe {
            center.removeObserver_name_object(&self.target, Some(name), None);
            center.addObserver_selector_name_object(&self.target, sel!(scrolled:), Some(name), Some(&clip));
        }
        // Posted only for scrolling the user does, never for ours.
        let Some(scroll) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()) else { return };
        let name = unsafe { NSScrollViewDidLiveScrollNotification };
        unsafe {
            center.removeObserver_name_object(&self.target, Some(name), None);
            center.addObserver_selector_name_object(&self.target, sel!(live:), Some(name), Some(&scroll));
        }
    }

    /// Drops the document. Whatever is still being worked on for it is ignored from here on.
    fn forget(&self) {
        self.hold_off();
        {
            let mut s = self.state.borrow_mut();
            let generation = s.generation + 1;
            let ticking = s.ticking;
            *s = State { generation, ticking, ..State::default() };
        }
        self.send(Cmd::Close { generation: self.state.borrow().generation });
        *self.status.borrow_mut() = play::Status::default();
        self.intent.set(reader::Intent::default());
        self.notice.setHidden(true);
        unsafe { self.view.setDocument(None) };
        self.update_bar();
    }

    fn close(&self) {
        self.forget();
        self.view.setHidden(true);
        self.empty.setHidden(false);
        self.window.setTitle(&NSString::from_str(NAME));
        self.window.setSubtitle(ns_string!(""));
    }

    /// The index of the page in the middle of the view. PDFKit's `currentPage` does not follow
    /// scrolling done from here.
    fn current(&self, doc: &Document) -> usize {
        let middle = NSPoint::new(self.view.bounds().mid().x, self.view.bounds().mid().y);
        let page = unsafe { self.view.pageForPoint_nearest(middle, true) };
        let index = page.map_or(0, |p| unsafe { doc.raw().indexForPage(&p) });
        if index < doc.pages() { index } else { 0 }
    }

    fn title(&self) {
        let Some(doc) = self.state.borrow().doc.clone() else { return };
        let text = format!("Page {} of {}", self.current(&doc) + 1, doc.pages());
        self.window.setSubtitle(&NSString::from_str(&text));
    }

    fn kick(&self) {
        let mut s = self.state.borrow_mut();
        if !s.ticking && s.doc.is_some() {
            s.ticking = true;
            drop(s);
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(tick), None, GAP) };
        }
    }

    /// One slice of copying, then any layout that can now be started.
    fn tick(&self) {
        let start = Instant::now();
        let (doc, source, mut partial, mut have) = {
            let mut s = self.state.borrow_mut();
            s.ticking = false;
            let Some(doc) = s.doc.clone() else { return };
            let have: Vec<bool> = s.pages.iter().map(Option::is_some).collect();
            (doc.clone(), s.spare.clone().unwrap_or(doc), s.partial.take(), have)
        };
        // While reading, the pages around the reading matter more than those looked at.
        let playing = self.intent.get().playing;
        let seen = {
            let s = self.state.borrow();
            let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref()).map(|m| m.pos.page);
            s.need.or(mark.filter(|_| playing))
        };
        let seen = seen.unwrap_or_else(|| self.current(&doc) + 1);
        let focus = self.state.borrow().reader.as_ref().map_or(seen, |r| r.focus(seen)) - 1;
        let mut done: Vec<(usize, Page)> = vec![];
        while start.elapsed() < SLICE {
            // Reading in a new page is one call into PDFKit that cannot be cut short (up to some
            // 30 ms on a busy page), so it is not started late in a slice.
            if partial.is_none() && start.elapsed() > SLICE / 4 {
                break;
            }
            let mut c = match partial.take() {
                Some(c) => c,
                None => match reader::next_capture(&have, focus) {
                    Some(i) => source.begin(i),
                    None => break,
                },
            };
            if c.advance(Some(start + SLICE)) {
                have[c.index] = true;
                done.push((c.index, c.out));
            } else {
                partial = Some(c);
                break;
            }
        }
        let more = {
            let mut s = self.state.borrow_mut();
            s.partial = partial;
            for (i, p) in done {
                s.pages[i] = Some(Arc::new(p));
            }
            s.slowest = s.slowest.max(start.elapsed());
            have.contains(&false)
        };
        drop(source);
        if !more {
            let done = self.state.borrow_mut().spare.take();
            drop(done);
        }
        self.lay(focus);
        if more {
            self.kick();
        }
    }

    /// Sends pages to be laid out off the main thread: all of them once they are all here, and
    /// until then the ones around `focus` (an index) if they are not covered yet.
    fn lay(&self, focus: usize) {
        let (generation, pages, covered) = {
            let mut s = self.state.borrow_mut();
            let count = s.pages.len();
            let full = !s.sent_full && s.pages.iter().all(Option::is_some);
            let range = if full {
                0..count
            } else if !s.sent_full && !s.laying_window && s.reader.as_ref().is_some_and(|r| r.wants(focus + 1)) {
                reader::window(focus, count)
            } else {
                return;
            };
            let Some(pages) = s.pages[range.clone()].iter().cloned().collect::<Option<Vec<_>>>() else { return };
            if full {
                timing("all pages copied", s.opened);
                s.sent_full = true;
            } else {
                s.laying_window = true;
            }
            (s.generation, pages, if full { 1..count + 1 } else { reader::trusted(&range, count) })
        };
        std::thread::spawn(move || {
            let book = Book::new(layout::layout(&pages), covered);
            on_main(move || {
                if let Some(u) = ui() {
                    u.laid(generation, book);
                }
            });
        });
    }

    fn laid(&self, generation: u64, book: Book) {
        let (wish, full, notice) = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let notice = book.notice();
            let Some(r) = &mut s.reader else { return };
            if !r.accept(generation, book) {
                return;
            }
            s.laying_window = false;
            let full = r.full();
            if !s.clickable {
                s.clickable = true;
                timing("first page clickable", s.opened);
            }
            if full {
                timing("full layout", s.opened);
                timing_slowest(s.slowest);
            }
            let lines = r.book.as_ref().map_or_else(Vec::new, Book::lines);
            let beyond = r.book.as_ref().map_or(1, Book::beyond);
            self.log(&format!("layout: {} sentences, up to page {}{}", lines.len(), beyond - 1, if full { ", all" } else { "" }));
            self.send(Cmd::Lines { generation, lines, beyond, complete: full });
            if s.need.is_some_and(|n| r.ready(n)) || full {
                s.need = None;
            }
            (r.wish, full, notice.filter(|_| full))
        };
        if let Some(text) = notice {
            self.notice.setStringValue(&NSString::from_str(&text));
            self.notice.setHidden(false);
        }
        // Something asked for before the pages were ready.
        if wish.is_some() {
            let seen = self.seen();
            let (done, plays) = {
                let mut s = self.state.borrow_mut();
                let s = &mut *s;
                let pages = &s.pages;
                let Some(r) = &mut s.reader else { return };
                let done = r.resolve(&seen, |n| pages.get(n.wrapping_sub(1))?.as_deref()).is_some();
                (done, s.wish_plays)
            };
            if done {
                self.go(plays || self.intent.get().playing, "wished");
            }
        }
        self.mark_changed();
        self.update_bar();
        self.kick();
        if self.shot.is_some() {
            let early = self.shot.as_ref().and_then(|s| s.play.as_ref()).is_some_and(|p| p.early);
            if (early && self.ran.get().is_none()) || (full && !early) {
                unsafe { self.target.performSelector_withObject_afterDelay(sel!(script), None, if early { 0.0 } else { 0.5 }) };
            }
        }
    }

    /// The visible part of each page on screen, by page number. Worked out from the geometry:
    /// PDFKit's own `visiblePages` can be empty just after it has been told to go somewhere.
    fn seen(&self) -> Vec<(usize, Rect)> {
        let Some(doc) = self.state.borrow().doc.clone() else { return vec![] };
        let bounds = self.view.bounds();
        let here = self.current(&doc);
        (here.saturating_sub(8)..(here + 9).min(doc.pages()))
            .filter_map(|i| {
                let page = doc.page(i)?;
                let r = unsafe { self.view.convertRect_toPage(bounds, &page) };
                let r = Rect { x0: r.origin.x, y0: r.origin.y, x1: r.origin.x + r.size.width, y1: r.origin.y + r.size.height };
                let r = pdf::to_shown(pdf::transform(&page), r);
                let crop = unsafe { page.boundsForBox(PDFDisplayBox::CropBox) };
                let whole = Rect { x0: crop.origin.x, y0: crop.origin.y, x1: crop.origin.x + crop.size.width, y1: crop.origin.y + crop.size.height };
                let whole = pdf::to_shown(pdf::transform(&page), whole);
                let r = Rect { x0: r.x0.max(whole.x0), y0: r.y0.max(whole.y0), x1: r.x1.min(whole.x1), y1: r.y1.min(whole.y1) };
                (r.x1 > r.x0 && r.y1 > r.y0).then_some((i + 1, r))
            })
            .collect()
    }

    /// Works out the boxes of the marked sentence again and draws them.
    fn mark_changed(&self) {
        {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let pages = &s.pages;
            let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref());
            s.tint = mark.map_or_else(Vec::new, |m| reader::tint(m, |n| pages.get(n.wrapping_sub(1))?.as_deref()));
        }
        self.redraw();
    }

    fn redraw(&self) {
        let overlays = self.state.borrow().overlays.clone();
        for o in overlays {
            o.setNeedsDisplay(true);
        }
    }

    /// A box of a page as displayed, in the PDF view's own coordinates.
    fn on_view(&self, doc: &Document, index: usize, r: Rect) -> Option<NSRect> {
        let page = doc.page(index)?;
        let r = pdf::to_page(pdf::transform(&page), r);
        let r = NSRect::new(NSPoint::new(r.x0, r.y0), NSSize::new(r.x1 - r.x0, r.y1 - r.y0));
        Some(unsafe { self.view.convertRect_fromPage(r, &page) })
    }

    fn draw(&self, overlay: &Overlay, index: usize) {
        let (doc, boxes) = {
            let s = self.state.borrow();
            let Some(doc) = s.doc.clone() else { return };
            (doc, s.tint.iter().filter(|t| t.0 == index).map(|t| t.1).collect::<Vec<_>>())
        };
        if boxes.is_empty() {
            return;
        }
        // One path, so that lines whose boxes overlap are not tinted twice.
        let path = NSBezierPath::bezierPath();
        for r in boxes {
            if let Some(r) = self.on_view(&doc, index, r) {
                path.appendBezierPathWithRect(overlay.convertRect_fromView(r, Some(&self.view)));
            }
        }
        // Multiplied into the page, so it can be solid.
        let (red, green, blue, alpha) = bar::style::HIGHLIGHT;
        NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, alpha).setFill();
        path.fill();
    }

    /// Scrolls the start of the marked sentence into the upper third, unless it is well in view.
    fn reveal(&self) {
        let (doc, first) = {
            let s = self.state.borrow();
            let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref());
            let first = mark.and_then(|m| {
                let a = m.anchors.first()?;
                let p = s.pages.get(a.page.wrapping_sub(1))?.as_deref()?;
                let bars = reader::bars(p, a.start, a.end, m.kind, &reader::Look::new(p));
                // Sideways scrolling looks at the whole sentence, not only its first line.
                let first = *bars.first()?;
                let left = bars.iter().fold(first, |a, b| Rect { x0: a.x0.min(b.x0), ..a });
                Some((a.page - 1, first, left))
            });
            (s.doc.clone(), first)
        };
        let (Some(doc), Some((index, rect, left))) = (doc, first) else { return };
        let (Some(rect), Some(left), Some(inside)) = (self.on_view(&doc, index, rect), self.on_view(&doc, index, left), unsafe { self.view.documentView() }) else { return };
        let Some(scroll) = inside.enclosingScrollView() else { return };
        let clip = scroll.contentView();
        let r = clip.convertRect_fromView(rect, Some(&self.view));
        let mut to = clip.bounds();
        let flipped = clip.isFlipped();
        let top = if flipped { r.min().y - to.min().y } else { to.max().y - r.max().y };
        // What the bar covers is not somewhere to read.
        let covered = self.bar.covers() / unsafe { self.view.scaleFactor() }.max(0.1);
        let down = reader::scroll(top, top + r.size.height, to.size.height - covered);
        let x = clip.convertRect_fromView(left, Some(&self.view)).min().x;
        let aside = x < to.min().x || r.min().x > to.max().x - 20.0;
        if down.is_none() && !aside {
            return;
        }
        let down = down.unwrap_or(0.0);
        to.origin.y += if flipped { down } else { -down };
        if aside {
            to.origin.x = x - 20.0;
        }
        let to = clip.constrainBoundsRect(to).origin;
        if bar::reduce_motion() {
            clip.scrollToPoint(to);
        } else {
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext().setDuration(bar::style::SCROLL);
            let animator: Retained<NSClipView> = unsafe { msg_send![&*clip, animator] };
            animator.setBoundsOrigin(to);
            NSAnimationContext::endGrouping();
        }
        scroll.reflectScrolledClipView(&clip);
    }

    // ---- Playback ----

    fn send(&self, c: Cmd) {
        let _ = self.voice_tx.send(c);
    }

    fn next_seq(&self) -> u64 {
        self.seq.set(self.seq.get() + 1);
        self.seq.get()
    }

    /// Where the mark is.
    fn marked_pos(&self) -> Option<Pos> {
        self.state.borrow().reader.as_ref()?.mark.as_ref().map(|m| m.pos)
    }

    fn expect(&self, change: impl FnOnce(&mut reader::Intent)) {
        let mut i = self.intent.get();
        change(&mut i);
        self.intent.set(i);
    }

    fn seek(&self, at: Pos, play: bool, why: &'static str) {
        let generation = self.state.borrow().generation;
        if play {
            self.asked.set(Some(Instant::now()));
        }
        self.state.borrow_mut().note = None;
        self.expect(|i| i.seek(play));
        self.send(Cmd::Seek { generation, seq: self.next_seq(), at, play, why });
    }

    /// Reads from the mark, or only moves there, and follows along again.
    fn go(&self, play: bool, why: &'static str) {
        self.state.borrow_mut().away = false;
        if let Some(at) = self.marked_pos() {
            self.seek(at, play, why);
        }
        self.reveal();
        self.update_bar();
    }

    /// Takes back a click that is still waiting.
    fn hold_off(&self) {
        unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
        self.state.borrow_mut().pending = None;
    }

    /// A clicked sentence is read after a moment, so that a double click does not blurt.
    fn read_soon(&self, at: Pos) {
        self.hold_off();
        // News of what was being read before is no longer wanted.
        self.next_seq();
        {
            let mut s = self.state.borrow_mut();
            (s.pending, s.away, s.note) = (Some(at), false, None);
        }
        let wait = NSEvent::doubleClickInterval().min(HOLD);
        unsafe { self.target.performSelector_withObject_afterDelay(sel!(begin), None, wait) };
        self.update_bar();
    }

    fn begin(&self) {
        let pending = self.state.borrow_mut().pending.take();
        if let Some(at) = pending {
            self.seek(at, true, "click");
        }
    }

    /// A double click: whatever was going on before its first half goes on.
    fn restore(&self, before: Before) {
        let waiting = {
            let s = self.state.borrow();
            // Not read yet, or on a page not laid out yet.
            s.pending.is_some() || s.reader.as_ref().is_some_and(|r| r.wish.is_some())
        };
        self.hold_off();
        let at = before.mark.as_ref().map(|m| m.pos);
        if let Some(r) = &mut self.state.borrow_mut().reader {
            (r.mark, r.wish) = (before.mark, None);
        }
        if waiting {
            // Nothing was sent yet, so there is only the news held back to ask for again.
            self.intent.set(before.intent);
            self.send(Cmd::Sync { seq: self.next_seq() });
        } else if let Some(at) = at.filter(|_| before.intent.placed) {
            self.seek(at, before.intent.playing, "restore");
        } else {
            self.expect(reader::Intent::stop);
            self.send(Cmd::Stop { seq: self.next_seq() });
        }
        self.mark_changed();
        self.update_bar();
    }

    /// Space, and the play button.
    fn toggle(&self) {
        if self.state.borrow().doc.is_none() {
            return;
        }
        if self.state.borrow().pending.is_some() {
            unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
            return self.begin();
        }
        self.state.borrow_mut().note = None;
        if self.intent.get().placed {
            if !self.intent.get().playing {
                self.asked.set(Some(Instant::now()));
            }
            self.expect(reader::Intent::toggle);
            self.send(Cmd::Toggle { seq: self.next_seq() });
            self.update_bar();
        } else if self.marked_pos().is_some() {
            self.go(true, "space");
        } else {
            // Nothing marked: start with the first sentence on screen.
            self.state.borrow_mut().wish_plays = true;
            if self.walk(true) {
                self.go(true, "space");
            }
            self.kick();
        }
    }

    /// Moves the mark a sentence in the window's own book. False if it could not, yet.
    fn walk(&self, forward: bool) -> bool {
        let seen = self.seen();
        let moved = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let pages = &s.pages;
            s.reader.as_mut().and_then(|r| r.step(forward, &seen, |n| pages.get(n.wrapping_sub(1))?.as_deref()))
        };
        if moved.is_some() {
            self.mark_changed();
        }
        moved.is_some()
    }

    /// Left and Right, and their buttons.
    fn arrow(&self, forward: bool) {
        if self.state.borrow().doc.is_none() {
            return;
        }
        if self.state.borrow().pending.is_some() {
            unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
            self.begin();
        }
        {
            let mut s = self.state.borrow_mut();
            (s.away, s.note, s.wish_plays) = (false, None, false);
        }
        if self.intent.get().placed {
            self.send(Cmd::Step { seq: self.next_seq(), forward });
        } else {
            if self.walk(forward) {
                self.go(false, "arrow");
            }
            self.kick();
        }
    }

    /// Esc.
    fn stop(&self) {
        self.hold_off();
        self.expect(reader::Intent::stop);
        self.send(Cmd::Stop { seq: self.next_seq() });
        {
            let mut s = self.state.borrow_mut();
            (s.away, s.note, s.need) = (false, None, None);
            s.reader.as_mut().map(Reader::clear);
        }
        *self.status.borrow_mut() = play::Status::default();
        self.mark_changed();
        self.update_bar();
    }

    fn set_speed(&self, speed: f32) {
        self.speed.set(speed);
        // A test run leaves the user's settings alone.
        if self.shot.is_none() {
            NSUserDefaults::standardUserDefaults().setFloat_forKey(speed, ns_string!("speed"));
        }
        self.send(Cmd::Speed(speed));
        self.update_bar();
    }

    fn set_voice(&self, voice: String) {
        if self.shot.is_none() {
            unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&NSString::from_str(&voice)), ns_string!("voice")) };
        }
        *self.voice.borrow_mut() = voice.clone();
        self.send(Cmd::Voice(voice));
        self.update_bar();
    }

    fn command(&self, c: bar::Command) {
        match c {
            bar::Command::Back => self.arrow(false),
            bar::Command::Toggle => self.toggle(),
            bar::Command::Next => self.arrow(true),
            bar::Command::Speed(s) => self.set_speed(s),
            bar::Command::Voice(v) => self.set_voice(v),
            bar::Command::Follow => {
                self.state.borrow_mut().away = false;
                self.reveal();
                self.update_bar();
            }
        }
    }

    /// News from the voice thread.
    fn event(&self, e: play::Event) {
        let generation = self.state.borrow().generation;
        match e {
            play::Event::Status(st) => self.heard(st),
            play::Event::Restart { why, at } => self.log(&format!("restart ({why}) p{} at {}", at.page, at.at)),
            play::Event::Beyond { generation: g, forward } if g == generation => {
                self.state.borrow_mut().wish_plays = false;
                if self.walk(forward) {
                    self.go(self.intent.get().playing, "past the list");
                }
                self.kick();
            }
            play::Event::Note { generation: g, text } if g == generation => {
                self.log(&format!("note: {text}"));
                self.state.borrow_mut().note = Some(text);
                self.update_bar();
            }
            _ => {}
        }
    }

    fn heard(&self, st: play::Status) {
        {
            let s = self.state.borrow();
            if st.generation != s.generation || st.seq < self.seq.get() || s.pending.is_some() {
                return;
            }
        }
        self.expect(|i| i.heard(st.at.is_some(), st.playing));
        let was = std::mem::replace(&mut *self.status.borrow_mut(), st.clone());
        if was.preparing && !st.preparing && st.playing {
            let waited = self.asked.take().map_or(0, |t| t.elapsed().as_millis());
            self.log(&format!("sound, {waited} ms after it was asked for"));
        }
        if was.playing != st.playing {
            self.log(if st.playing { "playing" } else if st.done { "done" } else { "paused" });
        }
        if let Some(at) = st.at {
            if was.at != st.at || was.seq != st.seq {
                let changed = {
                    let mut s = self.state.borrow_mut();
                    let r = s.reader.as_mut();
                    r.is_some_and(|r| {
                        let found = r.book.as_ref().filter(|b| b.covers(at.page)).and_then(|b| b.find(at));
                        found.is_some_and(|i| r.mark.as_ref().map(|m| m.pos) != Some(at) && r.select(i))
                    })
                };
                if changed {
                    self.mark_changed();
                }
                if was.at != st.at {
                    self.log_sentence();
                }
                if !self.state.borrow().away {
                    self.reveal();
                }
            }
        }
        // Past the last page there is nothing to fetch, only the rest of the book to wait for.
        let need = st.need.filter(|&n| n <= self.state.borrow().pages.len());
        if need.is_some() {
            self.state.borrow_mut().need = need;
            self.kick();
        }
        self.update_bar();
    }

    fn update_bar(&self) {
        let state = {
            let st = self.status.borrow().clone();
            let s = self.state.borrow();
            let r = s.reader.as_ref();
            let book = r.and_then(|r| r.book.as_ref());
            let pos = r.and_then(|r| r.mark.as_ref()).map(|m| m.pos);
            let number = book.zip(pos).and_then(|(b, p)| b.number(b.find(p)?));
            let total = book.filter(|_| r.is_some_and(Reader::full)).map(|b| b.sentences.len());
            let preparing = st.preparing || s.pending.is_some() && !st.playing;
            bar::State {
                shown: book.is_some_and(|b| !b.sentences.is_empty()),
                playing: st.playing || s.pending.is_some(),
                text: reader::bar_text(preparing, number, total, pos.map(|p| p.page)),
                speed: self.speed.get(),
                voice: self.voice.borrow().clone(),
                note: s.note.clone(),
                away: s.away && pos.is_some(),
            }
        };
        let width = self.window.contentView().map_or(0.0, |v| v.bounds().size.width);
        self.bar.show(state, width);
    }

    /// Top and bottom of the first line of the mark below the top of the view, and its height.
    fn mark_in_view(&self) -> Option<(f64, f64, f64)> {
        let (doc, tint) = {
            let s = self.state.borrow();
            (s.doc.clone()?, s.tint.first().copied()?)
        };
        let r = self.on_view(&doc, tint.0, tint.1)?;
        let bounds = self.view.bounds();
        let top = if self.view.isFlipped() { r.min().y - bounds.min().y } else { bounds.max().y - r.max().y };
        Some((top, top + r.size.height, bounds.size.height))
    }

    fn user_scrolled(&self) {
        let Some((top, bottom, height)) = self.mark_in_view() else { return };
        let away = self.state.borrow().away;
        if !away && !reader::still_following(true, top, bottom, height) {
            self.state.borrow_mut().away = true;
            self.log("following stopped");
            self.update_bar();
        }
    }

    /// Whether a playback key would be meant for us: not while something else is being typed into.
    fn keys_are_ours(&self) -> bool {
        let app = NSApplication::sharedApplication(self.window.mtm());
        let typing = self.window.firstResponder().is_some_and(|r| r.isKindOfClass(objc2::class!(NSText)));
        self.state.borrow().doc.is_some() && app.modalWindow().is_none() && self.window.attachedSheet().is_none() && !typing
            && (self.shot.is_some() || self.window.isKeyWindow())
    }

    /// Space, Left, Right, [, ] and Esc. True if the key was one of them and has been dealt with.
    fn key(&self, event: &NSEvent) -> bool {
        let held = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
        if event.modifierFlags().intersects(held) || !self.keys_are_ours() {
            return false;
        }
        let typed = event.charactersIgnoringModifiers().map(|s| s.to_string()).unwrap_or_default();
        match (event.keyCode(), typed.as_str()) {
            // Holding Space down does not flutter.
            (49, _) => {
                if !event.isARepeat() {
                    self.toggle();
                }
            }
            (123, _) => self.arrow(false),
            (124, _) => self.arrow(true),
            (53, _) => self.stop(),
            (_, "[") => self.set_speed(reader::preset(self.speed.get(), false)),
            (_, "]") => self.set_speed(reader::preset(self.speed.get(), true)),
            _ => return false,
        }
        true
    }

    /// The page and place under a point of the window, and whether a link is there.
    fn place(&self, at: NSPoint) -> Option<(usize, f64, f64, bool)> {
        let doc = self.state.borrow().doc.clone()?;
        // Only the pages themselves: not the scroll bars or anything on top.
        let inside = unsafe { self.view.documentView() }?;
        let content = self.window.contentView()?;
        let hit = content.hitTest(unsafe { content.superview() }.map_or(at, |s| s.convertPoint_fromView(at, None)))?;
        if !hit.isDescendantOf(&inside) {
            return None;
        }
        let point = self.view.convertPoint_fromView(at, None);
        let link = unsafe { self.view.areaOfInterestForPoint(point) }.contains(PDFAreaOfInterest::LinkArea);
        let page = unsafe { self.view.pageForPoint_nearest(point, false) }?;
        let p = unsafe { self.view.convertPoint_toPage(point, &page) };
        let shown = pdf::to_shown(pdf::transform(&page), Rect { x0: p.x, y0: p.y, x1: p.x, y1: p.y });
        Some((unsafe { doc.raw().indexForPage(&page) } + 1, shown.x0, shown.y0, link))
    }

    fn down(&self, event: &NSEvent) {
        let held = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
        let count = event.clickCount();
        let at = event.locationInWindow();
        let app = NSApplication::sharedApplication(self.window.mtm());
        // A `shot` window is never in front.
        let forward = self.shot.is_none() && reader::only_activates(self.window.isKeyWindow(), app.isActive(), event.timestamp() - self.keyed.get());
        let plain = !forward && !event.modifierFlags().intersects(held);
        // Asked now: PDFKit may have followed the link by the time the button comes up.
        let Some(link) = self.place(at).map(|p| p.3) else {
            // On the bar or a scroll bar: nothing to do with the page.
            self.state.borrow_mut().down = None;
            return;
        };
        if std::env::var_os("MURMUR_READER_PRESSES").is_some() {
            eprintln!("press: count {count}, time {}, number {}", event.timestamp(), event.eventNumber());
        }
        let selected = self.selection();
        let press = {
            let mut s = self.state.borrow_mut();
            let press = s.clicks.press(count, event.timestamp());
            // Handed round again, perhaps in the middle of the real one: leave that one be.
            if matches!(press, reader::Press::Again) {
                return;
            }
            s.down = (plain && matches!(press, reader::Press::First)).then_some((at, count, link, selected));
            press
        };
        if let reader::Press::Later(Some(before)) = press {
            self.restore(before);
        }
    }

    /// A click is a press and release in one place; anything else was PDFKit's business.
    fn up(&self, at: NSPoint) {
        let down = self.state.borrow_mut().down.take();
        let Some((from, count, link, selected)) = down else { return };
        if count != 1 || (at.x - from.x).hypot(at.y - from.y) > STILL {
            return;
        }
        if link {
            // Following a link is going to look at something else. PDFKit may still be on its way.
            self.user_scrolled();
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(linked), None, 0.2) };
            return;
        }
        // Text selected by this press is being selected, not asked for. What was selected before
        // it is only left over, and would swallow every click after a double click.
        let now = self.selection();
        if now.is_some() {
            if now != selected {
                return;
            }
            unsafe { self.view.clearSelection() };
        }
        let Some((page, x, y, _)) = self.place(at) else { return };
        let intent = self.intent.get();
        let clicked = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            // Before this click: a sentence still waiting to be read counts as being read.
            let waiting = s.pending.is_some();
            let Some(r) = &mut s.reader else { return };
            let before = Before { mark: r.mark.clone(), intent: if waiting { reader::Intent { placed: true, playing: true } } else { intent } };
            let data = s.pages.get(page - 1).and_then(Option::as_deref);
            let hit = r.click(page, data, x, y);
            s.wish_plays = true;
            if hit.is_some() || r.wish.is_some() {
                s.clicks.changed(before);
            }
            hit.and(r.mark.as_ref()).map(|m| m.pos)
        };
        self.mark_changed();
        if let Some(at) = clicked {
            self.read_soon(at);
        }
        self.kick();
    }

    // ---- The hidden `shot` command ----

    /// The sentences starting on a page, in reading order.
    fn starting_on(&self, page: usize) -> Vec<usize> {
        let s = self.state.borrow();
        let Some(book) = s.reader.as_ref().and_then(|r| r.book.as_ref()) else { return vec![] };
        (0..book.sentences.len()).filter(|&i| book.pos(i).is_some_and(|p| p.page == page)).collect()
    }

    fn marked(&self) -> Option<usize> {
        let s = self.state.borrow();
        let r = s.reader.as_ref()?;
        r.book.as_ref()?.find(r.mark.as_ref()?.pos)
    }

    fn select(&self, i: usize) {
        self.state.borrow_mut().reader.as_mut().map(|r| r.select(i));
        self.mark_changed();
        self.reveal();
    }

    /// Puts a press, a drag if the pointer moves, and a release in the app's queue and lets them
    /// be handled, as the mouse's would be.
    fn press(&self, at: NSPoint, to: NSPoint, count: isize) {
        let app = NSApplication::sharedApplication(self.window.mtm());
        let mut kinds = vec![(NSEventType::LeftMouseDown, at)];
        if at != to {
            let part = |k: f64| NSPoint::new(at.x + (to.x - at.x) * k / 8.0, at.y + (to.y - at.y) * k / 8.0);
            kinds.extend((1..=8).map(|k| (NSEventType::LeftMouseDragged, part(k.into()))));
        }
        kinds.push((NSEventType::LeftMouseUp, to));
        for (kind, at) in kinds {
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                at,
                NSEventModifierFlags::empty(),
                NSProcessInfo::processInfo().systemUptime(),
                self.window.windowNumber(),
                None,
                0,
                count,
                1.0,
            );
            if let Some(e) = e {
                app.postEvent_atStart(&e, false);
            }
        }
        loop {
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.2);
            let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&soon), unsafe { NSDefaultRunLoopMode }, true) else { break };
            app.sendEvent(&e);
        }
    }

    /// The middle of the first line of the marked sentence, in the window.
    fn middle(&self) -> Option<NSPoint> {
        let &(index, r) = self.state.borrow().tint.first()?;
        let doc = self.state.borrow().doc.clone()?;
        let v = self.on_view(&doc, index, r)?;
        Some(self.view.convertPoint_toView(NSPoint::new(v.mid().x, v.mid().y), None))
    }

    fn selection(&self) -> Option<String> {
        let text = unsafe { self.view.currentSelection() }.and_then(|s| unsafe { s.string() });
        text.filter(|s| s.length() > 0).map(|s| s.to_string())
    }

    fn selected(&self) -> usize {
        unsafe { self.view.currentSelection() }.and_then(|s| unsafe { s.string() }).map_or(0, |s| s.length())
    }

    /// Clicks the middle of the first line of a sentence, and reports what was hit; then does the
    /// things that must leave the mark alone.
    fn click_on(&self, i: usize) {
        self.select(i + 1);
        let other = self.middle();
        self.select(i);
        let want = self.marked();
        let (Some(at), Some(other)) = (self.middle(), other) else { return println!("click: sentence has no box") };
        self.state.borrow_mut().reader.as_mut().map(Reader::clear);
        self.mark_changed();
        self.press(at, at, 1);
        println!("click at window ({:.0}, {:.0}): wanted {want:?}, got {:?}", at.x, at.y, self.marked());
        self.press(at, NSPoint::new(at.x + 80.0, at.y), 1);
        println!("after a drag: {:?}, {} characters selected", self.marked(), self.selected());
        unsafe { self.view.clearSelection() };
        self.press(other, other, 1);
        let first = self.marked();
        self.press(other, other, 2);
        println!("double click elsewhere: {first:?} after one, {:?} after two, {} characters selected", self.marked(), self.selected());
        unsafe { self.view.clearSelection() };
        let margin = self.view.convertPoint_toView(NSPoint::new(3.0, self.view.bounds().mid().y), None);
        self.press(margin, margin, 1);
        println!("after a click at the left edge: {:?}", self.marked());
    }

    /// A line of a `play` run's log, with the time since it began.
    fn log(&self, what: &str) {
        if let Some(t) = self.ran.get() {
            println!("{:8.3} {what}", t.elapsed().as_secs_f64());
        }
    }

    fn log_sentence(&self) {
        if self.ran.get().is_none() {
            return;
        }
        let line = {
            let s = self.state.borrow();
            let r = s.reader.as_ref();
            let book = r.and_then(|r| r.book.as_ref());
            r.and_then(|r| r.mark.as_ref()).zip(book).and_then(|(m, b)| {
                let i = b.find(m.pos)?;
                let t: String = b.sentences[i].show.chars().take(60).collect();
                let seen = self.mark_in_view().map_or(0.0, |v| v.0);
                Some(format!("sentence p{} at {} #{i}{} {:?}, {} boxes, was {seen:.0} from top: {t}", m.pos.page, m.pos.at, if r.is_some_and(Reader::full) { "" } else { " (partial)" }, m.kind, s.tint.len()))
            })
        };
        if let Some(l) = line {
            self.log(&l);
        }
    }

    fn key_press(&self, k: char) {
        let (code, typed) = match k {
            'l' => (123, ""),
            'r' => (124, ""),
            's' => (49, " "),
            '[' => (33, "["),
            ']' => (30, "]"),
            _ => (53, ""),
        };
        let typed = NSString::from_str(typed);
        let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            self.window.windowNumber(),
            None,
            &typed,
            &typed,
            false,
            code,
        );
        if let Some(e) = e {
            self.window.sendEvent(&e);
        }
    }

    /// Starts a `play` run at the sentence asked for.
    fn run_play(&self, shot: &Shot, play: &Play) {
        let Some(doc) = self.state.borrow().doc.clone() else { return };
        if let Some(page) = doc.page(shot.page - 1) {
            unsafe { self.view.goToPage(&page) };
        }
        self.ran.set(Some(Instant::now()));
        let on = self.starting_on(shot.page);
        let k = shot.sentence.unwrap_or(1);
        let at = if k < 0 { on.len() as isize + k } else { k - 1 };
        let Some(&i) = usize::try_from(at).ok().and_then(|a| on.get(a)) else {
            eprintln!("page {} has {} sentences", shot.page, on.len());
            std::process::exit(1);
        };
        self.state.borrow_mut().reader.as_mut().map(|r| r.select(i));
        self.mark_changed();
        self.log(&format!("play from page {} sentence {k}, pid {}", shot.page, std::process::id()));
        self.go(true, "play run");
        for &(when, _) in &play.actions {
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(act), None, when) };
        }
        unsafe { self.target.performSelector_withObject_afterDelay(sel!(snap), None, play.seconds) };
    }

    /// The next thing a `play` run was asked to do.
    fn act(&self) {
        thread_local!(static DONE: Cell<usize> = const { Cell::new(0) });
        let Some(shot) = &self.shot else { return };
        let Some(play) = &shot.play else { return };
        let n = DONE.with(|d| d.replace(d.get() + 1));
        let mut actions = play.actions.clone();
        actions.sort_by(|a, b| a.0.total_cmp(&b.0));
        let Some(&(_, what)) = actions.get(n) else { return };
        self.log(&format!("do {what}"));
        match what {
            'p' => {
                let out = shot.out.with_extension(format!("{n}.png"));
                println!("picture {}: {}", out.display(), window_picture(self.window.windowNumber(), &out));
            }
            'u' => self.wheel(),
            'b' => self.command(bar::Command::Follow),
            // A double click in the blank left margin.
            'm' => {
                let at = self.view.convertPoint_toView(NSPoint::new(40.0, self.view.bounds().mid().y), None);
                self.press(at, at, 1);
                self.press(at, at, 2);
            }
            // Click the next sentence and press Right before the click has been acted on.
            'q' => {
                let Some(now) = self.marked() else { return };
                let keep = self.state.borrow().reader.as_ref().and_then(|r| r.mark.clone());
                self.state.borrow_mut().reader.as_mut().map(|r| r.select(now + 2));
                self.mark_changed();
                let at = self.middle();
                self.state.borrow_mut().reader.as_mut().map(|r| r.mark = keep);
                self.mark_changed();
                if let Some(at) = at {
                    self.press(at, at, 1);
                    self.key_press('r');
                }
            }
            // Look at a page far away, as scrolling there would.
            'f' => {
                let doc = self.state.borrow().doc.clone();
                if let Some(page) = doc.and_then(|d| d.page(299)) {
                    unsafe { self.view.goToPage(&page) };
                }
                self.user_scrolled();
                self.kick();
            }
            'c' | 'd' => {
                let Some(now) = self.marked() else { return };
                // Where the next sentence's first line is, without leaving the mark there.
                let keep = self.state.borrow().reader.as_ref().and_then(|r| r.mark.clone());
                self.state.borrow_mut().reader.as_mut().map(|r| r.select(now + 2));
                self.mark_changed();
                let at = self.middle();
                self.state.borrow_mut().reader.as_mut().map(|r| r.mark = keep);
                self.mark_changed();
                if let Some(at) = at {
                    let before = self.selected();
                    self.press(at, at, 1);
                    if what == 'd' {
                        self.press(at, at, 2);
                    }
                    self.log(&format!("characters selected: {before} before, {} after", self.selected()));
                }
            }
            'o' => {
                // On its own line, so that the borrow has ended before `open` needs the state.
                let path = self.state.borrow().doc.as_ref().and_then(|d| unsafe { d.raw().documentURL() }).and_then(|u| u.path());
                if let Some(path) = path {
                    self.open(Path::new(&path.to_string()));
                }
            }
            k => self.key_press(k),
        }
    }

    /// Turns a real scroll wheel over the page, a screen or so down.
    fn wheel(&self) {
        type Make = unsafe extern "C" fn(*const c_void, u32, u32, i32, i32, i32) -> *const CGEvent;
        unsafe extern "C" {
            fn dlsym(handle: *const c_void, name: *const std::ffi::c_char) -> *const c_void;
            fn CFRelease(object: *const c_void);
        }
        let found = unsafe { dlsym(-2isize as *const c_void, c"CGEventCreateScrollWheelEvent2".as_ptr()) };
        let Some(scroll) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()) else { return };
        if found.is_null() {
            return;
        }
        let make: Make = unsafe { std::mem::transmute(found) };
        for _ in 0..3 {
            let cg = unsafe { make(std::ptr::null(), 0, 1, -700, 0, 0) };
            let e: Option<Retained<NSEvent>> = unsafe { msg_send![objc2::class!(NSEvent), eventWithCGEvent: cg] };
            unsafe { CFRelease(cg.cast()) };
            if let Some(e) = e {
                scroll.scrollWheel(&e);
            }
        }
    }

    fn script(&self) {
        let Some(shot) = &self.shot else { return };
        if let Some(play) = &shot.play {
            return self.run_play(shot, play);
        }
        if shot.zoom != 1.0 {
            unsafe { self.view.setScaleFactor(self.view.scaleFactorForSizeToFit() * shot.zoom) };
        }
        let Some(doc) = self.state.borrow().doc.clone() else { return };
        if let Some(page) = doc.page(shot.page - 1) {
            unsafe { self.view.goToPage(&page) };
        }
        let on = self.starting_on(shot.page);
        if let Some(k) = shot.sentence {
            let at = if k < 0 { on.len() as isize + k } else { k - 1 };
            let Some(&i) = usize::try_from(at).ok().and_then(|a| on.get(a)) else {
                eprintln!("page {} has {} sentences", shot.page, on.len());
                std::process::exit(1);
            };
            if shot.click { self.click_on(i) } else { self.select(i) }
            if self.marked() != Some(i) {
                self.select(i);
            }
        }
        if let Some((x, y)) = shot.at {
            if let Some(v) = self.on_view(&doc, shot.page - 1, Rect { x0: x, y0: y, x1: x, y1: y }) {
                let at = self.view.convertPoint_toView(v.origin, None);
                let before = self.marked();
                self.press(at, at, 1);
                println!("click at page ({x}, {y}): {before:?} then {:?}, now on page {}", self.marked(), self.current(&doc) + 1);
            }
        }
        for k in shot.keys.chars() {
            self.key_press(k);
            println!("key {k}: sentence {:?}", self.marked());
        }
        {
            let s = self.state.borrow();
            if let (Some(i), Some(book)) = (s.reader.as_ref().and_then(|r| r.mark.as_ref()), s.reader.as_ref().and_then(|r| r.book.as_ref())) {
                let n = book.find(i.pos);
                println!("marked {n:?}: {:?}, {} boxes", i.anchors, s.tint.len());
            }
        }
        unsafe { self.target.performSelector_withObject_afterDelay(sel!(snap), None, 1.5) };
    }

    /// Writes the window, title bar and all, to a PNG.
    fn snap(&self) {
        let Some(shot) = &self.shot else { return };
        // The view around the content draws the title and the window's background.
        let Some(view) = self.window.contentView().and_then(|v| unsafe { v.superview() }) else { return };
        let done = autoreleasepool(|_| {
            let rep = view.bitmapImageRepForCachingDisplayInRect(view.bounds())?;
            view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &rep);
            let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
            std::fs::write(&shot.out, data.to_vec()).ok()
        });
        // What the window server shows, filters and all, which drawing into a bitmap leaves out.
        let screen = shot.out.with_extension("screen.png");
        println!("window server picture: {}", window_picture(self.window.windowNumber(), &screen));
        println!("overlays on screen: {}, subtitle: {}", self.state.borrow().overlays.iter().filter(|o| o.window().is_some()).count(), self.window.subtitle());
        std::process::exit(i32::from(done.is_none()));
    }
}

#[repr(C)]
struct CGEvent {
    _opaque: [u8; 0],
}

// SAFETY: the encoding of CoreGraphics' CGEventRef.
unsafe impl RefEncode for CGEvent {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

#[repr(C)]
struct CGImage {
    _opaque: [u8; 0],
}

// SAFETY: the encoding of CoreGraphics' CGImageRef.
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

/// The window as it is on screen, written to a PNG. Looked up by name because the newest SDK
/// no longer declares it; only `shot` uses it.
fn window_picture(window: isize, out: &Path) -> bool {
    type Make = unsafe extern "C" fn(NSRect, u32, u32, u32) -> *const CGImage;
    unsafe extern "C" {
        fn dlsym(handle: *const c_void, name: *const std::ffi::c_char) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }
    let found = unsafe { dlsym(-2isize as *const c_void, c"CGWindowListCreateImage".as_ptr()) };
    if found.is_null() {
        return false;
    }
    let make: Make = unsafe { std::mem::transmute(found) };
    // CGRectNull, this window only, without its shadow.
    let nothing = NSRect::new(NSPoint::new(f64::INFINITY, f64::INFINITY), NSSize::ZERO);
    let image = unsafe { make(nothing, 1 << 3, window as u32, 1) };
    if image.is_null() {
        return false;
    }
    let rep: Retained<NSBitmapImageRep> = unsafe { msg_send![NSBitmapImageRep::alloc(), initWithCGImage: image] };
    unsafe { CFRelease(image.cast()) };
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
    data.is_some_and(|d| std::fs::write(out, d.to_vec()).is_ok())
}

fn timing_slowest(d: Duration) {
    if std::env::var_os("MURMUR_READER_TIMING").is_some() {
        eprintln!("slowest slice: {:.1} ms", d.as_secs_f64() * 1000.0);
    }
}

// ---- Setting up ----

fn item(menu: &NSMenu, title: &str, action: Sel, key: &str, target: Option<&Target>) {
    let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&NSString::from_str(title), Some(action), &NSString::from_str(key)) };
    if let Some(t) = target {
        unsafe { item.setTarget(Some(t)) };
    }
}

fn menus(mtm: MainThreadMarker, app: &NSApplication, target: &Target) {
    let bar = NSMenu::new(mtm);
    let sub = |title: &str| {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&menu));
        bar.addItem(&holder);
        menu
    };
    let line = |m: &NSMenu| m.addItem(&NSMenuItem::separatorItem(mtm));

    let m = sub(NAME);
    item(&m, "About Murmur Reader", sel!(orderFrontStandardAboutPanel:), "", None);
    line(&m);
    item(&m, "Hide Murmur Reader", sel!(hide:), "h", None);
    line(&m);
    item(&m, "Quit Murmur Reader", sel!(terminate:), "q", None);
    let m = sub("File");
    item(&m, "Open…", sel!(open:), "o", Some(target));
    item(&m, "Close", sel!(performClose:), "w", None);
    let m = sub("Edit");
    item(&m, "Copy", sel!(copy:), "c", None);
    item(&m, "Select All", sel!(selectAll:), "a", None);
    let m = sub("View");
    item(&m, "Zoom In", sel!(zoomIn:), "+", Some(target));
    item(&m, "Zoom Out", sel!(zoomOut:), "-", Some(target));
    item(&m, "Actual Size", sel!(actualSize:), "0", Some(target));
    item(&m, "Zoom to Fit", sel!(zoomToFit:), "9", Some(target));
    let m = sub("Playback");
    let key = |title: &str, action: Sel, key: &str| {
        item(&m, title, action, key, Some(target));
        if let Some(i) = m.itemWithTitle(&NSString::from_str(title)) {
            i.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
        }
    };
    key("Play or Pause", sel!(playPause:), " ");
    key("Previous Sentence", sel!(previousSentence:), "\u{F702}");
    key("Next Sentence", sel!(nextSentence:), "\u{F703}");
    line(&m);
    key("Slower", sel!(slower:), "[");
    key("Faster", sel!(faster:), "]");
    line(&m);
    key("Stop", sel!(stopReading:), "\u{1b}");
    let m = sub("Window");
    item(&m, "Minimize", sel!(performMiniaturize:), "m", None);
    item(&m, "Zoom", sel!(performZoom:), "", None);
    app.setWindowsMenu(Some(&m));
    app.setMainMenu(Some(&bar));
}

fn build(mtm: MainThreadMarker, shot: Option<Shot>) -> Rc<Ui> {
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    let size = shot.as_ref().map_or((900.0, 1000.0), |s| s.size);
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(size.0, size.1));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let window: Retained<Window> = unsafe { msg_send![Window::alloc(mtm), initWithContentRect: frame, styleMask: style, backing: NSBackingStoreType::Buffered, defer: false] };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(NAME));
    window.setContentMinSize(NSSize::new(360.0, 300.0));
    window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    window.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]));

    let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let view: Retained<PDFView> = unsafe { msg_send![PDFView::alloc(mtm), initWithFrame: frame] };
    view.setAutoresizingMask(fill);
    unsafe {
        view.setPageOverlayViewProvider(Some(ProtocolObject::from_ref(&*target)));
        view.setDisplayMode(PDFDisplayMode::SinglePageContinuous);
        view.setBackgroundColor(&NSColor::underPageBackgroundColor());
        // Dropped files are the window's to open.
        view.setAcceptsDraggedFiles(false);
    }
    view.unregisterDraggedTypes();
    view.setHidden(true);
    content.addSubview(&view);

    let middle = NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMinYMargin | NSAutoresizingMaskOptions::ViewMaxYMargin;
    let empty = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new((size.0 - 320.0) / 2.0, (size.1 - 80.0) / 2.0), NSSize::new(320.0, 80.0)));
    empty.setAutoresizingMask(middle);
    let words = NSTextField::labelWithString(ns_string!("Open a PDF, or drop one here."), mtm);
    words.setFrame(NSRect::new(NSPoint::new(0.0, 48.0), NSSize::new(320.0, 20.0)));
    words.setAlignment(NSTextAlignment::Center);
    words.setTextColor(Some(&NSColor::secondaryLabelColor()));
    empty.addSubview(&words);
    let button = unsafe { NSButton::buttonWithTitle_target_action(ns_string!("Open…"), Some(&target), Some(sel!(open:)), mtm) };
    button.setFrame(NSRect::new(NSPoint::new(110.0, 8.0), NSSize::new(100.0, 32.0)));
    empty.addSubview(&button);
    content.addSubview(&empty);

    let notice = NSTextField::labelWithString(ns_string!("No text to read in this document: it may be a scan."), mtm);
    // At the top: the bar has the bottom.
    notice.setFrame(NSRect::new(NSPoint::new((size.0 - 340.0) / 2.0, size.1 - 28.0), NSSize::new(340.0, 20.0)));
    notice.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMinYMargin);
    notice.setAlignment(NSTextAlignment::Center);
    notice.setDrawsBackground(true);
    notice.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    notice.setHidden(true);
    content.addSubview(&notice);
    window.setContentView(Some(&content));

    let center = NSNotificationCenter::defaultCenter();
    for name in unsafe { [PDFViewPageChangedNotification, PDFViewScaleChangedNotification] } {
        unsafe { center.addObserver_selector_name_object(&target, sel!(moved:), Some(name), Some(&view)) };
    }
    let defaults = NSUserDefaults::standardUserDefaults();
    let voices = voice::voices();
    let speed = shot.as_ref().and_then(|s| s.play.as_ref()).map_or_else(|| defaults.floatForKey(ns_string!("speed")), |p| p.speed);
    let speed = if speed > 0.0 { speed } else { 1.0 };
    let voice = defaults.stringForKey(ns_string!("voice")).map(|v| v.to_string()).filter(|v| voices.contains(v)).unwrap_or("Everly".into());
    // Test runs never make a sound.
    let volume = if shot.is_some() { 0.0 } else { audio::level(std::env::var_os("MURMUR_READER_MUTE").as_deref()) };
    let voice_tx = voice_thread(volume, speed, voice.clone());
    let send = Box::new(|c| {
        if let Some(u) = ui() {
            u.command(c);
        }
    });
    let bar = Bar::new(mtm, &content, &reader::PRESETS, &voices, send);
    Rc::new(Ui {
        window, view, empty, notice, target, shot, bar, voice_tx,
        status: RefCell::default(), seq: Cell::new(0), intent: Cell::default(), speed: Cell::new(speed), voice: RefCell::new(voice),
        ran: Cell::new(None), asked: Cell::new(None),
        keyed: Cell::new(0.0), state: RefCell::default(),
    })
}

/// Runs the app, opening `file` if there is one.
pub fn run(file: Option<PathBuf>, shot: Option<Shot>) {
    let mtm = MainThreadMarker::new().expect("main thread");
    // Without this AppKit also takes the words on the command line for files to open.
    let defaults = NSUserDefaults::standardUserDefaults();
    let no: Retained<AnyObject> = NSString::from_str("NO").into();
    unsafe { defaults.registerDefaults(&NSDictionary::from_retained_objects(&[ns_string!("NSTreatUnknownArgumentsAsOpen")], &[no])) };

    let app = NSApplication::sharedApplication(mtm);
    // A picture can be taken without coming to the front.
    let policy = if shot.is_some() { NSApplicationActivationPolicy::Accessory } else { NSApplicationActivationPolicy::Regular };
    app.setActivationPolicy(policy);
    let dark = shot.as_ref().is_some_and(|s| s.dark);
    let light = shot.as_ref().is_some_and(|s| s.light);
    let shooting = shot.is_some();
    let u = build(mtm, shot);
    if dark {
        app.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    }
    if light {
        app.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }).as_deref());
    }
    app.setDelegate(Some(ProtocolObject::from_ref(&*u.target)));
    menus(mtm, &app, &u.target);
    UI.with(|c| {
        let _ = c.set(u.clone());
    });
    u.window.center();
    if shooting {
        u.window.orderFrontRegardless();
    } else {
        u.window.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
    match file {
        Some(f) => u.open(&f),
        None if shooting => unsafe { u.target.performSelector_withObject_afterDelay(sel!(snap), None, 0.5) },
        None => {}
    }
    app.run();
}
