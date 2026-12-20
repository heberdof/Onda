//! The write loop: decode, agree the format, write to the device ourselves.

use crate::decode::Decoder;
use crate::device::{DeviceError, DeviceErrorKind, Output, Sink};
use crate::dsd::{DsdSource, Packer};
use crate::format::{
    Agreement, DeviceFormat, FileFormat, Guarantee, Refusal, RefusalReason, asked_rate, convert, judge,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

/// What the screen can show about what is happening.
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
    /// An error from the device, as a value: the caller can start again from this track.
    DeviceLost {
        index: usize,
        frame: u64,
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
/// for DSD it is a frame of the device (see `rate`).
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
    seek: Mutex<Option<(usize, Target)>>,
    /// The source of the track playing cannot be moved: a seek is not made, and the position stays true.
    unseekable: AtomicBool,
    /// The track whose file the thread has taken: what follows it is still open to change.
    chosen: AtomicUsize,
    /// The tracks to play after the track of the index, in place of the ones handed before; taken by
    /// the thread at its next look. Kept under the lock of `seek`.
    tail: Mutex<Option<(usize, Vec<PathBuf>)>>,
}

/// Where a seek goes: a frame, or a time that becomes a frame at the rate of the track.
#[derive(Clone, Copy)]
enum Target {
    Frame(u64),
    Nanos(u64),
}

fn frames_of(nanoseconds: u64, rate: u32) -> u64 {
    ((u128::from(nanoseconds) * u128::from(rate) + 500_000_000) / 1_000_000_000) as u64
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
    pub fn start_guarded(
        mut output: Box<dyn Output>,
        tracks: Vec<PathBuf>,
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
        {
            let control = control.clone();
            output.give_up_when(Arc::new(move || control.stop.load(Ordering::SeqCst)));
        }
        let (tx, events) = channel();
        let c = control.clone();
        let thread = std::thread::spawn(move || {
            let _wake_at_the_end = WakeOnExit(wake.clone());
            let reason = Run {
                output,
                tracks,
                control: c,
                tx: tx.clone(),
                wake,
                options,
                from,
                stop_at_refusal,
                sink: None,
                sink_paused: false,
            }
            .run();
            let _ = tx.send(Event::Ended(reason));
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
    pub fn seek(&self, index: usize, frames: u64) {
        self.seek_to(index, Target::Frame(frames));
    }

    /// Like [`Player::seek`], for a time: it becomes the nearest frame at the rate of the track,
    /// which is only known once the track started (this is for a caller that has no rate yet).
    pub fn seek_time(&self, index: usize, nanoseconds: u64) {
        self.seek_to(index, Target::Nanos(nanoseconds));
    }

    fn seek_to(&self, index: usize, target: Target) {
        let c = &self.control;
        // The pause lock first: the thread waits for a change under it, so no wake-up is lost.
        let _paused = c.paused.lock().unwrap();
        {
            let mut pending = c.seek.lock().unwrap();
            if c.index.load(Ordering::SeqCst) != index {
                return;
            }
            if c.unseekable.load(Ordering::SeqCst) {
                return;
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
    }

    /// The tracks that follow the track `index` become `tracks`, with the device open and the track
    /// playing untouched (a new play order). `false` when the thread has already gone on to a later
    /// track: nothing changed, and the caller starts again in the new order its own way.
    pub fn follow_with(&self, index: usize, tracks: Vec<PathBuf>) -> bool {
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

    /// Stops now: what the device has not played is thrown away.
    pub fn stop(&self) {
        self.control.stop.store(true, Ordering::SeqCst);
        self.control.changed.notify_all();
    }

    /// The frames of the file played so far (written, less what the device still holds).
    pub fn position(&self) -> Position {
        let c = &self.control;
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
    tracks: Vec<PathBuf>,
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
}

enum Gate {
    Go,
    Stop,
    Seek,
}

/// Why one track stopped being written.
enum Stop {
    Stopped,
    Lost { frame: u64, error: DeviceError },
}

impl Run {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        (self.wake)();
    }

    fn stopped(&self) -> bool {
        self.control.stop.load(Ordering::SeqCst)
    }

    fn run(mut self) -> EndReason {
        let mut next: Option<Result<Source, String>> = None;
        let mut upcoming = 0;
        loop {
            let index = upcoming;
            // a new order handed while the track before played holds from here
            if self.choose(index) {
                next = None;
            }
            if index >= self.tracks.len() || self.stopped() {
                break;
            }
            upcoming += 1;
            let decoder = next.take().unwrap_or_else(|| Source::open(&self.tracks[index]));
            let mut decoder = match decoder {
                Ok(d) => d,
                Err(error) => {
                    self.send(Event::TrackFailed { index, error });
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
                if let Err(error) = self.close_stream(true) {
                    return EndReason::DeviceLost {
                        index,
                        frame: 0,
                        error,
                    };
                }
            }
            if self.sink.is_none() {
                if let Err(end) = self.open_stream(index, &decoder) {
                    match end {
                        Some(reason) => return reason,
                        None if self.stop_at_refusal => return EndReason::Stopped,
                        None => continue,
                    }
                }
            }
            let open = self.sink.as_ref().unwrap();
            self.send(Event::TrackStarted {
                index,
                file,
                device: open.agreement.device,
                agreement: open.agreement,
                guarantee: open.guarantee,
            });
            // For DSD the position counts frames of the device, at the rate of the device.
            let rate = if file.sample.is_dsd() {
                open.agreement.device.rate
            } else {
                file.rate
            };
            self.control.rate.store(rate, Ordering::SeqCst);
            {
                let mut pending = self.control.seek.lock().unwrap();
                // A source that cannot be moved plays from its start, and says so: no seek is made.
                let seekable = decoder.seekable();
                self.control.unseekable.store(!seekable, Ordering::SeqCst);
                if let Some((_, ns)) = self.from.take_if(|(i, _)| *i == index) {
                    if seekable {
                        *pending = Some((index, Target::Nanos(ns)));
                    }
                }
                if !seekable {
                    *pending = None;
                }
                // A seek aimed at the track before this one has nothing to move here.
                if pending.is_some_and(|(i, _)| i != index) {
                    *pending = None;
                }
                self.control.index.store(index, Ordering::SeqCst);
                match *pending {
                    None => self.control.frames.store(0, Ordering::SeqCst),
                    // the rate is known now: the time asked for shows as a frame
                    Some((_, Target::Nanos(ns))) => {
                        self.control.frames.store(frames_of(ns, rate), Ordering::SeqCst)
                    }
                    Some((_, Target::Frame(_))) => {}
                }
            }
            let mut first = true;
            let mut played = 0u64;
            loop {
                if self.take_tail(index) {
                    // what was prepared for the joint belongs to the order of before
                    next = (!first && index + 1 < self.tracks.len())
                        .then(|| Source::open(&self.tracks[index + 1]));
                }
                if let Some(target) = self.take_seek(index, rate) {
                    if let Err(error) = self.seek_to(&mut decoder, target, &mut played) {
                        self.send(Event::TrackFailed { index, error });
                        break;
                    }
                }
                let chunk = match decoder.next_chunk() {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(error) => {
                        self.send(Event::TrackFailed { index, error });
                        break;
                    }
                };
                match self.write_chunk(index, &chunk, &mut played) {
                    Ok(true) => {}
                    // A seek came: the rest of this chunk belongs to the place left.
                    Ok(false) => continue,
                    Err(stop) => return self.finish_early(index, stop),
                }
                if first {
                    first = false;
                    // The next file is prepared while this one plays, so that the joint has no wait.
                    if index + 1 < self.tracks.len() {
                        next = Some(Source::open(&self.tracks[index + 1]));
                    }
                }
            }
            self.send(Event::TrackFinished { index });
        }
        if self.stopped() {
            return self.finish_early(self.tracks.len(), Stop::Stopped);
        }
        match self.close_stream(true) {
            Ok(()) => EndReason::QueueDone,
            Err(error) => EndReason::DeviceLost {
                index: self.tracks.len(),
                frame: 0,
                error,
            },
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
            _ => false,
        };
        self.control.chosen.store(index, Ordering::SeqCst);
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
    fn seek_to(&mut self, source: &mut Source, frame: u64, played: &mut u64) -> Result<(), String> {
        let open = self.sink.as_mut().unwrap();
        open.sink.discard();
        // A DSD frame of the device is some bytes of every channel of the file.
        let unit = open.packer.as_mut().map_or(1, |p| {
            p.forget_pending();
            p.bytes_per_frame()
        });
        source.seek(frame.saturating_mul(unit))?;
        *played = frame;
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

    fn finish_early(&mut self, index: usize, stop: Stop) -> EndReason {
        if let Some(mut open) = self.sink.take() {
            open.sink.discard();
        }
        match stop {
            Stop::Stopped => EndReason::Stopped,
            Stop::Lost { frame, error } => EndReason::DeviceLost { index, frame, error },
        }
    }

    /// Drains what the device holds, then closes it.
    fn close_stream(&mut self, drain: bool) -> Result<(), DeviceError> {
        if let Some(mut open) = self.sink.take() {
            if let Some(packer) = open.packer.as_mut() {
                // The last frame of DSD that the track did not fill: the only bits ever added.
                let mut tail = Vec::new();
                packer.finish(&mut tail);
                let frame_bytes = open.agreement.device.frame_bytes();
                let mut done = 0;
                while done * frame_bytes < tail.len() {
                    done += open.sink.write(&tail[done * frame_bytes..])?.frames;
                }
            }
            if drain {
                open.sink.drain()?;
            }
        }
        Ok(())
    }

    /// Asks the device what it accepts, agrees the format and opens it. `Err(None)`: the track is
    /// refused and skipped; `Err(Some(_))`: the device is lost.
    fn open_stream(&mut self, index: usize, decoder: &Source) -> Result<(), Option<EndReason>> {
        let file = decoder.format();
        let lost = |error: DeviceError| {
            Some(EndReason::DeviceLost {
                index,
                frame: 0,
                error,
            })
        };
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
                self.sink.as_mut().unwrap().sink.pause(false)?;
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
                Err(error) => {
                    return Err(Stop::Lost {
                        frame: *played,
                        error,
                    });
                }
            }
            let sink = &mut self.sink.as_mut().unwrap().sink;
            match sink.write(&data[done * frame_bytes..]) {
                Ok(w) => {
                    if w.underrun {
                        // not `self.send`: the device is borrowed here, and these two fields are not
                        let _ = self.tx.send(Event::Underrun {
                            index,
                            frame: *played + done as u64,
                        });
                        (self.wake)();
                    }
                    done += w.frames;
                    let held = sink.delay();
                    let written = *played + done as u64;
                    self.show_position(written.saturating_sub(held));
                    if w.frames == 0 && !w.underrun {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                Err(error) => {
                    return Err(Stop::Lost {
                        frame: *played + done as u64,
                        error,
                    });
                }
            }
        }
        *played += total as u64;
        Ok(true)
    }
}
