//! The user's Raindrop, read and never written: the connection, the pull, its copy on disk and the
//! covers. The one request there is, `Api::get`, takes a path and sends a GET; nothing here can
//! send another method or a body. What comes back is untrusted: capped, cleaned, and dropped
//! where it is not of the expected shape.

use crate::article::{self, hidden};
use crate::fetch::{self, Limits};
use crate::keychain;
use crate::library;
use block2::DynBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSObject, NSObjectProtocol, NSString, NSURL, NSURLAuthenticationChallenge, NSURLAuthenticationMethodServerTrust, NSURLCredential, NSURLRequest, NSURLSession, NSURLSessionAuthChallengeDisposition, NSURLSessionConfiguration, NSURLSessionDataDelegate, NSURLSessionDataTask,
    NSURLSessionDelegate, NSURLSessionTask, NSURLSessionTaskDelegate,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HOST: &str = "https://api.raindrop.io/rest/v1";
/// The most of one answer, and of the copy on disk.
const ANSWER_MOST: usize = 4 << 20;
const CACHE_MOST: u64 = 96 << 20;
const PER_PAGE: usize = 50;
const PAGES: usize = 400;
/// The most that is listed.
pub const MOST_ITEMS: usize = PAGES * PER_PAGE;
const FOLDERS: usize = 10_000;
const TAGS: usize = 50;
/// Above this many items, a pull first looks whether anything has changed.
const SMALL: usize = 1000;
/// How often a large library is pulled whole whether or not it seems changed, in seconds.
const FULL: u64 = 3600;
const CACHE_VERSION: u64 = 1;
const CACHE: &str = "raindrop.json";
const COVERS: &str = "raindrop-covers";
/// Links that turned out not to be articles.
const NOT_ARTICLES: &str = "raindrop-not-articles.json";
const COVER_MOST: usize = 5 << 20;
const COVERS_MOST: u64 = 200 << 20;
const COVERS_AT_ONCE: usize = 4;
/// The longer side of a cover as kept, in pixels.
const COVER_SIDE: i64 = 600;

// ---- The token ----

/// Never printed: its `Debug` hides it, and it has no `Display`.
#[derive(Clone, PartialEq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(\u{2026})")
    }
}

impl Token {
    /// What could be a token: it goes into a header, so visible ASCII only.
    pub fn new(given: &str) -> Option<Token> {
        let t = given.trim();
        (!t.is_empty() && t.len() <= 512 && t.bytes().all(|b| b.is_ascii_graphic())).then(|| Token(t.into()))
    }
}

/// Where the token and the host come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A test run's made-up server and token.
    Test { base: String, token: Token },
    /// The real host, with the token in the Keychain.
    Keychain,
    None,
}

/// Exactly `http://127.0.0.1:PORT`.
fn local_base(base: &str) -> bool {
    base.strip_prefix("http://127.0.0.1:").is_some_and(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A test run never touches the Keychain or the real host: it has the made-up pair or nothing. The
/// app itself never reads the pair.
pub fn token_source(testing: bool, base: Option<&str>, token: Option<&str>, connected: bool) -> Source {
    if !testing {
        return if connected { Source::Keychain } else { Source::None };
    }
    match (base.filter(|b| local_base(b)), token.and_then(Token::new)) {
        (Some(base), Some(token)) => Source::Test { base: base.into(), token },
        _ => Source::None,
    }
}

// ---- What is kept ----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub id: i64,
    pub parent: Option<i64>,
    pub title: String,
    pub sort: i64,
    pub color: String,
    pub count: u64,
    /// Folded in Raindrop's own sidebar.
    pub closed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: i64,
    pub title: String,
    pub link: String,
    pub excerpt: String,
    pub note: String,
    /// article link image video document audio, or anything else.
    pub kind: String,
    pub domain: String,
    pub cover: String,
    pub tags: Vec<String>,
    pub starred: bool,
    /// -1 is Unsorted.
    pub folder: i64,
    pub created: String,
    pub updated: String,
    pub broken: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub name: String,
    /// Raindrop's own counts: 0 all, -1 Unsorted, -99 Trash.
    pub stats: Vec<(i64, u64)>,
    pub folders: Vec<Folder>,
    /// Newest first.
    pub items: Vec<Item>,
    /// Seconds since 1970 of the last pull that succeeded, and of the last whole one.
    pub synced: u64,
    pub full: u64,
    /// What the counts, folders and first page were, to see whether anything has changed.
    pub probe: String,
}

/// A string without what hides or breaks text, and no longer than `most`.
fn text(v: &Value, most: usize) -> String {
    v.as_str().unwrap_or("").chars().map(|c| if c.is_whitespace() || c.is_control() { ' ' } else { c }).filter(|&c| !hidden(c)).take(most).collect()
}

/// An address is kept whole or not at all.
fn address(v: &Value) -> String {
    v.as_str().filter(|s| s.len() <= 2000).unwrap_or("").to_string()
}

fn folder(v: &Value) -> Option<Folder> {
    Some(Folder {
        id: v["_id"].as_i64()?,
        parent: v["parent"]["$id"].as_i64(),
        title: text(&v["title"], 300),
        sort: v["sort"].as_i64().unwrap_or(0),
        color: text(&v["color"], 16),
        count: v["count"].as_u64().unwrap_or(0),
        closed: v["expanded"].as_bool() == Some(false),
    })
}

/// None for what has no number of its own, and for what is in the Trash.
fn item(v: &Value) -> Option<Item> {
    let id = v["_id"].as_i64()?;
    let folder = v["collection"]["$id"].as_i64().unwrap_or(-1);
    if folder == -99 {
        return None;
    }
    let tags = v["tags"].as_array().into_iter().flatten().map(|t| text(t, 100)).filter(|t| !t.is_empty()).take(TAGS).collect();
    Some(Item {
        id,
        title: text(&v["title"], 500),
        link: address(&v["link"]),
        excerpt: text(&v["excerpt"], 1000),
        note: text(&v["note"], 2000),
        kind: text(&v["type"], 20),
        domain: text(&v["domain"], 200),
        cover: address(&v["cover"]),
        tags,
        starred: v["important"].as_bool() == Some(true),
        folder,
        created: text(&v["created"], 40),
        updated: text(&v["lastUpdate"], 40),
        broken: v["broken"].as_bool() == Some(true),
    })
}

fn stat(v: &Value) -> Option<(i64, u64)> {
    Some((v["_id"].as_i64()?, v["count"].as_u64()?))
}

/// In the shape the server sends, so that reading it back goes through the same caps.
fn cache_json(s: &Snapshot) -> Value {
    let folders: Vec<Value> = s.folders.iter().map(|f| json!({"_id": f.id, "parent": f.parent.map(|p| json!({"$id": p})), "title": f.title, "sort": f.sort, "color": f.color, "count": f.count, "expanded": !f.closed})).collect();
    let items: Vec<Value> = s.items.iter().map(|i| json!({"_id": i.id, "title": i.title, "link": i.link, "excerpt": i.excerpt, "note": i.note, "type": i.kind, "domain": i.domain, "cover": i.cover, "tags": i.tags, "important": i.starred, "collection": {"$id": i.folder}, "created": i.created, "lastUpdate": i.updated, "broken": i.broken})).collect();
    let stats: Vec<Value> = s.stats.iter().map(|&(id, count)| json!({"_id": id, "count": count})).collect();
    json!({"v": CACHE_VERSION, "synced": s.synced, "full": s.full, "probe": s.probe, "name": s.name, "stats": stats, "collections": folders, "items": items})
}

fn list<T>(v: &Value, most: usize, read: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    v.as_array().into_iter().flatten().filter_map(read).take(most).collect()
}

/// None for another version, or anything that is not one of ours.
fn from_cache(v: &Value) -> Option<Snapshot> {
    if v["v"].as_u64() != Some(CACHE_VERSION) || !v["items"].is_array() {
        return None;
    }
    Some(Snapshot {
        name: text(&v["name"], 200),
        stats: list(&v["stats"], FOLDERS, stat),
        folders: list(&v["collections"], FOLDERS, folder),
        items: list(&v["items"], PAGES * PER_PAGE, item),
        synced: v["synced"].as_u64().unwrap_or(0),
        full: v["full"].as_u64().unwrap_or(0),
        probe: text(&v["probe"], 64),
    })
}

fn read_json(path: &Path) -> Option<Value> {
    let mut bytes = vec![];
    fs::File::open(path).ok()?.take(CACHE_MOST + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= CACHE_MOST).then(|| serde_json::from_slice(&bytes).ok())?
}

/// Beside itself and then renamed, readable by the user only.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let beside = path.with_extension("tmp");
    let _ = fs::remove_file(&beside);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&beside)?.write_all(bytes)?;
    fs::rename(&beside, path)
}

pub fn load(dir: &Path) -> Option<Snapshot> {
    from_cache(&read_json(&dir.join(CACHE))?)
}

