//! The player: the Fila and GStreamer's `playbin` together, in the shared mode (the sound goes to the
//! system's mix). The place the sound goes to is a parameter, so a test hands it a sink that keeps the
//! samples and no real device is ever opened.
//!
//! The Fila does not live in the pipeline: a later exclusive mode can take a track from it instead of
//! this pipeline. A video is one more kind of track in it: its sound goes where the music's does, and
//! its picture to the video sink, which is a parameter too.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::{
    config,
    library::KeptFila,
    track::{NOTHING, Queue, Track, nanos_of},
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
    /// A song that starts later than the start of its file is moved there before it sounds.
    starting: Option<Start>,
    /// Where in the track it starts, while it is being moved there.
    start_place: u64,
    /// Whether that place was asked for before the file was read, and may be past its end.
    place_unsure: bool,
    /// Where the last seek of the shared pipeline asked to go: the place of the track until the pipeline
    /// answers for itself again (it cannot, for a moment after a flushing seek).
    asked: Option<u64>,
    /// Songs of a cue sheet the sound handed to the device has gone on into, not yet heard: the Fila
    /// moves to each when the position passes the end of the one before it (`follow_joined`).
    joined: VecDeque<usize>,
    /// How far in its file the sound of a song of a cue sheet has got on its way to the device, or was
    /// asked to go by a seek, in nanoseconds: where the file ends, when the stream does (`file_ended`).
    reached: Option<u64>,
    /// The sound on its way to the device is of a track the pipeline went on to by itself (`pending`):
    /// always a whole file, whatever song the Fila still shows.
    whole: bool,
}

/// The steps of starting a song that is a stretch of a file, in the shared mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// The pipeline is prerolling; when it is ready it is moved to the start of the song.
    Preroll,
    /// The move was made; when the pipeline is ready again the sound goes.
    Seeking,
}

struct Inner {
    playbin: gst::Element,
    /// Where the picture of a video goes, and the sink that takes the place of it for music: a
    /// picture's sink that is left in the pipeline while only sound plays answers the position and
    /// length queries badly, so it is in the pipeline only for a video.
    video_sink: RefCell<gst::Element>,
    idle_video_sink: gst::Element,
    shared: Arc<Mutex<Shared>>,
    /// The address given to the pipeline last, the only one it may open.
    asked: Arc<Mutex<String>>,
    opening: onda_exclusivo::Opening,
    state: Cell<State>,
    commands: Cell<Commands>,
    /// How many times tracks came to the Fila or left it.
    changes: Cell<u64>,
    listeners: RefCell<Vec<Box<dyn Fn(&Event)>>>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    exclusive: exclusive::Exclusive,
    /// The wait for the end of a song of a cue sheet to be heard, once its last sound was handed to the
    /// device (see `follow_joined`).
    joint: RefCell<Option<glib::JoinHandle<()>>>,
}

impl Drop for Inner {
    /// GStreamer wants a pipeline in the Null state before its last reference goes; the device of the
    /// exclusive mode is closed and the card let go of.
    fn drop(&mut self) {
        self.shut_exclusive();
        let _ = self.playbin.set_state(gst::State::Null);
    }
}

/// How many times the person chose what plays and emptied the Fila: what was asked for before one of them does not
/// undo it when it comes late (see `Opener::open`).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Commands {
    pub chosen: u64,
    pub cleared: u64,
}

/// The Fila there was before another took its place.
pub struct Before {
    pub tracks: Vec<Track>,
    current: Option<usize>,
    position: u64,
    state: State,
}

#[derive(Clone)]
pub struct Player(Rc<Inner>);

/// What the pipeline plays: music has no picture, so no video chain is built for it (and the joint with
/// no gap between two tracks of music is the one it always was); a video's track asks for one.
const MUSIC_FLAGS: &str = "audio+soft-volume";
const VIDEO_FLAGS: &str = "audio+video+soft-volume";

/// Past this much of a track, "previous" starts it again instead of going back.
const RESTART_AFTER_NS: u64 = 3_000_000_000;

/// What the pipeline's bus carries when the sound handed to the device goes on into the next song.
const JOINED: &str = "onda-joined";

/// The sound of a song of a cue sheet goes to the device in pieces of at most one part in this many of a
/// second.
const PIECES: u32 = 50;

/// `keep` frames of a buffer of raw sound, after the first `skip`, with the time they are at.
fn piece_of(buffer: gst::Buffer, format: &gstreamer_audio::AudioInfo, skip: u64, keep: u64) -> gst::Buffer {
    let time_of =
        |frames: u64| gst::ClockTime::from_nseconds(frames * 1_000_000_000 / u64::from(format.rate()));
    let pts = buffer.pts().map(|pts| pts + time_of(skip));
    let mut piece =
        gstreamer_audio::audio_buffer_truncate(buffer, format.bpf(), skip as usize, Some(keep as usize));
    let changed = piece.make_mut();
    changed.set_pts(pts);
    changed.set_duration(time_of(keep));
    if skip > 0 {
        // the sound goes on from the piece before
        changed.unset_flags(gst::BufferFlags::DISCONT | gst::BufferFlags::RESYNC);
    }
    piece
}

