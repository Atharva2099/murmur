//! The page an article is read in: a locked-down web view, made when an article is opened and
//! dropped with it. The page is our own HTML and runs no script of its own; nothing is kept, and
//! only the `murmur-article:` scheme is answered, so nothing is asked of the network. Our script
//! (page.js) runs in a separate world and only tells us of clicks and scrolling.

use crate::article;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_web_kit::*;
use std::path::PathBuf;

const SCRIPT: &str = include_str!("page.js");
const PAGE: &str = "murmur-article:page";
const PICTURE_MOST: u64 = 12 << 20;

/// What the page says, checked as it comes in.
#[derive(Debug)]
pub enum Event {
    Ready,
    /// A click, on sentence `n` if on one.
    Click { n: Option<usize>, count: isize },
    /// The first sentence on screen, whether the mark is, and whether the user did the scrolling.
    Scroll { first: usize, top: f64, seen: bool, user: bool },
    /// Whether what is under the pointer can scroll to the left or right.
    Side { left: bool, right: bool },
    /// A press on entry `i` of the contents, counted as the sections are.
    Contents(usize),
    /// The page's process has stopped.
    Gone,
    /// The network could not be shut off, so the page is not shown.
    Refused,
}

fn read(text: &str, generation: u64, count: usize) -> Option<Event> {
    let v: serde_json::Value = serde_json::from_str(text.get(..text.len().min(300))?).ok()?;
    let number = |k: &str| v.get(k).and_then(|n| n.as_u64()).map(|n| n as usize).filter(|&n| n < count);
    let flag = |k: &str| v.get(k).and_then(|b| b.as_bool());
    if v.get("g")?.as_u64()? != generation {
        return None;
    }
    match v.get("t")?.as_str()? {
        "ready" => Some(Event::Ready),
        "click" => Some(Event::Click { n: number("n"), count: v.get("count")?.as_u64()?.min(9) as isize }),
        "contents" => number("n").map(Event::Contents),
        "scroll" => Some(Event::Scroll { first: number("first")?, top: v.get("top").and_then(|t| t.as_f64()).unwrap_or(0.0), seen: flag("seen")?, user: flag("user")? }),
        "side" => Some(Event::Side { left: flag("left")?, right: flag("right")? }),
        _ => None,
    }
}

struct Served {
    html: String,
    folder: PathBuf,
    generation: u64,
    count: usize,
    send: fn(u64, Event),
}

impl Served {
    /// The page, the stylesheet, and this article's own pictures. Nothing else.
    fn answer(&self, url: &str) -> Option<(Vec<u8>, &'static str)> {
        if url == PAGE {
            return Some((self.html.clone().into_bytes(), "text/html; charset=utf-8"));
        }
        let name = url.strip_prefix("murmur-article:")?;
        if name == "article.css" {
            return Some((article::CSS.as_bytes().to_vec(), "text/css; charset=utf-8"));
        }
        if !article::good_image(name) {
            return None;
        }
        let path = self.folder.join(name);
        // A plain file of its own, not a way to somewhere else.
        let about = std::fs::symlink_metadata(&path).ok().filter(|m| m.is_file() && m.len() <= PICTURE_MOST)?;
        let bytes = std::fs::read(&path).ok().filter(|b| b.len() as u64 <= about.len())?;
        let kind = match name.rsplit('.').next()? {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "svg" => "image/svg+xml",
            "avif" => "image/avif",
            _ => return None,
        };
        Some((bytes, kind))
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Served]
    struct Host;

    unsafe impl NSObjectProtocol for Host {}

    unsafe impl WKURLSchemeHandler for Host {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _view: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            let Some(url) = (unsafe { task.request() }).URL() else { return };
            let found = url.absoluteString().and_then(|u| self.ivars().answer(&u.to_string()));
            let (status, (bytes, kind)) = found.map_or((404, (vec![], "text/plain")), |f| (200, f));
            let keys = [ns_string!("Content-Type"), ns_string!("Content-Length"), ns_string!("X-Content-Type-Options")];
            let values = [NSString::from_str(kind), NSString::from_str(&bytes.len().to_string()), NSString::from_str("nosniff")];
            let headers = NSDictionary::from_slices(&keys, &[&*values[0], &*values[1], &*values[2]]);
            let Some(response) = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(NSHTTPURLResponse::alloc(), &url, status, Some(ns_string!("HTTP/1.1")), Some(&headers)) else { return };
            unsafe {
                task.didReceiveResponse(&response);
                task.didReceiveData(&NSData::from_vec(bytes));
                task.didFinish();
            }
        }

