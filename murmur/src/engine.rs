//! The one background thread: reads the page, makes the speech a few seconds ahead, follows along.

use crate::mac::{self, App, Cf, Mark, Player, Rect};
use crate::page::{Block, Kind, Page};
use crate::text;
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSString, NSURL, ns_string};
use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, Session, SpeechOptions, SpeechStream, Synth};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

pub enum Cmd {
    /// The key was pressed with the app with this pid in front: read what it shows, or if that is
    /// being read already, pause or resume, or move to newly selected text. The second number is
    /// the press; a later one cancels the search for what to read.
    Read(i32, u32),
    /// Read this text, saying where it is from.
    Text(String, &'static str),
    Sentence(isize),
    Toggle,
    /// Play or pause, whichever it is now.
    Play(bool),
    Stop,
    Speed(f32),
    Voice(String),
    AutoNext(bool),
    Follow(bool),
}

pub enum Event {
    Looking,
    Line { text: String, from: &'static str, at: usize, of: usize },
    Playing(bool),
    /// Where the words are on screen, and in which app; none when they are out of sight.
    Spot(Option<(Rect, i32)>),
    Note(String),
    /// Read to the end.
    Done,
    Hide,
}

pub struct Settings {
    pub voice: String,
    pub speed: f32,
    pub auto_next: bool,
    pub follow: bool,
}

/// Where a sentence is, to mark it and scroll to it.
enum Spot {
    None,
    /// In this piece of the page, from and to these fractions of it.
    Piece(Cf, f64, f64),
    /// These fractions of the selection.
    Part(f64, f64),
    /// These characters of the text view: start and length.
    Chars(usize, usize),
}

struct Sentence {
    show: String,
    say: String,
    spot: Spot,
    /// Everything in its paragraph, to show where it is.
    around: Rc<[Cf]>,
    /// Silence after it, in seconds.
    rest: f32,
}

/// Speech made ahead of the listener. Enough to ride out a busy moment, little enough to waste.
const AHEAD: f32 = 8.0;
/// The model leaves memory after this long unused.
const UNLOAD: Duration = Duration::from_secs(120);

pub struct Voice {
    synth: Synth,
    session: Option<(String, Session)>,
}

/// Where pauses belong in `say`, and where they do not: at punctuation, and either side of a
/// number ("GPT 6 point 3"). Both as fractions of its length.
fn seams(say: &str) -> (Vec<f32>, Vec<f32>) {
    let (mut marks, mut joints) = (vec![], vec![]);
    let total = say.trim_end().len().max(1) as f32;
    let numeric = |w: &str| w == "point" || w.contains(|c: char| c.is_ascii_digit());
    let mut at = 0;
    let words: Vec<&str> = say.split(' ').collect();
    for pair in words.windows(2) {
        at += pair[0].len();
        if pair[0].ends_with(|c: char| c.is_ascii_punctuation() && c != '\'') {
            marks.push(at as f32 / total);
        } else if numeric(pair[0]) || numeric(pair[1]) {
            joints.push(at as f32 / total);
        }
        at += 1;
    }
    (marks, joints)
}

/// Closes gaps the voice left inside a name or number, whatever the name. Other pauses are the
/// sentence's own rhythm and stay.
fn close_gaps(pcm: &mut Vec<f32>, rate: u32, say: &str) {
    const KEEP: usize = 5;
    let (marks, joints) = seams(say);
    let win = rate as usize / 100;
    let level: Vec<f32> = pcm.chunks(win).map(|w| (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt()).collect();
    let floor = level.iter().fold(0f32, |a, b| a.max(*b)) * 0.05;
    let loud = |r: &f32| *r > floor;
    let (Some(a), Some(b)) = (level.iter().position(loud), level.iter().rposition(loud)) else { return };
    let near = |spots: &[f32], t: f32| spots.iter().map(|s| (s - t).abs()).fold(f32::MAX, f32::min);
    let mut cuts = vec![];
    let mut i = a;
    while i < b {
        let n = level[i..b].iter().take_while(|r| !loud(r)).count();
        // Under 80 ms is how a "p" or "t" sounds, not a pause.
        if n >= 8 {
            let t = (i + n / 2 - a) as f32 / (b - a) as f32;
            if near(&joints, t) < near(&marks, t) && near(&joints, t) < 0.12 {
                cuts.push((i + KEEP / 2 + 1) * win..(i + n - KEEP / 2) * win);
            }
        }
        i += n.max(1);
    }
    for c in cuts.into_iter().rev() {
        // Blend over 5 ms so the join does not click.
        let fade = (win / 2).min(c.len());
        for k in 0..fade {
            let x = k as f32 / fade as f32;
            pcm[c.start + k] = pcm[c.start + k] * (1.0 - x) + pcm[c.end - fade + k] * x;
        }
        pcm.drain(c.start + fade..c.end);
    }
}

impl Voice {
    pub fn load() -> Result<Voice, String> {
        let ck = Checkpoint::resolve(mac::home() + "/model", ResolveOptions { quant: Quant::Q80, weights: None })
            .map_err(|e| format!("Voice model missing, run ./install.sh ({e})"))?;
        let synth = ck
            .builder(Lang::En)
            .device(DeviceKind::Cpu)
            // One thread for all of it: slower than two, still far ahead of speech, and 100 MB lighter.
            .inline_decode(true)
            .build().map_err(|e| e.to_string())?;
        Ok(Voice { synth, session: None })
    }
    pub fn rate(&self) -> u32 {
        self.synth.sample_rate()
    }
    /// A whole sentence, as the app would play it.
    pub fn speak(&mut self, voice: &str, say: &str, seed: u64) -> Result<Vec<f32>, String> {
        let mut pcm = vec![];
        for c in self.stream(voice, say, seed)? {
            pcm.extend(c.map_err(|e| e.to_string())?);
        }
        close_gaps(&mut pcm, self.rate(), say);
        Ok(pcm)
    }
    pub fn stream(&mut self, voice: &str, say: &str, seed: u64) -> Result<SpeechStream, String> {
        if self.session.as_ref().is_none_or(|s| s.0 != voice) {
            self.session = None;
            let file = format!("{}/voices/{voice}.safetensors", mac::home());
            if !self.synth.voices().iter().any(|v| v == voice) {
                self.synth.add_voice_file(voice, file.as_ref()).map_err(|e| e.to_string())?;
            }
            let s = self.synth.session_default(&SpeechOptions::default().voice(voice)).map_err(|e| e.to_string())?;
            self.session = Some((voice.into(), s));
        }
        self.session.as_ref().unwrap().1.stream_seeded(say, seed).map_err(|e| e.to_string())
    }
}

/// Blocks to sentences, and the sentence `at` (block, byte) falls in.
fn sentences(blocks: Vec<Block<Cf>>, at: Option<(usize, usize)>) -> (Vec<Sentence>, usize) {
    let words = text::parse_words(&std::fs::read_to_string(mac::home() + "/words.txt").unwrap_or_default());
    let (mut out, mut first): (Vec<Sentence>, Option<usize>) = (vec![], None);
    for (bi, b) in blocks.iter().enumerate() {
        let ranges = text::split(&b.text);
        let last = ranges.len().saturating_sub(1);
        let around: Rc<[Cf]> = b.spans.iter().map(|s| s.1.clone()).collect();
        for (i, r) in ranges.into_iter().enumerate() {
            let say = text::speakable(&b.text[r.clone()], &words);
            if say.is_empty() {
                continue;
            }
            if first.is_none() && at.is_some_and(|(ab, ao)| bi > ab || (bi == ab && r.end > ao)) {
                first = Some(out.len());
            }
            let spot = b.spans.iter().rposition(|s| s.0 <= r.start).map_or(Spot::None, |k| {
                let (from, end) = (b.spans[k].0, b.spans.get(k + 1).map_or(b.text.len(), |s| s.0));
                let part = |at: usize| (at.min(end) - from) as f64 / (end - from).max(1) as f64;
                Spot::Piece(b.spans[k].1.clone(), part(r.start), part(r.end))
            });
            let rest = if b.kind == Kind::Heading { 0.55 } else if i == last { 0.4 } else { 0.12 };
            out.push(Sentence { show: b.text[r].to_string(), say, spot, around: around.clone(), rest });
        }
    }
    (out, first.unwrap_or(0))
}

fn plain(t: &str, at: usize) -> (Vec<Sentence>, usize) {
    // A blank line ends a paragraph; so does a line break after a full stop, or before a bullet.
    let mut blocks: Vec<Block<Cf>> = vec![];
    let (mut pos, mut open, mut start) = (0, false, None);
    for line in t.split_inclusive('\n') {
        let s = text::squash(line);
        let s = s.trim();
        let here = pos;
        pos += line.len();
        if s.is_empty() {
            open = false;
            continue;
        }
        let fresh = !open || s.starts_with(['-', '•', '*', '#']);
        let clean = s.trim_start_matches(['-', '•', '*', '#', '>', ' ']);
        if fresh {
            blocks.push(Block::plain(clean));
        } else if let Some(b) = blocks.last_mut() {
            // Undo a hyphen at a line end, as PDFs have.
            if b.text.ends_with('-') && clean.starts_with(char::is_lowercase) {
                b.text.pop();
            } else {
                b.text.push(' ');
            }
            b.text.push_str(clean);
        }
        if start.is_none() && pos > at {
            let b = blocks.last().unwrap();
            start = Some((blocks.len() - 1, (b.text.len() - clean.len().min(b.text.len()) + (at - here.min(at))).min(b.text.len().saturating_sub(1))));
        }
        open = !s.ends_with(['.', '!', '?', ':']);
    }
    sentences(blocks, start)
}

/// What would be spoken for `t`, with the silence after each piece.
pub fn script(t: &str) -> Vec<(String, f32)> {
    plain(t, 0).0.into_iter().map(|s| (s.say, s.rest)).collect()
}

fn one_word(s: &str) -> bool {
    s.split_whitespace().count() == 1
}

/// Whether the clipboard is marked as holding a password or other secret by a password manager.
pub fn pasteboard_concealed(pb: &NSPasteboard) -> bool {
    const SECRET: &[&str] = &["org.nspasteboard.ConcealedType", "com.agilebits.onepassword"];
    pb.types().is_some_and(|ts| ts.iter().any(|t| SECRET.contains(&t.to_string().as_str())))
}

/// The selection by way of the clipboard, which is put back as it was. All pasteboard access runs
/// on the main thread; refuses to touch a clipboard that holds a concealed password.
fn copied(app: &App, cancelled: &dyn Fn() -> bool) -> Result<Option<String>, String> {
    let saved = mac::on_main_sync(|| {
        let pb = NSPasteboard::generalPasteboard();
        if pasteboard_concealed(&pb) {
            return Err("Your clipboard holds a password, so Murmur won't use Copy here".to_string());
        }
        let items: Vec<Vec<(String, Vec<u8>)>> = pb
            .pasteboardItems()
            .map(|items| {
                items.iter().map(|it| {
                    it.types().iter().filter_map(|t| {
                        let d = it.dataForType(&t)?;
                        Some((t.to_string(), d.to_vec()))
                    }).collect()
                }).collect()
            })
            .unwrap_or_default();
        Ok((pb.changeCount(), items))
    })?;
    let (before, saved) = saved;
    app.send_copy();
    let mut changed = false;
    for _ in 0..20 {
        if cancelled() {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(25));
        if mac::on_main_sync(|| NSPasteboard::generalPasteboard().changeCount()) != before {
            changed = true;
            break;
        }
    }
    if !changed {
        return Ok(None);
    }
    let got = mac::on_main_sync(move || {
        let pb = NSPasteboard::generalPasteboard();
        let got = (!pasteboard_concealed(&pb))
            .then(|| pb.stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string()))
            .flatten();
        pb.clearContents();
        if !saved.is_empty() {
            let items: Vec<Retained<NSPasteboardItem>> = saved.into_iter().map(|entries| {
                let copy = NSPasteboardItem::new();
                for (t, bytes) in entries {
                    let data = NSData::with_bytes(&bytes);
                    copy.setData_forType(&data, &NSString::from_str(&t));
                }
                copy
            }).collect();
            let refs: Vec<_> = items.into_iter().map(objc2::runtime::ProtocolObject::from_retained).collect();
            pb.writeObjects(&NSArray::from_retained_slice(&refs));
        }
        got
    });
    Ok(got.filter(|s| !s.trim().is_empty()))
}

/// Where the text being read came from. Empty for the clipboard or a file.
#[derive(Default)]
struct Source {
    app: Option<App>,
    window: Option<Cf>,
    title: Option<String>,
    web: Option<Cf>,
    /// The page with the keyboard focus, to notice another tab taking its place.
    page: Option<Cf>,
    /// The scrolling part of the window.
    pane: Option<Cf>,
    /// The selection being read, in `web`.
    range: Option<Cf>,
    /// The text view being read.
    field: Option<Cf>,
    picked: Option<Picked>,
    /// What the bar calls it.
    from: &'static str,
}

/// What was selected, and where it starts, to tell a new selection from the old one.
struct Picked {
    text: String,
    leaf: Option<(Cf, usize)>,
}
impl Picked {
    fn new(text: &str, mark: Option<&Mark>) -> Picked {
        Picked { text: text.trim().into(), leaf: mark.and_then(|m| m.leaf.clone()) }
    }
    fn differs(&self, old: Option<&Picked>) -> bool {
        // The same word further down is a new selection.
        old.is_none_or(|o| o.text != self.text || matches!((&o.leaf, &self.leaf), (Some(a), Some(b)) if a != b))
    }
}

impl Source {
    fn new(app: &App) -> Source {
        let window = app.window();
        Source { app: Some(app.clone()), title: window.as_ref().and_then(|w| w.attr_str("AXTitle")), window, ..Default::default() }
    }

