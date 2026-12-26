//! Finding the article in a page: a snapshot of the accessibility tree goes in, the blocks worth
//! reading come out. No macOS calls here, so all of it can be tested.

use crate::mac::Rect;
use crate::text;

pub struct Node<E> {
    pub role: String,
    pub subrole: String,
    /// Class names and id, lowercase, space separated.
    pub class: String,
    pub text: String,
    pub el: Option<E>,
    /// Where it is on screen.
    pub rect: Option<Rect>,
    pub kids: Vec<Node<E>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Heading,
    Body,
}

pub struct Block<E> {
    pub kind: Kind,
    pub text: String,
    /// Where each on-screen element starts in `text`.
    pub spans: Vec<(usize, E)>,
    /// The box around all of it on screen.
    pub rect: Option<Rect>,
    links: usize,
    order: usize,
}

impl<E> Block<E> {
    pub fn plain(t: &str) -> Block<E> {
        Block { kind: Kind::Body, text: t.into(), spans: vec![], rect: None, links: 0, order: 0 }
    }
}

/// Parts that are never the article. Checked while the tree is read, so they cost nothing.
pub fn skip(role: &str, subrole: &str) -> bool {
    matches!(
        role,
        "AXButton" | "AXTextField" | "AXTextArea" | "AXPopUpButton" | "AXMenuButton" | "AXComboBox" | "AXCheckBox"
            | "AXRadioButton" | "AXRadioGroup" | "AXSlider" | "AXMenu" | "AXMenuBar" | "AXToolbar" | "AXTabGroup"
            | "AXImage" | "AXTable" | "AXVideo" | "AXAudio" | "AXProgressIndicator" | "AXScrollBar"
            // A page inside the page: an ad or an embed.
            | "AXWebArea"
    ) || matches!(
        subrole,
        "AXLandmarkNavigation" | "AXLandmarkBanner" | "AXLandmarkComplementary" | "AXLandmarkContentInfo"
            | "AXLandmarkSearch" | "AXApplicationDialog" | "AXApplicationAlertDialog" | "AXApplicationStatus"
            | "AXApplicationAlert" | "AXDeleteStyleGroup" | "AXUserInterfaceTooltip"
    )
}

fn noisy_class(class: &str) -> bool {
    const WHOLE: &[&str] = &[
        "ad", "ads", "advert", "advertisement", "sponsored", "promo", "newsletter", "related", "recommended",
        "recirculation", "share", "sharing", "social", "cookie", "cookies", "consent", "comments", "comment-list",
        "disqus_thread", "breadcrumb", "breadcrumbs", "sidebar", "footer", "popup", "modal", "paywall", "subscribe",
        "toc", "caption", "figcaption", "credit", "metadata", "navbox", "reflist", "references", "hatnote",
        "mw-editsection", "sidenote", "marginnote", "footnote", "footnotes", "aside", "noprint", "sr-only", "visually-hidden", "screen-reader-text",
    ];
    const PART: &[&str] = &[
        "ad-", "ads-", "advert", "sponsor", "promo-", "newsletter", "related-", "recirc", "share-", "social-",
        "cookie", "consent", "comments-", "outbrain", "taboola", "signup", "sign-up", "subscribe-", "breadcrumb",
    ];
    class.split_whitespace().any(|c| WHOLE.contains(&c) || PART.iter().any(|p| c.starts_with(p)))
}

const DEAD_SECTIONS: &[&str] = &[
    "references", "see also", "external links", "notes", "citations", "footnotes", "bibliography", "further reading",
    "related", "comments", "sources", "share this", "table of contents", "contents", "on this page", "newsletter",
];
const DEAD_STARTS: &[&str] = &[
    "related articles", "related stories", "related posts", "related topics", "more from", "more stories",
    "recommended", "you may also like", "you might also like", "leave a comment", "read next", "most read",
    "most popular", "popular now", "trending", "sign up", "subscribe",
];
const DEAD_LINES: &[&str] = &[
    "advertisement", "sponsored", "share this", "share", "read more", "skip to", "sign up for", "subscribe to",
    "subscribe now", "already a subscriber", "continue reading", "story continues below", "article continues below",
    "listen to this article", "follow us", "all rights reserved", "copyright ©", "© ", "accept all cookies",
    "we use cookies", "click here to", "loading", "image source", "image credit", "photo:", "photograph:", "read:",
];

