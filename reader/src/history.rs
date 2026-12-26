//! Where one has been, for Back and Forward as in a browser. Plain data and plain functions; kept
//! in memory only, and nothing of it is written or logged but what kind each place is.

use crate::shelf::{Filter, Kind};
use std::time::{Duration, Instant};

/// The most places kept.
const MOST: usize = 100;
/// Jumps by the ticks this close together are one.
const TOGETHER: Duration = Duration::from_secs(2);
/// How far two fingers go, in points, before it is settled what they mean, and how far sideways
/// against up and down for that to be Back or Forward.
const GATHER: f64 = 8.0;
const SIDEWAYS: f64 = 2.0;

/// The home page as it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub view: Filter,
    pub kind: Option<Kind>,
    pub query: String,
    /// The card at the top, by its key, and where it was in the view.
    pub anchor: Option<(String, f64)>,
    /// How far down, for when that card has gone.
    pub scroll: f64,
    /// The card that had the keyboard: whether it was the wide one, and its key.
    pub focus: Option<(bool, String)>,
}

/// What is at the top of a document's view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    /// A PDF: the page's index and the point on it.
    Pdf { page: usize, x: f64, y: f64 },
    /// An article: the first sentence in view and how far down the window it was.
    Article { first: usize, top: f64 },
}

/// Where the reading was: the mark's page and place in it, and whether the view had left it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    pub mark: Option<(usize, usize)>,
    pub away: bool,
}

/// What going back to a spot does with the voice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Voicing {
    /// To the mark it had then, playing or paused as now.
    Seek,
    /// It is speaking and there is nowhere to take it: only the view moves.
    Leave,
    /// There was no mark, and nothing speaks: none again.
    Clear,
}

/// `marked`: there is a mark to go back to. `speaking`: it plays, or is about to.
pub fn voicing(marked: bool, speaking: bool) -> Voicing {
    match (marked, speaking) {
        (true, _) => Voicing::Seek,
        (false, true) => Voicing::Leave,
        (false, false) => Voicing::Clear,
    }
}

/// A document Back or Forward is opening, while it is not yet on screen.
struct Trip {
    book: String,
    /// The request it was made with; none while it is only being set off.
    ticket: Option<u64>,
    /// The place that is still on screen.
    was: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub at: At,
    /// For a jump that took the reading with it. A link followed leaves the reading alone.
    pub voice: Option<Voice>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Home(Page),
    /// A document by the library's id; no spot means its saved place.
    Reading { book: String, spot: Option<Spot> },
}

impl Place {
    /// The same place, however it has been scrolled.
    pub fn same(&self, other: &Place) -> bool {
        match (self, other) {
            (Place::Home(a), Place::Home(b)) => (&a.view, a.kind, &a.query) == (&b.view, b.kind, &b.query),
            (Place::Reading { .. }, Place::Reading { .. }) => self == other,
            _ => false,
        }
    }
}

#[derive(Default)]
pub struct History {
    places: Vec<Place>,
    at: usize,
    /// When the ticks last jumped, while that is the latest thing done.
    ticked: Option<Instant>,
    trip: Option<Trip>,
}

impl History {
    /// Brings the place being left up to date. None when what is on screen is not that place.
    fn leave(&mut self, from: Option<Place>) {
        let Some(from) = from else { return };
        match self.places.get_mut(self.at) {
            Some(p) => *p = from,
            None => self.places.push(from),
        }
    }

    fn add(&mut self, to: Place) {
        if self.places.get(self.at).is_some_and(|p| p.same(&to)) {
            return;
        }
        self.places.truncate(self.at + 1);
        self.places.push(to);
        if self.places.len() > MOST {
            self.places.remove(0);
        }
        self.at = self.places.len() - 1;
    }

    /// Waiting for `book`, having left the place at `was`.
    pub fn set_off(&mut self, was: usize, book: String) {
        self.trip = Some(Trip { book, ticket: None, was });
    }

    /// The load for `book` has started, as request `ticket`.
    pub fn departed(&mut self, book: &str, ticket: u64) {
        if let Some(t) = self.trip.as_mut().filter(|t| t.ticket.is_none() && t.book == book) {
            t.ticket = Some(ticket);
        }
    }

    pub fn travelling(&self) -> bool {
        self.trip.is_some()
    }

    /// Whether the trip was never set off.
    pub fn stuck(&self) -> bool {
        self.trip.as_ref().is_some_and(|t| t.ticket.is_none())
    }

