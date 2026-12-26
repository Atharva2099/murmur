//! A web article as plain data: what the page's script found, checked again here as untrusted, then
//! turned into sentences, a page of our own and sections. No AppKit and no WebKit, so all of it is
//! tested on invented data. Nothing here ever keeps or writes a site's own HTML.

use crate::layout::{self, Anchor, Kind, Output, Page, Reason, Removed, Sentence};
use crate::reader::Pos;
use crate::sections::{self, Section};
use crate::text;
use serde_json::{Map, Value, json};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;

/// The version of article.json written.
pub const VERSION: u64 = 1;
/// The stylesheet the reading view serves under the `murmur-article:` scheme.
pub const CSS: &str = include_str!("article.css");

// The most that is taken from one page. Past these the rest is dropped.
const BLOCKS: usize = 20_000;
const CHARS: usize = 5_000_000;
const IMAGES: usize = 200;
const RUNS: usize = 200_000;
const ROWS: usize = 500;
const CELLS: usize = 50;
const NODES: usize = 200_000;
const DEEP: usize = 30;
/// The longest address kept, in bytes.
const ADDRESS: usize = 2000;
/// The longest title, byline and the like, in characters.
const FIELD: usize = 1500;

/// The MathML elements drawn, all without attributes.
const MATHML: [&str; 20] = [
    "math", "mrow", "mi", "mn", "mo", "mtext", "mspace", "ms", "msup", "msub", "msubsup", "mfrac", "msqrt", "mroot", "mover", "munder", "munderover", "mtable", "mtr", "mtd",
];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Article {
    pub url: String,
    pub title: String,
    pub byline: String,
    pub site: String,
    pub published: String,
    pub lang: String,
    /// The lead picture: its file in the article's folder, empty if there is none.
    pub lead: String,
    /// Where the lead picture is on the web. Used while fetching, never saved.
    pub lead_src: String,
    /// The page says, or shows, that the rest is behind a wall.
    pub maybe_cut: bool,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading { level: u8, runs: Vec<Run> },
    Paragraph { runs: Vec<Run> },
    /// A paragraph set small: the caption of a table or a figure of words, or with `label` the
    /// name over a part of one.
    Note { label: bool, runs: Vec<Run> },
    Item { depth: u8, number: Option<u32>, runs: Vec<Run> },
    Quote { depth: u8, runs: Vec<Run> },
    Code { text: String },
    Image(Picture),
    Table { rows: Vec<Row> },
    Maths { maths: Maths },
    Rule,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Picture {
    /// Our own name for the file, empty if it could not be had.
    pub file: String,
    /// Where it is on the web. Used while fetching, never saved.
    pub src: String,
    pub alt: String,
    pub w: u32,
    pub h: u32,
    pub caption: Vec<Run>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub header: bool,
    pub cells: Vec<Vec<Run>>,
    /// How many columns and rows each cell covers and how it is aligned (`r`, `c` or nothing):
    /// empty when none of them differs from a plain cell.
    pub shape: Vec<(u8, u8, &'static str)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    /// What is shown; for maths, its plain-text form.
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub sup: bool,
    pub sub: bool,
    pub href: Option<String>,
    pub maths: Option<Maths>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Maths {
    Tex(String),
    Tree { node: Node, text: String },
}

impl Maths {
    pub fn text(&self) -> &str {
        match self {
            Maths::Tex(t) => t,
            Maths::Tree { text, .. } => text,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub tag: &'static str,
    pub text: String,
    pub kids: Vec<Node>,
}

// ---- Addresses ----

#[derive(Debug, PartialEq)]
pub struct Link {
    /// What is loaded, and what an article is known by.
    pub url: String,
    /// It was given as http and is asked for as https.
    pub upgraded: bool,
}

/// One pasted link made fit to load. `local` also lets through http on this Mac itself, which only
/// the developer command asks for.
pub fn normalise(input: &str, local: bool) -> Result<Link, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("Paste a link to an article.".into());
    }
    if s.len() > ADDRESS || s.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '<' | '>' | '"') || hidden(c)) {
        return Err("That is not one link.".into());
    }
    let (scheme, rest) = match s.split_once("://") {
        Some((a, b)) if !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) => (a.to_ascii_lowercase(), b),
        _ => {
            // "mailto:", "javascript:" and the like; "example.com:8080" is a host and port.
            let head = s.split(['/', '?', '#']).next().unwrap_or("");
            if head.split_once(':').is_some_and(|(_, after)| after.is_empty() || !after.bytes().all(|b| b.is_ascii_digit())) {
                return Err("Only web links can be added.".into());
            }
            (String::new(), s.strip_prefix("//").unwrap_or(s))
        }
    };
    if !matches!(scheme.as_str(), "" | "http" | "https") {
        return Err("Only web links can be added.".into());
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err("Links with a user name or password in them are not accepted.".into());
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or(("", ""), |(h, p)| (h, p.strip_prefix(':').unwrap_or(p))),
        None => authority.split_once(':').unwrap_or((authority, "")),
    };
    let bracketed = authority.starts_with('[');
    let host = host.to_lowercase();
    let host = host.trim_end_matches('.');
    let fine = |c: char| c.is_alphanumeric() || c == '-' || c == '.' || c == '_' || (bracketed && c == ':');
    if host.is_empty() || !host.chars().all(fine) || !port.bytes().all(|b| b.is_ascii_digit()) || port.len() > 5 {
        return Err("That link has no usable host name.".into());
    }
    // Digits of other scripts and full-width letters are turned into the plain ones later.
    if host.chars().any(|c| (c.is_numeric() && !c.is_ascii()) || ('\u{ff00}'..='\u{ffef}').contains(&c)) {
        return Err("That link has no usable host name.".into());
    }
    let here = this_mac(host);
    if (here && !local) || (!here && !bracketed && !host.contains('.')) {
        return Err("That link has no usable host name.".into());
    }
    let plain_http = here && local && scheme != "https";
    let scheme_out = if plain_http { "http" } else { "https" };
    let port = match port {
        "" => String::new(),
        "80" if scheme == "http" => String::new(),
        "443" => String::new(),
        p => format!(":{p}"),
    };
    let host = if bracketed { format!("[{host}]") } else { host.to_string() };
    // The fragment and the trackers say nothing about which article it is.
    let tail = tail.split('#').next().unwrap_or("");
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    let tracker = |p: &str| {
        let name = p.split('=').next().unwrap_or("").to_ascii_lowercase();
        name.starts_with("utm_") || matches!(name.as_str(), "fbclid" | "gclid")
    };
    let query: Vec<&str> = query.split('&').filter(|p| !p.is_empty() && !tracker(p)).collect();
    let path = if path.is_empty() { "/" } else { path };
    let query = if query.is_empty() { String::new() } else { format!("?{}", query.join("&")) };
    Ok(Link { url: format!("{scheme_out}://{host}{port}{path}{query}"), upgraded: scheme == "http" && !plain_http })
}

