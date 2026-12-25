//! Media keys and AirPods, Control Center's Now Playing, and noticing that the headphones went.
//!
//! What is decided is decided by plain functions, which are tested. The calls that claim the keys
//! are system-wide (they take them from whatever is playing music), so they are made only by
//! `claim`, and the window only calls it when it is not a test run.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{class, msg_send, sel};
use objc2_foundation::{NSDictionary, NSString, ns_string};
use std::ffi::c_void;
use std::time::{Duration, Instant};

/// What is told to the system. The keys are held in `Playing` and `Paused` only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Playback {
    #[default]
    Off,
    Playing,
    Paused,
}

/// What the window knows of itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    pub home: bool,
    pub open: bool,
    /// Speaking, or on the way to it.
    pub busy: bool,
    /// Has been heard since it was opened, and not stopped or finished since.
    pub played: bool,
    /// A document is being opened again in order to be read on: the old one is gone and the new
    /// one not yet there, and the keys are not to be given up in between.
    pub replaying: bool,
}

impl Facts {
    /// There is something for a command to act on.
    pub fn there(self) -> bool {
        !self.home && (self.open || self.replaying)
    }

    /// Speaking, or on the way to it.
    pub fn on_the_way(self) -> bool {
        self.busy || self.replaying
    }
}

/// `played`, brought up to date. Only speech that is really heard counts, so that a voice or an
/// output that will not start leaves the keys alone.
pub fn played(was: bool, playing: bool, preparing: bool, done: bool) -> bool {
    playing && !preparing || was && !done
}

/// Whether reading asked for is still to come from a wish: one for pages not yet laid out. Once
/// all are, nothing more will come of it (a scan has no sentences; a click can miss).
pub fn wished(plays: bool, wish: bool, full: bool) -> bool {
    plays && wish && !full
}

