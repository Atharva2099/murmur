//! Turning page text into sentences, and sentences into something a voice says correctly.

use std::ops::Range;

/// Never the end of a sentence.
const TITLES: &[&str] = &[
    "dr", "mr", "mrs", "ms", "prof", "rep", "sen", "gov", "gen", "lt", "col", "sgt", "capt", "rev", "hon", "fig",
    "figs", "eq", "eqs", "vs", "vol", "pp", "approx", "e.g", "i.e", "cf", "al", "st", "mt", "ph.d",
];
/// Not the end when a digit follows ("No. 5", "Dec. 23").
const BEFORE_DIGIT: &[&str] = &[
    "no", "nos", "sec", "ch", "p", "art", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct",
    "nov", "dec",
];
/// Could go either way; the next word decides.
const AMBIGUOUS: &[&str] = &["inc", "ltd", "co", "corp", "etc", "jr", "sr", "bros", "dept", "univ", "ave", "blvd"];
const STARTERS: &[&str] = &[
    "the", "he", "she", "it", "they", "we", "i", "in", "but", "and", "a", "an", "this", "that", "these", "those",
    "however", "there", "when", "if", "as", "at", "on", "for", "after", "so", "what", "you", "his", "her", "their",
    "our", "its", "while", "since", "some", "many", "most", "by", "with", "from", "then", "now", "no", "not", "yet",
    "or", "my", "your", "who", "how", "why", "where", "although", "because", "before", "both", "each", "to",
];

const SHORT: usize = 25;
const JOINED_MAX: usize = 220;

fn is_break(before: &str, term: &str, after: &str) -> bool {
    let Some(next) = after.chars().find(|c| !"\"'“‘([".contains(*c)) else { return true };
    if next.is_lowercase() {
        return false;
    }
    if term != "." {
        return true;
    }
    let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
    let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
    let lower = word.to_lowercase();
    if TITLES.contains(&lower.as_str()) {
        return false;
    }
    if BEFORE_DIGIT.contains(&lower.as_str()) {
        return !next.is_ascii_digit();
    }
    // "J." or "U.S." or "a.m."
    let initials = !word.is_empty() && word.split('.').all(|p| p.chars().count() == 1 && p.chars().all(char::is_alphabetic));
    if initials || AMBIGUOUS.contains(&lower.as_str()) {
        let w: String = after.chars().skip_while(|c| !c.is_alphanumeric()).take_while(|c| c.is_alphanumeric()).collect();
        return STARTERS.contains(&w.to_lowercase().as_str());
    }
    true
}

/// Sentence ranges. Very short ones are joined to a neighbour: alone, they come out clipped.
pub fn split(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = vec![];
    let mut start = 0;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if !".!?…".contains(c) {
            continue;
        }
        let mut end = i + c.len_utf8();
        let mut term_end = end;
        let mut closing = false;
        while let Some(&(j, d)) = it.peek() {
            if !closing && ".!?…".contains(d) {
                term_end = j + d.len_utf8();
            } else if "\"'”’)]»".contains(d) {
                closing = true;
            } else {
                break;
            }
            end = j + d.len_utf8();
            it.next();
        }
        let rest = &text[end..];
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            continue;
        }
        if is_break(&text[start..i], &text[i..term_end], rest.trim_start()) {
            out.push(start..end);
            start = end;
        }
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    let mut joined: Vec<Range<usize>> = vec![];
    for r in out {
        let s = &text[r.clone()];
        let r = r.start + (s.len() - s.trim_start().len())..r.end - (s.len() - s.trim_end().len());
        if r.is_empty() {
            continue;
        }
        match joined.last_mut() {
            Some(p) if p.len() < SHORT && r.end - p.start < JOINED_MAX => p.end = r.end,
            _ => joined.push(r),
        }
    }
    if let [.., p, l] = &mut joined[..] {
        if l.len() < SHORT && l.end - p.start < JOINED_MAX {
            p.end = l.end;
            joined.pop();
        }
    }
    joined
}

