//! The window: PDFKit's view, the menu, clicks and arrow keys, the tint on the marked sentence,
//! and the work of copying pages and laying them out while the window stays live.
//!
//! AppKit calls back into this file from inside calls made by it, so `State` is only borrowed for
//! as long as it takes to read or change it, never across a call into AppKit.

use crate::article;
use crate::audio::{self, Player};
use crate::bar::{self, Bar};
use crate::browse;
use crate::cover;
use crate::darkpage;
use crate::fetch;
use crate::glider::{self, Glider};
use crate::history::{self, Place, Spot};
use crate::home::{self, Corner, Home, TitleBar};
use crate::layout::{self, Page, Rect};
use crate::library::{self, Failure, Library, Saved};
use crate::media;
use crate::pdf::{self, Capture, Document};
use crate::raindrop;
use crate::shelf;
use crate::play::{self, Cmd, Engine};
use crate::reader::{self, Book, Pos, Reader};
use crate::sections::{self, Section};
use crate::theme;
use crate::voice::{self, Voice};
use crate::web;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{AnyThread, DefinedClass, Encoding, MainThreadMarker, MainThreadOnly, Message, RefEncode, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_pdf_kit::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const NAME: &str = "Murmur Reader";
/// Main-thread time one slice of page copying takes, and the gap left after it for everything else.
const SLICE: Duration = Duration::from_millis(8);
const GAP: f64 = 0.004;
/// The time between tellings of the copying thread where the reader is.
const LOOK: f64 = 0.01;
/// The longest a click waits, to see whether it is half of a double click.
const HOLD: f64 = 0.25;
/// A pointer that moved further than this was dragging, not clicking.
const STILL: f64 = 4.0;
/// The least time between two saves of the place, while it moves.
const SAVE: Duration = Duration::from_secs(5);
/// An import taking longer than this says that it is going on.
const SLOW: f64 = 0.3;
/// The least time between two workings out of the section on screen, while scrolling.
const SECTION: Duration = Duration::from_millis(150);

// ---- Main thread ----

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(q: *const c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
}

fn on_main(f: impl FnOnce() + Send + 'static) {
    extern "C" fn run(p: *mut c_void) {
        let f = unsafe { Box::from_raw(p as *mut Box<dyn FnOnce() + Send>) };
        f()
    }
    let b: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(b).cast(), run) }
}

// ---- The voice thread ----

impl play::Speech for Voice {
    fn rate(&self) -> u32 {
        Voice::rate(self)
    }
    fn ready(&mut self, voice: &str) -> Result<(), String> {
        Voice::ready(self, voice).map(|_| ())
    }
    fn begin(&mut self, voice: &str, say: &str, seed: u64) -> Result<play::Chunks, String> {
        let stream = self.stream(voice, say, seed)?;
        Ok(Box::new(stream.map(|c| c.map_err(|e| e.to_string()))))
    }
}

impl play::Sound for Player {
    fn push(&self, id: usize, pcm: &[f32]) {
        Player::push(self, id, pcm)
    }
    fn left(&self) -> f32 {
        Player::left(self)
    }
    fn sentence(&self) -> Option<usize> {
        Player::sentence(self)
    }
    fn start(&self) -> bool {
        Player::start(self)
    }
    fn pause(&self) {
        Player::pause(self)
    }
    fn drain(&self) {
        Player::drain(self)
    }
    fn is_running(&self) -> bool {
        Player::is_running(self)
    }
    fn speed(&self, s: f32) {
        Player::speed(self, s)
    }
}

struct Mac {
    volume: f32,
}

impl play::World for Mac {
    type Voice = Voice;
    type Out = Player;
    fn voice(&mut self) -> Result<Voice, String> {
        Voice::load()
    }
    fn output(&mut self, rate: u32, speed: f32) -> Result<Player, String> {
        let p = Player::new(rate, speed)?;
        p.volume(self.volume);
        Ok(p)
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn freed(&mut self) {
        audio::give_back_memory();
    }
}

/// How long the voice, and a book left on the home page, stay in memory unused.
fn unload_after() -> Duration {
    // For testing both without two minutes' wait.
    std::env::var("MURMUR_READER_UNLOAD").ok().and_then(|s| s.parse().ok()).map_or(play::UNLOAD, Duration::from_secs)
}

/// Starts the voice thread. It sleeps until told something.
fn voice_thread(volume: f32, speed: f32, voice: String) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let unload = unload_after();
    std::thread::spawn(move || {
        let emit = |e| {
            on_main(move || {
                if let Some(u) = ui() {
                    u.event(e);
                }
            })
        };
        Engine::new(Mac { volume }, speed, voice, unload, emit).run(rx);
    });
    tx
}

// ---- The library thread ----

/// A file to take in, to be opened if this is still the latest thing asked for.
type Incoming = (PathBuf, Option<u64>);
/// A book whose cover is not there: its id and extension.
type Uncovered = (String, String);

/// This program, to run again as the child that looks at files.
fn myself() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// Copies, hashes and lists a file. Returns the book's id.
pub fn import(library: &Library, path: &Path) -> Result<String, Failure> {
    let staged = library.stage(path)?;
    let info = match cover::look(&myself(), &staged.path) {
        cover::Looked::Found(i) => i,
        cover::Looked::Broken => return Err(Failure::Refused(format!("{} is damaged and cannot be opened", staged.name))),
        // Too slow to say: taken in under its file's name.
        cover::Looked::Unknown => cover::Info { pages: 0, title: None, locked: false },
    };
    let title = library::title(info.title.as_deref(), &staged.name);
    let id = staged.id.clone();
    library.commit(staged, &title, info.pages)?;
    Ok(id)
}

/// Draws a book's cover if it has none and has tries left, filling in what is not known
/// about it. True if drawn.
pub fn make_cover(library: &Library, id: &str, extension: &str) -> bool {
    let (mut file, out) = (library.file(id, extension), library.cover(id));
    if extension == library::ARTICLE {
        // The lead picture, if it has one; without one a card is drawn instead.
        let Some(lead) = library.load_article(id).map(|a| a.lead).filter(|l| !l.is_empty()) else { return false };
        file = file.join(lead);
    }
    // Written down first: a cover that hangs or crashes is not tried at every start.
    if out.exists() || !library.try_cover(id, extension) {
        return false;
    }
    let exe = myself();
    if let Some(book) = library.book(id).filter(|b| b.pages == 0 || b.title.is_empty()) {
        if let cover::Looked::Found(info) = cover::look(&exe, &file) {
            // A recovered entry: the title is the PDF's own, or none.
            let title = info.title.as_deref().map(|t| library::title(Some(t), &book.name)).unwrap_or_default();
            let _ = library.set_info(id, &title, info.pages);
        }
    }
    let drawn = cover::draw(&exe, &file, &out);
    if drawn {
        library.covered(id);
    }
    drawn
}

/// Covers have a thread of their own, so that no import ever waits for one.
fn cover_thread(library: Library) -> Sender<Uncovered> {
    let (tx, rx) = channel::<Uncovered>();
    std::thread::spawn(move || {
        // Asked for both when a book is taken in and when it is shown: one try each time the app runs.
        let mut failed = std::collections::HashSet::new();
        for (id, extension) in rx {
            if failed.contains(&id) {
                continue;
            }
            if make_cover(&library, &id, &extension) {
                on_main(|| {
                    if let Some(u) = ui() {
                        u.refresh();
                    }
                });
            } else if !library.cover(&id).exists() {
                failed.insert(id);
            }
        }
    });
    tx
}

fn import_thread(library: Library, covers: Sender<Uncovered>) -> Sender<Incoming> {
    let (tx, rx) = channel::<Incoming>();
    std::thread::spawn(move || {
        for (path, ticket) in rx {
            let done = import(&library, &path);
            if let Ok(id) = &done {
                let _ = covers.send((id.clone(), "pdf".into()));
            }
            on_main(move || {
                if let Some(u) = ui() {
                    u.imported(&path, ticket, done);
                }
            });
        }
    });
    tx
}

// ---- State ----

/// What a hidden `shot` run does once the document is ready.
pub struct Shot {
    pub page: usize,
    /// Which of the sentences starting on the page, from 1; negative counts from the end.
    pub sentence: Option<isize>,
    pub zoom: f64,
    pub click: bool,
    /// A click at a point of the page, as displayed.
    pub at: Option<(f64, f64)>,
    pub keys: String,
    pub size: (f64, f64),
    pub dark: bool,
    pub light: bool,
    /// Dark PDF pages switched off.
    pub white: bool,
    pub out: PathBuf,
    /// For the hidden `play` command.
    pub play: Option<Play>,
    /// What to do on the home page, and whether to picture the book menu.
    pub search: String,
    pub focus: Option<usize>,
    pub menu: bool,
    /// Scroll and search the home page, and say how long it took.
    pub exercise: bool,
    /// Scroll the home page to its end before searching, and then size the window in turn.
    pub bottom: bool,
    pub resize: Vec<(f64, f64)>,
    /// Focus the search field and drop these files on it.
    pub drop: Vec<PathBuf>,
    /// Print what the home page would show once Raindrop has been asked, with no window picture
    /// needed: under which filter, and which entry to then open, by its number.
    pub shelf: bool,
    pub view: String,
    pub pick: Option<usize>,
    /// Steps to take on the home page, apart with `;`.
    pub script: String,
}

/// Plays, muted, from the sentence asked for, and does things at set times.
pub struct Play {
    pub seconds: f64,
    pub speed: f32,
    /// Start as soon as the first pages can be clicked, not when the whole book is laid out.
    pub early: bool,
    /// (seconds, what): for the glider, a capital and what it takes: `H0.5` pointer onto the ticks
    /// that far down, `G0.8` glide on to there, `W+3` or `W-3` wheel notches, `R0.5` click the
    /// ticks there, `V0.1-0.6` press, glide and release, `C0.5` click the list's row there, `U` and
    /// `D` Option with Up and Down, `L` pointer away, `F` as in full screen, `Z700x500` resize, `T` clicks on or off,
    /// `I` say how things stand, `B0.5` double click the list's row there, `Sb`, `Sc`, `Se` and `Sm`
    /// a trackpad scroll over the column beginning, going on, ending and coasting. Otherwise one letter: a key as for `--keys`, `u` scroll away, `b` back to reading, `p` picture,
    /// `c` click the next sentence, `d` double click it, `o` open the file again, `h` go home,
    /// `k` back to the book, `n` open the other file, `^` pointer onto Play, `x` quit.
    pub actions: Vec<(f64, String)>,
    /// Do not choose a sentence: carry on from the saved place.
    pub resume: bool,
    pub other: Option<PathBuf>,
}

/// A section asked for whose page is not laid out yet.
struct Going {
    /// Its place in the list of sections: titles can be alike.
    index: usize,
    section: Section,
    /// The line of the file's outline it came from, to be found by name once it can be.
    entry: Option<usize>,
    /// The page waited for.
    want: usize,
    play: bool,
    /// Left and Right pressed on the way, to be done on arriving.
    steps: Vec<bool>,
}

/// How a book was on screen when it was let go on the home page, to open it again the same way.
struct Shelved {
    book: String,
    at: Option<history::At>,
    /// Set by the user, not by fitting the window.
    zoom: Option<f64>,
    away: bool,
    played: bool,
    /// Whether a sentence was marked, or was about to be again.
    marked: bool,
    scrolled: bool,
    had_mark: bool,
}

/// What was going on before a click: the mark, and whether it was being read.
struct Before {
    mark: Option<reader::Mark>,
    intent: reader::Intent,
}

#[derive(Default)]
struct State {
    doc: Option<Document>,
    /// Pages are copied on a thread of its own, or, if that cannot be (a locked file), here in
    /// slices, from a second copy of the file. Both are dropped once all are copied: what PDFKit
    /// keeps for every character asked about goes with them.
    copying: Option<pdf::Copying>,
    spare: Option<Document>,
    generation: u64,
    reader: Option<Reader>,
    pages: Vec<Option<Arc<Page>>>,
    partial: Option<Capture>,
    /// A window layout is on its way, or the whole document's has been sent.
    laying_window: bool,
    sent_full: bool,
    ticking: bool,
    /// The tint: page index and box, as displayed.
    tint: Vec<(usize, Rect)>,
    overlays: Vec<Retained<Overlay>>,
    /// Where the button went down, the click count, whether it was on a link, and what text was
    /// selected then.
    down: Option<(NSPoint, isize, bool, Option<String>)>,
    opened: Option<Instant>,
    clickable: bool,
    slowest: Duration,
    /// A click waiting out the double-click time.
    pending: Option<Pos>,
    /// The presses, and what the latest click changed.
    clicks: reader::Clicks<Before>,
    /// The wish in the reader came from a click or Space, so it is to be read when it can be.
    wish_plays: bool,
    /// The user has scrolled off to look at something else.
    away: bool,
    /// The page number reading is waiting for.
    need: Option<usize>,
    note: Option<String>,
    /// The book of the library that is open.
    book: Option<String>,
    /// A saved place waiting for its page to be laid out, and whether the user has scrolled since
    /// the book was opened.
    restoring: Option<reader::Restoring>,
    scrolled: bool,
    /// Something has been marked since the book was opened.
    had_mark: bool,
    /// The file's own outline, and the sections of the document with their names as the glider
    /// shows them. Until the whole is laid out they are the outline's, at the top of their pages.
    outline: Arc<OnceLock<Vec<sections::Entry>>>,
    sections: Rc<Vec<Section>>,
    names: Rc<Vec<glider::Item>>,
    sectioned: bool,
    going: Option<Going>,
    /// Has been read aloud since it was opened, and not stopped or finished since.
    played: bool,
    /// Holds what the file does not, a password given or a form filled in: not to be let go.
    held_only_here: bool,
    /// The section last gone to and where that put the mark: two sections can share a place.
    picked: Option<(usize, Pos)>,
    /// A section with no text of its own is on show, its mark further on: that mark, and the
    /// section, until the user scrolls or the reading moves. A book back from the shelf is held the
    /// same way, with no section, until it is played.
    held: Option<(Option<Pos>, Option<usize>)>,
    /// Back from the shelf: whether the view is away from the mark, until the mark is restored.
    back_away: Option<bool>,
    /// The article that is open, in place of `doc`.
    article: Option<Open>,
    /// The latest press was on the glider, and a further press of it is being swallowed.
    on_glider: bool,
    swallowed: bool,
}

/// An article on screen: its page, and what the page has last said about itself.
struct Open {
    web: Rc<web::Web>,
    /// The first sentence on screen, and whether the mark is on it.
    first: usize,
    seen: bool,
    /// The length of the text, to say how far through a place is.
    length: usize,
    site: String,
    minutes: usize,
    /// The page's process has stopped once already.
    crashed: bool,
    /// The site may have held some of it back.
    cut: bool,
    /// The sentence to scroll to, unmarked, once the page is up.
    look: Option<usize>,
    /// How far down the window `first` was.
    top: f64,
    /// Whether what is under the pointer can scroll to the left or right.
    side: (bool, bool),
}

/// An article read and made ready off the main thread.
struct Loaded {
    out: layout::Output,
    page: Page,
    html: String,
    sections: Vec<Section>,
    title: String,
    site: String,
    minutes: usize,
    cut: bool,
}

/// The text sizes of the reading view, in pixels.
const SIZES: [f64; 8] = [14.0, 16.0, 17.0, 19.0, 21.0, 23.0, 25.0, 28.0];
const SIZE: f64 = 19.0;
const CUT: &str = "This article may be cut short: the site may want you to sign in.";

/// Whether reading aloud goes on in what is being opened: only the article it was noted for.
fn replays(noted: Option<&str>, opened: Option<&str>) -> bool {
    noted.is_some() && noted == opened
}

/// Where each sentence of an article starts, and its words.
fn places(a: &article::Article) -> Vec<(usize, String)> {
    let book = Book::new(article::sentences(a).0, 1..2);
    (0..book.sentences.len()).filter_map(|i| Some((book.pos(i)?.at, book.sentences[i].show.clone()))).collect()
}

/// Reads and prepares the article in `folder`, none if it is gone or unreadable. Off the main
/// thread: a long one takes a moment.
fn prepare(folder: &Path) -> Option<Loaded> {
    let a = library::load_folder(folder)?;
    let (out, page) = article::sentences(&a);
    if out.sentences.is_empty() {
        return None;
    }
    let html = article::html(&a, &out);
    let sections = article::sections(&a, &out);
    Some(Loaded { html, sections, minutes: article::minutes(&a).0, title: a.title, site: a.site, cut: a.maybe_cut, out, page })
}

/// Whether a path is a saved article's folder.
fn is_article(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == library::ARTICLE) && path.is_dir()
}

/// The window's side of the Raindrop connection; see raindrop.rs.
#[derive(Default)]
struct Raindrop {
    /// None in a test run that was given no made-up server, and with no data folder.
    tx: Option<Sender<raindrop::Ask>>,
    state: RefCell<raindrop::State>,
    snapshot: RefCell<Option<Arc<raindrop::Snapshot>>>,
    /// Moved on by a disconnect, after which older news is not believed.
    turn: Arc<AtomicU64>,
    /// When a pull was last asked for, and whether it is still on its way.
    asked: Cell<Option<Instant>>,
    busy: Cell<bool>,
    /// Links that turned out not to be articles.
    refused: RefCell<HashSet<String>>,
    /// Links being fetched because an entry was opened: the address fetched, and the link.
    fetching: RefCell<HashMap<String, String>>,
    dir: Option<PathBuf>,
    /// The covers wanted, to the thread that fetches them.
    covers: Option<Sender<raindrop::Covers>>,
    /// The token was to go and is still in the Keychain.
    forget: Cell<bool>,
    /// A token was given and its answer is awaited.
    connecting: Cell<bool>,
    /// The library and Raindrop joined, and what it was made from.
    joined: RefCell<Option<(Vec<library::Book>, Vec<home::Item>, usize, usize, Rc<home::Listing>)>>,
}

fn raindrop_start(testing: bool, dir: Option<PathBuf>) -> Raindrop {
    let base = std::env::var("MURMUR_READER_RAINDROP").ok();
    let token = std::env::var("MURMUR_READER_RAINDROP_TOKEN").ok();
    let connected = !testing && NSUserDefaults::standardUserDefaults().boolForKey(ns_string!("raindropConnected"));
    let forget = !testing && NSUserDefaults::standardUserDefaults().boolForKey(ns_string!("raindropForget"));
    let start = raindrop::at_start(connected, forget);
    let source = raindrop::token_source(testing, base.as_deref(), token.as_deref(), start == raindrop::AtStart::Sync);
    let Some(dir) = dir.filter(|_| !testing || source != raindrop::Source::None) else { return Raindrop::default() };
    let turn = Arc::<AtomicU64>::default();
    let safe = (!testing).then(|| Box::new(raindrop::Login) as Box<dyn raindrop::Safe>);
    let tx = raindrop::start(dir.clone(), source, safe, raindrop::Timing::default(), turn.clone(), |turn, news| {
        on_main(move || {
            if let Some(u) = ui() {
                u.raindrop_news(turn, news);
            }
        });
    });
    let local = testing && std::env::var_os("MURMUR_READER_LOCAL").is_some();
    let covers = raindrop::cover_thread(dir.clone(), local, raindrop::COVER_AGAIN.to_vec(), turn.clone(), || {
        on_main(|| {
            if let Some(u) = ui() {
                u.home.covers_came();
            }
        });
    });
    let forget = start == raindrop::AtStart::Forget;
    if forget {
        let _ = tx.send(raindrop::Ask::Disconnect);
    }
    let state = RefCell::new(if forget { raindrop::State::Kept } else { raindrop::State::default() });
    Raindrop { tx: Some(tx), covers: Some(covers), turn, state, forget: Cell::new(forget), refused: RefCell::new(raindrop::not_articles(&dir)), dir: Some(dir), ..Raindrop::default() }
}

struct Ui {
    raindrop: Raindrop,
    /// The text size of articles, and the book last read, for a test run to go back to.
    size: Cell<f64>,
    /// The article being fetched, the links waiting with their tickets, and what to say of it.
    fetch: RefCell<Option<(String, u64, bool, fetch::Fetch)>>,
    links: RefCell<VecDeque<(article::Link, u64, bool)>>,
    /// What the system was last told is going on, and which output is in use.
    media: Cell<media::Playback>,
    outputs: RefCell<media::Outputs>,
    quitting: Cell<bool>,
    /// Whether dark appearance has dark pages, and which of APPEARANCES is chosen.
    dark_pages: Cell<bool>,
    appearance: Cell<usize>,
    /// The article about to be shown again that was being read aloud.
    replay: RefCell<Option<String>>,
    fetching: RefCell<Option<String>>,
    was_open: RefCell<Option<String>>,
    editor: Retained<NSTextView>,
    window: Retained<Window>,
    view: Retained<PDFView>,
    notice: Retained<NSTextField>,
    target: Retained<Target>,
    shot: Option<Shot>,
    bar: Bar,
    glider: Glider,
    /// When the section on screen was last worked out, and whether it is due again.
    sectioned_at: Cell<Option<Instant>>,
    section_due: Cell<bool>,
    voice_tx: Sender<Cmd>,
    /// How the playback loop last said things were.
    status: RefCell<play::Status>,
    /// Counts what has been sent, to drop news from before it.
    seq: Cell<u64>,
    /// What has been asked of the playback loop.
    intent: Cell<reader::Intent>,
    speed: Cell<f32>,
    voice: RefCell<String>,
    /// When a `play` run began, and when playing was last asked for.
    ran: Cell<Option<Instant>>,
    asked: Cell<Option<Instant>>,
    /// A test run's script has been set going.
    scripted: Cell<bool>,
    /// When the window last became key, in the time events are stamped with.
    keyed: Cell<f64>,
    state: RefCell<State>,
    library: Option<Library>,
    jobs: Option<Sender<Incoming>>,
    covers: Option<Sender<Uncovered>>,
    home: Home,
    titlebar: TitleBar,
    corner: Corner,
    /// The window fills the screen, or a test run says it does.
    full: Cell<bool>,
    at_home: Cell<bool>,
    /// The books as last read from the library.
    books: RefCell<Vec<home::Item>>,
    shelved: RefCell<Option<Shelved>>,
    /// Imports asked for and not yet done, and how many this round.
    waiting: Cell<usize>,
    round: Cell<usize>,
    /// The latest thing asked to be opened.
    ticket: Cell<u64>,
    /// The line about an import in hand, and about what went wrong.
    adding: RefCell<Option<String>>,
    error: RefCell<Option<String>>,
    /// Covers already asked for.
    tried: RefCell<HashSet<String>>,
    /// The place last written, when, and whether a later write is due.
    written: RefCell<Option<(String, Saved, f64)>>,
    written_at: Cell<Option<Instant>>,
    write_due: Cell<bool>,
    /// For Back and Forward.
    history: RefCell<history::History>,
    /// Which document a link was pressed in, and where the view was.
    before_link: RefCell<Option<(String, history::At)>>,
    /// Scrolls held back until it is settled whether they are a swipe, and what was on screen
    /// when the first was.
    swiper: RefCell<history::Swiper>,
    held: RefCell<Vec<Retained<NSEvent>>>,
    held_on: Cell<(bool, u64, u64)>,
    /// When the last of those put back was made: up to then a scroll has been decided.
    released: Cell<f64>,
}

thread_local!(static UI: OnceCell<Rc<Ui>> = const { OnceCell::new() });

fn ui() -> Option<Rc<Ui>> {
    UI.with(|u| u.get().cloned())
}

/// Timings on stderr, for measuring.
fn timing(what: &str, since: Option<Instant>) {
    if let (Some(t), true) = (since, std::env::var_os("MURMUR_READER_TIMING").is_some()) {
        eprintln!("{what}: {} ms", t.elapsed().as_millis());
    }
}

// ---- Classes ----

define_class!(
    // SAFETY: NSWindow allows subclassing, and this has no Drop.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct Window;

    impl Window {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let kind = event.r#type();
            let button = [NSEventType::LeftMouseDown, NSEventType::LeftMouseDragged, NSEventType::LeftMouseUp].contains(&kind);
            if button && ui().is_some_and(|u| u.swallow(event)) {
                return;
            }
            // Whose a trackpad scroll is, is settled where it starts: the list may be gone by its end.
            if kind == NSEventType::ScrollWheel && event.phase().intersects(NSEventPhase::MayBegin | NSEventPhase::Began) {
                ui().filter(|u| !u.over_glider(event)).inspect(|u| u.glider.elsewhere());
            }
            // The fourth and fifth buttons of a mouse.
            if (kind == NSEventType::OtherMouseDown || kind == NSEventType::OtherMouseUp) && matches!(event.buttonNumber(), 3 | 4) {
                if kind == NSEventType::OtherMouseDown {
                    ui().inspect(|u| u.travel(event.buttonNumber() == 4));
                }
                return;
            }
            if kind == NSEventType::ScrollWheel
                && let Some(u) = ui()
            {
                let (taken, held) = u.gesture(event);
                if let Some((first, rest)) = held.split_first() {
                    // A view that has the start of a gesture takes the rest of it from the queue
                    // itself: the others go back to the front of it, in order, and then the first
                    // goes straight on to the views, with nothing borrowed.
                    let app = NSApplication::sharedApplication(self.mtm());
                    app.postEvent_atStart(event, true);
                    for e in rest.iter().rev() {
                        app.postEvent_atStart(e, true);
                    }
                    u.released.set(event.timestamp());
                    let _: () = unsafe { msg_send![super(self), sendEvent: &**first] };
                    return;
                }
                if taken {
                    return;
                }
            }
            if kind == NSEventType::KeyDown {
                if ui().is_some_and(|u| u.key(event)) {
                    return;
                }
                // Up, Down, Page Up and Down, Home and End scroll the page: the user's doing.
                if matches!(event.keyCode(), 125 | 126 | 116 | 121 | 115 | 119) {
                    let _: () = unsafe { msg_send![super(self), sendEvent: event] };
                    ui().inspect(|u| u.user_scrolled());
                    return;
                }
            }
            if kind == NSEventType::LeftMouseDown {
                if let Some(u) = ui() {
                    u.down(event);
                }
            }
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            let Some(u) = ui() else { return };
            if kind == NSEventType::LeftMouseUp {
                u.up(event.locationInWindow());
            } else if kind == NSEventType::LeftMouseDown {
                // PDFKit may have followed the pointer itself and taken the button coming up.
                let now = NSApplication::sharedApplication(self.mtm()).currentEvent();
                if let Some(e) = now.filter(|e| e.r#type() == NSEventType::LeftMouseUp) {
                    u.up(e.locationInWindow());
                }
            }
        }

        #[unsafe(method(draggingEntered:))]
        fn entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dropped(info).is_empty() { NSDragOperation::None } else { NSDragOperation::Copy }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            Bool::new(take_drop(info))
        }
    }
);

/// The books among what is being dragged. EPUBs are taken to say that they cannot be read yet.
fn dropped(info: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    let Some(items) = info.draggingPasteboard().pasteboardItems() else { return vec![] };
    let path = |item: Retained<NSPasteboardItem>| {
        let text = item.stringForType(unsafe { NSPasteboardTypeFileURL })?;
        let path = NSURL::URLWithString(&text)?.path()?.to_string();
        let low = path.to_ascii_lowercase();
        (low.ends_with(".pdf") || low.ends_with(".epub")).then(|| PathBuf::from(path))
    };
    items.iter().filter_map(path).collect()
}

define_class!(
    // SAFETY: NSTextView allows subclassing, and this has no Drop.
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    /// What the window's text fields are typed into. A file dropped on it is a book for the
    /// window, not a path to be typed; text is dropped and typed as ever.
    struct FieldEditor;

    impl FieldEditor {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if has_file(info) {
                return if dropped(info).is_empty() { NSDragOperation::None } else { NSDragOperation::Copy };
            }
            unsafe { msg_send![super(self), draggingEntered: info] }
        }

        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if has_file(info) {
                return if dropped(info).is_empty() { NSDragOperation::None } else { NSDragOperation::Copy };
            }
            unsafe { msg_send![super(self), draggingUpdated: info] }
        }

        #[unsafe(method(prepareForDragOperation:))]
        fn prepare(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            if has_file(info) {
                return Bool::YES;
            }
            unsafe { msg_send![super(self), prepareForDragOperation: info] }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            if has_file(info) {
                return Bool::new(take_drop(info));
            }
            unsafe { msg_send![super(self), performDragOperation: info] }
        }

        #[unsafe(method(concludeDragOperation:))]
        fn conclude(&self, info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            if !info.is_some_and(has_file) {
                let _: () = unsafe { msg_send![super(self), concludeDragOperation: info] };
            }
        }
    }
);

fn has_file(info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
    dropped_link(info).is_some() || info.draggingPasteboard().pasteboardItems().is_some_and(|items| items.iter().any(|i| i.stringForType(unsafe { NSPasteboardTypeFileURL }).is_some()))
}

