//! Captured pages in, sentences out: reading order, running headers, paragraphs, hyphens and
//! equations. Plain data only, so all of it is tested without a PDF and can run off the main thread.

use crate::text;
use std::collections::HashMap;
use std::ops::Range;

/// A box on a page as it is displayed: points, origin bottom left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// One page as plain data, so layout can run away from the main thread.
pub struct Page {
    /// 1-based page of the file.
    pub number: usize,
    pub width: f64,
    pub height: f64,
    /// PDFKit's string, in the UTF-16 units its indices count.
    pub text: Vec<u16>,
    /// One box for each unit of `text`. The boxes of one line share their height.
    pub boxes: Vec<Rect>,
    /// Units past the most that is read of one page, left out of `text`.
    pub dropped: usize,
    /// The boxes again at half the size, in place of `boxes` once nothing more is to be laid out.
    pub small: Vec<[f32; 4]>,
}

impl Page {
    /// Keeps the boxes as `f32`, which is well within a hundredth of a point on any page.
    pub fn shrink(&mut self) {
        self.small = self.boxes.iter().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v as f32)).collect();
        self.boxes = Vec::new();
    }

    /// The boxes of the units in `range`, as many of them as there are.
    pub fn boxes_in(&self, range: Range<usize>) -> impl Iterator<Item = Rect> + '_ {
        let of = |len: usize| range.start.min(range.end).min(len)..range.end.min(len);
        let wide = |b: &[f32; 4]| {
            let [x0, y0, x1, y1] = b.map(f64::from);
            Rect { x0, y0, x1, y1 }
        };
        // One of the two is empty.
        self.boxes[of(self.boxes.len())].iter().copied().chain(self.small[of(self.small.len())].iter().map(wide))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Body,
    Heading,
    Equation,
    /// The loose labels of a diagram or chart, as one.
    Figure,
    /// A code listing, which is shown and not read out.
    Code,
}

/// Where a sentence sits: UTF-16 units `start..end` of one page's string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub page: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug)]
pub struct Sentence {
    pub show: String,
    pub say: String,
    pub kind: Kind,
    /// Seconds of quiet afterwards, when spoken.
    pub rest: f32,
    pub anchors: Vec<Anchor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Header,
    Footer,
    PageNumber,
    Equation,
    Figure,
    /// The small raised number after a sentence: shown, not said.
    FootnoteMark,
    /// Glyphs the file gives no character for.
    Unreadable,
    /// "[12, 13]": shown, not said.
    Citation,
    /// A sentence with nothing in it for a voice.
    Unspoken,
    /// A code listing, said only as "code".
    Code,
}

/// Something on the page that is not spoken as written.
#[derive(Debug)]
pub struct Removed {
    pub reason: Reason,
    pub text: String,
    pub at: Anchor,
}

#[derive(Debug, Default)]
pub struct Output {
    pub sentences: Vec<Sentence>,
    pub removed: Vec<Removed>,
    /// Pages with no text at all.
    pub empty: Vec<usize>,
    /// Pages too long to be read in full, and how many units of each were left out.
    pub cut: Vec<(usize, usize)>,
}

/// How many pages either side are looked at for running headers and typical sizes, so that the
/// work for one page does not grow with the book.
const WINDOW: usize = 4;

/// One line of a page, or the part of it on one side of a column gutter.
#[derive(Clone, Debug)]
struct Line {
    /// Index into the pages given.
    page: usize,
    /// Where the last character ends in the page's string.
    end: usize,
    /// Every character with its UTF-16 range.
    chars: Vec<(char, usize, usize)>,
    text: String,
    x0: f64,
    x1: f64,
    /// The top of the box. It stays put when tall maths stretches a box downwards.
    top: f64,
    /// Height of the box.
    h: f64,
    /// Type size guessed from letter widths, which tall maths does not stretch.
    em: f64,
    /// Edges of the column the line is in.
    left: f64,
    right: f64,
    column: u8,
    /// UTF-16 offsets of the digits that are footnote marks.
    marks: Vec<usize>,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// Rough width of a letter in ems. Only ratios between lines matter.
fn letter_width(c: char) -> f64 {
    match c {
        'i' | 'j' | 'l' => 0.28,
        'f' | 't' | 'r' => 0.38,
        'm' => 0.82,
        'w' => 0.72,
        _ => 0.5,
    }
}

fn make_line(page: usize, p: &Page, chars: Vec<(char, usize, usize)>) -> Option<Line> {
    let first = chars.iter().position(|c| !c.0.is_whitespace())?;
    let last = chars.iter().rposition(|c| !c.0.is_whitespace())?;
    let chars = chars[first..=last].to_vec();
    let boxed: Vec<(char, Rect)> = chars
        .iter()
        .filter(|c| !c.0.is_whitespace())
        .filter_map(|c| p.boxes.get(c.1).map(|b| (c.0, *b)))
        .filter(|(_, b)| b.x1 > b.x0 && b.y1 > b.y0)
        .collect();
    let widths: Vec<f64> = boxed.iter().filter(|(c, _)| c.is_ascii_lowercase()).map(|(c, b)| (b.x1 - b.x0) / letter_width(*c)).collect();
    let em = if widths.len() < 3 { 0.0 } else { median(widths) };
    let marks = footnote_marks(p, &chars, em);
    Some(Line {
        page,
        marks,
        end: chars[chars.len() - 1].2,
        text: chars.iter().map(|c| c.0).collect(),
        chars,
        x0: boxed.iter().map(|b| b.1.x0).fold(f64::INFINITY, f64::min),
        x1: boxed.iter().map(|b| b.1.x1).fold(f64::NEG_INFINITY, f64::max),
        top: median(boxed.iter().map(|b| b.1.y1).collect()),
        h: median(boxed.iter().map(|b| b.1.y1 - b.1.y0).collect()),
        em,
        left: 0.0,
        right: 0.0,
        column: 0,
    })
}

/// Digits straight after a sentence's full stop and set smaller than the line's type: "it.4 For".
/// Boxes are a whole line tall, so only their width can tell the size. A section number such as
/// "3.4" is full size, and has no letter before its dot.
fn footnote_marks(p: &Page, chars: &[(char, usize, usize)], em: f64) -> Vec<usize> {
    let small = |at: usize| p.boxes.get(at).is_some_and(|b| b.x1 > b.x0 && (b.x1 - b.x0) / 0.5 < em * 0.85);
    let mut out = vec![];
    for i in 2..chars.len() {
        if !chars[i].0.is_ascii_digit() || chars[i - 1].0.is_ascii_digit() {
            continue;
        }
        let mut stop = i - 1;
        if matches!(chars[stop].0, '"' | '\'' | '”' | '’') {
            stop -= 1;
        }
        let after_word = stop > 0 && (chars[stop - 1].0.is_alphabetic() || matches!(chars[stop - 1].0, ')' | '”' | '"'));
        if !matches!(chars[stop].0, '.' | '!' | '?') || !after_word {
            continue;
        }
        let end = (i..chars.len()).find(|&j| !chars[j].0.is_ascii_digit()).unwrap_or(chars.len());
        if end - i <= 2 && chars.get(end).is_none_or(|c| c.0.is_whitespace()) && chars[i..end].iter().all(|c| small(c.1)) {
            out.extend(chars[i..end].iter().map(|c| c.1));
        }
    }
    out
}

/// Which way the text advances from one character to the next when not left to right: 90 reads
/// upwards, 270 downwards, 180 backwards. Characters of one sideways line share their width
/// exactly and touch end to end, which upright text does not do for more than a character or two.
fn turned_step(a: (char, Rect), b: (char, Rect)) -> Option<u16> {
    let ((c, a), (d, b)) = (a, b);
    let near = |gap: f64, size: f64| gap > -1.0 && gap <= size;
    if (a.x0 - b.x0).abs() < 1.0 && (a.x1 - b.x1).abs() < 1.0 {
        if near(b.y0 - a.y1, a.x1 - a.x0) {
            return Some(90);
        }
        if near(a.y0 - b.y1, a.x1 - a.x0) {
            return Some(270);
        }
    }
    // Right-to-left scripts also step backwards, so only Latin letters and digits count here.
    let level = (a.y0 - b.y0).abs() < 1.0 && (a.y1 - b.y1).abs() < 1.0;
    (level && c.is_ascii_alphanumeric() && d.is_ascii_alphanumeric() && near(a.x0 - b.x1, a.y1 - a.y0)).then_some(180)
}

/// The sideways stretches of a page's string, in order: UTF-16 range and direction.
fn sideways(p: &Page) -> Vec<(Range<usize>, u16)> {
    let mut out = vec![];
    // Start, end, direction and number of steps of the stretch being followed.
    let mut run: Option<(usize, usize, u16, usize)> = None;
    let mut last: Option<(char, Rect, usize)> = None;
    let mut close = |run: &mut Option<(usize, usize, u16, usize)>| {
        if let Some((from, to, way, steps)) = run.take() {
            if steps >= 3 {
                out.push((from..to, way));
            }
        }
    };
    let mut at = 0;
    for c in char::decode_utf16(p.text.iter().copied()) {
        let c = c.unwrap_or('\u{fffd}');
        let here = at;
        at += c.len_utf16();
        if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            close(&mut run);
            last = None;
            continue;
        }
        let Some(b) = p.boxes.get(here).filter(|b| !c.is_whitespace() && b.x1 > b.x0 && b.y1 > b.y0) else { continue };
        // The letters of a ligature share one box, and go on with whatever they are in.
        if last.is_some_and(|l| l.1 == *b) {
            if let Some(r) = &mut run {
                r.1 = at;
                continue;
            }
        }
        let way = last.and_then(|(d, a, _)| turned_step((d, a), (c, *b)));
        match (way, &mut run) {
            (Some(w), Some(r)) if r.2 == w => (r.1, r.3) = (at, r.3 + 1),
            (Some(w), _) => {
                close(&mut run);
                run = last.map(|(_, _, from)| (from, at, w, 1));
            }
            (None, _) => close(&mut run),
        }
        last = Some((c, *b, here));
    }
    close(&mut run);
    out
}

/// A page mostly set in one direction other than upright, turned, boxes and all, so that it lays
/// out like any other. None for a page that is upright already, which is then not copied.
fn upright(p: &Page) -> Option<Page> {
    let inked = |r: Range<usize>| p.text[r].iter().filter(|&&u| !matches!(u, 9 | 10 | 13 | 32)).count();
    let mut count: HashMap<u16, usize> = HashMap::new();
    for (r, way) in sideways(p) {
        *count.entry(way).or_default() += inked(r);
    }
    let way = count.into_iter().find(|&(_, n)| n * 2 > inked(0..p.text.len())).map(|c| c.0).filter(|&w| w != 0)?;
    let (w, h) = (p.width, p.height);
    let turn = |b: &Rect| match way {
        _ if b.x1 <= b.x0 && b.y1 <= b.y0 => *b,
        90 => Rect { x0: b.y0, y0: w - b.x1, x1: b.y1, y1: w - b.x0 },
        270 => Rect { x0: h - b.y1, y0: b.x0, x1: h - b.y0, y1: b.x1 },
        180 => Rect { x0: w - b.x1, y0: h - b.y1, x1: w - b.x0, y1: h - b.y0 },
        _ => *b,
    };
    let (width, height) = if way == 90 || way == 270 { (h, w) } else { (w, h) };
    Some(Page { number: p.number, width, height, text: p.text.clone(), boxes: p.boxes.iter().map(turn).collect(), dropped: p.dropped, small: vec![] })
}

/// The page's string cut at its newlines, each piece with its box. Sideways stretches (a margin
/// stamp, an axis label) come second, each as one line that takes no part in the layout.
fn lines_of(index: usize, p: &Page) -> (Vec<Line>, Vec<Line>) {
    let mut out: Vec<Line> = vec![];
    let runs = sideways(p);
    let mut aside: Vec<Vec<(char, usize, usize)>> = vec![vec![]; runs.len()];
    let mut run = 0;
    let mut chars = vec![];
    let mut at = 0;
    let mut last: Option<Rect> = None;
    let mut end = |chars: &mut Vec<(char, usize, usize)>| {
        let Some(mut line) = make_line(index, p, std::mem::take(chars)) else { return };
        // Characters with no box at all take the place of the line before.
        if !line.x0.is_finite() {
            let (x, top, h) = out.last().map_or((0.0, 0.0, 0.0), |l: &Line| (l.x1, l.top, l.h));
            (line.x0, line.x1, line.top, line.h) = (x, x, top, h);
        }
        out.push(line);
    };
    for c in char::decode_utf16(p.text.iter().copied()) {
        let c = c.unwrap_or('\u{fffd}');
        let len = c.len_utf16();
        while runs.get(run).is_some_and(|r| r.0.end <= at) {
            run += 1;
        }
        if runs.get(run).is_some_and(|r| r.0.start <= at) {
            aside[run].push((c, at, at + len));
        } else if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            end(&mut chars);
            last = None;
        } else {
            // PDFKit now and then runs a margin label or a figure into a line far from it.
            if let Some(b) = p.boxes.get(at).filter(|b| !c.is_whitespace() && b.y1 > b.y0) {
                if last.is_some_and(|a| b.y0 >= a.y1 || b.y1 <= a.y0) {
                    end(&mut chars);
                }
                last = Some(*b);
            }
            chars.push((c, at, at + len));
        }
        at += len;
    }
    end(&mut chars);
    let aside = aside.into_iter().filter_map(|c| make_line(index, p, c)).map(|l| Line { marks: vec![], ..l }).collect();
    (out, aside)
}

