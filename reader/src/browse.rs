//! What the home page shows for the view it is on: the sidebar's rows, the cards and their order,
//! the words on them, their menus and what is remembered. All plain data and plain functions.

use crate::raindrop::State;
use crate::shelf::{Entry, Filter, From, Kind, Open, Shelf};
use crate::theme;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

/// Progress from which something counts as finished.
const FINISHED: f64 = 0.99;
/// Tags shown before "more".
pub const TAGS_FIRST: usize = 20;
/// Narrower than this the sidebar is not beside the content.
pub const DOCK_FROM: f64 = 720.0;

// ---- What is remembered ----

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub view: Filter,
    pub kind: Option<Kind>,
    pub list: bool,
    /// Folders folded or unfolded here, against how Raindrop has them.
    pub toggled: BTreeSet<i64>,
    pub hidden: bool,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs { view: Filter::All, kind: None, list: false, toggled: BTreeSet::new(), hidden: false }
    }
}

impl Prefs {
    /// The view and kind are for this run only; the looks are kept.
    pub fn save(&self) -> String {
        json!({"list": self.list, "toggled": self.toggled, "hidden": self.hidden}).to_string()
    }

    pub fn load(text: &str) -> Prefs {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        Prefs {
            list: v["list"].as_bool() == Some(true),
            hidden: v["hidden"].as_bool() == Some(true),
            toggled: v["toggled"].as_array().into_iter().flatten().filter_map(Value::as_i64).take(10_000).collect(),
            ..Prefs::default()
        }
    }
}

/// The view as it can still be shown: a folder or tag that is gone, or a view of Raindrop's when
/// there is none, is All.
pub fn valid(view: &Filter, shelf: &Shelf, connected: bool) -> Filter {
    let fine = match view {
        Filter::Folder(f) => connected && shelf.folders.iter().any(|x| x.id == *f),
        Filter::Tag(t) => connected && shelf.entries.iter().any(|e| e.tags.iter().any(|x| x == t)),
        Filter::Unsorted | Filter::Starred => connected,
        Filter::All | Filter::Reading | Filter::Here => true,
        Filter::Kind(_) => false,
    };
    if fine { view.clone() } else { Filter::All }
}

// ---- The cards ----

fn recent(e: &Entry) -> u64 {
    e.opened.max(e.added)
}

/// The entries to show, in order, and the kinds there are to choose from.
pub fn shown(shelf: &Shelf, view: &Filter, kind: Option<Kind>, query: &str) -> (Vec<usize>, Vec<Kind>) {
    let mut found = shelf.filter(view, query);
    let kinds: Vec<Kind> = [Kind::Article, Kind::Book, Kind::Link, Kind::Video, Kind::Picture].into_iter().filter(|&k| found.iter().any(|&i| shelf.entries[i].kind == k)).collect();
    found.retain(|&i| kind.is_none_or(|k| shelf.entries[i].kind == k));
    // Raindrop's own groups go by when a thing was saved; the rest by when it was last in hand.
    // The shelf is newest saved first already.
    if matches!(view, Filter::All | Filter::Reading | Filter::Here) {
        found.sort_by_key(|&i| std::cmp::Reverse(recent(&shelf.entries[i])));
    }
    (found, kinds)
}

/// What to carry on with, above the grid: in All and Reading only, and not while searching.
pub fn continuing(shelf: &Shelf, view: &Filter, query: &str, missing: impl Fn(&Entry) -> bool) -> Option<usize> {
    if !matches!(view, Filter::All | Filter::Reading) || !query.trim().is_empty() {
        return None;
    }
    let fits = |e: &Entry| e.begun && !missing(e) && (*view == Filter::All || e.progress < FINISHED);
    (0..shelf.entries.len()).filter(|&i| fits(&shelf.entries[i])).max_by_key(|&i| (shelf.entries[i].opened, std::cmp::Reverse(i)))
}

pub fn title(view: &Filter, shelf: &Shelf) -> String {
    match view {
        Filter::All | Filter::Kind(_) => "Library".into(),
        Filter::Unsorted => "Unsorted".into(),
        Filter::Starred => "Starred".into(),
        Filter::Reading => "Reading".into(),
        Filter::Here => "Only here".into(),
        Filter::Tag(t) => format!("#{t}"),
        Filter::Folder(f) => shelf.folders.iter().find(|x| x.id == *f).map_or_else(|| "Folder".into(), |x| x.title.clone()),
    }
}

