//! The books that have been opened: their copies, the index of them, and where reading got to in
//! each. Files and plain data only, no AppKit.
//!
//! Every change reads the index afresh under a lock, changes that, and writes it back whole, so two
//! copies of the app do not undo each other.

use crate::article::{self, Article};
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::ffi::{CString, c_char, c_int, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The version of the index written.
const VERSION: u64 = 1;
/// The most of a sentence kept to find the place again.
pub const SNIPPET: usize = 80;
/// The kinds of book kept. A PDF is a file and an article a folder. EPUB joins this when it can
/// be read.
pub const EXTENSIONS: [&str; 2] = ["pdf", ARTICLE];
pub const ARTICLE: &str = "article";
/// The most of an article.json that is read.
const ARTICLE_MOST: u64 = 40 << 20;
/// Leftovers of an import this old are cleared away.
const STALE: Duration = Duration::from_secs(3600);

/// Where the library lives, unless `MURMUR_READER_DATA` says otherwise.
pub fn data_dir(given: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>) -> Option<PathBuf> {
    match given.filter(|d| !d.is_empty()) {
        Some(d) => Some(d.into()),
        None => home.map(|h| PathBuf::from(h).join("Library/Application Support/Murmur Reader")),
    }
}

/// Where reading got to. An empty snippet means only the page was being looked at.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub page: usize,
    /// UTF-16 offset in the page's text.
    pub at: usize,
    pub snippet: String,
    /// An article scrolled to here with nothing marked: it is scrolled back to, not marked.
    pub looked: bool,
}

pub fn snippet(sentence: &str) -> String {
    sentence.chars().take(SNIPPET).collect()
}

fn plain(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Which of the sentences starting on the saved page is the saved one: the one with the saved words
/// nearest the saved offset, wherever on the page it now is. None means start at the top of the page.
pub fn restore<'a>(saved: &Saved, on_page: impl IntoIterator<Item = (usize, &'a str)>) -> Option<usize> {
    let want = plain(&saved.snippet);
    if want.is_empty() {
        return None;
    }
    // A very short sentence would be found in too many others.
    let telling = |s: &str| s.chars().count() >= 12;
    let mut best: Option<(u8, usize, usize)> = None;
    for (i, (at, show)) in on_page.into_iter().enumerate() {
        let start = plain(&snippet(show));
        let rank = if start == want {
            0
        } else if telling(&want) && plain(show).contains(&want) {
            1
        } else if telling(&start) && want.starts_with(&start) {
            2
        } else {
            continue;
        };
        let key = (rank, at.abs_diff(saved.at), i);
        best = Some(best.map_or(key, |b| b.min(key)));
    }
    best.map(|b| b.2)
}

const LOOK_BACK: usize = 200;

/// The saved place in a new copy of an article: at the marked sentence if it is still there, else
/// at the nearest one before it that is, else as far through the text. Never back to the start of a
/// long read just because one sentence went.
pub fn carry(saved: &Saved, old: &[(usize, String)], new: &[(usize, String)]) -> Saved {
    let found = |s: &Saved| restore(s, new.iter().map(|(at, show)| (*at, show.as_str())));
    let was = restore(saved, old.iter().map(|(at, show)| (*at, show.as_str()))).unwrap_or_else(|| old.partition_point(|(at, _)| *at <= saved.at).saturating_sub(1));
    let k = found(saved).or_else(|| {
        // Short ones ("Lower is better") are found in too many places to say where this is.
        // Only those near by: further back says less, and a long text would be searched for long.
        old.get(was.saturating_sub(LOOK_BACK)..was)?.iter().rev().filter(|(_, show)| show.chars().count() >= 20).find_map(|(at, show)| found(&Saved { at: *at, snippet: snippet(show), ..saved.clone() }))
    });
    let k = k.unwrap_or_else(|| {
        let length = |list: &[(usize, String)]| list.last().map_or(0, |x| x.0);
        let at = saved.at.min(length(old)) as u128 * length(new) as u128 / length(old).max(1) as u128;
        new.partition_point(|x| x.0 as u128 <= at).saturating_sub(1).max(usize::from(saved.at > 0).min(new.len().saturating_sub(1)))
    });
    new.get(k).map_or_else(|| saved.clone(), |(at, show)| Saved { page: 1, at: *at, snippet: snippet(show), looked: saved.looked })
}

/// The page to open a saved place at, should the document now have fewer.
pub fn page_within(page: usize, pages: usize) -> usize {
    page.clamp(1, pages.max(1))
}

/// Whether a title a PDF gives itself is worth showing.
fn sensible(t: &str) -> bool {
    let low = t.to_lowercase();
    let made_by = ["microsoft word - ", "microsoft powerpoint - ", "microsoft excel - "];
    let endings = [".doc", ".docx", ".pdf", ".tex", ".dvi", ".ps", ".indd", ".ppt", ".pptx", ".xls", ".xlsx", ".txt", ".rtf", ".odt", ".qxd", ".pages", ".key"];
    let untitled = low.trim_end_matches(|c: char| c.is_ascii_digit() || " -_()".contains(c)) == "untitled";
    !t.chars().any(char::is_control)
        && t.chars().any(char::is_alphabetic)
        && !untitled
        && !made_by.iter().any(|p| low.starts_with(p))
        && !endings.iter().any(|e| low.ends_with(e))
        && !((t.contains('/') || t.contains('\\') || t.contains('_')) && !t.contains(' '))
}

/// The PDF's own title if it is sensible, or else the file's name, tidied.
pub fn title(own: Option<&str>, file_name: &str) -> String {
    let cut = |s: String| s.chars().take(200).collect::<String>();
    if let Some(t) = own.map(str::trim).filter(|t| sensible(t)) {
        return cut(plain(t));
    }
    let stem = Path::new(file_name).file_stem().map_or(file_name.into(), |s| s.to_string_lossy());
    let spaced = stem.contains(' ');
    let tidy: String = stem.chars().map(|c| if c.is_control() || c == '_' || c == '+' || (c == '-' && !spaced) { ' ' } else { c }).collect();
    let tidy = plain(&tidy);
    if tidy.is_empty() { "Untitled".into() } else { cut(tidy) }
}

/// Lower case, without accents or width differences.
pub fn folded(s: &str) -> String {
    autoreleasepool(|_| {
        let s = NSString::from_str(s);
        // Case, diacritic and width insensitive, in no particular language.
        let f: Retained<NSString> = unsafe { msg_send![&*s, stringByFoldingWithOptions: 1usize | 128 | 256, locale: None::<&AnyObject>] };
        f.to_string()
    })
}

