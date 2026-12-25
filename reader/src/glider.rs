//! The section glider: a column of ticks at the side of the page, one a section, and the list of
//! their names that opens beside it. It shows what it is told and sends back what was asked for;
//! it decides nothing about the document. All of its looks and its sound are at the top.

use crate::sections::{Column, notches, scrolled_to};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, class, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// Everything about how it looks and feels. Restyle here.
pub mod style {
    use objc2::rc::Retained;
    use objc2_app_kit::NSColor;

    // ---- The column. Sizes are in points. ----
    /// Width that answers to the pointer; the ticks are in the middle of it.
    pub const HIT: f64 = 28.0;
    /// Kept clear at the window's edge for the scroll bar.
    pub const SCROLLER: f64 = 16.0;
    /// Length of a chapter's tick and of a smaller section's.
    pub const LONG: f64 = 12.0;
    pub const SHORT: f64 = 7.0;
    /// How much longer the pointed one is.
    pub const LONGER: f64 = 3.0;
    /// Thickness of a tick, and of the current one.
    pub const TICK: f64 = 1.5;
    pub const TICK_NOW: f64 = 2.5;
    /// The strip behind the ticks, which keeps them legible over a page and over the grey: its
    /// width, its room above and below, and how solid it is.
    pub const STRIP: f64 = 20.0;
    pub const STRIP_END: f64 = 8.0;
    pub const STRIP_WASH: f64 = 0.82;
    /// The most of the window's height the column takes.
    pub const TALL: f64 = 0.66;

    // ---- The list ----
    pub const WIDE: f64 = 300.0;
    pub const ROW: f64 = 24.0;
    /// The most rows shown at once.
    pub const ROWS: usize = 14;
    /// Room above and below the rows, and its corner radius.
    pub const END: f64 = 6.0;
    pub const RADIUS: f64 = 12.0;
    /// Between the list and the column.
    pub const GAP: f64 = 4.0;
    /// Room left of a title, for the dot; more for each level down.
    pub const INSET: f64 = 24.0;
    pub const INDENT: f64 = 14.0;
    pub const DOT: f64 = 5.0;
    pub const TEXT: f64 = 13.0;
    /// How much of the text background is washed over the blur.
    pub const WASH: f64 = 0.9;

    // ---- Room ----
    /// Kept clear at the top of the window and above the playback bar.
    pub const TOP: f64 = 34.0;
    pub const CLEAR: f64 = 10.0;
    /// In a window smaller than this it is not shown.
    pub const LEAST: (f64, f64) = (400.0, 220.0);

    // ---- Times, in seconds ----
    /// How long the pointer rests before the list opens, and stays away before it closes.
    pub const OPEN: f64 = 0.12;
    pub const CLOSE: f64 = 0.25;
    /// A scroll that has been still this long goes there.
    pub const SETTLE: f64 = 0.35;
    pub const FADE: f64 = 0.12;
    /// The least time between two clicks: moving faster, some are left out.
    pub const BETWEEN: f64 = 0.035;

    // ---- Colours ----
    pub fn tick() -> Retained<NSColor> {
        NSColor::labelColor().colorWithAlphaComponent(0.4)
    }
    pub fn tick_now() -> Retained<NSColor> {
        NSColor::labelColor()
    }
    // With the list open, green is where you are, as in the list, and the pointed one is bright.
    pub fn tick_pointed() -> Retained<NSColor> {
        NSColor::labelColor()
    }
    // The names' colours must be ones that follow light and dark by themselves: a colour mixed
    // here would keep whichever was in force when it was made.
    /// The current section's name and dot: a deeper green on a light background.
    pub fn current(dark: bool) -> Retained<NSColor> {
        if dark { NSColor::systemGreenColor() } else { NSColor::colorWithSRGBRed_green_blue_alpha(0.11, 0.53, 0.24, 1.0) }
    }
    /// The other names, and the pointed one.
    pub fn other() -> Retained<NSColor> {
        NSColor::secondaryLabelColor()
    }
    pub fn pointed() -> Retained<NSColor> {
        NSColor::labelColor()
    }
    pub fn pointed_row() -> Retained<NSColor> {
        NSColor::labelColor().colorWithAlphaComponent(0.11)
    }
    pub fn border() -> Retained<NSColor> {
        NSColor::labelColor().colorWithAlphaComponent(0.14)
    }
}

