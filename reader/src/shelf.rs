//! What the home page has to show: the library and Raindrop joined into one list, what opening an
//! entry does, and the ways of narrowing it. Plain data and plain functions.

use crate::article;
use crate::library::{self, ARTICLE, Book, folded};
use crate::raindrop::{Folder, Snapshot};
use std::collections::{HashMap, HashSet};

/// Progress from which something counts as finished.
const FINISHED: f64 = 0.99;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum From {
    Raindrop,
    Here,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Article,
    Book,
    Link,
    Video,
    Picture,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Raindrop's number; None for what is only here.
    pub raindrop: Option<i64>,
    /// Milliseconds since 1970 when last opened; 0 if never.
    pub opened: u64,
    pub from: From,
    pub kind: Kind,
    pub title: String,
    /// The site of a link, the file's name of a book.
    pub detail: String,
    pub tags: Vec<String>,
    pub starred: bool,
    /// The Raindrop folder; -1 for Unsorted, None for what is only here.
    pub folder: Option<i64>,
    /// An address for Raindrop's; empty for none. A book's picture is found by `book`.
    pub cover: String,
    /// The library's id.
    pub book: Option<String>,
    pub link: String,
    pub progress: f64,
    pub begun: bool,
    /// Milliseconds since 1970 when saved.
    pub added: u64,
    /// Title, site, tags, excerpt and note, without case or accents.
    pub search: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    /// Newest first.
    pub entries: Vec<Entry>,
    pub folders: Vec<Folder>,
    local: bool,
}

/// "2026-12-01T10:20:30.000Z" as milliseconds since 1970; 0 for what is not such a time.
fn millis(t: &str) -> u64 {
    let n = |at: usize, len: usize| t.get(at..at + len).and_then(|s| s.parse::<u64>().ok());
    (|| {
        let (y, m, d) = (n(0, 4)?, n(5, 2)?, n(8, 2)?);
        if y < 1970 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        // Days since 1970, counting the year from March so that the leap day is last.
        let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
        let days = y * 365 + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468;
        Some((days * 86_400 + n(11, 2)? * 3600 + n(14, 2)? * 60 + n(17, 2)?) * 1000)
    })()
    .unwrap_or(0)
}

fn searchable(parts: &[&str], tags: &[String]) -> String {
    let mut all = parts.join("\n");
    for t in tags {
        all.push('\n');
        all.push_str(t);
    }
    folded(&all)
}

/// The library's id for an article at this link, if it were one.
fn article_at(link: &str, local: bool) -> Option<String> {
    article::normalise(link, local).ok().map(|l| library::article_id(&l.url))
}

/// `local` lets a test run's links to this Mac count as articles, as `add_link` does there.
pub fn make(books: &[Book], snapshot: Option<&Snapshot>, local: bool) -> Shelf {
    let articles: HashMap<&str, &Book> = books.iter().filter(|b| b.extension == ARTICLE).map(|b| (b.id.as_str(), b)).collect();
    let mut joined = HashSet::new();
    let mut entries = vec![];
    for i in snapshot.iter().flat_map(|s| &s.items) {
        let book = article_at(&i.link, local).and_then(|id| articles.get(id.as_str()).copied());
        if let Some(b) = book {
            joined.insert(b.id.as_str());
        }
        let kind = match (book, i.kind.as_str()) {
            (Some(_), _) | (None, "article") => Kind::Article,
            (None, "link") => Kind::Link,
            (None, "video") => Kind::Video,
            (None, "image") => Kind::Picture,
            _ => Kind::Other,
        };
        let title = if !i.title.trim().is_empty() { i.title.clone() } else if !i.domain.is_empty() { i.domain.clone() } else { "Untitled".into() };
        entries.push(Entry {
            raindrop: Some(i.id),
            opened: book.map_or(0, |b| b.opened),
            from: if book.is_some() { From::Both } else { From::Raindrop },
            kind,
            search: searchable(&[&title, &i.domain, &i.excerpt, &i.note], &i.tags),
            title,
            detail: i.domain.clone(),
            tags: i.tags.clone(),
            starred: i.starred,
            folder: Some(i.folder),
            cover: i.cover.clone(),
            book: book.map(|b| b.id.clone()),
            link: i.link.clone(),
            progress: book.map_or(0.0, |b| b.progress),
            begun: book.is_some_and(|b| b.opened > 0),
            added: millis(&i.created),
        });
    }
    for b in books.iter().filter(|b| !joined.contains(b.id.as_str())) {
        let title = b.shown_title();
        let detail = if b.extension == ARTICLE { b.site.clone() } else { b.name.clone() };
        entries.push(Entry {
            raindrop: None,
            opened: b.opened,
            from: From::Here,
            kind: if b.extension == ARTICLE { Kind::Article } else { Kind::Book },
            search: searchable(&[&title, &detail], &[]),
            title,
            detail,
            tags: vec![],
            starred: false,
            folder: None,
            cover: String::new(),
            book: Some(b.id.clone()),
            link: b.url.clone(),
            progress: b.progress,
            begun: b.opened > 0,
            added: b.added,
        });
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.added));
    Shelf { entries, folders: snapshot.map_or_else(Vec::new, |s| s.folders.clone()), local }
}