fn dead_heading(t: &str) -> bool {
    let t = t.trim_end_matches("[edit]").trim_end_matches(':').trim().to_lowercase();
    DEAD_SECTIONS.contains(&t.as_str()) || DEAD_STARTS.iter().any(|d| t.starts_with(d))
}

/// A short line that is only furniture. Long ones are prose that happens to start that way.
fn dead_line(t: &str) -> bool {
    t.len() < 140 && {
        let t = t.to_lowercase();
        DEAD_LINES.iter().any(|d| t.starts_with(d) && (d.contains(' ') || d.ends_with(':') || t.len() < d.len() + 4))
    }
}

/// Which block the reader is looking at: the first to start in view, or else the first that shows
/// at all, for a paragraph taller than the window.
pub fn first_in_view(blocks: &[Option<Rect>], view: &Rect) -> Option<usize> {
    let shows = |r: &Rect| r.w > 1.0 && r.h > 1.0 && r.within(view).is_some();
    let find = |f: &dyn Fn(&Rect) -> bool| blocks.iter().position(|r| r.as_ref().is_some_and(f));
    find(&|r| shows(r) && r.y >= view.y - 4.0).or_else(|| find(&shows))
}

struct Area {
    start: usize,
    end: usize,
    article: bool,
    main: bool,
    noisy: bool,
    parent: Option<usize>,
    /// First class name: what kind of thing it is, before any state is added.
    class: String,
}

struct Walk<E> {
    n: usize,
    areas: Vec<Area>,
    blocks: Vec<Block<E>>,
    run: Option<Block<E>>,
    open: Option<usize>,
}

fn inline(role: &str, sub: &str) -> bool {
    role == "AXLink" || (sub.ends_with("StyleGroup") && sub != "AXCodeStyleGroup") || sub == "AXTimeGroup"
}

/// All the text under a node on one line.
fn flat<E>(n: &Node<E>) -> String {
    let mut s = n.text.clone();
    n.kids.iter().for_each(|k| s.push_str(&flat(k)));
    s
}

impl<E: Clone> Walk<E> {
    fn flush(&mut self) {
        if let Some(b) = self.run.take().filter(|b| !b.text.trim().is_empty()) {
            // The same line twice in a row is one line drawn twice.
            if self.blocks.last().is_none_or(|p| p.text != b.text) {
                self.blocks.push(b);
            }
        }
    }

    fn add(&mut self, t: &str, n: &Node<E>, link: bool, kind: Kind) {
        let order = self.n;
        let b = self.run.get_or_insert_with(|| Block { kind, text: String::new(), spans: vec![], rect: None, links: 0, order });
        let mut t = text::squash(t);
        if b.text.is_empty() || b.text.ends_with(' ') {
            t = t.trim_start().to_string();
        }
        if t.is_empty() {
            return;
        }
        if let Some(r) = n.rect.filter(|r| r.w > 0.0 && r.h > 0.0) {
            b.rect = Some(b.rect.map_or(r, |b| b.join(&r)));
        }
        if let Some(e) = &n.el {
            b.spans.push((b.text.len(), e.clone()));
        }
        b.text.push_str(&t);
        if link {
            b.links += t.len();
        }
    }

