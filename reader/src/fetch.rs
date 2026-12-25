//! Fetching one article the user asked for: a WebKit view that is never put in a window loads the
//! link with nothing kept, Readability and our own script run over a copy of the page in a world the
//! page cannot reach, and the article's pictures are then fetched. Main thread only, except for the
//! pictures, which arrive on the URL session's own queue and are looked at from the main thread.

use crate::article::{self, Article, Block, Link};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::*;
use objc2_web_kit::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const READABILITY: &str = include_str!("../vendor/readability/Readability.js");
const CONVERT: &str = include_str!("article.js");
/// Run in the page before its own script: a hidden page must make no sound and open no line out.
const QUIET: &str = "for (const k of ['speechSynthesis','SpeechSynthesisUtterance','AudioContext','webkitAudioContext','Audio','RTCPeerConnection','webkitRTCPeerConnection']) try { Object.defineProperty(window, k, {value: undefined, writable: false, configurable: false}); } catch (e) {}";

const TICK: f64 = 0.4;
const GIVE_UP: Duration = Duration::from_secs(25);
/// Text this long that has stopped changing is taken without waiting for the page to finish.
const ENOUGH: usize = 600;
/// Less than this is no article.
const LEAST: usize = 200;
const MOST_JSON: usize = 40 << 20;

const PICTURES: usize = 100;
const AT_ONCE: usize = 6;
const PICTURE_MOST: usize = 10 << 20;
const PICTURES_MOST: usize = 60 << 20;
const PICTURES_TIME: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Loading,
    Reading,
    Pictures { done: usize, total: usize },
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Link(String),
    Pdf,
    NotAPage(String),
    Load(String),
    NoArticle,
    TimedOut,
    Crashed,
    Cancelled,
}

impl Failure {
    pub fn text(&self) -> String {
        match self {
            Failure::Link(t) | Failure::Load(t) => t.clone(),
            Failure::Pdf => "This link is a PDF: download it and add the file.".into(),
            Failure::NotAPage(kind) => format!("This link is not a web page ({kind})."),
            Failure::NoArticle => "No article found on this page.".into(),
            Failure::TimedOut => "The page took too long to load.".into(),
            Failure::Crashed => "The page stopped working while being read.".into(),
            Failure::Cancelled => "Cancelled.".into(),
        }
    }
}

/// An article ready to be saved: its pictures' names in it match those here.
#[derive(Debug)]
pub struct Fetched {
    pub article: Article,
    pub images: Vec<(String, Vec<u8>)>,
}

/// What to load.
pub enum Source {
    Web(Link),
    /// A saved page, for the developer command only: no base address, so it can reach no file.
    Html(String),
}

type Done = Box<dyn FnOnce(Result<Fetched, Failure>)>;
type Report = Box<dyn FnMut(Progress)>;

struct State {
    view: Option<Retained<WKWebView>>,
    link: Option<Link>,
    local: bool,
    started: Instant,
    committed: Option<Instant>,
    finished: Option<Instant>,
    evaluating: bool,
    /// Which document is being looked at, so that an answer about an earlier one is dropped.
    document: u64,
    previous: usize,
    best: Option<(Article, usize, usize)>,
    pictures: Option<Pictures>,
    report: Report,
    done: Done,
}

struct Pictures {
    article: Article,
    session: Retained<NSURLSession>,
    shared: Arc<Mutex<Downloads>>,
    since: Instant,
    total: usize,
}

