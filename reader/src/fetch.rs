//! Fetching one article the user asked for: a WebKit view that is never put in a window loads the
//! link with nothing kept, Readability and our own script run over a copy of the page in a world the
//! page cannot reach, and the article's pictures are then fetched. Main thread only, except for the
//! pictures, which arrive on the URL session's own queue and are looked at from the main thread.

use crate::article::{self, Article, Block, Link};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowLevel, NSWindowStyleMask};
use objc2_foundation::*;
use objc2_web_kit::*;
use std::thread::JoinHandle;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const READABILITY: &str = include_str!("../vendor/readability/Readability.js");
const CONVERT: &str = include_str!("article.js");
const FIGURES: &str = include_str!("figures.js");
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
/// How long drawn figures are photographed for; what is not done by then stays as text.
const SHOTS_TIME: Duration = Duration::from_secs(20);
/// Where a photographed figure stands in the article until it is given its file.
const SHOT: &str = "https://murmur-shot.invalid/";
// Pages are read at the width of a laptop's window, so that they show what they show there.
const READ: f64 = 1200.0;
const WIDE: f64 = 900.0;
const TALL: f64 = 1000.0;
const TALLEST: f64 = 3000.0;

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
    shooting: Option<Shooting>,
    /// Holds the view while it photographs: a page in no window is never painted.
    stage: Option<Retained<NSWindow>>,
    /// Photographs of figures: PNG bytes by number.
    shots: HashMap<usize, Vec<u8>>,
    report: Report,
    done: Done,
}

