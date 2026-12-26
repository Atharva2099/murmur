//! The playback loop: makes the speech a few seconds ahead, knows which sentence is being heard,
//! and rests when left alone. It runs on its own thread and gets plain data only. The voice and
//! the sound output are behind traits, so all of it is tested with stand-ins: no model, no sound.

use crate::reader::Pos;
use crate::voice::{close_gaps, early};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// Speech made ahead of the listener. Enough to ride out a busy moment, little enough to waste.
const AHEAD: f32 = 8.0;
/// The model leaves memory after this long unused.
pub const UNLOAD: Duration = Duration::from_secs(120);
/// How far into a sentence Back still goes to the one before.
const INTO: Duration = Duration::from_millis(1800);
/// How often the sound is looked at while playing.
const LOOK: Duration = Duration::from_millis(80);

pub type Chunks = Box<dyn Iterator<Item = Result<Vec<f32>, String>>>;

pub trait Speech {
    fn rate(&self) -> u32;
    /// Does ahead of time what the first sentence would have to.
    fn ready(&mut self, voice: &str) -> Result<(), String>;
    fn begin(&mut self, voice: &str, say: &str, seed: u64) -> Result<Chunks, String>;
}

pub trait Sound {
    fn push(&self, id: usize, pcm: &[f32]);
    /// Seconds not yet heard, at 1x.
    fn left(&self) -> f32;
    /// The id of what is being heard.
    fn sentence(&self) -> Option<usize>;
    fn start(&self) -> bool;
    fn pause(&self);
    fn drain(&self);
    fn is_running(&self) -> bool;
    fn speed(&self, s: f32);
}

/// Everything outside the loop.
pub trait World {
    type Voice: Speech;
    type Out: Sound;
    fn voice(&mut self) -> Result<Self::Voice, String>;
    fn output(&mut self, rate: u32, speed: f32) -> Result<Self::Out, String>;
    fn now(&self) -> Instant;
    /// The model and queue were just dropped.
    fn freed(&mut self);
}

/// A sentence, as plain data.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub pos: Pos,
    pub say: String,
    pub rest: f32,
}

pub enum Cmd {
    /// The sentences of a document: some of it, up to the page number `beyond`, or all (`complete`).
    Lines { generation: u64, lines: Vec<Line>, beyond: usize, complete: bool },
    /// Go to a sentence, and read from there if `play`. `why` is for the test log.
    Seek { generation: u64, seq: u64, at: Pos, play: bool, why: &'static str },
    /// Stop speaking and keep the place. Unlike `Toggle`, it never starts anything.
    Pause { seq: u64 },
    Toggle { seq: u64 },
    Step { seq: u64, forward: bool },
    Stop { seq: u64 },
    /// Nothing changes; the window wants to hear how things are.
    Sync { seq: u64 },
    /// The output device went, or the Mac is going to sleep: the queue made for it is dropped,
    /// and reading on starts the sentence afresh on whatever is there then.
    Lost { seq: u64 },
    /// The document is gone.
    Close { generation: u64 },
    Speed(f32),
    Voice(String),
    /// Something may be about to be read. Says nothing, whatever comes of it.
    Warm,
}

/// How things stand. Sent whenever it changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub generation: u64,
    /// The last command seen, to tell news from what was sent before it.
    pub seq: u64,
    /// The sentence being heard, or about to be.
    pub at: Option<Pos>,
    pub playing: bool,
    /// Playing, with nothing to hear yet.
    pub preparing: bool,
    /// All there is has been made, or the sentence asked for is not there yet.
    pub starved: bool,
    /// The page number whose sentences are wanted.
    pub need: Option<usize>,
    /// Read to the end.
    pub done: bool,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Status(Status),
    /// A sentence is being started afresh, and why. Only the test log shows it.
    Restart { why: &'static str, at: Pos },
    /// A step left the sentences there are.
    Beyond { generation: u64, forward: bool },
    Note { generation: u64, text: String },
}

/// A sentence handed to the sound output, or being made for it: with the words it is being made
/// from, which a new layout may spell a little differently.
struct Queued {
    id: usize,
    pos: Pos,
    say: String,
    rest: f32,
}

fn speakable(say: &str) -> bool {
    say.chars().any(char::is_alphanumeric)
}

/// The line starting at `pos`; after a new layout that moved it, the nearest thing to it on that
/// page. Only the whole document may send the place on to a later page: part of it that does not
/// reach the place says nothing about where it went.
fn locate(lines: &[Line], pos: Pos, say: &str, complete: bool) -> Option<usize> {
    let on = || lines.iter().enumerate().filter(|(_, l)| l.pos.page == pos.page);
    lines
        .iter()
        .position(|l| l.pos == pos)
        .or_else(|| on().find(|(_, l)| l.say == say).map(|l| l.0))
        .or_else(|| on().filter(|(_, l)| l.pos.at <= pos.at).max_by_key(|(_, l)| l.pos.at).map(|l| l.0))
        .or_else(|| complete.then(|| lines.iter().position(|l| l.pos.page >= pos.page)).flatten())
}

pub struct Engine<W: World, F: FnMut(Event)> {
    world: W,
    emit: F,
    speed: f32,
    voice_name: String,
    unload_after: Duration,
    voice: Option<W::Voice>,
    out: Option<W::Out>,
    stream: Option<Chunks>,
    /// The sound of the sentence being made, how much of it has been sent to be heard, and how much
    /// may be before all of it is made.
    batch: Vec<f32>,
    sent: usize,
    early: usize,
    queued: VecDeque<Queued>,
    ids: usize,
    lines: Vec<Line>,
    /// The first page number past these sentences.
    beyond: usize,
    complete: bool,
    /// A newer part of the document that does not reach the current place, kept for a jump there.
    spare: Option<(Vec<Line>, usize)>,
    /// A sentence asked for that no list has yet. There is no `cur` while there is this.
    sought: Option<Pos>,
    generation: u64,
    seq: u64,
    /// Being heard, and being made.
    cur: Option<usize>,
    next: usize,
    playing: bool,
    started: bool,
    draining: bool,
    done: bool,
    /// Time spent hearing the current sentence: before `since`, and from it.
    heard: Duration,
    since: Option<Instant>,
    rested: Instant,
    last: Status,
}

impl<W: World, F: FnMut(Event)> Engine<W, F> {
    pub fn new(world: W, speed: f32, voice_name: String, unload_after: Duration, emit: F) -> Self {
        let rested = world.now();
        Engine {
            world, emit, speed, voice_name, unload_after,
            voice: None, out: None, stream: None, batch: vec![], sent: 0, early: 0, queued: VecDeque::new(), ids: 0,
            lines: vec![], beyond: 0, complete: false, spare: None, sought: None, generation: 0, seq: 0,
            cur: None, next: 0, playing: false, started: false, draining: false, done: false,
            heard: Duration::ZERO, since: None, rested, last: Status::default(),
        }
    }

