//! The sections of a document, and the sums the glider needs: where each section starts, which
//! one holds a place, where its tick goes and what a scroll comes to. No AppKit and no PDFKit,
//! so that all of it is tested on invented data.
//!
//! The names come from the first of these that there is: the file's own outline, the printed
//! contents pages matched to the headings they name, and the headings alone.

use crate::layout::{Kind, Page, Sentence};
use crate::reader::Pos;
use std::collections::{HashMap, HashSet};

/// More sections than any real document has. A file that claims more is cut off.
pub const MOST: usize = 2_000;
/// The longest title kept, in characters.
const TITLE: usize = 200;
/// Longer than this and a sentence is no heading, so it is not looked at.
const SHORT: usize = 400;
/// The furthest into a document a contents page is looked for.
const FRONT: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub level: u8,
    pub at: Pos,
}

/// One line of a file's own outline, as read from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub title: String,
    pub level: u8,
    /// From 1.
    pub page: usize,
    /// Where on the page as displayed, if the file says.
    pub y: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Outline,
    Contents,
    Headings,
    Nothing,
}

/// A title on one line, with TeX's joined letters spelled out and not too long.
pub fn tidy(title: &str) -> String {
    // A star or dagger before a title marks it for a footnote; it is no part of the name.
    let whole = title.trim_start();
    let bare = whole.trim_start_matches(['∗', '*', '†']).trim_start();
    let title = if bare.len() < whole.len() && bare.starts_with(char::is_alphanumeric) { bare } else { whole };
    let mut out = String::new();
    let mut count = 0;
    let mut gap = false;
    for c in title.chars() {
        if c.is_whitespace() || c.is_control() {
            gap = count > 0;
            continue;
        }
        if count + usize::from(gap) >= TITLE {
            out.push('…');
            break;
        }
        if gap {
            out.push(' ');
            gap = false;
            count += 1;
        }
        match ligature(c) {
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
        count += 1;
    }
    out
}

fn ligature(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{fb00}' => "ff",
        '\u{fb01}' => "fi",
        '\u{fb02}' => "fl",
        '\u{fb03}' => "ffi",
        '\u{fb04}' => "ffl",
        _ => return None,
    })
}

/// What two writings of a title have in common: its letters and digits, without case.
fn key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match ligature(c) {
            Some(s) => out.push_str(s),
            None if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            None => {}
        }
    }
    out
}

fn roman(s: &str) -> bool {
    !s.is_empty() && s.len() <= 7 && s.chars().all(|c| "IVXL".contains(c))
}

/// "3.5" of "∗3.5 The Markov Property", "II" of "II. Methods", and the rest. No label: "" and all.
fn label(s: &str) -> (&str, &str) {
    let s = s.trim_start_matches(['∗', '*', ' ']);
    let Some((first, rest)) = s.split_once(' ') else { return ("", s) };
    let rest = rest.trim_start();
    let word = first.strip_suffix('.').unwrap_or(first);
    let parts: Vec<&str> = word.split('.').collect();
    let number = |p: &str| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit());
    let capital = rest.starts_with(char::is_uppercase);
    let dotted = parts.len() > 1 && parts.len() <= 4 && parts[1..].iter().all(|p| number(p)) && (number(parts[0]) || parts[0].len() == 1 && parts[0].starts_with(|c: char| c.is_ascii_uppercase()));
    let alone = parts.len() == 1 && capital && (number(word) || roman(word));
    if dotted || alone { (word, rest) } else { ("", s) }
}

/// Parts and chapters 0, "1.1" 1, "1.1.1" 2; unnumbered 0.
fn depth(label: &str) -> u8 {
    label.matches('.').count().min(2) as u8
}

fn start(s: &Sentence) -> Option<Pos> {
    s.anchors.first().map(|a| Pos { page: a.page, at: a.start })
}

/// The key of a sentence short enough to be a heading.
fn short_key(s: &Sentence) -> Option<String> {
    (s.show.len() <= SHORT).then(|| key(&s.show))
}

/// Moves a match back over what belongs to it on the same page: "Chapter 1", a number set on its
/// own, or (for a title broken in two) the other half.
fn lead(sentences: &[Sentence], at: usize, label: &str, title: &str, broken: bool) -> usize {
    let Some(page) = sentences.get(at).and_then(start).map(|p| p.page) else { return at };
    let label = key(label);
    let mut first = at;
    for i in (at.saturating_sub(3)..at).rev() {
        let s = &sentences[i];
        if start(s).is_none_or(|p| p.page != page) {
            break;
        }
        let Some(k) = short_key(s) else { break };
        let named = !label.is_empty() && (k == label || ["chapter", "part", "appendix"].iter().any(|w| k.strip_prefix(w) == Some(label.as_str())));
        let half = broken && k.len() >= 3 && k != title && title.ends_with(&k);
        if !named && !half {
            break;
        }
        first = i;
    }
    first
}

/// Sections in document order, cut off at the most there may be. Fewer than two are no use.
fn finished(mut v: Vec<Section>) -> Vec<Section> {
    v.sort_by_key(|s| (s.at.page, s.at.at));
    v.truncate(MOST);
    if v.len() < 2 { vec![] } else { v }
}