    fn walk(&mut self, n: &Node<E>, link: bool, kind: Kind, inline_ctx: bool) {
        self.n += 1;
        let start = self.n;
        if n.role == "AXStaticText" {
            // `squash` trims the front; a leading space here still separates two words.
            if n.text.starts_with(char::is_whitespace) && self.run.as_ref().is_some_and(|b| !b.text.ends_with(' ')) {
                if let Some(b) = &mut self.run {
                    b.text.push(' ')
                }
            }
            self.add(&n.text, n, link, kind);
            return;
        }
        // Footnote markers and powers.
        if n.subrole == "AXSuperscriptStyleGroup" {
            let t = flat(n);
            let trimmed = t.trim();
            if trimmed.is_empty() || t.contains('[') || n.kids.iter().any(|k| k.role == "AXLink") {
                return;
            }
            // 10⁶ and x² must not come out as 106, while "sentence.1" and "claim2" are footnotes.
            let digits = trimmed.trim_start_matches(['-', '−']);
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let base = self.run.as_ref().map_or("", |b| b.text.as_str());
                let last = base.chars().next_back();
                let single_var = last.is_some_and(char::is_alphabetic)
                    && base[..base.len() - last.unwrap().len_utf8()].chars().next_back().is_none_or(|c| !c.is_alphabetic());
                if last.is_some_and(|c| c.is_ascii_digit() || c == ')') || single_var {
                    if let Some(b) = &mut self.run {
                        if !b.text.ends_with(' ') {
                            b.text.push(' ');
                        }
                    }
                    self.add(&format!("to the power of {trimmed}"), n, link, kind);
                }
                return;
            }
        }
        if n.subrole == "AXDocumentMath" || n.role == "AXMath" {
            self.add(&format!(" {} ", n.text), n, link, kind);
            return;
        }
        if n.subrole == "AXCodeStyleGroup" {
            let t = flat(n);
            // Inline code is a word; a standalone listing is not something to listen to.
            if !t.trim().contains('\n') && t.len() < 60 && (self.run.is_some() || inline_ctx) {
                n.kids.iter().for_each(|k| self.walk(k, link, kind, true));
            }
            return;
        }
        let is_inline = inline(&n.role, &n.subrole);
        let kind = if n.role == "AXHeading" { Kind::Heading } else { kind };
        if !is_inline {
            self.flush();
        }
        let slot = self.areas.len();
        self.areas.push(Area {
            start,
            end: 0,
            article: n.subrole == "AXDocumentArticle",
            main: n.subrole == "AXLandmarkMain",
            noisy: noisy_class(&n.class),
            parent: self.open,
            class: n.class.split_whitespace().next().unwrap_or("").to_string(),
        });
        let parent = self.open.replace(slot);
        let has_prose = (is_inline && inline_ctx)
            || n.kids.iter().any(|k| {
                (k.role == "AXStaticText" && !k.text.trim().is_empty())
                    || (inline(&k.role, &k.subrole) && !flat(k).trim().is_empty())
            });
        for k in &n.kids {
            self.walk(k, link || n.role == "AXLink", kind, has_prose);
        }
        if !is_inline {
            self.flush();
        }
        self.open = parent;
        self.n += 1;
        self.areas[slot].end = self.n;
    }
}

fn is_prose<E>(b: &Block<E>, least: usize) -> bool {
    b.kind == Kind::Body && b.text.len() >= least && b.links * 10 < b.text.len() * 4
}

/// Everything readable on a page, and the boxes it came in.
pub struct Page<E> {
    pub blocks: Vec<Block<E>>,
    areas: Vec<Area>,
}

impl<E: Clone> Page<E> {
    pub fn new(root: &Node<E>) -> Page<E> {
        let mut w = Walk { n: 0, areas: vec![], blocks: vec![], run: None, open: None };
        root.kids.iter().for_each(|k| w.walk(k, false, Kind::Body, false));
        w.flush();
        Page { blocks: w.blocks, areas: w.areas }
    }

    fn inside(&self, a: &Area) -> impl Iterator<Item = usize> {
        let (s, e) = (a.start, a.end);
        self.blocks.iter().enumerate().filter(move |(_, b)| b.order >= s && b.order <= e).map(|(i, _)| i)
    }

    /// Where the message, post or card holding block `i` ends (one past its last block): the
    /// smallest box with several blocks that has others of its kind beside it.
    pub fn unit_end(&self, i: usize) -> Option<usize> {
        let order = self.blocks[i].order;
        let mut around: Vec<usize> = (0..self.areas.len()).filter(|&a| order >= self.areas[a].start && order <= self.areas[a].end).collect();
        around.sort_by_key(|&a| self.areas[a].end - self.areas[a].start);
        let unit = around.into_iter().find(|&a| {
            let me = &self.areas[a];
            me.article
                || (!me.class.is_empty()
                    && self.inside(me).nth(1).is_some()
                    && self.areas.iter().enumerate().any(|(b, o)| b != a && o.parent == me.parent && o.class == me.class && self.inside(o).next().is_some()))
        })?;
        self.inside(&self.areas[unit]).last().map(|l| l + 1)
    }

