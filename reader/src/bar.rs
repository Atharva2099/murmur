//! The playback bar: a floating pill at the bottom of the window, a "Back to reading" button above
//! it, and room in it for a short message. It shows what it is told and sends back what was asked
//! for; it decides nothing. All of its looks are in the block below.

use crate::theme;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::RefCell;
use std::rc::Rc;

/// Everything about how it looks. Restyle here.
pub mod style {
    // Sizes are in points.
    /// Height of the pill.
    pub const HEIGHT: f64 = 46.0;
    /// Its corner radius; half the height makes a capsule.
    pub const RADIUS: f64 = 23.0;
    /// Gap between the pill and the bottom of the window.
    pub const BOTTOM: f64 = 16.0;
    /// Room inside each end of the pill.
    pub const PAD: f64 = 12.0;
    /// Gap between controls.
    pub const GAP: f64 = 6.0;
    /// Least gap between the pill and the window's sides; the position text is dropped to keep it.
    pub const SIDE: f64 = 10.0;
    /// Width and height of the back and next buttons.
    pub const BUTTON: f64 = 30.0;
    /// Width of the play button.
    pub const PLAY: f64 = 36.0;
    /// Widths of the speed and voice menus and of the position text.
    pub const SPEED: f64 = 66.0;
    pub const VOICE: f64 = 92.0;
    pub const TEXT: f64 = 140.0;
    /// Extra height of the pill while it shows a message, and its corner radius then.
    pub const NOTE: f64 = 36.0;
    pub const NOTE_RADIUS: f64 = 18.0;
    /// The "Back to reading" button: size, and gap above the pill.
    pub const FOLLOW: (f64, f64) = (140.0, 30.0);
    pub const LIFT: f64 = 8.0;

    // SF Symbols.
    pub const BACK: &str = "backward.fill";
    pub const NEXT: &str = "forward.fill";
    pub const PLAY_SYMBOL: &str = "play.fill";
    pub const PAUSE_SYMBOL: &str = "pause.fill";
    pub const FOLLOW_SYMBOL: &str = "arrow.down.to.line";
    pub const FOLLOW_TITLE: &str = "Back to reading";

    // Fonts.
    pub const SYMBOL_SIZE: f64 = 14.0;
    pub const PLAY_SIZE: f64 = 18.0;
    pub const TEXT_SIZE: f64 = 12.0;

    // Colours are theme.rs's.
    /// How much of the text background is washed over the blur, so the bar reads over any page.
    pub const WASH: f64 = 0.88;

    // Animation, in seconds. All skipped with Reduce Motion.
    pub const FADE: f64 = 0.18;
    /// The page scrolling to follow the reading.
    pub const SCROLL: f64 = 0.3;
}

pub fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// What to show.
#[derive(Clone, Default, PartialEq)]
pub struct State {
    pub shown: bool,
    pub playing: bool,
    pub text: String,
    pub speed: f32,
    pub voice: String,
    pub note: Option<String>,
    /// Offer "Back to reading".
    pub away: bool,
}

/// What was asked for.
pub enum Command {
    /// The pointer has come onto the play button.
    Over,
    Back,
    Toggle,
    Next,
    Speed(f32),
    Voice(String),
    Follow,
}

struct Choices {
    speeds: Vec<f32>,
    voices: Vec<String>,
    send: Box<dyn Fn(Command)>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Rc<Choices>]
    struct Actions;

    impl Actions {
        #[unsafe(method(back:))]
        fn back(&self, _sender: Option<&AnyObject>) {
            (self.ivars().send)(Command::Back);
        }
        #[unsafe(method(toggle:))]
        fn toggle(&self, _sender: Option<&AnyObject>) {
            (self.ivars().send)(Command::Toggle);
        }
        #[unsafe(method(next:))]
        fn next(&self, _sender: Option<&AnyObject>) {
            (self.ivars().send)(Command::Next);
        }
        // Only the play button is watched.
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) {
            (self.ivars().send)(Command::Over);
        }
        // AppKit sends this to whoever asked about entering, without first asking whether it can
        // be received.
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {}
        #[unsafe(method(follow:))]
        fn follow(&self, _sender: Option<&AnyObject>) {
            (self.ivars().send)(Command::Follow);
        }
        #[unsafe(method(speed:))]
        fn speed(&self, sender: &NSPopUpButton) {
            if let Some(&s) = usize::try_from(sender.indexOfSelectedItem()).ok().and_then(|i| self.ivars().speeds.get(i)) {
                (self.ivars().send)(Command::Speed(s));
            }
        }
        #[unsafe(method(voice:))]
        fn voice(&self, sender: &NSPopUpButton) {
            if let Some(v) = usize::try_from(sender.indexOfSelectedItem()).ok().and_then(|i| self.ivars().voices.get(i)) {
                (self.ivars().send)(Command::Voice(v.clone()));
            }
        }
    }
);