/// A web link among what was dropped, as a browser's is.
fn dropped_link(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<String> {
    let text = info.draggingPasteboard().stringForType(unsafe { NSPasteboardTypeURL })?;
    home::one_link(&text.to_string())
}

/// Opens or adds the books among what was dropped. False if there are none.
fn take_drop(info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
    let paths = dropped(info);
    if paths.is_empty() {
        let Some(link) = dropped_link(info) else { return false };
        on_main(move || {
            if let Some(u) = ui() {
                u.add_link(&link);
            }
        });
        return true;
    }
    // After the drag is over: an alert or password prompt would otherwise hold it open.
    on_main(move || {
        if let Some(u) = ui() {
            u.open_many(&paths);
        }
    });
    true
}

define_class!(
    // SAFETY: NSView allows subclassing, and this has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = usize]
    /// The tint over one page. PDFKit keeps it on the page through scrolling, zoom and rotation.
    struct Overlay;

    impl Overlay {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            if let Some(u) = ui() {
                u.draw(self, *self.ivars());
            }
        }

        // Clicks, selection and links go to the page underneath.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _at: NSPoint) -> *const NSView {
            std::ptr::null()
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Target;

    impl Target {
        #[unsafe(method(open:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            if let Some(u) = ui() {
                u.choose();
            }
        }
        #[unsafe(method(addArticle:))]
        fn add_article(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                u.front();
                u.go_home();
                u.home.add_link();
            });
        }
        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.travel(false));
        }
        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.travel(true));
        }
        #[unsafe(method(goHome:))]
        fn go_home(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.go_home());
        }
        #[unsafe(method(bookMenu:))]
        fn book_menu(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.book_menu());
        }
        #[unsafe(method(pickBook:))]
        fn pick_book(&self, sender: &NSMenuItem) {
            if let Some(id) = home::represented(sender) {
                // Once the menu has gone: opening may ask for a password.
                on_main(move || {
                    if let Some(u) = ui() {
                        u.open_book(&id);
                    }
                });
            }
        }
        #[unsafe(method(progress))]
        fn progress(&self) {
            ui().inspect(|u| u.progress());
        }
        #[unsafe(method(letGo))]
        fn let_go(&self) {
            ui().inspect(|u| u.let_go());
        }
        #[unsafe(method(giveBack))]
        fn give_back(&self) {
            audio::give_back_memory();
        }
        #[unsafe(method(writeSoon))]
        fn write_soon(&self) {
            ui().inspect(|u| {
                u.write_due.set(false);
                u.save();
            });
        }
        #[unsafe(method(shown))]
        fn shown(&self) {
            ui().inspect(|u| {
                u.window.displayIfNeeded();
                timing("home shown", STARTED.get().copied());
            });
        }
        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                if !u.text_size(Some(true)) {
                    unsafe { u.view.zoomIn(None) }
                }
            });
        }
        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                if !u.text_size(Some(false)) {
                    unsafe { u.view.zoomOut(None) }
                }
            });
        }
        #[unsafe(method(actualSize:))]
        fn actual_size(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                if !u.text_size(None) {
                    unsafe { u.view.setScaleFactor(1.0) }
                }
            });
        }
        #[unsafe(method(zoomToFit:))]
        fn zoom_to_fit(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                if !u.text_size(None) {
                    unsafe { u.view.setAutoScales(true) }
                }
            });
        }
        #[unsafe(method(tick))]
        fn tick(&self) {
            if let Some(u) = ui() {
                u.tick();
            }
        }
        #[unsafe(method(playPause:))]
        fn play_pause(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.toggle());
        }
        #[unsafe(method(previousSentence:))]
        fn previous(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.arrow(false));
        }
        #[unsafe(method(nextSentence:))]
        fn next(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.arrow(true));
        }
        #[unsafe(method(slower:))]
        fn slower(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.set_speed(reader::preset(u.speed.get(), false)));
        }
        #[unsafe(method(faster:))]
        fn faster(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.set_speed(reader::preset(u.speed.get(), true)));
        }
        #[unsafe(method(previousSection:))]
        fn previous_section(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.section_step(false));
        }
        #[unsafe(method(nextSection:))]
        fn next_section(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.section_step(true));
        }
        #[unsafe(method(sectionClicks:))]
        fn section_clicks(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.toggle_clicks());
        }
        #[unsafe(method(sectionSoon))]
        fn section_soon(&self) {
            ui().inspect(|u| {
                u.section_due.set(false);
                u.section_now();
            });
        }
        #[unsafe(method(stopReading:))]
        fn stop_reading(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.stop());
        }
        #[unsafe(method(darkPages:))]
        fn dark_pages(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.toggle_dark_pages());
        }
        #[unsafe(method(chooseAppearance:))]
        fn choose_appearance(&self, sender: &NSMenuItem) {
            ui().inspect(|u| u.set_appearance(sender.tag().max(0) as usize));
        }
        // A disabled item leaves its key to whatever is being typed into.
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> Bool {
            let playback = [sel!(playPause:), sel!(previousSentence:), sel!(nextSentence:), sel!(slower:), sel!(faster:), sel!(stopReading:)];
            let ours = item.action().is_some_and(|a| playback.contains(&a));
            if let Some(a) = item.action().filter(|&a| a == sel!(goBack:) || a == sel!(goForward:)) {
                return Bool::new(ui().is_some_and(|u| u.can_travel(a == sel!(goForward:))));
            }
            if item.action() == Some(sel!(toggleSidebar:)) {
                let shown = ui().is_some_and(|u| u.home.sidebar_shown());
                item.setTitle(&NSString::from_str(browse::sidebar_title(shown)));
            }
            if item.action() == Some(sel!(sectionClicks:)) {
                item.setState(if ui().is_some_and(|u| u.clicks_on()) { NSControlStateValueOn } else { NSControlStateValueOff });
            }
            let state = |on| if on { NSControlStateValueOn } else { NSControlStateValueOff };
            if item.action() == Some(sel!(darkPages:)) {
                item.setState(state(ui().is_some_and(|u| u.dark_pages.get())));
            }
            if item.action() == Some(sel!(chooseAppearance:)) {
                item.setState(state(ui().is_some_and(|u| u.appearance.get() as isize == item.tag())));
            }
            if item.action().is_some_and(|a| a == sel!(previousSection:) || a == sel!(nextSection:)) {
                return Bool::new(ui().is_some_and(|u| u.keys_are_ours() && u.has_sections()));
            }
            Bool::new(!ours || ui().is_some_and(|u| u.keys_are_ours()))
        }
        /// The wait for a second click is over.
        #[unsafe(method(begin))]
        fn begin(&self) {
            ui().inspect(|u| u.begin());
        }
        /// A link has been followed.
        #[unsafe(method(linked))]
        fn linked(&self) {
            ui().inspect(|u| u.linked());
        }
        /// The user is scrolling the page.
        #[unsafe(method(live:))]
        fn live(&self, _note: &NSNotification) {
            ui().inspect(|u| u.user_scrolled());
        }
        #[unsafe(method(act))]
        fn act(&self) {
            ui().inspect(|u| u.act());
        }
        #[unsafe(method(scrolled:))]
        fn scrolled(&self, _note: &NSNotification) {
            if let Some(u) = ui() {
                u.title();
                u.kick();
                u.follow_section();
            }
        }
        /// A widget was clicked, or a field left.
        #[unsafe(method(formed:))]
        fn formed(&self, note: &NSNotification) {
            if let Some(u) = ui() {
                let from = note.object();
                if from.as_deref().and_then(|o| o.downcast_ref::<NSView>()).is_some_and(|v| v.isDescendantOf(&u.view)) {
                    let hit = &*note.name() == unsafe { PDFViewAnnotationHitNotification };
                    // PDFKit names the key in its documentation and nowhere else.
                    let on = note.userInfo().and_then(|i| i.objectForKey(ns_string!("PDFAnnotationHit")));
                    let kind = on.as_deref().and_then(|o| o.downcast_ref::<PDFAnnotation>()).and_then(|a| unsafe { a.r#type() });
                    u.form_changed(fills_a_form(hit, kind.map(|k| k.to_string()).as_deref()));
                }
            }
        }
        #[unsafe(method(moved:))]
        fn moved(&self, _note: &NSNotification) {
            if let Some(u) = ui() {
                u.title();
                u.redraw();
                u.kick();
                u.follow_section();
            }
        }
        // The media keys, AirPods and Control Center: see `media::claim`.
        #[unsafe(method(mediaToggle:))]
        fn media_toggle(&self, _event: &AnyObject) -> isize {
            media_command(media::Command::Toggle)
        }
        #[unsafe(method(mediaPlay:))]
        fn media_play(&self, _event: &AnyObject) -> isize {
            media_command(media::Command::Play)
        }
        #[unsafe(method(mediaPause:))]
        fn media_pause(&self, _event: &AnyObject) -> isize {
            media_command(media::Command::Pause)
        }
        #[unsafe(method(mediaNext:))]
        fn media_next(&self, _event: &AnyObject) -> isize {
            media_command(media::Command::Next)
        }
        #[unsafe(method(mediaBack:))]
        fn media_back(&self, _event: &AnyObject) -> isize {
            media_command(media::Command::Previous)
        }
        #[unsafe(method(slept:))]
        fn slept(&self, _note: &NSNotification) {
            ui().inspect(|u| u.interrupted("sleep"));
        }
        #[unsafe(method(script))]
        fn script(&self) {
            if let Some(u) = ui() {
                u.script();
            }
        }
        #[unsafe(method(snap))]
        fn snap(&self) {
            if let Some(u) = ui() {
                u.snap();
            }
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSApplicationDelegate for Target {
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            let paths: Vec<PathBuf> = urls.iter().filter_map(|u| u.path()).map(|p| p.to_string().into()).collect();
            ui().inspect(|u| u.open_many(&paths));
        }
        #[unsafe(method(applicationWillTerminate:))]
        fn terminating(&self, _note: &NSNotification) {
            ui().inspect(|u| {
                u.save();
                u.quitting.set(true);
                u.state.borrow_mut().copying = None;
                u.sync_media();
            });
        }
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, visible: bool) -> bool {
            // Asked of our own window: AppKit's flag would count the unseen one a fetch uses.
            let _ = visible;
            if let Some(u) = ui().filter(|u| !u.window.isVisible()) {
                u.front();
            }
            true
        }
    }

    unsafe impl NSWindowDelegate for Target {
        // For the search field only: the password prompt's field is in a window of its own.
        #[unsafe(method_id(windowWillReturnFieldEditor:toObject:))]
        fn field_editor(&self, _window: &NSWindow, object: Option<&AnyObject>) -> Option<Retained<AnyObject>> {
            object.and_then(|o| o.downcast_ref::<NSSearchField>()).and_then(|_| ui()).map(|u| u.editor.clone().into())
        }
        #[unsafe(method(windowDidBecomeKey:))]
        fn keyed(&self, _note: &NSNotification) {
            ui().inspect(|u| {
                u.keyed.set(NSProcessInfo::processInfo().systemUptime());
                u.home.key(true);
                u.raindrop_sync(raindrop::Occasion::Key);
            });
        }
        #[unsafe(method(raindropTick:))]
        fn raindrop_tick(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                u.raindrop_sync(raindrop::Occasion::Timer);
                u.refresh();
            });
            unsafe { self.performSelector_withObject_afterDelay(sel!(raindropTick:), None, 60.0) };
        }
        #[unsafe(method(homeScript:))]
        fn home_script(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.run_home_script());
        }
        #[unsafe(method(connectRaindrop:))]
        fn connect_menu(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| {
                u.go_home();
                u.home.connect_panel();
            });
        }
        #[unsafe(method(syncRaindrop:))]
        fn sync_menu(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.raindrop_sync(raindrop::Occasion::Asked));
        }
        #[unsafe(method(disconnectRaindrop:))]
        fn disconnect_menu(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.raindrop_ask_disconnect());
        }
        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.home.toggle_sidebar());
        }
        #[unsafe(method(raindropShot:))]
        fn raindrop_shot(&self, _sender: Option<&AnyObject>) {
            ui().inspect(|u| u.shelf_shot());
        }
        #[unsafe(method(windowDidResignKey:))]
        fn unkeyed(&self, _note: &NSNotification) {
            ui().inspect(|u| u.home.key(false));
        }
        #[unsafe(method(windowDidResize:))]
        fn resized(&self, _note: &NSNotification) {
            ui().inspect(|u| {
                u.update_bar();
                u.title();
            });
        }
        #[unsafe(method(windowDidEnterFullScreen:))]
        fn filled(&self, _note: &NSNotification) {
            ui().inspect(|u| u.set_full(true));
        }
        #[unsafe(method(windowWillExitFullScreen:))]
        fn unfilled(&self, _note: &NSNotification) {
            ui().inspect(|u| u.set_full(false));
        }
        // Leaving can fail, and then it is still full.
        #[unsafe(method(windowDidFailToExitFullScreen:))]
        fn stuck(&self, _window: &NSWindow) {
            ui().inspect(|u| u.set_full(true));
        }
        #[unsafe(method(windowWillClose:))]
        fn closing(&self, _note: &NSNotification) {
            ui().inspect(|u| u.close());
        }
    }

    unsafe impl NSMenuDelegate for Target {
        /// Open Recent is made when it is looked at.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            ui().inspect(|u| u.recent(menu));
        }
    }

    unsafe impl PDFPageOverlayViewProvider for Target {
        #[unsafe(method_id(pdfView:overlayViewForPage:))]
        fn overlay(&self, _view: &PDFView, page: &PDFPage) -> Option<Retained<NSView>> {
            new_overlay(self.mtm(), page)
        }
    }
);

/// Whether word from the form means the window now holds what the file does not: an edit that
/// ended, or a hit on a widget, or on something that will not say what it is. A link's does not.
fn fills_a_form(hit: bool, kind: Option<&str>) -> bool {
    !hit || kind.is_none_or(|k| k == "Widget")
}

fn new_overlay(mtm: MainThreadMarker, page: &PDFPage) -> Option<Retained<NSView>> {
    let u = ui()?;
    let doc = u.state.borrow().doc.clone()?;
    let index = unsafe { doc.raw().indexForPage(page) };
    let this = Overlay::alloc(mtm).set_ivars(index);
    let overlay: Retained<Overlay> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
    blend(&overlay, darkpage::dark());
    let mut s = u.state.borrow_mut();
    s.overlays.retain(|o| o.window().is_some());
    s.overlays.push(overlay.clone());
    Some(Retained::into_super(overlay))
}

/// Mixes the overlay into the page under it as a highlighter does. On white, white takes the colour
/// and black stays black; on a dark page, the paper takes it and the light ink stays light.
fn blend(overlay: &NSView, dark: bool) {
    overlay.setWantsLayer(true);
    // Core Animation's own way, without linking QuartzCore.
    let layer: Option<Retained<AnyObject>> = unsafe { msg_send![overlay, layer] };
    if let Some(layer) = layer {
        let filter = NSString::from_str(if dark { "lightenBlendMode" } else { "multiplyBlendMode" });
        let _: () = unsafe { msg_send![&*layer, setCompositingFilter: &*filter] };
    }
}

define_class!(
    // SAFETY: PDFView may be subclassed, and this has no Drop.
    #[unsafe(super(PDFView))]
    #[thread_kind = MainThreadOnly]
    struct PageView;

    impl PageView {
        // The Mac's appearance, or ours, has changed.
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appeared(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            // Once AppKit is done telling everyone.
            on_main(|| {
                ui().inspect(|u| u.repaint_pages());
            });
        }
    }
);

fn is_dark(view: &NSView) -> bool {
    let names = unsafe { NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]) };
    view.effectiveAppearance().bestMatchFromAppearancesWithNames(&names).is_some_and(|n| unsafe { &*n == NSAppearanceNameDarkAqua })
}

/// The appearances of View > Appearance, as stored.
const APPEARANCES: [&str; 3] = ["match", "light", "dark"];

/// Which of APPEARANCES is stored: Match Mac if nothing is, or something not known.
fn stored_appearance(stored: Option<&str>) -> usize {
    stored.and_then(|a| APPEARANCES.iter().position(|n| *n == a)).unwrap_or(0)
}

/// Dark pages are on unless switched off, which a stored number of 0 (or a "no") says; anything
/// else that may have got there leaves them on.
fn stored_dark_pages(stored: Option<&str>) -> bool {
    !stored.is_some_and(|v| ["0", "no", "false"].iter().any(|no| v.eq_ignore_ascii_case(no)))
}

/// Gives an open field editor under `view` black words on white, as on the paper it was made for:
/// over a dark page they could not be read. Says whether there was one.
fn light_editor(view: &NSView) -> bool {
    let is = |v: &NSView, name: &std::ffi::CStr| objc2::runtime::AnyClass::get(name).is_some_and(|c| v.isKindOfClass(c));
    let mut found = false;
    for v in view.subviews() {
        if (is(&v, c"NSText") || is(&v, c"NSTextField")) && unsafe { msg_send![&*v, isEditable] } {
            unsafe {
                let _: () = msg_send![&*v, setDrawsBackground: true];
                let _: () = msg_send![&*v, setBackgroundColor: &*NSColor::whiteColor()];
                let _: () = msg_send![&*v, setTextColor: &*NSColor::blackColor()];
            }
            found = true;
        }
        found |= light_editor(&v);
    }
    found
}

fn appearance(which: usize) -> Option<Retained<NSAppearance>> {
    let name = unsafe { [None, Some(NSAppearanceNameAqua), Some(NSAppearanceNameDarkAqua)] };
    name.get(which).copied().flatten().and_then(NSAppearance::appearanceNamed)
}

/// Draws one page into a PNG at 2x, as the view would, and says how long it takes, white and dark.
pub fn page_picture(file: &Path, number: usize, out: &Path, dark: bool) -> Result<(), String> {
    let doc = Document::load(file)?;
    darkpage::attach(doc.raw());
    let page = doc.page(number.saturating_sub(1)).ok_or("no such page")?;
    let size = unsafe { page.boundsForBox(PDFDisplayBox::CropBox) }.size;
    let turned = unsafe { page.rotation() }.rem_euclid(180) == 90;
    let (w, h) = if turned { (size.height, size.width) } else { (size.width, size.height) };
    let (pw, ph) = ((w * 2.0).round().clamp(1.0, 8000.0), (h * 2.0).round().clamp(1.0, 8000.0));
    let context = darkpage::bitmap(pw as usize, ph as usize);
    if context.is_null() {
        return Err("cannot make the picture".into());
    }
    unsafe { darkpage::CGContextScaleCTM(context, 2.0, 2.0) };
    let time = |dark| {
        darkpage::set_dark(dark);
        let mut times: Vec<f64> = (0..5).map(|_| {
            unsafe {
                darkpage::CGContextSetRGBFillColor(context, 1.0, 1.0, 1.0, 1.0);
                darkpage::CGContextFillRect(context, NSRect::new(NSPoint::ZERO, NSSize::new(w, h)));
            }
            let start = Instant::now();
            autoreleasepool(|_| {
                let _: () = unsafe { msg_send![&*page, drawWithBox: PDFDisplayBox::CropBox, toContext: context] };
            });
            start.elapsed().as_secs_f64() * 1000.0
        }).collect();
        times.sort_by(f64::total_cmp);
        times[2]
    };
    // Once first, so that neither pays for fonts and images read for the first time.
    time(false);
    let (white, black) = (time(false), time(true));
    eprintln!("{pw}x{ph}: white {white:.2} ms, dark {black:.2} ms");
    time(dark);
    let done = unsafe {
        let image = darkpage::CGBitmapContextCreateImage(context);
        darkpage::CGContextRelease(context);
        !image.is_null() && cover::write_png(image, out)
    };
    if done { Ok(()) } else { Err("cannot write the picture".into()) }
}

// ---- Behaviour ----

impl Ui {
    fn alert(&self, message: &str) {
        if self.shot.is_some() {
            eprintln!("{message}");
            std::process::exit(1);
        }
        let alert = NSAlert::new(self.window.mtm());
        alert.setMessageText(ns_string!("Cannot open this file"));
        alert.setInformativeText(&NSString::from_str(message));
        alert.runModal();
    }