// ---- The click ----

/// The dial's click, as a WAV file: a low knock for body and a brighter one for the edge, both gone
/// within a few hundredths of a second. Anything that rings sounds like an alert. From Murmur.
pub fn click() -> Vec<u8> {
    const RATE: u32 = 48_000;
    let n = RATE as usize * 40 / 1000;
    let pcm = (0..n).flat_map(|i| {
        let t = i as f32 / RATE as f32;
        let knock = |hz: f32, fade: f32| (t * hz * std::f32::consts::TAU).sin() * (-t / fade).exp();
        // Eased in over half a millisecond, since a hard start is harsh.
        let ease = (t / 0.0005).min(1.0);
        let v = ease * (0.055 * knock(1150.0, 0.0045) + 0.035 * knock(2900.0, 0.0018));
        ((v * i16::MAX as f32) as i16).to_le_bytes()
    });
    let size = (n * 2) as u32;
    let mut w = Vec::with_capacity(44 + n * 2);
    w.extend(b"RIFF");
    w.extend((36 + size).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    // Plain samples, one channel.
    w.extend([1, 0, 1, 0]);
    w.extend(RATE.to_le_bytes());
    w.extend((RATE * 2).to_le_bytes());
    w.extend([2, 0, 16, 0]);
    w.extend(b"data");
    w.extend(size.to_le_bytes());
    w.extend(pcm);
    w
}

/// Plays the click. On a thread of its own, since starting a sound takes long enough to make the
/// list stutter. Made at the first click.
fn ticker() -> Sender<()> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let sound = NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(&click()));
        while rx.recv().is_ok() {
            // Moved faster than it can tick: one tick for all of it.
            while rx.try_recv().is_ok() {}
            objc2::rc::autoreleasepool(|_| {
                if let Some(s) = &sound {
                    s.stop();
                    s.play();
                }
            });
            std::thread::sleep(Duration::from_secs_f64(style::BETWEEN));
        }
    });
    tx
}

// ---- What it shows and says ----

#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub level: u8,
}

pub enum Command {
    /// A scroll that is not the glider's, for the page underneath.
    Pass(Retained<NSEvent>),
    /// Another section is pointed at.
    Pointed(usize),
    Go(usize),
}

/// The window's size, and how much of its bottom the bar and the button above it cover.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Room {
    pub width: f64,
    pub height: f64,
    pub bar: f64,
    pub button: f64,
}

struct Views {
    rail: Retained<Rail>,
    panel: Retained<NSView>,
    /// The blur behind the names. Beside the list, not around it: text inside one is drawn
    /// "vibrant", which all but loses any colour but the system's own.
    blur: Retained<NSVisualEffectView>,
    list: Retained<List>,
    rows: Vec<Retained<NSTextField>>,
}

struct Core {
    views: OnceCell<Views>,
    items: RefCell<Rc<Vec<Item>>>,
    room: Cell<Room>,
    shown: Cell<bool>,
    column: Cell<Column>,
    /// Rows the list has room for, and the first one in it.
    fits: Cell<usize>,
    first: Cell<usize>,
    current: Cell<Option<usize>>,
    pointed: Cell<Option<usize>>,
    open: Cell<bool>,
    over_rail: Cell<bool>,
    over_list: Cell<bool>,
    /// The button is down on it.
    pressed: Cell<bool>,
    /// A scroll has moved the pointed section and will go there when it is still.
    settling: Cell<bool>,
    spare: Cell<f64>,
    /// The trackpad gesture going on began here, and is one that did gliding on after it.
    mine: Cell<bool>,
    coasting: Cell<bool>,
    /// Where the pointer was last known to be.
    last: Cell<NSPoint>,
    /// Where the pointer was when something was chosen, until it has moved well away from there:
    /// the list is not to spring open again under a hand that has only just let go.
    chosen: Cell<Option<NSPoint>>,
    sound: Cell<bool>,
    muted: bool,
    clicks: Cell<usize>,
    ticker: OnceCell<Sender<()>>,
    send: Box<dyn Fn(Command)>,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn fill(colour: &NSColor, r: NSRect, radius: f64) {
    colour.setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius).fill();
}

fn inside(r: NSRect, p: NSPoint) -> bool {
    p.x >= r.origin.x && p.x < r.origin.x + r.size.width && p.y >= r.origin.y && p.y < r.origin.y + r.size.height
}

