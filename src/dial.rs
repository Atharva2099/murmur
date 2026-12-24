//! The speed control: a button in the bar, and the speeds that fan out over it.

use crate::ui;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, OnceCell};

/// How far the beads sit from the middle of the arc, and how big they are.
const R: f64 = 78.0;
const BEAD: f64 = 36.0;
/// Between one tenth and the next.
const DEGREES: f64 = 30.0;
/// Room around glass for its shadow.
pub const MARGIN: f64 = 16.0;
/// The middle of the arc in its window, and the window's size.
const MID: (f64, f64) = (R + BEAD / 2.0 + MARGIN, BEAD / 2.0 + MARGIN);
const SIZE: (f64, f64) = (2.0 * MID.0, MID.1 + MID.0);
/// Enough for all that show at once.
const BEADS: usize = 8;
/// Slowest and fastest, in tenths.
pub const ENDS: (f64, f64) = (6.0, 25.0);
/// How long it stays once left alone.
const LINGER: f64 = 1.3;

/// How many notches a scroll turns the dial, and what is left towards the next. A trackpad sends
/// points, a mouse wheel one event per click, whatever its size.
fn notches(had: f64, dy: f64, precise: bool) -> (i32, f64) {
    const NOTCH: f64 = 12.0;
    if !precise {
        return (if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 }, 0.0);
    }
    let sum = had + dy;
    let steps = (sum / NOTCH).trunc();
    (steps as i32, sum - steps * NOTCH)
}

/// The dial's click, as a WAV file: a low knock for body and a brighter one for the edge, both gone
/// within a few hundredths of a second. Anything that rings sounds like an alert.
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

/// Turns the speed by a scroll. `spare` is the scrolling not yet spent.
fn scrolled(spare: &Cell<f64>, e: &NSEvent) {
    // Gliding on after the fingers lift would run off to the end.
    if e.momentumPhase() != NSEventPhase::None {
        return;
    }
    if e.phase().contains(NSEventPhase::Began) {
        spare.set(0.0);
    }
    // Fingers up is faster, whichever way pages scroll.
    let dy = if e.isDirectionInvertedFromDevice() { -e.scrollingDeltaY() } else { e.scrollingDeltaY() };
    let (steps, left) = notches(spare.get(), dy, e.hasPreciseScrollingDeltas());
    spare.set(left);
    if steps != 0 {
        ui(|u| u.turn_speed(steps));
    }
}

define_class!(
    // SAFETY: NSButton allows subclasses, and this has no Drop.
    /// The speed in the bar, which turns like a wheel under a scroll.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<f64>]
    pub struct Knob;

    impl Knob {
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            scrolled(self.ivars(), e);
        }
    }
);
impl Knob {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let d = Self::alloc(mtm).set_ivars(Cell::new(0.0));
        unsafe { msg_send![super(d), initWithFrame: frame] }
    }
}

struct Bead {
    glass: Retained<NSView>,
    back: Retained<Backing>,
    label: Retained<NSTextField>,
}