    /// Asks until the password opens the document or the user gives up. It is handed straight to
    /// PDFKit and the field emptied: never kept, never written anywhere.
    fn unlock(&self, doc: &Document, spare: Option<&Document>, name: &str) -> bool {
        if self.shot.is_some() {
            eprintln!("{name} needs a password");
            std::process::exit(1);
        }
        let mtm = self.window.mtm();
        let mut wrong = false;
        loop {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&format!("{name} is locked")));
            if wrong {
                alert.setInformativeText(ns_string!("That password did not work. Try again."));
            }
            alert.addButtonWithTitle(ns_string!("Unlock"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            let field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(240.0, 24.0)));
            alert.setAccessoryView(Some(&field));
            alert.layout();
            alert.window().setInitialFirstResponder(Some(&field));
            let answer = alert.runModal();
            let password = field.stringValue();
            let open = answer == NSAlertFirstButtonReturn && doc.unlock(&password);
            // While the password is at hand, and nowhere else.
            if let (true, Some(spare)) = (open, spare) {
                spare.unlock(&password);
            }
            field.setStringValue(ns_string!(""));
            if open || answer != NSAlertFirstButtonReturn {
                return open;
            }
            wrong = true;
        }
    }

    fn choose(&self) {
        let panel = NSOpenPanel::openPanel(self.window.mtm());
        panel.setAllowsMultipleSelection(self.library.is_some());
        let types = NSArray::from_retained_slice(&[NSString::from_str("pdf")]);
        // The newer way of saying this needs another framework linked.
        let _: () = unsafe { msg_send![&*panel, setAllowedFileTypes: &*types] };
        if panel.runModal() == NSModalResponseOK {
            let paths: Vec<PathBuf> = panel.URLs().iter().filter_map(|u| u.path()).map(|p| p.to_string().into()).collect();
            self.open_many(&paths);
        }
    }

    /// One file is opened; several are added to the library, which is then shown.
    fn open_many(&self, paths: &[PathBuf]) {
        match paths {
            [] => {}
            [one] => self.open(one),
            [first, ..] if self.library.is_none() => self.open(first),
            many => {
                self.front();
                // Nothing asked for before this is to open over the library.
                self.ticket.set(self.ticket.get() + 1);
                self.go_home();
                for path in many {
                    self.queue(path.clone(), None);
                }
            }
        }
    }

    /// Takes a file into the library and opens it from there.
    fn open(&self, path: &Path) {
        self.drop_replay();
        self.front();
        if is_article(path) {
            // One of the library's own is opened as its entry.
            let own = self.library.as_ref().zip(path.file_stem().and_then(|s| s.to_str())).filter(|(l, id)| l.file(id, library::ARTICLE) == path);
            return match own {
                Some((_, id)) => self.open_book(id),
                None => self.open_article(path.into(), None),
            };
        }
        if self.library.is_none() {
            return self.open_file(path, None);
        }
        // The old sound stops now, however long the copying takes.
        self.quiet();
        self.ticket.set(self.ticket.get() + 1);
        self.queue(path.into(), Some(self.ticket.get()));
    }

    fn queue(&self, path: PathBuf, ticket: Option<u64>) {
        let Some(jobs) = &self.jobs else { return };
        if self.waiting.get() == 0 {
            self.round.set(0);
            *self.error.borrow_mut() = None;
        }
        self.waiting.set(self.waiting.get() + 1);
        self.round.set(self.round.get() + 1);
        let _ = jobs.send((path, ticket));
        unsafe { self.target.performSelector_withObject_afterDelay(sel!(progress), None, SLOW) };
    }

    /// Says how a slow import is going.
    fn progress(&self) {
        let left = self.waiting.get();
        let text = (left > 0).then(|| match self.round.get() {
            0 | 1 => home::style::ADDING.to_string(),
            all => format!("{} {} of {all}", home::style::ADDING, all - left + 1),
        });
        let was = self.adding.replace(text.clone()).is_some();
        if !self.at_home.get() {
            match &text {
                Some(t) => self.say(Some(t)),
                None if was => self.say(self.own_notice().as_deref()),
                None => {}
            }
        }
        self.refresh();
    }

    fn imported(&self, path: &Path, ticket: Option<u64>, done: Result<String, Failure>) {
        self.waiting.set(self.waiting.get().saturating_sub(1));
        if self.adding.borrow().is_some() {
            self.progress();
        }
        let wanted = ticket == Some(self.ticket.get());
        match done {
            Ok(id) => {
                self.log(&format!("imported {}", &id[..8]));
                if wanted {
                    self.open_book(&id);
                }
            }
            // The file may be fine: it is read where it is.
            Err(Failure::Unwritable(why)) if wanted => {
                self.open_file(path, None);
                self.state.borrow_mut().note = Some(home::style::NOT_ADDED.into());
                self.log(&why);
                self.update_bar();
            }
            Err(e) => self.complain(e.text()),
        }
        self.refresh();
    }

    /// On the home page, a line that stays out of the way; while reading, an alert.
    fn complain(&self, what: &str) {
        self.log(&format!("error: {what}"));
        if self.shot.is_some() {
            eprintln!("{what}");
            // A test run that could open nothing pictures the line saying why.
            if self.state.borrow().doc.is_none() {
                unsafe { self.target.performSelector_withObject_afterDelay(sel!(snap), None, 0.8) };
            }
        }
        if self.at_home.get() {
            *self.error.borrow_mut() = Some(what.into());
            self.refresh();
        } else if self.shot.is_none() {
            self.alert(what);
        }
    }

    fn open_book(&self, id: &str) {
        let Some(library) = self.library.clone() else { return };
        // Whatever else was on its way to being opened is not wanted now.
        self.ticket.set(self.ticket.get() + 1);
        if !replays(self.replay.borrow().as_deref(), Some(id)) {
            self.drop_replay();
        }
        let Some(book) = library.book(id) else {
            self.drop_replay();
            return self.refresh();
        };
        if book.missing {
            self.drop_replay();
            self.refresh();
            return self.complain(&format!("{}: {}", book.shown_title(), home::style::MISSING));
        }
        let loaded = {
            let s = self.state.borrow();
            (s.doc.is_some() || s.article.is_some()) && s.book.as_deref() == Some(id)
        };
        if loaded {
            let _ = library.opened(id);
            let from = self.place_here();
            self.show_reading();
            return self.arrived(from);
        }
        self.quiet();
        let file = library.file(&book.id, &book.extension);
        if book.extension == library::ARTICLE {
            return self.open_article(file, Some(book));
        }
        self.open_file(&file, Some(book));
    }

    /// Replaces the document, or says why not and leaves the old one.
    fn open_file(&self, path: &Path, book: Option<library::Book>) {
        let start = Instant::now();
        let name = match &book {
            Some(b) => b.shown_title(),
            None => path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()),
        };
        let fail = |e: String| {
            self.trip_failed();
            let e = e.replace(&path.display().to_string(), &name);
            if self.at_home.get() && self.shot.is_none() { self.complain(&e) } else { self.alert(&e) }
        };
        let doc = match Document::load(path) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        // Before any page is made.
        darkpage::attach(doc.raw());
        let locked = doc.locked();
        // Only a locked file is copied from here: the password is not handed to another thread.
        let spare = locked.then(|| Document::load(path).ok()).flatten();
        if locked && !self.unlock(&doc, spare.as_ref(), &name) {
            self.trip_failed();
            return;
        }
        if doc.pages() == 0 {
            return fail(format!("{name} is damaged: it has no pages"));
        }
        // Only if it is as good as the one on screen; if not, that one does.
        let spare = spare.filter(|s| !s.locked() && s.pages() == doc.pages());
        let from = self.place_here();
        let shelved = self.shelved.take().filter(|s| book.as_ref().is_some_and(|b| b.id == s.book));
        self.forget();
        *self.written.borrow_mut() = None;
        let saved = book.as_ref().and_then(|b| b.position.clone()).map(|p| Saved { page: library::page_within(p.page, doc.pages()), ..p });
        {
            let mut s = self.state.borrow_mut();
            s.doc = Some(doc.clone());
            s.spare = spare;
            s.reader = Some(Reader::new(s.generation, doc.pages()));
            s.pages = vec![None; doc.pages()];
            s.opened = Some(start);
            s.book = book.as_ref().map(|b| b.id.clone());
            s.restoring = saved.clone().filter(|p| !p.snippet.is_empty()).map(reader::Restoring::new);
            s.held_only_here = locked;
            if let Some(was) = &shelved {
                (s.scrolled, s.had_mark, s.played) = (was.scrolled, was.had_mark, was.played);
                s.back_away = Some(was.away);
                // Nothing was marked, so nothing is to be now: the saved sentence stays saved.
                if !was.marked {
                    s.restoring = None;
                }
            }
        }
        if let (Some(library), Some(b)) = (&self.library, &book) {
            let _ = library.opened(&b.id);
            if b.pages == 0 {
                let _ = library.set_info(&b.id, &b.title, doc.pages());
            }
        }
        self.window.setTitle(&NSString::from_str(&name));
        self.show_reading();
        self.arrived(from);
        // Set before the pages are first drawn.
        self.repaint_pages();
        unsafe {
            self.view.setDocument(Some(doc.raw()));
            self.view.setAutoScales(true);
        }
        self.window.makeFirstResponder(unsafe { self.view.documentView() }.as_deref().map(|v| &**v));
        self.follow();
        // The top of the saved page, or of the book: left alone, the view can start part way down.
        if let Some(page) = doc.page(saved.map_or(0, |p| p.page - 1)) {
            unsafe { self.view.goToPage(&page) };
        }
        // A book let go comes back as it was left, not only at its saved place.
        if let Some(was) = shelved {
            if let Some(zoom) = was.zoom {
                unsafe { self.view.setScaleFactor(zoom) };
            }
            if let Some(at) = was.at {
                self.go_to_view(at);
            }
        }
        self.title();
        self.read_outline(path, &doc, locked);
        self.early();
        // A test run goes to its page at once, so that pages are copied from there.
        if let Some(s) = self.shot.as_ref().filter(|s| s.play.as_ref().is_some_and(|p| !p.resume) && self.ran.get().is_none()) {
            if let Some(page) = doc.page(s.page - 1) {
                unsafe { self.view.goToPage(&page) };
            }
        }
        if !locked {
            self.copy_apart(path, &doc);
        }
        self.kick();
    }

    /// Takes a link the user gave: opened if the library has it, else fetched in its turn.
    fn add_link(&self, text: &str) {
        let Some(library) = self.library.clone() else { return };
        // A test run may fetch from a server on this Mac.
        let local = self.shot.is_some() && std::env::var_os("MURMUR_READER_LOCAL").is_some();
        let link = match article::normalise(text, local) {
            Ok(link) => link,
            Err(e) => {
                self.log(&format!("link refused: {e}"));
                if !self.at_home.get() {
                    self.go_home();
                }
                return self.home.link_problem(&e, text);
            }
        };
        self.home.close_link();
        *self.error.borrow_mut() = None;
        let id = library::article_id(&link.url);
        if library.book(&id).is_some_and(|b| !b.missing) {
            self.log("link already in the library");
            return self.open_book(&id);
        }
        // One on its way already is not fetched twice, but is now the one asked for last.
        let in_hand = self.fetch.borrow().as_ref().is_some_and(|f| f.0 == link.url);
        if in_hand || self.links.borrow().iter().any(|l| l.0.url == link.url) {
            self.ticket.set(self.ticket.get() + 1);
            if let Some(f) = self.fetch.borrow_mut().as_mut().filter(|_| in_hand) {
                f.1 = self.ticket.get();
            }
            for l in self.links.borrow_mut().iter_mut().filter(|l| l.0.url == link.url) {
                l.1 = self.ticket.get();
            }
            return self.log("link already on its way");
        }
        // What was asked for last is what opens, if nothing else is asked for meanwhile.
        self.ticket.set(self.ticket.get() + 1);
        self.links.borrow_mut().push_back((link, self.ticket.get(), false));
        self.next_fetch();
    }

    // ---- Raindrop ----

    /// Pulls, if this is an occasion to and none is on its way.
    fn raindrop_sync(&self, why: raindrop::Occasion) {
        let Some(tx) = &self.raindrop.tx else { return };
        let visible = self.window.occlusionState().contains(NSWindowOcclusionState::Visible);
        if self.raindrop.busy.get() || self.raindrop.forget.get() || !raindrop::due(why, self.raindrop.asked.get().map(|t| t.elapsed()), visible) {
            return;
        }
        self.raindrop.asked.set(Some(Instant::now()));
        self.raindrop.busy.set(true);
        let _ = tx.send(raindrop::Ask::Sync { asked: why == raindrop::Occasion::Asked });
    }

    /// The token is kept only if the pull with it succeeds.
    fn raindrop_connect(&self, token: raindrop::Token) {
        let Some(tx) = &self.raindrop.tx else { return self.home.connect_answer(Some("Raindrop cannot be used here.")) };
        self.raindrop.busy.set(true);
        self.raindrop.connecting.set(true);
        let _ = tx.send(raindrop::Ask::Connect { turn: self.raindrop.turn.load(Ordering::SeqCst), token });
    }

    /// Calls off a Connect in hand, at once: the turn moves in the button press itself, so that
    /// an answer already waiting on the main queue is not believed. Touches no view.
    fn raindrop_call_off(&self) {
        if self.raindrop.connecting.replace(false) {
            let called_off = self.raindrop.turn.fetch_add(1, Ordering::SeqCst);
            if let Some(tx) = &self.raindrop.tx {
                let _ = tx.send(raindrop::Ask::Cancel(called_off));
            }
            self.raindrop.busy.set(false);
        }
    }

    /// What the window shows after a Cancel.
    fn raindrop_cancel(&self) {
        self.raindrop_call_off();
        if self.raindrop.connecting.get() {
            return;
        }
        // The thread says how things stand again; until then, as the list says.
        let as_listed = self.raindrop.snapshot.borrow().as_ref().map_or(raindrop::State::NotConnected, |s| raindrop::State::Synced(s.synced));
        self.raindrop.state.replace(if self.raindrop.forget.get() { raindrop::State::Kept } else { as_listed });
        self.refresh();
        // The covers thread dropped its list with the turn.
        self.home.want_covers_again();
    }

    fn raindrop_ask_disconnect(&self) {
        if self.shot.is_none() {
            let alert = NSAlert::new(self.window.mtm());
            alert.setMessageText(ns_string!("Disconnect Raindrop?"));
            alert.setInformativeText(&NSString::from_str(browse::DISCONNECT_EXPLAINED));
            alert.addButtonWithTitle(ns_string!("Disconnect"));
            alert.addButtonWithTitle(&NSString::from_str(home::style::CANCEL));
            if alert.runModal() != NSAlertFirstButtonReturn {
                return;
            }
        }
        self.raindrop_disconnect();
    }

    fn raindrop_disconnect(&self) {
        let Some(tx) = &self.raindrop.tx else { return };
        self.raindrop.turn.fetch_add(1, Ordering::SeqCst);
        let _ = tx.send(raindrop::Ask::Disconnect);
        if let Some(covers) = &self.raindrop.covers {
            let _ = covers.send(raindrop::Covers::Wanted(self.raindrop.turn.load(Ordering::SeqCst), vec![]));
        }
        // A fetch still on its way must not leave a mark after the wipe.
        self.raindrop.fetching.borrow_mut().clear();
        self.keep_connected(false);
        self.raindrop.snapshot.replace(None);
        self.raindrop.state.replace(raindrop::State::NotConnected);
        self.raindrop.refused.borrow_mut().clear();
        self.raindrop.busy.set(false);
        self.raindrop.connecting.set(false);
        self.refresh();
        self.raindrop_menu();
    }

    /// Whether to look for a token at the next start; a test run keeps nothing.
    fn keep_connected(&self, so: bool) {
        if self.shot.is_none() {
            NSUserDefaults::standardUserDefaults().setBool_forKey(so, ns_string!("raindropConnected"));
        }
    }

    fn keep_flags(&self, (connected, forget): (bool, bool)) {
        self.keep_connected(connected);
        self.keep_forget(forget);
    }

    fn keep_forget(&self, so: bool) {
        self.raindrop.forget.set(so);
        if self.shot.is_none() {
            NSUserDefaults::standardUserDefaults().setBool_forKey(so, ns_string!("raindropForget"));
        }
    }

    /// After a good sync, covers that failed in passing are tried again.
    fn covers_synced(&self) {
        if let Some(covers) = &self.raindrop.covers {
            let _ = covers.send(raindrop::Covers::Synced);
        }
    }

    fn connected(&self) -> bool {
        self.raindrop.snapshot.borrow().is_some() || self.shot.is_none() && self.raindrop.tx.is_some() && NSUserDefaults::standardUserDefaults().boolForKey(ns_string!("raindropConnected"))
    }

    /// Shows the File menu's Raindrop entries that fit.
    fn raindrop_menu(&self) {
        let shows = browse::file_menu(self.connected(), &self.raindrop.state.borrow());
        let app = NSApplication::sharedApplication(self.window.mtm());
        let Some(main) = app.mainMenu() else { return };
        let actions = [sel!(connectRaindrop:), sel!(syncRaindrop:), sel!(disconnectRaindrop:)];
        for menu in main.itemArray().iter().filter_map(|i| i.submenu()) {
            for item in menu.itemArray() {
                if let Some(n) = item.action().and_then(|a| actions.iter().position(|&x| x == a)) {
                    item.setHidden(!shows[n] || self.raindrop.tx.is_none());
                }
            }
        }
    }

    fn raindrop_news(&self, turn: u64, news: raindrop::News) {
        // True whenever it is heard: the token is gone.
        if matches!(news, raindrop::News::Forgotten) {
            return self.keep_forget(false);
        }
        if turn != self.raindrop.turn.load(Ordering::SeqCst) {
            return;
        }
        let connecting = self.raindrop.connecting.get();
        match news {
            // While a Connect is in hand, only its own news says how things stand.
            raindrop::News::State(_) if connecting => return,
            raindrop::News::Answer(_) | raindrop::News::Connected(_) if !connecting => return,
            raindrop::News::State(s) | raindrop::News::Answer(s) => {
                self.raindrop.busy.set(s.busy());
                self.log(&format!("raindrop: {}", s.text()));
                if s == raindrop::State::Kept {
                    self.keep_flags(raindrop::FLAGS_KEPT);
                }
                if matches!(s, raindrop::State::Synced(_)) {
                    self.covers_synced();
                }
                if matches!(s, raindrop::State::Synced(_))
                    && let Some(dir) = &self.raindrop.dir
                {
                    // Marks that have run out are let go.
                    self.raindrop.refused.replace(raindrop::not_articles(dir));
                }
                // Until the token is gone, that is what the foot says.
                self.raindrop.state.replace(if self.raindrop.forget.get() && !s.busy() { raindrop::State::Kept } else { s.clone() });
                if connecting && let Some(problem) = browse::connect_answer(&s) {
                    self.raindrop.connecting.set(false);
                    self.home.connect_answer(problem);
                }
            }
            raindrop::News::Snapshot(s) => {
                self.raindrop.snapshot.replace(Some(s));
            }
            raindrop::News::Forgotten => {}
            raindrop::News::Connected(s) => {
                self.keep_flags(raindrop::FLAGS_CONNECTED);
                self.covers_synced();
                let synced = raindrop::State::Synced(s.synced);
                self.log(&format!("raindrop: {}", synced.text()));
                self.raindrop.state.replace(synced);
                self.raindrop.snapshot.replace(Some(s));
                self.raindrop.busy.set(false);
                self.raindrop.connecting.set(false);
                self.home.connect_answer(None);
            }
        }
        self.refresh();
        self.raindrop_menu();
    }

    /// The library and Raindrop as one list, for the home page; made again only when either changed.
    fn listing(&self, books: &[library::Book], items: &[home::Item]) -> Rc<home::Listing> {
        let snapshot = self.raindrop.snapshot.borrow().clone();
        let at = snapshot.as_ref().map_or(0, |s| Arc::as_ptr(s) as usize);
        let refused = self.raindrop.refused.borrow().clone();
        if let Some((b, i, a, r, listing)) = self.raindrop.joined.borrow().as_ref()
            && (b.as_slice(), i.as_slice(), *a) == (books, items, at) && *r == refused.len() && listing.refused == refused
        {
            return listing.clone();
        }
        let listing = Rc::new(home::Listing {
            shelf: shelf::make(books, snapshot.as_deref(), self.local()),
            books: items.iter().map(|i| (i.id.clone(), i.clone())).collect(),
            dir: self.raindrop.dir.clone(),
            local: self.local(),
            refused,
        });
        let count = listing.refused.len();
        self.raindrop.joined.replace(Some((books.to_vec(), items.to_vec(), at, count, listing.clone())));
        listing
    }

    fn joined(&self) -> Option<Rc<home::Listing>> {
        self.raindrop.joined.borrow().as_ref().map(|j| j.4.clone())
    }

    /// A test run may fetch from a server on this Mac.
    fn local(&self) -> bool {
        self.shot.is_some() && std::env::var_os("MURMUR_READER_LOCAL").is_some()
    }

    fn open_entry(&self, entry: &shelf::Entry) {
        let how = shelf::open(entry, &self.raindrop.refused.borrow(), self.local());
        match how {
            shelf::Open::Book(id) => self.open_book(&id),
            shelf::Open::Fetch(link) => {
                if let Ok(normal) = article::normalise(&link, self.local()) {
                    self.raindrop.fetching.borrow_mut().insert(normal.url, link.clone());
                    self.add_link(&link);
                }
            }
            shelf::Open::Browser(link) => self.browse(&link),
            shelf::Open::Nothing => self.complain("This link cannot be opened."),
        }
    }

    /// Only http and https; a test run opens nothing and only says so.
    fn browse(&self, link: &str) {
        if !article::web_address(link) {
            return;
        }
        if self.shot.is_some() {
            println!("browser (not opened): {link}");
        } else if let Some(url) = NSURL::URLWithString(&NSString::from_str(link)) {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }

    /// `shot --home "view:starred;wait;pic:a.png"`: one step at a time, each once the pull and any
    /// fetch are done with (`still` to not wait).
    fn run_home_script(&self) {
        thread_local!(static AT: Cell<(usize, u32)> = const { Cell::new((0, 0)) });
        let Some(shot) = &self.shot else { return };
        let (at, waited) = AT.get();
        let step = shot.script.split(';').nth(at).map(str::trim);
        let (name, arg) = step.map_or(("", ""), |s| s.split_once(':').unwrap_or((s, "")));
        let again = |delay: f64| unsafe { self.target.performSelector_withObject_afterDelay(sel!(homeScript:), None, delay) };
        let busy = self.raindrop.busy.get() || self.fetch.borrow().is_some();
        if busy && waited < 900 && !matches!(name, "still" | "report" | "pic" | "cancel") && !shot.script.split(';').nth(at.saturating_sub(1)).is_some_and(|s| s.trim() == "still") {
            AT.set((at, waited + 1));
            return again(0.1);
        }
        let Some(step) = step else { return self.snap() };
        AT.set((at + 1, 0));
        let mut delay = 0.25;
        match name {
            "still" => delay = 0.0,
            "wait" => delay = arg.parse().unwrap_or(1.0),
            "report" => println!("report: {}; raindrop {}, connected {}; {}", self.home.report(), self.raindrop.state.borrow().text(), self.connected(), self.history_line()),
            "back" => self.travel(false),
            "forward" => self.travel(true),
            // A book of the library's is removed, without the question.
            "lose" => self.lose(arg),
            "full" => self.set_full(arg != "off"),
            "fingers" => {
                let (x, y) = arg.split_once(',').unwrap_or((arg, "0"));
                let before = self.scrolled_to();
                self.fingers(x.parse().unwrap_or(0), y.parse().unwrap_or(0));
                println!("fingers {arg}: scroll {before} then {}; {}", self.scrolled_to(), self.history_line());
                delay = 1.0;
            }
            "pic" => {
                self.window.displayIfNeeded();
                let out = PathBuf::from(arg);
                println!("picture {arg}: {}", window_picture(self.window.windowNumber(), &out) || self.drawn_picture(&out).is_some());
            }
            "bench" => {
                let (average, slowest, search, cards) = self.home.exercise();
                println!("bench: average step {average:.2} ms, slowest {slowest:.1} ms, slowest search {search:.1} ms, at most {cards} cards");
            }
            "home" => self.go_home(),
            "resize" => {
                if let Some((w, h)) = arg.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
                    self.window.setContentSize(NSSize::new(w, h));
                }
            }
            "key" => {
                for k in arg.chars() {
                    self.key_press(k);
                }
            }
            "sync" => self.raindrop_sync(raindrop::Occasion::Asked),
            "disconnect" => self.raindrop_ask_disconnect(),
            _ => {
                if !self.home.step(name, arg) {
                    println!("unknown step {step}");
                }
            }
        }
        again(delay);
    }

    /// For test runs: a book of the library's is removed as from its menu, without the question,
    /// and set aside rather than put in the Trash.
    fn lose(&self, title: &str) {
        let found = self.books.borrow().iter().find(|b| b.title.contains(title)).map(|b| (b.id.clone(), b.url.clone()));
        if let Some((id, url)) = found {
            self.remove_now(&id, &url, |p| std::fs::rename(p, p.with_extension("lost")).map_err(|e| e.to_string()));
            self.log(&format!("removed; a document is still loaded: {}", self.open_id().is_some()));
        }
    }

    /// For test runs: where Back and Forward stand.
    fn history_line(&self) -> String {
        let (back, forward) = self.ways();
        format!("history [{}], at home {}, back {back:?}, forward {forward:?}, subtitle {:?}", self.history.borrow().kinds(), self.at_home.get(), self.window.subtitle().to_string())
    }

    /// `shot --shelf`: waits for the pull, prints the shelf, opens the entry asked for and waits
    /// for that, then ends.
    fn shelf_shot(&self) {
        thread_local!(static STEP: Cell<(usize, bool)> = const { Cell::new((0, false)) });
        let Some(shot) = &self.shot else { return };
        let (waited, picked) = STEP.get();
        let fetching = self.fetch.borrow().is_some() || !self.links.borrow().is_empty();
        if waited < 600 && (self.raindrop.busy.get() || (picked && (fetching || waited < 10))) {
            STEP.set((waited + 1, picked));
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(raindropShot:), None, 0.1) };
            return;
        }
        self.refresh();
        let Some(listing) = self.joined() else { return };
        let shelf = &listing.shelf;
        let filter = match shot.view.split_once(':').unwrap_or((&shot.view, "")) {
            ("unsorted", _) => shelf::Filter::Unsorted,
            ("starred", _) => shelf::Filter::Starred,
            ("reading", _) => shelf::Filter::Reading,
            ("here", _) => shelf::Filter::Here,
            ("folder", id) => shelf::Filter::Folder(id.parse().unwrap_or(0)),
            ("tag", t) => shelf::Filter::Tag(t.into()),
            ("kind", k) => shelf::Filter::Kind(match k {
                "article" => shelf::Kind::Article,
                "book" => shelf::Kind::Book,
                "link" => shelf::Kind::Link,
                "video" => shelf::Kind::Video,
                "picture" => shelf::Kind::Picture,
                _ => shelf::Kind::Other,
            }),
            _ => shelf::Filter::All,
        };
        let shown = shelf.filter(&filter, &shot.search);
        let name = self.raindrop.snapshot.borrow().as_ref().map_or_else(String::new, |s| s.name.clone());
        println!("raindrop: {} {name}", self.raindrop.state.borrow().text());
        print!("{}", shelf.text(&shown, &self.raindrop.refused.borrow()));
        if let Some(entry) = shot.pick.filter(|_| !picked).and_then(|n| shelf.entries.get(n)) {
            println!("opening {}", entry.title);
            self.open_entry(entry);
            STEP.set((0, true));
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(raindropShot:), None, 0.1) };
            return;
        }
        if picked {
            println!("home: {}, error: {:?}", self.at_home.get(), self.error.borrow());
        }
        self.snap();
    }

    /// Fetches a saved article anew; what is saved stands until the new copy is whole.
    fn fetch_again(&self, id: &str) {
        let Some(url) = self.library.as_ref().and_then(|l| l.book(id)).map(|b| b.url) else { return };
        let local = self.shot.is_some() && std::env::var_os("MURMUR_READER_LOCAL").is_some();
        let Ok(mut link) = article::normalise(&url, local) else { return self.complain("This article's address cannot be opened.") };
        // Saved under the address as it stands.
        link.url = url;
        let on_its_way = self.fetch.borrow().as_ref().is_some_and(|f| f.0 == link.url) || self.links.borrow().iter().any(|l| l.0.url == link.url);
        if on_its_way {
            return self.log("link already on its way");
        }
        *self.error.borrow_mut() = None;
        self.links.borrow_mut().push_back((link, self.ticket.get(), true));
        self.next_fetch();
    }

    /// The new copy of an article that is open takes its place on screen, where reading was.
    fn reload(&self, id: &str, place: Option<Saved>) {
        if self.at_home.get() || self.state.borrow().book.as_deref() != Some(id) {
            if let (Some(place), Some(library)) = (place, &self.library) {
                let progress = library.book(id).map_or(0.0, |b| b.progress);
                let _ = library.set_position(id, &place, progress);
            }
            return self.refresh();
        }
        // Noted before anything is taken down, so that the media keys are kept over the gap.
        let playing = self.intent.get().playing;
        *self.replay.borrow_mut() = playing.then(|| id.to_string());
        self.quiet();
        self.forget();
        // After `forget`, which would have noted the old copy's place over the carried one.
        if let (Some(place), Some(library)) = (place, &self.library) {
            let progress = library.book(id).map_or(0.0, |b| b.progress);
            let _ = library.set_position(id, &place, progress);
        }
        self.open_book(id);
    }

    fn next_fetch(&self) {
        if self.fetch.borrow().is_some() {
            return;
        }
        let (link, ticket, again) = loop {
            let next = self.links.borrow_mut().pop_front();
            let Some((link, ticket, again)) = next else { return self.fetch_says(None) };
            // It may have been added while it waited.
            let id = library::article_id(&link.url);
            if again || !self.library.as_ref().is_some_and(|l| l.book(&id).is_some_and(|b| !b.missing)) {
                break (link, ticket, again);
            }
            self.log("link already in the library");
            if ticket == self.ticket.get() {
                self.fetch_says(None);
                self.open_book(&id);
            }
        };
        self.fetch_says(Some("Fetching article\u{2026}".into()));
        let local = self.shot.is_some() && std::env::var_os("MURMUR_READER_LOCAL").is_some();
        let (url, link_url) = (link.url.clone(), link.url.clone());
        let report = |p: fetch::Progress| {
            let text = match p {
                fetch::Progress::Loading => "Fetching article\u{2026}".to_string(),
                fetch::Progress::Reading => "Reading\u{2026}".to_string(),
                fetch::Progress::Pictures { done, total } => format!("Pictures {done} of {total}\u{2026}"),
            };
            if let Some(u) = ui() {
                u.fetch_says(Some(text));
            }
        };
        let done = move |result| {
            // Once the fetch has finished with what called this.
            on_main(move || {
                if let Some(u) = ui() {
                    u.fetched(url, result);
                }
            });
        };
        let fetch = fetch::start(self.window.mtm(), fetch::Source::Web(link), local, report, done);
        *self.fetch.borrow_mut() = Some((link_url, ticket, again, fetch));
    }

    /// What the open document has to say of itself.
    fn own_notice(&self) -> Option<String> {
        let s = self.state.borrow();
        if s.article.as_ref().is_some_and(|a| a.cut) {
            return Some(CUT.into());
        }
        s.reader.as_ref().filter(|r| r.full()).and_then(|r| r.book.as_ref()).and_then(Book::notice)
    }

    /// Shows a line at the top of the reading view, or takes it away. Only the long one is wider.
    fn say(&self, text: Option<&str>) {
        let Some(text) = text else { return self.notice.setHidden(true) };
        let w = if text == CUT { 440.0 } else { 340.0 };
        let across = unsafe { self.notice.superview() }.map_or(w, |v| v.bounds().size.width);
        self.notice.setFrame(NSRect::new(NSPoint::new((across - w) / 2.0, self.notice.frame().origin.y), NSSize::new(w, 20.0)));
        self.notice.setStringValue(&NSString::from_str(text));
        self.notice.setHidden(false);
    }

    fn fetch_says(&self, text: Option<String>) {
        if let Some(t) = &text {
            if self.fetching.borrow().as_ref() != Some(t) {
                self.log(&format!("message: {t}"));
            }
        }
        let was = self.fetching.replace(text.clone()).is_some();
        if !self.at_home.get() {
            match &text {
                Some(t) => self.say(Some(t)),
                None if was => self.say(self.own_notice().as_deref()),
                None => {}
            }
        }
        self.refresh();
    }

    fn fetched(&self, url: String, result: Result<fetch::Fetched, fetch::Failure>) {
        // `cancel_fetch` has seen to it already, and the fetch in hand may be a newer one.
        if matches!(result, Err(fetch::Failure::Cancelled)) {
            return;
        }
        let opened = self.raindrop.fetching.borrow_mut().remove(&url);
        let old = self.fetch.borrow_mut().take();
        let (ticket, again) = old.as_ref().map_or((0, false), |f| (f.1, f.2));
        drop(old);
        match (result, &self.library) {
            (Ok(f), Some(library)) if again => {
                // Where reading is now, to be found again in the new copy.
                self.save();
                let id = library::article_id(&url);
                // Removed while it was on its way: it stays removed.
                if let Some(book) = library.book(&id) {
                    let old = library.load_article(&id);
                    if old.as_ref().is_some_and(|old| article::gives_less(old, &f.article)) {
                        self.complain("The page now gives less of this article, so the saved copy was kept.");
                    } else {
                        let place = old.zip(book.position).map(|(old, saved)| library::carry(&saved, &places(&old), &places(&f.article)));
                        match library.replace_article(&url, &f.article, &f.images) {
                            Ok((id, _)) => {
                                self.log("article fetched again");
                                self.fetch_says(None);
                                self.tried.borrow_mut().remove(&id);
                                self.reload(&id, place);
                            }
                            Err(e) => self.complain(e.text()),
                        }
                    }
                } else {
                    self.fetch_says(None);
                }
            }
            (Ok(f), Some(library)) => match library.add_article(&url, &f.article, &f.images) {
                Ok((id, _)) => {
                    self.log("article added");
                    if ticket == self.ticket.get() {
                        self.fetch_says(None);
                        self.open_book(&id);
                    }
                }
                Err(e) => self.complain(e.text()),
            },
            (_, None) => {}
            (Err(fetch::Failure::Pdf | fetch::Failure::NotAPage(_) | fetch::Failure::NoArticle), _) if opened.is_some() => {
                let link = opened.unwrap_or_default();
                if let Some(dir) = &self.raindrop.dir {
                    raindrop::note_not_article(dir, &link);
                }
                self.raindrop.refused.borrow_mut().insert(link.clone());
                if ticket == self.ticket.get() {
                    self.fetch_says(None);
                    self.browse(&link);
                }
            }
            (Err(e), _) => {
                self.log(&format!("fetch failed: {}", e.text()));
                self.complain(&e.text());
            }
        }
        self.next_fetch();
    }

    /// Calls off the fetch in hand and those waiting.
    fn cancel_fetch(&self) {
        self.links.borrow_mut().clear();
        self.raindrop.fetching.borrow_mut().clear();
        let fetch = self.fetch.borrow_mut().take();
        if let Some((_, _, _, f)) = fetch {
            f.cancel();
        }
        self.log("fetch cancelled");
        self.fetch_says(None);
    }

    /// Reads an article off the main thread, then shows it if nothing else has been asked for.
    fn open_article(&self, folder: PathBuf, book: Option<library::Book>) {
        self.ticket.set(self.ticket.get() + 1);
        let ticket = self.ticket.get();
        if let Some(b) = &book {
            self.history.borrow_mut().departed(&b.id, ticket);
        }
        let asked = Instant::now();
        std::thread::spawn(move || {
            let loaded = prepare(&folder);
            on_main(move || {
                if let Some(u) = ui() {
                    timing("article prepared", Some(asked));
                    u.show_article(asked, ticket, folder, book, loaded);
                }
            });
        });
    }

    fn show_article(&self, asked: Instant, ticket: u64, folder: PathBuf, book: Option<library::Book>, loaded: Option<Loaded>) {
        if ticket != self.ticket.get() {
            return self.nav_changed();
        }
        let Some(loaded) = loaded else {
            self.trip_failed();
            self.nav_changed();
            self.drop_replay();
            let e = "This article could not be read: its files may be damaged or gone.";
            self.log(e);
            return if self.at_home.get() { self.complain(e) } else { self.alert(e) };
        };
        let from = self.place_here();
        self.quiet();
        self.forget();
        *self.written.borrow_mut() = None;
        let saved = book.as_ref().and_then(|b| b.position.clone()).map(|p| Saved { page: 1, ..p });
        let generation = self.state.borrow().generation;
        let count = loaded.out.sentences.len();
        let length = loaded.page.text.len();
        let smooth = !bar::reduce_motion();
        let Some(page) = web::Web::new(self.window.mtm(), &self.view, loaded.html, folder, count, generation, self.size.get(), smooth, self.shot.is_some(), |generation, e| {
            if let Some(u) = ui() {
                u.web_event(generation, e);
            }
        }) else {
            self.drop_replay();
            self.trip_failed();
            return self.nav_changed();
        };
        let text = Book::new(loaded.out, 1..2);
        let lines = text.lines();
        let mut reader = Reader::new(generation, 1);
        reader.accept(generation, text);
        {
            let mut s = self.state.borrow_mut();
            s.article = Some(Open { web: Rc::new(page), first: 0, seen: true, length, site: loaded.site, minutes: loaded.minutes, crashed: false, cut: loaded.cut, look: None, top: 0.0, side: (false, false) });
            s.reader = Some(reader);
            s.pages = vec![Some(Arc::new(loaded.page))];
            s.book = book.as_ref().map(|b| b.id.clone());
            (s.sectioned, s.clickable) = (true, true);
            s.opened = Some(asked);
            s.restoring = saved.filter(|p| !p.snippet.is_empty()).map(reader::Restoring::new);
            let replay = self.replay.take();
            if let (true, Some(r)) = (replays(replay.as_deref(), book.as_ref().map(|b| b.id.as_str())), &mut s.restoring) {
                r.plays = true;
            }
        }
        *self.was_open.borrow_mut() = book.as_ref().map(|b| b.id.clone());
        if let (Some(library), Some(b)) = (&self.library, &book) {
            let _ = library.opened(&b.id);
        }
        let name = book.map_or(loaded.title, |b| b.shown_title());
        self.window.setTitle(&NSString::from_str(&name));
        self.set_sections(loaded.sections);
        self.show_reading();
        self.arrived(from);
        self.focus_page();
        self.log(&format!("article: {count} sentences"));
        self.send(Cmd::Lines { generation, lines, beyond: 2, complete: true });
        self.restore_place();
        self.title();
        self.update_bar();
    }

    /// Keys go to whichever view is being read.
    fn focus_page(&self) {
        let web = self.article();
        match &web {
            Some(w) => self.window.makeFirstResponder(Some(w.view())),
            None => self.window.makeFirstResponder(unsafe { self.view.documentView() }.as_deref().map(|v| &**v)),
        };
    }

    fn article(&self) -> Option<Rc<web::Web>> {
        self.state.borrow().article.as_ref().map(|a| a.web.clone())
    }

    /// Runs a line in the article's page, if one is open.
    fn page_run(&self, script: &str) {
        if let Some(w) = self.article() {
            w.run(script, None);
        }
    }

    /// The marked sentence's number, as the article's page knows it.
    fn marked_sentence(&self) -> String {
        self.marked().map_or_else(|| "null".into(), |n| n.to_string())
    }

    /// A step up or down in an article's text size, or back to the usual. False for a PDF.
    fn text_size(&self, step: Option<bool>) -> bool {
        let Some(web) = self.article() else { return false };
        let at = SIZES.iter().position(|&s| s == self.size.get()).unwrap_or(3);
        let size = match step {
            Some(true) => SIZES[(at + 1).min(SIZES.len() - 1)],
            Some(false) => SIZES[at.saturating_sub(1)],
            None => SIZE,
        };
        self.size.set(size);
        if self.shot.is_none() {
            NSUserDefaults::standardUserDefaults().setDouble_forKey(size, ns_string!("articleSize"));
        }
        web.run(&format!("murmur.size({size})"), None);
        true
    }

    /// What an article's page has to say.
    fn web_event(&self, generation: u64, e: web::Event) {
        if generation != self.state.borrow().generation || self.article().is_none() {
            return;
        }
        match e {
            web::Event::Ready => {
                timing("article on screen", self.state.borrow().opened);
                // Perhaps a second time, after its process stopped.
                self.page_run(&format!("murmur.size({})", self.size.get()));
                self.mark_changed();
                if !self.state.borrow().away {
                    self.scroll_to_mark(false);
                }
                let look = self.state.borrow_mut().article.as_mut().and_then(|a| a.look.take());
                if let Some(n) = look {
                    self.page_run(&format!("murmur.go({n})"));
                }
                self.section_now();
                self.log("page ready");
                if self.shot.is_some() && !self.scripted.replace(true) {
                    unsafe { self.target.performSelector_withObject_afterDelay(sel!(script), None, 0.5) };
                }
            }
            web::Event::Refused => {
                self.go_home();
                self.complain("This article cannot be shown: the network could not be shut off for it.");
                // A test run's script would otherwise wait for a page that never comes.
                if self.shot.is_some() && !self.scripted.replace(true) {
                    unsafe { self.target.performSelector_withObject_afterDelay(sel!(script), None, 0.5) };
                }
            }
            web::Event::Click { n, count } => self.clicked(n, count),
            web::Event::Scroll { first, top, seen, user } => {
                if let Some(a) = &mut self.state.borrow_mut().article {
                    (a.first, a.top, a.seen) = (first, top, seen);
                }
                if user {
                    self.user_scrolled();
                }
                self.title();
                self.follow_section();
            }
            web::Event::Contents(i) => {
                if i < self.state.borrow().sections.len() {
                    self.log(&format!("contents {i}"));
                    self.glider.click();
                    self.before_jump(false);
                    self.jump(i);
                }
            }
            web::Event::Side { left, right } => {
                if let Some(a) = &mut self.state.borrow_mut().article {
                    a.side = (left, right);
                }
            }
            web::Event::Gone => {
                let again = {
                    let mut s = self.state.borrow_mut();
                    s.article.as_mut().is_some_and(|a| std::mem::replace(&mut a.crashed, true))
                };
                self.log("the page's process stopped");
                if again {
                    self.save();
                    self.forget();
                    self.go_home();
                    self.complain("The reading view stopped working twice, and was closed.");
                } else if let Some(w) = self.article() {
                    w.reload();
                }
            }
        }
    }

    /// A click in an article, as `down` and `up` are for a PDF.
    fn clicked(&self, n: Option<usize>, count: isize) {
        self.log(&format!("page click: sentence {n:?}, count {count}"));
        let press = self.state.borrow_mut().clicks.press(count, NSProcessInfo::processInfo().systemUptime());
        match press {
            reader::Press::Later(Some(before)) => return self.restore(before),
            reader::Press::First if count == 1 => {}
            _ => return,
        }
        let intent = self.intent.get();
        let clicked = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let waiting = s.pending.is_some();
            let Some(r) = &mut s.reader else { return };
            let before = Before { mark: r.mark.clone(), intent: if waiting { reader::Intent { placed: true, playing: true } } else { intent } };
            (s.wish_plays, s.going, s.held) = (true, None, None);
            let hit = n.filter(|&n| r.select(n));
            if hit.is_some() {
                (s.restoring, r.wish) = (None, None);
                s.clicks.changed(before);
            }
            hit.and(r.mark.as_ref()).map(|m| m.pos)
        };
        self.mark_changed();
        if let Some(at) = clicked {
            self.read_soon(at);
        }
    }

    /// For test runs: keys before any page is laid out, from `MURMUR_READER_EARLY`: `e` Esc, `r`
    /// and `l` arrows, `s` Space, `m` a click where there is no text.
    fn early(&self) {
        let Some(keys) = std::env::var("MURMUR_READER_EARLY").ok().filter(|_| self.shot.is_some()) else { return };
        self.ran.set(Some(Instant::now()));
        for k in keys.chars() {
            let laid = self.state.borrow().reader.as_ref().is_some_and(|r| r.book.is_some());
            self.log(&format!("early {k}, laid out: {laid}"));
            if k == 'm' {
                let at = self.view.convertPoint_toView(NSPoint::new(40.0, self.view.bounds().mid().y), None);
                self.state.borrow_mut().down = Some((at, 1, false, None));
                self.up(at);
            } else {
                self.key_press(k);
            }
        }
    }

    /// For test runs: files dropped on the search field while it is being typed into.
    fn drop_on_search(&self, paths: &[PathBuf]) {
        let Some(responder) = self.window.firstResponder() else { return };
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let items: Vec<Retained<NSPasteboardItem>> = paths
            .iter()
            .filter_map(|p| NSURL::fileURLWithPath(&NSString::from_str(p.to_str()?)).absoluteString())
            .map(|url| {
                let item = NSPasteboardItem::new();
                item.setString_forType(&url, unsafe { NSPasteboardTypeFileURL });
                item
            })
            .collect();
        let _: Bool = unsafe { msg_send![&*board, writeObjects: &*NSArray::from_retained_slice(&items)] };
        let info: Retained<FakeDrag> = unsafe { msg_send![super(FakeDrag::alloc(self.window.mtm()).set_ivars(board)), init] };
        let taken: Bool = unsafe { msg_send![&*responder, performDragOperation: &*info] };
        let typed: Option<Retained<NSString>> = unsafe { msg_send![&*responder, string] };
        println!("drop on {}: taken {}, field reads {:?}", responder.class().name().to_string_lossy(), taken.as_bool(), typed.map(|t| t.to_string()));
    }

    // ---- Back and Forward ----

    /// The document in the reading view, by the library's id; one the library has not is told
    /// apart by when it was loaded.
    fn open_id(&self) -> Option<String> {
        let s = self.state.borrow();
        (s.doc.is_some() || s.article.is_some()).then(|| s.book.clone().unwrap_or_else(|| format!("?{}", s.generation)))
    }

    /// The place on screen; none while Back or Forward has yet to get where it is going.
    fn place_here(&self) -> Option<Place> {
        {
            let mut h = self.history.borrow_mut();
            h.settle(self.ticket.get());
            if h.travelling() {
                return None;
            }
        }
        if self.at_home.get() {
            return Some(Place::Home(self.home.place()));
        }
        Some(Place::Reading { book: self.open_id()?, spot: None })
    }

    /// A document has come on screen, from `from`.
    fn arrived(&self, from: Option<Place>) {
        let Some(book) = self.open_id() else { return };
        let due = self.history.borrow_mut().arrived(&book);
        if !due {
            self.history.borrow_mut().go(from, Place::Reading { book, spot: None });
        }
        self.nav_changed();
    }

    /// Which places can still be gone to.
    fn alive(&self) -> impl Fn(&Place) -> bool + use<> {
        let books = self.books.borrow().clone();
        // A loaded document stands in for a missing file only while it is on screen; one the
        // library has not, for as long as it is loaded.
        let open = self.open_id().filter(|id| !self.at_home.get() || id.starts_with('?'));
        let (listing, connected) = (self.joined(), self.connected());
        move |p| match p {
            Place::Home(page) => listing.as_ref().is_none_or(|l| browse::valid(&page.view, &l.shelf, connected) == page.view),
            Place::Reading { book, .. } => books.iter().any(|b| b.id == *book && !b.missing) || open.as_ref() == Some(book),
        }
    }

    fn can_travel(&self, forward: bool) -> bool {
        let (here, alive) = (self.place_here(), self.alive());
        self.history.borrow().peek(forward, &alive, here.as_ref()).is_some()
    }

    /// What a place is called in "Back to …".
    fn named(&self, place: &Place) -> String {
        match place {
            Place::Home(page) if !page.query.is_empty() => "search results".into(),
            Place::Home(page) => self.joined().map_or_else(|| home::style::LIBRARY.into(), |l| browse::title(&page.view, &l.shelf)),
            Place::Reading { book, spot } => {
                let here = !self.at_home.get() && self.open_id().as_ref() == Some(book);
                match spot.filter(|_| here).map(|s| s.at) {
                    Some(history::At::Pdf { page, .. }) => format!("page {}", page + 1),
                    Some(history::At::Article { .. }) => "where you were".into(),
                    None => self.books.borrow().iter().find(|b| b.id == *book).map_or_else(|| "the document".into(), |b| b.title.chars().take(home::style::MENU_TITLE).collect()),
                }
            }
        }
    }

    /// What Back and Forward lead to, said of each.
    fn ways(&self) -> (Option<String>, Option<String>) {
        let (here, alive) = (self.place_here(), self.alive());
        let (back, forward) = {
            let h = self.history.borrow();
            (h.peek(false, &alive, here.as_ref()).cloned(), h.peek(true, &alive, here.as_ref()).cloned())
        };
        (back.map(|p| self.named(&p)), forward.map(|p| self.named(&p)))
    }

    fn nav_changed(&self) {
        let (back, forward) = self.ways();
        self.titlebar.nav(back.as_deref(), forward.as_deref());
        self.corner.nav(back.as_deref());
        self.home.nav(back.as_deref(), forward.as_deref());
    }

    fn travel(&self, forward: bool) {
        self.refresh();
        let (mut from, alive) = (self.place_here(), self.alive());
        let Some(target) = self.history.borrow().peek(forward, &alive, from.as_ref()).cloned() else { return self.nav_changed() };
        // Going about inside a document, the way back to here is noted.
        if let (Some(Place::Reading { book, spot }), Place::Reading { book: to, spot: Some(there) }) = (&mut from, &target)
            && book == to
        {
            *spot = self.spot_now(self.voice_goes(there));
        }
        let Some((target, was)) = self.history.borrow_mut().travel(forward, from, &alive) else { return };
        // Whatever was on its way to being opened is not wanted now.
        self.ticket.set(self.ticket.get() + 1);
        self.drop_replay();
        match target {
            Place::Home(page) => {
                if !self.at_home.get() {
                    self.show_home();
                }
                self.home.restore(&page);
            }
            Place::Reading { book, spot } => {
                let open = self.open_id().as_ref() == Some(&book);
                if open && !self.at_home.get() {
                    if let Some(spot) = spot {
                        self.go_to_spot(spot);
                    }
                } else {
                    self.history.borrow_mut().set_off(was, book.clone());
                    // One the library has not is still loaded, or it would have been passed over.
                    if book.starts_with('?') {
                        self.show_reading();
                        self.history.borrow_mut().arrived(&book);
                    } else {
                        self.open_book(&book);
                    }
                    // Nothing was started: the book has gone since it was looked at.
                    let mut h = self.history.borrow_mut();
                    if h.stuck() {
                        h.fail();
                    }
                }
            }
        }
        self.nav_changed();
    }

    /// What is at the top of the view.
    fn view_at(&self) -> Option<history::At> {
        if let Some((first, top)) = self.state.borrow().article.as_ref().map(|a| (a.first, a.top)) {
            return Some(history::At::Article { first, top });
        }
        let doc = self.state.borrow().doc.clone()?;
        let here = unsafe { self.view.currentDestination() }?;
        let page = unsafe { here.page() }?;
        let point = unsafe { here.point() };
        let page = unsafe { doc.raw().indexForPage(&page) };
        (page < doc.pages()).then_some(history::At::Pdf { page, x: point.x, y: point.y })
    }

    /// Where reading is, with the mark too for a jump that moves it.
    fn spot_now(&self, voice: bool) -> Option<Spot> {
        let at = self.view_at()?;
        let voice = voice.then(|| {
            let mark = self.marked_pos().map(|p| (p.page, p.at));
            history::Voice { mark, away: self.state.borrow().away }
        });
        Some(Spot { at, voice })
    }

    /// The document Back or Forward was on its way to will not open: its place goes.
    fn trip_failed(&self) {
        let mut h = self.history.borrow_mut();
        h.settle(self.ticket.get());
        h.fail();
    }

    /// Something newer has been asked for than a document still loading, which is not to open
    /// over it.
    fn cancel_trip(&self) {
        let mut h = self.history.borrow_mut();
        h.settle(self.ticket.get());
        if h.travelling() {
            h.abandon();
            self.ticket.set(self.ticket.get() + 1);
        }
    }

    /// Notes where reading is, before a jump takes it elsewhere.
    fn before_jump(&self, ticks: bool) {
        if self.at_home.get() {
            return;
        }
        self.cancel_trip();
        let (Some(book), Some(spot)) = (self.open_id(), self.spot_now(true)) else { return };
        self.history.borrow_mut().jumped(Place::Reading { book, spot: Some(spot) }, ticks, Instant::now());
        self.nav_changed();
    }

    /// A link has had time to be followed: if it went elsewhere in the document, that is a jump.
    fn linked(&self) {
        self.user_scrolled();
        let before = self.before_link.borrow_mut().take();
        let (Some((pressed_in, was)), Some(book)) = (before, self.open_id()) else { return };
        if pressed_in != book {
            return;
        }
        let moved = match (was, self.view_at()) {
            (history::At::Pdf { page, x, y }, Some(history::At::Pdf { page: p, x: a, y: b })) => page != p || (x - a).hypot(y - b) > STILL,
            _ => false,
        };
        if moved && !self.at_home.get() {
            self.cancel_trip();
            let spot = Some(Spot { at: was, voice: None });
            self.history.borrow_mut().jumped(Place::Reading { book, spot }, false, Instant::now());
            self.nav_changed();
        }
    }

    /// Whether the voice speaks, or is about to.
    fn speaking(&self) -> bool {
        self.busy(&self.state.borrow())
    }

    /// The mark of then, if the text still has it.
    fn mark_of(&self, voice: history::Voice) -> Option<Pos> {
        let (page, at) = voice.mark?;
        let at = Pos { page, at };
        self.state.borrow().reader.as_ref()?.book.as_ref()?.find(at).map(|_| at)
    }

    /// Whether going back to this spot moves the voice.
    fn voice_goes(&self, spot: &Spot) -> bool {
        spot.voice.is_some_and(|v| history::voicing(self.mark_of(v).is_some(), self.speaking()) != history::Voicing::Leave)
    }

    /// Goes back to a spot, treating the voice as the jump from it did: one by the sections takes
    /// the reading there, playing or paused as it is; a link's leaves it alone.
    fn go_to_spot(&self, spot: Spot) {
        self.halt_scroll();
        let moves = spot.voice.filter(|_| self.voice_goes(&spot));
        if let Some(voice) = moves {
            let at = self.mark_of(voice);
            let play = {
                let s = self.state.borrow();
                self.intent.get().playing || s.pending.is_some() || s.going.as_ref().is_some_and(|g| g.play) || s.restoring.as_ref().is_some_and(|r| r.plays)
            };
            self.glider.close();
            self.save();
            self.hold_off();
            {
                let mut s = self.state.borrow_mut();
                let s = &mut *s;
                (s.away, s.note, s.wish_plays, s.scrolled, s.restoring, s.picked) = (voice.away, None, false, true, None, None);
                s.clicks.forget();
                if let Some(r) = &mut s.reader {
                    r.wish = None;
                    match at {
                        Some(at) => {
                            if let Some(i) = r.book.as_ref().and_then(|b| b.find(at)) {
                                r.select(i);
                                s.had_mark = true;
                            }
                        }
                        // So that the place in view is the one saved.
                        None => {
                            r.clear();
                            s.had_mark = false;
                        }
                    }
                }
            }
            self.mark_changed();
            match at {
                Some(at) => self.seek(at, play, "back"),
                None => {
                    self.expect(reader::Intent::stop);
                    self.send(Cmd::Stop { seq: self.next_seq() });
                }
            }
        }
        self.go_to_view(spot.at);
        if moves.is_none() {
            // Only the view has gone: following stops, unless it is back with the reading.
            self.user_scrolled();
            let with_it = self.mark_in_view().is_some_and(|(top, bottom, height)| reader::still_following(true, top, bottom, height));
            let away = !with_it && (self.marked_pos().is_some() || self.speaking());
            self.state.borrow_mut().away = away;
        }
        self.section_now();
        self.title();
        self.update_bar();
        self.kick();
    }

    /// Puts back what was at the top of the view.
    fn go_to_view(&self, at: history::At) {
        match at {
            history::At::Pdf { page, x, y } => {
                let doc = self.state.borrow().doc.clone();
                if let Some(page) = doc.and_then(|d| d.page(page)) {
                    let to = unsafe { PDFDestination::initWithPage_atPoint(PDFDestination::alloc(), &page, NSPoint::new(x, y)) };
                    unsafe { self.view.goToDestination(&to) };
                }
            }
            history::At::Article { first, top } => self.page_run(&format!("murmur.back({first}, {top})")),
        }
    }

    /// Whether this scroll is kept from the views for now or for good, and the earlier ones that
    /// are to be handed on ahead of it.
    fn gesture(&self, event: &NSEvent) -> (bool, Vec<Retained<NSEvent>>) {
        if event.timestamp() <= self.released.get() {
            return (false, vec![]);
        }
        let phase = event.phase();
        let here = (self.at_home.get(), self.ticket.get(), self.state.borrow().generation);
        if phase.intersects(NSEventPhase::MayBegin | NSEventPhase::Began) && !self.swiper.borrow().holding() {
            self.held_on.set(here);
        }
        let touch = history::Touch {
            resting: phase.contains(NSEventPhase::MayBegin),
            began: phase.contains(NSEventPhase::Began),
            moving: phase.intersects(NSEventPhase::Changed | NSEventPhase::Stationary),
            ended: phase.intersects(NSEventPhase::Ended | NSEventPhase::Cancelled),
            cancelled: phase.contains(NSEventPhase::Cancelled),
            precise: event.hasPreciseScrollingDeltas(),
            momentum: !event.momentumPhase().is_empty(),
            dx: event.scrollingDeltaX(),
            dy: event.scrollingDeltaY(),
            time: NSProcessInfo::processInfo().systemUptime(),
            elsewhere: here != self.held_on.get(),
        };
        let ways = || {
            let enabled = NSEvent::isSwipeTrackingFromScrollEventsEnabled();
            let (left, right) = self.sideways();
            history::Ways { enabled, back: enabled && self.can_travel(false), forward: enabled && self.can_travel(true), left, right }
        };
        // Out of its cell, so that nothing is borrowed while AppKit is asked about the ways.
        let mut swiper = self.swiper.take();
        let verdict = swiper.step(touch, ways);
        *self.swiper.borrow_mut() = swiper;
        match verdict {
            history::Verdict::Hold => {
                self.held.borrow_mut().push(event.retain());
                (true, vec![])
            }
            history::Verdict::Release | history::Verdict::Pass => (false, self.held.take()),
            history::Verdict::Swallow => (true, vec![]),
            history::Verdict::Take => {
                self.held.borrow_mut().clear();
                (true, vec![])
            }
            history::Verdict::Go(forward) => {
                if self.shot.is_some() {
                    self.log(&format!("swiped, forward {forward}"));
                }
                on_main(move || {
                    ui().inspect(|u| u.travel(forward));
                });
                (true, vec![])
            }
        }
    }

    /// For test runs: a gesture of two fingers, made here and given to the test window alone,
    /// never to the system. Posted to our own queue, so that whatever follows a gesture there
    /// finds the rest of it.
    fn fingers(&self, dx: i32, dy: i32) {
        let app = NSApplication::sharedApplication(self.window.mtm());
        let size = self.window.frame().size;
        // The main screen's height: CoreGraphics counts down from its top.
        let screens: Retained<NSArray<AnyObject>> = unsafe { msg_send![objc2::class!(NSScreen), screens] };
        let screen: f64 = screens.firstObject().map_or(0.0, |s| {
            let frame: NSRect = unsafe { msg_send![&*s, frame] };
            frame.size.height
        });
        // Over the middle of the window, a little right of a sidebar. An event made this way has no
        // window, and its point is read as one in whichever window it is given to.
        let at = NSPoint::new(size.width * 0.6, screen - size.height * 0.5);
        let gesture = [(0, 0, 128), (dy, dx, 1)].into_iter().chain(std::iter::repeat_n((dy, dx, 2), 7)).chain([(0, 0, 4)]);
        for (y, x, phase) in gesture {
            if let Some(e) = trackpad_event(y, x, phase, 0, Some(at)) {
                app.postEvent_atStart(&e, false);
            }
        }
        loop {
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.05);
            let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&soon), unsafe { NSDefaultRunLoopMode }, true) else { break };
            if e.r#type() == NSEventType::ScrollWheel {
                self.window.sendEvent(&e);
            } else {
                app.sendEvent(&e);
            }
        }
    }

    /// For test runs: where the view being scrolled has got to.
    fn scrolled_to(&self) -> String {
        if self.at_home.get() {
            return self.home.report().split(", scroll ").nth(1).and_then(|s| s.split(' ').next()).unwrap_or_default().to_string();
        }
        format!("{:?}", self.view_at())
    }

    /// Whether what is being read can scroll to the left or the right.
    fn sideways(&self) -> (bool, bool) {
        if self.at_home.get() {
            return (false, false);
        }
        if let Some(side) = self.state.borrow().article.as_ref().map(|a| a.side) {
            return side;
        }
        let Some(document) = (unsafe { self.view.documentView() }) else { return (false, false) };
        let Some(clip) = document.enclosingScrollView().map(|s| s.contentView()) else { return (false, false) };
        let (seen, all) = (clip.bounds(), document.frame());
        (seen.min().x > all.min().x + 0.5, seen.max().x < all.max().x - 0.5)
    }

    // ---- Home and the library ----

    /// Pauses, takes back anything about to be read, and saves the place.
    fn quiet(&self) {
        self.hold_off();
        {
            let mut s = self.state.borrow_mut();
            s.wish_plays = false;
            if let Some(r) = &mut s.restoring {
                r.cancel();
            }
        }
        if self.intent.get().playing {
            self.expect(reader::Intent::toggle);
            self.send(Cmd::Toggle { seq: self.next_seq() });
            self.update_bar();
        }
        self.save();
    }

    /// Brings the window forward; a test run's only onto the screen, behind everything.
    fn front(&self) {
        if self.shot.is_some() {
            self.window.orderBack(None);
        } else {
            self.window.makeKeyAndOrderFront(None);
        }
    }

    fn set_full(&self, full: bool) {
        self.full.set(full);
        self.home.full(full);
        self.corner.show(full && !self.at_home.get());
    }

    fn go_home(&self) {
        self.history.borrow_mut().abandon();
        let from = self.place_here();
        self.show_home();
        let to = Place::Home(self.home.place());
        self.history.borrow_mut().go(from, to);
        self.nav_changed();
    }

    /// The home page, however it was come to.
    fn show_home(&self) {
        self.replay.take();
        // Once everything below is done, however it leaves.
        on_main(|| {
            ui().inspect(|u| u.sync_media());
        });
        self.quiet();
        // An article's page has a process of its own, which ends with it.
        if self.article().is_some() {
            self.forget();
        }
        // A file still being copied in is not to open over this.
        self.ticket.set(self.ticket.get() + 1);
        if !self.at_home.replace(true) {
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(letGo), None, unload_after().as_secs_f64()) };
        }
        self.window.setBackgroundColor(Some(&theme::home()));
        self.view.setHidden(true);
        self.notice.setHidden(true);
        self.titlebar.hide();
        self.corner.show(false);
        self.window.setTitleVisibility(NSWindowTitleVisibility::Visible);
        self.window.setTitle(&NSString::from_str(NAME));
        self.window.setSubtitle(ns_string!(""));
        self.home.set_hidden(false);
        self.update_bar();
        self.refresh();
        self.home.take_keys();
        self.log("home");
    }

    /// The reading view, with whatever is in it.
    fn show_reading(&self) {
        let was = self.at_home.replace(false);
        unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(letGo), None) };
        *self.error.borrow_mut() = None;
        self.window.setBackgroundColor(Some(&theme::ground()));
        self.home.set_hidden(true);
        let web = self.article();
        self.view.setHidden(web.is_some());
        self.corner.show(self.full.get());
        let name = {
            let s = self.state.borrow();
            s.book.as_ref().and_then(|id| self.books.borrow().iter().find(|b| &b.id == id).map(|b| b.title.clone()))
        };
        if let Some(n) = name {
            self.window.setTitle(&NSString::from_str(&n));
        }
        self.say(self.own_notice().as_deref());
        // With a library the book button says the title, so the window need not.
        let hidden = if self.library.is_some() { NSWindowTitleVisibility::Hidden } else { NSWindowTitleVisibility::Visible };
        self.window.setTitleVisibility(hidden);
        if was {
            self.focus_page();
            self.title();
            self.update_bar();
            self.kick();
            self.log("reading");
        }
    }

    /// Reads the library again and shows it.
    fn refresh(&self) {
        let Some(library) = &self.library else { return };
        let mut newer = false;
        let books = match library.books() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                newer = true;
                vec![]
            }
            Err(e) => {
                *self.error.borrow_mut() = Some(format!("{}: {e}", home::style::UNREADABLE));
                vec![]
            }
        };
        let items: Vec<home::Item> = books
            .iter()
            .map(|b| {
                let cover = library.cover(&b.id);
                let cover = cover.exists().then_some(cover);
                if cover.is_none() && !b.missing && self.tried.borrow_mut().insert(b.id.clone()) {
                    if let Some(covers) = &self.covers {
                        let _ = covers.send((b.id.clone(), b.extension.clone()));
                    }
                }
                home::Item {
                    id: b.id.clone(),
                    title: b.shown_title(),
                    name: b.name.clone(),
                    page: b.position.as_ref().map_or(1, |p| p.page),
                    pages: b.pages,
                    progress: b.progress,
                    begun: b.opened > 0,
                    missing: b.missing,
                    cover,
                    url: b.url.clone(),
                    site: b.site.clone(),
                    // What is left, once some has been read.
                    minutes: if b.progress > 0.0 { (b.minutes as f64 * (1.0 - b.progress)).ceil().max(1.0) as usize } else { b.minutes },
                }
            })
            .collect();
        self.books.borrow_mut().clone_from(&items);
        let listing = self.listing(&books, &items);
        if self.at_home.get() {
            let fetching = self.fetching.borrow().clone();
            let status = self.adding.borrow().clone().or_else(|| fetching.clone()).or_else(|| newer.then(|| home::style::NEWER.into()));
            let error = self.error.borrow().clone();
            let busy = self.raindrop.fetching.borrow().values().cloned().collect();
            let raindrop = self.raindrop.state.borrow().clone();
            self.home.show(home::State { listing, fetching: fetching.is_some(), status, error, busy, connected: self.connected(), raindrop });
        }
        self.nav_changed();
    }

    fn recent(&self, menu: &NSMenu) {
        self.refresh();
        let current = self.state.borrow().book.clone();
        let books = self.books.borrow().clone();
        home::fill_menu(self.window.mtm(), menu, &books, current.as_deref(), &self.target, sel!(pickBook:), None, None);
    }

    fn book_menu(&self) {
        self.save();
        self.refresh();
        let current = self.state.borrow().book.clone();
        let books = self.books.borrow().clone();
        let menu = home::book_menu(self.window.mtm(), &books, current.as_deref(), &self.target, sel!(pickBook:), Some(sel!(open:)), Some(sel!(goHome:)));
        let anchor = self.titlebar.anchor();
        let below = if anchor.isFlipped() { anchor.bounds().size.height + 4.0 } else { -4.0 };
        if self.shot.is_some() {
            picture_menu(menu.clone(), self.shot.as_ref().map(|s| s.out.clone()).unwrap_or_default());
        }
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, below), Some(anchor));
    }

    fn home_command(&self, c: home::Command) {
        match c {
            home::Command::Open(key) => self.open_key(&key),
            home::Command::Pick(pick, key) => self.picked(pick, &key),
            home::Command::Add => self.choose(),
            home::Command::Link(text) => self.add_link(&text),
            home::Command::CancelFetch => self.cancel_fetch(),
            home::Command::Covers(urls) => {
                if let Some(covers) = &self.raindrop.covers {
                    let _ = covers.send(raindrop::Covers::Wanted(self.raindrop.turn.load(Ordering::SeqCst), urls));
                }
            }
            home::Command::Prefs(text) => {
                if self.shot.is_none() {
                    unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&NSString::from_str(&text)), ns_string!("homeLooks")) };
                }
            }
            home::Command::SyncNow => self.raindrop_sync(raindrop::Occasion::Asked),
            home::Command::Forget => self.raindrop_disconnect(),
            home::Command::Connect(token) => self.raindrop_connect(token),
            home::Command::CancelConnect => self.raindrop_cancel(),
            home::Command::GetToken => self.browse("https://app.raindrop.io/settings/integrations"),
            home::Command::Went(before) => {
                self.cancel_trip();
                if self.at_home.get() {
                    self.history.borrow_mut().go(Some(Place::Home(before)), Place::Home(self.home.place()));
                    self.nav_changed();
                }
            }
        }
    }

    fn open_key(&self, key: &str) {
        let entry = self.joined().and_then(|l| l.find(key).cloned());
        if let Some(entry) = entry {
            self.open_entry(&entry);
        }
    }

    /// From a card's menu.
    fn picked(&self, pick: browse::Pick, key: &str) {
        let Some(entry) = self.joined().and_then(|l| l.find(key).cloned()) else { return };
        match (pick, &entry.book) {
            (browse::Pick::Open, _) => self.open_entry(&entry),
            (browse::Pick::Browser | browse::Pick::Original, _) => self.browse(&entry.link),
            (browse::Pick::CopyLink, _) => {
                let board = NSPasteboard::generalPasteboard();
                board.clearContents();
                board.setString_forType(&NSString::from_str(&entry.link), unsafe { NSPasteboardTypeString });
            }
            (browse::Pick::Again, Some(id)) => self.fetch_again(id),
            (browse::Pick::AsArticle, _) => {
                if let Some(dir) = &self.raindrop.dir {
                    raindrop::forget_not_article(dir, &entry.link);
                }
                self.raindrop.refused.borrow_mut().remove(&entry.link);
                self.refresh();
                self.open_entry(&entry);
            }
            (browse::Pick::Show, Some(id)) => {
                let Some(library) = &self.library else { return };
                let Some(book) = library.book(id).filter(|b| !b.missing) else { return self.complain(home::style::MISSING) };
                if let Some(path) = library.file(&book.id, &book.extension).to_str() {
                    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
                    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
                }
            }
            (browse::Pick::Remove, Some(id)) => self.remove(id, false),
            (browse::Pick::RemoveLocal, Some(id)) => self.remove(id, true),
            (_, None) => {}
        }
    }

    /// `kept` in Raindrop: only the copy on this Mac goes.
    fn remove(&self, id: &str, kept: bool) {
        let Some(library) = self.library.clone() else { return };
        let Some(book) = library.book(id) else { return };
        let alert = NSAlert::new(self.window.mtm());
        let (ask, explained) = if kept { (browse::REMOVE_LOCAL_ASK, browse::REMOVE_LOCAL_EXPLAINED) } else { (home::style::REMOVE_ASK, home::style::REMOVE_EXPLAINED) };
        alert.setMessageText(&NSString::from_str(&format!("{ask} “{}”?", book.shown_title())));
        alert.setInformativeText(&NSString::from_str(explained));
        alert.addButtonWithTitle(&NSString::from_str(home::style::REMOVE_YES));
        alert.addButtonWithTitle(&NSString::from_str(home::style::CANCEL));
        if alert.runModal() != NSAlertFirstButtonReturn {
            return;
        }
        self.remove_now(id, &book.url, |p: &Path| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(p.to_str().ok_or("the path is not text")?));
            NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(|e| e.localizedDescription().to_string())
        });
    }

    fn remove_now(&self, id: &str, url: &str, trash: impl Fn(&Path) -> Result<(), String>) {
        let Some(library) = self.library.clone() else { return };
        // A copy on its way would bring it back.
        let url = url.to_string();
        self.links.borrow_mut().retain(|l| l.0.url != url);
        if self.fetch.borrow().as_ref().is_some_and(|f| f.0 == url) {
            let fetch = self.fetch.borrow_mut().take();
            if let Some((_, _, _, f)) = fetch {
                f.cancel();
            }
            self.fetch_says(None);
            self.next_fetch();
        }
        let done = library.remove(id, trash);
        if done.is_ok() {
            // The same file taken in again is a new book, not one come back.
            self.shelved.borrow_mut().take_if(|s| s.book == id);
            if self.state.borrow().book.as_deref() == Some(id) {
                self.forget();
            }
        }
        self.tried.borrow_mut().remove(id);
        if let Err(e) = done {
            self.complain(&e);
        }
        self.refresh();
    }

    // ---- The saved place ----

    /// Where reading has got to, and how far through that is.
    fn place_now(&self) -> Option<(String, Saved, f64)> {
        let done = self.status.borrow().done;
        let (doc, article, id, pending, marked, had_mark, moved, looked) = {
            let s = self.state.borrow();
            let reader = s.reader.as_ref()?;
            let marked = match &reader.mark {
                Some(m) => {
                    let book = reader.book.as_ref()?;
                    let text = &book.sentences[book.find(m.pos)?].show;
                    Some(Saved { page: m.pos.page, at: m.pos.at, snippet: library::snippet(text), looked: false })
                }
                None => None,
            };
            // An article scrolled and never marked keeps what is first in view.
            let looked = s.article.as_ref().zip(reader.book.as_ref()).and_then(|(a, book)| {
                let pos = book.pos(a.first)?;
                Some(Saved { page: pos.page, at: pos.at, snippet: library::snippet(&book.sentences.get(a.first)?.show), looked: true })
            });
            (s.doc.clone(), s.article.as_ref().map(|a| a.length), s.book.clone()?, s.restoring.is_some(), marked, s.had_mark, s.scrolled, looked)
        };
        let saved = reader::place_to_keep(pending, marked, had_mark, moved, || looked.unwrap_or_else(|| Saved { page: doc.as_ref().map_or(1, |d| self.top(d) + 1), at: 0, snippet: String::new(), looked: false }))?;
        let progress = if done {
            1.0
        } else if saved.page == 1 && saved.snippet.is_empty() {
            0.0
        } else if let Some(length) = article {
            article::progress(saved.at, length)
        } else {
            saved.page as f64 / doc.as_ref()?.pages() as f64
        };
        Some((id, saved, progress))
    }

    fn save(&self) {
        // On the home page it was saved on the way there.
        if !self.at_home.get() {
            self.write_place();
        }
    }

    fn write_place(&self) {
        let Some(library) = &self.library else { return };
        let Some(now) = self.place_now() else { return };
        if self.written.borrow().as_ref() == Some(&now) {
            return;
        }
        match library.set_position(&now.0, &now.1, now.2) {
            Ok(_) => {
                self.log(&format!("saved p{} at {}", now.1.page, now.1.at));
                *self.written.borrow_mut() = Some(now);
                self.written_at.set(Some(Instant::now()));
            }
            Err(e) => self.log(&format!("not saved: {e}")),
        }
    }

    /// Saves now, or later if it has been done a moment ago.
    fn save_moved(&self) {
        let since = self.written_at.get().map_or(SAVE, |t| t.elapsed());
        if since >= SAVE {
            self.save();
        } else if !self.write_due.replace(true) {
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(writeSoon), None, (SAVE - since).as_secs_f64()) };
        }
    }

    /// Marks the saved sentence once its page is laid out, ready for Space.
    fn restore_place(&self) {
        let (at, asked, away, stays) = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let Some(r) = &mut s.reader else { return };
            let Some(saved) = s.restoring.as_ref().map(|r| &r.saved).filter(|p| r.ready(p.page) || r.full()) else { return };
            let Some(book) = &r.book else { return };
            let on: Vec<(usize, usize)> = (0..book.sentences.len()).filter_map(|i| Some((i, book.pos(i)?))).filter(|x| x.1.page == saved.page).map(|x| (x.0, x.1.at)).collect();
            let found = library::restore(saved, on.iter().map(|&(i, at)| (at, book.sentences[i].show.as_str())));
            let i = found.map(|k| on[k].0).or_else(|| book.find(Pos { page: saved.page, at: 0 }));
            let Some(asked) = s.restoring.take() else { return };
            let Some(i) = i else { return };
            if asked.saved.looked {
                if let Some(a) = &mut s.article {
                    a.look = Some(i);
                }
                return;
            }
            r.select(i);
            s.had_mark = true;
            let at = r.mark.as_ref().map(|m| m.pos);
            // A book back from the shelf is already as it was left, which wins over showing the
            // mark. Arrows and Space pressed meanwhile are followed as ever.
            match s.back_away.take().filter(|_| asked.steps.is_empty()) {
                Some(away) => {
                    let stays = !asked.plays;
                    if stays {
                        s.held = Some((at, None));
                    }
                    (at, asked, away, stays)
                }
                None => {
                    let away = s.scrolled && asked.steps.is_empty();
                    (at, asked, away, false)
                }
            }
        };
        let Some(at) = at else { return };
        self.log(&format!("restored p{} at {}", at.page, at.at));
        self.mark_changed();
        self.state.borrow_mut().away = away;
        if !away && !stays {
            self.reveal();
        }
        self.seek(at, asked.plays && !self.at_home.get(), "restore position");
        self.log_sentence();
        for forward in asked.steps {
            self.send(Cmd::Step { seq: self.next_seq(), forward });
        }
    }

    /// Keeps the subtitle and the page copying up with scrolling.
    fn follow(&self) {
        let Some(clip) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()).map(|s| s.contentView()) else { return };
        clip.setPostsBoundsChangedNotifications(true);
        let center = NSNotificationCenter::defaultCenter();
        let name = unsafe { NSViewBoundsDidChangeNotification };
        unsafe {
            center.removeObserver_name_object(&self.target, Some(name), None);
            center.addObserver_selector_name_object(&self.target, sel!(scrolled:), Some(name), Some(&clip));
        }
        // Posted only for scrolling the user does, never for ours.
        let Some(scroll) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()) else { return };
        let name = unsafe { NSScrollViewDidLiveScrollNotification };
        unsafe {
            center.removeObserver_name_object(&self.target, Some(name), None);
            center.addObserver_selector_name_object(&self.target, sel!(live:), Some(name), Some(&scroll));
        }
    }

    /// Drops the document. Whatever is still being worked on for it is ignored from here on.
    fn forget(&self) {
        self.hold_off();
        let had = {
            let s = self.state.borrow();
            s.doc.is_some() || s.article.is_some()
        };
        self.shelved.take();
        // Outside any borrow: taking the view out of the window calls back.
        let article = self.state.borrow_mut().article.take();
        drop(article);
        {
            let mut s = self.state.borrow_mut();
            let generation = s.generation + 1;
            let ticking = s.ticking;
            *s = State { generation, ticking, ..State::default() };
        }
        self.send(Cmd::Close { generation: self.state.borrow().generation });
        *self.status.borrow_mut() = play::Status::default();
        self.intent.set(reader::Intent::default());
        self.notice.setHidden(true);
        unsafe { self.view.setDocument(None) };
        self.update_bar();
        if had {
            self.give_back_soon();
        }
    }

    /// Hands freed memory back a moment from now, once what was dropped is really gone.
    fn give_back_soon(&self) {
        unsafe {
            NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(giveBack), None);
            self.target.performSelector_withObject_afterDelay(sel!(giveBack), None, 1.0);
        }
    }

    /// Left on the home page: the book goes, and opening it again reads the file afresh. One the
    /// library does not have, or that holds what its file does not, stays.
    fn let_go(&self) {
        if !self.at_home.get() || self.library.is_none() {
            return;
        }
        let shelved = {
            let s = self.state.borrow();
            let Some(book) = s.book.clone().filter(|_| s.doc.is_some() && !s.held_only_here) else { return };
            let marked = s.restoring.is_some() || s.reader.as_ref().is_some_and(|r| r.mark.is_some());
            Shelved { book, at: None, zoom: None, away: s.away, played: s.played, marked, scrolled: s.scrolled, had_mark: s.had_mark }
        };
        let at = self.view_at();
        let zoom = unsafe { (!self.view.autoScales()).then(|| self.view.scaleFactor()) };
        // The voice may have got further while it was being paused. With no mark, the place
        // saved on the way here stands.
        if self.marked_pos().is_some() {
            self.write_place();
        }
        self.forget();
        *self.shelved.borrow_mut() = Some(Shelved { at, zoom, ..shelved });
        self.log("book let go");
    }

    fn close(&self) {
        self.save();
        self.forget();
        self.go_home();
    }

    /// The index of the page at the top of the view, which is where opening at a page puts it.
    fn top(&self, doc: &Document) -> usize {
        // A little way in, past the gap between pages.
        const IN: f64 = 16.0;
        let b = self.view.bounds();
        let y = if self.view.isFlipped() { b.min().y + IN } else { b.max().y - IN };
        let page = unsafe { self.view.pageForPoint_nearest(NSPoint::new(b.mid().x, y), true) };
        let index = page.map_or(0, |p| unsafe { doc.raw().indexForPage(&p) });
        if index < doc.pages() { index } else { 0 }
    }

    /// The index of the page in the middle of the view. PDFKit's `currentPage` does not follow
    /// scrolling done from here.
    fn current(&self, doc: &Document) -> usize {
        let middle = NSPoint::new(self.view.bounds().mid().x, self.view.bounds().mid().y);
        let page = unsafe { self.view.pageForPoint_nearest(middle, true) };
        let index = page.map_or(0, |p| unsafe { doc.raw().indexForPage(&p) });
        if index < doc.pages() { index } else { 0 }
    }

    fn title(&self) {
        if self.at_home.get() {
            return;
        }
        let article = {
            let s = self.state.borrow();
            s.article.as_ref().map(|a| {
                let book = s.reader.as_ref().and_then(|r| r.book.as_ref());
                let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref()).map(|m| m.pos.at);
                let at = mark.filter(|_| a.seen).or_else(|| book.and_then(|b| b.pos(a.first)).map(|p| p.at)).unwrap_or(0);
                let left = (a.minutes as f64 * (1.0 - article::progress(at, a.length))).ceil().max(1.0);
                let site = if a.site.is_empty() { String::new() } else { format!("{} \u{b7} ", a.site) };
                format!("{site}{left:.0} min left")
            })
        };
        let text = match article {
            Some(text) => text,
            None => {
                let Some(doc) = self.state.borrow().doc.clone() else { return };
                format!("Page {} of {}", self.current(&doc) + 1, doc.pages())
            }
        };
        self.window.setSubtitle(&NSString::from_str(&text));
        if self.library.is_some() {
            let width = self.window.frame().size.width;
            self.titlebar.show(&self.window.title().to_string(), &text, width);
        }
    }

    fn kick(&self) {
        let mut s = self.state.borrow_mut();
        if !s.ticking && s.doc.is_some() {
            s.ticking = true;
            let wait = if s.copying.is_some() { LOOK } else { GAP };
            drop(s);
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(tick), None, wait) };
        }
    }

    /// Tells the copying thread where the reader is, or else copies one slice here; then starts
    /// any layout that can now be.
    fn tick(&self) {
        let start = Instant::now();
        let doc = {
            let mut s = self.state.borrow_mut();
            s.ticking = false;
            let Some(doc) = s.doc.clone() else { return };
            doc
        };
        let focus = self.focus(&doc);
        let apart = self.state.borrow().copying.as_ref().map(|c| c.look_at(focus)).is_some();
        if !apart {
            self.copy_here(&doc, start, focus);
        }
        let more = {
            let mut s = self.state.borrow_mut();
            s.slowest = s.slowest.max(start.elapsed());
            s.pages.iter().any(Option::is_none)
        };
        if !more {
            self.copied();
        }
        self.lay(focus);
        if more {
            self.kick();
        }
    }

    /// The index of the page to copy around.
    fn focus(&self, doc: &Document) -> usize {
        // While reading, the pages around the reading matter more than those looked at.
        let playing = self.intent.get().playing;
        let seen = {
            let s = self.state.borrow();
            let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref()).map(|m| m.pos.page);
            s.going.as_ref().map(|g| g.want).or(s.restoring.as_ref().map(|r| r.saved.page)).or(s.need).or(mark.filter(|_| playing))
        };
        let seen = seen.unwrap_or_else(|| self.current(doc) + 1);
        self.state.borrow().reader.as_ref().map_or(seen, |r| r.focus(seen)) - 1
    }

    /// Every page is here: what they were copied from goes.
    fn copied(&self) {
        let (thread, spare) = {
            let mut s = self.state.borrow_mut();
            (s.copying.take(), s.spare.take())
        };
        drop((thread, spare));
    }

    /// Starts the copying thread on a book just opened.
    fn copy_apart(&self, path: &Path, doc: &Document) {
        let generation = self.state.borrow().generation;
        let focus = self.focus(doc);
        let copying = pdf::Copying::start(path, doc.pages(), focus, move |pages| {
            on_main(move || {
                if let Some(u) = ui() {
                    u.took(generation, pages);
                }
            })
        });
        self.state.borrow_mut().copying = copying;
    }

    /// Pages from the copying thread, or word that it cannot copy them.
    fn took(&self, generation: u64, pages: Option<Vec<(usize, Page)>>) {
        let start = Instant::now();
        let doc = {
            let s = self.state.borrow();
            let Some(doc) = s.doc.clone().filter(|_| s.generation == generation) else { return };
            doc
        };
        let Some(pages) = pages else {
            self.state.borrow_mut().copying = None;
            return self.kick();
        };
        {
            let mut s = self.state.borrow_mut();
            for (i, p) in pages {
                if let Some(slot) = s.pages.get_mut(i) {
                    *slot = Some(Arc::new(p));
                }
            }
        }
        let focus = self.focus(&doc);
        // `tick`, which says so otherwise, stands still during a scroll.
        if let Some(c) = &self.state.borrow().copying {
            c.look_at(focus);
        }
        let done = {
            let mut s = self.state.borrow_mut();
            s.slowest = s.slowest.max(start.elapsed());
            s.pages.iter().all(Option::is_some)
        };
        if done {
            self.copied();
        }
        self.lay(focus);
    }

    /// One slice of copying on the main thread.
    fn copy_here(&self, doc: &Document, start: Instant, focus: usize) {
        let (source, mut partial, mut have) = {
            let mut s = self.state.borrow_mut();
            let have: Vec<bool> = s.pages.iter().map(Option::is_some).collect();
            (s.spare.clone().unwrap_or_else(|| doc.clone()), s.partial.take(), have)
        };
        let mut done: Vec<(usize, Page)> = vec![];
        while start.elapsed() < SLICE {
            // Reading in a new page is one call into PDFKit that cannot be cut short (up to some
            // 30 ms on a busy page), so it is not started late in a slice.
            if partial.is_none() && start.elapsed() > SLICE / 4 {
                break;
            }
            let mut c = match partial.take() {
                Some(c) => c,
                None => match reader::next_capture(&have, focus) {
                    Some(i) => source.begin(i),
                    None => break,
                },
            };
            if c.advance(Some(start + SLICE)) {
                have[c.index] = true;
                done.push((c.index, c.out));
            } else {
                partial = Some(c);
                break;
            }
        }
        let mut s = self.state.borrow_mut();
        s.partial = partial;
        for (i, p) in done {
            s.pages[i] = Some(Arc::new(p));
        }
    }

    /// Sends pages to be laid out off the main thread: all of them once they are all here, and
    /// until then the ones around `focus` (an index) if they are not covered yet.
    fn lay(&self, focus: usize) {
        let (generation, pages, covered, outline) = {
            let mut s = self.state.borrow_mut();
            let count = s.pages.len();
            let full = !s.sent_full && s.pages.iter().all(Option::is_some);
            let range = if full {
                0..count
            } else if !s.sent_full && !s.laying_window && s.reader.as_ref().is_some_and(|r| r.wants(focus + 1)) {
                reader::window(focus, count)
            } else {
                return;
            };
            let Some(pages) = s.pages[range.clone()].iter().cloned().collect::<Option<Vec<_>>>() else { return };
            if full {
                timing("all pages copied", s.opened);
                s.sent_full = true;
            } else {
                s.laying_window = true;
            }
            (s.generation, pages, if full { 1..count + 1 } else { reader::trusted(&range, count) }, full.then(|| s.outline.clone()))
        };
        std::thread::spawn(move || {
            let book = Book::new(layout::layout(&pages), covered);
            let rest = outline.map(|cell| (cell, book.sentences.clone()));
            on_main(move || {
                if let Some(u) = ui() {
                    u.laid(generation, book);
                }
            });
            // With the whole text to hand, and only then waiting for the outline: the pages can be
            // clicked whatever it takes. The child reading it is held to a time, so this ends.
            let Some((cell, sentences)) = rest else { return };
            let (source, made) = sections::make(cell.wait(), &sentences, pages.len(), |n| pages.get(n.wrapping_sub(1)).map(|p| &**p));
            // Let go of first, so that the window can shrink them where they are.
            drop(pages);
            on_main(move || {
                if let Some(u) = ui() {
                    u.made(generation, source, made);
                }
            });
        });
    }

    fn laid(&self, generation: u64, book: Book) {
        let (wish, full, notice) = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let notice = book.notice();
            let Some(r) = &mut s.reader else { return };
            if !r.accept(generation, book) {
                return;
            }
            s.laying_window = false;
            let full = r.full();
            if !s.clickable {
                s.clickable = true;
                timing("first page clickable", s.opened);
            }
            if full {
                timing("full layout", s.opened);
                timing_slowest(s.slowest);
            }
            let lines = r.book.as_ref().map_or_else(Vec::new, Book::lines);
            let beyond = r.book.as_ref().map_or(1, Book::beyond);
            self.log(&format!("layout: {} sentences, up to page {}{}", lines.len(), beyond - 1, if full { ", all" } else { "" }));
            self.send(Cmd::Lines { generation, lines, beyond, complete: full });
            if s.need.is_some_and(|n| r.ready(n)) || full {
                s.need = None;
            }
            (r.wish, full, notice.filter(|_| full))
        };
        if let Some(text) = notice {
            self.say(Some(&text));
        }
        self.restore_place();
        let going = {
            let mut s = self.state.borrow_mut();
            let ready = s.reader.as_ref().zip(s.going.as_ref()).is_some_and(|(r, g)| r.ready(g.want));
            if ready { s.going.take() } else { None }
        };
        if let Some(going) = going {
            self.arrive(going, false);
        }
        // Something asked for before the pages were ready.
        if wish.is_some() {
            let seen = self.seen();
            let (done, plays) = {
                let mut s = self.state.borrow_mut();
                let s = &mut *s;
                let pages = &s.pages;
                let Some(r) = &mut s.reader else { return };
                let done = r.resolve(&seen, |n| pages.get(n.wrapping_sub(1))?.as_deref()).is_some();
                (done, s.wish_plays)
            };
            if done {
                self.state.borrow_mut().restoring = None;
                self.go(plays || self.intent.get().playing, "wished");
            }
        }
        self.mark_changed();
        self.update_bar();
        self.kick();
        if self.shot.is_some() {
            let early = self.shot.as_ref().and_then(|s| s.play.as_ref()).is_some_and(|p| p.early);
            if (early || full) && !self.scripted.replace(true) {
                unsafe { self.target.performSelector_withObject_afterDelay(sel!(script), None, if early { 0.0 } else { 0.5 }) };
            }
        }
    }

    /// The visible part of each page on screen, by page number. Worked out from the geometry:
    /// PDFKit's own `visiblePages` can be empty just after it has been told to go somewhere.
    fn seen(&self) -> Vec<(usize, Rect)> {
        let Some(doc) = self.state.borrow().doc.clone() else { return vec![] };
        let bounds = self.view.bounds();
        let here = self.current(&doc);
        (here.saturating_sub(8)..(here + 9).min(doc.pages()))
            .filter_map(|i| {
                let page = doc.page(i)?;
                let r = unsafe { self.view.convertRect_toPage(bounds, &page) };
                let r = Rect { x0: r.origin.x, y0: r.origin.y, x1: r.origin.x + r.size.width, y1: r.origin.y + r.size.height };
                let r = pdf::to_shown(pdf::transform(&page), r);
                let crop = unsafe { page.boundsForBox(PDFDisplayBox::CropBox) };
                let whole = Rect { x0: crop.origin.x, y0: crop.origin.y, x1: crop.origin.x + crop.size.width, y1: crop.origin.y + crop.size.height };
                let whole = pdf::to_shown(pdf::transform(&page), whole);
                let r = Rect { x0: r.x0.max(whole.x0), y0: r.y0.max(whole.y0), x1: r.x1.min(whole.x1), y1: r.y1.min(whole.y1) };
                (r.x1 > r.x0 && r.y1 > r.y0).then_some((i + 1, r))
            })
            .collect()
    }

    /// Works out the boxes of the marked sentence again and draws them.
    fn mark_changed(&self) {
        {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let pages = &s.pages;
            let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref());
            s.tint = mark.map_or_else(Vec::new, |m| reader::tint(m, |n| pages.get(n.wrapping_sub(1))?.as_deref()));
        }
        self.redraw();
        if self.article().is_some() {
            self.page_run(&format!("murmur.mark({})", self.marked_sentence()));
            self.title();
        }
        self.follow_section();
    }

    fn redraw(&self) {
        let overlays = self.state.borrow().overlays.clone();
        for o in overlays {
            o.setNeedsDisplay(true);
        }
    }

    /// A box of a page as displayed, in the PDF view's own coordinates.
    fn on_view(&self, doc: &Document, index: usize, r: Rect) -> Option<NSRect> {
        let page = doc.page(index)?;
        let r = pdf::to_page(pdf::transform(&page), r);
        let r = NSRect::new(NSPoint::new(r.x0, r.y0), NSSize::new(r.x1 - r.x0, r.y1 - r.y0));
        Some(unsafe { self.view.convertRect_fromPage(r, &page) })
    }

    fn draw(&self, overlay: &Overlay, index: usize) {
        let (doc, boxes) = {
            let s = self.state.borrow();
            let Some(doc) = s.doc.clone() else { return };
            (doc, s.tint.iter().filter(|t| t.0 == index).map(|t| t.1).collect::<Vec<_>>())
        };
        if boxes.is_empty() {
            return;
        }
        // One path, so that lines whose boxes overlap are not tinted twice.
        let path = NSBezierPath::bezierPath();
        for r in boxes {
            if let Some(r) = self.on_view(&doc, index, r) {
                path.appendBezierPathWithRect(overlay.convertRect_fromView(r, Some(&self.view)));
            }
        }
        // Multiplied into the page, so it can be solid.
        let palette = if darkpage::dark() { &theme::DARK } else { &theme::LIGHT };
        theme::colour(palette.mark).setFill();
        path.fill();
    }

    /// Scrolls the start of the marked sentence into the upper third, unless it is well in view.
    fn reveal(&self) {
        self.scroll_to_mark(false);
    }

    /// Ends a smooth scroll still on its way, which would otherwise undo a move made now.
    fn halt_scroll(&self) {
        let Some(clip) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()).map(|s| s.contentView()) else { return };
        let here = clip.bounds().origin;
        NSAnimationContext::beginGrouping();
        NSAnimationContext::currentContext().setDuration(0.0);
        let animator: Retained<NSClipView> = unsafe { msg_send![&*clip, animator] };
        animator.setBoundsOrigin(here);
        NSAnimationContext::endGrouping();
    }

    /// As `reveal`; a heading gone to is put near the top wherever it was, and at once.
    fn scroll_to_mark(&self, heading: bool) {
        if self.article().is_some() {
            let n = self.marked_sentence();
            if let Some(a) = &mut self.state.borrow_mut().article {
                a.seen = true;
            }
            return self.page_run(&format!("murmur.reveal({n}, {heading}, {})", self.bar.covers()));
        }
        let (doc, first) = {
            let s = self.state.borrow();
            let mark = s.reader.as_ref().and_then(|r| r.mark.as_ref());
            let first = mark.and_then(|m| {
                let a = m.anchors.first()?;
                let p = s.pages.get(a.page.wrapping_sub(1))?.as_deref()?;
                let bars = reader::bars(p, a.start, a.end, m.kind, &reader::Look::new(p));
                // Sideways scrolling looks at the whole sentence, not only its first line.
                let first = *bars.first()?;
                let left = bars.iter().fold(first, |a, b| Rect { x0: a.x0.min(b.x0), ..a });
                Some((a.page - 1, first, left))
            });
            (s.doc.clone(), first)
        };
        let (Some(doc), Some((index, rect, left))) = (doc, first) else { return };
        let (Some(rect), Some(left), Some(inside)) = (self.on_view(&doc, index, rect), self.on_view(&doc, index, left), unsafe { self.view.documentView() }) else { return };
        let Some(scroll) = inside.enclosingScrollView() else { return };
        let clip = scroll.contentView();
        let r = clip.convertRect_fromView(rect, Some(&self.view));
        let mut to = clip.bounds();
        let flipped = clip.isFlipped();
        let top = if flipped { r.min().y - to.min().y } else { to.max().y - r.max().y };
        // What the bar covers is not somewhere to read.
        let covered = self.bar.covers() / unsafe { self.view.scaleFactor() }.max(0.1);
        let down = if heading { Some(top - (to.size.height * 0.06).max(24.0)) } else { reader::scroll(top, top + r.size.height, to.size.height - covered) };
        let x = clip.convertRect_fromView(left, Some(&self.view)).min().x;
        let aside = x < to.min().x || r.min().x > to.max().x - 20.0;
        if down.is_none() && !aside {
            return;
        }
        let down = down.unwrap_or(0.0);
        to.origin.y += if flipped { down } else { -down };
        if aside {
            to.origin.x = x - 20.0;
        }
        let to = clip.constrainBoundsRect(to).origin;
        if heading || bar::reduce_motion() {
            clip.scrollToPoint(to);
        } else {
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext().setDuration(bar::style::SCROLL);
            let animator: Retained<NSClipView> = unsafe { msg_send![&*clip, animator] };
            animator.setBoundsOrigin(to);
            NSAnimationContext::endGrouping();
        }
        scroll.reflectScrolledClipView(&clip);
    }

    // ---- Playback ----

    fn send(&self, c: Cmd) {
        let _ = self.voice_tx.send(c);
    }

    fn next_seq(&self) -> u64 {
        self.seq.set(self.seq.get() + 1);
        self.seq.get()
    }

    /// Where the mark is.
    fn marked_pos(&self) -> Option<Pos> {
        self.state.borrow().reader.as_ref()?.mark.as_ref().map(|m| m.pos)
    }

    fn expect(&self, change: impl FnOnce(&mut reader::Intent)) {
        let mut i = self.intent.get();
        change(&mut i);
        self.intent.set(i);
    }

    fn seek(&self, at: Pos, play: bool, why: &'static str) {
        let generation = self.state.borrow().generation;
        if play {
            self.asked.set(Some(Instant::now()));
        }
        self.state.borrow_mut().note = None;
        self.expect(|i| i.seek(play));
        self.send(Cmd::Seek { generation, seq: self.next_seq(), at, play, why });
    }

    /// Reads from the mark, or only moves there, and follows along again.
    fn go(&self, play: bool, why: &'static str) {
        self.state.borrow_mut().away = false;
        if let Some(at) = self.marked_pos() {
            self.seek(at, play, why);
        }
        self.reveal();
        self.update_bar();
    }

    /// Takes back a click that is still waiting.
    fn hold_off(&self) {
        unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
        let mut s = self.state.borrow_mut();
        (s.pending, s.going, s.held) = (None, None, None);
    }

    /// A clicked sentence is read after a moment, so that a double click does not blurt.
    fn read_soon(&self, at: Pos) {
        self.hold_off();
        // News of what was being read before is no longer wanted.
        self.next_seq();
        {
            let mut s = self.state.borrow_mut();
            (s.pending, s.away, s.note) = (Some(at), false, None);
        }
        let wait = NSEvent::doubleClickInterval().min(HOLD);
        unsafe { self.target.performSelector_withObject_afterDelay(sel!(begin), None, wait) };
        self.update_bar();
    }

    fn begin(&self) {
        let pending = self.state.borrow_mut().pending.take();
        if let Some(at) = pending {
            self.seek(at, true, "click");
        }
    }

    /// A double click: whatever was going on before its first half goes on.
    fn restore(&self, before: Before) {
        let waiting = {
            let s = self.state.borrow();
            // Not read yet, or on a page not laid out yet.
            s.pending.is_some() || s.reader.as_ref().is_some_and(|r| r.wish.is_some())
        };
        self.hold_off();
        let at = before.mark.as_ref().map(|m| m.pos);
        if let Some(r) = &mut self.state.borrow_mut().reader {
            (r.mark, r.wish) = (before.mark, None);
        }
        if waiting {
            // Nothing was sent yet, so there is only the news held back to ask for again.
            self.intent.set(before.intent);
            self.send(Cmd::Sync { seq: self.next_seq() });
        } else if let Some(at) = at.filter(|_| before.intent.placed) {
            self.seek(at, before.intent.playing, "restore");
        } else {
            self.expect(reader::Intent::stop);
            self.send(Cmd::Stop { seq: self.next_seq() });
        }
        self.mark_changed();
        self.update_bar();
    }

    /// Stops speaking, or going to speak, whatever is on the way, and keeps the place.
    fn halt(&self) {
        self.replay.take();
        let pending = {
            let mut s = self.state.borrow_mut();
            s.wish_plays = false;
            if let Some(g) = &mut s.going {
                g.play = false;
            }
            if let Some(r) = &mut s.restoring {
                r.plays = false;
            }
            s.pending.take()
        };
        if let Some(at) = pending {
            // A clicked sentence still waiting to be read: only gone to.
            unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
            self.seek(at, false, "halted");
        } else if self.intent.get().playing {
            self.expect(reader::Intent::toggle);
            self.send(Cmd::Pause { seq: self.next_seq() });
        }
        self.update_bar();
        self.save();
    }

    /// The headphones went, or the Mac is going to sleep: nothing goes on by itself.
    fn interrupted(&self, why: &str) {
        self.log(&format!("interrupted: {why}"));
        let open = self.state.borrow().reader.is_some() || self.replay.borrow().is_some();
        if open {
            self.halt();
            self.send(Cmd::Lost { seq: self.next_seq() });
        }
    }

    fn devices_changed(&self) {
        let (default, devices) = media::outputs();
        let lost = self.outputs.borrow_mut().lost(default, &devices, Instant::now());
        if lost {
            self.interrupted("the output device went");
        }
    }

    /// Whether it is speaking, or on the way to.
    fn busy(&self, s: &State) -> bool {
        let wished = s.reader.as_ref().is_some_and(|r| media::wished(s.wish_plays, r.wish.is_some(), r.full()));
        self.intent.get().playing || s.pending.is_some() || wished || s.going.as_ref().is_some_and(|g| g.play) || s.restoring.as_ref().is_some_and(|r| r.plays)
    }

    /// What the media keys are decided from.
    fn facts(&self, s: &State) -> media::Facts {
        media::Facts { home: self.at_home.get(), open: s.reader.is_some(), busy: self.busy(s), played: s.played, replaying: self.replay.borrow().is_some() }
    }

    /// A document that was to be read on once opened again is not going to be.
    fn drop_replay(&self) {
        if self.replay.take().is_some() {
            self.sync_media();
        }
    }

    /// Takes the media keys, or gives them back, when what there is to say has changed. A test run
    /// never does: it would take them from whatever music is playing.
    fn sync_media(&self) {
        let now = {
            let mut s = self.state.borrow_mut();
            {
                let st = self.status.borrow();
                s.played = media::played(s.played, st.playing, st.preparing, st.done);
            }
            let facts = self.facts(&s);
            if self.quitting.get() { media::Playback::Off } else { media::playback(facts) }
        };
        let was = self.media.replace(now);
        if was == now {
        } else if self.shot.is_some() {
            self.log(&format!("media: {now:?} (a test run: the system is not told)"));
        } else {
            media::claim(&self.target, was, now);
        }
    }

    /// A media key, a squeeze of an AirPod or a button in Control Center.
    fn media_command(&self, c: media::Command) -> isize {
        let facts = self.facts(&self.state.borrow());
        let act = match media::route(c, facts.there(), facts.on_the_way()) {
            Ok(act) => act,
            Err(answer) => return answer,
        };
        match act {
            media::Act::Toggle => self.toggle(),
            media::Act::Halt => self.halt(),
            media::Act::Step(forward) => self.arrow(forward),
            media::Act::Nothing => {}
        }
        self.sync_media();
        media::SUCCESS
    }

    /// Space, and the play button.
    fn toggle(&self) {
        self.toggle_reading();
        // Some of its ways out change nothing on the bar.
        self.sync_media();
    }

    fn toggle_reading(&self) {
        if self.state.borrow().reader.is_none() {
            return;
        }
        // On the way to a section: whether to read it when there.
        if let Some(g) = &mut self.state.borrow_mut().going {
            g.play = !g.play;
            return;
        }
        {
            // Asked before the saved place is ready: read from it when it is.
            let mut s = self.state.borrow_mut();
            if let Some(r) = &mut s.restoring {
                r.space();
                drop(s);
                return self.kick();
            }
        }
        if self.state.borrow().pending.is_some() {
            unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
            return self.begin();
        }
        {
            let mut s = self.state.borrow_mut();
            s.note = None;
            // A book back from the shelf is left as it was only until it is played: the reading
            // is then to be shown.
            if !self.intent.get().playing {
                s.held = s.held.filter(|h| h.1.is_some());
            }
        }
        if self.intent.get().placed {
            if !self.intent.get().playing {
                self.asked.set(Some(Instant::now()));
            }
            self.expect(reader::Intent::toggle);
            self.send(Cmd::Toggle { seq: self.next_seq() });
            self.update_bar();
        } else if self.marked_pos().is_some() {
            self.go(true, "space");
        } else {
            // Nothing marked: start with the first sentence on screen.
            self.state.borrow_mut().wish_plays = true;
            if self.walk(true) {
                self.go(true, "space");
            }
            self.kick();
        }
    }

    /// Moves the mark a sentence in the window's own book. False if it could not, yet.
    fn walk(&self, forward: bool) -> bool {
        // With nothing marked in an article, the first sentence on screen.
        let first = self.state.borrow().article.as_ref().map(|a| a.first);
        if let Some(first) = first.filter(|_| self.marked_pos().is_none()) {
            let moved = self.state.borrow_mut().reader.as_mut().is_some_and(|r| r.select(first));
            if moved {
                self.mark_changed();
                self.reveal();
            }
            return moved;
        }
        let seen = self.seen();
        let moved = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            let pages = &s.pages;
            s.reader.as_mut().and_then(|r| r.step(forward, &seen, |n| pages.get(n.wrapping_sub(1))?.as_deref()))
        };
        if moved.is_some() {
            self.mark_changed();
        }
        moved.is_some()
    }

    /// Left and Right, and their buttons.
    fn arrow(&self, forward: bool) {
        if self.state.borrow().reader.is_none() {
            return;
        }
        // On the way to a section: stepped from there.
        if let Some(g) = &mut self.state.borrow_mut().going {
            g.steps.push(forward);
            return;
        }
        if self.state.borrow().pending.is_some() {
            unsafe { NSObject::cancelPreviousPerformRequestsWithTarget_selector_object(&self.target, sel!(begin), None) };
            self.begin();
        }
        {
            let mut s = self.state.borrow_mut();
            (s.away, s.note, s.wish_plays, s.held) = (false, None, false, None);
            // Before the saved place is ready: stepped from it when it is.
            if let Some(r) = &mut s.restoring {
                r.arrow(forward);
                drop(s);
                return self.kick();
            }
        }
        if self.intent.get().placed {
            self.send(Cmd::Step { seq: self.next_seq(), forward });
        } else {
            if self.walk(forward) {
                self.go(false, "arrow");
            }
            self.kick();
        }
    }

    /// Esc.
    fn stop(&self) {
        // With the list of sections open, Esc only shuts it.
        if self.glider.close() {
            return self.log("list closed, nothing else");
        }
        self.hold_off();
        self.save();
        self.expect(reader::Intent::stop);
        self.send(Cmd::Stop { seq: self.next_seq() });
        {
            let mut s = self.state.borrow_mut();
            (s.away, s.note, s.need, s.played, s.wish_plays) = (false, None, None, false, false);
            if let Some(r) = &mut s.restoring {
                r.cancel();
            }
            s.reader.as_mut().map(Reader::clear);
        }
        *self.status.borrow_mut() = play::Status::default();
        self.mark_changed();
        self.update_bar();
    }

    fn set_speed(&self, speed: f32) {
        self.speed.set(speed);
        // A test run leaves the user's settings alone.
        if self.shot.is_none() {
            NSUserDefaults::standardUserDefaults().setFloat_forKey(speed, ns_string!("speed"));
        }
        self.send(Cmd::Speed(speed));
        self.update_bar();
    }

    fn set_voice(&self, voice: String) {
        if self.shot.is_none() {
            unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&NSString::from_str(&voice)), ns_string!("voice")) };
        }
        *self.voice.borrow_mut() = voice.clone();
        self.send(Cmd::Voice(voice));
        self.update_bar();
    }

    fn command(&self, c: bar::Command) {
        match c {
            // A press may be coming: the voice is read now, so that it starts at once.
            bar::Command::Over => self.send(Cmd::Warm),
            bar::Command::Back => self.arrow(false),
            bar::Command::Toggle => self.toggle(),
            bar::Command::Next => self.arrow(true),
            bar::Command::Speed(s) => self.set_speed(s),
            bar::Command::Voice(v) => self.set_voice(v),
            bar::Command::Follow => {
                self.state.borrow_mut().away = false;
                self.reveal();
                self.update_bar();
            }
        }
    }

    /// News from the voice thread.
    fn event(&self, e: play::Event) {
        let generation = self.state.borrow().generation;
        match e {
            play::Event::Status(st) => self.heard(st),
            play::Event::Restart { why, at } => self.log(&format!("restart ({why}) p{} at {}", at.page, at.at)),
            play::Event::Beyond { generation: g, forward } if g == generation => {
                self.state.borrow_mut().wish_plays = false;
                if self.walk(forward) {
                    self.go(self.intent.get().playing, "past the list");
                }
                self.kick();
            }
            play::Event::Note { generation: g, text } if g == generation => {
                self.log(&format!("note: {text}"));
                self.state.borrow_mut().note = Some(text);
                self.update_bar();
            }
            _ => {}
        }
    }

    fn heard(&self, st: play::Status) {
        {
            let s = self.state.borrow();
            if st.generation != s.generation || st.seq < self.seq.get() || s.pending.is_some() || s.going.is_some() {
                return;
            }
        }
        self.expect(|i| i.heard(st.at.is_some(), st.playing));
        let was = std::mem::replace(&mut *self.status.borrow_mut(), st.clone());
        if was.preparing && !st.preparing && st.playing {
            let waited = self.asked.take().map_or(0, |t| t.elapsed().as_millis());
            self.log(&format!("sound, {waited} ms after it was asked for"));
        }
        if was.playing != st.playing {
            self.log(if st.playing { "playing" } else if st.done { "done" } else { "paused" });
            if !st.playing {
                self.save();
            }
        }
        if let Some(at) = st.at {
            if was.at != st.at || was.seq != st.seq {
                let changed = {
                    let mut s = self.state.borrow_mut();
                    let r = s.reader.as_mut();
                    r.is_some_and(|r| {
                        let found = r.book.as_ref().filter(|b| b.covers(at.page)).and_then(|b| b.find(at));
                        found.is_some_and(|i| r.mark.as_ref().map(|m| m.pos) != Some(at) && r.select(i))
                    })
                };
                if changed {
                    self.mark_changed();
                }
                if was.at != st.at {
                    self.log_sentence();
                    self.state.borrow_mut().had_mark = true;
                    self.save_moved();
                }
                let held = {
                    let mut s = self.state.borrow_mut();
                    s.held = s.held.filter(|h| h.0 == Some(at));
                    s.held.is_some()
                };
                if !held && !self.state.borrow().away && !self.at_home.get() {
                    self.reveal();
                }
            }
        }
        // Past the last page there is nothing to fetch, only the rest of the book to wait for.
        let need = st.need.filter(|&n| n <= self.state.borrow().pages.len());
        if need.is_some() {
            self.state.borrow_mut().need = need;
            self.kick();
        }
        self.update_bar();
    }

    fn update_bar(&self) {
        let state = {
            let st = self.status.borrow().clone();
            let s = self.state.borrow();
            let r = s.reader.as_ref();
            let book = r.and_then(|r| r.book.as_ref());
            let pos = r.and_then(|r| r.mark.as_ref()).map(|m| m.pos);
            let number = book.zip(pos).and_then(|(b, p)| b.number(b.find(p)?));
            let total = book.filter(|_| r.is_some_and(Reader::full)).map(|b| b.sentences.len());
            let preparing = st.preparing || s.pending.is_some() && !st.playing;
            bar::State {
                shown: !self.at_home.get() && book.is_some_and(|b| !b.sentences.is_empty()),
                playing: st.playing || s.pending.is_some(),
                text: reader::bar_text(preparing, number, total, pos.map(|p| p.page)),
                speed: self.speed.get(),
                voice: self.voice.borrow().clone(),
                note: s.note.clone(),
                away: s.away && pos.is_some(),
            }
        };
        let size = self.window.contentView().map_or(NSSize::ZERO, |v| v.bounds().size);
        let button = if state.shown && state.away { bar::style::LIFT + bar::style::FOLLOW.1 } else { 0.0 };
        self.bar.show(state, size.width);
        self.sync_media();
        // The glider keeps clear of the bar.
        let names = if self.at_home.get() { Rc::default() } else { self.state.borrow().names.clone() };
        let covered = if self.at_home.get() { 0.0 } else { self.bar.covers() };
        self.glider.set_room(glider::Room { width: size.width, height: size.height, bar: covered, button });
        self.glider.set_items(names);
        self.follow_section();
    }

    // ---- Sections ----

    /// The file's own list of contents, shown at page precision until the text is known. Read in
    /// a child, off this thread: some take for ever.
    fn read_outline(&self, path: &Path, doc: &Document, locked: bool) {
        let (cell, generation) = {
            let s = self.state.borrow();
            (s.outline.clone(), s.generation)
        };
        let pages = doc.pages();
        // A child has no password, and reading a locked file's here could hang the window: such a
        // file does without its outline.
        if locked {
            let _ = cell.set(vec![]);
            return;
        }
        let file = path.to_path_buf();
        std::thread::spawn(move || {
            let entries = sections::wanted(pdf::outline_apart(&myself(), &file), pages);
            let _ = cell.set(entries.clone());
            on_main(move || {
                if let Some(u) = ui() {
                    u.outlined(generation, entries);
                }
            });
        });
    }

    fn outlined(&self, generation: u64, entries: Vec<sections::Entry>) {
        {
            let s = self.state.borrow();
            if s.generation != generation || s.sectioned {
                return;
            }
        }
        if entries.is_empty() {
            return;
        }
        self.log(&format!("sections: {} from the outline, by page", entries.len()));
        self.set_sections(sections::by_page(&entries));
        self.update_bar();
    }

    fn set_sections(&self, sections: Vec<Section>) {
        let names = sections.iter().map(|s| glider::Item { title: s.title.clone(), level: s.level }).collect();
        let mut s = self.state.borrow_mut();
        let old = s.sections.clone();
        let now = |i| sections::same(&old, i, &sections);
        if let Some(g) = &mut s.going {
            if let Some(i) = now(g.index) {
                (g.index, g.section, g.entry) = (i, sections[i].clone(), None);
            }
        }
        s.picked = s.picked.and_then(|(i, at)| Some((now(i)?, at)));
        s.held = s.held.and_then(|(at, i)| match i {
            Some(i) => Some((at, Some(now(i)?))),
            None => Some((at, None)),
        });
        (s.sections, s.names) = (Rc::new(sections), Rc::new(names));
    }

    /// The sections of the whole text, which follow the layout they were worked out from.
    fn made(&self, generation: u64, source: sections::Source, made: Vec<Section>) {
        if self.state.borrow().generation != generation {
            return;
        }
        self.log(&format!("sections: {} from {source:?}", made.len()));
        self.set_sections(made);
        {
            let mut s = self.state.borrow_mut();
            s.sectioned = true;
            // The last thing to be worked out from the pages in full.
            s.pages.iter_mut().flatten().filter_map(Arc::get_mut).for_each(Page::shrink);
        }
        self.give_back_soon();
        self.update_bar();
    }

    /// Brings the pages, the ground round them and the highlight to the mode now wanted.
    fn repaint_pages(&self) {
        let night = is_dark(&self.view);
        let ground = theme::colour(theme::pick(night, false).ground);
        // The notice's edge is a layer's, which follows no appearance by itself.
        self.notice.setWantsLayer(true);
        let edge: *const darkpage::CgColour = unsafe { msg_send![&*theme::colour(theme::DARK.edge), CGColor] };
        let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*self.notice, layer] };
        if let Some(layer) = layer {
            let _: () = unsafe { msg_send![&*layer, setBorderColor: edge] };
            let _: () = unsafe { msg_send![&*layer, setBorderWidth: if night { 1.0f64 } else { 0.0 }] };
        }
        unsafe { self.view.setBackgroundColor(&ground) };
        if !darkpage::set_dark(darkpage::wanted(self.dark_pages.get(), night)) {
            return;
        }
        let start = Instant::now();
        self.redraw_pages();
        let overlays = self.state.borrow().overlays.clone();
        for o in overlays {
            blend(&o, darkpage::dark());
            o.setNeedsDisplay(true);
        }
        self.quick_pages(!darkpage::dark());
        self.log(&format!("pages {}", if darkpage::dark() { "dark" } else { "white" }));
        timing("repaint", Some(start));
    }

    /// PDFKit's quick pictures of pages, shown until the tiles come, are drawn by another road than
    /// ours and so are white: dark pages do without them. There is no public way to say so.
    fn quick_pages(&self, on: bool) {
        if self.view.respondsToSelector(sel!(enableBackgroundImages:)) {
            let _: () = unsafe { msg_send![&*self.view, enableBackgroundImages: on] };
        }
    }

    /// PDFKit otherwise looks for text in the picture of every page shown, with Apple's model for
    /// reading documents: about 3 s of work for a page whose text is already in the file. Only
    /// selecting the words of a scanned page is lost. There is no public way to say so.
    fn no_page_analysis(view: &PDFView) {
        if view.respondsToSelector(sel!(setDocumentAnalysisEnabled:)) {
            let _: () = unsafe { msg_send![view, setDocumentAnalysisEnabled: false] };
        }
    }

    /// Draws every page's tiles afresh.
    fn redraw_pages(&self) {
        // PDFKit keeps the tiles it has drawn. Laying the pages out again is what drops them all
        // (switching the page breaks left some behind), with the place and zoom left as they are.
        if self.state.borrow().doc.is_some() {
            unsafe {
                let shown = self.view.displayBox();
                self.view.setDisplayBox(PDFDisplayBox::MediaBox);
                self.view.setDisplayBox(shown);
            }
        }
        // PDFKit's own layers of notes are made or taken away only when told the notes changed.
        let doc = self.state.borrow().doc.clone();
        if let Some(doc) = doc {
            for page in (0..doc.pages()).filter_map(|i| doc.page(i)) {
                unsafe {
                    page.setDisplaysAnnotations(false);
                    page.setDisplaysAnnotations(true);
                    self.view.annotationsChangedOnPage(&page);
                }
            }
        }
    }

    /// Dark pages have their notes in the tiles, so a form's new value shows only once they are
    /// drawn again: once, on the next turn of the run loop, however many notices ask.
    fn form_changed(&self, filled: bool) {
        if filled {
            self.state.borrow_mut().held_only_here = true;
        }
        thread_local!(static ASKED: Cell<bool> = const { Cell::new(false) });
        if darkpage::dark() && !ASKED.replace(true) {
            on_main(|| {
                ASKED.set(false);
                if let Some(u) = ui() {
                    // A field being typed into is left alone until it is done with: drawing the
                    // pages again would end the editing.
                    if !light_editor(&u.view) && darkpage::dark() {
                        u.redraw_pages();
                        u.log("pages redrawn for a form");
                    }
                }
            });
        }
    }

    fn toggle_dark_pages(&self) {
        let on = !self.dark_pages.get();
        self.dark_pages.set(on);
        // A test run leaves the user's settings alone.
        if self.shot.is_none() {
            NSUserDefaults::standardUserDefaults().setBool_forKey(on, ns_string!("darkPages"));
        }
        self.repaint_pages();
    }

    fn set_appearance(&self, which: usize) {
        self.appearance.set(which);
        if self.shot.is_none() {
            if let Some(name) = APPEARANCES.get(which) {
                unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&NSString::from_str(name)), ns_string!("appearance")) };
            }
        }
        NSApplication::sharedApplication(self.window.mtm()).setAppearance(appearance(which).as_deref());
        self.repaint_pages();
    }

    fn has_sections(&self) -> bool {
        !self.state.borrow().sections.is_empty()
    }

    fn clicks_on(&self) -> bool {
        let saved = NSUserDefaults::standardUserDefaults().objectForKey(ns_string!("sectionClicks"));
        // On unless switched off.
        saved.is_none() || NSUserDefaults::standardUserDefaults().boolForKey(ns_string!("sectionClicks"))
    }

    fn toggle_clicks(&self) {
        // A test run leaves the user's settings alone.
        thread_local!(static TEST: Cell<bool> = const { Cell::new(true) });
        let on = if self.shot.is_some() {
            TEST.with(|t| {
                t.set(!t.get());
                t.get()
            })
        } else {
            let on = !self.clicks_on();
            NSUserDefaults::standardUserDefaults().setBool_forKey(on, ns_string!("sectionClicks"));
            on
        };
        self.glider.set_sound(on);
    }

    /// The section being read, if the mark is on screen; otherwise the one at the top of what is.
    fn current_section(&self) -> Option<usize> {
        let (doc, first, sections) = {
            let s = self.state.borrow();
            (s.doc.clone(), s.article.as_ref().map(|a| a.first), s.sections.clone())
        };
        {
            let s = self.state.borrow();
            if let Some(i) = s.going.as_ref().map(|g| g.index).or(s.held.and_then(|h| h.1)) {
                return Some(i);
            }
        }
        let marked = self.mark_in_view().filter(|&(top, bottom, height)| bottom > 0.0 && top < height).and_then(|_| self.marked_pos());
        let at = marked.or_else(|| {
            let seen = self.seen();
            let s = self.state.borrow();
            let pages = &s.pages;
            let book = s.reader.as_ref()?.book.as_ref()?;
            book.pos(match first {
                Some(first) => first,
                None => book.first_visible(&seen, |n| pages.get(n.wrapping_sub(1))?.as_deref())?,
            })
        });
        // No text on screen, or none laid out yet.
        let at = at.unwrap_or_else(|| Pos { page: doc.as_ref().map_or(1, |d| self.current(d) + 1), at: 0 });
        match self.state.borrow().picked {
            Some((i, p)) if p == at => Some(i),
            _ => sections::holding(&sections, at),
        }
    }

    fn section_now(&self) {
        if self.at_home.get() || !self.has_sections() {
            return;
        }
        self.sectioned_at.set(Some(Instant::now()));
        let current = self.current_section();
        self.glider.set_current(current);
        if self.article().is_some() {
            self.page_run(&format!("murmur.here({})", current.map_or(-1, |i| i as isize)));
        }
    }

    /// Now, or in a moment if it was worked out just now, so that scrolling stays smooth.
    fn follow_section(&self) {
        let since = self.sectioned_at.get().map_or(SECTION, |t| t.elapsed());
        if since >= SECTION {
            self.section_now();
        } else if !self.section_due.replace(true) {
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(sectionSoon), None, (SECTION - since).as_secs_f64()) };
        }
    }

    /// Option with Up or Down.
    fn section_step(&self, forward: bool) {
        if self.at_home.get() || !self.has_sections() {
            return;
        }
        let count = self.state.borrow().sections.len();
        let to = match self.current_section() {
            Some(i) if forward => Some(i + 1).filter(|&i| i < count),
            Some(i) => i.checked_sub(1),
            None => forward.then_some(0),
        };
        if let Some(to) = to {
            self.glider.click();
            self.before_jump(true);
            self.jump(to);
        }
    }

    /// Goes to a section. Reading carries on from its heading; paused, it stays paused there.
    fn jump(&self, i: usize) {
        if self.at_home.get() {
            return;
        }
        let (section, entry, play) = {
            let s = self.state.borrow();
            let Some(section) = s.sections.get(i).cloned() else { return };
            let play = self.intent.get().playing || s.pending.is_some() || s.going.as_ref().is_some_and(|g| g.play) || s.restoring.as_ref().is_some_and(|r| r.plays);
            // Before the layout is whole the sections are the outline's, in its order.
            (section, (!s.sectioned).then_some(i), play)
        };
        self.glider.close();
        // The mark may be cleared on the way, and there may be nothing to read there.
        self.save();
        self.hold_off();
        {
            let mut s = self.state.borrow_mut();
            (s.away, s.note, s.wish_plays, s.scrolled, s.restoring, s.picked) = (false, None, false, true, None, None);
            s.clicks.forget();
            if let Some(r) = &mut s.reader {
                r.wish = None;
            }
        }
        self.arrive(Going { index: i, want: section.at.page, section, entry, play, steps: vec![] }, true);
        self.section_now();
        self.update_bar();
    }

    /// Marks the heading, brings it near the top and reads or waits; or waits for its page.
    fn arrive(&self, mut going: Going, asked: bool) {
        self.halt_scroll();
        let (landing, doc) = {
            let s = self.state.borrow();
            let at = going.section.at;
            let landing = match s.reader.as_ref().and_then(|r| Some((r, r.book.as_ref()?))) {
                Some((r, book)) if r.ready(at.page) => {
                    // At the top of its page until now: found by name.
                    let exact = going.entry.and_then(|k| sections::place_one(s.outline.get()?, k, &book.sentences, s.pages.get(at.page.wrapping_sub(1))?.as_deref()));
                    sections::landing(exact.unwrap_or(at), s.pages.len(), |n| r.ready(n), |p| book.find(p), |i| book.pos(i).map_or(0, |p| p.page))
                }
                _ => sections::Landing::Wait(at.page),
            };
            (landing, s.doc.clone())
        };
        let Going { index, ref section, play, .. } = going;
        let show = || {
            if let Some(page) = doc.as_ref().and_then(|d| d.page(section.at.page - 1)) {
                unsafe { self.view.goToPage(&page) };
            }
        };
        match landing {
            sections::Landing::Wait(page) => {
                // The page at once; the mark and the voice when the text is known.
                if self.intent.get().playing {
                    self.expect(reader::Intent::toggle);
                    self.send(Cmd::Toggle { seq: self.next_seq() });
                }
                self.log(&format!("going to {:?} on page {}, waiting for page {page}", section.title, section.at.page));
                if asked {
                    show();
                }
                going.want = page;
                {
                    let mut s = self.state.borrow_mut();
                    s.reader.as_mut().map(Reader::clear);
                    s.going = Some(going);
                }
                self.mark_changed();
                self.kick();
            }
            sections::Landing::At(i) => {
                let at = {
                    let mut s = self.state.borrow_mut();
                    let s = &mut *s;
                    let at = s.reader.as_mut().and_then(|r| r.select(i).then(|| r.mark.as_ref().map(|m| m.pos))?);
                    let Some(at) = at else { return };
                    (s.had_mark, s.picked) = (true, Some((index, at)));
                    // Further on than its page: that page stays on show.
                    s.held = (at.page > section.at.page).then_some((Some(at), Some(index)));
                    at
                };
                self.mark_changed();
                if at.page > section.at.page {
                    show();
                } else {
                    self.scroll_to_mark(true);
                }
                self.seek(at, play, "section");
                for &forward in &going.steps {
                    self.send(Cmd::Step { seq: self.next_seq(), forward });
                }
                self.log(&format!("jumped to {:?}, p{} at {}, {}", section.title, at.page, at.at, if play { "reading on" } else { "paused" }));
                self.log_sentence();
                self.save_moved();
            }
            sections::Landing::Nowhere => {
                // Voice, mark and view agree: there is nothing to read from here.
                self.expect(reader::Intent::stop);
                self.send(Cmd::Stop { seq: self.next_seq() });
                *self.status.borrow_mut() = play::Status::default();
                {
                    let mut s = self.state.borrow_mut();
                    s.reader.as_mut().map(Reader::clear);
                    s.held = Some((None, Some(index)));
                }
                show();
                self.mark_changed();
                self.log(&format!("jumped to {:?}: nothing to read from page {} on, stopped", section.title, section.at.page));
            }
        }
    }

    /// Top and bottom of the first line of the mark below the top of the view, and its height.
    fn mark_in_view(&self) -> Option<(f64, f64, f64)> {
        if let Some(a) = &self.state.borrow().article {
            // Its page says only whether it is, which is all that is asked of these numbers.
            return Some(if a.seen { (1.0, 2.0, 10.0) } else { (-2.0, -1.0, 10.0) });
        }
        let (doc, tint) = {
            let s = self.state.borrow();
            (s.doc.clone()?, s.tint.first().copied()?)
        };
        let r = self.on_view(&doc, tint.0, tint.1)?;
        let bounds = self.view.bounds();
        let top = if self.view.isFlipped() { r.min().y - bounds.min().y } else { bounds.max().y - r.max().y };
        Some((top, top + r.size.height, bounds.size.height))
    }

    fn user_scrolled(&self) {
        if self.at_home.get() {
            return;
        }
        {
            let mut s = self.state.borrow_mut();
            (s.scrolled, s.held) = (true, None);
            if let Some(away) = &mut s.back_away {
                *away = true;
            }
        }
        self.follow_section();
        let Some((top, bottom, height)) = self.mark_in_view() else { return };
        let away = self.state.borrow().away;
        if !away && !reader::still_following(true, top, bottom, height) {
            self.state.borrow_mut().away = true;
            self.log("following stopped");
            self.update_bar();
        }
    }

    /// Whether a playback key would be meant for us: not while something else is being typed into.
    fn keys_are_ours(&self) -> bool {
        let app = NSApplication::sharedApplication(self.window.mtm());
        let typing = self.window.firstResponder().is_some_and(|r| r.isKindOfClass(objc2::class!(NSText)));
        !self.at_home.get() && { let s = self.state.borrow(); s.doc.is_some() || s.article.is_some() } && app.modalWindow().is_none() && self.window.attachedSheet().is_none() && !typing
            && (self.shot.is_some() || self.window.isKeyWindow())
    }

    /// Space, Left, Right, [, ] and Esc. True if the key was one of them and has been dealt with.
    fn key(&self, event: &NSEvent) -> bool {
        let held = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
        // Option with Up or Down, before those keys are taken for scrolling.
        let option = event.modifierFlags() & held == NSEventModifierFlags::Option;
        if option && matches!(event.keyCode(), 125 | 126) && self.keys_are_ours() {
            self.section_step(event.keyCode() == 125);
            return true;
        }
        if event.modifierFlags().intersects(held) || !self.keys_are_ours() {
            return false;
        }
        let typed = event.charactersIgnoringModifiers().map(|s| s.to_string()).unwrap_or_default();
        match (event.keyCode(), typed.as_str()) {
            // Holding Space down does not flutter.
            (49, _) => {
                if !event.isARepeat() {
                    self.toggle();
                }
            }
            (123, _) => self.arrow(false),
            (124, _) => self.arrow(true),
            (53, _) => self.stop(),
            (_, "[") => self.set_speed(reader::preset(self.speed.get(), false)),
            (_, "]") => self.set_speed(reader::preset(self.speed.get(), true)),
            _ => return false,
        }
        true
    }

    /// The page and place under a point of the window, and whether a link is there.
    fn place(&self, at: NSPoint) -> Option<(usize, f64, f64, bool)> {
        let doc = self.state.borrow().doc.clone()?;
        // Only the pages themselves: not the scroll bars or anything on top.
        let inside = unsafe { self.view.documentView() }?;
        let content = self.window.contentView()?;
        let hit = content.hitTest(unsafe { content.superview() }.map_or(at, |s| s.convertPoint_fromView(at, None)))?;
        if !hit.isDescendantOf(&inside) {
            return None;
        }
        let point = self.view.convertPoint_fromView(at, None);
        let link = unsafe { self.view.areaOfInterestForPoint(point) }.contains(PDFAreaOfInterest::LinkArea);
        let page = unsafe { self.view.pageForPoint_nearest(point, false) }?;
        let p = unsafe { self.view.convertPoint_toPage(point, &page) };
        let shown = pdf::to_shown(pdf::transform(&page), Rect { x0: p.x, y0: p.y, x1: p.x, y1: p.y });
        Some((unsafe { doc.raw().indexForPage(&page) } + 1, shown.x0, shown.y0, link))
    }

    fn over_glider(&self, event: &NSEvent) -> bool {
        let at = event.locationInWindow();
        let hit = self.window.contentView().and_then(|c| c.hitTest(unsafe { c.superview() }.map_or(at, |s| s.convertPoint_fromView(at, None))));
        hit.is_some_and(|h| self.glider.holds(&h))
    }

    /// The second half of a double click on the list lands on the page, which the list has just
    /// left: it is not for the page. True for that press, and its drag and release.
    fn swallow(&self, event: &NSEvent) -> bool {
        let kind = event.r#type();
        if kind != NSEventType::LeftMouseDown {
            let mut s = self.state.borrow_mut();
            let was = s.swallowed;
            if kind == NSEventType::LeftMouseUp {
                s.swallowed = false;
            }
            return was;
        }
        let on = self.over_glider(event);
        let mut s = self.state.borrow_mut();
        s.swallowed = !on && s.on_glider && event.clickCount() > 1;
        s.on_glider = on || s.swallowed;
        if s.swallowed {
            s.clicks.forget();
        }
        s.swallowed
    }

    fn down(&self, event: &NSEvent) {
        let held = NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
        let count = event.clickCount();
        let at = event.locationInWindow();
        let app = NSApplication::sharedApplication(self.window.mtm());
        // A `shot` window is never in front.
        let forward = self.shot.is_none() && reader::only_activates(self.window.isKeyWindow(), app.isActive(), event.timestamp() - self.keyed.get());
        let plain = !forward && !event.modifierFlags().intersects(held);
        // An article's page says itself what was clicked.
        if let Some(web) = self.article() {
            let hit = self.window.contentView().and_then(|c| c.hitTest(unsafe { c.superview() }.map_or(at, |s| s.convertPoint_fromView(at, None))));
            if hit.is_some_and(|h| h.isDescendantOf(web.view())) {
                return;
            }
        }
        // Asked now: PDFKit may have followed the link by the time the button comes up.
        let before = self.view_at();
        let Some(link) = self.place(at).map(|p| p.3) else {
            // On the bar, the glider or a scroll bar: nothing to do with the page.
            let mut s = self.state.borrow_mut();
            s.down = None;
            s.clicks.forget();
            return;
        };
        if std::env::var_os("MURMUR_READER_PRESSES").is_some() {
            eprintln!("press: count {count}, time {}, number {}", event.timestamp(), event.eventNumber());
        }
        let selected = self.selection();
        let press = {
            let mut s = self.state.borrow_mut();
            let press = s.clicks.press(count, event.timestamp());
            // Handed round again, perhaps in the middle of the real one: leave that one be.
            if matches!(press, reader::Press::Again) {
                return;
            }
            s.down = (plain && matches!(press, reader::Press::First)).then_some((at, count, link, selected));
            press
        };
        if link {
            *self.before_link.borrow_mut() = self.open_id().zip(before);
        }
        if let reader::Press::Later(Some(before)) = press {
            self.restore(before);
        }
    }

    /// A click is a press and release in one place; anything else was PDFKit's business.
    fn up(&self, at: NSPoint) {
        let down = self.state.borrow_mut().down.take();
        let Some((from, count, link, selected)) = down else { return };
        if count != 1 || (at.x - from.x).hypot(at.y - from.y) > STILL {
            return;
        }
        if link {
            // Following a link is going to look at something else. PDFKit may still be on its way.
            self.user_scrolled();
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(linked), None, 0.2) };
            return;
        }
        // Text selected by this press is being selected, not asked for. What was selected before
        // it is only left over, and would swallow every click after a double click.
        let now = self.selection();
        if now.is_some() {
            if now != selected {
                return;
            }
            unsafe { self.view.clearSelection() };
        }
        let Some((page, x, y, _)) = self.place(at) else { return };
        let intent = self.intent.get();
        let clicked = {
            let mut s = self.state.borrow_mut();
            let s = &mut *s;
            // Before this click: a sentence still waiting to be read counts as being read.
            let waiting = s.pending.is_some();
            let Some(r) = &mut s.reader else { return };
            let before = Before { mark: r.mark.clone(), intent: if waiting { reader::Intent { placed: true, playing: true } } else { intent } };
            let data = s.pages.get(page - 1).and_then(Option::as_deref);
            let hit = r.click(page, data, x, y);
            (s.wish_plays, s.going, s.held) = (true, None, None);
            if hit.is_some() {
                s.restoring = None;
            }
            if hit.is_some() || r.wish.is_some() {
                s.clicks.changed(before);
            }
            hit.and(r.mark.as_ref()).map(|m| m.pos)
        };
        self.mark_changed();
        if let Some(at) = clicked {
            self.read_soon(at);
        }
        self.kick();
    }

    // ---- The hidden `shot` command ----

    /// The sentences starting on a page, in reading order.
    fn starting_on(&self, page: usize) -> Vec<usize> {
        let s = self.state.borrow();
        let Some(book) = s.reader.as_ref().and_then(|r| r.book.as_ref()) else { return vec![] };
        (0..book.sentences.len()).filter(|&i| book.pos(i).is_some_and(|p| p.page == page)).collect()
    }

    fn marked(&self) -> Option<usize> {
        let s = self.state.borrow();
        let r = s.reader.as_ref()?;
        r.book.as_ref()?.find(r.mark.as_ref()?.pos)
    }

    fn select(&self, i: usize) {
        self.state.borrow_mut().reader.as_mut().map(|r| r.select(i));
        self.mark_changed();
        self.reveal();
    }

    /// Puts a press, a drag if the pointer moves, and a release in the app's queue and lets them
    /// be handled, as the mouse's would be.
    fn press(&self, at: NSPoint, to: NSPoint, count: isize) {
        let app = NSApplication::sharedApplication(self.window.mtm());
        let mut kinds = vec![(NSEventType::LeftMouseDown, at)];
        if at != to {
            let part = |k: f64| NSPoint::new(at.x + (to.x - at.x) * k / 8.0, at.y + (to.y - at.y) * k / 8.0);
            kinds.extend((1..=8).map(|k| (NSEventType::LeftMouseDragged, part(k.into()))));
        }
        kinds.push((NSEventType::LeftMouseUp, to));
        for (kind, at) in kinds {
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                at,
                NSEventModifierFlags::empty(),
                NSProcessInfo::processInfo().systemUptime(),
                self.window.windowNumber(),
                None,
                0,
                count,
                1.0,
            );
            if let Some(e) = e {
                app.postEvent_atStart(&e, false);
            }
        }
        loop {
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.2);
            let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&soon), unsafe { NSDefaultRunLoopMode }, true) else { break };
            app.sendEvent(&e);
        }
    }

    /// The middle of the first line of the marked sentence, in the window.
    fn middle(&self) -> Option<NSPoint> {
        let &(index, r) = self.state.borrow().tint.first()?;
        let doc = self.state.borrow().doc.clone()?;
        let v = self.on_view(&doc, index, r)?;
        Some(self.view.convertPoint_toView(NSPoint::new(v.mid().x, v.mid().y), None))
    }

    fn selection(&self) -> Option<String> {
        let text = unsafe { self.view.currentSelection() }.and_then(|s| unsafe { s.string() });
        text.filter(|s| s.length() > 0).map(|s| s.to_string())
    }

    fn selected(&self) -> usize {
        unsafe { self.view.currentSelection() }.and_then(|s| unsafe { s.string() }).map_or(0, |s| s.length())
    }

    /// Clicks the middle of the first line of a sentence, and reports what was hit; then does the
    /// things that must leave the mark alone.
    fn click_on(&self, i: usize) {
        self.select(i + 1);
        let other = self.middle();
        self.select(i);
        let want = self.marked();
        let (Some(at), Some(other)) = (self.middle(), other) else { return println!("click: sentence has no box") };
        self.state.borrow_mut().reader.as_mut().map(Reader::clear);
        self.mark_changed();
        self.press(at, at, 1);
        println!("click at window ({:.0}, {:.0}): wanted {want:?}, got {:?}", at.x, at.y, self.marked());
        self.press(at, NSPoint::new(at.x + 80.0, at.y), 1);
        println!("after a drag: {:?}, {} characters selected", self.marked(), self.selected());
        unsafe { self.view.clearSelection() };
        self.press(other, other, 1);
        let first = self.marked();
        self.press(other, other, 2);
        println!("double click elsewhere: {first:?} after one, {:?} after two, {} characters selected", self.marked(), self.selected());
        unsafe { self.view.clearSelection() };
        let margin = self.view.convertPoint_toView(NSPoint::new(3.0, self.view.bounds().mid().y), None);
        self.press(margin, margin, 1);
        println!("after a click at the left edge: {:?}", self.marked());
    }

    /// A line of a `play` run's log, with the time since it began.
    fn log(&self, what: &str) {
        if let Some(t) = self.ran.get() {
            println!("{:8.3} {what}", t.elapsed().as_secs_f64());
        }
    }

    fn log_sentence(&self) {
        if self.ran.get().is_none() {
            return;
        }
        let line = {
            let s = self.state.borrow();
            let r = s.reader.as_ref();
            let book = r.and_then(|r| r.book.as_ref());
            r.and_then(|r| r.mark.as_ref()).zip(book).and_then(|(m, b)| {
                let i = b.find(m.pos)?;
                let t: String = b.sentences[i].show.chars().take(60).collect();
                let seen = self.mark_in_view().map_or(0.0, |v| v.0);
                Some(format!("sentence p{} at {} #{i}{} {:?}, {} boxes, was {seen:.0} from top: {t}", m.pos.page, m.pos.at, if r.is_some_and(Reader::full) { "" } else { " (partial)" }, m.kind, s.tint.len()))
            })
        };
        if let Some(l) = line {
            self.log(&l);
        }
    }

    fn key_press(&self, k: char) {
        let (code, typed) = match k {
            // For the home page: Tab, Down and Return.
            't' => (48, "\t"),
            'd' => (125, ""),
            'n' => (36, "\r"),
            'l' => (123, ""),
            'r' => (124, ""),
            's' => (49, " "),
            '[' => (33, "["),
            ']' => (30, "]"),
            _ => (53, ""),
        };
        self.send_key(code, typed, NSEventModifierFlags::empty());
    }

    fn send_key(&self, code: u16, typed: &str, held: NSEventModifierFlags) {
        let typed = NSString::from_str(typed);
        let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::ZERO,
            held,
            0.0,
            self.window.windowNumber(),
            None,
            &typed,
            &typed,
            false,
            code,
        );
        if let Some(e) = e {
            self.window.sendEvent(&e);
        }
    }

    /// For test runs: the first page from `number` on with a link inside the document.
    fn press_link(&self, number: usize) {
        let Some(doc) = self.state.borrow().doc.clone() else { return };
        let found = (number.saturating_sub(1)..doc.pages()).filter_map(|i| doc.page(i)).find_map(|page| {
            let link = unsafe { page.annotations() }.iter().find(|a| {
                let to: Option<Retained<PDFDestination>> = unsafe { msg_send![&**a, destination] };
                to.is_some() || unsafe { a.action() }.is_some_and(|a| a.downcast_ref::<PDFActionGoTo>().is_some())
            })?;
            Some((page, unsafe { link.bounds() }, unsafe { link.action() }?))
        });
        let Some((page, r, action)) = found else { return self.log("no link in the document") };
        unsafe { self.view.goToRect_onPage(r, &page) };
        self.view.layoutSubtreeIfNeeded();
        let at = self.view.convertPoint_toView(unsafe { self.view.convertPoint_fromPage(NSPoint::new(r.mid().x, r.mid().y), &page) }, None);
        self.log(&format!("link on page {} at {:.0},{:.0}: {:?}", unsafe { doc.raw().indexForPage(&page) } + 1, at.x, at.y, self.place(at).map(|p| (p.0, p.3))));
        let was = self.view_at();
        self.press(at, at, 1);
        // PDFKit does not follow a link pressed in a window that is behind everything: it is told
        // to, and the rest is as after a press.
        if self.view_at() == was {
            *self.before_link.borrow_mut() = self.open_id().zip(was);
            unsafe { self.view.performAction(&action) };
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(linked), None, 0.2) };
        }
    }

    /// Starts a `play` run at the sentence asked for.
    fn run_play(&self, shot: &Shot, play: &Play) {
        let doc = self.state.borrow().doc.clone();
        self.ran.set(Some(Instant::now()));
        let later = |play: &Play| {
            for &(when, _) in &play.actions {
                unsafe { self.target.performSelector_withObject_afterDelay(sel!(act), None, when) };
            }
            unsafe { self.target.performSelector_withObject_afterDelay(sel!(snap), None, play.seconds) };
        };
        if play.resume {
            self.log(&format!("resume, pid {}", std::process::id()));
            self.log_sentence();
            return later(play);
        }
        if let Some(page) = doc.as_ref().and_then(|d| d.page(shot.page - 1)) {
            unsafe { self.view.goToPage(&page) };
        }
        // An article is all one page.
        let number = if doc.is_some() { shot.page } else { 1 };
        let on = self.starting_on(number);
        let k = shot.sentence.unwrap_or(1);
        let at = if k < 0 { on.len() as isize + k } else { k - 1 };
        let Some(&i) = usize::try_from(at).ok().and_then(|a| on.get(a)) else {
            eprintln!("page {} has {} sentences", shot.page, on.len());
            std::process::exit(1);
        };
        self.state.borrow_mut().reader.as_mut().map(|r| r.select(i));
        self.mark_changed();
        self.log(&format!("play from page {} sentence {k}, pid {}", shot.page, std::process::id()));
        self.go(true, "play run");
        later(play);
    }

    /// Presses on sentence `n` of an article, where the page says it is.
    fn press_sentence(&self, n: usize, what: char) {
        let Some(web) = self.article() else { return };
        let from = web.view().retain();
        web.run(&format!("String([].concat(murmur.point({n}), murmur.point({n} + 1)))"), Some(Box::new(move |t| {
            let Some(u) = ui() else { return };
            let v: Vec<f64> = t.split(',').filter_map(|x| x.parse().ok()).collect();
            if v.len() < 2 {
                return u.log(&format!("sentence {n} has no place: {t}"));
            }
            let at = from.convertPoint_toView(NSPoint::new(v[0], v[1]), None);
            let to = match v.get(2..4) {
                Some(&[x, y]) if what == 'g' => from.convertPoint_toView(NSPoint::new(x + 60.0, y), None),
                _ => at,
            };
            u.press(at, to, 1);
            if what == 'A' {
                u.press(at, at, 2);
            }
            u.log(&format!("pressed sentence {n} ({what})"));
        })));
    }

    /// The next thing a `play` run was asked to do.
    fn act(&self) {
        thread_local!(static DONE: Cell<usize> = const { Cell::new(0) });
        let Some(shot) = &self.shot else { return };
        let Some(play) = &shot.play else { return };
        let n = DONE.with(|d| d.replace(d.get() + 1));
        let mut actions = play.actions.clone();
        actions.sort_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, step)) = actions.get(n) else { return };
        self.log(&format!("do {step}"));
        let mut rest = step.chars();
        let Some(what) = rest.next() else { return };
        let arg = rest.as_str();
        let part = || arg.parse::<f64>().unwrap_or(0.0);
        // Something else on the Mac may have put the window away, and it then takes no presses.
        if !self.window.isVisible() {
            self.front();
        }
        match what {
            'p' => {
                let out = shot.out.with_extension(format!("{n}.png"));
                // The window server's if it will give one, else what the views draw.
                let taken = window_picture(self.window.windowNumber(), &out);
                println!("picture {}: {}", out.display(), taken || self.drawn_picture(&out).is_some());
            }
            'u' => self.wheel(),
            // A form's first field given a value, as if typed, and the click on it reported. No
            // real click reaches a widget while the test window is not the key one.
            '!' => {
                let page = unsafe { self.view.currentPage() };
                let field = page.and_then(|p| unsafe { p.annotations() }.iter().find(|a| unsafe { a.r#type() }.is_some_and(|t| t.to_string() == "Widget")));
                if let Some(field) = field {
                    unsafe {
                        let _: () = msg_send![&*field, setWidgetStringValue: &*NSString::from_str(arg)];
                        NSNotificationCenter::defaultCenter().postNotificationName_object(PDFViewAnnotationHitNotification, Some(&self.view));
                    }
                }
            }
            'b' => self.command(bar::Command::Follow),
            // The pointer comes onto the play button.
            '^' => self.command(bar::Command::Over),
            // A double click in the blank left margin.
            'm' => {
                let at = self.view.convertPoint_toView(NSPoint::new(40.0, self.view.bounds().mid().y), None);
                self.press(at, at, 1);
                self.press(at, at, 2);
            }
            // Click the next sentence and press Right before the click has been acted on.
            'q' => {
                let Some(now) = self.marked() else { return };
                let keep = self.state.borrow().reader.as_ref().and_then(|r| r.mark.clone());
                self.state.borrow_mut().reader.as_mut().map(|r| r.select(now + 2));
                self.mark_changed();
                let at = self.middle();
                self.state.borrow_mut().reader.as_mut().map(|r| r.mark = keep);
                self.mark_changed();
                if let Some(at) = at {
                    self.press(at, at, 1);
                    self.key_press('r');
                }
            }
            // Look at a page far away, as scrolling there would.
            'f' => {
                let doc = self.state.borrow().doc.clone();
                if let Some(page) = doc.and_then(|d| d.page(299)) {
                    unsafe { self.view.goToPage(&page) };
                }
                self.user_scrolled();
                self.kick();
            }
            'c' | 'd' => {
                let Some(now) = self.marked() else { return };
                // Where the next sentence's first line is, without leaving the mark there.
                let keep = self.state.borrow().reader.as_ref().and_then(|r| r.mark.clone());
                self.state.borrow_mut().reader.as_mut().map(|r| r.select(now + 2));
                self.mark_changed();
                let at = self.middle();
                self.state.borrow_mut().reader.as_mut().map(|r| r.mark = keep);
                self.mark_changed();
                if let Some(at) = at {
                    let before = self.selected();
                    self.press(at, at, 1);
                    if what == 'd' {
                        self.press(at, at, 2);
                    }
                    self.log(&format!("characters selected: {before} before, {} after", self.selected()));
                }
            }
            'H' | 'G' => {
                self.glider.hover(part());
                // Time for the list to open.
                self.log(&self.glider.describe());
            }
            'W' => {
                let notches = arg.parse::<i32>().unwrap_or(0);
                for _ in 0..notches.unsigned_abs() {
                    // Line units, as a mouse wheel sends; down the names is down the page.
                    if let Some(e) = wheel_event(1, -notches.signum()) {
                        self.glider.scroll(&e);
                    }
                }
                self.log(&self.glider.describe());
            }
            'R' => {
                if let Some(at) = self.glider.tick_point(part()) {
                    self.press(at, at, 1);
                }
                self.log(&self.glider.describe());
            }
            'V' => {
                let (a, b) = arg.split_once('-').unwrap_or((arg, arg));
                let points = self.glider.tick_point(a.parse().unwrap_or(0.0)).zip(self.glider.tick_point(b.parse().unwrap_or(0.0)));
                if let Some((a, b)) = points {
                    self.press(a, b, 1);
                }
                self.log(&self.glider.describe());
            }
            'C' => {
                if let Some(at) = self.glider.row_point(part()) {
                    self.press(at, at, 1);
                } else {
                    self.log("no list to click");
                }
                self.log(&self.glider.describe());
            }
            'U' => self.send_key(126, "\u{F700}", NSEventModifierFlags::Option),
            'D' => self.send_key(125, "\u{F701}", NSEventModifierFlags::Option),
            'B' => {
                if let Some(at) = self.glider.row_point(part()) {
                    let was = self.marked();
                    self.press(at, at, 1);
                    let first = self.marked();
                    self.press(at, at, 2);
                    self.log(&format!("double click: {was:?} before, {first:?} after one, {:?} after two, {} characters selected", self.marked(), self.selected()));
                } else {
                    self.log("no list to click");
                }
            }
            'S' => {
                let (phase, momentum) = match arg {
                    "b" => (1, 0),
                    "c" => (2, 0),
                    "e" => (4, 0),
                    _ => (0, 2),
                };
                if let Some(e) = trackpad_event(-60, 0, phase, momentum, None) {
                    self.glider.scroll(&e);
                }
                let top = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()).map_or(0.0, |s| s.contentView().bounds().origin.y);
                self.log(&format!("page view at {top:.0}; {}", self.glider.describe()));
            }
            'F' => self.set_full(!self.full.get()),
            'L' => self.glider.leave(),
            'T' => self.toggle_clicks(),
            'Y' => self.toggle_dark_pages(),
            'E' => self.set_appearance(if is_dark(&self.view) { 1 } else { 2 }),
            'I' => self.log(&self.glider.describe()),
            '%' => match arg {
                "lost" => self.interrupted("the output device went"),
                "sleep" => self.interrupted("sleep"),
                _ => {
                    use media::Command::*;
                    let c = match arg {
                        "play" => Play,
                        "pause" | "stop" => Pause,
                        "next" => Next,
                        "prev" => Previous,
                        _ => Toggle,
                    };
                    let answer = self.media_command(c);
                    let now = self.media.get();
                    self.log(&format!("media command {arg}: {answer}; {now:?}, playing {}", self.intent.get().playing));
                }
            },
            'Z' => {
                if let Some((w, h)) = arg.split_once('x') {
                    self.window.setContentSize(NSSize::new(w.parse().unwrap_or(900.0), h.parse().unwrap_or(1000.0)));
                }
                self.log(&self.glider.describe());
            }
            'o' => {
                // On its own line, so that the borrow has ended before `open` needs the state.
                let path = self.state.borrow().doc.as_ref().and_then(|d| unsafe { d.raw().documentURL() }).and_then(|u| u.path());
                if let Some(path) = path {
                    self.open(Path::new(&path.to_string()));
                }
            }
            'h' => self.go_home(),
            '<' => self.travel(false),
            '>' => self.travel(true),
            'i' => self.log(&self.history_line()),
            '-' => self.lose(arg),
            // Two fingers: `&x/y`, each event's distances.
            '&' => {
                let (x, y) = arg.split_once('/').unwrap_or((arg, "0"));
                let before = self.scrolled_to();
                self.fingers(x.parse().unwrap_or(0), y.parse().unwrap_or(0));
                self.log(&format!("fingers {arg}: scroll {before} then {}", self.scrolled_to()));
            }
            // A book's file is gone, its entry not.
            '_' => {
                let found = self.books.borrow().iter().find(|b| b.title.contains(arg)).map(|b| b.id.clone());
                if let (Some(library), Some(id)) = (&self.library, found) {
                    let file = library.file(&id, "pdf");
                    self.log(&format!("file set aside: {}", std::fs::rename(&file, file.with_extension("gone")).is_ok()));
                    self.refresh();
                }
            }
            // The user going to a page.
            'w' => {
                let doc = self.state.borrow().doc.clone();
                if let Some(page) = doc.and_then(|d| d.page(arg.parse::<usize>().unwrap_or(1).saturating_sub(1))) {
                    unsafe { self.view.goToPage(&page) };
                }
                self.user_scrolled();
                self.kick();
            }
            // The pointer is said to be over the first of these in an article's page.
            'e' if !arg.is_empty() => self.page_run(&format!("document.querySelector('{arg}')?.dispatchEvent(new MouseEvent('mouseover', {{bubbles: true}}))")),
            'e' => self.log(&format!("can scroll (left, right): {:?}; scale {:.2}", self.sideways(), unsafe { self.view.scaleFactor() })),
            'O' => unsafe { self.view.setScaleFactor(arg.parse().unwrap_or(1.0)) },
            // A click on the first link inside the document on a page, which is gone to first.
            'J' => self.press_link(arg.parse().unwrap_or(1)),
            // Click, double click, or drag from a sentence of an article to the next.
            'a' | 'A' | 'g' => self.press_sentence(arg.parse().unwrap_or(0), what),
            // The user scrolling an article's page.
            'y' => self.page_run(&format!("window.scrollBy(0, {})", part())),
            'z' => {
                self.text_size(match arg {
                    "+" => Some(true),
                    "-" => Some(false),
                    _ => None,
                });
            }
            'v' => {
                if let Some(w) = self.article() {
                    let process = w.process();
                    w.run("murmur.state()", Some(Box::new(move |t| {
                        if let Some(u) = ui() {
                            u.log(&format!("page [scroll first marked seen selected marks height size] {t}; process {process}; marked {:?}, away {}, playing {}, subtitle {}", u.marked(), u.state.borrow().away, u.intent.get().playing, u.window.subtitle()));
                        }
                    })));
                } else {
                    self.log("no article open");
                }
            }
            // The page's process stops, as if it had crashed.
            'K' => {
                unsafe extern "C" {
                    fn kill(process: i32, signal: i32) -> i32;
                }
                if let Some(process) = self.article().map(|w| w.process()).filter(|&p| p > 1) {
                    unsafe { kill(process, 9) };
                    self.log(&format!("killed the test page's process {process}"));
                }
            }
            // The page tries to reach out, which it must not be able to.
            'N' => self.page_run(&format!("new Image().src = '{arg}/img'; fetch('{arg}/fetch').catch(() => 0); location.href = '{arg}/go'")),
            '@' => self.home.add_link(),
            '=' => self.add_link(arg),
            'X' => self.cancel_fetch(),
            'M' => {
                let id = self.state.borrow().book.clone().or_else(|| self.was_open.borrow().clone());
                if let Some(id) = id {
                    self.fetch_again(&id);
                }
            }
            'P' => {
                if let Some(w) = self.article() {
                    let out = shot.out.with_extension(format!("{n}.page.tiff"));
                    w.snapshot(move |image| {
                        let _ = image.TIFFRepresentation().map(|d| std::fs::write(&out, d.to_vec()));
                    });
                }
            }
            'j' => self.user_scrolled(),
            'Q' => self.page_run(&format!("document.querySelectorAll('.toc a')[{}]?.click()", arg.parse::<usize>().unwrap_or(0))),
            'k' => {
                let id = self.state.borrow().book.clone().or_else(|| self.was_open.borrow().clone());
                if let Some(id) = id {
                    self.open_book(&id);
                }
            }
            'n' => {
                if let Some(path) = &play.other {
                    self.open(path);
                }
            }
            'x' => NSApplication::sharedApplication(self.window.mtm()).terminate(None),
            k => self.key_press(k),
        }
    }

    /// Turns a real scroll wheel over the page, a screen or so down.
    fn wheel(&self) {
        let Some(scroll) = unsafe { self.view.documentView() }.and_then(|v| v.enclosingScrollView()) else { return };
        for _ in 0..3 {
            if let Some(e) = wheel_event(0, -700) {
                scroll.scrollWheel(&e);
            }
        }
    }

    fn script(&self) {
        let Some(shot) = &self.shot else { return };
        if let Some(play) = &shot.play {
            return self.run_play(shot, play);
        }
        if shot.zoom != 1.0 {
            unsafe { self.view.setScaleFactor(self.view.scaleFactorForSizeToFit() * shot.zoom) };
        }
        let Some(doc) = self.state.borrow().doc.clone() else { return };
        if let Some(page) = doc.page(shot.page - 1) {
            unsafe { self.view.goToPage(&page) };
        }
        let on = self.starting_on(shot.page);
        if let Some(k) = shot.sentence {
            let at = if k < 0 { on.len() as isize + k } else { k - 1 };
            let Some(&i) = usize::try_from(at).ok().and_then(|a| on.get(a)) else {
                eprintln!("page {} has {} sentences", shot.page, on.len());
                std::process::exit(1);
            };
            if shot.click { self.click_on(i) } else { self.select(i) }
            if self.marked() != Some(i) {
                self.select(i);
            }
        }
        if let Some((x, y)) = shot.at {
            if let Some(v) = self.on_view(&doc, shot.page - 1, Rect { x0: x, y0: y, x1: x, y1: y }) {
                let at = self.view.convertPoint_toView(v.origin, None);
                let before = self.marked();
                self.press(at, at, 1);
                println!("click at page ({x}, {y}): {before:?} then {:?}, now on page {}", self.marked(), self.current(&doc) + 1);
            }
        }
        for k in shot.keys.chars() {
            self.key_press(k);
            println!("key {k}: sentence {:?}", self.marked());
        }
        {
            let s = self.state.borrow();
            if let (Some(i), Some(book)) = (s.reader.as_ref().and_then(|r| r.mark.as_ref()), s.reader.as_ref().and_then(|r| r.book.as_ref())) {
                let n = book.find(i.pos);
                println!("marked {n:?}: {:?}, {} boxes", i.anchors, s.tint.len());
            }
        }
        if shot.menu {
            self.book_menu();
        }
        unsafe { self.target.performSelector_withObject_afterDelay(sel!(snap), None, 1.5) };
    }

    /// Has the views draw themselves, title bar and all, into a PNG.
    fn drawn_picture(&self, out: &Path) -> Option<()> {
        // The view around the content draws the title and the window's background.
        let view = self.window.contentView().and_then(|v| unsafe { v.superview() })?;
        autoreleasepool(|_| {
            // Drawing into a bitmap draws hidden glass all the same, so it is taken out meanwhile.
            let glass: Vec<(Retained<NSView>, Retained<NSView>, Option<Retained<NSView>>)> = self.window.contentView().map_or_else(Vec::new, |content| {
                let all: Vec<Retained<NSView>> = content.subviews().iter().collect();
                let hidden = |v: &NSView| v.isHidden() && (v.downcast_ref::<NSVisualEffectView>().is_some() || objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some_and(|c| v.isKindOfClass(c)));
                all.iter().enumerate().filter(|(_, v)| hidden(v)).map(|(i, v)| (content.clone(), v.clone(), all.get(i + 1).cloned())).collect()
            });
            glass.iter().for_each(|g| g.1.removeFromSuperview());
            let rep = view.bitmapImageRepForCachingDisplayInRect(view.bounds())?;
            view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &rep);
            // Last first, so that each one's neighbour is back before it.
            for (content, v, next) in glass.iter().rev() {
                match next {
                    Some(n) => content.addSubview_positioned_relativeTo(v, NSWindowOrderingMode::Below, Some(n)),
                    None => content.addSubview(v),
                }
            }
            let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
            std::fs::write(out, data.to_vec()).ok()
        })
    }

    /// Writes the window to a PNG.
    fn snap(&self) {
        let Some(shot) = &self.shot else { return };
        if shot.exercise {
            let (_, step, search, cards) = self.home.exercise();
            println!("home: {} books, slowest scroll step {step:.1} ms, slowest search {search:.1} ms, at most {cards} cards", self.books.borrow().len());
        }
        self.save();
        let done = self.drawn_picture(&shot.out);
        // What the window server shows, filters and all, which drawing into a bitmap leaves out.
        let screen = shot.out.with_extension("screen.png");
        println!("window server picture: {}", window_picture(self.window.windowNumber(), &screen));
        println!("overlays on screen: {}, subtitle: {}", self.state.borrow().overlays.iter().filter(|o| o.window().is_some()).count(), self.window.subtitle());
        std::process::exit(i32::from(done.is_none()));
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Retained<NSPasteboard>]
    /// Enough of a drag for `shot --drop`: only its pasteboard is asked for.
    struct FakeDrag;

    impl FakeDrag {
        #[unsafe(method_id(draggingPasteboard))]
        fn board(&self) -> Retained<NSPasteboard> {
            self.ivars().clone()
        }
    }
);