/// Asks for `action` to be sent to `target` after a while, taking back any asked before.
fn after(target: &AnyObject, action: Sel, seconds: f64) {
    cancel(target, action);
    let _: () = unsafe { msg_send![target, performSelector: action, withObject: None::<&AnyObject>, afterDelay: seconds] };
}

fn cancel(target: &AnyObject, action: Sel) {
    let _: () = unsafe { msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: target, selector: action, object: None::<&AnyObject>] };
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<Core>]
    /// The column of ticks. Measured from the top.
    struct Rail;

    impl Rail {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> Bool {
            Bool::YES
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            self.ivars().draw_rail(self.bounds());
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _e: &NSEvent) {
            self.ivars().enter(true);
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _e: &NSEvent) {
            self.ivars().leave(true);
        }
        #[unsafe(method(mouseMoved:))]
        fn moved(&self, e: &NSEvent) {
            self.ivars().moved(e.locationInWindow(), true);
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            self.ivars().down(e.locationInWindow(), true);
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            self.ivars().dragged(e.locationInWindow());
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            self.ivars().up(e.locationInWindow());
        }
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            self.ivars().scroll(e);
        }

        #[unsafe(method(openSoon))]
        fn open_soon(&self) {
            self.ivars().open();
        }
        #[unsafe(method(closeSoon))]
        fn close_soon(&self) {
            self.ivars().close();
        }
        #[unsafe(method(settle))]
        fn settle(&self) {
            self.ivars().settle();
        }

        #[unsafe(method(accessibilityPerformIncrement))]
        fn increment(&self) -> Bool {
            Bool::new(self.ivars().step_from_current(true))
        }
        #[unsafe(method(accessibilityPerformDecrement))]
        fn decrement(&self) -> Bool {
            Bool::new(self.ivars().step_from_current(false))
        }
    }
);

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<Core>]
    /// The names, on their background.
    struct List;

    impl List {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> Bool {
            Bool::YES
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> Bool {
            Bool::YES
        }

        // The names are only for looking at.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, at: NSPoint) -> *const NSView {
            if !self.isHidden() && inside(self.frame(), at) { &**self as *const NSView } else { std::ptr::null() }
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            self.ivars().draw_list(self.bounds());
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _e: &NSEvent) {
            self.ivars().enter(false);
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _e: &NSEvent) {
            self.ivars().leave(false);
        }
        #[unsafe(method(mouseMoved:))]
        fn moved(&self, e: &NSEvent) {
            self.ivars().moved(e.locationInWindow(), false);
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            self.ivars().down(e.locationInWindow(), false);
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            self.ivars().dragged(e.locationInWindow());
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            self.ivars().up(e.locationInWindow());
        }
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            self.ivars().scroll(e);
        }
    }
);

fn track(view: &NSView) {
    let options = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::ActiveInActiveApp | NSTrackingAreaOptions::InVisibleRect;
    let owner: &AnyObject = view;
    let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(owner), None) };
    view.addTrackingArea(&area);
}

impl Core {
    // AppKit can call back in from any change to a view, so nothing is borrowed across one.

    fn items(&self) -> Rc<Vec<Item>> {
        self.items.borrow().clone()
    }

    fn count(&self) -> usize {
        self.items.borrow().len()
    }

    fn redraw(&self) {
        let Some(v) = self.views.get() else { return };
        v.rail.setNeedsDisplay(true);
        if self.open.get() {
            self.fill_rows();
            v.list.setNeedsDisplay(true);
        }
    }

    fn draw_rail(&self, bounds: NSRect) {
        use style::*;
        let column = self.column.get();
        let items = self.items();
        let levels: Vec<u8> = items.iter().map(|i| i.level).collect();
        let open = self.open.get();
        let strip = rect((bounds.size.width - STRIP) / 2.0, 0.0, STRIP, bounds.size.height);
        fill(&NSColor::textBackgroundColor().colorWithAlphaComponent(STRIP_WASH), strip, STRIP / 2.0);
        let (now, pointed) = (self.current.get(), self.pointed.get().filter(|_| open));
        let mut drawn = column.drawn(&levels, now, pointed);
        // The two that stand out go on top of their neighbours.
        drawn.sort_by_key(|&i| (Some(i) == now, Some(i) == pointed));
        for i in drawn {
            let long = if levels[i] == 0 { LONG } else { SHORT } + if Some(i) == pointed { LONGER } else { 0.0 };
            let (colour, thick) = if Some(i) == now {
                (if open { current(self.dark()) } else { tick_now() }, TICK_NOW)
            } else if Some(i) == pointed {
                (tick_pointed(), TICK_NOW)
            } else {
                (tick(), TICK.min((column.apart - 1.0).max(1.0)))
            };
            // Aligned on the right, as the chapters stick out.
            let x = (bounds.size.width + LONG) / 2.0 - long;
            fill(&colour, rect(x, STRIP_END + column.y(i) - thick / 2.0, long, thick), thick / 2.0);
        }
    }