/// PDFKit breaks one printed line in two at accents, subscripts and the like; this rejoins pieces
/// that follow each other across the same height. Columns joined by it are cut apart again later.
///
/// A contents page is the exception: PDFKit reads it column by column (all the section numbers,
/// then the titles), so with dot leaders about, the page is put back into rows.
fn rejoin(mut lines: Vec<Line>, p: &Page) -> Vec<Line> {
    let contents = lines.iter().filter(|l| l.text.contains(". . .") || l.text.contains("....")).count() >= 5;
    if contents {
        lines.sort_by(|a, b| b.top.total_cmp(&a.top));
        let mut row = 0;
        for i in 1..=lines.len() {
            if i == lines.len() || lines[row].top - lines[i].top > lines[i].h.min(lines[row].h) * 0.5 {
                lines[row..i].sort_by(|a, b| a.x0.total_cmp(&b.x0));
                row = i;
            }
        }
    }
    let mut out: Vec<Line> = vec![];
    for l in lines {
        let same = out.last().is_some_and(|a| {
            let overlap = a.top.min(l.top) - (a.top - a.h).max(l.top - l.h);
            overlap > a.h.min(l.h) * 0.6 && l.x0 > a.x1 - a.h.min(l.h) * 0.7 && (contents || l.x0 - a.x1 < l.h.min(a.h) * 3.0)
        });
        if !same {
            out.push(l);
            continue;
        }
        let a = out.pop().unwrap();
        let mut chars = a.chars;
        if l.x0 - a.x1 > 1.5 {
            chars.push((' ', a.end, a.end));
        }
        chars.extend(l.chars);
        out.extend(make_line(a.page, p, chars));
    }
    out
}

/// Cuts a line that runs across a gutter at `x`, where PDFKit joined the two columns.
fn cut(line: &Line, p: &Page, x: f64) -> Option<(Line, Line)> {
    if line.x0 >= x || line.x1 <= x {
        return None;
    }
    let mut end = f64::NEG_INFINITY;
    for (i, c) in line.chars.iter().enumerate() {
        let b = p.boxes.get(c.1).copied().unwrap_or_default();
        if c.0.is_whitespace() || b.x1 <= b.x0 {
            continue;
        }
        if end <= x && b.x0 >= x && b.x0 - end > line.h * 0.8 {
            let mut left = make_line(line.page, p, line.chars[..i].to_vec())?;
            let right = make_line(line.page, p, line.chars[i..].to_vec())?;
            left.column = line.column;
            return Some((left, right));
        }
        end = end.max(b.x1);
    }
    None
}

/// The x of the gap between two columns, if the page clearly has two: several long lines on each
/// side, each side flush left, and more of those than lines running across. Tables and lists of
/// short lines fail the length test, and anything doubtful is left as one column.
fn gutter(lines: &[Line], p: &Page) -> Option<f64> {
    let lo = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let hi = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let span = hi - lo;
    // No real page is wider than this (PDF's own limit is 14400 pt); beyond it the boxes are junk.
    if !span.is_finite() || span > 20_000.0 || lines.len() < 6 {
        return None;
    }
    let flush = |side: &[&Line]| {
        let at = median(side.iter().map(|l| l.x0).collect());
        side.iter().filter(|l| (l.x0 - at).abs() < l.h * 1.5).count() * 10 >= side.len() * 7
    };
    // The candidates that pass, with how many lines cross each.
    let mut found: Vec<(usize, f64)> = vec![];
    // A fixed number of places to try at most, however wide the page claims to be.
    let step = (span * 0.4 / 300.0).max(2.0);
    for x in (0..300).map(|k| lo + span * 0.3 + k as f64 * step).take_while(|&x| x < lo + span * 0.7) {
        let (mut left, mut right, mut across) = (vec![], vec![], 0);
        let cuts: Vec<(Line, Line)> = lines.iter().filter_map(|l| cut(l, p, x)).collect();
        let whole = lines.iter().filter(|l| cut(l, p, x).is_none());
        for l in whole.chain(cuts.iter().flat_map(|c| [&c.0, &c.1])) {
            let words = l.text.split_whitespace().filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() > 1).count();
            if l.x0 < x - 1.0 && l.x1 > x + 1.0 {
                across += 1;
            } else if l.x1 <= x + 1.0 && l.x1 - l.x0 >= (x - lo) * 0.65 && words >= 3 {
                left.push(l);
            } else if l.x0 >= x - 1.0 && l.x1 - l.x0 >= (hi - x) * 0.65 && words >= 3 {
                right.push(l);
            }
        }
        if left.len() >= 6 && right.len() >= 6 && left.len() + right.len() > across && flush(&left) && flush(&right) {
            found.push((across, x));
        }
    }
    let least = found.iter().map(|f| f.0).min()?;
    let best: Vec<f64> = found.iter().filter(|f| f.0 == least).map(|f| f.1).collect();
    Some(best[best.len() / 2])
}

/// Left column then right, between the lines that run across both, which stay where they are.
fn columns(lines: Vec<Line>, p: &Page) -> Vec<Line> {
    let Some(x) = gutter(&lines, p) else { return lines };
    let lines: Vec<Line> = lines.into_iter().flat_map(|l| cut(&l, p, x).map_or_else(|| vec![l.clone()], |(a, b)| vec![a, b])).collect();
    let mut across: Vec<Line> = vec![];
    let mut sides: Vec<Line> = vec![];
    for mut l in lines {
        if l.x0 < x - 1.0 && l.x1 > x + 1.0 {
            across.push(l);
        } else {
            l.column = if l.x0 >= x - 1.0 { 2 } else { 1 };
            sides.push(l);
        }
    }
    across.sort_by(|a, b| b.top.total_cmp(&a.top));
    let band = |l: &Line| across.iter().filter(|a| a.top > l.top).count();
    // A stable sort, so lines of one column in one band keep PDFKit's order.
    sides.sort_by_key(|l| (band(l), l.column));
    let mut out = vec![];
    let mut sides = sides.into_iter().peekable();
    for (i, a) in across.iter().enumerate() {
        while sides.peek().is_some_and(|l| band(l) <= i) {
            out.extend(sides.next());
        }
        out.push(a.clone());
    }
    out.extend(sides);
    out
}

fn roman(s: &str) -> Option<i64> {
    let mut total = 0;
    let mut high = 0;
    for c in s.chars().rev() {
        let v = match c.to_ascii_lowercase() {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => return None,
        };
        total += if v < high { -v } else { v };
        high = high.max(v);
    }
    (!s.is_empty() && s.len() < 8).then_some(total)
}

/// A page number: the value, and whether it is roman.
type Number = (i64, bool);

fn lone_number(row: &str) -> Option<Number> {
    let s = row.trim_matches(|c: char| !c.is_alphanumeric());
    let s = s.strip_prefix("Page ").or_else(|| s.strip_prefix("page ")).unwrap_or(s);
    if !s.is_empty() && s.len() < 6 && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse().ok().map(|n| (n, false));
    }
    roman(s).map(|n| (n, true))
}

/// The number at the start or end of a header. "1.3" is a section, not a page.
fn edge_numbers(row: &str) -> Vec<Number> {
    if let Some(n) = lone_number(row) {
        return vec![n];
    }
    let mut out = vec![];
    let head: String = row.chars().take_while(char::is_ascii_digit).collect();
    let tail = row.len() - row.chars().rev().take_while(char::is_ascii_digit).count();
    if !head.is_empty() && head.len() < 6 && !row[head.len()..].starts_with(['.', ',', ':', '-']) {
        out.extend(head.parse().ok().map(|n| (n, false)));
    }
    if tail < row.len() && row.len() - tail < 6 && !row[..tail].ends_with(['.', ',', ':', '-']) {
        out.extend(row[tail..].parse().ok().map(|n| (n, false)));
    }
    let words: Vec<&str> = row.split_whitespace().collect();
    // Front matter: "xiv PREFACE".
    for w in [words.first(), words.last()].into_iter().flatten() {
        out.extend(roman(w).filter(|_| w.chars().all(char::is_lowercase)).map(|n| (n, true)));
    }
    out
}

/// Every number in a row that could be its page number, with the row's other text: any run of
/// digits that is not part of "1.3", and a roman numeral at either end.
fn page_numbers(row: &str) -> Vec<(Number, String)> {
    let row = row.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let b = row.as_bytes();
    let dotted = |i: usize, next: Option<usize>| b.get(i) == Some(&b'.') && next.and_then(|j| b.get(j)).is_some_and(u8::is_ascii_digit);
    // Spaces are left out: a number is now and then run into the words beside it.
    let without = |r: Range<usize>| format!("{}#{}", &row[..r.start], &row[r.end..]).replace(' ', "");
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let end = (i..b.len()).find(|&j| !b[j].is_ascii_digit()).unwrap_or(b.len());
        let section = dotted(end, Some(end + 1)) || i > 0 && dotted(i - 1, i.checked_sub(2));
        if end - i < 6 && !section {
            out.extend(row[i..end].parse().ok().map(|n| ((n, false), without(i..end))));
        }
        i = end;
    }
    for (w, from) in [(row.split(' ').next(), 0), (row.rsplit(' ').next(), row.rfind(' ').map_or(0, |i| i + 1))] {
        if let Some(w) = w {
            out.extend(roman(w).map(|n| ((n, true), without(from..from + w.len()))));
        }
    }
    out
}

/// The top or bottom row of a page, when it sits in the margin and apart from the rest.
struct Row {
    lines: Vec<usize>,
    text: String,
    top: f64,
    h: f64,
    /// A first or last word that is a number standing well away from the rest, as a page number
    /// set at the margin does.
    outer: Vec<Number>,
}

fn margin_row(lines: &[Line], p: &Page, at_top: bool) -> Option<Row> {
    // Larger is nearer the edge.
    let out = |l: &Line| if at_top { l.top } else { -l.top };
    let edge = lines.iter().max_by(|a, b| out(a).total_cmp(&out(b)))?;
    let (top, h) = (edge.top, edge.h);
    if (at_top && top - h < p.height * 0.84) || (!at_top && top > p.height * 0.14) {
        return None;
    }
    let mut row: Vec<usize> = (0..lines.len()).filter(|&i| (lines[i].top - top).abs() < h * 0.6).collect();
    let apart = lines.iter().enumerate().filter(|(i, _)| !row.contains(i)).all(|(_, l)| (l.top - top).abs() >= h * 1.45);
    if !apart || row.len() > 3 {
        return None;
    }
    row.sort_by(|&a, &b| lines[a].x0.total_cmp(&lines[b].x0));
    let text = row.iter().map(|&i| lines[i].text.trim()).collect::<Vec<_>>().join(" ");
    // Each word with its extent, left to right. A wide gap parts words even with no space between.
    let mut words: Vec<(f64, f64, String)> = vec![];
    for &i in &row {
        let mut open = false;
        for &(c, at, _) in &lines[i].chars {
            let b = p.boxes.get(at).copied().unwrap_or_default();
            if c.is_whitespace() || b.x1 <= b.x0 {
                open = false;
                continue;
            }
            match words.last_mut() {
                Some(w) if open && b.x0 - w.1 <= h * 1.5 => (w.1, _) = (w.1.max(b.x1), w.2.push(c)),
                _ => words.push((b.x0, b.x1, c.to_string())),
            }
            open = true;
        }
    }
    let ends = [words.windows(2).next().map(|w| (&w[0], &w[1], 0)), words.windows(2).next_back().map(|w| (&w[0], &w[1], 1))];
    let outer = ends.into_iter().flatten().filter(|(a, b, _)| b.0 - a.1 > h * 1.5).filter_map(|(a, b, side)| lone_number(if side == 0 { &a.2 } else { &b.2 })).collect();
    Some(Row { lines: row, text, top, h, outer })
}

/// "Problem 2", "Part II" or "Question 2 (5 points)": a heading whose number may only happen to go
/// up with the pages.
fn numbered_label(row: &str) -> bool {
    let w: Vec<&str> = row.split_whitespace().collect();
    let number = |s: &str| {
        let s = s.trim_end_matches(['.', ':']);
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) || s.chars().all(char::is_uppercase) && roman(s).is_some()
    };
    w.len() >= 2 && w[0].chars().all(char::is_alphabetic) && number(w[1]) && w.get(2).is_none_or(|x| x.starts_with('('))
}