/// Whether a picture's address is one for a server out in the world: https, with a full host name,
/// and not an address of this Mac or of a network at home. What a name resolves to is not looked at.
pub fn public_https(address: &str) -> bool {
    if !address.starts_with("https://") {
        return false;
    }
    let Ok(link) = normalise(address, false) else { return false };
    let authority = link.url.trim_start_matches("https://").split(['/', '?']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    let home = |a: Ipv4Addr| a.is_private() || a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64;
    if let Ok(a) = host.parse::<Ipv6Addr>() {
        return a.segments()[0] & 0xfe00 != 0xfc00 && !a.to_ipv4().is_some_and(home);
    }
    !ipv4(host).is_some_and(home) && !host.ends_with(".local") && !host.ends_with(".internal")
}

/// Whether a host means this Mac, or no more than the wire it is on: loopback, unspecified and
/// link-local, however the address is written. Addresses on the local network are not.
fn this_mac(host: &str) -> bool {
    let near = |a: Ipv4Addr| a.is_loopback() || a.octets()[0] == 0 || a.is_link_local();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    if let Ok(a) = host.parse::<Ipv6Addr>() {
        let linked = a.segments()[0] & 0xffc0 == 0xfe80;
        // `to_ipv4` takes both ::ffff:a.b.c.d and ::a.b.c.d.
        return a.is_loopback() || a.is_unspecified() || linked || a.to_ipv4().is_some_and(near);
    }
    ipv4(host).is_some_and(near)
}

/// An IPv4 address in any of the old ways of writing one, as the system reads it: one to four
/// parts, each decimal, 0x hex or 0 octal, the last filling what is left.
fn ipv4(host: &str) -> Option<Ipv4Addr> {
    let part = |p: &str| match p.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(if hex.is_empty() { "0" } else { hex }, 16).ok(),
        None if p.len() > 1 && p.starts_with('0') => u64::from_str_radix(&p[1..], 8).ok(),
        None => p.parse().ok(),
    };
    let parts: Vec<u64> = host.split('.').map(part).collect::<Option<_>>()?;
    let (&last, first) = parts.split_last()?;
    if first.len() > 3 || first.iter().any(|&p| p > 255) || last >= 1 << (8 * (4 - first.len())) {
        return None;
    }
    let high: u64 = first.iter().enumerate().map(|(i, &p)| p << (24 - 8 * i)).sum();
    Some(Ipv4Addr::from(u32::try_from(high + last).ok()?))
}

// ---- Reading what was found, or what was saved ----

/// Characters that hide, reorder or break text, never kept.
pub fn hidden(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{061c}' | '\u{feff}' | '\u{e000}' | '\u{e001}' | '\u{fff9}'..='\u{fffb}')
}

struct Budget {
    chars: usize,
    runs: usize,
    images: usize,
    nodes: usize,
}

impl Budget {
    /// A string without what hides or reorders; `lines` keeps line breaks and tabs, for code.
    fn string(&mut self, v: Option<&Value>, lines: bool) -> String {
        let s = v.and_then(Value::as_str).unwrap_or("");
        let out: String = s
            .chars()
            .filter(|&c| !hidden(c) && c != '\r')
            .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { if lines && matches!(c, '\n' | '\t') { c } else { ' ' } } else { c })
            .take(self.chars)
            .collect();
        self.chars -= out.chars().count();
        out
    }

    fn field(&mut self, v: Option<&Value>) -> String {
        let s = self.string(v, false);
        s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(FIELD).collect()
    }

    fn runs(&mut self, v: Option<&Value>) -> Vec<Run> {
        let mut out = vec![];
        for r in v.and_then(Value::as_array).into_iter().flatten() {
            if self.runs == 0 {
                break;
            }
            self.runs -= 1;
            let on = |k: &str| r.get(k).is_some_and(|v| v.as_u64() == Some(1) || v.as_bool() == Some(true));
            let maths = r.get("m").and_then(|m| self.maths(m));
            let text = match &maths {
                Some(m) => m.text().to_string(),
                None => self.string(r.get("x"), false),
            };
            if text.is_empty() {
                continue;
            }
            let href = r.get("a").and_then(Value::as_str).filter(|a| web_address(a)).map(String::from);
            out.push(Run { text, bold: on("b"), italic: on("i"), code: on("c"), sup: on("sup"), sub: on("sub"), href, maths });
        }
        // Nothing but space is nothing.
        if out.iter().all(|r| r.text.trim().is_empty()) {
            out.clear();
        }
        out
    }

    fn maths(&mut self, v: &Value) -> Option<Maths> {
        let line = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(node) = v.get("ml").and_then(|n| self.node(n, 0)).filter(|n| n.tag == "math") {
            let mut text = line(self.string(v.get("x"), false));
            if text.is_empty() {
                text = "equation".into();
            }
            return Some(Maths::Tree { node, text });
        }
        let tex = line(self.string(v.get("tex"), false));
        (!tex.is_empty()).then_some(Maths::Tex(tex))
    }

    fn node(&mut self, v: &Value, depth: usize) -> Option<Node> {
        let tag = v.get("g").and_then(Value::as_str)?;
        let tag = *MATHML.iter().find(|&&t| t == tag)?;
        if depth > DEEP || self.nodes == 0 {
            return None;
        }
        self.nodes -= 1;
        let kids = v.get("k").and_then(Value::as_array).into_iter().flatten().filter_map(|k| self.node(k, depth + 1)).collect();
        Some(Node { tag, text: self.string(v.get("x"), false), kids })
    }
}

/// An http or https address with nothing odd in it.
pub fn web_address(a: &str) -> bool {
    let low = a.get(..8).unwrap_or(a).to_ascii_lowercase();
    a.len() <= ADDRESS && (low.starts_with("http://") || low.starts_with("https://")) && !a.chars().any(|c| c.is_whitespace() || c.is_control() || hidden(c))
}

/// A picture's file as we name them: a number and a kind, and nothing else.
pub fn good_image(name: &str) -> bool {
    name.split_once('.').is_some_and(|(n, kind)| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()) && ["png", "jpg", "gif", "webp", "avif", "svg"].contains(&kind))
}