pub fn chip(kind: Option<Kind>) -> &'static str {
    match kind {
        None => "Everything",
        Some(Kind::Article) => "Articles",
        Some(Kind::Book) => "Books",
        Some(Kind::Link) => "Links",
        Some(Kind::Video) => "Videos",
        Some(Kind::Picture) => "Pictures",
        Some(Kind::Other) => "Other",
    }
}

pub fn nothing(view: &Filter, query: &str) -> &'static str {
    if !query.trim().is_empty() {
        return "Nothing here matches.";
    }
    match view {
        Filter::All | Filter::Kind(_) => "Nothing is saved yet.",
        Filter::Unsorted => "Nothing is unsorted.",
        Filter::Starred => "Nothing is starred.",
        Filter::Reading => "Nothing is half read.",
        Filter::Here => "Nothing is saved only on this Mac.",
        Filter::Folder(_) => "This folder is empty.",
        Filter::Tag(_) => "Nothing has this tag.",
    }
}

/// Whether to offer to look everywhere.
pub fn may_widen(view: &Filter, query: &str, found: usize) -> bool {
    found == 0 && !query.trim().is_empty() && *view != Filter::All
}

/// The small mark on a cover: what can be listened to, watched, or opens in the browser.
pub fn mark(e: &Entry, how: &Open) -> Option<(&'static str, &'static str)> {
    if e.kind == Kind::Video {
        return Some(("play.fill", "Video"));
    }
    match how {
        Open::Fetch(_) => Some(("headphones", "Can be listened to")),
        Open::Book(_) if e.kind == Kind::Article => Some(("headphones", "Can be listened to")),
        Open::Browser(_) => Some(("arrow.up.right", "Opens in browser")),
        _ => None,
    }
}

/// The line under a title. `local` is what the library says of its own copy.
pub fn detail(e: &Entry, how: &Open, local: Option<&str>, fetching: bool) -> String {
    match (how, local) {
        _ if fetching => "Fetching\u{2026}".into(),
        (Open::Book(_), Some(l)) => l.into(),
        (Open::Browser(_), _) if e.detail.is_empty() => "Opens in browser".into(),
        (Open::Browser(_), _) => format!("Opens in browser \u{b7} {}", e.detail),
        (Open::Nothing, _) => "Cannot be opened".into(),
        _ => e.detail.clone(),
    }
}

/// What a finished Connect says: nothing to close the panel, or what went wrong. None while it
/// is still on its way.
pub fn connect_answer(state: &State) -> Option<Option<&'static str>> {
    match state {
        State::Connecting | State::Syncing(_) | State::Getting(..) => None,
        State::Kept => Some(None),
        State::Synced(_) => Some(None),
        State::Refused => Some(Some("Raindrop did not accept that token.")),
        State::Offline(_) => Some(Some("Raindrop could not be reached. Check the connection.")),
        State::NotConnected => Some(Some("The Keychain could not be used, so nothing was changed.")),
    }
}

pub const DISCONNECT_EXPLAINED: &str = "This removes the list and the token from this Mac. Raindrop, saved articles and books are left alone.";

// ---- The menus ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Open,
    Browser,
    CopyLink,
    Original,
    Again,
    /// For a link once found not to be an article.
    AsArticle,
    Show,
    Remove,
    RemoveLocal,
}

impl Pick {
    pub fn title(self) -> &'static str {
        match self {
            Pick::Open => "Open",
            Pick::Browser => "Open in Browser",
            Pick::CopyLink => "Copy Link",
            Pick::Original => "Open Original in Browser",
            Pick::Again => "Fetch Again",
            Pick::AsArticle => "Try as Article",
            Pick::Show => "Show in Finder",
            Pick::Remove => "Remove from Library\u{2026}",
            Pick::RemoveLocal => "Remove from This Mac\u{2026}",
        }
    }
}

pub const REMOVE_LOCAL_ASK: &str = "Remove the copy on this Mac of";
pub const REMOVE_LOCAL_EXPLAINED: &str = "Only the article saved on this Mac is moved to the Trash. It stays in Raindrop.";