/// Running headers, footers and page numbers: which lines of page `i` go, and why. A row in
/// heading type is never one; nor, when in doubt, is anything else.
fn furniture(rows: &[[Option<Row>; 2]], lines: &[Vec<Line>], pages: &[&Page], i: usize) -> Vec<(usize, Reason)> {
    let mut out = vec![];
    let near = i.saturating_sub(WINDOW)..(i + WINDOW + 1).min(pages.len());
    let t = typical(&lines[near.clone()]);
    for side in 0..2 {
        let Some(row) = &rows[i][side] else { continue };
        // Where letter widths say nothing (all capitals), a raised star can stretch the box a
        // little, so it takes more height to count.
        let large = |l: &Line| l.h >= t.h * 1.15 && l.em >= t.em * 1.08 || l.em == 0.0 && l.h >= t.h * 1.25;
        if row.lines.iter().any(|&l| large(&lines[i][l])) {
            continue;
        }
        let number = |j: usize| pages[j].number as i64;
        // A number that goes up by one with each page.
        let counts = |a: Number, b: Number, j: usize| a.1 == b.1 && b.0 - a.0 == number(j) - number(i);
        let same_place = |other: &Row| (other.top - row.top).abs() < row.h * 0.5;
        let others = near.clone().filter(|&j| j != i);
        let reason = if let Some(n) = lone_number(&row.text) {
            others.clone().any(|j| rows[j].iter().flatten().any(|o| edge_numbers(&o.text).iter().any(|&b| counts(n, b, j)))).then_some(Reason::PageNumber)
        } else {
            let plain = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            let mine = page_numbers(&row.text);
            // A number at an edge and set well away from the text is the look of a running head
            // whose words change from section to section.
            // So is one that opens with a section number and ends in a page number.
            let section = row.text.split_whitespace().next().is_some_and(|w| {
                let parts: Vec<&str> = w.trim_start_matches(['∗', '*']).trim_end_matches('.').split('.').collect();
                parts.len() > 1 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            });
            let last = edge_numbers(&row.text).pop().filter(|_| section && row.text.ends_with(|c: char| c.is_ascii_digit()));
            let outer: Vec<Number> = row.outer.iter().copied().chain(last).collect();
            let found = others.clone().any(|j| {
                rows[j][side].as_ref().filter(|o| same_place(o)).is_some_and(|o| {
                    row.text.chars().any(char::is_alphabetic) && plain(&o.text) == plain(&row.text)
                        || !numbered_label(&row.text) && page_numbers(&o.text).iter().any(|b| mine.iter().any(|a| a.1 == b.1 && counts(a.0, b.0, j)))
                        || outer.iter().any(|&a| edge_numbers(&o.text).iter().any(|&b| counts(a, b, j)))
                })
            });
            found.then_some(if side == 0 { Reason::Header } else { Reason::Footer })
        };
        if let Some(r) = reason {
            out.extend(row.lines.iter().map(|&l| (l, r)));
        }
    }
    out
}

/// Sizes typical of the pages around one.
#[derive(Clone, Copy)]
struct Typical {
    h: f64,
    em: f64,
    /// From the top of one line to the top of the next.
    pitch: f64,
    left: f64,
    right: f64,
}

/// The commonest value to the nearest half point, weighted.
fn mode(values: impl Iterator<Item = (f64, usize)>) -> Option<f64> {
    let mut n: HashMap<i64, usize> = HashMap::new();
    for (v, w) in values {
        *n.entry((v * 2.0).round() as i64).or_default() += w;
    }
    n.into_iter().max_by_key(|&(k, w)| (w, k)).map(|(k, _)| k as f64 / 2.0)
}

fn typical(pages: &[Vec<Line>]) -> Typical {
    let all = || pages.iter().flatten();
    let h = mode(all().map(|l| (l.h, l.chars.len()))).unwrap_or(10.0);
    let em = median(all().filter(|l| l.em > 0.0 && l.chars.len() > 30).map(|l| l.em).collect());
    let steps = pages.iter().flat_map(|p| p.windows(2)).map(|w| w[0].top - w[1].top).filter(|&d| d > h * 0.8 && d < h * 2.2);
    let pitch = mode(steps.map(|d| (d, 1))).unwrap_or(h * 1.2);
    let long = || all().filter(|l| l.chars.len() > 40);
    let left = mode(long().map(|l| (l.x0, 1))).unwrap_or_else(|| all().map(|l| l.x0).fold(f64::INFINITY, f64::min));
    let right = mode(long().map(|l| (l.x1, 1))).unwrap_or_else(|| all().map(|l| l.x1).fold(0.0, f64::max));
    Typical { h, em, pitch, left, right }
}

/// Sets the column edges of every line of one page, from its own long lines where it has enough.
fn edges(lines: &mut [Line], t: Typical) {
    for column in 0..3 {
        let long: Vec<(f64, f64)> = lines.iter().filter(|l| l.column == column && l.chars.len() > 30).map(|l| (l.x0, l.x1)).collect();
        let own = long.len() >= 5 || column > 0;
        let left = mode(long.iter().map(|l| (l.0, 1))).filter(|_| own).unwrap_or(t.left);
        let right = long.iter().map(|l| l.1).fold(f64::NEG_INFINITY, f64::max);
        let right = if own && right.is_finite() { right } else { t.right };
        for l in lines.iter_mut().filter(|l| l.column == column) {
            (l.left, l.right) = (left, right);
        }
    }
}

fn note_mark(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_digit() || "*†‡§".contains(c))
}

/// Small print at the foot of a page or column, set apart and holding a note's mark.
fn footnotes(lines: &[Line], height: f64, t: Typical) -> Vec<bool> {
    // Subscripts make a box tall, so narrow letters count as well as a low box.
    let small = |l: &Line| l.h < t.h * 0.93 || l.h < t.h * 1.1 && l.em > 0.0 && l.em < t.em * 0.92;
    let mut out = vec![false; lines.len()];
    for column in 0..3 {
        let mut at: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].column == column).collect();
        at.sort_by(|&a, &b| lines[a].top.total_cmp(&lines[b].top));
        let run: Vec<usize> = at.iter().copied().take_while(|&i| small(&lines[i]) && lines[i].top < height * 0.45).collect();
        let Some(&top) = run.last() else { continue };
        let marked = run.iter().any(|&i| note_mark(&lines[i].text));
        let apart = at.get(run.len()).is_some_and(|&i| lines[i].top - lines[top].top > t.pitch * 1.2);
        if marked && apart {
            run.iter().for_each(|&i| out[i] = true);
        }
    }
    out
}

/// "Figure 3.1: ..." or "Table 2. ..."
fn caption(s: &str) -> bool {
    let mut words = s.split_whitespace();
    matches!(words.next(), Some("Figure" | "Table" | "Fig." | "FIGURE" | "TABLE"))
        && words.next().is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()) && n.ends_with([':', '.']))
}

/// How many lines at the head of a page are a figure or table standing in the way of the text:
/// everything up to the end of its caption, when the text then picks up in mid sentence.
fn float(lines: &[(Line, Kind)], t: Typical) -> usize {
    let Some(from) = lines.iter().position(|l| caption(&l.0.text)) else { return 0 };
    let gap = |i: usize| lines[i - 1].0.top - lines[i].0.top > t.pitch * 1.35;
    let next = (from + 1..lines.len()).find(|&i| gap(i));
    next.filter(|&i| lines[i].0.text.starts_with(char::is_lowercase)).unwrap_or(0)
}

const FUNCTIONS: &[&str] = &[
    "max", "min", "log", "exp", "arg", "argmax", "argmin", "lim", "sup", "inf", "sin", "cos", "tan", "var", "softmax",
    "maxa", "maxb", "mina", "for", "all", "and", "otherwise",
];

/// Words as opposed to variables and function names.
fn real_words(s: &str) -> usize {
    s.split(|c: char| !c.is_alphabetic())
        .filter(|w| w.chars().count() >= 3 && !FUNCTIONS.contains(&w.to_lowercase().as_str()))
        // "eHt" is a variable: a word has no capital inside it, unless it is all capitals.
        .filter(|w| w.chars().all(|c| c.is_ascii_alphabetic() || ('\u{c0}'..'\u{250}').contains(&c)))
        .filter(|w| w.chars().skip(1).all(char::is_lowercase) || w.chars().all(char::is_uppercase))
        .count()
}

/// The little words that only prose has, as in "t, as".
fn small_words(s: &str) -> bool {
    s.split(|c: char| !c.is_alphabetic()).any(|w| matches!(w, "as" | "is" | "of" | "to" | "in" | "on" | "or" | "we" | "be" | "by" | "so" | "at" | "an"))
}

/// "(3.2)" at the end of a line.
fn numbered_equation(s: &str) -> bool {
    let Some(inner) = s.trim_end().strip_suffix(')').and_then(|s| s.rsplit_once('(')).map(|s| s.1) else { return false };
    inner.contains('.') && inner.starts_with(|c: char| c.is_ascii_digit()) && inner.chars().all(|c| c.is_ascii_digit() || c == '.' || c.is_ascii_lowercase())
}

fn has_operator(s: &str) -> bool {
    // A bar with brackets is a conditional probability or value.
    s.contains(['=', '≐', '←', '∑', '∏', '∫', '≤', '≥', '≈', '∝', '∇', '⊤', '→', '√']) || s.contains('∈') && s.contains(':') || s.contains('|') && s.contains('(')
}

/// Whether a line is maths set out on its own: `Some(true)` if it shows that by itself, and
/// `Some(false)` if it is only a scrap that belongs to such a line next to it.
fn equation(l: &Line, t: Typical) -> Option<bool> {
    let words = real_words(&l.text);
    let indented = l.x0 > l.left + t.h * 1.2;
    let short = l.x1 - l.x0 < (l.right - l.left) * 0.85;
    let visible = l.text.chars().filter(|c| !c.is_whitespace()).count();
    let number = numbered_equation(&l.text) && l.x1 > l.right - t.h;
    // A sentence that merely ends in an operator-laden tail is not one.
    if indented && words <= 2 && (has_operator(&l.text) || number) {
        Some(true)
    } else if words == 0 && short && (has_operator(&l.text) || indented && l.text.contains(['+', '−', '·'])) {
        Some(true)
    } else if words == 0 && !small_words(&l.text) && (indented && (short || number) || visible <= 3 && l.x0 > l.left + t.h * 0.5) {
        Some(false)
    } else {
        None
    }
}

/// The caption's own lines, `from` and those set under it.
fn caption_block(lines: &[Line], by_top: &[usize], from: usize, t: Typical) -> Vec<usize> {
    let cap = &lines[from];
    let mut out = vec![from];
    let mut last = cap.top;
    for &i in by_top.iter().skip_while(|&&i| i != from).skip(1) {
        let l = &lines[i];
        if last - l.top <= t.pitch * 1.35 && (l.x0 - cap.x0).abs() < t.h * 2.0 && !caption(&l.text) {
            out.push(i);
            last = l.top;
        }
    }
    out
}

fn table_caption(s: &str) -> bool {
    caption(s) && s.to_lowercase().starts_with("tab")
}

/// Left-aligned lines of words at a few shared or stepped indents: a list or a code listing.
fn listing(lines: &[Line], set: &[usize], starts: usize, t: Typical) -> bool {
    let shared = set.iter().filter(|&&i| set.iter().any(|&j| j != i && (lines[i].x0 - lines[j].x0).abs() < t.h * 0.5)).count();
    let bare = set.iter().filter(|&&i| bare_number(&lines[i].text)).count();
    starts * 2 <= set.len() && shared * 10 >= set.len() * 7 && bare * 4 < set.len()
}

/// One line to a row, evenly spaced, as text is set and the labels of a drawing seldom are.
fn ruled(lines: &[Line], set: &[usize], t: Typical) -> bool {
    let mut tops: Vec<f64> = set.iter().map(|&i| lines[i].top).collect();
    tops.sort_by(|a, b| b.total_cmp(a));
    let gaps: Vec<f64> = tops.windows(2).map(|w| w[0] - w[1]).collect();
    let usual = median(gaps.clone());
    let even = gaps.iter().filter(|&&g| (g - usual).abs() < usual * 0.15).count();
    usual > t.h * 0.3 && usual < t.h * 2.5 && even * 10 >= gaps.len() * 7
}

/// Cells lined up both ways, as a table's are.
fn grid(lines: &[Line], set: &[usize], t: Typical) -> bool {
    let beside = |i: usize, same: &dyn Fn(&Line, &Line) -> bool| set.iter().any(|&j| j != i && same(&lines[i], &lines[j]));
    let cells = set.iter().filter(|&&i| beside(i, &|a, b| (a.x0 - b.x0).abs() < t.h * 0.5) && beside(i, &|a, b| (a.top - b.top).abs() < t.h * 0.5)).count();
    cells * 10 >= set.len() * 7
}

fn bare_number(s: &str) -> bool {
    real_words(s) == 0 && s.contains(|c: char| c.is_ascii_digit())
}