/// An article from the page's JSON, or from article.json. Both are untrusted: unknown things are
/// dropped, everything is capped, and a picture's file must be a name of ours.
pub fn read(v: &Value) -> Article {
    let mut b = Budget { chars: CHARS, runs: RUNS, images: IMAGES, nodes: NODES };
    let file = |v: Option<&Value>| v.and_then(Value::as_str).filter(|f| good_image(f)).unwrap_or("").to_string();
    let source = |v: Option<&Value>| v.and_then(Value::as_str).filter(|a| web_address(a)).unwrap_or("").to_string();
    let mut a = Article {
        url: source(v.get("url")),
        title: b.field(v.get("title")),
        byline: b.field(v.get("byline")),
        site: b.field(v.get("site")),
        published: b.field(v.get("published")),
        lang: b.field(v.get("lang")).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(20).collect(),
        lead: file(v.get("lead")),
        lead_src: source(v.get("leadSrc")),
        maybe_cut: v.get("cut").and_then(Value::as_bool) == Some(true),
        blocks: vec![],
    };
    for x in v.get("blocks").and_then(Value::as_array).into_iter().flatten() {
        if a.blocks.len() >= BLOCKS || b.chars == 0 {
            break;
        }
        let number = |k: &str| x.get(k).and_then(Value::as_u64).unwrap_or(0);
        let depth = number("d").min(8) as u8;
        let block = match x.get("t").and_then(Value::as_str).unwrap_or("") {
            "h" => Block::Heading { level: number("l").clamp(1, 6) as u8, runs: b.runs(x.get("r")) },
            "p" => match x.get("as").and_then(Value::as_str) {
                Some(class @ ("cap" | "label")) => Block::Note { label: class == "label", runs: b.runs(x.get("r")) },
                _ => Block::Paragraph { runs: b.runs(x.get("r")) },
            },
            "li" => Block::Item { depth, number: x.get("n").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()), runs: b.runs(x.get("r")) },
            "q" => Block::Quote { depth, runs: b.runs(x.get("r")) },
            "code" => Block::Code { text: b.string(x.get("x"), true).trim_matches('\n').trim_end().to_string() },
            "img" if b.images > 0 => {
                b.images -= 1;
                let size = |k: &str| number(k).min(20_000) as u32;
                Block::Image(Picture { file: file(x.get("f")), src: source(x.get("u")), alt: b.field(x.get("alt")), w: size("w"), h: size("h"), caption: b.runs(x.get("c")) })
            }
            "table" => {
                let mut rows = vec![];
                for r in x.get("rows").and_then(Value::as_array).into_iter().flatten().take(ROWS) {
                    let cells: Vec<Vec<Run>> = r.get("c").and_then(Value::as_array).into_iter().flatten().take(CELLS).map(|c| b.runs(Some(c))).collect();
                    if cells.iter().any(|c| !c.is_empty()) {
                        let mut shape: Vec<_> = r.get("s").and_then(Value::as_array).into_iter().flatten().take(cells.len()).map(cell_shape).collect();
                        if shape.iter().all(|s| *s == (1, 1, "")) {
                            shape.clear();
                        }
                        rows.push(Row { header: r.get("h").and_then(Value::as_bool) == Some(true), cells, shape });
                    }
                }
                Block::Table { rows }
            }
            "math" => match x.get("m").and_then(|m| b.maths(m)) {
                Some(maths) => Block::Maths { maths },
                None => continue,
            },
            "hr" => Block::Rule,
            _ => continue,
        };
        let empty = match &block {
            Block::Heading { runs, .. } | Block::Paragraph { runs } | Block::Note { runs, .. } | Block::Item { runs, .. } | Block::Quote { runs, .. } => runs.is_empty(),
            Block::Code { text } => text.is_empty(),
            Block::Table { rows } => rows.is_empty(),
            Block::Image(p) => p.file.is_empty() && p.src.is_empty() && p.alt.is_empty() && p.caption.is_empty(),
            _ => false,
        };
        if !empty {
            a.blocks.push(block);
        }
    }
    // A button to pass the article on, left at its end, is not part of it.
    while let Some(Block::Paragraph { runs } | Block::Heading { runs, .. } | Block::Item { runs, .. }) = a.blocks.last() {
        let text = runs.iter().map(|r| r.text.as_str()).collect::<String>().trim().to_ascii_lowercase();
        if !["share", "subscribe", "leave a comment", "share this post"].contains(&text.as_str()) {
            break;
        }
        a.blocks.pop();
    }
    // "Title | Site": the site is shown on its own. And a byline that is only a heading to one.
    for mark in [" | ", " - ", " \u{2013} ", " \u{2014} "] {
        if let Some(t) = a.title.strip_suffix(&a.site).and_then(|t| t.strip_suffix(mark)).filter(|t| !a.site.is_empty() && !t.is_empty()) {
            a.title = t.to_string();
        }
    }
    if a.byline.to_lowercase().starts_with("about ") {
        a.byline.clear();
    }
    // A first heading that only repeats the title.
    if let Some(Block::Heading { runs, .. }) = a.blocks.first() {
        let same = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        if same(&runs.iter().map(|r| r.text.as_str()).collect::<String>()) == same(&a.title) {
            a.blocks.remove(0);
        }
    }
    a
}

fn runs_json(runs: &[Run]) -> Value {
    let one = |r: &Run| {
        let mut m = Map::new();
        match &r.maths {
            Some(maths) => m.insert("m".into(), maths_json(maths)),
            None => m.insert("x".into(), r.text.as_str().into()),
        };
        for (key, on) in [("b", r.bold), ("i", r.italic), ("c", r.code), ("sup", r.sup), ("sub", r.sub)] {
            if on {
                m.insert(key.into(), 1.into());
            }
        }
        if let Some(a) = &r.href {
            m.insert("a".into(), a.as_str().into());
        }
        Value::Object(m)
    };
    Value::Array(runs.iter().map(one).collect())
}

fn maths_json(m: &Maths) -> Value {
    fn node(n: &Node) -> Value {
        json!({"g": n.tag, "x": n.text, "k": n.kids.iter().map(node).collect::<Vec<_>>()})
    }
    match m {
        Maths::Tex(t) => json!({"tex": t}),
        Maths::Tree { node: n, text } => json!({"ml": node(n), "x": text}),
    }
}

/// article.json, written from the checked data.
pub fn json(a: &Article) -> Value {
    let blocks: Vec<Value> = a
        .blocks
        .iter()
        .map(|b| match b {
            Block::Heading { level, runs } => json!({"t": "h", "l": level, "r": runs_json(runs)}),
            Block::Paragraph { runs } => json!({"t": "p", "r": runs_json(runs)}),
            Block::Note { label, runs } => json!({"t": "p", "as": if *label { "label" } else { "cap" }, "r": runs_json(runs)}),
            Block::Item { depth, number, runs } => json!({"t": "li", "d": depth, "n": number, "r": runs_json(runs)}),
            Block::Quote { depth, runs } => json!({"t": "q", "d": depth, "r": runs_json(runs)}),
            Block::Code { text } => json!({"t": "code", "x": text}),
            Block::Image(p) => json!({"t": "img", "f": p.file, "alt": p.alt, "w": p.w, "h": p.h, "c": runs_json(&p.caption)}),
            Block::Table { rows } => json!({"t": "table", "rows": rows.iter().map(|r| {
                let mut row = json!({"h": r.header, "c": r.cells.iter().map(|c| runs_json(c)).collect::<Vec<_>>()});
                if !r.shape.is_empty() {
                    row["s"] = r.shape.iter().map(|s| json!([s.0, s.1, s.2])).collect();
                }
                row
            }).collect::<Vec<_>>()}),
            Block::Maths { maths } => json!({"t": "math", "m": maths_json(maths)}),
            Block::Rule => json!({"t": "hr"}),
        })
        .collect();
    json!({"v": VERSION, "url": a.url, "title": a.title, "byline": a.byline, "site": a.site, "published": a.published, "lang": a.lang, "lead": a.lead, "cut": a.maybe_cut, "blocks": blocks})
}

// ---- The text of the article ----

/// Where one stretch of the article's text belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    Title,
    Byline,
    Block(usize),
    Cell(usize, usize, usize),
}

struct Part<'a> {
    place: Place,
    /// UTF-16 offset in the article's text.
    start: usize,
    text: String,
    runs: &'a [Run],
}

/// The article as one string, a line for each stretch, and what each stretch is. Sentences and the
/// page are both made from this, so their offsets agree.
fn parts(a: &Article) -> (Vec<u16>, Vec<Part<'_>>) {
    let (mut all, mut out) = (vec![], vec![]);
    let mut add = |place, text: String, runs| {
        if text.trim().is_empty() {
            return;
        }
        let start = all.len();
        all.extend(text.encode_utf16());
        all.push(10);
        out.push(Part { place, start, text, runs });
    };
    let joined = |runs: &[Run]| runs.iter().map(|r| r.text.as_str()).collect::<String>();
    const NONE: &[Run] = &[];
    add(Place::Title, a.title.clone(), NONE);
    add(Place::Byline, a.byline.clone(), NONE);
    for (i, b) in a.blocks.iter().enumerate() {
        match b {
            Block::Heading { runs, .. } | Block::Paragraph { runs } | Block::Note { runs, .. } | Block::Item { runs, .. } | Block::Quote { runs, .. } => add(Place::Block(i), joined(runs), runs),
            Block::Code { text } => add(Place::Block(i), text.clone(), NONE),
            Block::Image(p) => add(Place::Block(i), joined(&p.caption), &p.caption),
            Block::Maths { maths } => add(Place::Block(i), maths.text().to_string(), NONE),
            Block::Table { rows } => {
                for (r, row) in rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate() {
                        add(Place::Cell(i, r, c), joined(cell), cell);
                    }
                }
            }
            Block::Rule => {}
        }
    }
    (all, out)
}

