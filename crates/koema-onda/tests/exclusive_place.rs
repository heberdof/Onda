//! The place in the song in the exclusive mode: around a pause and a seek while the device is still
//! being asked for or opened, and in the last seconds of a song, when all of it is written and the
//! device still holds the end. The device is `common::holding`, whose clock is the test's. No sound,
//! no real device, no session bus, no screen (see `common`).

mod common;

use std::{cell::RefCell, rc::Rc};

use common::{
    formats::{dsd_bits, write_dsf},
    holding::Holding,
    server::{Answer, Fake},
    *,
};
use glib::variant::ToVariant;
use gstreamer::prelude::ElementExtManual;
use koema_onda::{
    config::Settings,
    player::{Event, Notice, Player, State},
    probe,
    track::{Repeat, Track},
};
use onda_exclusivo::{
    Capabilities, DsdLayout, FileFormat, Sample, Span,
    mixer::{Control, MixerError, Volume},
};

const SECOND: u64 = 1_000_000_000;

struct Scene {
    context: glib::MainContext,
    player: Player,
    device: Holding,
    events: Rc<RefCell<Vec<Event>>>,
    /// What went to the shared mode.
    shared: Capture,
    dir: tempfile::TempDir,
}

/// A player whose device is a `Holding`. Its name is one of a card, so the sound server is asked for it
/// first, on the main loop: nothing is opened until the test iterates it.
fn scene(body: impl FnOnce(&Scene)) {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| scene_in(&context, None, body))
        .unwrap();
}

/// The card of the device.
const CARD: u32 = 4090;

/// The same with a sound server on a private bus, which gives the card when it is asked.
fn scene_with_a_server(tag: &str, body: impl FnOnce(&Scene, &Bus, &Fake)) {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let bus = Bus::start(tag);
            let server = Fake::start(&bus, CARD, Answer::Yes);
            scene_in(&context, Some(bus.connect()), |s| body(s, &bus, &server));
        })
        .unwrap();
}

fn scene_in(context: &glib::MainContext, bus: Option<gio::DBusConnection>, body: impl FnOnce(&Scene)) {
    let (sink, shared) = sink();
    let player = Player::new(sink).unwrap();
    let device = Holding::default();
    let made = device.clone();
    player.set_output_factory(move |_| Box::new(made.clone()));
    player.configure_exclusive(
        Settings {
            device: Some(format!("hw:{CARD}")),
            dop: true,
        },
        bus,
    );
    let events: Rc<RefCell<Vec<Event>>> = Rc::default();
    let kept = events.clone();
    player.connect(move |event| kept.borrow_mut().push(event.clone()));
    body(&Scene {
        context: context.clone(),
        player,
        device,
        events,
        shared,
        dir: temp(),
    });
}

/// What the device gets for samples that are equal in both channels.
fn bytes_of(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|s| [s.to_le_bytes(), s.to_le_bytes()].concat())
        .collect()
}

impl Scene {
    /// Songs, each of a rate and a number of seconds, in the Fila and read, with the mode on and
    /// confirmed: the samples of each.
    fn songs(&self, songs: &[(u32, u32)]) -> Vec<Vec<i16>> {
        let songs = self.add(songs);
        self.player.set_exclusive(true);
        self.player.confirm_exclusive();
        songs
    }

    fn add(&self, wanted: &[(u32, u32)]) -> Vec<Vec<i16>> {
        let mut songs = Vec::new();
        for (n, &(rate, seconds)) in wanted.iter().enumerate() {
            // no two places of a song, nor two songs, sound alike
            let samples: Vec<i16> = (0..rate * seconds)
                .map(|at| ((at + 1).wrapping_mul(2_654_435_761 + (n as u32) * 0x0101_0100) >> 16) as i16)
                .collect();
            let path = path_in(&self.dir, &format!("{n}.wav"));
            write_wav(&path, rate, &samples);
            let mut track = Track::from_path(&path);
            probe::fill(&mut track, &self.dir.path().join("cache"));
            self.player.append(vec![track]);
            songs.push(samples);
        }
        songs
    }

    fn wait(&self, what: &str, done: impl FnMut() -> bool) {
        wait(&self.context, 20, what, done);
    }

    /// Lets the device play until `frames` more were heard.
    fn hear(&self, frames: usize) {
        let mut left = frames;
        self.wait("the sound goes on", || {
            left -= self.device.play(left);
            left == 0
        });
    }

    /// Lets the device play until it was heard for a while after the first `before` bytes: the first
    /// thousand frames of that.
    fn first_heard(&self, before: usize) -> Vec<u8> {
        self.wait("something is heard", || {
            self.device.play(1000);
            self.device.heard().len() >= before + 4000
        });
        self.device.heard()[before..before + 4000].to_vec()
    }

    fn near(&self, place: u64) -> bool {
        self.player
            .position()
            .is_some_and(|at| at.abs_diff(place) < SECOND / 1000)
    }

    #[track_caller]
    fn is_at(&self, place: u64, what: &str) {
        let at = self.player.position();
        assert!(self.near(place), "{what}: the position is {at:?}, not {place}");
    }

    /// Three seconds of the first song heard.
    fn three_seconds(&self) {
        self.player.play();
        self.hear(3 * 44100);
        self.wait("the position follows", || self.near(3 * SECOND));
    }

    /// Going on after a pause, as far as `how`.
    fn go_on(&self, how: NotYet) {
        let knocked = self.device.knocked();
        self.device.shut_the_door();
        self.player.play();
        assert_eq!(self.player.state(), State::Playing);
        if how == NotYet::Opening {
            self.wait("the device is being opened", || self.device.knocked() > knocked);
        }
    }
}

/// How the device is not Onda's yet when the person acts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum NotYet {
    /// The sound server is still being asked for the card.
    Asked,
    /// The device is being opened, and takes its time.
    Opening,
}

fn not_yet(how: NotYet, body: impl Fn(&Scene, &[i16])) {
    scene(|s| {
        let songs = s.songs(&[(44100, 20)]);
        s.three_seconds();
        s.player.pause();
        s.is_at(3 * SECOND, "paused");
        body(s, &songs[0]);
        assert_eq!(s.player.state(), State::Playing, "{how:?}");
    });
}

/// The device lets itself be opened: the first sound is the one at `second` of the song.
fn sounds_from(s: &Scene, song: &[i16], second: usize) {
    let before = s.device.heard().len();
    s.device.open_the_door();
    assert!(
        s.first_heard(before) == bytes_of(&song[second * 44100..second * 44100 + 1000]),
        "the first sound is not the one of second {second}"
    );
}

fn a_seek_is_where_the_song_goes_on(how: NotYet) {
    not_yet(how, |s, song| {
        s.go_on(how);
        s.is_at(3 * SECOND, "going on, the device not there yet");
        assert!(s.player.can_seek(), "the bar can be clicked");
        s.player.seek(12 * SECOND);
        s.is_at(12 * SECOND, "the place asked for, at once");
        sounds_from(s, song, 12);
    });
}

#[test]
fn a_seek_while_the_card_is_asked_for_is_where_the_song_goes_on() {
    a_seek_is_where_the_song_goes_on(NotYet::Asked);
}

#[test]
fn a_seek_while_the_device_opens_is_where_the_song_goes_on() {
    a_seek_is_where_the_song_goes_on(NotYet::Opening);
}

fn a_seek_in_a_pause_is_shown(how: NotYet) {
    not_yet(how, |s, song| {
        s.player.seek(12 * SECOND);
        s.go_on(how);
        s.is_at(12 * SECOND, "going on, the device not there yet");
        sounds_from(s, song, 12);
    });
}

#[test]
fn a_seek_in_a_pause_is_shown_while_the_card_is_asked_for() {
    a_seek_in_a_pause_is_shown(NotYet::Asked);
}

#[test]
fn a_seek_in_a_pause_is_shown_while_the_device_opens() {
    a_seek_in_a_pause_is_shown(NotYet::Opening);
}

fn pauses_in_a_row_lose_no_place(how: NotYet) {
    not_yet(how, |s, song| {
        s.go_on(how);
        for _ in 0..2 {
            s.player.pause();
            s.is_at(3 * SECOND, "paused again before the device was there");
            s.go_on(how);
        }
        sounds_from(s, song, 3);
    });
}

#[test]
fn pauses_in_a_row_while_the_card_is_asked_for_lose_no_place() {
    pauses_in_a_row_lose_no_place(NotYet::Asked);
}

#[test]
fn pauses_in_a_row_while_the_device_opens_lose_no_place() {
    pauses_in_a_row_lose_no_place(NotYet::Opening);
}

/// A pause at the very first start, while the sound server is asked for the card: the place is the
/// beginning, and a jump asked for then (from outside, as the bar) is made.
#[test]
fn a_pause_while_the_card_is_asked_for_the_first_time_keeps_a_place() {
    for (sheet, jump) in [(false, false), (false, true), (true, false), (true, true)] {
        scene(|s| {
            let song = if sheet {
                s.sheet().remove(1)
            } else {
                bytes_of(&s.songs(&[(44100, 4)])[0])
            };
            s.player.play_index(usize::from(sheet));
            s.player.pause();
            assert_eq!(s.device.knocked(), 0);
            s.is_at(0, "paused before the first sound");
            assert!(s.player.can_seek());
            let mut from = 0;
            if jump {
                s.player.seek(2 * SECOND);
                s.is_at(2 * SECOND, "the place asked for");
                from = 2 * 44100 * 4;
            }
            s.player.play();
            s.is_at(from as u64 / 4 / 44100 * SECOND, "going on");
            let what = format!("sheet: {sheet}, jump: {jump}");
            assert!(s.first_heard(0) == song[from..from + 4000], "{what}");
        });
    }
}

// ---- the device does not come, or goes away: the place is kept until it is back ----

impl Scene {
    fn notices(&self) -> Vec<Notice> {
        let events = self.events.borrow();
        let notices = events.iter().filter_map(|event| match event {
            Event::Notice(notice) => Some(notice.clone()),
            _ => None,
        });
        notices.collect()
    }

    /// The second of two songs heard up to its third second, as a file or as a song of a cue sheet: its
    /// sound.
    fn three_seconds_of_the_second(&self, sheet: bool) -> Vec<u8> {
        let song = if sheet {
            self.sheet().remove(1)
        } else {
            bytes_of(&self.songs(&[(44100, 1), (44100, 4)])[1])
        };
        self.player.play_index(1);
        self.hear(3 * 44100);
        self.wait("the place follows", || self.near(3 * SECOND));
        song
    }

    /// Nothing sounds, and the bar has the place, which can be moved.
    fn waits_at(&self, place: u64, what: &str) {
        assert_eq!(self.player.state(), State::Paused, "{what}");
        self.is_at(place, what);
        assert_eq!(self.player.duration(), Some(4 * SECOND), "{what}");
        assert!(self.player.can_seek(), "{what}");
        assert_eq!(self.player.current(), Some(1), "{what}");
        assert_eq!(
            self.shared.frames(),
            0,
            "{what}: the shared mode does not take over"
        );
    }

    /// The device is back: the first sound is the one at `second` of the song.
    fn goes_on_from(&self, song: &[u8], second: usize, what: &str) {
        let before = self.device.heard().len();
        self.player.play();
        self.is_at(second as u64 * SECOND, what);
        let from = second * 44100 * 4;
        assert!(
            self.first_heard(before) == song[from..from + 4000],
            "{what}: from {second} s"
        );
        assert_eq!(self.player.state(), State::Playing, "{what}");
    }
}

impl Scene {
    /// With the exclusive mode turned off: all from `second` of the song to its end, in the shared mode.
    fn goes_on_in_the_shared_mode(&self, song: &[u8], second: usize, what: &str) {
        let before = self.device.heard().len();
        self.player.play();
        assert_eq!(self.player.state(), State::Playing, "{what}");
        assert!(self.player.position() >= Some(second as u64 * SECOND), "{what}");
        self.wait("the end", || self.ended());
        assert_eq!(self.device.heard().len(), before, "{what}: nothing on the device");
        let sound = self.shared.chunks().into_iter().filter(|chunk| !chunk.held);
        let sound: Vec<i16> = sound.flat_map(|chunk| chunk.left).collect();
        assert!(
            sound == left_of(&song[second * 44100 * 4..]),
            "{what}: from {second} s"
        );
    }
}

/// The left channel of 16-bit stereo sound.
fn left_of(bytes: &[u8]) -> Vec<i16> {
    let frames = bytes.as_chunks::<4>().0.iter();
    frames.map(|f| i16::from_le_bytes([f[0], f[1]])).collect()
}

/// Why the device does not come.
#[derive(Clone, Copy, Debug)]
enum Missing {
    /// Another program has the card and does not let go of it.
    Busy,
    /// The card is had and the device does not open.
    Shut,
}