impl Entry {
    /// What stays its own across pulls.
    pub fn key(&self) -> String {
        match (self.raindrop, &self.book) {
            (Some(id), _) => format!("r{id}"),
            (None, book) => format!("b{}", book.as_deref().unwrap_or("")),
        }
    }
}

// ---- Opening ----

#[derive(Clone, Debug, PartialEq)]
pub enum Open {
    /// The library's copy.
    Book(String),
    /// Try it as an article; if it is not one, the browser.
    Fetch(String),
    Browser(String),
    Nothing,
}

/// `refused` are links that turned out not to be articles.
pub fn open(e: &Entry, refused: &HashSet<String>, local: bool) -> Open {
    if let Some(id) = &e.book {
        return Open::Book(id.clone());
    }
    // Only http and https ever leave this program.
    let web = article::web_address(&e.link);
    if matches!(e.kind, Kind::Article | Kind::Link) && !refused.contains(&e.link) && article::normalise(&e.link, local).is_ok() {
        return Open::Fetch(e.link.clone());
    }
    if web { Open::Browser(e.link.clone()) } else { Open::Nothing }
}

// ---- Narrowing ----

#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    All,
    Unsorted,
    Starred,
    /// Begun and not finished.
    Reading,
    /// With its subfolders.
    Folder(i64),
    Here,
    Tag(String),
    Kind(Kind),
}

impl Shelf {
    /// The folders as a tree read from the top: each with its depth, siblings by Raindrop's order.
    /// One whose parent is missing stands at the top, and so does one of a loop, once.
    pub fn tree(&self) -> Vec<(usize, &Folder)> {
        let ids: HashSet<i64> = self.folders.iter().map(|f| f.id).collect();
        let mut sorted: Vec<&Folder> = self.folders.iter().collect();
        sorted.sort_by(|a, b| b.sort.cmp(&a.sort).then_with(|| a.title.cmp(&b.title)));
        let mut under: HashMap<i64, Vec<&Folder>> = HashMap::new();
        let mut tops = vec![];
        for f in &sorted {
            match f.parent.filter(|p| ids.contains(p) && *p != f.id) {
                Some(p) => under.entry(p).or_default().push(f),
                None => tops.push(*f),
            }
        }
        let (mut out, mut seen) = (vec![], HashSet::new());
        // The loops, which hang from no top, come after what does.
        for start in tops.into_iter().chain(sorted.iter().copied()) {
            let mut todo = vec![(0, start)];
            while let Some((depth, f)) = todo.pop() {
                if seen.insert(f.id) {
                    out.push((depth, f));
                    todo.extend(under.get(&f.id).into_iter().flatten().rev().map(|c| (depth + 1, *c)));
                }
            }
        }
        out
    }

    fn within(&self, folder: i64) -> HashSet<i64> {
        let mut under: HashMap<i64, Vec<i64>> = HashMap::new();
        for f in &self.folders {
            if let Some(p) = f.parent {
                under.entry(p).or_default().push(f.id);
            }
        }
        let mut all = HashSet::new();
        let mut todo = vec![folder];
        while let Some(f) = todo.pop() {
            if all.insert(f) {
                todo.extend(under.get(&f).into_iter().flatten());
            }
        }
        all
    }

    /// The entries under `filter` that have every word of `query`, by their places.
    pub fn filter(&self, filter: &Filter, query: &str) -> Vec<usize> {
        let folded = folded(query);
        let words: Vec<&str> = folded.split_whitespace().collect();
        let within = match filter {
            Filter::Folder(f) => self.within(*f),
            _ => HashSet::new(),
        };
        // What is in a folder that is not known can still be found, under Unsorted.
        let known: HashSet<i64> = self.folders.iter().map(|f| f.id).collect();
        let fits = |e: &Entry| match filter {
            Filter::All => true,
            Filter::Unsorted => e.folder.is_some_and(|f| !known.contains(&f)),
            Filter::Starred => e.starred,
            Filter::Reading => e.begun && e.progress < FINISHED,
            Filter::Folder(_) => e.folder.is_some_and(|f| within.contains(&f)),
            Filter::Here => e.from == From::Here,
            Filter::Tag(t) => e.tags.iter().any(|x| x == t),
            Filter::Kind(k) => e.kind == *k,
        };
        (0..self.entries.len()).filter(|&i| fits(&self.entries[i]) && words.iter().all(|w| self.entries[i].search.contains(w))).collect()
    }