    fn seen(&self, i: usize, view: &Rect) -> bool {
        self.blocks[i].rect.is_some_and(|r| r.within(view).is_some())
    }

    /// A piece of the longest text in view, which is surely in the part people read.
    pub fn landmark(&self, view: &Rect) -> Option<&E> {
        let b = (0..self.blocks.len()).filter(|&i| self.seen(i, view)).map(|i| &self.blocks[i]).max_by_key(|b| b.text.len())?;
        b.spans.first().map(|s| &s.1)
    }

    /// What to read: which blocks, and the block and byte to start from. `picked` is where the
    /// user pointed. Otherwise it is the first text in view, and none if nothing is. An article in
    /// a browser is read to its end; in other apps, where there may be no end, reading goes to the
    /// bottom of the window and finishes the message it is in.
    pub fn choose(&self, view: &Rect, picked: Option<(usize, usize)>, browser: bool) -> Option<(Vec<bool>, (usize, usize))> {
        let seen = |i: usize| self.seen(i, view);
        let wanted = picked.map(|p| p.0);
        let mut keep = if browser { self.keep(wanted) } else { self.keep_seen(wanted, &seen) };
        if browser && picked.is_none() && !(0..keep.len()).any(|i| keep[i] && seen(i)) {
            // Looking at something else on the page, such as the comments.
            keep = self.keep_seen(None, &seen);
        }
        let start = picked.or_else(|| {
            let rects: Vec<Option<Rect>> = self.blocks.iter().zip(&keep).map(|(b, k)| b.rect.filter(|_| *k)).collect();
            let i = first_in_view(&rects, view)?;
            // Under way already: start about where it comes into view.
            let r = rects[i]?;
            let hidden = ((view.y - r.y) / r.h).clamp(0.0, 1.0);
            Some((i, if r.y >= view.y - 4.0 { 0 } else { (hidden * self.blocks[i].text.len() as f64) as usize }))
        })?;
        if !browser {
            let last = (start.0..keep.len()).rev().find(|&i| keep[i] && seen(i)).unwrap_or(start.0);
            let from = if picked.is_some() { start.0 } else { last };
            let end = self.unit_end(from).unwrap_or(last + 1);
            keep.iter_mut().enumerate().for_each(|(i, k)| *k &= i >= start.0 && i < end);
        }
        Some((keep, start))
    }

    /// Which blocks are the article. Everything is kept when
    /// there is no article to speak of, or when the filter would lose `wanted`, which the user
    /// pointed at.
    fn keep(&self, wanted: Option<usize>) -> Vec<bool> {
        // Chats have short paragraphs; articles are found better without them.
        [(80, 7), (25, 7)].into_iter().find_map(|m| self.keep_from(wanted, &|_| true, m)).unwrap_or_else(|| vec![true; self.blocks.len()])
    }

    /// The same, judged by what is in view. Nearly all of that belongs, however short: in a chat
    /// one long reply must not push out the messages around it.
    fn keep_seen(&self, wanted: Option<usize>, seen: &dyn Fn(usize) -> bool) -> Vec<bool> {
        self.keep_from(wanted, seen, (25, 9)).unwrap_or_else(|| vec![true; self.blocks.len()])
    }