fn a_place_waits_for_the_device(missing: Missing) {
    for (sheet, jump) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("{missing:?}, sheet: {sheet}, jump: {jump}");
        scene_with_a_server("missing", |s, _bus, server| {
            let song = s.three_seconds_of_the_second(sheet);
            s.player.pause();
            s.is_at(3 * SECOND, "paused");
            let away = |on: bool| match missing {
                Missing::Busy => server.answer.set(if on { Answer::No } else { Answer::Yes }),
                Missing::Shut => s.device.refuse(on),
            };
            // the server takes the card back when Onda gives it up, and then does not want to let go
            s.wait("the server has the card", || server.retaken.get() > 0);
            away(true);
            // as many times as the person tries
            for tried in 1..=2 {
                s.player.play();
                s.is_at(3 * SECOND, "going on, no device yet");
                s.wait("the notice", || s.notices().len() == tried);
                let said = s.notices().pop().unwrap();
                match missing {
                    Missing::Busy => assert_eq!(said, Notice::Busy),
                    Missing::Shut => assert!(matches!(said, Notice::CannotOpen(_)), "{said:?}"),
                }
                s.waits_at(3 * SECOND, &what);
            }
            if jump {
                s.player.seek(SECOND);
                s.waits_at(SECOND, &what);
            }
            away(false);
            s.goes_on_from(&song, if jump { 1 } else { 3 }, &what);
        });
    }
}

#[test]
fn going_on_while_the_card_is_busy_keeps_the_place_until_it_is_free() {
    a_place_waits_for_the_device(Missing::Busy);
}

#[test]
fn going_on_while_the_device_does_not_open_keeps_the_place_until_it_does() {
    a_place_waits_for_the_device(Missing::Shut);
}

/// The device goes away while the song plays: Onda pauses, and going on does not begin again. It is the
/// question of how much is still held that finds the device gone, before any write does.
#[test]
fn a_song_whose_device_went_away_goes_on_from_where_it_was() {
    for sheet in [false, true] {
        scene(|s| {
            let song = s.three_seconds_of_the_second(sheet);
            s.device.hold_at(0);
            s.device.wait_until_held();
            s.device.unplug(true);
            s.device.let_go();
            s.wait("the notice", || !s.notices().is_empty());
            assert!(matches!(s.notices()[0], Notice::DeviceLost(_)));
            s.waits_at(3 * SECOND, "unplugged");
            s.device.unplug(false);
            s.goes_on_from(&song, 3, "plugged again");
        });
    }
}

/// The same with a device that says it ran dry before it says it is gone: what it still held was not
/// heard. In the middle of a song, and when all of it is written.
#[test]
fn a_device_that_says_it_ran_dry_and_then_is_gone_does_not_move_the_place() {
    for seconds in [20, 4] {
        scene(|s| {
            let song = bytes_of(&s.songs(&[(44100, 1), (44100, seconds)])[1]);
            s.player.play_index(1);
            s.hear(3 * 44100);
            s.wait("the place follows", || s.near(3 * SECOND));
            s.device.hold_at(0);
            s.device.wait_until_held();
            s.device.unplug_saying_dry();
            s.device.let_go();
            s.wait("the notice", || !s.notices().is_empty());
            assert!(matches!(s.notices()[0], Notice::DeviceLost(_)));
            assert_eq!(s.player.state(), State::Paused);
            s.is_at(3 * SECOND, &format!("a song of {seconds} s"));
            s.device.unplug(false);
            s.goes_on_from(&song, 3, "plugged again");
        });
    }
}

// ---- a converter pulled out while it plays, as a real one was seen to go ----

/// What a converter of 24 bits in three bytes gets for samples that are equal in both channels.
fn bytes_in_24(samples: &[i16]) -> Vec<u8> {
    let sample = |s: &i16| [&[0], &s.to_le_bytes()[..]].concat();
    samples.iter().flat_map(|s| sample(s).repeat(2)).collect()
}

fn frames_in(milliseconds: u64) -> usize {
    (milliseconds * 44100 / 1000) as usize
}

const MILLISECOND: u64 = SECOND / 1000;

impl Scene {
    /// The Fila of such a converter: songs of 44.1 kHz and 16 bits.
    fn songs_in_24(&self, seconds: &[u32]) -> Vec<Vec<i16>> {
        self.device.accept(Capabilities {
            samples: vec![Sample::S24],
            rates: vec![44100],
            channels: vec![2],
            dsd: Vec::new(),
        });
        self.songs(&seconds.iter().map(|s| (44100, *s)).collect::<Vec<_>>())
    }

    /// A jump while the music plays, made: what the device held of the old place is gone.
    fn jumps_to(&self, place: u64) {
        let discarded = self.device.discarded();
        self.player.seek(place * MILLISECOND);
        self.wait("the jump is made", || self.device.discarded() > discarded);
    }

    /// The cable is pulled with `place` (in milliseconds) of `song` heard, and the device takes `refills`
    /// whole buffers before it is gone: the place kept is that one, and the music goes on from it.
    fn pulled_at(&self, place: u64, refills: usize, song: &[i16]) {
        self.wait("the place follows", || self.near(place * MILLISECOND));
        let current = self.player.current();
        if refills > 0 {
            self.wait("the device is full", || self.device.full());
        }
        self.device.hold_at(0);
        self.device.wait_until_held();
        self.device.pull(refills);
        self.device.let_go();
        self.wait("the device is gone or the music is over", || {
            !self.notices().is_empty() || self.player.state() != State::Playing
        });
        self.is_at(place * MILLISECOND, "pulled out");
        assert!(matches!(self.notices()[..], [Notice::DeviceLost(_)]));
        assert_eq!(self.player.state(), State::Paused);
        assert_eq!(self.player.current(), current);
        self.device.unplug(false);
        let before = self.device.heard().len();
        self.player.play();
        let from = frames_in(place);
        assert!(
            self.first_heard(before)[..3996] == bytes_in_24(&song[from..from + 666]),
            "the first sound is not the one of the place kept"
        );
    }
}

/// Measured: heard up to 81.0 s after a jump back, kept 145.1.
#[test]
fn a_converter_pulled_out_after_a_jump_back_keeps_the_place_that_was_heard() {
    scene(|s| {
        let song = s.songs_in_24(&[180]).remove(0);
        s.player.play();
        s.hear(100);
        s.jumps_to(113_280);
        s.hear(frames_in(64_000));
        s.wait("the place follows", || s.near(177_280 * MILLISECOND));
        s.jumps_to(27_280);
        s.hear(frames_in(81_000 - 27_280));
        s.pulled_at(81_000, 31, &song);
    });
}

/// Measured: heard up to 214.5 s with no jump since the device was opened, kept 238.6.
#[test]
fn a_converter_pulled_out_with_no_jump_keeps_the_place_that_was_heard() {
    scene(|s| {
        let song = s.songs_in_24(&[250]).remove(0);
        s.player.play();
        s.hear(100);
        s.player.pause();
        s.player.seek(145_067 * MILLISECOND);
        s.player.play();
        s.hear(frames_in(214_540 - 145_067));
        s.pulled_at(214_540, 11, &song);
    });
}

/// Measured: heard up to 0.76 s of the second song, kept 28.8.
#[test]
fn a_converter_pulled_out_just_after_a_song_began_keeps_the_place_that_was_heard() {
    scene(|s| {
        let song = s.songs_in_24(&[20, 40]).remove(1);
        s.player.play();
        s.hear(frames_in(20_756));
        s.wait("the second song", || s.player.current() == Some(1));
        s.pulled_at(756, 13, &song);
    });
}

/// The pulled converter takes all that is left of the song, and then cannot be started.
#[test]
fn a_converter_pulled_out_that_takes_the_rest_of_the_song_and_does_not_start_keeps_the_place() {
    scene(|s| {
        let song = s.songs_in_24(&[20, 15]).remove(1);
        s.device.start_fails_when_pulled();
        s.player.play();
        s.hear(frames_in(20_600));
        s.wait("the second song", || s.player.current() == Some(1));
        s.pulled_at(600, 100, &song);
    });
}

/// The second song is being written, and the first is the one heard.
#[test]
fn a_converter_pulled_out_just_before_a_song_ends_keeps_that_song() {
    scene(|s| {
        let song = s.songs_in_24(&[20, 40]).remove(0);
        s.player.play();
        s.hear(frames_in(19_000));
        s.pulled_at(19_000, 3, &song);
    });
}

/// All is written: the device says that it ran dry, and to the last question that all was played. It had
/// no time to.
#[test]
fn a_converter_pulled_out_at_the_end_of_a_song_does_not_end_the_song() {
    scene(|s| {
        let song = s.songs_in_24(&[6]).remove(0);
        s.player.play();
        s.hear(frames_in(5_000));
        s.pulled_at(5_000, 0, &song);
    });
}

/// The same with another song after it, for which the device is to be opened again: the Fila does not go on to
/// that one.
#[test]
fn a_converter_pulled_out_before_a_song_of_another_rate_keeps_the_song_that_was_heard() {
    scene(|s| {
        s.device.accept(Capabilities {
            samples: vec![Sample::S24],
            rates: vec![44100, 96000],
            channels: vec![2],
            dsd: Vec::new(),
        });
        let song = s.songs(&[(44100, 6), (96000, 4)]).remove(0);
        s.player.play_index(0);
        s.hear(frames_in(5_000));
        s.pulled_at(5_000, 0, &song);
        assert_eq!(s.player.current(), Some(0));
    });
}

#[test]
fn a_song_whose_card_was_taken_by_force_goes_on_from_where_it_was() {
    for sheet in [false, true] {
        scene_with_a_server("force", |s, bus, _server| {
            let song = s.three_seconds_of_the_second(sheet);
            let thief = bus.connect();
            let name = format!("org.freedesktop.ReserveDevice1.Audio{CARD}");
            // replaces who has it, and lets itself be replaced
            assert_eq!(server::request_name(&thief, &name, 1 | 2), 1);
            s.wait("the notice", || !s.notices().is_empty());
            assert_eq!(s.notices(), [Notice::Taken]);
            s.waits_at(3 * SECOND, "taken");
            thief.close_sync(None::<&gio::Cancellable>).unwrap();
            s.goes_on_from(&song, 3, "free again");
        });
    }
}

#[test]
fn a_song_whose_thread_died_goes_on_from_where_it_was() {
    for sheet in [false, true] {
        scene(|s| {
            let song = s.three_seconds_of_the_second(sheet);
            s.device.kill_the_thread();
            s.wait("the notice", || !s.notices().is_empty());
            assert_eq!(s.notices(), [Notice::Stopped]);
            s.waits_at(3 * SECOND, "the thread died");
            s.goes_on_from(&song, 3, "a new thread");
        });
    }
}