    /// The part of the screen the text shows through.
    fn view(&self) -> Option<Rect> {
        let mut v = self.window.as_ref()?.frame()?;
        // A scrolled page may report its full length, starting far above the window.
        for part in [&self.web, &self.pane].into_iter().flatten() {
            v = part.frame().and_then(|f| f.within(&v)).unwrap_or(v);
        }
        Some(v)
    }

    fn rect(&self, s: &Sentence) -> Option<Rect> {
        match &s.spot {
            Spot::None => None,
            Spot::Piece(el, from, to) => Some(mac::slice(&el.frame()?, *from, *to)),
            Spot::Part(from, to) => Some(mac::slice(&mac::range_frame(self.web.as_ref()?, self.range.as_ref()?)?, *from, *to)),
            Spot::Chars(at, n) => self.field.as_ref()?.bounds(*at, *n),
        }
    }

    /// Whether the same page is still up in its window.
    fn same_page(&self, app: &App) -> bool {
        match (app.focused_page(), &self.page) {
            (Some(now), Some(then)) => now == *then || (now.url().is_some() && now.url() == then.url()),
            // The focus is in the address bar, say. The window is named after its page.
            _ => self.web.is_none() || self.window.as_ref().and_then(|w| w.attr_str("AXTitle")) == self.title,
        }
    }