fn utf16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A raised number or sign that points to a note.
fn footnote(r: &Run) -> bool {
    let t = r.text.trim();
    let short = !t.is_empty() && t.len() <= 8;
    let marks = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || ",*†‡§–- ".contains(c));
    let bracketed = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')).is_some_and(marks);
    short && r.maths.is_none() && ((r.sup && (bracketed || (r.href.is_some() && marks(t)))) || (r.href.is_some() && bracketed))
}

/// A cell's `[columns, rows, alignment]`, held within reason.
fn cell_shape(v: &Value) -> (u8, u8, &'static str) {
    let n = |i: usize| v.get(i).and_then(Value::as_u64).unwrap_or(1).clamp(1, 50) as u8;
    let align = match v.get(2).and_then(Value::as_str) {
        Some("r") => "r",
        Some("c") => "c",
        _ => "",
    };
    (n(0), n(1), align)
}

fn plain_runs(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The article's writing: its paragraphs, items and quotes that are sentences, so that the labels
/// and values of a chart read as text do not count for anything.
fn prose(a: &Article) -> Vec<String> {
    let sentence = |t: &String| {
        let (words, long) = (t.split(' ').count(), t.chars().count());
        let end = t.trim_end_matches(['"', '\u{201d}', '\u{300d}', '\u{300f}', '\u{ff09}', ')']);
        // Writing with few spaces in it (Chinese, Japanese, Thai) cannot be counted by words.
        let unspaced = long >= 20 && (words - 1) * 10 < long && t.chars().filter(|&c| c > '\u{24f}' && !('\u{2000}'..='\u{206f}').contains(&c)).count() * 2 > long;
        (long >= 60 && words >= 8) || (words >= 5 && end.ends_with(['.', '!', '?'])) || end.ends_with(['\u{3002}', '\u{ff01}', '\u{ff1f}']) || unspaced
    };
    let runs = a.blocks.iter().filter_map(|b| match b {
        Block::Paragraph { runs } | Block::Note { runs, .. } | Block::Item { runs, .. } | Block::Quote { runs, .. } => Some(plain_runs(runs)),
        _ => None,
    });
    runs.filter(sentence).collect()
}

/// All of an article's running text.
fn text(a: &Article) -> Vec<String> {
    let runs = a.blocks.iter().filter_map(|b| match b {
        Block::Heading { runs, .. } | Block::Paragraph { runs } | Block::Note { runs, .. } | Block::Item { runs, .. } | Block::Quote { runs, .. } => Some(plain_runs(runs)),
        _ => None,
    });
    runs.filter(|t| !t.is_empty()).collect()
}

/// Whether a second reading of the page still has the writing of the first.
pub fn keeps(first: &Article, second: &Article) -> bool {
    let mut all = prose(second);
    all.extend(second.blocks.iter().filter_map(|b| if let Block::Image(p) = b { Some(plain_runs(&p.caption)) } else { None }));
    let mut before = prose(first);
    // Nothing that counts as writing: all the text is compared.
    if before.is_empty() {
        before = text(first);
        all.extend(text(second));
    }
    let all = all.join(" ");
    let (mut total, mut kept) = (0, 0);
    for t in before {
        total += t.len();
        kept += if all.contains(&t) { t.len() } else { 0 };
    }
    !second.blocks.is_empty() && kept * 10 >= total * 9
}

/// Whether a copy fetched again has so much less than the saved one that the saved one is better.
pub fn gives_less(old: &Article, new: &Article) -> bool {
    let written = !prose(old).is_empty();
    let size = |a: &Article| if written { prose(a) } else { text(a) }.iter().map(String::len).sum::<usize>();
    (new.maybe_cut && !old.maybe_cut) || size(new) * 2 < size(old)
}

/// The text of a part as it is cut and spoken: the same length in bytes, with footnote marks
/// blanked, and maths without the signs that would be read out or end a sentence. Also where the
/// marks are.
fn plain(p: &Part) -> (String, Vec<Range<usize>>) {
    let (mut out, mut marks, mut at) = (String::with_capacity(p.text.len()), vec![], 0);
    for r in p.runs {
        if footnote(r) {
            out.extend(std::iter::repeat_n(' ', r.text.len()));
            marks.push(at..at + r.text.len());
        } else if r.maths.is_some() {
            out.extend(r.text.chars().map(|c| if "\\{}$^_&.!?".contains(c) { ' ' } else { c }));
        } else {
            out.push_str(&r.text);
        }
        at += r.text.len();
    }
    if p.runs.is_empty() {
        out = p.text.clone();
    }
    (out, marks)
}

/// The article's sentences and its one page, whose anchors are UTF-16 ranges of the whole text.
pub fn sentences(a: &Article) -> (Output, Page) {
    let (all, parts) = parts(a);
    let mut out = Output::default();
    for p in &parts {
        // Bytes to UTF-16 units, counted once: a long paragraph is asked about many times.
        let mut units = vec![0u32; p.text.len() + 1];
        let mut n = 0;
        for (i, c) in p.text.char_indices() {
            units[i] = n;
            n += c.len_utf16() as u32;
        }
        units[p.text.len()] = n;
        let at = |r: Range<usize>| Anchor { page: 1, start: p.start + units[r.start] as usize, end: p.start + units[r.end] as usize };
        let trimmed = |r: Range<usize>| {
            let s = &p.text[r.clone()];
            let start = r.start + s.len() - s.trim_start().len();
            start..start + s.trim().len()
        };
        let push = |r: Range<usize>, say: String, kind, rest, out: &mut Output| {
            let r = trimmed(r);
            if !r.is_empty() {
                out.sentences.push(Sentence { show: p.text[r.clone()].to_string(), say, kind, rest, anchors: vec![at(r)] });
            }
        };
        let block = match p.place {
            Place::Byline => continue,
            Place::Title => {
                let say = text::speakable(&p.text, &[]);
                push(0..p.text.len(), say, Kind::Heading, 0.55, &mut out);
                continue;
            }
            Place::Block(i) | Place::Cell(i, ..) => &a.blocks[i],
        };
        let stand_in = match block {
            Block::Code { .. } => Some((Kind::Code, Reason::Code, "Code.")),
            Block::Maths { .. } => Some((Kind::Equation, Reason::Equation, "Equation.")),
            _ => None,
        };
        if let Some((kind, reason, say)) = stand_in {
            out.removed.push(Removed { reason, text: p.text.clone(), at: at(0..p.text.len()) });
            push(0..p.text.len(), say.into(), kind, 0.4, &mut out);
            continue;
        }
        let heading = matches!(block, Block::Heading { .. });
        let (plain, marks) = plain(p);
        for m in &marks {
            out.removed.push(Removed { reason: Reason::FootnoteMark, text: p.text[m.clone()].to_string(), at: at(m.clone()) });
        }
        let mut ranges = if heading { vec![0..p.text.len()] } else { layout::join_initials(&plain, text::split(&plain)) };
        // A mark stays with the sentence it follows.
        for i in 0..ranges.len() {
            // The marks are in order: only the first that ends further on can follow.
            loop {
                let next = marks.partition_point(|m| m.end <= ranges[i].end);
                let Some(m) = marks.get(next).filter(|m| m.start >= ranges[i].start && plain[ranges[i].end.min(m.start)..m.start].trim().is_empty()) else { break };
                ranges[i].end = m.end;
            }
            let end = ranges[i].end;
            if let Some(next) = ranges.get_mut(i + 1) {
                next.start = next.start.max(end).min(next.end);
            }
        }
        ranges.retain(|r| !r.is_empty());
        let made = layout::spoken(&plain, ranges, p.text.len());
        let last = made.len().saturating_sub(1);
        let whole_rest = match p.place {
            Place::Cell(_, r, c) => {
                let Block::Table { rows } = block else { continue };
                if rows[r].cells[c + 1..].iter().all(Vec::is_empty) { 0.4 } else { 0.25 }
            }
            _ => 0.4,
        };
        // As for a PDF: the figure is named, then its caption is read.
        let figure = matches!(block, Block::Image(_)) && !p.text.trim_start().to_ascii_lowercase().starts_with("fig");
        for (i, (r, mut say)) in made.into_iter().enumerate() {
            if i == 0 && figure && !say.is_empty() {
                say = format!("Figure. {say}");
            }
            let rest = match () {
                _ if heading => 0.55,
                _ if i == last => whole_rest,
                _ => 0.12,
            };
            if say.is_empty() {
                out.removed.push(Removed { reason: Reason::Unspoken, text: p.text[r.clone()].to_string(), at: at(r.clone()) });
            }
            push(r, say, if heading { Kind::Heading } else { Kind::Body }, rest, &mut out);
        }
    }
    let boxes = vec![Default::default(); all.len()];
    (out, Page { number: 1, width: 0.0, height: 0.0, text: all, boxes, dropped: 0, small: vec![] })
}

/// A word for the block each sentence is in, for the developer command.
pub fn block_names(a: &Article, out: &Output) -> Vec<&'static str> {
    let (_, parts) = parts(a);
    let name = |at: usize| match parts.get(parts.partition_point(|p| p.start <= at).wrapping_sub(1)).map(|p| p.place) {
        Some(Place::Title) => "title",
        Some(Place::Cell(..)) => "table",
        Some(Place::Block(i)) => match &a.blocks[i] {
            Block::Heading { .. } => "heading",
            Block::Item { .. } => "item",
            Block::Quote { .. } => "quote",
            Block::Code { .. } => "code",
            Block::Image(_) => "caption",
            Block::Maths { .. } => "equation",
            _ => "text",
        },
        _ => "text",
    };
    out.sentences.iter().map(|s| name(s.anchors[0].start)).collect()
}