/// Pictures an open menu, a moment after it has opened, and closes it. For `shot` only.
fn picture_menu(menu: Retained<NSMenu>, out: PathBuf) {
    thread_local!(static OPEN: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) });
    OPEN.with(|m| *m.borrow_mut() = Some(menu));
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(900));
        // The main queue is served while a menu is tracked, which timers in the default mode are not.
        on_main(move || {
            let Some(mtm) = MainThreadMarker::new() else { return };
            let windows = NSApplication::sharedApplication(mtm).windows();
            for (n, w) in windows.iter().enumerate().filter(|(_, w)| w.isVisible()) {
                let to = out.with_extension(format!("menu{n}.png"));
                println!("picture {} {}: {}", to.display(), w.class().name().to_string_lossy(), window_picture(w.windowNumber(), &to));
            }
            OPEN.with(|m| {
                // Let go before the menu is told, which may call back.
                let open = m.borrow_mut().take();
                if let Some(menu) = open {
                    menu.cancelTracking();
                }
            });
        });
    });
}

/// A trackpad's scroll, with the phases that say which part of a gesture it is.
fn trackpad_event(by: i32, across: i32, phase: i64, momentum: i64, at: Option<NSPoint>) -> Option<Retained<NSEvent>> {
    unsafe extern "C" {
        fn dlsym(handle: *const c_void, name: *const std::ffi::c_char) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }
    type Make = unsafe extern "C" fn(*const c_void, u32, u32, i32, i32, i32) -> *const CGEvent;
    type Set = unsafe extern "C" fn(*const CGEvent, u32, i64);
    let (make, set) = unsafe { (dlsym(-2isize as *const c_void, c"CGEventCreateScrollWheelEvent2".as_ptr()), dlsym(-2isize as *const c_void, c"CGEventSetIntegerValueField".as_ptr())) };
    if make.is_null() || set.is_null() {
        return None;
    }
    let (make, set): (Make, Set) = unsafe { (std::mem::transmute(make), std::mem::transmute(set)) };
    let cg = unsafe { make(std::ptr::null(), 0, 2, by, across, 0) };
    if let Some(at) = at {
        type Place = unsafe extern "C" fn(*const CGEvent, NSPoint);
        let place = unsafe { dlsym(-2isize as *const c_void, c"CGEventSetLocation".as_ptr()) };
        if !place.is_null() {
            let place: Place = unsafe { std::mem::transmute(place) };
            unsafe { place(cg, at) };
        }
        // Stamped as a real one is, in nanoseconds since the Mac started.
        type Stamp = unsafe extern "C" fn(*const CGEvent, u64);
        let stamp = unsafe { dlsym(-2isize as *const c_void, c"CGEventSetTimestamp".as_ptr()) };
        if !stamp.is_null() {
            let stamp: Stamp = unsafe { std::mem::transmute(stamp) };
            unsafe { stamp(cg, (NSProcessInfo::processInfo().systemUptime() * 1e9) as u64) };
        }
    }
    // kCGScrollWheelEventScrollPhase and MomentumPhase.
    unsafe {
        set(cg, 99, phase);
        set(cg, 123, momentum);
    }
    let e: Option<Retained<NSEvent>> = unsafe { msg_send![objc2::class!(NSEvent), eventWithCGEvent: cg] };
    unsafe { CFRelease(cg.cast()) };
    e
}