// ---- The outline ----

/// The outline's lines that are wanted: three levels of it, unless that is next to nothing; with
/// titles tidied, on pages that exist, and in page order.
pub fn wanted(entries: Vec<Entry>, pages: usize) -> Vec<Entry> {
    let mut all: Vec<Entry> = entries.into_iter().map(|e| Entry { title: tidy(&e.title), ..e }).filter(|e| !e.title.is_empty() && e.page >= 1 && e.page <= pages).collect();
    if all.iter().filter(|e| e.level <= 2).count() >= 2 {
        all.retain(|e| e.level <= 2);
    }
    all.sort_by_key(|e| e.page);
    all.truncate(MOST);
    if all.len() < 2 { vec![] } else { all }
}

/// The outline as sections before any text is known: each at the top of its page.
pub fn by_page(entries: &[Entry]) -> Vec<Section> {
    entries.iter().map(|e| Section { title: e.title.clone(), level: e.level.min(2), at: Pos { page: e.page, at: 0 } }).collect()
}

/// What is looked up on one page of a document.
struct OnPage {
    /// Sentences by the key of their text, with and without their number, in reading order.
    titles: HashMap<String, Vec<usize>>,
    /// The top of each sentence that has one.
    top: HashMap<usize, f64>,
    /// Tops of the sentences, lowest first, each with the first in reading order at or below it.
    tops: Vec<(f64, usize)>,
}

fn on_page(sentences: &[Sentence], these: &[usize], page: Option<&Page>) -> OnPage {
    let mut titles: HashMap<String, Vec<usize>> = HashMap::new();
    let mut tops: Vec<(f64, usize)> = vec![];
    for &i in these {
        let s = &sentences[i];
        if s.show.len() <= SHORT {
            let (full, bare) = (key(&s.show), key(label(&s.show).1));
            if bare != full {
                titles.entry(bare).or_default().push(i);
            }
            titles.entry(full).or_default().push(i);
        }
        let first = s.anchors.first().and_then(|a| page?.boxes_in(a.start..a.end.min(a.start.saturating_add(16))).find(|b| b.y1 > b.y0));
        if let Some(b) = first.filter(|b| b.y1.is_finite()) {
            tops.push((b.y1, i));
        }
    }
    let top = tops.iter().map(|&(y, i)| (i, y)).collect();
    tops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut least = usize::MAX;
    for t in &mut tops {
        least = least.min(t.1);
        t.1 = least;
    }
    OnPage { titles, top, tops }
}

/// Where one entry starts: the sentence on its page that says its title (of several, the one
/// nearest where it points, not already another entry's), else the first one at or below where it
/// points, else the top of the page.
fn place(entry: &Entry, sentences: &[Sentence], here: &OnPage, taken: &mut HashSet<usize>) -> Pos {
    let (number, rest) = label(&entry.title);
    let said = here.titles.get(&key(&entry.title)).or_else(|| here.titles.get(&key(rest)).filter(|_| !key(rest).is_empty()));
    let found = said.and_then(|all| {
        let away = |i: usize| entry.y.zip(here.top.get(&i)).map_or(0.0, |(y, top)| (y - top).abs());
        // Past every title of a page made of one, the first will do.
        let free = all.iter().copied().filter(|i| !taken.contains(i)).take(64).min_by(|&a, &b| away(a).total_cmp(&away(b)));
        let i = free.or_else(|| all.first().copied())?;
        taken.insert(i);
        Some(lead(sentences, i, number, &key(rest), false))
    });
    let found = found.or_else(|| {
        // A heading's top is a little above the point, or the point a little above it.
        let y = entry.y? + 4.0;
        let n = here.tops.partition_point(|t| t.0 <= y);
        n.checked_sub(1).map(|n| here.tops[n].1)
    });
    found.and_then(|i| start(&sentences[i])).filter(|p| p.page == entry.page).unwrap_or(Pos { page: entry.page, at: 0 })
}

/// Where line `k` of the outline starts, in a layout that has its page.
pub fn place_one(entries: &[Entry], k: usize, sentences: &[Sentence], page: Option<&Page>) -> Option<Pos> {
    let entry = entries.get(k)?;
    let these = pages_of(sentences, &HashSet::from([entry.page]));
    let here = on_page(sentences, these.get(&entry.page).map_or(&[], Vec::as_slice), page);
    // Those before it on its page have the first choice.
    let mut taken = HashSet::new();
    entries[..=k].iter().filter(|e| e.page == entry.page).map(|e| place(e, sentences, &here, &mut taken)).last()
}

/// The sentences that start on each page, of those asked about.
fn pages_of(sentences: &[Sentence], asked: &HashSet<usize>) -> HashMap<usize, Vec<usize>> {
    let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, s) in sentences.iter().enumerate() {
        if let Some(a) = s.anchors.first().filter(|a| asked.contains(&a.page)) {
            out.entry(a.page).or_default().push(i);
        }
    }
    out
}