    /// `book` is on screen: true if that is where Back or Forward was going.
    pub fn arrived(&mut self, book: &str) -> bool {
        let due = self.trip.as_ref().is_some_and(|t| t.book == book);
        if due {
            self.trip = None;
        }
        due
    }

    /// The trip will not end: back to the place that is on screen.
    pub fn abandon(&mut self) {
        if let Some(t) = self.trip.take() {
            (self.at, self.ticked) = (t.was, None);
        }
    }

    /// The trip cannot end, its document being one that will not open: that place is taken out,
    /// so that the next press goes past it, and the place on screen is the current one again.
    pub fn fail(&mut self) {
        let Some(t) = self.trip.take() else { return };
        let (gone, mut at) = (self.at, t.was);
        self.ticked = None;
        if gone == at || gone >= self.places.len() {
            self.at = at;
            return;
        }
        self.places.remove(gone);
        at -= usize::from(gone < at);
        // Two visits to one place, now side by side, are one.
        if gone > 0 && gone < self.places.len() && self.places[gone - 1].same(&self.places[gone]) {
            let twice = if at == gone { gone - 1 } else { gone };
            self.places.remove(twice);
            at -= usize::from(twice < at);
        }
        self.at = at;
    }

    /// `ticket` is the latest request: a trip made with an earlier one is over.
    pub fn settle(&mut self, ticket: u64) {
        if self.trip.as_ref().is_some_and(|t| t.ticket.is_some_and(|n| n != ticket)) {
            self.abandon();
        }
    }

    /// Somewhere new was gone to: what was ahead is dropped.
    pub fn go(&mut self, from: Option<Place>, to: Place) {
        self.abandon();
        self.ticked = None;
        // The document that is on screen already, loaded again.
        if from.is_none() && matches!((self.places.get(self.at), &to), (Some(Place::Reading { book: a, .. }), Place::Reading { book: b, .. }) if a == b) {
            return;
        }
        self.leave(from);
        self.add(to);
    }

    /// A jump inside a document, from `from`, which has its spot.
    pub fn jumped(&mut self, from: Place, ticks: bool, now: Instant) {
        let Place::Reading { book, .. } = &from else { return };
        let book = book.clone();
        self.abandon();
        if ticks && self.ticked.is_some_and(|t| now.duration_since(t) < TOGETHER) {
            self.ticked = Some(now);
            return;
        }
        self.leave(Some(from));
        // Not `add`, which would take two visits to one spot for one.
        self.places.truncate(self.at + 1);
        self.places.push(Place::Reading { book, spot: None });
        if self.places.len() > MOST {
            self.places.remove(0);
        }
        self.at = self.places.len() - 1;
        self.ticked = ticks.then_some(now);
    }

    /// The nearest place that way that still exists and is not `here`, which is what is on screen;
    /// with none given, the current place.
    fn target(&self, forward: bool, alive: &dyn Fn(&Place) -> bool, here: Option<&Place>) -> Option<usize> {
        let here = here.or_else(|| self.places.get(self.at))?;
        let good = |&i: &usize| alive(&self.places[i]) && !self.places[i].same(here);
        if forward { (self.at + 1..self.places.len()).find(good) } else { (0..self.at.min(self.places.len())).rev().find(good) }
    }

    pub fn peek(&self, forward: bool, alive: &dyn Fn(&Place) -> bool, here: Option<&Place>) -> Option<&Place> {
        self.target(forward, alive, here).map(|i| &self.places[i])
    }

    /// Goes back or forward, noting how `from` was left. Also gives the index of the place that is
    /// still on screen, for `set_off`.
    pub fn travel(&mut self, forward: bool, from: Option<Place>, alive: &dyn Fn(&Place) -> bool) -> Option<(Place, usize)> {
        let to = self.target(forward, alive, from.as_ref())?;
        let was = self.trip.take().map_or(self.at, |t| t.was);
        self.leave(from);
        (self.at, self.ticked) = (to, None);
        Some((self.places[to].clone(), was))
    }

    /// The kinds of the places, the current one starred. Never their names.
    pub fn kinds(&self) -> String {
        let each = |(i, p): (usize, &Place)| {
            let kind = match p {
                Place::Home(_) => "home",
                Place::Reading { spot: None, .. } => "doc",
                Place::Reading { .. } => "spot",
            };
            format!("{kind}{}", if i == self.at { "*" } else { "" })
        };
        self.places.iter().enumerate().map(each).collect::<Vec<_>>().join(" ")
    }
}