pub fn store(dir: &Path, snapshot: &Snapshot) -> std::io::Result<()> {
    write_private(&dir.join(CACHE), cache_json(snapshot).to_string().as_bytes())
}

/// What disconnecting removes: the copy, the covers and what was learnt of links. The library,
/// with its saved articles and places, is not touched.
pub fn wipe(dir: &Path) {
    for name in [CACHE, "raindrop.tmp", NOT_ARTICLES, "raindrop-not-articles.tmp"] {
        let _ = fs::remove_file(dir.join(name));
    }
    let covers = dir.join(COVERS);
    if fs::symlink_metadata(&covers).is_ok_and(|m| m.is_dir()) {
        for entry in fs::read_dir(&covers).into_iter().flatten().flatten() {
            let _ = fs::remove_file(entry.path());
        }
        let _ = fs::remove_dir(&covers);
    }
}

/// How long "not an article" is believed: sites change.
const MARK_LASTS: u64 = 7 * 24 * 3600;

/// The marks still believed, each with when it was made.
fn marks(dir: &Path, now: u64) -> serde_json::Map<String, Value> {
    let Some(Value::Object(mut all)) = read_json(&dir.join(NOT_ARTICLES)) else { return serde_json::Map::new() };
    all.retain(|l, at| l.len() <= 2000 && at.as_u64().is_some_and(|at| now.saturating_sub(at) < MARK_LASTS));
    all
}

fn keep_marks(dir: &Path, all: serde_json::Map<String, Value>) {
    let _ = write_private(&dir.join(NOT_ARTICLES), Value::Object(all).to_string().as_bytes());
}

pub fn not_articles(dir: &Path) -> HashSet<String> {
    marks(dir, now()).into_iter().take(20_000).map(|m| m.0).collect()
}

pub fn note_not_article(dir: &Path, link: &str) {
    let mut all = marks(dir, now());
    all.insert(link.into(), now().into());
    keep_marks(dir, all);
}

pub fn forget_not_article(dir: &Path, link: &str) {
    let mut all = marks(dir, now());
    all.remove(link);
    keep_marks(dir, all);
}

// ---- The one request ----

#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// 401: the token is not taken.
    Refused,
    /// 429, with when to ask again, in seconds since 1970.
    Wait(u64),
    /// No answer, or one cut off.
    Network,
    /// 5xx.
    Server,
    /// An answer that is not what was asked for: too large, not JSON, another status.
    Bad,
    Cancelled,
}

/// Waits and limits, shorter in tests.
#[derive(Clone, Debug)]
pub struct Timing {
    /// One request.
    pub timeout: Duration,
    /// Waits before trying again after no answer or a 5xx; then it is left.
    pub retries: Vec<Duration>,
    /// Requests in any minute: under Raindrop's 120.
    pub a_minute: usize,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing { timeout: Duration::from_secs(30), retries: [2, 8, 20].map(Duration::from_secs).to_vec(), a_minute: 100 }
    }
}