#[derive(Default)]
pub struct Turning {
    beads: OnceCell<Vec<Bead>>,
    /// How far the fan has opened, from 0 to 1.
    spread: Cell<f64>,
    /// The speed in tenths, and where the dial has got to on its way there.
    at: Cell<f64>,
    shown: Cell<f64>,
    spare: Cell<f64>,
    /// Where on the dial the mouse has hold of it, and whether it has turned it.
    grip: Cell<f64>,
    turned: Cell<bool>,
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Turning]
    pub struct Face;

    impl Face {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            // Next to nothing, so that the gaps between beads take the scroll too.
            NSColor::blackColor().colorWithAlphaComponent(0.01).setFill();
            let r = R + BEAD / 2.0;
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(MID.0 - r, MID.1 - r), NSSize::new(2.0 * r, 2.0 * r))).fill();
        }
        #[unsafe(method(hitTest:))]
        fn hit(&self, _at: NSPoint) -> *const NSView {
            let me: &NSView = self;
            me
        }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }
        #[unsafe(method(mouseDownCanMoveWindow))]
        fn moves_window(&self) -> bool {
            false
        }
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            scrolled(&self.ivars().spare, e);
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            self.ivars().grip.set(self.angle(e));
            self.ivars().turned.set(false);
        }
        #[unsafe(method(mouseDragged:))]
        fn drag(&self, e: &NSEvent) {
            // The numbers go with the mouse, so pulling right brings the lower ones up.
            let v = self.ivars();
            let steps = ((v.grip.get() - self.angle(e)) / DEGREES).trunc();
            if steps != 0.0 {
                v.grip.set(v.grip.get() - steps * DEGREES);
                v.turned.set(true);
                ui(|u| u.turn_speed(steps as i32));
            }
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            // A click on a number goes to it.
            if !self.ivars().turned.get() {
                let steps = (self.angle(e) / DEGREES).round() as i32;
                ui(|u| u.turn_speed(steps));
            }
        }
        #[unsafe(method(glide))]
        fn glide(&self) {
            let v = self.ivars();
            let (off, shut) = (v.at.get() - v.shown.get(), 1.0 - v.spread.get());
            if off.abs() < 0.01 && shut < 0.01 {
                v.shown.set(v.at.get());
                v.spread.set(1.0);
            } else {
                v.shown.set(v.shown.get() + off * 0.28);
                v.spread.set(v.spread.get() + shut * 0.24);
                self.after(sel!(glide), 1.0 / 60.0);
            }
            self.lay_out();
        }
        #[unsafe(method(leave))]
        fn leave(&self) {
            ui(|u| if u.dial.pointed_at(&u.rate) { u.dial.linger() } else { u.dial.close() });
        }
    }
);

impl Face {
    /// Calls one of the methods above later, in place of any such call still to come.
    fn after(&self, what: objc2::runtime::Sel, secs: f64) {
        self.forget(what);
        unsafe { msg_send![self, performSelector: what, withObject: None::<&AnyObject>, afterDelay: secs] }
    }
    fn forget(&self, what: objc2::runtime::Sel) {
        unsafe { msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: self, selector: what, object: None::<&AnyObject>] }
    }

    /// Where the mouse is around the dial: degrees right of the top.
    fn angle(&self, e: &NSEvent) -> f64 {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        (p.x - MID.0).atan2(p.y - MID.1).to_degrees()
    }

    /// Puts each speed in its place on the arc.
    fn lay_out(&self) {
        let v = self.ivars();
        let first = (v.shown.get() - 3.4).ceil() as i32;
        for tenth in first..first + BEADS as i32 {
            let Some(b) = v.beads.get().and_then(|b| b.get(tenth.rem_euclid(BEADS as i32) as usize)) else { return };
            let deg = (tenth as f64 - v.shown.get()) * DEGREES;
            // Solid along the arc, since page text shows through a faded one. Gone just past its ends.
            let near = ((108.0 - deg.abs()) / 18.0).clamp(0.0, 1.0);
            let there = (ENDS.0..=ENDS.1).contains(&(tenth as f64)) && near > 0.0;
            b.glass.setHidden(!there);
            if !there {
                continue;
            }
            let (a, r) = ((deg * v.spread.get()).to_radians(), R * (0.35 + 0.65 * v.spread.get()));
            b.glass.setFrameOrigin(NSPoint::new(MID.0 + r * a.sin() - BEAD / 2.0, MID.1 + r * a.cos() - BEAD / 2.0));
            b.glass.setAlphaValue(near);
            let picked = deg.abs() < DEGREES / 2.0;
            b.label.setStringValue(&NSString::from_str(&format!("{:.1}", tenth as f64 / 10.0)));
            b.label.setTextColor(Some(&*if picked { NSColor::whiteColor() } else { NSColor::labelColor() }));
            if b.back.ivars().1.replace(picked) != picked {
                b.back.setNeedsDisplay(true);
            }
        }
    }
}

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    /// A thin wash between glass and text, which glass alone leaves hard to read over a white page.
    /// Drawn, so that its color follows light and dark. Holds its corner radius, and whether it is
    /// the speed picked.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = (f64, Cell<bool>)]
    struct Backing;

    impl Backing {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let (r, picked) = self.ivars();
            if picked.get() { NSColor::controlAccentColor() } else { NSColor::textBackgroundColor().colorWithAlphaComponent(0.35) }.setFill();
            let b = self.bounds();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, *r, *r).fill();
            // Light catching the edge.
            let edge = NSRect::new(NSPoint::new(0.5, 0.5), NSSize::new(b.size.width - 1.0, b.size.height - 1.0));
            NSColor::whiteColor().colorWithAlphaComponent(0.22).setStroke();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(edge, r - 0.5, r - 0.5).stroke();
        }
    }
);

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    /// The ring around the play button: how far along the reading is, from 0 to 1.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<f64>]
    pub struct Ring;

    impl Ring {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let b = self.bounds();
            let mid = NSPoint::new(b.size.width / 2.0, b.size.height / 2.0);
            let arc = |done: f64, color: &NSColor| {
                let p = NSBezierPath::bezierPath();
                p.setLineWidth(2.5);
                p.setLineCapStyle(NSLineCapStyle::Round);
                p.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(mid, mid.x - 1.5, 90.0, 90.0 - 359.9 * done, true);
                color.setStroke();
                p.stroke();
            };
            arc(1.0, &NSColor::labelColor().colorWithAlphaComponent(0.14));
            if self.ivars().get() > 0.0 {
                arc(self.ivars().get(), &NSColor::controlAccentColor());
            }
        }
    }
);
impl Ring {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(Cell::new(0.0))), initWithFrame: frame] }
    }
    pub fn fill_to(&self, done: f64) {
        self.ivars().set(done);
        self.setNeedsDisplay(true);
    }
}