/// Whether a search finds a book, by its title or its file's name.
#[cfg(test)]
pub fn matches(query: &str, title: &str, name: &str) -> bool {
    let q = folded(query.trim());
    q.is_empty() || folded(title).contains(&q) || folded(name).contains(&q)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    /// The SHA-256 of the file: 64 hex digits, checked before it is used in a path.
    pub id: String,
    pub extension: String,
    /// Empty for one recovered from its file alone.
    pub title: String,
    /// The name of the file it came from.
    pub name: String,
    /// 0 if not known.
    pub pages: usize,
    /// Milliseconds since 1970.
    pub added: u64,
    pub opened: u64,
    pub position: Option<Saved>,
    pub progress: f64,
    pub missing: bool,
    /// An article's address, site and minutes of listening; empty and 0 for a file.
    pub url: String,
    pub site: String,
    pub minutes: usize,
}

impl Book {
    /// When it was last in hand, for sorting.
    fn recent(&self) -> u64 {
        if self.opened > 0 { self.opened } else { self.added }
    }

    pub fn shown_title(&self) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else if !self.name.is_empty() {
            title(None, &self.name)
        } else {
            format!("Recovered book {}", &self.id[..8])
        }
    }
}

/// Exchanges two folders at once.
fn swap(a: &Path, b: &Path) -> io::Result<()> {
    unsafe extern "C" {
        fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: std::ffi::c_uint) -> std::ffi::c_int;
    }
    const RENAME_SWAP: std::ffi::c_uint = 2;
    let c = |p: &Path| std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str())).map_err(io::Error::other);
    let (a, b) = (c(a)?, c(b)?);
    match unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The article saved in `folder`, checked: our version, plain files of its own, of a sane size.
pub fn load_folder(folder: &Path) -> Option<Article> {
    let own = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_file());
    let path = folder.join("article.json");
    if !own(&path) {
        return None;
    }
    let mut bytes = vec![];
    File::open(path).ok()?.take(ARTICLE_MOST + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > ARTICLE_MOST {
        return None;
    }
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    if v.get("v").and_then(Value::as_u64) != Some(article::VERSION) {
        return None;
    }
    let mut a = article::read(&v);
    let kept = |name: &mut String| {
        if !name.is_empty() && !own(&folder.join(&name)) {
            name.clear();
        }
    };
    kept(&mut a.lead);
    for b in &mut a.blocks {
        if let article::Block::Image(p) = b {
            kept(&mut p.file);
        }
    }
    Some(a)
}

/// Most recently opened first; one never opened counts from when it was added.
pub fn sort(books: &mut [Book]) {
    books.sort_by(|a, b| b.recent().cmp(&a.recent()).then_with(|| a.id.cmp(&b.id)));
}

pub fn good_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn book_from(v: &Value) -> Option<Book> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let number = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let id = text("id");
    let extension = text("extension");
    if !good_id(&id) || !EXTENSIONS.contains(&extension.as_str()) {
        return None;
    }
    let position = v.get("position").and_then(|p| {
        let n = |k: &str| p.get(k).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
        Some(Saved { page: n("page").filter(|&n| n > 0)?, at: n("offset")?, snippet: snippet(p.get("snippet").and_then(Value::as_str).unwrap_or("")), looked: p.get("looked").and_then(Value::as_bool) == Some(true) })
    });
    Some(Book {
        title: text("title"),
        name: text("name"),
        pages: number("pages") as usize,
        added: number("added"),
        opened: number("opened"),
        position,
        progress: v.get("progress").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1.0),
        missing: false,
        url: text("url"),
        site: text("site"),
        minutes: number("minutes") as usize,
        id,
        extension,
    })
}

// ---- Hashing ----

#[repr(C)]
struct Sha256Context {
    // CC_SHA256_CTX: two words of count, eight of state, sixteen of block.
    words: [u32; 26],
}

unsafe extern "C" {
    fn CC_SHA256_Init(c: *mut Sha256Context) -> c_int;
    fn CC_SHA256_Update(c: *mut Sha256Context, data: *const c_void, len: u32) -> c_int;
    fn CC_SHA256_Final(out: *mut u8, c: *mut Sha256Context) -> c_int;
    fn clonefile(from: *const c_char, to: *const c_char, flags: u32) -> c_int;
    fn chflags(path: *const c_char, flags: u32) -> c_int;
    fn listxattr(path: *const c_char, names: *mut c_char, size: usize, options: c_int) -> isize;
    fn removexattr(path: *const c_char, name: *const c_char, options: c_int) -> c_int;
}

/// How often a cover is tried, at most once each time the app runs: the first may have been bad luck.
const COVER_TRIES: u64 = 2;

/// The flags an owner sets: no dump, locked, append only, opaque, no unlink and hidden.
const OWNER_FLAGS: u32 = 0x801F;

fn c_path(p: &Path) -> Option<CString> {
    CString::new(p.as_os_str().as_bytes()).ok()
}

/// Makes a file of ours an ordinary one. A clone brings along the original's lock, which would
/// keep it from being renamed or removed, and its read-only mode and extended attributes. (Its
/// access list is not cloned.) Only ever for files in the library's own folder.
fn plain_file(path: &Path) -> io::Result<()> {
    let c = c_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    let flags = std::os::macos::fs::MetadataExt::st_flags(&fs::symlink_metadata(path)?);
    if flags & OWNER_FLAGS != 0 && unsafe { chflags(c.as_ptr(), flags & !OWNER_FLAGS) } != 0 {
        return Err(io::Error::last_os_error());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let mut names = vec![0u8; 1 << 16];
    let n = unsafe { listxattr(c.as_ptr(), names.as_mut_ptr().cast(), names.len(), 0) };
    for name in names[..n.max(0) as usize].split(|&b| b == 0).filter(|n| !n.is_empty()) {
        if let Ok(name) = CString::new(name) {
            // Some belong to the system and stay, which does no harm.
            unsafe { removexattr(c.as_ptr(), name.as_ptr(), 0) };
        }
    }
    Ok(())
}

/// Reads all of `from`, writing it to `to` if there is one, and gives its SHA-256 in hex.
fn digest(from: &mut impl Read, mut to: Option<&mut File>) -> io::Result<String> {
    let mut c = Sha256Context { words: [0; 26] };
    unsafe { CC_SHA256_Init(&mut c) };
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = from.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        unsafe { CC_SHA256_Update(&mut c, buffer.as_ptr().cast(), n as u32) };
        if let Some(f) = to.as_mut() {
            f.write_all(&buffer[..n])?;
        }
    }
    let mut out = [0u8; 32];
    unsafe { CC_SHA256_Final(out.as_mut_ptr(), &mut c) };
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// A file starting as a PDF does. Readers allow junk before the header, but only a little.
fn starts_as_pdf(f: &mut File) -> io::Result<bool> {
    let mut head = [0; 1024];
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(head[..n].windows(5).any(|w| w == b"%PDF-"))
}

/// An article is known by its address: the same link gives the same entry.
pub fn article_id(url: &str) -> String {
    digest(&mut url.as_bytes(), None).expect("reading from memory")
}

/// Whether a book's own file, or an article's folder, is there.
fn there(path: &Path, extension: &str) -> bool {
    if extension == ARTICLE { path.join("article.json").is_file() } else { path.is_file() }
}

// ---- The library ----

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// This file is not one to take in.
    Refused(String),
    /// The library cannot be written; the file itself may be fine.
    Unwritable(String),
}

