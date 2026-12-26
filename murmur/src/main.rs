mod alike;
mod dial;
mod engine;
mod mac;
mod page;
mod text;

use engine::{Cmd, Event, Settings};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};

// One number per action, shared by hotkeys, buttons and menu items.
const READ: isize = 1;
const TOGGLE: isize = 2;
const NEXT: isize = 3;
const BACK: isize = 4;
const STOP: isize = 9;
const CLIPBOARD: isize = 10;
const AUTO_NEXT: isize = 11;
const FOLLOW: isize = 12;
const WORDS: isize = 13;
const SPEEDS: isize = 14;
/// Plus ten times the speed.
const SPEED: isize = 50;
const VOICE: isize = 100;

const PRESETS: [f32; 9] = [0.6, 0.8, 1.0, 1.2, 1.4, 1.6, 1.8, 2.0, 2.5];

/// How long the key is held to stop rather than pause.
const HOLD: f64 = 0.45;

const WIDTH: f64 = 480.0;
/// The least it is; it grows for a long sentence.
const HEIGHT: f64 = 56.0;
/// Text that never comes to a full stop would fill the screen otherwise.
const MOST_LINES: isize = 10;

struct Ui {
    tx: Sender<Cmd>,
    panel: Retained<NSPanel>,
    line: Retained<NSTextField>,
    /// Where the text is from, above the line.
    from: Retained<NSTextField>,
    play: Retained<NSButton>,
    rate: Retained<NSButton>,
    dial: dial::Dial,
    /// The buttons that only make sense while reading.
    controls: Vec<Retained<NSButton>>,
    close: Retained<NSButton>,
    ring: Retained<dial::Ring>,
    /// A line beside the paragraph being read.
    mark: Retained<NSPanel>,
    voices: Vec<String>,
    voice: RefCell<String>,
    speed: Cell<f32>,
    tick: OnceCell<Sender<()>>,
    auto_next: Cell<bool>,
    follow: Cell<bool>,
    shown: Cell<bool>,
    reading: Cell<bool>,
    paused: Cell<bool>,
    /// The key went down while paused. It resumes when let go, so that holding it to stop is silent.
    resume: Cell<bool>,
    /// Finding what to read; another press calls it off.
    looking: Cell<bool>,
    press: Arc<AtomicU32>,
    /// Counts what was shown, so a note only hides itself.
    turn: Cell<u32>,
    /// Remembered edge of the bar so tall sentences crossing the screen midpoint never drift it.
    anchor: Cell<Option<Anchor>>,
    _status: Retained<NSStatusItem>,
}

thread_local!(static UI: RefCell<Option<Ui>> = const { RefCell::new(None) });
fn ui(f: impl FnOnce(&Ui)) {
    UI.with_borrow(|u| u.as_ref().map(f));
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    struct Target;

    impl Target {
        #[unsafe(method(act:))]
        fn act(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            act(tag);
        }
        #[unsafe(method(held))]
        fn held(&self) {
            ui(|u| u.resume.set(false));
            act(STOP);
        }
        // The media keys, and squeezing or tapping headphones.
        #[unsafe(method(mediaToggle:))]
        fn media_toggle(&self, _e: &AnyObject) -> isize {
            act(TOGGLE);
            0
        }
        #[unsafe(method(mediaPlay:))]
        fn media_play(&self, _e: &AnyObject) -> isize {
            ui(|u| _ = u.tx.send(Cmd::Play(true)));
            0
        }
        // Also what taking out an earbud sends.
        #[unsafe(method(mediaPause:))]
        fn media_pause(&self, _e: &AnyObject) -> isize {
            ui(|u| _ = u.tx.send(Cmd::Play(false)));
            0
        }
        #[unsafe(method(mediaNext:))]
        fn media_next(&self, _e: &AnyObject) -> isize {
            act(NEXT);
            0
        }
        #[unsafe(method(mediaBack:))]
        fn media_back(&self, _e: &AnyObject) -> isize {
            act(BACK);
            0
        }
        #[unsafe(method(fade:))]
        fn fade(&self, turn: &NSNumber) {
            ui(|u| if u.turn.get() == turn.as_u32() { u.hide() });
        }
    }

    unsafe impl NSObjectProtocol for Target {}
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn refresh(&self, menu: &NSMenu) {
            ui(|u| u.fill(menu, self));
        }
    }
    unsafe impl NSApplicationDelegate for Target {
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _note: &NSNotification) {
            mac::rest_all();
        }
    }
);
impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let t = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(t), init] }
    }
}
/// Plays the dial's tick. On a thread of its own, since starting a sound takes long enough to make
/// the dial stutter. Made when the dial is first turned.
fn ticker() -> Sender<()> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let sound = NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(&dial::click()));
        while rx.recv().is_ok() {
            // Turned faster than it can tick: one tick for all of it.
            while rx.try_recv().is_ok() {}
            objc2::rc::autoreleasepool(|_| {
                if let Some(t) = &sound {
                    t.stop();
                    t.play();
                }
            });
        }
    });
    tx
}