/// `content` on Liquid Glass, or on a plain blur before macOS 26.
pub fn glass(mtm: MainThreadMarker, frame: NSRect, radius: f64, content: &NSView) -> Retained<NSView> {
    backed(mtm, frame, radius, content).0
}
fn backed(mtm: MainThreadMarker, frame: NSRect, radius: f64, content: &NSView) -> (Retained<NSView>, Retained<Backing>) {
    let size = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
    let back: Retained<Backing> = unsafe { msg_send![super(Backing::alloc(mtm).set_ivars((radius, Cell::new(false)))), initWithFrame: size] };
    back.addSubview(content);
    // All of it grows with the glass.
    let both = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    back.setAutoresizesSubviews(true);
    back.setAutoresizingMask(both);
    if objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some() {
        let g = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
        g.setCornerRadius(radius);
        g.setContentView(Some(&back));
        return (g.into_super(), back);
    }
    let b = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
    b.setMaterial(NSVisualEffectMaterial::HUDWindow);
    b.setState(NSVisualEffectState::Active);
    b.setWantsLayer(true);
    if let Some(l) = b.layer() {
        unsafe {
            let _: () = msg_send![&*l, setCornerRadius: radius];
            let _: () = msg_send![&*l, setMasksToBounds: true];
        }
    }
    b.addSubview(&back);
    (b.into_super(), back)
}

/// The fan in its window.
pub struct Dial {
    pub panel: Retained<NSPanel>,
    face: Retained<Face>,
    open: Cell<bool>,
}