/// A scroll wheel's event, for test runs: `units` 0 for points, 1 for the lines a wheel sends.
fn wheel_event(units: u32, by: i32) -> Option<Retained<NSEvent>> {
    type Make = unsafe extern "C" fn(*const c_void, u32, u32, i32, i32, i32) -> *const CGEvent;
    unsafe extern "C" {
        fn dlsym(handle: *const c_void, name: *const std::ffi::c_char) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }
    let found = unsafe { dlsym(-2isize as *const c_void, c"CGEventCreateScrollWheelEvent2".as_ptr()) };
    if found.is_null() {
        return None;
    }
    let make: Make = unsafe { std::mem::transmute(found) };
    let cg = unsafe { make(std::ptr::null(), units, 1, by, 0, 0) };
    let e: Option<Retained<NSEvent>> = unsafe { msg_send![objc2::class!(NSEvent), eventWithCGEvent: cg] };
    unsafe { CFRelease(cg.cast()) };
    e
}

#[repr(C)]
struct CGEvent {
    _opaque: [u8; 0],
}

// SAFETY: the encoding of CoreGraphics' CGEventRef.
unsafe impl RefEncode for CGEvent {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
}

#[repr(C)]
struct CGImage {
    _opaque: [u8; 0],
}

// SAFETY: the encoding of CoreGraphics' CGImageRef.
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