    /// Whether a key press in this app is about what is being read.
    fn is_here(&self, pid: i32, doc: &[Sentence]) -> bool {
        let Some(app) = &self.app else { return true };
        // An app may swap one page for another in place. Then nothing of the old one is left.
        let pieces: Vec<&Cf> = doc.iter().filter_map(|s| if let Spot::Piece(el, ..) = &s.spot { Some(el) } else { None }).collect();
        let step = pieces.len().div_ceil(8).max(1);
        app.pid == pid
            && app.window() == self.window
            && self.same_page(app)
            && (pieces.is_empty() || pieces.iter().step_by(step).any(|p| p.frame().is_some()))
    }

    /// What is selected now, if it can be seen. Never sends Cmd+C here, so pausing is instant.
    fn selected(&self, app: &App) -> Option<Picked> {
        let v = app.text_view();
        if v.secret {
            return None;
        }
        if let Some(web) = self.web.clone().or_else(|| app.focused_page()) {
            let (t, m) = visible_selection(app, &web, self.view())?;
            return Some(Picked::new(&t, Some(&m)));
        }
        v.picked.map(|t| Picked::new(&t, None))
    }
}

/// The selection, unless it is known to have scrolled out of sight or is a password.
fn visible_selection(app: &App, web: &Cf, view: Option<Rect>) -> Option<(String, Mark)> {
    let (t, m) = mac::selection(web)?;
    let hidden = matches!((m.rect, view), (Some(r), Some(v)) if r.within(&v).is_none());
    (!hidden && !app.text_view().secret).then_some((t, m))
}

/// Whether the app opens web pages, going by what macOS would offer for a link.
fn is_browser(pid: i32) -> bool {
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid).and_then(|a| a.bundleURL()).and_then(|u| u.path());
    let link = NSURL::URLWithString(ns_string!("https://example.com"));
    let (Some(app), Some(link)) = (app, link) else { return false };
    NSWorkspace::sharedWorkspace().URLsForApplicationsToOpenURL(&link).iter().any(|u| u.path().as_ref() == Some(&app))
}

/// Where each sentence is in the text it came from, as UTF-16 start and length. The text was only
/// tidied, so its words are still there in order.
fn locate(all: &str, doc: &mut [Sentence]) {
    let (mut byte, mut units) = (0, 0);
    for s in doc {
        let word = s.show.split_whitespace().next().unwrap_or("");
        let Some(at) = all[byte..].find(word) else { return };
        units += all[byte..byte + at].encode_utf16().count();
        let end = all.ceil_char_boundary((byte + at + s.show.trim().len()).min(all.len()));
        let n = all[byte + at..end].encode_utf16().count();
        s.spot = Spot::Chars(units, n);
        (byte, units) = (end, units + n);
    }
}

/// Marks each sentence's share of the selection it came from.
fn share(doc: &mut [Sentence]) {
    let total = doc.iter().map(|s| s.show.len()).sum::<usize>().max(1) as f64;
    let mut at = 0;
    for s in doc {
        let end = at + s.show.len();
        s.spot = Spot::Part(at as f64 / total, end as f64 / total);
        at = end;
    }
}

struct Found {
    doc: Vec<Sentence>,
    at: usize,
    src: Source,
}

const SELECT: &str = "Nothing to read here. Select some text first";

/// Decides what to read: visible selected text, or what is on screen. Never text out of sight.
fn find(app: &App, cancelled: &dyn Fn() -> bool) -> Result<Found, String> {
    if app.text_view().secret {
        return Err("Murmur doesn't read passwords".into());
    }
    let mut src = Source::new(app);
    let browser = is_browser(app.pid);
    src.web = app.web_area(browser, cancelled);
    src.page = app.focused_page();
    if let Some(web) = src.web.clone() {
        let picked = visible_selection(app, &web, src.view());
        src.picked = picked.as_ref().map(|(t, m)| Picked::new(t, Some(m)));
        if let Some((t, m)) = picked.as_ref().filter(|(t, _)| !one_word(t)) {
            let mut doc = plain(t, 0).0;
            if m.rect.is_some() {
                share(&mut doc);
                src.range = Some(m.range.clone());
            }
            src.from = "Selection";
            return found(doc, 0, src);
        }
        let page = Page::new(&mac::snapshot(&web, cancelled));
        let mut view = src.view();
        src.pane = view.and_then(|v| page.landmark(&v)?.pane(&v));
        if src.pane.is_some() {
            view = src.view();
        }
        // The word the user picked, by what it is or else by where it is.
        let at = picked.as_ref().and_then(|(word, m)| {
            page.blocks.iter().enumerate().find_map(|(i, b)| {
                if let Some((leaf, offset)) = &m.leaf {
                    if let Some(s) = b.spans.iter().find(|s| s.1 == *leaf) {
                        return Some((i, s.0 + offset));
                    }
                }
                let (r, at) = (m.rect?, b.text.find(word.trim())?);
                b.rect?.holds(r.x + r.w / 2.0, r.y + r.h / 2.0).then_some((i, at))
            })
        });
        if let (Some((word, _)), None) = (&picked, at) {
            // Selected in a part that is not read, such as a button. Say it and no more.
            src.from = "Selection";
            return found(plain(word, 0).0, 0, src);
        }
        if let Some((keep, (block, byte))) = view.and_then(|v| page.choose(&v, at, browser)) {
            let before = keep[..block].iter().filter(|k| **k).count();
            let blocks = page.blocks.into_iter().zip(keep).filter(|b| b.1).map(|b| b.0).collect();
            let (doc, i) = sentences(blocks, Some((before, byte)));
            if !doc.is_empty() {
                src.from = if at.is_some() { "From here" } else { "On screen" };
                return found(doc, i, src);
            }
        }
        if web.loading() {
            return Err("Page still loading. Try again in a moment".into());
        }
    } else if app.page_pending() {
        return Err("Page still loading. Try again in a moment".into());
    }
    if cancelled() {
        return Err(String::new());
    }
    let v = app.text_view();
    if v.secret {
        return Err("Murmur doesn't read passwords".into());
    }
    src.picked = v.picked.as_deref().map(|t| Picked::new(t, None));
    if src.web.is_none() {
        let word = v.picked.as_deref().is_some_and(one_word);
        // Without knowing what shows, a long text would start somewhere out of sight.
        let from = if word { Some(v.at) } else { v.seen.or_else(|| v.all.as_ref().filter(|t| t.len() < 3000).map(|_| 0)) };
        if let (Some(all), Some(from), true) = (&v.all, from, word || v.picked.is_none()) {
            let (mut doc, i) = plain(all, from);
            locate(all, &mut doc);
            src.pane = v.field.as_ref().and_then(|f| f.attr("AXParent")).filter(|p| p.attr_str("AXRole").as_deref() == Some("AXScrollArea"));
            src.field = v.field;
            src.from = if word { "From here" } else { "On screen" };
            return found(doc, i, src);
        }
    }
    src.from = "Selection";
    if let Some(t) = &v.picked {
        return found(plain(t, 0).0, 0, src);
    }
    let t = copied(app, cancelled)?.ok_or(SELECT)?;
    src.picked = Some(Picked::new(&t, None));
    found(plain(&t, 0).0, 0, src)
}

fn found(doc: Vec<Sentence>, at: usize, src: Source) -> Result<Found, String> {
    if doc.is_empty() { Err(SELECT.into()) } else { Ok(Found { doc, at, src }) }
}

/// How far a sentence at `r` should move up to be comfortable to read along with; none if it is
/// fine where it is.
fn off_by(r: &Rect, view: &Rect) -> Option<f64> {
    let fine = r.y >= view.y + view.h * 0.05 && r.y + r.h.min(view.h * 0.3) <= view.y + view.h * 0.8;
    (!fine).then(|| r.y - (view.y + view.h * 0.2))
}

/// Bringing a sentence into view: the app is asked first, then the scroll wheel is turned.
struct Aim {
    asked: bool,
    turns: u32,
    /// Where it was last time, to let a scroll finish and to notice when nothing moves.
    was: f64,
}

struct Engine<F: Fn(Event)> {
    set: Settings,
    ui: F,
    voice: Option<Voice>,
    doc: Vec<Sentence>,
    src: Source,
    /// The latest key press.
    press: Arc<AtomicU32>,
    placed: Instant,
    aim: Option<Aim>,
    /// The window's name when last looked at, and whether our page was the one showing.
    title: Option<String>,
    up: bool,
    quiet: Instant,
    /// The system's permission dialog was shown.
    asked: bool,
    /// Being heard, and since when.
    cur: usize,
    since: Instant,
    /// Being made.
    next: usize,
    stream: Option<SpeechStream>,
    batch: Vec<f32>,
    player: Option<Player>,
    started: bool,
    paused: bool,
    /// Paused at the end of a sentence, for the listener to ask for the next.
    waiting: bool,
    /// Waiting for the audio pipeline to finish playing the final buffered audio.
    draining: bool,
    shown: Option<usize>,
}

pub fn run(rx: Receiver<Cmd>, set: Settings, press: Arc<AtomicU32>, ui: impl Fn(Event)) {
    let mut e = Engine {
        set, ui, voice: None, doc: vec![], src: Source::default(), press, placed: Instant::now(), aim: None, title: None, up: true, quiet: Instant::now(), asked: false, cur: 0, since: Instant::now(), next: 0, stream: None,
        batch: vec![], player: None, started: false, paused: false, waiting: false, draining: false, shown: None,
    };
    loop {
        let cmd = if e.has_work() {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        } else {
            // Paused, the line still follows its paragraph for a while.
            let resting = !e.playing() && !e.doc.is_empty() && e.src.window.is_some() && e.quiet.elapsed() < UNLOAD;
            // Nothing left to play, follow, or unload: wait with zero wake-ups.
            if !e.playing() && !resting && e.voice.is_none() && e.player.is_none() {
                match rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => return,
                }
            } else {
                let wait = if e.playing() { Duration::from_millis(80) } else if resting { Duration::from_millis(300) } else { UNLOAD };
                match rx.recv_timeout(wait) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => {
                        if resting {
                            e.place();
                            if e.quiet.elapsed() >= UNLOAD {
                                (e.ui)(Event::Spot(None));
                                e.unload();
                            }
                        } else if !e.playing() {
                            e.unload();
                        }
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        };
        if let Some(c) = cmd {
            e.handle(c);
        } else if let Err(msg) = e.step() {
            e.stop();
            (e.ui)(Event::Note(msg));
        }
    }
}

impl<F: Fn(Event)> Engine<F> {
    fn playing(&self) -> bool {
        self.player.is_some() && !self.paused
    }
    fn has_work(&self) -> bool {
        self.playing()
            && !self.draining
            && self.next < self.doc.len()
            && (self.set.auto_next || self.next <= self.cur)
            && self.player.as_ref().is_some_and(|p| p.left() < AHEAD * self.set.speed)
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Read(pid, press) => {
                if self.doc.is_empty() {
                    return self.read(pid, press);
                }
                // Go quiet at once; finding out what the press was about can wait.
                let was_paused = self.paused;
                if !was_paused {
                    self.handle(Cmd::Toggle);
                }
                let fresh = mac::trusted(false) && objc2::rc::autoreleasepool(|_| {
                    let app = App::new(pid);
                    !self.src.is_here(pid, &self.doc) || self.src.selected(&app).is_some_and(|p| p.differs(self.src.picked.as_ref()))
                });
                if fresh {
                    self.read(pid, press);
                } else {
                    self.line();
                    if was_paused {
                        self.handle(Cmd::Toggle);
                    }
                }
            }
            Cmd::Play(on) => {
                if self.paused == on {
                    self.handle(Cmd::Toggle)
                }
            }
            Cmd::Text(t, from) => {
                let (doc, _) = plain(&t, 0);
                if doc.is_empty() {
                    (self.ui)(Event::Note("Nothing readable in that".into()));
                } else {
                    self.open(Found { doc, at: 0, src: Source { picked: Some(Picked::new(&t, None)), from, ..Default::default() } });
                }
            }
            Cmd::Stop => self.stop(),
            Cmd::Toggle if self.waiting => {
                self.jump(self.cur as isize + 1);
                self.aim_here()
            }
            Cmd::Toggle if !self.doc.is_empty() => {
                if self.paused && self.player.is_none() {
                    return self.jump(self.cur as isize);
                }
                self.paused = !self.paused;
                self.quiet = Instant::now();
                if let Some(p) = &self.player {
                    if self.paused {
                        p.pause()
                    } else if self.started && !p.start() {
                        return self.jump(self.cur as isize);
                    }
                }
                (self.ui)(Event::Playing(!self.paused));
            }
            Cmd::Sentence(d) if !self.doc.is_empty() => {
                // Back first returns to the start of this sentence, as a music player does.
                let d = if d < 0 && self.since.elapsed() > Duration::from_millis(1800) { 0 } else { d };
                self.jump(self.cur as isize + d);
                self.aim_here()
            }
            Cmd::Toggle | Cmd::Sentence(_) => {}
            Cmd::Speed(s) => {
                self.set.speed = s;
                if let Some(p) = &self.player {
                    p.speed(s)
                }
            }
            Cmd::Voice(v) => {
                self.set.voice = v;
                if self.doc.is_empty() {
                    self.handle(Cmd::Text(format!("Hi, I'm {}. This is how I'd sound reading to you.", self.set.voice), ""));
                } else {
                    self.jump(self.cur as isize)
                }
            }
            Cmd::AutoNext(v) => {
                self.set.auto_next = v;
                if v && self.waiting {
                    self.handle(Cmd::Toggle)
                }
            }
            Cmd::Follow(v) => self.set.follow = v,
        }
    }

    /// Finds what to read in the app in front, and starts.
    fn read(&mut self, pid: i32, press: u32) {
        self.clear();
        if !mac::trusted(false) {
            // macOS shows its own dialog; once per launch is plenty.
            mac::trusted(!std::mem::replace(&mut self.asked, true));
            return (self.ui)(Event::Note("Turn Murmur on in System Settings, Privacy & Security, Accessibility, then try again".into()));
        }
        (self.ui)(Event::Spot(None));
        (self.ui)(Event::Looking);
        let latest = self.press.clone();
        let cancelled = move || latest.load(Ordering::Relaxed) != press;
        let app = App::new(pid);
        let got = if cancelled() { Err(String::new()) } else { objc2::rc::autoreleasepool(|_| find(&app, &cancelled)) };
        if let Some(name) = app.woke.get() {
            mac::remember_woken(pid, name);
        }
        // Another press, or the user went elsewhere meanwhile: that page is no longer wanted.
        let left = |s: &Source| !app.in_front() || app.window() != s.window || matches!((app.focused_page(), &s.page), (Some(a), Some(b)) if a != *b);
        match got {
            _ if cancelled() => (self.ui)(Event::Hide),
            Ok(f) if left(&f.src) => (self.ui)(Event::Hide),
            Ok(f) => self.open(f),
            Err(m) => (self.ui)(Event::Note(m)),
        }
    }

    fn open(&mut self, f: Found) {
        self.title = f.src.title.clone();
        (self.doc, self.src, self.up, self.shown) = (f.doc, f.src, true, None);
        self.jump(f.at as isize);
    }

    fn jump(&mut self, to: isize) {
        self.stream = None;
        self.batch.clear();
        self.player = None;
        let to = to.max(0) as usize;
        if to >= self.doc.len() {
            return self.finish();
        }
        (self.cur, self.next, self.started, self.paused, self.waiting, self.draining) = (to, to, false, false, false, false);
        self.since = Instant::now();
        self.aim = None;
        self.shown = None;
        self.show();
        (self.ui)(Event::Playing(true));
        let speed = self.set.speed;
        let made = self.load().map(|v| v.rate()).and_then(|r| Player::new(r, speed));
        match made {
            Ok(p) => self.player = Some(p),
            Err(m) => {
                self.stop();
                (self.ui)(Event::Note(m))
            }
        }
    }

    fn load(&mut self) -> Result<&mut Voice, String> {
        if self.voice.is_none() {
            self.voice = Some(Voice::load()?);
        }
        Ok(self.voice.as_mut().unwrap())
    }

    fn clear(&mut self) {
        self.stream = None;
        self.player = None;
        self.batch.clear();
        self.doc.clear();
        self.src = Source::default();
        self.aim = None;
        self.paused = false;
        self.waiting = false;
        self.draining = false;
    }

    /// Drops the voice model and audio queue while idle or long-paused, resetting the sentence
    /// stream so a later resume starts cleanly without replaying or splicing partial audio.
    fn unload(&mut self) {
        self.stream = None;
        self.batch.clear();
        self.player = None;
        self.started = false;
        self.draining = false;
        self.next = self.cur;
        self.voice = None;
        mac::give_back_memory();
        if self.doc.is_empty() {
            mac::rest_all();
        }
    }

    fn stop(&mut self) {
        self.clear();
        (self.ui)(Event::Hide);
    }

    fn finish(&mut self) {
        self.clear();
        (self.ui)(Event::Done);
    }

    /// Makes a little more speech if there is room, and keeps the screen in step with the sound.
    fn step(&mut self) -> Result<(), String> {
        if !self.playing() {
            return Ok(());
        }
        if self.draining {
            if self.player.as_ref().is_none_or(|p| !p.is_running()) {
                self.finish();
            }
            return Ok(());
        }
        if self.has_work() {
            let i = self.next;
            if self.stream.is_none() {
                let (voice, say) = (self.set.voice.clone(), self.doc[i].say.clone());
                self.stream = Some(self.load()?.stream(&voice, &say, i as u64)?);
            }
            let rate = self.voice.as_ref().map_or(24000, |v| v.rate()) as f32;
            let chunk = self.stream.as_mut().unwrap().next();
            let done = chunk.is_none();
            // Numbers need the finished sentence to fix; anything else plays as it is made.
            let whole = !seams(&self.doc[i].say).1.is_empty();
            match chunk {
                Some(c) => self.batch.extend(c.map_err(|e| e.to_string())?),
                None => {
                    if whole {
                        close_gaps(&mut self.batch, rate as u32, &self.doc[i].say);
                    }
                    self.batch.extend(std::iter::repeat_n(0.0, (self.doc[i].rest * rate) as usize));
                    self.stream = None;
                    self.next += 1;
                }
            }
            if done || (!whole && self.batch.len() as f32 > 0.2 * rate) {
                let p = self.player.as_ref().unwrap();
                p.push(i, &self.batch);
                self.batch.clear();
                if !self.started {
                    self.started = true;
                    if !p.start() {
                        return Err("No audio output available".into());
                    }
                }
            }
        }
        if self.src.window.is_some() && self.placed.elapsed() > Duration::from_millis(200) {
            self.place();
        }
        match self.player.as_ref().and_then(|p| p.sentence()) {
            Some(s) if s != self.cur => {
                self.cur = s;
                self.since = Instant::now();
                self.show();
            }
            None if self.started && self.next >= self.doc.len() => {
                if let Some(p) = &self.player {
                    p.drain();
                    self.draining = true;
                } else {
                    self.finish();
                }
            }
            None if self.started && !self.set.auto_next && self.next > self.cur => {
                (self.paused, self.waiting, self.quiet) = (true, true, Instant::now());
                self.line();
                (self.ui)(Event::Playing(false));
            }
            _ => {}
        }
        Ok(())
    }

    fn line(&self) {
        let from = if self.waiting { "Press play for the next sentence" } else { self.src.from };
        (self.ui)(Event::Line { text: self.doc[self.cur].show.clone(), from, at: self.cur + 1, of: self.doc.len() });
    }

    fn show(&mut self) {
        self.line();
        // Follow along, unless the reader has scrolled off to look at something else.
        if let Some(prev) = self.shown.replace(self.cur) {
            let near = |s: &Source| Some(s.rect(&self.doc[prev])?.within(&s.view()?).is_some());
            if near(&self.src).unwrap_or(false) {
                self.aim_here();
            }
        }
        self.place();
    }

    fn aim_here(&mut self) {
        if self.set.follow && !self.doc.is_empty() {
            self.aim = Some(Aim { asked: false, turns: 0, was: f64::MAX });
        }
    }

    /// Whether what is being read is the page in front.
    fn in_sight(&mut self) -> bool {
        let Some(app) = self.src.app.clone() else { return false };
        if !app.in_front() || app.window() != self.src.window {
            return false;
        }
        // Another tab brings another title. Finding the page itself takes longer.
        let title = self.src.window.as_ref().and_then(|w| w.attr_str("AXTitle"));
        if title != self.title {
            self.up = self.src.same_page(&app);
            self.title = title;
        }
        self.up
    }

    /// Marks the paragraph on screen, wherever it has scrolled to, and scrolls if it should.
    fn place(&mut self) {
        self.placed = Instant::now();
        if self.src.app.is_none() || self.doc.is_empty() {
            return;
        }
        let view = if self.in_sight() { self.src.view() } else { None };
        let Some(v) = view else {
            self.aim = None;
            return (self.ui)(Event::Spot(None));
        };
        let s = &self.doc[self.cur];
        let here = self.src.rect(s);
        let whole = if s.around.is_empty() { here } else { mac::around(&s.around) };
        let pid = self.src.app.as_ref().map_or(0, |a| a.pid);
        (self.ui)(Event::Spot(whole.and_then(|r| r.within(&v)).map(|r| (r, pid))));
        self.aim = self.aim.take().and_then(|a| self.nudge(a, here?, &v));
    }

    /// One step towards having `r` in view. None once it is, or cannot be.
    fn nudge(&self, mut a: Aim, r: Rect, v: &Rect) -> Option<Aim> {
        let by = off_by(&r, v)?;
        let moved = (r.y - a.was).abs() > 2.0;
        a.was = r.y;
        if !a.asked {
            a.asked = true;
            if let (Spot::Piece(el, ..), None) = (&self.doc[self.cur].spot, r.within(v)) {
                el.show();
                return Some(a);
            }
        } else if moved && a.turns < 12 {
            // Still gliding.
            a.turns += 1;
            return Some(a);
        } else if a.turns >= 2 {
            return None;
        }
        a.turns += 1;
        self.src.app.as_ref()?.wheel(v.x + v.w / 2.0, v.y + v.h / 2.0, -by.clamp(-v.h, v.h));
        Some(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(ms: usize) -> Vec<f32> {
        (0..ms * 24).map(|i| (i as f32 * 0.05).sin() * 0.3).collect()
    }
    fn quiet(ms: usize) -> Vec<f32> {
        vec![0.0; ms * 24]
    }
    #[test]
    fn a_new_selection_is_told_from_the_old() {
        let p = |t: &str| Picked::new(t, None);
        assert!(p("one").differs(None));
        assert!(p("one").differs(Some(&p("two"))));
        assert!(!p("one ").differs(Some(&p("one"))));
    }
    #[test]
    fn finds_sentences_in_their_source() {
        let all = "Title 🎉\n\nFirst  one is here.\nIt goes on. Then  a last one.";
        let (mut doc, _) = plain(all, 0);
        locate(all, &mut doc);
        let units: Vec<u16> = all.encode_utf16().collect();
        for s in &doc {
            let Spot::Chars(at, n) = s.spot else { panic!("{} not found", s.show) };
            let got = String::from_utf16(&units[at..at + n]).unwrap();
            assert_eq!(got.split_whitespace().next(), s.show.split_whitespace().next());
        }
    }
    #[test]
    fn scrolls_only_when_needed() {
        let view = Rect { x: 0.0, y: 100.0, w: 800.0, h: 1000.0 };
        let at = |y: f64| Rect { x: 0.0, y, w: 500.0, h: 40.0 };
        assert_eq!(off_by(&at(400.0), &view), None);
        assert_eq!(off_by(&at(1080.0), &view), Some(780.0));
        assert_eq!(off_by(&at(-200.0), &view), Some(-500.0));
        // Taller than the window, and started: leave it.
        assert_eq!(off_by(&Rect { h: 3000.0, ..at(300.0) }, &view), None);
    }
    #[test]
    fn one_at_a_time_waits_then_goes_on() {
        // Silence, so nothing is heard. Without an audio device there is nothing to test.
        let Ok(p) = Player::new(24000, 1.0) else { return };
        let lines = std::cell::RefCell::new(vec![]);
        let (doc, _) = plain("One is here.\n\nTwo is here.", 0);
        assert_eq!(doc.len(), 2);
        p.push(0, &quiet(50));
        if !p.start() {
            return;
        }
        let mut e = Engine {
            set: Settings { voice: "Everly".into(), speed: 1.0, auto_next: false, follow: false },
            ui: |e| if let Event::Line { at, .. } = e { lines.borrow_mut().push(at) },
            voice: None, doc, src: Source::default(), press: Arc::default(), placed: Instant::now(), aim: None, title: None, up: true,
            quiet: Instant::now(), asked: false, cur: 0, since: Instant::now(), next: 1, stream: None, batch: vec![],
            player: Some(p), started: true, paused: false, waiting: false, draining: false, shown: None,
        };
        let end = Instant::now() + Duration::from_secs(5);
        while !e.waiting && Instant::now() < end {
            e.step().unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(e.waiting && e.paused);
        e.handle(Cmd::Toggle);
        assert!(!e.waiting);
        assert_eq!(*lines.borrow(), [1, 2]);
    }
    #[test]
    fn unload_while_paused_resets_cleanly() {
        let (doc, _) = plain("One is here.\n\nTwo is here.", 0);
        let mut e = Engine {
            set: Settings { voice: "Everly".into(), speed: 1.0, auto_next: true, follow: false },
            ui: |_| {},
            voice: None, doc, src: Source::default(), press: Arc::default(), placed: Instant::now(), aim: None, title: None, up: true,
            quiet: Instant::now(), asked: false, cur: 0, since: Instant::now(), next: 1, stream: None, batch: vec![0.1; 100],
            player: Player::new(24000, 1.0).ok(), started: true, paused: true, waiting: false, draining: false, shown: None,
        };
        e.unload();
        assert!(e.player.is_none() && e.batch.is_empty() && !e.started && e.next == e.cur);
    }
    #[test]
    fn empty_text_shows_note_not_done() {
        let notes = std::cell::RefCell::new(vec![]);
        let done = std::cell::Cell::new(false);
        let mut e = Engine {
            set: Settings { voice: "Everly".into(), speed: 1.0, auto_next: true, follow: false },
            ui: |ev| match ev {
                Event::Note(m) => notes.borrow_mut().push(m),
                Event::Done => done.set(true),
                _ => {}
            },
            voice: None, doc: vec![], src: Source::default(), press: Arc::default(), placed: Instant::now(), aim: None, title: None, up: true,
            quiet: Instant::now(), asked: false, cur: 0, since: Instant::now(), next: 0, stream: None, batch: vec![],
            player: None, started: false, paused: false, waiting: false, draining: false, shown: None,
        };
        e.handle(Cmd::Text("--- • 🎉".into(), "Clipboard"));
        assert!(!done.get() && notes.borrow().len() == 1);
    }
    #[test]
    fn finish_drains_audio_before_done() {
        let Ok(p) = Player::new(24000, 2.5) else { return };
        let done = std::cell::Cell::new(false);
        let (doc, _) = plain("One short sentence.", 0);
        p.push(0, &quiet(300));
        if !p.start() {
            return;
        }
        let mut e = Engine {
            set: Settings { voice: "Everly".into(), speed: 2.5, auto_next: true, follow: false },
            ui: |ev| if matches!(ev, Event::Done) { done.set(true) },
            voice: None, doc, src: Source::default(), press: Arc::default(), placed: Instant::now(), aim: None, title: None, up: true,
            quiet: Instant::now(), asked: false, cur: 0, since: Instant::now(), next: 1, stream: None, batch: vec![],
            player: Some(p), started: true, paused: false, waiting: false, draining: false, shown: None,
        };
        let mut saw_drain = false;
        let end = Instant::now() + Duration::from_secs(5);
        while !done.get() && Instant::now() < end {
            e.step().unwrap();
            saw_drain |= e.draining;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_drain && done.get());
    }
    #[test]
    fn only_gaps_in_names_close() {
        // "Worse, and GPT | 6 point 3 won it": a pause at the comma and one after GPT.
        let say = "It was worse, and also GPT 6 point 3 won it.";
        let mut pcm = [tone(800), quiet(200), tone(550), quiet(200), tone(1100)].concat();
        let before = pcm.len();
        close_gaps(&mut pcm, 24000, say);
        let cut = (before - pcm.len()) / 24;
        assert!((130..=170).contains(&cut), "{cut} ms");
        let mut prose = [tone(800), quiet(200), tone(800)].concat();
        let n = prose.len();
        close_gaps(&mut prose, 24000, "People often stop to think here");
        assert_eq!(prose.len(), n);
        close_gaps(&mut vec![], 24000, "3");
        close_gaps(&mut quiet(500), 24000, "3 4");
    }
}
