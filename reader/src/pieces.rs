//! The voice's tokenizer: text to the model's piece ids and back, read from its `tokenizer.json`.
//!
//! It gives the ids the Hugging Face `tokenizers` crate gives, for the one shape of file the voice
//! has, and takes no other. That shape: "▁" before the text and in place of every space, a word
//! starting at each "▁", each word split into the pieces of the best total score (unigram), bytes
//! for what no piece spells.
//!
//! One difference, on purpose. The file's control tokens all start with a NUL, and Hugging Face
//! gives their ids to text that spells one out. Here such text is read as plain characters, so a
//! document cannot steer the voice.

use serde_json::Value;
use std::collections::HashMap;

/// What stands for a space in a piece.
const SPACE: char = '▁';
/// Taken off the lowest score, for a character no piece spells.
const UNKNOWN: f64 = 10.0;

pub struct Pieces {
    /// Every piece by id, with its score.
    all: Vec<(String, f64)>,
    /// The id of every piece that text can spell: all but the control tokens.
    ids: HashMap<String, u32>,
    /// The ids of `<0x00>` to `<0xFF>`.
    bytes: [u32; 256],
    control: Vec<bool>,
    unknown_score: f64,
    /// The bytes in the longest piece.
    longest: usize,
}

impl Pieces {
    /// Reads the file. Nothing if it cannot be read or is not of the shape handled here.
    pub fn open(path: &std::path::Path) -> Option<Pieces> {
        Pieces::parse(&std::fs::read(path).ok()?)
    }

