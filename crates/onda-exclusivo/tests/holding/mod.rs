//! A stand-in device that holds sound as a real one does: it takes frames until its buffer is full,
//! plays them later, and says how many it still holds. Its clock is the test's: nothing is heard until
//! the test says so ([`Holding::play`]), so a test stands at any point of the sound for as long as it
//! likes. Its door can be shut, so that the opening waits until the test lets it go on (or the player
//! is told to stop, as with a device that is busy).
//!
//! It can also run by itself and say what it holds in steps ([`Holding::run_in_steps`]): it then
//! notices running dry, and lets old sound out when it does.
//!
//! And it can be pulled out as a real converter was seen to be ([`Holding::pull`]): before it is gone it
//! says that it ran dry, lets itself be made ready again and takes a whole buffer, over and over.
//!
//! What it does not imitate: the latency after the buffer, and the time a real one takes to close and to
//! open.
#![allow(dead_code)]

use onda_exclusivo::*;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
struct State {
    stopped: Option<Stopped>,
    shut: bool,
    knocked: usize,
    opened: usize,
    frame_bytes: usize,
    /// How many frames the buffer holds: `SECONDS` at the rate it was opened with.
    capacity: usize,
    held: Vec<u8>,
    /// Everything that was heard, over all openings.
    heard: Vec<u8>,
    /// The sound goes: the buffer was filled once, or the player said nothing more comes.
    running: bool,
    paused: bool,
    /// It does not let itself be opened, though it says what it takes.
    refuses: bool,
    /// It was unplugged: the next write says so.
    gone: bool,
    /// Gone, it says that it ran dry when asked what it holds, as an unplugged card may.
    says_dry: bool,
    /// Its cable was pulled, and it is not gone yet: how many times it still takes a whole buffer.
    pulled: Option<usize>,
    /// Once its cable was pulled, starting it fails.
    start_fails: bool,
    /// It goes on playing what it holds when it is told to pause.
    cannot_pause: bool,
    /// The thread that feeds it dies the next time it looks at the device.
    dies: bool,
    /// What it accepts, when it is not the usual.
    caps: Option<Capabilities>,
    rate: usize,
    /// Where in `heard` each opening begins.
    seams: Vec<usize>,
    /// The step in milliseconds, when it runs by itself.
    step: usize,
    /// Frames heard since the stream was started.
    played: usize,
    dry: usize,
    recovering: bool,
    /// Frames written over all openings.
    written: usize,
    discarded: usize,
    /// Once this many frames are written, the next question of what it holds waits.
    hold_at: Option<usize>,
    holding: bool,
}

/// How far a device that runs by itself goes each time it is asked what it holds, in milliseconds: no
/// more than the time between two looks of the player at the end of a track.
const TICK: usize = 20;

/// What a pulled device says it played of each buffer it takes, in milliseconds, though it played none:
/// what it had already handed to the cable.
const CLAIMED: usize = 20;

impl State {
    fn drop_all(&mut self) {
        self.held.clear();
        (self.running, self.recovering) = (false, true);
    }

    fn step_frames(&self) -> usize {
        self.rate * self.step / 1000
    }

    /// A device that runs by itself goes on by one tick. When it has nothing left it goes over sound it
    /// already played, as the ring of a real one does before it notices.
    fn tick(&mut self) {
        if self.step == 0 || !self.running || self.paused {
            return;
        }
        let frames = self.rate * TICK / 1000;
        let bytes = (frames * self.frame_bytes).min(self.held.len());
        self.heard.extend(self.held.drain(..bytes));
        self.played += bytes / self.frame_bytes;
        if self.held.is_empty() {
            let old = self.heard[self.heard.len().saturating_sub(frames * self.frame_bytes)..].to_vec();
            self.heard.extend(old);
            self.dry += 1;
            self.recovering = true;
            self.running = false;
        }
    }
}

#[derive(Clone, Default)]
pub struct Holding(Arc<(Mutex<State>, Condvar)>);

/// How much sound it holds, in seconds: what a real converter was seen to give.
pub const SECONDS: usize = 2;