/// What a scroll event says of itself.
#[derive(Clone, Copy, Default)]
pub struct Touch {
    /// Its part in a gesture of fingers: resting, setting off, moving, lifting, and called off
    /// (which is an end too). A mouse wheel has none.
    pub resting: bool,
    pub began: bool,
    pub moving: bool,
    pub ended: bool,
    pub cancelled: bool,
    /// Its distances are in points.
    pub precise: bool,
    /// It is what follows fingers that have lifted.
    pub momentum: bool,
    pub dx: f64,
    pub dy: f64,
    /// Seconds, by any clock that goes on.
    pub time: f64,
    /// What is on screen has changed since the gesture set off.
    pub elsewhere: bool,
}

/// What a sideways swipe could do here.
#[derive(Clone, Copy, Default)]
pub struct Ways {
    /// The Mac's setting for swiping between pages.
    pub enabled: bool,
    pub back: bool,
    pub forward: bool,
    /// What is under the pointer can still scroll to that side.
    pub left: bool,
    pub right: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// Keep this event back.
    Hold,
    /// Hand on what has been kept, in order, then this one.
    Release,
    /// The gesture is a swipe: what was kept is never handed on.
    Take,
    /// The fingers of a swipe have lifted, far enough on: Back, or Forward if true.
    Go(bool),
    Pass,
    /// Part of a swipe already taken: nothing sees it.
    Swallow,
}

/// The most held, in events and in seconds since the fingers first moved.
const HOLD_MOST: usize = 30;
const HOLD_LONG: f64 = 0.25;
/// How far a swipe must have got, in points, when the fingers lift. Going back undoes it.
const FAR: f64 = 50.0;

#[derive(Clone, Copy, Default)]
enum Gesture {
    #[default]
    Free,
    /// `since` is when the fingers first moved: they may rest before that as long as they like.
    Undecided { dx: f64, dy: f64, held: usize, since: Option<f64> },
    /// `dx` is how far it has got.
    Taken { forward: bool, dx: f64, over: bool },
}

/// Settles whether a scroll is a swipe before anything has seen it: a scroll view that has the
/// start of a gesture may keep the rest to itself.
#[derive(Default)]
pub struct Swiper(Gesture);

impl Swiper {
    pub fn holding(&self) -> bool {
        matches!(self.0, Gesture::Undecided { .. })
    }

    /// `ways` is asked only while it matters.
    pub fn step(&mut self, t: Touch, ways: impl FnOnce() -> Ways) -> Verdict {
        let wheel = !(t.resting || t.began || t.moving || t.ended || t.momentum);
        match self.0 {
            Gesture::Undecided { held, .. } if wheel || t.momentum || t.ended || t.elsewhere => self.release(held),
            Gesture::Undecided { .. } => self.weigh(t, ways()),
            Gesture::Taken { .. } if t.momentum => Verdict::Swallow,
            _ if wheel || t.momentum => Verdict::Pass,
            _ if t.resting || t.began => {
                self.0 = Gesture::Free;
                if !t.precise {
                    return Verdict::Pass;
                }
                self.0 = Gesture::Undecided { dx: 0.0, dy: 0.0, held: 0, since: None };
                self.weigh(t, ways())
            }
            Gesture::Taken { over: true, .. } => Verdict::Swallow,
            Gesture::Taken { forward, dx, .. } => {
                let dx = dx + t.dx;
                let over = t.ended || t.elsewhere;
                self.0 = Gesture::Taken { forward, dx, over };
                let far = if forward { -dx } else { dx } >= FAR;
                if t.ended && !t.cancelled && !t.elsewhere && far { Verdict::Go(forward) } else { Verdict::Swallow }
            }
            Gesture::Free => Verdict::Pass,
        }
    }

    fn release(&mut self, held: usize) -> Verdict {
        self.0 = Gesture::Free;
        if held == 0 { Verdict::Pass } else { Verdict::Release }
    }

