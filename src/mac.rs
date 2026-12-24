//! The few macOS calls with no light Rust wrapper: Accessibility, global hotkeys, audio output.

use crate::page::{self, Node};
use std::collections::VecDeque;
use std::ffi::{CString, c_void};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Ref = *const c_void;
type AxFn1 = unsafe extern "C" fn(Ref, Ref, *mut Ref) -> i32;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCopyAttributeValue(e: Ref, a: Ref, out: *mut Ref) -> i32;
    fn AXUIElementCopyMultipleAttributeValues(e: Ref, names: Ref, opt: u32, out: *mut Ref) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(e: Ref, a: Ref, p: Ref, out: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(e: Ref, a: Ref, v: Ref) -> i32;
    fn AXUIElementPerformAction(e: Ref, a: Ref) -> i32;
    fn AXUIElementSetMessagingTimeout(e: Ref, s: f32) -> i32;
    fn AXValueGetValue(v: Ref, kind: u32, out: *mut c_void) -> u8;
    fn AXValueGetTypeID() -> usize;
    fn AXValueCreate(kind: u32, v: *const c_void) -> Ref;
    fn AXIsProcessTrustedWithOptions(o: Ref) -> u8;
    fn AXTextMarkerRangeCopyStartMarker(r: Ref) -> Ref;
    fn AXTextMarkerRangeCopyEndMarker(r: Ref) -> Ref;
    fn AXTextMarkerRangeGetTypeID() -> usize;
    static kAXTrustedCheckOptionPrompt: Ref;
    fn CGEventCreateKeyboardEvent(src: Ref, key: u16, down: bool) -> Ref;
    fn CGEventSetFlags(e: Ref, flags: u64);
    fn CGEventPostToPid(pid: i32, e: Ref);
    fn CGEventCreateScrollWheelEvent2(src: Ref, unit: u32, wheels: u32, a: i32, b: i32, c: i32) -> Ref;
    fn CGEventSetLocation(e: Ref, p: Point);
    fn AXUIElementCreateSystemWide() -> Ref;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRetain(r: Ref) -> Ref;
    fn CFURLGetTypeID() -> usize;
    fn CFURLGetString(u: Ref) -> Ref;
    fn CFRelease(r: Ref);
    fn CFEqual(a: Ref, b: Ref) -> u8;
    fn CFGetTypeID(r: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFStringCreateWithBytes(a: Ref, b: *const u8, n: isize, enc: u32, ext: u8) -> Ref;
    fn CFStringGetLength(s: Ref) -> isize;
    fn CFStringGetCString(s: Ref, buf: *mut u8, n: isize, enc: u32) -> u8;
    fn CFArrayCreate(a: Ref, v: *const Ref, n: isize, cb: Ref) -> Ref;
    fn CFArrayGetCount(a: Ref) -> isize;
    fn CFArrayGetValueAtIndex(a: Ref, i: isize) -> Ref;
    fn CFDictionaryCreate(a: Ref, k: *const Ref, v: *const Ref, n: isize, kc: Ref, vc: Ref) -> Ref;
    static kCFTypeArrayCallBacks: c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: Ref;
    static kCFBooleanFalse: Ref;
}
const UTF8: u32 = 0x0800_0100;

/// An owned Core Foundation object.
pub struct Cf(Ref);
// Core Foundation reference counts are atomic, and Accessibility calls are messages to another
// process that any thread may send.
unsafe impl Send for Cf {}
unsafe impl Sync for Cf {}
impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
impl Clone for Cf {
    fn clone(&self) -> Self {
        Cf(unsafe { CFRetain(self.0) })
    }
}
impl PartialEq for Cf {
    fn eq(&self, o: &Self) -> bool {
        unsafe { CFEqual(self.0, o.0) != 0 }
    }
}

fn cfstr(s: &str) -> Cf {
    Cf(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) })
}

