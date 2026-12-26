//! Murmur Reader: a PDF window that reads aloud from the sentence clicked, and a command that prints
//! a PDF's text in the order and form it would be read aloud.

// Copied from Murmur unchanged; parts of them wait for the app.
#[allow(dead_code)]
mod alike;
mod article;
mod web;
mod audio;
mod bar;
mod browse;
mod cover;
mod darkpage;
mod fetch;
mod glider;
mod history;
mod home;
mod keychain;
mod layout;
mod library;
mod media;
mod pdf;
mod pictures;
mod pieces;
mod play;
mod raindrop;
mod reader;
mod sections;
mod shelf;
mod sidebar;
#[allow(dead_code)]
mod text;
mod theme;
mod ui;
mod voice;

use layout::{Kind, Reason};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::time::Instant;

const USAGE: &str = "usage: murmur-reader extract <file.pdf> [--pages A-B] [--say] [--removed]
       murmur-reader article <link|saved.html> [--say] [--html out.html] [--save]";

#[derive(Debug, PartialEq)]
struct Args {
    file: PathBuf,
    pages: Option<(usize, usize)>,
    say: bool,
    removed: bool,
    /// Lists characters that reached neither the output nor the removed list.
    check: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut out = Args { file: PathBuf::new(), pages: None, say: false, removed: false, check: false };
    let mut it = args.iter();
    if it.next().map(String::as_str) != Some("extract") {
        return Err(USAGE.into());
    }
    let mut file = None;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--say" => out.say = true,
            "--removed" => out.removed = true,
            "--check" => out.check = true,
            "--pages" => {
                let v = it.next().ok_or("--pages needs a range such as 3-7")?;
                let (a, b) = v.split_once('-').unwrap_or((v, v));
                let range = a.parse().ok().zip(b.parse().ok()).filter(|&(a, b): &(usize, usize)| a >= 1 && a <= b);
                out.pages = Some(range.ok_or_else(|| format!("bad page range '{v}': use A-B, from 1"))?);
            }
            f if !f.starts_with("--") && file.is_none() => file = Some(PathBuf::from(f)),
            other => return Err(format!("unexpected '{other}'\n{USAGE}")),
        }
    }
    out.file = file.ok_or(USAGE)?;
    Ok(out)
}

/// "p21", or "p21-22" for a sentence that crosses over.
fn place(anchors: &[layout::Anchor]) -> String {
    let lo = anchors.iter().map(|a| a.page).min().unwrap_or(0);
    let hi = anchors.iter().map(|a| a.page).max().unwrap_or(0);
    if lo == hi { format!("p{lo}") } else { format!("p{lo}-{hi}") }
}