pub fn playback(f: Facts) -> Playback {
    if !f.there() {
        Playback::Off
    } else if f.on_the_way() {
        Playback::Playing
    } else if f.played {
        Playback::Paused
    } else {
        Playback::Off
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// As the space bar.
    Toggle,
    /// Stop speaking, or going to speak, and keep the place.
    Halt,
    Step(bool),
    /// Already so.
    Nothing,
}

/// The answers a command handler gives.
pub const SUCCESS: isize = 0;
pub const NOTHING_TO_ACT_ON: isize = 110;

/// What a command does, or the answer to give when there is nothing for it to do anything to.
/// "Play" is never a toggle: sent twice while the voice is getting ready, it must not stop it.
pub fn route(c: Command, open: bool, busy: bool) -> Result<Act, isize> {
    if !open {
        return Err(NOTHING_TO_ACT_ON);
    }
    Ok(match c {
        Command::Toggle if busy => Act::Halt,
        Command::Toggle => Act::Toggle,
        Command::Play if busy => Act::Nothing,
        Command::Play => Act::Toggle,
        Command::Pause if busy => Act::Halt,
        Command::Pause => Act::Nothing,
        Command::Next => Act::Step(true),
        Command::Previous => Act::Step(false),
    })
}

// ---- The system's media centre ----

#[link(name = "MediaPlayer", kind = "framework")]
unsafe extern "C" {
    static MPMediaItemPropertyTitle: &'static NSString;
    static MPNowPlayingInfoPropertyPlaybackRate: &'static NSString;
}

/// Tells the system what is going on, taking the media keys or giving them back. `target` has the
/// `media…:` methods. The title says nothing about what is being read, since it shows on the lock
/// screen.
pub fn claim(target: &AnyObject, was: Playback, now: Playback) {
    unsafe {
        let center: Retained<AnyObject> = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        if (was == Playback::Off) != (now == Playback::Off) {
            let on = now != Playback::Off;
            let set = |cmd: Retained<AnyObject>, action: Sel| {
                if on {
                    let _: () = msg_send![&*cmd, addTarget: target, action: action];
                } else {
                    let _: () = msg_send![&*cmd, removeTarget: target];
                }
                let _: () = msg_send![&*cmd, setEnabled: on];
            };
            set(msg_send![&*center, togglePlayPauseCommand], sel!(mediaToggle:));
            set(msg_send![&*center, playCommand], sel!(mediaPlay:));
            set(msg_send![&*center, pauseCommand], sel!(mediaPause:));
            set(msg_send![&*center, stopCommand], sel!(mediaPause:));
            set(msg_send![&*center, nextTrackCommand], sel!(mediaNext:));
            set(msg_send![&*center, previousTrackCommand], sel!(mediaBack:));
            // Said outright, so that Control Center shows no buttons that do nothing.
            let others: [Retained<AnyObject>; 14] = [
                msg_send![&*center, skipForwardCommand],
                msg_send![&*center, skipBackwardCommand],
                msg_send![&*center, seekForwardCommand],
                msg_send![&*center, seekBackwardCommand],
                msg_send![&*center, changePlaybackPositionCommand],
                msg_send![&*center, changePlaybackRateCommand],
                msg_send![&*center, changeRepeatModeCommand],
                msg_send![&*center, changeShuffleModeCommand],
                msg_send![&*center, ratingCommand],
                msg_send![&*center, likeCommand],
                msg_send![&*center, dislikeCommand],
                msg_send![&*center, bookmarkCommand],
                msg_send![&*center, enableLanguageOptionCommand],
                msg_send![&*center, disableLanguageOptionCommand],
            ];
            for cmd in others {
                let _: () = msg_send![&*cmd, setEnabled: false];
            }
        }
        let info: Retained<AnyObject> = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
        if now == Playback::Off {
            let _: () = msg_send![&*info, setNowPlayingInfo: None::<&AnyObject>];
        } else {
            let rate: Retained<AnyObject> = msg_send![class!(NSNumber), numberWithDouble: if now == Playback::Playing { 1.0f64 } else { 0.0f64 }];
            let title: &AnyObject = ns_string!("Murmur Reader");
            let playing = NSDictionary::from_slices(&[MPMediaItemPropertyTitle, MPNowPlayingInfoPropertyPlaybackRate], &[title, &*rate]);
            let _: () = msg_send![&*info, setNowPlayingInfo: &*playing];
        }
        // MPNowPlayingPlaybackState: 1 playing, 2 paused, 3 stopped.
        let state: usize = match now {
            Playback::Playing => 1,
            Playback::Paused => 2,
            Playback::Off => 3,
        };
        let _: () = msg_send![&*info, setPlaybackState: state];
    }
}

// ---- Output devices ----

/// Which output is in use, to tell when it has gone rather than been changed.
#[derive(Clone, Debug, Default)]
pub struct Outputs {
    default: u32,
    /// The one before, and when it was left: the news that it is gone may come second.
    left: Option<(u32, Instant)>,
}

const SOON: Duration = Duration::from_secs(3);

impl Outputs {
    pub fn new(default: u32) -> Outputs {
        Outputs { default, left: None }
    }

    /// The default and the devices there are now. True when the one in use has disappeared:
    /// headphones in their case, out of range or unplugged. Choosing another is not that.
    pub fn lost(&mut self, default: u32, devices: &[u32], now: Instant) -> bool {
        // No devices at all beside a default one is a list that could not be read, not a loss.
        if devices.is_empty() && default != 0 {
            return false;
        }
        let there = |d: u32| d == 0 || devices.contains(&d);
        let was = std::mem::replace(&mut self.default, default);
        if was != default {
            self.left = Some((was, now));
        }
        match self.left {
            Some((old, when)) if !there(old) && now - when < SOON => {
                self.left = None;
                true
            }
            // Still the default in name, and no longer there.
            _ if was == default && !there(was) => {
                self.default = 0;
                true
            }
            _ => false,
        }
    }
}

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

type Listener = extern "C" fn(u32, u32, *const Address, *mut c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectAddPropertyListener(object: u32, address: *const Address, listener: Listener, data: *mut c_void) -> i32;
    fn AudioObjectGetPropertyDataSize(object: u32, address: *const Address, qualifier: u32, qualified: *const c_void, size: *mut u32) -> i32;
    fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier: u32, qualified: *const c_void, size: *mut u32, out: *mut c_void) -> i32;
}

const SYSTEM: u32 = 1;
const DEVICES: Address = global(b"dev#");
const DEFAULT: Address = global(b"dOut");

const fn global(selector: &[u8; 4]) -> Address {
    Address { selector: u32::from_be_bytes(*selector), scope: u32::from_be_bytes(*b"glob"), element: 0 }
}

fn read(address: &Address) -> Vec<u32> {
    let mut size = 0;
    unsafe {
        if AudioObjectGetPropertyDataSize(SYSTEM, address, 0, std::ptr::null(), &mut size) != 0 {
            return vec![];
        }
        let mut out = vec![0u32; size as usize / 4];
        if AudioObjectGetPropertyData(SYSTEM, address, 0, std::ptr::null(), &mut size, out.as_mut_ptr().cast()) != 0 {
            return vec![];
        }
        out.truncate(size as usize / 4);
        out
    }
}

/// The default output (0 for none) and every device there is.
pub fn outputs() -> (u32, Vec<u32>) {
    (read(&DEFAULT).first().copied().unwrap_or(0), read(&DEVICES))
}

