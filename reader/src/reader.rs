//! What is where in a document being read: the sentences, the one that is marked, what a click or
//! an arrow key means, and which page to copy next. No PDFKit and no window, so that it is all
//! tested on invented pages and the playback loop can use it as it is.

use crate::layout::{Anchor, Kind, Output, Page, Rect, Sentence};
use crate::library::Saved;
use crate::play::Line;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// Pages copied and laid out around the one being looked at, before the whole book is ready.
const BEHIND: usize = 6;
const AHEAD: usize = 10;
/// Pages at the cut ends of such a window that are not trusted: their sentences may be cut short
/// and their running headers not recognised.
const MARGIN: usize = 2;

/// A place in the text that stays put when the sentences are laid out again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pos {
    pub page: usize,
    pub at: usize,
}

/// The sentences of some or all of a document, in reading order.
pub struct Book {
    /// Shared, so that the sections can be worked out after the book has been handed over.
    pub sentences: Arc<Vec<Sentence>>,
    /// Pages too long to be read in full.
    cut: Vec<usize>,
    /// The sentences with an anchor on each page, in order.
    on_page: HashMap<usize, Vec<usize>>,
    /// Page numbers (from 1) these sentences can be trusted on.
    covered: Range<usize>,
}

impl Book {
    pub fn new(out: Output, covered: Range<usize>) -> Book {
        let mut on_page: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, s) in out.sentences.iter().enumerate() {
            for a in &s.anchors {
                let list = on_page.entry(a.page).or_default();
                if list.last() != Some(&i) {
                    list.push(i);
                }
            }
        }
        Book { sentences: Arc::new(out.sentences), cut: out.cut.iter().map(|c| c.0).collect(), on_page, covered }
    }

    /// What the window should say about a document it cannot read all of.
    pub fn notice(&self) -> Option<String> {
        if self.sentences.is_empty() {
            return Some("No text to read in this document: it may be a scan.".into());
        }
        let first = self.cut.first()?;
        let more = if self.cut.len() > 1 { format!(" and {} more", self.cut.len() - 1) } else { String::new() };
        Some(format!("Too long to read in full: page {first}{more}."))
    }

    /// The sentences as the playback loop wants them: those on pages that can be trusted.
    pub fn lines(&self) -> Vec<Line> {
        let trusted = self.sentences.iter().filter(|s| s.anchors.iter().any(|a| self.covered.contains(&a.page)));
        trusted.filter_map(|s| s.anchors.first().map(|a| Line { pos: Pos { page: a.page, at: a.start }, say: s.say.clone(), rest: s.rest })).collect()
    }

    /// The page number after the last one trusted.
    pub fn beyond(&self) -> usize {
        self.covered.end
    }

    /// Whether a page number's sentences can be trusted.
    pub fn covers(&self, page: usize) -> bool {
        self.covered.contains(&page)
    }

    /// The number of a sentence from 1, known only if the layout starts at the first page.
    pub fn number(&self, i: usize) -> Option<usize> {
        (self.covered.start <= 1).then_some(i + 1)
    }

    fn on(&self, page: usize) -> &[usize] {
        self.on_page.get(&page).map_or(&[], Vec::as_slice)
    }

    pub fn pos(&self, i: usize) -> Option<Pos> {
        let a = self.sentences.get(i)?.anchors.first()?;
        Some(Pos { page: a.page, at: a.start })
    }

    /// The sentence holding a place; if it is in none (dropped as a header, say), the next one to
    /// start on that page.
    pub fn find(&self, pos: Pos) -> Option<usize> {
        let anchors = |i: usize| self.sentences[i].anchors.iter().filter(move |a| a.page == pos.page);
        let holds = self.on(pos.page).iter().find(|&&i| anchors(i).any(|a| a.start <= pos.at && pos.at < a.end));
        holds.copied().or_else(|| {
            let after = self.on(pos.page).iter().filter_map(|&i| anchors(i).map(|a| a.start).filter(|&s| s >= pos.at).min().map(|s| (s, i)));
            after.min().map(|a| a.1)
        })
    }

    /// The sentence under a point of a page as displayed, or within half a line of it.
    pub fn hit(&self, page: &Page, x: f64, y: f64) -> Option<usize> {
        let mut best: Option<(f64, f64, usize)> = None;
        let look = Look::new(page);
        for &i in self.on(page.number) {
            let s = &self.sentences[i];
            for a in s.anchors.iter().filter(|a| a.page == page.number) {
                for whole in stretches(page, a.start, a.end, look.usual) {
                    let away = |r: &Rect| (r.x0 - x).max(x - r.x1).max(0.0).hypot((r.y0 - y).max(y - r.y1).max(0.0));
                    // Clipping only shrinks a bar, so one that is far off already needs none.
                    if away(&whole) > (whole.y1 - whole.y0).max(4.0) {
                        continue;
                    }
                    let r = if tall(s.kind) { whole } else { look.clip(whole) };
                    let far = away(&r);
                    // Line boxes overlap a little: the line whose middle is nearer wins.
                    let off = ((r.y0 + r.y1) / 2.0 - y).abs();
                    if far <= (r.y1 - r.y0).min(r.x1 - r.x0).max(4.0) * 0.5 && best.is_none_or(|b| (far, off) < (b.0, b.1)) {
                        best = Some((far, off, i));
                    }
                }
            }
        }
        best.map(|b| b.2)
    }

    /// The first sentence in reading order with a line inside the visible part of a page.
    pub fn first_visible<'a>(&self, seen: &[(usize, Rect)], page: impl Fn(usize) -> Option<&'a Page>) -> Option<usize> {
        let looks: RefCell<HashMap<usize, Look>> = RefCell::default();
        let shows = |i: usize| {
            self.sentences[i].anchors.iter().any(|a| {
                let Some(view) = seen.iter().find(|s| s.0 == a.page).map(|s| s.1) else { return false };
                let Some(p) = page(a.page) else { return false };
                let mut looks = looks.borrow_mut();
                let look = looks.entry(a.page).or_insert_with(|| Look::new(p));
                bars(p, a.start, a.end, self.sentences[i].kind, look).iter().any(|r| {
                    let (x, y) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                    (view.x0..=view.x1).contains(&x) && (view.y0..=view.y1).contains(&y)
                })
            })
        };
        let mut near: Vec<usize> = seen.iter().flat_map(|s| self.on(s.0)).copied().collect();
        near.sort_unstable();
        near.dedup();
        near.into_iter().find(|&i| shows(i))
    }
}