/// The page is kept a while longer to photograph the figures it drew.
struct Shooting {
    /// The article as first read, should reading it again not work out.
    article: Article,
    /// Each one taken: its number, size in points, and the PNG being made of it.
    taken: Vec<(usize, u32, u32, JoinHandle<Option<Vec<u8>>>)>,
    count: usize,
    /// Every figure has been tried.
    looked: bool,
    since: Instant,
    /// Asked for the article again, with the photographs in place of their figures.
    again: bool,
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
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(READ, TALL));
        let view = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
        // Figures are photographed as on a light page, at two pixels to the point. The scale, and
        // below the occlusion switch, are private to WebKit: each is asked for only if it is there,
        // and without them pictures come out at one pixel to the point, or blank and so as text.
        view.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
        if msg_send![&*view, respondsToSelector: sel!(_setOverrideDeviceScaleFactor:)] {
            let _: () = msg_send![&*view, _setOverrideDeviceScaleFactor: 2.0f64];
        }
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
        shooting: None,
        stage: None,
        shots: HashMap::new(),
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
            // The article is in hand while its figures are photographed: the page stays put.
            if main && self.ivars().borrow().as_ref().is_some_and(|s| s.shooting.is_some() || s.pictures.is_some()) {
                return decide.call((WKNavigationActionPolicy::Cancel,));
            }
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
                self.fail_unless_read(f);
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
            self.fail_unless_read(Failure::Crashed);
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

    /// Ends with the failure, unless the article has already been read: then with that.
    fn fail_unless_read(&self, failure: Failure) {
        let held = self.ivars().borrow_mut().as_mut().and_then(|s| s.shooting.take());
        match held {
            Some(f) => self.take(f.article),
            None if self.ivars().borrow().as_ref().is_some_and(|s| s.pictures.is_some()) => {}
            None => self.end(Err(failure)),
        }
    }

    /// Lets the view go, stops the pictures and tells the caller, once.
    fn end(&self, result: Result<Fetched, Failure>) {
        let Some(mut state) = self.ivars().borrow_mut().take() else { return };
        unsafe {
            let _: () = msg_send![objc2::class!(NSObject), cancelPreviousPerformRequestsWithTarget: self];
        }
        drop_view(state.view.take());
        drop_stage(state.stage.take());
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
            Draw(Article),
            Reread,
            Pictures(usize, usize, bool),
        }
        let next = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            if let Some(p) = &s.pictures {
                let d = p.shared.lock().unwrap_or_else(|e| e.into_inner());
                Next::Pictures(d.finished, p.total, d.over || d.finished >= p.total || p.since.elapsed() >= PICTURES_TIME)
            } else if let Some(f) = &s.shooting {
                // A figure or a reading that never answers must not hold the article up.
                match f.since.elapsed() {
                    t if t >= SHOTS_TIME + Duration::from_secs(8) => Next::Take(s.shooting.take().expect("checked").article),
                    t if !f.again && (t >= SHOTS_TIME || f.looked && f.taken.iter().all(|x| x.3.is_finished())) => Next::Reread,
                    _ => Next::Wait,
                }
            } else if s.view.is_none() {
                Next::Fail(Failure::Link("That is not a usable link.".into()))
            } else if s.started.elapsed() >= GIVE_UP {
                match s.best.take() {
                    Some((a, n, links)) if n >= LEAST && links * 2 <= n => Next::Draw(a),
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
            Next::Draw(a) => self.draw(a),
            Next::Reread => self.reread(),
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
        self.ask(view, &format!("{READABILITY}\n{CONVERT}"), move |job, value| job.answered(document, value));
    }

    /// Runs a script of ours in the page, where the page's own cannot reach it.
    fn ask(&self, view: &WKWebView, body: &str, then: impl Fn(&Job, Option<String>) + 'static) {
        let job: Retained<Job> = unsafe { Retained::retain(self as *const Job as *mut Job) }.expect("not null");
        let answer = RcBlock::new(move |value: *mut AnyObject, _error: *mut NSError| {
            let value = unsafe { value.as_ref() }.and_then(|v| v.downcast_ref::<NSString>()).filter(|s| s.length() <= MOST_JSON).map(|s| s.to_string());
            then(&job, value);
        });
        unsafe {
            view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(&NSString::from_str(body), None, None, &WKContentWorld::defaultClientWorld(self.mtm()), Some(&answer));
        }
    }

    /// The view, while figures are being photographed: none once the fetch has ended or moved on.
    fn drawing(&self) -> Option<Retained<WKWebView>> {
        let state = self.ivars().borrow();
        let s = state.as_ref()?;
        s.shooting.as_ref().filter(|f| !f.again)?;
        s.view.clone()
    }

    /// The article is settled: its drawn figures are looked for before the page is let go.
    fn draw(&self, a: Article) {
        let view = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            let Some(view) = s.view.clone() else { return drop(state) };
            s.shooting = Some(Shooting { article: a, taken: vec![], count: 0, looked: false, since: Instant::now(), again: false });
            view
        };
        self.ask(&view, &format!("const ARG = -1;\n{FIGURES}"), |job, value| {
            let Some(view) = job.drawing() else { return };
            let v: serde_json::Value = value.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let count = v.get("count").and_then(serde_json::Value::as_u64).unwrap_or(0).min(40) as usize;
            if count == 0 {
                let a = job.ivars().borrow_mut().as_mut().and_then(|s| s.shooting.take()).map(|f| f.article);
                return a.map_or((), |a| job.take(a));
            }
            // Tall enough to hold the tallest whole.
            let tall = v.get("tallest").and_then(serde_json::Value::as_f64).unwrap_or(0.0) + 120.0;
            let size = NSSize::new(WIDE, tall.clamp(TALL, TALLEST));
            view.setFrameSize(size);
            let stage = stage(job.mtm(), &view, size);
            if let Some(s) = job.ivars().borrow_mut().as_mut() {
                s.stage = Some(stage);
            }
            if let Some(f) = job.ivars().borrow_mut().as_mut().and_then(|s| s.shooting.as_mut()) {
                f.count = count;
            }
            job.figure(0);
        });
    }

    /// Brings one figure into view, then photographs it.
    fn figure(&self, k: usize) {
        let Some(view) = self.drawing() else { return };
        let count = self.ivars().borrow().as_ref().and_then(|s| s.shooting.as_ref()).map_or(0, |f| f.count);
        if k >= count {
            // The next tick after the last PNG is made reads the article again.
            if let Some(f) = self.ivars().borrow_mut().as_mut().and_then(|s| s.shooting.as_mut()) {
                f.looked = true;
            }
            return;
        }
        self.ask(&view, &format!("const ARG = {k};\n{FIGURES}"), move |job, value| {
            let Some(view) = job.drawing() else { return };
            let v: serde_json::Value = value.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let n = |key: &str| v.get(key).and_then(serde_json::Value::as_f64).filter(|n| n.is_finite());
            let (Some(x), Some(y), Some(w), Some(h)) = (n("x"), n("y"), n("w"), n("h")) else { return job.figure(k + 1) };
            job.photograph(&view, k, NSRect::new(NSPoint::new(x, y), NSSize::new(w.min(WIDE), h.min(TALLEST))));
        });
    }

    fn photograph(&self, view: &WKWebView, k: usize, rect: NSRect) {
        let job: Retained<Job> = unsafe { Retained::retain(self as *const Job as *mut Job) }.expect("not null");
        let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            if job.drawing().is_none() {
                return;
            }
            if let Some(tiff) = unsafe { image.as_ref() }.and_then(|i| i.TIFFRepresentation()).map(|d| d.to_vec())
                && let Some(f) = job.ivars().borrow_mut().as_mut().and_then(|s| s.shooting.as_mut())
            {
                // Making the PNG takes a while: not on the main thread.
                let made = std::thread::spawn(move || objc2::rc::autoreleasepool(|_| png(&tiff)));
                f.taken.push((k, rect.size.width.round() as u32, rect.size.height.round() as u32, made));
            }
            job.figure(k + 1);
        });
        unsafe {
            let config = WKSnapshotConfiguration::new(self.mtm());
            config.setRect(rect);
            view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &done);
        }
    }

    /// Reads the article once more, each photographed figure now a picture in it.
    fn reread(&self) {
        let (view, taken) = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            let (Some(view), Some(f)) = (s.view.clone(), s.shooting.as_mut()) else { return };
            if std::mem::replace(&mut f.again, true) {
                return;
            }
            // One that cannot be kept is not put in place of its figure, whose words then stay.
            let (mut taken, mut held) = (vec![], 0);
            for (k, w, h, made) in std::mem::take(&mut f.taken) {
                if made.is_finished()
                    && let Ok(Some(png)) = made.join()
                    && png.len() <= PICTURE_MOST
                    && held + png.len() <= PICTURES_MOST
                {
                    held += png.len();
                    s.shots.insert(k, png);
                    taken.push((k, w, h));
                }
            }
            (view, taken)
        };
        view.setFrameSize(NSSize::new(READ, view.frame().size.height));
        let shots: Vec<_> = taken.iter().map(|(k, w, h)| format!("[{k},{w},{h}]")).collect();
        let body = format!("const SHOTS = [{}];\n{READABILITY}\n{CONVERT}", shots.join(","));
        self.ask(&view, &body, |job, value| {
            let Some(mut f) = job.ivars().borrow_mut().as_mut().and_then(|s| s.shooting.take()) else { return };
            let v: serde_json::Value = value.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            // A page that has changed its words meanwhile keeps the first reading.
            if let Some(a) = v.get("article").map(article::read).filter(|a| article::keeps(&f.article, a)) {
                f.article = a;
            }
            job.take(f.article);
        });
    }

    fn answered(&self, document: u64, value: Option<String>) {
        let take = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            s.evaluating = false;
            if s.document != document || s.pictures.is_some() || s.shooting.is_some() {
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
            self.draw(a);
        }
    }

    /// The article is settled: the page is let go and the pictures are asked for.
    fn take(&self, mut a: Article) {
        let (view, stage, local) = {
            let mut state = self.ivars().borrow_mut();
            let Some(s) = state.as_mut() else { return };
            a.url = s.link.as_ref().map(|l| l.url.clone()).unwrap_or_default();
            (s.view.take(), s.stage.take(), s.local)
        };
        drop_view(view);
        drop_stage(stage);
        let wanted = wanted(&a, local);
        if wanted.is_empty() {
            let (article, images) = self.named(a, &[], HashMap::new());
            self.end(Ok(Fetched { article, images }));
            return;
        }
        let (session, shared) = download(wanted.clone(), local);
        if let Some(s) = self.ivars().borrow_mut().as_mut() {
            s.pictures = Some(Pictures { article: a, session, shared, since: Instant::now(), total: wanted.len() });
        }
    }

    /// Finishes once the pictures are in.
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
        let (a, urls, got) = got;
        let (article, images) = self.named(a, &urls, got);
        self.end(Ok(Fetched { article, images }));
    }

    /// Names the photographs of figures, then the pictures that came, within the one budget.
    fn named(&self, mut a: Article, urls: &[String], mut got: HashMap<usize, Vec<u8>>) -> (Article, Vec<(String, Vec<u8>)>) {
        let mut shots = self.ivars().borrow_mut().as_mut().map(|s| std::mem::take(&mut s.shots)).unwrap_or_default();
        let mut spent = 0;
        let mut names = HashMap::new();
        let mut images = vec![];
        for b in &a.blocks {
            if let Block::Image(p) = b
                && let Some(k) = p.src.strip_prefix(SHOT).and_then(|k| k.parse::<usize>().ok())
                && let Some(bytes) = shots.remove(&k)
                && bytes.len() <= PICTURE_MOST
                && spent + bytes.len() <= PICTURES_MOST
            {
                spent += bytes.len();
                let name = format!("{}.png", images.len());
                names.insert(p.src.clone(), name.clone());
                images.push((name, bytes));
            }
        }
        for (i, url) in urls.iter().enumerate() {
            if let Some(bytes) = got.remove(&i)
                && spent + bytes.len() <= PICTURES_MOST
                && let Some(kind) = sniff(&bytes)
            {
                spent += bytes.len();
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
        (a, images)
    }
}

/// A window for the view that is never seen: see-through, far off every screen, behind the
/// desktop, deaf to the pointer and never made key. It lasts only while figures are photographed.
fn stage(mtm: MainThreadMarker, view: &WKWebView, size: NSSize) -> Retained<NSWindow> {
    let frame = NSRect::new(NSPoint::new(-30000.0, -30000.0), size);
    let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, NSWindowStyleMask::Borderless, NSBackingStoreType::Buffered, false) };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setAlphaValue(0.0);
    // Nor is it there for VoiceOver.
    window.setAccessibilityElement(false);
    view.setAccessibilityElement(false);
    window.setLevel(i32::MIN as NSWindowLevel + 10);
    window.setIgnoresMouseEvents(true);
    window.setExcludedFromWindowsMenu(true);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setCollectionBehavior(NSWindowCollectionBehavior::Transient | NSWindowCollectionBehavior::IgnoresCycle);
    unsafe {
        if msg_send![view, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)] {
            let _: () = msg_send![view, _setWindowOcclusionDetectionEnabled: false];
        }
    }
    if let Some(content) = window.contentView() {
        content.addSubview(view);
    }
    window.orderBack(None);
    window
}