/// Something has to show that loose lines are a chart or diagram: type smaller than the body's,
/// places scattered across the page, or mostly bare numbers. Body-size type in lined-up cells or
/// shared indents is a table, list or listing; and a page's worth of words is never a drawing.
fn drawn(lines: &[Line], set: &[usize], t: Typical) -> bool {
    let n = set.len();
    let little = set.iter().filter(|&&i| lines[i].h < t.h * 0.93 || lines[i].em > 0.0 && lines[i].em < t.em * 0.92).count();
    // Half will do for a crowd of labels, not for a few lines with some subscripts.
    let small = little * 2 > n || n >= 8 && little * 2 >= n;
    let mut starts: Vec<i64> = set.iter().map(|&i| (lines[i].x0 / t.h).round() as i64).collect();
    starts.sort_unstable();
    starts.dedup();
    let bare = set.iter().filter(|&&i| bare_number(&lines[i].text)).count();
    let words: usize = set.iter().map(|&i| real_words(&lines[i].text)).sum();
    let all: usize = lines.iter().map(|l| real_words(&l.text)).sum();
    let scattered = starts.len() >= 4 && starts.len() * 2 >= n;
    // Papers set code smaller than their body, so there it takes even rows to tell it from labels.
    let text = listing(lines, set, starts.len(), t) && (!small || ruled(lines, set, t)) || !small && grid(lines, set, t);
    (small || scattered || bare * 2 >= n) && !text && !(words >= 80 && words * 10 >= all * 6)
}

/// Which lines of a page are running text, or anything else that must be read as it stands: what
/// is left between them may be a figure's labels.
fn solid(lines: &[Line], kinds: &[Kind], by_top: &[usize], captioned: &[bool], t: Typical) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    let mut above: Option<usize> = None;
    // Whatever follows a table's caption is the table's, up to the next caption.
    let mut tabled = false;
    for &i in by_top {
        let l = &lines[i];
        let words = real_words(&l.text);
        let at_left = l.x0 < l.left + t.h * 2.0;
        let prose = words >= 4 && (l.x1 - l.x0 >= (l.right - l.left) * 0.55 || ends_sentence(&l.text));
        let heading = kinds[i] == Kind::Heading && (l.x0 < l.left + t.h || words >= 3);
        // The short last line of a paragraph, or the second line of a heading.
        let tail = above.is_some_and(|a| {
            let step = lines[a].top - l.top;
            step > 0.0 && (at_left && step <= t.pitch * 1.35 || kinds[a] == Kind::Heading && kinds[i] == Kind::Heading && step < l.h * 2.0)
        });
        if caption(&l.text) {
            tabled = table_caption(&l.text);
        }
        out[i] = tabled || captioned[i] || prose || heading || tail || starts_item(&l.text) && words >= 3 || leader(&l.text) || numbered_equation(&l.text);
        if out[i] {
            above = Some(i);
        }
    }
    out
}

/// The figures of one page: where each goes (the index of its caption, or of its first label) and
/// the lines of its labels. A "Figure N" caption makes a few loose lines beside it enough; with no
/// caption it takes many, mostly numbers, scattered, and no sign of maths. Tables, listings and
/// anything doubtful are left to be read.
fn figures(lines: &[Line], kinds: &[Kind], t: Typical) -> Vec<(usize, Vec<usize>)> {
    let mut by_top: Vec<usize> = (0..lines.len()).collect();
    by_top.sort_by(|&a, &b| lines[b].top.total_cmp(&lines[a].top));
    let captions: Vec<usize> = by_top.iter().copied().filter(|&i| caption(&lines[i].text)).collect();
    let mut captioned = vec![false; lines.len()];
    for &c in &captions {
        caption_block(lines, &by_top, c, t).into_iter().for_each(|i| captioned[i] = true);
    }
    let solid = solid(lines, kinds, &by_top, &captioned, t);
    let mut taken = vec![false; lines.len()];
    let mut out: Vec<(usize, Vec<usize>)> = vec![];
    let free = |taken: &[bool], i: usize| !solid[i] && !taken[i];
    // Every caption claims what is above it before any looks below: a caption sits under its figure
    // as a rule, and only where far more lies under it is that taken to be its own.
    for above in [true, false] {
        for &c in captions.iter().filter(|&&c| !table_caption(&lines[c].text)) {
            let at = by_top.iter().position(|&i| i == c).unwrap_or(0);
            let mut labels: Vec<usize> = if above {
                by_top[..at].iter().rev().copied().take_while(|&i| free(&taken, i)).collect()
            } else {
                by_top[at + 1..].iter().copied().filter(|&i| !captioned[i]).take_while(|&i| free(&taken, i)).collect()
            };
            if labels.len() < if above { 3 } else { 8 } || !drawn(lines, &labels, t) {
                continue;
            }
            labels.iter().for_each(|&i| taken[i] = true);
            match out.iter_mut().find(|f| f.0 == c) {
                Some(f) => f.1.append(&mut labels),
                None => out.push((c, labels)),
            }
        }
    }
    out.iter_mut().for_each(|f| f.1.sort_unstable());
    if captions.iter().any(|&c| table_caption(&lines[c].text)) {
        return out;
    }
    for run in by_top.split(|&i| solid[i] || taken[i]) {
        let bare = run.iter().filter(|&&i| real_words(&lines[i].text) == 0).count();
        // Cells of a table and entries of an index line up; labels of a chart do not.
        let mut starts: HashMap<i64, usize> = HashMap::new();
        run.iter().for_each(|&i| *starts.entry((lines[i].x0 / 4.0).round() as i64).or_default() += 1);
        let lined_up = starts.values().max().is_some_and(|&n| n * 10 > run.len() * 3);
        let maths = run.iter().any(|&i| has_operator(&lines[i].text) || kinds[i] == Kind::Equation);
        if run.len() >= 12 && bare * 2 >= run.len() && !lined_up && !maths && drawn(lines, run, t) {
            let mut labels = run.to_vec();
            labels.sort_unstable();
            out.push((labels[0], labels));
        }
    }
    out
}

/// The lines of a page's body with their kinds, each figure's labels gathered ahead of its caption.
fn arrange(lines: Vec<Line>, t: Typical) -> Vec<(Line, Kind)> {
    let kinds = classify(&lines, t);
    let found = figures(&lines, &kinds, t);
    let mut order: Vec<(usize, Kind)> = vec![];
    for i in 0..lines.len() {
        for f in found.iter().filter(|f| f.0 == i) {
            order.extend(f.1.iter().map(|&l| (l, Kind::Figure)));
        }
        if !found.iter().any(|f| f.1.contains(&i)) {
            order.push((i, kinds[i]));
        }
    }
    let mut lines: Vec<Option<Line>> = lines.into_iter().map(Some).collect();
    order.into_iter().filter_map(|(i, k)| lines[i].take().map(|l| (l, k))).collect()
}

struct Block {
    kind: Kind,
    lines: Vec<Line>,
}

fn ends_sentence(s: &str) -> bool {
    s.trim_end_matches(['"', '\'', '”', '’', ')', ']']).ends_with(['.', '!', '?'])
}

fn starts_item(s: &str) -> bool {
    let mut words = s.split_whitespace();
    let w = words.next().unwrap_or("");
    let inside = w.strip_prefix('(').and_then(|w| w.strip_suffix(')'));
    matches!(w, "•" | "◦" | "▪" | "–" | "∗") || inside.is_some_and(|i| i.len() <= 2 && i.chars().all(char::is_alphanumeric))
}

/// "1.2 Title . . . . 5", an entry that ends where its line does.
fn leader(s: &str) -> bool {
    (s.contains(". . .") || s.contains("....")) && s.ends_with(|c: char| c.is_ascii_digit() || "ivx".contains(c))
}

/// Larger type, or a section number standing on a short line of its own.
fn heading(l: &Line, above: Option<f64>, t: Typical) -> bool {
    let letters = l.text.chars().filter(|c| c.is_alphabetic()).count();
    // Large maths (sums, primes, bars) is tall too, so a heading has to look like words.
    if letters < 3 || l.text.len() > 160 || real_words(&l.text) == 0 || has_operator(&l.text) || l.text.contains(['|', '′', '∗', '+']) || leader(&l.text) {
        return false;
    }
    if l.h >= t.h * 1.15 && l.em >= t.em * 1.08 {
        return true;
    }
    let mut words = l.text.split_whitespace();
    let number = words.next().unwrap_or("");
    let section = number.contains('.') && number.split('.').all(|p| !p.is_empty() && p.len() < 3 && p.bytes().all(|b| b.is_ascii_digit()));
    section
        && words.next().is_some_and(|w| w.starts_with(char::is_uppercase))
        && above.is_none_or(|d| d > t.pitch * 1.6)
        && l.x1 < l.right - t.h * 2.0
        && !l.text.ends_with(['.', ',', ';'])
}

/// Whether `cur` starts a new paragraph after `prev`.
fn breaks(prev: &Line, cur: &Line, t: Typical) -> bool {
    let indent = cur.x0 - cur.left > t.h * 0.8;
    let short = prev.x1 < prev.right - t.h * 2.0;
    let ended = ends_sentence(&prev.text) || prev.text.ends_with(':');
    if starts_item(&cur.text) || leader(&prev.text) || leader(&cur.text) {
        return true;
    }
    // Would the first word here have fitted on the line before? Then it was ended on purpose.
    let first = cur.text.split_whitespace().next().unwrap_or("");
    let width = first.chars().count() as f64 * (cur.x1 - cur.x0) / cur.text.chars().count().max(1) as f64;
    let fitted = prev.x1 + width + t.h * 0.5 < prev.right;
    let opens = !cur.text.starts_with(char::is_lowercase);
    if fitted && opens && (ended || prev.x1 < prev.right - t.h * 4.0) {
        return true;
    }
    if prev.page != cur.page || prev.column != cur.column {
        // Across a page or column only the text itself can tell.
        return ended && (short || opens && indent || cur.x1 < cur.right - t.h * 4.0);
    }
    let step = prev.top - cur.top;
    let sizes = prev.chars.len() > 20 && cur.chars.len() > 20 && prev.em > 0.0 && cur.em > 0.0;
    step > t.pitch * 1.35
        || step < -t.h
        || sizes && (prev.em - cur.em).abs() > t.em * 0.15
        || indent && cur.x0 - prev.x0 > t.h * 0.8 && (ended || short)
}

/// Words seen whole, to judge words broken at a line's end.
struct Words(HashMap<String, usize>);

fn word_part(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '\''
}

impl Words {
    fn new(pages: &[Vec<Line>]) -> Words {
        let mut n = HashMap::new();
        let mut broken = false;
        for l in pages.iter().flatten() {
            let words: Vec<&str> = l.text.split_whitespace().collect();
            let skip = usize::from(broken);
            broken = l.text.ends_with(['-', '\u{2010}', '\u{ad}']);
            let take = words.len().saturating_sub(usize::from(broken));
            for w in words.iter().take(take).skip(skip) {
                for w in w.split(['—', '–', '/']) {
                    *n.entry(w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).or_default() += 1;
                }
            }
        }
        Words(n)
    }

    fn count(&self, w: &str) -> usize {
        self.0.get(w).copied().unwrap_or(0)
    }

    /// Whether the hyphen in "a-" / "b" belongs to the word. The document's own unbroken words
    /// decide; a pair of whole words never seen joined keeps it; otherwise the halves are joined.
    fn keeps_hyphen(&self, a: &str, b: &str) -> bool {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        let joined = self.count(&format!("{a}{b}"));
        let hyphened = self.count(&format!("{a}-{b}"));
        if joined + hyphened > 0 {
            return hyphened > 0 && hyphened >= joined;
        }
        // "trial-and-" / "error" keeps it; "off-pol-" / "icy" does not.
        if let Some((_, last)) = a.rsplit_once('-') {
            return self.count(&format!("{last}{b}")) == 0;
        }
        let whole = |w: &str| w.len() >= 4 && self.count(w) > 0;
        whole(&a) && whole(&b)
    }
}

/// A paragraph being put together: its text, and where each character came from.
#[derive(Default)]
struct Para {
    text: String,
    /// Byte offset in `text`, page index, UTF-16 range.
    from: Vec<(usize, usize, usize, usize)>,
    /// Byte offsets in `text` of footnote marks, with their page and UTF-16 offset.
    marks: Vec<(usize, usize, usize)>,
}

impl Para {
    fn space(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with(' ') {
            self.text.push(' ');
        }
    }

    /// Characters that are not shown still count as part of the one before them.
    fn swallow(&mut self, page: usize, start: usize, end: usize) {
        let at = self.text.char_indices().next_back().map_or(0, |c| c.0);
        self.from.push((at, page, start, end));
    }