fn sound(b: &Rect) -> bool {
    [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) && b.x1 > b.x0 && b.y1 > b.y0
}

/// Steps one page's clipping may take. Real pages need a few thousand; past this, on a page made
/// to be slow, bars are left as tall as they are.
const STEPS: usize = 2_000_000;

/// What the bars of a page are measured against: made once a page, not once a sentence.
pub struct Look {
    /// The height of an ordinary line.
    usual: f64,
    /// The page's boxes, highest top first.
    tops: Vec<Rect>,
    steps: Cell<usize>,
}

impl Look {
    pub fn new(page: &Page) -> Look {
        let mut tops: Vec<Rect> = page.boxes_in(0..usize::MAX).filter(sound).collect();
        tops.sort_unstable_by(|a, b| b.y1.total_cmp(&a.y1));
        let mut all: Vec<f64> = tops.iter().map(|b| b.y1 - b.y0).collect();
        let mid = all.len() / 2;
        let usual = if all.is_empty() { 0.0 } else { *all.select_nth_unstable_by(mid, f64::total_cmp).1 };
        Look { usual, tops, steps: Cell::new(STEPS) }
    }

    /// Tall maths stretches every box of its line downwards, over the line below; this ends such a
    /// bar where the text below it begins. The tops stay put, so only the bottom moves.
    fn clip(&self, bar: Rect) -> Rect {
        // A tall narrow bar is text on its side, whose own letters are what lies below its top.
        if bar.y1 - bar.y0 <= self.usual * 1.25 || bar.x1 - bar.x0 <= bar.y1 - bar.y0 {
            return bar;
        }
        let from = self.tops.partition_point(|b| b.y1 > bar.y1 - self.usual * 0.6);
        for b in &self.tops[from..] {
            let left = self.steps.get();
            if left == 0 || b.y1 <= bar.y0 {
                break;
            }
            self.steps.set(left - 1);
            if b.x0 < bar.x1 && b.x1 > bar.x0 {
                return Rect { y0: b.y1, ..bar };
            }
        }
        bar
    }
}

/// Display equations and figures keep their full height.
fn tall(kind: Kind) -> bool {
    matches!(kind, Kind::Equation | Kind::Figure)
}

/// The boxes to tint for the characters `start..end` of a page: one for each stretch of a line.
pub fn bars(page: &Page, start: usize, end: usize, kind: Kind, look: &Look) -> Vec<Rect> {
    let mut out = stretches(page, start, end, look.usual);
    if !tall(kind) {
        out.iter_mut().for_each(|bar| *bar = look.clip(*bar));
    }
    out
}

/// The same before clipping.
fn stretches(page: &Page, start: usize, end: usize, usual: f64) -> Vec<Rect> {
    let mut out: Vec<Rect> = vec![];
    for b in page.boxes_in(start..end) {
        if !sound(&b) {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let (h, w) = ((b.y1 - b.y0).min(last.y1 - last.y0), b.x1 - b.x0);
            // Tall maths reaches down over the next line, so the tops have to agree as well.
            let same_top = (b.y1 - last.y1).abs() < h.max(usual) * 0.6;
            let level = same_top && b.y1.min(last.y1) - b.y0.max(last.y0) > h * 0.5 && b.x0 - last.x1 < h * 3.0 && b.x0 > last.x0 - h;
            // Sideways text: the same column, one character on from the last.
            let upright = (b.x0 - last.x0).abs() < 1.0 && (b.x1 - last.x1).abs() < 1.0 && (b.y0 - last.y1).max(last.y0 - b.y1) <= w;
            if level || upright {
                *last = Rect { x0: last.x0.min(b.x0), y0: last.y0.min(b.y0), x1: last.x1.max(b.x1), y1: last.y1.max(b.y1) };
                continue;
            }
        }
        out.push(b);
    }
    out
}

/// Whether a press only brought the window to the front. `since` is how long after the window
/// became key the button went down: negative if the window became key after it.
pub fn only_activates(key: bool, active: bool, since: f64) -> bool {
    !key || !active || since < 0.25
}

/// Which presses are which half of a double click, and what there is to undo. `T` is what was
/// going on before a click that changed something.
pub struct Clicks<T> {
    /// When the latest press seen was made.
    latest: f64,
    undo: Option<T>,
}

impl<T> Default for Clicks<T> {
    fn default() -> Self {
        Clicks { latest: f64::MIN, undo: None }
    }
}

#[derive(Debug, PartialEq)]
pub enum Press<T> {
    /// PDFKit handing the same presses round again: nothing to do with them.
    Again,
    /// A first press, whose release may mark something.
    First,
    /// A later press of a double click: put back what the first one changed, if it changed anything.
    Later(Option<T>),
}

impl<T> Clicks<T> {
    /// `count` and `time` are the event's own.
    pub fn press(&mut self, count: isize, time: f64) -> Press<T> {
        if time <= self.latest {
            return Press::Again;
        }
        self.latest = time;
        if count <= 1 {
            self.undo = None;
            Press::First
        } else {
            Press::Later(self.undo.take())
        }
    }