        // Answered at once, so there is never one to stop.
        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _view: &WKWebView, _task: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }

    unsafe impl WKScriptMessageHandler for Host {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn message(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            let Ok(text) = (unsafe { message.body() }).downcast::<NSString>() else { return };
            let s = self.ivars();
            if let Some(e) = read(&text.to_string(), s.generation, s.count) {
                (s.send)(s.generation, e);
            }
        }
    }

    unsafe impl WKNavigationDelegate for Host {
        /// Our page and nothing else is loaded here. A link the user clicks goes to the browser.
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(&self, _view: &WKWebView, action: &WKNavigationAction, decide: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let url = unsafe { action.request() }.URL();
            let address = url.as_ref().and_then(|u| u.absoluteString()).map(|u| u.to_string()).unwrap_or_default();
            if address == PAGE && unsafe { action.navigationType() } != WKNavigationType::LinkActivated {
                return decide.call((WKNavigationActionPolicy::Allow,));
            }
            if unsafe { action.navigationType() } == WKNavigationType::LinkActivated && article::web_address(&address) {
                if let Some(url) = url {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                }
            }
            decide.call((WKNavigationActionPolicy::Cancel,));
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn gone(&self, _view: &WKWebView) {
            let s = self.ivars();
            (s.send)(s.generation, Event::Gone);
        }
    }
);

define_class!(
    #[unsafe(super(WKWebView, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    /// Whether this is a test run's, whose window is never in front.
    #[ivars = bool]
    struct PageView;

    impl PageView {
        /// A click that only brings the window forward is not for the page. A test run's window
        /// never comes forward, so there every click is.
        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            *self.ivars()
        }

        /// Only what loads nothing: copying and looking up.
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn menu(&self, menu: &NSMenu, _event: &NSEvent) {
            for item in menu.itemArray().iter() {
                let id = item.identifier().map(|i| i.to_string()).unwrap_or_default();
                if !["WKMenuItemIdentifierCopy", "WKMenuItemIdentifierLookUp"].contains(&id.as_str()) {
                    menu.removeItem(&item);
                }
            }
        }
    }
);

/// Everything that would go over the network, whoever asks for it.
// WebKit's filters have no "either", so one for each.
const NO_NETWORK: &str = r#"[{"trigger":{"url-filter":"^http"},"action":{"type":"block"}},{"trigger":{"url-filter":"^ws"},"action":{"type":"block"}},{"trigger":{"url-filter":"^ftp"},"action":{"type":"block"}}]"#;

/// Loads our page once the network has been shut off for the view, and not otherwise. The page's
/// own policy already lets nothing out, and it runs no script; this holds for our script too.
fn load_shut(mtm: MainThreadMarker, view: Retained<PageView>, rules: &str, generation: u64, send: fn(u64, Event)) {
    // Always later: a list that will not compile can be answered at once, before the caller has
    // finished putting the page in place.
    let refuse = move || unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block2::RcBlock::new(move || send(generation, Event::Refused))) };
    let place = std::env::temp_dir().join("murmur-reader-rules");
    let store = place.to_str().and_then(|p| unsafe { WKContentRuleListStore::storeWithURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(p))), mtm) });
    let Some(store) = store else {
        return refuse();
    };
    let done = block2::RcBlock::new(move |rules: *mut WKContentRuleList, _: *mut NSError| {
        // Not if it has been closed meanwhile.
        if unsafe { view.superview() }.is_none() {
            return;
        }
        let Some(rules) = (unsafe { rules.as_ref() }) else { return refuse() };
        unsafe { view.configuration().userContentController().addContentRuleList(rules) };
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(PAGE)) {
            unsafe { view.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        }
    });
    unsafe { store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(ns_string!("no-network-2")), Some(&NSString::from_str(rules)), Some(&done)) };
}

pub struct Web {
    view: Retained<PageView>,
    // The view keeps only a weak hold on its delegate.
    _host: Retained<Host>,
}