/// A handle on a fetch under way. Dropping it does not stop the fetch.
pub struct Fetch(#[allow(dead_code)] Retained<Job>);

impl Fetch {
    /// Ends the fetch now; `done` is called with `Cancelled` if it had not been called.
    #[allow(dead_code)] // For the window that asks for an article.
    pub fn cancel(&self) {
        self.0.end(Err(Failure::Cancelled));
    }
}

/// Starts fetching. `report` and `done` are called on the main thread, `done` exactly once.
/// `local` allows plain http to this Mac, for tests.
pub fn start(mtm: MainThreadMarker, source: Source, local: bool, report: impl FnMut(Progress) + 'static, done: impl FnOnce(Result<Fetched, Failure>) + 'static) -> Fetch {
    let job: Retained<Job> = {
        let this = Job::alloc(mtm).set_ivars(RefCell::new(None));
        unsafe { msg_send![super(this), init] }
    };
    let view = unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(WKUserScript::alloc(mtm), &NSString::from_str(QUIET), WKUserScriptInjectionTime::AtDocumentStart, false);
        config.userContentController().addUserScript(&script);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1200.0, 900.0));
        let view = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*job)));
        view.setUIDelegate(Some(ProtocolObject::from_ref(&*job)));
        view
    };
    let (link, html) = match source {
        Source::Web(link) => (Some(link), None),
        Source::Html(html) => (None, Some(html)),
    };
    let url = link.as_ref().and_then(|l| NSURL::URLWithString(&NSString::from_str(&l.url)));
    let bad = link.is_some() && url.is_none();
    *job.ivars().borrow_mut() = Some(State {
        view: Some(view.clone()),
        link,
        local,
        started: Instant::now(),
        committed: None,
        finished: None,
        evaluating: false,
        document: 0,
        previous: 0,
        best: None,
        pictures: None,
        report: Box::new(report),
        done: Box::new(done),
    });
    job.report(Progress::Loading);
    if let Some(url) = url {
        let request = NSURLRequest::requestWithURL(&url);
        unsafe { view.loadRequest(&request) };
    } else if let Some(html) = html {
        unsafe { view.loadHTMLString_baseURL(&NSString::from_str(&html), None) };
    }
    // The pending tick keeps the job alive until it ends. A bad address ends at the first one, so
    // that `done` is never called before this returns.
    if bad {
        job.ivars().borrow_mut().as_mut().expect("just set").view = None;
    }
    job.again();
    Fetch(job)
}