// ---- Sections, times and progress ----

/// The headings as sections, their levels counted from 1 without gaps.
pub fn sections(a: &Article, out: &Output) -> Vec<Section> {
    let (_, parts) = parts(a);
    let found: Vec<(u8, &Part)> = parts
        .iter()
        .filter_map(|p| match p.place {
            Place::Block(i) => match a.blocks[i] {
                Block::Heading { level, .. } => Some((level, p)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let mut levels: Vec<u8> = found.iter().map(|f| f.0).collect();
    levels.sort_unstable();
    levels.dedup();
    found
        .into_iter()
        .filter(|(_, p)| {
            let next = out.sentences.partition_point(|s| s.anchors[0].start < p.start);
            out.sentences.get(next).is_some_and(|s| s.anchors[0].start < p.start + utf16(&p.text))
        })
        .map(|(level, p)| Section { title: sections::tidy(&p.text), level: levels.iter().position(|&l| l == level).map_or(1, |i| i as u8 + 1), at: Pos { page: 1, at: p.start } })
        .take(sections::MOST)
        .collect()
}

/// Minutes to listen at normal speed and to read, at least one each.
pub fn minutes(a: &Article) -> (usize, usize) {
    let (_, parts) = parts(a);
    let words: usize = parts.iter().filter(|p| !matches!(p.place, Place::Block(i) if matches!(a.blocks[i], Block::Code { .. }))).map(|p| p.text.split_whitespace().count()).sum();
    (words.div_ceil(170).max(1), words.div_ceil(230).max(1))
}

/// How far through an article a place is: the offset within its text, as it has only one page.
pub fn progress(at: usize, length: usize) -> f64 {
    (at as f64 / length.max(1) as f64).clamp(0.0, 1.0)
}

// ---- Our own page ----

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if hidden(c) || (c.is_control() && !matches!(c, '\n' | '\t')) => {}
            c => out.push(c),
        }
    }
}

fn mathml(n: &Node, out: &mut String) {
    out.push('<');
    out.push_str(n.tag);
    out.push('>');
    escape(&n.text, out);
    n.kids.iter().for_each(|k| mathml(k, out));
    out.push_str("</");
    out.push_str(n.tag);
    out.push('>');
}

fn draw_maths(m: &Maths, out: &mut String) {
    match m {
        Maths::Tex(t) => {
            out.push_str("<code class=\"tex\">");
            escape(t, out);
            out.push_str("</code>");
        }
        Maths::Tree { node, .. } => mathml(node, out),
    }
}

/// Sentences of one stretch, as byte ranges of it.
type Spans = Vec<(usize, Range<usize>)>;

/// The runs of a part, each sentence in a span inside whatever inline tags it has, so that one
/// crossing them is several spans of the same number and the nesting stays sound.
fn draw_runs(runs: &[Run], spans: &Spans, out: &mut String) {
    let mut at = 0;
    for r in runs {
        let end = at + r.text.len();
        let mut tags: Vec<&str> = vec![];
        if let Some(a) = r.href.as_deref().filter(|a| web_address(a)) {
            out.push_str("<a href=\"");
            escape(a, out);
            out.push_str("\">");
            tags.push("a");
        }
        for (on, tag) in [(r.bold, "strong"), (r.italic, "em"), (r.code, "code"), (r.sup, "sup"), (r.sub, "sub")] {
            if on {
                out.push_str(&format!("<{tag}>"));
                tags.push(tag);
            }
        }
        if let Some(m) = &r.maths {
            let n = spans.iter().find(|s| s.1.start < end && s.1.end > at);
            if let Some((n, _)) = n {
                out.push_str(&format!("<span class=\"m\" data-s=\"{n}\">"));
            }
            draw_maths(m, out);
            if n.is_some() {
                out.push_str("</span>");
            }
        } else {
            let mut here = at;
            let first = spans.partition_point(|s| s.1.end <= at);
            for (n, s) in spans[first..].iter().take_while(|s| s.1.start < end) {
                let (from, to) = (s.start.max(at), s.end.min(end));
                if from > here {
                    escape(&r.text[here - at..from - at], out);
                }
                out.push_str(&format!("<span data-s=\"{n}\">"));
                escape(&r.text[from - at..to - at], out);
                out.push_str("</span>");
                here = to;
            }
            escape(&r.text[here - at..], out);
        }
        for tag in tags.iter().rev() {
            out.push_str(&format!("</{tag}>"));
        }
        at = end;
    }
}

/// The whole page shown for an article: our elements around escaped text, no script, no inline
/// style, pictures only by our own names, and a policy that lets nothing else in.
/// The list beside the article: the top level of its headings, one level more if that is too few,
/// and nothing if it is still too few to be worth a list. Each names its place in `sections`, which
/// is all a press of it says. Outside the sentences, so never read aloud.
fn draw_contents(sections: &[Section], out: &mut String) {
    let deep = if sections.iter().filter(|s| s.level <= 1).count() < 3 { 2 } else { 1 };
    let shown: Vec<(usize, &Section)> = sections.iter().enumerate().filter(|(_, s)| s.level <= deep).collect();
    if shown.len() < 3 {
        return;
    }
    out.push_str("<nav class=\"toc\" aria-label=\"Table of Contents\"><h2><svg viewBox=\"0 0 18 18\" aria-hidden=\"true\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\"><path d=\"M7 4h9M7 9h9M7 14h9M2.5 3v3M2 8h1.5L2 10h1.5M2 12.5h1.5v3H2\"/></svg>Table of Contents</h2><ol>");
    for (i, s) in shown {
        out.push_str(&format!("<li><a href=\"#\" data-c=\"{i}\">"));
        escape(&s.title, out);
        out.push_str("</a></li>");
    }
    out.push_str("</ol></nav>\n");
}

pub fn html(a: &Article, made: &Output) -> String {
    let (_, parts) = parts(a);
    // Each part's sentences, in bytes of its text.
    // By place: looking through every part for every block would take for ever on a long one.
    let index: std::collections::HashMap<Place, &Part> = parts.iter().map(|p| (p.place, p)).collect();
    let spans = |place: Place| -> Spans {
        let Some(p) = index.get(&place).copied() else { return vec![] };
        let end = p.start + utf16(&p.text);
        // Byte offsets by UTF-16 offset, counted once.
        let mut at: Vec<usize> = Vec::with_capacity(end - p.start + 1);
        for (i, c) in p.text.char_indices() {
            at.extend(std::iter::repeat_n(i, c.len_utf16()));
        }
        let byte = |units: usize| at.get(units).copied().unwrap_or(p.text.len());
        let from = made.sentences.partition_point(|s| s.anchors[0].start < p.start);
        made.sentences[from..].iter().enumerate().take_while(|(_, s)| s.anchors[0].start < end).map(|(i, s)| (from + i, byte(s.anchors[0].start - p.start)..byte(s.anchors[0].end - p.start))).collect()
    };
    let mut out = String::from("<!DOCTYPE html>\n<html lang=\"");
    escape(&a.lang, &mut out);
    out.push_str("\"><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src murmur-article:; style-src murmur-article:\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><link rel=\"stylesheet\" href=\"murmur-article:article.css\"><title>");
    escape(&a.title, &mut out);
    out.push_str("</title></head><body>");
    draw_contents(&sections(a, made), &mut out);
    out.push_str("<article>\n");
    let simple = |place, text: &str, out: &mut String| {
        let run = [Run { text: text.to_string(), ..Default::default() }];
        draw_runs(&run, &spans(place), out);
    };
    if !a.title.trim().is_empty() {
        out.push_str("<h1 class=\"title\">");
        simple(Place::Title, &a.title, &mut out);
        out.push_str("</h1>\n");
    }
    if !a.byline.trim().is_empty() {
        out.push_str("<p class=\"byline\">");
        escape(&a.byline, &mut out);
        out.push_str("</p>\n");
    }
    // Open lists (ordered or not) and how many quotes are open.
    let mut lists: Vec<bool> = vec![];
    let mut quotes = 0;
    for (i, b) in a.blocks.iter().enumerate() {
        let (depth, ordered) = match b {
            Block::Item { depth, number, .. } => (usize::from(*depth) + 1, number.is_some()),
            _ => (0, false),
        };
        let quote = match b {
            Block::Quote { depth, .. } => usize::from(*depth) + 1,
            _ => 0,
        };
        let close = |lists: &mut Vec<bool>, out: &mut String| out.push_str(if lists.pop() == Some(true) { "</li></ol>\n" } else { "</li></ul>\n" });
        while lists.len() > depth {
            close(&mut lists, &mut out);
        }
        if depth > 0 && lists.len() == depth {
            if lists[depth - 1] == ordered {
                out.push_str("</li>\n");
            } else {
                close(&mut lists, &mut out);
            }
        }
        while quotes > quote {
            out.push_str("</blockquote>\n");
            quotes -= 1;
        }
        while lists.len() < depth {
            lists.push(ordered);
            out.push_str(if ordered { "<ol>" } else { "<ul>" });
            if lists.len() < depth {
                out.push_str("<li>");
            }
        }
        while quotes < quote {
            out.push_str("<blockquote>");
            quotes += 1;
        }
        let place = Place::Block(i);
        let s = spans(place);
        let whole = s.first().map_or(String::new(), |s| format!(" data-s=\"{}\"", s.0));
        match b {
            Block::Heading { level, runs } => {
                // The article's title is the only first heading.
                let level = (*level).clamp(2, 6);
                out.push_str(&format!("<h{level} id=\"h{i}\">"));
                draw_runs(runs, &s, &mut out);
                out.push_str(&format!("</h{level}>\n"));
            }
            Block::Paragraph { runs } | Block::Quote { runs, .. } => {
                out.push_str("<p>");
                draw_runs(runs, &s, &mut out);
                out.push_str("</p>\n");
            }
            Block::Note { label, runs } => {
                out.push_str(if *label { "<p class=\"label\">" } else { "<p class=\"caption\">" });
                draw_runs(runs, &s, &mut out);
                out.push_str("</p>\n");
            }
            Block::Item { number, runs, .. } => {
                let value = number.map_or(String::new(), |n| format!(" value=\"{n}\""));
                out.push_str(&format!("<li{value}>"));
                draw_runs(runs, &s, &mut out);
            }
            Block::Code { text } => {
                out.push_str(&format!("<pre{whole}><code>"));
                escape(text, &mut out);
                out.push_str("</code></pre>\n");
            }
            Block::Image(p) => {
                out.push_str(&format!("<figure{whole}>"));
                if good_image(&p.file) {
                    out.push_str(&format!("<img src=\"murmur-article:{}\" alt=\"", p.file));
                    escape(&p.alt, &mut out);
                    out.push('"');
                    if p.w > 0 && p.h > 0 {
                        out.push_str(&format!(" width=\"{}\" height=\"{}\"", p.w, p.h));
                    }
                    out.push('>');
                } else if !p.alt.is_empty() {
                    out.push_str("<p class=\"missing\">");
                    escape(&p.alt, &mut out);
                    out.push_str("</p>");
                }
                if !p.caption.is_empty() {
                    out.push_str("<figcaption>");
                    draw_runs(&p.caption, &s, &mut out);
                    out.push_str("</figcaption>");
                }
                out.push_str("</figure>\n");
            }
            Block::Maths { maths } => {
                out.push_str(&format!("<div class=\"equation\"{whole}>"));
                draw_maths(maths, &mut out);
                out.push_str("</div>\n");
            }
            Block::Table { rows } => {
                out.push_str("<div class=\"wide\"><table>\n");
                for (r, row) in rows.iter().enumerate() {
                    let tag = if row.header { "th" } else { "td" };
                    out.push_str("<tr>");
                    for (c, cell) in row.cells.iter().enumerate() {
                        let (across, down, align) = row.shape.get(c).copied().unwrap_or((1, 1, ""));
                        out.push_str(&format!("<{tag}"));
                        for (name, n) in [("colspan", across), ("rowspan", down)] {
                            if n > 1 {
                                out.push_str(&format!(" {name}=\"{n}\""));
                            }
                        }
                        if !align.is_empty() {
                            out.push_str(&format!(" class=\"{align}\""));
                        }
                        out.push('>');
                        draw_runs(cell, &spans(Place::Cell(i, r, c)), &mut out);
                        out.push_str(&format!("</{tag}>"));
                    }
                    out.push_str("</tr>\n");
                }
                out.push_str("</table></div>\n");
            }
            Block::Rule => out.push_str("<hr>\n"),
        }
    }
    while let Some(ordered) = lists.pop() {
        out.push_str(if ordered { "</li></ol>\n" } else { "</li></ul>\n" });
    }
    out.push_str(&"</blockquote>\n".repeat(quotes));
    out.push_str("</article></body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(blocks: Value) -> Article {
        read(&json!({"url": "https://a.example/x", "title": "A title", "byline": "By someone", "blocks": blocks}))
    }

    /// The text of the spans numbered `n`, unescaped.
    fn span_text(html: &str, n: usize) -> String {
        let (open, mut out) = (format!("<span data-s=\"{n}\">"), String::new());
        for part in html.split(&open).skip(1) {
            out.push_str(part.split("</span>").next().unwrap_or(""));
        }
        out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
    }

    #[test]
    fn links_are_made_fit_to_load() {
        let url = |s: &str| normalise(s, false).map(|l| l.url);
        assert_eq!(url("  Example.COM/a?utm_source=x&id=2&fbclid=y#part ").unwrap(), "https://example.com/a?id=2");
        assert_eq!(normalise("http://example.com", false).unwrap(), Link { url: "https://example.com/".into(), upgraded: true });
        assert_eq!(url("example.com:8080/x").unwrap(), "https://example.com:8080/x");
        assert_eq!(url("//example.com/x").unwrap(), "https://example.com/x");
        for bad in ["", "hello", "a.example b.example", "ftp://a.example", "file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "mailto:a@b.example", "https://user:pw@a.example", "https:///x", "https://", "http://127.0.0.1:8000/", "https://localhost/", "https://[::1]/", "https://a.example/\u{202e}x"] {
            assert!(url(bad).is_err(), "{bad}");
        }
        assert_eq!(normalise("http://127.0.0.1:8765/blog", true).unwrap().url, "http://127.0.0.1:8765/blog");
    }

    #[test]
    fn hostile_shapes_are_capped_and_dropped() {
        let mut deep = json!({"g": "mi", "x": "x"});
        for _ in 0..100 {
            deep = json!({"g": "mrow", "k": [deep]});
        }
        let a = read(&json!({"url": "file:///x", "title": "t\u{202e}\u{0}t", "lead": "../../x.png", "blocks": [
            {"t": "script", "x": "no"}, 5, null, {"t": "p"}, {"t": "p", "r": "no"}, {"t": "p", "r": [{"x": "   "}]},
            {"t": "img", "f": "/etc/passwd", "u": "file:///x", "alt": "a"},
            {"t": "p", "r": [{"x": "bad", "a": "javascript:alert(1)"}, {"x": " good", "a": "https://b.example/"}]},
            {"t": "math", "m": {"ml": {"g": "math", "k": [deep, {"g": "script", "x": "no"}]}, "x": "x"}},
            {"t": "h", "l": 99, "r": [{"x": "Head"}]},
        ]}));
        assert_eq!((a.url.as_str(), a.title.as_str(), a.lead.as_str()), ("", "t t", ""));
        assert_eq!(a.blocks.len(), 4);
        let named = read(&json!({"title": "Story | The Site", "site": "The Site", "byline": "About the author."}));
        assert_eq!((named.title.as_str(), named.byline.as_str()), ("Story", ""));
        assert!(matches!(&a.blocks[0], Block::Image(p) if p.file.is_empty() && p.src.is_empty()));
        assert!(matches!(&a.blocks[1], Block::Paragraph { runs } if runs[0].href.is_none() && runs[1].href.is_some()));
        assert!(matches!(a.blocks[3], Block::Heading { level: 6, .. }));
        let many = made(Value::Array(vec![json!({"t": "hr"}); BLOCKS + 10]));
        assert_eq!(many.blocks.len(), BLOCKS);
        let pictures = made(Value::Array(vec![json!({"t": "img", "alt": "a"}); IMAGES + 10]));
        assert_eq!(pictures.blocks.len(), IMAGES);
        for bad in [json!(null), json!([1]), json!("x"), json!({"blocks": {}})] {
            assert!(read(&bad).blocks.is_empty());
        }
        for (name, good) in [("0.png", true), ("12.svg", true), ("../0.png", false), ("0.exe", false), ("a.png", false), ("0000.png", false), (".png", false)] {
            assert_eq!(good_image(name), good, "{name}");
        }
    }

    #[test]
    fn the_page_is_ours_and_escaped() {
        let nasty = "<script>alert(1)</script> \"><img onerror=x> & 'q'";
        let a = read(&json!({"title": nasty, "byline": nasty, "lang": "en\"><script>", "blocks": [
            {"t": "p", "r": [{"x": nasty, "a": "https://a.example/\"><script>"}, {"x": "x", "a": "javascript:alert(1)"}]},
            {"t": "code", "x": nasty}, {"t": "img", "alt": nasty, "c": [{"x": nasty}]},
            {"t": "table", "rows": [{"c": [[{"x": nasty}]]}]},
            {"t": "math", "m": {"tex": nasty}},
        ]}));
        let (out, _) = sentences(&a);
        let h = html(&a, &out);
        for bad in ["<script", "<img onerror", "javascript:", "style=", "\u{202e}"] {
            assert!(!h.contains(bad), "{bad} in {h}");
        }
        assert!(h.contains("default-src 'none'; img-src murmur-article:; style-src murmur-article:"));
    }

    #[test]
    fn spans_across_inline_tags_match_the_anchors() {
        let a = made(json!([
            {"t": "h", "l": 2, "r": [{"x": "Part 🚀 one"}]},
            {"t": "p", "r": [{"x": "A very "}, {"x": "bold and daring claim 🚀. It runs", "b": 1}, {"x": " on 😀 into "}, {"x": "a link", "a": "https://b.example/"}, {"x": ". Then there is rather more."}, {"x": "[1]", "sup": 1, "a": "https://b.example/#1"}, {"x": " And this is the very end of it all."}]},
            {"t": "li", "d": 0, "r": [{"x": "First."}]},
            {"t": "li", "d": 1, "n": 1, "r": [{"x": "Nested."}]},
            {"t": "q", "d": 0, "r": [{"x": "Quoted words."}]},
            {"t": "table", "rows": [{"h": true, "c": [[{"x": "Name"}], [{"x": "Score"}]]}]},
            {"t": "p", "r": [{"x": "Where "}, {"m": {"tex": "x^{2}"}}, {"x": " is small."}]},
        ]));
        let (out, page) = sentences(&a);
        let h = html(&a, &out);
        for (i, s) in out.sentences.iter().enumerate() {
            let x = s.anchors[0];
            let text = String::from_utf16(&page.text[x.start..x.end]).unwrap();
            assert_eq!(text, s.show);
            if !text.contains("x^") {
                assert_eq!(span_text(&h, i), text, "{i}");
            }
        }
        assert_eq!(page.boxes.len(), page.text.len());
        let shows: Vec<&str> = out.sentences.iter().map(|s| s.show.as_str()).collect();
        assert_eq!(shows[..4], ["A title", "Part 🚀 one", "A very bold and daring claim 🚀.", "It runs on 😀 into a link."]);
        assert!(shows.contains(&"Then there is rather more.[1]"), "{shows:?}");
        assert!(!out.sentences.iter().any(|s| s.say.contains('1') || s.say.contains("By someone")));
        assert!(out.removed.iter().any(|r| r.reason == Reason::FootnoteMark && r.text == "[1]"));
        assert!(!out.sentences.iter().any(|s| s.say.contains('{')));
        // One list inside the other, each closed once, and nothing left open.
        assert_eq!((h.matches("<ul>").count(), h.matches("<ol>").count(), h.matches("</ul>").count(), h.matches("</ol>").count()), (1, 1, 1, 1));
        for tag in ["li", "blockquote", "p", "table", "tr", "th", "span", "strong", "a"] {
            assert_eq!(h.matches(&format!("<{tag}>")).count() + h.matches(&format!("<{tag} ")).count(), h.matches(&format!("</{tag}>")).count(), "{tag}");
        }
    }

    #[test]
    fn code_maths_tables_and_pictures() {
        let a = made(json!([
            {"t": "code", "x": "a = 1\nb = 2"},
            {"t": "math", "m": {"ml": {"g": "math", "k": [{"g": "mi", "x": "x"}]}, "x": "x"}},
            {"t": "table", "rows": [{"c": [[{"x": "Ada"}], [{"x": "91"}]]}, {"c": [[{"x": "Alan"}], [{"x": "88"}]]}]},
            {"t": "img", "f": "0.png", "alt": "not read", "c": [{"x": "A caption."}]},
        ]));
        let (out, _) = sentences(&a);
        let said: Vec<(&str, f32)> = out.sentences.iter().skip(1).map(|s| (s.say.as_str(), s.rest)).collect();
        assert_eq!(said[..2], [("Code.", 0.4), ("Equation.", 0.4)]);
        assert_eq!((said[2].1, said[3].1, said[5].1), (0.25, 0.4, 0.4));
        assert_eq!(said.len(), 7);
        assert!(!said.iter().any(|s| s.0.contains("not read")));
        let h = html(&a, &out);
        assert!(h.contains("<pre data-s=\"1\"><code>a = 1\nb = 2</code></pre>"));
        assert!(h.contains("<math><mi>x</mi></math>") && h.contains("src=\"murmur-article:0.png\""));
        // What is written is read back the same.
        assert_eq!(read(&json(&a)), a);
    }

    #[test]
    fn the_script_returns_no_markup_and_no_debugging() {
        let script = include_str!("article.js");
        assert!(!script.contains("dbg") && !script.contains("innerHTML") && !script.contains("outerHTML"));
        assert!(script.contains("byline: found.byline,"));
    }

    #[test]
    fn this_mac_is_refused_however_it_is_written() {
        for host in ["127.0.0.1", "[::ffff:127.0.0.1]", "[::]", "[::1]", "[fe80::1]", "0x7f.0.0.1", "0177.0.0.1", "2130706433", "127.1", "0.0.0.0", "169.254.1.1", "localhost.", "a.localhost", "0x7f000001"] {
            assert!(normalise(&format!("http://{host}/x"), false).is_err(), "{host}");
        }
        for host in ["192.168.1.5", "10.0.0.2", "[fd00::1]", "example.com", "1.example.com"] {
            assert!(normalise(&format!("http://{host}/x"), false).is_ok(), "{host}");
        }
    }

    #[test]
    fn a_button_at_the_end_is_dropped() {
        let p = |t: &str| serde_json::json!({"t": "p", "r": [{"x": t}]});
        let a = read(&serde_json::json!({"blocks": [p("Share"), p("Words to read."), p("Share the load."), p("Subscribe"), p("Leave a comment")]}));
        assert_eq!(a.blocks.len(), 3);
    }

    #[test]
    fn many_footnotes_in_one_paragraph_are_quick() {
        let runs: Vec<_> = (0..20_000).flat_map(|i| [serde_json::json!({"x": "A claim."}), serde_json::json!({"x": format!("[{}]", i % 99 + 1), "a": "https://a.example/n"})]).collect();
        let a = read(&serde_json::json!({"blocks": [{"t": "p", "r": runs}]}));
        let start = std::time::Instant::now();
        let out = sentences(&a).0;
        let names = block_names(&a, &out);
        assert_eq!(names.len(), out.sentences.len());
        assert!(start.elapsed().as_millis() < 1000, "{:?}", start.elapsed());
    }

    #[test]
    fn a_second_reading_must_keep_the_writing_of_the_first() {
        let page = |texts: &[&str], cut: bool| read(&json!({"article": 0, "cut": cut, "blocks": texts.iter().map(|t| json!({"t": "p", "r": [{"x": t}]})).collect::<Vec<_>>()}));
        let story = "The keeper walked down to the river and counted every one of the boats twice.";
        let other = "To go on reading you need an account with us, which is free and takes a minute.";
        let full = page(&["51.9%", "Lower is better", story, other], false);
        let clean = page(&[story, other], false);
        assert!(keeps(&full, &clean) && !gives_less(&full, &clean));
        assert!(!keeps(&full, &page(&[other, other], false)));
        assert!(gives_less(&full, &page(&["Sign in."], false)));
        assert!(gives_less(&full, &page(&[story, other], true)));
    }

    #[test]
    fn writing_without_spaces_counts() {
        let page = |texts: &[&str]| read(&json!({"blocks": texts.iter().map(|t| json!({"t": "p", "r": [{"x": t}]})).collect::<Vec<_>>()}));
        let day = "守夜人沿着河边慢慢走下去，把每一条船都仔细数了两遍，然后才回到家里。";
        let next = "他点起灯来写下当天的日记，说第七号船从早上起就一直没有回到码头来。";
        let full = page(&[day, next, day, next]);
        assert!(keeps(&full, &full) && !keeps(&full, &page(&["没有了"])));
        assert!(gives_less(&full, &page(&["请先登录。"])) && !gives_less(&full, &full));
        // No sentences at all: all the text is compared.
        let labels = page(&["Boats", "Rivers", "Keepers"]);
        assert!(keeps(&labels, &labels) && !keeps(&labels, &page(&["Sign in"])));
        assert!(gives_less(&labels, &page(&["Sign"])) && !gives_less(&labels, &labels));
    }

    #[test]
    fn cells_keep_their_spans_and_alignment() {
        let v = json!({"v": 1, "blocks": [{"t": "table", "rows": [
            {"h": true, "c": [[{"x": "Pair"}], [{"x": "Tall"}]], "s": [[2, 1, "c"], [1, 9000, "nonsense"]]},
            {"c": [[{"x": "1"}], [{"x": "2"}]]}]}]});
        let a = read(&v);
        let again = read(&json(&a));
        assert_eq!(a.blocks, again.blocks);
        let (made, _) = sentences(&a);
        let page = html(&a, &made);
        assert!(page.contains("<th colspan=\"2\" class=\"c\">") && page.contains("<th rowspan=\"50\">") && page.contains("<td>"), "{page}");
    }

    #[test]
    fn contents_list_the_top_headings_when_there_are_enough() {
        let h = |l: u8, t: &str| serde_json::json!({"t": "h", "l": l, "r": [{"x": t}]});
        let p = serde_json::json!({"t": "p", "r": [{"x": "Words to read here."}]});
        let page = |blocks: Vec<serde_json::Value>| {
            let a = read(&serde_json::json!({"blocks": blocks}));
            html(&a, &sentences(&a).0)
        };
        let two = page(vec![h(2, "One"), p.clone(), h(2, "Two"), p.clone()]);
        assert!(!two.contains("class=\"toc\""));
        let three = page(vec![h(2, "One <b>"), p.clone(), h(3, "Under"), p.clone(), h(2, "Two"), p.clone(), h(2, "Three"), p.clone()]);
        assert!(three.contains("data-c=\"0\">One &lt;b&gt;</a>") && three.contains("data-c=\"2\">Two") && !three.contains(">Under</a>"));
        let deeper = page(vec![h(2, "One"), p.clone(), h(3, "Under"), p.clone(), h(3, "More"), p.clone()]);
        assert!(deeper.contains("data-c=\"1\">Under"));
    }

    #[test]
    fn sections_times_and_progress() {
        let a = made(json!([
            {"t": "h", "l": 2, "r": [{"x": "One"}]}, {"t": "p", "r": [{"x": "word ".repeat(400)}]},
            {"t": "h", "l": 4, "r": [{"x": "Under"}]}, {"t": "h", "l": 2, "r": [{"x": "Two"}]},
        ]));
        let (out, page) = sentences(&a);
        let s = sections(&a, &out);
        assert_eq!(s.iter().map(|s| (s.level, s.title.as_str())).collect::<Vec<_>>(), [(1, "One"), (2, "Under"), (1, "Two")]);
        assert!(s.windows(2).all(|w| w[0].at.at < w[1].at.at) && s[2].at.at < page.text.len());
        assert_eq!(minutes(&a), (3, 2));
        assert_eq!((progress(0, 10), progress(5, 10), progress(20, 10)), (0.0, 0.5, 1.0));
    }
}