impl Dial {
    pub fn new(mtm: MainThreadMarker, speed: f32) -> Dial {
        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect(0.0, 0.0, SIZE.0, SIZE.1),
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            true,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSStatusWindowLevel);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        panel.setAlphaValue(0.0);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let face: Retained<Face> = unsafe {
            msg_send![super(Face::alloc(mtm).set_ivars(Turning::default())), initWithFrame: rect(0.0, 0.0, SIZE.0, SIZE.1)]
        };
        let beads = (0..BEADS).map(|_| {
            let label = NSTextField::labelWithString(ns_string!(""), mtm);
            label.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(12.0, unsafe { NSFontWeightSemibold })));
            label.setAlignment(NSTextAlignment::Center);
            label.setFrame(rect(0.0, (BEAD - 15.0) / 2.0, BEAD, 15.0));
            let (glass, back) = backed(mtm, rect(0.0, 0.0, BEAD, BEAD), BEAD / 2.0, &label);
            face.addSubview(&glass);
            Bead { glass, back, label }
        });
        let _ = face.ivars().beads.set(beads.collect());
        panel.setContentView(Some(&face));
        let at = (speed as f64 * 10.0).round();
        face.ivars().at.set(at);
        face.ivars().shown.set(at);
        Dial { panel, face, open: Cell::new(false) }
    }

    pub fn point_to(&self, speed: f32) {
        let v = self.face.ivars();
        v.at.set((speed as f64 * 10.0).round());
        if self.open.get() {
            self.face.after(sel!(glide), 0.0);
        } else {
            v.shown.set(v.at.get());
        }
    }

    /// Opens over the button, or under it where there is no room, and stays while in use.
    pub fn open(&self, knob: &NSButton) {
        self.linger();
        if self.open.replace(true) {
            return;
        }
        let still = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        self.face.ivars().spread.set(if still { 1.0 } else { 0.0 });
        self.face.lay_out();
        self.face.after(sel!(glide), 0.0);
        if let Some(w) = knob.window() {
            self.stand_by(knob, w.frame());
        }
        self.panel.setIgnoresMouseEvents(false);
        self.panel.orderFrontRegardless();
        self.panel.animator().setAlphaValue(1.0);
    }

    /// Stays clear of the bar as it grows to this frame.
    pub fn follow(&self, knob: &NSButton, bar: NSRect) {
        if self.open.get() {
            self.stand_by(knob, bar);
        }
    }

    fn stand_by(&self, knob: &NSButton, bar: NSRect) {
        let Some(w) = knob.window() else { return };
        let k = w.convertRectToScreen(knob.convertRect_toView(knob.bounds(), None));
        // Clear of the bar by a few points; both windows have a margin.
        let (mut x, mut y) = (k.origin.x + k.size.width / 2.0 - MID.0, bar.origin.y + bar.size.height - 2.0 * MARGIN + 6.0);
        if let Some(s) = w.screen() {
            let f = s.visibleFrame();
            x = x.min(f.origin.x + f.size.width - SIZE.0 + MARGIN).max(f.origin.x - MARGIN);
            if y + SIZE.1 - MARGIN > f.origin.y + f.size.height {
                y = bar.origin.y + 2.0 * MARGIN - 6.0 - SIZE.1;
            }
        }
        self.panel.setFrameOrigin(NSPoint::new(x, y));
    }

    pub fn close(&self) {
        self.face.forget(sel!(leave));
        if self.open.replace(false) {
            self.panel.setIgnoresMouseEvents(true);
            self.panel.animator().setAlphaValue(0.0);
        }
    }

    pub fn toggle(&self, knob: &NSButton) {
        if self.open.get() { self.close() } else { self.open(knob) }
    }

    fn linger(&self) {
        self.face.after(sel!(leave), LINGER);
    }

    fn pointed_at(&self, knob: &NSButton) -> bool {
        let m = NSEvent::mouseLocation();
        let on = |r: NSRect| m.x >= r.origin.x && m.x <= r.origin.x + r.size.width && m.y >= r.origin.y && m.y <= r.origin.y + r.size.height;
        on(self.panel.frame()) || knob.window().is_some_and(|w| on(w.convertRectToScreen(knob.convertRect_toView(knob.bounds(), None))))
    }
}

#[cfg(test)]
mod tests {
    use super::{click, notches};
    #[test]
    fn the_click_is_short_and_soft() {
        let w = click();
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        let v: Vec<i32> = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() as i32).collect();
        let loudest = *v.iter().max().unwrap();
        assert!((1000..3300).contains(&loudest), "{loudest}");
        // Starts and ends in silence, so neither end pops, and is as good as over in 25 ms.
        assert_eq!((v[0], v[v.len() - 1]), (0, 0));
        assert!(v[25 * 48..].iter().all(|s| s * 50 < loudest));
    }
    #[test]
    fn the_dial_turns_by_notches() {
        // Small movements add up; what is left over counts towards the next.
        assert_eq!(notches(0.0, 7.0, true), (0, 7.0));
        assert_eq!(notches(7.0, 7.0, true), (1, 2.0));
        assert_eq!(notches(0.0, -30.0, true), (-2, -6.0));
        // A mouse wheel moves one per click, however hard it is spun.
        assert_eq!(notches(5.0, -8.5, false), (-1, 0.0));
        assert_eq!(notches(0.0, 0.0, false), (0, 0.0));
    }
}