    fn draw_list(&self, bounds: NSRect) {
        use style::*;
        let solid = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency();
        let back = if solid { NSColor::windowBackgroundColor() } else { NSColor::textBackgroundColor().colorWithAlphaComponent(WASH) };
        fill(&back, bounds, RADIUS);
        let (first, fits, items) = (self.first.get(), self.fits.get(), self.items());
        for (row, i) in (first..items.len().min(first + fits)).enumerate() {
            let y = END + row as f64 * ROW;
            if Some(i) == self.pointed.get() {
                fill(&pointed_row(), rect(END, y, bounds.size.width - 2.0 * END, ROW), 6.0);
            }
            if Some(i) == self.current.get() {
                let x = INSET + f64::from(items[i].level) * INDENT - DOT - 6.0;
                fill(&current(self.dark()), rect(x, y + (ROW - DOT) / 2.0, DOT, DOT), DOT / 2.0);
            }
        }
        border().setStroke();
        let line = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect(0.5, 0.5, bounds.size.width - 1.0, bounds.size.height - 1.0), RADIUS - 0.5, RADIUS - 0.5);
        line.stroke();
    }

    fn dark(&self) -> bool {
        let Some(v) = self.views.get() else { return false };
        let appearance: Retained<NSAppearance> = unsafe { msg_send![&*v.list, effectiveAppearance] };
        appearance.name().to_string().contains("Dark")
    }

    /// Puts the names on the rows now in view.
    fn fill_rows(&self) {
        use style::*;
        let Some(v) = self.views.get() else { return };
        let (first, items, width) = (self.first.get(), self.items(), v.list.frame().size.width);
        for (row, label) in v.rows.iter().enumerate() {
            let Some(item) = items.get(first + row).filter(|_| row < self.fits.get()) else {
                label.setHidden(true);
                continue;
            };
            let i = first + row;
            let colour = if Some(i) == self.current.get() {
                current(self.dark())
            } else if Some(i) == self.pointed.get() {
                pointed()
            } else {
                other()
            };
            let x = INSET + f64::from(item.level) * INDENT - 2.0;
            label.setFrame(rect(x, END + row as f64 * ROW + (ROW - 17.0) / 2.0, width - x - 10.0, 17.0));
            label.setStringValue(&NSString::from_str(&item.title));
            label.setTextColor(Some(&colour));
            label.setHidden(false);
        }
    }

    /// Sizes and places everything for the window. True while the column can be shown.
    fn arrange(&self) {
        use style::*;
        let Some(v) = self.views.get() else { return };
        let room = self.room.get();
        let n = self.count();
        let bottom = room.bar + CLEAR;
        let top = room.height - TOP;
        let usable = (top - bottom - 2.0 * STRIP_END).min(room.height * TALL);
        let shown = n >= 2 && room.width >= LEAST.0 && room.height >= LEAST.1 && usable >= 40.0;
        self.shown.set(shown);
        if !shown {
            self.close();
            self.over_rail.set(false);
            self.over_list.set(false);
            v.rail.setHidden(true);
            return;
        }
        let column = Column::fit(n, usable);
        self.column.set(column);
        let high = column.height() + 2.0 * STRIP_END;
        let x = room.width - SCROLLER - HIT;
        let y = ((room.height - high) / 2.0).min(top - high).max(bottom).floor();
        v.rail.setFrame(rect(x, y, HIT, high));
        v.rail.setHidden(false);

        let low = bottom + room.button;
        let fits = (((top - low - 2.0 * END) / ROW).max(1.0) as usize).min(ROWS).min(n);
        self.fits.set(fits);
        let deep = fits as f64 * ROW + 2.0 * END;
        let wide = WIDE.min(x - GAP - 8.0);
        let py = (y + high / 2.0 - deep / 2.0).min(top - deep).max(low).floor();
        v.panel.setFrame(rect(x - GAP - wide, py, wide, deep));
        v.blur.setFrame(rect(0.0, 0.0, wide, deep));
        v.list.setFrame(rect(0.0, 0.0, wide, deep));
        self.first.set(scrolled_to(n, fits, self.pointed.get().or(self.current.get()).unwrap_or(0), self.first.get()));
        self.redraw();
    }

    fn open(&self) {
        if self.open.get() || !self.shown.get() {
            return;
        }
        let Some(v) = self.views.get() else { return };
        self.open.set(true);
        self.spare.set(0.0);
        // The current one in the middle.
        let fits = self.fits.get();
        self.first.set(self.current.get().unwrap_or(0).saturating_sub(fits / 2).min(self.count().saturating_sub(fits)));
        self.fill_rows();
        v.list.setNeedsDisplay(true);
        v.rail.setNeedsDisplay(true);
        v.panel.setHidden(false);
        if !crate::bar::reduce_motion() {
            v.panel.setAlphaValue(0.0);
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext().setDuration(style::FADE);
            let animator: Retained<NSView> = unsafe { msg_send![&*v.panel, animator] };
            animator.setAlphaValue(1.0);
            NSAnimationContext::endGrouping();
        } else {
            v.panel.setAlphaValue(1.0);
        }
    }

    /// Shuts the list and forgets everything asked of it. Never goes anywhere.
    fn close(&self) -> bool {
        let Some(v) = self.views.get() else { return false };
        for action in [sel!(openSoon), sel!(closeSoon), sel!(settle)] {
            cancel(&v.rail, action);
        }
        let was = self.open.replace(false);
        // The list may be hidden from under the pointer without being told it has left.
        self.over_list.set(false);
        // With the pointer still on the ticks, moving along them opens it again.
        if self.over_rail.get() {
            self.chosen.set(Some(self.last.get()));
        }
        self.pointed.set(None);
        self.pressed.set(false);
        self.settling.set(false);
        v.panel.setHidden(true);
        v.rail.setNeedsDisplay(true);
        was
    }

    fn enter(&self, rail: bool) {
        let Some(v) = self.views.get() else { return };
        if rail { self.over_rail.set(true) } else { self.over_list.set(true) }
        self.chosen.set(None);
        cancel(&v.rail, sel!(closeSoon));
        if !self.open.get() {
            after(&v.rail, sel!(openSoon), style::OPEN);
        }
    }

    fn leave(&self, rail: bool) {
        let Some(v) = self.views.get() else { return };
        if rail { self.over_rail.set(false) } else { self.over_list.set(false) }
        if self.over_rail.get() || self.over_list.get() || self.pressed.get() {
            return;
        }
        cancel(&v.rail, sel!(openSoon));
        // Leaving never goes anywhere.
        cancel(&v.rail, sel!(settle));
        self.settling.set(false);
        if self.open.get() {
            after(&v.rail, sel!(closeSoon), style::CLOSE);
        }
    }

    /// The section beside a point of the window, level with the ticks.
    fn beside(&self, at: NSPoint) -> Option<usize> {
        let v = self.views.get()?;
        (self.count() > 0).then(|| self.column.get().at(v.rail.convertPoint_fromView(at, None).y - style::STRIP_END))
    }

    /// The section whose row is under a point of the window.
    fn row(&self, at: NSPoint) -> Option<usize> {
        let v = self.views.get()?;
        let p = v.list.convertPoint_fromView(at, None);
        if !self.open.get() || !inside(v.list.bounds(), p) {
            return None;
        }
        let row = ((p.y - style::END) / style::ROW).floor();
        let i = self.first.get() + row as usize;
        (row >= 0.0 && (row as usize) < self.fits.get() && i < self.count()).then_some(i)
    }

    /// Points at a section, clicking if it is another one. `follow` brings its row into view,
    /// which is not done for one pointed at in the list itself, or it would run away.
    fn point(&self, i: usize, follow: bool, click: bool) {
        if self.pointed.get() == Some(i) {
            return;
        }
        let Some(v) = self.views.get() else { return };
        self.pointed.set(Some(i));
        if self.settling.replace(false) {
            cancel(&v.rail, sel!(settle));
        }
        if follow {
            self.first.set(scrolled_to(self.count(), self.fits.get(), i, self.first.get()));
        }
        self.redraw();
        if click {
            self.click();
        }
        (self.send)(Command::Pointed(i));
    }

    fn moved(&self, at: NSPoint, rail: bool) {
        self.last.set(at);
        if !self.open.get() {
            // Still on the ticks after letting go: moving on along them opens it again.
            if let Some(v) = self.views.get().filter(|_| rail) {
                if self.chosen.get().is_some_and(|p| (p.y - at.y).abs() > 8.0) {
                    self.chosen.set(None);
                    after(&v.rail, sel!(openSoon), style::OPEN);
                }
            }
            return;
        }
        match if rail { self.beside(at) } else { self.row(at) } {
            Some(i) => self.point(i, rail, true),
            None => {}
        }
    }

    /// Where a press or a drag is pointing: a row, or level with a tick. None if it has been
    /// taken somewhere else.
    fn aimed(&self, at: NSPoint) -> Option<(usize, bool)> {
        let v = self.views.get()?;
        if let Some(i) = self.row(at) {
            return Some((i, false));
        }
        let p = v.rail.convertPoint_fromView(at, None);
        let near = p.x >= -style::GAP && p.x <= style::HIT + style::SCROLLER && p.y >= -20.0 && p.y <= v.rail.bounds().size.height + 20.0;
        near.then(|| self.beside(at)).flatten().map(|i| (i, true))
    }

    fn down(&self, at: NSPoint, rail: bool) {
        let was = self.open.get();
        self.last.set(at);
        self.pressed.set(true);
        if rail {
            self.open();
        }
        if let Some(i) = if rail { self.beside(at) } else { self.row(at) } {
            self.point(i, rail, was);
        }
    }

    fn dragged(&self, at: NSPoint) {
        self.last.set(at);
        if let Some((i, follow)) = self.aimed(at).filter(|_| self.pressed.get()) {
            self.point(i, follow, true);
        }
    }

    fn up(&self, at: NSPoint) {
        if !self.pressed.replace(false) {
            return;
        }
        self.last.set(at);
        match self.aimed(at) {
            Some((i, _)) => self.go(i),
            None => {
                self.close();
            }
        }
    }

    fn go(&self, i: usize) {
        self.close();
        (self.send)(Command::Go(i));
    }

    /// A wheel or trackpad over it moves through the names, and goes there once it is still.
    fn scroll(&self, e: &NSEvent) {
        let Some(v) = self.views.get() else { return };
        // A trackpad's events come as gestures. One that began on the page stays the page's.
        let (phase, momentum) = (e.phase(), e.momentumPhase());
        let over = NSEventPhase::Ended | NSEventPhase::Cancelled;
        if momentum != NSEventPhase::None {
            if !self.coasting.get() {
                return (self.send)(Command::Pass(e.retain()));
            }
            // Gliding on after the fingers lift would run off.
            self.coasting.set(!momentum.intersects(over));
            return;
        }
        if phase != NSEventPhase::None {
            self.coasting.set(false);
            if phase.intersects(NSEventPhase::MayBegin | NSEventPhase::Began) {
                self.mine.set(true);
                self.spare.set(0.0);
            }
            if !self.mine.get() {
                return (self.send)(Command::Pass(e.retain()));
            }
            if phase.intersects(over) {
                self.mine.set(false);
                self.coasting.set(true);
            }
        }
        self.last.set(e.locationInWindow());
        let dy = e.scrollingDeltaY();
        let (steps, left) = notches(self.spare.get(), dy, e.hasPreciseScrollingDeltas());
        if steps != 0 && !self.open.get() {
            cancel(&v.rail, sel!(openSoon));
            self.open();
        }
        self.spare.set(left);
        let n = self.count();
        if !self.open.get() || n == 0 {
            return;
        }
        let mut moving = self.settling.get();
        if steps != 0 {
            let from = self.pointed.get().or(self.current.get()).unwrap_or(0);
            // As the page would go: the way that goes back up it goes back through the names.
            let to = (from as isize - steps as isize).clamp(0, n as isize - 1) as usize;
            if to != from {
                self.point(to, true, true);
                moving = true;
            }
        }
        if moving && dy != 0.0 {
            self.settling.set(true);
            after(&v.rail, sel!(settle), style::SETTLE);
        }
    }

    fn settle(&self) {
        if let (true, Some(i)) = (self.settling.replace(false) && self.open.get(), self.pointed.get()) {
            self.go(i);
        }
    }

    fn step_from_current(&self, forward: bool) -> bool {
        let to = match self.current.get() {
            Some(i) if forward => Some(i + 1).filter(|&i| i < self.count()),
            Some(i) => i.checked_sub(1),
            None => forward.then_some(0),
        };
        to.is_some_and(|i| {
            self.go(i);
            true
        })
    }

    fn click(&self) {
        if !self.sound.get() {
            return;
        }
        self.clicks.set(self.clicks.get() + 1);
        if self.muted {
            return;
        }
        NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(NSHapticFeedbackPattern::Alignment, NSHapticFeedbackPerformanceTime::Now);
        let _ = self.ticker.get_or_init(ticker).send(());
    }

    /// The name of the current section, for VoiceOver.
    fn say_current(&self) {
        let Some(v) = self.views.get() else { return };
        let title = self.current.get().and_then(|i| self.items().get(i).map(|i| i.title.clone())).unwrap_or_default();
        let _: () = unsafe { msg_send![&*v.rail, setAccessibilityValue: &*NSString::from_str(&title)] };
    }
}