    /// A press somewhere else, or a move made some other way: there is nothing to put back.
    pub fn forget(&mut self) {
        self.undo = None;
    }

    /// The first press's release changed something.
    pub fn changed(&mut self, before: T) {
        self.undo = Some(before);
    }
}

/// What the playback loop has been asked for, ahead of its saying so: a key can follow a click
/// before any news is back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Intent {
    /// It has a sentence.
    pub placed: bool,
    pub playing: bool,
}

impl Intent {
    pub fn seek(&mut self, play: bool) {
        *self = Intent { placed: true, playing: play };
    }
    pub fn toggle(&mut self) {
        self.playing = !self.playing;
    }
    pub fn stop(&mut self) {
        *self = Intent::default();
    }
    /// News that is up to date.
    pub fn heard(&mut self, placed: bool, playing: bool) {
        *self = Intent { placed, playing };
    }
}

/// The page indices (from 0) to copy and lay out around the one at `focus`.
pub fn window(focus: usize, count: usize) -> Range<usize> {
    let focus = focus.min(count.saturating_sub(1));
    focus.saturating_sub(BEHIND)..(focus + AHEAD + 1).min(count)
}

/// The page numbers (from 1) that a layout of a window can be trusted on.
pub fn trusted(window: &Range<usize>, count: usize) -> Range<usize> {
    let lo = if window.start == 0 { 0 } else { window.start + MARGIN };
    let hi = if window.end >= count { count } else { window.end.saturating_sub(MARGIN) };
    lo + 1..hi + 1
}

/// The next page index to copy: the one looked at, then its window outwards with a lean forward,
/// then the rest of the book from there to the end and back to the start.
pub fn next_capture(have: &[bool], focus: usize) -> Option<usize> {
    let focus = focus.min(have.len().checked_sub(1)?);
    let near = window(focus, have.len());
    let away = |&i: &usize| if i >= focus { (i - focus) * 2 } else { (focus - i) * 3 };
    let close = near.filter(|&i| !have[i]).min_by_key(away);
    close.or_else(|| (focus..have.len()).chain((0..focus).rev()).find(|&i| !have[i]))
}

/// How far to scroll down (negative: up) to bring a sentence into view, given where its first
/// line's top and bottom are below the top of a view `height` tall. None if it is comfortably
/// visible already.
pub fn scroll(top: f64, bottom: f64, height: f64) -> Option<f64> {
    let comfortable = top >= height * 0.04 && bottom <= height * 0.85;
    (!comfortable).then_some(top - height * 0.25)
}

/// The boxes to tint for a mark, by page index. A figure's scattered labels get one box round all
/// of them on each page.
pub fn tint<'a>(mark: &Mark, page: impl Fn(usize) -> Option<&'a Page>) -> Vec<(usize, Rect)> {
    let mut out: Vec<(usize, Rect)> = vec![];
    for a in &mark.anchors {
        let Some(p) = page(a.page) else { continue };
        for r in bars(p, a.start, a.end, mark.kind, &Look::new(p)) {
            match out.iter_mut().find(|t| mark.kind == Kind::Figure && t.0 + 1 == a.page) {
                Some(t) => t.1 = Rect { x0: t.1.x0.min(r.x0), y0: t.1.y0.min(r.y0), x1: t.1.x1.max(r.x1), y1: t.1.y1.max(r.y1) },
                None => out.push((a.page - 1, r)),
            }
        }
    }
    out
}

/// Whether the window should go on following the reading after the user has scrolled. `top` and
/// `bottom` are of the marked line, below the top of a view `height` tall.
pub fn still_following(following: bool, top: f64, bottom: f64, height: f64) -> bool {
    following && bottom > 0.0 && top < height
}

/// What the bar says about where the reading is. `number` is from 1; `total` is known once the
/// whole document is laid out.
pub fn bar_text(preparing: bool, number: Option<usize>, total: Option<usize>, page: Option<usize>) -> String {
    match (preparing, number, total, page) {
        (true, ..) => "Preparing...".into(),
        (_, Some(n), Some(of), _) => format!("Sentence {n} of {of}"),
        (_, Some(n), None, _) => format!("Sentence {n}"),
        (_, None, _, Some(p)) => format!("Page {p}"),
        _ => String::new(),
    }
}

/// Slower and faster, as in Murmur.
pub const PRESETS: [f32; 9] = [0.6, 0.8, 1.0, 1.2, 1.4, 1.6, 1.8, 2.0, 2.5];

/// The preset after `speed`, or the one before; the end one if there is none.
pub fn preset(speed: f32, faster: bool) -> f32 {
    let next = if faster {
        PRESETS.iter().find(|&&p| p > speed + 0.01)
    } else {
        PRESETS.iter().rev().find(|&&p| p < speed - 0.01)
    };
    next.copied().unwrap_or(if faster { PRESETS[PRESETS.len() - 1] } else { PRESETS[0] })
}

/// Asked for before the pages for it were ready.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    Click { page: usize, x: f64, y: f64 },
    Step { forward: bool },
}

/// A saved place waiting for its page to be laid out, and what has been asked of it meanwhile.
/// Only a newly marked sentence takes its place: Esc, a click on nothing and arrows leave it.
#[derive(Clone, Debug, PartialEq)]
pub struct Restoring {
    pub saved: Saved,
    /// Read from it when it is there.
    pub plays: bool,
    /// Arrows pressed, to be taken from it in turn: true is forward.
    pub steps: Vec<bool>,
}