    pub fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let cmd = if self.has_work() {
                match rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return,
                }
            } else {
                // Waiting for pages with nothing left to hear, or at rest with nothing loaded,
                // only a command can change anything: no wake-ups.
                let wait = if self.playing {
                    let heard = self.out.as_ref().and_then(Sound::sentence).is_some();
                    (heard || !self.starved()).then_some(LOOK)
                } else {
                    (self.voice.is_some() || self.out.is_some()).then(|| self.unload_after.saturating_sub(self.world.now() - self.rested))
                };
                match wait {
                    None => match rx.recv() {
                        Ok(c) => Some(c),
                        Err(_) => return,
                    },
                    Some(t) => match rx.recv_timeout(t) {
                        Ok(c) => Some(c),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    },
                }
            };
            match cmd {
                Some(c) => self.handle(c),
                None => self.step(),
            }
        }
    }

    /// How many of the sentences can be made. The last one of a part may be cut short where the
    /// part ends, and the rest of it would then never be read: it waits for a list that goes on.
    fn whole(&self) -> usize {
        self.lines.len().saturating_sub(usize::from(!self.complete))
    }

    fn starved(&self) -> bool {
        self.playing && (self.sought.is_some() || (!self.complete && self.stream.is_none() && self.next >= self.whole()))
    }

    fn has_work(&self) -> bool {
        self.playing
            && self.sought.is_none()
            && !self.draining
            && (self.stream.is_some() || self.next < self.whole())
            && self.out.as_ref().is_none_or(|o| o.left() < AHEAD * self.speed)
    }

    fn report(&mut self) {
        let heard = self.out.as_ref().and_then(Sound::sentence).is_some();
        let now = Status {
            generation: self.generation,
            seq: self.seq,
            at: self.sought.or_else(|| self.cur.map(|i| self.lines[i].pos)),
            playing: self.playing,
            preparing: self.playing && (!self.started || (self.starved() && !heard)),
            starved: self.starved(),
            need: self.sought.map(|p| p.page).or_else(|| self.starved().then_some(self.beyond)),
            done: self.done,
        };
        if now != self.last {
            self.last = now.clone();
            (self.emit)(Event::Status(now));
        }
    }

    /// Drops the sound, made and being made, so that the current sentence starts afresh.
    fn hush(&mut self) {
        self.stream = None;
        self.batch.clear();
        self.sent = 0;
        self.queued.clear();
        self.out = None;
        self.started = false;
        self.draining = false;
        self.next = self.cur.unwrap_or(0);
        self.since = None;
    }

    fn seek(&mut self, i: usize, play: bool, why: &'static str) {
        (self.emit)(Event::Restart { why, at: self.lines[i].pos });
        (self.cur, self.sought) = (Some(i), None);
        self.hush();
        (self.playing, self.done, self.heard) = (play, false, Duration::ZERO);
        self.rested = self.world.now();
    }

    fn stop(&mut self) {
        self.hush();
        (self.cur, self.sought, self.next, self.playing, self.done) = (None, None, 0, false, false);
        self.rested = self.world.now();
    }

    fn pause(&mut self) {
        let now = self.world.now();
        if let Some(t) = self.since.take() {
            self.heard += now - t;
        }
        self.playing = false;
        self.rested = now;
        if let Some(o) = &self.out {
            o.pause();
        }
    }

    fn resume(&mut self, i: usize) {
        self.playing = true;
        // Nothing made is left (unloaded, or only moved here): the sentence starts afresh.
        if self.out.is_none() {
            (self.emit)(Event::Restart { why: "resume", at: self.lines[i].pos });
        }
        match &self.out {
            Some(o) if self.started && !o.start() => self.seek(i, true, "resume"),
            Some(_) if self.started => self.since = Some(self.world.now()),
            _ => {}
        }
    }

    /// The nearest sentence with something to say, at `i` or beyond it that way.
    fn speakable_from(&self, i: usize, forward: bool) -> Option<usize> {
        let ok = |&k: &usize| speakable(&self.lines[k].say);
        if forward { (i..self.lines.len()).find(ok) } else { (0..(i + 1).min(self.lines.len())).rev().find(ok) }
    }

    /// Goes to a sentence, or waits for the pages that have it.
    fn go_to(&mut self, at: Pos, play: bool, why: &'static str) {
        let mut found = locate(&self.lines, at, "", self.complete);
        if found.is_none() {
            if let Some((lines, beyond)) = self.spare.take_if(|s| locate(&s.0, at, "", false).is_some()) {
                (self.lines, self.beyond) = (lines, beyond);
                found = locate(&self.lines, at, "", false);
            }
        }
        match found {
            Some(i) => {
                match self.speakable_from(i, true).or_else(|| self.speakable_from(i, false)) {
                    Some(k) => self.seek(k, play, why),
                    None => self.stop(),
                }
            }
            // The whole document is here and does not have it.
            None if self.complete => self.stop(),
            None => {
                self.stop();
                (self.sought, self.playing) = (Some(at), play);
            }
        }
    }

    pub fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Lines { generation, lines, beyond, complete } => self.take(generation, lines, beyond, complete),
            Cmd::Seek { generation, seq, at, play, why } => {
                self.seq = seq;
                if generation == self.generation {
                    self.go_to(at, play, why);
                }
            }
            Cmd::Pause { seq } => {
                self.seq = seq;
                if self.sought.is_some() {
                    self.playing = false;
                } else if self.playing {
                    self.pause();
                }
            }
            Cmd::Toggle { seq } => {
                self.seq = seq;
                match self.cur {
                    _ if self.sought.is_some() => self.playing = !self.playing,
                    Some(_) if self.playing => self.pause(),
                    Some(i) if self.done => self.seek(i, true, "again"),
                    Some(i) => self.resume(i),
                    None => {}
                }
            }
            Cmd::Step { seq, forward } => {
                self.seq = seq;
                let into = self.heard + self.since.map_or(Duration::ZERO, |t| self.world.now() - t);
                match self.cur {
                    Some(i) if !forward && into > INTO => self.seek(i, self.playing, "step back to start"),
                    Some(i) => {
                        let to = if forward { self.speakable_from(i + 1, true) } else { i.checked_sub(1).and_then(|k| self.speakable_from(k, false)) };
                        match to {
                            Some(k) => self.seek(k, self.playing, "step"),
                            None if !self.complete => (self.emit)(Event::Beyond { generation: self.generation, forward }),
                            None => {}
                        }
                    }
                    None => (self.emit)(Event::Beyond { generation: self.generation, forward }),
                }
            }
            Cmd::Stop { seq } => {
                self.seq = seq;
                self.stop();
                // With no place to keep, the newest list is the one to have.
                if let Some((lines, beyond)) = self.spare.take() {
                    (self.lines, self.beyond) = (lines, beyond);
                }
            }
            Cmd::Lost { seq } => {
                self.seq = seq;
                if self.playing {
                    self.pause();
                }
                self.hush();
            }
            Cmd::Sync { seq } => {
                self.seq = seq;
                self.last = Status::default();
            }
            Cmd::Close { generation } => {
                if generation > self.generation {
                    // Closing what was not being read is no use of the voice: it is let go as
                    // long after the last one as before.
                    let rested = (!self.playing).then_some(self.rested);
                    self.stop();
                    self.rested = rested.unwrap_or(self.rested);
                    (self.generation, self.lines, self.complete, self.spare) = (generation, vec![], false, None);
                }
            }
            Cmd::Speed(s) => {
                self.speed = s;
                if let Some(o) = &self.out {
                    o.speed(s);
                }
            }
            Cmd::Warm => {
                // Only when nothing is loaded. It is let go again if nothing comes of it.
                if !self.playing && self.voice.is_none() {
                    // What fails here fails again at the press, which says so.
                    if let Ok(mut voice) = self.world.voice() {
                        let _ = voice.ready(&self.voice_name);
                        self.voice = Some(voice);
                        self.rested = self.world.now();
                    }
                }
            }
            Cmd::Voice(v) => {
                if v != self.voice_name {
                    self.voice_name = v;
                    if let Some(i) = self.cur {
                        self.seek(i, self.playing, "voice");
                    }
                }
            }
        }
        self.report();
    }

    /// A new list of sentences. The place is found again by its position in the text, and sound
    /// made or being made for a position is kept even if the new layout words it a little
    /// differently. Part of a document that does not reach the place moves nothing.
    fn take(&mut self, generation: u64, lines: Vec<Line>, beyond: usize, complete: bool) {
        if generation < self.generation || (generation == self.generation && self.complete && !complete) {
            return;
        }
        if generation > self.generation {
            self.stop();
            (self.lines, self.complete, self.spare) = (vec![], false, None);
            self.generation = generation;
        }
        if let Some(at) = self.sought {
            (self.lines, self.beyond, self.complete, self.spare) = (lines, beyond, complete, None);
            if complete || locate(&self.lines, at, "", complete).is_some() {
                self.go_to(at, self.playing, "take");
            }
            return;
        }
        let Some(was) = self.cur.and_then(|i| self.lines.get(i)).cloned() else {
            (self.lines, self.beyond, self.complete, self.spare) = (lines, beyond, complete, None);
            return;
        };
        let here = locate(&lines, was.pos, &was.say, complete);
        let made = self.queued.back().map(|q| locate(&lines, q.pos, &q.say, complete));
        let (Some(i), false) = (here, made == Some(None)) else {
            if complete {
                (self.lines, self.complete, self.spare) = (lines, complete, None);
                self.stop();
            } else {
                self.spare = Some((lines, beyond));
            }
            return;
        };
        (self.lines, self.beyond, self.complete, self.spare) = (lines, beyond, complete, None);
        self.cur = Some(i);
        // Neither where it was nor what it said: something else is there now.
        if self.lines[i].pos != was.pos && self.lines[i].say != was.say {
            return self.seek(i, self.playing, "take");
        }
        for q in &mut self.queued {
            if let Some(k) = locate(&self.lines, q.pos, &q.say, complete) {
                q.pos = self.lines[k].pos;
            }
        }
        // Making goes on after the last sentence made, or finishes the one in hand. If that one is
        // gone, `k` is the sentence that now holds its place.
        self.next = match made.flatten() {
            Some(k) => k + usize::from(self.stream.is_none()),
            None => i,
        };
    }

    fn fail(&mut self, text: String) {
        self.hush();
        self.playing = false;
        self.rested = self.world.now();
        (self.emit)(Event::Note { generation: self.generation, text });
    }

    /// Makes a little more speech if there is room, and keeps track of what is heard.
    pub fn step(&mut self) {
        if !self.playing {
            if self.world.now() - self.rested >= self.unload_after {
                self.unload();
            }
            return;
        }
        if let Err(e) = self.advance() {
            self.fail(e);
        }
        self.report();
    }

    fn finish(&mut self) {
        self.hush();
        (self.playing, self.done) = (false, true);
        self.rested = self.world.now();
    }

    fn advance(&mut self) -> Result<(), String> {
        if self.draining {
            if self.out.as_ref().is_none_or(|o| !o.is_running()) {
                self.finish();
            }
            return Ok(());
        }
        while self.stream.is_none() && self.lines.get(self.next).is_some_and(|l| !speakable(&l.say)) {
            self.next += 1;
        }
        if self.has_work() {
            self.make()?;
        }
        match self.out.as_ref().and_then(Sound::sentence) {
            Some(id) => {
                while self.queued.len() > 1 && self.queued[0].id != id {
                    self.queued.pop_front();
                }
                let now = self.queued.front().filter(|q| q.id == id).and_then(|q| locate(&self.lines, q.pos, &q.say, self.complete));
                if let Some(i) = now.filter(|&i| Some(i) != self.cur) {
                    (self.cur, self.heard, self.since) = (Some(i), Duration::ZERO, Some(self.world.now()));
                }
            }
            None if self.complete && self.stream.is_none() && self.batch.is_empty() && self.next >= self.lines.len() => match &self.out {
                Some(o) if self.started => {
                    o.drain();
                    self.draining = true;
                }
                _ => self.finish(),
            },
            None => {}
        }
        Ok(())
    }

    fn make(&mut self) -> Result<(), String> {
        if self.voice.is_none() {
            // Said before the model is read, which takes a moment.
            self.report();
            self.voice = Some(self.world.voice()?);
        }
        let voice = self.voice.as_mut().unwrap();
        let rate = voice.rate();
        if self.out.is_none() {
            self.out = Some(self.world.output(rate, self.speed)?);
        }
        let i = self.next;
        if self.stream.is_none() {
            let line = &self.lines[i];
            self.stream = Some(voice.begin(&self.voice_name, &line.say, i as u64)?);
            self.early = (early(&line.say, self.speed) * rate as f32) as usize;
            self.ids += 1;
            self.queued.push_back(Queued { id: self.ids, pos: line.pos, say: line.say.clone(), rest: line.rest });
        }
        // The words this sound is being made from, whatever the list says by now.
        let Some(line) = self.queued.back() else { return Ok(()) };
        let chunk = self.stream.as_mut().unwrap().next();
        let done = chunk.is_none();
        match chunk {
            Some(c) => self.batch.extend(c?),
            None => {
                // Numbers need the finished sentence to fix; for anything else this does nothing.
                close_gaps(&mut self.batch, rate, &line.say, self.sent);
                self.batch.extend(std::iter::repeat_n(0.0, (line.rest * rate as f32) as usize));
                self.stream = None;
                self.next += 1;
            }
        }
        let upto = if done { self.batch.len() } else { self.batch.len().min(self.early) };
        if done || (upto - self.sent) as f32 > 0.2 * rate as f32 {
            let id = line.id;
            let o = self.out.as_ref().unwrap();
            o.push(id, &self.batch[self.sent..upto]);
            self.sent = upto;
            if done {
                self.batch.clear();
                self.sent = 0;
            }
            if !self.started {
                if !o.start() {
                    return Err("No audio output available".into());
                }
                self.started = true;
                self.since = Some(self.world.now());
            }
        }
        Ok(())
    }

    /// Drops the voice model and audio queue while idle or long paused. A later resume starts the
    /// current sentence again, without replaying or splicing half of it.
    fn unload(&mut self) {
        self.hush();
        self.heard = Duration::ZERO;
        self.voice = None;
        self.world.freed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// 100 samples a second; every sentence is two chunks of a quarter second and its rest.
    #[derive(Default)]
    struct Shared {
        said: Vec<(String, String)>,
        queue: VecDeque<(usize, usize)>,
        pushed: Vec<usize>,
        clock: Duration,
        loads: usize,
        freed: usize,
        outputs: usize,
        started: bool,
        running: bool,
        speed: f32,
        fail_load: bool,
        readied: Vec<String>,
        /// The sound of each sentence asked for from now on, if not the usual two quarters.
        sound: Vec<f32>,
        /// Every sample sent to be heard.
        samples: Vec<f32>,
    }
    type S = Rc<RefCell<Shared>>;
    struct FakeVoice(S);
    struct FakeOut(S);
    struct Fake(S, Instant);

    impl Speech for FakeVoice {
        fn rate(&self) -> u32 {
            100
        }
        fn ready(&mut self, voice: &str) -> Result<(), String> {
            self.0.borrow_mut().readied.push(voice.into());
            Ok(())
        }
        fn begin(&mut self, voice: &str, say: &str, _: u64) -> Result<Chunks, String> {
            self.0.borrow_mut().said.push((voice.into(), say.into()));
            let sound = self.0.borrow().sound.clone();
            if sound.is_empty() {
                return Ok(Box::new((0..2).map(|_| Ok(vec![0.0; 25]))));
            }
            let chunks: Vec<Vec<f32>> = sound.chunks(25).map(<[f32]>::to_vec).collect();
            Ok(Box::new(chunks.into_iter().map(Ok)))
        }
    }
    impl Sound for FakeOut {
        fn push(&self, id: usize, pcm: &[f32]) {
            let mut s = self.0.borrow_mut();
            s.queue.push_back((id, pcm.len()));
            s.samples.extend_from_slice(pcm);
            s.pushed.push(id);
        }
        fn left(&self) -> f32 {
            self.0.borrow().queue.iter().map(|q| q.1).sum::<usize>() as f32 / 100.0
        }
        fn sentence(&self) -> Option<usize> {
            self.0.borrow().queue.front().map(|q| q.0)
        }
        fn start(&self) -> bool {
            let mut s = self.0.borrow_mut();
            (s.started, s.running) = (true, true);
            true
        }
        fn pause(&self) {
            self.0.borrow_mut().started = false;
        }
        fn drain(&self) {}
        fn is_running(&self) -> bool {
            self.0.borrow().running
        }
        fn speed(&self, v: f32) {
            self.0.borrow_mut().speed = v;
        }
    }
    impl Drop for FakeOut {
        fn drop(&mut self) {
            let mut s = self.0.borrow_mut();
            s.queue.clear();
            (s.started, s.running) = (false, false);
        }
    }
    impl World for Fake {
        type Voice = FakeVoice;
        type Out = FakeOut;
        fn voice(&mut self) -> Result<FakeVoice, String> {
            let mut s = self.0.borrow_mut();
            if std::mem::take(&mut s.fail_load) {
                return Err("no model".into());
            }
            s.loads += 1;
            Ok(FakeVoice(self.0.clone()))
        }
        fn output(&mut self, _: u32, speed: f32) -> Result<FakeOut, String> {
            let mut s = self.0.borrow_mut();
            (s.outputs, s.speed) = (s.outputs + 1, speed);
            Ok(FakeOut(self.0.clone()))
        }
        fn now(&self) -> Instant {
            self.1 + self.0.borrow().clock
        }
        fn freed(&mut self) {
            self.0.borrow_mut().freed += 1;
        }
    }

    type E = Engine<Fake, Box<dyn FnMut(Event)>>;
    struct T {
        e: E,
        s: S,
        events: Rc<RefCell<Vec<Event>>>,
        seq: u64,
    }

    fn pos(n: usize) -> Pos {
        Pos { page: 1 + n / 10, at: n % 10 * 20 }
    }
    fn lines(r: std::ops::Range<usize>) -> Vec<Line> {
        r.map(|n| Line { pos: pos(n), say: format!("line {}", "abcdefghijklmnopqrstuvwxyz".chars().nth(n % 26).unwrap()), rest: 0.1 }).collect()
    }

    /// A list as the window sends it: trusted up to the page after its last sentence's.
    fn listed(generation: u64, lines: Vec<Line>, complete: bool) -> Cmd {
        let beyond = lines.last().map_or(1, |l| l.pos.page + 1);
        Cmd::Lines { generation, lines, beyond, complete }
    }

    impl T {
        fn new(lines: Vec<Line>, complete: bool) -> T {
            let s: S = S::default();
            let events: Rc<RefCell<Vec<Event>>> = Rc::default();
            let got = events.clone();
            let emit: Box<dyn FnMut(Event)> = Box::new(move |e| got.borrow_mut().push(e));
            let mut e = Engine::new(Fake(s.clone(), Instant::now()), 1.0, "Everly".into(), UNLOAD, emit);
            e.handle(listed(1, lines, complete));
            T { e, s, events, seq: 0 }
        }
        fn seek(&mut self, n: usize, play: bool) {
            self.seq += 1;
            self.e.handle(Cmd::Seek { generation: 1, seq: self.seq, at: pos(n), play, why: "test" });
        }
        fn toggle(&mut self) {
            self.seq += 1;
            self.e.handle(Cmd::Toggle { seq: self.seq });
        }
        fn step(&mut self, forward: bool) {
            self.seq += 1;
            self.e.handle(Cmd::Step { seq: self.seq, forward });
        }
        /// Makes all it wants to.
        fn fill(&mut self) {
            for _ in 0..1000 {
                self.e.step();
                if !self.e.has_work() {
                    break;
                }
            }
            self.e.step();
        }
        /// The sentence being heard finishes.
        fn hear(&mut self) {
            {
                let mut s = self.s.borrow_mut();
                let id = s.queue.front().map(|q| q.0);
                while s.queue.front().map(|q| q.0) == id && id.is_some() {
                    s.queue.pop_front();
                }
            }
            self.s.borrow_mut().clock += Duration::from_millis(500);
            self.fill();
        }
        fn status(&self) -> Status {
            self.e.last.clone()
        }
        fn at(&self) -> Option<Pos> {
            self.status().at
        }
        fn said(&self) -> Vec<String> {
            self.s.borrow().said.iter().map(|s| s.1[5..].to_string()).collect()
        }
    }

    #[test]
    fn plays_pauses_and_steps() {
        let mut t = T::new(lines(0..5), true);
        t.toggle();
        assert!(!t.status().playing, "nothing is marked yet");
        t.seek(1, true);
        assert!(t.status().playing && t.status().preparing);
        t.fill();
        assert!(t.s.borrow().started && !t.status().preparing);
        assert_eq!(t.at(), Some(pos(1)));
        t.toggle();
        assert!(!t.status().playing && !t.s.borrow().started);
        let made = t.said().len();
        t.toggle();
        assert!(t.status().playing && t.s.borrow().started);
        assert_eq!((t.said().len(), t.s.borrow().outputs), (made, 1), "resume keeps what was made");
        t.step(true);
        t.fill();
        assert_eq!(t.at(), Some(pos(2)));
        t.step(false);
        assert_eq!(t.at(), Some(pos(1)));
        // Paused, a step only moves.
        t.toggle();
        t.step(true);
        t.fill();
        assert_eq!((t.at(), t.status().playing, t.s.borrow().queue.len()), (Some(pos(2)), false, 0));
    }

    #[test]
    fn after_the_device_goes_reading_waits_and_goes_on_from_the_sentence_on_a_new_one() {
        let mut t = T::new(lines(0..5), true);
        t.seek(2, true);
        t.fill();
        t.seq += 1;
        t.e.handle(Cmd::Lost { seq: t.seq });
        assert_eq!((t.status().playing, t.at(), t.s.borrow().queue.len()), (false, Some(pos(2)), 0));
        t.fill();
        assert!(!t.s.borrow().started);
        t.toggle();
        t.fill();
        assert_eq!((t.status().playing, t.at(), t.s.borrow().started, t.s.borrow().outputs), (true, Some(pos(2)), true, 2));
    }

    #[test]
    fn back_returns_to_the_start_first_when_well_into_a_sentence() {
        let mut t = T::new(lines(0..5), true);
        t.seek(2, true);
        t.fill();
        t.s.borrow_mut().clock += Duration::from_millis(1900);
        t.step(false);
        assert_eq!(t.at(), Some(pos(2)));
        t.fill();
        t.s.borrow_mut().clock += Duration::from_millis(1700);
        t.step(false);
        assert_eq!(t.at(), Some(pos(1)));
        // Time spent paused is not time into the sentence.
        t.fill();
        t.toggle();
        t.s.borrow_mut().clock += Duration::from_secs(10);
        t.step(false);
        assert_eq!(t.at(), Some(pos(0)));
    }

    #[test]
    fn advances_with_what_is_heard_and_drains_before_done() {
        let mut t = T::new(lines(0..3), true);
        t.seek(0, true);
        t.fill();
        // All three are made, and the first is still the one marked.
        assert_eq!((t.said().len(), t.at()), (3, Some(pos(0))));
        t.hear();
        assert_eq!(t.at(), Some(pos(1)));
        t.hear();
        t.hear();
        assert!(t.e.draining && t.status().playing && !t.status().done);
        t.e.step();
        assert!(!t.status().done, "still sounding");
        t.s.borrow_mut().running = false;
        t.e.step();
        assert!(t.status().done && !t.status().playing);
        assert_eq!(t.at(), Some(pos(2)));
    }

    #[test]
    fn makes_only_a_few_seconds_ahead() {
        let mut t = T::new(lines(0..100), true);
        t.seek(0, true);
        t.fill();
        // 0.6 s a sentence, 8 s ahead.
        assert!((13..=15).contains(&t.said().len()), "{}", t.said().len());
        t.e.handle(Cmd::Speed(2.5));
        assert_eq!(t.s.borrow().speed, 2.5);
        t.fill();
        assert!((33..=35).contains(&t.said().len()), "{}", t.said().len());
        assert_eq!(t.s.borrow().outputs, 1, "speed changes without restarting");
    }

    #[test]
    fn waits_at_the_end_of_a_partial_list_then_goes_on() {
        let mut t = T::new(lines(0..4), false);
        t.seek(1, true);
        t.fill();
        assert!(t.status().starved && !t.status().preparing);
        t.hear();
        t.hear();
        assert!(t.status().playing && t.status().preparing && !t.e.draining && !t.status().done);
        assert_eq!(t.at(), Some(pos(2)));
        // On to the part's last sentence, which waits, and past it.
        t.step(true);
        t.fill();
        assert_eq!((t.at(), t.said().len()), (Some(pos(3)), 2));
        t.step(true);
        assert!(t.events.borrow().contains(&Event::Beyond { generation: 1, forward: true }));
        t.e.handle(listed(1, lines(0..6), true));
        t.fill();
        assert_eq!(t.at(), Some(pos(3)));
        assert_eq!(t.said(), ["b", "c", "d", "e", "f"]);
    }

    #[test]
    fn a_new_layout_mid_sentence_neither_repeats_nor_skips() {
        // The window starts at sentence 10; the whole book has more before it, and more after.
        let mut t = T::new(lines(10..20), false);
        t.seek(12, true);
        for _ in 0..3 {
            t.e.step();
        }
        assert!(t.e.stream.is_some() || !t.said().is_empty());
        let before = t.s.borrow().pushed.clone();
        t.e.handle(listed(1, lines(0..30), true));
        assert_eq!((t.at(), t.s.borrow().outputs), (Some(pos(12)), 1));
        assert!(t.s.borrow().pushed.starts_with(&before));
        t.fill();
        let mut seen = vec![t.at().unwrap()];
        while !t.e.draining {
            t.hear();
            if seen.last() != t.at().as_ref() {
                seen.push(t.at().unwrap());
            }
        }
        assert_eq!(seen, (12..30).map(pos).collect::<Vec<_>>());
        let want: Vec<String> = lines(12..30).iter().map(|l| l.say[5..].to_string()).collect();
        assert_eq!(t.said(), want);
        // A shorter list does not replace the whole one.
        t.e.handle(listed(1, lines(0..3), false));
        assert_eq!(t.e.lines.len(), 30);
    }

    /// Hears everything out and gives the places marked on the way.
    fn to_the_end(t: &mut T) -> Vec<Pos> {
        let mut seen = vec![t.at().unwrap()];
        while !t.e.draining {
            t.hear();
            if seen.last() != t.at().as_ref() {
                seen.push(t.at().unwrap());
            }
        }
        seen
    }

    fn words(of: std::ops::Range<usize>) -> Vec<String> {
        lines(of).iter().map(|l| l.say[5..].to_string()).collect()
    }

    #[test]
    fn a_new_wording_of_the_current_or_last_sentence_made_repeats_nothing() {
        // 1 is changed while being made; then, once all but the part's last are made, 4.
        for (changed, steps) in [(1, 2), (4, 1000)] {
            let mut t = T::new(lines(0..6), false);
            t.seek(1, true);
            for _ in 0..steps {
                t.e.step();
                if steps > 2 && !t.e.has_work() {
                    break;
                }
            }
            let outputs = t.s.borrow().outputs;
            let mut more = lines(0..8);
            more[changed].say.push('z');
            t.e.handle(listed(1, more, true));
            t.fill();
            assert_eq!(to_the_end(&mut t), (1..8).map(pos).collect::<Vec<_>>(), "{changed}");
            assert_eq!(t.said(), words(1..8), "{changed}");
            assert_eq!(t.s.borrow().outputs, outputs);
        }
    }

    #[test]
    fn a_sentence_being_made_is_finished_in_its_own_words() {
        let mut all = lines(0..3);
        all[0].say = "GPT 6 point 3".into();
        let mut t = T::new(all.clone(), false);
        t.seek(0, true);
        t.e.step();
        all[0].say = "plain".into();
        all[0].rest = 5.0;
        t.e.handle(listed(1, all, true));
        t.e.step();
        t.e.step();
        // Two quarter seconds and the old rest, not the new one.
        assert_eq!(t.s.borrow().queue.iter().map(|q| q.1).sum::<usize>(), 60);
    }

    #[test]
    fn when_the_last_sentence_made_is_gone_it_goes_on_after_its_place() {
        let mut t = T::new(lines(0..6), false);
        t.seek(1, true);
        t.fill();
        let mut more = lines(0..8);
        more.remove(4);
        t.e.handle(listed(1, more, true));
        t.fill();
        assert_eq!(t.said(), ["b", "c", "d", "e", "f", "g", "h"]);
        assert_eq!(t.s.borrow().outputs, 1, "nothing was thrown away");
    }

    #[test]
    fn a_part_that_does_not_reach_the_paused_place_moves_nothing() {
        for (paused, far) in [(12, 200..240), (212, 10..40)] {
            let mut t = T::new(lines(0..240), false);
            t.seek(paused, true);
            t.e.step();
            t.toggle();
            t.e.handle(listed(1, lines(far.clone()), false));
            assert_eq!(t.at(), Some(pos(paused)), "{far:?}");
            t.toggle();
            t.fill();
            assert_eq!(t.at(), Some(pos(paused)));
            assert_eq!(t.said()[0], words(paused..paused + 1)[0]);
            t.e.handle(listed(1, lines(0..240), true));
            t.fill();
            assert_eq!(t.at(), Some(pos(paused)));
            t.hear();
            assert_eq!(t.at(), Some(pos(paused + 1)));
            assert_eq!(t.said()[..3], words(paused..paused + 3));
        }
        // The same with the model unloaded in between, and Stop takes the newer part.
        let mut t = T::new(lines(0..40), false);
        t.seek(12, true);
        t.fill();
        t.toggle();
        t.s.borrow_mut().clock += UNLOAD;
        t.e.step();
        t.e.handle(listed(1, lines(200..240), false));
        t.toggle();
        t.fill();
        assert_eq!(t.at(), Some(pos(12)));
        t.seq += 1;
        t.e.handle(Cmd::Stop { seq: t.seq });
        assert_eq!(t.e.lines[0].pos, pos(200));
    }

    #[test]
    fn a_jump_outside_the_part_there_is_waits_for_its_pages() {
        for (at, play) in [(212, true), (212, false)] {
            let mut t = T::new(lines(0..40), false);
            t.seek(5, true);
            t.fill();
            let made = t.said().len();
            t.seek(at, play);
            t.fill();
            let st = t.status();
            assert_eq!((st.at, st.need, st.playing, st.preparing), (Some(pos(at)), Some(pos(at).page), play, play));
            assert!(t.s.borrow().queue.is_empty() && t.said().len() == made);
            // A part that still does not have it changes nothing.
            t.e.handle(listed(1, lines(100..140), false));
            assert_eq!(t.at(), Some(pos(at)));
            t.e.handle(listed(1, lines(0..240), true));
            if !play {
                t.toggle();
            }
            t.fill();
            assert_eq!((t.at(), t.status().need, t.said()[made].clone()), (Some(pos(at)), None, words(at..at + 1)[0].clone()));
        }
    }

    #[test]
    fn a_jump_into_a_part_put_aside_starts_at_once() {
        let mut t = T::new(lines(0..40), false);
        t.seek(5, false);
        t.e.handle(listed(1, lines(200..240), false));
        t.seek(212, true);
        t.fill();
        assert_eq!((t.at(), t.status().need), (Some(pos(212)), None));
    }

    #[test]
    fn a_sentence_cut_short_where_a_part_ends_is_read_whole() {
        let mut part = lines(0..3);
        part[2].say = "line c, the first".into();
        let mut all = lines(0..5);
        all[2].say = "line c, the first half and the second".into();
        // Reached by reading on, and by a click on it.
        for from in [1, 2] {
            let mut t = T::new(part.clone(), false);
            t.seek(from, true);
            t.fill();
            assert_eq!(t.said().len(), 2 - from, "the last one waits");
            assert_eq!(t.status().need, Some(part[2].pos.page + 1));
            t.e.handle(listed(1, all.clone(), true));
            t.fill();
            assert_eq!(t.said()[2 - from], all[2].say[5..]);
            assert_eq!(t.said().iter().filter(|s| s.starts_with('c')).count(), 1);
        }
    }

    #[test]
    fn a_place_the_whole_document_does_not_have_is_given_up() {
        let mut t = T::new(lines(0..20), false);
        t.seek(212, true);
        assert!(t.status().playing);
        t.e.handle(listed(1, lines(0..40), true));
        assert_eq!((t.at(), t.status().playing, t.status().need), (None, false, None));
        t.seek(3, true);
        t.fill();
        assert_eq!(t.at(), Some(pos(3)));
    }

    #[test]
    fn every_restart_says_why() {
        let mut t = T::new(lines(0..5), true);
        t.seek(1, true);
        t.step(true);
        t.e.handle(Cmd::Voice("Delia".into()));
        let why: Vec<&str> = t.events.borrow().iter().filter_map(|e| if let Event::Restart { why, .. } = e { Some(*why) } else { None }).collect();
        assert_eq!(why, ["test", "step", "voice"]);
    }

    #[test]
    fn another_documents_news_is_ignored_and_a_change_stops_the_sound() {
        let mut t = T::new(lines(0..5), true);
        t.seek(0, true);
        t.e.step();
        assert!(t.e.stream.is_some(), "mid sentence");
        t.e.handle(Cmd::Close { generation: 2 });
        assert!(t.e.out.is_none() && t.e.stream.is_none() && !t.s.borrow().started);
        assert_eq!((t.status().playing, t.at()), (false, None));
        t.e.handle(listed(1, lines(0..5), true));
        t.seek(1, true);
        assert!(t.e.lines.is_empty() && !t.status().playing);
        t.e.handle(listed(2, lines(5..8), true));
        let made = t.said().len();
        t.e.handle(Cmd::Seek { generation: 2, seq: 9, at: pos(5), play: true, why: "test" });
        t.fill();
        assert_eq!(t.said()[made..], ["f", "g", "h"]);
    }

    #[test]
    fn unloads_after_a_long_pause_and_restarts_the_sentence() {
        let mut t = T::new(lines(0..5), true);
        t.seek(1, true);
        t.fill();
        t.hear();
        t.toggle();
        t.s.borrow_mut().clock += UNLOAD - Duration::from_secs(1);
        t.e.step();
        assert!(t.e.voice.is_some());
        t.s.borrow_mut().clock += Duration::from_secs(1);
        t.e.step();
        assert!(t.e.voice.is_none() && t.e.out.is_none() && t.e.batch.is_empty() && !t.e.started);
        assert_eq!((t.s.borrow().freed, t.at()), (1, Some(pos(2))));
        let made = t.said().len();
        t.toggle();
        t.fill();
        assert_eq!((t.s.borrow().loads, t.said()[made].as_str(), t.at()), (2, "c", Some(pos(2))));
    }

    #[test]
    fn closing_a_paused_document_does_not_keep_the_voice_longer() {
        let mut t = T::new(lines(0..5), true);
        t.seek(1, true);
        t.fill();
        t.toggle();
        t.s.borrow_mut().clock += UNLOAD - Duration::from_secs(1);
        t.e.handle(Cmd::Close { generation: 2 });
        t.s.borrow_mut().clock += Duration::from_secs(1);
        t.e.step();
        assert!(t.e.voice.is_none() && t.s.borrow().freed == 1);
    }

    #[test]
    fn a_voice_warmed_ahead_is_silent_used_by_the_press_and_let_go_without_one() {
        let mut t = T::new(lines(0..5), true);
        let told = t.events.borrow().len();
        t.e.handle(Cmd::Warm);
        t.e.handle(Cmd::Warm);
        assert_eq!((t.s.borrow().loads, t.s.borrow().readied.clone()), (1, vec!["Everly".to_string()]));
        assert!(t.events.borrow().len() == told && t.s.borrow().outputs == 0, "nothing to see or hear");
        t.s.borrow_mut().clock += UNLOAD;
        t.e.step();
        assert!(t.e.voice.is_none() && t.s.borrow().freed == 1);
        // Warmed again, then pressed: no second load.
        t.e.handle(Cmd::Warm);
        t.seek(1, true);
        t.fill();
        assert_eq!((t.s.borrow().loads, t.status().playing, t.at()), (2, true, Some(pos(1))));
    }

    #[test]
    fn a_voice_that_cannot_be_warmed_says_nothing() {
        let mut t = T::new(lines(0..3), true);
        let told = t.events.borrow().len();
        t.s.borrow_mut().fail_load = true;
        t.e.handle(Cmd::Warm);
        assert!(t.events.borrow().len() == told && t.e.voice.is_none());
        t.seek(0, true);
        t.fill();
        assert!(t.status().playing && t.s.borrow().started);
    }

    /// A sentence of 200 characters with a number `at` that far into it.
    fn numbered(at: usize) -> String {
        let mut say = "a".repeat(at) + " 6 ";
        say += &"b".repeat(200 - say.len());
        say
    }

    /// `length` samples of a tone, no two alike, with a pause of 40 at `gap` of the way.
    fn tone(length: usize, gap: f32) -> Vec<f32> {
        let at = (length as f32 * gap) as usize;
        (0..length).map(|i| if (at - 20..at + 20).contains(&i) { 0.0 } else { 0.3 + i as f32 * 1e-5 }).collect()
    }

    /// Makes one sentence to its end, and gives the samples sent before that and in all.
    fn made(say: &str, sound: Vec<f32>) -> (usize, Vec<f32>) {
        let mut t = T::new(vec![Line { pos: pos(0), say: say.into(), rest: 0.1 }], true);
        t.s.borrow_mut().sound = sound;
        t.seek(0, true);
        let mut ahead = 0;
        loop {
            t.e.step();
            if t.e.stream.is_none() {
                break;
            }
            ahead = t.s.borrow().samples.len();
        }
        let all = t.s.borrow().samples.clone();
        (ahead, all)
    }

    /// The same when the whole sentence is waited for.
    fn waited(say: &str, mut sound: Vec<f32>) -> Vec<f32> {
        close_gaps(&mut sound, 100, say, 0);
        sound.extend([0.0; 10]);
        sound
    }

    #[test]
    fn a_sentence_with_a_number_starts_before_it_is_all_made_and_sounds_the_same() {
        let (say, sound) = (numbered(120), tone(1300, 0.6));
        let (ahead, all) = made(&say, sound.clone());
        assert!(ahead > 300 && ahead <= (early(&say, 1.0) * 100.0) as usize, "{ahead}");
        assert_eq!(all, waited(&say, sound.clone()));
        assert!(all.len() < sound.len(), "the pause at the number was closed");
        // A number at the start: nothing is sent until all is there.
        let say = numbered(10);
        let (ahead, all) = made(&say, tone(1300, 0.05));
        assert_eq!((ahead, all), (0, waited(&say, tone(1300, 0.05))));
    }

    #[test]
    fn a_sentence_much_shorter_than_guessed_is_left_uncut() {
        // The pause at the number has been sent by the time the end shows where it was.
        let (say, sound) = (numbered(120), tone(450, 0.6));
        let (ahead, all) = made(&say, sound.clone());
        assert!(ahead > 300);
        assert!(all[..450] == sound[..] && all.len() == 460 && waited(&say, sound).len() < 460);
        // Over long before the guess: each sample once.
        let (say, sound) = (numbered(120), tone(150, 0.6));
        let all = made(&say, sound.clone()).1;
        assert!(all[..150] == sound[..] && all.len() == 160);
    }

    #[test]
    fn a_step_or_stop_part_way_through_a_number_sentence_starts_clean_and_speed_loses_nothing() {
        let say = numbered(120);
        let line = |n| Line { pos: pos(n), say: say.clone(), rest: 0.1 };
        let mut t = T::new(vec![line(0), line(1)], true);
        t.s.borrow_mut().sound = tone(1300, 0.6);
        let part = |t: &mut T| {
            for _ in 0..8 {
                t.e.step();
            }
            assert!(t.e.stream.is_some() && t.e.sent > 0);
        };
        t.seek(0, true);
        part(&mut t);
        t.step(true);
        assert_eq!((t.e.sent, t.e.batch.len()), (0, 0));
        part(&mut t);
        t.seq += 1;
        t.e.handle(Cmd::Stop { seq: t.seq });
        assert_eq!((t.e.sent, t.e.batch.len(), t.s.borrow().queue.len()), (0, 0, 0));
        t.seek(1, true);
        part(&mut t);
        let from = t.s.borrow().samples.len() - t.e.sent;
        t.e.handle(Cmd::Speed(2.5));
        t.fill();
        assert_eq!(t.s.borrow().samples[from..], waited(&say, tone(1300, 0.6))[..]);
    }

    #[test]
    fn a_new_voice_restarts_the_sentence() {
        let mut t = T::new(lines(0..5), true);
        t.seek(1, true);
        t.fill();
        t.hear();
        let made = t.said().len();
        t.e.handle(Cmd::Voice("Delia".into()));
        t.fill();
        assert_eq!(t.s.borrow().said[made], ("Delia".into(), "line c".into()));
    }

    #[test]
    fn a_failed_load_says_so_and_can_be_tried_again() {
        let mut t = T::new(lines(0..3), true);
        t.s.borrow_mut().fail_load = true;
        t.seek(0, true);
        t.fill();
        assert!(t.events.borrow().contains(&Event::Note { generation: 1, text: "no model".into() }));
        assert!(!t.status().playing && !t.status().done);
        t.toggle();
        t.fill();
        assert!(t.status().playing && t.s.borrow().started);
    }

    #[test]
    fn a_pause_never_starts_anything() {
        fn pause(t: &mut T) {
            t.seq += 1;
            t.e.handle(Cmd::Pause { seq: t.seq });
            t.fill();
        }
        // Stopped by a failure, the window still thinking it is speaking.
        let mut t = T::new(lines(0..3), true);
        t.s.borrow_mut().fail_load = true;
        t.seek(0, true);
        t.fill();
        pause(&mut t);
        assert!(!t.status().playing && !t.s.borrow().started);
        // At the end.
        let mut t = T::new(lines(0..3), true);
        t.seek(0, true);
        t.fill();
        t.e.finish();
        pause(&mut t);
        assert!(!t.status().playing && t.status().done);
        // And it does pause.
        t.seek(1, true);
        t.fill();
        pause(&mut t);
        assert!(!t.status().playing);
    }

    #[test]
    fn sentences_with_nothing_to_say_are_passed_over() {
        let mut all = lines(0..5);
        all[0].say = "---".into();
        all[2].say = String::new();
        all[4].say = "•".into();
        let mut t = T::new(all, true);
        t.seek(0, true);
        t.fill();
        assert_eq!((t.at(), t.said()), (Some(pos(1)), vec!["b".to_string(), "d".into()]));
        t.step(true);
        assert_eq!(t.at(), Some(pos(3)));
        t.step(true);
        t.step(false);
        assert_eq!(t.at(), Some(pos(1)));
        t.step(false);
        assert_eq!(t.at(), Some(pos(1)));
        // Nothing left that can be said: finished, not stuck.
        let mut t = T::new(vec![Line { pos: pos(0), say: "a".into(), rest: 0.0 }, Line { pos: pos(1), say: "-".into(), rest: 0.0 }], true);
        t.seek(1, true);
        assert_eq!(t.at(), Some(pos(0)));
    }
}