/// The window as it is on screen, written to a PNG. Looked up by name because the newest SDK
/// no longer declares it; only `shot` uses it.
fn window_picture(window: isize, out: &Path) -> bool {
    type Make = unsafe extern "C" fn(NSRect, u32, u32, u32) -> *const CGImage;
    unsafe extern "C" {
        fn dlsym(handle: *const c_void, name: *const std::ffi::c_char) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }
    let found = unsafe { dlsym(-2isize as *const c_void, c"CGWindowListCreateImage".as_ptr()) };
    if found.is_null() {
        return false;
    }
    let make: Make = unsafe { std::mem::transmute(found) };
    // CGRectNull, this window only, without its shadow.
    let nothing = NSRect::new(NSPoint::new(f64::INFINITY, f64::INFINITY), NSSize::ZERO);
    let image = unsafe { make(nothing, 1 << 3, window as u32, 1) };
    if image.is_null() {
        return false;
    }
    let rep: Retained<NSBitmapImageRep> = unsafe { msg_send![NSBitmapImageRep::alloc(), initWithCGImage: image] };
    unsafe { CFRelease(image.cast()) };
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
    data.is_some_and(|d| std::fs::write(out, d.to_vec()).is_ok())
}

fn timing_slowest(d: Duration) {
    if std::env::var_os("MURMUR_READER_TIMING").is_some() {
        eprintln!("slowest slice: {:.1} ms", d.as_secs_f64() * 1000.0);
    }
}