fn drop_stage(window: Option<Retained<NSWindow>>) {
    if let Some(window) = window {
        window.orderOut(None);
        window.close();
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

/// A photograph as PNG, none if it came out blank.
fn png(tiff: &[u8]) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(tiff))?;
    let (w, h) = (rep.pixelsWide(), rep.pixelsHigh());
    if w < 2 || h < 2 {
        return None;
    }
    let first = rep.colorAtX_y(0, 0)?;
    let blank = (0..60).all(|i| (0..60).all(|j| rep.colorAtX_y(i * (w - 1) / 59, j * (h - 1) / 59).is_none_or(|c| c == first)));
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    (!blank).then(|| data.to_vec())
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
    lead.chain(inside).filter(|u| !u.is_empty() && !u.starts_with(SHOT) && allowed(u, local) && seen.insert(u.as_str())).take(PICTURES).cloned().collect()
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
pub struct Downloads {
    urls: Vec<String>,
    next: usize,
    finished: usize,
    /// Which picture each task is for, and what has come of it.
    tasks: HashMap<usize, (usize, Vec<u8>)>,
    got: HashMap<usize, Vec<u8>>,
    /// Those that asking again will not help: too large, not a picture, gone or led elsewhere.
    never: HashSet<usize>,
    local: bool,
    over: bool,
    limits: Limits,
}

/// How many at once, how large each and all of them may be, how long, and where they may be.
#[derive(Clone, Copy)]
pub struct Limits {
    pub at_once: usize,
    pub each: usize,
    pub all: usize,
    pub time: Duration,
    pub allowed: fn(&str, bool) -> bool,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { at_once: AT_ONCE, each: PICTURE_MOST, all: PICTURES_MOST, time: PICTURES_TIME, allowed }
    }
}

