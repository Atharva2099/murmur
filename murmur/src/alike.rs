//! Words spelled alike but said differently. The voice guesses from the sentence and is often
//! wrong for these. Where the words nearby settle it, the word is respelled so that it cannot be;
//! anywhere else the voice still decides. Which words are worth a rule, and the respellings, come
//! from measuring what the voice really says.

fn bare(t: &str) -> String {
    t.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('’', "'")
}
fn any(w: &str, list: &str) -> bool {
    !w.is_empty() && list.split_whitespace().any(|l| l == w)
}

const MODAL: &str = "to can could will would shall should must may might cannot did do does let's";
fn modal(w: &str) -> bool {
    any(w, MODAL) || w.ends_with("n't") || w.ends_with("'ll")
}
fn adverb(w: &str) -> bool {
    any(w, "not never ever always already also often still now all just even only both once then soon later") || (w.len() > 4 && w.ends_with("ly"))
}

/// The words around one word, up to the punctuation that ends its phrase.
struct Near {
    /// Going back from the word, nearest first.
    back: Vec<String>,
    next: String,
    after: String,
    all: Vec<String>,
}
impl Near {
    fn new(toks: &[&str], i: usize) -> Near {
        let ends = |t: &str| t.ends_with([',', ';', ':', '.', '!', '?', ')', '"']);
        // "…read more" is a link of its own.
        let from = if toks[i].starts_with(['…', '.']) { i } else { 0 };
        let back = toks[from..i].iter().rev().take_while(|t| !ends(t)).map(|t| bare(t)).collect();
        let next = if ends(toks[i]) { String::new() } else { toks.get(i + 1).map_or(String::new(), |t| bare(t)) };
        let after = if next.is_empty() || ends(toks[i + 1]) { String::new() } else { toks.get(i + 2).map_or(String::new(), |t| bare(t)) };
        Near { back, next, after, all: toks.iter().map(|t| bare(t)).collect() }
    }
    fn prev(&self) -> &str {
        self.back.first().map_or("", |s| s)
    }
    /// The nearest word before that is not an adverb: "be" in "be widely read".
    fn head(&self) -> &str {
        self.back.iter().find(|w| !adverb(w)).map_or("", |s| s)
    }
}

/// How to spell `toks[i]` so it is said the way this sentence means it.
pub fn pick(toks: &[&str], i: usize) -> Option<String> {
    let word = toks[i].trim_matches(|c: char| !c.is_alphanumeric());
    let low = word.to_lowercase();
    let say = if let Some(rest) = low.strip_prefix("lead-") {
        any(rest, "based free lined acid mining tin contaminated poisoned glazed coated").then(|| format!("led-{rest}"))?
    } else {
        let rule = match low.as_str() {
            "resume" => resume,
            "read" => read,
            "lead" => lead,
            _ => return None,
        };
        rule(&Near::new(toks, i))?.to_string()
    };
    Some(if word.starts_with(char::is_uppercase) { say[..1].to_uppercase() + &say[1..] } else { say })
}

/// The voice always gets the noun; only the verb needs help.
fn resume(n: &Near) -> Option<&'static str> {
    let owned = n.back.iter().take(3).any(|w| any(w, "a an the my your his her their our its this that each every one any no old")) && !any(n.prev(), "two three four both all");
    let object = any(&n.next, "the their his her its our my your normal normally")
        || n.next == "work"
        || (n.next.len() > 5 && n.next.ends_with("ing") && !any(&n.next, "writing building screening parsing reviewing padding sorting formatting ranking"));
    let begins = any(n.prev(), "then therefore classes flights talks games services operations activities negotiations hostilities");
    (begins || modal(n.head()) || any(n.head(), "we they i you") || (object && !owned)).then_some("rezoom")
}

/// The voice rarely misses the present tense, so only the past gets help.
fn read(n: &Near) -> Option<&'static str> {
    // "Has read access" is about reading.
    if any(&n.next, "access permission permissions speed speeds operation operations bandwidth latency performance") || (n.next == "only" && any(n.prev(), "a as in is are the")) {
        return None;
    }
    let head = n.head();
    if any(head, "haven't hasn't hadn't isn't aren't wasn't weren't is are was were be been being have has had having i've we've you've they've he's she's it's") {
        return Some("red");
    }
    if modal(head) {
        return None;
    }
    // "He read", but "did he read", "made him read" and "suggested he read".
    let free = !n.back.iter().skip(1).any(|w| {
        modal(w) || any(w, "let make makes made help helps helped have had") || ["suggest", "recommend", "insist", "demand", "ask"].iter().any(|s| w.starts_with(s))
    });
    if any(head, "he she") && free {
        return Some("red");
    }
    // "Books read by millions".
    if n.next == "by" && head.ends_with('s') && !n.after.starts_with(|c: char| c.is_ascii_digit()) {
        return Some("red");
    }
    None
}