/// How long to wait before the next request, given when the last ones were made.
fn pace(made: &mut VecDeque<Instant>, now: Instant, a_minute: usize) -> Duration {
    let minute = Duration::from_secs(60);
    while made.front().is_some_and(|&t| now.saturating_duration_since(t) >= minute) {
        made.pop_front();
    }
    match made.front() {
        Some(&oldest) if made.len() >= a_minute => minute - now.saturating_duration_since(oldest),
        _ => Duration::ZERO,
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

struct Answer {
    status: isize,
    reset: Option<u64>,
    body: Vec<u8>,
}

struct Pending {
    body: Vec<u8>,
    too_large: bool,
    to: Sender<Result<Answer, Fault>>,
}

type Tasks = Arc<Mutex<HashMap<usize, Pending>>>;

define_class!(
    // SAFETY: NSObject allows subclassing, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Tasks]
    struct Listener;

    unsafe impl NSObjectProtocol for Listener {}
    unsafe impl NSURLSessionDelegate for Listener {}

    unsafe impl NSURLSessionTaskDelegate for Listener {
        // The usual check of the server's certificate; nothing else is answered.
        #[unsafe(method(URLSession:task:didReceiveChallenge:completionHandler:))]
        fn challenged(&self, _s: &NSURLSession, _t: &NSURLSessionTask, challenge: &NSURLAuthenticationChallenge, answer: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
            let method = challenge.protectionSpace().authenticationMethod();
            let how = if &*method == unsafe { NSURLAuthenticationMethodServerTrust } { NSURLSessionAuthChallengeDisposition::PerformDefaultHandling } else { NSURLSessionAuthChallengeDisposition::RejectProtectionSpace };
            answer.call((how, std::ptr::null_mut()));
        }

        // No redirect is followed: the token goes to the one host and nowhere it points.
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn redirected(&self, _s: &NSURLSession, _t: &NSURLSessionTask, _r: &NSHTTPURLResponse, _request: &NSURLRequest, answer: &DynBlock<dyn Fn(*mut NSURLRequest)>) {
            answer.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn completed(&self, _s: &NSURLSession, task: &NSURLSessionTask, error: Option<&NSError>) {
            let Some(p) = self.ivars().lock().unwrap_or_else(|e| e.into_inner()).remove(&task.taskIdentifier()) else { return };
            let response = task.response();
            let response = response.as_ref().and_then(|r| r.downcast_ref::<NSHTTPURLResponse>());
            let result = match response {
                _ if p.too_large => Err(Fault::Bad),
                Some(r) if error.is_none() => Ok(Answer {
                    status: r.statusCode(),
                    reset: r.valueForHTTPHeaderField(&NSString::from_str("X-RateLimit-Reset")).and_then(|v| v.to_string().trim().parse().ok()),
                    body: p.body,
                }),
                _ => Err(Fault::Network),
            };
            let _ = p.to.send(result);
        }
    }

    unsafe impl NSURLSessionDataDelegate for Listener {
        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn received(&self, _s: &NSURLSession, task: &NSURLSessionDataTask, data: &NSData) {
            let mut tasks = self.ivars().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = tasks.get_mut(&task.taskIdentifier()) {
                if p.too_large || p.body.len() + data.len() > ANSWER_MOST {
                    p.too_large = true;
                    p.body = vec![];
                    task.cancel();
                } else {
                    p.body.extend_from_slice(&data.to_vec());
                }
            }
        }
    }
);

/// The connection. Used from one thread, not the main one, which each request holds.
pub struct Api {
    base: String,
    token: Token,
    timing: Timing,
    session: Retained<NSURLSession>,
    tasks: Tasks,
    made: VecDeque<Instant>,
}

impl Drop for Api {
    fn drop(&mut self) {
        self.session.invalidateAndCancel();
    }
}

impl Api {
    /// `test` is the made-up server of a test run; without it, the one real host.
    pub fn new(test: Option<&str>, token: Token, timing: Timing) -> Option<Api> {
        let base = match test {
            Some(b) if local_base(b) => b.to_string(),
            Some(_) => return None,
            None => HOST.to_string(),
        };
        let tasks = Tasks::default();
        let delegate: Retained<Listener> = {
            let this = Listener::alloc().set_ivars(tasks.clone());
            unsafe { msg_send![super(this), init] }
        };
        let config = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        config.setHTTPShouldSetCookies(false);
        config.setHTTPCookieStorage(None);
        config.setURLCache(None);
        config.setURLCredentialStorage(None);
        config.setTimeoutIntervalForRequest(timing.timeout.as_secs_f64());
        config.setTimeoutIntervalForResource(timing.timeout.as_secs_f64());
        // The session holds its delegate until it is invalidated.
        let session = unsafe { NSURLSession::sessionWithConfiguration_delegate_delegateQueue(&config, Some(ProtocolObject::from_ref(&*delegate)), None) };
        Some(Api { base, token, timing, session, tasks, made: VecDeque::new() })
    }

    /// One GET of a path under the base.
    fn once(&mut self, path: &str, stop: &dyn Fn() -> bool) -> Result<Answer, Fault> {
        let (to, answer) = channel();
        let task = autoreleasepool(|_| {
            let url = NSURL::URLWithString(&NSString::from_str(&format!("{}{path}", self.base)))?;
            let request = NSMutableURLRequest::requestWithURL(&url);
            request.setValue_forHTTPHeaderField(Some(&NSString::from_str(&format!("Bearer {}", self.token.0))), &NSString::from_str("Authorization"));
            let task = self.session.dataTaskWithRequest(&request);
            self.tasks.lock().unwrap_or_else(|e| e.into_inner()).insert(task.taskIdentifier(), Pending { body: vec![], too_large: false, to });
            task.resume();
            Some(task)
        });
        let Some(task) = task else { return Err(Fault::Bad) };
        let since = Instant::now();
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(a) => return a,
                Err(RecvTimeoutError::Timeout) if !stop() && since.elapsed() < self.timing.timeout + Duration::from_secs(5) => {}
                Err(_) => {
                    task.cancel();
                    return Err(if stop() { Fault::Cancelled } else { Fault::Network });
                }
            }
        }
    }

    /// The answer to a path as JSON, paced, waited for after a 429 and tried again after a failure.
    fn get(&mut self, path: &str, stop: &dyn Fn() -> bool) -> Result<Value, Fault> {
        let (mut failed, mut waited) = (0, 0);
        loop {
            let wait = pace(&mut self.made, Instant::now(), self.timing.a_minute);
            sleep(wait, stop)?;
            self.made.push_back(Instant::now());
            let fault = match self.once(path, stop) {
                Ok(a) => match a.status {
                    200 => {
                        let v: Value = serde_json::from_slice(&a.body).map_err(|_| Fault::Bad)?;
                        return if v.is_object() && v["result"].as_bool() != Some(false) { Ok(v) } else { Err(Fault::Bad) };
                    }
                    401 => return Err(Fault::Refused),
                    429 => Fault::Wait(a.reset.unwrap_or_else(|| now() + 60)),
                    500..600 => Fault::Server,
                    _ => return Err(Fault::Bad),
                },
                Err(f) => f,
            };
            match fault {
                Fault::Wait(until) if waited < 3 => {
                    waited += 1;
                    sleep(Duration::from_secs(until.saturating_sub(now()).clamp(1, 120)), stop)?;
                }
                Fault::Network | Fault::Server if failed < self.timing.retries.len() => {
                    sleep(self.timing.retries[failed], stop)?;
                    failed += 1;
                }
                f => return Err(f),
            }
        }
    }

    fn items(&mut self, path: &str, stop: &dyn Fn() -> bool) -> Result<Vec<Value>, Fault> {
        match self.get(path, stop)?["items"].take() {
            Value::Array(a) => Ok(a),
            _ => Err(Fault::Bad),
        }
    }

    /// Everything, or `before` again if it is large and seems unchanged. Nothing is half taken:
    /// any failure gives no snapshot at all.
    #[cfg(test)]
    pub fn pull(&mut self, before: Option<&Snapshot>, stop: &dyn Fn() -> bool) -> Result<Snapshot, Fault> {
        self.pull_telling(before, stop, &|_, _| {})
    }

    /// As `pull`, telling after each page how many items have come, of how many.
    pub fn pull_telling(&mut self, before: Option<&Snapshot>, stop: &dyn Fn() -> bool, got_of: &dyn Fn(usize, usize)) -> Result<Snapshot, Fault> {
        let user = self.get("/user", stop)?;
        let name = text(&user["user"]["fullName"], 200);
        let stats: Vec<(i64, u64)> = self.items("/user/stats", stop)?.iter().filter_map(stat).take(FOLDERS).collect();
        let mut folders: Vec<Folder> = vec![];
        let mut known = HashSet::new();
        for path in ["/collections", "/collections/childrens"] {
            folders.extend(self.items(path, stop)?.iter().filter_map(folder).filter(|f| known.insert(f.id)));
        }
        folders.truncate(FOLDERS);

        let page = |n: usize| format!("/raindrops/0?perpage={PER_PAGE}&page={n}&sort=-created");
        let first = self.items(&page(0), stop)?;
        let first_items: Vec<Item> = first.iter().filter_map(item).collect();
        let probe = library::article_id(&format!("{stats:?}{folders:?}{first_items:?}"));
        let at = now();
        if let Some(b) = before
            && b.items.len() > SMALL
            && b.probe == probe
            && at.saturating_sub(b.full) < FULL
        {
            return Ok(Snapshot { name, synced: at, ..b.clone() });
        }

        let mut seen = HashSet::new();
        let mut items: Vec<Item> = first_items.into_iter().filter(|i| seen.insert(i.id)).collect();
        let mut full_page = first.len() >= PER_PAGE;
        let all = stats.iter().find(|s| s.0 == 0).map_or(0, |s| s.1 as usize);
        for n in 1..PAGES {
            if !full_page {
                break;
            }
            got_of(items.len(), all);
            let got = self.items(&page(n), stop)?;
            full_page = got.len() >= PER_PAGE;
            items.extend(got.iter().take(PER_PAGE).filter_map(item).filter(|i| seen.insert(i.id)));
        }
        Ok(Snapshot { name, stats, folders, items, synced: at, full: at, probe })
    }
}

fn sleep(time: Duration, stop: &dyn Fn() -> bool) -> Result<(), Fault> {
    let until = Instant::now() + time;
    loop {
        if stop() {
            return Err(Fault::Cancelled);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

// ---- The states and the thread ----

/// How things stand, for the window. Times are seconds since 1970.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    NotConnected,
    /// The first pull with a token just given, or one just read.
    Connecting,
    Syncing(Option<u64>),
    Synced(u64),
    Offline(Option<u64>),
    Refused,
    /// A pull with no list yet: how many items have come, of how many.
    Getting(usize, usize),
    /// Disconnected, but the token could not be taken out of the Keychain.
    Kept,
}

impl State {
    pub fn busy(&self) -> bool {
        matches!(self, State::Connecting | State::Syncing(_) | State::Getting(..))
    }

    pub fn text(&self) -> String {
        let last = |t: &Option<u64>| t.map_or(String::new(), |t| format!(" (last {t})"));
        match self {
            State::NotConnected => "not connected".into(),
            State::Connecting => "connecting".into(),
            State::Syncing(t) => format!("syncing{}", last(t)),
            State::Synced(t) => format!("synced at {t}"),
            State::Offline(t) => format!("offline{}", last(t)),
            State::Refused => "token refused: reconnect".into(),
            State::Getting(got, of) => format!("getting {got} of {of}"),
            State::Kept => "disconnected, but the token is still in the Keychain".into(),
        }
    }
}

/// Why a pull is being thought of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Occasion {
    Start,
    /// The window became key.
    Key,
    Timer,
    Asked,
}

/// Whether to pull now, `since` being the time since the last one was begun.
pub fn due(why: Occasion, since: Option<Duration>, visible: bool) -> bool {
    let older = |s: u64| since.is_none_or(|t| t >= Duration::from_secs(s));
    match why {
        Occasion::Start | Occasion::Asked => true,
        Occasion::Key => older(60),
        Occasion::Timer => visible && older(300),
    }
}

pub enum Ask {
    /// `asked`: by the user, so that a Keychain question refused before may be put again.
    Sync { asked: bool },
    /// `turn`: the window's turn when this was asked; a Cancel or Disconnect since makes it stale.
    Connect { turn: u64, token: Token },
    /// The Connect asked at this turn is called off, however far it has got.
    Cancel(u64),
    Disconnect,
}

pub enum News {
    /// How a sync or a disconnect stands.
    State(State),
    /// How a Connect stands, so that nothing older is taken for its answer.
    Answer(State),
    Snapshot(Arc<Snapshot>),
    /// A token was given, taken and put away: all of a Connect's success in one piece.
    Connected(Arc<Snapshot>),
    /// The token is out of the Keychain.
    Forgotten,
}

/// What to do about the token at the start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AtStart {
    Nothing,
    /// Read it and sync.
    Sync,
    /// It was to go and would not: delete it, and never read it for a sync.
    Forget,
}

/// The two flags kept between starts, `(connected, forget)`, once the token's fate is known.
pub const FLAGS_CONNECTED: (bool, bool) = (true, false);
pub const FLAGS_KEPT: (bool, bool) = (false, true);

/// Disconnect wins: a token that was to be forgotten is not used.
pub fn at_start(connected: bool, forget: bool) -> AtStart {
    match (forget, connected) {
        (true, _) => AtStart::Forget,
        (false, true) => AtStart::Sync,
        (false, false) => AtStart::Nothing,
    }
}

/// Where the token is put away: the Keychain, or a pretend one in tests.
pub trait Safe: Send {
    fn read(&self) -> Result<Option<Vec<u8>>, ()>;
    fn save(&self, secret: &[u8]) -> Result<(), ()>;
    fn delete(&self) -> Result<(), ()>;
}

/// The user's login Keychain. Never made by a test or a test run.
pub struct Login;

impl Safe for Login {
    fn read(&self) -> Result<Option<Vec<u8>>, ()> {
        keychain::read()
    }

    fn save(&self, secret: &[u8]) -> Result<(), ()> {
        keychain::save(secret)
    }

    fn delete(&self) -> Result<(), ()> {
        keychain::delete()
    }
}

/// The thread that does the talking. `turn` is moved on by a disconnect or a cancel: what was in
/// hand stops, and its news is not to be believed.
pub fn start(dir: PathBuf, source: Source, safe: Option<Box<dyn Safe>>, timing: Timing, turn: Arc<AtomicU64>, emit: impl Fn(u64, News) + Send + 'static) -> Sender<Ask> {
    let (tx, rx) = channel();
    std::thread::spawn(move || work(rx, dir, source, safe, timing, turn, emit));
    tx
}

/// What a successful Connect replaced, kept in case its Cancel is already on the way.
///
/// The invariant: after Cancel, everything is as before Connect. The token in the Keychain, the
/// kept copy on disk, and what this thread holds are either untouched or put back.
struct Replaced {
    /// The token that was kept, and the copy that was on disk, where either was written over.
    token: Option<Option<Vec<u8>>>,
    cache: Option<Option<Vec<u8>>>,
}

impl Replaced {
    /// False if the Keychain would not take the change back.
    fn undo(self, dir: &Path, safe: Option<&dyn Safe>) -> bool {
        match self.cache {
            Some(Some(old)) => drop(write_private(&dir.join(CACHE), &old)),
            Some(None) => drop(fs::remove_file(dir.join(CACHE))),
            None => {}
        }
        let (Some(token), Some(safe)) = (self.token, safe) else { return true };
        match token {
            Some(old) => safe.save(&old).is_ok(),
            None => safe.delete().is_ok(),
        }
    }
}

/// What the thread held before the last Connect, for its Cancel.
struct Before {
    turn: u64,
    replaced: Replaced,
    api: Option<Api>,
    held: Option<Arc<Snapshot>>,
    wanted: bool,
    rest: State,
}

fn work(rx: Receiver<Ask>, dir: PathBuf, source: Source, safe: Option<Box<dyn Safe>>, timing: Timing, turn: Arc<AtomicU64>, emit: impl Fn(u64, News)) {
    let safe = safe.as_deref();
    let test = match &source {
        Source::Test { base, .. } => Some(base.clone()),
        _ => None,
    };
    let mut api = match &source {
        Source::Test { base, token } => Api::new(Some(base), token.clone(), timing.clone()),
        _ => None,
    };
    let mut held: Option<Arc<Snapshot>> = None;
    if source != Source::None
        && let Some(s) = load(&dir)
    {
        let s = Arc::new(s);
        held = Some(s.clone());
        emit(turn.load(Ordering::SeqCst), News::Snapshot(s));
    }
    let mut keychain_wanted = source == Source::Keychain;
    let mut denied = false;
    // The state to go back to when a Connect is called off.
    let mut rest = held.as_ref().map_or(State::NotConnected, |s| State::Synced(s.synced));
    let mut last_connect: Option<Before> = None;
    while let Ok(ask) = rx.recv() {
        let now_turn = turn.load(Ordering::SeqCst);
        match ask {
            Ask::Disconnect => {
                last_connect = None;
                api = None;
                held = None;
                keychain_wanted = false;
                let gone = safe.is_none_or(|s| s.delete().is_ok());
                wipe(&dir);
                rest = if gone { State::NotConnected } else { State::Kept };
                if gone {
                    emit(now_turn, News::Forgotten);
                }
                emit(now_turn, News::State(rest.clone()));
            }
            Ask::Cancel(at) => {
                // The window has not had the answer, or it would not be calling it off.
                if let Some(b) = last_connect.take().filter(|b| b.turn == at) {
                    (api, held, keychain_wanted) = (b.api, b.held, b.wanted);
                    rest = if b.replaced.undo(&dir, safe) { b.rest } else { State::Kept };
                }
                // Sent again: news in hand when the turn moved on was not believed.
                if let Some(s) = &held {
                    emit(now_turn, News::Snapshot(s.clone()));
                }
                emit(now_turn, News::State(rest.clone()));
            }
            Ask::Connect { turn: at, token } => {
                last_connect = None;
                let stop = || turn.load(Ordering::SeqCst) != at;
                if stop() {
                    continue;
                }
                let say = |s: State| emit(at, News::Answer(s));
                say(State::Connecting);
                let Some(mut fresh) = Api::new(test.as_deref(), token.clone(), timing.clone()) else {
                    say(State::NotConnected);
                    continue;
                };
                let first = held.is_none();
                let progress = |got, of| {
                    if first {
                        say(State::Getting(got, of));
                    }
                };
                // Nothing of this thread's or on disk is touched before the pull has succeeded.
                let s = match fresh.pull_telling(None, &stop, &progress) {
                    Ok(s) if !stop() => Arc::new(s),
                    Ok(_) | Err(Fault::Cancelled) => continue,
                    Err(Fault::Refused) => {
                        say(State::Refused);
                        continue;
                    }
                    Err(_) => {
                        say(State::Offline(held.as_ref().map(|s| s.synced)));
                        continue;
                    }
                };
                let mut replaced = Replaced { token: None, cache: None };
                if let Some(safe) = safe {
                    // Not knowing what is there, nothing is written over it.
                    let Ok(old) = safe.read() else {
                        say(State::NotConnected);
                        continue;
                    };
                    if safe.save(token.0.as_bytes()).is_err() {
                        say(State::NotConnected);
                        continue;
                    }
                    replaced.token = Some(old);
                }
                if !stop() {
                    replaced.cache = Some(fs::read(dir.join(CACHE)).ok());
                    let _ = store(&dir, &s);
                }
                if stop() {
                    if !replaced.undo(&dir, safe) {
                        rest = State::Kept;
                    }
                    continue;
                }
                last_connect = Some(Before { turn: at, replaced, api: api.replace(fresh), held: held.replace(s.clone()), wanted: keychain_wanted, rest: rest.clone() });
                keychain_wanted = safe.is_some();
                denied = false;
                rest = State::Synced(s.synced);
                emit(at, News::Connected(s));
            }
            Ask::Sync { asked } => {
                let stop = || turn.load(Ordering::SeqCst) != now_turn;
                let say = |s: State| emit(now_turn, News::State(s));
                let last = held.as_ref().map(|s| s.synced);
                if api.is_none() && keychain_wanted && (asked || !denied) {
                    say(State::Connecting);
                    let token = safe.map_or(Ok(None), |s| s.read()).map(|b| b.and_then(|b| String::from_utf8(b).ok()).and_then(|t| Token::new(&t)));
                    denied = token.is_err();
                    api = token.ok().flatten().and_then(|t| Api::new(test.as_deref(), t, timing.clone()));
                }
                let Some(connection) = api.as_mut() else {
                    say(if rest == State::Kept { State::Kept } else { State::NotConnected });
                    continue;
                };
                say(State::Syncing(last));
                let first = held.is_none();
                let progress = |got, of| {
                    if first {
                        say(State::Getting(got, of));
                    }
                };
                match connection.pull_telling(held.as_deref(), &stop, &progress) {
                    Ok(s) => {
                        if stop() {
                            continue;
                        }
                        // Nothing new: the window keeps its list, and has nothing to join again.
                        let same = held.as_ref().is_some_and(|h| h.name == s.name && h.stats == s.stats && h.folders == s.folders && h.items == s.items);
                        let s = Arc::new(s);
                        let _ = store(&dir, &s);
                        held = Some(s.clone());
                        if !same {
                            emit(now_turn, News::Snapshot(s.clone()));
                        }
                        rest = State::Synced(s.synced);
                        say(rest.clone());
                    }
                    Err(Fault::Cancelled) => {}
                    Err(fault) => {
                        rest = if fault == Fault::Refused { State::Refused } else { State::Offline(last) };
                        say(rest.clone());
                    }
                }
            }
        }
    }
}

// ---- Covers ----

/// The file a cover of this address is kept in.
pub fn cover_file(dir: &Path, url: &str) -> PathBuf {
    dir.join(COVERS).join(format!("{}.jpg", library::article_id(url)))
}

fn cover_allowed(url: &str, local: bool) -> bool {
    article::public_https(url) || local && url.starts_with("http://127.0.0.1:")
}

/// Which files to clear, oldest first, so that what stays is within `most`.
fn to_clear(mut files: Vec<(PathBuf, u64, SystemTime)>, most: u64) -> Vec<PathBuf> {
    files.sort_by_key(|f| f.2);
    let mut all: u64 = files.iter().map(|f| f.1).sum();
    let mut old = vec![];
    for (path, size, _) in files {
        if all <= most {
            break;
        }
        all = all.saturating_sub(size);
        old.push(path);
    }
    old
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
    static kCGImageSourceCreateThumbnailWithTransform: &'static NSString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;
    static kCGImagePropertyPixelWidth: &'static NSString;
    static kCGImagePropertyPixelHeight: &'static NSString;
    fn CGImageSourceCreateWithData(data: *const c_void, options: *const c_void) -> *const c_void;
    fn CGImageSourceCopyPropertiesAtIndex(source: *const c_void, index: usize, options: *const c_void) -> *const c_void;
    fn CGImageSourceCreateThumbnailAtIndex(source: *const c_void, index: usize, options: *const c_void) -> *const c_void;
    fn CGImageDestinationCreateWithData(data: *const c_void, kind: *const c_void, count: usize, options: *const c_void) -> *const c_void;
    fn CGImageDestinationAddImage(destination: *const c_void, image: *const c_void, properties: *const c_void);
    fn CGImageDestinationFinalize(destination: *const c_void) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: &'static AnyObject;
    fn CFRelease(object: *const c_void);
}

/// A picture as a JPEG no larger than a card needs, decoded at that size; None for what cannot be
/// read, and for one so large that reading it would be a burden.
fn shrink(bytes: &[u8]) -> Option<Vec<u8>> {
    use objc2_foundation::{NSDictionary, NSMutableData, NSNumber};
    autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        // SAFETY: CF and Foundation objects are one and the same here; what is created is released.
        unsafe {
            let source = CGImageSourceCreateWithData(Retained::as_ptr(&data).cast(), std::ptr::null());
            if source.is_null() {
                return None;
            }
            let made = (|| {
                let properties: Retained<NSDictionary<NSString, AnyObject>> = Retained::from_raw(CGImageSourceCopyPropertiesAtIndex(source, 0, std::ptr::null()).cast_mut().cast())?;
                let side = |k: &NSString| properties.objectForKey(k).and_then(|n| n.downcast_ref::<NSNumber>().map(NSNumber::as_i64));
                let (w, h) = (side(kCGImagePropertyPixelWidth)?, side(kCGImagePropertyPixelHeight)?);
                if w <= 0 || h <= 0 || w.saturating_mul(h) > 40_000_000 {
                    return None;
                }
                let most = NSNumber::new_i64(COVER_SIDE);
                let options: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(
                    &[kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize],
                    &[kCFBooleanTrue, kCFBooleanTrue, &most],
                );
                let image = CGImageSourceCreateThumbnailAtIndex(source, 0, Retained::as_ptr(&options).cast());
                if image.is_null() {
                    return None;
                }
                let out = NSMutableData::new();
                let kind = NSString::from_str("public.jpeg");
                let to = CGImageDestinationCreateWithData(Retained::as_ptr(&out).cast(), Retained::as_ptr(&kind).cast(), 1, std::ptr::null());
                let done = !to.is_null() && {
                    CGImageDestinationAddImage(to, image, std::ptr::null());
                    let done = CGImageDestinationFinalize(to);
                    CFRelease(to);
                    done
                };
                CFRelease(image);
                done.then(|| out.to_vec())
            })();
            CFRelease(source);
            made
        }
    })
}