pub struct Glider(Rc<Core>);

impl Glider {
    /// Over what is in `parent` already. `muted`: clicks are counted, not heard. `scripted` is for
    /// test runs, which point for themselves: the real pointer is not followed.
    pub fn new(mtm: MainThreadMarker, parent: &NSView, muted: bool, scripted: bool, send: Box<dyn Fn(Command)>) -> Glider {
        let core = Rc::new(Core {
            views: OnceCell::new(), items: RefCell::default(), room: Cell::default(), shown: Cell::new(false), column: Cell::default(),
            fits: Cell::new(1), first: Cell::new(0), current: Cell::new(None), pointed: Cell::new(None), open: Cell::new(false),
            over_rail: Cell::new(false), over_list: Cell::new(false), pressed: Cell::new(false), settling: Cell::new(false),
            spare: Cell::new(0.0), mine: Cell::new(false), coasting: Cell::new(false), last: Cell::default(), chosen: Cell::new(None), sound: Cell::new(true), muted, clicks: Cell::new(0), ticker: OnceCell::new(), send,
        });
        let rail: Retained<Rail> = unsafe { msg_send![super(Rail::alloc(mtm).set_ivars(core.clone())), initWithFrame: NSRect::ZERO] };
        rail.setHidden(true);
        // Stays at the right until it is placed again.
        rail.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        if !scripted {
            track(&rail);
        }
        rail.setAccessibilityElement(true);
        let _: () = unsafe { msg_send![&*rail, setAccessibilityRole: ns_string!("AXIncrementor")] };
        let _: () = unsafe { msg_send![&*rail, setAccessibilityLabel: ns_string!("Sections")] };

        let blur = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), NSRect::ZERO);
        blur.setMaterial(NSVisualEffectMaterial::Popover);
        blur.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        blur.setState(NSVisualEffectState::Active);
        let panel = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        panel.setWantsLayer(true);
        panel.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*panel, layer] };
        if let Some(l) = layer {
            unsafe {
                let _: () = msg_send![&*l, setCornerRadius: style::RADIUS];
                let _: () = msg_send![&*l, setMasksToBounds: true];
            }
        }
        panel.setHidden(true);
        panel.addSubview(&blur);
        let list: Retained<List> = unsafe { msg_send![super(List::alloc(mtm).set_ivars(core.clone())), initWithFrame: NSRect::ZERO] };
        if !scripted {
            track(&list);
        }
        let rows = (0..style::ROWS)
            .map(|_| {
                let t = NSTextField::labelWithString(ns_string!(""), mtm);
                t.setFont(Some(&NSFont::systemFontOfSize(style::TEXT)));
                // Cut off at the end, with an ellipsis.
                let _: () = unsafe { msg_send![&*t, setLineBreakMode: 4usize] };
                t.setHidden(true);
                list.addSubview(&t);
                t
            })
            .collect();
        panel.addSubview(&list);
        parent.addSubview(&rail);
        parent.addSubview(&panel);
        let _ = core.views.set(Views { rail, panel, blur, list, rows });
        Glider(core)
    }

    /// The sections of the document on show; none hides it.
    pub fn set_items(&self, items: Rc<Vec<Item>>) {
        if *self.0.items.borrow() == items {
            return;
        }
        // The same book laid out further leaves the list as it is.
        if items.len() != self.0.count() {
            self.0.close();
            self.0.current.set(None);
        }
        *self.0.items.borrow_mut() = items;
        self.0.arrange();
    }

    pub fn set_current(&self, current: Option<usize>) {
        let current = current.filter(|&i| i < self.0.count());
        if self.0.current.replace(current) != current {
            self.0.redraw();
            self.0.say_current();
        }
    }

    pub fn set_room(&self, room: Room) {
        if self.0.room.replace(room) != room {
            self.0.arrange();
        }
    }

    pub fn set_sound(&self, on: bool) {
        self.0.sound.set(on);
    }

    /// One click of the dial, if they are on.
    pub fn click(&self) {
        self.0.click();
    }

    pub fn clicks(&self) -> usize {
        self.0.clicks.get()
    }

    /// Shuts the list if it is open, going nowhere.
    pub fn close(&self) -> bool {
        self.0.close()
    }

    /// Whether a view of the window is part of it.
    pub fn holds(&self, view: &NSView) -> bool {
        self.0.views.get().is_some_and(|v| view.isDescendantOf(&v.rail) || view.isDescendantOf(&v.panel))
    }

    // ---- For test runs ----

    /// The point of the window a fraction of the way down the ticks.
    pub fn tick_point(&self, part: f64) -> Option<NSPoint> {
        let v = self.0.views.get().filter(|_| self.0.shown.get())?;
        let y = style::STRIP_END + self.0.column.get().height() * part.clamp(0.0, 0.999);
        Some(v.rail.convertPoint_toView(NSPoint::new(style::HIT / 2.0, y), None))
    }

    /// And down the list.
    pub fn row_point(&self, part: f64) -> Option<NSPoint> {
        let v = self.0.views.get().filter(|_| self.0.open.get())?;
        let y = style::END + self.0.fits.get() as f64 * style::ROW * part.clamp(0.0, 0.999);
        Some(v.list.convertPoint_toView(NSPoint::new(60.0, y), None))
    }

    /// As the pointer coming to the ticks, or moving on them.
    pub fn hover(&self, part: f64) {
        let Some(at) = self.tick_point(part) else { return };
        if !self.0.over_rail.get() {
            self.0.enter(true);
        }
        self.0.moved(at, true);
    }

    pub fn leave(&self) {
        self.0.leave(true);
        self.0.leave(false);
    }

    /// A trackpad scroll has begun somewhere else, whatever became of the last one here.
    pub fn elsewhere(&self) {
        self.0.mine.set(false);
        self.0.coasting.set(false);
    }

    pub fn scroll(&self, e: &NSEvent) {
        self.0.scroll(e);
    }

    /// What is on show, for a test's log.
    pub fn describe(&self) -> String {
        let c = self.0.column.get();
        let place = self.0.views.get().map(|v| (v.rail.frame(), v.panel.frame()));
        let place = place.map_or_else(String::new, |(r, p)| {
            format!("column {:.0},{:.0} {:.0}x{:.0}, list {:.0},{:.0} {:.0}x{:.0}", r.origin.x, r.origin.y, r.size.width, r.size.height, p.origin.x, p.origin.y, p.size.width, p.size.height)
        });
        format!(
            "glider shown {}, open {}, {} sections {:.2} apart, current {:?}, pointed {:?}, {} clicks, {place}",
            self.0.shown.get(), self.0.open.get(), c.n, c.apart, self.0.current.get(), self.0.pointed.get(), self.0.clicks.get()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_click_is_short_and_quiet() {
        let w = click();
        assert_eq!((&w[..4], &w[8..16]), (&b"RIFF"[..], &b"WAVEfmt "[..]));
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        let pcm: Vec<i16> = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(pcm.len() * 2, u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize);
        assert!(pcm.len() <= 48_000 / 20);
        let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 1000 && peak < 4000, "{peak}");
        assert!(pcm.iter().rev().take(100).all(|s| s.unsigned_abs() < 20));
    }
}