/// The voice never says the metal, so this is all about finding it.
fn lead(n: &Near) -> Option<&'static str> {
    const METAL: &str = "poisoning pipe pipes paint paints dust pellet pellets mine mines miner miners mining ore ores solder bullet bullets \
        acetate oxide sulfide sulphide nitrate arsenate isotope isotopes ions apron aprons smelter smelters smelting contamination plumbing crystal weight weights";
    if any(&n.next, METAL) || (n.next == "exposure" && n.prev() != "the") {
        return Some("led");
    }
    // Otherwise it must stand alone as a noun: "of lead.", "lead is", "copper and lead".
    let alone = n.next.is_empty() || (n.next == "to" && any(n.prev(), "with in")) || any(&n.next, "is was has and or in from can are were than levels concentrations tends");
    let mass = n.back.is_empty()
        || any(n.prev(), "of with in as and or than into from like contain contains contained containing more no some any much less molten to for");
    if !alone || !mass {
        return None;
    }
    const AMOUNT: &str = "made level levels trace traces amount amounts sheet sheets deposit deposits plate plates compound compounds strip strips \
        layer layers tons tonnes content free piece pieces pounds lump lumps";
    let before = n.back.get(1).map_or("", |s| s);
    if (n.prev() == "of" && any(before, AMOUNT)) || n.prev().starts_with("contain") || (n.prev() == "as" && before == "heavy")
        || (any(n.prev(), "to with in") && any(before, "exposed exposure lined covered coated"))
        || (n.back.is_empty() && any(&n.next, "is was has tends")) {
        return Some("led");
    }
    let about = "mercury zinc copper tin iron antimony arsenic cadmium nickel alloy alloys solder pewter smelter toxic neurotoxin contaminated contamination \
        pipes pipe paint gasoline petrol poisoning ore ores molten melted metal metals atomic radiation bullets blood soil pigment toxin toxins";
    n.all.iter().any(|w| any(w, about)).then_some("led")
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The sentence with the respelling in place.
    fn say(s: &str) -> String {
        let t: Vec<&str> = s.split_whitespace().collect();
        (0..t.len()).map(|i| pick(&t, i).unwrap_or(bare(t[i]))).collect::<Vec<_>>().join(" ")
    }
    #[test]
    fn clear_cases() {
        for (s, w) in [
            ("Play will resume shortly.", "rezoom"), ("The two resume their lives.", "rezoom"), ("Resume reading.", "Rezoom"),
            ("It can be read by anyone.", "red"), ("He read it twice.", "red"), ("I have never read it.", "red"), ("I haven't read it.", "red"), ("Classes resume this fall.", "rezoom"),
            ("The pipes were made of lead.", "led"), ("Lead poisoning is common.", "Led"), ("Copper, zinc and lead are mined.", "led"), ("Use lead-free solder.", "led-free"),
        ] {
            assert!(say(s).split(' ').any(|x| x == w), "{s} -> {}", say(s));
        }
    }
    #[test]
    fn unclear_cases_are_left_alone() {
        for s in [
            "Send me your resume the next day.", "Resume writing is hard.", "A resume in the pile.",
            "I read a lot.", "I want to read it.", "We didn't read it.", "They should not read it.", "The app has read access.", "Get lead sheets for this song.", "Send a cover letter and resume to us.", "People read more now.", "He suggested she read it.", "The books I read last year.",
            "He took the lead in the race.", "The lead singer of the band.", "This may lead to trouble with metal pipes.", "She is in the lead.", "A lead role in Metal.",
            "This is especially …read more",
        ] {
            let out = say(s).to_lowercase();
            assert!(!["rezoom", "red", "led"].iter().any(|w| out.split(' ').any(|x| x == *w)), "{s} -> {out}");
        }
    }
}