/// One space between words, nothing invisible. Offsets into the result are what `split` returns.
pub fn squash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{fffc}' => {}
            c if c.is_whitespace() => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ')
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn unit(u: &str) -> Option<(&'static str, &'static str)> {
    Some(match u {
        "km" => ("kilometer", "kilometers"),
        "cm" => ("centimeter", "centimeters"),
        "mm" => ("millimeter", "millimeters"),
        "nm" => ("nanometer", "nanometers"),
        "kg" => ("kilogram", "kilograms"),
        "mg" => ("milligram", "milligrams"),
        "lb" | "lbs" => ("pound", "pounds"),
        "oz" => ("ounce", "ounces"),
        "ft" => ("foot", "feet"),
        "ms" => ("millisecond", "milliseconds"),
        "KB" | "kB" => ("kilobyte", "kilobytes"),
        "MB" => ("megabyte", "megabytes"),
        "GB" => ("gigabyte", "gigabytes"),
        "TB" => ("terabyte", "terabytes"),
        "Hz" => ("hertz", "hertz"),
        "kHz" => ("kilohertz", "kilohertz"),
        "MHz" => ("megahertz", "megahertz"),
        "GHz" => ("gigahertz", "gigahertz"),
        "kW" => ("kilowatt", "kilowatts"),
        "kWh" => ("kilowatt hour", "kilowatt hours"),
        "mph" => ("mile per hour", "miles per hour"),
        "km/h" | "kph" => ("kilometer per hour", "kilometers per hour"),
        "%" => ("percent", "percent"),
        "°C" => ("degree Celsius", "degrees Celsius"),
        "°F" => ("degree Fahrenheit", "degrees Fahrenheit"),
        "°" => ("degree", "degrees"),
        "x" | "×" => ("times", "times"),
        _ => return None,
    })
}

fn is_number(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',')
}

fn roman(s: &str) -> Option<usize> {
    const R: [&str; 20] = [
        "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII", "XIII", "XIV", "XV", "XVI", "XVII",
        "XVIII", "XIX", "XX",
    ];
    R.iter().position(|r| *r == s)
}
const CARDINAL: [&str; 20] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen",
    "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty",
];
const ORDINAL: [&str; 20] = [
    "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh",
    "twelfth", "thirteenth", "fourteenth", "fifteenth", "sixteenth", "seventeenth", "eighteenth", "nineteenth",
    "twentieth",
];
const COUNTED: &[&str] = &["war", "chapter", "part", "type", "phase", "act", "volume", "title", "section", "stage", "class", "appendix"];
const REGNAL: &[&str] = &[
    "henry", "louis", "george", "elizabeth", "charles", "edward", "richard", "james", "william", "philip", "pius",
    "leo", "benedict", "francis", "napoleon", "nicholas", "catherine", "frederick", "ramesses", "mehmed", "gregory",
    "innocent", "clement", "urban", "xvi",
];