/// How long to wait after each failure that may pass; after the last, a cover is left alone.
pub const COVER_AGAIN: [Duration; 4] = [Duration::from_secs(5), Duration::from_secs(30), Duration::from_secs(120), Duration::from_secs(600)];

/// The covers that did not come.
#[derive(Default)]
pub struct Failed {
    /// Definitely refused: not allowed, not a picture, too large, or gone.
    pub refused: HashSet<String>,
    /// The others: how often they have failed, and when to ask again (never, after too often).
    later: HashMap<String, (usize, Option<Instant>)>,
    /// The disk would not take a cover: none are fetched until the next good sync.
    stopped: bool,
}

impl Failed {
    /// Whether this is not to be asked for now.
    fn holds(&self, url: &str) -> bool {
        self.stopped || self.refused.contains(url) || self.later.get(url).is_some_and(|(_, at)| at.is_none_or(|at| at > Instant::now()))
    }

    /// All that may have passed is asked for again; what was refused stays refused.
    fn after_sync(&mut self) {
        self.later.clear();
        self.stopped = false;
    }

    fn again(&mut self, url: &str, delays: &[Duration]) {
        let (tries, at) = self.later.entry(url.into()).or_default();
        *at = delays.get(*tries).map(|d| Instant::now() + *d);
        *tries += 1;
    }
}