define_class!(
    // SAFETY: NSView allows subclasses, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = f64]
    /// A wash between the blur and the controls; solid with Reduce Transparency. Holds its radius.
    struct Backing;

    impl Backing {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let solid = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency();
            let colour = theme::dynamic(|p| p.raised, if solid { 1.0 } else { style::WASH });
            colour.setFill();
            let r = *self.ivars();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), r, r).fill();
            theme::outline(self, self.bounds(), r);
        }

        // A click between the controls stops here, not at the page.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _event: Option<&NSEvent>) -> Bool {
            Bool::YES
        }
    }
);

/// A pill of blurred glass with `content` on it.
pub struct Pill {
    pub outer: Retained<NSView>,
    content: Retained<Backing>,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

impl Pill {
    /// Liquid Glass, or a plain blur before macOS 26, as Murmur's dial does.
    pub fn new(mtm: MainThreadMarker, w: f64, h: f64, radius: f64) -> Pill {
        let frame = rect(0.0, 0.0, w, h);
        let content: Retained<Backing> = unsafe { msg_send![super(Backing::alloc(mtm).set_ivars(radius)), initWithFrame: frame] };
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
        content.setAutoresizingMask(fill);
        let outer = if AnyClass::get(c"NSGlassEffectView").is_some() {
            let g = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
            g.setCornerRadius(radius);
            g.setContentView(Some(&content));
            g.into_super()
        } else {
            let b = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
            b.setMaterial(NSVisualEffectMaterial::HUDWindow);
            b.setState(NSVisualEffectState::Active);
            b.setWantsLayer(true);
            let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*b, layer] };
            if let Some(l) = layer {
                unsafe {
                    let _: () = msg_send![&*l, setCornerRadius: radius];
                    let _: () = msg_send![&*l, setMasksToBounds: true];
                }
            }
            b.addSubview(&content);
            b.into_super()
        };
        // Stays centred at the bottom.
        outer.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMaxYMargin);
        outer.setHidden(true);
        Pill { outer, content }
    }

    /// Puts a view on it.
    pub fn add(&self, view: &NSView) {
        self.content.addSubview(view);
    }

    fn radius(&self, mtm: MainThreadMarker, radius: f64) {
        let _ = mtm;
        if let Some(g) = self.outer.downcast_ref::<NSGlassEffectView>() {
            g.setCornerRadius(radius);
        }
        self.content.setNeedsDisplay(true);
    }

    pub fn show(&self, on: bool) {
        if on != self.outer.isHidden() {
            return;
        }
        self.outer.setHidden(!on);
        if on && !reduce_motion() {
            self.outer.setAlphaValue(0.0);
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext().setDuration(style::FADE);
            let animator: Retained<NSView> = unsafe { msg_send![&*self.outer, animator] };
            animator.setAlphaValue(1.0);
            NSAnimationContext::endGrouping();
        }
    }
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(label)))
}

/// A tooltip, and the name VoiceOver reads.
fn describe(view: &NSView, label: &str) {
    let label = NSString::from_str(label);
    view.setToolTip(Some(&label));
    let _: () = unsafe { msg_send![view, setAccessibilityLabel: &*label] };
}