/// Removes `[12]`, `[edit]`, `[citation needed]`, and symbols no voice should attempt.
fn strip_marks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '[' {
            if let Some(end) = rest.find(']') {
                let inner = &rest[1..end];
                let refs = !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit() || ", –-".contains(c));
                let note = inner.len() == 1 && inner.chars().all(|c| c.is_ascii_lowercase());
                if refs || note || matches!(inner, "edit" | "citation needed" | "update" | "clarification needed") {
                    rest = &rest[end + 1..];
                    continue;
                }
            }
        }
        match c {
            '→' => out.push_str(" to "),
            '≈' => out.push_str(" approximately "),
            '≥' => out.push_str(" at least "),
            '≤' => out.push_str(" at most "),
            '±' => out.push_str(" plus or minus "),
            '&' => out.push_str(" and "),
            '’' | '‘' => out.push('\''),
            '“' | '”' => out.push('"'),
            '—' => out.push_str(", "),
            '•' | '·' | '|' | '*' | '`' | '†' | '‡' | '¶' | '↑' | '↓' | '←' | '↗' | '™' | '®' | '©' => out.push(' '),
            '\u{2190}'..='\u{21ff}' | '\u{2500}'..='\u{27bf}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f000}'..='\u{1faff}' => {}
            c => out.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn host(word: &str) -> Option<String> {
    let w = word.strip_prefix("https://").or_else(|| word.strip_prefix("http://"))?;
    let h = w.split(['/', '?', '#']).next()?.trim_start_matches("www.");
    (!h.is_empty()).then(|| h.trim_end_matches('.').to_string())
}

/// `sentence` the way a person would read it out. `words` are the user's own pronunciations.
pub fn speakable(sentence: &str, words: &[(String, String)]) -> String {
    let marked = strip_marks(sentence);
    let toks: Vec<&str> = marked.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        let tok = toks[i];
        i += 1;
        // Punctuation around the word is kept, the word itself is looked at bare.
        let head = tok.len() - tok.trim_start_matches(['(', '"', '\'', '[']).len();
        let (lead, body) = tok.split_at(head);
        let core = body.trim_end_matches([',', ';', ':', ')', '"', '\'', '!', '?', ']']);
        let tail = &body[core.len()..];
        // A full stop is part of an abbreviation but not of a number or a name.
        let bare = core.trim_end_matches('.');
        let dots = &core[bare.len()..];
        let next = toks.get(i).copied().unwrap_or("");
        let next_cap = next.starts_with(|c: char| c.is_uppercase());
        let prev = out.last().map(|s| s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).unwrap_or_default();
        let mut put = |s: String, dots: &str| out.push(format!("{lead}{s}{dots}{tail}"));

        let possessive = bare.strip_suffix("'s").unwrap_or(bare);
        if let Some((_, say)) = words.iter().find(|(w, _)| w == possessive) {
            put(format!("{say}{}", &bare[possessive.len()..]), dots);
            continue;
        }
        if let Some(s) = crate::alike::pick(&toks, i - 1) {
            put(s, dots);
            continue;
        }
        if let Some(h) = host(core) {
            put(h, dots);
            continue;
        }
        let abbreviation = match core {
            "e.g." | "eg." => Some("for example"),
            "i.e." | "ie." => Some("that is"),
            "vs." | "vs" => Some("versus"),
            "cf." => Some("compare"),
            "etc." => Some("et cetera"),
            "approx." => Some("approximately"),
            "w/" => Some("with"),
            "w/o" => Some("without"),
            "Fig." => Some("Figure"),
            "Figs." => Some("Figures"),
            "Eq." => Some("Equation"),
            "Prof." => Some("Professor"),
            "Mt." => Some("Mount"),
            "Dr." if next_cap => Some("Doctor"),
            "Dr." => Some("Drive"),
            "St." if next_cap => Some("Saint"),
            "St." => Some("Street"),
            "No." | "Nos." if next.starts_with(|c: char| c.is_ascii_digit()) => Some("number"),
            _ => None,
        };
        if let Some(a) = abbreviation {
            put(a.into(), if next.is_empty() { "." } else { "" });
            continue;
        }
        if let Some(n) = roman(bare) {
            if COUNTED.contains(&prev.as_str()) {
                put(CARDINAL[n].into(), dots);
                continue;
            }
            // "George V" but never "George I think".
            if n > 0 && REGNAL.contains(&prev.as_str()) {
                put(format!("the {}", ORDINAL[n]), dots);
                continue;
            }
        }
        let mut w = bare.to_string();
        if let Some(r) = w.strip_prefix('~').filter(|r| r.starts_with(|c: char| c.is_ascii_digit() || c == '$')) {
            w = format!("about {r}");
        }
        if let Some(r) = w.strip_prefix('#').filter(|r| is_number(r)) {
            w = format!("number {r}");
        }
        if let Some(r) = w.strip_prefix('v').filter(|r| is_number(r)) {
            w = format!("version {r}");
        }
        // "10–20"
        if let Some((a, b)) = w.split_once('–') {
            if a.ends_with(|c: char| c.is_ascii_digit()) && b.starts_with(|c: char| c.is_ascii_digit() || c == '$') {
                w = format!("{a} to {b}");
            }
        }
        // "$3.5M", "40k"
        let money = w.contains(['$', '€', '£']);
        for (suffix, name, only_money) in [("M", "million", true), ("B", "billion", true), ("bn", "billion", false), ("K", "thousand", false), ("k", "thousand", false)] {
            if let Some(n) = w.strip_suffix(suffix) {
                let digits = n.rsplit(' ').next().unwrap_or("").trim_start_matches(['$', '€', '£']);
                if is_number(digits) && (money || !only_money) {
                    w = format!("{n} {name}");
                    break;
                }
            }
        }
        // "12km", "18%", "3x", then "12 km"
        let split_at = w.rfind(|c: char| c.is_ascii_digit()).map(|p| p + 1).unwrap_or(0);
        let num = w[..split_at].rsplit(' ').next().unwrap_or("");
        if split_at > 0 && split_at < w.len() && is_number(num) {
            if let Some((one, many)) = unit(&w[split_at..]) {
                w = format!("{} {}", &w[..split_at], if num == "1" { one } else { many });
            }
        } else if is_number(num) && split_at == w.len() && dots.is_empty() && tail.is_empty() && !money {
            let n_core = next.trim_end_matches([',', ';', ':', ')', '"', '!', '?', '.']);
            if n_core != "x" {
                if let Some((one, many)) = unit(n_core) {
                    let name = if num == "1" { one } else { many };
                    put(format!("{w} {name}{}", &next[n_core.len()..]), "");
                    i += 1;
                    continue;
                }
            }
        }
        // "2.6.6" has no reading as a number.
        if w.matches('.').count() >= 2 && w.split(' ').next_back().is_some_and(|v| v.split('.').all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()))) {
            w = w.replace('.', " point ");
        }
        put(w, dots);
    }
    let toks: Vec<String> = out.iter().flat_map(|s| s.split(' ')).map(String::from).collect();
    let out: Vec<String> = toks.iter().enumerate().map(|(i, t)| inside(if i > 1 { &toks[i - 1] } else { "" }, t, toks.get(i + 1).map_or("", |n| n))).collect();
    let mut s = out.join(" ").replace(" ,", ",").replace(",,", ",").replace(" .", ".");
    if !s.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    if !s.trim_end_matches(['"', '\'', ')']).ends_with(['.', '!', '?', ':', ',', ';', '…']) {
        s.push('.');
    }
    s
}