impl Rect {
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    pub fn holds(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.bottom()
    }
    /// The part of it inside `o`.
    pub fn within(&self, o: &Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let r = Rect { x, y, w: (self.x + self.w).min(o.x + o.w) - x, h: self.bottom().min(o.bottom()) - y };
        (r.w > 1.0 && r.h > 1.0).then_some(r)
    }
    pub fn join(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect { x, y, w: (self.x + self.w).max(o.x + o.w) - x, h: self.bottom().max(o.bottom()) - y }
    }
}

/// The part of `r` that a stretch of its text takes up, going by length alone.
pub fn slice(r: &Rect, from: f64, to: f64) -> Rect {
    Rect { y: r.y + r.h * from, h: (r.h * (to - from)).max(1.0), ..*r }
}

/// The box around several pieces of text. A long paragraph is measured by its ends and a few
/// between, since each takes a message to the other app.
pub fn around(els: &[Cf]) -> Option<Rect> {
    let step = els.len().div_ceil(6).max(1);
    els.iter().step_by(step).chain(els.last()).filter_map(Cf::frame).filter(|r| r.w > 0.0 && r.h > 0.0).reduce(|a, b| a.join(&b))
}

impl Cf {
    fn owned(r: Ref) -> Option<Cf> {
        (!r.is_null()).then_some(Cf(r))
    }
    fn is(&self, t: usize) -> bool {
        unsafe { CFGetTypeID(self.0) == t }
    }
    pub fn string(&self) -> Option<String> {
        unsafe {
            if !self.is(CFStringGetTypeID()) {
                return None;
            }
            let cap = CFStringGetLength(self.0) * 3 + 1;
            let mut buf = vec![0u8; cap as usize];
            if CFStringGetCString(self.0, buf.as_mut_ptr(), cap, UTF8) == 0 {
                return None;
            }
            buf.truncate(buf.iter().position(|b| *b == 0)?);
            String::from_utf8(buf).ok()
        }
    }
    fn list(&self) -> Vec<Cf> {
        unsafe {
            if !self.is(CFArrayGetTypeID()) {
                return vec![];
            }
            (0..CFArrayGetCount(self.0)).map(|i| Cf(CFRetain(CFArrayGetValueAtIndex(self.0, i)))).collect()
        }
    }
    fn array(items: &[&Cf]) -> Cf {
        let raw: Vec<Ref> = items.iter().map(|c| c.0).collect();
        Cf(unsafe { CFArrayCreate(std::ptr::null(), raw.as_ptr(), raw.len() as isize, &raw const kCFTypeArrayCallBacks) })
    }