    fn weigh(&mut self, t: Touch, w: Ways) -> Verdict {
        let Gesture::Undecided { dx, dy, held, since } = self.0 else { return Verdict::Pass };
        if !w.enabled || !(w.back || w.forward) || held >= HOLD_MOST || since.is_some_and(|s| t.time - s > HOLD_LONG) {
            return self.release(held);
        }
        let (x, y) = (dx + t.dx, dy + t.dy);
        if since.is_none() && t.moving && t.dx == 0.0 && t.dy == 0.0 {
            // Fingers lying still say nothing, and could go on saying it for long.
            return Verdict::Swallow;
        }
        if x != 0.0 || y != 0.0 {
            let upright = dx == 0.0 && dy == 0.0 && y.abs() >= x.abs();
            // Fingers to the right show what is on the left: Back.
            if upright || (x > 0.0 && w.left) || (x < 0.0 && w.right) {
                return self.release(held);
            }
            if x.hypot(y) >= GATHER {
                let forward = x < 0.0;
                let way = if forward { w.forward } else { w.back };
                if way && x.abs() >= SIDEWAYS * y.abs() {
                    self.0 = Gesture::Taken { forward, dx: x, over: false };
                    return Verdict::Take;
                }
                return self.release(held);
            }
        }
        let since = since.or((t.dx != 0.0 || t.dy != 0.0).then_some(t.time));
        self.0 = Gesture::Undecided { dx: x, dy: y, held: held + 1, since };
        Verdict::Hold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(view: Filter) -> Place {
        Place::Home(Page { view, kind: None, query: String::new(), anchor: None, scroll: 0.0, focus: None })
    }
    fn doc(book: &str) -> Place {
        Place::Reading { book: book.into(), spot: None }
    }
    fn spot(book: &str, page: usize) -> Place {
        Place::Reading { book: book.into(), spot: Some(Spot { at: At::Pdf { page, x: 0.0, y: 0.0 }, voice: None }) }
    }
    const ANY: &dyn Fn(&Place) -> bool = &|_| true;

    fn back(h: &mut History) -> Option<Place> {
        go_to(h, false, None, ANY)
    }
    fn forward(h: &mut History) -> Option<Place> {
        go_to(h, true, None, ANY)
    }
    fn go_to(h: &mut History, forward: bool, from: Option<Place>, alive: &dyn Fn(&Place) -> bool) -> Option<Place> {
        h.travel(forward, from, alive).map(|t| t.0)
    }

    #[test]
    fn back_and_forward_and_a_new_way_drops_what_was_ahead() {
        let mut h = History::default();
        assert!(h.peek(false, ANY, None).is_none() && back(&mut h).is_none());
        h.go(Some(home(Filter::All)), home(Filter::Folder(1)));
        h.go(Some(home(Filter::Folder(1))), doc("a"));
        assert_eq!(back(&mut h), Some(home(Filter::Folder(1))));
        assert_eq!(back(&mut h), Some(home(Filter::All)));
        assert_eq!(back(&mut h), None);
        assert_eq!(forward(&mut h), Some(home(Filter::Folder(1))));
        assert_eq!(forward(&mut h), Some(doc("a")));
        assert_eq!(forward(&mut h), None);
        back(&mut h);
        h.go(None, home(Filter::Starred));
        assert!(h.peek(true, ANY, None).is_none());
        assert_eq!(h.kinds(), "home home home*");
    }

    #[test]
    fn the_same_place_twice_is_one_and_leaving_keeps_its_state() {
        let mut h = History::default();
        h.go(Some(home(Filter::All)), home(Filter::All));
        assert_eq!(h.kinds(), "home*");
        let Place::Home(mut page) = home(Filter::All) else { unreachable!() };
        (page.scroll, page.query) = (300.0, "cats".into());
        h.go(Some(Place::Home(page.clone())), doc("a"));
        h.go(Some(doc("a")), doc("a"));
        assert_eq!(h.kinds(), "home doc*");
        assert_eq!(back(&mut h), Some(Place::Home(page)));
        // Loading the same document again adds nothing and keeps what was ahead.
        forward(&mut h);
        back(&mut h);
        forward(&mut h);
        h.go(None, doc("a"));
        assert_eq!(h.kinds(), "home doc*");
    }

    #[test]
    fn at_most_a_hundred() {
        let mut h = History::default();
        for i in 0..250 {
            h.go(None, doc(&i.to_string()));
        }
        assert_eq!(h.places.len(), MOST);
        assert_eq!((h.places[0].clone(), h.at), (doc("150"), MOST - 1));
    }

    #[test]
    fn what_has_gone_is_passed_over() {
        let mut h = History::default();
        h.go(Some(home(Filter::All)), doc("gone"));
        h.go(Some(doc("gone")), home(Filter::Folder(7)));
        h.go(Some(home(Filter::Folder(7))), doc("b"));
        let alive: &dyn Fn(&Place) -> bool = &|p| !matches!(p, Place::Home(Page { view: Filter::Folder(_), .. })) && *p != doc("gone");
        assert_eq!(h.peek(false, alive, None), Some(&home(Filter::All)));
        assert_eq!(go_to(&mut h, false, None, alive), Some(home(Filter::All)));
        assert_eq!(go_to(&mut h, true, None, alive), Some(doc("b")));
        // With the book gone, the two visits to the library either side of it are one place.
        let mut h = History::default();
        h.go(Some(home(Filter::All)), doc("gone"));
        h.go(Some(doc("gone")), home(Filter::All));
        assert!(h.peek(false, alive, None).is_none());
    }

    #[test]
    fn a_jump_inside_a_document_is_gone_back_to_before_the_document_is_left() {
        let mut h = History::default();
        let now = Instant::now();
        h.go(Some(home(Filter::All)), doc("a"));
        h.jumped(spot("a", 3), false, now);
        h.jumped(spot("a", 9), false, now);
        assert_eq!(h.kinds(), "home spot spot doc*");
        assert_eq!(go_to(&mut h, false, Some(spot("a", 20)), ANY), Some(spot("a", 9)));
        assert_eq!(go_to(&mut h, false, Some(spot("a", 9)), ANY), Some(spot("a", 3)));
        assert_eq!(go_to(&mut h, false, Some(spot("a", 3)), ANY), Some(home(Filter::All)));
        assert_eq!(forward(&mut h), Some(spot("a", 3)));
    }

    #[test]
    fn jumps_by_the_ticks_close_together_count_as_one() {
        let mut h = History::default();
        let now = Instant::now();
        let secs = |n| now + Duration::from_secs(n);
        h.go(Some(home(Filter::All)), doc("a"));
        h.jumped(spot("a", 1), true, now);
        h.jumped(spot("a", 5), true, secs(1));
        h.jumped(spot("a", 7), true, secs(2));
        assert_eq!(h.kinds(), "home spot doc*");
        h.jumped(spot("a", 8), true, secs(5));
        assert_eq!(h.kinds(), "home spot spot doc*");
        // Anything else in between ends the run.
        go_to(&mut h, false, Some(spot("a", 30)), ANY);
        h.jumped(spot("a", 8), true, secs(5));
        assert_eq!(h.kinds(), "home spot spot doc*");
        h.jumped(spot("a", 9), false, secs(5));
        assert_eq!(h.kinds(), "home spot spot spot doc*");
    }

    #[test]
    fn what_is_on_screen_is_what_back_must_differ_from() {
        let mut h = History::default();
        h.go(Some(home(Filter::All)), home(Filter::Folder(7)));
        // The folder has gone, and the page shows all of the library again.
        let shown = home(Filter::All);
        assert_eq!(h.peek(false, ANY, None), Some(&shown));
        assert!(h.peek(false, ANY, Some(&shown)).is_none());
        assert!(go_to(&mut h, false, Some(shown), ANY).is_none());
    }

    /// Home, an article, then Home again and Back: the article is loading.
    fn loading() -> History {
        let mut h = History::default();
        h.go(Some(home(Filter::All)), doc("a"));
        h.go(Some(doc("a")), home(Filter::Starred));
        let (to, was) = h.travel(false, Some(home(Filter::Starred)), ANY).unwrap();
        assert_eq!((to, was), (doc("a"), 2));
        h.set_off(was, "a".into());
        h
    }

    #[test]
    fn a_trip_ends_where_it_was_going_or_back_where_the_screen_is() {
        let mut h = loading();
        assert!(h.stuck());
        h.departed("a", 4);
        h.settle(4);
        assert!(h.travelling() && !h.stuck());
        assert!(!h.arrived("b") && h.arrived("a"));
        assert_eq!(h.kinds(), "home doc* home");
        // A newer request, which may open nothing.
        let mut h = loading();
        h.departed("a", 4);
        h.settle(5);
        assert!(!h.travelling());
        assert_eq!(h.kinds(), "home doc home*");
        // It failed.
        let mut h = loading();
        h.abandon();
        assert_eq!(h.kinds(), "home doc home*");
    }

    #[test]
    fn leaving_during_a_trip_keeps_the_place_on_screen() {
        let mut h = loading();
        h.departed("a", 4);
        h.go(Some(home(Filter::Starred)), doc("b"));
        assert_eq!(h.kinds(), "home doc home doc*");
        assert_eq!(back(&mut h), Some(home(Filter::Starred)));
        // Pressed again while loading: further back, and the screen is still where it was.
        let mut h = loading();
        h.departed("a", 4);
        let (to, was) = h.travel(false, None, ANY).unwrap();
        assert_eq!((to, was), (home(Filter::All), 2));
    }

    #[test]
    fn the_voice_goes_to_its_mark_or_is_left_speaking_or_is_cleared() {
        assert_eq!([voicing(true, true), voicing(true, false)], [Voicing::Seek; 2]);
        assert_eq!((voicing(false, true), voicing(false, false)), (Voicing::Leave, Voicing::Clear));
    }

    const BOTH: Ways = Ways { enabled: true, back: true, forward: true, left: false, right: false };

    fn began(dx: f64, dy: f64) -> Touch {
        Touch { began: true, precise: true, dx, dy, ..Touch::default() }
    }
    fn moved(dx: f64, dy: f64) -> Touch {
        Touch { moving: true, precise: true, dx, dy, time: 0.01, ..Touch::default() }
    }
    const LIFT: Touch = Touch { resting: false, cancelled: false, began: false, moving: false, ended: true, precise: true, momentum: false, dx: 0.0, dy: 0.0, time: 0.02, elsewhere: false };
    const AFTER: Touch = Touch { resting: false, cancelled: false, began: false, moving: false, ended: false, precise: true, momentum: true, dx: 9.0, dy: 0.0, time: 0.03, elsewhere: false };

    fn run(ways: Ways, events: &[Touch]) -> Vec<Verdict> {
        let mut s = Swiper::default();
        events.iter().map(|&t| s.step(t, || ways)).collect()
    }

    use Verdict::{Go, Hold, Pass, Release, Swallow, Take};

    #[test]
    fn an_upright_scroll_passes_from_its_first_event() {
        assert_eq!(run(BOTH, &[began(1.0, 4.0), moved(0.0, 9.0), LIFT, AFTER]), [Pass, Pass, Pass, Pass]);
        // Its first movement comes after a still one, which is then handed on with it.
        assert_eq!(run(BOTH, &[began(0.0, 0.0), moved(2.0, -2.0), moved(0.0, 9.0)]), [Hold, Release, Pass]);
    }

    #[test]
    fn far_enough_sideways_is_taken_with_all_that_follows() {
        assert_eq!(run(BOTH, &[began(3.0, 0.0), moved(3.0, 1.0), moved(3.0, 0.0), moved(50.0, 0.0), LIFT, AFTER]), [Hold, Hold, Take, Swallow, Go(false), Swallow]);
        assert_eq!(run(BOTH, &[began(-9.0, 0.0), moved(-50.0, 3.0), LIFT]), [Take, Swallow, Go(true)]);
        // The next gesture is its own.
        assert_eq!(run(BOTH, &[began(9.0, 0.0), began(0.0, 9.0), moved(0.0, 9.0)]), [Take, Pass, Pass]);
    }

    #[test]
    fn a_swipe_goes_only_if_it_got_far_and_was_not_undone() {
        // Not far enough; far but brought back; called off; the screen changed under it.
        assert_eq!(run(BOTH, &[began(9.0, 0.0), moved(20.0, 0.0), LIFT, AFTER]), [Take, Swallow, Swallow, Swallow]);
        assert_eq!(run(BOTH, &[began(9.0, 0.0), moved(60.0, 0.0), moved(-40.0, 0.0), LIFT]), [Take, Swallow, Swallow, Swallow]);
        assert_eq!(run(BOTH, &[began(9.0, 0.0), moved(60.0, 0.0), Touch { cancelled: true, ..LIFT }]), [Take, Swallow, Swallow]);
        assert_eq!(run(BOTH, &[began(9.0, 0.0), Touch { elsewhere: true, ..moved(60.0, 0.0) }, LIFT]), [Take, Swallow, Swallow]);
    }

    #[test]
    fn fingers_may_rest_before_they_move() {
        let rest = Touch { resting: true, precise: true, ..Touch::default() };
        let later = |t: Touch| Touch { time: 3.0, ..t };
        assert_eq!(run(BOTH, &[rest, later(began(0.0, 0.0)), later(moved(5.0, 0.0)), later(moved(60.0, 0.0)), LIFT]), [Hold, Hold, Hold, Take, Go(false)]);
        assert_eq!(run(BOTH, &[rest, later(began(0.0, 4.0)), later(moved(0.0, 9.0))]), [Hold, Release, Pass]);
        assert_eq!(run(BOTH, &[rest, Touch { cancelled: true, ..LIFT }]), [Hold, Release]);
        // Lying still is not a wait that runs out.
        let mut still = vec![began(0.0, 0.0)];
        still.extend([moved(0.0, 0.0); 100]);
        still.push(later(moved(9.0, 0.0)));
        assert_eq!(run(BOTH, &still).last(), Some(&Take));
    }

    #[test]
    fn what_is_not_a_swipe_is_handed_on_whole() {
        assert_eq!(run(BOTH, &[began(3.0, 0.0), moved(1.0, 9.0), moved(0.0, 9.0), LIFT, AFTER]), [Hold, Release, Pass, Pass, Pass]);
        // A short tap.
        assert_eq!(run(BOTH, &[began(3.0, 0.0), LIFT]), [Hold, Release]);
        assert_eq!(run(BOTH, &[began(3.0, 0.0), Touch { elsewhere: true, ..moved(9.0, 0.0) }]), [Hold, Release]);
        // Too long, in time or in events.
        assert_eq!(run(BOTH, &[began(3.0, 0.0), Touch { time: 0.3, ..moved(9.0, 0.0) }]), [Hold, Release]);
        let mut slow = vec![began(1.0, 0.0)];
        slow.extend([moved(0.1, 0.0); 30]);
        assert_eq!(run(BOTH, &slow).last(), Some(&Release));
    }

    #[test]
    fn a_wheel_and_a_swipe_with_nowhere_to_go_are_never_held() {
        let wheel = Touch { dx: 9.0, ..Touch::default() };
        assert_eq!(run(BOTH, &[wheel, wheel]), [Pass, Pass]);
        assert_eq!(run(Ways { back: false, forward: false, ..BOTH }, &[began(9.0, 0.0), moved(9.0, 0.0)]), [Pass, Pass]);
        assert_eq!(run(Ways { enabled: false, ..BOTH }, &[began(9.0, 0.0)]), [Pass]);
        assert_eq!(run(Ways { left: true, ..BOTH }, &[began(9.0, 0.0), moved(9.0, 0.0)]), [Pass, Pass]);
        assert_eq!(run(Ways { back: false, ..BOTH }, &[began(3.0, 0.0), moved(9.0, 0.0)]), [Hold, Release]);
    }

    #[test]
    fn a_failed_trip_is_passed_over_next_time_and_a_superseded_one_is_not() {
        let mut h = loading();
        h.departed("a", 4);
        h.fail();
        assert_eq!(h.kinds(), "home home*");
        let mut h = loading();
        h.departed("a", 4);
        h.settle(5);
        assert_eq!(h.peek(false, ANY, None), Some(&doc("a")));
    }

    #[test]
    fn taking_a_failed_place_out_keeps_the_current_one() {
        let filled = |books: &[&str]| {
            let mut h = History::default();
            for b in books {
                h.go(None, doc(b));
            }
            h
        };
        let trip = |mut h: History, was: usize, to: usize| {
            h.at = to;
            h.set_off(was, "x".into());
            h.fail();
            (h.places, h.at)
        };
        let docs = |b: &[&str]| b.iter().map(|b| doc(b)).collect::<Vec<_>>();
        // Taken out before the current place, and after it.
        assert_eq!(trip(filled(&["a", "b", "c", "d"]), 3, 1), (docs(&["a", "c", "d"]), 2));
        assert_eq!(trip(filled(&["a", "b", "c", "d"]), 0, 2), (docs(&["a", "b", "d"]), 0));
        // The current place itself stays.
        assert_eq!(trip(filled(&["a", "b"]), 1, 1), (docs(&["a", "b"]), 1));
        // Its neighbours are one place, on either side of where one is.
        assert_eq!(trip(filled(&["a", "b", "a", "c"]), 3, 1), (docs(&["a", "c"]), 1));
        assert_eq!(trip(filled(&["a", "b", "a", "c"]), 2, 1), (docs(&["a", "c"]), 0));
        assert_eq!(trip(filled(&["a", "b", "c", "b"]), 0, 2), (docs(&["a", "b"]), 0));
    }
}