impl Holding {
    /// How many have it: the thread of the player is one, until it ends.
    pub fn owners(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    pub fn shut_the_door(&self) {
        self.0.0.lock().unwrap().shut = true;
    }

    pub fn open_the_door(&self) {
        self.0.0.lock().unwrap().shut = false;
        self.0.1.notify_all();
    }

    pub fn refuse(&self, on: bool) {
        self.0.0.lock().unwrap().refuses = on;
    }

    pub fn kill_the_thread(&self) {
        self.0.0.lock().unwrap().dies = true;
    }

    pub fn unplug_saying_dry(&self) {
        let mut state = self.0.0.lock().unwrap();
        (state.gone, state.says_dry) = (true, true);
    }

    pub fn unplug(&self, on: bool) {
        let mut state = self.0.0.lock().unwrap();
        (state.gone, state.says_dry, state.pulled) = (on, false, None);
    }

    /// The cable is pulled: nothing it holds is heard any more and it says that it ran dry. Then, still
    /// not gone, it takes `refills` whole buffers, drops each when it is to start playing it (dry again),
    /// and is gone in the middle of the next. Nobody hears any of it.
    pub fn pull(&self, refills: usize) {
        let mut state = self.0.0.lock().unwrap();
        state.pulled = Some(refills);
        state.drop_all();
    }

    pub fn start_fails_when_pulled(&self) {
        self.0.0.lock().unwrap().start_fails = true;
    }

    pub fn cannot_pause(&self) {
        self.0.0.lock().unwrap().cannot_pause = true;
    }

    /// It plays all it holds and runs dry, with nobody looking.
    pub fn run_dry(&self) {
        let state = &mut *self.0.0.lock().unwrap();
        state.heard.append(&mut state.held);
        state.drop_all();
    }

    pub fn accept(&self, caps: Capabilities) {
        self.0.0.lock().unwrap().caps = Some(caps);
    }

    /// From here it plays by itself, by `TICK` each time it is asked what it holds, and what it says
    /// changes only every `step` milliseconds of sound.
    pub fn run_in_steps(&self, step: usize) {
        self.0.0.lock().unwrap().step = step;
    }

    /// How many times it ran out of sound with the stream going.
    pub fn dry(&self) -> usize {
        self.0.0.lock().unwrap().dry
    }

    /// Where in what was heard each opening begins.
    pub fn seams(&self) -> Vec<usize> {
        self.0.0.lock().unwrap().seams.clone()
    }

    /// Holds the player right after it has written `frames` in all, until `let_go`.
    pub fn hold_at(&self, frames: usize) {
        self.0.0.lock().unwrap().hold_at = Some(frames);
    }

    pub fn wait_until_held(&self) {
        let state = self.0.0.lock().unwrap();
        let limit = Duration::from_secs(20);
        let (_state, waited) = self.0.1.wait_timeout_while(state, limit, |s| !s.holding).unwrap();
        assert!(!waited.timed_out(), "the player never wrote that much");
    }

    pub fn let_go(&self) {
        self.0.0.lock().unwrap().hold_at = None;
        self.0.1.notify_all();
    }

    /// How many times somebody came to open it.
    pub fn knocked(&self) -> usize {
        self.0.0.lock().unwrap().knocked
    }

    pub fn opened(&self) -> usize {
        self.0.0.lock().unwrap().opened
    }

    /// How many times what it held was thrown away.
    pub fn discarded(&self) -> usize {
        self.0.0.lock().unwrap().discarded
    }

    /// The frames written and not yet heard.
    pub fn held(&self) -> usize {
        let state = self.0.0.lock().unwrap();
        state.held.len() / state.frame_bytes.max(1)
    }

    pub fn full(&self) -> bool {
        let state = self.0.0.lock().unwrap();
        state.capacity > 0 && state.held.len() == state.capacity * state.frame_bytes
    }

    /// The clock goes on by at most `frames`: the frames that were heard.
    pub fn play(&self, frames: usize) -> usize {
        let state = &mut *self.0.0.lock().unwrap();
        if !state.running || state.paused {
            return 0;
        }
        let bytes = (frames * state.frame_bytes).min(state.held.len());
        state.heard.extend(state.held.drain(..bytes));
        bytes / state.frame_bytes
    }

    pub fn heard(&self) -> Vec<u8> {
        self.0.0.lock().unwrap().heard.clone()
    }
}

impl Output for Holding {
    fn give_up_when(&mut self, stopped: Stopped) {
        self.0.0.lock().unwrap().stopped = Some(stopped);
    }

    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        let caps = self.0.0.lock().unwrap().caps.clone();
        Ok(caps.unwrap_or_else(|| Capabilities {
            samples: vec![Sample::S16],
            rates: vec![44100, 96000],
            channels: vec![2],
            dsd: Vec::new(),
        }))
    }