/// Dots and hyphens inside a word, said rather than paused on: "GPT-6.3" is "GPT 6 point 3". The
/// engine does this only for a number standing alone, and takes the dot for a full stop otherwise.
fn inside(prev: &str, tok: &str, next: &str) -> String {
    let c: Vec<char> = tok.chars().collect();
    if tok.contains(['$', '€', '£', '@', '/']) {
        return tok.into();
    }
    let digit = |i: usize| c.get(i).is_some_and(|c| c.is_ascii_digit());
    let named = c.iter().any(|c| c.is_alphabetic());
    // "Python 3.12" is a version too, but "In 3.12" opening a sentence is not.
    let version = named || (prev.len() > 2 && prev.starts_with(char::is_uppercase) && prev.chars().all(char::is_alphanumeric));
    let dots = (1..c.len()).filter(|&i| c[i] == '.' && digit(i - 1) && digit(i + 1)).count();
    let clock = ["am", "pm"].contains(&next.replace('.', "").to_lowercase().trim_end_matches([',', ';', ')']));
    let mut out = String::with_capacity(tok.len() + 8);
    let mut i = 0;
    while i < c.len() {
        if i > 0 && c[i] == '.' && digit(i - 1) && digit(i + 1) && dots == 1 {
            if clock {
                out.push(':');
                i += 1;
                continue;
            }
            out.push_str(" point ");
            let end = (i + 1..c.len()).find(|&j| !digit(j)).unwrap_or(c.len());
            // 3.14 is "one four"; in a name, 3.14 is a version and stays "fourteen".
            for j in i + 1..end {
                if j > i + 1 && (!version || c[i + 1] == '0') {
                    out.push(' ');
                }
                out.push(c[j]);
            }
            i = end;
            continue;
        }
        let joint = c[i] == '-' && named && i > 0 && c[i - 1].is_alphanumeric() && c.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        // "GPT-6", "TML-d48" and "8B-instruct", but "well-known" is left alone.
        let numbered = |p: &str| p.contains(|c: char| c.is_ascii_digit());
        if joint && (c[0].is_alphabetic() || !(digit(i - 1) && digit(i + 1))) && {
            let (a, b): (String, String) = (c[..i].iter().collect(), c[i + 1..].iter().collect());
            numbered(a.rsplit('-').next().unwrap_or("")) || numbered(b.split('-').next().unwrap_or(""))
        } {
            out.push(' ');
        } else {
            out.push(c[i]);
        }
        i += 1;
    }
    out
}