/// Where each entry starts, for a layout of some or all of the document.
pub fn placed<'a>(entries: &[Entry], sentences: &[Sentence], page: impl Fn(usize) -> Option<&'a Page>) -> Vec<Section> {
    let asked: HashSet<usize> = entries.iter().map(|e| e.page).collect();
    let starting = pages_of(sentences, &asked);
    let made: HashMap<usize, OnPage> = asked.iter().map(|&p| (p, on_page(sentences, starting.get(&p).map_or(&[], Vec::as_slice), page(p)))).collect();
    let mut taken = HashSet::new();
    let v = entries.iter().map(|e| Section { title: e.title.clone(), level: e.level.min(2), at: place(e, sentences, &made[&e.page], &mut taken) }).collect();
    finished(v)
}

// ---- The printed contents pages ----

/// One line of a contents page: its number, its name and the page number printed after it.
struct Line<'a> {
    label: &'a str,
    title: &'a str,
    /// All of it but the dots and the page number, as shown.
    name: &'a str,
    printed: Option<usize>,
}

/// "1.1 Reinforcement Learning . . . . 2"; None if it is not a contents line.
fn line(text: &str) -> Option<Line<'_>> {
    if text.len() > SHORT {
        return None;
    }
    let (before, number) = text.trim_end().rsplit_once([' ', '.'])?;
    let printed = if !number.is_empty() && number.len() <= 4 && number.bytes().all(|b| b.is_ascii_digit()) {
        number.parse().ok()
    } else if !number.is_empty() && number.len() <= 7 && number.bytes().all(|b| b"ivxl".contains(&b)) {
        None
    } else {
        return None;
    };
    let name = before.trim_end_matches([' ', '.', '·', '…']);
    if name.ends_with([',', ':', ';']) || name.chars().filter(|c| c.is_alphabetic()).count() < 2 {
        return None;
    }
    let (label, title) = label(name);
    Some(Line { label, title, name, printed })
}

/// The lines of the contents pages and the last of those pages.
fn contents(sentences: &[Sentence]) -> Option<(Vec<Line<'_>>, usize)> {
    let heading = |s: &Sentence| s.show.len() <= 40 && matches!(key(&s.show).as_str(), "contents" | "tableofcontents");
    let from = sentences.iter().take_while(|s| start(s).is_none_or(|p| p.page <= FRONT)).position(heading)?;
    let mut page = start(&sentences[from])?.page;
    let (mut lines, mut last) = (vec![], None);
    let mut at = from;
    while at < sentences.len() {
        let mut here = vec![];
        let mut others = 0;
        while let Some(s) = sentences.get(at).filter(|s| start(s).is_none_or(|p| p.page <= page)) {
            match line(&s.show) {
                Some(l) => here.push(l),
                None if heading(s) => {}
                None => others += 1,
            }
            at += 1;
        }
        // Mostly contents lines, or the contents are over.
        if here.len() < 3 || here.len() < others {
            break;
        }
        lines.extend(here);
        last = Some(page);
        if lines.len() >= MOST {
            break;
        }
        page += 1;
    }
    lines.truncate(MOST);
    let last = last?;
    (lines.len() >= 5).then_some((lines, last))
}

/// The sections the contents pages name, each where its heading is. None if there are no real
/// contents pages, or too few of their lines are to be found in the text after them.
fn from_contents(sentences: &[Sentence], pages: usize) -> Option<Vec<Section>> {
    let (lines, last) = contents(sentences)?;
    let keys: Vec<(String, String)> = lines.iter().map(|l| (key(l.label) + &key(l.title), key(l.title))).collect();
    let wanted: HashSet<&str> = keys.iter().flat_map(|k| [k.0.as_str(), k.1.as_str()]).filter(|k| !k.is_empty()).collect();
    let page = |i: usize| sentences[i].anchors.first().map_or(0, |a| a.page);
    let body = sentences.iter().position(|s| start(s).is_some_and(|p| p.page > last))?;
    // Where each wanted name is said after the contents, in order: headings and the rest apart.
    let mut found: HashMap<String, (Vec<usize>, Vec<usize>)> = HashMap::new();
    let mut broken: Vec<(usize, String)> = vec![];
    for (i, s) in sentences.iter().enumerate().skip(body) {
        let Some(k) = short_key(s) else { continue };
        if s.kind == Kind::Heading && s.show.ends_with('-') && broken.len() < 500 {
            broken.push((i, k.clone()));
        }
        if wanted.contains(k.as_str()) {
            let both = found.entry(k).or_default();
            if s.kind == Kind::Heading { both.0.push(i) } else { both.1.push(i) }
        }
    }

    // How far the printed page numbers are from the file's, by those found just once.
    let mut votes: HashMap<isize, usize> = HashMap::new();
    for (l, k) in lines.iter().zip(&keys) {
        let Some(printed) = l.printed else { continue };
        if let Some((heads, _)) = found.get(&k.0).or_else(|| found.get(&k.1)) {
            if let [i] = heads[..] {
                *votes.entry(page(i) as isize - printed as isize).or_default() += 1;
            }
        }
    }
    let all: usize = votes.values().sum();
    let offset = votes.into_iter().max_by_key(|v| (v.1, -v.0.abs())).filter(|v| v.1 >= 3 && v.1 * 2 >= all).map(|v| v.0);

    let mut out = vec![];
    let (mut matched, mut after) = (0, body);
    for (l, k) in lines.iter().zip(&keys) {
        let target = offset.zip(l.printed).map(|(o, p)| (p as isize + o).max(0) as usize);
        // The nearest to where it should be; with no page to go by, the next one along.
        let pick = |list: &[usize]| match target {
            Some(t) => {
                let from = list.partition_point(|&i| page(i) + 2 < t);
                list[from..].iter().take_while(|&&i| page(i) <= t + 2).take(64).copied().min_by_key(|&i| page(i).abs_diff(t))
            }
            None => list.get(list.partition_point(|&i| i < after)).copied(),
        };
        let of = |key: &str, heads: bool| found.get(key).and_then(|f| pick(if heads { &f.0 } else { &f.1 }));
        let mut cut = false;
        let at = of(&k.0, true).or_else(|| of(&k.1, true)).or_else(|| of(&k.0, false)).or_else(|| of(&k.1, false)).or_else(|| {
            // A heading broken at a hyphen says only the start of its name.
            let near = |i: usize| target.map_or(i >= after, |t| page(i).abs_diff(t) <= 2);
            let half = broken.iter().find(|b| near(b.0) && b.1.len() >= 12 && (k.0.starts_with(&b.1) || k.1.starts_with(&b.1)));
            cut = half.is_some();
            half.map(|b| b.0)
        });
        let at = match at {
            Some(i) => {
                matched += 1;
                after = i;
                start(&sentences[lead(sentences, i, l.label, &k.1, cut)])
            }
            None => target.filter(|&t| t >= 1 && t <= pages).map(|page| Pos { page, at: 0 }),
        };
        if let Some(at) = at {
            out.push(Section { title: tidy(l.name), level: depth(l.label), at });
        }
    }
    (matched >= 3 && matched * 2 >= lines.len()).then_some(out)
}

