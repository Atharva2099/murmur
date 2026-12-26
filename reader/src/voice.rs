//! The voice, copied from Murmur's `engine.rs`. The model and the voices are Murmur's own files.

use crate::pieces::Pieces;
use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, Session, SpeechOptions, SpeechStream, Synth};

const MISSING: &str = "Murmur's voice isn't installed. Run install.sh in the murmur folder.";
const DAMAGED: &str = "Murmur's voice files look damaged. Run install.sh in the murmur folder.";
const FILES: [&str; 3] = ["config.json", "model.q8.gguf", "tokenizer.json"];

/// Whether a GGUF file of `size` bytes could be what its first 24 bytes say. ptts makes room for
/// as many tensors and settings as are claimed, so an impossible count would end the app.
fn plausible(head: &[u8], size: u64) -> bool {
    let number = |at: usize| head.get(at..at + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
    // Every tensor takes at least 24 bytes to describe, and every setting at least 13.
    head.starts_with(b"GGUF") && number(8).is_some_and(|n| n <= size / 24) && number(16).is_some_and(|n| n <= size / 13)
}

fn check(dir: &std::path::Path) -> Result<(), &'static str> {
    use std::io::Read;
    if !FILES.iter().all(|f| dir.join(f).is_file()) {
        return Err(MISSING);
    }
    let mut head = [0; 24];
    let size = std::fs::File::open(dir.join(FILES[1])).and_then(|mut f| {
        f.read_exact(&mut head)?;
        Ok(f.metadata()?.len())
    });
    if size.is_ok_and(|s| plausible(&head, s)) { Ok(()) } else { Err(DAMAGED) }
}

/// Murmur's folder. Only ever read.
fn home() -> String {
    std::env::var("HOME").unwrap_or_default() + "/Library/Application Support/Murmur"
}

/// The voices on disk, by name.
pub fn voices() -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(home() + "/voices")
        .into_iter()
        .flatten()
        .filter_map(|f| f.ok()?.file_name().to_str()?.strip_suffix(".safetensors").map(String::from))
        .collect();
    all.sort();
    all
}

pub struct Voice {
    synth: Synth,
    session: Option<(String, Session)>,
}

impl Voice {
    pub fn load() -> Result<Voice, String> {
        // Murmur's model, read and never written. This app downloads nothing.
        let dir = home() + "/model";
        check(dir.as_ref())?;
        let pieces = Pieces::open(&std::path::Path::new(&dir).join(FILES[2])).ok_or(DAMAGED)?;
        // What the library says is left out: it can be long, and names files in full.
        let ck = Checkpoint::resolve(dir, ResolveOptions { quant: Quant::Q80, weights: None }).map_err(|_| DAMAGED.to_string())?;
        let synth = ck
            .builder(Lang::En)
            // Ours, in place of the one ptts would read the same file with.
            .tokenizer(Box::new(pieces))
            .device(DeviceKind::Cpu)
            .inline_decode(true)
            .build()
            .map_err(|_| DAMAGED.to_string())?;
        Ok(Voice { synth, session: None })
    }
    pub fn rate(&self) -> u32 {
        self.synth.sample_rate()
    }
    /// Reads the voice and makes its session, as the first sentence would.
    pub fn ready(&mut self, voice: &str) -> Result<&Session, String> {
        if self.session.as_ref().is_none_or(|s| s.0 != voice) {
            self.session = None;
            let file = format!("{}/voices/{voice}.safetensors", home());
            if !self.synth.voices().iter().any(|v| v == voice) {
                if !std::path::Path::new(&file).is_file() {
                    return Err(MISSING.into());
                }
                self.synth.add_voice_file(voice, file.as_ref()).map_err(|_| DAMAGED.to_string())?;
            }
            let s = self.synth.session_default(&SpeechOptions::default().voice(voice)).map_err(|_| DAMAGED.to_string())?;
            self.session = Some((voice.into(), s));
        }
        Ok(&self.session.as_ref().unwrap().1)
    }
    pub fn stream(&mut self, voice: &str, say: &str, seed: u64) -> Result<SpeechStream, String> {
        self.ready(voice)?.stream_seeded(say, seed).map_err(|e| e.to_string())
    }
}

/// Where pauses belong in `say`, and where they do not: at punctuation, and either side of a
/// number ("GPT 6 point 3"). Both as fractions of its length.
pub fn seams(say: &str) -> (Vec<f32>, Vec<f32>) {
    let (mut marks, mut joints) = (vec![], vec![]);
    let total = say.trim_end().len().max(1) as f32;
    let numeric = |w: &str| w == "point" || w.contains(|c: char| c.is_ascii_digit());
    let mut at = 0;
    let words: Vec<&str> = say.split(' ').collect();
    for pair in words.windows(2) {
        at += pair[0].len();
        if pair[0].ends_with(|c: char| c.is_ascii_punctuation() && c != '\'') {
            marks.push(at as f32 / total);
        } else if numeric(pair[0]) || numeric(pair[1]) {
            joints.push(at as f32 / total);
        }
        at += 1;
    }
    (marks, joints)
}