/// Fetches, up to four at once, the covers of these that are not kept yet, never with the token.
/// Holds its thread.
pub fn fetch_covers(dir: &Path, urls: &[String], local: bool, failed: &mut Failed, delays: &[Duration], stop: &dyn Fn() -> bool) {
    let wanted: Vec<String> = urls.iter().filter(|u| !u.is_empty() && !failed.holds(u) && !cover_file(dir, u).exists()).cloned().collect();
    'batches: for batch in wanted.chunks(COVERS_AT_ONCE) {
        if stop() {
            return;
        }
        let asked: Vec<String> = batch.iter().filter(|u| cover_allowed(u, local)).cloned().collect();
        let limits = Limits { at_once: COVERS_AT_ONCE, each: COVER_MOST, all: COVERS_AT_ONCE * COVER_MOST, time: Duration::from_secs(20), allowed: cover_allowed };
        let (got, never) = fetch::download_and_wait(asked.clone(), local, limits);
        failed.refused.extend(batch.iter().filter(|u| !asked.contains(u)).cloned());
        for (i, url) in asked.iter().enumerate() {
            // By first bytes; SVG, which is a program of sorts, is not drawn.
            let came = got.get(&i);
            let Some(picture) = came.filter(|b| fetch::sniff(b).is_some_and(|k| k != "svg")) else {
                if came.is_some() || never.contains(&i) {
                    failed.refused.insert(url.clone());
                } else {
                    failed.again(url, delays);
                }
                continue;
            };
            let small = shrink(picture);
            if stop() {
                return;
            }
            let Some(small) = small else {
                failed.again(url, delays);
                continue;
            };
            let file = cover_file(dir, url);
            let written = write_private(&file, &small);
            // A disconnect may have cleared the folder between the two.
            if stop() {
                let _ = fs::remove_file(&file);
                let _ = fs::remove_dir(dir.join(COVERS));
                return;
            }
            if let Err(e) = written {
                let _ = fs::remove_file(file.with_extension("tmp"));
                failed.again(url, delays);
                use std::io::ErrorKind as Kind;
                if matches!(e.kind(), Kind::PermissionDenied | Kind::StorageFull | Kind::ReadOnlyFilesystem | Kind::QuotaExceeded) {
                    failed.stopped = true;
                    break 'batches;
                }
            }
        }
    }
    let files = fs::read_dir(dir.join(COVERS)).into_iter().flatten().flatten();
    let files = files.filter_map(|f| f.metadata().ok().filter(|m| m.is_file()).and_then(|m| Some((f.path(), m.len(), m.modified().ok()?)))).collect();
    for old in to_clear(files, COVERS_MOST) {
        let _ = fs::remove_file(old);
    }
}

/// What the covers thread is told.
pub enum Covers {
    /// What is wanted now, and the turn it was asked in.
    Wanted(u64, Vec<String>),
    /// A good sync: the network is there, so what failed in passing is tried again.
    Synced,
}