    pub fn attr(&self, name: &str) -> Option<Cf> {
        let mut out = std::ptr::null();
        let f: AxFn1 = AXUIElementCopyAttributeValue;
        (unsafe { f(self.0, cfstr(name).0, &mut out) } == 0).then(|| Cf::owned(out)).flatten()
    }
    pub fn attr_str(&self, name: &str) -> Option<String> {
        self.attr(name)?.string()
    }
    fn ask(&self, name: &str, param: &Cf) -> Option<Cf> {
        let mut out = std::ptr::null();
        (unsafe { AXUIElementCopyParameterizedAttributeValue(self.0, cfstr(name).0, param.0, &mut out) } == 0)
            .then(|| Cf::owned(out))
            .flatten()
    }
    fn unpack<T: Default>(&self, kind: u32) -> Option<T> {
        let mut r = T::default();
        unsafe { self.is(AXValueGetTypeID()) && AXValueGetValue(self.0, kind, (&raw mut r).cast()) != 0 }.then_some(r)
    }
    /// Where it is on screen, measured from the top left.
    pub fn frame(&self) -> Option<Rect> {
        if let Some(r) = self.attr("AXFrame").and_then(|v| v.unpack::<Rect>(3)) {
            return Some(r);
        }
        let [x, y] = self.attr("AXPosition")?.unpack::<[f64; 2]>(1)?;
        let [w, h] = self.attr("AXSize")?.unpack::<[f64; 2]>(2)?;
        Some(Rect { x, y, w, h })
    }
    /// A range of characters as start and end, in UTF-16 units.
    fn range(&self, name: &str) -> Option<(usize, usize)> {
        let [at, n] = self.attr(name)?.unpack::<[isize; 2]>(4)?;
        Some((at.max(0) as usize, (at.max(0) + n.max(0)) as usize))
    }
    /// Where a stretch of a text view's characters is on screen, in UTF-16 units.
    pub fn bounds(&self, at: usize, n: usize) -> Option<Rect> {
        let r = [at as isize, n as isize];
        let r = Cf::owned(unsafe { AXValueCreate(4, r.as_ptr().cast()) })?;
        self.ask("AXBoundsForRange", &r)?.unpack::<Rect>(3).filter(|r| r.w > 0.0 && r.h > 0.0)
    }
    /// The scrolling box around this, when it is smaller than the page: one that sits within
    /// `view` while what it holds sticks out.
    pub fn pane(&self, view: &Rect) -> Option<Cf> {
        let mut e = self.attr("AXParent")?;
        for _ in 0..60 {
            if e.attr_str("AXRole").as_deref() == Some("AXWebArea") {
                return None;
            }
            if let Some(f) = e.frame().filter(|f| f.w > 100.0 && f.h > 100.0 && f.y >= view.y - 2.0 && f.bottom() <= view.bottom() + 2.0) {
                let kids = e.attr("AXChildren").map(|c| c.list()).unwrap_or_default();
                let out = |k: Option<&Cf>| k.and_then(Cf::frame).is_some_and(|k| k.h > 0.0 && (k.y < f.y - 4.0 || k.bottom() > f.bottom() + 4.0));
                if out(kids.first()) || out(kids.last()) {
                    return Some(e);
                }
            }
            e = e.attr("AXParent")?;
        }
        None
    }
    fn is_true(&self) -> bool {
        unsafe { CFEqual(self.0, kCFBooleanTrue) != 0 }
    }
    /// The page's address, without the place within it.
    pub fn url(&self) -> Option<String> {
        let u = self.attr("AXURL")?;
        if !u.is(unsafe { CFURLGetTypeID() }) {
            return None;
        }
        let s = Cf(unsafe { CFRetain(CFURLGetString(u.0)) }).string()?;
        Some(s.split('#').next().unwrap_or_default().to_string())
    }
    pub fn loading(&self) -> bool {
        self.attr("AXLoaded").is_some_and(|v| !v.is_true()) || self.attr("AXElementBusy").is_some_and(|v| v.is_true())
    }
    pub fn show(&self) {
        unsafe { AXUIElementPerformAction(self.0, cfstr("AXScrollToVisible").0) };
    }
}

/// Whether we may read other apps; asks the user when `prompt` is set.
pub fn trusted(prompt: bool) -> bool {
    unsafe {
        let v = if prompt { kCFBooleanTrue } else { kCFBooleanFalse };
        let o = Cf(CFDictionaryCreate(
            std::ptr::null(),
            &raw const kAXTrustedCheckOptionPrompt,
            &v,
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        ));
        AXIsProcessTrustedWithOptions(o.0) != 0
    }
}

#[derive(Clone)]
pub struct App {
    pub pid: i32,
    el: Cf,
    /// The attribute that switched on the app's page descriptions, if we did that.
    pub woke: std::cell::Cell<Option<&'static str>>,
}

/// Where in the page the user's selection starts: the piece of text and how far into it, or
/// failing that, its place on screen.
pub struct Mark {
    pub leaf: Option<(Cf, usize)>,
    pub rect: Option<Rect>,
    /// The selection itself, to ask where it is later.
    pub range: Cf,
}

/// An ordinary text view: what is selected, all of it, where the selection starts, and where the
/// part on screen does.
#[derive(Default)]
pub struct TextView {
    pub picked: Option<String>,
    pub all: Option<String>,
    pub at: usize,
    pub seen: Option<usize>,
    pub field: Option<Cf>,
    pub secret: bool,
}

