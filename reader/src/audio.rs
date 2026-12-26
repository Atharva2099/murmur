//! Audio output, copied from Murmur's `mac.rs`, and giving freed memory back.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Mutex;

type Ref = *const c_void;

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}


#[repr(C)]
struct Format {
    rate: f64,
    id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}
#[repr(C)]
struct Buffer {
    cap: u32,
    data: *mut c_void,
    len: u32,
    // More fields follow; the system allocates these.
}
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(f: *const Format, cb: extern "C" fn(*mut c_void, Ref, *mut Buffer), u: *mut c_void, rl: Ref, mode: Ref, flags: u32, out: *mut Ref) -> i32;
    fn AudioQueueAllocateBuffer(q: Ref, n: u32, out: *mut *mut Buffer) -> i32;
    fn AudioQueueEnqueueBuffer(q: Ref, b: *mut Buffer, n: u32, d: Ref) -> i32;
    fn AudioQueueStart(q: Ref, t: Ref) -> i32;
    fn AudioQueuePause(q: Ref) -> i32;
    fn AudioQueueStop(q: Ref, now: u8) -> i32;
    fn AudioQueueDispose(q: Ref, now: u8) -> i32;
    fn AudioQueueGetProperty(q: Ref, id: u32, out: *mut c_void, n: *mut u32) -> i32;
    fn AudioQueueSetProperty(q: Ref, id: u32, d: *const c_void, n: u32) -> i32;
    fn AudioQueueSetParameter(q: Ref, id: u32, v: f32) -> i32;
}

/// Fixed buffer size: 0.25 s at 24 kHz, reused instead of freeing while the queue is running.
const CHUNK: usize = 6000;

#[derive(Default)]
struct QueueState {
    queued: VecDeque<(usize, usize)>,
    free: Vec<*mut Buffer>,
}
// AudioQueue buffers are owned by the queue and only moved under this lock.
unsafe impl Send for QueueState {}

type Queued = Mutex<QueueState>;

/// Plays mono samples and knows which sentence is being heard.
pub struct Player {
    q: Ref,
    queued: *mut Queued,
    rate: f32,
}

extern "C" fn played(u: *mut c_void, _q: Ref, b: *mut Buffer) {
    unsafe {
        let mut s = (*(u as *const Queued)).lock().unwrap();
        s.queued.pop_front();
        s.free.push(b);
    }
}

impl Player {
    pub fn new(rate: u32, speed: f32) -> Result<Player, String> {
        // Packed native floats.
        let f = Format { rate: rate as f64, id: code(b"lpcm"), flags: 1 | 8, bytes_per_packet: 4, frames_per_packet: 1, bytes_per_frame: 4, channels: 1, bits: 32, reserved: 0 };
        let queued = Box::into_raw(Box::new(Queued::default()));
        let mut q = std::ptr::null();
        unsafe {
            let e = AudioQueueNewOutput(&f, played, queued.cast(), std::ptr::null(), std::ptr::null(), 0, &mut q);
            if e != 0 {
                drop(Box::from_raw(queued));
                return Err(format!("audio output failed ({e})"));
            }
            // Speed without the chipmunk: stretch time, keep pitch.
            let (on, algo) = (1u32, code(b"tido"));
            AudioQueueSetProperty(q, code(b"q_tp"), (&raw const on).cast(), 4);
            AudioQueueSetProperty(q, code(b"qtpa"), (&raw const algo).cast(), 4);
        }
        let p = Player { q, queued, rate: rate as f32 };
        p.speed(speed);
        Ok(p)
    }
    fn state(&self) -> std::sync::MutexGuard<'_, QueueState> {
        unsafe { (*self.queued).lock().unwrap() }
    }
    pub fn push(&self, sentence: usize, pcm: &[f32]) {
        for chunk in pcm.chunks(CHUNK) {
            let n = (chunk.len() * 4) as u32;
            let mut b = self.state().free.pop().unwrap_or(std::ptr::null_mut());
            unsafe {
                if b.is_null() && AudioQueueAllocateBuffer(self.q, (CHUNK * 4) as u32, &mut b) != 0 {
                    return;
                }
                std::ptr::copy_nonoverlapping(chunk.as_ptr().cast::<u8>(), (*b).data.cast(), n as usize);
                (*b).len = n;
                self.state().queued.push_back((sentence, chunk.len()));
                if AudioQueueEnqueueBuffer(self.q, b, 0, std::ptr::null()) != 0 {
                    let mut s = self.state();
                    s.queued.pop_back();
                    s.free.push(b);
                }
            }
        }
    }
    /// Seconds of speech not yet heard (at 1x speed).
    pub fn left(&self) -> f32 {
        self.state().queued.iter().map(|b| b.1).sum::<usize>() as f32 / self.rate
    }
    pub fn sentence(&self) -> Option<usize> {
        self.state().queued.front().map(|b| b.0)
    }
    pub fn start(&self) -> bool {
        unsafe { AudioQueueStart(self.q, std::ptr::null()) == 0 }
    }
    pub fn pause(&self) {
        unsafe { AudioQueuePause(self.q) };
    }
    /// Lets whatever is still in the output pipeline finish playing.
    pub fn drain(&self) {
        unsafe { AudioQueueStop(self.q, 0) };
    }
    pub fn is_running(&self) -> bool {
        let (mut r, mut size) = (0u32, 4u32);
        unsafe { AudioQueueGetProperty(self.q, code(b"aqrn"), (&raw mut r).cast(), &raw mut size) == 0 && r != 0 }
    }
    pub fn speed(&self, s: f32) {
        unsafe { AudioQueueSetParameter(self.q, 2, s) };
    }
    pub fn volume(&self, v: f32) {
        unsafe { AudioQueueSetParameter(self.q, 1, v) };
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        // Returns once no callback can run, and frees every buffer the queue allocated.
        unsafe {
            AudioQueueDispose(self.q, 1);
            drop(Box::from_raw(self.queued));
        }
    }
}

unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *const c_void, goal: usize) -> usize;
}
/// Freed memory otherwise stays with the process.
pub fn give_back_memory() {
    unsafe { malloc_zone_pressure_relief(std::ptr::null(), 0) };
}


/// How loud to play. Full, unless a developer asked for silence to test with.
pub fn level(muted: Option<&std::ffi::OsStr>) -> f32 {
    if muted.is_some_and(|v| v == "1") { 0.0 } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_is_on_unless_asked_off() {
        assert_eq!((level(None), level(Some("".as_ref())), level(Some("0".as_ref())), level(Some("1".as_ref()))), (1.0, 1.0, 1.0, 0.0));
    }

    #[test]
    fn a_drained_queue_stops_by_itself() {
        // Silence, so nothing is heard. Without an audio device there is nothing to test.
        let Ok(p) = Player::new(24000, 2.5) else { return };
        p.volume(0.0);
        p.push(7, &vec![0.0; 2400]);
        if !p.start() {
            return;
        }
        assert_eq!(p.sentence(), Some(7));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while p.sentence().is_some() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        p.drain();
        while p.is_running() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(p.sentence().is_none() && !p.is_running());
    }
}