/// The sound on its way to the device: a song of a cue sheet is a stretch of a file that the pipeline
/// plays on and on, and where the stretch ends is decided here, on the last pad before the device, when
/// its last sound passes. What comes next is asked for at that moment. When it is the next stretch of
/// the same file the sound goes on untouched; when it is anything else the sound is cut at the song's
/// last frame and the stream ends there, as at the end of a file. The main loop has no part in it.
///
/// A stop given to a seek would not do: it acts where the file is read, a second or more ahead of the
/// device, it cannot be moved while the sound plays, and its rounding lets a frame out.
///
/// A long piece of sound (a FLAC's is about a tenth of a second, and can be far longer) goes on in short
/// ones, so that the question is asked close to the end of the song.
///
/// shortcut: what comes next is asked for once, when the short piece that holds the end of the song
/// arrives, so a change of repeat or shuffle after that (`PIECES` before the end, plus what the device
/// keeps ahead) holds from the next song on; taking back what the device was handed needs a flush.
fn on_the_way_to_the_device(
    shared: &Mutex<Shared>,
    bus: &gst::Bus,
    pad: &gst::Pad,
    info: &mut gst::PadProbeInfo,
) -> gst::PadProbeReturn {
    use gst::PadProbeReturn as R;
    let buffer = match &info.data {
        Some(gst::PadProbeData::Buffer(buffer)) => buffer,
        Some(gst::PadProbeData::Event(event)) => {
            if let Ok(mut shared) = shared.lock() {
                match event.type_() {
                    // a seek: what was handed over and not heard is thrown away
                    gst::EventType::FlushStop => shared.joined.clear(),
                    gst::EventType::StreamStart if !shared.pending.is_empty() => shared.whole = true,
                    _ => {}
                }
            }
            return R::Ok;
        }
        _ => return R::Ok,
    };
    let Ok(mut shared) = shared.lock() else {
        return R::Ok;
    };
    if shared.whole {
        return R::Ok;
    }
    let Some(mut at) = shared.joined.back().copied().or(shared.queue.current) else {
        return R::Ok;
    };
    let Some(mut span) = shared.queue.tracks.get(at).and_then(|track| track.cue) else {
        return R::Ok;
    };
    // the first buffer of a pipeline that is still to be moved to the song's start is not the song's
    if shared.starting == Some(Start::Preroll) {
        return R::Ok;
    }
    let format = pad
        .current_caps()
        .and_then(|caps| gstreamer_audio::AudioInfo::from_caps(&caps).ok())
        .filter(|format| format.bpf() > 0);
    let place = pad
        .sticky_event::<gst::event::Segment>(0)
        .and_then(|event| event.segment().downcast_ref::<gst::ClockTime>().cloned())
        .zip(buffer.pts())
        .and_then(|(segment, pts)| Some((pts + segment.time()?).saturating_sub(segment.start()?)));
    let Some(place) = place else {
        return R::Ok;
    };
    // sound the device takes still encoded has no frames to cut at: its place is told in nanoseconds,
    // and the song ends with the packet its end falls in
    let rate = format.as_ref().map_or(1_000_000_000, |format| format.rate());
    let first = (u128::from(place.nseconds()) * u128::from(rate) + 500_000_000) / 1_000_000_000;
    let first = first as u64;
    let frames = format
        .as_ref()
        .map_or(0, |format| buffer.size() as u64 / u64::from(format.bpf()));
    let most = u64::from((rate / PIECES).max(1));
    if let Some(format) = format.as_ref().filter(|_| frames > most) {
        drop(shared);
        let Some(gst::PadProbeData::Buffer(buffer)) = info.data.take() else {
            unreachable!("it was a buffer above");
        };
        // each piece comes through here again, by itself
        info.flow_res = (0..frames)
            .step_by(most as usize)
            .try_fold(gst::FlowSuccess::Ok, |_, skip| {
                pad.chain(piece_of(buffer.clone(), format, skip, most.min(frames - skip)))
            });
        return R::Handled;
    }
    let frame_of = |units| onda_exclusivo::Span::frame_of(units, rate);
    // a seek to the start of the song may give a frame of the one before it
    let start = if shared.joined.is_empty() {
        frame_of(span.from)
    } else {
        0
    };
    let mut end = None;
    let mut joined = false;
    while let Some(to) = span.to.map(frame_of).filter(|&to| first + frames.max(1) > to) {
        let queue = &shared.queue;
        let next = queue
            .after_end(at)
            .filter(|&next| next != at && queue.tracks[at].continues_into(&queue.tracks[next]));
        let Some((next, stretch)) = next.and_then(|next| Some((next, queue.tracks[next].cue?))) else {
            end = Some(to);
            break;
        };
        shared.joined.push_back(next);
        (at, span, joined) = (next, stretch, true);
    }
    if first + frames.max(1) > start {
        let so_far = match (end, &format) {
            (Some(_), _) => span.to.map(nanos_of),
            (None, Some(_)) => Some((u128::from(first + frames) * 1_000_000_000 / u128::from(rate)) as u64),
            (None, None) => Some(first + buffer.duration().map_or(0, |time| time.nseconds())),
        };
        shared.reached = shared.reached.max(so_far);
    }
    drop(shared);
    if joined {
        let _ = bus.post(gst::message::Application::new(gst::Structure::new_empty(JOINED)));
    }
    let skip = start.saturating_sub(first).min(frames);
    if end.is_none() && skip == 0 {
        return R::Ok;
    }
    let Some(gst::PadProbeData::Buffer(buffer)) = info.data.take() else {
        unreachable!("it was a buffer above");
    };
    let (from, to) = (skip, end.map_or(frames, |end| end.saturating_sub(first)));
    info.flow_res = match &format {
        Some(format) if to > from => pad.chain(piece_of(buffer, format, from, to - from)),
        _ => Ok(gst::FlowSuccess::Ok),
    };
    if end.is_some() && info.flow_res.is_ok() {
        // the end is said here, at once: asked again with the next piece, what comes next could be
        // something else by then, and the elements before the device may have said their own end already
        pad.send_event(gst::event::Eos::new());
        info.flow_res = Err(gst::FlowError::Eos);
    }
    R::Handled
}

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
        onda_exclusivo::init().map_err(|error| glib::bool_error!("{error}"))?;
        let playbin = gst::ElementFactory::make("playbin")
            .property("audio-sink", &audio_sink)
            .build()?;
        // the volume is the program's own, in software; a picture is asked for only by a video's track
        playbin.set_property_from_str("flags", MUSIC_FLAGS);
        onda_exclusivo::hold_early_sound(&playbin);
        let shared = Arc::new(Mutex::new(Shared::default()));
        // the joint with no gap: the next track's address is given while the last seconds of this one play
        let asked = Arc::new(Mutex::new(String::new()));
        let opening = onda_exclusivo::open_only(&playbin, asked.clone());
        let for_joint = shared.clone();
        let asked_next = asked.clone();
        playbin.connect("about-to-finish", false, move |args| {
            let playbin = args[0].get::<gst::Element>().ok()?;
            let mut shared = for_joint.lock().ok()?;
            let base = shared.pending.back().or(shared.joined.back()).copied();
            let base = base.or(shared.queue.current)?;
            let next = shared.queue.after_end(base)?;
            // a joint with no gap is for music: a pipeline with a picture in it (or about to have one)
            // ends and the next track starts from its end of stream
            // a song of a cue sheet with a start or an end inside its file starts from the end of stream;
            // and so does what follows a song that ends before its file does: its sound is cut on its way
            // to the device, and by then the rest of the file may have been read and this asked already
            let cut = |at: usize| shared.queue.tracks[at].end_nanos().is_some();
            let later = cut(base) || cut(next) || shared.queue.tracks[next].start_nanos() > 0;
            // (a short file may be read to its end before the move to the song's start)
            if shared.starting.is_some()
                || shared.no_joint
                || shared.built_video
                || shared.queue.tracks[next].video
                || later
            {
                return None;
            }
            let uri = shared.queue.tracks[next].uri();
            shared.pending.push_back(next);
            drop(shared);
            asked_next.lock().ok()?.clone_from(&uri);
            playbin.set_property("uri", uri);
            None
        });
        let bus = playbin
            .bus()
            .ok_or_else(|| glib::bool_error!("the pipeline has no bus"))?;
        let for_songs = shared.clone();
        audio_sink
            .static_pad("sink")
            .ok_or_else(|| glib::bool_error!("the audio sink has no pad"))?
            .add_probe(
                gst::PadProbeType::BUFFER
                    | gst::PadProbeType::EVENT_DOWNSTREAM
                    | gst::PadProbeType::EVENT_FLUSH,
                move |pad, info| on_the_way_to_the_device(&for_songs, &bus, pad, info),
            );
        let idle_video_sink = gst::ElementFactory::make("fakesink").build()?;
        playbin.set_property("video-sink", &idle_video_sink);
        let (exclusive, watched) = exclusive::Exclusive::new();
        let player = Self(Rc::new(Inner {
            playbin,
            video_sink: RefCell::new(video_sink),
            idle_video_sink,
            shared,
            asked,
            opening,
            state: Cell::new(State::Stopped),
            commands: Cell::default(),
            changes: Cell::default(),
            listeners: RefCell::default(),
            watch: RefCell::default(),
            exclusive,
            joint: RefCell::default(),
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
        self.follow_joined();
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

    /// Whether what plays has where to go: the device is open, or the sound goes through the shared mode. It is not
    /// so while the device of the exclusive mode is asked for, with the state already [`State::Playing`].
    pub fn has_its_output(&self) -> bool {
        self.state() == State::Playing
            && (self.signal() != crate::signal::Signal::Off
                || self.0.playbin.current_state() != gst::State::Null)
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

    /// Whether the Fila goes on without the tracks the device does not take.
    fn skips_refused(&self) -> bool {
        self.exclusive_wanted() && self.refusal_answer() == Some(OnRefusal::Skip)
    }

    /// The current track and the one that plays after it: past the refused ones, when the answer is to skip them.
    pub(crate) fn current_and_following(&self) -> Vec<Track> {
        let skips = self.skips_refused();
        let queue = &self.lock().queue;
        let after = queue.current.and_then(|at| match skips {
            true => queue.following_that(at, Track::is_taken),
            false => queue.following(at),
        });
        let both = queue.current.into_iter().chain(after);
        both.map(|at| queue.tracks[at].clone()).collect()
    }

    pub fn can_go_previous(&self) -> bool {
        !self.is_empty()
    }

    /// Adds tracks to the end, and says where the first went.
    pub fn append(&self, tracks: Vec<Track>) -> Option<usize> {
        let mut first = None;
        let on_device = self.taken_by_the_device();
        {
            let mut shared = self.lock();
            // the one that sounds, or the one after it when that was handed on already
            let handed = shared.pending.back().or(shared.joined.back()).copied();
            let chosen = on_device.or(handed).or(shared.queue.current);
            for track in tracks {
                let at = shared.queue.push_after(track, chosen);
                first.get_or_insert(at);
            }
            if shared.queue.current.is_none() {
                shared.queue.current = shared.queue.first_in_order();
            }
        }
        self.0.changes.set(self.0.changes.get() + 1);
        self.mark_refused();
        self.follow_what_is_known();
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
        self.set_failures([(id, kind)]);
    }

    /// `set_failure` for each of `kinds`, and the Fila is told to draw once, at the end.
    pub fn set_failures(&self, kinds: impl IntoIterator<Item = (u64, crate::failure::Failure)>) {
        let mut changed = false;
        for (id, kind) in kinds {
            let mut shared = self.lock();
            if let Some(at) = shared.queue.position_of(id) {
                shared.queue.tracks[at].failure = Some(kind);
                changed = true;
            }
        }
        if changed {
            self.emit(Event::Queue);
        }
    }

    /// Changes track `id` (what its tags said, or why it does not play), if it is still in the Fila.
    /// When the track is the one playing and the file turns out to be of the other kind than its name
    /// said, it starts again, once, built for what it is: a video gets its picture, a file with only
    /// sound loses the picture chain. The little that was played of it is played again.
    pub fn update(&self, id: u64, change: impl FnOnce(&mut Track)) {
        self.update_all([(id, change)]);
    }

    /// `update` for each of `changes`, and the Fila is told to draw once, at the end.
    pub fn update_all(&self, changes: impl IntoIterator<Item = (u64, impl FnOnce(&mut Track))>) {
        let changed: Vec<bool> = changes
            .into_iter()
            .filter_map(|(id, change)| self.change(id, change))
            .collect();
        if !changed.is_empty() {
            // read now: compared with what the device took, if it took anything yet
            self.mark_refused();
            self.follow_what_is_known();
            self.emit(Event::Queue);
        }
        if changed.contains(&true) {
            self.emit(Event::Current(self.current()));
        }
    }

    /// Makes one change. Whether it was to the current track; none when there is nothing left to tell.
    fn change(&self, id: u64, change: impl FnOnce(&mut Track)) -> Option<bool> {
        let (current_changed, rebuild, answered) = {
            let mut shared = self.lock();
            let at = shared.queue.position_of(id)?;
            change(&mut shared.queue.tracks[at]);
            let track = &shared.queue.tracks[at];
            let wrong = track.problem.is_none() && track.video != shared.built_video;
            let answered = track.read && self.reading_id() == Some(id);
            (
                shared.queue.current == Some(at),
                !answered
                    && wrong
                    && shared.queue.current == Some(at)
                    && self.0.state.get() != State::Stopped
                    // one that waits to go on has nothing built yet: starting it again would sound
                    && !self.is_held(),
                answered.then_some(at),
            )
        };
        // a track that starts here has its mark first; the others get theirs together, at the end
        if rebuild || answered.is_some() {
            self.mark_refused();
        }
        if let Some(at) = answered {
            self.reading_answered(at);
            return None;
        }
        if rebuild && let Some(at) = self.current() {
            let paused = self.0.state.get() == State::Paused;
            self.play_index(at);
            if paused {
                self.pause();
            }
        }
        Some(current_changed)
    }

    pub fn commands(&self) -> Commands {
        self.0.commands.get()
    }

    /// The person chose what plays, or that nothing does (with nothing in the Fila there is nothing to choose).
    fn count_choice(&self) {
        if !self.is_empty() {
            let commands = self.commands();
            self.0.commands.set(Commands {
                chosen: commands.chosen + 1,
                ..commands
            });
        }
    }

    pub fn clear(&self) {
        let commands = self.commands();
        self.0.commands.set(Commands {
            cleared: commands.cleared + 1,
            ..commands
        });
        self.empty_out();
        {
            let mut shared = self.lock();
            shared.queue.reset();
            shared.pending.clear();
            shared.starting = None;
            shared.asked = None;
            shared.joined.clear();
        }
        self.emit(Event::Queue);
        self.emit(Event::Current(None));
    }

    /// Puts `tracks` in the place of the Fila and starts the one at `index`. Gives what there was, for `restore`.
    pub fn replace(&self, tracks: Vec<Track>, index: usize) -> Before {
        let position = self.position().unwrap_or(0);
        let state = self.state();
        self.empty_out();
        let (was, current) = {
            let mut shared = self.lock();
            let queue = &mut shared.queue;
            let was = std::mem::take(&mut queue.tracks);
            let current = queue.current.take();
            let shuffled = queue.shuffled();
            queue.reset();
            queue.set_shuffle(false);
            for track in tracks {
                queue.push(track);
            }
            queue.current = (index < queue.tracks.len()).then_some(index);
            queue.set_shuffle(shuffled);
            (was, current)
        };
        self.told_anew();
        self.play_index(index);
        Before {
            tracks: was,
            current,
            position,
            state,
        }
    }

    /// Puts back the Fila there was before `replace`: its track where it was, playing if it played.
    pub fn restore(&self, before: Before) {
        self.empty_out();
        {
            let mut shared = self.lock();
            let queue = &mut shared.queue;
            let shuffled = queue.shuffled();
            queue.reset();
            queue.tracks = before.tracks;
            queue.current = before.current;
            // the order it was drawn in is not kept: what comes next with the shuffle on is drawn again
            queue.set_shuffle(shuffled);
        }
        self.told_anew();
        match (before.current, before.state) {
            (Some(at), State::Playing) => self.play_index_from(at, Some(before.position)),
            (Some(_), State::Paused) => {
                self.hold_at(before.position);
                self.set_state(State::Paused);
            }
            _ => {}
        }
    }

    /// The Fila as it is to be kept.
    pub fn to_keep(&self) -> KeptFila {
        let position = self.place_to_keep().unwrap_or(0);
        let queue = &self.lock().queue;
        KeptFila {
            tracks: queue.tracks.clone(),
            order: queue.drawn_order().to_vec(),
            current: queue.current,
            position,
        }
    }

    /// Where in the current track a later session goes on; none while it starts and that is not known.
    pub fn place_to_keep(&self) -> Option<u64> {
        // a video starts again from its beginning
        if self.current_track().is_none_or(|track| track.video) {
            return Some(0);
        }
        match self.position() {
            None if self.state() == State::Playing => None,
            None => Some(
                self.current()
                    .and_then(|at| self.place_at_the_question(at))
                    .unwrap_or(0),
            ),
            position => position,
        }
    }

    /// Puts in the Fila, which is empty, the one kept by an earlier session: paused where it was. Nothing is opened, and
    /// nothing sounds until the person asks.
    pub fn bring_back(&self, kept: KeptFila) {
        let current = {
            let queue = &mut self.lock().queue;
            let shuffled = queue.shuffled();
            queue.set_shuffle(false);
            for track in kept.tracks {
                queue.push(track);
            }
            let last = queue.tracks.len().checked_sub(1);
            queue.current = last.map(|last| kept.current.filter(|&at| at <= last).unwrap_or(0));
            queue.set_shuffle(shuffled);
            queue.set_order(kept.order);
            queue.current
        };
        self.0.changes.set(self.0.changes.get() + 1);
        self.told_anew();
        if current.is_some() {
            self.hold_at(kept.position);
            self.set_state(State::Paused);
        }
    }

    /// Marks the tracks of `missing`, by their numbers, whose files are not there, with what the system said of each.
    pub fn mark_missing(&self, missing: &HashMap<u64, String>) {
        let mut current = false;
        {
            let queue = &mut self.lock().queue;
            for (at, track) in queue.tracks.iter_mut().enumerate() {
                let Some(why) = missing.get(&track.id).filter(|_| !track.read) else {
                    continue;
                };
                track.lose(why);
                current |= queue.current == Some(at);
            }
        }
        self.emit(Event::Queue);
        if current {
            self.emit(Event::Current(self.current()));
        }
    }

    /// The tracks that do not play, by their numbers, and their files; and which of them are said to be gone.
    pub fn marked(&self) -> (Vec<(u64, PathBuf)>, HashSet<u64>) {
        let queue = &self.lock().queue;
        let marked = queue.tracks.iter().filter(|track| track.problem.is_some());
        let gone = marked
            .clone()
            .filter(|track| track.failure == Some(crate::failure::Failure::Missing));
        let gone = gone.map(|track| track.id).collect();
        (marked.map(|track| (track.id, track.path.clone())).collect(), gone)
    }

    /// The files of the tracks `back` are there again: their marks go. Gives the ones of which nothing is known yet.
    pub fn take_marks_away(&self, back: &HashSet<u64>) -> Vec<Track> {
        let mut current = false;
        let mut unknown = Vec::new();
        {
            let queue = &mut self.lock().queue;
            for (at, track) in queue.tracks.iter_mut().enumerate() {
                if track.problem.is_none() || !back.contains(&track.id) {
                    continue;
                }
                track.problem = None;
                track.failure = None;
                // one whose length is known was read before: it is read again when it plays or is on the screen
                track.read = false;
                track.of_library = track.duration.is_some();
                if !track.of_library {
                    unknown.push(track.clone());
                }
                current |= queue.current == Some(at);
            }
        }
        self.emit(Event::Queue);
        if current {
            self.emit(Event::Current(self.current()));
        }
        unknown
    }

    /// What played stops, and what was asked and answered of it is of a Fila that goes.
    fn empty_out(&self) {
        self.stop();
        self.forget_answer();
        self.0.changes.set(self.0.changes.get() + 1);
    }

    /// The Fila is another one.
    fn told_anew(&self) {
        self.mark_refused();
        self.emit(Event::Queue);
        self.emit(Event::Current(self.current()));
    }

    /// How many times tracks came to the Fila or left it. Not told of: what is known of a track changing.
    pub fn changes(&self) -> u64 {
        self.0.changes.get()
    }

    /// The person asks for track `index`.
    pub fn choose(&self, index: usize) {
        self.count_choice();
        self.play_index(index);
    }

    /// Starts track `index` from its beginning.
    pub fn play_index(&self, index: usize) {
        self.play_index_from(index, None);
    }

    /// Starts track `index`, from `place` (nanoseconds) when there is one, whichever way the device is
    /// opened (at once, or after the card is asked for).
    pub(super) fn play_index_from(&self, index: usize, place: Option<u64>) {
        let (uri, video, read, start) = {
            let shared = self.lock();
            let Some(track) = shared.queue.tracks.get(index) else {
                return;
            };
            (track.uri(), track.video, track.read, track.start_nanos())
        };
        self.stop_waiting_for_reading();
        self.forget_held_position();
        self.set_start_place(index, place);
        let going_on = self.keep_going_on(index, place);
        self.stop_asking();
        // the last one may have been sent to the shared mode; this one is the device's unless it is sent too
        self.set_diverted(false);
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
        // a track sent to the shared mode starts from its beginning (the place was for the device), but the one
        // that was playing already when the mode was turned on
        let place = place.filter(|_| !diverted || going_on).unwrap_or(0);
        let needs_seek = start + place > 0;
        self.set_start_place(index, None);
        self.give_back();
        self.set_diverted(diverted);
        // before the Fila changes: the sound still on its way is not of the new track
        let _ = self.0.playbin.set_state(gst::State::Null);
        {
            let mut shared = self.lock();
            shared.pending.clear();
            shared.queue.current = Some(index);
            shared.built_video = video;
            shared.no_joint = diverted;
            shared.whole = false;
            let song = shared.queue.tracks.get(index).filter(|track| track.cue.is_some());
            shared.reached = song.map(|_| start + place);
            // what starts later in its file is brought there while the pipeline is paused, so that nothing before it sounds
            shared.start_place = place;
            shared.place_unsure = false;
            shared.starting = needs_seek.then_some(Start::Preroll);
            shared.asked = None;
            shared.joined.clear();
        }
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
        self.0.asked.lock().unwrap().clone_from(&uri);
        self.0.playbin.set_property("uri", uri);
        self.emit(Event::Current(Some(index)));
        let target = if needs_seek {
            gst::State::Paused
        } else {
            gst::State::Playing
        };
        match self.0.opening.open(&self.0.playbin, target) {
            Ok(_) => self.set_state(State::Playing),
            Err(_) => {
                // the reason arrives on the bus, and the Fila goes on from there
                self.set_state(State::Playing);
            }
        }
    }

    /// Plays, or goes on after a pause; from the current track, or the first.
    pub fn play(&self) {
        self.count_choice();
        match self.0.state.get() {
            State::Playing => {}
            // it waits to go on and its file is gone: the next one that plays starts, or the first
            State::Paused
                if self.is_held() && self.current_track().is_some_and(|track| track.problem.is_some()) =>
            {
                let next = {
                    let queue = &self.lock().queue;
                    let after = queue.current.and_then(|at| queue.following(at));
                    after.or_else(|| queue.first_in_order())
                };
                if let Some(at) = next {
                    self.play_index(at);
                }
            }
            State::Paused if self.on_device_mode() => {
                self.exclusive_resume();
            }
            State::Paused if self.held_position().is_some() => {
                // it waited for the device, and the exclusive mode was turned off meanwhile
                let place = self.held_position();
                if let Some(at) = self.current() {
                    self.play_index_from(at, place);
                }
            }
            State::Paused => {
                // a song still being moved to its start sounds when it is there (`go_on_starting`)
                if self.lock().starting.is_none() {
                    let _ = self.0.playbin.set_state(gst::State::Playing);
                }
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
                    self.play_index_from(at, self.place_at_the_question(at));
                }
            }
        }
    }

    pub fn pause(&self) {
        self.count_choice();
        if self.on_device_mode() {
            // what the device said and was not read yet comes first: it may be gone, or the song over
            self.exclusive_events();
        }
        if self.waiting_for_reading() {
            // nothing sounds yet: the track does not start, and playing asks for it again
            self.stop_waiting_for_reading();
            self.give_back();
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
        } else {
            self.pause_at_the_question();
        }
    }

    pub fn toggle(&self) {
        match self.0.state.get() {
            State::Playing => self.pause(),
            _ => self.play(),
        }
    }

    pub fn stop(&self) {
        self.count_choice();
        self.set_diverted(false);
        self.stop_asking();
        self.forget_held_position();
        self.stop_waiting_for_reading();
        self.give_back();
        let _ = self.0.playbin.set_state(gst::State::Null);
        {
            let mut shared = self.lock();
            shared.pending.clear();
            shared.starting = None;
            shared.asked = None;
            shared.joined.clear();
        }
        self.set_state(State::Stopped);
    }

    pub fn next(&self) {
        self.count_choice();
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
        self.count_choice();
        // one that is skipped has no turn on the way back either: it would only bring the Fila here again
        let skips = self.skips_refused();
        let (previous, current) = {
            let queue = &self.lock().queue;
            let previous = queue.current.and_then(|at| match skips {
                true => queue.before_that(at, Track::is_taken),
                false => queue.before(at),
            });
            (previous, queue.current)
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
        if !self.volume_applies() || self.held_position().is_some() || self.waiting_for_reading() {
            return self.exclusive_seek(nanoseconds);
        }
        let (mut nanoseconds, mut start) = (nanoseconds, 0);
        // a song of a cue sheet is counted from its own start and never goes past its own end
        if let Some(song) = self.current_track().filter(|track| track.cue.is_some()) {
            start = song.start_nanos();
            if let Some(end) = self.duration().filter(|&end| end > 0) {
                nanoseconds = nanoseconds.min(end);
            }
        }
        let place = start.saturating_add(nanoseconds);
        {
            let mut shared = self.lock();
            shared.reached = shared.reached.max(shared.reached.map(|_| place));
            shared.start_place = nanoseconds;
        }
        if self.seek_file(place) {
            self.lock().asked = Some(nanoseconds);
            self.emit(Event::Seeked(nanoseconds));
        }
    }

    /// Moves the pipeline to `nanoseconds` in the file it plays. In a song of a cue sheet, a microsecond
    /// past it: nanoseconds fall a little before the frame they stand for, and a decoder then gives the
    /// frame before it too, with the time of the one asked for.
    fn seek_file(&self, nanoseconds: u64) -> bool {
        let past = self
            .current_track()
            .filter(|track| track.start_nanos() > 0)
            .map_or(0, |_| 1_000);
        self.0
            .playbin
            .seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::ClockTime::from_nseconds(nanoseconds + past),
            )
            .is_ok()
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
        if self.on_device_mode() {
            // the card is being asked for: it starts at its beginning. A file that was not read has no place yet
            return (!self.waiting_for_reading()).then_some(0);
        }
        {
            let shared = self.lock();
            if shared.starting.is_some() {
                return Some(shared.start_place);
            }
        }
        let start = self.current_track().map_or(0, |track| track.start_nanos());
        let answered = self
            .0
            .playbin
            .query_position::<gst::ClockTime>()
            .map(|time| time.nseconds().saturating_sub(start));
        // right after a flushing seek the pipeline cannot answer for a moment: the place asked for is
        // the position until it does
        let mut shared = self.lock();
        if answered.is_some() {
            shared.asked = None;
        }
        answered.or(shared.asked)
    }

    /// The length of what plays, as the pipeline knows it now.
    pub fn duration(&self) -> Option<u64> {
        if self.0.state.get() == State::Stopped {
            return None;
        }
        // the shared pipeline, which is down, has no length for a track of the device
        if self.device_is_open() || self.held_position().is_some() || self.on_device_mode() {
            return self.current_track().and_then(|track| track.duration);
        }
        if let Some(track) = self.current_track().filter(|track| track.cue.is_some()) {
            // a song of a cue sheet is as long as its own stretch of the file
            return track.duration.or_else(|| {
                let file = self.0.playbin.query_duration::<gst::ClockTime>();
                // as far as the file goes, when the sheet says more
                let end = [track.end_nanos(), file.map(|time| time.nseconds())];
                let end = end.into_iter().flatten().min()?;
                Some(end.saturating_sub(track.start_nanos()))
            });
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
            // what the pipeline has already plays next, whatever is drawn
            let chosen: Vec<usize> = shared.joined.iter().chain(&shared.pending).copied().collect();
            shared.queue.set_shuffle_after(on, &chosen);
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

    /// Where a jump of some seconds is counted from: none while the place is not known, for the jump would
    /// be counted from zero. A file that is being read has no place yet: it is to start at its beginning.
    pub fn place_to_skip_from(&self) -> Option<u64> {
        self.position().or(self.waiting_for_reading().then_some(0))
    }

    /// Moves some seconds back or forward in the current track, never past its start or its end.
    pub fn skip(&self, seconds: i64) {
        self.skip_by(seconds * 1_000_000_000);
    }

    /// The same, for a number of nanoseconds.
    pub fn skip_by(&self, nanoseconds: i64) {
        let Some(now) = self.place_to_skip_from() else {
            return;
        };
        let to = now.saturating_add_signed(nanoseconds);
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

    /// The pipeline of a song that starts later than its file does is ready: it is moved to the song's
    /// start, and when that is done too the sound goes (unless the person paused meanwhile).
    fn go_on_starting(&self) {
        let step = self.lock().starting.take();
        match step {
            Some(Start::Preroll) => {
                let start = self.current_track().map_or(0, |track| track.start_nanos());
                let end = self.0.playbin.query_duration::<gst::ClockTime>();
                let place = {
                    let mut shared = self.lock();
                    shared.starting = Some(Start::Seeking);
                    // a jump asked for before the length was known, past the end: it is not made. A place where
                    // the song was heard is right whatever the file claims its length to be
                    if shared.place_unsure
                        && end.is_some_and(|end| start + shared.start_place >= end.nseconds())
                    {
                        shared.start_place = 0;
                    }
                    start + shared.start_place
                };
                if !self.seek_file(place) {
                    self.lock().starting = None;
                    if self.0.state.get() == State::Playing {
                        let _ = self.0.playbin.set_state(gst::State::Playing);
                    }
                }
            }
            Some(Start::Seeking) => {
                if self.0.state.get() == State::Playing {
                    let _ = self.0.playbin.set_state(gst::State::Playing);
                }
            }
            None => {}
        }
    }

    /// Moves the Fila to the songs of a cue sheet the sound has reached, and waits for the next one the
    /// device was already handed, if there is one: nothing runs at any other time.
    fn follow_joined(&self) {
        if let Some(waiting) = self.0.joint.take() {
            waiting.abort();
        }
        loop {
            let left = {
                let shared = self.lock();
                let song = shared.queue.current.filter(|_| !shared.joined.is_empty());
                let Some(end) = song.and_then(|at| shared.queue.tracks[at].end_nanos()) else {
                    return;
                };
                drop(shared);
                let Some(now) = self.0.playbin.query_position::<gst::ClockTime>() else {
                    return;
                };
                end.saturating_sub(now.nseconds())
            };
            if left == 0 {
                self.next_joined();
                continue;
            }
            if self.0.state.get() == State::Playing {
                let weak = Rc::downgrade(&self.0);
                let wait = std::time::Duration::from_nanos(left).max(std::time::Duration::from_millis(1));
                let waiting = glib::MainContext::ref_thread_default().spawn_local(async move {
                    glib::timeout_future(wait).await;
                    if let Some(inner) = weak.upgrade() {
                        // this wait is over: there is nothing to abort
                        inner.joint.take();
                        Player(inner).follow_joined();
                    }
                });
                *self.0.joint.borrow_mut() = Some(waiting);
            }
            return;
        }
    }

    /// The next song the sound went on into is the current one. Whether there was one.
    fn next_joined(&self) -> bool {
        let next = {
            let mut shared = self.lock();
            let next = shared.joined.pop_front();
            if next.is_some() {
                shared.queue.current = next;
                shared.asked = None;
            }
            next
        };
        if next.is_some() {
            self.emit(Event::Current(next));
        }
        next.is_some()
    }

    /// The sound of the current track has ended in the shared mode.
    fn sound_ended(&self) {
        let ended = {
            let mut shared = self.lock();
            shared.queue.current.zip(shared.reached.take())
        };
        if let Some((at, place)) = ended {
            self.file_ended(at, place);
        }
    }

    /// The sound of the file of track `at`, a song of a cue sheet, ended at `place` (nanoseconds in the
    /// file). When that is before the song's end the file is shorter than it, or the sheet, says: the
    /// songs of the file that start after that do not play, which is told, and the length of the one
    /// that crosses it is what was heard. This is where the real length of a file cut short is known.
    fn file_ended(&self, at: usize, place: u64) {
        let mut failed = Vec::new();
        {
            let mut shared = self.lock();
            let Some(track) = shared.queue.tracks.get(at).filter(|track| track.cue.is_some()) else {
                return;
            };
            let start = track.start_nanos();
            let end = track.duration.map(|long| start + long).or(track.end_nanos());
            if place > start + NOTHING && end.is_none_or(|end| place + NOTHING >= end) {
                return;
            }
            let path = track.path.clone();
            for (other, track) in shared.queue.tracks.iter_mut().enumerate() {
                let end = track.duration.map(|long| track.start_nanos() + long);
                let past = track.path == path && track.cue.is_some() && end.is_none_or(|end| end > place);
                // the one that was asked for and did not sound is told each time
                if past && (track.problem.is_none() || other == at) {
                    track.fit(place);
                    failed.extend(track.problem.clone().map(|why| (other, why)));
                }
            }
        }
        self.emit(Event::Queue);
        for (at, why) in failed {
            self.emit(Event::Failed(at, why));
        }
    }

    fn end_of_queue(&self) {
        self.set_diverted(false);
        self.stop_asking();
        self.stop_waiting_for_reading();
        self.give_back();
        let _ = self.0.playbin.set_state(gst::State::Null);
        let first = {
            let mut shared = self.lock();
            shared.pending.clear();
            shared.starting = None;
            shared.asked = None;
            shared.joined.clear();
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
            V::Application(message) if message.structure().is_some_and(|s| s.name() == JOINED) => {
                self.follow_joined();
            }
            V::Eos(_) => {
                // all that was handed to the device has been heard
                while self.next_joined() {}
                self.sound_ended();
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
            V::AsyncDone(_) => {
                self.go_on_starting();
                self.follow_joined();
            }
            V::StreamStart(_) => {
                if !self.lock().pending.is_empty() {
                    self.sound_ended();
                }
                let reached = {
                    let mut shared = self.lock();
                    let reached = shared.pending.pop_front();
                    if reached.is_some() {
                        shared.queue.current = reached;
                        shared.asked = None;
                        shared.joined.clear();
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