/// Where the selection is on screen now.
pub fn range_frame(web: &Cf, range: &Cf) -> Option<Rect> {
    web.ask("AXBoundsForTextMarkerRange", range)?.unpack::<Rect>(3).filter(|r| r.w > 0.0 && r.h > 0.0)
}

impl App {
    pub fn new(pid: i32) -> App {
        let el = Cf(unsafe { AXUIElementCreateApplication(pid) });
        // Said of the whole system it covers every element, so one stuck app cannot stall us.
        unsafe { AXUIElementSetMessagingTimeout(Cf(AXUIElementCreateSystemWide()).0, 1.0) };
        App { pid, el, woke: Default::default() }
    }
    pub fn window(&self) -> Option<Cf> {
        self.el.attr("AXFocusedWindow").or_else(|| self.el.attr("AXMainWindow"))
    }

    /// The page on screen. Chromium builds its tree only once someone asks for it, so ask and wait.
    pub fn web_area(&self, browser: bool, cancelled: &dyn Fn() -> bool) -> Option<Cf> {
        if let Some(w) = self.focused_page().filter(has_content) {
            return Some(w);
        }
        let win = self.window()?;
        let existing = biggest_web_area(&win);
        if existing.as_ref().is_some_and(has_content) {
            return existing;
        }
        // Typing in a native document: there is no page to wait for.
        if self.focused().is_some_and(|f| f.attr_str("AXRole").as_deref() == Some("AXTextArea")) {
            return None;
        }
        // Electron takes the first name, browsers only the second. Never both: Chromium counts the
        // requests, and each one starts its wait again.
        let electron = self.el.attr("AXManualAccessibility");
        let chromium = browser || electron.is_some();
        // Native apps with no web view at all (Preview, Finder, Xcode, etc.) have nothing to wake.
        if !chromium && existing.is_none() {
            return None;
        }
        let name = if electron.is_some() { "AXManualAccessibility" } else { "AXEnhancedUserInterface" };
        // Check the attribute we are actually about to change, so we never disable one owned by VoiceOver.
        let current = electron.or_else(|| self.el.attr(name));
        let ours = current.as_ref().is_none_or(|v| !v.is_true());
        if ours {
            self.set(name, true);
        }
        // Chromium acts two seconds after being asked, and not at all if the request is withdrawn
        // before then. Other apps have no page, or have it sooner.
        let end = Instant::now() + Duration::from_millis(if chromium { 5000 } else { 1200 });
        let mut found = None;
        while found.is_none() && !cancelled() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
            found = biggest_web_area(&win).filter(has_content);
        }
        if found.is_some() && !cancelled() {
            // One more beat for the rest of the tree.
            std::thread::sleep(Duration::from_millis(250));
        }
        if ours {
            // Withdrawn, Chromium takes the page away again, so it stays on until `rest`.
            if found.is_some() && chromium && !cancelled() {
                self.woke.set(Some(name));
            } else {
                self.set(name, false);
            }
        }
        found
    }

    fn set(&self, name: &str, on: bool) {
        unsafe { AXUIElementSetAttributeValue(self.el.0, cfstr(name).0, if on { kCFBooleanTrue } else { kCFBooleanFalse }) };
    }

    fn focused(&self) -> Option<Cf> {
        self.el.attr("AXFocusedUIElement")
    }

    /// A page is there but has nothing in it yet.
    pub fn page_pending(&self) -> bool {
        self.window().and_then(|w| biggest_web_area(&w)).is_some_and(|w| !has_content(&w))
    }

    pub fn in_front(&self) -> bool {
        self.el.attr("AXFrontmost").is_none_or(|v| v.is_true())
    }

    /// Turns the scroll wheel over a point, by pixels; negative moves the page up.
    pub fn wheel(&self, x: f64, y: f64, by: f64) {
        if let Some(e) = Cf::owned(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), 0, 1, by as i32, 0, 0) }) {
            unsafe {
                CGEventSetLocation(e.0, Point { x, y });
                CGEventPostToPid(self.pid, e.0);
            }
        }
    }

    /// The page holding the keyboard focus: a short climb, where a search visits the whole window.
    pub fn focused_page(&self) -> Option<Cf> {
        let mut e = self.focused()?;
        let mut page = None;
        for _ in 0..200 {
            // Keep climbing: the first page met may be one embedded in another.
            if e.attr_str("AXRole").as_deref() == Some("AXWebArea") {
                page = Some(e.clone());
            }
            let Some(up) = e.attr("AXParent") else { break };
            e = up;
        }
        page
    }

}