/// How near a joint a pause must be to count as inside it, as a fraction of the sentence.
const NEAR: f32 = 0.12;
/// Characters a second faster than the voice speaks: at most 20.6 was measured (123 sentences,
/// three voices, half of them under 15.1). So a sentence still being made lasts at least this long.
const FASTEST: f32 = 22.0;

/// Seconds of `say`'s sound that can be played while the rest is still being made: what lies safely
/// before the first place a gap could be closed. Everything, if there is no such place; nothing,
/// if the part would be too short, at this speed, to last until the rest is made.
pub fn early(say: &str, speed: f32) -> f32 {
    let Some(&first) = seams(say).1.first() else { return f32::INFINITY };
    let len = say.trim_end().len() as f32;
    // Less 0.3 s: half of a long pause, which starts that far before its middle.
    let safe = (first - NEAR) * len / FASTEST - 0.3;
    // The sentence is made several times faster than it is said.
    if safe >= (len / 60.0).max(0.5) * speed { safe } else { 0.0 }
}

/// Closes gaps the voice left inside a name or number, whatever the name. Other pauses are the
/// sentence's own rhythm and stay. Nothing before the sample `from` is touched: it has been sent to
/// be heard, and a gap that reaches back into it stays.
pub fn close_gaps(pcm: &mut Vec<f32>, rate: u32, say: &str, from: usize) {
    const KEEP: usize = 5;
    let (marks, joints) = seams(say);
    let win = rate as usize / 100;
    let level: Vec<f32> = pcm.chunks(win).map(|w| (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt()).collect();
    let floor = level.iter().fold(0f32, |a, b| a.max(*b)) * 0.05;
    let loud = |r: &f32| *r > floor;
    let (Some(a), Some(b)) = (level.iter().position(loud), level.iter().rposition(loud)) else { return };
    let near = |spots: &[f32], t: f32| spots.iter().map(|s| (s - t).abs()).fold(f32::MAX, f32::min);
    let mut cuts = vec![];
    let mut i = a;
    while i < b {
        let n = level[i..b].iter().take_while(|r| !loud(r)).count();
        // Under 80 ms is how a "p" or "t" sounds, not a pause.
        if n >= 8 {
            let t = (i + n / 2 - a) as f32 / (b - a) as f32;
            let start = (i + KEEP / 2 + 1) * win;
            if near(&joints, t) < near(&marks, t) && near(&joints, t) < NEAR && start >= from {
                cuts.push(start..(i + n - KEEP / 2) * win);
            }
        }
        i += n.max(1);
    }
    for c in cuts.into_iter().rev() {
        // Blend over 5 ms so the join does not click.
        let fade = (win / 2).min(c.len());
        for k in 0..fade {
            let x = k as f32 / fade as f32;
            pcm[c.start + k] = pcm[c.start + k] * (1.0 - x) + pcm[c.end - fade + k] * x;
        }
        pcm.drain(c.start + fade..c.end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_model_is_told_from_a_missing_one() {
        let header = |tensors: u64, settings: u64| [&b"GGUF\x03\0\0\0"[..], &tensors.to_le_bytes(), &settings.to_le_bytes()].concat();
        let size = 64_000_000;
        assert!(plausible(&header(185, 0), size));
        assert!(!plausible(&header(u64::MAX, 0), size) && !plausible(&header(185, 1 << 60), size));
        assert!(!plausible(b"GGML and more of the same....", size) && !plausible(b"GGUF", size));
        let dir = std::env::temp_dir().join(format!("murmur-reader-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(check(&dir), Err(MISSING));
        for f in FILES {
            std::fs::write(dir.join(f), header(u64::MAX, u64::MAX)).unwrap();
        }
        assert_eq!(check(&dir), Err(DAMAGED));
        std::fs::write(dir.join(FILES[1]), header(0, 0)).unwrap();
        assert_eq!(check(&dir), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
    fn tone(ms: usize) -> Vec<f32> {
        (0..ms * 24).map(|i| (i as f32 * 0.05).sin() * 0.3).collect()
    }
    fn quiet(ms: usize) -> Vec<f32> {
        vec![0.0; ms * 24]
    }
    #[test]
    fn only_gaps_in_names_close() {
        // "Worse, and GPT | 6 point 3 won it": a pause at the comma and one after GPT.
        let say = "It was worse, and also GPT 6 point 3 won it.";
        let mut pcm = [tone(800), quiet(200), tone(550), quiet(200), tone(1100)].concat();
        let before = pcm.len();
        close_gaps(&mut pcm, 24000, say, 0);
        let cut = (before - pcm.len()) / 24;
        assert!((130..=170).contains(&cut), "{cut} ms");
        let mut prose = [tone(800), quiet(200), tone(800)].concat();
        let n = prose.len();
        close_gaps(&mut prose, 24000, "People often stop to think here", 0);
        assert_eq!(prose.len(), n);
        close_gaps(&mut vec![], 24000, "3", 0);
        close_gaps(&mut quiet(500), 24000, "3 4", 0);
    }
}
