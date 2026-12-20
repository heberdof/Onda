//! The player: the Fila and GStreamer's `playbin` together, in the shared mode (the sound goes to the
//! system's mix). The place the sound goes to is a parameter, so a test hands it a sink that keeps the
//! samples and no real device is ever opened.
//!
//! The Fila does not live in the pipeline: a later exclusive mode can take a track from it instead of
//! this pipeline. A video is one more kind of track in it: its sound goes where the music's does, and
//! its picture to the video sink, which is a parameter too.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::{
    config,
    track::{Queue, Track},
};

pub use crate::track::Repeat;

mod exclusive;

pub use exclusive::{Button, Choice, Notice, OnRefusal, Question, StepRefused};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State(State),
    /// The current track changed (also at the end of the Fila, when it goes back to the first).
    Current(Option<usize>),
    /// The list or what it says about a track changed.
    Queue,
    /// A track did not play: its index and the reason. The Fila goes on.
    Failed(usize, String),
    /// The last track ended.
    Ended,
    /// The position changed by a seek, in nanoseconds.
    Seeked(u64),
    Volume(f64),
    /// The device's own volume changed (the slider, a step from the system, or the device itself).
    DeviceVolume,
    /// The exclusive mode changed: the button, the Sinal, or whether the volume applies.
    Mode,
    /// The sound is about to go out at the device's own volume: the person must confirm first.
    NeedsConfirmation,
    /// The exclusive mode says something to the person.
    Notice(Notice),
    /// The repeat or the shuffle changed.
    Playback,
    /// The first track the device does not take has its turn: the person is asked, once for the Fila,
    /// what to do with them ([`Player::question`], [`Player::answer_refused`]).
    NeedsAnswer,
}

/// What the streaming thread and the main thread share.
#[derive(Default)]
struct Shared {
    queue: Queue,
    /// Tracks whose address was handed to the pipeline for the joint with no gap, not yet heard.
    pending: VecDeque<usize>,
    /// Whether the pipeline was built to play a picture. A track's own `video` field is a guess from its
    /// name until the file is read, and the reading changes it while the track plays: what the pipeline
    /// has in it is what this says, and the joint and the window go by it.
    built_video: bool,
    /// The track playing in the shared mode is one the device does not take, sent there by the
    /// person's answer: no joint with the next track, which goes back to the device.
    no_joint: bool,
}

struct Inner {
    playbin: gst::Element,
    /// Where the picture of a video goes, and the sink that takes the place of it for music: a
    /// picture's sink that is left in the pipeline while only sound plays answers the position and
    /// length queries badly, so it is in the pipeline only for a video.
    video_sink: RefCell<gst::Element>,
    idle_video_sink: gst::Element,
    shared: Arc<Mutex<Shared>>,
    state: Cell<State>,
    listeners: RefCell<Vec<Box<dyn Fn(&Event)>>>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    exclusive: exclusive::Exclusive,
}