thread_local!(static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) });

fn defaults() -> Retained<NSUserDefaults> {
    NSUserDefaults::standardUserDefaults()
}

/// The one shortcut: a tap reads, pauses and resumes; holding it stops.
fn on_key(down: bool) {
    TARGET.with_borrow(|t| {
        let Some(t) = t else { return };
        unsafe {
            if down {
                let mut wait = false;
                ui(|u| {
                    wait = u.reading.get() && u.paused.get();
                    u.resume.set(wait);
                });
                if !wait {
                    act(READ);
                }
                let _: () = msg_send![&**t, performSelector: sel!(held), withObject: None::<&AnyObject>, afterDelay: HOLD];
            } else {
                let _: () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: &**t, selector: sel!(held), object: None::<&AnyObject>];
                let mut resume = false;
                ui(|u| resume = u.resume.replace(false));
                if resume {
                    act(READ);
                }
            }
        }
    });
}

#[link(name = "MediaPlayer", kind = "framework")]
unsafe extern "C" {
    static MPMediaItemPropertyTitle: &'static NSString;
}

/// Claims the media keys. macOS sends them to whichever app played last.
fn media_keys(target: &Target) {
    unsafe {
        let center: Retained<AnyObject> = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        let on = |cmd: Retained<AnyObject>, action: Sel| {
            let _: () = msg_send![&*cmd, addTarget: target, action: action];
        };
        on(msg_send![&*center, togglePlayPauseCommand], sel!(mediaToggle:));
        on(msg_send![&*center, playCommand], sel!(mediaPlay:));
        on(msg_send![&*center, pauseCommand], sel!(mediaPause:));
        on(msg_send![&*center, nextTrackCommand], sel!(mediaNext:));
        on(msg_send![&*center, previousTrackCommand], sel!(mediaBack:));
    }
}

/// 1 playing, 2 paused, 3 stopped. The title says nothing about what is being read, since it
/// shows on the lock screen.
fn media_state(state: usize) {
    unsafe {
        let center: Retained<AnyObject> = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
        if state == 3 {
            let _: () = msg_send![&*center, setNowPlayingInfo: None::<&AnyObject>];
        } else {
            let info = NSDictionary::from_slices(&[MPMediaItemPropertyTitle], &[ns_string!("Murmur")]);
            let _: () = msg_send![&*center, setNowPlayingInfo: &*info];
        }
        let _: () = msg_send![&*center, setPlaybackState: state];
    }
}