// ---- Headings alone ----

const NAMED: [&str; 11] = ["abstract", "introduction", "conclusion", "conclusions", "references", "bibliography", "acknowledgements", "acknowledgments", "appendix", "relatedwork", "preface"];

/// Looks like words, not a sum or a row of a table.
fn wordy(s: &str) -> bool {
    let letters = s.chars().filter(|c| c.is_alphabetic()).count();
    let all = s.chars().filter(|c| !c.is_whitespace()).count();
    letters >= 3 && letters * 2 >= all && s.chars().count() <= 120 && !s.ends_with([',', ';', '-'])
}

/// "Chapter 3", "Part II": what it is and its number, when that is all a heading says.
fn opener(s: &str) -> Option<(&str, &str)> {
    let (word, number) = s.split_once(' ')?;
    let counted = roman(number) || !number.is_empty() && number.len() <= 3 && number.bytes().all(|b| b.is_ascii_digit());
    (matches!(word.to_ascii_lowercase().as_str(), "chapter" | "part") && counted).then_some((word, number))
}

/// The numbered headings and the usual names, if there are three numbered ones; otherwise every
/// heading that looks like words.
fn from_headings(sentences: &[Sentence]) -> Vec<Section> {
    let heads: Vec<(&str, Pos)> = sentences.iter().filter(|s| s.kind == Kind::Heading && s.show.len() <= SHORT).filter_map(|s| Some((s.show.trim(), start(s)?))).collect();
    let numbered = |s: &str| {
        let (label, rest) = label(s);
        !label.is_empty() && wordy(rest)
    };
    let strict = heads.iter().filter(|h| numbered(h.0)).count() >= 3;
    let mut out = vec![];
    // The page each heading was last seen on: one on page after page is a running header.
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut i = 0;
    while i < heads.len() && out.len() < MOST {
        let (text, at) = heads[i];
        i += 1;
        if let Some((word, number)) = opener(text) {
            let named = heads.get(i).filter(|h| h.1.page == at.page && wordy(h.0) && opener(h.0).is_none() && label(h.0).0.is_empty());
            let title = match named {
                Some(h) if word.eq_ignore_ascii_case("chapter") => format!("{number} {}", h.0),
                Some(h) => format!("{text} {}", h.0),
                None => text.to_string(),
            };
            i += usize::from(named.is_some());
            out.push(Section { title: tidy(&title), level: 0, at });
        } else if strict && numbered(text) {
            out.push(Section { title: tidy(text), level: depth(label(text).0), at });
        } else if strict && (NAMED.contains(&key(text).as_str()) || text.starts_with("Appendix ") && wordy(text)) || !strict && wordy(text) {
            // Two pages, for headers that take turns left and right.
            if !strict && seen.insert(key(text), at.page).is_some_and(|last| at.page <= last + 2) {
                continue;
            }
            out.push(Section { title: tidy(text), level: 0, at });
        }
    }
    out
}

// ---- The whole ----