impl Drop for Inner {
    /// GStreamer wants a pipeline in the Null state before its last reference goes; the device of the
    /// exclusive mode is closed and the card let go of.
    fn drop(&mut self) {
        self.shut_exclusive();
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

#[derive(Clone)]
pub struct Player(Rc<Inner>);

/// What the pipeline plays: music has no picture, so no video chain is built for it (and the joint with
/// no gap between two tracks of music is the one it always was); a video's track asks for one.
const MUSIC_FLAGS: &str = "audio+soft-volume";
const VIDEO_FLAGS: &str = "audio+video+soft-volume";

/// Past this much of a track, "previous" starts it again instead of going back.
const RESTART_AFTER_NS: u64 = 3_000_000_000;

impl Player {
    /// `audio_sink` is where the sound goes. It must be given: Onda never lets GStreamer choose one
    /// (the one that does opens the real device). The picture of a video goes nowhere until a video
    /// sink is given (`set_video_sink`).
    pub fn new(audio_sink: gst::Element) -> Result<Self, glib::BoolError> {
        let video_sink = gst::ElementFactory::make("fakesink")
            .property("sync", true)
            .build()?;
        Self::with_sinks(audio_sink, video_sink)
    }

    pub fn with_sinks(audio_sink: gst::Element, video_sink: gst::Element) -> Result<Self, glib::BoolError> {
        gst::init().map_err(|error| glib::bool_error!("{error}"))?;
        let playbin = gst::ElementFactory::make("playbin")
            .property("audio-sink", &audio_sink)
            .build()?;
        // the volume is the program's own, in software; a picture is asked for only by a video's track
        playbin.set_property_from_str("flags", MUSIC_FLAGS);
        let shared = Arc::new(Mutex::new(Shared::default()));
        // the joint with no gap: the next track's address is given while the last seconds of this one play
        let for_joint = shared.clone();
        playbin.connect("about-to-finish", false, move |args| {
            let playbin = args[0].get::<gst::Element>().ok()?;
            let mut shared = for_joint.lock().ok()?;
            let base = shared.pending.back().copied().or(shared.queue.current)?;
            let next = shared.queue.after_end(base)?;
            // a joint with no gap is for music: a pipeline with a picture in it (or about to have one)
            // ends and the next track starts from its end of stream
            if shared.no_joint || shared.built_video || shared.queue.tracks[next].video {
                return None;
            }
            let uri = shared.queue.tracks[next].uri();
            shared.pending.push_back(next);
            drop(shared);
            playbin.set_property("uri", uri);
            None
        });
        let idle_video_sink = gst::ElementFactory::make("fakesink").build()?;
        playbin.set_property("video-sink", &idle_video_sink);
        let (exclusive, watched) = exclusive::Exclusive::new();
        let player = Self(Rc::new(Inner {
            playbin,
            video_sink: RefCell::new(video_sink),
            idle_video_sink,
            shared,
            state: Cell::new(State::Stopped),
            listeners: RefCell::default(),
            watch: RefCell::default(),
            exclusive,
        }));
        exclusive::watch(&player.0, watched);
        exclusive::keep_time(&player.0);
        let weak = Rc::downgrade(&player.0);
        let watch = player
            .0
            .playbin
            .bus()
            .ok_or_else(|| glib::bool_error!("the pipeline has no bus"))?
            .add_watch_local(move |_, message| {
                if let Some(inner) = weak.upgrade() {
                    Player(inner).handle(message);
                }
                glib::ControlFlow::Continue
            })?;
        *player.0.watch.borrow_mut() = Some(watch);
        Ok(player)
    }

    /// The pipeline, to look inside it (which decoders were plugged, which caps reached a sink).
    pub fn playbin(&self) -> gst::Element {
        self.0.playbin.clone()
    }

    /// Where the picture of a video goes: the sink of the window, or a test's. Given while nothing plays.
    pub fn set_video_sink(&self, sink: &gst::Element) {
        let _ = self.0.playbin.set_state(gst::State::Null);
        *self.0.video_sink.borrow_mut() = sink.clone();
    }

    /// Calls `listener` at each change, on the main loop.
    pub fn connect(&self, listener: impl Fn(&Event) + 'static) {
        self.0.listeners.borrow_mut().push(Box::new(listener));
    }

    fn emit(&self, event: Event) {
        for listener in self.0.listeners.borrow().iter() {
            listener(&event);
        }
    }

    fn set_state(&self, state: State) {
        if self.0.state.replace(state) != state {
            self.emit(Event::State(state));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.0
            .shared
            .lock()
            .expect("the Fila's lock is never held across a panic")
    }

    pub fn state(&self) -> State {
        self.0.state.get()
    }

    /// A copy of the Fila as it is now.
    pub fn tracks(&self) -> Vec<Track> {
        self.lock().queue.tracks.clone()
    }

    pub fn current(&self) -> Option<usize> {
        self.lock().queue.current
    }

    pub fn current_track(&self) -> Option<Track> {
        self.lock().queue.current_track().cloned()
    }

    pub fn len(&self) -> usize {
        self.lock().queue.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn can_go_next(&self) -> bool {
        let shared = self.lock();
        shared
            .queue
            .current
            .and_then(|at| shared.queue.following(at))
            .is_some()
    }

    pub fn can_go_previous(&self) -> bool {
        !self.is_empty()
    }

    /// Adds tracks to the end, and says where the first went.
    pub fn append(&self, tracks: Vec<Track>) -> Option<usize> {
        let mut first = None;
        {
            let mut shared = self.lock();
            for track in tracks {
                let at = shared.queue.push(track);
                first.get_or_insert(at);
            }
            if shared.queue.current.is_none() {
                shared.queue.current = shared.queue.first_in_order();
            }
        }
        self.mark_refused();
        self.emit(Event::Queue);
        first
    }

    /// Whether the pipeline that plays now was built with a picture (what the window shows follows
    /// this, not the track's `video` field, which the reading of the file changes while it plays).
    pub fn pipeline_has_picture(&self) -> bool {
        self.lock().built_video
    }

    /// Keeps the kind of failure on track `id`, if it is still in the Fila, and tells the Fila to draw.
    /// Nothing else changes: unlike `update`, it never answers a track waiting to be read, never starts
    /// a track again, and never touches the current track or the state.
    pub fn set_failure(&self, id: u64, kind: crate::failure::Failure) {
        let mut shared = self.lock();
        let Some(at) = shared.queue.position_of(id) else {
            return;
        };
        shared.queue.tracks[at].failure = Some(kind);
        drop(shared);
        self.emit(Event::Queue);
    }

    /// Changes track `id` (what its tags said, or why it does not play), if it is still in the Fila.
    /// When the track is the one playing and the file turns out to be of the other kind than its name
    /// said, it starts again, once, built for what it is: a video gets its picture, a file with only
    /// sound loses the picture chain. The little that was played of it is played again.
    pub fn update(&self, id: u64, change: impl FnOnce(&mut Track)) {
        let (current_changed, rebuild, answered) = {
            let mut shared = self.lock();
            let Some(at) = shared.queue.position_of(id) else {
                return;
            };
            change(&mut shared.queue.tracks[at]);
            let track = &shared.queue.tracks[at];
            let wrong = track.problem.is_none() && track.video != shared.built_video;
            let answered = track.read && self.reading_id() == Some(id);
            (
                shared.queue.current == Some(at),
                !answered
                    && wrong
                    && shared.queue.current == Some(at)
                    && self.0.state.get() != State::Stopped,
                answered.then_some(at),
            )
        };
        // read now: compared with what the device took, if it took anything yet
        self.mark_refused();
        if let Some(at) = answered {
            return self.reading_answered(at);
        }
        if rebuild && let Some(at) = self.current() {
            let paused = self.0.state.get() == State::Paused;
            self.play_index(at);
            if paused {
                self.pause();
            }
        }
        self.emit(Event::Queue);
        if current_changed {
            self.emit(Event::Current(self.current()));
        }
    }

    pub fn clear(&self) {
        self.stop();
        self.forget_answer();
        {
            let mut shared = self.lock();
            shared.queue.reset();
            shared.pending.clear();
        }
        self.emit(Event::Queue);
        self.emit(Event::Current(None));
    }

    /// Starts track `index` from its beginning.
    pub fn play_index(&self, index: usize) {
        self.play_index_from(index, None);
    }

    /// Starts track `index`; in the exclusive mode from `place` (nanoseconds) when there is one,
    /// whichever way the device is opened (at once, or after the card is asked for).
    pub(super) fn play_index_from(&self, index: usize, place: Option<u64>) {
        let (uri, video, read) = {
            let shared = self.lock();
            let Some(track) = shared.queue.tracks.get(index) else {
                return;
            };
            (track.uri(), track.video, track.read)
        };
        self.stop_waiting_for_reading();
        self.forget_held_position();
        self.set_start_place(index, place);
        self.stop_asking();
        // with the exclusive mode on, a track whose file has not been read does not start: its kind is a
        // guess from its name, and a wrong guess would sound where the person did not want it
        if self.exclusive_wanted() && !read {
            return self.wait_for_reading(index);
        }
        // music while the exclusive mode is on goes to the device; a video always plays in the shared
        // mode, so the device is given back first
        let mut diverted = false;
        if !video && self.exclusive_wanted() {
            if !self.refused_by_device(index) {
                return self.play_exclusive(index);
            }
            // a track the device does not take: what the person answered for this Fila decides
            match self.refusal_answer() {
                None => return self.ask_refused(index),
                Some(OnRefusal::Skip) => return self.skip_refused(index),
                Some(OnRefusal::Shared) => diverted = true,
            }
        }
        self.give_back();
        self.set_diverted(diverted);
        {
            let mut shared = self.lock();
            shared.pending.clear();
            shared.queue.current = Some(index);
            shared.built_video = video;
            shared.no_joint = diverted;
        }
        let _ = self.0.playbin.set_state(gst::State::Null);
        self.0
            .playbin
            .set_property_from_str("flags", if video { VIDEO_FLAGS } else { MUSIC_FLAGS });
        if video {
            self.0
                .playbin
                .set_property("video-sink", &*self.0.video_sink.borrow());
        } else {
            self.0.playbin.set_property("video-sink", &self.0.idle_video_sink);
        }
        self.0.playbin.set_property("uri", uri);
        self.emit(Event::Current(Some(index)));
        match self.0.playbin.set_state(gst::State::Playing) {
            Ok(_) => self.set_state(State::Playing),
            Err(_) => {
                // the reason arrives on the bus, and the Fila goes on from there
                self.set_state(State::Playing);
            }
        }
    }

    /// Plays, or goes on after a pause; from the current track, or the first.
    pub fn play(&self) {
        match self.0.state.get() {
            State::Playing => {}
            State::Paused if self.on_device_mode() => {
                self.exclusive_resume();
            }
            State::Paused => {
                let _ = self.0.playbin.set_state(gst::State::Playing);
                self.set_state(State::Playing);
            }
            State::Stopped => {
                let start = {
                    let shared = self.lock();
                    shared
                        .queue
                        .current
                        .filter(|&at| shared.queue.tracks[at].problem.is_none())
                        .or_else(|| shared.queue.first_in_order())
                };
                if let Some(at) = start {
                    self.play_index(at);
                }
            }
        }
    }

    pub fn pause(&self) {
        if self.waiting_for_reading() {
            // nothing sounds yet: the track does not start, and playing asks for it again
            self.stop_waiting_for_reading();
            self.set_state(State::Stopped);
            self.emit(Event::Mode);
        } else if self.0.state.get() == State::Playing {
            // music while the exclusive mode is on is not in the shared pipeline: it stays as it is
            if self.on_device_mode() {
                self.exclusive_pause();
            } else {
                let _ = self.0.playbin.set_state(gst::State::Paused);
            }
            self.set_state(State::Paused);
        }
    }

    pub fn toggle(&self) {
        match self.0.state.get() {
            State::Playing => self.pause(),
            _ => self.play(),
        }
    }

    pub fn stop(&self) {
        self.set_diverted(false);
        self.stop_asking();
        self.forget_held_position();
        self.stop_waiting_for_reading();
        self.give_back();
        let _ = self.0.playbin.set_state(gst::State::Null);
        self.lock().pending.clear();
        self.set_state(State::Stopped);
    }

    pub fn next(&self) {
        let next = {
            let shared = self.lock();
            let from = shared.pending.back().copied().or(shared.queue.current);
            from.and_then(|at| shared.queue.following(at))
        };
        match next {
            Some(at) => self.play_index(at),
            None => self.end_of_queue(),
        }
    }

    pub fn previous(&self) {
        let (previous, current) = {
            let shared = self.lock();
            let current = shared.queue.current;
            (current.and_then(|at| shared.queue.before(at)), current)
        };
        let late = self.position().is_some_and(|at| at > RESTART_AFTER_NS);
        match (previous, current) {
            (Some(at), _) if !late => self.play_index(at),
            (_, Some(at)) => self.play_index(at),
            _ => {}
        }
    }

    /// Moves to `nanoseconds` in the current track.
    pub fn seek(&self, nanoseconds: u64) {
        if self.0.state.get() == State::Stopped {
            return;
        }
        // music while the exclusive mode is on is on the device, not in the shared pipeline
        if !self.volume_applies() {
            return self.exclusive_seek(nanoseconds);
        }
        let to = gst::ClockTime::from_nseconds(nanoseconds);
        if self
            .0
            .playbin
            .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, to)
            .is_ok()
        {
            self.emit(Event::Seeked(nanoseconds));
        }
    }

    /// Where the current track is, in nanoseconds; none when nothing plays.
    pub fn position(&self) -> Option<u64> {
        if self.0.state.get() == State::Stopped {
            return None;
        }
        if self.device_is_open() {
            return self.exclusive_position();
        }
        if let Some(held) = self.held_position() {
            return Some(held);
        }
        self.0
            .playbin
            .query_position::<gst::ClockTime>()
            .map(|time| time.nseconds())
    }

    /// The length of what plays, as the pipeline knows it now.
    pub fn duration(&self) -> Option<u64> {
        if self.0.state.get() == State::Stopped {
            return None;
        }
        if self.device_is_open() || self.held_position().is_some() {
            return self.current_track().and_then(|track| track.duration);
        }
        self.0
            .playbin
            .query_duration::<gst::ClockTime>()
            .map(|time| time.nseconds())
    }

    /// What happens when a track or the Fila ends.
    pub fn repeat(&self) -> Repeat {
        self.lock().queue.repeat
    }

    pub fn shuffle(&self) -> bool {
        self.lock().queue.shuffled()
    }

    pub fn set_repeat(&self, repeat: Repeat) {
        if std::mem::replace(&mut self.lock().queue.repeat, repeat) == repeat {
            return;
        }
        self.playback_changed();
    }

    /// Off, the Fila, the track, off...: what a click on the button does.
    pub fn cycle_repeat(&self) -> Repeat {
        let next = self.repeat().cycled();
        self.set_repeat(next);
        next
    }

    /// Plays the Fila in a drawn order (each track once, the Fila itself unchanged), or goes on in its
    /// own order from the track playing.
    pub fn set_shuffle(&self, on: bool) {
        {
            let mut shared = self.lock();
            if shared.queue.shuffled() == on {
                return;
            }
            shared.queue.set_shuffle(on);
        }
        self.playback_changed();
    }

    pub fn toggle_shuffle(&self) -> bool {
        let on = !self.shuffle();
        self.set_shuffle(on);
        on
    }

    /// Writes what the person chose (when the program knows where), tells whoever listens, and hands
    /// the exclusive player the Fila again in the new order.
    fn playback_changed(&self) {
        if let Some(home) = self.playback_home() {
            let _ = config::save_playback(&home, self.repeat(), self.shuffle());
        }
        // a joint already handed to the pipeline plays as it was: the new order holds from the track after it
        self.reorder_exclusive();
        self.emit(Event::Playback);
    }

    /// Moves 10 seconds back or forward in the current track, never past its start or its end.
    pub fn skip(&self, seconds: i64) {
        let Some(now) = self.position() else {
            return;
        };
        let to = now.saturating_add_signed(seconds * 1_000_000_000);
        let to = self.duration().map_or(to, |end| to.min(end));
        self.seek(to);
    }

    /// The program's own volume, from 0 to 1.
    pub fn volume(&self) -> f64 {
        self.0.playbin.property::<f64>("volume")
    }

    pub fn set_volume(&self, volume: f64) {
        let volume = volume.clamp(0.0, 1.0);
        self.0.playbin.set_property("volume", volume);
        self.emit(Event::Volume(volume));
    }

    fn end_of_queue(&self) {
        self.set_diverted(false);
        self.stop_waiting_for_reading();
        self.give_back();
        let _ = self.0.playbin.set_state(gst::State::Null);
        let first = {
            let mut shared = self.lock();
            shared.pending.clear();
            shared.queue.current = shared.queue.first_in_order();
            shared.queue.current
        };
        self.set_state(State::Stopped);
        self.emit(Event::Current(first));
        self.emit(Event::Ended);
    }

    fn handle(&self, message: &gst::Message) {
        use gst::MessageView as V;
        match message.view() {
            V::Eos(_) => {
                // a track that no joint led to: the next one starts now, if there is one
                let next = {
                    let shared = self.lock();
                    shared
                        .queue
                        .current
                        .filter(|_| shared.pending.is_empty())
                        .and_then(|at| shared.queue.after_end(at))
                };
                match next {
                    Some(at) => self.play_index(at),
                    None => self.end_of_queue(),
                }
            }
            V::StreamStart(_) => {
                let reached = {
                    let mut shared = self.lock();
                    let reached = shared.pending.pop_front();
                    if reached.is_some() {
                        shared.queue.current = reached;
                    }
                    reached
                };
                if let Some(at) = reached {
                    self.emit(Event::Current(Some(at)));
                }
            }
            V::Error(error) => {
                let reason = error.error().to_string();
                let (failed, next) = {
                    let mut shared = self.lock();
                    // a track whose address was given for the joint is the one that failed, when there is one
                    let failed = shared.pending.pop_front().or(shared.queue.current);
                    shared.pending.clear();
                    if let Some(at) = failed {
                        shared.queue.tracks[at].problem = Some(reason.clone());
                    }
                    let next = failed.and_then(|at| shared.queue.following(at));
                    (failed, next)
                };
                if let Some(at) = failed {
                    self.emit(Event::Queue);
                    self.emit(Event::Failed(at, reason));
                }
                match (next, self.0.state.get()) {
                    (_, State::Stopped) => {}
                    (Some(at), _) => self.play_index(at),
                    (None, _) => self.end_of_queue(),
                }
            }
            _ => {}
        }
    }
}