fn run(args: Args, to: &mut impl Write) -> Result<std::io::Result<()>, String> {
    let start = Instant::now();
    let doc = pdf::Document::open(&args.file)?;
    let count = doc.pages();
    let (first, last) = args.pages.unwrap_or((1, count));
    if first > count {
        return Err(format!("page {first} is past the end: the file has {count} pages"));
    }
    let last = last.min(count);
    // Every page is read even for a few, so that they come out as they do in a full run.
    let pages: Vec<layout::Page> = (0..count).map(|i| doc.capture(i)).collect();
    let out = layout::layout(&pages);
    let wanted = |p: usize| (first..=last).contains(&p);

    let cut: Vec<&(usize, usize)> = out.cut.iter().filter(|c| wanted(c.0)).collect();
    for (p, lost) in &cut {
        eprintln!("page {p} is too long: its last {lost} characters were not read");
    }
    let empty: Vec<&usize> = out.empty.iter().filter(|&&p| wanted(p)).collect();
    for p in &empty {
        eprintln!("page {p} has no text (may be blank or scanned)");
    }
    let sentences: Vec<_> = out.sentences.iter().filter(|s| s.anchors.iter().any(|a| wanted(a.page))).collect();
    let removed: Vec<_> = out.removed.iter().filter(|r| wanted(r.at.page)).collect();
    let written = (|| {
        if args.check {
            let missing: Vec<_> = layout::unaccounted(&pages, &out).into_iter().filter(|m| wanted(m.0)).collect();
            for (p, at) in &missing {
                writeln!(to, "p{p} offset {at}")?;
            }
            for (p, lost) in &cut {
                writeln!(to, "p{p} {lost} characters past the limit")?;
            }
            writeln!(to, "{} characters unaccounted for", missing.len() + cut.iter().map(|c| c.1).sum::<usize>())?;
        } else if args.removed {
            for (p, lost) in &cut {
                writeln!(to, "p{p} too long: {lost} characters not read")?;
            }
            for r in &removed {
                let why = match r.reason {
                    Reason::Header => "header",
                    Reason::Footer => "footer",
                    Reason::PageNumber => "page number",
                    Reason::Equation => "equation",
                    Reason::Figure => "figure",
                    Reason::FootnoteMark => "footnote mark",
                    Reason::Unreadable => "unreadable glyph",
                    Reason::Citation => "citation",
                    Reason::Unspoken => "not spoken",
                    Reason::Code => "code",
                };
                writeln!(to, "p{} {why}: {}", r.at.page, r.text)?;
            }
        } else {
            for s in &sentences {
                let mark = match s.kind {
                    Kind::Body => "",
                    Kind::Heading => "[heading] ",
                    Kind::Equation => "[equation] ",
                    Kind::Figure => "[figure] ",
                    Kind::Code => "[code] ",
                };
                writeln!(to, "{} {mark}{}", place(&s.anchors), if args.say { &s.say } else { &s.show })?;
            }
        }
        to.flush()
    })();
    let of = |r: Reason| removed.iter().filter(|x| x.reason == r).count();
    eprintln!(
        "{} pages, {} sentences; removed {} headers, {} footers, {} page numbers, {} footnote marks; listed {} unreadable, {} citations, {} unspoken; replaced {} equations, {} figures; {} empty pages; {:.1} s",
        last - first + 1,
        sentences.len(),
        of(Reason::Header),
        of(Reason::Footer),
        of(Reason::PageNumber),
        of(Reason::FootnoteMark),
        of(Reason::Unreadable),
        of(Reason::Citation),
        of(Reason::Unspoken),
        sentences.iter().filter(|s| s.kind == Kind::Equation).count(),
        sentences.iter().filter(|s| s.kind == Kind::Figure).count(),
        empty.len(),
        start.elapsed().as_secs_f64(),
    );
    Ok(written)
}

