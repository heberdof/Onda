//! The write loop: decode, agree the format, write to the device ourselves.

use crate::decode::Decoder;
use crate::device::{DeviceError, DeviceErrorKind, Output, Sink, Written};
use crate::dsd::{DsdSource, Packer};
use crate::format::{
    Agreement, DeviceFormat, FileFormat, Guarantee, Refusal, RefusalReason, asked_rate, convert, judge,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The unit a stretch of a file is told in: a 75th of a second, the unit of a cue sheet.
pub const UNITS_PER_SECOND: u64 = 75;

/// A stretch of a file: from where it starts to where it ends (none: the end of the file), in
/// [`UNITS_PER_SECOND`]. It becomes frames at the rate of the file, rounded to the nearest frame, so
/// that two stretches that meet in the same unit meet in the same frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: u64,
    pub to: Option<u64>,
}

impl Span {
    /// The frame of the file that `units` fall on at `rate`.
    pub fn frame_of(units: u64, rate: u32) -> u64 {
        ((u128::from(units) * u128::from(rate) * 2 + u128::from(UNITS_PER_SECOND))
            / (2 * u128::from(UNITS_PER_SECOND))) as u64
    }
}

/// What the player is given to play: a file, whole or a stretch of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub path: PathBuf,
    pub span: Option<Span>,
}

impl From<PathBuf> for Piece {
    fn from(path: PathBuf) -> Self {
        Piece { path, span: None }
    }
}

/// What the screen can show about what is happening. What is said of a track is said when the sound
/// gets there, not when it is written: a device may hold seconds of sound. (`Underrun`, `Paused` and
/// `Resumed` are of the device, and are said at once.)
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A track started: what the file has, what was agreed with the device, which promise holds.
    TrackStarted {
        index: usize,
        file: FileFormat,
        device: DeviceFormat,
        agreement: Agreement,
        guarantee: Guarantee,
    },
    /// The device does not take this track as it is; it is skipped and nothing was converted.
    Refused {
        index: usize,
        refusal: Refusal,
    },
    /// The file could not be decoded; it is skipped.
    TrackFailed {
        index: usize,
        error: String,
    },
    /// The file of a stretch ended, at this time of the file (nanoseconds): at the end of the stretch,
    /// when it goes to the end of the file, or before it, when the file is shorter than was thought (at
    /// its very start: nothing of it was played).
    FileEnded {
        index: usize,
        nanoseconds: u64,
    },
    /// The device ran dry: the promise is broken for that moment.
    Underrun {
        index: usize,
        frame: u64,
    },
    Paused,
    Resumed,
    TrackFinished {
        index: usize,
    },
    Ended(EndReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndReason {
    QueueDone,
    Stopped,
    /// An error from the device, as a value: the caller can start again from the last sound heard, which
    /// is where [`Player::position`] stays.
    DeviceLost {
        error: DeviceError,
    },
}

/// What the caller says about the device and the way to play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// The person marked that this device takes DSD packed in PCM (DoP). Without it, DSD goes to
    /// the device natively or is refused.
    pub dop: bool,
}

/// Where the sound is: the track and the frames already played. A frame is a frame of the file;
/// for DSD it is a frame of the device (see `rate`). Before the first track has started its rate is
/// not known, and the place it will start from is told in nanoseconds (the rate is then
/// 1,000,000,000).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub index: usize,
    pub frames: u64,
    pub rate: u32,
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    paused: Mutex<bool>,
    changed: Condvar,
    index: AtomicUsize,
    frames: AtomicU64,
    rate: AtomicU32,
    /// A seek asked for and not yet made: the track and the frame (in the unit of [`Position`]).
    /// Its lock also keeps `index`, `frames` and `rate` of one moment together.
    seek: Mutex<Option<(usize, Target)>>,
    /// The source of the track playing cannot be moved: a seek is not made, and the position stays true.
    unseekable: AtomicBool,
    /// The track whose file the thread has taken: what follows it is still open to change.
    chosen: AtomicUsize,
    /// The track being written, which a seek can move; the one after it once all of it is written.
    writing: AtomicUsize,
    /// The tracks to play after the track of the index, in place of the ones handed before; taken by
    /// the thread at its next look. Kept under the lock of `seek`.
    tail: Mutex<Option<(usize, Vec<Piece>)>>,
}

/// The rate of a place told in nanoseconds.
const NANOSECONDS: u32 = 1_000_000_000;

/// Where a seek goes: a frame, or a time that becomes a frame at the rate of the track.
#[derive(Clone, Copy)]
enum Target {
    Frame(u64),
    Nanos(u64),
}

fn frames_of(nanoseconds: u64, rate: u32) -> u64 {
    ((u128::from(nanoseconds) * u128::from(rate) + 500_000_000) / 1_000_000_000) as u64
}

/// What came of a seek.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sought {
    Made,
    /// The track sounds and all of it is written already: nothing was changed. The caller starts it
    /// again from the place asked for (see [`Player::start_from`]).
    AllWritten,
    /// Another track sounds, or the source of this one cannot be moved: nothing was changed.
    No,
}