    fn add(&mut self, line: &Line, words: &Words) {
        let first = line.text.chars().next().unwrap_or(' ');
        let end = self.text.chars().next_back();
        let before = self.text.chars().rev().nth(1);
        match end {
            Some(h @ ('-' | '\u{2010}' | '\u{ad}')) if before.is_some_and(char::is_alphanumeric) => {
                let a: String = self.text[..self.text.len() - h.len_utf8()].chars().rev().take_while(|&c| word_part(c)).collect();
                let a: String = a.chars().rev().collect();
                let b: String = line.text.chars().take_while(|&c| word_part(c)).collect();
                if h == '\u{ad}' || first.is_lowercase() && !words.keeps_hyphen(&a, b.trim_end_matches('-')) {
                    self.text.pop();
                    // The hyphen's place is still part of the word, for highlighting.
                    let gone = self.from.pop();
                    if let Some((_, page, s, e)) = gone {
                        self.swallow(page, s, e);
                    }
                }
            }
            Some('—') => {}
            // "10–" / "20", "agent–" / "environment".
            Some('–') if before.is_some_and(char::is_alphanumeric) => {}
            _ => self.space(),
        }
        for &(c, s, e) in &line.chars {
            match c {
                '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{fffc}' => self.swallow(line.page, s, e),
                c if c.is_control() && !c.is_whitespace() => self.swallow(line.page, s, e),
                '\u{ad}' if e != line.end => self.swallow(line.page, s, e),
                c if c.is_whitespace() => self.space(),
                c => {
                    if line.marks.contains(&s) {
                        self.marks.push((self.text.len(), line.page, s));
                    }
                    self.from.push((self.text.len(), line.page, s, e));
                    self.text.push(c);
                }
            }
        }
    }

    /// The anchors of bytes `r`: one for each unbroken stretch of a page.
    fn anchors(&self, r: Range<usize>, pages: &[&Page]) -> Vec<Anchor> {
        let mut out: Vec<Anchor> = vec![];
        let first = self.from.partition_point(|f| f.0 < r.start);
        for &(_, page, start, end) in self.from[first..].iter().take_while(|f| f.0 < r.end) {
            let p = &pages[page];
            match out.last_mut() {
                Some(a) if a.page == p.number && a.end <= start && p.text[a.end..start].iter().all(blank) => a.end = end,
                _ => out.push(Anchor { page: p.number, start, end }),
            }
        }
        out
    }
}

/// TeX's joined letters ("ﬀ", "ﬁ") are one character each, which a voice cannot be trusted with.
fn spell_ligatures(s: &str) -> String {
    s.replace('\u{fb00}', "ff").replace('\u{fb01}', "fi").replace('\u{fb02}', "fl").replace('\u{fb03}', "ffi").replace('\u{fb04}', "ffl")
}

/// A contents entry's row of dots is for the eye; spoken, it is one pause.
fn without_leaders(s: &str) -> String {
    if !s.contains(". . .") && !s.contains("....") {
        return s.to_string();
    }
    let dots = |w: &str| w.chars().all(|c| c == '.');
    let words: Vec<&str> = s.split_whitespace().filter(|w| !dots(w)).collect();
    words.join(" ").replace("....", "")
}

/// "Smith, J." / "A. B. (1990)" is one list of authors. `text::split` takes the "A" for the word
/// that opens a sentence, so two pieces with initials either side of the cut are put back.
pub fn join_initials(s: &str, ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let initial = |w: &str| {
        let mut c = w.chars();
        c.next().is_some_and(char::is_uppercase) && c.next() == Some('.') && c.next().is_none()
    };
    let mut out: Vec<Range<usize>> = vec![];
    for r in ranges {
        if let Some(last) = out.last_mut() {
            let mut before = s[last.clone()].split_whitespace().rev();
            let ends = before.next().is_some_and(initial) && before.next().is_some_and(|w| w.ends_with(',') || initial(w));
            if ends && s[r.clone()].split_whitespace().next().is_some_and(initial) {
                last.end = r.end;
                continue;
            }
        }
        out.push(r);
    }
    out
}

fn blank(u: &u16) -> bool {
    matches!(u, 9 | 10 | 13 | 32 | 0xa0 | 0x2028 | 0x2029)
}

/// The page's own text under an anchor, on one line.
fn source(p: &Page, a: Anchor) -> String {
    String::from_utf16_lossy(&p.text[a.start..a.end]).replace(char::is_whitespace, " ")
}

/// A line's characters as anchors and their text, one for each unbroken stretch: a line put
/// together by `rejoin` need not be in the string's order.
fn stretches(l: &Line, p: &Page) -> Vec<(Anchor, String)> {
    let mut out: Vec<(Anchor, String)> = vec![];
    for &(c, start, end) in &l.chars {
        match out.last_mut() {
            // The spaces `rejoin` puts between pieces take no room in the string.
            Some((_, text)) if c.is_whitespace() => text.push(' '),
            Some((a, text)) if a.end <= start && p.text[a.end..start].iter().all(blank) => {
                a.end = end;
                text.push(c);
            }
            _ if c.is_whitespace() => {}
            _ => out.push((Anchor { page: p.number, start, end }, c.to_string())),
        }
    }
    out.iter_mut().for_each(|s| s.1.truncate(s.1.trim_end().len()));
    out
}

/// Lists the text under each anchor as not spoken.
fn list(reason: Reason, anchors: &[Anchor], pages: &[&Page], out: &mut Output) {
    for &at in anchors {
        if let Ok(i) = pages.binary_search_by_key(&at.page, |p| p.number) {
            out.removed.push(Removed { reason, text: source(&pages[i], at), at });
        }
    }
}

/// What is said for each sentence of `plain`. A stretch with nothing to say (a row of bullets)
/// goes with its neighbour. `shown` is where the text ends.
pub fn spoken(plain: &str, ranges: Vec<Range<usize>>, shown: usize) -> Vec<(Range<usize>, String)> {
    let mut made: Vec<(Range<usize>, String)> = vec![];
    let mut silent: Option<usize> = None;
    for r in ranges {
        let say = text::speakable(&spell_ligatures(&without_leaders(plain[r.clone()].trim())), &[]);
        match made.last_mut() {
            _ if !say.is_empty() => made.push((silent.take().unwrap_or(r.start)..r.end, say)),
            Some(last) => last.0.end = r.end,
            None => silent = Some(silent.unwrap_or(r.start)),
        }
    }
    if let (true, Some(start)) = (made.is_empty(), silent) {
        made.push((start..shown, String::new()));
    }
    made
}

/// One block to sentences.
fn speak(block: &Block, continues: bool, words: &Words, pages: &[&Page], out: &mut Output) {
    let mut para = Para::default();
    for l in &block.lines {
        para.add(l, words);
    }
    let shown = para.text.trim_end().len();
    let stand_in = match block.kind {
        Kind::Equation => Some((Reason::Equation, "Equation.")),
        Kind::Figure => Some((Reason::Figure, "Figure.")),
        _ => None,
    };
    if let Some((reason, say)) = stand_in {
        let anchors = para.anchors(0..shown, pages);
        for l in &block.lines {
            for (a, text) in stretches(l, &pages[l.page]) {
                match out.removed.last_mut() {
                    // One item for the neighbouring lines of one equation or figure on one page.
                    Some(r) if r.reason == reason && r.at.page == a.page && r.at.end <= a.start && pages[l.page].text[r.at.end..a.start].iter().all(|&u| u == 10 || u == 32) => {
                        r.at.end = a.end;
                        r.text.push(' ');
                        r.text.push_str(&text);
                    }
                    _ => out.removed.push(Removed { reason, text, at: a }),
                }
            }
        }
        out.sentences.push(Sentence { show: para.text[..shown].to_string(), say: say.into(), kind: block.kind, rest: 0.4, anchors });
        return;
    }
    // Each leader dot would otherwise pass for a full stop.
    let whole = block.kind == Kind::Heading || leader(para.text.trim_end());
    // Footnote marks are blanked (they are digits, a byte each) where sentences are found and
    // spoken, and shown with the sentence they follow.
    let mut plain = para.text.clone();
    for &(at, page, s) in &para.marks {
        plain.replace_range(at..at + 1, " ");
        let mark = Anchor { page: pages[page].number, start: s, end: s + 1 };
        match out.removed.last_mut() {
            Some(r) if r.reason == Reason::FootnoteMark && r.at.page == mark.page && r.at.end == s => {
                r.at.end = mark.end;
                r.text.push_str(&para.text[at..at + 1]);
            }
            _ => out.removed.push(Removed { reason: Reason::FootnoteMark, text: para.text[at..at + 1].to_string(), at: mark }),
        }
    }
    // `text::speakable` drops bracketed references; what it says nothing of is listed.
    // Each "]" goes with the nearest "[" and only a short way back, so a run of them stays cheap.
    let mut open = None;
    for (i, c) in plain.match_indices(['[', ']']) {
        if c == "[" {
            open = Some(i);
        } else if let Some(from) = open.take().filter(|&from| i - from <= 100) {
            if text::speakable(&plain[from..=i], &[]).is_empty() {
                list(Reason::Citation, &para.anchors(from..i + 1, pages), pages, out);
            }
        }
    }
    let mut ranges = if whole { vec![0..shown] } else { join_initials(&plain, text::split(&plain)) };
    for r in &mut ranges {
        while para.marks.iter().any(|m| m.0 == r.end) {
            r.end += 1;
        }
    }
    let made = spoken(&plain, ranges, shown);
    let last = made.len().saturating_sub(1);
    for (i, (r, say)) in made.into_iter().enumerate() {
        let rest = match block.kind {
            Kind::Heading => 0.55,
            _ if i == last && !continues => 0.4,
            _ => 0.12,
        };
        let anchors = para.anchors(r.clone(), pages);
        if say.is_empty() {
            list(Reason::Unspoken, &anchors, pages, out);
        }
        out.sentences.push(Sentence { show: para.text[r].trim().to_string(), say, kind: block.kind, rest, anchors });
    }
}

/// Lays out pages that follow one another. Each page is judged with at most `WINDOW` pages either
/// side; only the vocabulary for hyphens draws on everything given.
pub fn layout<P: std::borrow::Borrow<Page>>(pages: &[P]) -> Output {
    let mut out = Output::default();
    let turned: Vec<Option<Page>> = pages.iter().map(|p| upright(p.borrow())).collect();
    let pages: Vec<&Page> = turned.iter().zip(pages).map(|(t, p)| t.as_ref().unwrap_or(p.borrow())).collect();
    let pages = &pages[..];
    out.cut = pages.iter().filter(|p| p.dropped > 0).map(|p| (p.number, p.dropped)).collect();
    let (mut lines, sideways): (Vec<Vec<Line>>, Vec<Vec<Line>>) = pages
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (lines, aside) = lines_of(i, p);
            (rejoin(lines, p), aside)
        })
        .unzip();
    out.empty = pages.iter().zip(lines.iter().zip(&sideways)).filter(|(_, l)| l.0.is_empty() && l.1.is_empty()).map(|(p, _)| p.number).collect();
    let words = Words::new(&lines);
    let rows: Vec<[Option<Row>; 2]> = lines.iter().zip(pages).map(|(l, p)| [margin_row(l, p, true), margin_row(l, p, false)]).collect();
    let gone: Vec<Vec<(usize, Reason)>> = (0..pages.len()).map(|i| furniture(&rows, &lines, pages, i)).collect();
    for (i, gone) in gone.iter().enumerate() {
        for &(l, reason) in gone {
            out.removed.extend(stretches(&lines[i][l], &pages[i]).into_iter().map(|(at, text)| Removed { reason, text, at }));
        }
        let mut n = 0;
        lines[i].retain(|_| {
            n += 1;
            !gone.iter().any(|g| g.0 == n - 1)
        });
    }
    let lines: Vec<Vec<Line>> = lines.into_iter().zip(pages).map(|(l, p)| columns(l, p)).collect();
    let around: Vec<Typical> = (0..pages.len()).map(|i| typical(&lines[i.saturating_sub(WINDOW)..(i + WINDOW + 1).min(lines.len())])).collect();

    let mut blocks: Vec<Block> = vec![];
    // Footnotes and floats wait for the paragraph they interrupt to end.
    let mut aside: Vec<Block> = vec![];
    // Margin stamps and the like wait too, after any footnotes.
    let mut margins: Vec<Block> = vec![];
    for (i, (mut page, sideways)) in lines.into_iter().zip(sideways).enumerate() {
        let t = around[i];
        edges(&mut page, t);
        let foot = footnotes(&page, pages[i].height, t);
        let (below, mut body): (Vec<_>, Vec<_>) = page.into_iter().zip(foot).partition(|l| l.1);
        let mut body = arrange(body.drain(..).map(|l| l.0).collect(), t);
        let sideways = adopt(&mut body, sideways, t);
        let unfinished = blocks.last().is_some_and(|b| b.kind == Kind::Body && !ends_sentence(&b.lines[b.lines.len() - 1].text));
        if unfinished {
            let n = float(&body, t);
            for (l, kind) in body.drain(..n) {
                push(&mut aside, l, kind, t);
            }
        }
        for (l, kind) in body {
            if joins(blocks.last(), &l, kind, t) {
                blocks.last_mut().unwrap().lines.push(l);
                continue;
            }
            let finished = blocks.last().is_none_or(|b| b.kind != Kind::Body || ends_sentence(&b.lines[b.lines.len() - 1].text));
            if kind == Kind::Heading || kind == Kind::Body && finished {
                blocks.append(&mut aside);
                blocks.append(&mut margins);
            }
            blocks.push(Block { kind, lines: vec![l] });
        }
        for (n, (l, _)) in below.into_iter().enumerate() {
            // A note that ran over from the page before has no mark of its own.
            let more = !note_mark(&l.text) && (n > 0 || aside.last().is_some_and(|b| b.kind == Kind::Body && !ends_sentence(&b.lines[b.lines.len() - 1].text)));
            match aside.last_mut() {
                Some(b) if more => b.lines.push(l),
                _ => aside.push(Block { kind: Kind::Body, lines: vec![l] }),
            }
        }
        margins.extend(sideways.into_iter().map(|l| Block { kind: Kind::Body, lines: vec![l] }));
    }
    blocks.append(&mut aside);
    blocks.append(&mut margins);

    for (i, b) in blocks.iter().enumerate() {
        let continues = blocks.get(i + 1).is_some_and(|n| matches!(n.kind, Kind::Equation | Kind::Figure)) && !ends_sentence(&b.lines[b.lines.len() - 1].text);
        speak(b, continues, &words, pages, &mut out);
    }
    for p in pages {
        let lost = |u: u16| char::from_u32(u.into()).is_some_and(|c| c.is_control() && !c.is_whitespace());
        let mut at = 0;
        for run in p.text.chunk_by(|&a, &b| lost(a) == lost(b)) {
            if lost(run[0]) {
                let anchor = Anchor { page: p.number, start: at, end: at + run.len() };
                out.removed.push(Removed { reason: Reason::Unreadable, text: "\u{fffd}".repeat(run.len()), at: anchor });
            }
            at += run.len();
        }
    }
    out.removed.sort_by_key(|r| (r.at.page, r.at.start));
    // Glyphs with no Unicode value come through as control characters; keep them out of listings.
    out.removed.iter_mut().for_each(|r| r.text.retain(|c| !c.is_control()));
    out
}