    /// Every tag with how many entries have it, the most used first.
    pub fn tags(&self) -> Vec<(&str, usize)> {
        let mut count: HashMap<&str, usize> = HashMap::new();
        for t in self.entries.iter().flat_map(|e| &e.tags) {
            *count.entry(t).or_default() += 1;
        }
        let mut all: Vec<_> = count.into_iter().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        all
    }

    /// As text, for test runs: the folders, the tags, then the entries shown with their numbers.
    pub fn text(&self, shown: &[usize], refused: &HashSet<String>) -> String {
        let mut out = String::new();
        for (depth, f) in self.tree() {
            out += &format!("folder {}{} #{} ({})\n", "  ".repeat(depth), f.title, f.id, f.count);
        }
        for (t, n) in self.tags() {
            out += &format!("tag {t} ({n})\n");
        }
        out += &format!("{} of {} entries\n", shown.len(), self.entries.len());
        for &i in shown {
            let e = &self.entries[i];
            let how = match open(e, refused, self.local) {
                Open::Book(_) => "local",
                Open::Fetch(_) => "fetch",
                Open::Browser(_) => "browser",
                Open::Nothing => "nothing",
            };
            let star = if e.starred { " *" } else { "" };
            out += &format!("{i} {:?} {:?} {how}{star} {:.0}% [{}] {} | {} | {}\n", e.from, e.kind, e.progress * 100.0, e.folder.map_or(String::new(), |f| f.to_string()), e.title, e.detail, e.link);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raindrop::Item;

    fn item(id: i64, link: &str, kind: &str) -> Item {
        Item { id, title: format!("Item {id}"), link: link.into(), kind: kind.into(), folder: -1, created: format!("2026-01-{:02}T00:00:00.000Z", id), ..Item::default() }
    }

    fn book(url: &str, extension: &str, opened: u64, progress: f64) -> Book {
        let id = library::article_id(url);
        Book { id, extension: extension.into(), title: format!("Book {url}"), name: "n.pdf".into(), pages: 1, added: 5, opened, position: None, progress, missing: false, url: if extension == ARTICLE { url.into() } else { String::new() }, site: "s".into(), minutes: 3 }
    }

    #[test]
    fn times() {
        assert_eq!(millis("1970-01-01T00:00:00.000Z"), 0);
        assert_eq!(millis("2024-03-01T00:00:01.000Z"), 1_709_251_201_000);
        assert_eq!(millis("2026-12-25T12:00:00.000Z"), 1_798_200_000_000);
        for bad in ["", "x", "2024", "1969-01-01T00:00:00Z", "2024-99-01T00:00:00Z"] {
            assert_eq!(millis(bad), 0, "{bad}");
        }
    }

    #[test]
    fn joins_and_opens() {
        let books = [book("https://a.example.com/x", ARTICLE, 1, 0.5), book("https://b.example.com/", ARTICLE, 0, 0.0), book("pdf", "pdf", 1, 1.0)];
        let items = vec![
            item(1, "http://a.example.com/x?utm_source=z#top", "link"),
            item(2, "https://c.example.com/", "article"),
            item(3, "https://v.example.com/w", "video"),
            item(4, "javascript:alert(1)", "link"),
            item(5, "file:///etc/passwd", "document"),
            item(6, "http://192.168.1.1/", "document"),
        ];
        let shelf = make(&books, Some(&Snapshot { items, ..Snapshot::default() }), false);
        let find = |title: &str| shelf.entries.iter().find(|e| e.title == title).unwrap();
        let a = find("Item 1");
        assert_eq!((a.from, a.kind, a.progress, a.begun), (From::Both, Kind::Article, 0.5, true));
        assert_eq!(shelf.entries.len(), 8);
        assert_eq!(shelf.entries.iter().filter(|e| e.from == From::Here).count(), 2);
        let none = HashSet::new();
        assert_eq!(open(a, &none, false), Open::Book(books[0].id.clone()));
        assert_eq!(open(find("Item 2"), &none, false), Open::Fetch("https://c.example.com/".into()));
        assert_eq!(open(find("Item 2"), &HashSet::from(["https://c.example.com/".to_string()]), false), Open::Browser("https://c.example.com/".into()));
        assert_eq!(open(find("Item 3"), &none, false), Open::Browser("https://v.example.com/w".into()));
        assert_eq!(open(find("Item 4"), &none, false), Open::Nothing);
        assert_eq!(open(find("Item 5"), &none, false), Open::Nothing);
        assert_eq!(open(find("Item 6"), &none, false), Open::Browser("http://192.168.1.1/".into()));
        assert_eq!(shelf.filter(&Filter::Reading, ""), [shelf.entries.iter().position(|e| e.title == "Item 1").unwrap()]);
        assert_eq!(shelf.filter(&Filter::Here, "").len(), 2);
        assert_eq!(shelf.filter(&Filter::Kind(Kind::Book), "").len(), 1);
        // With no Raindrop, the library alone.
        assert_eq!(make(&books, None, false).entries.len(), 3);
    }

    #[test]
    fn folders_tags_and_search() {
        let folder = |id, parent, sort| Folder { id, parent, sort, title: format!("f{id}"), ..Folder::default() };
        // 1 > 2 > 3; 4 has no such parent; 5 and 6 are each other's.
        let folders = vec![folder(3, Some(2), 0), folder(1, None, 1), folder(2, Some(1), 0), folder(4, Some(99), 0), folder(5, Some(6), 0), folder(6, Some(5), 0)];
        let items: Vec<Item> = (1..=7)
            .map(|n| Item { folder: if n == 7 { 42 } else { n }, starred: n == 2, tags: if n < 3 { vec!["maps".into()] } else { vec![] }, excerpt: if n == 3 { "Über den Fluß, a RIVER".into() } else { String::new() }, ..item(n, "https://x.example.com/", "link") })
            .collect();
        let shelf = make(&[], Some(&Snapshot { items, folders, ..Snapshot::default() }), false);
        let tree: Vec<(usize, i64)> = shelf.tree().iter().map(|(d, f)| (*d, f.id)).collect();
        assert_eq!(tree, [(0, 1), (1, 2), (2, 3), (0, 4), (0, 5), (1, 6)]);
        let ids = |f: Filter, q: &str| {
            let mut v: Vec<i64> = shelf.filter(&f, q).iter().map(|&i| shelf.entries[i].title[5..].parse().unwrap()).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(ids(Filter::All, ""), [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(ids(Filter::Folder(1), ""), [1, 2, 3]);
        assert_eq!(ids(Filter::Folder(5), ""), [5, 6]);
        assert_eq!(ids(Filter::Unsorted, ""), [7]);
        assert_eq!(ids(Filter::Starred, ""), [2]);
        assert_eq!(ids(Filter::Tag("maps".into()), ""), [1, 2]);
        assert_eq!(ids(Filter::All, "  uber   river "), [3]);
        assert_eq!(ids(Filter::All, "river nothing"), Vec::<i64>::new());
        assert_eq!(ids(Filter::Folder(1), "maps item"), [1, 2]);
        assert_eq!(shelf.tags(), [("maps", 2)]);
    }

    /// Times for the report: `cargo test --release ten_thousand -- --nocapture`.
    #[test]
    fn ten_thousand_are_quick() {
        use crate::raindrop::{self, tests as fake};
        use std::time::Instant;
        for count in [1234, 10_000] {
            let server = fake::fake(&format!("many-{count}"), "");
            let timing = raindrop::Timing { a_minute: 100_000, ..raindrop::Timing::default() };
            let mut api = raindrop::Api::new(Some(&server.base), raindrop::Token::new(fake::TOKEN).unwrap(), timing).unwrap();
            let t = Instant::now();
            let snapshot = api.pull(None, &|| false).unwrap();
            let pulled = t.elapsed();
            let dir = library::tests::scratch(&format!("raindrop-{count}"));
            let t = Instant::now();
            raindrop::store(&dir, &snapshot).unwrap();
            let stored = t.elapsed();
            let t = Instant::now();
            assert!(raindrop::load(&dir).is_some());
            let loaded = t.elapsed();
            let t = Instant::now();
            let shelf = make(&[], Some(&snapshot), false);
            let made = t.elapsed();
            let t = Instant::now();
            let found = shelf.filter(&Filter::All, "uber bridges cafe 77").len();
            let searched = t.elapsed();
            eprintln!("{count}: pull {pulled:?}, store {stored:?}, load {loaded:?}, shelf {made:?}, search {searched:?} ({found} found), cache {} KB", std::fs::metadata(dir.join("raindrop.json")).unwrap().len() / 1024);
            assert_eq!(shelf.entries.len(), count);
            assert!(searched.as_millis() < 100 && made.as_millis() < 1000);
        }
    }
}