// ---- Setting up ----

fn item(menu: &NSMenu, title: &str, action: Sel, key: &str, target: Option<&Target>) {
    let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&NSString::from_str(title), Some(action), &NSString::from_str(key)) };
    if let Some(t) = target {
        unsafe { item.setTarget(Some(t)) };
    }
}

fn menus(mtm: MainThreadMarker, app: &NSApplication, target: &Target) {
    let bar = NSMenu::new(mtm);
    let sub = |title: &str| {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&menu));
        bar.addItem(&holder);
        menu
    };
    let line = |m: &NSMenu| m.addItem(&NSMenuItem::separatorItem(mtm));

    let m = sub(NAME);
    item(&m, "About Murmur Reader", sel!(orderFrontStandardAboutPanel:), "", None);
    line(&m);
    item(&m, "Hide Murmur Reader", sel!(hide:), "h", None);
    line(&m);
    item(&m, "Quit Murmur Reader", sel!(terminate:), "q", None);
    let m = sub("File");
    item(&m, "Open…", sel!(open:), "o", Some(target));
    item(&m, "Add Article from Link…", sel!(addArticle:), "n", Some(target));
    if let Some(i) = m.itemWithTitle(ns_string!("Add Article from Link…")) {
        i.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    }
    let recent = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Open Recent"));
    recent.setDelegate(Some(ProtocolObject::from_ref(target)));
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(ns_string!("Open Recent"));
    holder.setSubmenu(Some(&recent));
    m.addItem(&holder);
    line(&m);
    item(&m, "Connect Raindrop…", sel!(connectRaindrop:), "", Some(target));
    item(&m, "Sync Raindrop Now", sel!(syncRaindrop:), "", Some(target));
    item(&m, "Disconnect Raindrop…", sel!(disconnectRaindrop:), "", Some(target));
    line(&m);
    item(&m, "Close", sel!(performClose:), "w", None);
    let m = sub("Edit");
    item(&m, "Undo", sel!(undo:), "z", None);
    item(&m, "Redo", sel!(redo:), "z", None);
    if let Some(i) = m.itemWithTitle(ns_string!("Redo")) {
        i.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    }
    line(&m);
    item(&m, "Cut", sel!(cut:), "x", None);
    item(&m, "Copy", sel!(copy:), "c", None);
    item(&m, "Paste", sel!(paste:), "v", None);
    item(&m, "Select All", sel!(selectAll:), "a", None);
    let m = sub("View");
    item(&m, "Hide Sidebar", sel!(toggleSidebar:), "s", Some(target));
    if let Some(i) = m.itemWithTitle(ns_string!("Hide Sidebar")) {
        i.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Control);
    }
    line(&m);
    item(&m, "Zoom In", sel!(zoomIn:), "+", Some(target));
    item(&m, "Zoom Out", sel!(zoomOut:), "-", Some(target));
    item(&m, "Actual Size", sel!(actualSize:), "0", Some(target));
    item(&m, "Zoom to Fit", sel!(zoomToFit:), "9", Some(target));
    line(&m);
    item(&m, "Dark PDF Pages", sel!(darkPages:), "d", Some(target));
    if let Some(i) = m.itemWithTitle(ns_string!("Dark PDF Pages")) {
        i.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    }
    let looks = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Appearance"));
    for (tag, title) in ["Match Mac", "Light", "Dark"].into_iter().enumerate() {
        item(&looks, title, sel!(chooseAppearance:), "", Some(target));
        if let Some(i) = looks.itemWithTitle(&NSString::from_str(title)) {
            i.setTag(tag as isize);
        }
    }
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(ns_string!("Appearance"));
    holder.setSubmenu(Some(&looks));
    m.addItem(&holder);
    let m = sub("Go");
    item(&m, home::style::BACK, sel!(goBack:), "[", Some(target));
    item(&m, home::style::FORWARD, sel!(goForward:), "]", Some(target));
    line(&m);
    item(&m, home::style::HOME, sel!(goHome:), "h", Some(target));
    if let Some(i) = m.itemWithTitle(&NSString::from_str(home::style::HOME)) {
        i.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    }
    let m = sub("Playback");
    let key = |title: &str, action: Sel, key: &str| {
        item(&m, title, action, key, Some(target));
        if let Some(i) = m.itemWithTitle(&NSString::from_str(title)) {
            i.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
        }
    };
    key("Play or Pause", sel!(playPause:), " ");
    key("Previous Sentence", sel!(previousSentence:), "\u{F702}");
    key("Next Sentence", sel!(nextSentence:), "\u{F703}");
    line(&m);
    key("Slower", sel!(slower:), "[");
    key("Faster", sel!(faster:), "]");
    line(&m);
    key("Stop", sel!(stopReading:), "\u{1b}");
    line(&m);
    for (title, action, arrow) in [("Previous Section", sel!(previousSection:), "\u{F700}"), ("Next Section", sel!(nextSection:), "\u{F701}")] {
        item(&m, title, action, arrow, Some(target));
        if let Some(i) = m.itemWithTitle(&NSString::from_str(title)) {
            i.setKeyEquivalentModifierMask(NSEventModifierFlags::Option);
        }
    }
    item(&m, "Section Clicks", sel!(sectionClicks:), "", Some(target));
    let m = sub("Window");
    item(&m, "Minimize", sel!(performMiniaturize:), "m", None);
    item(&m, "Zoom", sel!(performZoom:), "", None);
    app.setWindowsMenu(Some(&m));
    app.setMainMenu(Some(&bar));
}