/// Sideways lines lying among a figure's labels are its axis names: they go with it. The rest
/// (margin stamps) are handed back.
fn adopt(body: &mut Vec<(Line, Kind)>, sideways: Vec<Line>, t: Typical) -> Vec<Line> {
    let mut rest = vec![];
    for l in sideways {
        // From the last figure line up, the run of figure lines it belongs to and their extent.
        let mut found = None;
        let mut end = body.len();
        while let Some(last) = body[..end].iter().rposition(|b| b.1 == Kind::Figure) {
            let from = body[..last].iter().rposition(|b| b.1 != Kind::Figure).map_or(0, |i| i + 1);
            let set = || body[from..=last].iter().map(|b| &b.0);
            let across = set().map(|f| f.x0).fold(f64::INFINITY, f64::min) - t.h * 4.0..set().map(|f| f.x1).fold(f64::NEG_INFINITY, f64::max) + t.h * 4.0;
            let down = set().map(|f| f.top).fold(f64::INFINITY, f64::min) - t.pitch * 3.0..set().map(|f| f.top).fold(f64::NEG_INFINITY, f64::max) + t.pitch * 3.0;
            if across.contains(&l.x0) && down.contains(&l.top) {
                found = Some(last + 1);
                break;
            }
            end = from;
        }
        match found {
            Some(at) => body.insert(at, (l, Kind::Figure)),
            None => rest.push(l),
        }
    }
    rest
}

/// Whether a line carries on the block before it.
fn joins(block: Option<&Block>, l: &Line, kind: Kind, t: Typical) -> bool {
    let Some(b) = block.filter(|b| b.kind == kind) else { return false };
    let prev = &b.lines[b.lines.len() - 1];
    match kind {
        Kind::Body => !breaks(prev, l, t),
        // A title set over two lines.
        Kind::Heading => prev.page == l.page && prev.top - l.top < l.h * 2.0 && (prev.h - l.h).abs() < t.h * 0.1,
        Kind::Equation => prev.page != l.page || prev.top - l.top < t.h * 4.0,
        // One figure's labels arrive together, with its caption between it and the next.
        Kind::Figure => prev.page == l.page,
        // Only an article has these.
        Kind::Code => false,
    }
}

fn push(blocks: &mut Vec<Block>, l: Line, kind: Kind, t: Typical) {
    match blocks.last_mut() {
        Some(b) if joins(Some(b), &l, kind, t) => b.lines.push(l),
        _ => blocks.push(Block { kind, lines: vec![l] }),
    }
}

/// The kind of each line of a page's body.
fn classify(lines: &[Line], t: Typical) -> Vec<Kind> {
    let mut out: Vec<Kind> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let above = i.checked_sub(1).map(|p| lines[p].top - l.top).filter(|&d| d > 0.0);
            if heading(l, above, t) { Kind::Heading } else { Kind::Body }
        })
        .collect();
    // The rest of a heading that wrapped: the same large type, straight below.
    for i in 1..lines.len() {
        if out[i - 1] == Kind::Heading && lines[i].h >= t.h * 1.15 && (lines[i].h - lines[i - 1].h).abs() < t.h * 0.1 && lines[i - 1].top - lines[i].top < lines[i].h * 2.0 {
            out[i] = Kind::Heading;
        }
    }
    // Runs of neighbouring maths lines, kept only if one of them is clearly an equation.
    let found: Vec<Option<bool>> = lines.iter().zip(&out).map(|(l, k)| if *k == Kind::Body { equation(l, t) } else { None }).collect();
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j < lines.len() && found[j].is_some() && (j == i || (lines[j - 1].top - lines[j].top).abs() < t.h * 4.0) {
            j += 1;
        }
        if found[i..j].contains(&Some(true)) {
            out[i..j].fill(Kind::Equation);
        }
        i = j.max(i + 1);
    }
    // Scraps of a display (limits, the halves of fractions) cut off from it by a short remark.
    let near = |a: usize, b: usize| (lines[a].top - lines[b].top).abs() < t.h * 3.0;
    for i in (0..lines.len()).chain((0..lines.len()).rev()) {
        let beside = |j: usize| j < lines.len() && out[j] == Kind::Equation && near(i, j);
        if found[i] == Some(false) && (beside(i.wrapping_sub(1)) || beside(i.wrapping_sub(2)) || beside(i + 1) || beside(i + 2)) {
            out[i] = Kind::Equation;
        }
    }
    out
}

/// Characters that print nothing, so their absence from what is shown loses nothing.
fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{fffc}')
}