pub struct Player {
    control: Arc<Control>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Plays the files in order on the device, on a thread of its own.
    pub fn start(output: Box<dyn Output>, tracks: Vec<PathBuf>) -> Player {
        Player::start_with(output, tracks, Options::default())
    }

    /// Like [`Player::start`], with what the caller says about the device.
    pub fn start_with(output: Box<dyn Output>, tracks: Vec<PathBuf>, options: Options) -> Player {
        Player::start_notified(output, tracks, options, || {})
    }

    /// Like [`Player::start_with`]; `wake` is called, from the thread of the player, after each
    /// event was sent, and once more when the thread ends, however it ends (a thread that dies
    /// closes the events channel with no `Ended`, and `wake` tells the caller to look). It lets a
    /// caller that has a loop of its own sleep until there is something to read from
    /// [`Player::events`]. It must not block.
    pub fn start_notified(
        output: Box<dyn Output>,
        tracks: Vec<PathBuf>,
        options: Options,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Player {
        Player::start_from(output, tracks, options, None, wake)
    }

    /// Like [`Player::start_notified`], with the place the track `index` starts from (a time in
    /// nanoseconds, turned into a frame at the rate of the track). It is part of the start, not a
    /// seek after it: nothing before that place is ever written. A place past the end ends the
    /// track as its end does.
    pub fn start_from(
        output: Box<dyn Output>,
        tracks: Vec<PathBuf>,
        options: Options,
        from: Option<(usize, u64)>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Player {
        Player::start_guarded(output, tracks, options, from, false, wake)
    }

    /// Like [`Player::start_from`]; with `stop_at_refusal` the player ends at the first track the
    /// device refuses (after saying so, `Ended(Stopped)`) instead of going on to the next one, so that
    /// nothing after a refused track is written before the caller has decided what to do about it.
    pub fn start_guarded<P: Into<Piece>>(
        mut output: Box<dyn Output>,
        tracks: Vec<P>,
        options: Options,
        from: Option<(usize, u64)>,
        stop_at_refusal: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Player {
        /// Wakes the caller when the thread leaves, also by a panic.
        struct WakeOnExit(Arc<dyn Fn() + Send + Sync>);
        impl Drop for WakeOnExit {
            fn drop(&mut self) {
                (self.0)();
            }
        }
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let control = Arc::new(Control::default());
        control.rate.store(NANOSECONDS, Ordering::SeqCst);
        if let Some((0, ns)) = from {
            control.frames.store(ns, Ordering::SeqCst);
        }
        {
            let control = control.clone();
            output.give_up_when(Arc::new(move || control.stop.load(Ordering::SeqCst)));
        }
        let tracks: Vec<Piece> = tracks.into_iter().map(Into::into).collect();
        let (tx, events) = channel();
        let c = control.clone();
        let thread = std::thread::spawn(move || {
            let _wake_at_the_end = WakeOnExit(wake.clone());
            // let go of before that last ring, also by a panic: who looks at it then finds the channel closed
            let last_word = tx;
            let reason = Run {
                output,
                tracks,
                control: c,
                tx: last_word.clone(),
                wake,
                options,
                from,
                stop_at_refusal,
                sink: None,
                sink_paused: false,
                left: Vec::new(),
                written: 0,
                told: (Instant::now(), 0),
                dry_at: None,
                origin: (0, 0),
                coming: VecDeque::new(),
            }
            .run();
            let _ = last_word.send(Event::Ended(reason));
        });
        Player {
            control,
            events,
            thread: Some(thread),
        }
    }

    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    pub fn pause(&self) {
        *self.control.paused.lock().unwrap() = true;
        self.control.changed.notify_all();
    }

    pub fn resume(&self) {
        *self.control.paused.lock().unwrap() = false;
        self.control.changed.notify_all();
    }

    /// Moves to a frame of the track `index`, in the unit of [`Position`] (for PCM a frame of the
    /// file; for DSD a frame of the device). What the device still holds of the old place is
    /// thrown away and the writing goes on from the frame, with the stream open; a pause stays a
    /// pause. A frame past the end ends the track. `index` guards against a track that has just
    /// changed: a seek for a track that is not the one playing is ignored, so it never lands in
    /// the next one. The position follows at once. A track whose source cannot be moved (a pipe)
    /// goes on as it was: the seek is not made, nothing is thrown away and the position is not changed.
    /// Nor is it made in the last moments of a track, when all of it is written and the device holds
    /// the end (see [`Sought::AllWritten`]).
    pub fn seek(&self, index: usize, frames: u64) -> Sought {
        self.seek_to(index, Target::Frame(frames))
    }

    /// Like [`Player::seek`], for a time: it becomes the nearest frame at the rate of the track,
    /// which is only known once the track started (this is for a caller that has no rate yet).
    pub fn seek_time(&self, index: usize, nanoseconds: u64) -> Sought {
        self.seek_to(index, Target::Nanos(nanoseconds))
    }

    fn seek_to(&self, index: usize, target: Target) -> Sought {
        let c = &self.control;
        // The pause lock first: the thread waits for a change under it, so no wake-up is lost.
        let _paused = c.paused.lock().unwrap();
        {
            let mut pending = c.seek.lock().unwrap();
            if c.index.load(Ordering::SeqCst) != index || c.unseekable.load(Ordering::SeqCst) {
                return Sought::No;
            }
            if c.writing.load(Ordering::SeqCst) != index {
                return Sought::AllWritten;
            }
            *pending = Some((index, target));
            let shown = match target {
                Target::Frame(frames) => frames,
                Target::Nanos(ns) => frames_of(ns, c.rate.load(Ordering::SeqCst)),
            };
            c.frames.store(shown, Ordering::SeqCst);
        }
        drop(_paused);
        c.changed.notify_all();
        Sought::Made
    }

    /// The tracks that follow the track `index` become `tracks`, with the device open and the track
    /// playing untouched (a new play order). `false` when the thread has already gone on to a later
    /// track (the end of this one may still be sounding): nothing changed, and the caller starts again in the new order its own way.
    pub fn follow_with<P: Into<Piece>>(&self, index: usize, tracks: Vec<P>) -> bool {
        let tracks: Vec<Piece> = tracks.into_iter().map(Into::into).collect();
        let c = &self.control;
        // the same order of locks as a seek
        let _paused = c.paused.lock().unwrap();
        {
            let _seek = c.seek.lock().unwrap();
            if c.chosen.load(Ordering::SeqCst) != index {
                return false;
            }
            *c.tail.lock().unwrap() = Some((index, tracks));
        }
        drop(_paused);
        c.changed.notify_all();
        true
    }

    /// The track whose file the thread took last: the one that sounds, or one after it while that still sounds.
    pub fn taken(&self) -> usize {
        self.control.chosen.load(Ordering::SeqCst)
    }

    /// Stops now: what the device has not played is thrown away.
    pub fn stop(&self) {
        // The lock the thread looks and falls asleep under, so that no stop comes in between. A thread
        // that died with it still has to be joined.
        let _paused = self
            .control
            .paused
            .lock()
            .unwrap_or_else(|died| died.into_inner());
        self.control.stop.store(true, Ordering::SeqCst);
        self.control.changed.notify_all();
    }

    /// The frames of the file played so far (written, less what the device still holds).
    pub fn position(&self) -> Position {
        let c = &self.control;
        // the three of one moment, also while the sound goes from one track to the next
        let _seek = c.seek.lock().unwrap();
        Position {
            index: c.index.load(Ordering::SeqCst),
            frames: c.frames.load(Ordering::SeqCst),
            rate: c.rate.load(Ordering::SeqCst),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Open {
    sink: Box<dyn Sink>,
    file: FileFormat,
    agreement: Agreement,
    guarantee: Guarantee,
    /// For DSD: regroups the bits for the device and keeps the DoP markers going.
    packer: Option<Packer>,
}

/// What a track is read from: a decoder for PCM, the DSD readers for DSD.
enum Source {
    Pcm(Decoder),
    Dsd(DsdSource),
}

impl Source {
    fn open(path: &std::path::Path) -> Result<Source, String> {
        if crate::dsd::kind_of(path).is_some() {
            DsdSource::open(path).map(Source::Dsd)
        } else {
            Decoder::open(path).map(Source::Pcm)
        }
    }

    fn format(&self) -> FileFormat {
        match self {
            Source::Pcm(d) => d.format(),
            Source::Dsd(d) => d.format(),
        }
    }

    fn lossless(&self) -> bool {
        match self {
            Source::Pcm(d) => d.lossless(),
            Source::Dsd(_) => true,
        }
    }

    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self {
            Source::Pcm(d) => d.next_chunk(),
            Source::Dsd(d) => d.next_chunk(),
        }
    }

    /// Whether the source can be moved at all; a source that cannot is never asked to.
    fn seekable(&self) -> bool {
        match self {
            Source::Pcm(d) => d.seekable(),
            Source::Dsd(d) => d.seekable(),
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        match self {
            Source::Pcm(d) => d.seek(frame),
            Source::Dsd(d) => d.seek(frame),
        }
    }
}

struct Run {
    output: Box<dyn Output>,
    tracks: Vec<Piece>,
    control: Arc<Control>,
    tx: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    options: Options,
    /// Where a track starts from, until that track starts.
    from: Option<(usize, u64)>,
    /// End at the first refused track instead of going on to the next.
    stop_at_refusal: bool,
    sink: Option<Open>,
    /// The device holds its sound paused (a pause the person asked for).
    sink_paused: bool,
    /// Frames already decoded that belong to the stretch after the one just played (the chunk that
    /// held the cut between two stretches of one file).
    left: Vec<u8>,
    /// Frames written to the device since the player started, over all openings.
    written: u64,
    /// The most the device could still have to play at that moment, in frames: what it last said it held,
    /// less the time since, and what was written since. Running dry does not clear it.
    told: (Instant, u64),
    /// The device stopped by itself (it says it ran dry) with this much `written`. A real one played all
    /// it held; one that was unplugged says the same and played none, and until it is gone it may take
    /// buffer after buffer. So nothing after the last sound followed counts as heard until it plays
    /// again: see [`PLAYS_AGAIN`].
    dry_at: Option<u64>,
    /// Where the count of the track that sounds begins: `written` then, and the frame of the track.
    origin: (u64, u64),
    /// What is said when the sound gets there.
    coming: VecDeque<Coming>,
}

/// Something to say once `at` frames (of [`Run::written`]) have been heard.
struct Coming {
    at: u64,
    event: Event,
    /// The track that sounds from there, when the event is its start.
    track: Option<Sounding>,
}

struct Sounding {
    index: usize,
    rate: u32,
    seekable: bool,
}

/// How much the device may still hold when the end is left to it: it is not followed any more. It is
/// also how late the thread may be before the device runs dry.
const LAST: Duration = Duration::from_millis(100);
/// How often the place is looked at while nothing is left to write.
const LOOK: Duration = Duration::from_millis(20);
/// How much a device that said it ran dry has to play before it is believed again. An unplugged one can
/// say it played what it had already handed to the cable, some tens of milliseconds.
const PLAYS_AGAIN: Duration = Duration::from_millis(250);
/// A device that plays nothing of what it holds for this long is not waited for.
const STUCK: Duration = Duration::from_secs(10);

enum Gate {
    Go,
    Stop,
    Seek,
}

/// Why one track stopped being written.
enum Stop {
    Stopped,
    Lost(DeviceError),
}

impl Run {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        (self.wake)();
    }

    /// Says `event` when what is written so far has been heard.
    fn tell(&mut self, event: Event, track: Option<Sounding>) {
        self.coming.push_back(Coming {
            at: self.written,
            event,
            track,
        });
        // a device that is gone says so at the next write
        self.follow().ok();
    }

    /// Follows the sound: the position, and what was to be said by now. Answers the frames the device
    /// still holds. If it is gone, or says it ran dry (`None`) and has not played again since, the position
    /// stays where it was last heard.
    fn follow(&mut self) -> Result<Option<u64>, DeviceError> {
        let held = self.sink.as_mut().map_or(Ok(Some(0)), |open| open.sink.delay())?;
        let Some(held) = held else {
            return Ok(None);
        };
        let heard = self.written.saturating_sub(held);
        if let (Some(dry_at), Some(open)) = (self.dry_at, &self.sink) {
            let rate = open.agreement.device.rate;
            if heard < dry_at + frames_of(PLAYS_AGAIN.as_nanos() as u64, rate) {
                return Ok(Some(held));
            }
            self.dry_at = None;
        }
        self.told = (Instant::now(), held);
        self.say_until(heard);
        let (from, frame) = self.origin;
        self.show_position(frame + heard.saturating_sub(from));
        Ok(Some(held))
    }

    /// The device took more. If it ran dry before it, what it held may not have been heard.
    fn wrote(&mut self, w: Written) {
        if w.underrun {
            self.dry_at = Some(self.written);
        }
        self.told = (Instant::now(), self.unplayed() + w.frames as u64);
        self.written += w.frames as u64;
    }

    /// The frames the device had no time to play yet, at the most.
    fn unplayed(&self) -> u64 {
        let Some(open) = &self.sink else { return 0 };
        let (since, held) = self.told;
        let time = frames_of(since.elapsed().as_nanos() as u64, open.agreement.device.rate);
        held.saturating_sub(time)
    }

    fn say_until(&mut self, heard: u64) {
        while self.coming.front().is_some_and(|next| next.at <= heard) {
            let next = self.coming.pop_front().unwrap();
            if let Some(track) = next.track {
                self.origin = (next.at, 0);
                let c = &self.control;
                let pending = c.seek.lock().unwrap();
                c.index.store(track.index, Ordering::SeqCst);
                c.rate.store(track.rate, Ordering::SeqCst);
                c.unseekable.store(!track.seekable, Ordering::SeqCst);
                let frames = match *pending {
                    None => 0,
                    // the rate is known now: the time asked for shows as a frame
                    Some((_, Target::Nanos(ns))) => frames_of(ns, track.rate),
                    Some((_, Target::Frame(frame))) => frame,
                };
                c.frames.store(frames, Ordering::SeqCst);
            }
            self.send(next.event);
        }
    }

    fn stopped(&self) -> bool {
        self.control.stop.load(Ordering::SeqCst)
    }

    fn run(mut self) -> EndReason {
        let mut next: Option<Result<Source, String>> = None;
        // Where the decoder in `next` is in its file, when it was handed on from the stretch before.
        let mut handed_at: Option<u64> = None;
        let mut upcoming = 0;
        loop {
            let index = upcoming;
            // a new order handed while the track before played holds from here
            if self.choose(index) {
                next = None;
                handed_at = None;
                self.left.clear();
            }
            if index >= self.tracks.len() || self.stopped() {
                break;
            }
            upcoming += 1;
            let at = handed_at.take();
            let decoder = next
                .take()
                .unwrap_or_else(|| Source::open(&self.tracks[index].path));
            let mut decoder = match decoder {
                Ok(d) => d,
                Err(error) => {
                    self.tell(Event::TrackFailed { index, error }, None);
                    self.left.clear();
                    continue;
                }
            };
            let file = decoder.format();
            // The same format as the open stream: the stream stays open, with no gap.
            if self
                .sink
                .as_ref()
                .is_some_and(|o| o.file != file || o.guarantee != self.guarantee_of(&decoder))
            {
                match self.close_stream(index) {
                    Ok(true) => {}
                    Ok(false) => return self.finish_early(Stop::Stopped),
                    Err(error) => return EndReason::DeviceLost { error },
                }
            }
            if self.sink.is_none() {
                if let Err(end) = self.open_stream(index, &decoder) {
                    match end {
                        Some(reason) => {
                            // all of the track before was heard: the place is the beginning of this one
                            let c = &self.control;
                            let _seek = c.seek.lock().unwrap();
                            if c.index.swap(index, Ordering::SeqCst) != index {
                                c.frames.store(0, Ordering::SeqCst);
                            }
                            return reason;
                        }
                        None if self.stop_at_refusal => return EndReason::Stopped,
                        None => continue,
                    }
                }
            }
            let open = self.sink.as_ref().unwrap();
            let started = Event::TrackStarted {
                index,
                file,
                device: open.agreement.device,
                agreement: open.agreement,
                guarantee: open.guarantee,
            };
            // For DSD the position counts frames of the device, at the rate of the device.
            let rate = if file.sample.is_dsd() {
                open.agreement.device.rate
            } else {
                file.rate
            };
            // A source that cannot be moved plays from its start, and says so: no seek is made.
            let seekable = decoder.seekable();
            {
                let mut pending = self.control.seek.lock().unwrap();
                if let Some((_, ns)) = self.from.take_if(|(i, _)| *i == index) {
                    // a seek asked for while the device was being opened is newer than the start
                    if pending.is_none() {
                        *pending = Some((index, Target::Nanos(ns)));
                    }
                }
                // A seek aimed at the track before this one has nothing to move here.
                if !seekable || pending.is_some_and(|(i, _)| i != index) {
                    *pending = None;
                }
            }
            self.tell(
                started,
                Some(Sounding {
                    index,
                    rate,
                    seekable,
                }),
            );
            // Where the stretch is in the file, in frames: the frames the person is told are counted from
            // its start. A whole file starts at the first frame and has no end but its own.
            let (start, end) = match self.tracks[index].span {
                Some(span) if !file.sample.is_dsd() => (
                    Span::frame_of(span.from, file.rate),
                    span.to.map(|to| Span::frame_of(to, file.rate)),
                ),
                _ => (0, None),
            };
            if self.tracks[index].span.is_some() && file.sample.is_dsd() {
                let error = "a stretch of a DSD file cannot be played".into();
                self.tell(Event::TrackFailed { index, error }, None);
                self.left.clear();
                continue;
            }
            let frame_bytes = (file.sample.bytes() * file.channels as usize).max(1);
            // where the decoder is: the next frame it hands (`left` starts there)
            let mut pos = at.unwrap_or(0);
            // The stretch begins where the decoder is, when the one before ended there; if not, the
            // decoder is moved to its first frame (nothing was written for this stretch yet).
            if pos != start {
                self.left.clear();
                match decoder.seek(start) {
                    Ok(()) => pos = start,
                    Err(error) => {
                        self.tell(Event::TrackFailed { index, error }, None);
                        continue;
                    }
                }
            }
            let mut first = true;
            let mut played = 0u64;
            let mut done = false;
            loop {
                if self.take_tail(index) {
                    // what was prepared for the joint belongs to the order of before
                    next = (!first && index + 1 < self.tracks.len() && !self.same_file(index, index + 1))
                        .then(|| Source::open(&self.tracks[index + 1].path));
                }
                if let Some(target) = self.take_seek(index, rate) {
                    let to = start.saturating_add(target);
                    if let Err(error) = self.seek_to(&mut decoder, target, to, &mut played) {
                        self.tell(Event::TrackFailed { index, error }, None);
                        break;
                    }
                    self.left.clear();
                    pos = to;
                }
                let chunk = if self.left.is_empty() {
                    match decoder.next_chunk() {
                        // on the way to a place sought: a stop or another seek is not kept waiting
                        Ok(Some(c)) if c.is_empty() => {
                            if self.stopped() {
                                return self.finish_early(Stop::Stopped);
                            }
                            continue;
                        }
                        Ok(Some(c)) => c,
                        // a seek that came first is made
                        Ok(None) if !self.leave(index) => continue,
                        Ok(None) => {
                            if self.tracks[index].span.is_some() {
                                let nanoseconds =
                                    (u128::from(pos) * 1_000_000_000 / u128::from(rate.max(1))) as u64;
                                self.tell(Event::FileEnded { index, nanoseconds }, None);
                            }
                            break;
                        }
                        Err(error) => {
                            self.tell(Event::TrackFailed { index, error }, None);
                            break;
                        }
                    }
                } else {
                    std::mem::take(&mut self.left)
                };
                // the part of the chunk that is this stretch; what follows it is the next one's
                let room = end.map(|end| end.saturating_sub(pos));
                let frames = (chunk.len() / frame_bytes) as u64;
                let (head, rest) = match room {
                    Some(room) if room < frames => chunk.split_at(room as usize * frame_bytes),
                    _ => (&chunk[..], &chunk[chunk.len()..]),
                };
                if !head.is_empty() {
                    match self.write_chunk(index, head, &mut played) {
                        Ok(true) => {}
                        // A seek came: the rest of this chunk belongs to the place left.
                        Ok(false) => continue,
                        Err(stop) => return self.finish_early(stop),
                    }
                }
                pos += (head.len() / frame_bytes) as u64;
                if !rest.is_empty() || room.is_some_and(|room| room <= frames) {
                    // the stretch ends here, in the middle of this chunk or at its very end
                    self.left = rest.to_vec();
                    if self.leave(index) {
                        done = true;
                        break;
                    }
                    continue;
                }
                if first {
                    first = false;
                    // The next file is prepared while this one plays, so that the joint has no wait.
                    if index + 1 < self.tracks.len() && !self.same_file(index, index + 1) {
                        next = Some(Source::open(&self.tracks[index + 1].path));
                    }
                }
            }
            // The next stretch of the same file goes on with this decoder: no new opening, no seek, and
            // the frames after the cut are the ones already decoded.
            if done && !self.stopped() && self.same_file(index, index + 1) {
                next = Some(Ok(decoder));
                handed_at = Some(pos);
            } else {
                self.left.clear();
            }
            self.tell(Event::TrackFinished { index }, None);
        }
        if self.stopped() {
            return self.finish_early(Stop::Stopped);
        }
        match self.close_stream(self.tracks.len()) {
            Ok(true) => EndReason::QueueDone,
            Ok(false) => self.finish_early(Stop::Stopped),
            Err(error) => EndReason::DeviceLost { error },
        }
    }

    /// Whether the track `next` is another stretch of the file the track `index` plays (so that one
    /// decoder serves both).
    fn same_file(&self, index: usize, next: usize) -> bool {
        match (self.tracks.get(index), self.tracks.get(next)) {
            (Some(a), Some(b)) => a.span.is_some() && b.span.is_some() && a.path == b.path,
            _ => false,
        }
    }

    /// The frame of a seek asked for this track, taken. A seek for another track is dropped.
    /// Takes a new order for what follows the track `index`, if one was handed; whether it was.
    fn take_tail(&mut self, index: usize) -> bool {
        let _seek = self.control.seek.lock().unwrap();
        match self.control.tail.lock().unwrap().take() {
            Some((i, tail)) if i == index => {
                self.tracks.truncate(index + 1);
                self.tracks.extend(tail);
                true
            }
            _ => false,
        }
    }

    /// All of the track `index` is written: from here a seek does not move it.
    /// `false` when a seek in it came first, and is to be made.
    fn leave(&self, index: usize) -> bool {
        let pending = self.control.seek.lock().unwrap();
        if pending.is_some_and(|(i, _)| i == index) {
            return false;
        }
        self.control.writing.store(index + 1, Ordering::SeqCst);
        true
    }

    /// The thread takes the file of the track `index`: a new order handed for what follows the track
    /// before is put in first, and from here only an order for what follows `index` is taken.
    /// Whether the order changed.
    fn choose(&mut self, index: usize) -> bool {
        let _seek = self.control.seek.lock().unwrap();
        let tail = self.control.tail.lock().unwrap().take();
        let changed = match tail {
            Some((i, tail)) if i + 1 == index => {
                self.tracks.truncate(index);
                self.tracks.extend(tail);
                true
            }
            // handed before the first track was taken
            Some((i, tail)) if i == index => {
                self.tracks.truncate(index + 1);
                self.tracks.extend(tail);
                true
            }
            _ => false,
        };
        self.control.chosen.store(index, Ordering::SeqCst);
        self.control.writing.store(index, Ordering::SeqCst);
        changed
    }

    fn take_seek(&self, index: usize, rate: u32) -> Option<u64> {
        let mut pending = self.control.seek.lock().unwrap();
        match pending.take() {
            Some((i, Target::Frame(frame))) if i == index => Some(frame),
            Some((i, Target::Nanos(ns))) if i == index => Some(frames_of(ns, rate)),
            _ => None,
        }
    }

    fn seek_pending(&self, index: usize) -> bool {
        let mut pending = self.control.seek.lock().unwrap();
        if pending.is_some_and(|(i, _)| i != index) {
            *pending = None;
        }
        pending.is_some()
    }

    /// Throws away what the device holds, moves the source to the frame and counts from there.
    /// `frame` is counted from the start of the stretch, `at` is the frame of the file it is.
    fn seek_to(&mut self, source: &mut Source, frame: u64, at: u64, played: &mut u64) -> Result<(), String> {
        let open = self.sink.as_mut().unwrap();
        open.sink.discard();
        // A DSD frame of the device is some bytes of every channel of the file.
        let unit = open.packer.as_mut().map_or(1, |p| {
            p.forget_pending();
            p.bytes_per_frame()
        });
        source.seek(at.saturating_mul(unit))?;
        *played = frame;
        // nothing is held any more, and the count goes on from the place asked for
        self.say_until(self.written);
        self.origin = (self.written, frame);
        self.told.1 = 0;
        self.dry_at = None;
        Ok(())
    }

    /// Shows the position, unless a seek is waiting: its place is already the position.
    fn show_position(&self, frames: u64) {
        let pending = self.control.seek.lock().unwrap();
        if pending.is_none() {
            self.control.frames.store(frames, Ordering::SeqCst);
        }
    }

    fn guarantee_of(&self, d: &Source) -> Guarantee {
        if d.lossless() && !d.format().sample.is_float() {
            Guarantee::BitPerfect
        } else {
            Guarantee::Direct
        }
    }

    fn finish_early(&mut self, stop: Stop) -> EndReason {
        if let Some(mut open) = self.sink.take() {
            open.sink.discard();
        }
        match stop {
            Stop::Stopped => EndReason::Stopped,
            Stop::Lost(error) => EndReason::DeviceLost { error },
        }
    }

    /// Waits until what the device holds is heard, following it, then closes it. `false`: a stop came
    /// first. `next` is the track that comes after.
    fn close_stream(&mut self, next: usize) -> Result<bool, DeviceError> {
        let Some(open) = self.sink.as_mut() else {
            return Ok(true);
        };
        if let Some(packer) = open.packer.as_mut() {
            // The last frame of DSD that the track did not fill: the only bits ever added.
            let mut tail = Vec::new();
            packer.finish(&mut tail);
            let frame_bytes = open.agreement.device.frame_bytes();
            let mut done = 0;
            while done * frame_bytes < tail.len() {
                let w = self
                    .sink
                    .as_mut()
                    .unwrap()
                    .sink
                    .write(&tail[done * frame_bytes..])?;
                done += w.frames;
                self.wrote(w);
            }
        }
        let open = self.sink.as_ref().unwrap();
        let rate = open.agreement.device.rate;
        let last = frames_of(LAST.as_nanos() as u64, rate);
        let step = open.sink.step();
        let mut told = None;
        // For how long the device has played and said the same: it holds that much less than it says, up
        // to one of its steps.
        let mut still = Duration::ZERO;
        loop {
            if let Gate::Stop = self.gate(next)? {
                return Ok(false);
            }
            let started = self.sink.as_mut().unwrap().sink.start()?;
            let Some(held) = self.follow()? else {
                break;
            };
            match told {
                // it was playing already: when it last said something new is not known
                None if !started => still = Duration::from_secs_f64(step as f64 / f64::from(rate)),
                Some(told) if held < told => still = Duration::ZERO,
                _ => {}
            }
            told = Some(held);
            let untold = frames_of(still.as_nanos() as u64, rate).min(step);
            if held.saturating_sub(untold) <= last || still > STUCK {
                break;
            }
            let paused = self.control.paused.lock().unwrap();
            if !*paused && !self.stopped() {
                let since = Instant::now();
                drop(self.control.changed.wait_timeout(paused, LOOK).unwrap());
                still += since.elapsed();
            }
        }
        self.sink.as_mut().unwrap().sink.drain()?;
        // an unplugged device may say to the drain too that it ran dry, as if all of it was played: it had
        // no time to
        if self.unplayed() > last + step {
            return Err(DeviceError::new(
                DeviceErrorKind::Gone,
                "the device stopped before it played what it held",
            ));
        }
        self.sink = None;
        self.dry_at = None;
        self.follow()?;
        Ok(true)
    }

    /// Asks the device what it accepts, agrees the format and opens it. `Err(None)`: the track is
    /// refused and skipped; `Err(Some(_))`: the device is lost.
    fn open_stream(&mut self, index: usize, decoder: &Source) -> Result<(), Option<EndReason>> {
        let file = decoder.format();
        let lost = |error: DeviceError| Some(EndReason::DeviceLost { error });
        // For DSD the device is asked about the PCM rate that DoP would use (and its neighbours).
        let caps = self.output.capabilities(asked_rate(file)).map_err(lost)?;
        let (agreement, guarantee) = match judge(file, &caps, self.options.dop, decoder.lossless()) {
            Ok(a) => a,
            Err(refusal) => {
                self.send(Event::Refused { index, refusal });
                return Err(None);
            }
        };
        match self.output.open(agreement.device) {
            Ok(sink) => {
                self.sink_paused = false;
                self.told.1 = 0;
                self.dry_at = None;
                self.sink = Some(Open {
                    sink,
                    file,
                    agreement,
                    guarantee,
                    packer: Packer::new(&agreement),
                });
                Ok(())
            }
            Err(e) if e.kind == DeviceErrorKind::Rejected => {
                // The device said no at the last moment: still a refusal, still nothing converted.
                let reason = RefusalReason::Sample;
                self.send(Event::Refused {
                    index,
                    refusal: Refusal {
                        reason,
                        file,
                        device: caps,
                    },
                });
                Err(None)
            }
            Err(e) => Err(lost(e)),
        }
    }

    /// Waits while paused. `Go`: write; `Stop`: a stop came; `Seek`: a seek came (also while
    /// paused, and then the device stays paused).
    fn gate(&mut self, index: usize) -> Result<Gate, DeviceError> {
        let control = self.control.clone();
        let mut paused = control.paused.lock().unwrap();
        if *paused && !self.stopped() {
            if !self.sink_paused {
                self.sink.as_mut().unwrap().sink.pause(true)?;
                self.sink_paused = true;
                self.send(Event::Paused);
            }
            while *paused && !self.stopped() && !self.seek_pending(index) {
                paused = control.changed.wait(paused).unwrap();
            }
            if !*paused && !self.stopped() {
                let sink = &mut self.sink.as_mut().unwrap().sink;
                sink.pause(false)?;
                // it held some and holds none: it cannot pause, ran dry and was made ready again
                if self.told.1 > 0 && matches!(sink.delay(), Ok(Some(0))) {
                    self.dry_at = Some(self.written);
                } else {
                    self.told.0 = Instant::now();
                }
                self.sink_paused = false;
                self.send(Event::Resumed);
            }
        }
        Ok(if self.stopped() {
            Gate::Stop
        } else if self.seek_pending(index) {
            Gate::Seek
        } else {
            Gate::Go
        })
    }

    /// `Ok(false)`: a seek came and the chunk was given up.
    fn write_chunk(&mut self, index: usize, chunk: &[u8], played: &mut u64) -> Result<bool, Stop> {
        let (file, agreement) = {
            let o = self.sink.as_ref().unwrap();
            (o.file, o.agreement)
        };
        let mut data = Vec::with_capacity(chunk.len());
        match self.sink.as_mut().unwrap().packer.as_mut() {
            Some(packer) => packer.push(chunk, &mut data),
            None => convert(chunk, file, &agreement, &mut data),
        }
        let frame_bytes = agreement.device.frame_bytes();
        let total = data.len() / frame_bytes;
        let mut done = 0;
        while done < total {
            match self.gate(index) {
                Ok(Gate::Go) => {}
                Ok(Gate::Stop) => return Err(Stop::Stopped),
                Ok(Gate::Seek) => {
                    if let Some(packer) = self.sink.as_mut().unwrap().packer.as_mut() {
                        packer.unwrite(total - done);
                    }
                    return Ok(false);
                }
                Err(error) => return Err(Stop::Lost(error)),
            }
            let wrote = self
                .sink
                .as_mut()
                .unwrap()
                .sink
                .write(&data[done * frame_bytes..]);
            match wrote {
                Ok(w) => {
                    self.wrote(w);
                    if w.underrun {
                        self.send(Event::Underrun {
                            index,
                            frame: *played + done as u64,
                        });
                    }
                    done += w.frames;
                    self.follow().ok();
                    if w.frames == 0 && !w.underrun {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                Err(error) => return Err(Stop::Lost(error)),
            }
        }
        *played += total as u64;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{Capabilities, Sample};

    /// A device that stops in its pause until the test lets it go on.
    struct SlowToPause {
        reached: Sender<()>,
        go_on: Receiver<()>,
    }

    impl Sink for SlowToPause {
        fn write(&mut self, _: &[u8]) -> Result<crate::device::Written, DeviceError> {
            unreachable!()
        }
        fn pause(&mut self, _: bool) -> Result<(), DeviceError> {
            self.reached.send(()).unwrap();
            self.go_on.recv().unwrap();
            Ok(())
        }
        fn drain(&mut self) -> Result<(), DeviceError> {
            Ok(())
        }
        fn discard(&mut self) {}
    }

    struct NoOutput;

    impl Output for NoOutput {
        fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
            unreachable!()
        }
        fn open(&mut self, _: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
            unreachable!()
        }
    }

    /// A stop that falls between the look of the paused thread at it and its sleep is heard. The thread
    /// is held right there: after that look it asks for the seek, whose lock the test has.
    #[test]
    fn a_stop_as_the_pause_goes_to_sleep_is_not_lost() {
        let control = Arc::new(Control::default());
        *control.paused.lock().unwrap() = true;
        let (reached, at_the_pause) = channel();
        let (go, go_on) = channel();
        let (tx, events) = channel();
        let format = FileFormat {
            sample: Sample::S16,
            rate: 44100,
            channels: 2,
        };
        let mut run = Run {
            output: Box::new(NoOutput),
            tracks: Vec::new(),
            control: control.clone(),
            tx,
            wake: Arc::new(|| {}),
            options: Options::default(),
            from: None,
            stop_at_refusal: false,
            sink: Some(Open {
                sink: Box::new(SlowToPause { reached, go_on }),
                file: format,
                agreement: Agreement {
                    device: DeviceFormat {
                        sample: Sample::S16,
                        rate: 44100,
                        channels: 2,
                    },
                    zero_fill_bits: 0,
                    mono_to_stereo: false,
                    float_to_int: false,
                    dsd: None,
                },
                guarantee: Guarantee::BitPerfect,
                packer: None,
            }),
            sink_paused: false,
            left: Vec::new(),
            written: 0,
            told: (Instant::now(), 0),
            dry_at: None,
            origin: (0, 0),
            coming: VecDeque::new(),
        };
        let thread = std::thread::spawn(move || assert!(matches!(run.gate(0), Ok(Gate::Stop))));
        let player = Player {
            control: control.clone(),
            events,
            thread: Some(thread),
        };
        at_the_pause.recv().unwrap();
        let seek = control.seek.lock().unwrap();
        go.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let (closed, is_closed) = channel();
        std::thread::spawn(move || {
            drop(player);
            closed.send(()).unwrap();
        });
        std::thread::sleep(Duration::from_millis(200));
        drop(seek);
        is_closed
            .recv_timeout(Duration::from_secs(5))
            .expect("the stop was lost: closing the player never ends");
    }
}