impl Restoring {
    pub fn new(saved: Saved) -> Restoring {
        Restoring { saved, plays: false, steps: vec![] }
    }
    pub fn space(&mut self) {
        self.plays = !self.plays;
    }
    pub fn arrow(&mut self, forward: bool) {
        self.steps.push(forward);
    }
    /// Esc, or leaving the book: nothing asked for is wanted now, but the place is.
    pub fn cancel(&mut self) {
        (self.plays, self.steps) = (false, vec![]);
    }
}

/// What may be written as the place. `marked` is the marked sentence, `had_mark` that something
/// has been marked since opening, `moved` that the user has scrolled since. A page alone is only
/// written for someone who has gone elsewhere and marked nothing.
pub fn place_to_keep(pending: bool, marked: Option<Saved>, had_mark: bool, moved: bool, other: impl FnOnce() -> Saved) -> Option<Saved> {
    match marked {
        _ if pending => None,
        Some(m) => Some(m),
        None if had_mark || !moved => None,
        None => Some(other()),
    }
}

/// The marked sentence: where it starts, and what to tint.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub pos: Pos,
    pub anchors: Vec<Anchor>,
    pub kind: Kind,
}

/// The reading state of one open document.
pub struct Reader {
    /// Tells this document's layouts from those of one opened before it.
    pub generation: u64,
    count: usize,
    pub book: Option<Book>,
    pub mark: Option<Mark>,
    pub wish: Option<Wish>,
    /// The page on screen that a first step is waiting for.
    first: Option<usize>,
}

impl Reader {
    pub fn new(generation: u64, count: usize) -> Reader {
        Reader { generation, count, book: None, mark: None, wish: None, first: None }
    }