fn button(mtm: MainThreadMarker, actions: &Actions, action: Sel, name: &str, size: f64, label: &str) -> Retained<NSButton> {
    let b = unsafe { NSButton::buttonWithTitle_target_action(ns_string!(""), Some(actions), Some(action), mtm) };
    b.setBordered(false);
    b.setImage(symbol(name, label).as_deref());
    b.setImagePosition(NSCellImagePosition::ImageOnly);
    let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, unsafe { NSFontWeightMedium });
    b.setSymbolConfiguration(Some(&config));
    describe(&b, label);
    b
}

fn menu(mtm: MainThreadMarker, actions: &Actions, action: Sel, titles: &[String], label: &str) -> Retained<NSPopUpButton> {
    let m = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    m.setBordered(false);
    m.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(style::TEXT_SIZE, unsafe { NSFontWeightMedium })));
    for t in titles {
        m.addItemWithTitle(&NSString::from_str(t));
    }
    unsafe {
        m.setTarget(Some(actions));
        m.setAction(Some(action));
    }
    describe(&m, label);
    m
}

fn text(mtm: MainThreadMarker) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(ns_string!(""), mtm);
    t.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(style::TEXT_SIZE, unsafe { NSFontWeightRegular })));
    t.setAlignment(NSTextAlignment::Center);
    t
}

pub struct Bar {
    main: Pill,
    follow: Pill,
    back: Retained<NSButton>,
    play: Retained<NSButton>,
    next: Retained<NSButton>,
    speed: Retained<NSPopUpButton>,
    voice: Retained<NSPopUpButton>,
    position: Retained<NSTextField>,
    note: Retained<NSTextField>,
    choices: Rc<Choices>,
    /// What was last shown, and in how wide a window.
    last: RefCell<(State, f64)>,
    _actions: Retained<Actions>,
}