impl Downloads {
    fn start(&mut self, session: &NSURLSession) {
        while !self.over && self.tasks.len() < self.limits.at_once && self.next < self.urls.len() {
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
    download_within(urls, local, Limits::default())
}

/// The pictures that came, by their place in `urls`; for a thread other than the main one, which
/// it holds until all have come or the time is up.
pub fn download_and_wait(urls: Vec<String>, local: bool, limits: Limits) -> (HashMap<usize, Vec<u8>>, HashSet<usize>) {
    let count = urls.len();
    let (session, shared) = download_within(urls, local, limits);
    let since = Instant::now();
    loop {
        {
            let mut d = shared.lock().unwrap_or_else(|e| e.into_inner());
            if d.finished >= count || d.over || since.elapsed() > limits.time {
                d.over = true;
                let got = (std::mem::take(&mut d.got), std::mem::take(&mut d.never));
                drop(d);
                session.invalidateAndCancel();
                return got;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn download_within(urls: Vec<String>, local: bool, limits: Limits) -> (Retained<NSURLSession>, Arc<Mutex<Downloads>>) {
    let shared = Arc::new(Mutex::new(Downloads { urls, local, limits, ..Default::default() }));
    let delegate: Retained<Receiver> = {
        let this = Receiver::alloc().set_ivars(shared.clone());
        unsafe { msg_send![super(this), init] }
    };
    let config = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    config.setHTTPShouldSetCookies(false);
    config.setHTTPCookieStorage(None);
    config.setURLCache(None);
    config.setURLCredentialStorage(None);
    config.setTimeoutIntervalForResource(limits.time.as_secs_f64());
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
            let (local, allowed) = {
                let d = self.ivars().lock().unwrap_or_else(|e| e.into_inner());
                (d.local, d.limits.allowed)
            };
            let to = request.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
            let next = if allowed(&to, local) { request as *const NSURLRequest as *mut NSURLRequest } else { std::ptr::null_mut() };
            answer.call((next,));
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn completed(&self, session: &NSURLSession, task: &NSURLSessionTask, error: Option<&NSError>) {
            let status = task.response().and_then(|r| r.downcast_ref::<NSHTTPURLResponse>().map(|r| r.statusCode()));
            let ok = error.is_none() && status == Some(200);
            let mut d = self.ivars().lock().unwrap_or_else(|e| e.into_inner());
            let Some((i, bytes)) = d.tasks.remove(&task.taskIdentifier()) else { return };
            d.finished += 1;
            // A redirect that was not followed ends here with its own status.
            if matches!(status, Some(300..400 | 404 | 410)) || ok && sniff(&bytes).is_none() {
                d.never.insert(i);
            }
            let kept: usize = d.got.values().map(Vec::len).sum();
            if ok && !d.over && sniff(&bytes).is_some() {
                if kept + bytes.len() <= d.limits.all {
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
            let each = d.limits.each;
            if let Some((i, bytes)) = d.tasks.get_mut(&task.taskIdentifier()) {
                if bytes.len() + data.len() > each {
                    bytes.clear();
                    let i = *i;
                    d.never.insert(i);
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