    /// The whole document is laid out.
    pub fn full(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.covered == (1..self.count + 1))
    }

    /// Whether a page number's sentences are known.
    pub fn ready(&self, page: usize) -> bool {
        self.book.as_ref().is_some_and(|b| b.covered.contains(&page))
    }

    /// Takes a new layout, unless it is another document's or less than what is here. The mark is
    /// found again by its place, never by sentence number.
    pub fn accept(&mut self, generation: u64, book: Book) -> bool {
        if generation != self.generation || self.full() {
            return false;
        }
        if let Some(mark) = &mut self.mark {
            if let Some(i) = book.covered.contains(&mark.pos.page).then(|| book.find(mark.pos)).flatten() {
                (mark.anchors, mark.kind) = (book.sentences[i].anchors.clone(), book.sentences[i].kind);
            }
        }
        self.book = Some(book);
        true
    }

    pub fn select(&mut self, i: usize) -> bool {
        let Some(book) = &self.book else { return false };
        let Some(pos) = book.pos(i) else { return false };
        self.mark = Some(Mark { pos, anchors: book.sentences[i].anchors.clone(), kind: book.sentences[i].kind });
        true
    }

    pub fn clear(&mut self) {
        (self.mark, self.wish) = (None, None);
    }

    /// A click on a page. Returns the sentence it marked. A miss changes nothing but to forget
    /// what was asked before.
    pub fn click(&mut self, page: usize, data: Option<&Page>, x: f64, y: f64) -> Option<usize> {
        self.wish = None;
        let (Some(data), true) = (data, self.ready(page)) else {
            self.wish = Some(Wish::Click { page, x, y });
            return None;
        };
        let i = self.book.as_ref()?.hit(data, x, y)?;
        self.select(i).then_some(i)
    }

    /// An arrow key. With nothing marked, forward starts at the first sentence on screen.
    pub fn step<'a>(&mut self, forward: bool, seen: &[(usize, Rect)], page: impl Fn(usize) -> Option<&'a Page>) -> Option<usize> {
        (self.wish, self.first) = (None, None);
        let next = match (&self.mark, &self.book) {
            (None, _) if !forward => return None,
            (None, Some(book)) => {
                // Only the pages up to the first sentence on screen are needed: zoomed far out,
                // there can be more in view than a window covers.
                let known = seen.iter().take_while(|s| self.ready(s.0)).count();
                let found = book.first_visible(&seen[..known], page);
                if found.is_none() {
                    self.first = Some(seen.get(known)?.0);
                }
                found
            }
            (Some(mark), Some(book)) if self.ready(mark.pos.page) => {
                let at = book.find(mark.pos)?;
                let to = if forward { Some(at + 1).filter(|&i| i < book.sentences.len()) } else { at.checked_sub(1) };
                match to {
                    Some(i) if book.pos(i).is_some_and(|p| self.ready(p.page)) => Some(i),
                    None if self.full() => return None,
                    // The first or last trusted page may still be the document's.
                    None if forward && book.covered.end > self.count => return None,
                    None if !forward && book.covered.start <= 1 => return None,
                    _ => None,
                }
            }
            _ => None,
        };
        match next {
            Some(i) => self.select(i).then_some(i),
            None => {
                self.wish = Some(Wish::Step { forward });
                None
            }
        }
    }

    /// Does what was asked for earlier, if it can be done now.
    pub fn resolve<'a>(&mut self, seen: &[(usize, Rect)], page: impl Fn(usize) -> Option<&'a Page>) -> Option<usize> {
        match self.wish? {
            Wish::Click { page: n, x, y } if self.ready(n) => self.click(n, page(n), x, y),
            Wish::Click { .. } => None,
            Wish::Step { forward } => self.step(forward, seen, page),
        }
    }

    /// The page number to work around: what is being waited for, or else what is looked at.
    pub fn focus(&self, visible: usize) -> usize {
        match (self.wish, &self.mark) {
            (Some(Wish::Click { page, .. }), _) => page,
            (Some(Wish::Step { .. }), Some(mark)) => mark.pos.page,
            (Some(Wish::Step { .. }), None) => self.first.unwrap_or(visible),
            _ => visible,
        }
    }

    /// Whether a layout around this page number would add something.
    pub fn wants(&self, focus: usize) -> bool {
        // A step may go back a page.
        let back = matches!(self.wish, Some(Wish::Step { .. })) && !self.ready(focus.saturating_sub(1).max(1));
        !self.ready(focus) || !self.ready((focus + 1).min(self.count)) || back
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrunken_boxes_put_the_bars_where_they_were() {
        let mut p = Page { number: 1, width: 600.0, height: 10_000.0, text: vec![], boxes: vec![], dropped: 0, small: vec![] };
        // Fractions that `f32` cannot hold, far up a tall page: three lines, the middle one tall.
        for (line, tall) in [(0.0, 0.0), (1.0, 9.7), (2.0, 0.0)] {
            for k in 0..40 {
                let (x, top) = (71.3 + k as f64 * 5.4321, 9713.37 - line * 13.29);
                p.boxes.push(Rect { x0: x, y0: top - 11.11 - tall, x1: x + 5.4321, y1: top });
            }
        }
        let bars_of = |p: &Page| [(0, 120), (3, 77), (41, 500)].map(|(a, b)| bars(p, a, b, Kind::Body, &Look::new(p)));
        let was = bars_of(&p);
        p.shrink();
        assert!(p.boxes.is_empty() && p.small.len() == 120);
        for (a, b) in was.iter().zip(&bars_of(&p)) {
            assert!(!a.is_empty() && a.len() == b.len());
            for (a, b) in a.iter().zip(b) {
                assert!([a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.01), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn a_saved_place_keeps_through_keys_before_it_is_ready() {
        let saved = Saved { page: 4, at: 9, snippet: "words".into(), looked: false };
        let mut r = Restoring::new(saved.clone());
        r.space();
        r.arrow(true);
        r.arrow(false);
        assert_eq!((r.plays, &r.steps[..]), (true, &[true, false][..]));
        r.cancel();
        assert_eq!(r, Restoring::new(saved));
    }

    #[test]
    fn a_press_elsewhere_leaves_nothing_to_put_back() {
        let mut c: Clicks<u8> = Clicks::default();
        assert_eq!(c.press(1, 1.0), Press::First);
        c.changed(7);
        c.forget();
        assert_eq!(c.press(2, 2.0), Press::Later(None));
    }

    #[test]
    fn a_page_alone_is_written_only_for_one_who_has_moved() {
        let marked = Saved { page: 2, at: 5, snippet: "a".into(), looked: false };
        let page = || Saved { page: 7, at: 0, snippet: String::new(), looked: false };
        assert_eq!(place_to_keep(true, Some(marked.clone()), true, true, page), None);
        assert_eq!(place_to_keep(false, Some(marked.clone()), false, false, page), Some(marked));
        // Read, then cleared: what was saved stays.
        assert_eq!(place_to_keep(false, None, true, true, page), None);
        // Opened and closed without touching it.
        assert_eq!(place_to_keep(false, None, false, false, page), None);
        assert_eq!(place_to_keep(false, None, false, true, page), Some(Saved { page: 7, at: 0, snippet: String::new(), looked: false }));
    }

    /// A page from lines of (x, top, text): each letter 5 wide, lines 10 tall.
    fn page(number: usize, lines: &[(f64, f64, &str)]) -> Page {
        let mut p = Page { number, width: 600.0, height: 800.0, text: vec![], boxes: vec![], dropped: 0, small: vec![] };
        for &(x, top, text) in lines {
            for (i, c) in text.encode_utf16().enumerate() {
                p.text.push(c);
                let x0 = x + i as f64 * 5.0;
                p.boxes.push(if c == 32 { Rect::default() } else { Rect { x0, y0: top - 10.0, x1: x0 + 5.0, y1: top } });
            }
            p.text.push(10);
            p.boxes.push(Rect::default());
        }
        p
    }

    fn sentence(anchors: &[(usize, usize, usize)]) -> Sentence {
        let anchors = anchors.iter().map(|&(page, start, end)| Anchor { page, start, end }).collect();
        Sentence { show: String::new(), say: String::new(), kind: Kind::Body, rest: 0.0, anchors }
    }

    fn book(sentences: Vec<Sentence>, covered: Range<usize>) -> Book {
        Book::new(Output { sentences, ..Default::default() }, covered)
    }

    /// Two pages. Page 1: "One two. Three" / "four." ; page 2: "five. Six."
    /// Sentence 1 crosses from page 1 to page 2.
    fn pages() -> Vec<Page> {
        vec![page(1, &[(50.0, 700.0, "One two. Three"), (50.0, 688.0, "four")]), page(2, &[(50.0, 700.0, "five. Six.")])]
    }

    fn sentences() -> Vec<Sentence> {
        vec![sentence(&[(1, 0, 8)]), sentence(&[(1, 9, 19), (2, 0, 5)]), sentence(&[(2, 6, 10)])]
    }

    #[test]
    fn a_click_finds_the_sentence_across_lines_and_pages() {
        let (p, b) = (pages(), book(sentences(), 1..3));
        assert_eq!(b.hit(&p[0], 55.0, 695.0), Some(0));
        assert_eq!(b.hit(&p[0], 100.0, 695.0), Some(1));
        assert_eq!(b.hit(&p[0], 55.0, 683.0), Some(1));
        assert_eq!(b.hit(&p[1], 55.0, 695.0), Some(1));
        assert_eq!(b.hit(&p[1], 85.0, 695.0), Some(2));
        // Between words, and just off a line.
        assert_eq!(b.hit(&p[0], 67.0, 702.0), Some(0));
        // Margins and empty space.
        assert_eq!(b.hit(&p[0], 30.0, 695.0), None);
        assert_eq!(b.hit(&p[0], 55.0, 715.0), None);
        assert_eq!(b.hit(&p[0], 400.0, 400.0), None);
    }

    #[test]
    fn two_columns_and_a_gap_are_tinted_apart() {
        let p = page(1, &[(50.0, 700.0, "left one"), (320.0, 700.0, "right one")]);
        assert_eq!(bars(&p, 0, p.text.len(), Kind::Body, &Look::new(&p)).len(), 2);
        let b = book(vec![sentence(&[(1, 0, 8)]), sentence(&[(1, 9, 18)])], 1..2);
        assert_eq!((b.hit(&p, 60.0, 695.0), b.hit(&p, 330.0, 695.0), b.hit(&p, 200.0, 695.0)), (Some(0), Some(1), None));
        // Past the end, and nonsense boxes, are not a panic.
        assert!(bars(&p, 99, 500, Kind::Body, &Look::new(&p)).is_empty());
        let mut bad = page(1, &[(0.0, 10.0, "ab")]);
        bad.boxes[0].x0 = f64::NAN;
        bad.boxes[1].y1 = f64::INFINITY;
        assert!(bars(&bad, 0, 3, Kind::Body, &Look::new(&bad)).is_empty());
    }

    #[test]
    fn arrows_step_and_start_at_what_is_on_screen() {
        let p = pages();
        let look = |n: usize| p.get(n - 1);
        let mut r = Reader::new(1, 2);
        assert!(r.accept(1, book(sentences(), 1..3)));
        let seen = [(2, Rect { x0: 0.0, y0: 0.0, x1: 600.0, y1: 800.0 })];
        assert_eq!(r.step(false, &seen, look), None);
        // Sentence 1 ends on page 2, so it is the first one on screen.
        assert_eq!(r.step(true, &seen, look), Some(1));
        assert_eq!(r.step(true, &seen, look), Some(2));
        assert_eq!(r.step(true, &seen, look), None);
        assert_eq!(r.wish, None);
        assert_eq!(r.step(false, &seen, look), Some(1));
        r.clear();
        assert_eq!(r.mark, None);
    }

    #[test]
    fn the_mark_stays_with_its_text_when_the_layout_is_swapped() {
        let p = pages();
        let mut r = Reader::new(1, 30);
        assert!(r.accept(1, book(sentences(), 1..3)));
        assert_eq!(r.click(2, p.get(1), 85.0, 695.0), Some(2));
        // The full layout has one more sentence before it, so its number changes.
        let mut more = vec![sentence(&[(1, 0, 4)]), sentence(&[(1, 4, 8)])];
        more.extend(sentences().into_iter().skip(1));
        assert!(r.accept(1, book(more, 1..31)));
        let mark = r.mark.clone().unwrap();
        assert_eq!(mark.anchors, [Anchor { page: 2, start: 6, end: 10 }]);
        assert_eq!(r.book.as_ref().unwrap().find(mark.pos), Some(3));
        // Nothing replaces the full layout.
        assert!(!r.accept(1, book(sentences(), 1..3)));
    }

    #[test]
    fn layouts_of_another_document_are_dropped() {
        let mut r = Reader::new(2, 30);
        assert!(!r.accept(1, book(sentences(), 1..31)));
        assert!(r.book.is_none());
    }

    #[test]
    fn a_click_before_the_page_is_ready_takes_effect_when_it_is() {
        let p = pages();
        let look = |n: usize| p.get(n - 1);
        let mut r = Reader::new(1, 30);
        assert_eq!(r.click(2, None, 85.0, 695.0), None);
        assert_eq!(r.focus(1), 2);
        assert!(r.wants(2));
        assert!(r.accept(1, book(sentences(), 1..3)));
        assert_eq!(r.resolve(&[], look), Some(2));
        assert_eq!((r.wish, r.focus(1)), (None, 1));
        // A later click replaces the one waiting.
        r.click(20, None, 1.0, 1.0);
        assert_eq!(r.click(2, p.get(1), 55.0, 695.0), Some(1));
        assert_eq!(r.wish, None);
    }

    #[test]
    fn a_step_past_the_trusted_pages_waits() {
        let p = pages();
        let look = |n: usize| p.get(n - 1);
        let mut r = Reader::new(1, 30);
        r.accept(1, book(sentences(), 1..3));
        r.select(2);
        assert_eq!(r.step(true, &[], look), None);
        assert_eq!((r.wish, r.focus(9)), (Some(Wish::Step { forward: true }), 2));
        let mut more = sentences();
        more.push(sentence(&[(3, 0, 4)]));
        r.accept(1, book(more, 1..31));
        assert_eq!(r.resolve(&[], look), Some(3));
    }

    #[test]
    fn pages_are_copied_from_where_the_reader_is() {
        let mut have = vec![false; 100];
        let mut order = vec![];
        for _ in 0..20 {
            let i = next_capture(&have, 40).unwrap();
            have[i] = true;
            order.push(i);
        }
        assert_eq!(&order[..4], [40, 41, 39, 42]);
        let w = window(40, 100);
        assert!(w.clone().all(|i| have[i]), "{order:?}");
        // Then forward; a jump moves the work there.
        assert_eq!(order[17..], [51, 52, 53]);
        assert_eq!(next_capture(&have, 90), Some(90));
        have.iter_mut().skip(1).for_each(|h| *h = true);
        assert_eq!(next_capture(&have, 90), Some(0));
        have[0] = true;
        assert_eq!(next_capture(&have, 90), None);
        assert_eq!(next_capture(&[], 0), None);
        assert_eq!((window(0, 5), trusted(&(0..5), 5), trusted(&w, 100)), (0..5, 1..6, 37..50));
        assert_eq!(window(9, 0), 0..0);
    }

    #[test]
    fn scrolling_only_when_needed() {
        assert_eq!(scroll(200.0, 212.0, 800.0), None);
        assert_eq!(scroll(760.0, 772.0, 800.0), Some(560.0));
        assert_eq!(scroll(-100.0, -88.0, 800.0), Some(-300.0));
    }

    /// A 300-page book with one sentence, "abc.", on each page.
    fn long() -> Vec<Page> {
        (1..=300).map(|n| page(n, &[(50.0, 700.0, "abc.")])).collect()
    }

    /// The sentences a layout of these page numbers would be trusted on, and some beyond.
    fn around(index: usize) -> Book {
        let w = window(index, 300);
        book(w.clone().map(|i| sentence(&[(i + 1, 0, 4)])).collect(), trusted(&w, 300))
    }

    fn whole(page: usize) -> (usize, Rect) {
        (page, Rect { x0: 0.0, y0: 0.0, x1: 600.0, y1: 800.0 })
    }

    #[test]
    fn a_step_back_from_the_first_trusted_page_gets_a_new_window() {
        let p = long();
        let look = |n: usize| p.get(n - 1);
        let first = trusted(&window(99, 300), 300).start;
        let mut r = Reader::new(1, 300);
        r.accept(1, around(99));
        let i = r.book.as_ref().unwrap().find(Pos { page: first, at: 0 }).unwrap();
        r.select(i);
        assert_eq!(r.step(false, &[], look), None);
        let focus = r.focus(100);
        assert!(r.wants(focus), "no layout is asked for");
        r.accept(1, around(focus - 1));
        let got = r.resolve(&[], look).unwrap();
        assert_eq!(r.book.as_ref().unwrap().pos(got).unwrap().page, first - 1);
    }

    #[test]
    fn a_first_step_with_an_untrusted_page_partly_in_view_gets_a_new_window() {
        let p = long();
        let look = |n: usize| p.get(n - 1);
        let first = trusted(&window(99, 300), 300).start;
        let mut r = Reader::new(1, 300);
        r.accept(1, around(99));
        let seen = [whole(first - 1), whole(first)];
        assert_eq!(r.step(true, &seen, look), None);
        let focus = r.focus(first);
        assert!(r.wants(focus), "no layout is asked for");
        r.accept(1, around(focus - 1));
        let got = r.resolve(&seen, look).unwrap();
        assert_eq!(r.book.as_ref().unwrap().pos(got).unwrap().page, first - 1);
    }

    #[test]
    fn zoomed_far_out_only_the_pages_up_to_the_first_sentence_matter() {
        let p = long();
        let look = |n: usize| p.get(n - 1);
        let first = trusted(&window(99, 300), 300).start;
        let mut r = Reader::new(1, 300);
        r.accept(1, around(99));
        let seen: Vec<_> = (first..first + 40).map(whole).collect();
        let got = r.step(true, &seen, look).expect("waits for pages it does not need");
        assert_eq!(r.book.as_ref().unwrap().pos(got).unwrap().page, first);
    }

    #[test]
    fn a_line_with_tall_maths_does_not_spill_onto_the_next() {
        let mut p = page(1, &[(50.0, 700.0, "tall one."), (50.0, 686.0, "next one."), (50.0, 672.0, "last one.")]);
        p.boxes[..9].iter_mut().filter(|b| b.x1 > b.x0).for_each(|b| b.y0 = 680.0);
        assert_eq!(Look::new(&p).usual, 10.0);
        assert_eq!(bars(&p, 0, 9, Kind::Body, &Look::new(&p))[0].y0, 686.0);
        // A display equation stays whole, and so does large type with nothing under it.
        assert_eq!(bars(&p, 0, 9, Kind::Equation, &Look::new(&p))[0].y0, 680.0);
        p.boxes[20..29].iter_mut().filter(|b| b.x1 > b.x0).for_each(|b| b.y0 = 640.0);
        assert_eq!(bars(&p, 20, 29, Kind::Heading, &Look::new(&p))[0].y0, 640.0);
        // Where the tall boxes overlapped, a click means the line that is really there.
        let b = book(vec![sentence(&[(1, 0, 9)]), sentence(&[(1, 10, 19)])], 1..2);
        assert_eq!((b.hit(&p, 60.0, 683.0), b.hit(&p, 60.0, 695.0)), (Some(1), Some(0)));
    }

    #[test]
    fn a_tall_line_does_not_swallow_the_next_line_of_its_sentence() {
        let mut p = page(1, &[(50.0, 700.0, "tall maths here"), (50.0, 688.0, "and the rest."), (50.0, 660.0, "ordinary lines below it")]);
        p.boxes[..15].iter_mut().filter(|b| b.x1 > b.x0).for_each(|b| b.y0 = 676.0);
        let got = bars(&p, 0, 29, Kind::Body, &Look::new(&p));
        assert_eq!(got.iter().map(|r| (r.y0, r.y1)).collect::<Vec<_>>(), [(688.0, 700.0), (678.0, 688.0)]);
    }

    #[test]
    fn a_page_made_to_be_slow_is_not() {
        let mut p = page(1, &[]);
        let mut add = |x: f64, y: f64, w: f64, h: f64| {
            p.text.push(97);
            p.boxes.push(Rect { x0: x, y0: y, x1: x + w, y1: y + h });
        };
        (0..104_000).for_each(|i| add((i % 600) as f64, (i / 600) as f64, 1.0, 2.0));
        (0..96_000i64).for_each(|i| add((i / 3 * 104_729 % 580 + i % 3 * 2) as f64, (i / 3 * 7919 % 790) as f64, 2.0, 3.0));
        let n = p.text.len();
        let b = book(vec![sentence(&[(1, 0, n)])], 1..2);
        let start = std::time::Instant::now();
        b.hit(&p, 300.0, 400.0);
        b.first_visible(&[(1, Rect { x0: 0.0, y0: 795.0, x1: 600.0, y1: 800.0 })], |_| Some(&p));
        bars(&p, 0, n, Kind::Body, &Look::new(&p));
        // Unoptimised test builds are many times slower than the app.
        assert!(start.elapsed().as_secs_f64() < if cfg!(debug_assertions) { 5.0 } else { 0.3 }, "{:?}", start.elapsed());
    }

    #[test]
    fn the_press_that_brings_the_window_forward_marks_nothing() {
        assert!(only_activates(false, true, 9.0));
        assert!(only_activates(true, false, 9.0));
        assert!(only_activates(true, true, -0.01));
        assert!(only_activates(true, true, 0.1));
        assert!(!only_activates(true, true, 9.0));
    }

    #[test]
    fn a_figure_is_tinted_as_one_box_a_page() {
        let p = page(1, &[(50.0, 700.0, "up"), (300.0, 500.0, "low")]);
        let mut mark = Mark { pos: Pos { page: 1, at: 0 }, anchors: vec![Anchor { page: 1, start: 0, end: p.text.len() }], kind: Kind::Figure };
        assert_eq!(tint(&mark, |_| Some(&p)), [(0, Rect { x0: 50.0, y0: 490.0, x1: 315.0, y1: 700.0 })]);
        mark.kind = Kind::Body;
        assert_eq!(tint(&mark, |_| Some(&p)).len(), 2);
    }

    #[test]
    fn following_stops_only_when_the_sentence_is_scrolled_out_of_view() {
        assert!(still_following(true, 100.0, 112.0, 800.0));
        assert!(still_following(true, -6.0, 6.0, 800.0));
        assert!(!still_following(true, -30.0, -18.0, 800.0));
        assert!(!still_following(true, 820.0, 832.0, 800.0));
        assert!(!still_following(false, 100.0, 112.0, 800.0), "scrolling back does not resume by itself");
    }

    #[test]
    fn the_bar_counts_only_what_it_knows() {
        assert_eq!(bar_text(true, Some(3), Some(9), Some(1)), "Preparing...");
        assert_eq!(bar_text(false, Some(12), Some(101), Some(4)), "Sentence 12 of 101");
        assert_eq!(bar_text(false, Some(12), None, Some(4)), "Sentence 12");
        assert_eq!(bar_text(false, None, None, Some(21)), "Page 21");
        assert_eq!(bar_text(false, None, Some(101), None), "");
        let b = book(sentences(), 2..3);
        assert_eq!((b.number(0), b.lines().len(), b.beyond()), (None, 2, 3));
        assert_eq!(book(sentences(), 1..3).number(0), Some(1));
    }

    #[test]
    fn speed_steps_through_the_presets() {
        assert_eq!((preset(1.0, true), preset(1.0, false), preset(2.5, true), preset(0.6, false), preset(1.1, true)), (1.2, 0.8, 2.5, 0.6, 1.2));
    }

    #[test]
    fn a_double_click_undoes_only_what_its_first_half_did_and_only_once() {
        let mut c: Clicks<u8> = Clicks::default();
        // A sentence, or a word in it: the first half changes things, the second puts them back.
        assert_eq!(c.press(1, 1.0), Press::First);
        c.changed(7);
        assert_eq!(c.press(2, 1.1), Press::Later(Some(7)));
        // The same presses again, as PDFKit sends them, and a third press.
        assert_eq!((c.press(1, 1.0), c.press(2, 1.1)), (Press::Again, Press::Again));
        assert_eq!(c.press(3, 1.2), Press::Later(None));
        // A margin, a link or the press that brings the window forward changed nothing.
        assert_eq!(c.press(1, 2.0), Press::First);
        assert_eq!(c.press(2, 2.1), Press::Later(None));
        // What one click did is not undone by a double click later on.
        c.press(1, 3.0);
        c.changed(9);
        c.press(1, 4.0);
        assert_eq!(c.press(2, 4.1), Press::Later(None));
    }

    #[test]
    fn a_key_right_after_a_click_knows_what_was_asked() {
        let mut i = Intent::default();
        i.seek(true);
        assert_eq!(i, Intent { placed: true, playing: true });
        i.toggle();
        assert!(i.placed && !i.playing);
        i.stop();
        assert_eq!(i, Intent::default());
        i.heard(true, false);
        assert!(i.placed);
    }

    #[test]
    fn what_cannot_be_read_is_said() {
        assert!(book(vec![], 1..2).notice().is_some_and(|n| n.contains("No text")));
        assert_eq!(book(sentences(), 1..3).notice(), None);
        let out = Output { sentences: sentences(), cut: vec![(3, 10), (9, 1)], ..Default::default() };
        assert_eq!(Book::new(out, 1..10).notice().unwrap(), "Too long to read in full: page 3 and 1 more.");
    }

    #[test]
    fn a_line_on_its_side_is_not_clipped() {
        let mut p = page(1, &[(0.0, 700.0, "sideways")]);
        for (i, b) in p.boxes.iter_mut().enumerate().take(8) {
            let y1 = 700.0 - i as f64 * 6.0;
            *b = Rect { x0: 100.0, y0: y1 - 6.0, x1: 112.0, y1 };
        }
        let got = bars(&p, 0, 8, Kind::Body, &Look::new(&p));
        assert_eq!(got, [Rect { x0: 100.0, y0: 652.0, x1: 112.0, y1: 700.0 }]);
    }
}