/// "word = how to say it", one per line, `#` for comments.
pub fn parse_words(file: &str) -> Vec<(String, String)> {
    file.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(t: &str) -> Vec<&str> {
        split(t).into_iter().map(|r| &t[r]).collect()
    }
    fn say(t: &str) -> String {
        speakable(t, &[])
    }

    #[test]
    fn abbreviations_do_not_end_sentences() {
        assert_eq!(s("On Dec. 23 Dr. Nguyen of the U.S. Geological Survey spoke to J. K. Rowling. The talk went on for an hour.").len(), 2);
        assert_eq!(s("They finally moved back to the U.S. He was happy about the whole thing.").len(), 2);
        assert_eq!(s("Smith et al. Found that No. 5 was the best of the options there.").len(), 1);
        assert_eq!(s("The value was 6.4 on the scale, e.g. Richter, and nothing else happened.").len(), 1);
    }
    #[test]
    fn quotes_stay_with_their_sentence() {
        assert_eq!(s("\"Is this thing really working?\" she asked the engineer. \"Yes, now it is.\" Then everyone left the room."), [
            "\"Is this thing really working?\" she asked the engineer.",
            "\"Yes, now it is.\" Then everyone left the room.",
        ]);
    }
    #[test]
    fn unicode_is_safe() {
        for t in ["", "…", "日本語。テスト", "é. É", "🎉🎉. 🎉", "[", "~", "–", "a–b", "$", "%"] {
            split(t);
            say(t);
        }
    }
    #[test]
    fn units_and_money() {
        assert_eq!(say("It is 12 km away, 18% of 8 GB."), "It is 12 kilometers away, 18 percent of 8 gigabytes.");
        assert_eq!(say("3x faster at 1 kg"), "3 times faster at 1 kilogram.");
        assert_eq!(say("They raised $3.5M and ~40k users."), "They raised $3.5 million and about 40 thousand users.");
        assert_eq!(say("Pages 10–20, v2.6.6."), "Pages 10 to 20, version 2 point 6 point 6.");
        assert_eq!(say("8 GB."), "8 gigabytes.");
    }
    #[test]
    fn names_and_titles() {
        assert_eq!(say("Dr. Lee lives on Elm Dr. near St. Louis."), "Doctor Lee lives on Elm Drive near Saint Louis.");
        assert_eq!(say("Henry VIII and World War II."), "Henry the eighth and World War two.");
        assert_eq!(say("George I think so"), "George I think so.");
        assert_eq!(speakable("Olmicro's results", &parse_words("# mine\nOlmicro = Ol micro")), "Ol micro's results.");
    }
    #[test]
    fn decimals_are_not_full_stops() {
        assert_eq!(say("Not GPT-6.3 Astra, or Claude Fable 5.2, or Qwen3.5."), "Not GPT 6 point 3 Astra, or Claude Fable 5 point 2, or Qwen3 point 5.");
        assert_eq!(say("Llama-3.1-8B, GPT-4o, o3-mini and TML-d48"), "Llama 3 point 1 8B, GPT 4o, o3 mini and TML d48.");
        assert_eq!(say("It was 3.14, 0.05 and 2.75%, for $3.5 million."), "It was 3 point 1 4, 0 point 0 5 and 2 point 7 5 percent, for $3.5 million.");
        assert_eq!(say("At 5.30 p.m. on 2026-12-23, a well-known 1,234.5 km"), "At 5:30 p.m. on 2026-12-23, a well-known 1,234 point 5 kilometers.");
        assert_eq!(say("We use Python 3.12 here"), "We use Python 3 point 12 here.");
        // A real full stop after a number still ends the sentence.
        assert_eq!(split("The final score they got was 6.3. Then the whole thing stopped.").len(), 2);
        assert_eq!(split("It was beaten easily by GPT-6.3 Astra on this test.").len(), 1);
    }
    #[test]
    fn noise_goes() {
        assert_eq!(say("Water is wet[12][a] [citation needed]."), "Water is wet.");
        assert_eq!(say("See https://www.github.com/a/b?c=d for more 🎉"), "See github.com for more.");
        assert_eq!(say("• 🎉"), "");
    }
}