    /// `least` is how long prose is, `most` how many tenths of it the article must hold.
    fn keep_from(&self, wanted: Option<usize>, count: &dyn Fn(usize) -> bool, (least, most): (usize, usize)) -> Option<Vec<bool>> {
        let Page { blocks, areas } = self;
        let size: Vec<usize> = blocks.iter().enumerate().map(|(i, b)| if count(i) && is_prose(b, least) { b.text.len() } else { 0 }).collect();
        let prose = |a: &Area| self.inside(a).map(|i| size[i]).sum::<usize>();
        let total: usize = size.iter().sum();
        if total == 0 {
            return None;
        }
        let scored: Vec<(&Area, usize)> = areas.iter().map(|a| (a, prose(a))).collect();
        let body = scored
            .iter()
            .filter(|(a, p)| a.article && p * 10 >= total * 4)
            .max_by_key(|(_, p)| *p)
            .or_else(|| scored.iter().filter(|(a, p)| a.main && p * 10 >= total * 5).max_by_key(|(_, p)| *p))
            // Otherwise the tightest box that still holds most of the prose.
            .or_else(|| scored.iter().filter(|(a, p)| p * 10 >= total * most && blocks.iter().filter(|b| b.order >= a.start && b.order <= a.end).count() > 1).min_by_key(|(a, _)| a.end - a.start))
            .map(|(a, _)| (a.start, a.end))
            .unwrap_or((0, usize::MAX));
        // A "noisy" name on a box holding a good part of the text is a wrong guess.
        let noise: Vec<(usize, usize)> = scored.iter().filter(|(a, p)| a.noisy && p * 2 < total).map(|(a, _)| (a.start, a.end)).collect();
        // The title often sits above the article body.
        let title = blocks.iter().rposition(|b| b.order < body.0 && b.kind == Kind::Heading);
        let title = title.filter(|_| blocks.iter().find(|b| b.order >= body.0).is_some_and(|b| b.kind != Kind::Heading));

        let mut dead = false;
        let mut keep: Vec<bool> = blocks
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if Some(i) == title {
                    return true;
                }
                if b.order < body.0 || b.order > body.1 || noise.iter().any(|(s, e)| b.order >= *s && b.order <= *e) {
                    return false;
                }
                if b.kind == Kind::Heading {
                    dead = dead_heading(&b.text);
                }
                let linky = b.kind == Kind::Body && b.links * 10 > b.text.len() * 6 && b.text.len() < 200;
                !dead && !linky && !dead_line(&b.text)
            })
            .collect();
        if wanted.is_some_and(|w| !keep[w]) {
            return Some(vec![true; blocks.len()]);
        }
        // A heading with nothing under it.
        for i in (0..keep.len()).rev() {
            if keep[i] && blocks[i].kind != Kind::Heading {
                break;
            }
            keep[i] = false;
        }
        Some(keep)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    type N = Node<u32>;
    fn article(root: &N, wanted: impl Fn(&Block<u32>) -> bool) -> Vec<Block<u32>> {
        let p = Page::new(root);
        let keep = p.keep(p.blocks.iter().position(wanted));
        p.blocks.into_iter().zip(keep).filter(|b| b.1).map(|b| b.0).collect()
    }
    fn n(role: &str, sub: &str, class: &str, kids: Vec<N>) -> N {
        Node { role: role.into(), subrole: sub.into(), class: class.into(), text: String::new(), el: None, rect: None, kids }
    }
    fn t(s: &str) -> N {
        Node { role: "AXStaticText".into(), subrole: String::new(), class: String::new(), text: s.into(), el: Some(s.len() as u32), rect: None, kids: vec![] }
    }
    fn p(s: &str) -> N {
        n("AXGroup", "", "", vec![t(s)])
    }
    fn h(s: &str) -> N {
        n("AXHeading", "", "", vec![t(s)])
    }
    fn a(s: &str) -> N {
        n("AXLink", "", "", vec![t(s)])
    }
    const P1: &str = "The first paragraph has plenty of words in it so that it counts as real prose on the page.";
    const P2: &str = "The second paragraph also has plenty of words in it so that it too counts as real prose here.";
    fn texts(root: N) -> Vec<String> {
        article(&root, |_| false).into_iter().map(|b| b.text).collect()
    }

    #[test]
    fn keeps_article_drops_furniture() {
        let page = n("AXWebArea", "", "", vec![
            n("AXGroup", "", "topbar", vec![a("Home"), a("World")]),
            h("Quake hits city"),
            n("AXGroup", "", "story has-sidebar", vec![
                p(P1),
                n("AXGroup", "", "ad-slot", vec![p("Buy this wonderful mattress today and sleep better than you ever have before, guaranteed.")]),
                p("Advertisement"),
                p(P2),
                p("Sign up for our morning newsletter"),
                n("AXList", "", "", vec![n("AXGroup", "", "", vec![a("Ten other stories you should read")])]),
                h("Related articles"),
                p("Something else entirely"),
            ]),
            n("AXGroup", "", "footer", vec![p("© 2026 News Corp")]),
        ]);
        assert_eq!(texts(page), ["Quake hits city", P1, P2]);
    }
    #[test]
    fn joins_inline_pieces_and_drops_footnotes() {
        let page = n("AXWebArea", "", "", vec![n("AXGroup", "", "", vec![
            t("The "), a("quick brown fox"), t(" jumped"),
            n("AXGroup", "AXSuperscriptStyleGroup", "", vec![a("[12]")]),
            t(" over the "), n("AXGroup", "AXStrongStyleGroup", "", vec![t("lazy")]), t(" dog, and kept on running for a good long while."),
        ])]);
        let b = article(&page, |_| false);
        assert_eq!(b[0].text, "The quick brown fox jumped over the lazy dog, and kept on running for a good long while.");
        assert!(b[0].spans.iter().all(|(o, _)| b[0].text.is_char_boundary(*o)));
        assert_eq!(b[0].spans[1].0, 4);
    }
    #[test]
    fn starts_where_the_reader_is() {
        let view = Rect { x: 0.0, y: 100.0, w: 800.0, h: 600.0 };
        let at = |y: f64, h: f64| Some(Rect { x: 50.0, y, w: 500.0, h });
        // Scrolled down: what is above stays unread, and so does a paragraph half out of view.
        assert_eq!(first_in_view(&[at(-900.0, 80.0), at(60.0, 90.0), at(170.0, 80.0), at(900.0, 80.0)], &view), Some(2));
        // At the top of the page, the title.
        assert_eq!(first_in_view(&[at(120.0, 40.0), at(170.0, 80.0)], &view), Some(0));
        // One huge paragraph, already under way.
        assert_eq!(first_in_view(&[at(-900.0, 3000.0)], &view), Some(0));
        // In a panel off to the side, or without a place at all.
        assert_eq!(first_in_view(&[Some(Rect { x: 2000.0, y: 200.0, w: 100.0, h: 50.0 }), None], &view), None);
    }
    /// Stacks the paragraphs 100 apart, the first at `y`.
    fn laid_out(mut page: Page<u32>, y: f64) -> Page<u32> {
        for (i, b) in page.blocks.iter_mut().enumerate() {
            b.rect = Some(Rect { x: 50.0, y: y + 100.0 * i as f64, w: 500.0, h: 80.0 });
        }
        page
    }
    fn chosen(page: &Page<u32>, picked: Option<(usize, usize)>, browser: bool) -> Option<(Vec<usize>, (usize, usize))> {
        let view = Rect { x: 0.0, y: 0.0, w: 800.0, h: 300.0 };
        let (k, at) = page.choose(&view, picked, browser)?;
        Some(((0..k.len()).filter(|&i| k[i]).collect(), at))
    }
    #[test]
    fn chooses_what_to_read() {
        let story = || Page::new(&n("AXWebArea", "", "", vec![n("AXGroup", "", "story", [P1, P2, P1, P2, P1, P2].map(p).into())]));
        // Scrolled two paragraphs down: a browser goes on to the end, an app to the window's.
        let page = laid_out(story(), -200.0);
        assert_eq!(chosen(&page, None, true), Some((vec![0, 1, 2, 3, 4, 5], (2, 0))));
        assert_eq!(chosen(&page, None, false), Some((vec![2, 3, 4], (2, 0))));
        // A picked word wins over the top of the window.
        assert_eq!(chosen(&page, Some((3, 10)), true).unwrap().1, (3, 10));
        assert_eq!(chosen(&page, Some((3, 10)), false), Some((vec![3, 4], (3, 10))));
        // Nothing in view, nothing read.
        assert_eq!(chosen(&laid_out(story(), 5000.0), None, true), None);
        assert_eq!(chosen(&story(), None, true), None);
        // A paragraph taller than the window starts part way in.
        let mut page = laid_out(story(), 5000.0);
        page.blocks[1].rect = Some(Rect { x: 0.0, y: -500.0, w: 500.0, h: 1000.0 });
        assert_eq!(chosen(&page, None, true).unwrap().1, (1, P2.len() / 2));
        // Scrolled down to the comments, those are read.
        let page = Page::new(&n("AXWebArea", "", "", vec![
            n("AXGroup", "AXDocumentArticle", "", [P1, P2, P1, P2, P1].map(p).into()),
            n("AXGroup", "", "thread", vec![p("I disagree with all of this, and I will now explain why at length to everyone here.")]),
        ]));
        assert_eq!(chosen(&laid_out(page, -500.0), None, true).unwrap().1, (5, 0));
    }
    #[test]
    fn what_is_on_screen_decides() {
        // A chat: a long old message far above, and a short exchange in view.
        let old = P1.repeat(20);
        let msg = |t: Vec<N>| n("AXGroup", "", "message", t);
        let page = Page::new(&n("AXWebArea", "", "", vec![
            n("AXGroup", "", "list", vec![a("An older chat with a long name in the side list")]),
            n("AXGroup", "", "log", vec![
                msg(vec![p(&old), p(&old)]),
                msg(vec![p("Can you look at the build for me please?")]),
                msg(vec![p(P1), p(P2), p("And that is the last of it, below the fold.")]),
                msg(vec![p("Thanks, that worked very well indeed.")]),
            ]),
        ]));
        let at = |s: &str| page.blocks.iter().position(|b| b.text == s).unwrap();
        let (ask, one, two) = (at("Can you look at the build for me please?"), at(P1), at(P2));
        let seen = page.keep_seen(None, &|i| i == 0 || i == ask || i == one || i == two);
        assert!(!seen[0], "side list");
        assert!(seen[ask] && seen[one] && seen[two]);
        // The reply is read to its end, past the bottom of the window, and no further.
        assert_eq!(page.unit_end(two), Some(at("And that is the last of it, below the fold.") + 1));
        // Paragraphs of an article are not messages.
        let page = Page::new(&n("AXWebArea", "", "", vec![n("AXGroup", "", "story", vec![p(P1), p(P2)])]));
        assert_eq!(page.unit_end(0), None);
    }
    #[test]
    fn article_beats_comments() {
        let page = n("AXWebArea", "", "", vec![
            n("AXGroup", "AXDocumentArticle", "", vec![h("Title"), p(P1), p(P2)]),
            n("AXGroup", "", "thread", vec![p("I disagree with all of this, and I will now explain why at considerable length to everyone.")]),
        ]);
        assert_eq!(texts(page), ["Title", P1, P2]);
    }
    #[test]
    fn a_misnamed_wrapper_is_not_noise() {
        assert_eq!(texts(n("AXWebArea", "", "", vec![n("AXGroup", "", "newsletter-page", vec![h("Issue 5"), p(P1), p(P2)])])), ["Issue 5", P1, P2]);
    }
    #[test]
    fn inline_code_and_superscripts() {
        let code = |s: &str| n("AXGroup", "AXCodeStyleGroup", "", vec![t(s)]);
        let sup = |s: &str| n("AXGroup", "AXSuperscriptStyleGroup", "", if s.is_empty() { vec![] } else { vec![t(s)] });
        let out = |kids: Vec<N>| Page::new(&n("AXWebArea", "", "", kids)).blocks.into_iter().map(|b| b.text).collect::<Vec<_>>();
        // Paragraph-initial inline code stays; a standalone single-line code block is still skipped.
        assert_eq!(out(vec![n("AXGroup", "", "", vec![code("AudioQueueDispose"), t(" frees the queue.")])]), ["AudioQueueDispose frees the queue."]);
        assert_eq!(out(vec![n("AXGroup", "", "", vec![code("cargo build --release")])]), Vec::<String>::new());
        assert_eq!(out(vec![n("AXGroup", "", "", vec![t("Run "), code("cargo test"), t(" now.")])]), ["Run cargo test now."]);
        // Powers stay, empty superscripts and plain numeric footnotes go.
        assert_eq!(out(vec![n("AXGroup", "", "", vec![t("About 10"), sup("6"), t(" and x"), sup("2"), t(" end."), sup("1"), sup("")])]), ["About 10 to the power of 6 and x to the power of 2 end."]);
        assert_eq!(out(vec![n("AXGroup", "", "", vec![t("This claim"), sup("2"), t(" holds on the 1"), sup("st"), t(" try.")])]), ["This claim holds on the 1st try."]);
    }
    #[test]
    fn pointing_at_filtered_text_still_works() {
        let page = n("AXWebArea", "", "", vec![p(P1), p(P2), h("Comments"), p("nice post")]);
        assert_eq!(article(&page, |b| b.text == "nice post").len(), 4);
    }
}