impl Failure {
    pub fn text(&self) -> &str {
        match self {
            Failure::Refused(t) | Failure::Unwritable(t) => t,
        }
    }
}

fn unwritable(e: impl std::fmt::Display) -> Failure {
    Failure::Unwritable(format!("The library cannot be written: {e}"))
}

/// A copy in the library's folder that is not yet in the index. Removed unless committed.
pub struct Staged {
    pub path: PathBuf,
    pub id: String,
    pub extension: String,
    pub name: String,
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Ours, and never listed; gone already if it was committed.
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone)]
pub struct Library {
    root: PathBuf,
}

/// Held while the index is read and written.
struct Lock(#[allow(dead_code)] File);

impl Library {
    pub fn new(root: PathBuf) -> Library {
        Library { root }
    }

    fn books_dir(&self) -> PathBuf {
        self.root.join("library")
    }

    fn index(&self) -> PathBuf {
        self.root.join("index.json")
    }

    /// Only for ids that have been checked.
    pub fn file(&self, id: &str, extension: &str) -> PathBuf {
        self.books_dir().join(format!("{id}.{extension}"))
    }

    pub fn cover(&self, id: &str) -> PathBuf {
        self.root.join("covers").join(format!("{id}.png"))
    }

    fn lock(&self) -> io::Result<Lock> {
        for dir in [&self.root, &self.books_dir(), &self.root.join("covers")] {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700))?;
        let file = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(self.root.join(".lock"))?;
        file.lock()?;
        Ok(Lock(file))
    }

    /// The index as it is on disk. A damaged one is set aside, never written over, and a new one
    /// is made from the files there are.
    fn read(&self, _lock: &Lock) -> io::Result<Value> {
        let damaged = match fs::read(self.index()) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(v) if v.get("books").is_some_and(Value::is_array) => return Ok(v),
                // A later version's, in a shape unknown here: not damage, and not ours to replace.
                Ok(v) if v.get("version").and_then(Value::as_u64).is_some_and(|n| n > VERSION) => {
                    return Err(io::Error::new(io::ErrorKind::Unsupported, "made by a newer version"));
                }
                _ => true,
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if damaged {
            let stamp = now();
            let aside = (0..).map(|n| self.root.join(format!("index.json.bad-{stamp}{}", if n == 0 { String::new() } else { format!("-{n}") })));
            let aside = aside.into_iter().find(|p: &PathBuf| !p.exists()).expect("a free name");
            fs::rename(self.index(), aside)?;
        }
        let mut books = vec![];
        for entry in fs::read_dir(self.books_dir())? {
            let path = entry?.path();
            let part = |s: Option<&std::ffi::OsStr>| s.and_then(|s| s.to_str()).unwrap_or("").to_string();
            let (id, extension) = (part(path.file_stem()), part(path.extension()));
            if good_id(&id) && EXTENSIONS.contains(&extension.as_str()) && there(&path, &extension) {
                let mut book = json!({"id": id, "extension": extension, "added": now(), "pages": usize::from(extension == ARTICLE)});
                // An article says for itself what it is.
                if let Some(a) = (extension == ARTICLE).then(|| self.load_article(&id)).flatten() {
                    let title = if a.title.is_empty() { &a.site } else { &a.title };
                    (book["title"], book["name"]) = (title.as_str().into(), a.url.as_str().into());
                    (book["url"], book["site"], book["minutes"]) = (a.url.as_str().into(), a.site.as_str().into(), article::minutes(&a).0.into());
                }
                books.push(book);
            }
        }
        let index = json!({"version": VERSION, "books": books});
        if damaged || !books.is_empty() {
            self.write(_lock, &index)?;
        }
        Ok(index)
    }

    /// To a temporary file, synced, then renamed over the old one.
    fn write(&self, _lock: &Lock, index: &Value) -> io::Result<()> {
        let temporary = self.root.join("index.json.tmp");
        let mut f = OpenOptions::new().create(true).truncate(true).write(true).mode(0o600).open(&temporary)?;
        f.write_all(&serde_json::to_vec_pretty(index)?)?;
        f.sync_all()?;
        fs::rename(temporary, self.index())
    }

    /// The books, most recently opened first. An entry whose file is gone says so.
    pub fn books(&self) -> io::Result<Vec<Book>> {
        let lock = self.lock()?;
        let index = self.read(&lock)?;
        let mut seen = HashSet::new();
        let mut books: Vec<Book> = index["books"].as_array().into_iter().flatten().filter_map(book_from).filter(|b| seen.insert(b.id.clone())).collect();
        for b in &mut books {
            b.missing = !there(&self.file(&b.id, &b.extension), &b.extension);
        }
        sort(&mut books);
        Ok(books)
    }

    pub fn book(&self, id: &str) -> Option<Book> {
        self.books().ok()?.into_iter().find(|b| b.id == id)
    }

    /// Reads, changes and writes the index in one go.
    fn update<T>(&self, change: impl FnOnce(&mut Vec<Value>) -> T) -> io::Result<T> {
        let lock = self.lock()?;
        let mut index = self.read(&lock)?;
        let before = index.clone();
        let out = change(index["books"].as_array_mut().expect("checked when read"));
        if index != before || !self.index().exists() {
            self.write(&lock, &index)?;
        }
        Ok(out)
    }

    /// Changes one book's entry. False if there is none.
    fn change(&self, id: &str, change: impl FnOnce(&mut Map<String, Value>)) -> io::Result<bool> {
        self.update(|books| {
            let entry = books.iter_mut().find(|b| b.get("id").and_then(Value::as_str) == Some(id));
            entry.and_then(Value::as_object_mut).map(change).is_some()
        })
    }

    pub fn opened(&self, id: &str) -> io::Result<bool> {
        self.change(id, |b| {
            b.insert("opened".into(), now().into());
        })
    }

    pub fn set_position(&self, id: &str, saved: &Saved, progress: f64) -> io::Result<bool> {
        self.change(id, |b| {
            // Kept, so that unknown fields of the position live through this.
            let position = b.entry("position").or_insert_with(|| json!({}));
            if !position.is_object() {
                *position = json!({});
            }
            position["page"] = saved.page.into();
            position["offset"] = saved.at.into();
            position["snippet"] = snippet(&saved.snippet).into();
            position["looked"] = saved.looked.into();
            b.insert("progress".into(), progress.clamp(0.0, 1.0).into());
        })
    }

    /// Fills in what was not known, as for a book recovered from its file.
    pub fn set_info(&self, id: &str, title: &str, pages: usize) -> io::Result<bool> {
        self.change(id, |b| {
            if b.get("title").and_then(Value::as_str).unwrap_or("").is_empty() {
                b.insert("title".into(), title.into());
            }
            if b.get("pages").and_then(Value::as_u64).unwrap_or(0) == 0 && pages > 0 {
                b.insert("pages".into(), pages.into());
            }
        })
    }

    fn tried(&self, id: &str) -> PathBuf {
        self.root.join("covers").join(format!("{id}.tried"))
    }

    /// Notes that a cover is about to be drawn, a byte each time. False if it has had its tries,
    /// if there is no such book, or if it cannot be noted.
    pub fn try_cover(&self, id: &str, extension: &str) -> bool {
        good_id(id)
            && there(&self.file(id, extension), extension)
            && fs::metadata(self.tried(id)).map_or(0, |m| m.len()) < COVER_TRIES
            && OpenOptions::new().append(true).create(true).mode(0o600).open(self.tried(id)).and_then(|mut f| f.write_all(b".")).is_ok()
    }

    /// The cover is there: should it ever be lost, it can be drawn again.
    pub fn covered(&self, id: &str) {
        if good_id(id) {
            let _ = fs::remove_file(self.tried(id));
        }
    }

    /// Hands the library's copy and cover to `trash`, then drops the entry. The file the book came
    /// from is not looked at.
    pub fn remove(&self, id: &str, trash: impl Fn(&Path) -> Result<(), String>) -> Result<(), String> {
        if !good_id(id) {
            return Err("no such book".into());
        }
        let book = self.book(id).ok_or("no such book")?;
        let file = self.file(id, &book.extension);
        if file.exists() {
            trash(&file)?;
        }
        let cover = self.cover(id);
        if cover.exists() {
            trash(&cover)?;
        }
        // Ours and empty: a book added again has its cover tried again.
        self.covered(id);
        self.update(|books| books.retain(|b| b.get("id").and_then(Value::as_str) != Some(id))).map_err(|e| e.to_string())
    }

    /// Copies a file in under a temporary name, hashing what was stored.
    pub fn stage(&self, source: &Path) -> Result<Staged, Failure> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let name = source.file_name().map_or_else(|| source.display().to_string(), |n| n.to_string_lossy().into_owned());
        let refused = |why: &str| Failure::Refused(format!("{name}: {why}"));
        let extension = source.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if extension == "epub" {
            return Err(Failure::Refused("EPUB books aren't supported yet.".into()));
        }
        let read = |e: io::Error| refused(&format!("cannot be read: {e}"));
        // Asked before opening: opening a pipe would wait for someone to write to it.
        if !fs::metadata(source).map_err(read)?.is_file() {
            return Err(refused("not a file"));
        }
        let mut from = File::open(source).map_err(read)?;
        if !starts_as_pdf(&mut from).map_err(read)? {
            return Err(refused("not a PDF"));
        }
        {
            let _lock = self.lock().map_err(unwritable)?;
            self.sweep(STALE);
        }
        let temporary = self.books_dir().join(format!(".import-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let mut staged = Staged { path: temporary.clone(), id: String::new(), extension: "pdf".into(), name: name.clone() };
        // A clone costs no space; where the disk cannot, the bytes are copied.
        let cloned = fs::canonicalize(source).ok().and_then(|s| c_path(&s)).zip(c_path(&temporary)).is_some_and(|(a, b)| unsafe { clonefile(a.as_ptr(), b.as_ptr(), 0) } == 0);
        if cloned && plain_file(&temporary).is_ok() {
            let mut stored = File::open(&temporary).map_err(unwritable)?;
            staged.id = digest(&mut stored, None).map_err(unwritable)?;
        } else {
            let _ = fs::remove_file(&temporary);
            let mut to = OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temporary).map_err(unwritable)?;
            from = File::open(source).map_err(read)?;
            staged.id = digest(&mut from, Some(&mut to)).map_err(unwritable)?;
            to.sync_all().map_err(unwritable)?;
        }
        // What was stored is what has to be a PDF, should the original have changed meanwhile.
        if !File::open(&temporary).and_then(|mut f| starts_as_pdf(&mut f)).map_err(unwritable)? {
            return Err(refused("not a PDF"));
        }
        Ok(staged)
    }

    /// Clears away what an import that never finished left behind.
    fn sweep(&self, stale: Duration) {
        let Ok(entries) = fs::read_dir(self.books_dir()) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.starts_with(".import-") || name.starts_with(".article-");
            // By when it last changed here: a clone keeps the original's other dates.
            let old = e.metadata().is_ok_and(|m| (now() / 1000).saturating_sub(m.ctime().max(0) as u64) >= stale.as_secs());
            if ours && old && name.starts_with(".article-") {
                // A folder we made; a link in its place is left alone.
                if e.metadata().is_ok_and(|m| m.is_dir()) {
                    let _ = fs::remove_dir_all(e.path());
                }
            } else if ours && old {
                // One left by an earlier version may still carry the original's lock.
                // A link would lead to someone else's file, so it is only taken away.
                if e.metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1) {
                    let _ = plain_file(&e.path());
                }
                let _ = fs::remove_file(e.path());
            }
        }
    }

    /// Saves a fetched article under its address: written to a folder of its own beside, then
    /// renamed into place. One already there is kept, and its id given. Returns whether it is new.
    pub fn add_article(&self, url: &str, article: &Article, images: &[(String, Vec<u8>)]) -> Result<(String, bool), Failure> {
        self.put_article(url, article, images, false)
    }

    /// Saves a new copy over an article already here, which stands untouched until the new one is
    /// whole. Its place in the library, its reading position and progress are kept.
    pub fn replace_article(&self, url: &str, article: &Article, images: &[(String, Vec<u8>)]) -> Result<(String, bool), Failure> {
        self.put_article(url, article, images, true)
    }

    fn put_article(&self, url: &str, article: &Article, images: &[(String, Vec<u8>)], replace: bool) -> Result<(String, bool), Failure> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let id = article_id(url);
        let lock = self.lock().map_err(unwritable)?;
        self.sweep(STALE);
        let mut index = self.read(&lock).map_err(unwritable)?;
        let place = self.file(&id, ARTICLE);
        let listed = index["books"].as_array().is_some_and(|b| b.iter().any(|b| b.get("id").and_then(Value::as_str) == Some(&id)));
        if listed && there(&place, ARTICLE) && !replace {
            return Ok((id, false));
        }
        let temporary = self.books_dir().join(format!(".article-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let put = |name: &str, bytes: &[u8]| -> io::Result<()> {
            let mut f = OpenOptions::new().create_new(true).write(true).mode(0o600).open(temporary.join(name))?;
            f.write_all(bytes)?;
            f.sync_all()
        };
        let written = (|| {
            fs::DirBuilder::new().mode(0o700).create(&temporary)?;
            for (name, bytes) in images.iter().filter(|i| article::good_image(&i.0)) {
                put(name, bytes)?;
            }
            put("article.json", &serde_json::to_vec(&article::json(article))?)?;
            if fs::symlink_metadata(&place).is_ok_and(|m| m.is_dir()) {
                // In one step, so that there is never a moment without a whole article. The old
                // one is left under the new one's temporary name, to be removed or swept.
                swap(&temporary, &place)?;
                let _ = fs::remove_dir_all(&temporary);
                return Ok(());
            }
            fs::rename(&temporary, &place)
        })();
        if let Err(e) = written {
            let _ = fs::remove_dir_all(&temporary);
            return Err(unwritable(e));
        }
        let books = index["books"].as_array_mut().expect("checked when read");
        let title = if article.title.is_empty() { article.site.as_str() } else { &article.title };
        if let Some(b) = books.iter_mut().find(|b| b.get("id").and_then(Value::as_str) == Some(&id)) {
            (b["title"], b["site"], b["minutes"]) = (title.into(), article.site.as_str().into(), article::minutes(article).0.into());
            // The picture on its card is made again.
            let _ = fs::remove_file(self.cover(&id));
            self.covered(&id);
        } else {
            books.push(json!({"id": id, "extension": ARTICLE, "title": title, "name": url, "url": url, "site": article.site,
                "minutes": article::minutes(article).0, "pages": 1, "added": now(), "opened": 0, "progress": 0.0}));
        }
        self.write(&lock, &index).map_err(unwritable)?;
        Ok((id, true))
    }

    /// A saved article, checked again as untrusted. A picture that is not a plain file of ours in
    /// its folder is taken as missing.
    pub fn load_article(&self, id: &str) -> Option<Article> {
        if !good_id(id) {
            return None;
        }
        load_folder(&self.file(id, ARTICLE))
    }

    /// Puts a staged copy in its place and lists it. The same content again keeps the entry there
    /// is. Returns whether it is new.
    pub fn commit(&self, staged: Staged, title: &str, pages: usize) -> Result<bool, Failure> {
        let file = self.file(&staged.id, &staged.extension);
        let lock = self.lock().map_err(unwritable)?;
        let mut index = self.read(&lock).map_err(unwritable)?;
        // Renamed over any copy there is, which a clone or a repair makes no dearer.
        fs::rename(&staged.path, &file).map_err(unwritable)?;
        let books = index["books"].as_array_mut().expect("checked when read");
        let new = !books.iter().any(|b| b.get("id").and_then(Value::as_str) == Some(&staged.id));
        if new {
            books.push(json!({"id": staged.id, "extension": staged.extension, "title": title, "name": staged.name, "pages": pages, "added": now(), "opened": 0, "progress": 0.0}));
        }
        self.write(&lock, &index).map_err(unwritable)?;
        Ok(new)
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder of the test's own.
    pub fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("murmur-reader-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A one-page PDF with a title of its own.
    pub fn pdf(title: &str, text: &str) -> Vec<u8> {
        let content = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
        format!(
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
             3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n\
             4 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n\
             6 0 obj<</Title({title})>>endobj\ntrailer<</Root 1 0 R/Info 6 0 R>>\n%%EOF\n",
            content.len()
        )
        .into_bytes()
    }

    fn setup(name: &str) -> (PathBuf, Library) {
        let dir = scratch(name);
        let library = Library::new(dir.join("data"));
        (dir, library)
    }

    fn source(dir: &Path, name: &str, words: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, pdf("", words)).unwrap();
        path
    }

    fn import(library: &Library, path: &Path) -> (String, bool) {
        let staged = library.stage(path).unwrap();
        let (id, name) = (staged.id.clone(), staged.name.clone());
        let new = library.commit(staged, &title(None, &name), 1).unwrap();
        (id, new)
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        all.sort();
        all
    }

    #[test]
    fn hashes_as_sha256_does() {
        assert_eq!(digest(&mut &b"abc"[..], None).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn the_same_content_is_one_book() {
        let (dir, library) = setup("twice");
        let a = source(&dir, "one.pdf", "same words");
        let b = source(&dir, "two.pdf", "same words");
        let (id, new) = import(&library, &a);
        assert!(new && good_id(&id));
        assert_eq!(import(&library, &a), (id.clone(), false));
        assert_eq!(import(&library, &b), (id.clone(), false));
        let books = library.books().unwrap();
        assert_eq!((books.len(), books[0].title.as_str(), books[0].name.as_str()), (1, "one", "one.pdf"));
        assert_eq!(files(&library.books_dir()), [format!("{id}.pdf")]);
        assert_eq!(fs::read(library.file(&id, "pdf")).unwrap(), fs::read(&a).unwrap());
        assert_eq!(fs::metadata(&library.root).unwrap().permissions().mode() & 0o777, 0o700);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_what_is_not_a_pdf() {
        let (dir, library) = setup("refuse");
        fs::write(dir.join("a.pdf"), "hello").unwrap();
        fs::write(dir.join("b.epub"), "PK").unwrap();
        fs::create_dir(dir.join("c.pdf")).unwrap();
        for name in ["a.pdf", "c.pdf", "gone.pdf"] {
            assert!(matches!(library.stage(&dir.join(name)), Err(Failure::Refused(_))), "{name}");
        }
        assert_eq!(library.stage(&dir.join("b.epub")).err(), Some(Failure::Refused("EPUB books aren't supported yet.".into())));
        assert!(!library.root.exists(), "nothing made for a refused file");
        fs::write(dir.join("notadir"), "").unwrap();
        let shut = Library::new(dir.join("notadir/data"));
        assert!(matches!(shut.stage(&source(&dir, "d.pdf", "x")), Err(Failure::Unwritable(_))));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_index_is_set_aside_and_rebuilt() {
        let (dir, library) = setup("damaged");
        let (id, _) = import(&library, &source(&dir, "a.pdf", "words"));
        for (n, junk) in ["{not json", "[1, 2]"].into_iter().enumerate() {
            fs::write(library.index(), junk).unwrap();
            let books = library.books().unwrap();
            assert_eq!((books.len(), &books[0].id, books[0].title.as_str()), (1, &id, ""));
            assert_eq!(books[0].shown_title(), format!("Recovered book {}", &id[..8]));
            let bad: Vec<_> = files(&library.root).into_iter().filter(|f| f.starts_with("index.json.bad-")).collect();
            assert_eq!(bad.len(), n + 1);
            assert!(bad.iter().any(|f| fs::read_to_string(library.root.join(f)).unwrap() == junk));
        }
        library.set_info(&id, "Found Again", 7).unwrap();
        assert_eq!((library.book(&id).unwrap().shown_title(), library.book(&id).unwrap().pages), ("Found Again".into(), 7));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_newer_index_of_another_shape_is_left_alone() {
        let (dir, library) = setup("newer");
        let (id, _) = import(&library, &source(&dir, "a.pdf", "words"));
        let newer = r#"{"version": 2, "shelves": {}}"#;
        fs::write(library.index(), newer).unwrap();
        assert_eq!(library.books().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(library.opened(&id).is_err());
        let staged = library.stage(&source(&dir, "b.pdf", "other")).unwrap();
        let path = staged.path.clone();
        assert!(matches!(library.commit(staged, "b", 1), Err(Failure::Unwritable(_))));
        assert_eq!(fs::read_to_string(library.index()).unwrap(), newer);
        assert!(!path.exists() && files(&library.root).iter().all(|f| !f.contains("bad")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_locked_original_gives_an_ordinary_copy_and_stays_locked() {
        use std::os::macos::fs::MetadataExt as _;
        let (dir, library) = setup("locked");
        let path = source(&dir, "a.pdf", "words");
        let c = c_path(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        let locked = std::process::Command::new("/usr/bin/xattr").args(["-w", "org.example.mark", "x"]).arg(&path).status();
        let _ = locked;
        // uchg and hidden.
        assert_eq!(unsafe { chflags(c.as_ptr(), 0x8002) }, 0);
        let (id, new) = import(&library, &path);
        let copy = fs::metadata(library.file(&id, "pdf")).unwrap();
        assert!(new && copy.st_flags() & OWNER_FLAGS == 0 && copy.permissions().mode() & 0o777 == 0o600);
        let marks = std::process::Command::new("/usr/bin/xattr").arg(library.file(&id, "pdf")).output().unwrap();
        assert!(!String::from_utf8_lossy(&marks.stdout).contains("org.example.mark"));
        assert_eq!(files(&library.books_dir()), [format!("{id}.pdf")]);
        // The original as it was.
        assert_eq!(fs::metadata(&path).unwrap().st_flags() & 0x8002, 0x8002);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o400);
        // A leftover that is locked is still cleared away.
        let left = library.books_dir().join(".import-9-9");
        fs::write(&left, "x").unwrap();
        assert_eq!(unsafe { chflags(c_path(&left).unwrap().as_ptr(), 0x2) }, 0);
        library.sweep(Duration::ZERO);
        assert!(!left.exists());
        unsafe { chflags(c.as_ptr(), 0) };
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cover_is_tried_twice_and_again_once_it_was_drawn() {
        let (dir, library) = setup("tried");
        let (id, _) = import(&library, &source(&dir, "a.pdf", "words"));
        assert!(library.try_cover(&id, "pdf") && library.try_cover(&id, "pdf"));
        assert!(!library.try_cover(&id, "pdf") && !library.try_cover("../x", "pdf"));
        library.covered(&id);
        assert!(library.try_cover(&id, "pdf"));
        library.remove(&id, |p| fs::remove_file(p).map_err(|e| e.to_string())).unwrap();
        assert!(!library.try_cover(&id, "pdf") && !library.tried(&id).exists(), "no note is left for a book that is gone");
        import(&library, &dir.join("a.pdf"));
        assert!(library.try_cover(&id, "pdf"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clearing_up_leaves_what_a_link_leads_to_alone() {
        let (dir, library) = setup("links");
        let mine = source(&dir, "mine.pdf", "words");
        import(&library, &source(&dir, "a.pdf", "other words"));
        fs::set_permissions(&mine, fs::Permissions::from_mode(0o644)).unwrap();
        let links = [library.books_dir().join(".import-soft"), library.books_dir().join(".import-hard")];
        std::os::unix::fs::symlink(&mine, &links[0]).unwrap();
        fs::hard_link(&mine, &links[1]).unwrap();
        library.sweep(Duration::ZERO);
        assert!(links.iter().all(|l| fs::symlink_metadata(l).is_err()));
        assert_eq!(fs::metadata(&mine).unwrap().permissions().mode() & 0o777, 0o644);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_fields_live_through_a_rewrite() {
        let (dir, library) = setup("unknown");
        let (id, _) = import(&library, &source(&dir, "a.pdf", "words"));
        let mut index: Value = serde_json::from_slice(&fs::read(library.index()).unwrap()).unwrap();
        index["shelves"] = json!(["later"]);
        index["version"] = 9.into();
        index["books"][0]["colour"] = "green".into();
        index["books"][0]["position"] = json!({"page": 1, "offset": 0, "snippet": "", "chapter": 3});
        index["books"].as_array_mut().unwrap().push(json!({"kind": "something newer"}));
        fs::write(library.index(), index.to_string()).unwrap();
        library.set_position(&id, &Saved { page: 2, at: 5, snippet: "x".repeat(200), looked: false }, 0.5).unwrap();
        library.opened(&id).unwrap();
        let after: Value = serde_json::from_slice(&fs::read(library.index()).unwrap()).unwrap();
        assert_eq!((&after["shelves"], &after["version"], &after["books"][0]["colour"]), (&json!(["later"]), &json!(9), &json!("green")));
        assert_eq!((&after["books"][0]["position"]["chapter"], &after["books"][1]["kind"]), (&json!(3), &json!("something newer")));
        let book = library.book(&id).unwrap();
        assert_eq!((book.position.unwrap(), book.progress), (Saved { page: 2, at: 5, snippet: "x".repeat(80), looked: false }, 0.5));
        assert!(book.opened > 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_files_are_shown_and_bad_ids_never_reach_a_path() {
        let (dir, library) = setup("missing");
        let (id, _) = import(&library, &source(&dir, "a.pdf", "words"));
        fs::remove_file(library.file(&id, "pdf")).unwrap();
        assert!(library.book(&id).unwrap().missing);
        let victim = dir.join("victim.pdf");
        fs::write(&victim, "keep").unwrap();
        let tricks = ["../../victim", "/etc/passwd", "", &"A".repeat(64), &"a".repeat(63), &format!("{}/..", "a".repeat(61))];
        for t in tricks {
            assert!(!good_id(t), "{t}");
        }
        let entries: Vec<Value> = tricks.iter().map(|t| json!({"id": t, "extension": "pdf"})).collect();
        let odd = json!({"id": "b".repeat(64), "extension": "pdf/../../victim"});
        let all = [entries, vec![odd]].concat();
        fs::write(library.index(), json!({"version": 1, "books": all}).to_string()).unwrap();
        assert_eq!(library.books().unwrap(), []);
        for t in tricks {
            assert!(library.remove(t, |_| panic!("trashed")).is_err());
        }
        assert_eq!(fs::read_to_string(victim).unwrap(), "keep");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn removing_trashes_only_the_librarys_copy() {
        let (dir, library) = setup("remove");
        let original = source(&dir, "a.pdf", "words");
        let (id, _) = import(&library, &original);
        fs::write(library.cover(&id), "png").unwrap();
        let bin = dir.join("bin");
        fs::create_dir(&bin).unwrap();
        assert!(library.remove(&id, |_| Err("no Trash".into())).is_err());
        assert!(!library.book(&id).unwrap().missing, "kept when it cannot be trashed");
        library.remove(&id, |p| fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string())).unwrap();
        assert_eq!(library.books().unwrap(), []);
        assert_eq!(files(&bin), [format!("{id}.pdf"), format!("{id}.png")]);
        assert!(original.is_file());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_crash_between_writing_and_renaming_loses_nothing() {
        let (dir, library) = setup("crash");
        let (id, _) = import(&library, &source(&dir, "a.pdf", "words"));
        fs::write(library.root.join("index.json.tmp"), "{half").unwrap();
        fs::write(library.books_dir().join(".import-1-1"), "%PDF-half").unwrap();
        assert_eq!(library.books().unwrap().len(), 1);
        assert!(library.opened(&id).unwrap());
        assert!(!library.root.join("index.json.tmp").exists());
        // A copy that is dropped before it is listed leaves nothing.
        let staged = library.stage(&source(&dir, "b.pdf", "other")).unwrap();
        let path = staged.path.clone();
        drop(staged);
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_writers_keep_each_others_changes() {
        let (dir, library) = setup("writers");
        let paths: Vec<PathBuf> = (0..12).map(|i| source(&dir, &format!("b{i}.pdf"), &format!("words {i}"))).collect();
        std::thread::scope(|s| {
            for half in paths.chunks(6) {
                let other = library.clone();
                s.spawn(move || {
                    for p in half {
                        let (id, _) = import(&other, p);
                        other.set_position(&id, &Saved { page: 1, at: 2, snippet: "s".into(), looked: false }, 1.0).unwrap();
                    }
                });
            }
        });
        let books = library.books().unwrap();
        assert!(books.len() == 12 && books.iter().all(|b| b.position.is_some()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn titles() {
        assert_eq!(title(Some("  A Study of   Things "), "x.pdf"), "A Study of Things");
        for junk in ["", "   ", "untitled", "Untitled-1", "Microsoft Word - x.docx", "Microsoft Word - Report", "thesis.tex", "paper_final_v2", "/tmp/a", "bad\u{1}title", "1234"] {
            assert_eq!(title(Some(junk), "my_long-file.name.pdf"), "my long file.name", "{junk:?}");
        }
        assert_eq!(title(None, "Well-being of bees.pdf"), "Well-being of bees");
        assert_eq!(title(None, "___.pdf"), "Untitled");
        assert_eq!(title(None, &format!("{}.pdf", "a".repeat(300))).chars().count(), 200);
    }

    #[test]
    fn search_ignores_case_and_accents() {
        assert!(matches("", "Any", "any.pdf"));
        assert!(matches("  cafe ", "Le Café Étrange", "x.pdf"));
        assert!(matches("ETRANGE", "Le Café Étrange", "x.pdf"));
        assert!(matches("résumé", "Resume", "x.pdf"));
        assert!(matches("notes-2", "Title", "Notes-2024.pdf"));
        assert!(!matches("tea", "Le Café", "x.pdf"));
    }

    #[test]
    fn sorting_and_progress() {
        let book = |id: &str, added, opened| Book { id: id.into(), extension: "pdf".into(), title: String::new(), name: String::new(), pages: 0, added, opened, position: None, progress: 0.0, missing: false, url: String::new(), site: String::new(), minutes: 0 };
        let mut books = vec![book("a", 1, 0), book("b", 2, 50), book("c", 40, 0), book("d", 3, 60)];
        sort(&mut books);
        assert_eq!(books.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["d", "b", "c", "a"]);
        let entry = json!({"id": "a".repeat(64), "extension": "pdf", "progress": 7.0, "position": {"page": 0, "offset": 1}});
        let read = book_from(&entry).unwrap();
        assert_eq!((read.progress, read.position), (1.0, None));
        assert_eq!((page_within(9, 4), page_within(0, 4), page_within(3, 4)), (4, 1, 3));
        assert_eq!(data_dir(Some("/x".into()), Some("/h".into())), Some("/x".into()));
        assert_eq!(data_dir(None, Some("/h".into())), Some("/h/Library/Application Support/Murmur Reader".into()));
    }

    #[test]
    fn finds_the_saved_sentence_again() {
        let saved = Saved { page: 1, at: 100, snippet: "The second sentence is this one here.".into(), looked: false };
        let first = "An opening sentence.";
        let second = "The second sentence is this one here.";
        assert_eq!(restore(&saved, [(0, first), (100, second)]), Some(1));
        // Moved: found elsewhere on the page.
        assert_eq!(restore(&saved, [(0, second), (600, first)]), Some(0));
        // Twice: the one nearer the offset.
        assert_eq!(restore(&saved, [(0, second), (90, second), (400, second)]), Some(1));
        // Joined to the one before it, or split in two, by a newer extraction.
        assert_eq!(restore(&saved, [(0, "An opening sentence. The second sentence is this one here.")]), Some(0));
        assert_eq!(restore(&saved, [(0, first), (100, "The second sentence")]), Some(1));
        // Gone: the start of the page.
        assert_eq!(restore(&saved, [(0, first), (100, "Something else entirely.")]), None);
        assert_eq!(restore(&saved, []), None);
        assert_eq!(restore(&Saved { snippet: String::new(), ..saved }, [(100, second)]), None);
    }

    #[test]
    fn articles_are_saved_once_checked_again_and_removed_whole() {
        let root = scratch("article");
        let library = Library::new(root.clone());
        let article = article::read(&json!({"url": "https://a.example/x", "title": "Story", "site": "Site", "lead": "0.png",
            "blocks": [{"t": "p", "r": [{"x": "Words to read."}]}, {"t": "img", "f": "0.png", "alt": "a"}, {"t": "img", "f": "1.png", "alt": "b"}]}));
        let images = vec![("0.png".to_string(), b"picture".to_vec())];
        let (id, new) = library.add_article("https://a.example/x", &article, &images).unwrap();
        assert!(new);
        assert_eq!(library.add_article("https://a.example/x", &article, &images).unwrap(), (id.clone(), false));
        let books = library.books().unwrap();
        assert_eq!(books.len(), 1);
        let b = &books[0];
        assert_eq!((b.extension.as_str(), b.title.as_str(), b.site.as_str(), b.url.as_str(), b.pages, b.minutes, b.missing), ("article", "Story", "Site", "https://a.example/x", 1, 1, false));
        // The picture that was never written is missing when read back.
        let back = library.load_article(&id).unwrap();
        assert!(matches!(&back.blocks[2], article::Block::Image(p) if p.file.is_empty()));
        assert_eq!(back.lead, "0.png");
        library.set_position(&id, &Saved { page: 1, at: 7, snippet: "read.".into(), looked: false }, 0.5).unwrap();
        assert_eq!(library.book(&id).unwrap().progress, 0.5);
        // A lost index is made again from the folder.
        fs::remove_file(root.join("index.json")).unwrap();
        let again = library.books().unwrap().remove(0);
        assert_eq!((again.extension.as_str(), again.title.as_str(), again.url.as_str(), again.site.as_str(), again.minutes), ("article", "Story", "https://a.example/x", "Site", 1));
        // Fetched again: the new words, the same place.
        let newer = article::read(&json!({"url": "https://a.example/x", "title": "Story retold", "site": "Site",
            "blocks": [{"t": "p", "r": [{"x": "Other words to read."}]}]}));
        library.add_article("https://a.example/x", &article, &images).unwrap();
        library.set_position(&id, &Saved { page: 1, at: 7, snippet: "read.".into(), looked: false }, 0.5).unwrap();
        // A save that cannot be written leaves the old one as it was.
        let books = root.join("library");
        fs::set_permissions(&books, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(library.replace_article("https://a.example/x", &newer, &[]).is_err());
        fs::set_permissions(&books, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(library.load_article(&id).unwrap().title, "Story");
        library.replace_article("https://a.example/x", &newer, &[]).unwrap();
        let book = library.book(&id).unwrap();
        assert_eq!((book.title.as_str(), book.progress, book.position.map(|p| p.at)), ("Story retold", 0.5, Some(7)));
        assert_eq!(library.load_article(&id).unwrap().title, "Story retold");
        assert!(!library.file(&id, ARTICLE).join("0.png").exists());
        assert_eq!(fs::read_dir(&books).unwrap().count(), 1);
        // An unfinished save is swept, and a link there is not followed.
        let left = root.join("library/.article-1-1");
        fs::create_dir(&left).unwrap();
        library.sweep(Duration::ZERO);
        assert!(!left.exists() && library.file(&id, ARTICLE).is_dir());
        fs::remove_file(library.file(&id, ARTICLE).join("article.json")).unwrap();
        assert!(library.books().unwrap()[0].missing);
        assert!(library.load_article(&id).is_none());
        let trashed = std::cell::RefCell::new(vec![]);
        library.remove(&id, |p| {
            trashed.borrow_mut().push(p.to_path_buf());
            fs::remove_dir_all(p).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(trashed.borrow()[..], [library.file(&id, ARTICLE)]);
        assert!(library.books().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_place_is_carried_to_a_new_copy() {
        let list = |texts: &[&str]| texts.iter().enumerate().map(|(i, t)| (i * 100, t.to_string())).collect::<Vec<_>>();
        let old = list(&["The first sentence of the story.", "The second sentence of the story.", "Lower is better", "Axis label nineteen", "The last sentence of the story."]);
        let new = list(&["A new opening that was not there.", "The first sentence of the story.", "The second sentence of the story.", "The last sentence of the story."]);
        let saved = |i: usize| Saved { page: 1, at: old[i].0, snippet: snippet(&old[i].1), looked: false };
        assert_eq!(carry(&saved(4), &old, &new).at, new[3].0);
        // Gone with the chart: the sentence before it that stayed.
        assert_eq!(carry(&saved(3), &old, &new).at, new[2].0);
        // Nothing of the old copy is left: as far through, never the start.
        let other = list(&["Entirely different words one.", "Entirely different words two.", "Entirely different words three."]);
        assert_eq!(carry(&saved(2), &old, &other).at, other[1].0);
        assert_eq!(carry(&saved(1), &old, &other).at, other[1].0);
        // A sentence that stayed, but too far back to be looked for: as far through instead.
        let long = (0..500).map(|i| (i * 100, format!("Old sentence number {i} of the long story."))).collect::<Vec<_>>();
        let kept = list(&["Old sentence number 0 of the long story.", "New words in the middle of it all.", "New words at the end of the story."]);
        assert_eq!(carry(&Saved { page: 1, at: long[450].0, snippet: snippet(&long[450].1), looked: false }, &long, &kept).at, kept[1].0);
    }

}