static WOKEN: Mutex<Vec<(i32, &'static str)>> = Mutex::new(Vec::new());

/// Remembers an app we woke so it can be put back to rest when idle or when Murmur quits.
pub fn remember_woken(pid: i32, name: &'static str) {
    let mut w = WOKEN.lock().unwrap_or_else(|e| e.into_inner());
    if !w.iter().any(|&(p, _)| p == pid) {
        w.push((pid, name));
    }
}

/// Lets every woken app stop describing its pages.
pub fn rest_all() {
    let items: Vec<_> = std::mem::take(&mut *WOKEN.lock().unwrap_or_else(|e| e.into_inner()));
    for (pid, name) in items {
        App::new(pid).set(name, false);
    }
}

impl App {

    pub fn text_view(&self) -> TextView {
        let Some(f) = self.focused() else { return TextView::default() };
        if f.attr_str("AXSubrole").as_deref() == Some("AXSecureTextField") {
            return TextView { secret: true, ..Default::default() };
        }
        let picked = f.attr_str("AXSelectedText").filter(|s| !s.trim().is_empty());
        // A document, not the box someone is typing a search into.
        let page = f.attr_str("AXRole").as_deref() == Some("AXTextArea");
        let all = page.then(|| f.attr_str("AXValue")).flatten().filter(|s| !s.trim().is_empty());
        let byte = |t: &str, at: usize| {
            let mut n = 0;
            t.char_indices().find(|(_, c)| { let hit = n >= at; n += c.len_utf16(); hit }).map_or(t.len(), |(i, _)| i)
        };
        let t = all.as_deref().unwrap_or("");
        let at = f.range("AXSelectedTextRange").map_or(0, |r| byte(t, r.0));
        let seen = f.range("AXVisibleCharacterRange").filter(|r| r.1 > r.0).map(|r| byte(t, r.0));
        TextView { picked, all, at, seen, field: page.then_some(f), secret: false }
    }

    /// Cmd+C, sent to the app alone.
    pub fn send_copy(&self) {
        unsafe {
            for down in [true, false] {
                if let Some(e) = Cf::owned(CGEventCreateKeyboardEvent(std::ptr::null(), 8, down)) {
                    CGEventSetFlags(e.0, 1 << 20);
                    CGEventPostToPid(self.pid, e.0);
                }
            }
        }
    }
}

fn has_content(w: &Cf) -> bool {
    w.attr("AXChildren").is_some_and(|c| !c.list().is_empty())
}

fn biggest_web_area(win: &Cf) -> Option<Cf> {
    let mut level = vec![win.clone()];
    let mut best: Option<(f64, Cf)> = None;
    let mut seen = 0;
    while !level.is_empty() && seen < 3000 {
        let mut next = vec![];
        for e in level {
            seen += 1;
            if e.attr_str("AXRole").as_deref() == Some("AXWebArea") {
                let area = e.frame().map_or(0.0, |r| r.w * r.h);
                if best.as_ref().is_none_or(|b| area > b.0) {
                    best = Some((area, e));
                }
            } else if let Some(c) = e.attr("AXChildren") {
                next.extend(c.list());
            }
        }
        level = next;
    }
    best.map(|b| b.1)
}

pub fn selection(web: &Cf) -> Option<(String, Mark)> {
    let range = web.attr("AXSelectedTextMarkerRange")?;
    let text = web.ask("AXStringForTextMarkerRange", &range)?.string()?;
    if text.trim().is_empty() {
        return None;
    }
    // Chromium has no attribute for the ends of a range; these calls work everywhere. A selection
    // dragged backwards comes out backwards, so put it in order first.
    let ends = |r: &Cf| unsafe {
        if !r.is(AXTextMarkerRangeGetTypeID()) {
            return None;
        }
        Some((Cf::owned(AXTextMarkerRangeCopyStartMarker(r.0))?, Cf::owned(AXTextMarkerRangeCopyEndMarker(r.0))?))
    };
    let between = |a: &Cf, b: &Cf| web.ask("AXTextMarkerRangeForUnorderedTextMarkers", &Cf::array(&[a, b]));
    let range = ends(&range).and_then(|(a, b)| between(&a, &b)).unwrap_or(range);
    let leaf = (|| {
        let (start, _) = ends(&range)?;
        let leaf = web.ask("AXUIElementForTextMarker", &start)?;
        let before = (|| {
            let (first, _) = ends(&web.ask("AXTextMarkerRangeForUIElement", &leaf)?)?;
            Some(web.ask("AXStringForTextMarkerRange", &between(&first, &start)?)?.string()?.len())
        })();
        let offset = before.or_else(|| leaf.attr_str("AXValue")?.find(text.trim())).unwrap_or(0);
        Some((leaf, offset))
    })();
    let rect = range_frame(web, &range);
    Some((text, Mark { leaf, rect, range }))
}

/// Reads the page into memory, leaving out what is never the article.
pub fn snapshot(web: &Cf, cancelled: &dyn Fn() -> bool) -> Node<Cf> {
    let names: Vec<Cf> =
        ["AXRole", "AXSubrole", "AXValue", "AXDescription", "AXDOMClassList", "AXDOMIdentifier", "AXChildren", "AXPosition", "AXSize"].map(cfstr).into();
    let names = Cf::array(&names.iter().collect::<Vec<_>>());
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    read(web.clone(), &names, 0, &|| cancelled() || std::time::Instant::now() > end).unwrap_or(Node {
        role: String::new(),
        subrole: String::new(),
        class: String::new(),
        text: String::new(),
        el: None,
        rect: None,
        kids: vec![],
    })
}

fn read(e: Cf, names: &Cf, depth: usize, stop: &dyn Fn() -> bool) -> Option<Node<Cf>> {
    if depth > 120 || stop() {
        return None;
    }
    let mut out = std::ptr::null();
    if unsafe { AXUIElementCopyMultipleAttributeValues(e.0, names.0, 0, &mut out) } != 0 {
        return None;
    }
    let v = Cf::owned(out)?.list();
    let s = |i: usize| v.get(i).and_then(Cf::string).unwrap_or_default();
    let (role, subrole) = (s(0), s(1));
    if depth > 0 && page::skip(&role, &subrole) {
        return None;
    }
    let mut class: Vec<String> = v.get(4).map(|c| c.list().iter().filter_map(Cf::string).collect()).unwrap_or_default();
    class.push(s(5));
    let math = subrole == "AXDocumentMath" || role == "AXMath";
    let text = if role == "AXStaticText" { s(2) } else if math { s(3) } else { String::new() };
    let kids = if role == "AXStaticText" || math {
        vec![]
    } else {
        v.get(6).map(|c| c.list().into_iter().filter_map(|k| read(k, names, depth + 1, stop)).collect()).unwrap_or_default()
    };
    let rect = (|| {
        let ([x, y], [w, h]) = (v.get(7)?.unpack::<[f64; 2]>(1)?, v.get(8)?.unpack::<[f64; 2]>(2)?);
        Some(Rect { x, y, w, h })
    })();
    Some(Node { rect, role, subrole, class: class.join(" ").to_lowercase(), text, el: Some(e), kids })
}

// ---- Hotkeys ----

#[repr(C)]
#[derive(Clone, Copy)]
struct HotKeyId {
    sig: u32,
    id: u32,
}
#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> Ref;
    fn InstallEventHandler(t: Ref, f: extern "C" fn(Ref, Ref, *mut c_void) -> i32, n: usize, e: *const EventType, u: *mut c_void, out: *mut Ref) -> i32;
    fn RegisterEventHotKey(code: u32, mods: u32, id: HotKeyId, t: Ref, opt: u32, out: *mut Ref) -> i32;
    fn GetEventKind(e: Ref) -> u32;
}
const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
extern "C" fn on_hotkey(_: Ref, e: Ref, u: *mut c_void) -> i32 {
    unsafe {
        let f: fn(bool) = std::mem::transmute(u);
        f(GetEventKind(e) == 5);
    }
    0
}
/// Claims Option + `key` everywhere. `f` runs on the main thread, with true as it goes down and
/// false as it comes up.
pub fn hotkey(key: u32, f: fn(bool)) -> bool {
    let t = [EventType { class: code(b"keyb"), kind: 5 }, EventType { class: code(b"keyb"), kind: 6 }];
    let mut out = std::ptr::null();
    unsafe {
        InstallEventHandler(GetApplicationEventTarget(), on_hotkey, 2, t.as_ptr(), f as *mut c_void, std::ptr::null_mut());
        RegisterEventHotKey(key, 0x0800, HotKeyId { sig: code(b"mrmr"), id: 1 }, GetApplicationEventTarget(), 0, &mut out) == 0
    }
}

