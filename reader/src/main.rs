//! Murmur Reader, milestone 1: print a PDF's text in the order and form it would be read aloud.

// Copied from Murmur unchanged; parts of them wait for the app.
#[allow(dead_code)]
mod alike;
mod layout;
mod pdf;
#[allow(dead_code)]
mod text;

use layout::{Kind, Reason};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::time::Instant;

const USAGE: &str = "usage: murmur-reader extract <file.pdf> [--pages A-B] [--say] [--removed]";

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
            writeln!(to, "{} characters unaccounted for", missing.len())?;
        } else if args.removed {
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

fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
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
        assert_eq!(layout::unaccounted(&pages, &layout::layout(&pages)), []);
    }
}