    fn parse(json: &[u8]) -> Option<Pieces> {
        let file: Value = serde_json::from_slice(json).ok()?;
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(String::from);
        let is = |v: &Value, key: &str, want: &str| text(v, key).as_deref() == Some(want);
        let metaspace = |v: &Value| {
            is(v, "type", "Metaspace")
                && is(v, "replacement", "▁")
                && is(v, "prepend_scheme", "always")
                && v.get("split") == Some(&Value::Bool(true))
        };
        let (normalizer, decoder, model) = (&file["normalizer"], &file["decoder"], &file["model"]);
        let decoders = decoder["decoders"].as_array()?;
        let handled = is(normalizer, "type", "Prepend")
            && is(normalizer, "prepend", "▁")
            && metaspace(&file["pre_tokenizer"])
            && is(decoder, "type", "Sequence")
            && decoders.len() == 3
            && metaspace(&decoders[0])
            && is(&decoders[1], "type", "ByteFallback")
            && is(&decoders[2], "type", "Fuse")
            && ["post_processor", "truncation", "padding"].iter().all(|k| file[*k].is_null())
            && is(model, "type", "Unigram")
            && model["byte_fallback"] == Value::Bool(true);
        if !handled {
            return None;
        }
        let all = model["vocab"]
            .as_array()?
            .iter()
            .map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_f64()?)))
            .collect::<Option<Vec<_>>>()?;
        let unknown = u32::try_from(model["unk_id"].as_u64()?).ok().filter(|&id| (id as usize) < all.len())?;
        let mut control = vec![false; all.len()];
        for token in file["added_tokens"].as_array()? {
            let id = usize::try_from(token["id"].as_u64()?).ok()?;
            let content = token["content"].as_str()?;
            let plain = ["single_word", "lstrip", "rstrip", "normalized"].iter().all(|k| token[*k] == Value::Bool(false));
            if !(plain && token["special"] == Value::Bool(true) && content.starts_with('\0') && all.get(id)?.0 == content) {
                return None;
            }
            control[id] = true;
        }
        if !control[unknown as usize] {
            return None;
        }
        let mut ids = HashMap::with_capacity(all.len());
        let mut longest = 0;
        for (id, (piece, _)) in all.iter().enumerate() {
            if !control[id] {
                longest = longest.max(piece.len());
                if piece.is_empty() || ids.insert(piece.clone(), u32::try_from(id).ok()?).is_some() {
                    return None;
                }
            }
        }
        let mut bytes = [0; 256];
        for (byte, id) in bytes.iter_mut().enumerate() {
            *id = *ids.get(&format!("<0x{byte:02X}>"))?;
        }
        let unknown_score = all.iter().map(|p| p.1).fold(f64::INFINITY, f64::min) - UNKNOWN;
        Some(Pieces { all, ids, bytes, control, unknown_score, longest })
    }

    /// Adds the ids of one word: the split into pieces with the highest total score.
    fn word(&self, word: &str, out: &mut Vec<u32>) {
        // For each place in the word: the best score of a split ending there, where its last piece
        // starts, and that piece's id (none for an unknown character).
        let mut best: Vec<Option<(f64, usize, Option<u32>)>> = vec![None; word.len() + 1];
        // Of two equal scores the first found stays, which has the longer last piece.
        let offer = |slot: &mut Option<(f64, usize, Option<u32>)>, score: f64, start: usize, id: Option<u32>| {
            if slot.is_none_or(|s| score > s.0) {
                *slot = Some((score, start, id));
            }
        };
        for (start, c) in word.char_indices() {
            let so_far = best[start].map_or(0.0, |b| b.0);
            let next = start + c.len_utf8();
            let mut alone = false;
            let mut end = next;
            while end <= word.len() && end - start <= self.longest {
                if let Some(&id) = word.get(start..end).and_then(|p| self.ids.get(p)) {
                    offer(&mut best[end], self.all[id as usize].1 + so_far, start, Some(id));
                    alone |= end == next;
                }
                end += 1;
            }
            if !alone {
                offer(&mut best[next], self.unknown_score + so_far, start, None);
            }
        }
        let from = out.len();
        let mut end = word.len();
        while let Some((_, mut start, id)) = best[end] {
            match id {
                Some(id) => out.push(id),
                None => {
                    // Unknown characters in a row are one run, written as its bytes.
                    while let Some((_, earlier, None)) = best[start] {
                        start = earlier;
                    }
                    // Backwards, as everything here is until the end.
                    match word.get(start..end).and_then(|run| self.ids.get(run)) {
                        Some(&id) => out.push(id),
                        None => out.extend(word.as_bytes()[start..end].iter().rev().map(|&b| self.bytes[b as usize])),
                    }
                }
            }
            end = start;
        }
        out[from..].reverse();
    }

    fn ids_of(&self, text: &str) -> Vec<u32> {
        let mut out = vec![];
        if text.is_empty() {
            return out;
        }
        let mut s = String::with_capacity(text.len() + 2 * SPACE.len_utf8());
        s.push(SPACE);
        s.extend(text.chars().map(|c| if c == ' ' { SPACE } else { c }));
        let mut start = 0;
        for (at, _) in s.match_indices(SPACE).skip(1) {
            self.word(&s[start..at], &mut out);
            start = at;
        }
        self.word(&s[start..], &mut out);
        out
    }

    fn text_of(&self, ids: &[u32]) -> String {
        // Control tokens and ids past the end say nothing.
        let pieces = ids.iter().filter(|&&id| self.control.get(id as usize) == Some(&false));
        let mut out = String::new();
        let mut run: Vec<u8> = vec![];
        let flush = |run: &mut Vec<u8>, out: &mut String| {
            match std::str::from_utf8(run) {
                Ok(s) => out.push_str(s),
                Err(_) => out.extend(run.iter().map(|_| char::REPLACEMENT_CHARACTER)),
            }
            run.clear();
        };
        for (i, &id) in pieces.enumerate() {
            let piece = self.all[id as usize].0.as_str();
            let byte = (piece.len() == 6 && piece.starts_with("<0x") && piece.ends_with('>'))
                .then(|| u8::from_str_radix(piece.get(3..5)?, 16).ok())
                .flatten();
            if let Some(byte) = byte {
                run.push(byte);
                continue;
            }
            flush(&mut run, &mut out);
            // The first piece's marks are dropped; later ones are spaces.
            out.extend(piece.chars().filter_map(|c| match c {
                SPACE if i == 0 => None,
                SPACE => Some(' '),
                c => Some(c),
            }));
        }
        flush(&mut run, &mut out);
        out
    }
}

impl ptts::Tokenizer for Pieces {
    fn encode(&self, text: &str) -> xn::Result<Vec<u32>> {
        Ok(self.ids_of(text))
    }