impl Bar {
    pub fn new(mtm: MainThreadMarker, parent: &NSView, speeds: &[f32], voices: &[String], send: Box<dyn Fn(Command)>) -> Bar {
        let choices = Rc::new(Choices { speeds: speeds.to_vec(), voices: voices.to_vec(), send });
        let actions: Retained<Actions> = unsafe { msg_send![super(Actions::alloc(mtm).set_ivars(choices.clone())), init] };
        let main = Pill::new(mtm, 100.0, style::HEIGHT, style::RADIUS);
        let back = button(mtm, &actions, sel!(back:), style::BACK, style::SYMBOL_SIZE, "Previous sentence");
        let play = button(mtm, &actions, sel!(toggle:), style::PLAY_SYMBOL, style::PLAY_SIZE, "Play");
        let next = button(mtm, &actions, sel!(next:), style::NEXT, style::SYMBOL_SIZE, "Next sentence");
        let titles: Vec<String> = speeds.iter().map(|s| format!("{s:.1}×")).collect();
        let speed = menu(mtm, &actions, sel!(speed:), &titles, "Speed");
        let voice = menu(mtm, &actions, sel!(voice:), voices, "Voice");
        let position = text(mtm);
        position.setTextColor(Some(&theme::quiet()));
        for b in [&back, &next] {
            b.setContentTintColor(Some(&theme::ink()));
        }
        // Only the symbol takes the button's colour: no circle round it. On light paper the
        // accent is too faint for it, and the light button's colour is the dark one anyway.
        play.setContentTintColor(Some(&theme::button()));
        let watch = NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInActiveApp | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, watch, Some(&actions), None) };
        play.addTrackingArea(&area);
        for m in [&speed, &voice] {
            m.setContentTintColor(Some(&theme::ink()));
        }
        let note = text(mtm);
        note.setMaximumNumberOfLines(2);
        note.setTextColor(Some(&theme::ink()));
        let cell: Option<Retained<AnyObject>> = unsafe { msg_send![&*note, cell] };
        if let Some(c) = cell {
            let _: () = unsafe { msg_send![&*c, setWraps: true] };
        }
        for v in [&**back as &NSView, &play, &next, &speed, &voice, &position, &note] {
            main.content.addSubview(v);
        }
        parent.addSubview(&main.outer);

        let (w, h) = style::FOLLOW;
        let follow = Pill::new(mtm, w, h, h / 2.0);
        let again = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(style::FOLLOW_TITLE), Some(&actions), Some(sel!(follow:)), mtm) };
        again.setBordered(false);
        again.setFont(Some(&NSFont::systemFontOfSize_weight(style::TEXT_SIZE, unsafe { NSFontWeightMedium })));
        again.setImage(symbol(style::FOLLOW_SYMBOL, style::FOLLOW_TITLE).as_deref());
        again.setImagePosition(NSCellImagePosition::ImageLeading);
        again.setImageHugsTitle(true);
        again.setContentTintColor(Some(&theme::ink()));
        again.setFrame(rect(0.0, 0.0, w, h));
        describe(&again, "Scroll back to the sentence being read");
        follow.content.addSubview(&again);
        parent.addSubview(&follow.outer);

        Bar { main, follow, back, play, next, speed, voice, position, note, choices, last: RefCell::default(), _actions: actions }
    }

    /// How much of the bottom of the window the bar covers.
    pub fn covers(&self) -> f64 {
        if self.main.outer.isHidden() { 0.0 } else { style::BOTTOM + self.main.outer.frame().size.height }
    }

    pub fn show(&self, state: State, window: f64) {
        if *self.last.borrow() == (state.clone(), window) {
            return;
        }
        let mtm = self.play.mtm();
        use style::*;
        let fixed = [(&**self.back as &NSView, BUTTON), (&**self.play, PLAY), (&**self.next, BUTTON), (&**self.speed, SPEED), (&**self.voice, VOICE)];
        let mut width = 2.0 * PAD + fixed.iter().map(|f| f.1 + GAP).sum::<f64>() - GAP;
        let room = width + GAP + TEXT <= window - 2.0 * SIDE;
        if room {
            width += GAP + TEXT;
        }
        let extra = if state.note.is_some() { NOTE } else { 0.0 };
        self.main.outer.setFrame(rect(((window - width) / 2.0).floor(), BOTTOM, width, HEIGHT + extra));
        self.main.content.setFrame(rect(0.0, 0.0, width, HEIGHT + extra));
        self.main.radius(mtm, if state.note.is_some() { NOTE_RADIUS } else { RADIUS });
        let mut x = PAD;
        for (view, w) in fixed {
            let h = BUTTON.min(HEIGHT);
            view.setFrame(rect(x, (HEIGHT - h) / 2.0, w, h));
            x += w + GAP;
        }
        self.position.setFrame(rect(x, (HEIGHT - 16.0) / 2.0, TEXT, 16.0));
        self.position.setHidden(!room);
        self.position.setStringValue(&NSString::from_str(&state.text));
        self.note.setFrame(rect(PAD, HEIGHT - 4.0, width - 2.0 * PAD, NOTE));
        self.note.setHidden(state.note.is_none());
        self.note.setStringValue(&NSString::from_str(state.note.as_deref().unwrap_or("")));

        let (name, label) = if state.playing { (PAUSE_SYMBOL, "Pause") } else { (PLAY_SYMBOL, "Play") };
        self.play.setImage(symbol(name, label).as_deref());
        describe(&self.play, label);
        // The nearest preset, should the remembered speed be none of them.
        let near = self.choices.speeds.iter().enumerate().min_by(|a, b| (a.1 - state.speed).abs().total_cmp(&(b.1 - state.speed).abs()));
        if let Some((i, _)) = near {
            self.speed.selectItemAtIndex(i as isize);
        }
        if let Some(i) = self.choices.voices.iter().position(|v| *v == state.voice) {
            self.voice.selectItemAtIndex(i as isize);
        }
        let (w, h) = FOLLOW;
        self.follow.outer.setFrame(rect(((window - w) / 2.0).floor(), BOTTOM + HEIGHT + extra + LIFT, w, h));
        self.main.show(state.shown);
        self.follow.show(state.shown && state.away);
        *self.last.borrow_mut() = (state, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::ClassType;

    #[test]
    fn what_watches_the_play_button_hears_the_pointer_come_and_go() {
        for told in [sel!(mouseEntered:), sel!(mouseExited:)] {
            assert!(Actions::class().instance_method(told).is_some(), "{told:?}");
        }
    }
}