    fn open(&mut self, format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        let mut state = self.0.0.lock().unwrap();
        state.knocked += 1;
        while state.shut {
            if state.stopped.as_ref().is_some_and(|stopped| stopped()) {
                return Err(DeviceError::new(DeviceErrorKind::Other, "open: busy"));
            }
            state = self.0.1.wait_timeout(state, Duration::from_millis(5)).unwrap().0;
        }
        if state.refuses {
            return Err(DeviceError::new(DeviceErrorKind::Other, "open: refused"));
        }
        state.opened += 1;
        state.frame_bytes = format.frame_bytes();
        state.rate = format.rate as usize;
        state.capacity = state.rate * SECONDS;
        let seam = state.heard.len();
        state.seams.push(seam);
        (state.running, state.paused) = (false, false);
        state.held.clear();
        Ok(Box::new(Stream(self.clone())))
    }
}

struct Stream(Holding);

impl Stream {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.0.0.lock().unwrap()
    }
}

impl Sink for Stream {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        let state = &mut *self.state();
        if state.gone {
            return Err(DeviceError::new(DeviceErrorKind::Gone, "write: no such device"));
        }
        let room = state.capacity * state.frame_bytes - state.held.len();
        let taken = room.min(frames.len());
        let underrun = std::mem::take(&mut state.recovering);
        state.held.extend_from_slice(&frames[..taken]);
        // as the real one is set up: it starts when its buffer is full
        state.running |= taken == room;
        state.written += taken / state.frame_bytes;
        match state.pulled {
            Some(0) if state.held.len() > state.capacity * state.frame_bytes / 2 => state.gone = true,
            Some(refills) if taken == room => {
                state.pulled = Some(refills - 1);
                state.drop_all();
            }
            _ => {}
        }
        Ok(Written {
            frames: taken / state.frame_bytes,
            underrun,
        })
    }

    fn delay(&mut self) -> Result<Option<u64>, DeviceError> {
        let mut state = self.state();
        while state.hold_at.is_some_and(|frames| state.written >= frames) {
            state.holding = true;
            self.0.0.1.notify_all();
            state = self.0.0.1.wait(state).unwrap();
        }
        if std::mem::take(&mut state.dies) {
            drop(state);
            panic!("the thread of the test dies on purpose");
        }
        if state.says_dry {
            return Ok(None);
        }
        if state.gone {
            return Err(DeviceError::new(DeviceErrorKind::Gone, "delay: no such device"));
        }
        state.tick();
        let mut held = state.held.len() / state.frame_bytes;
        if state.pulled.is_some() {
            held = held.saturating_sub(state.rate * CLAIMED / 1000);
            if state.running {
                // it was started before its buffer was full: it answers once, then it is dry
                state.drop_all();
                return Ok(Some(held as u64));
            }
        }
        // what was played since the last step is not told yet
        let untold = state.played.checked_rem(state.step_frames()).unwrap_or(0);
        Ok(if state.recovering {
            None
        } else {
            Some((held + untold) as u64)
        })
    }

    fn step(&self) -> u64 {
        self.state().step_frames() as u64
    }

    fn pause(&mut self, on: bool) -> Result<(), DeviceError> {
        let mut state = self.state();
        if !state.cannot_pause {
            state.paused = on;
        } else if !on {
            // made ready again, as one that ran dry in the pause is
            state.recovering = false;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<bool, DeviceError> {
        let state = &mut *self.state();
        if state.pulled.is_some() && state.start_fails {
            return Err(DeviceError::new(DeviceErrorKind::Other, "start: broken pipe"));
        }
        Ok(!state.recovering && !std::mem::replace(&mut state.running, !state.recovering))
    }

    fn drain(&mut self) -> Result<(), DeviceError> {
        let state = &mut *self.state();
        if state.gone {
            return Err(DeviceError::new(DeviceErrorKind::Gone, "drain: no such device"));
        }
        if state.pulled.is_some() {
            // dry: it says that all of it was played
            return Ok(());
        }
        state.heard.append(&mut state.held);
        Ok(())
    }

    fn discard(&mut self) {
        let state = &mut *self.state();
        state.held.clear();
        (state.running, state.recovering) = (false, false);
        state.played = 0;
        state.discarded += 1;
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.discard();
    }
}