impl Web {
    /// Puts the page over `below` and starts loading it. `send` hears of it on the main thread.
    #[allow(clippy::too_many_arguments)]
    pub fn new(mtm: MainThreadMarker, below: &NSView, html: String, folder: PathBuf, count: usize, generation: u64, size: f64, smooth: bool, hidden: bool, send: fn(u64, Event)) -> Option<Web> {
        let host = Host::alloc(mtm).set_ivars(Served { html, folder, generation, count, send });
        let host: Retained<Host> = unsafe { msg_send![super(host), init] };
        let view: Retained<PageView> = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            config.defaultWebpagePreferences().setAllowsContentJavaScript(false);
            // It asks a server about pages, and this one never goes online.
            config.preferences().setFraudulentWebsiteWarningEnabled(false);
            config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
            config.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&*host)), ns_string!("murmur-article"));
            let world = WKContentWorld::defaultClientWorld(mtm);
            let controller = config.userContentController();
            controller.addScriptMessageHandler_contentWorld_name(ProtocolObject::from_ref(&*host), &world, ns_string!("murmur"));
            // In a block of its own, so that running it twice would not clash.
            let source = format!("{{ const G = {generation}, SIZE = {size}, SMOOTH = {smooth};\n{SCRIPT}\n}}");
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(WKUserScript::alloc(mtm), &NSString::from_str(&source), WKUserScriptInjectionTime::AtDocumentEnd, true, &world);
            controller.addUserScript(&script);
            msg_send![super(PageView::alloc(mtm).set_ivars(hidden)), initWithFrame: below.frame(), configuration: &*config]
        };
        view.setAutoresizingMask(below.autoresizingMask());
        // Until its page is drawn it lets the window's ground show, where it would be white.
        // WebKit has no public way to say so on a Mac.
        let draws = sel!(_setDrawsBackground:);
        if view.respondsToSelector(draws) {
            let _: () = unsafe { msg_send![&*view, _setDrawsBackground: false] };
        }
        // A test run's window is behind everything, where WebKit would not bother to draw.
        if hidden {
            let _: () = unsafe { msg_send![&*view, _setWindowOcclusionDetectionEnabled: false] };
        }
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*host)));
            view.setAllowsLinkPreview(false);
            view.setAllowsBackForwardNavigationGestures(false);
        }
        // Dropped files and links are the window's to open.
        view.unregisterDraggedTypes();
        let above = unsafe { below.superview() }?;
        above.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Above, Some(below));
        // For a test run to try what happens when the rules will not compile.
        let broken = hidden && std::env::var_os("MURMUR_READER_NO_RULES").is_some();
        load_shut(mtm, view.clone(), if broken { "nonsense" } else { NO_NETWORK }, generation, send);
        Some(Web { view, _host: host })
    }

    pub fn view(&self) -> &NSView {
        &self.view
    }

    /// Runs a line of ours in our world; `then` gets what it gives back, as text.
    pub fn run(&self, script: &str, then: Option<Box<dyn Fn(String)>>) {
        let mtm = self.view.mtm();
        let done = then.map(|then| {
            block2::RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
                let value = unsafe { value.as_ref() }.map(|v| {
                    let text: Retained<NSString> = unsafe { msg_send![v, description] };
                    text.to_string()
                });
                then(value.unwrap_or_else(|| unsafe { error.as_ref() }.map_or_else(String::new, |e| e.localizedDescription().to_string())));
            })
        });
        unsafe {
            let world = WKContentWorld::defaultClientWorld(mtm);
            self.view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&NSString::from_str(script), None, &world, done.as_deref());
        }
    }

    /// Loads our page again, after its process stopped.
    pub fn reload(&self) {
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(PAGE)) {
            unsafe { self.view.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        }
    }

    /// The process behind the page, for test runs.
    pub fn process(&self) -> i32 {
        unsafe { msg_send![&*self.view, _webProcessIdentifier] }
    }

    /// The web view's own picture of itself, for test runs.
    pub fn snapshot(&self, then: impl Fn(Retained<NSImage>) + 'static) {
        let done = block2::RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            if let Some(image) = unsafe { Retained::retain(image) } {
                then(image);
            }
        });
        unsafe { self.view.takeSnapshotWithConfiguration_completionHandler(None, &done) };
    }
}

impl Drop for Web {
    /// Everything that holds on is let go, so that the page's process ends.
    fn drop(&mut self) {
        unsafe {
            self.view.stopLoading();
            self.view.setNavigationDelegate(None);
            let controller = self.view.configuration().userContentController();
            controller.removeAllScriptMessageHandlers();
            controller.removeAllUserScripts();
        }
        self.view.removeFromSuperview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_messages_of_this_page_in_range_are_heard() {
        assert!(matches!(read(r#"{"g":3,"t":"click","n":4,"count":1}"#, 3, 5), Some(Event::Click { n: Some(4), count: 1 })));
        assert!(matches!(read(r#"{"g":3,"t":"click","n":5,"count":1}"#, 3, 5), Some(Event::Click { n: None, .. })));
        assert!(read(r#"{"g":2,"t":"ready"}"#, 3, 5).is_none());
        assert!(read(r#"{"g":3,"t":"scroll","first":9,"seen":true,"user":true}"#, 3, 5).is_none());
        assert!(read("nonsense", 3, 5).is_none());
    }

    #[test]
    fn only_the_page_the_stylesheet_and_pictures_are_served() {
        fn none(_: u64, _: Event) {}
        let s = Served { html: "x".into(), folder: std::env::temp_dir(), generation: 1, count: 1, send: none };
        assert!(s.answer(PAGE).is_some() && s.answer("murmur-article:article.css").is_some());
        for bad in ["murmur-article:article.json", "murmur-article:../x.png", "file:///etc/hosts", "https://a.example/x.png"] {
            assert!(s.answer(bad).is_none(), "{bad}");
        }
    }
}