impl Scene {
    /// `goes_wrong` ends the thread of the device, and the main loop, which is busy, has not looked at
    /// what it said: that is said right after the thread lets go of the device.
    fn unread_word(&self, goes_wrong: impl FnOnce()) {
        let owners = self.device.owners();
        goes_wrong();
        let started = std::time::Instant::now();
        while self.device.owners() == owners {
            assert!(started.elapsed().as_secs() < 30, "the thread says nothing");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// The person pauses after the device went away (or the thread died) and before the window read of it:
/// they are told all the same, once, and the place is kept.
#[test]
fn a_pause_that_comes_before_the_window_reads_that_the_device_is_gone_still_says_so() {
    for dies in [false, true] {
        scene(|s| {
            let song = s.three_seconds_of_the_second(false);
            s.device.hold_at(0);
            s.device.wait_until_held();
            if dies {
                s.device.kill_the_thread();
            } else {
                s.device.unplug(true);
            }
            s.unread_word(|| s.device.let_go());
            assert!(s.notices().is_empty());
            s.player.pause();
            pump(&s.context, 300);
            match &s.notices()[..] {
                [Notice::DeviceLost(_)] if !dies => {}
                [Notice::Stopped] if dies => {}
                other => panic!("dies: {dies}: {other:?}"),
            }
            s.waits_at(3 * SECOND, "paused");
            s.device.unplug(false);
            s.goes_on_from(&song, 3, "the device is back");
        });
    }
}

/// The same when it is the opening that failed, unread.
#[test]
fn a_pause_that_comes_before_the_window_reads_that_the_device_did_not_open_says_so() {
    scene(|s| {
        s.three_seconds_of_the_second(false);
        s.player.pause();
        let knocked = s.device.knocked();
        s.device.shut_the_door();
        s.player.play();
        s.wait("the device is being opened", || s.device.knocked() > knocked);
        pump(&s.context, 50);
        s.device.refuse(true);
        s.unread_word(|| s.device.open_the_door());
        assert!(s.notices().is_empty());
        s.player.pause();
        pump(&s.context, 300);
        assert!(
            matches!(s.notices()[..], [Notice::CannotOpen(_)]),
            "{:?}",
            s.notices()
        );
        s.waits_at(3 * SECOND, "paused");
    });
}

/// The next song needs the device opened again, for another rate, and it does not open: that song waits
/// at its beginning. The one before was heard to its end.
#[test]
fn the_next_song_for_which_the_device_does_not_open_waits_at_its_beginning() {
    scene(|s| {
        s.device.accept(Capabilities {
            samples: vec![Sample::S16],
            rates: vec![44100, 48000],
            channels: vec![2],
            dsd: Vec::new(),
        });
        let songs = s.songs(&[(44100, 3), (48000, 4)]);
        s.player.play_index(0);
        s.hear(44100);
        s.device.refuse(true);
        s.wait("the notice", || {
            s.device.play(4410);
            !s.notices().is_empty()
        });
        assert!(s.device.heard() == bytes_of(&songs[0]), "all of the first song");
        s.waits_at(0, "the second song does not open");
        s.device.refuse(false);
        s.goes_on_from(&bytes_of(&songs[1]), 0, "it opens again");
    });
}

/// A song whose file is still to be read, after one sent to the shared mode: it is for the device, so
/// neither the volume of the program nor the shared sound is its own while it waits.
#[test]
fn a_song_that_waits_to_be_read_after_one_sent_to_the_shared_mode_is_for_the_device() {
    scene(|s| {
        s.songs(&[(44100, 3), (44100, 4)]);
        s.player.play_index(1);
        s.hear(44100);
        s.not_for_the_device(0);
        s.player.play_index(0);
        s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
        s.wait("the first song in the shared mode", || s.shared.frames() > 4410);
        assert!(s.player.volume_applies());
        let id = s.player.tracks()[1].id;
        s.player.update(id, |track| track.read = false);
        s.player.play_index(1);
        assert!(s.player.waiting_for_reading());
        assert!(!s.player.volume_applies(), "it waits for the device");
        let before = s.device.heard().len();
        s.player.update(id, |track| track.read = true);
        s.wait("it plays on the device", || {
            s.device.play(4410);
            s.device.heard().len() > before
        });
        assert!(!s.player.volume_applies());
    });
}

/// The exclusive mode turned off while a song waits: it stays where it is, can be moved there, and goes on
/// from there in the shared mode.
#[test]
fn a_paused_song_goes_on_from_its_place_when_the_exclusive_mode_is_turned_off() {
    for (sheet, jump) in [(false, false), (true, false), (false, true), (true, true)] {
        scene(|s| {
            let what = format!("sheet: {sheet}, jump: {jump}");
            let song = s.three_seconds_of_the_second(sheet);
            s.player.pause();
            s.player.set_exclusive(false);
            pump(&s.context, 100);
            s.waits_at(3 * SECOND, &what);
            assert!(s.player.volume_applies(), "{what}");
            let second = if jump { 1 } else { 3 };
            if jump {
                s.player.seek(SECOND);
                s.waits_at(SECOND, &what);
            }
            s.goes_on_in_the_shared_mode(&song, second, &what);
        });
    }
}

// ---- the last seconds of a song: all of it is written, and the device holds the end ----

/// What the two songs are, and how they go to the device.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Two files, at a rate.
    Files(u32),
    /// Two songs of a cue sheet over one file.
    Sheet,
    /// Two DSD files, on a device that takes DSD as it is.
    Dsd,
    /// The same, packed in PCM.
    Dop,
}

/// The rates are those the real converter was measured at, with two seconds held at each.
const KINDS: [Kind; 5] = [
    Kind::Files(44100),
    Kind::Files(96000),
    Kind::Sheet,
    Kind::Dsd,
    Kind::Dop,
];

const DSD64: u32 = 2_822_400;

impl Kind {
    /// The frames the device plays in a second.
    fn rate(self) -> u32 {
        match self {
            Kind::Files(rate) => rate,
            Kind::Sheet => 44100,
            Kind::Dsd => DSD64 / 8,
            Kind::Dop => DSD64 / 16,
        }
    }

    /// Frames of the device in some tenths of a second.
    fn at(self, tenths: u32) -> usize {
        (self.rate() / 10 * tenths) as usize
    }

    /// The bytes of sound in one frame of the device (without the markers of DoP).
    fn frame(self) -> usize {
        if self == Kind::Dsd { 2 } else { 4 }
    }

    /// The bytes of sound in some tenths of a second.
    fn bytes(self, tenths: u32) -> usize {
        self.at(tenths) * self.frame()
    }
}

/// A song of five seconds, then one of four, and the first heard up to its fourth second: all of it is
/// written, and the first second of the next one too. The body is handed the sound of each.
fn in_the_last_stretch(kind: Kind, body: impl FnOnce(&Scene, &[Vec<u8>])) {
    scene(|s| {
        let songs = match kind {
            Kind::Files(rate) => s
                .songs(&[(rate, 5), (rate, 4)])
                .iter()
                .map(|song| bytes_of(song))
                .collect(),
            Kind::Sheet => s.sheet(),
            Kind::Dsd | Kind::Dop => s.dsd(kind),
        };
        s.player.play();
        s.hear(kind.at(40));
        s.wait("the device is full again", || s.device.full());
        s.wait("the place in the first song", || s.near(4 * SECOND));
        s.wait("what the player said was read", || !s.context.pending());
        body(s, &songs);
    });
}

impl Scene {
    /// The two songs of a cue sheet, over one file, with the mode on and confirmed.
    fn sheet(&self) -> Vec<Vec<u8>> {
        let songs = self.sheet_alone();
        self.player.set_exclusive(true);
        self.player.confirm_exclusive();
        songs
    }

    fn sheet_alone(&self) -> Vec<Vec<u8>> {
        let whole = self.add(&[(44100, 9)]).remove(0);
        let read = self.player.tracks().remove(0);
        self.player.clear();
        let song = |from, to, seconds| {
            let mut song = read.clone();
            (song.cue, song.duration) = (Some(Span { from, to }), Some(seconds * SECOND));
            song
        };
        self.player
            .append(vec![song(0, Some(5 * 75), 5), song(5 * 75, None, 4)]);
        let (first, second) = whole.split_at(5 * 44100);
        vec![bytes_of(first), bytes_of(second)]
    }

    fn dsd(&self, kind: Kind) -> Vec<Vec<u8>> {
        self.device.accept(Capabilities {
            samples: if kind == Kind::Dsd {
                vec![Sample::S16]
            } else {
                vec![Sample::S16, Sample::S24]
            },
            rates: vec![44100, kind.rate()],
            channels: vec![2],
            dsd: if kind == Kind::Dsd {
                vec![DsdLayout::U8]
            } else {
                Vec::new()
            },
        });
        let mut songs = Vec::new();
        for (n, seconds) in [5, 4].into_iter().enumerate() {
            let bits = dsd_bits(2, (DSD64 / 8 * seconds) as usize, 7 + n as u64);
            let path = path_in(&self.dir, &format!("{n}.dsf"));
            write_dsf(&path, &bits, DSD64, true);
            let mut track = Track::from_path(&path);
            probe::fill(&mut track, &self.dir.path().join("cache"));
            self.player.append(vec![track]);
            // the bytes of the two channels in turn
            songs.push(bits[0].iter().zip(&bits[1]).flat_map(|(a, b)| [*a, *b]).collect());
        }
        self.player.set_exclusive(true);
        self.player.confirm_exclusive();
        songs
    }

    /// The sound that was heard, as the songs are told: for DoP, the bits taken back out of each
    /// opening, whose markers must never stop taking turns.
    fn sound(&self, kind: Kind) -> Vec<u8> {
        let heard = self.device.heard();
        if kind != Kind::Dop {
            return heard;
        }
        let mut seams = self.device.seams();
        seams.push(heard.len());
        let mut sound = Vec::new();
        for opening in seams.windows(2) {
            for (n, frame) in heard[opening[0]..opening[1]]
                .as_chunks::<6>()
                .0
                .iter()
                .enumerate()
            {
                let marker = [0x05, 0xFA][n % 2];
                assert_eq!((frame[2], frame[5]), (marker, marker), "frame {n} of an opening");
                sound.extend([frame[1], frame[4], frame[0], frame[3]]);
            }
        }
        sound
    }

    /// Waits without running the main loop: the window hears of nothing meanwhile.
    fn wait_unheard(&self, what: &str, mut done: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !done() {
            assert!(
                std::time::Instant::now() < end,
                "{what}: at {:?}",
                self.player.position()
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Song `at` turns out to be one the device, which has said what it takes, does not take.
    fn not_for_the_device(&self, at: usize) {
        self.player.update(self.player.tracks()[at].id, |track| {
            track.sound = Some(FileFormat {
                sample: Sample::S24,
                rate: 44100,
                channels: 2,
            });
        });
        assert!(
            self.player.tracks()[at].refusal.is_some(),
            "the device does not take it"
        );
    }

    fn ended(&self) -> bool {
        self.events.borrow().contains(&Event::Ended)
    }

    /// Lets the device play to the end of the Fila.
    fn to_the_end(&self) {
        self.wait("the Fila ends", || {
            self.device.play(4000);
            self.ended()
        });
    }
}

#[test]
fn the_song_changes_when_its_end_is_heard_and_the_last_one_reaches_its_end() {
    for kind in KINDS {
        in_the_last_stretch(kind, |s, songs| {
            assert_eq!(
                s.player.current(),
                Some(0),
                "{kind:?}: the first song still sounds"
            );
            s.hear(kind.at(9));
            s.wait("the place near its end", || s.near(49 * SECOND / 10));
            assert_eq!(s.player.current(), Some(0));
            s.hear(kind.at(2));
            s.wait("the second song", || s.player.current() == Some(1));
            s.wait("its first tenth", || s.near(SECOND / 10));
            // the last song: all written, and heard to its end, which its place reaches
            s.hear(kind.at(37));
            s.wait("two tenths from the end", || s.near(38 * SECOND / 10));
            s.wait_unheard("the place at the very end", || {
                s.device.play(kind.at(1) / 10);
                s.near(4 * SECOND)
            });
            assert!(!s.ended());
            s.wait("the Fila ends", || s.ended());
            assert!(s.sound(kind) == songs.concat(), "{kind:?}: every sample once");
            assert_eq!(s.device.opened(), 1);
        });
    }
}

#[test]
fn the_song_changes_when_its_end_is_heard_when_the_device_is_opened_again_between_them() {
    scene(|s| {
        let songs = s.songs(&[(44100, 5), (96000, 1)]);
        s.player.play();
        s.hear(45 * 4410);
        s.wait("the place in the first song", || s.near(45 * SECOND / 10));
        assert_eq!(s.player.current(), Some(0));
        s.hear(3 * 4410);
        s.wait("the place near its end", || s.near(48 * SECOND / 10));
        assert_eq!((s.player.current(), s.device.opened()), (Some(0), 1));
        s.to_the_end();
        assert!(s.device.heard() == bytes_of(&songs.concat()));
        assert_eq!(s.device.opened(), 2);
    });
}

/// A song that does not fill the device: it sounds, and its place goes on.
#[test]
fn a_song_shorter_than_what_the_device_holds_is_followed_to_its_end() {
    scene(|s| {
        let songs = s.songs(&[(44100, 1)]);
        s.player.play();
        s.hear(5 * 4410);
        s.wait("half of it", || s.near(SECOND / 2));
        assert!(!s.ended());
        s.to_the_end();
        assert!(s.device.heard() == bytes_of(&songs[0]));
    });
}

#[test]
fn a_pause_in_the_last_stretch_loses_nothing() {
    for kind in KINDS {
        in_the_last_stretch(kind, |s, songs| {
            s.player.pause();
            assert_eq!(s.player.current(), Some(0));
            s.is_at(4 * SECOND, "paused");
            pump(&s.context, 50);
            s.player.play();
            s.to_the_end();
            assert!(
                s.sound(kind) == songs.concat(),
                "{kind:?}: the rest of the first song, then the second"
            );
        });
        // and at the end of the Fila, where nothing more is written
        in_the_last_stretch(kind, |s, songs| {
            s.hear(kind.at(40));
            s.wait("the place in the last song", || s.near(3 * SECOND));
            s.player.pause();
            s.is_at(3 * SECOND, "paused");
            s.player.play();
            s.to_the_end();
            assert!(
                s.sound(kind) == songs.concat(),
                "{kind:?}: the end of the last song"
            );
        });
    }
}

#[test]
fn a_seek_in_the_last_stretch_lands_in_the_song_that_sounds() {
    for kind in KINDS {
        for tenths in [10, 45] {
            in_the_last_stretch(kind, |s, songs| {
                let place = u64::from(tenths) * SECOND / 10;
                s.player.seek(place);
                assert_eq!(s.player.current(), Some(0));
                s.is_at(place, "the place asked for, at once");
                s.to_the_end();
                let wanted = [
                    &songs[0][..kind.bytes(40)],
                    &songs[0][kind.bytes(tenths)..],
                    &songs[1],
                ]
                .concat();
                assert!(
                    s.sound(kind) == wanted,
                    "{kind:?}, to {place}: from there on, then the next song"
                );
            });
        }
    }
}

/// A finger on the bar is a jump at every movement. The device is opened once for all of them, for the
/// last place asked for.
#[test]
fn dragging_the_bar_in_the_last_stretch_opens_the_device_once() {
    for kind in [Kind::Files(44100), Kind::Sheet] {
        in_the_last_stretch(kind, |s, songs| {
            let opened = s.device.opened();
            // a machine that stops for longer than the player waits for the next movement is a pause of
            // the finger, and there the device may open
            let mut stops = 0;
            let mut last = std::time::Instant::now();
            for movement in 0..20 {
                let place = (45 - movement) * SECOND / 10;
                if last.elapsed().as_millis() > 150 {
                    stops += 1;
                }
                last = std::time::Instant::now();
                s.player.seek(place);
                assert_eq!(s.player.current(), Some(0));
                s.is_at(place, "the place asked for, at once");
                assert_eq!(s.player.state(), State::Playing);
                pump(&s.context, 40);
            }
            s.to_the_end();
            let openings = s.device.opened() - opened;
            assert!(
                (1..=1 + stops).contains(&openings),
                "{kind:?}: {openings} openings for one drag, {stops} stops"
            );
            let wanted = [
                &songs[0][..kind.bytes(40)],
                &songs[0][kind.bytes(26)..],
                &songs[1],
            ]
            .concat();
            assert!(s.sound(kind) == wanted, "{kind:?}: from the last place on");
        });
    }
}

/// What else the person may ask while the jumps are waited for.
#[test]
fn a_pause_or_another_song_right_after_a_seek_in_the_last_stretch_holds() {
    let kind = Kind::Files(44100);
    in_the_last_stretch(kind, |s, songs| {
        s.player.seek(2 * SECOND);
        s.player.pause();
        s.is_at(2 * SECOND, "paused");
        let opened = s.device.opened();
        pump(&s.context, 400);
        assert_eq!((s.player.state(), s.device.opened()), (State::Paused, opened));
        s.player.play();
        s.to_the_end();
        let wanted = [
            &songs[0][..kind.bytes(40)],
            &songs[0][kind.bytes(20)..],
            &songs[1],
        ]
        .concat();
        assert!(s.sound(kind) == wanted);
    });
    in_the_last_stretch(kind, |s, songs| {
        s.player.seek(2 * SECOND);
        s.player.next();
        s.to_the_end();
        assert!(s.sound(kind) == [&songs[0][..kind.bytes(40)], &songs[1]].concat());
    });
    in_the_last_stretch(kind, |s, _| {
        s.player.seek(2 * SECOND);
        let opened = s.device.opened();
        s.player.stop();
        pump(&s.context, 400);
        assert_eq!((s.player.state(), s.device.opened()), (State::Stopped, opened));
    });
}

#[test]
fn repeating_the_song_from_its_last_stretch_loses_nothing() {
    let kind = Kind::Files(44100);
    in_the_last_stretch(kind, |s, songs| {
        s.player.set_repeat(koema_onda::player::Repeat::Track);
        s.is_at(4 * SECOND, "the same place");
        s.hear(kind.at(20));
        let wanted = [&songs[0][..], &songs[0][..kind.bytes(10)]].concat();
        assert!(s.sound(kind) == wanted, "its end, and then itself again");
    });
}

// ---- the player has gone on to the next song and the window has not heard of it ----

/// The second song sounds, and the window (the main loop) has not read what the player said.
fn before_the_window_hears(body: impl FnOnce(&Scene, &[Vec<u8>])) {
    in_the_last_stretch(Kind::Files(44100), |s, songs| {
        let mut left = 12 * 4410;
        s.wait_unheard("the second song sounds", || {
            left -= s.device.play(left);
            left == 0 && s.near(SECOND / 5)
        });
        assert_eq!(
            s.player.current(),
            Some(0),
            "the window still shows the first song"
        );
        body(s, songs);
    });
}

#[test]
fn a_click_meant_for_the_song_that_has_just_ended_does_not_move_the_next() {
    before_the_window_hears(|s, songs| {
        s.player.seek(3 * SECOND);
        s.wait("the window hears of the second song", || {
            s.player.current() == Some(1)
        });
        s.is_at(SECOND / 5, "the second song goes on");
        assert!(!s.events.borrow().iter().any(|e| matches!(e, Event::Seeked(_))));
        s.to_the_end();
        assert!(s.device.heard() == songs.concat(), "nothing was moved");
    });
}

#[test]
fn a_pause_before_the_window_hears_of_the_next_song_keeps_the_place_in_that_one() {
    before_the_window_hears(|s, songs| {
        s.player.pause();
        assert_eq!(s.player.current(), Some(1), "the song that was sounding");
        s.is_at(SECOND / 5, "paused");
        s.player.play();
        s.to_the_end();
        assert!(s.device.heard() == songs.concat());
    });
}

// ---- the shared mode ----

/// Through GStreamer: the next song is on its way long before, and the window goes on showing the first
/// until all of it has reached the device (here, a sink that takes it at the speed of the clock).
#[test]
fn in_the_shared_mode_the_song_does_not_change_before_its_end_reaches_the_device() {
    scene(|s| {
        s.add(&[(44100, 2), (44100, 1)]);
        s.player.play();
        let mut reached = 0;
        s.wait("the second song", || {
            // in this order: what the device has is looked at after the window changed
            let changed = s.player.current() == Some(1);
            reached = s.shared.frames();
            changed
        });
        assert!(
            reached >= 2 * 44100,
            "it changed with {reached} frames at the device, of {}",
            2 * 44100
        );
        assert_eq!(s.device.knocked(), 0);
    });
}

/// A song paused on the device that the device turns out not to take goes on in the shared mode, as the
/// person answered: its place is the one of what sounds.
#[test]
fn a_paused_song_sent_to_the_shared_mode_does_not_leave_the_place_still() {
    scene(|s| {
        let songs = s.songs(&[(44100, 5), (44100, 20)]);
        s.player.play_index(1);
        s.hear(44100);
        s.wait("the place follows", || s.near(SECOND));
        s.not_for_the_device(0);
        s.player.play_index(0);
        s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
        s.wait("the first song sounds in the shared mode", || {
            s.shared.frames() > 4410
        });
        s.player.stop();
        s.player.play_index(1);
        s.hear(3 * 44100);
        s.wait("the place follows", || s.near(3 * SECOND));
        s.player.pause();
        s.not_for_the_device(1);
        s.shared.clear();
        s.player.play();
        s.wait("it sounds in the shared mode", || s.shared.frames() > 4410);
        assert!(
            s.shared.left()[..1000] == songs[1][..1000],
            "the same song, from its beginning"
        );
        s.wait("the place is the one of what sounds", || {
            s.player.position().is_some_and(|at| at > 0 && at < 2 * SECOND)
        });
        assert_eq!(s.player.current(), Some(1));
    });
}

/// The notices say to turn the exclusive mode off: whoever does it, after a device that is gone, that is
/// busy or that does not open, goes on from the same place.
#[test]
fn turning_the_mode_off_as_the_notice_says_goes_on_from_the_same_place() {
    for sheet in [false, true] {
        scene(|s| {
            let song = s.three_seconds_of_the_second(sheet);
            s.device.hold_at(0);
            s.device.wait_until_held();
            s.device.unplug(true);
            s.device.let_go();
            s.wait("the notice", || !s.notices().is_empty());
            assert!(matches!(s.notices()[0], Notice::DeviceLost(_)));
            s.player.set_exclusive(false);
            s.waits_at(3 * SECOND, "gone");
            s.goes_on_in_the_shared_mode(&song, 3, "gone");
        });
        for missing in [Missing::Busy, Missing::Shut] {
            scene_with_a_server("turned-off", |s, _bus, server| {
                let what = format!("{missing:?}, sheet: {sheet}");
                let song = s.three_seconds_of_the_second(sheet);
                s.player.pause();
                s.wait("the server has the card", || server.retaken.get() > 0);
                match missing {
                    Missing::Busy => server.answer.set(Answer::No),
                    Missing::Shut => s.device.refuse(true),
                }
                s.player.play();
                s.wait("the notice", || !s.notices().is_empty());
                match (missing, &s.notices()[0]) {
                    (Missing::Busy, Notice::Busy) | (Missing::Shut, Notice::CannotOpen(_)) => {}
                    (_, other) => panic!("{what}: {other:?}"),
                }
                s.player.set_exclusive(false);
                s.waits_at(3 * SECOND, &what);
                s.goes_on_in_the_shared_mode(&song, 3, &what);
            });
        }
    }
}

/// And a jump made right after play, before the shared mode sounds, is the one that counts.
#[test]
fn a_jump_while_the_shared_mode_goes_on_from_a_place_is_where_it_goes_on() {
    for sheet in [false, true] {
        scene(|s| {
            let song = s.three_seconds_of_the_second(sheet);
            s.player.pause();
            s.player.set_exclusive(false);
            s.player.play();
            s.player.seek(SECOND);
            assert_eq!(s.player.position(), Some(SECOND), "sheet: {sheet}");
            s.wait("the end", || s.ended());
            let left = s.shared.left();
            assert!(
                left == left_of(&song[44100 * 4..]),
                "sheet: {sheet}: all from 1 s to the end"
            );
        });
    }
}

/// The same when the song already sounded in the shared mode, by the person's answer, and waits there.
#[test]
fn a_song_paused_in_the_shared_mode_by_the_answer_keeps_its_place_when_the_mode_is_turned_off() {
    scene(|s| {
        let songs = s.songs(&[(44100, 3), (44100, 1)]);
        // the device says what it takes
        s.player.play_index(1);
        s.hear(44100);
        s.not_for_the_device(0);
        s.player.play_index(0);
        s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
        s.wait("it sounds in the shared mode", || {
            s.player.position() > Some(SECOND / 2)
        });
        s.player.pause();
        pump(&s.context, 200);
        let place = s.player.position().unwrap();
        s.player.set_exclusive(false);
        assert_eq!(
            (s.player.state(), s.player.position()),
            (State::Paused, Some(place))
        );
        s.player.play();
        s.wait("the end", || s.ended());
        assert!(s.shared.left() == songs.concat(), "all of both songs, once");
    });
}

/// The volume of the device: a number from 0 to 100.
struct Level(Rc<std::cell::Cell<i64>>);

impl Control for Level {
    fn range(&self) -> (i64, i64) {
        (0, 100)
    }
    fn get(&mut self) -> Result<i64, MixerError> {
        Ok(self.0.get())
    }
    fn set(&mut self, raw: i64) -> Result<(), MixerError> {
        self.0.set(raw);
        Ok(())
    }
}

/// A song the device does not take sounded in the shared mode, and the next one is the device's again:
/// the pause, the jump and the volume are the device's too, however that song was reached.
fn the_song_after_one_sent_to_the_shared_mode_obeys(by_itself: bool) {
    scene(|s| {
        let level = Rc::new(std::cell::Cell::new(50));
        let kept = level.clone();
        s.player
            .set_volume_finder(move |_| Some(Volume::new(Box::new(Level(kept.clone()))).unwrap()));
        let songs = s.songs(&[(44100, 1), (44100, 20)]);
        s.player.play_index(1);
        s.hear(44100);
        s.not_for_the_device(0);
        s.player.play_index(0);
        s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
        s.wait("the first song in the shared mode", || s.shared.frames() > 4410);
        assert!(
            s.player.volume_applies(),
            "the program's volume, in the shared mode"
        );
        assert!(!s.player.set_device_volume(0.1));
        if !by_itself {
            s.player.play_index(1);
        }
        let before = s.device.heard().len();
        s.hear(3 * 44100);
        assert_eq!(s.player.current(), Some(1));
        s.wait("the place follows", || s.near(3 * SECOND));

        s.player.pause();
        pump(&s.context, 50);
        assert_eq!(s.player.state(), State::Paused);
        assert_eq!(s.device.play(4410), 0, "paused, the device is silent");
        s.is_at(3 * SECOND, "paused");
        s.player.seek(12 * SECOND);
        s.is_at(12 * SECOND, "the place asked for");
        assert!(!s.player.volume_applies());
        assert!(s.player.set_device_volume(0.8), "the slider is the device's");
        assert_eq!(level.get(), 80);
        s.player.play();
        let after = before + 3 * 44100 * 4;
        assert!(
            s.first_heard(after) == bytes_of(&songs[1][12 * 44100..12 * 44100 + 1000]),
            "it goes on from there"
        );
    });
}

#[test]
fn a_song_chosen_after_one_sent_to_the_shared_mode_obeys_on_the_device() {
    the_song_after_one_sent_to_the_shared_mode_obeys(false);
}

#[test]
fn a_song_that_follows_one_sent_to_the_shared_mode_obeys_on_the_device() {
    the_song_after_one_sent_to_the_shared_mode_obeys(true);
}

// ---- a file just opened: it is read first, then the card is asked for, then the device opens

impl Scene {
    /// A song of `seconds` whose file was not read yet, last in the Fila; the reader answers when the test
    /// says so ([`Scene::read`]).
    fn unread(&self, seconds: u32) -> (usize, Vec<u8>) {
        let samples: Vec<i16> = (0..44100 * seconds)
            .map(|at| ((at + 1).wrapping_mul(2_654_435_761) >> 16) as i16)
            .collect();
        let path = path_in(&self.dir, "just-opened.wav");
        write_wav(&path, 44100, &samples);
        self.player.append(vec![Track::from_path(&path)]);
        (self.player.tracks().len() - 1, bytes_of(&samples))
    }

    fn read(&self, at: usize) {
        let mut track = self.player.tracks()[at].clone();
        probe::fill(&mut track, &self.dir.path().join("cache"));
        self.player.update(track.id, |kept| *kept = track.clone());
    }
}

/// A file opened over a song: the card is not let go of while the file is read, or the sound server takes
/// it back and may not let go again in time.
#[test]
fn a_file_just_opened_over_a_song_does_not_let_go_of_the_card() {
    scene_with_a_server("just-opened", |s, _bus, server| {
        s.three_seconds_of_the_second(false);
        assert_eq!(server.asked.borrow().len(), 1);
        // from here on the server would not answer
        server.answer.set(Answer::Silence);
        let (at, song) = s.unread(4);
        let before = s.device.heard().len();
        s.player.play_index(at);
        pump(&s.context, 200);
        assert!(s.player.waiting_for_reading());
        assert_eq!(server.retaken.get(), 0, "the card stays Onda's");
        s.read(at);
        assert!(s.first_heard(before) == song[..4000]);
        assert_eq!(s.player.state(), State::Playing);
        assert_eq!((server.asked.borrow().len(), s.notices().len()), (1, 0));
    });
}

/// The same when the Fila comes by itself to a file that was not read.
#[test]
fn a_fila_that_comes_to_a_file_not_read_does_not_let_go_of_the_card() {
    scene_with_a_server("next-unread", |s, _bus, server| {
        s.songs(&[(44100, 1)]);
        let (at, song) = s.unread(4);
        s.player.play_index(0);
        s.wait("the song ends and the file is waited for", || {
            s.device.play(4000);
            s.player.waiting_for_reading()
        });
        server.answer.set(Answer::Silence);
        pump(&s.context, 200);
        assert_eq!(server.retaken.get(), 0, "the card stays Onda's");
        let before = s.device.heard().len();
        s.read(at);
        assert!(s.first_heard(before) == song[..4000]);
        assert_eq!((server.asked.borrow().len(), s.notices().len()), (1, 0));
    });
}

/// The card kept for a file that is being read goes back when that file does not come to play.
#[test]
fn the_card_kept_for_a_file_that_is_read_goes_back_when_it_does_not_play() {
    type Ends = fn(&Scene, usize);
    let ends: [(&str, Ends); 5] = [
        ("pause", |s, _| s.player.pause()),
        ("stop", |s, _| s.player.stop()),
        ("clear", |s, _| s.player.clear()),
        ("mode off", |s, _| s.player.set_exclusive(false)),
        ("a file that does not play", |s, at| {
            std::fs::write(s.player.tracks()[at].path.clone(), b"no sound").unwrap();
            s.read(at);
        }),
    ];
    for (what, end) in ends {
        scene_with_a_server("goes-back", |s, _bus, server| {
            s.three_seconds_of_the_second(false);
            let (at, _) = s.unread(4);
            s.player.play_index(at);
            pump(&s.context, 100);
            assert_eq!(server.retaken.get(), 0, "{what}");
            end(s, at);
            s.wait(what, || server.retaken.get() == 1);
        });
    }
}

/// A jump asked for on the bus before the device is had is where the song starts.
#[test]
fn a_jump_asked_for_before_the_device_is_had_is_where_the_song_starts() {
    use koema_onda::mpris;
    let methods = ["Seek", "SetPosition", "the keys"];
    for (asked, method) in [false, true]
        .iter()
        .flat_map(|&asked| methods.map(|m| (asked, m)))
    {
        let what = format!("the card is being asked for: {asked}, {method}");
        scene_with_a_server("early-jump", |s, bus, _server| {
            s.songs(&[(44100, 1)]);
            let hooks = mpris::Hooks {
                raise: Box::new(|| {}),
                quit: Box::new(|| {}),
                open: Box::new(|_| {}),
            };
            let _service = mpris::Service::start(&bus.connect(), &s.player, hooks).unwrap();
            let client = bus.connect();
            let (at, song) = s.unread(8);
            s.device.shut_the_door();
            let call = |method: &str, args: glib::Variant| {
                let sent = client.call_future(
                    Some(mpris::BUS_NAME),
                    mpris::PATH,
                    mpris::PLAYER,
                    method,
                    Some(&args),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                );
                s.context.block_on(sent).unwrap();
            };
            // the name is had before the song is asked for
            pump(&s.context, 100);
            s.player.play_index(at);
            if asked {
                // the server is asked on the main loop, which only turns to serve the call
                s.read(at);
                assert!(!s.player.waiting_for_reading() && s.device.knocked() == 0);
            }
            assert!(s.player.can_seek(), "{what}");
            assert_eq!(s.player.position(), asked.then_some(0), "{what}");
            // the bar can be moved once the length is known
            assert_eq!(s.player.duration(), asked.then_some(8 * SECOND), "{what}");
            if method == "the keys" {
                s.player.skip(5);
            } else if method == "Seek" {
                call(method, (5_000_000i64,).to_variant());
            } else {
                let id = format!("/org/koema/Onda/track/{}", s.player.tracks()[at].id);
                let id = glib::variant::ObjectPath::try_from(id).unwrap();
                call(method, (id, 5_000_000i64).to_variant());
            }
            assert_eq!(s.player.position(), Some(5 * SECOND), "{what}");
            if !asked {
                s.read(at);
            }
            let before = s.device.heard().len();
            s.device.open_the_door();
            assert!(s.first_heard(before) == song[5 * 44100 * 4..][..4000], "{what}");
        });
    }
}

/// A jump past the end of a file whose length was not known yet does not skip the song.
#[test]
fn a_jump_past_the_end_of_a_file_not_read_yet_starts_it_from_its_beginning() {
    scene(|s| {
        s.songs(&[(44100, 1)]);
        let (at, song) = s.unread(3);
        s.player.play_index(at);
        s.player.seek(5 * SECOND);
        s.read(at);
        assert!(s.first_heard(0) == song[..4000]);
        assert_eq!(s.player.current(), Some(at));
    });
}

/// The exclusive mode turned off while a song sounds: it goes on, in the shared mode.
#[test]
fn a_song_that_sounds_goes_on_from_its_place_when_the_exclusive_mode_is_turned_off() {
    for sheet in [false, true] {
        scene(|s| {
            let song = s.three_seconds_of_the_second(sheet);
            let place = s.player.position().unwrap();
            s.player.set_exclusive(false);
            assert_eq!(
                (s.player.state(), s.player.position()),
                (State::Playing, Some(place))
            );
            s.wait("the end", || s.ended());
            let sound = s.shared.left();
            let all = left_of(&song);
            let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
            assert!(
                (first.saturating_sub(2)..first + 3).any(|at| sound == all[at..]),
                "sheet: {sheet}: from {place} to the end"
            );
        });
    }
}

/// The exclusive mode turned on while a song waits in the shared mode: it goes on from there on the
/// device, also after the volume warning.
#[test]
fn a_paused_song_goes_on_from_its_place_when_the_exclusive_mode_is_turned_on() {
    for warned in [true, false] {
        scene(|s| {
            let songs = s.songs(&[(44100, 1), (44100, 20)]);
            s.player.set_exclusive(false);
            if !warned {
                // another device, for which the warning was not given yet
                let device = Some("hw:4091".to_owned());
                s.player.configure_exclusive(Settings { device, dop: true }, None);
            }
            s.player.play_index(1);
            s.wait("it sounds", || s.shared.frames() > 22050);
            s.player.pause();
            pump(&s.context, 200);
            let place = s.player.position().unwrap();
            assert!(place > SECOND / 10);
            s.player.set_exclusive(true);
            assert_eq!(
                (s.player.state(), s.player.position()),
                (State::Paused, Some(place))
            );
            s.player.play();
            assert_eq!(s.player.waiting_for_confirmation(), !warned);
            s.player.confirm_exclusive();
            let sound = s.first_heard(0);
            let all = bytes_of(&songs[1]);
            let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
            assert!(
                (first.saturating_sub(2)..first + 3).any(|at| sound == all[at * 4..][..sound.len()]),
                "warned: {warned}: from {place}"
            );
        });
    }
}

/// Whoever is told that the mode changed, and asks at once, hears that the paused song can be moved.
#[test]
fn a_paused_song_can_be_moved_in_the_very_event_that_says_the_mode_changed() {
    scene(|s| {
        s.three_seconds_of_the_second(false);
        s.player.pause();
        let heard = Rc::new(RefCell::new(Vec::new()));
        let (kept, player) = (heard.clone(), s.player.clone());
        s.player.connect(move |event| {
            if matches!(event, Event::Mode | Event::Queue) {
                kept.borrow_mut().push((player.can_seek(), player.position()));
            }
        });
        for on in [false, true] {
            s.player.set_exclusive(on);
            let heard = std::mem::take(&mut *heard.borrow_mut());
            assert!(!heard.is_empty());
            assert!(
                heard.iter().all(|&said| said == (true, Some(3 * SECOND))),
                "on: {on}: {heard:?}"
            );
        }
    });
}

// ---- the question of the volume, while a song sounds in the shared mode

/// A song that sounds in the shared mode, and the question on the screen.
fn asked_while_it_sounds(body: impl Fn(&Scene, &[i16])) {
    scene(|s| {
        let songs = s.songs(&[(44100, 1), (44100, 4)]);
        s.player.set_exclusive(false);
        // another device, for which the question was not answered yet
        let device = Some("hw:4091".to_owned());
        s.player.configure_exclusive(Settings { device, dop: true }, None);
        s.player.play_index(1);
        s.wait("it sounds", || s.shared.frames() > 22050);
        s.player.set_exclusive(true);
        assert!(s.player.waiting_for_confirmation());
        assert!(
            s.player.position() > Some(SECOND / 10),
            "the place of what sounds"
        );
        body(s, &songs[1]);
    });
}

#[test]
fn a_pause_while_the_question_waits_silences_the_song_and_keeps_its_place() {
    type Answers = [(&'static str, fn(&Player)); 3];
    let answers: Answers = [
        ("none", |_| {}),
        ("cancel", |player| player.cancel_exclusive()),
        ("continue", |player| player.confirm_exclusive()),
    ];
    for (answer, say) in answers {
        asked_while_it_sounds(|s, song| {
            s.player.pause();
            pump(&s.context, 200);
            let (place, frames) = (s.player.position().unwrap(), s.shared.frames());
            assert!(place > SECOND / 10, "{answer}: {place}");
            pump(&s.context, 400);
            assert_eq!(s.shared.frames(), frames, "{answer}: nothing sounds in a pause");
            say(&s.player);
            assert_eq!(
                (s.player.state(), s.player.position()),
                (State::Paused, Some(place)),
                "{answer}"
            );
            s.player.play();
            if answer == "continue" {
                let sound = s.first_heard(0);
                let all = bytes_of(song);
                let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
                assert!(
                    (first.saturating_sub(2)..first + 3).any(|at| sound == all[at * 4..][..sound.len()]),
                    "from {place}"
                );
            } else {
                s.wait("the end", || s.ended());
                assert!(s.shared.left() == song, "{answer}: all of it, once");
            }
        });
    }
}

#[test]
fn the_question_cancelled_leaves_the_song_that_sounds_untouched() {
    asked_while_it_sounds(|s, song| {
        s.player.cancel_exclusive();
        assert_eq!(s.player.state(), State::Playing);
        s.wait("the end", || s.ended());
        assert!(s.shared.left() == song, "all of it, once");
    });
}

/// The exclusive mode turned on while a song sounds: it goes on from there on the device, once the
/// question is answered, or at once if it was answered before.
#[test]
fn a_song_that_sounds_goes_on_from_its_place_when_the_exclusive_mode_is_turned_on() {
    let goes_on = |s: &Scene, song: &[i16], place: u64| {
        let sound = s.first_heard(0);
        let all = bytes_of(song);
        // it sounds on in the shared mode until the device is asked for
        let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
        let near = first.saturating_sub(2)..first + 4410;
        assert!(
            near.into_iter().any(|at| all[at * 4..].starts_with(&sound)),
            "from {place}"
        );
        assert!(s.player.position() >= Some(place));
    };
    asked_while_it_sounds(|s, song| {
        pump(&s.context, 300);
        let place = s.player.position().unwrap();
        s.player.confirm_exclusive();
        goes_on(s, song, place);
    });
    scene(|s| {
        let songs = s.songs(&[(44100, 1), (44100, 4)]);
        s.player.set_exclusive(false);
        s.player.play_index(1);
        s.wait("it sounds", || s.shared.frames() > 22050);
        let place = s.player.position().unwrap();
        s.player.set_exclusive(true);
        assert!(!s.player.waiting_for_confirmation());
        goes_on(s, &songs[1], place);
    });
    // a file that was not read is read first
    scene(|s| {
        s.songs(&[(44100, 1)]);
        s.player.set_exclusive(false);
        let (at, song) = s.unread(4);
        s.player.play_index(at);
        s.wait("it sounds", || s.shared.frames() > 22050);
        let place = s.player.position().unwrap();
        s.player.set_exclusive(true);
        assert!(s.player.waiting_for_reading());
        s.read(at);
        goes_on(s, &left_of(&song), place);
    });
}

/// The exclusive mode turned on for a song that sounds and that the device does not take: sent to the shared
/// mode by the person's answer, it goes on from where it was. When its turn comes again it starts from its
/// beginning, as every song does.
#[test]
fn a_song_that_sounds_and_the_device_does_not_take_goes_on_from_its_place_in_the_shared_mode() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Refused {
        /// The device said what it takes before.
        Known,
        /// The device says so when it is opened for the song.
        OnOpening,
        /// The same, after the question of the volume.
        AfterTheWarning,
        /// The file was not read when the mode was turned on.
        Unread,
        /// The song waited in a pause when the mode was turned on.
        Paused,
        /// The person moved the song after turning the mode on, before the device was opened.
        Moved,
    }
    use Refused::*;
    for how in [Known, OnOpening, AfterTheWarning, Unread, Paused, Moved] {
        scene(|s| {
            s.device.accept(Capabilities {
                samples: vec![Sample::S16],
                rates: vec![48000],
                channels: vec![2],
                dsd: Vec::new(),
            });
            let songs = s.songs(&[(48000, 1), (44100, 4)]);
            if how == Known {
                s.player.play_index(0);
                s.hear(4800);
            }
            s.player.set_exclusive(false);
            if how == AfterTheWarning {
                let device = Some("hw:4091".to_owned());
                s.player.configure_exclusive(Settings { device, dop: true }, None);
            }
            let id = s.player.tracks()[1].id;
            if how == Unread {
                s.player.update(id, |track| track.read = false);
            }
            s.shared.clear();
            s.player.play_index(1);
            s.wait("it sounds", || s.shared.frames() > 22050);
            if how == Paused {
                s.player.pause();
                pump(&s.context, 200);
            }
            let (mut place, before) = (s.player.position().unwrap(), s.device.heard().len());
            s.player.set_exclusive(true);
            match how {
                Known | OnOpening => {}
                AfterTheWarning => {
                    // it goes on while the question waits
                    let heard = s.shared.frames();
                    s.wait("it goes on", || s.shared.frames() > heard + 22050);
                    place = s.player.position().unwrap();
                    s.player.confirm_exclusive();
                }
                Unread => s.player.update(id, |track| track.read = true),
                Paused => s.player.play(),
                Moved => {
                    place = 2 * SECOND;
                    s.player.seek(place);
                }
            }
            s.wait("the question", || s.player.question().is_some());
            assert_eq!(s.device.heard().len(), before, "{how:?}: not on the device");
            s.shared.clear();
            s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
            s.wait("the end", || s.ended());
            let (sound, song) = (s.shared.left(), &songs[1]);
            let from = song.len() - sound.len().min(song.len());
            assert!(sound == song[from..], "{how:?}: to the end, in one piece");
            let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
            assert!(
                (first.saturating_sub(2)..first + 8820).contains(&from),
                "{how:?}: from {from}, not {first}"
            );

            // its turn comes in the Fila, after the song that the device plays; after a stop; chosen
            for again in ["its turn", "stop and play", "chosen"] {
                if again != "its turn" {
                    s.player.stop();
                }
                s.shared.clear();
                if again == "chosen" {
                    s.player.play_index(1);
                } else {
                    s.player.play();
                    assert_eq!(s.player.current(), Some(usize::from(again != "its turn")));
                }
                s.wait("it sounds again", || {
                    s.device.play(4800);
                    s.shared.frames() > 4410
                });
                assert!(
                    s.shared.left()[..1000] == song[..1000],
                    "{how:?}, {again}: from its beginning"
                );
            }
        });
    }
}

fn takes_only(s: &Scene, rate: u32) {
    s.device.accept(Capabilities {
        samples: vec![Sample::S16],
        rates: vec![rate],
        channels: vec![2],
        dsd: Vec::new(),
    });
}

/// A song sounds in the shared mode with the question of the volume on the screen, for a device that takes only
/// 48000 a second.
fn the_question_waits(s: &Scene) {
    takes_only(s, 48000);
    s.player.set_exclusive(false);
    let device = Some("hw:4091".to_owned());
    s.player.configure_exclusive(Settings { device, dop: true }, None);
    // however late the machine is, the song does not end before the question is on the screen
    s.player.set_repeat(Repeat::Track);
    s.player.play_index(0);
    s.wait("it sounds", || s.shared.frames() > 4410);
    s.player.set_exclusive(true);
    s.player.set_repeat(Repeat::Off);
    assert!(s.player.waiting_for_confirmation());
}

/// The Fila went on to the second, which has sounded for half a second.
fn the_second_sounds(s: &Scene) {
    s.wait("the second sounds", || {
        s.player.current() == Some(1) && s.player.position().is_some_and(|at| at > SECOND / 2)
    });
}

/// The Fila goes on to another song while the question of the volume waits: that one is what sounds when the
/// person answers, so it is the one that goes on from its place if the device does not take it.
#[test]
fn the_song_the_fila_went_on_to_during_the_question_of_the_volume_goes_on_from_its_place_too() {
    for unread in [false, true] {
        goes_on_from_where_the_fila_went_to(unread, false);
    }
}

/// The same, with that song in a pause when the person answers, and played afterwards.
#[test]
fn the_song_the_fila_went_on_to_paused_during_the_question_of_the_volume_goes_on_from_its_place_too() {
    for unread in [false, true] {
        goes_on_from_where_the_fila_went_to(unread, true);
    }
}

fn goes_on_from_where_the_fila_went_to(unread: bool, paused: bool) {
    scene(|s| {
        let songs = s.songs(&[(44100, 1), (44100, 4)]);
        the_question_waits(s);
        the_second_sounds(s);
        let id = s.player.tracks()[1].id;
        if unread {
            s.player.update(id, |track| track.read = false);
        }
        if paused {
            s.player.pause();
            pump(&s.context, 200);
        }
        // the song sounds on between this place and the one the answer finds: by the time that passes
        let asked = std::time::Instant::now();
        let place = s.player.position().unwrap();
        s.player.confirm_exclusive();
        let passed = (asked.elapsed().as_secs_f64() * 44100.0) as usize;
        if paused {
            s.player.play();
        }
        if unread {
            s.player.update(id, |track| track.read = true);
        }
        s.wait("the question", || s.player.question().is_some());
        s.shared.clear();
        s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
        s.wait("the end", || s.ended());
        let (sound, song) = (s.shared.left(), &songs[1]);
        let from = song.len() - sound.len().min(song.len());
        assert!(sound == song[from..], "to the end, in one piece");
        let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
        assert!(
            (first.saturating_sub(2)..first + passed + 8820).contains(&from),
            "unread: {unread}, paused: {paused}: from {from}, not {first}"
        );
    });
}

/// The song the Fila went on to is not read yet, and sounds past the end its file claims.
#[test]
fn an_unread_song_past_the_end_it_claims_goes_on_from_its_place_after_the_question_of_the_volume() {
    scene(|s| {
        s.songs(&[(44100, 1)]);
        s.joined();
        the_question_waits(s);
        s.wait("past the end it claims", || {
            s.player.current() == Some(1) && s.player.position() > Some(5 * SECOND + SECOND / 2)
        });
        let place = s.player.position().unwrap() as f64 / SECOND as f64;
        s.player.confirm_exclusive();
        assert!(s.player.waiting_for_reading());
        s.read(1);
        s.wait("the question", || s.player.question().is_some());
        s.shared.clear();
        s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
        s.wait("it sounds in the shared mode", || s.shared.frames() > 8820);
        let at = second_of(&s.shared.left()[..8820]);
        assert!(
            (at - place).abs() < 0.5,
            "the sound is of second {at}, not {place}"
        );
    });
}

/// A place asked for in a song is of that song: the person goes on at once to one not read yet, and answers
/// the question of the volume while it is read. It starts from its beginning.
#[test]
fn a_song_not_read_yet_does_not_take_the_place_asked_for_in_the_one_before() {
    for jump in [true, false] {
        scene(|s| {
            s.songs(&[(44100, 4)]);
            let (next, song) = s.unread(4);
            if jump {
                the_question_waits(s);
                s.player.seek(2 * SECOND);
            } else {
                // the song is still being brought to its place in the shared mode
                s.player.play_index(0);
                s.hear(2 * 44100);
                s.player.set_exclusive(false);
                let device = Some("hw:4091".to_owned());
                s.player.configure_exclusive(Settings { device, dop: true }, None);
                s.player.set_exclusive(true);
                assert!(s.player.waiting_for_confirmation());
            }
            s.player.play_index(next);
            assert!(s.player.waiting_for_reading());
            assert_eq!(s.player.position(), None, "jump: {jump}: no place yet");
            s.player.confirm_exclusive();
            let before = s.device.heard().len();
            takes_only(s, 44100);
            s.read(next);
            assert!(
                s.first_heard(before) == song[..4000],
                "jump: {jump}: from its beginning"
            );
        });
    }
}

/// A jump past the end of a song not read yet, before the question of the volume is answered: it was not heard
/// there, so the song is not skipped.
#[test]
fn a_jump_past_the_end_of_an_unread_song_during_the_question_of_the_volume_does_not_skip_it() {
    scene(|s| {
        s.songs(&[(44100, 4)]);
        let (next, song) = s.unread(3);
        the_question_waits(s);
        s.player.play_index(next);
        s.player.seek(5 * SECOND);
        s.player.confirm_exclusive();
        takes_only(s, 44100);
        s.read(next);
        assert!(s.first_heard(0) == song[..4000], "from its beginning");
        assert_eq!(s.player.current(), Some(next));
    });
}

/// The song ended, or the person stopped it, while the question of the volume waited: nothing goes on, so the
/// answer starts it from its beginning, also in the shared mode.
#[test]
fn a_song_that_no_longer_sounds_when_the_volume_is_answered_starts_from_its_beginning() {
    for stopped in [false, true] {
        scene(|s| {
            let songs = s.songs(&[(44100, 1)]);
            the_question_waits(s);
            if stopped {
                s.player.stop();
            } else {
                s.wait("the end", || s.ended());
            }
            s.player.confirm_exclusive();
            s.wait("the question", || s.player.question().is_some());
            s.shared.clear();
            s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
            s.wait("it sounds again", || s.shared.frames() > 4410);
            assert!(
                s.shared.left()[..1000] == songs[0][..1000],
                "stopped: {stopped}: from its beginning"
            );
        });
    }
}

/// The Fila goes on to a video while the question of the volume waits: a video always plays in the shared mode,
/// so the answer leaves it as it is, playing or in a pause.
#[test]
fn a_video_the_fila_went_on_to_during_the_question_of_the_volume_plays_on() {
    for paused in [false, true] {
        scene(|s| {
            let songs = s.songs(&[(44100, 1), (44100, 3)]);
            s.player
                .update(s.player.tracks()[1].id, |track| track.video = true);
            the_question_waits(s);
            the_second_sounds(s);
            if paused {
                s.player.pause();
                pump(&s.context, 200);
            }
            let state = s.player.state();
            s.shared.clear();
            s.player.confirm_exclusive();
            assert!(!s.player.waiting_for_confirmation());
            assert_eq!((s.player.state(), s.player.current()), (state, Some(1)));
            if paused {
                // the picture stays on the screen: what shows it is not taken down
                assert_eq!(s.player.playbin().current_state(), gstreamer::State::Paused);
            }
            s.player.play();
            s.wait("the end", || s.ended());
            let (sound, video) = (s.shared.left(), &songs[1]);
            assert!(
                sound.len() > 44100 && video.ends_with(&sound),
                "paused: {paused}: to the end, in one piece"
            );
        });
    }
}

/// After that video, the song that follows goes to the device, and nothing is asked again.
#[test]
fn the_song_after_a_video_the_fila_went_on_to_during_the_question_of_the_volume_goes_to_the_device() {
    scene(|s| {
        let songs = s.songs(&[(44100, 1), (44100, 2), (48000, 1)]);
        s.player
            .update(s.player.tracks()[1].id, |track| track.video = true);
        the_question_waits(s);
        the_second_sounds(s);
        s.player.confirm_exclusive();
        assert_eq!(s.device.knocked(), 0, "the video is not the device's");
        assert!(s.first_heard(0) == bytes_of(&songs[2])[..4000]);
        assert_eq!((s.player.state(), s.player.current()), (State::Playing, Some(2)));
        assert!(!s.player.waiting_for_confirmation() && s.player.question().is_none());
        assert!(
            s.shared.left().ends_with(&songs[1]),
            "the video to its end, in the shared mode"
        );
    });
}

/// The place is only for the song that goes on: chosen again while the question is on the screen, or taken by
/// the device and refused later, it starts from its beginning.
#[test]
fn a_song_chosen_again_or_taken_by_the_device_before_does_not_go_on_from_its_place_in_the_shared_mode() {
    for chosen in [true, false] {
        scene(|s| {
            let accept = |rate| {
                s.device.accept(Capabilities {
                    samples: vec![Sample::S16],
                    rates: vec![rate],
                    channels: vec![2],
                    dsd: Vec::new(),
                })
            };
            accept(if chosen { 48000 } else { 44100 });
            let songs = s.songs(&[(44100, 4)]);
            s.player.set_exclusive(false);
            s.player.play_index(0);
            s.wait("it sounds", || s.shared.frames() > 22050);
            s.player.set_exclusive(true);
            if chosen {
                s.wait("the question", || s.player.question().is_some());
                s.player.play_index(0);
            } else {
                s.hear(22050);
                s.device.unplug(true);
                s.wait("it pauses", || s.player.state() == State::Paused);
                s.device.unplug(false);
                accept(48000);
                s.player.play();
            }
            s.wait("the question", || s.player.question().is_some());
            s.shared.clear();
            s.player.answer_refused(koema_onda::player::OnRefusal::Shared);
            s.wait("it sounds again", || s.shared.frames() > 4410);
            assert!(
                s.shared.left()[..1000] == songs[0][..1000],
                "chosen: {chosen}: from its beginning"
            );
        });
    }
}

/// The person plays, or turns the mode off, instead of answering what to do with a song the device does not take: it
/// goes on from where it was when the question stopped it.
#[test]
fn a_song_stopped_by_the_question_of_the_refused_goes_on_from_its_place_after_a_play_or_with_the_mode_off() {
    use koema_onda::player::OnRefusal::Shared;
    type Does = [(&'static str, fn(&Player)); 5];
    let does: Does = [
        ("play and answer", |player| {
            player.play();
            player.answer_refused(Shared);
        }),
        ("play twice and answer", |player| {
            player.toggle();
            player.toggle();
            player.answer_refused(Shared);
        }),
        ("mode off", |player| player.set_exclusive(false)),
        ("play and mode off", |player| {
            player.play();
            player.set_exclusive(false);
        }),
        ("mode off by the cancel of the volume", |player| {
            player.cancel_exclusive()
        }),
    ];
    for (what, act) in does {
        // the question comes at once; after a pause; or after the one of the volume, when the Fila has gone on to the song
        for before in ["", "a pause", "the volume"] {
            let after_the_volume = before == "the volume";
            scene(|s| {
                let songs = s.songs(&[(44100, 1), (44100, 4)]);
                if after_the_volume {
                    the_question_waits(s);
                    the_second_sounds(s);
                } else {
                    takes_only(s, 48000);
                    s.player.set_exclusive(false);
                    s.player.play_index(1);
                    s.wait("it sounds", || s.shared.frames() > 22050);
                }
                if before == "a pause" {
                    s.player.pause();
                    pump(&s.context, 200);
                }
                // the song sounds on until the mode takes it: by the time that passes
                let (asked, place) = (std::time::Instant::now(), s.player.position().unwrap());
                if after_the_volume {
                    s.player.confirm_exclusive();
                } else {
                    s.player.set_exclusive(true);
                }
                if before == "a pause" {
                    s.player.play();
                }
                let passed = (asked.elapsed().as_secs_f64() * 44100.0) as usize;
                s.wait("the question", || s.player.question().is_some());
                assert_eq!(s.player.state(), State::Stopped);
                s.shared.clear();
                act(&s.player);
                assert!(s.player.question().is_none());
                s.wait("the end", || s.ended());
                let (sound, song) = (s.shared.left(), &songs[1]);
                let from = song.len() - sound.len().min(song.len());
                let what = format!("{what}, after: {before:?}");
                assert!(
                    !sound.is_empty() && sound == song[from..],
                    "{what}: to the end, in one piece"
                );
                let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
                assert!(
                    (first.saturating_sub(2)..first + passed + 8820).contains(&from),
                    "{what}: from {from}, not {first}"
                );
            });
        }
    }
}

/// A song that was not sounding when its turn came has no place: with the question on the screen, a play keeps the
/// question there, the mode turned off starts nothing, and a play then starts it from its beginning.
#[test]
fn a_song_that_only_had_its_turn_does_not_start_when_the_mode_is_turned_off_at_the_question() {
    for played in [false, true] {
        scene(|s| {
            takes_only(s, 48000);
            let songs = s.songs(&[(44100, 1)]);
            s.player.play();
            s.wait("the question", || s.player.question().is_some());
            if played {
                s.player.play();
                assert!(s.player.question().is_some(), "it still waits");
            }
            s.player.set_exclusive(false);
            assert_eq!(s.player.state(), State::Stopped, "played: {played}");
            s.player.play();
            s.wait("it sounds", || s.shared.frames() > 4410);
            assert!(
                s.shared.left()[..1000] == songs[0][..1000],
                "played: {played}: from its beginning"
            );
        });
    }
}

/// A song sounds in the shared mode, the mode is turned on, and the device does not take the song: the question is on
/// the screen. The place where it was stopped.
fn stopped_by_the_question(s: &Scene) -> u64 {
    takes_only(s, 48000);
    s.player.set_exclusive(false);
    s.player.play_index(0);
    s.wait("it sounds", || s.shared.frames() > 22050);
    s.player.pause();
    pump(&s.context, 200);
    let place = s.player.position().unwrap();
    s.player.set_exclusive(true);
    s.player.play();
    s.wait("the question", || s.player.question().is_some());
    s.shared.clear();
    place
}

/// A pause with the question on the screen holds: with the mode turned off the song waits at its place, and sounds from
/// there when the person asks. A play after the pause is the last word.
#[test]
fn a_pause_at_the_question_of_the_refused_holds_when_the_mode_is_turned_off() {
    for played_again in [false, true] {
        scene(|s| {
            let songs = s.songs(&[(44100, 4)]);
            let place = stopped_by_the_question(s);
            s.player.pause();
            assert!(s.player.question().is_some(), "it still waits");
            if played_again {
                s.player.play();
            }
            s.player.set_exclusive(false);
            if !played_again {
                assert_eq!(
                    (s.player.state(), s.player.position()),
                    (State::Paused, Some(place))
                );
                pump(&s.context, 500);
                assert_eq!(s.shared.frames(), 0, "nothing sounds");
                s.player.play();
            }
            s.wait("the end", || s.ended());
            let (sound, song) = (s.shared.left(), &songs[0]);
            let from = song.len() - sound.len().min(song.len());
            assert!(
                !sound.is_empty() && sound == song[from..],
                "to the end, in one piece"
            );
            let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
            assert!(from.abs_diff(first) <= 2, "from {from}, not {first}");
        });
    }
}

/// The ways out of the question for a song that it stopped in the middle, at once or after a pause: "Tocar estas pelo modo
/// compartilhado" goes on with it from its place, and "Pular estas" with the next one, from its beginning.
#[test]
fn the_song_stopped_by_the_question_goes_on_from_its_place_or_the_next_one_begins() {
    use koema_onda::player::OnRefusal::{Shared, Skip};
    for (answer, paused) in [(Shared, false), (Shared, true), (Skip, false), (Skip, true)] {
        scene(|s| {
            let songs = s.songs(&[(44100, 4), (48000, 1)]);
            let place = stopped_by_the_question(s);
            if paused {
                s.player.pause();
            }
            s.player.answer_refused(answer);
            let what = format!("{answer:?}, after a pause: {paused}");
            if (answer, paused) == (Skip, true) {
                assert_eq!(
                    (s.player.state(), s.player.position(), s.player.current()),
                    (State::Paused, Some(0), Some(1)),
                    "{what}"
                );
                s.player.play();
            }
            s.to_the_end();
            let from = songs[0].len() - s.shared.left().len().min(songs[0].len());
            assert!(s.shared.left() == songs[0][from..], "{what}: in one piece");
            let first = match answer {
                Shared => (place as u128 * 44100 / u128::from(SECOND)) as usize,
                Skip => songs[0].len(),
            };
            assert!(from.abs_diff(first) <= 2, "{what}: from {from}, not {first}");
            assert!(
                s.device.heard() == bytes_of(&songs[1]),
                "{what}: the next one, whole"
            );
        });
    }
}

/// The person goes on past the last song with the question on the screen: the Fila is over, and the question with it.
#[test]
fn the_end_of_the_fila_at_the_question_of_the_refused_takes_the_question_away() {
    scene(|s| {
        s.songs(&[(44100, 4)]);
        stopped_by_the_question(s);
        s.player.next();
        assert!(s.player.question().is_none());
        s.player.set_exclusive(false);
        assert_eq!(s.player.state(), State::Stopped);
        pump(&s.context, 500);
        assert_eq!(s.shared.frames(), 0, "nothing sounds");
    });
}

/// The same question asked by play, for a song that was waiting when the mode was turned on: cancelled,
/// the song waits again where it was.
#[test]
fn the_question_cancelled_after_a_play_leaves_the_song_waiting_at_its_place() {
    asked_while_it_sounds(|s, song| {
        s.player.cancel_exclusive();
        s.player.pause();
        pump(&s.context, 200);
        let place = s.player.position().unwrap();
        s.player.set_exclusive(true);
        s.player.play();
        assert!(s.player.waiting_for_confirmation());
        s.player.cancel_exclusive();
        assert_eq!(
            (s.player.state(), s.player.position()),
            (State::Paused, Some(place))
        );
        s.shared.clear();
        s.player.play();
        s.wait("the end", || s.ended());
        let sound = s.shared.left();
        let first = (place as u128 * 44100 / u128::from(SECOND)) as usize;
        assert!(
            (first.saturating_sub(2)..first + 3).any(|at| sound == song[at..]),
            "from {place} to the end"
        );
    });
}

/// A name of a video says nothing of the file yet: a jump asked for while it is read is kept too.
#[test]
fn a_jump_in_a_file_named_as_a_video_and_not_read_yet_is_kept() {
    scene(|s| {
        s.songs(&[(44100, 1)]);
        let (_, song) = s.unread(4);
        let named = path_in(&s.dir, "clip.mp4");
        std::fs::rename(path_in(&s.dir, "just-opened.wav"), &named).unwrap();
        s.player.append(vec![Track::from_path(&named)]);
        let at = s.player.tracks().len() - 1;
        assert!(s.player.tracks()[at].video);
        s.player.play_index(at);
        assert!(s.player.waiting_for_reading() && s.player.can_seek());
        s.player.seek(2 * SECOND);
        s.read(at);
        assert!(!s.player.tracks()[at].video);
        assert!(s.first_heard(0) == song[2 * 44100 * 4..][..4000]);
    });
}

/// The mode turned off while a file is read, after a jump past its end: the song is not skipped.
#[test]
fn a_jump_past_the_end_does_not_skip_the_song_when_the_mode_is_turned_off_while_it_is_read() {
    scene(|s| {
        s.songs(&[(44100, 1)]);
        let (at, song) = s.unread(2);
        s.player.play_index(at);
        s.player.seek(5 * SECOND);
        s.player.set_exclusive(false);
        s.wait("the end", || s.ended());
        assert!(s.shared.left() == left_of(&song));
    });
}

/// The mode turned off when the sound has gone on to the next song and the window has not heard of it yet.
#[test]
fn the_mode_turned_off_as_the_song_changes_goes_on_in_the_song_that_sounds() {
    scene(|s| {
        let songs = s.songs(&[(44100, 1), (44100, 4)]);
        s.player.play_index(0);
        s.wait("all of the first is written", || s.device.held() > 44100);
        // the window is busy meanwhile: it reads nothing
        let started = std::time::Instant::now();
        while s.device.heard().len() < 44100 * 4 * 3 / 2 {
            assert!(started.elapsed().as_secs() < 30);
            s.device.play(441);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(s.player.current(), Some(0));
        s.player.set_exclusive(false);
        assert_eq!(s.player.current(), Some(1));
        s.wait("the end", || s.ended());
        let sound = s.shared.left();
        assert!(
            songs[1].ends_with(&sound) && sound.len() < 4 * 44100,
            "{}",
            sound.len()
        );
        assert!(sound.len() > 3 * 44100);
    });
}

/// Another song asked for while the server is slow to answer for the first: that one is what plays.
#[test]
fn a_song_asked_for_while_the_card_is_asked_for_another_plays() {
    scene_with_a_server("asked-twice", |s, _bus, server| {
        let songs = s.songs(&[(44100, 2), (44100, 2)]);
        server.answer.set(Answer::Silence);
        s.player.play_index(0);
        s.wait("the server is asked", || !server.asked.borrow().is_empty());
        s.player.play_index(1);
        pump(&s.context, 50);
        assert_eq!(
            server.asked.borrow().len(),
            1,
            "the request on its way serves this one"
        );
        assert!(server.let_go_late(4090), "the Onda is still in line");
        s.wait("it opens, or not", || {
            s.device.knocked() > 0 || !s.notices().is_empty()
        });
        assert!(s.notices().is_empty(), "{:?}", s.notices());
        assert!(s.first_heard(0) == bytes_of(&songs[1])[..4000]);
        assert_eq!((s.player.state(), s.player.current()), (State::Playing, Some(1)));
    });
}

/// Pausing while the server is asked: the card it is about to let go of still passes through the Onda, or
/// the server would take it back without having seen it go, and give the output another name.
#[test]
fn pausing_while_the_card_is_asked_for_takes_it_and_gives_it_back() {
    scene_with_a_server("paused-asking", |s, _bus, server| {
        s.songs(&[(44100, 2)]);
        server.answer.set(Answer::Silence);
        s.player.play_index(0);
        s.wait("the server is asked", || !server.asked.borrow().is_empty());
        s.player.toggle();
        pump(&s.context, 50);
        let retaken = server.retaken.get();
        assert!(server.let_go_late(4090), "the Onda is still in line");
        s.wait("the server has it back", || server.retaken.get() == retaken + 1);
        assert_eq!((s.device.knocked(), s.player.state()), (0, State::Paused));
    });
}

/// A pause right after the device opens closes it at once, but the card stays a moment longer: given back
/// while the server is still seeing it go, the server gives the output another name, or none at all. Going
/// on within that moment asks nothing of the server.
#[test]
fn a_card_just_had_is_not_given_back_before_the_server_has_seen_it_go() {
    scene_with_a_server("just-had", |s, _bus, server| {
        s.songs(&[(44100, 2)]);
        // a minute, so that nothing here depends on how fast the machine is
        s.player.stretch_the_hold_of_the_card(400);
        s.player.play_index(0);
        s.wait("it opens", || s.device.knocked() == 1);
        s.player.toggle();
        // what the server does when it finds the card gone: it asks for it back, and is refused once
        let answer = s.context.block_on(server.conn.call_future(
            Some(&onda_exclusivo::reserve::bus_name(4090)),
            &onda_exclusivo::reserve::object_path(4090),
            "org.freedesktop.ReserveDevice1",
            "RequestRelease",
            Some(&(-20i32,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
        ));
        assert_eq!(answer.unwrap().get::<(bool,)>(), Some((false,)));
        s.player.toggle();
        s.wait("it opens again", || s.device.knocked() == 2);
        assert_eq!((server.asked.borrow().len(), server.retaken.get()), (1, 0));
        // the moment is over: it goes back
        s.player.stretch_the_hold_of_the_card(0);
        s.player.toggle();
        s.wait("the server has the card", || server.retaken.get() == 1);
    });
}

/// The volume question came with a song, and the person went on to a video meanwhile: "Continuar" starts the
/// song from its beginning, and not from where the video was.
#[test]
fn a_song_that_waited_for_the_answer_does_not_take_the_place_of_what_played_meanwhile() {
    scene(|s| {
        let songs = s.add(&[(44100, 4), (44100, 4)]);
        s.player
            .update(s.player.tracks()[1].id, |track| track.video = true);
        s.player.set_exclusive(true);
        s.player.play_index(0);
        assert!(s.player.waiting_for_confirmation());
        s.player.next();
        s.wait("the video plays", || s.shared.frames() > 22050);
        assert_eq!(s.player.current(), Some(1));
        s.player.confirm_exclusive();
        assert!(
            s.first_heard(0) == bytes_of(&songs[0])[..4000],
            "from its beginning"
        );
        assert_eq!(s.player.current(), Some(0));
    });
}

/// The same with the songs of a cue sheet, which share one file: the place is of a song, not of the file.
#[test]
fn a_song_of_a_sheet_that_waited_for_the_answer_does_not_take_the_place_of_the_other() {
    for asked in [0, 1] {
        scene(|s| {
            let songs = s.sheet_alone();
            let other = 1 - asked;
            s.player
                .update(s.player.tracks()[other].id, |track| track.video = true);
            s.player.set_exclusive(true);
            s.player.play_index(asked);
            assert!(s.player.waiting_for_confirmation());
            s.player.play_index(other);
            s.wait("the video plays", || s.shared.frames() > 22050);
            assert_eq!(s.player.current(), Some(other));
            s.player.confirm_exclusive();
            assert!(
                s.first_heard(0) == songs[asked][..4000],
                "song {asked} from its beginning"
            );
            assert_eq!(s.player.current(), Some(asked));
        });
    }
}

/// How high the sound of [`Scene::joined`] is `at` seconds into it: it climbs, so it says the place.
const CLIMB: f64 = 100.0;
const LOWEST: f64 = 500.0;

/// The second of [`Scene::joined`] that `left` (a tenth of a second or more) is from.
fn second_of(left: &[i16]) -> f64 {
    let crossings = left.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    let pitch = crossings as f64 / 2.0 / (left.len() as f64 / 44100.0);
    (pitch - LOWEST) / CLIMB
}

impl Scene {
    /// Two MP3 files joined end to end, 4 and 16 seconds, not read yet, in the Fila: the index of the
    /// first says how long it was, and the system believes it for the whole.
    fn joined(&self) {
        let samples: Vec<i16> = (0..20 * 44100)
            .map(|n| {
                let t = f64::from(n) / 44100.0;
                ((std::f64::consts::TAU * (LOWEST * t + CLIMB / 2.0 * t * t)).sin() * 16000.0) as i16
            })
            .collect();
        let (first, second) = samples.split_at(4 * 44100);
        let mut joined = Vec::new();
        for (name, part) in [("first", first), ("second", second)] {
            let wav = path_in(&self.dir, &format!("{name}.wav"));
            let mp3 = wav.with_extension("mp3");
            write_wav(&wav, 44100, part);
            run_to_end(&format!(
                "filesrc location=\"{}\" ! wavparse ! audioconvert ! lamemp3enc ! xingmux ! filesink location=\"{}\"",
                wav.display(),
                mp3.display()
            ));
            joined.extend(std::fs::read(&mp3).unwrap());
        }
        let path = path_in(&self.dir, "joined.mp3");
        std::fs::write(&path, joined).unwrap();
        self.player.append(vec![Track::from_path(&path)]);
    }

    /// `joined` read, with the mode on, and its first ten seconds heard on the device.
    fn ten_seconds_of_joined(&self) {
        self.joined();
        self.read(0);
        let claimed = self.player.tracks()[0].duration;
        assert!(claimed.is_some_and(|ns| ns < 5 * SECOND), "it claims {claimed:?}");
        self.player.set_exclusive(true);
        self.player.confirm_exclusive();
        self.player.play_index(0);
        self.hear(10 * 44100);
        self.wait("the place", || self.near(10 * SECOND));
    }

    /// What sounds in the shared mode is `joined` from its tenth second on.
    fn shared_goes_on_from_the_tenth_second(&self) {
        self.wait("it sounds in the shared mode", || self.shared.frames() > 8820);
        let at = second_of(&self.shared.left()[..8820]);
        assert!((at - 10.0).abs() < 0.5, "the sound is of second {at}");
        let now = self.player.position();
        assert!(now.is_some_and(|now| now > 9 * SECOND), "from the place: {now:?}");
    }
}

/// Turning the exclusive mode off past the end the file claims still goes on from the place.
#[test]
fn the_mode_turned_off_past_the_end_the_file_claims_goes_on_from_the_place() {
    scene(|s| {
        s.ten_seconds_of_joined();
        s.player.set_exclusive(false);
        s.shared_goes_on_from_the_tenth_second();
    });
}

/// The same in a pause: the song goes on from there when the person plays it.
#[test]
fn the_mode_turned_off_in_a_pause_past_the_end_the_file_claims_goes_on_from_the_place() {
    scene(|s| {
        s.ten_seconds_of_joined();
        s.player.pause();
        s.player.set_exclusive(false);
        assert_eq!(s.player.state(), State::Paused);
        s.player.play();
        s.shared_goes_on_from_the_tenth_second();
    });
}

/// A pause on the device, past the end the file claims: the song goes on from there.
#[test]
fn a_pause_on_the_device_past_the_end_the_file_claims_goes_on_from_the_place() {
    scene(|s| {
        s.ten_seconds_of_joined();
        s.player.pause();
        s.player.play();
        let before = s.device.heard().len();
        s.wait("a fifth of a second is heard", || {
            s.device.play(1000);
            s.device.heard().len() >= before + 8820 * 4
        });
        let at = second_of(&left_of(&s.device.heard()[before..before + 8820 * 4]));
        assert!((at - 10.0).abs() < 0.5, "the sound is of second {at}");
    });
}

/// The mode turned on and off again with such a file sounding, before it has been read.
#[test]
fn the_mode_turned_on_and_off_before_the_file_is_read_goes_on_from_the_place() {
    scene(|s| {
        s.player.set_exclusive(true);
        s.player.confirm_exclusive();
        s.player.set_exclusive(false);
        s.joined();
        s.player.play_index(0);
        s.wait("past the end it claims", || {
            s.player.position() > Some(5 * SECOND + SECOND / 2)
        });
        let place = s.player.position().unwrap() as f64 / SECOND as f64;
        s.player.set_exclusive(true);
        assert!(s.player.waiting_for_reading());
        s.shared.clear();
        s.player.set_exclusive(false);
        s.wait("it sounds in the shared mode", || s.shared.frames() > 8820);
        let at = second_of(&s.shared.left()[..8820]);
        assert!(
            (at - place).abs() < 0.5,
            "the sound is of second {at}, not {place}"
        );
        // the reading that ends now changes nothing of what sounds
        s.read(0);
        pump(&s.context, 200);
        let now = s.player.position().unwrap() as f64 / SECOND as f64;
        assert!((place..place + 5.0).contains(&now), "{now}, from {place}");
    });
}

/// The mode turned on with such a file sounding past the end it claims, and not read yet.
#[test]
fn the_mode_turned_on_past_the_end_an_unread_file_claims_goes_on_from_the_place() {
    scene(|s| {
        s.player.set_exclusive(true);
        s.player.confirm_exclusive();
        s.player.set_exclusive(false);
        s.joined();
        s.player.play_index(0);
        s.wait("past the end it claims", || {
            s.player.position() > Some(5 * SECOND + SECOND / 2)
        });
        let place = s.player.position().unwrap() as f64 / SECOND as f64;
        s.player.set_exclusive(true);
        assert!(s.player.waiting_for_reading());
        s.read(0);
        s.wait("a fifth of a second is heard", || {
            s.device.play(1000);
            s.device.heard().len() >= 8820 * 4
        });
        let at = second_of(&left_of(&s.device.heard()[..8820 * 4]));
        assert!(
            (at - place).abs() < 0.5,
            "the sound is of second {at}, not {place}"
        );
    });
}

/// The longest a command may hold the window while the place is counted: a person hardly feels half a
/// second, and it is far more than one piece of sound takes to decode, on a loaded machine too.
const AT_ONCE: std::time::Duration = std::time::Duration::from_millis(500);
const HOURS: u64 = 3;

impl Scene {
    /// Hours of MP3 joined after one of 4 seconds, with the mode on, being counted from the start up to a
    /// place near their end: nothing is heard until the count ends.
    fn counting(&self) -> u64 {
        let mut joined = Vec::new();
        for (name, seconds, index, times) in [
            ("first.mp3", 4, "! xingmux", 1),
            ("minute.mp3", 60, "", HOURS * 60),
        ] {
            let part = path_in(&self.dir, name);
            run_to_end(&format!(
                "audiotestsrc num-buffers={} samplesperbuffer=441 ! audio/x-raw,rate=44100,channels=2 ! lamemp3enc target=bitrate cbr=true bitrate=128 {index} ! filesink location=\"{}\"",
                seconds * 100,
                part.display()
            ));
            joined.extend(std::fs::read(&part).unwrap().repeat(times as usize));
        }
        let path = path_in(&self.dir, "hours.mp3");
        std::fs::write(&path, joined).unwrap();
        self.player.append(vec![Track::from_path(&path)]);
        self.read(0);
        let claimed = self.player.tracks()[0].duration;
        assert!(claimed.is_some_and(|ns| ns < 5 * SECOND), "it claims {claimed:?}");
        self.player.set_exclusive(true);
        self.player.confirm_exclusive();
        self.player.play_index(0);
        let place = (HOURS * 60 - 1) * 60 * SECOND;
        self.player.seek(place);
        self.wait("the device opens", || self.device.opened() > 0);
        pump(&self.context, 100);
        assert_eq!(self.device.held(), 0, "it is still being counted");
        place
    }
}

#[track_caller]
fn at_once(what: &str, command: impl FnOnce()) {
    let started = std::time::Instant::now();
    command();
    let took = started.elapsed();
    assert!(took < AT_ONCE, "{what} took {took:?}");
}

#[test]
fn a_pause_while_a_place_is_counted_is_answered_at_once_and_keeps_the_place() {
    scene(|s| {
        let place = s.counting();
        at_once("the pause", || s.player.pause());
        assert_eq!(s.player.state(), State::Paused);
        s.is_at(place, "paused");
    });
}

#[test]
fn the_player_closed_while_a_place_is_counted_closes_at_once() {
    scene(|s| {
        s.counting();
        at_once("closing", || s.player.stop());
    });
}

#[test]
fn a_jump_while_a_place_is_counted_is_made_at_once() {
    scene(|s| {
        s.counting();
        at_once("the jump", || {
            s.player.seek(0);
            s.wait("the start sounds", || s.device.held() > 0);
        });
    });
}