fn build(mtm: MainThreadMarker, shot: Option<Shot>) -> Rc<Ui> {
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    let size = shot.as_ref().map_or((900.0, 1000.0), |s| s.size);
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(size.0, size.1));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    let window: Retained<Window> = unsafe { msg_send![Window::alloc(mtm), initWithContentRect: frame, styleMask: style, backing: NSBackingStoreType::Buffered, defer: false] };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(NAME));
    // Under the title bar and whatever has yet to draw, so that nothing flashes light in the dark.
    window.setBackgroundColor(Some(&theme::home()));
    // So that the title bar is that colour too, and not the system's grey. Its height is the same.
    window.setTitlebarAppearsTransparent(true);
    window.setContentMinSize(NSSize::new(360.0, 300.0));
    window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    window.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }, unsafe { NSPasteboardTypeURL }]));

    let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    let view: Retained<PageView> = unsafe { msg_send![PageView::alloc(mtm), initWithFrame: frame] };
    let view = Retained::into_super(view);
    view.setAutoresizingMask(fill);
    unsafe {
        view.setPageOverlayViewProvider(Some(ProtocolObject::from_ref(&*target)));
        view.setDisplayMode(PDFDisplayMode::SinglePageContinuous);
        view.setBackgroundColor(&theme::ground());
        // Dropped files are the window's to open.
        view.setAcceptsDraggedFiles(false);
        Ui::no_page_analysis(&view);
    }
    view.unregisterDraggedTypes();
    view.setHidden(true);
    content.addSubview(&view);

    let notice = NSTextField::labelWithString(ns_string!("No text to read in this document: it may be a scan."), mtm);
    // At the top: the bar has the bottom.
    notice.setFrame(NSRect::new(NSPoint::new((size.0 - 340.0) / 2.0, size.1 - 28.0), NSSize::new(340.0, 20.0)));
    notice.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin | NSAutoresizingMaskOptions::ViewMinYMargin);
    notice.setAlignment(NSTextAlignment::Center);
    notice.setDrawsBackground(true);
    notice.setBackgroundColor(Some(&theme::dynamic(|p| p.raised, 1.0)));
    notice.setTextColor(Some(&theme::ink()));
    notice.setHidden(true);
    content.addSubview(&notice);
    window.setContentView(Some(&content));

    let center = NSNotificationCenter::defaultCenter();
    for name in unsafe { [PDFViewPageChangedNotification, PDFViewScaleChangedNotification] } {
        unsafe { center.addObserver_selector_name_object(&target, sel!(moved:), Some(name), Some(&view)) };
    }
    // Forms: a click on a widget of this view, and the end of editing anywhere (the handler keeps
    // to the view's own subviews).
    unsafe {
        center.addObserver_selector_name_object(&target, sel!(formed:), Some(PDFViewAnnotationHitNotification), Some(&view));
        for name in [NSControlTextDidEndEditingNotification, NSTextDidEndEditingNotification] {
            center.addObserver_selector_name_object(&target, sel!(formed:), Some(name), None);
        }
    }
    let defaults = NSUserDefaults::standardUserDefaults();
    let voices = voice::voices();
    let speed = shot.as_ref().and_then(|s| s.play.as_ref()).map_or_else(|| defaults.floatForKey(ns_string!("speed")), |p| p.speed);
    let speed = if speed > 0.0 { speed } else { 1.0 };
    let voice = defaults.stringForKey(ns_string!("voice")).map(|v| v.to_string()).filter(|v| voices.contains(v)).unwrap_or("Everly".into());
    // Test runs never make a sound.
    let volume = if shot.is_some() { 0.0 } else { audio::level(std::env::var_os("MURMUR_READER_MUTE").as_deref()) };
    let voice_tx = voice_thread(volume, speed, voice.clone());
    let send = Box::new(|c| {
        if let Some(u) = ui() {
            u.command(c);
        }
    });
    let bar = Bar::new(mtm, &content, &reader::PRESETS, &voices, send);
    let quiet = shot.is_some() || audio::level(std::env::var_os("MURMUR_READER_MUTE").as_deref()) == 0.0;
    let glider = Glider::new(mtm, &content, quiet, shot.is_some(), Box::new(|c| {
        let Some(u) = ui() else { return };
        match c {
            glider::Command::Go(i) => {
                u.before_jump(true);
                u.jump(i);
            }
            glider::Command::Pass(e) => {
                u.log("scroll handed to the page");
                if let Some(scroll) = unsafe { u.view.documentView() }.and_then(|v| v.enclosingScrollView()) {
                    scroll.scrollWheel(&e);
                    u.user_scrolled();
                }
            }
            glider::Command::Pointed(i) => {
                let title = u.state.borrow().sections.get(i).map(|s| s.title.clone()).unwrap_or_default();
                u.log(&format!("pointed {i} {title:?}, {} clicks", u.glider.clicks()));
            }
        }
    }));
    // Last, so that it lies over the rest.
    let looks = shot.is_none().then(|| NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("homeLooks"))).flatten();
    let looks = browse::Prefs::load(&looks.map_or_else(String::new, |l| l.to_string()));
    let home = Home::new(mtm, &content, looks, Box::new(|c| {
        // A Cancel cannot wait: see `raindrop_call_off`.
        if matches!(c, home::Command::CancelConnect)
            && let Some(u) = ui()
        {
            u.raindrop_call_off();
        }
        // Once the view it came from has finished with the event.
        on_main(move || {
            if let Some(u) = ui() {
                u.home_command(c);
            }
        });
    }));
    home.add_nav(&target, sel!(goBack:), sel!(goForward:));
    let corner = Corner::new(mtm, &content, &target, sel!(goBack:), sel!(goHome:));
    let editor: Retained<FieldEditor> = unsafe { msg_send![FieldEditor::alloc(mtm), initWithFrame: NSRect::ZERO] };
    editor.setFieldEditor(true);
    let editor = Retained::into_super(editor);
    let titlebar = TitleBar::new(mtm, &window, &target, [sel!(goBack:), sel!(goForward:), sel!(goHome:), sel!(bookMenu:)]);
    // A test run only has a library if it is told where one is.
    let given = std::env::var_os("MURMUR_READER_DATA");
    let dir = if shot.is_some() && given.as_ref().is_none_or(|d| d.is_empty()) { None } else { library::data_dir(given, std::env::var_os("HOME")) };
    let raindrop = raindrop_start(shot.is_some(), dir.clone());
    let library = dir.map(Library::new);
    let covers = library.clone().map(cover_thread);
    let jobs = library.clone().zip(covers.clone()).map(|(l, c)| import_thread(l, c));
    Rc::new(Ui {
        raindrop,
        dark_pages: Cell::new(match &shot {
            Some(s) => !s.white,
            None => stored_dark_pages(defaults.objectForKey(ns_string!("darkPages")).map(|v| {
                let text: Retained<NSString> = unsafe { msg_send![&*v, description] };
                text.to_string()
            }).as_deref()),
        }),
        appearance: Cell::new(match &shot {
            Some(s) => if s.dark { 2 } else { usize::from(s.light) },
            None => stored_appearance(defaults.stringForKey(ns_string!("appearance")).map(|a| a.to_string()).as_deref()),
        }),
        size: Cell::new(Some(defaults.doubleForKey(ns_string!("articleSize"))).filter(|s| SIZES.contains(s)).unwrap_or(SIZE)), was_open: RefCell::default(), fetch: RefCell::default(), links: RefCell::default(), replay: RefCell::default(), media: Cell::default(), outputs: RefCell::new(media::Outputs::new(media::outputs().0)), quitting: Cell::new(false), fetching: RefCell::default(),
        editor, library, jobs, covers, home, titlebar, corner, full: Cell::new(false), at_home: Cell::new(true), books: RefCell::default(), shelved: RefCell::default(), waiting: Cell::new(0), round: Cell::new(0),
        history: RefCell::default(), before_link: RefCell::default(), swiper: RefCell::default(), held: RefCell::default(), held_on: Cell::new((false, 0, 0)), released: Cell::new(0.0), ticket: Cell::new(0), adding: RefCell::default(), error: RefCell::default(), tried: RefCell::default(), written: RefCell::default(),
        written_at: Cell::new(None), write_due: Cell::new(false), scripted: Cell::new(false),
        window, view, notice, target, shot, bar, glider, sectioned_at: Cell::new(None), section_due: Cell::new(false), voice_tx,
        status: RefCell::default(), seq: Cell::new(0), intent: Cell::default(), speed: Cell::new(speed), voice: RefCell::new(voice),
        ran: Cell::new(None), asked: Cell::new(None),
        keyed: Cell::new(0.0), state: RefCell::default(),
    })
}

/// A plain "quit" from outside (the installer's, when the app does not answer it) quits as Command-Q
/// does, so that the place is kept.
fn quit_on_term() {
    unsafe extern "C" {
        static _dispatch_source_type_signal: c_void;
        fn dispatch_source_create(kind: *const c_void, handle: usize, mask: usize, queue: *const c_void) -> *mut c_void;
        fn dispatch_source_set_event_handler_f(source: *mut c_void, handler: extern "C" fn(*mut c_void));
        fn dispatch_resume(source: *mut c_void);
        fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
    }
    const SIGTERM: i32 = 15;
    // The signal itself does nothing (which, unlike ignoring it, children do not inherit): it is
    // seen by the source below, on the main thread.
    extern "C" fn nothing(_: i32) {}
    extern "C" fn quit(_: *mut c_void) {
        if let Some(u) = ui() {
            u.save();
            NSApplication::sharedApplication(u.window.mtm()).terminate(None);
        }
    }
    unsafe {
        signal(SIGTERM, nothing);
        let source = dispatch_source_create(&raw const _dispatch_source_type_signal, SIGTERM as usize, 0, &raw const _dispatch_main_q);
        if !source.is_null() {
            dispatch_source_set_event_handler_f(source, quit);
            dispatch_resume(source);
        }
    }
}

/// A command from the system, which comes on the main thread.
fn media_command(c: media::Command) -> isize {
    if MainThreadMarker::new().is_none() {
        on_main(move || {
            media_command(c);
        });
        return media::SUCCESS;
    }
    ui().map_or(media::NOTHING_TO_ACT_ON, |u| u.media_command(c))
}

/// When the app was started, for timing.
static STARTED: OnceLock<Instant> = OnceLock::new();

/// Puts a test run's window, not yet ordered in, in the middle of the screen with the most pixels
/// to the point, so that its pictures are sharp whatever else is plugged in.
fn sharpest_screen(window: &NSWindow) {
    // By message: NSScreen is not among the parts of AppKit's bindings asked for.
    let screens: Retained<NSArray<AnyObject>> = unsafe { msg_send![objc2::class!(NSScreen), screens] };
    let scale = |s: &AnyObject| -> f64 { unsafe { msg_send![s, backingScaleFactor] } };
    let Some(screen) = screens.iter().max_by(|a, b| scale(a).total_cmp(&scale(b))) else { return };
    let (room, size): (NSRect, NSSize) = (unsafe { msg_send![&*screen, visibleFrame] }, window.frame().size);
    window.setFrameOrigin(NSPoint::new(room.mid().x - size.width / 2.0, room.mid().y - size.height / 2.0));
}

/// Runs the app, opening `file` if there is one.
pub fn run(file: Option<PathBuf>, shot: Option<Shot>) {
    let _ = STARTED.set(Instant::now());
    let mtm = MainThreadMarker::new().expect("main thread");
    // Without this AppKit also takes the words on the command line for files to open.
    let defaults = NSUserDefaults::standardUserDefaults();
    let no: Retained<AnyObject> = NSString::from_str("NO").into();
    unsafe { defaults.registerDefaults(&NSDictionary::from_retained_objects(&[ns_string!("NSTreatUnknownArgumentsAsOpen")], &[no])) };

    let app = NSApplication::sharedApplication(mtm);
    // A picture can be taken without coming to the front.
    let policy = if shot.is_some() { NSApplicationActivationPolicy::Accessory } else { NSApplicationActivationPolicy::Regular };
    app.setActivationPolicy(policy);
    let shooting = shot.is_some();
    let u = build(mtm, shot);
    app.setAppearance(appearance(u.appearance.get()).as_deref());
    app.setDelegate(Some(ProtocolObject::from_ref(&*u.target)));
    quit_on_term();
    menus(mtm, &app, &u.target);
    UI.with(|c| {
        let _ = c.set(u.clone());
    });
    u.glider.set_sound(u.shot.is_some() || u.clicks_on());
    u.window.center();
    if shooting {
        sharpest_screen(&u.window);
        // Out of the way of whoever is at the Mac: behind the desktop picture, where it is still
        // drawn and can still be pictured, and deaf to the real pointer.
        u.window.setLevel(i32::MIN as NSWindowLevel + 10);
        u.window.setIgnoresMouseEvents(true);
        u.window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        u.front();
    } else {
        u.window.makeKeyAndOrderFront(None);
        // Only for the app itself: a test run has nothing to do with the Mac's sleep or devices.
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        unsafe { workspace.addObserver_selector_name_object(&u.target, sel!(slept:), Some(NSWorkspaceWillSleepNotification), None) };
        u.raindrop_sync(raindrop::Occasion::Start);
        unsafe { u.target.performSelector_withObject_afterDelay(sel!(raindropTick:), None, 60.0) };
        media::watch(|| {
            on_main(|| {
                ui().inspect(|u| u.devices_changed());
            });
        });
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
    u.refresh();
    u.home.take_keys();
    u.repaint_pages();
    unsafe { u.target.performSelector_withObject_afterDelay(sel!(shown), None, 0.0) };
    u.raindrop_menu();
    // A test run may stand for one that is not connected yet.
    if u.shot.is_some() && std::env::var_os("MURMUR_READER_RAINDROP_LATER").is_none() {
        u.raindrop_sync(raindrop::Occasion::Start);
    }
    match file {
        Some(f) => u.open(&f),
        None => {
            if u.shot.as_ref().is_some_and(|s| !s.script.is_empty()) {
                unsafe { u.target.performSelector_withObject_afterDelay(sel!(homeScript:), None, 0.3) };
            } else if u.shot.as_ref().is_some_and(|s| s.shelf) {
                unsafe { u.target.performSelector_withObject_afterDelay(sel!(raindropShot:), None, 0.1) };
            } else if let Some(s) = &u.shot {
                // Time for covers that are still to be drawn.
                if s.bottom {
                    u.home.to_bottom();
                }
                // With a drop the words are typed, as at the keyboard, not set.
                u.home.script(if s.drop.is_empty() { &s.search } else { "" }, s.focus);
                for &(w, h) in &s.resize {
                    u.window.setContentSize(NSSize::new(w, h));
                    u.window.displayIfNeeded();
                }
                for k in s.keys.chars() {
                    u.key_press(k);
                }
                if !s.drop.is_empty() {
                    u.home.type_search(&s.search);
                    u.drop_on_search(&s.drop);
                }
                let wait = s.play.as_ref().map_or(1.5, |p| p.seconds);
                unsafe { u.target.performSelector_withObject_afterDelay(sel!(snap), None, wait) };
            }
        }
    }
    app.run();
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_link_followed_is_not_a_form_filled_in() {
        use super::fills_a_form;
        assert!(!fills_a_form(true, Some("Link")));
        assert!(fills_a_form(true, Some("Widget")) && fills_a_form(true, None) && fills_a_form(false, None));
    }

    #[test]
    fn unset_or_unknown_settings_are_match_mac_and_dark_pages_on() {
        use super::{stored_appearance, stored_dark_pages};
        assert_eq!([None, Some(""), Some("purple"), Some("light"), Some("dark")].map(stored_appearance), [0, 0, 0, 1, 2]);
        assert!([None, Some("1"), Some("purple"), Some("")].into_iter().all(stored_dark_pages));
        assert!(![Some("0"), Some("NO")].into_iter().any(stored_dark_pages));
    }

    #[test]
    fn reading_goes_on_only_in_the_article_it_was_noted_for() {
        assert!(super::replays(Some("a"), Some("a")));
        assert!(!super::replays(Some("a"), Some("b")) && !super::replays(None, None) && !super::replays(Some("a"), None));
    }
}