fn act(tag: isize) {
    ui(|u| {
        let send = |c| _ = u.tx.send(c);
        match tag {
            READ => {
                let press = u.press.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                if u.looking.get() {
                    return u.hide();
                }
                if !u.reading.get() {
                    u.looking();
                }
                if let Some(app) = NSWorkspace::sharedWorkspace().frontmostApplication() {
                    send(Cmd::Read(app.processIdentifier(), press))
                }
            }
            CLIPBOARD => {
                u.press.fetch_add(1, Ordering::Relaxed);
                let pb = NSPasteboard::generalPasteboard();
                if engine::pasteboard_concealed(&pb) {
                    return u.note("Murmur doesn't read passwords", 4.0);
                }
                let t = pb.stringForType(unsafe { NSPasteboardTypeString });
                match t.map(|t| t.to_string()).filter(|t| !t.trim().is_empty()) {
                    Some(t) => send(Cmd::Text(t, "Clipboard")),
                    None => u.note("Nothing copied", 4.0),
                }
            }
            TOGGLE => send(Cmd::Toggle),
            NEXT => send(Cmd::Sentence(1)),
            BACK => send(Cmd::Sentence(-1)),
            STOP => {
                u.press.fetch_add(1, Ordering::Relaxed);
                if !u.reading.get() {
                    // A search or a message: gone at once.
                    u.hide();
                }
                send(Cmd::Stop)
            }
            SPEEDS => u.dial.toggle(&u.rate),
            t if (SPEED..VOICE).contains(&t) => {
                u.set_speed((t - SPEED) as f32 / 10.0)
            }
            AUTO_NEXT => {
                u.auto_next.set(!u.auto_next.get());
                defaults().setBool_forKey(!u.auto_next.get(), &NSString::from_str("step"));
                send(Cmd::AutoNext(u.auto_next.get()))
            }
            FOLLOW => {
                u.follow.set(!u.follow.get());
                defaults().setBool_forKey(!u.follow.get(), &NSString::from_str("still"));
                send(Cmd::Follow(u.follow.get()))
            }
            WORDS => {
                let path = mac::home() + "/words.txt";
                if !std::path::Path::new(&path).exists() {
                    let _ = std::fs::write(&path, "# How to say names. One per line, matching case:\n# Olmicro = Ol micro\n");
                }
                let _ = std::process::Command::new("/usr/bin/open").args(["-t", &path]).spawn();
            }
            t if t >= VOICE => {
                if let Some(v) = u.voices.get((t - VOICE) as usize) {
                    *u.voice.borrow_mut() = v.clone();
                    unsafe { defaults().setObject_forKey(Some(&NSString::from_str(v)), &NSString::from_str("voice")) };
                    send(Cmd::Voice(v.clone()))
                }
            }
            _ => {}
        }
    });
}

/// Which edge of the bar stays put as sentences change height: bottom in the lower half of the
/// screen, top in the upper half. Remembered across resizes so a tall sentence crossing the
/// middle never flips the anchor and makes the bar drift.
#[derive(Clone, Copy)]
struct Anchor {
    upper: bool,
    /// Where the anchored edge belongs when unconstrained.
    edge: f64,
    /// Where the anchored edge was last placed (differs from `edge` only while clamped to screen).
    placed: f64,
}
impl Anchor {
    fn from(frame: NSRect, screen: NSRect) -> Anchor {
        let top = frame.origin.y + frame.size.height;
        let upper = (frame.origin.y + top) / 2.0 > screen.origin.y + screen.size.height / 2.0;
        let edge = if upper { top } else { frame.origin.y };
        Anchor { upper, edge, placed: edge }
    }
    fn matches(self, frame: NSRect) -> bool {
        let edge = if self.upper { frame.origin.y + frame.size.height } else { frame.origin.y };
        let lo = self.edge.min(self.placed) - 1.5;
        let hi = self.edge.max(self.placed) + 1.5;
        edge >= lo && edge <= hi
    }
}

/// The bar's window at a new height, growing away from its anchored edge and staying on screen.
fn grown(now: NSRect, tall: f64, screen: NSRect, anchor: &mut Option<Anchor>) -> NSRect {
    let mut a = match *anchor {
        Some(a) if a.matches(now) => a,
        _ => Anchor::from(now, screen),
    };
    let raw_y = if a.upper { a.edge - tall } else { a.edge };
    let max_y = (screen.origin.y + screen.size.height - tall).max(screen.origin.y);
    let y = raw_y.clamp(screen.origin.y, max_y);
    a.placed = if a.upper { y + tall } else { y };
    *anchor = Some(a);
    NSRect::new(NSPoint::new(now.origin.x, y), NSSize::new(now.size.width, tall))
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(label)))
}