// ---- Main thread ----

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(q: Ref, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
}
/// Runs `f` on the main thread and waits for its result. Only for background threads.
pub fn on_main_sync<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    on_main(move || { let _ = tx.send(f()); });
    rx.recv().expect("main queue closed")
}

pub fn on_main(f: impl FnOnce() + Send + 'static) {
    extern "C" fn run(p: *mut c_void) {
        let f = unsafe { Box::from_raw(p as *mut Box<dyn FnOnce() + Send>) };
        f()
    }
    let b: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(b).cast(), run) }
}

// ---- Audio ----

#[repr(C)]
struct Format {
    rate: f64,
    id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}
#[repr(C)]
struct Buffer {
    cap: u32,
    data: *mut c_void,
    len: u32,
    // More fields follow; the system allocates these.
}
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(f: *const Format, cb: extern "C" fn(*mut c_void, Ref, *mut Buffer), u: *mut c_void, rl: Ref, mode: Ref, flags: u32, out: *mut Ref) -> i32;
    fn AudioQueueAllocateBuffer(q: Ref, n: u32, out: *mut *mut Buffer) -> i32;
    fn AudioQueueEnqueueBuffer(q: Ref, b: *mut Buffer, n: u32, d: Ref) -> i32;
    fn AudioQueueStart(q: Ref, t: Ref) -> i32;
    fn AudioQueuePause(q: Ref) -> i32;
    fn AudioQueueStop(q: Ref, now: u8) -> i32;
    fn AudioQueueDispose(q: Ref, now: u8) -> i32;
    fn AudioQueueGetProperty(q: Ref, id: u32, out: *mut c_void, n: *mut u32) -> i32;
    fn AudioQueueSetProperty(q: Ref, id: u32, d: *const c_void, n: u32) -> i32;
    fn AudioQueueSetParameter(q: Ref, id: u32, v: f32) -> i32;
}