    fn decode(&self, ids: &[u32]) -> xn::Result<String> {
        Ok(self.text_of(ids))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Ids: 0 a control token, then `WORDS`, then the 256 bytes.
    const WORDS: [(&str, f64); 13] = [
        ("▁", -1.0),
        ("a", -2.0),
        ("b", -2.0),
        ("c", -2.0),
        ("ab", -4.0),
        ("bc", -4.0),
        ("▁a", -1.5),
        ("é", -3.0),
        ("<", -5.0),
        ("x", -2.0),
        ("0", -3.0),
        (">", -5.0),
        ("▁ab", -2.0),
    ];
    const BYTE: u32 = 1 + WORDS.len() as u32;

    fn file() -> Value {
        let metaspace = json!({"type": "Metaspace", "replacement": "▁", "prepend_scheme": "always", "split": true});
        let mut vocab = vec![json!(["\0<s>", 0.0])];
        vocab.extend(WORDS.map(|(p, s)| json!([p, s])));
        vocab.extend((0..256).map(|b| json!([format!("<0x{b:02X}>"), -6.0])));
        json!({
            "added_tokens": [{"id": 0, "content": "\0<s>", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true}],
            "normalizer": {"type": "Prepend", "prepend": "▁"},
            "pre_tokenizer": metaspace.clone(),
            "post_processor": null,
            "decoder": {"type": "Sequence", "decoders": [metaspace, {"type": "ByteFallback"}, {"type": "Fuse"}]},
            "model": {"type": "Unigram", "unk_id": 0, "byte_fallback": true, "vocab": vocab},
        })
    }

    fn pieces() -> Pieces {
        Pieces::parse(file().to_string().as_bytes()).unwrap()
    }

    fn id(piece: &str) -> u32 {
        1 + WORDS.iter().position(|w| w.0 == piece).unwrap() as u32
    }

    #[test]
    fn words_are_split_for_the_best_score() {
        let p = pieces();
        let of = |words: &[&str]| words.iter().map(|w| id(w)).collect::<Vec<_>>();
        assert_eq!(p.ids_of(""), [0u32; 0]);
        assert_eq!(p.ids_of("a"), of(&["▁a"]));
        assert_eq!(p.ids_of("abc"), of(&["▁ab", "c"]));
        // "a b c", "ab c" and "a bc" all score the same: the longer last piece wins, then again.
        assert_eq!(p.ids_of("xabc"), of(&["▁", "x", "a", "bc"]));
        assert_eq!(p.ids_of("cab"), of(&["▁", "c", "ab"]));
        assert_eq!(p.ids_of("ab  c"), of(&["▁ab", "▁", "▁", "c"]));
        assert_eq!(p.ids_of(" a"), of(&["▁", "▁a"]));
        assert_eq!(p.ids_of("▁a"), of(&["▁", "▁a"]));
        assert_eq!(p.ids_of("é"), of(&["▁", "é"]));
    }

    #[test]
    fn what_no_piece_spells_is_written_as_bytes() {
        let p = pieces();
        let bytes = |s: &str| s.bytes().map(|b| BYTE + u32::from(b)).collect::<Vec<_>>();
        for unknown in ["z", "zz", "🙂", "e\u{301}", "\n", "\t"] {
            let want = [vec![id("▁")], bytes(unknown)].concat();
            assert_eq!(p.ids_of(unknown), want, "{unknown:?}");
            assert_eq!(p.text_of(&p.ids_of(unknown)), unknown);
        }
        assert_eq!(p.ids_of("az🙂b"), [vec![id("▁a")], bytes("z🙂"), vec![id("b")]].concat());
    }

    #[test]
    fn a_control_token_spelled_out_is_only_text() {
        let p = pieces();
        assert!(!p.ids_of("\0<s>").contains(&0));
    }

    #[test]
    fn ids_turn_back_into_text() {
        let p = pieces();
        for say in ["a", "ab c", "é a  b", "abc 0x>"] {
            assert_eq!(p.text_of(&p.ids_of(say)), say);
        }
        assert_eq!(p.text_of(&[id("▁ab"), id("▁a")]), "ab a");
        assert_eq!(p.text_of(&[0, 9999, id("▁a")]), "a");
        assert_eq!(p.text_of(&[BYTE + 0xC3, id("a"), BYTE + 0xA9]), "\u{fffd}a\u{fffd}");
        assert_eq!(p.text_of(&[BYTE + 0xC3, 0, BYTE + 0xA9]), "é");
        assert_eq!(p.text_of(&[]), "");
    }

    #[test]
    fn another_shape_of_file_is_refused() {
        let refused = |change: fn(&mut Value)| {
            let mut f = file();
            change(&mut f);
            Pieces::parse(f.to_string().as_bytes()).is_none()
        };
        assert!(!refused(|_| {}));
        assert!(refused(|f| f["model"]["type"] = json!("BPE")));
        assert!(refused(|f| f["model"]["byte_fallback"] = json!(false)));
        assert!(refused(|f| f["model"]["unk_id"] = json!(9999)));
        assert!(refused(|f| f["model"]["vocab"] = json!([["a", "b"]])));
        assert!(refused(|f| f["normalizer"] = json!(null)));
        assert!(refused(|f| f["pre_tokenizer"]["prepend_scheme"] = json!("first")));
        assert!(refused(|f| f["decoder"]["decoders"] = json!([])));
        assert!(refused(|f| f["added_tokens"][0]["content"] = json!("<s>")));
        assert!(refused(|f| f["added_tokens"][0]["id"] = json!(9999)));
        assert!(Pieces::parse(b"not json").is_none() && Pieces::parse(b"{}").is_none());
    }
}