impl Ui {
    fn show(&self) {
        self.turn.set(self.turn.get().wrapping_add(1));
        if !self.shown.replace(true) {
            self.panel.setIgnoresMouseEvents(false);
            self.panel.orderFrontRegardless();
            self.panel.animator().setAlphaValue(1.0);
        }
    }
    fn hide(&self) {
        self.reading.set(false);
        self.looking.set(false);
        self.dial.close();
        if self.shown.replace(false) {
            self.panel.setIgnoresMouseEvents(true);
            self.panel.animator().setAlphaValue(0.0);
        }
    }
    fn line(&self, text: &str, from: &str, done: f64) {
        let reading = self.reading.get();
        self.controls.iter().for_each(|b| b.setHidden(!reading));
        self.ring.setHidden(!reading);
        if !reading {
            self.dial.close();
        }
        let close = if reading { "Stop" } else if self.looking.get() { "Cancel" } else { "Dismiss" };
        self.close.setToolTip(Some(&NSString::from_str(close)));
        self.close.setImage(symbol("xmark", close).as_deref());
        let (x, w) = if reading { (58.0, WIDTH - 212.0) } else { (24.0, WIDTH - 70.0) };
        self.line.setStringValue(&NSString::from_str(text));
        // The bar grows to hold all of it, and it is centred when there is room to spare.
        let room = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, 1000.0));
        let h = self.line.cell().map_or(33.0, |c| c.cellSizeForBounds(room).height).ceil();
        let above = if from.is_empty() { 0.0 } else { 13.0 };
        let tall = (h + above + 2.0 * 11.0).max(HEIGHT);
        let y = if tall > HEIGHT { 11.0 } else { ((HEIGHT - h - above) / 2.0).round() };
        self.resize(tall);
        self.line.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
        self.from.setFrameOrigin(NSPoint::new(x, y + h));
        self.from.setStringValue(&NSString::from_str(from));
        self.ring.fill_to(done);
        self.show();
    }
    fn resize(&self, tall: f64) {
        let now = self.panel.frame();
        let screen = self.panel.screen().map_or(now, |s| s.visibleFrame());
        let mut anchor = self.anchor.get();
        let to = grown(now, tall + 2.0 * dial::MARGIN, screen, &mut anchor);
        self.anchor.set(anchor);
        if to == now {
            return;
        }
        // Gliding is only for a bar already in view.
        if self.shown.get() && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
            unsafe { let _: () = msg_send![&*self.panel.animator(), setFrame: to, display: true]; }
        } else {
            self.panel.setFrame_display(to, true);
        }
        self.dial.follow(&self.rate, to);
    }
    /// At once, so the press is seen to have worked.
    fn looking(&self) {
        self.reading.set(false);
        self.looking.set(true);
        self.line("Looking…", "", 0.0);
    }
    fn note(&self, text: &str, secs: f64) {
        self.reading.set(false);
        self.looking.set(false);
        self.place(None);
        self.line(text, "", 0.0);
        let turn = NSNumber::new_u32(self.turn.get());
        TARGET.with_borrow(|t| {
            if let Some(t) = t {
                unsafe { let _: () = msg_send![&**t, performSelector: sel!(fade:), withObject: &*turn, afterDelay: secs]; }
            }
        });
    }
    fn place(&self, at: Option<(mac::Rect, i32)>) {
        let front = NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier());
        // Over another app it would point at nothing.
        let at = at.filter(|(_, pid)| front == Some(*pid) && self.shown.get());
        let Some((r, _)) = at else { return self.mark.orderOut(None) };
        // Accessibility measures down from the top of the first screen, windows up from its bottom.
        let Some(first) = NSScreen::screens(self.panel.mtm()).firstObject() else { return };
        let y = first.frame().size.height - r.y - r.h;
        self.mark.setFrame_display(NSRect::new(NSPoint::new(r.x - 12.0, y), NSSize::new(3.0, r.h)), true);
        if !self.mark.isVisible() {
            self.mark.orderFrontRegardless();
        }
    }
    fn event(&self, e: Event) {
        match e {
            Event::Looking => self.looking(),
            Event::Line { text, from, at, of } => {
                self.reading.set(true);
                self.looking.set(false);
                self.line(&text, from, at as f64 / of as f64)
            }
            Event::Playing(on) => {
                self.paused.set(!on);
                let (s, l) = if on { ("pause.fill", "Pause") } else { ("play.fill", "Play") };
                self.play.setImage(symbol(s, l).as_deref());
                media_state(if on { 1 } else { 2 });
            }
            Event::Spot(at) => self.place(at),
            Event::Note(t) => {
                media_state(3);
                self.note(&t, 4.0)
            }
            Event::Done => {
                media_state(3);
                self.note("Done", 1.2)
            }
            Event::Hide => {
                media_state(3);
                self.hide();
                self.place(None)
            }
        }
    }

    fn set_speed(&self, s: f32) {
        self.speed.set(s);
        self.rate.setTitle(&NSString::from_str(&format!("{s:.1}×")));
        defaults().setFloat_forKey(s, &NSString::from_str("speed"));
        self.dial.point_to(s);
        let _ = self.tx.send(Cmd::Speed(s));
    }

    /// Turns the dial, with a tick that is heard and, on a trackpad, felt. Neither at the ends.
    fn turn_speed(&self, steps: i32) {
        let s = ((self.speed.get() * 10.0).round() + steps as f32).clamp(dial::ENDS.0 as f32, dial::ENDS.1 as f32) / 10.0;
        self.dial.open(&self.rate);
        if s == self.speed.get() {
            return;
        }
        self.set_speed(s);
        NSHapticFeedbackManager::defaultPerformer()
            .performFeedbackPattern_performanceTime(NSHapticFeedbackPattern::LevelChange, NSHapticFeedbackPerformanceTime::Now);
        let _ = self.tick.get_or_init(ticker).send(());
    }

    fn speeds(&self, target: &Target) -> Retained<NSMenu> {
        let mtm = target.mtm();
        let menu = NSMenu::new(mtm);
        let now = (self.speed.get() * 10.0).round() as isize;
        let mut all: Vec<isize> = PRESETS.iter().map(|s| (s * 10.0).round() as isize).collect();
        // One set by an older version may fall between.
        if !all.contains(&now) {
            all.push(now);
            all.sort();
        }
        for s in all {
            let i = NSMenuItem::new(mtm);
            i.setTitle(&NSString::from_str(&format!("{:.1}×", s as f32 / 10.0)));
            i.setTag(SPEED + s);
            unsafe {
                i.setTarget(Some(target));
                i.setAction(Some(sel!(act:)));
            }
            i.setState(if s == now { NSControlStateValueOn } else { NSControlStateValueOff });
            menu.addItem(&i);
        }
        menu
    }

    fn fill(&self, menu: &NSMenu, target: &Target) {
        let mtm = target.mtm();
        menu.removeAllItems();
        let add = |menu: &NSMenu, title: &str, tag: isize, on: bool| {
            let i = NSMenuItem::new(mtm);
            i.setTitle(&NSString::from_str(title));
            i.setTag(tag);
            if tag == READ {
                i.setKeyEquivalent(ns_string!("\u{1b}"));
                i.setKeyEquivalentModifierMask(NSEventModifierFlags::Option);
            }
            unsafe {
                i.setTarget(Some(target));
                i.setAction(Some(sel!(act:)));
            }
            i.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            menu.addItem(&i);
        };
        let line = || menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(menu, if self.reading.get() { "Pause or resume" } else { "Read this" }, READ, false);
        if self.reading.get() {
            add(menu, "Stop (or hold the key)", STOP, false);
        }
        add(menu, "Read clipboard", CLIPBOARD, false);
        line();
        let speed = NSMenuItem::new(mtm);
        speed.setTitle(&NSString::from_str(&format!("Speed ({:.1}×)", self.speed.get())));
        speed.setSubmenu(Some(&self.speeds(target)));
        menu.addItem(&speed);
        let voices = NSMenu::new(mtm);
        for (i, v) in self.voices.iter().enumerate() {
            add(&voices, v, VOICE + i as isize, *v == *self.voice.borrow());
        }
        let holder = NSMenuItem::new(mtm);
        holder.setTitle(ns_string!("Voice"));
        holder.setSubmenu(Some(&voices));
        menu.addItem(&holder);
        line();
        add(menu, "Keep going by itself", AUTO_NEXT, self.auto_next.get());
        add(menu, "Scroll along", FOLLOW, self.follow.get());
        add(menu, "Pronunciations…", WORDS, false);
        line();
        let quit = NSMenuItem::new(mtm);
        quit.setTitle(ns_string!("Quit Murmur"));
        unsafe { quit.setAction(Some(sel!(terminate:))) };
        menu.addItem(&quit);
    }
}