define_class!(
    // SAFETY: NSObject allows subclassing, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<State>>]
    struct Job;

    impl Job {
        #[unsafe(method(tick))]
        fn tick(&self) {
            self.step();
        }
    }

    unsafe impl NSObjectProtocol for Job {}

    unsafe impl WKNavigationDelegate for Job {
        #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
        fn challenged(&self, _view: &WKWebView, challenge: &NSURLAuthenticationChallenge, answer: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
            answer.call((disposition(challenge), std::ptr::null_mut()));
        }

        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn action(&self, _view: &WKWebView, action: &WKNavigationAction, decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let url = unsafe { action.request().URL() };
            let text = url.as_ref().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
            let scheme = text.split(':').next().unwrap_or("").to_ascii_lowercase();
            let main = unsafe { action.targetFrame() }.is_some_and(|f| unsafe { f.isMainFrame() });
            let new_window = unsafe { action.targetFrame() }.is_none();
            let local = self.ivars().borrow().as_ref().is_some_and(|s| s.local);
            // The page itself goes only where a pasted link could: https, and not to this Mac.
            let allowed = !new_window
                && !unsafe { action.shouldPerformDownload() }
                && matches!(scheme.as_str(), "http" | "https" | "about")
                && (!main || scheme == "about" || article::normalise(&text, local).is_ok_and(|l| scheme == "https" || (local && l.url.starts_with("http:"))));
            decide.call((if allowed { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
            if !allowed && main && self.ivars().borrow().as_ref().is_some_and(|s| s.committed.is_none()) {
                self.end(Err(Failure::Load("The link leads somewhere that cannot be opened safely (the site may not offer https).".into())));
            }
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn response(&self, _view: &WKWebView, answer: &WKNavigationResponse, decide: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let main = unsafe { answer.isForMainFrame() };
            let response = unsafe { answer.response() };
            let kind = response.MIMEType().map(|s| s.to_string()).unwrap_or_default().to_ascii_lowercase();
            let status = response.downcast_ref::<NSHTTPURLResponse>().map_or(200, |r| r.statusCode());
            let failure = match () {
                _ if !main => None,
                _ if status >= 400 => Some(Failure::Load(format!("The page could not be loaded (error {status})."))),
                _ if kind == "application/pdf" => Some(Failure::Pdf),
                _ if !matches!(kind.as_str(), "text/html" | "application/xhtml+xml") => Some(Failure::NotAPage(kind.chars().take(60).collect())),
                _ => None,
            };
            let allow = failure.is_none() && unsafe { answer.canShowMIMEType() };
            decide.call((if allow { WKNavigationResponsePolicy::Allow } else { WKNavigationResponsePolicy::Cancel },));
            if let Some(f) = failure {
                self.end(Err(f));
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, _view: &WKWebView, _n: Option<&WKNavigation>) {
            if let Some(s) = self.ivars().borrow_mut().as_mut() {
                s.committed = Some(Instant::now());
                s.finished = None;
                s.document += 1;
                s.previous = 0;
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _view: &WKWebView, _n: Option<&WKNavigation>) {
            if let Some(s) = self.ivars().borrow_mut().as_mut() {
                s.finished = Some(Instant::now());
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_early(&self, _view: &WKWebView, _n: Option<&WKNavigation>, error: &NSError) {
            self.load_failed(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed(&self, _view: &WKWebView, _n: Option<&WKNavigation>, error: &NSError) {
            self.load_failed(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn gone(&self, _view: &WKWebView) {
            self.end(Err(Failure::Crashed));
        }
    }

    // Alerts, new windows and file choosers do nothing without a delegate method; the camera and
    // microphone would ask, so they are refused.
    unsafe impl WKUIDelegate for Job {
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn capture(&self, _view: &WKWebView, _origin: &WKSecurityOrigin, _frame: &WKFrameInfo, _kind: WKMediaCaptureType, decide: &DynBlock<dyn Fn(WKPermissionDecision)>) {
            decide.call((WKPermissionDecision::Deny,));
        }
    }
);

impl Job {
    fn again(&self) {
        unsafe {
            // In the common modes, so that it goes on while a menu is open.
            let modes = NSArray::from_slice(&[NSRunLoopCommonModes]);
            let _: () = msg_send![self, performSelector: sel!(tick), withObject: None::<&AnyObject>, afterDelay: TICK, inModes: &*modes];
        }
    }

    fn report(&self, p: Progress) {
        // Called with nothing borrowed, as it may cancel.
        let report = self.ivars().borrow_mut().as_mut().map(|s| std::mem::replace(&mut s.report, Box::new(|_| {})));
        if let Some(mut report) = report {
            report(p);
            if let Some(s) = self.ivars().borrow_mut().as_mut() {
                s.report = report;
            }
        }
    }

    /// Lets the view go, stops the pictures and tells the caller, once.
    fn end(&self, result: Result<Fetched, Failure>) {
        let Some(mut state) = self.ivars().borrow_mut().take() else { return };
        unsafe {
            let _: () = msg_send![objc2::class!(NSObject), cancelPreviousPerformRequestsWithTarget: self];
        }
        drop_view(state.view.take());
        if let Some(p) = state.pictures.take() {
            stop_pictures(&p);
        }
        (state.done)(result);
    }

    fn load_failed(&self, error: &NSError) {
        // Cancelled by us, or replaced by another load.
        if error.code() == -999 || error.code() == 102 {
            return;
        }
        let upgraded = {
            let state = self.ivars().borrow();
            let Some(s) = state.as_ref() else { return };
            // With a document already there, what it holds is still looked at.
            if s.committed.is_some() || s.pictures.is_some() {
                return;
            }
            s.link.as_ref().is_some_and(|l| l.upgraded)
        };
        let why = error.localizedDescription().to_string();
        let hint = if upgraded { " The link was http and the site may not offer https." } else { "" };
        self.end(Err(Failure::Load(format!("Could not load the page: {why}{hint}"))));
    }

    fn step(&self) {
        enum Next {
            Wait,
            Read(Retained<WKWebView>, u64),
            Fail(Failure),
            Take(Article),
            Pictures(usize, usize, bool),
        }
        let next = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            if let Some(p) = &s.pictures {
                let d = p.shared.lock().unwrap_or_else(|e| e.into_inner());
                Next::Pictures(d.finished, p.total, d.over || d.finished >= p.total || p.since.elapsed() >= PICTURES_TIME)
            } else if s.view.is_none() {
                Next::Fail(Failure::Link("That is not a usable link.".into()))
            } else if s.started.elapsed() >= GIVE_UP {
                match s.best.take() {
                    Some((a, n, links)) if n >= LEAST && links * 2 <= n => Next::Take(a),
                    _ if s.committed.is_none() => Next::Fail(Failure::TimedOut),
                    _ => Next::Fail(Failure::NoArticle),
                }
            } else if !s.evaluating && s.committed.is_some_and(|t| t.elapsed() >= Duration::from_millis(300)) {
                s.evaluating = true;
                Next::Read(s.view.clone().expect("checked"), s.document)
            } else {
                Next::Wait
            }
        };
        self.again();
        match next {
            Next::Wait => {}
            Next::Fail(f) => self.end(Err(f)),
            Next::Take(a) => self.take(a),
            Next::Read(view, document) => self.read(&view, document),
            Next::Pictures(done, total, over) => {
                self.report(Progress::Pictures { done, total });
                if over {
                    self.gathered();
                }
            }
        }
    }

    /// Asks the page's copy for its article.
    fn read(&self, view: &WKWebView, document: u64) {
        let mtm = self.mtm();
        let body = format!("{READABILITY}\n{CONVERT}");
        let job: Retained<Job> = unsafe { Retained::retain(self as *const Job as *mut Job) }.expect("not null");
        let answer = RcBlock::new(move |value: *mut AnyObject, _error: *mut NSError| {
            let value = unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSString>()).filter(|s| s.length() <= MOST_JSON).map(|s| s.to_string());
            job.answered(document, value);
        });
        unsafe {
            view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(&NSString::from_str(&body), None, None, &WKContentWorld::defaultClientWorld(mtm), Some(&answer));
        }
    }

    fn answered(&self, document: u64, value: Option<String>) {
        let take = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            s.evaluating = false;
            if s.document != document || s.pictures.is_some() {
                return;
            }
            let v: serde_json::Value = value.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let number = |k: &str| v.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize;
            let (n, links) = (number("chars"), number("links"));
            let loading = v.get("ready").and_then(serde_json::Value::as_str) != Some("interactive") && v.get("ready").and_then(serde_json::Value::as_str) != Some("complete");
            let found = v.get("article").map(article::read).filter(|a| !a.blocks.is_empty());
            let stable = n == s.previous;
            s.previous = n;
            let settled = s.finished.map(|t| t.elapsed());
            let Some(found) = found else {
                if settled.is_some_and(|t| t >= Duration::from_secs(5)) {
                    drop(state);
                    self.end(Err(Failure::NoArticle));
                }
                return;
            };
            // A list of links is a front page or a search, not an article.
            let good = links * 2 <= n;
            if good && stable && ((n >= ENOUGH && !loading) || (n >= LEAST && settled.is_some_and(|t| t >= Duration::from_secs(2)))) {
                Some(found)
            } else if settled.is_some_and(|t| t >= Duration::from_secs(5)) && stable && (!good || n < LEAST) {
                drop(state);
                self.end(Err(Failure::NoArticle));
                return;
            } else {
                if s.best.as_ref().is_none_or(|b| n >= b.1) {
                    s.best = Some((found, n, links));
                }
                None
            }
        };
        self.report(Progress::Reading);
        if let Some(a) = take {
            self.take(a);
        }
    }

    /// The article is settled: the page is let go and the pictures are asked for.
    fn take(&self, mut a: Article) {
        let (view, local) = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            a.url = s.link.as_ref().map(|l| l.url.clone()).unwrap_or_default();
            (s.view.take(), s.local)
        };
        drop_view(view);
        let wanted = wanted(&a, local);
        if wanted.is_empty() {
            self.end(Ok(Fetched { article: a, images: vec![] }));
            return;
        }
        let (session, shared) = download(wanted.clone(), local);
        if let Some(s) = self.ivars().borrow_mut().as_mut() {
            s.pictures = Some(Pictures { article: a, session, shared, since: Instant::now(), total: wanted.len() });
        }
    }

    /// Names the pictures that came, and finishes.
    fn gathered(&self) {
        let got = {
            let mut state = self.ivars().borrow_mut();
            let Some(mut p) = state.as_mut().and_then(|s| s.pictures.take()) else { return };
            stop_pictures(&p);
            let mut d = p.shared.lock().unwrap_or_else(|e| e.into_inner());
            let got = std::mem::take(&mut d.got);
            let urls = std::mem::take(&mut d.urls);
            drop(d);
            let article = std::mem::take(&mut p.article);
            (article, urls, got)
        };
        let (mut a, urls, mut got) = got;
        let mut names = HashMap::new();
        let mut images = vec![];
        for (i, url) in urls.iter().enumerate() {
            if let Some(bytes) = got.remove(&i)
                && let Some(kind) = sniff(&bytes)
            {
                let name = format!("{}.{kind}", images.len());
                names.insert(url.clone(), name.clone());
                images.push((name, bytes));
            }
        }
        for b in &mut a.blocks {
            if let Block::Image(p) = b {
                p.file = names.get(&p.src).cloned().unwrap_or_default();
            }
        }
        // The lead picture, or else the first one there is.
        a.lead = names.get(&a.lead_src).cloned().or_else(|| images.first().map(|i| i.0.clone())).unwrap_or_default();
        self.end(Ok(Fetched { article: a, images }));
    }
}

fn drop_view(view: Option<Retained<WKWebView>>) {
    if let Some(view) = view {
        unsafe {
            view.stopLoading();
            view.setNavigationDelegate(None);
            view.setUIDelegate(None);
        }
    }
}

/// The addresses of the pictures to fetch: the lead one first, each once. https only, but for this
/// Mac in a test.
fn wanted(a: &Article, local: bool) -> Vec<String> {
    let lead = std::iter::once(&a.lead_src);
    let inside = a.blocks.iter().filter_map(|b| match b {
        Block::Image(p) => Some(&p.src),
        _ => None,
    });
    let mut seen = HashSet::new();
    lead.chain(inside).filter(|u| !u.is_empty() && allowed(u, local) && seen.insert(u.as_str())).take(PICTURES).cloned().collect()
}

fn allowed(url: &str, local: bool) -> bool {
    url.starts_with("https://") && article::normalise(url, local).is_ok() || local && url.starts_with("http://127.0.0.1")
}

/// What a picture is by its first bytes, or None if it is no picture we keep.
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if b.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return Some("webp");
    }
    if b.len() > 12 && &b[4..8] == b"ftyp" && (&b[8..12] == b"avif" || &b[8..12] == b"avis") {
        return Some("avif");
    }
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with("<svg") || (head.starts_with("<?xml") || head.starts_with("<!--") || head.starts_with("<!DOCTYPE svg")) && head.contains("<svg")).then_some("svg")
}

// ---- The pictures ----

#[derive(Default)]
struct Downloads {
    urls: Vec<String>,
    next: usize,
    finished: usize,
    /// Which picture each task is for, and what has come of it.
    tasks: HashMap<usize, (usize, Vec<u8>)>,
    got: HashMap<usize, Vec<u8>>,
    local: bool,
    over: bool,
}

impl Downloads {
    fn start(&mut self, session: &NSURLSession) {
        while !self.over && self.tasks.len() < AT_ONCE && self.next < self.urls.len() {
            let i = self.next;
            self.next += 1;
            match NSURL::URLWithString(&NSString::from_str(&self.urls[i])) {
                Some(url) => {
                    let task = session.dataTaskWithURL(&url);
                    self.tasks.insert(task.taskIdentifier(), (i, vec![]));
                    task.resume();
                }
                None => self.finished += 1,
            }
        }
    }
}

/// Marked over first, so that what completes while cancelling starts nothing new.
fn stop_pictures(p: &Pictures) {
    p.shared.lock().unwrap_or_else(|e| e.into_inner()).over = true;
    p.session.invalidateAndCancel();
}

/// Only the server's certificate is looked at, as usual. Nothing is ever signed in to.
fn disposition(challenge: &NSURLAuthenticationChallenge) -> NSURLSessionAuthChallengeDisposition {
    let method = challenge.protectionSpace().authenticationMethod();
    if &*method == unsafe { NSURLAuthenticationMethodServerTrust } {
        NSURLSessionAuthChallengeDisposition::PerformDefaultHandling
    } else {
        NSURLSessionAuthChallengeDisposition::RejectProtectionSpace
    }
}

fn download(urls: Vec<String>, local: bool) -> (Retained<NSURLSession>, Arc<Mutex<Downloads>>) {
    let shared = Arc::new(Mutex::new(Downloads { urls, local, ..Default::default() }));
    let delegate: Retained<Receiver> = {
        let this = Receiver::alloc().set_ivars(shared.clone());
        unsafe { msg_send![super(this), init] }
    };
    let config = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    config.setHTTPShouldSetCookies(false);
    config.setHTTPCookieStorage(None);
    config.setURLCache(None);
    config.setURLCredentialStorage(None);
    config.setTimeoutIntervalForResource(PICTURES_TIME.as_secs_f64());
    // The session holds its delegate until it is invalidated.
    let session = unsafe { NSURLSession::sessionWithConfiguration_delegate_delegateQueue(&config, Some(ProtocolObject::from_ref(&*delegate)), None) };
    shared.lock().unwrap_or_else(|e| e.into_inner()).start(&session);
    (session, shared)
}

define_class!(
    // SAFETY: NSObject allows subclassing, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Mutex<Downloads>>]
    struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}
    unsafe impl NSURLSessionDelegate for Receiver {}

    unsafe impl NSURLSessionTaskDelegate for Receiver {
        // With no session-wide method, the server's certificate is asked about here too.
        #[unsafe(method(URLSession:task:didReceiveChallenge:completionHandler:))]
        fn challenged(&self, _s: &NSURLSession, _t: &NSURLSessionTask, challenge: &NSURLAuthenticationChallenge, answer: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>) {
            answer.call((disposition(challenge), std::ptr::null_mut()));
        }

        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn redirected(&self, _s: &NSURLSession, _t: &NSURLSessionTask, _r: &NSHTTPURLResponse, request: &NSURLRequest, answer: &DynBlock<dyn Fn(*mut NSURLRequest)>) {
            let local = self.ivars().lock().unwrap_or_else(|e| e.into_inner()).local;
            let to = request.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
            let next = if allowed(&to, local) { request as *const NSURLRequest as *mut NSURLRequest } else { std::ptr::null_mut() };
            answer.call((next,));
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn completed(&self, session: &NSURLSession, task: &NSURLSessionTask, error: Option<&NSError>) {
            let ok = error.is_none() && task.response().and_then(|r| r.downcast_ref::<NSHTTPURLResponse>().map(|r| r.statusCode())) == Some(200);
            let mut d = self.ivars().lock().unwrap_or_else(|e| e.into_inner());
            let Some((i, bytes)) = d.tasks.remove(&task.taskIdentifier()) else { return };
            d.finished += 1;
            let kept: usize = d.got.values().map(Vec::len).sum();
            if ok && !d.over && sniff(&bytes).is_some() {
                if kept + bytes.len() <= PICTURES_MOST {
                    d.got.insert(i, bytes);
                } else {
                    // The room for pictures is spent: no more are asked for.
                    d.over = true;
                    session.invalidateAndCancel();
                }
            }
            d.start(session);
        }
    }

    unsafe impl NSURLSessionDataDelegate for Receiver {
        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn received(&self, _s: &NSURLSession, task: &NSURLSessionDataTask, data: &NSData) {
            let mut d = self.ivars().lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, bytes)) = d.tasks.get_mut(&task.taskIdentifier()) {
                if bytes.len() + data.len() > PICTURE_MOST {
                    bytes.clear();
                    task.cancel();
                } else {
                    bytes.extend_from_slice(&data.to_vec());
                }
            }
        }
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_known_by_their_first_bytes() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxx"), Some("png"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(sniff(b"\0\0\0\x20ftypavif\0\0"), Some("avif"));
        assert_eq!(sniff(b"<?xml version=\"1.0\"?><svg/>"), Some("svg"));
        for bad in [&b""[..], b"<html><svg/>", b"MZ\x90", b"%PDF-1.4"] {
            assert_eq!(sniff(bad), None);
        }
    }

    #[test]
    fn only_https_pictures_are_asked_for() {
        assert!(allowed("https://a.example/x.png", false));
        for bad in ["http://a.example/x.png", "https://127.0.0.1/x", "http://127.0.0.1/x", "file:///etc/passwd", "https://u:p@a.example/x"] {
            assert!(!allowed(bad, false), "{bad}");
        }
        assert!(allowed("http://127.0.0.1:8000/x.png", true));
    }
}