/// What a card's menu offers. Nothing here changes anything in Raindrop.
pub fn menu(e: &Entry) -> Vec<Pick> {
    match e.from {
        From::Here if e.kind == Kind::Article => vec![Pick::Open, Pick::CopyLink, Pick::Original, Pick::Again, Pick::Show, Pick::Remove],
        From::Here => vec![Pick::Open, Pick::Show, Pick::Remove],
        From::Raindrop => vec![Pick::Open, Pick::Browser, Pick::CopyLink],
        From::Both => vec![Pick::Open, Pick::Browser, Pick::CopyLink, Pick::RemoveLocal],
    }
}

/// The File menu's Raindrop entries that are shown: connect, sync, disconnect.
pub fn file_menu(connected: bool, state: &State) -> [bool; 3] {
    [!connected || *state == State::Refused, connected, connected]
}

// ---- The sidebar ----

#[derive(Clone, Debug, PartialEq)]
pub enum Glyph {
    Symbol(&'static str),
    /// A dot of a folder's colour, "#rrggbb" or empty.
    Dot(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    View {
        view: Filter,
        name: String,
        glyph: Glyph,
        count: usize,
        depth: usize,
        /// Some if it has folders under it: whether they are folded away.
        folded: Option<bool>,
    },
    Heading(&'static str),
    /// Flowing words, then "more" if there are others.
    Tags(Vec<String>, bool),
}

pub fn rows(shelf: &Shelf, connected: bool, toggled: &BTreeSet<i64>, all_tags: bool) -> Vec<Row> {
    let view = |view: Filter, name: &str, symbol, count| Row::View { view, name: name.into(), glyph: Glyph::Symbol(symbol), count, depth: 0, folded: None };
    let count = |f: &Filter| shelf.filter(f, "").len();
    let mut out = vec![view(Filter::All, "All", "tray.full", count(&Filter::All))];
    if connected {
        out.push(view(Filter::Unsorted, "Unsorted", "tray", count(&Filter::Unsorted)));
        out.push(view(Filter::Starred, "Starred", "star", count(&Filter::Starred)));
    }
    out.push(view(Filter::Reading, "Reading", "book", count(&Filter::Reading)));
    let tree = shelf.tree();
    if connected && !tree.is_empty() {
        out.push(Row::Heading("Raindrop folders"));
        // How many entries are in each folder, its subfolders' with it.
        let mut own = std::collections::HashMap::new();
        for e in &shelf.entries {
            if let Some(f) = e.folder {
                *own.entry(f).or_insert(0usize) += 1;
            }
        }
        let mut totals: Vec<usize> = tree.iter().map(|(_, f)| own.get(&f.id).copied().unwrap_or(0)).collect();
        for i in (0..tree.len()).rev() {
            if let Some(parent) = (0..i).rev().find(|&p| tree[p].0 < tree[i].0) {
                totals[parent] += totals[i];
            }
        }
        let mut below = None;
        for (i, (depth, f)) in tree.iter().enumerate() {
            if below.is_some_and(|d| *depth > d) {
                continue;
            }
            let parent = tree.get(i + 1).is_some_and(|n| n.0 > *depth);
            let folded = parent && (f.closed != toggled.contains(&f.id));
            below = folded.then_some(*depth);
            out.push(Row::View { view: Filter::Folder(f.id), name: f.title.clone(), glyph: Glyph::Dot(f.color.clone()), count: totals[i], depth: *depth, folded: parent.then_some(folded) });
        }
    }
    if connected {
        // Set apart, so that it is not taken for a Raindrop folder.
        out.push(Row::Heading("This Mac"));
    }
    out.push(view(Filter::Here, "Only here", "laptopcomputer", count(&Filter::Here)));
    let tags = shelf.tags();
    if connected && !tags.is_empty() {
        out.push(Row::Heading("Tags"));
        let n = if all_tags { tags.len() } else { TAGS_FIRST };
        out.push(Row::Tags(tags.iter().take(n).map(|t| t.0.to_string()).collect(), tags.len() > n));
    }
    out
}

/// Where Up and Down go in a list of `count`.
pub fn step(at: usize, count: usize, down: bool) -> usize {
    if down { (at + 1).min(count.saturating_sub(1)) } else { at.saturating_sub(1) }
}

/// "14:05" from seconds since 1970 and the offset from UTC.
fn clock(t: u64, offset: i64) -> String {
    let local = (t as i64 + offset).rem_euclid(86_400);
    format!("{:02}:{:02}", local / 3600, local / 60 % 60)
}

/// "1,200".
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let grouped: Vec<&str> = s.as_bytes().rchunks(3).rev().filter_map(|c| std::str::from_utf8(c).ok()).collect();
    grouped.join(",")
}

pub fn getting(got: usize, of: usize) -> String {
    let so_far = format!("Getting your Raindrop: {}", thousands(got));
    // A total that cannot be so, or is more than will be listed, is not said.
    if of == 0 || of < got || of > crate::raindrop::MOST_ITEMS { so_far } else { format!("{so_far} of {}", thousands(of)) }
}

pub fn sidebar_title(shown: bool) -> &'static str {
    if shown { "Hide Sidebar" } else { "Show Sidebar" }
}

/// The quiet line at the sidebar's foot; None when not connected.
pub fn foot(state: &State, connected: bool, now: u64, offset: i64) -> Option<String> {
    // These are said whether or not anything is connected yet.
    match state {
        State::Getting(got, of) => return Some(getting(*got, *of)),
        State::Kept => return Some("Token still in the Keychain. Try again".into()),
        _ if !connected => return None,
        _ => {}
    }
    let ago = |t: u64| match now.saturating_sub(t) {
        0..60 => "synced just now".to_string(),
        s @ 60..3600 => format!("synced {} min ago", s / 60),
        _ => format!("synced at {}", clock(t, offset)),
    };
    let rest = match state {
        State::Connecting | State::Syncing(_) => "syncing\u{2026}".into(),
        State::Getting(..) | State::Kept => return None,
        State::Synced(t) => ago(*t),
        State::Offline(Some(t)) => format!("offline, last synced {}", clock(*t, offset)),
        State::Offline(None) => "offline".into(),
        State::Refused => "reconnect".into(),
        State::NotConnected => "not connected, try again".into(),
    };
    Some(format!("Raindrop \u{b7} {rest}"))
}

/// A folder's colour, moved towards white or black until it can be seen on the ground.
pub fn legible(given: &str, ground: u32, otherwise: u32) -> u32 {
    let Some(mut colour) = given.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok()) else { return otherwise };
    let towards: u32 = if theme::light_of(ground) < 0.18 { 0xFF } else { 0 };
    for _ in 0..10 {
        if theme::ratio(colour, ground) >= 3.0 {
            break;
        }
        let [r, g, b] = theme::rgb(colour).map(|v| (u32::from(v) * 3 + towards) / 4);
        colour = r << 16 | g << 8 | b;
    }
    colour
}