/// `article <link|saved .html file>`: fetches an article and prints it as it would be read, with
/// what kind of block each sentence is in. A saved page and http on this Mac are taken here only,
/// for tests. `--save` adds it to the library at `MURMUR_READER_DATA`.
fn article_command(args: &[std::ffi::OsString]) -> Result<(), String> {
    let (mut given, mut page, mut save, mut say) = (None, None, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--html") => page = Some(PathBuf::from(it.next().ok_or("--html needs a file")?)),
            Some("--save") => save = true,
            Some("--say") => say = true,
            Some(s) if !s.starts_with("--") && given.is_none() => given = Some(s.to_string()),
            _ => return Err(USAGE.into()),
        }
    }
    let given = given.ok_or(USAGE)?;
    let library = match save {
        true => Some(library::Library::new(std::env::var_os("MURMUR_READER_DATA").filter(|d| !d.is_empty()).ok_or("--save needs MURMUR_READER_DATA")?.into())),
        false => None,
    };
    let file = std::path::Path::new(&given);
    let (source, key) = if file.is_file() {
        let bytes = std::fs::read(file).map_err(|e| format!("cannot be read: {e}"))?;
        (fetch::Source::Html(String::from_utf8_lossy(&bytes).into_owned()), format!("file:{given}"))
    } else {
        let link = article::normalise(&given, true)?;
        if link.upgraded {
            eprintln!("asking over https");
        }
        let key = link.url.clone();
        (fetch::Source::Web(link), key)
    };
    let mtm = objc2::MainThreadMarker::new().ok_or("not on the main thread")?;
    // No Dock icon, no menu bar, never the active app.
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Prohibited);
    let start = Instant::now();
    let slot: std::rc::Rc<std::cell::RefCell<Option<Result<fetch::Fetched, fetch::Failure>>>> = Default::default();
    let into = slot.clone();
    let mut last = None;
    // In a pool of its own, so that nothing of the view is held on to after it is let go.
    let _fetch = objc2::rc::autoreleasepool(|_| fetch::start(mtm, source, true, move |p| {
        if last != Some(p) {
            eprintln!("{:.1} s {p:?}", start.elapsed().as_secs_f64());
            last = Some(p);
        }
    }, move |r| *into.borrow_mut() = Some(r)));
    let turn = |seconds: f64| {
        objc2::rc::autoreleasepool(|_| {
            objc2_foundation::NSRunLoop::currentRunLoop().runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(seconds));
        })
    };
    while slot.borrow().is_none() {
        turn(0.05);
    }
    let got = slot.borrow_mut().take().expect("there").map_err(|f| f.text())?;
    let seconds = start.elapsed().as_secs_f64();
    // For measuring what is left running once the page has been let go.
    if let Some(wait) = std::env::var("MURMUR_READER_LINGER").ok().and_then(|v| v.parse::<f64>().ok()) {
        eprintln!("lingering");
        let until = Instant::now();
        while until.elapsed().as_secs_f64() < wait {
            turn(0.1);
        }
    }
    let a = &got.article;
    let (out, _) = article::sentences(a);
    let mut to = std::io::BufWriter::new(std::io::stdout().lock());
    let written = (|| {
        writeln!(to, "title: {}\nbyline: {}\nsite: {}\npublished: {}\nlang: {}\nmaybe cut: {}", a.title, a.byline, a.site, a.published, a.lang, a.maybe_cut)?;
        for (name, s) in article::block_names(a, &out).into_iter().zip(&out.sentences) {
            writeln!(to, "[{}] {}", name, if say { &s.say } else { &s.show })?;
        }
        writeln!(to, "-- replaced or not spoken")?;
        for r in &out.removed {
            writeln!(to, "{:?}: {}", r.reason, r.text.chars().take(80).collect::<String>().replace('\n', " "))?;
        }
        writeln!(to, "-- sections")?;
        for s in article::sections(a, &out) {
            writeln!(to, "{} {} {}", s.level, s.at.at, s.title)?;
        }
        to.flush()
    })();
    if let Err(e) = written
        && e.kind() != ErrorKind::BrokenPipe
    {
        return Err(format!("cannot write: {e}"));
    }
    let size: usize = got.images.iter().map(|i| i.1.len()).sum();
    let (listen, read) = article::minutes(a);
    eprintln!("{} blocks, {} sentences, {} pictures ({} KB), {listen} min to listen, {read} to read; {seconds:.1} s", a.blocks.len(), out.sentences.len(), got.images.len(), size / 1024);
    if let Some(page) = page {
        std::fs::write(page, article::html(a, &out)).map_err(|e| format!("cannot write the page: {e}"))?;
    }
    if let Some(library) = library {
        let (id, new) = library.add_article(&key, a, &got.images).map_err(|e| e.text().to_string())?;
        ui::make_cover(&library, &id, library::ARTICLE);
        eprintln!("{} {id}", if new { "saved" } else { "already saved" });
    }
    Ok(())
}