/// The thread for covers: each list sent is what is wanted now, with the turn it was sent in, and
/// replaces the one before. A list from an earlier turn is dropped. `done` is called after each
/// batch, for the window to look again.
pub fn cover_thread(dir: PathBuf, local: bool, delays: Vec<Duration>, turn: Arc<AtomicU64>, done: impl Fn() + Send + 'static) -> Sender<Covers> {
    let (tx, rx) = channel::<Covers>();
    std::thread::spawn(move || {
        let mut failed = Failed::default();
        let (mut at, mut wanted): (u64, Vec<String>) = (0, vec![]);
        let take = |told, failed: &mut Failed, at: &mut u64, wanted: &mut Vec<String>| match told {
            Covers::Wanted(turn, list) => (*at, *wanted) = (turn, list),
            Covers::Synced => failed.after_sync(),
        };
        loop {
            // What is wanted now replaces what was: covers of cards since left are not fetched.
            for told in rx.try_iter() {
                take(told, &mut failed, &mut at, &mut wanted);
            }
            if at != turn.load(Ordering::SeqCst) {
                wanted.clear();
            }
            wanted.retain(|u| !u.is_empty() && !failed.refused.contains(u) && !cover_file(&dir, u).exists());
            let batch: Vec<String> = wanted.iter().filter(|u| !failed.holds(u)).take(COVERS_AT_ONCE).cloned().collect();
            if batch.is_empty() {
                // Until something is said, or the first of these may be asked for again.
                let next = wanted.iter().filter_map(|u| failed.later.get(u)?.1).min().filter(|_| !failed.stopped);
                let told = match next {
                    Some(next) => match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                        Ok(told) => Some(told),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    },
                    None => match rx.recv() {
                        Ok(told) => Some(told),
                        Err(_) => return,
                    },
                };
                if let Some(told) = told {
                    take(told, &mut failed, &mut at, &mut wanted);
                }
                continue;
            }
            fetch_covers(&dir, &batch, local, &mut failed, &delays, &|| turn.load(Ordering::SeqCst) != at);
            done();
        }
    });
    tx
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::library::tests::scratch as scratch_dir;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    pub const TOKEN: &str = "made-up-token-for-tests";

    /// The made-up Raindrop; it ends when this is dropped, or the tests are.
    pub struct Fake {
        child: Child,
        pub base: String,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            drop(self.child.stdin.take());
            let _ = self.child.wait();
        }
    }

    pub fn fake(scenario: &str, other: &str) -> Fake {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_raindrop.py");
        let mut child = Command::new("uv").args(["run", "--offline", "--no-project", "--no-python-downloads", "python", script, scenario, other]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("uv");
        let mut port = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut port).unwrap();
        Fake { child, base: format!("http://127.0.0.1:{}", port.trim().parse::<u16>().expect("a port")) }
    }

    fn quick() -> Timing {
        Timing { timeout: Duration::from_secs(5), retries: vec![Duration::from_millis(20); 3], a_minute: 100_000 }
    }

    fn api(f: &Fake) -> Api {
        Api::new(Some(&f.base), Token::new(TOKEN).unwrap(), quick()).unwrap()
    }

    fn pull(api: &mut Api, before: Option<&Snapshot>) -> Result<Snapshot, Fault> {
        api.pull(before, &|| false)
    }

    /// What the server was asked, and checks on every one of them.
    fn asked(f: &Fake) -> Vec<String> {
        let log = api(f).get("/__log", &|| false).unwrap();
        log["items"].as_array().unwrap().iter().map(|r| {
            assert_eq!(r["method"], "GET", "{r}");
            assert!(r["cookie"] != json!(true) && r["referer"] != json!(true), "{r}");
            format!("{} {}", r["path"].as_str().unwrap(), r["auth"])
        }).collect()
    }

    #[test]
    fn a_test_run_never_reaches_the_keychain_or_the_real_host() {
        let t = |testing, base, token, connected| token_source(testing, base, token, connected);
        for connected in [false, true] {
            assert_eq!(t(true, None, None, connected), Source::None);
            assert_eq!(t(true, Some("http://127.0.0.1:5"), None, connected), Source::None);
            for bad in ["https://api.raindrop.io/rest/v1", "http://127.0.0.1:5@evil.com", "http://127.0.0.1:5/x", "http://localhost:5"] {
                assert_eq!(t(true, Some(bad), Some("t"), connected), Source::None, "{bad}");
                assert!(Api::new(Some(bad), Token::new("t").unwrap(), Timing::default()).is_none());
            }
        }
        assert!(matches!(t(true, Some("http://127.0.0.1:5"), Some("t"), false), Source::Test { .. }));
        assert_eq!(t(false, Some("http://127.0.0.1:5"), Some("t"), true), Source::Keychain);
        assert_eq!(t(false, Some("http://127.0.0.1:5"), Some("t"), false), Source::None);
        assert!(Token::new("a b").is_none() && Token::new("a\r\nb").is_none() && Token::new("").is_none());
        let shown = format!("{:?} {:?}", Token::new("secret-123").unwrap(), t(true, Some("http://127.0.0.1:5"), Some("secret-123"), false));
        assert!(!shown.contains("secret"), "{shown}");
        assert_eq!(Api::new(None, Token::new("t").unwrap(), Timing::default()).unwrap().base, "https://api.raindrop.io/rest/v1");
    }

    #[test]
    fn occasions_and_pacing() {
        let s = |n| Some(Duration::from_secs(n));
        assert!(due(Occasion::Start, None, false) && due(Occasion::Asked, s(0), false));
        assert!(!due(Occasion::Key, s(59), true) && due(Occasion::Key, s(60), true));
        assert!(!due(Occasion::Timer, s(299), true) && due(Occasion::Timer, s(300), true) && !due(Occasion::Timer, s(900), false));
        let start = Instant::now();
        let mut made = VecDeque::from([start, start + Duration::from_secs(10)]);
        assert_eq!(pace(&mut made, start + Duration::from_secs(20), 2), Duration::from_secs(40));
        assert_eq!(pace(&mut made, start + Duration::from_secs(61), 2), Duration::ZERO);
        assert_eq!(made.len(), 1);
    }

    #[test]
    fn empty_and_nested_and_trash() {
        let f = fake("empty", "");
        let s = pull(&mut api(&f), None).unwrap();
        assert_eq!((s.items.len(), s.folders.len(), s.name.as_str()), (0, 0, "Test Person"));
        let f = fake("tree", "");
        let s = pull(&mut api(&f), None).unwrap();
        assert_eq!(s.folders.iter().map(|f| (f.id, f.parent)).collect::<Vec<_>>(), [(1, None), (2, Some(1)), (3, Some(2))]);
        assert_eq!(s.items.len(), 8, "the one in the Trash is not taken");
        assert_eq!(asked(&f).len(), 5);
        assert!(asked(&f).iter().all(|a| a.ends_with("true")));
    }

    #[test]
    fn many_pages_and_items_that_move() {
        for (scenario, count) in [("many-1234", 1234), ("shift", 1234)] {
            let f = fake(scenario, "");
            let mut a = api(&f);
            let start = Instant::now();
            let s = pull(&mut a, None).unwrap();
            eprintln!("{scenario}: {} items in {} ms", s.items.len(), start.elapsed().as_millis());
            assert_eq!(s.items.len(), count, "{scenario}");
            assert_eq!(asked(&f).len(), 29, "{scenario}");
            // Large and unchanged: only the start is asked for again.
            let again = pull(&mut a, Some(&s)).unwrap();
            assert_eq!((again.items.len(), again.full), (count, s.full));
            assert_eq!(asked(&f).len(), 34);
            // And all of it once an hour has passed.
            let old = Snapshot { full: s.full - FULL, ..s };
            pull(&mut a, Some(&old)).unwrap();
            assert_eq!(asked(&f).len(), 63);
        }
    }

    #[test]
    fn refusals_waits_and_failures() {
        let f = fake("401", "");
        assert_eq!(pull(&mut api(&f), None), Err(Fault::Refused));
        assert_eq!(asked(&f).len(), 1);
        let f = fake("429", "");
        let start = Instant::now();
        assert_eq!(pull(&mut api(&f), None).unwrap().items.len(), 8);
        assert!(start.elapsed() >= Duration::from_millis(900));
        assert_eq!(asked(&f).len(), 6);
        let f = fake("500twice", "");
        assert_eq!(pull(&mut api(&f), None).unwrap().items.len(), 8);
        assert_eq!(asked(&f).len(), 7);
        for (scenario, fault) in [("cut", Fault::Network), ("huge", Fault::Bad), ("html", Fault::Bad)] {
            let f = fake(scenario, "");
            assert_eq!(pull(&mut api(&f), None), Err(fault), "{scenario}");
        }
        let f = fake("slow", "");
        let mut a = api(&f);
        a.timing = Timing { timeout: Duration::from_secs(1), retries: vec![], a_minute: 100 };
        let mut a = Api::new(Some(&f.base), a.token.clone(), a.timing.clone()).unwrap();
        let start = Instant::now();
        assert_eq!(pull(&mut a, None), Err(Fault::Network));
        assert!(start.elapsed() < Duration::from_secs(4));
        let start = Instant::now();
        assert_eq!(a.pull(None, &|| start.elapsed() > Duration::from_millis(200)), Err(Fault::Cancelled));
    }

    #[test]
    fn wrong_types_are_dropped_or_blank() {
        let f = fake("types", "");
        let s = pull(&mut api(&f), None).unwrap();
        assert_eq!(s.name, "");
        let odd = s.items.iter().find(|i| i.id == 9).unwrap();
        assert_eq!((odd.title.as_str(), odd.link.as_str(), odd.folder, odd.starred), ("", "", -1, false));
        assert_eq!(odd.tags.iter().map(String::len).collect::<Vec<_>>(), [2, 100]);
        assert_eq!(s.items.len(), 2);
    }

    #[test]
    fn the_token_does_not_follow_a_redirect() {
        let there = fake("tree", "");
        let here = fake("redirect", &there.base);
        assert_eq!(pull(&mut api(&here), None), Err(Fault::Bad));
        assert_eq!(asked(&here).len(), 1);
        assert_eq!(asked(&there), Vec::<String>::new());
    }

    fn run(tx: &Sender<Ask>, rx: &Receiver<(u64, News)>, ask: Ask) -> (Vec<State>, Option<Arc<Snapshot>>) {
        tx.send(ask).unwrap();
        let (mut states, mut snapshot) = (vec![], None);
        loop {
            match rx.recv_timeout(Duration::from_secs(30)).expect("news").1 {
                News::State(s) | News::Answer(s) => {
                    let done = !s.busy();
                    states.push(s);
                    if done {
                        return (states, snapshot);
                    }
                }
                News::Snapshot(s) => snapshot = Some(s),
                News::Forgotten => {}
                News::Connected(s) => {
                    states.push(State::Synced(s.synced));
                    return (states, Some(s));
                }
            }
        }
    }

    #[test]
    fn the_old_list_stays_when_the_server_is_gone_and_disconnecting_clears() {
        let dir = scratch_dir("raindrop-worker");
        let books = dir.join("index.json");
        fs::write(&books, "{}").unwrap();
        let begin = |base: &str| {
            let (to, rx) = channel();
            let source = token_source(true, Some(base), Some(TOKEN), false);
            let tx = start(dir.clone(), source, None, quick(), Arc::default(), move |g, n| {
                let _ = to.send((g, n));
            });
            (tx, rx)
        };
        let f = fake("tree", "");
        let base = f.base.clone();
        let (tx, rx) = begin(&base);
        let (states, got) = run(&tx, &rx, Ask::Sync { asked: false });
        assert!(matches!(states[..], [State::Syncing(None), State::Synced(_)]), "{states:?}");
        let got = got.unwrap();
        assert_eq!(got.items.len(), 8);
        let cache = dir.join(CACHE);
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&cache).unwrap().permissions()) & 0o777, 0o600);
        assert!(!fs::read_to_string(&cache).unwrap().contains(TOKEN));
        assert_eq!(load(&dir).as_ref(), Some(&*got));
        let (states, again) = run(&tx, &rx, Ask::Sync { asked: true });
        assert!(matches!(states[..], [State::Syncing(_), State::Synced(_)]) && again.is_none(), "{states:?}: nothing new, so no new list");
        drop(f);
        let (states, new) = run(&tx, &rx, Ask::Sync { asked: true });
        assert!(matches!(states[..], [State::Syncing(Some(_)), State::Offline(Some(_))]), "{states:?}");
        assert!(new.is_none() && load(&dir).is_some());
        // Loaded at start, with no server at all.
        let (_tx2, rx2) = begin(&base);
        assert!(matches!(rx2.recv_timeout(Duration::from_secs(5)), Ok((_, News::Snapshot(s))) if s.items.len() == 8));
        note_not_article(&dir, "https://a.example.com/");
        fs::create_dir_all(dir.join(COVERS)).unwrap();
        fs::write(cover_file(&dir, "x"), "x").unwrap();
        let (states, _) = run(&tx, &rx, Ask::Disconnect);
        assert_eq!(states, [State::NotConnected]);
        assert!(!cache.exists() && !dir.join(COVERS).exists() && !dir.join(NOT_ARTICLES).exists() && books.exists());
    }

    /// A Keychain of the tests' own. `on_save` stands for what happens while it is being written.
    #[derive(Clone, Default)]
    struct Pretend {
        kept: Arc<Mutex<Option<Vec<u8>>>>,
        on_save: Arc<Mutex<Option<Box<dyn Fn() + Send>>>>,
        stuck: Arc<AtomicBool>,
        unreadable: Arc<AtomicBool>,
    }

    impl Pretend {
        fn now(&self) -> Option<Vec<u8>> {
            self.kept.lock().unwrap().clone()
        }
    }

    impl Safe for Pretend {
        fn read(&self) -> Result<Option<Vec<u8>>, ()> {
            if self.unreadable.load(Ordering::SeqCst) {
                return Err(());
            }
            Ok(self.now())
        }

        fn save(&self, secret: &[u8]) -> Result<(), ()> {
            *self.kept.lock().unwrap() = Some(secret.to_vec());
            if let Some(then) = self.on_save.lock().unwrap().take() {
                then();
            }
            Ok(())
        }

        fn delete(&self) -> Result<(), ()> {
            if self.stuck.load(Ordering::SeqCst) {
                return Err(());
            }
            *self.kept.lock().unwrap() = None;
            Ok(())
        }
    }

    struct Worker {
        tx: Sender<Ask>,
        rx: Receiver<(u64, News)>,
        turn: Arc<AtomicU64>,
        keys: Pretend,
        dir: PathBuf,
    }

    type Hook = Box<dyn Fn(&News) + Send>;

    fn worker(name: &str, f: &Fake, hook: Hook) -> Worker {
        let dir = scratch_dir(name);
        let keys = Pretend::default();
        let turn = Arc::<AtomicU64>::default();
        let (to, rx) = channel();
        let source = token_source(true, Some(&f.base), Some(TOKEN), false);
        let tx = start(dir.clone(), source, Some(Box::new(keys.clone())), quick(), turn.clone(), move |g, n| {
            hook(&n);
            let _ = to.send((g, n));
        });
        Worker { tx, rx, turn, keys, dir }
    }

    impl Worker {
        fn connect(&self) {
            self.tx.send(Ask::Connect { turn: self.turn.load(Ordering::SeqCst), token: Token::new(TOKEN).unwrap() }).unwrap();
        }

        /// As the window does it.
        fn cancel(&self) {
            let old = self.turn.fetch_add(1, Ordering::SeqCst);
            self.tx.send(Ask::Cancel(old)).unwrap();
        }

        /// What the window would take of the news up to the next one that ends something.
        fn settle(&self) -> State {
            loop {
                let (g, n) = self.rx.recv_timeout(Duration::from_secs(30)).expect("news");
                match n {
                    News::State(s) | News::Answer(s) if g == self.turn.load(Ordering::SeqCst) && !s.busy() => return s,
                    _ => {}
                }
            }
        }

        fn sync(&self) -> State {
            self.tx.send(Ask::Sync { asked: true }).unwrap();
            self.settle()
        }

        /// Nothing connected, nothing on disk: as before a first Connect.
        fn clear(&self) {
            self.tx.send(Ask::Disconnect).unwrap();
            assert_eq!(self.settle(), State::NotConnected);
        }

        /// A list held, an older token kept, and the copy on disk marked.
        fn connected_before(&self) -> Vec<u8> {
            assert!(matches!(self.sync(), State::Synced(_)));
            *self.keys.kept.lock().unwrap() = Some(b"the-old-token".to_vec());
            let marked = br#"{"old":"copy"}"#.to_vec();
            fs::write(self.dir.join(CACHE), &marked).unwrap();
            marked
        }

        fn as_before(&self, reconnect: Option<&[u8]>, when: &str) {
            match reconnect {
                Some(cache) => {
                    assert_eq!(self.keys.now().as_deref(), Some(&b"the-old-token"[..]), "{when}");
                    assert_eq!(fs::read(self.dir.join(CACHE)).ok().as_deref(), Some(cache), "{when}");
                }
                None => {
                    assert_eq!(self.keys.now(), None, "{when}");
                    assert!(!self.dir.join(CACHE).exists(), "{when}");
                }
            }
        }
    }

    #[test]
    fn a_connect_cancelled_while_queued_is_never_made() {
        let f = fake("pace", "");
        let w = worker("raindrop-queued", &f, Box::new(|_| {}));
        w.clear();
        // A slow sync holds the thread; the Connect waits behind it and is called off there.
        *w.keys.kept.lock().unwrap() = Some(TOKEN.into());
        let (to, rx) = channel();
        let source = token_source(true, Some(&f.base), Some(TOKEN), false);
        let tx = start(w.dir.clone(), source, Some(Box::new(w.keys.clone())), quick(), w.turn.clone(), move |g, n| {
            let _ = to.send((g, n));
        });
        let w = Worker { tx, rx, turn: w.turn.clone(), keys: w.keys.clone(), dir: w.dir.clone() };
        w.tx.send(Ask::Sync { asked: true }).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        w.connect();
        w.cancel();
        assert_eq!(w.settle(), State::NotConnected);
        assert_eq!(asked(&f).iter().filter(|a| a.starts_with("/user ")).count(), 1, "only the sync's own: {:?}", asked(&f));
        assert!(!w.dir.join(CACHE).exists());
    }

    #[test]
    fn after_a_cancel_everything_is_as_before_the_connect() {
        let f = fake("tree", "");
        for reconnect in [false, true] {
            // At many moments across the pull and what follows it.
            for ms in 0..40 {
                let w = worker("raindrop-moments", &f, Box::new(|_| {}));
                let old = if reconnect { Some(w.connected_before()) } else {
                    w.clear();
                    None
                };
                w.connect();
                std::thread::sleep(Duration::from_millis(ms));
                w.cancel();
                let rest = w.settle();
                let after = w.sync();
                if reconnect {
                    assert!(matches!((&rest, &after), (State::Synced(_), State::Synced(_))), "{ms}: {rest:?} {after:?}");
                    assert_eq!(w.keys.now().as_deref(), Some(&b"the-old-token"[..]), "{ms}");
                    assert_eq!(load(&w.dir).map(|s| s.items.len()), old.as_ref().map(|_| 8).filter(|_| load(&w.dir).is_some()), "{ms}");
                } else {
                    assert_eq!((rest, after), (State::NotConnected, State::NotConnected), "{ms}");
                    w.as_before(None, &format!("{ms} ms"));
                }
            }
            // While the token is being written, and after success with the news on its way.
            for moment in ["save", "success"] {
                let turn = Arc::<Mutex<Option<Arc<AtomicU64>>>>::default();
                let t = turn.clone();
                let w = worker("raindrop-moment", &f, Box::new(move |n| {
                    if moment == "success" && matches!(n, News::Connected(_)) {
                        t.lock().unwrap().as_ref().unwrap().fetch_add(1, Ordering::SeqCst);
                    }
                }));
                *turn.lock().unwrap() = Some(w.turn.clone());
                let old = if reconnect { Some(w.connected_before()) } else {
                    w.clear();
                    None
                };
                if moment == "save" {
                    let t = w.turn.clone();
                    *w.keys.on_save.lock().unwrap() = Some(Box::new(move || {
                        t.fetch_add(1, Ordering::SeqCst);
                    }));
                }
                w.connect();
                // The turn has been moved on by the hook; the Cancel that did it follows.
                while w.turn.load(Ordering::SeqCst) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
                w.tx.send(Ask::Cancel(0)).unwrap();
                w.settle();
                w.as_before(old.as_deref(), moment);
                let after = w.sync();
                assert_eq!(matches!(after, State::Synced(_)), reconnect, "{moment}: {after:?}");
            }
        }
    }

    #[test]
    fn a_token_that_will_not_go_is_said_and_tried_again() {
        let f = fake("tree", "");
        let w = worker("raindrop-stuck", &f, Box::new(|_| {}));
        w.connect();
        loop {
            if matches!(w.rx.recv_timeout(Duration::from_secs(30)).expect("news").1, News::Connected(_)) {
                break;
            }
        }
        assert_eq!(w.keys.now().as_deref(), Some(TOKEN.as_bytes()));
        w.keys.stuck.store(true, Ordering::SeqCst);
        w.tx.send(Ask::Disconnect).unwrap();
        assert_eq!(w.settle(), State::Kept);
        assert!(!w.dir.join(CACHE).exists() && w.keys.now().is_some());
        assert_eq!(w.sync(), State::Kept, "it is not read again meanwhile");
        w.keys.stuck.store(false, Ordering::SeqCst);
        w.clear();
        assert_eq!(w.keys.now(), None);
    }

    #[test]
    fn covers_stop_at_a_disconnect_and_leave_nothing_behind() {
        let f = fake("pace", "");
        let dir = scratch_dir("raindrop-covers-gone");
        let turn = Arc::<AtomicU64>::default();
        let tx = cover_thread(dir.clone(), true, vec![], turn.clone(), || {});
        let urls: Vec<String> = (0..20).map(|n| format!("{}/img/shape{n}", f.base)).collect();
        for wait in [50, 170, 200, 330] {
            tx.send(Covers::Wanted(turn.load(Ordering::SeqCst), urls.clone())).unwrap();
            std::thread::sleep(Duration::from_millis(wait));
            turn.fetch_add(1, Ordering::SeqCst);
            tx.send(Covers::Wanted(turn.load(Ordering::SeqCst), vec![])).unwrap();
            wipe(&dir);
            std::thread::sleep(Duration::from_millis(700));
            assert!(!dir.join(COVERS).exists(), "{wait}");
        }
        assert!(asked(&f).len() < 4 * 20, "the rest were dropped: {}", asked(&f).len());
    }

    #[test]
    fn a_cover_that_failed_in_passing_is_asked_for_again() {
        let f = fake("tree", "");
        let dir = scratch_dir("raindrop-covers-again");
        let tx = cover_thread(dir.clone(), true, vec![Duration::from_millis(50); 3], Arc::default(), || {});
        let url = format!("{}/img/flaky", f.base);
        let gone = format!("{}/img/text", f.base);
        tx.send(Covers::Wanted(0, vec![url.clone(), gone])).unwrap();
        let since = Instant::now();
        while !cover_file(&dir, &url).exists() {
            assert!(since.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        let asked = asked(&f);
        assert_eq!((asked.iter().filter(|a| a.contains("flaky")).count(), asked.iter().filter(|a| a.contains("text")).count()), (2, 1), "{asked:?}");
        let mut failed = Failed::default();
        for _ in 0..3 {
            failed.again("u", &[Duration::ZERO; 2]);
        }
        assert!(failed.holds("u"), "after the last delay it is left alone");
    }

    #[test]
    fn a_keychain_that_cannot_be_read_is_not_written_over() {
        let f = fake("tree", "");
        let w = worker("raindrop-unreadable", &f, Box::new(|_| {}));
        let cache = w.connected_before();
        w.keys.unreadable.store(true, Ordering::SeqCst);
        w.connect();
        assert_eq!(w.settle(), State::NotConnected);
        w.cancel();
        w.settle();
        w.as_before(Some(&cache), "unreadable");
    }

    #[test]
    fn disconnect_wins_over_a_token_that_would_not_go() {
        assert_eq!(at_start(false, true), AtStart::Forget);
        assert_eq!(at_start(true, true), AtStart::Forget);
        assert_eq!(at_start(FLAGS_KEPT.0, FLAGS_KEPT.1), AtStart::Forget);
        assert_eq!(at_start(FLAGS_CONNECTED.0, FLAGS_CONNECTED.1), AtStart::Sync, "a new Connect since");
        assert_eq!(at_start(false, false), AtStart::Nothing);
        assert_eq!(at_start(true, false), AtStart::Sync);
    }

    #[test]
    fn covers_that_cannot_be_written_are_not_asked_for_without_end() {
        use std::os::unix::fs::PermissionsExt;
        let f = fake("tree", "");
        let dir = scratch_dir("raindrop-covers-readonly");
        let folder = dir.join(COVERS);
        fs::create_dir_all(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
        let tx = cover_thread(dir.clone(), true, vec![Duration::from_millis(10); 3], Arc::default(), || {});
        let urls: Vec<String> = (0..20).map(|n| format!("{}/img/shape{n}", f.base)).collect();
        tx.send(Covers::Wanted(0, urls.clone())).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let before = asked(&f).len();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        assert!((1..=COVERS_AT_ONCE).contains(&before), "one batch, then no more: {before}");
        tx.send(Covers::Synced).unwrap();
        let since = Instant::now();
        while !urls.iter().all(|u| cover_file(&dir, u).exists()) {
            assert!(since.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn after_a_good_sync_covers_given_up_are_asked_for_again() {
        let f = fake("tree", "");
        let dir = scratch_dir("raindrop-covers-synced");
        let tx = cover_thread(dir.clone(), true, vec![], Arc::default(), || {});
        let url = format!("{}/img/flaky", f.base);
        let text = format!("{}/img/text", f.base);
        tx.send(Covers::Wanted(0, vec![url.clone(), text])).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(!cover_file(&dir, &url).exists());
        tx.send(Covers::Synced).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(cover_file(&dir, &url).exists());
        assert_eq!(asked(&f).iter().filter(|a| a.contains("text")).count(), 1, "what was refused stays refused");
    }

    #[test]
    fn a_mark_runs_out() {
        let dir = scratch_dir("raindrop-marks");
        let old = now() - MARK_LASTS - 1;
        fs::write(dir.join(NOT_ARTICLES), format!(r#"{{"https://old.invalid/":{old},"https://new.invalid/":{}}}"#, now())).unwrap();
        assert_eq!(not_articles(&dir).into_iter().collect::<Vec<_>>(), ["https://new.invalid/"]);
        forget_not_article(&dir, "https://new.invalid/");
        assert!(not_articles(&dir).is_empty());
    }

    #[test]
    fn a_damaged_or_newer_copy_is_ignored() {
        let dir = scratch_dir("raindrop-cache");
        for bad in ["", "{", "[]", r#"{"v":2,"items":[]}"#, r#"{"v":1}"#] {
            fs::write(dir.join(CACHE), bad).unwrap();
            assert_eq!(load(&dir), None, "{bad}");
        }
        note_not_article(&dir, "https://a.example.com/");
        note_not_article(&dir, "https://b.example.com/");
        assert_eq!(not_articles(&dir).len(), 2);
    }

    #[test]
    fn covers_are_fetched_without_the_token_checked_and_cleared() {
        for bad in ["http://example.com/a.png", "https://127.0.0.1/a", "https://192.168.0.4/a", "https://10.1.2.3/a", "https://[fd00::1]/a", "https://[::1]/a", "https://169.254.169.254/a", "https://router.local/a", "https://localhost/a", "file:///etc/passwd"] {
            assert!(!cover_allowed(bad, false), "{bad}");
        }
        assert!(cover_allowed("https://rdl.ink/render/x", false));
        let f = fake("tree", "");
        let dir = scratch_dir("raindrop-covers");
        let urls: Vec<String> = ["ok", "ok2", "huge", "text", "away", "ok3"].iter().map(|n| format!("{}/img/{n}", f.base)).collect();
        let mut failed = Failed::default();
        fetch_covers(&dir, &urls, true, &mut failed, &COVER_AGAIN, &|| false);
        let kept: Vec<bool> = urls.iter().map(|u| cover_file(&dir, u).exists()).collect();
        assert_eq!(kept, [true, true, false, false, false, true]);
        assert_eq!(fetch::sniff(&fs::read(cover_file(&dir, &urls[0])).unwrap()), Some("jpg"));
        assert_eq!(failed.refused.len(), 3);
        let before = asked(&f);
        assert_eq!(before.len(), 6);
        assert!(before.iter().all(|a| a.ends_with("null")), "no token: {before:?}");
        fetch_covers(&dir, &urls, true, &mut failed, &COVER_AGAIN, &|| false);
        assert_eq!(asked(&f).len(), 6, "neither the kept nor the failed are asked again");
        let at = |s| UNIX_EPOCH + Duration::from_secs(s);
        let files = vec![("c".into(), 5, at(3)), ("a".into(), 5, at(1)), ("b".into(), 5, at(2))];
        assert_eq!(to_clear(files.clone(), 10), [PathBuf::from("a")]);
        assert_eq!(to_clear(files.clone(), 4), ["a", "b", "c"].map(PathBuf::from));
        assert!(to_clear(files, 15).is_empty());
    }
}