/// Calls `changed`, on a thread of CoreAudio's own, when a device comes or goes or the default
/// output changes.
pub fn watch(changed: fn()) {
    extern "C" fn heard(_: u32, _: u32, _: *const Address, data: *mut c_void) -> i32 {
        // SAFETY: the pointer given to the listener below, a plain function.
        let changed: fn() = unsafe { std::mem::transmute(data) };
        changed();
        0
    }
    for address in [&DEVICES, &DEFAULT] {
        unsafe { AudioObjectAddPropertyListener(SYSTEM, address, heard, changed as *mut c_void) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_are_held_only_while_something_is_being_read() {
        let open = Facts { open: true, ..Facts::default() };
        assert_eq!(playback(open), Playback::Off, "only looking");
        assert_eq!(playback(Facts { busy: true, ..open }), Playback::Playing);
        assert_eq!(playback(Facts { played: true, ..open }), Playback::Paused);
        for f in [Facts { home: true, busy: true, played: true, ..open }, Facts { open: false, busy: true, played: true, ..open }] {
            assert_eq!(playback(f), Playback::Off);
        }
    }

    #[test]
    fn only_speech_that_is_heard_counts_as_played() {
        let open = Facts { open: true, ..Facts::default() };
        // What the window says as time goes on: busy, then what the engine reports.
        let run = |steps: &[(bool, bool, bool)]| {
            let mut was = false;
            steps.iter().map(|&(busy, playing, preparing)| {
                was = played(was, playing, preparing, false);
                playback(Facts { busy, played: was, ..open })
            }).collect::<Vec<_>>()
        };
        use Playback::{Off, Paused, Playing};
        // A voice or an output that fails to start, then as it was.
        assert_eq!(run(&[(true, false, false), (true, true, true), (false, false, false)]), [Playing, Playing, Off]);
        // Speaks, waits for more speech, is paused.
        assert_eq!(run(&[(true, true, true), (true, true, false), (true, true, true), (false, false, false)]), [Playing, Playing, Playing, Paused]);
        assert!(!played(true, false, false, true), "finished");
    }

    #[test]
    fn a_document_with_nothing_to_say_does_not_hold_the_keys() {
        let open = Facts { open: true, ..Facts::default() };
        let facts = |full| Facts { busy: wished(true, true, full), ..open };
        assert_eq!(playback(facts(false)), Playback::Playing, "while its pages are on the way");
        assert_eq!(playback(facts(true)), Playback::Off);
        assert!(!wished(true, false, false) && !wished(false, true, false));
    }

    #[test]
    fn opening_again_to_read_on_keeps_the_keys() {
        let gap = Facts { replaying: true, ..Facts::default() };
        assert_eq!(playback(gap), Playback::Playing);
        assert_eq!(route(Command::Pause, gap.there(), gap.on_the_way()), Ok(Act::Halt));
        assert_eq!(playback(Facts { home: true, ..gap }), Playback::Off);
    }

    #[test]
    fn a_list_of_devices_that_could_not_be_read_loses_nothing() {
        let mut o = Outputs::new(5);
        assert!(!o.lost(5, &[], Instant::now()));
        assert!(!o.lost(5, &[5], Instant::now()));
    }

    #[test]
    fn commands_do_what_their_names_say() {
        use Command::*;
        assert_eq!([Toggle, Play, Pause, Next, Previous].map(|c| route(c, true, false)), [Ok(Act::Toggle), Ok(Act::Toggle), Ok(Act::Nothing), Ok(Act::Step(true)), Ok(Act::Step(false))]);
        assert_eq!([Toggle, Play, Pause].map(|c| route(c, true, true)), [Ok(Act::Halt), Ok(Act::Nothing), Ok(Act::Halt)]);
        assert_eq!([Toggle, Play, Next].map(|c| route(c, false, false)), [Err(NOTHING_TO_ACT_ON); 3]);
    }

    #[test]
    fn a_device_that_goes_is_told_from_one_that_is_changed() {
        let t = Instant::now();
        // The user picks another output.
        let mut o = Outputs::new(5);
        assert!(!o.lost(7, &[5, 7], t));
        assert!(!o.lost(7, &[5, 7, 9], t + SOON * 2));
        // The one left long ago goes: nothing to do with what is playing.
        assert!(!o.lost(7, &[7], t + SOON * 2));
        // Gone and replaced at once.
        let mut o = Outputs::new(5);
        assert!(o.lost(7, &[7], t));
        // Replaced first, gone a moment later.
        let mut o = Outputs::new(5);
        assert!(!o.lost(7, &[5, 7], t));
        assert!(o.lost(7, &[7], t + Duration::from_millis(100)));
        // Gone first, replaced after.
        let mut o = Outputs::new(5);
        assert!(o.lost(5, &[7], t));
        assert!(!o.lost(7, &[7], t));
        // Another device arriving or going is nothing.
        let mut o = Outputs::new(5);
        assert!(!o.lost(5, &[5, 9], t) && !o.lost(5, &[5], t));
    }

    #[test]
    fn the_devices_can_be_listed() {
        let (default, all) = outputs();
        assert!(default == 0 || all.contains(&default));
    }
}