/// The sections of a document laid out in full.
pub fn make<'a>(outline: &[Entry], sentences: &[Sentence], pages: usize, page: impl Fn(usize) -> Option<&'a Page>) -> (Source, Vec<Section>) {
    if !outline.is_empty() {
        let v = placed(outline, sentences, page);
        if !v.is_empty() {
            return (Source::Outline, v);
        }
    }
    if let Some(v) = from_contents(sentences, pages).map(finished).filter(|v| !v.is_empty()) {
        return (Source::Contents, v);
    }
    let v = finished(from_headings(sentences));
    (if v.is_empty() { Source::Nothing } else { Source::Headings }, v)
}

/// The section a place is in: the last to start at or before it.
pub fn holding(sections: &[Section], at: Pos) -> Option<usize> {
    sections.partition_point(|s| (s.at.page, s.at.at) <= (at.page, at.at)).checked_sub(1)
}

/// The same section as `i` of `old` in a newer list: the same title on the same page, and the same
/// one of them if there are several.
pub fn same(old: &[Section], i: usize, new: &[Section]) -> Option<usize> {
    let want = old.get(i)?;
    let like = |s: &&Section| s.title == want.title && s.at.page == want.at.page;
    let nth = old[..i].iter().filter(like).count();
    new.iter().enumerate().filter(|s| like(&s.1)).map(|s| s.0).nth(nth)
}

/// Where going to a place puts the mark.
#[derive(Debug, PartialEq)]
pub enum Landing {
    /// On this sentence.
    At(usize),
    /// Not to be said until this page is laid out.
    Wait(usize),
    /// Nothing to read from there to the end.
    Nowhere,
}

/// The sentence at a place or after it on its page; on a page with nothing to read (a cover, a part
/// divider that is a picture), the first sentence to begin on a later one.
pub fn landing(at: Pos, pages: usize, ready: impl Fn(usize) -> bool, find: impl Fn(Pos) -> Option<usize>, begins: impl Fn(usize) -> usize) -> Landing {
    if !ready(at.page) {
        return Landing::Wait(at.page);
    }
    if let Some(i) = find(at) {
        return Landing::At(i);
    }
    for page in at.page + 1..=pages {
        if !ready(page) {
            return Landing::Wait(page);
        }
        if let Some(i) = find(Pos { page, at: 0 }).filter(|&i| begins(i) > at.page) {
            return Landing::At(i);
        }
    }
    Landing::Nowhere
}

// ---- The column of ticks ----

/// The most room between two ticks.
pub const APART: f64 = 10.0;
/// Closer together than this, only chapters are drawn.
const CROWDED: f64 = 3.0;

/// Ticks for `n` sections in a column: the room each has, measured from the top.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Column {
    pub n: usize,
    pub apart: f64,
}

impl Column {
    pub fn fit(n: usize, room: f64) -> Column {
        let apart = if n == 0 { 0.0 } else { (room.max(0.0) / n as f64).min(APART) };
        Column { n, apart }
    }

    pub fn height(&self) -> f64 {
        self.apart * self.n as f64
    }

    /// The middle of a section's share, from the top.
    pub fn y(&self, i: usize) -> f64 {
        (i as f64 + 0.5) * self.apart
    }

    /// The section whose share holds a point; the nearest, past either end.
    pub fn at(&self, y: f64) -> usize {
        if self.apart <= 0.0 {
            return 0;
        }
        ((y / self.apart).max(0.0) as usize).min(self.n.saturating_sub(1))
    }

    /// Which ticks to draw: all, or in a dense book the chapters that do not run into each other,
    /// and always the current and the pointed one.
    pub fn drawn(&self, levels: &[u8], current: Option<usize>, pointed: Option<usize>) -> Vec<usize> {
        if self.apart >= CROWDED {
            return (0..self.n.min(levels.len())).collect();
        }
        let mut out = vec![];
        let mut last = f64::NEG_INFINITY;
        for (i, _) in levels.iter().enumerate().take(self.n).filter(|l| *l.1 == 0) {
            if self.y(i) - last >= CROWDED {
                last = self.y(i);
                out.push(i);
            }
        }
        for i in [current, pointed].into_iter().flatten().filter(|&i| i < self.n) {
            if !out.contains(&i) {
                out.push(i);
            }
        }
        out
    }
}

/// The first row a list of `rows` shows, moved from `first` only as far as keeps `keep` in view
/// with a row to spare.
pub fn scrolled_to(n: usize, rows: usize, keep: usize, first: usize) -> usize {
    let spare = usize::from(rows > 2);
    let first = first.min(keep.saturating_sub(spare)).max((keep + 1 + spare).saturating_sub(rows));
    first.min(n.saturating_sub(rows))
}