/// Characters of the pages found neither in the `show` of a sentence anchored on them nor in a
/// removed item: page and UTF-16 offset. It should always be empty; text must never vanish
/// without a trace. Only `say` may differ: Murmur's respelling of numbers, units and URLs is
/// intended, so it is not compared. Hyphens dropped from the ends of lines and invisible
/// characters are allowed for.
pub fn unaccounted(pages: &[Page], out: &Output) -> Vec<(usize, usize)> {
    let mut seen: HashMap<usize, (&Page, Vec<bool>)> = pages.iter().map(|p| (p.number, (p, vec![false; p.text.len()]))).collect();
    let shown = out.sentences.iter().map(|s| (s.show.as_str(), s.anchors.as_slice(), false));
    let removed = out.removed.iter().map(|r| (r.text.as_str(), std::slice::from_ref(&r.at), r.reason == Reason::Unreadable));
    for (text, anchors, unreadable) in shown.chain(removed) {
        let mut want = text.chars().filter(|&c| !c.is_whitespace() && !c.is_control() && !invisible(c)).peekable();
        for a in anchors {
            let Some((p, found)) = seen.get_mut(&a.page) else { continue };
            let Some(units) = p.text.get(a.start..a.end) else { continue };
            let mut at = a.start;
            for c in char::decode_utf16(units.iter().copied()) {
                let c = c.unwrap_or('\u{fffd}');
                let next = at + c.len_utf16();
                let dropped = matches!(c, '-' | '\u{2010}') && p.text.get(next).is_none_or(blank);
                if unreadable {
                    found[at] |= c.is_control();
                } else if !c.is_control() && !invisible(c) && want.peek() == Some(&c) {
                    want.next();
                    found[at] = true;
                } else if dropped {
                    found[at] = true;
                }
                at = next;
            }
        }
    }
    let mut missing = vec![];
    for p in pages {
        let mut at = 0;
        for c in char::decode_utf16(p.text.iter().copied()) {
            let c = c.unwrap_or('\u{fffd}');
            if !c.is_whitespace() && !invisible(c) && !seen[&p.number].1[at] {
                missing.push((p.number, at));
            }
            at += c.len_utf16();
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stretch of a line: where it starts, where it is justified to (0 for as wide as it comes),
    /// and its text. "^" makes the next character small, as a raised mark is.
    type Seg<'a> = (f64, f64, &'a str);

    /// One line as PDFKit would give it: its top, its type size against the body's, its stretches.
    struct L<'a>(f64, f64, Vec<Seg<'a>>);

    fn line(top: f64, text: &str) -> L<'_> {
        L(top, 1.0, vec![(108.0, 504.0, text)])
    }
    fn short(top: f64, text: &str) -> L<'_> {
        L(top, 1.0, vec![(108.0, 0.0, text)])
    }
    fn at(x: f64, top: f64, size: f64, text: &str) -> L<'_> {
        L(top, size, vec![(x, 0.0, text)])
    }

    fn page(number: usize, lines: &[L]) -> Page {
        let mut p = Page { number, width: 612.0, height: 792.0, text: vec![], boxes: vec![], dropped: 0, small: vec![] };
        for (n, L(top, size, segs)) in lines.iter().enumerate() {
            if n > 0 {
                p.text.push(10);
                p.boxes.push(Rect::default());
            }
            for (k, &(x0, x1, text)) in segs.iter().enumerate() {
                if k > 0 {
                    p.text.push(32);
                    p.boxes.push(Rect::default());
                }
                let width = |c: char| match c {
                    ' ' => 4.0,
                    c if c.is_lowercase() => letter_width(c) * 11.8,
                    _ => 6.0,
                } * size;
                let shown = text.replace('^', "");
                let natural: f64 = shown.chars().map(width).sum();
                let spaces = shown.matches(' ').count().max(1) as f64;
                let stretch = if x1 > 0.0 { (x1 - x0 - natural) / spaces } else { 0.0 };
                assert!(x1 == 0.0 || stretch > -2.0, "too long for its column: {text}");
                let (mut x, mut small) = (x0, false);
                for c in text.chars() {
                    if c == '^' {
                        small = true;
                        continue;
                    }
                    let w = width(c) * if std::mem::take(&mut small) { 0.7 } else { 1.0 };
                    let b = Rect { x0: x, y0: top - 12.0 * size, x1: x + w, y1: *top };
                    for unit in c.encode_utf16(&mut [0; 2]) {
                        p.text.push(*unit);
                        p.boxes.push(if c == ' ' { Rect::default() } else { b });
                    }
                    x += w + if c == ' ' { stretch } else { 0.0 };
                }
            }
        }
        p
    }

    /// Lays the pages out, having checked that nothing went missing.
    fn run(pages: &[Page]) -> Output {
        let out = layout(pages);
        assert_eq!(unaccounted(pages, &out), [], "{:#?}", out.sentences);
        out
    }
    fn shown(out: &Output) -> Vec<&str> {
        out.sentences.iter().map(|s| s.show.as_str()).collect()
    }
    fn all(out: &Output) -> String {
        shown(out).join(" ")
    }
    /// The text an anchor covers.
    fn under(pages: &[Page], a: Anchor) -> String {
        let p = pages.iter().find(|p| p.number == a.page).unwrap();
        String::from_utf16(&p.text[a.start..a.end]).unwrap()
    }
    fn order(s: &str, words: &[&str]) {
        let at: Vec<usize> = words.iter().map(|w| s.find(w).unwrap_or_else(|| panic!("no '{w}' in {s}"))).collect();
        assert!(at.is_sorted(), "{words:?} out of order in {s}");
    }

    const LEFT: [&str; 8] = [
        "Amber lamps glow over the", "quiet harbour while boats", "drift in from the open sea", "and the gulls settle down",
        "upon the old stone wall as", "evening comes to the town", "and the shops begin to shut", "their doors for the night.",
    ];
    const RIGHT: [&str; 8] = [
        "Copper kettles hang in the", "kitchen of the little inn", "where the cook is busy with", "a stew of beans and barley",
        "that will feed the sailors", "when they come up the hill", "looking for a warm corner", "and something good to eat.",
    ];

    /// Two columns, given row by row and joined across the gap, as PDFKit sometimes does.
    fn two_columns(from: f64) -> Vec<L<'static>> {
        (0..8).map(|i| L(from - 14.5 * i as f64, 1.0, vec![(60.0, 290.0, LEFT[i]), (322.0, 552.0, RIGHT[i])])).collect()
    }

    #[test]
    fn one_column_keeps_its_order() {
        let lines: Vec<L> = LEFT.iter().chain(&RIGHT).enumerate().map(|(i, t)| line(600.0 - 14.5 * i as f64, t)).collect();
        let out = run(&[page(1, &lines)]);
        order(&all(&out), &["Amber", "night.", "Copper", "eat."]);
    }

    #[test]
    fn two_columns_read_left_then_right() {
        let out = run(&[page(1, &two_columns(600.0))]);
        order(&all(&out), &["Amber", "gulls", "night.", "Copper", "sailors", "eat."]);
    }

    #[test]
    fn a_title_across_two_columns_comes_first() {
        let mut lines = two_columns(600.0);
        // Last in PDFKit's order, first on the page.
        lines.push(at(180.0, 660.0, 1.6, "A Survey of Harbour Evenings"));
        let out = run(&[page(1, &lines)]);
        assert_eq!(out.sentences[0].show, "A Survey of Harbour Evenings");
        assert_eq!((out.sentences[0].kind, out.sentences[0].rest), (Kind::Heading, 0.55));
        order(&all(&out), &["Survey", "Amber", "night.", "Copper"]);
    }

    #[test]
    fn a_table_is_not_two_columns() {
        let mut lines = vec![line(700.0, "The table below lists what each of the four boats brought home.")];
        let birds = ["Heron", "Plover", "Curlew", "Dunlin", "Godwit", "Avocet", "Turnstone", "Sanderling", "Knot", "Ruff", "Stint", "Snipe"];
        let counts: Vec<String> = (21..33).map(|n: u32| n.to_string()).collect();
        for (i, row) in birds.iter().enumerate() {
            lines.push(L(660.0 - 14.5 * i as f64, 1.0, vec![(110.0, 0.0, row), (400.0, 0.0, counts[i].as_str())]));
        }
        let out = run(&[page(1, &lines)]);
        order(&all(&out), &["table", "Heron", "21", "Plover", "22", "Snipe", "32"]);
    }

    #[test]
    fn headers_footers_and_page_numbers_go_but_headings_stay() {
        let pages: Vec<Page> = (0..4)
            .map(|i| {
                let number = format!("{}", 30 + i);
                let header = format!("{} THE HARBOUR ALMANAC", 30 + i);
                let body = line(650.0, "The tide turned early and every boat in the bay swung round.");
                let first = if i == 2 { at(108.0, 735.0, 1.6, "Winter Moorings") } else { short(735.0, &header) };
                page(i + 1, &[first, body, short(80.0, "Invented Press Edition"), short(55.0, &number)])
            })
            .collect();
        let out = run(&pages);
        let gone = |r: Reason| out.removed.iter().filter(|x| x.reason == r).count();
        assert_eq!((gone(Reason::Header), gone(Reason::Footer), gone(Reason::PageNumber)), (3, 0, 4), "{:?}", out.removed);
        assert!(all(&out).contains("Winter Moorings") && !all(&out).contains("ALMANAC"));
        // The footer line is not alone at the edge here; without the numbers it is, and goes.
        let pages: Vec<Page> = (1..4)
            .map(|n| page(n, &[line(650.0, "The tide turned early and every boat in the bay swung round."), short(55.0, "Invented Press Edition")]))
            .collect();
        let out = run(&pages);
        assert_eq!(out.removed.iter().filter(|x| x.reason == Reason::Footer).count(), 3);
    }

    #[test]
    fn a_first_body_line_at_the_top_survives() {
        let pages: Vec<Page> = ["Herons stand very still in the shallows of the river mouth.", "Otters come out along the bank when the light is failing."]
            .iter()
            .enumerate()
            .map(|(i, t)| page(i + 1, &[line(735.0, t), line(720.5, "Nobody on the quay pays them any attention at all these days.")]))
            .collect();
        let out = run(&pages);
        assert!(out.removed.is_empty() && all(&out).contains("Herons") && all(&out).contains("Otters"));
    }

    #[test]
    fn hyphens_at_line_ends() {
        let out = run(&[
            page(1, &[
                line(600.0, "Her long experience with tides and a trial-and-error habit of"),
                line(585.5, "mind made the ferryman careful, and every new hand got expe-"),
                line(571.0, "rience in the same slow way, by plain and patient trial-and-"),
                line(556.5, "error, until the river held no surprise for any of the bar-"),
            ]),
            page(2, &[line(700.0, "gemen who worked it, or for the self-taught boy at the lock.")]),
        ]);
        let s = all(&out);
        assert!(s.contains("got experience in") && s.contains("patient trial-and-error, until") && s.contains("the bargemen who"), "{s}");
        // A compound the document writes with its hyphen keeps it.
        let out = run(&[page(1, &[
            line(600.0, "A self-taught pilot knows the sandbanks, and a self-"),
            line(585.5, "taught one remembers them better than most of the others."),
        ])]);
        assert!(all(&out).contains("a self-taught one"), "{}", all(&out));
    }

    #[test]
    fn a_sentence_over_two_pages_has_an_anchor_on_each() {
        let pages = [
            page(1, &[line(600.0, "The keeper climbed the tower at dusk and lit the great lamp"), short(585.5, "0")]),
            page(2, &[line(700.0, "before the first of the fishing fleet came round the point.")]),
        ];
        // The "0" is no page number here, only a stray line.
        let out = run(&pages);
        let a = &out.sentences[0].anchors;
        assert_eq!(a.len(), 2, "{:?}", out.sentences);
        assert_eq!(under(&pages, a[0]), "The keeper climbed the tower at dusk and lit the great lamp\n0");
        assert_eq!((a[1].page, a[1].start, under(&pages, a[1])), (2, 0, "before the first of the fishing fleet came round the point.".into()));
        assert_eq!(out.sentences[0].rest, 0.4);
    }

    #[test]
    fn equations_merge_and_inline_maths_stays_prose() {
        let pages = [page(1, &[
            line(600.0, "The height of the water, h = a + bt, is found as follows:"),
            at(220.0, 570.0, 1.0, "h = a + bt + c"),
            at(250.0, 555.5, 1.0, "= a + d (2.1)"),
            line(525.0, "where a is the mean level and t the time since the last ebb."),
        ])];
        let out = run(&pages);
        assert_eq!(out.sentences.len(), 3, "{:?}", shown(&out));
        assert_eq!((out.sentences[0].kind, out.sentences[0].rest), (Kind::Body, 0.12));
        let e = &out.sentences[1];
        assert_eq!((e.kind, e.say.as_str(), e.show.as_str()), (Kind::Equation, "Equation.", "h = a + bt + c = a + d (2.1)"));
        assert_eq!(out.sentences[2].kind, Kind::Body);
        assert_eq!(out.removed.len(), 1);
        assert_eq!(under(&pages, out.removed[0].at), "h = a + bt + c\n= a + d (2.1)");
    }

    #[test]
    fn offsets_count_utf16_units() {
        let pages = [page(1, &[line(600.0, "The mark 𝑥 stands for depth. The second sentence follows it.")])];
        let out = run(&pages);
        assert_eq!(out.sentences.len(), 2);
        // The non-BMP character is two units, so the second sentence starts one further on.
        assert_eq!(out.sentences[1].anchors, [Anchor { page: 1, start: 30, end: 61 }]);
        assert_eq!(under(&pages, out.sentences[0].anchors[0]), "The mark 𝑥 stands for depth.");
    }

    #[test]
    fn an_empty_page_is_reported() {
        let pages = [page(1, &[line(600.0, "Only the first of these two pages has anything written on it.")]), page(2, &[])];
        let out = run(&pages);
        assert_eq!((out.empty.as_slice(), out.sentences.len()), (&[2][..], 1));
    }

    #[test]
    fn a_footnote_waits_for_its_paragraph() {
        let out = run(&[
            page(1, &[
                line(160.0, "The pilot set her course by the church spire and the old mill"),
                line(145.5, "and held it steady while the current pushed hard against the"),
                L(100.0, 0.8, vec![(121.0, 504.0, "1The spire has since been taken down, though the mill still stands there.")]),
            ]),
            page(2, &[line(700.0, "hull until the ferry touched the far bank.")]),
        ]);
        order(&all(&out), &["against the hull", "far bank.", "1The spire"]);
    }

    #[test]
    fn a_raised_number_does_not_hide_the_end_of_a_sentence() {
        let pages = [page(1, &[line(600.0, "Nobody doubted what the ferryman wanted it to do.^4 For that"), short(585.5, "reason she stayed on.")])];
        let out = run(&pages);
        assert_eq!(shown(&out), ["Nobody doubted what the ferryman wanted it to do.4", "For that reason she stayed on."]);
        assert_eq!(out.sentences[0].say, "Nobody doubted what the ferryman wanted it to do.");
        assert_eq!((out.removed[0].reason, out.removed[0].text.as_str()), (Reason::FootnoteMark, "4"));
        assert_eq!(under(&pages, out.removed[0].at), "4");
        // Full-size digits are numbers, not marks.
        let out = run(&[page(1, &[line(600.0, "The answer is given in part 3.4 For the rest, see the notes.4")])]);
        assert!(out.removed.is_empty(), "{:?}", out.removed);
    }

    #[test]
    fn initials_do_not_end_a_reference() {
        let out = run(&[page(1, &[line(600.0, "Marlowe, K. S., Thackeray, M. A. L. (1974). Tides of the north.")])]);
        assert_eq!(out.sentences.len(), 1, "{:?}", shown(&out));
        assert_eq!(join_initials("Take plan B. A boat left.", vec![0..12, 13..25]).len(), 2);
    }

    /// Axis numbers and names, strewn about above `from`.
    fn chart(from: f64) -> Vec<L<'static>> {
        let labels = [(150.0, "100"), (163.0, "80"), (171.0, "60"), (182.0, "40"), (196.0, "20"), (240.0, "0"), (290.0, "200"), (355.0, "400"), (420.0, "Trials"), (132.0, "Average"), (139.0, "error")];
        labels.iter().enumerate().map(|(i, &(x, s))| at(x, from - 13.0 * i as f64, 0.8, s)).collect()
    }
    fn figure_count(out: &Output) -> usize {
        out.sentences.iter().filter(|s| s.kind == Kind::Figure).count()
    }

    #[test]
    fn a_charts_labels_become_one_figure_before_its_caption() {
        let mut lines = vec![line(720.0, "The next chart shows how the error of each ferryman fell with practice.")];
        lines.extend(chart(690.0));
        lines.push(line(520.0, "Figure 2.1: Error against trials for three rowing algorithms on the river."));
        lines.push(line(480.0, "After the chart the story goes on as before, with no more numbers in it."));
        let pages = [page(1, &lines)];
        let out = run(&pages);
        let kinds: Vec<Kind> = out.sentences.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [Kind::Body, Kind::Figure, Kind::Body, Kind::Body], "{:?}", shown(&out));
        let f = &out.sentences[1];
        assert_eq!(f.say, "Figure.");
        assert!(f.show.starts_with("100 80 60") && f.show.ends_with("Average error"));
        assert!(out.sentences[2].show.starts_with("Figure 2.1:") && out.sentences[3].show.starts_with("After"));
        assert_eq!(out.removed.len(), 1);
        assert_eq!((out.removed[0].reason, out.removed[0].text.as_str()), (Reason::Figure, f.show.as_str()));
        assert_eq!(f.anchors, [out.removed[0].at]);
    }

    #[test]
    fn two_figures_on_a_page_are_two() {
        let mut lines = chart(740.0);
        lines.push(line(570.0, "Figure 2.1: Error against trials for the first ferryman."));
        lines.extend(chart(520.0));
        lines.push(line(340.0, "Figure 2.2: Error against trials for the second ferryman."));
        let out = run(&[page(1, &lines)]);
        let kinds: Vec<Kind> = out.sentences.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [Kind::Figure, Kind::Body, Kind::Figure, Kind::Body], "{:?}", shown(&out));
    }

    /// Rows of a name and two numbers.
    fn table(from: f64, rows: usize) -> Vec<L<'static>> {
        let names = ["Heron", "Plover", "Curlew", "Dunlin", "Godwit", "Avocet", "Knot", "Ruff", "Stint", "Snipe", "Teal", "Smew", "Tern", "Gull"];
        (0..rows).map(|i| L(from - 14.5 * i as f64, 1.0, vec![(130.0, 0.0, names[i]), (300.0, 0.0, "14"), (400.0, 0.0, "27")])).collect()
    }

    #[test]
    fn tables_are_still_read() {
        let mut lines = table(700.0, 14);
        lines.push(line(440.0, "Table 3.1: Birds counted on the two banks of the river."));
        let out = run(&[page(1, &lines)]);
        assert_eq!(figure_count(&out), 0);
        assert!(all(&out).contains("Heron 14 27") && all(&out).contains("Gull 14 27"));
        // With no caption at all, cells that line up are a table still.
        let mut lines = vec![line(720.0, "Here is what was counted over the four mornings of the week.")];
        lines.extend(table(690.0, 14));
        let out = run(&[page(1, &lines)]);
        assert!(figure_count(&out) == 0 && all(&out).contains("Gull 14 27"), "{:?}", shown(&out));
    }

    #[test]
    fn a_pseudocode_box_is_still_read() {
        let code = ["Initialize the ledger:", "tally ← nothing", "Repeat for each tide:", "note the height", "tally ← tally + 1", "until dusk"];
        let mut lines: Vec<L> = code.iter().enumerate().map(|(i, c)| at(if i == 0 || i == 2 { 160.0 } else { 180.0 }, 700.0 - 14.5 * i as f64, 1.0, c)).collect();
        lines.push(line(560.0, "Figure 4.2: How the harbour master keeps his tally of the tides."));
        let out = run(&[page(1, &lines)]);
        assert_eq!(figure_count(&out), 0, "{:?}", shown(&out));
        assert!(all(&out).contains("note the height"));
    }

    #[test]
    fn prose_around_a_figure_is_kept() {
        let mut lines = vec![
            line(734.5, "The keeper drew up a chart of the whole season for the harbour board,"),
            short(720.0, "as they asked."),
        ];
        lines.extend(chart(690.0));
        lines.push(line(520.0, "Figure 5.3: The season as the keeper drew it."));
        lines.push(short(480.0, "Nobody read it."));
        let out = run(&[page(1, &lines)]);
        assert_eq!(figure_count(&out), 1);
        let s = all(&out);
        assert!(s.contains("harbour board, as they asked.") && s.contains("Nobody read it.") && s.contains("Figure 5.3: The season"), "{s}");
    }

    #[test]
    fn ligatures_are_spelled_out_for_the_voice_only() {
        let out = run(&[page(1, &[line(600.0, "The o\u{fb00}icer \u{fb01}led the report before the tide had turned.")])]);
        assert_eq!(out.sentences[0].say, "The officer filed the report before the tide had turned.");
        assert!(out.sentences[0].show.contains('\u{fb00}'));
    }

    #[test]
    fn contents_entries_stay_whole() {
        let rows = ["1 Tides . . . . . . . . 3", "2 Winds . . . . . . . . 9", "3 Charts . . . . . . . . 14", "4 Lamps . . . . . . . . 20", "5 Ropes . . . . . . . . 27"];
        let lines: Vec<L> = rows.iter().enumerate().map(|(i, r)| short(600.0 - 20.0 * i as f64, r)).collect();
        let out = run(&[page(1, &lines)]);
        assert_eq!(shown(&out), rows);
        assert_eq!(out.sentences[0].say, "1 Tides 3.");
    }

    const PROSE: &str = "The tide turned early and every boat in the bay swung round.";

    fn prose(from: f64, n: usize) -> Vec<L<'static>> {
        (0..n).map(|i| line(from - 14.5 * i as f64, PROSE)).collect()
    }

    fn headers(out: &Output) -> usize {
        out.removed.iter().filter(|r| r.reason == Reason::Header).count()
    }

    #[test]
    fn headings_at_the_top_of_pages_are_not_headers() {
        for (size, titles) in [
            (1.6, ["1 Moorings", "2 Lanterns", "3 Weather"]),
            (1.6, ["Chapter 1", "Chapter 2", "Chapter 3"]),
            (1.6, ["Errand 1", "Errand 2", "Errand 3"]),
            (1.6, ["Afterword", "Afterword", "Afterword"]),
            (1.0, ["1 Moorings", "2 Lanterns", "3 Weather"]),
            (1.0, ["Problem 1", "Problem 2", "Problem 3"]),
            (1.0, ["Part I", "Part II", "Part III"]),
            (1.0, ["Question 1 (5 points)", "Question 2 (5 points)", "Question 3 (5 points)"]),
        ] {
            let pages: Vec<Page> = (0..3)
                .map(|i| {
                    let mut lines = vec![L(735.0, size, vec![(108.0, 0.0, titles[i])])];
                    lines.extend(prose(660.0, 8));
                    page(i + 1, &lines)
                })
                .collect();
            let out = run(&pages);
            assert_eq!(headers(&out), 0, "{titles:?} {:?}", out.removed);
            assert!(titles.iter().all(|t| all(&out).contains(t)));
        }
    }

    #[test]
    fn running_heads_with_a_page_number_at_the_margin_go() {
        // Alternating left and right, the right-hand ones naming a different section each time.
        let heads: [[Seg; 2]; 4] = [
            [(108.0, 0.0, "30"), (330.0, 0.0, "THE HARBOUR ALMANAC")],
            [(108.0, 0.0, "2.1. SLACK WATER"), (490.0, 0.0, "31")],
            [(108.0, 0.0, "32"), (330.0, 0.0, "THE HARBOUR ALMANAC")],
            [(108.0, 0.0, "2.2. NEAP TIDES"), (490.0, 0.0, "33")],
        ];
        let pages: Vec<Page> = heads
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let mut lines = vec![L(735.0, 1.0, h.to_vec())];
                lines.extend(prose(660.0, 8));
                page(i + 1, &lines)
            })
            .collect();
        let out = run(&pages);
        assert_eq!(headers(&out), 4, "{:?}", out.removed);
    }

    #[test]
    fn lines_under_a_table_caption_are_never_a_figure() {
        let mut lines = vec![line(720.0, PROSE), line(690.0, "Table 1: Birds counted on the two banks of the river.")];
        lines.extend(chart(660.0));
        lines.push(line(300.0, "Figure 1: A photograph of the river where the birds were counted."));
        let out = run(&[page(1, &lines)]);
        assert_eq!(figure_count(&out), 0, "{:?}", shown(&out));
    }

    #[test]
    fn listings_and_lists_above_a_caption_are_still_read() {
        let code = ["def moor(boat):", "while not tied:", "rope = pick(coil)", "knot = tie(rope)", "knot.pull()", "return knot"];
        let list = ["Fresh water", "Dry rope", "Spare oars", "Lamp oil"];
        for (items, step, size) in [(&code[..], 15.0, 1.0), (&list[..], 0.0, 1.0), (&code[..], 15.0, 0.75), (&list[..], 0.0, 0.8)] {
            let mut lines = vec![line(720.0, PROSE)];
            lines.extend(items.iter().enumerate().map(|(i, c)| at(120.0 + if i > 0 && i + 1 < items.len() { step } else { 0.0 }, 690.0 - 16.0 * size * i as f64, size, c)));
            lines.push(line(440.0, "Figure 1: A photograph of the river where the birds were counted."));
            let out = run(&[page(1, &lines)]);
            assert_eq!(figure_count(&out), 0, "{:?}", shown(&out));
        }
    }

    #[test]
    fn a_page_of_words_is_never_one_figure() {
        let words = "green water under the old stone bridge at dawn";
        let lines: Vec<L> = (0..30)
            .map(|i| at(110.0 + (i * 37 % 150) as f64, 720.0 - 20.0 * i as f64, 0.8, words))
            .chain([line(60.0, "Figure 1: A photograph of the river where the birds were counted.")])
            .collect();
        let out = run(&[page(1, &lines)]);
        assert_eq!(figure_count(&out), 0, "{:?}", shown(&out));
    }

    /// The page as it looks turned a quarter anticlockwise, so that its text reads upwards.
    fn on_its_side(p: &Page) -> Page {
        let boxes = p.boxes.iter().map(|b| if b.x1 > b.x0 { Rect { x0: p.height - b.y1, y0: b.x0, x1: p.height - b.y0, y1: b.x1 } } else { *b }).collect();
        Page { number: p.number, width: p.height, height: p.width, text: p.text.clone(), boxes, dropped: 0, small: vec![] }
    }

    #[test]
    fn a_sideways_page_is_laid_out_upright() {
        let mut lines = vec![at(200.0, 740.0, 1.5, "Quiet Rivers")];
        for i in 0..10 {
            let top = 690.0 - 14.5 * i as f64;
            lines.push(L(top, 1.0, vec![(40.0, 300.0, "Lanterns glow over the quiet harbour wall as"), (320.0, 580.0, "Kettles steam inside the little cabin while")]));
        }
        let upright = page(1, &lines);
        let turned = [on_its_side(&upright)];
        assert_eq!(shown(&run(&turned)), shown(&run(&[upright])));
    }

    /// Adds a line reading upwards at `x`, as a margin stamp does.
    fn stamp(p: &mut Page, x: f64, mut y: f64, text: &str) {
        p.text.push(10);
        p.boxes.push(Rect::default());
        for c in text.encode_utf16() {
            p.text.push(c);
            p.boxes.push(if c == 32 { Rect::default() } else { Rect { x0: x, y0: y, x1: x + 11.0, y1: y + 5.5 } });
            y += if c == 32 { 3.0 } else { 5.5 };
        }
    }

    #[test]
    fn a_margin_stamp_is_one_block_after_the_page() {
        let lines: Vec<L> = (0..30).map(|i| short(700.0 - 14.5 * i as f64, PROSE)).collect();
        let mut p = page(1, &lines);
        stamp(&mut p, 30.0, 300.0, "Draft copy 7 of the almanac");
        let out = run(&[p]);
        let s = shown(&out);
        assert_eq!(s.last(), Some(&"Draft copy 7 of the almanac"), "{s:?}");
        assert!(s[..s.len() - 1].iter().all(|x| *x == PROSE), "{s:?}");
    }

    #[test]
    fn a_very_wide_page_finishes() {
        for far in [1e9, 1e20] {
            let mut lines = prose(700.0, 10);
            lines.push(at(far, 400.0, 1.0, "far"));
            let mut p = page(1, &[]);
            p.width = far * 2.0;
            for (n, L(top, _, segs)) in lines.iter().enumerate() {
                if n > 0 {
                    p.text.push(10);
                    p.boxes.push(Rect::default());
                }
                let (mut x, text) = (segs[0].0, segs[0].2);
                for c in text.encode_utf16() {
                    let w = if c == 32 { 3.0 } else { (x * 1e-15_f64).max(5.0) };
                    p.text.push(c);
                    p.boxes.push(Rect { x0: x, y0: top - 12.0, x1: x + w, y1: *top });
                    x += w;
                }
            }
            let start = std::time::Instant::now();
            run(&[p]);
            assert!(start.elapsed().as_secs() < 5);
        }
    }

    #[test]
    fn text_dropped_from_what_is_shown_is_noticed() {
        let pages = [page(1, &[line(600.0, "The first sentence is here. The second one follows it closely.")])];
        let mut out = run(&pages);
        out.sentences[1].show = "The one follows it closely.".into();
        assert_eq!(unaccounted(&pages, &out).len(), "secondx".len() - 1);
        // Anchors that are backwards or off the end are reported, not a crash.
        out.sentences[0].anchors = vec![Anchor { page: 1, start: 9, end: 2 }, Anchor { page: 1, start: 50, end: 5000 }];
        assert!(!unaccounted(&pages, &out).is_empty());
    }

    #[test]
    fn what_cannot_be_said_is_listed() {
        let text = "Tides rise\u{0}\u{0} at noon [12, 13] on most days of the year.";
        let out = run(&[page(1, &[line(600.0, text), line(500.0, "\u{2022} \u{2022} \u{2022}"), line(400.0, "Zero\u{200b}width marks raise no alarm at all.")])]);
        let listed = |r: Reason| out.removed.iter().filter(|x| x.reason == r).map(|x| x.text.clone()).collect::<Vec<_>>();
        assert_eq!(listed(Reason::Unreadable), ["\u{fffd}\u{fffd}"]);
        assert_eq!(listed(Reason::Citation), ["[12, 13]"]);
        assert_eq!(listed(Reason::Unspoken), ["\u{2022} \u{2022} \u{2022}"]);
    }

    #[test]
    fn brackets_pair_up_and_a_run_of_them_is_quick() {
        let cited = |text: &str| {
            let out = run(&[page(1, &[short(600.0, text)])]);
            out.removed.iter().filter(|r| r.reason == Reason::Citation).count()
        };
        assert_eq!(cited("The tides were charted long ago [1][2] by others."), 2);
        let start = std::time::Instant::now();
        assert!(cited(&format!("{}]", "[".repeat(20_000))) <= 1);
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn a_contents_page_read_out_of_order_has_sound_anchors() {
        let rows = ["Tides . . . . . . . . 3", "Winds . . . . . . . . 9", "Charts . . . . . . . . 14", "Lamps . . . . . . . . 20", "Ropes . . . . . . . . 27"];
        let pages: Vec<Page> = (0..3)
            .map(|p| {
                // The page number comes first in the string, though it sits to the right.
                let mut lines = vec![short(740.0, "7"), at(470.0, 600.0, 1.0, "1"), at(108.0, 740.0, 1.0, "CONTENTS")];
                for (i, r) in rows.iter().enumerate() {
                    lines.push(at(108.0, 600.0 - 20.0 * i as f64, 1.0, r));
                }
                lines[0] = at(470.0, 740.0, 1.0, "7");
                page(p + 1, &lines)
            })
            .collect();
        let out = run(&pages);
        for r in &out.removed {
            assert!(r.at.start < r.at.end, "{r:?}");
            assert_eq!(under(&pages, r.at).split_whitespace().collect::<Vec<_>>(), r.text.split_whitespace().collect::<Vec<_>>(), "{r:?}");
        }
    }
}