fn build(mtm: MainThreadMarker, target: &Target, tx: Sender<Cmd>, press: Arc<AtomicU32>, voices: Vec<String>, set: &Settings) -> Ui {
    let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        rect(0.0, 0.0, WIDTH + 2.0 * dial::MARGIN, HEIGHT + 2.0 * dial::MARGIN),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setLevel(NSStatusWindowLevel);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    // Glass has a shadow of its own, in the margin.
    panel.setHasShadow(false);
    panel.setHidesOnDeactivate(false);
    panel.setMovableByWindowBackground(true);
    panel.setAlphaValue(0.0);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle,
    );
    if let Some(s) = NSScreen::mainScreen(mtm) {
        let f = s.visibleFrame();
        panel.setFrameOrigin(NSPoint::new(f.origin.x + (f.size.width - WIDTH) / 2.0 - dial::MARGIN, f.origin.y + 24.0 - dial::MARGIN));
    }
    // Where it was last dragged to; always start at the compact height even if quit mid-sentence.
    panel.setFrameAutosaveName(ns_string!("glass bar"));
    let base = HEIGHT + 2.0 * dial::MARGIN;
    let saved = panel.frame();
    if (saved.size.height - base).abs() > 0.5 {
        let screen = panel.screen().map_or(saved, |s| s.visibleFrame());
        let mut a = None;
        panel.setFrame_display(grown(saved, base, screen, &mut a), false);
    }

    let back = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, HEIGHT));
    let root = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH + 2.0 * dial::MARGIN, HEIGHT + 2.0 * dial::MARGIN));
    let glass = dial::glass(mtm, rect(dial::MARGIN, dial::MARGIN, WIDTH, HEIGHT), HEIGHT / 2.0, &back);
    let grow = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    // The buttons keep to the middle as it grows.
    let middle = NSAutoresizingMaskOptions::ViewMinYMargin | NSAutoresizingMaskOptions::ViewMaxYMargin;
    back.setAutoresizingMask(grow);
    glass.setAutoresizingMask(grow);
    root.addSubview(&glass);
    panel.setContentView(Some(&root));

    let dress = |b: Retained<NSButton>, name: &str, label: &str, tag: isize| {
        b.setBordered(false);
        b.setTitle(ns_string!(""));
        b.setImage(symbol(name, label).as_deref());
        b.setToolTip(Some(&NSString::from_str(label)));
        b.setContentTintColor(Some(&NSColor::labelColor()));
        b.setTag(tag);
        b.setAutoresizingMask(middle);
        unsafe {
            b.setTarget(Some(target));
            b.setAction(Some(sel!(act:)));
        }
        back.addSubview(&b);
        b
    };
    let button = |name: &str, label: &str, tag: isize, x: f64| {
        dress(NSButton::initWithFrame(NSButton::alloc(mtm), rect(x, 14.0, 28.0, 28.0)), name, label, tag)
    };
    let play = button("pause.fill", "Pause or resume", TOGGLE, 14.0);
    let ring = dial::Ring::new(mtm, rect(10.0, 10.0, 36.0, 36.0));
    ring.setAutoresizingMask(middle);
    back.addSubview_positioned_relativeTo(&ring, NSWindowOrderingMode::Below, Some(&play));
    let back_one = button("backward.fill", "Previous sentence", BACK, WIDTH - 148.0);
    let next = button("forward.fill", "Next sentence", NEXT, WIDTH - 118.0);
    let close = button("xmark", "Stop", STOP, WIDTH - 38.0);
    let size = |b: &NSButton, points: f64| b.setSymbolConfiguration(Some(&NSImageSymbolConfiguration::configurationWithPointSize_weight(points, unsafe { NSFontWeightSemibold })));
    size(&play, 14.0);
    size(&back_one, 12.0);
    size(&next, 12.0);
    size(&close, 10.0);
    close.setContentTintColor(Some(&NSColor::secondaryLabelColor()));

    let label = |x, y, w, h, size: f64, text: &str| {
        let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
        t.setFrame(rect(x, y, w, h));
        t.setFont(Some(&NSFont::systemFontOfSize(size)));
        back.addSubview(&t);
        t
    };
    let line = label(58.0, 10.0, WIDTH - 212.0, 36.0, 12.5, "");
    line.setMaximumNumberOfLines(MOST_LINES);
    line.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    if let Some(c) = line.cell() {
        c.setWraps(true);
        c.setTruncatesLastVisibleLine(true);
    }
    let from = label(58.0, 38.0, WIDTH - 212.0, 13.0, 10.0, "");
    from.setTextColor(Some(&NSColor::secondaryLabelColor()));
    let rate = dress(dial::Knob::new(mtm, rect(0.0, 0.0, 0.0, 0.0)).into_super(), "circle", "Speed: scroll to turn, click for the dial", SPEEDS);
    rate.setImage(None);
    rate.setFrame(rect(WIDTH - 86.0, 16.0, 44.0, 24.0));
    rate.setWantsLayer(true);
    if let Some(l) = rate.layer() {
        let c = NSColor::grayColor().colorWithAlphaComponent(0.25).CGColor();
        unsafe {
            let _: () = msg_send![&*l, setBackgroundColor: &*c];
            let _: () = msg_send![&*l, setCornerRadius: 12.0f64];
        }
    }
    rate.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(11.0, unsafe { NSFontWeightMedium })));
    rate.setTitle(&NSString::from_str(&format!("{:.1}×", set.speed)));

    let mark = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        rect(0.0, 0.0, 3.0, 20.0),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        true,
    );
    unsafe { mark.setReleasedWhenClosed(false) };
    mark.setLevel(NSFloatingWindowLevel);
    mark.setBackgroundColor(Some(&NSColor::controlAccentColor()));
    mark.setIgnoresMouseEvents(true);
    mark.setHasShadow(false);
    mark.setHidesOnDeactivate(false);
    mark.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle);

    let status = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
    if let Some(b) = status.button(mtm) {
        b.setImage(symbol("waveform", "Murmur").as_deref());
    }
    let menu = NSMenu::new(mtm);
    menu.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(target)));
    status.setMenu(Some(&menu));

    let controls = vec![play.clone(), back_one, next, rate.clone()];
    Ui {
        dial: dial::Dial::new(mtm, set.speed), ring, controls, close, tx, press, panel, line, from, play, rate, mark, voices,
        voice: RefCell::new(set.voice.clone()),
        speed: Cell::new(set.speed),
        tick: OnceCell::new(),
        auto_next: Cell::new(set.auto_next),
        follow: Cell::new(set.follow),
        shown: Cell::new(false),
        reading: Cell::new(false),
        paused: Cell::new(false),
        resume: Cell::new(false),
        looking: Cell::new(false),
        turn: Cell::new(0),
        anchor: Cell::new(None),
        _status: status,
    }
}