/// How many notches a scroll turns, and what is left towards the next. A trackpad sends points,
/// a mouse wheel one event per click, whatever its size. From Murmur's dial.
pub fn notches(had: f64, dy: f64, precise: bool) -> (i32, f64) {
    const NOTCH: f64 = 12.0;
    if !precise {
        return (if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 }, 0.0);
    }
    let sum = had + dy;
    let steps = (sum / NOTCH).trunc();
    (steps as i32, sum - steps * NOTCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Anchor, Rect};
    use std::time::{Duration, Instant};

    /// Sentences by (page, heading, text), each after the one before on its page.
    fn book(lines: &[(usize, bool, &str)]) -> Vec<Sentence> {
        let mut at: HashMap<usize, usize> = HashMap::new();
        lines
            .iter()
            .map(|&(page, head, text)| {
                let start = at.entry(page).or_default();
                let a = Anchor { page, start: *start, end: *start + 1 };
                *start += 10;
                Sentence { show: text.into(), say: String::new(), kind: if head { Kind::Heading } else { Kind::Body }, rest: 0.0, anchors: vec![a] }
            })
            .collect()
    }

    fn brief(v: &[Section]) -> Vec<(String, u8, usize, usize)> {
        v.iter().map(|s| (s.title.clone(), s.level, s.at.page, s.at.at)).collect()
    }

    fn row(t: &str, level: u8, page: usize, at: usize) -> (String, u8, usize, usize) {
        (t.into(), level, page, at)
    }

    fn no_page<'a>(_: usize) -> Option<&'a Page> {
        None
    }

    fn entry(title: &str, level: u8, page: usize, y: Option<f64>) -> Entry {
        Entry { title: title.into(), level, page, y }
    }

    #[test]
    fn an_outline_is_placed_by_name_then_by_height_then_by_page() {
        let s = book(&[(1, false, "Words."), (2, false, "An end."), (2, true, "Chapter 2"), (2, true, "Second things"), (3, false, "Higher."), (3, false, "Lower."), (4, false, "Text.")]);
        // Page 3: "Higher." with its top at 700, "Lower." at 500.
        let mut p = Page { number: 3, width: 600.0, height: 800.0, text: vec![0; 20], boxes: vec![Rect::default(); 20], dropped: 0, small: vec![] };
        p.boxes[0] = Rect { x0: 0.0, y0: 690.0, x1: 5.0, y1: 700.0 };
        p.boxes[10] = Rect { x0: 0.0, y0: 490.0, x1: 5.0, y1: 500.0 };
        let e = wanted(vec![entry("1  First\nthings", 0, 1, None), entry("2 Second things", 0, 2, None), entry("Unnamed", 1, 3, Some(520.0)), entry("Fig\u{fb01}", 2, 4, None), entry("Deep", 3, 4, None), entry("Nowhere", 0, 9, None), entry(" ", 0, 1, None)], 4);
        assert_eq!(e.len(), 4);
        let v = placed(&e, &s, |n| (n == 3).then_some(&p));
        assert_eq!(brief(&v), [row("1 First things", 0, 1, 0), row("2 Second things", 0, 2, 10), row("Unnamed", 1, 3, 10), row("Figfi", 2, 4, 0)]);
        assert_eq!(brief(&by_page(&e))[2], row("Unnamed", 1, 3, 0));
        // Only deep ones: kept after all, and one is none.
        assert_eq!(wanted(vec![entry("a", 4, 1, None), entry("b", 5, 1, None)], 1).len(), 2);
        assert!(wanted(vec![entry("a", 0, 1, None)], 1).is_empty());
    }

    /// Invented pages with every awkward kind of contents line a real book had.
    fn textbook() -> Vec<Sentence> {
        book(&[
            (3, true, "Contents"),
            (3, false, "Preface . . . . . . . . . . . . viii"),
            (3, false, "1 The Learning Problem 1"),
            (3, false, "1.1 Learning . . . . . . . . . . 2"),
            (3, false, "1.2 E\u{fb03}ciency of Things . . . . 3"),
            (3, false, "1.3 Summary . . . . . . . . . . 4"),
            (3, true, "I Tabular Methods 5"),
            (4, false, "\u{2217}2.1 The Markov Property . . . . . 6"),
            (4, false, "2.2 Variable \u{3bb}. . . . . . . . . . . 6"),
            (4, false, "2.3 Control without Starts . . . 7"),
            (4, false, "\u{2217}2.4 Sampling on Truncated Returns . . . 8"),
            (4, false, "2.5 Lost Forever . . . . . . . . 9"),
            (4, false, "2.6 Summary . . . . . . . . . . 9"),
            (4, false, "References 10"),
            (5, true, "Preface"),
            (5, false, "Some words about 1.1 and summary."),
            (11, true, "Chapter 1"),
            (11, true, "The Learning Problem"),
            (12, true, "1.1 Learning"),
            (12, false, "Learning is this."),
            (13, true, "1.2 E\u{fb03}ciency of Things"),
            (14, true, "1.3 Summary"),
            (15, true, "Part I"),
            (15, true, "Tabular Methods"),
            (16, false, "\u{2217}2.1 The Markov Property"),
            (16, true, "2.2 Variable \u{3bb}"),
            (17, true, "Control without Starts"),
            (18, false, "An end."),
            (18, false, "\u{2217}2.4"),
            (18, true, "turns"),
            (18, true, "Sampling on Truncated Re-"),
            (19, true, "2.6 Summary"),
            (20, true, "References"),
        ])
    }

    #[test]
    fn contents_pages_are_matched_to_the_text() {
        let s = textbook();
        let (source, v) = make(&[], &s, 20, no_page);
        assert_eq!(source, Source::Contents);
        let want = [
            row("Preface", 0, 5, 0),
            row("1 The Learning Problem", 0, 11, 0),
            row("1.1 Learning", 1, 12, 0),
            row("1.2 Efficiency of Things", 1, 13, 0),
            row("1.3 Summary", 1, 14, 0),
            row("I Tabular Methods", 0, 15, 0),
            row("2.1 The Markov Property", 1, 16, 0),
            row("2.2 Variable \u{3bb}", 1, 16, 10),
            row("2.3 Control without Starts", 1, 17, 0),
            // The number set alone, and the two halves of the broken heading.
            row("2.4 Sampling on Truncated Returns", 1, 18, 10),
            // Not in the text: its printed page, shifted as the others are.
            row("2.5 Lost Forever", 1, 19, 0),
            row("2.6 Summary", 1, 19, 0),
            row("References", 0, 20, 0),
        ];
        assert_eq!(brief(&v), want);
    }

    #[test]
    fn a_mention_of_contents_is_not_a_contents_page() {
        let mut lines = vec![(1, true, "A Paper"), (1, true, "Contents"), (1, false, "The contents of the box were 12"), (1, true, "1 Introduction"), (2, true, "2 Method"), (3, true, "3 Results"), (4, true, "References")];
        lines.extend([(4, false, "Smith, J. A study of things, 1990."), (4, false, "Jones, K. Another, 12."), (4, false, "Journal of Results, 4: 33.")]);
        let (source, v) = make(&[], &book(&lines), 4, no_page);
        assert_eq!(source, Source::Headings);
        assert_eq!(v.len(), 4);
        // A list that names nothing found later is not believed either.
        let mut lines = vec![(1, true, "Contents")];
        lines.extend([(1, false, "Apples 3"), (1, false, "Pears 4"), (1, false, "Plums 5"), (1, false, "Figs 6"), (1, false, "Dates 7"), (2, false, "Fruit is good.")]);
        assert_eq!(make(&[], &book(&lines), 9, no_page).0, Source::Nothing);
    }

    #[test]
    fn headings_stand_in_when_there_is_nothing_else() {
        let numbered = book(&[(1, true, "A Great Paper"), (1, true, "Abstract"), (1, false, "1 We do not count this."), (1, true, "1 Introduction"), (2, true, "2 Method"), (2, true, "2.1 Details"), (2, true, "Optimal action"), (3, true, "3 x = 4"), (3, true, "References")]);
        let v = make(&[], &numbered, 3, no_page).1;
        assert_eq!(v.iter().map(|s| (s.title.as_str(), s.level)).collect::<Vec<_>>(), [("Abstract", 0), ("1 Introduction", 0), ("2 Method", 0), ("2.1 Details", 1), ("References", 0)]);
        let chapters = book(&[(1, true, "Part I"), (1, true, "Beginnings"), (2, true, "Chapter 1"), (2, true, "The Start"), (3, true, "Tile Coding"), (3, true, "(a) = 3")]);
        let v = make(&[], &chapters, 3, no_page).1;
        assert_eq!(brief(&v), [row("Part I Beginnings", 0, 1, 0), row("1 The Start", 0, 2, 0), row("Tile Coding", 0, 3, 0)]);
        assert!(make(&[], &book(&[(1, true, "Only One")]), 1, no_page).1.is_empty());
    }

    #[test]
    fn equal_titles_on_one_page_are_kept_apart() {
        let s = book(&[(1, true, "Results"), (1, false, "Words."), (1, true, "Results"), (2, true, "End")]);
        let mut p = Page { number: 1, width: 600.0, height: 800.0, text: vec![0; 30], boxes: vec![Rect::default(); 30], dropped: 0, small: vec![] };
        for (i, top) in [(0, 700.0), (10, 500.0), (20, 300.0)] {
            p.boxes[i] = Rect { x0: 0.0, y0: top - 10.0, x1: 5.0, y1: top };
        }
        let page = |n: usize| (n == 1).then_some(&p);
        for y in [[Some(700.0), Some(300.0)], [None, None]] {
            let e = [entry("Results", 0, 1, y[0]), entry("Results", 0, 1, y[1]), entry("End", 0, 2, None)];
            let v = placed(&e, &s, page);
            assert_eq!((v[0].at.at, v[1].at.at), (0, 20));
            assert_eq!(place_one(&e, 1, &s, Some(&p)), Some(Pos { page: 1, at: 20 }));
            // Stepping: each is its own, before and after the layout is whole.
            assert_eq!((holding(&v, v[0].at), holding(&v, v[1].at)), (Some(0), Some(1)));
            let early = by_page(&e);
            assert_eq!((same(&early, 0, &v), same(&early, 1, &v), same(&early, 2, &v)), (Some(0), Some(1), Some(2)));
        }
        // Pointed at the lower one first, each still gets the nearer.
        let e = [entry("Results", 0, 1, Some(300.0)), entry("Results", 0, 1, Some(700.0))];
        assert_eq!(place_one(&e, 0, &s, Some(&p)), Some(Pos { page: 1, at: 20 }));
        assert_eq!(place_one(&e, 1, &s, Some(&p)), Some(Pos { page: 1, at: 0 }));
    }

    #[test]
    fn a_page_with_nothing_to_read_lands_further_on() {
        // Sentences begin on pages 1 and 4; pages 2, 3 and 5 are pictures.
        let begins = [1, 4];
        let find = |p: Pos| begins.iter().position(|&b| b == p.page);
        let go = |page, ready: usize| landing(Pos { page, at: 0 }, 5, |n| n <= ready, find, |i| begins[i]);
        assert_eq!(go(1, 5), Landing::At(0));
        assert_eq!(go(2, 5), Landing::At(1));
        assert_eq!(go(2, 1), Landing::Wait(2));
        assert_eq!(go(2, 3), Landing::Wait(4));
        assert_eq!(go(5, 5), Landing::Nowhere);
    }

    #[test]
    fn a_running_header_is_one_tick() {
        let mut lines = vec![];
        for page in 1..=40 {
            lines.push((page, true, "My Book Title"));
        }
        lines.push((40, true, "Closing Words"));
        let v = make(&[], &book(&lines), 40, no_page).1;
        assert_eq!(brief(&v), [row("My Book Title", 0, 1, 0), row("Closing Words", 0, 40, 10)]);
        assert_eq!(tidy("\u{2217}3.5 The \u{2217}Property"), "3.5 The \u{2217}Property");
        assert_eq!((tidy("** Stars"), tidy("* * *")), ("Stars".into(), "* * *".into()));
    }

    #[test]
    fn a_place_is_in_the_last_section_begun() {
        let v = by_page(&[entry("a", 0, 2, None), entry("b", 0, 5, None)]);
        for (page, want) in [(1, None), (2, Some(0)), (4, Some(0)), (5, Some(1)), (90, Some(1))] {
            assert_eq!(holding(&v, Pos { page, at: 0 }), want);
        }
    }

    #[test]
    fn ticks_fit_and_every_section_can_be_reached() {
        for n in [2, 14, 130, 2000] {
            for room in [1.0, 40.0, 370.0, 900.0] {
                let c = Column::fit(n, room);
                assert!(c.height() <= room + 1e-9 && c.apart <= APART);
                assert!((0..n).all(|i| c.at(c.y(i)) == i), "{n} {room}");
                assert_eq!((c.at(-5.0), c.at(1e9)), (0, n - 1));
                let levels: Vec<u8> = (0..n).map(|i| u8::from(i % 9 != 0)).collect();
                let drawn = c.drawn(&levels, Some(1), Some(n - 1));
                assert!(drawn.contains(&1) && drawn.contains(&(n - 1)));
                if c.apart < CROWDED {
                    assert!(drawn.len() <= (room / CROWDED) as usize + 3);
                } else {
                    assert_eq!(drawn.len(), n);
                }
            }
        }
        assert_eq!(Column::fit(14, 0.0).at(3.0), 0);
        assert_eq!(Column::fit(0, 100.0).height(), 0.0);
    }

    #[test]
    fn a_list_scrolls_only_to_keep_the_pointed_row_in_view() {
        assert_eq!(scrolled_to(100, 14, 5, 0), 0);
        assert_eq!(scrolled_to(100, 14, 13, 0), 1);
        assert_eq!(scrolled_to(100, 14, 30, 40), 29);
        assert_eq!(scrolled_to(100, 14, 99, 0), 86);
        assert_eq!(scrolled_to(3, 14, 2, 0), 0);
        assert_eq!(scrolled_to(10, 1, 4, 0), 4);
    }

    #[test]
    fn a_wheel_clicks_once_and_a_trackpad_by_the_distance() {
        assert_eq!(notches(0.0, 0.1, false), (1, 0.0));
        assert_eq!(notches(0.0, -10.0, false), (-1, 0.0));
        assert_eq!(notches(0.0, 0.0, false), (0, 0.0));
        assert_eq!(notches(10.0, 3.0, true), (1, 1.0));
        assert_eq!(notches(0.0, -30.0, true), (-2, -6.0));
        assert_eq!(notches(5.0, 2.0, true), (0, 7.0));
    }

    #[test]
    fn hostile_files_are_dealt_with_quickly() {
        let started = Instant::now();
        let many: Vec<(usize, bool, &str)> = (0..500_000).map(|i| (1 + i / 1000, i % 3 == 0, if i % 2 == 0 { "1.1 Summary" } else { "Summary 4" })).collect();
        let mut s = book(&many);
        let v = make(&[], &s, 500, no_page).1;
        assert!(v.len() <= MOST);
        // Contents that go on for ever.
        s[0].show = "Contents".into();
        assert!(make(&[], &s, 500, no_page).1.len() <= MOST);
        let e: Vec<Entry> = (0..100_000).map(|i| entry("Summary", 0, 1 + i % 500, Some(1.0))).collect();
        let e = wanted(e, 500);
        assert_eq!(e.len(), MOST);
        assert!(placed(&e, &s, no_page).len() <= MOST);
        assert!(tidy(&"long ".repeat(100_000)).chars().count() <= TITLE + 1);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }
}