/// Fixed buffer size: 0.25 s at 24 kHz, reused instead of freeing while the queue is running.
const CHUNK: usize = 6000;

#[derive(Default)]
struct QueueState {
    queued: VecDeque<(usize, usize)>,
    free: Vec<*mut Buffer>,
}
// AudioQueue buffers are owned by the queue and only moved under this lock.
unsafe impl Send for QueueState {}

type Queued = Mutex<QueueState>;

/// Plays mono samples and knows which sentence is being heard.
pub struct Player {
    q: Ref,
    queued: *mut Queued,
    rate: f32,
}

extern "C" fn played(u: *mut c_void, _q: Ref, b: *mut Buffer) {
    unsafe {
        let mut s = (*(u as *const Queued)).lock().unwrap();
        s.queued.pop_front();
        s.free.push(b);
    }
}

impl Player {
    pub fn new(rate: u32, speed: f32) -> Result<Player, String> {
        // Packed native floats.
        let f = Format { rate: rate as f64, id: code(b"lpcm"), flags: 1 | 8, bytes_per_packet: 4, frames_per_packet: 1, bytes_per_frame: 4, channels: 1, bits: 32, reserved: 0 };
        let queued = Box::into_raw(Box::new(Queued::default()));
        let mut q = std::ptr::null();
        unsafe {
            let e = AudioQueueNewOutput(&f, played, queued.cast(), std::ptr::null(), std::ptr::null(), 0, &mut q);
            if e != 0 {
                drop(Box::from_raw(queued));
                return Err(format!("audio output failed ({e})"));
            }
            // Speed without the chipmunk: stretch time, keep pitch.
            let (on, algo) = (1u32, code(b"tido"));
            AudioQueueSetProperty(q, code(b"q_tp"), (&raw const on).cast(), 4);
            AudioQueueSetProperty(q, code(b"qtpa"), (&raw const algo).cast(), 4);
        }
        let p = Player { q, queued, rate: rate as f32 };
        p.speed(speed);
        Ok(p)
    }
    fn state(&self) -> std::sync::MutexGuard<'_, QueueState> {
        unsafe { (*self.queued).lock().unwrap() }
    }
    pub fn push(&self, sentence: usize, pcm: &[f32]) {
        for chunk in pcm.chunks(CHUNK) {
            let n = (chunk.len() * 4) as u32;
            let mut b = self.state().free.pop().unwrap_or(std::ptr::null_mut());
            unsafe {
                if b.is_null() && AudioQueueAllocateBuffer(self.q, (CHUNK * 4) as u32, &mut b) != 0 {
                    return;
                }
                std::ptr::copy_nonoverlapping(chunk.as_ptr().cast::<u8>(), (*b).data.cast(), n as usize);
                (*b).len = n;
                self.state().queued.push_back((sentence, chunk.len()));
                if AudioQueueEnqueueBuffer(self.q, b, 0, std::ptr::null()) != 0 {
                    let mut s = self.state();
                    s.queued.pop_back();
                    s.free.push(b);
                }
            }
        }
    }
    /// Seconds of speech not yet heard (at 1x speed).
    pub fn left(&self) -> f32 {
        self.state().queued.iter().map(|b| b.1).sum::<usize>() as f32 / self.rate
    }
    pub fn sentence(&self) -> Option<usize> {
        self.state().queued.front().map(|b| b.0)
    }
    pub fn start(&self) -> bool {
        unsafe { AudioQueueStart(self.q, std::ptr::null()) == 0 }
    }
    pub fn pause(&self) {
        unsafe { AudioQueuePause(self.q) };
    }
    /// Lets whatever is still in the output pipeline finish playing.
    pub fn drain(&self) {
        unsafe { AudioQueueStop(self.q, 0) };
    }
    pub fn is_running(&self) -> bool {
        let (mut r, mut size) = (0u32, 4u32);
        unsafe { AudioQueueGetProperty(self.q, code(b"aqrn"), (&raw mut r).cast(), &raw mut size) == 0 && r != 0 }
    }
    pub fn speed(&self, s: f32) {
        unsafe { AudioQueueSetParameter(self.q, 2, s) };
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        // Returns once no callback can run, and frees every buffer the queue allocated.
        unsafe {
            AudioQueueDispose(self.q, 1);
            drop(Box::from_raw(self.queued));
        }
    }
}

unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *const c_void, goal: usize) -> usize;
}
/// Freed memory otherwise stays with the process.
pub fn give_back_memory() {
    unsafe { malloc_zone_pressure_relief(std::ptr::null(), 0) };
}

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_default() + "/Library/Application Support/Murmur"
}

unsafe extern "C" {
    fn setenv(k: *const i8, v: *const i8, over: i32) -> i32;
}
/// Only before any thread starts.
pub fn set_env(k: &str, v: &str) {
    let (k, v) = (CString::new(k).unwrap(), CString::new(v).unwrap());
    unsafe { setenv(k.as_ptr().cast(), v.as_ptr().cast(), 0) };
}