/// `murmur render VOICE OUT.wav < text`, for trying voices.
fn render(voice: &str, out: &str) -> Result<(), String> {
    let input = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
    let mut v = engine::Voice::load()?;
    let mut pcm = vec![];
    for (i, (say, rest)) in engine::script(&input).into_iter().enumerate() {
        eprintln!("{say}");
        pcm.extend(v.speak(voice, &say, i as u64)?);
        pcm.extend(std::iter::repeat_n(0.0, (rest * v.rate() as f32) as usize));
    }
    ptts::wav::write_wav_file(out, &pcm, v.rate()).map_err(|e| e.to_string())
}

fn main() {
    // One core is already ten times faster than speech; more only burns battery.
    mac::set_env("RAYON_NUM_THREADS", "1");
    let args: Vec<String> = std::env::args().collect();
    if let [_, cmd, voice, out] = &args[..] {
        if cmd == "render" {
            if let Err(e) = render(voice, out) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
    }

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let mut voices: Vec<String> = std::fs::read_dir(mac::home() + "/voices")
        .into_iter()
        .flatten()
        .filter_map(|f| f.ok()?.file_name().to_str()?.strip_suffix(".safetensors").map(String::from))
        .collect();
    voices.sort();
    let d = defaults();
    let speed = d.floatForKey(ns_string!("speed"));
    let set = Settings {
        voice: d.stringForKey(ns_string!("voice")).map(|v| v.to_string()).filter(|v| voices.contains(v)).unwrap_or("Everly".into()),
        speed: if speed > 0.0 { speed } else { 1.0 },
        auto_next: !d.boolForKey(ns_string!("step")),
        follow: !d.boolForKey(ns_string!("still")),
    };

    let (tx, rx) = channel();
    let press = Arc::new(AtomicU32::new(0));
    let target = Target::new(mtm);
    app.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));
    let built = build(mtm, &target, tx.clone(), press.clone(), voices, &set);
    TARGET.set(Some(target));
    UI.set(Some(built));
    std::thread::spawn(move || engine::run(rx, set, press, |e| mac::on_main(move || ui(|u| u.event(e)))));

    TARGET.with_borrow(|t| t.as_deref().map(media_keys));
    if !mac::hotkey(53, on_key) {
        ui(|u| u.note("Option-Escape is taken by another app. Use the menu bar icon", 8.0));
    }
    // `murmur file.txt` reads a file.
    if let Some(t) = args.get(1).and_then(|p| std::fs::read_to_string(p).ok()) {
        let _ = tx.send(Cmd::Text(t, ""));
    }
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_bar_grows_away_from_the_edge() {
        let r = |y, h| NSRect::new(NSPoint::new(10.0, y), NSSize::new(500.0, h));
        let screen = r(0.0, 900.0);
        // Low on the screen its foot stays; high up its top does. Back again, it is where it was.
        let mut a = None;
        assert_eq!(grown(r(20.0, 88.0), 150.0, screen, &mut a), r(20.0, 150.0));
        let mut b = None;
        let tall = grown(r(800.0, 88.0), 150.0, screen, &mut b);
        assert_eq!(tall, r(738.0, 150.0));
        assert_eq!(grown(tall, 88.0, screen, &mut b), r(800.0, 88.0));
        // Near the middle, one tall sentence crossing the midpoint must not flip the anchor or drift.
        let mut mid = None;
        let g1 = grown(r(390.0, 88.0), 250.0, screen, &mut mid);
        assert_eq!(g1, r(390.0, 250.0));
        assert_eq!(grown(g1, 88.0, screen, &mut mid), r(390.0, 88.0));
        // Mid-animation frames still keep the same anchor.
        assert_eq!(grown(r(390.0, 160.0), 88.0, screen, &mut mid), r(390.0, 88.0));
        // Dragging the bar to the upper half picks up a new top anchor.
        assert_eq!(grown(r(750.0, 88.0), 150.0, screen, &mut mid), r(688.0, 150.0));
        // On a short screen it clamps inside the screen and returns once short again.
        let short = r(0.0, 300.0);
        let mut sm = None;
        let clamped = grown(r(100.0, 88.0), 250.0, short, &mut sm);
        assert_eq!(clamped, r(50.0, 250.0));
        assert_eq!(grown(clamped, 88.0, short, &mut sm), r(100.0, 88.0));
    }
}