/// Whether the sidebar stands beside the content, and whether it is drawn at all.
pub fn sidebar(width: f64, hidden: bool, over: bool) -> (bool, bool) {
    let docked = width >= DOCK_FROM && !hidden;
    (docked, docked || over)
}

/// Links whose pictures are wanted, once each.
pub fn covers_wanted<'a>(near: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    near.filter(|u| !u.is_empty() && seen.insert(*u)).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Book;
    use crate::raindrop::{Folder, Item, Snapshot};
    use crate::shelf;

    fn shelf() -> Shelf {
        let folder = |id, parent, closed, color: &str| Folder { id, parent, closed, title: format!("f{id}"), color: color.into(), sort: -id, ..Folder::default() };
        let folders = vec![folder(1, None, false, "#000001"), folder(2, Some(1), false, ""), folder(3, Some(2), false, ""), folder(4, None, true, ""), folder(5, Some(4), false, "")];
        let items = (1..=30)
            .map(|n| Item { id: n, title: format!("Item {n}"), link: format!("https://h.invalid/{n}"), kind: if n % 2 == 0 { "video".into() } else { "link".into() }, folder: [3, -1, 5, 2][n as usize % 4], tags: vec![format!("t{n:02}")], starred: n == 3, created: format!("2026-01-{n:02}T00:00:00.000Z"), ..Item::default() })
            .collect();
        let books = [Book { id: "b".repeat(64), extension: "pdf".into(), title: "Old but just read".into(), name: "a.pdf".into(), pages: 10, added: 1, opened: u64::MAX / 2, position: None, progress: 0.5, missing: false, url: String::new(), site: String::new(), minutes: 0 }];
        shelf::make(&books, Some(&Snapshot { items, folders, ..Snapshot::default() }), false)
    }

    #[test]
    fn views_order_and_kinds() {
        let s = shelf();
        let (all, kinds) = shown(&s, &Filter::All, None, "");
        assert_eq!(s.entries[all[0]].title, "Old but just read");
        assert_eq!(s.entries[all[1]].title, "Item 30");
        assert_eq!(kinds, [Kind::Book, Kind::Link, Kind::Video]);
        assert_eq!(shown(&s, &Filter::All, Some(Kind::Video), "").0.len(), 15);
        let (folder, kinds) = shown(&s, &Filter::Folder(4), None, "");
        assert_eq!((s.entries[folder[0]].title.as_str(), kinds.len()), ("Item 30", 1));
        assert_eq!(continuing(&s, &Filter::All, "", |_| false), Some(s.entries.iter().position(|e| e.kind == Kind::Book).unwrap()));
        assert_eq!(continuing(&s, &Filter::Starred, "", |_| false), None);
        assert_eq!(continuing(&s, &Filter::All, "x", |_| false), None);
        assert!(may_widen(&Filter::Starred, "zz", 0) && !may_widen(&Filter::All, "zz", 0) && !may_widen(&Filter::Starred, "", 0));
        assert_eq!(valid(&Filter::Folder(9), &s, true), Filter::All);
        assert_eq!(valid(&Filter::Folder(3), &s, true), Filter::Folder(3));
        assert_eq!(valid(&Filter::Folder(3), &s, false), Filter::All);
        assert_eq!(valid(&Filter::Tag("gone".into()), &s, true), Filter::All);
        assert_eq!(title(&Filter::Folder(3), &s), "f3");
    }

    #[test]
    fn sidebar_rows_fold_and_count() {
        let s = shelf();
        let names = |connected, toggled: &[i64], more| -> Vec<String> {
            rows(&s, connected, &toggled.iter().copied().collect(), more)
                .iter()
                .map(|r| match r {
                    Row::View { name, count, depth, folded, .. } => format!("{}{name}:{count}{}", ">".repeat(*depth), folded.map_or("", |f| if f { "+" } else { "-" })),
                    Row::Heading(h) => h.to_string(),
                    Row::Tags(t, more) => format!("tags {}{}", t.len(), if *more { " more" } else { "" }),
                })
                .collect()
        };
        // Folder 4 is closed in Raindrop, so its folder is folded away until opened here.
        assert_eq!(names(true, &[], false), ["All:31", "Unsorted:8", "Starred:1", "Reading:1", "Raindrop folders", "f1:14-", ">f2:14-", ">>f3:7", "f4:8+", "This Mac", "Only here:1", "Tags", "tags 20 more"]);
        assert_eq!(names(true, &[1, 4], true)[5..9], ["f1:14+", "f4:8-", ">f5:8", "This Mac"]);
        assert_eq!(names(true, &[], true).last().unwrap(), "tags 30");
        assert_eq!(names(false, &[], false), ["All:31", "Reading:1", "Only here:1"]);
    }

    #[test]
    fn words_menus_marks() {
        let s = shelf();
        let none = HashSet::new();
        let video = s.entries.iter().find(|e| e.kind == Kind::Video).unwrap();
        let link = s.entries.iter().find(|e| e.kind == Kind::Link).unwrap();
        let book = s.entries.iter().find(|e| e.kind == Kind::Book).unwrap();
        let how = |e| shelf::open(e, &none, false);
        assert_eq!(mark(video, &how(video)).map(|m| m.0), Some("play.fill"));
        assert_eq!(mark(link, &how(link)).map(|m| m.0), Some("headphones"));
        assert_eq!(mark(book, &how(book)), None);
        assert_eq!(detail(link, &how(link), None, false), link.detail);
        assert_eq!(detail(link, &how(link), None, true), "Fetching\u{2026}");
        assert!(detail(video, &how(video), None, false).starts_with("Opens in browser"));
        assert_eq!(detail(book, &how(book), Some("Page 2 of 10"), false), "Page 2 of 10");
        assert_eq!(menu(link), [Pick::Open, Pick::Browser, Pick::CopyLink]);
        let both = Entry { from: From::Both, kind: Kind::Article, ..link.clone() };
        assert_eq!(menu(&both), [Pick::Open, Pick::Browser, Pick::CopyLink, Pick::RemoveLocal]);
        assert_eq!(menu(book), [Pick::Open, Pick::Show, Pick::Remove]);
        let here = Entry { from: From::Here, kind: Kind::Article, ..link.clone() };
        assert_eq!(menu(&here), [Pick::Open, Pick::CopyLink, Pick::Original, Pick::Again, Pick::Show, Pick::Remove]);
        // Nothing that could change Raindrop is offered.
        for e in [link, &both] {
            assert!(menu(e).iter().all(|p| !matches!(p, Pick::Remove | Pick::Again)));
        }
        assert!(Pick::RemoveLocal.title().contains("This Mac") && REMOVE_LOCAL_EXPLAINED.contains("stays in Raindrop"));
        assert_eq!(connect_answer(&State::Connecting), None);
        assert_eq!(connect_answer(&State::Getting(1, 2)), None);
        for of in [0, 50, 20_001] {
            assert_eq!(getting(100, of), "Getting your Raindrop: 100", "{of}");
        }
        assert_eq!(getting(100, 20_000), "Getting your Raindrop: 100 of 20,000");
        assert_eq!(foot(&State::Getting(1200, 10_000), false, 0, 0).unwrap(), "Getting your Raindrop: 1,200 of 10,000");
        assert!(foot(&State::Kept, false, 0, 0).is_some());
        assert_eq!((sidebar_title(true), sidebar_title(false)), ("Hide Sidebar", "Show Sidebar"));
        assert_eq!(connect_answer(&State::Synced(1)), Some(None));
        assert!(connect_answer(&State::Refused).flatten().unwrap().contains("token"));
        assert!(DISCONNECT_EXPLAINED.contains("left alone"));
        assert_eq!(file_menu(false, &State::NotConnected), [true, false, false]);
        assert_eq!(file_menu(true, &State::Synced(1)), [false, true, true]);
        assert_eq!(file_menu(true, &State::Refused), [true, true, true]);
    }

    #[test]
    fn foot_colours_and_prefs() {
        let at = |s: State| foot(&s, true, 100_000, 3600).unwrap();
        assert_eq!(at(State::Synced(99_990)), "Raindrop \u{b7} synced just now");
        assert_eq!(at(State::Synced(99_700)), "Raindrop \u{b7} synced 5 min ago");
        assert_eq!(at(State::Offline(Some(50_700))), "Raindrop \u{b7} offline, last synced 15:05");
        assert_eq!(at(State::Refused), "Raindrop \u{b7} reconnect");
        assert_eq!(foot(&State::Refused, false, 0, 0), None);
        for (given, ground) in [("#000000", 0), ("#1b1b1b", 0), ("#ffffff", 0xE9E2D0), ("#ffff00", 0xE9E2D0)] {
            assert!(theme::ratio(legible(given, ground, 7), ground) >= 3.0, "{given}");
        }
        assert_eq!((legible("#ff0000", 0, 7), legible("", 0, 7), legible("red", 0, 7)), (0xFF0000, 7, 7));
        let p = Prefs { list: true, hidden: true, toggled: [3, 4].into(), ..Prefs::default() };
        assert_eq!(Prefs::load(&p.save()), p);
        assert_eq!(Prefs::load("junk"), Prefs::default());
        assert_eq!((sidebar(800.0, false, false), sidebar(700.0, false, false), sidebar(700.0, false, true), sidebar(900.0, true, false)), ((true, true), (false, false), (false, true), (false, false)));
        assert_eq!((step(0, 5, false), step(4, 5, true), step(2, 5, true)), (0, 4, 3));
        assert_eq!(covers_wanted(["a", "", "a", "b"].into_iter()), ["a", "b"]);
    }

    #[test]
    fn a_token_is_never_taken_for_a_link() {
        let token = "0f3b9c2e-1a4d-4e8b-9c77-5d2a6f1e8b90";
        assert_eq!(crate::home::one_link(token), None);
        assert!(crate::article::normalise(token, false).is_err());
    }
}