/// `shot <file> --page N [--sentence K] [--size WxH] [--zoom F] [--click] [--at x,y] [--keys rrl] [--dark] [--white] out.png`:
/// for checking the window's drawing and clicks (`--white`: dark PDF pages off). Not for users, so not in the usage line.
/// `--shelf` (with `--search`, `--view V`, `--pick N`) prints the home page's list as text.
/// With no file, the home page is pictured; `--search words`, `--focus N` and `--exercise` are for
/// it, and `--menu` also pictures the book menu. `shot`, `play` and `add` use a library only if
/// `MURMUR_READER_DATA` names one.
fn shot(args: &[std::ffi::OsString]) -> Option<(Option<PathBuf>, ui::Shot)> {
    let mut out = ui::Shot { page: 1, sentence: None, zoom: 1.0, click: false, at: None, keys: String::new(), size: (900.0, 1000.0), dark: false, light: false, white: false, out: PathBuf::new(), play: None, search: String::new(), focus: None, menu: false, exercise: false, bottom: false, resize: vec![], drop: vec![], shelf: false, view: String::new(), pick: None, script: String::new() };
    let mut files = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().and_then(|v| v.to_str());
        match a.to_str() {
            Some("--page") => out.page = value()?.parse().ok().filter(|&p| p > 0)?,
            Some("--sentence") => out.sentence = Some(value()?.parse().ok()?),
            Some("--zoom") => out.zoom = value()?.parse().ok()?,
            Some("--keys") => out.keys = value()?.into(),
            Some("--size") => {
                let (w, h) = value()?.split_once('x')?;
                out.size = (w.parse().ok()?, h.parse().ok()?);
            }
            Some("--click") => out.click = true,
            Some("--at") => {
                let (x, y) = value()?.split_once(',')?;
                out.at = Some((x.parse().ok()?, y.parse().ok()?));
            }
            Some("--dark") => out.dark = true,
            Some("--light") => out.light = true,
            Some("--white") => out.white = true,
            Some("--search") => out.search = value()?.into(),
            Some("--focus") => out.focus = Some(value()?.parse().ok()?),
            Some("--menu") => out.menu = true,
            Some("--exercise") => out.exercise = true,
            Some("--shelf") => out.shelf = true,
            Some("--home") => out.script = value()?.into(),
            Some("--view") => out.view = value()?.into(),
            Some("--pick") => out.pick = Some(value()?.parse().ok()?),
            Some("--bottom") => out.bottom = true,
            Some("--drop") => out.drop.push(PathBuf::from(value()?)),
            Some("--resize") => {
                for size in value()?.split(',') {
                    let (w, h) = size.split_once('x')?;
                    out.resize.push((w.parse().ok()?, h.parse().ok()?));
                }
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    out.out = files.pop()?;
    let file = files.pop();
    Some((file, out))
}

/// `play <file> --page N [--sentence K] --seconds S [--speed X] [--early] [--do 3:s,5:p] [--size WxH] [--dark] out.png`:
/// reads aloud at no volume, logging each sentence as it starts. For testing; not for users.
fn play(args: &[std::ffi::OsString]) -> Option<(Option<PathBuf>, ui::Shot)> {
    let mut play = ui::Play { seconds: 10.0, speed: 1.0, early: false, actions: vec![], resume: false, other: None };
    let mut rest = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().and_then(|v| v.to_str());
        match a.to_str() {
            Some("--seconds") => play.seconds = value()?.parse().ok()?,
            Some("--speed") => play.speed = value()?.parse().ok()?,
            Some("--early") => play.early = true,
            Some("--resume") => play.resume = true,
            Some("--other") => play.other = Some(PathBuf::from(value()?)),
            Some("--do") => {
                for step in value()?.split(',') {
                    let (at, what) = step.split_once(':')?;
                    play.actions.push((at.parse().ok()?, (!what.is_empty()).then(|| what.to_string())?));
                }
            }
            _ => rest.push(a.clone()),
        }
    }
    let (file, mut shot) = shot(&rest)?;
    shot.play = Some(play);
    Some((file, shot))
}

/// `sections <file>`: the sections the glider would show, as "level page offset title", after
/// where the names came from. For testing; not for users.
fn list_sections(file: &std::path::Path, to: &mut impl Write) -> Result<std::io::Result<()>, String> {
    let doc = pdf::Document::open(file)?;
    let outline = sections::wanted(pdf::outline_apart(&std::env::current_exe().unwrap_or_default(), file), doc.pages());
    let pages: Vec<layout::Page> = (0..doc.pages()).map(|i| doc.capture(i)).collect();
    let out = layout::layout(&pages);
    let start = Instant::now();
    let (source, found) = sections::make(&outline, &out.sentences, pages.len(), |n| pages.get(n.wrapping_sub(1)));
    eprintln!("{} sections from {source:?}, in {} ms", found.len(), start.elapsed().as_millis());
    Ok(found.iter().try_for_each(|s| writeln!(to, "{} {} {} {}", s.level, s.at.page, s.at.at, s.title)).and_then(|()| to.flush()))
}

/// Whether these are only what macOS itself starts an app with: a process serial number, or
/// `-Apple…` and `-NS…` defaults, each with its value.
fn from_macos(args: &[std::ffi::OsString]) -> bool {
    let mut args = args.iter();
    while let Some(a) = args.next() {
        let a = a.to_string_lossy();
        let pair = (a.starts_with("-Apple") || a.starts_with("-NS")) && args.next().is_some();
        if !pair && !a.starts_with("-psn_") {
            return false;
        }
    }
    true
}

fn main() {
    // One core is already ten times faster than speech; more only burns battery. Set here, before
    // any thread starts, which is what makes changing the environment safe.
    unsafe { std::env::set_var("RAYON_NUM_THREADS", "1") };
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match raw.first().map(|a| a.to_string_lossy()).as_deref() {
        // This program run again to look at a file: see cover.rs.
        Some(cover::COMMAND) => std::process::exit(cover::child(&raw[1..])),
        // Finder and `open` start the app with nothing, or with flags of their own.
        None => return ui::run(None, None),
        Some(a) if a.starts_with('-') => {
            if from_macos(&raw) {
                return ui::run(None, None);
            }
            eprintln!("unknown option: {a}\n{USAGE}");
            std::process::exit(2);
        }
        Some("open") if raw.len() == 2 => return ui::run(Some(PathBuf::from(&raw[1])), None),
        // Fills a test library, never the user's own: it needs to be told where.
        Some("add") => {
            let Some(dir) = std::env::var_os("MURMUR_READER_DATA").filter(|d| !d.is_empty()) else {
                eprintln!("add needs MURMUR_READER_DATA");
                std::process::exit(1);
            };
            let library = library::Library::new(dir.into());
            for file in &raw[1..] {
                match ui::import(&library, file.as_ref()) {
                    Ok(id) => {
                        ui::make_cover(&library, &id, "pdf");
                        println!("{id}");
                    }
                    Err(e) => eprintln!("{}", e.text()),
                }
            }
            return;
        }
        Some("shot") => {
            if let Some((file, shot)) = shot(&raw[1..]) {
                return ui::run(file, Some(shot));
            }
        }
        Some("play") => {
            if let Some((file, shot)) = play(&raw[1..]) {
                return ui::run(file, Some(shot));
            }
        }
        Some("article") => {
            if let Err(e) = article_command(&raw[1..]) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
        Some("sections") if raw.len() == 2 => {
            let mut to = std::io::BufWriter::new(std::io::stdout().lock());
            if let Err(e) = list_sections(raw[1].as_ref(), &mut to) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
        // One page as our page class draws it, with no window: `page-png file N out.png [--white]`. The
        // window adds PDFKit's own layers over that (selection, links), so it is no proof of those.
        Some("page-png") if raw.len() >= 4 => {
            let white = raw.get(4).is_some_and(|a| a == "--white");
            let page = raw[2].to_str().and_then(|n| n.parse().ok()).unwrap_or(1);
            if let Err(e) = ui::page_picture(raw[1].as_ref(), page, raw[3].as_ref(), !white) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }
    let args: Vec<String> = raw.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut to = std::io::BufWriter::new(std::io::stdout().lock());
    let result = parse(&args).and_then(|a| run(a, &mut to));
    let message = match result {
        Err(e) => e,
        // The reader of a pipe, `head` say, has seen enough.
        Ok(Err(e)) if e.kind() != ErrorKind::BrokenPipe => format!("cannot write: {e}"),
        Ok(_) => return,
    };
    eprintln!("{message}");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn arguments() {
        let a = args("extract a.pdf --pages 3-7 --say").unwrap();
        assert_eq!((a.pages, a.say, a.removed), (Some((3, 7)), true, false));
        assert_eq!(args("extract --pages 4 a.pdf").unwrap().pages, Some((4, 4)));
        for bad in ["", "extract", "read a.pdf", "extract a.pdf --pages", "extract a.pdf --pages 7-3", "extract a.pdf --pages 0-2", "extract a.pdf --loud", "extract a.pdf b.pdf"] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }

    /// The accounting check on a real file, which the repo cannot hold:
    /// `MURMUR_READER_SAMPLE=book.pdf cargo test --release -- --ignored`
    #[test]
    #[ignore]
    fn every_character_of_a_sample_is_accounted_for() {
        let path = std::env::var("MURMUR_READER_SAMPLE").expect("set MURMUR_READER_SAMPLE to a PDF");
        let doc = pdf::Document::open(path.as_ref()).unwrap();
        let pages: Vec<_> = (0..doc.pages()).map(|i| doc.capture(i)).collect();
        let out = layout::layout(&pages);
        assert_eq!((layout::unaccounted(&pages, &out), &out.cut[..]), (vec![], &[][..]));
    }
}

#[cfg(test)]
mod start_tests {
    use super::from_macos;

    #[test]
    fn only_what_macos_passes_starts_the_app() {
        let args = |a: &[&str]| from_macos(&a.iter().map(std::ffi::OsString::from).collect::<Vec<_>>());
        for yes in [&[][..], &["-psn_0_1234"], &["-AppleLanguages", "(en)"], &["-NSDocumentRevisionsDebugMode", "YES", "-psn_0_1"]] {
            assert!(args(yes), "{yes:?}");
        }
        for no in [&["--help"][..], &["-h"], &["--version"], &["-x"], &["-AppleLanguages"], &["-psn_0_1", "--help"], &["-"]] {
            assert!(!args(no), "{no:?}");
        }
    }
}
