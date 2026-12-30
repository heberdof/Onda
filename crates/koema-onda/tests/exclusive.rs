//! The exclusive mode inside the player, with a device of the test's own (it keeps what it is given and
//! says when it is opened and closed), a private bus and a make-believe sound server. No sound, no
//! real device, no session bus, no screen: every test runs under the barrier of `common`, on a main
//! context of its own that it iterates itself.

mod common;
#[path = "common/hostile.rs"]
mod hostile;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use common::{server::*, *};
use glib::variant::ToVariant;
use gstreamer::prelude::*;
use koema_onda::{
    config::Settings,
    failure::Failure,
    library::KeptFila,
    opener::Opener,
    player::{Button, Choice, Event, Notice, OnRefusal, Player, Repeat, State},
    signal::Signal,
    track::Track,
};
use onda_exclusivo::{
    Agreement, Capabilities, DeviceError, DeviceErrorKind, DeviceFormat, DsdLayout, DsdMode, FileFormat,
    Guarantee, Output, Sample, Sink, Written,
};

// ---- the device of the tests ----

/// What the device saw, in order.
#[derive(Default)]
struct Seen {
    /// What each opening of the device received.
    received: Vec<Vec<u8>>,
    opened: Vec<DeviceFormat>,
    /// For each discard: how many bytes the current opening had received.
    marks: Vec<usize>,
    /// "open ..." and "closed ..." with who owned the card's name at that moment.
    log: Vec<String>,
}

/// Where the card's name is looked at from, on another connection of its own: who owns it, and what
/// Onda answers when it is asked to let go.
#[derive(Clone)]
struct Probe {
    address: String,
    name: String,
    onda: String,
}

impl Probe {
    fn connect(&self) -> gio::DBusConnection {
        gio::DBusConnection::for_address_sync(
            &self.address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            None::<&gio::Cancellable>,
        )
        .unwrap()
    }

    fn who(&self) -> &'static str {
        match owner(&self.connect(), &self.name) {
            Some(unique) if unique == self.onda => "onda",
            Some(_) => "someone else",
            None => "nobody",
        }
    }

    /// Asks Onda, as another program would, to let go of the card.
    fn asks_onda_to_let_go(&self) -> bool {
        let card = self
            .name
            .trim_start_matches("org.freedesktop.ReserveDevice1.Audio");
        self.connect()
            .call_sync(
                Some(&self.name),
                &format!("/org/freedesktop/ReserveDevice1/Audio{card}"),
                "org.freedesktop.ReserveDevice1",
                "RequestRelease",
                Some(&(5i32,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                3000,
                None::<&gio::Cancellable>,
            )
            .ok()
            .and_then(|reply| reply.get::<(bool,)>())
            .is_some_and(|(yes,)| yes)
    }
}

#[derive(Clone)]
struct Device {
    caps: Capabilities,
    seen: Arc<Mutex<Seen>>,
    /// Per write: gives the test time to act.
    delay: Duration,
    probe: Option<Probe>,
    underrun_at_write: Option<usize>,
    gone_after: Option<u64>,
    cannot_open: bool,
    dies: bool,
    /// The sound the device keeps before it plays it, in frames: what is heard comes that much after what is written.
    holds: u64,
    /// How many bytes it takes before it waits to be told of more.
    room: Option<Arc<(Mutex<usize>, Condvar)>>,
}

fn caps() -> Capabilities {
    Capabilities {
        samples: vec![Sample::S16, Sample::S32],
        rates: vec![44100, 48000],
        channels: vec![2],
        dsd: vec![],
    }
}

impl Device {
    fn new() -> Device {
        Device {
            caps: caps(),
            seen: Arc::default(),
            delay: Duration::ZERO,
            probe: None,
            underrun_at_write: None,
            gone_after: None,
            holds: 0,
            room: None,
            cannot_open: false,
            dies: false,
        }
    }

    fn slow(mut self) -> Device {
        self.delay = Duration::from_millis(15);
        self
    }

    fn waiting(mut self) -> Device {
        self.room = Some(Arc::default());
        self
    }

    fn log(&self) -> Vec<String> {
        self.seen.lock().unwrap().log.clone()
    }

    fn received(&self) -> Vec<Vec<u8>> {
        self.seen.lock().unwrap().received.clone()
    }

    fn marks(&self) -> Vec<usize> {
        self.seen.lock().unwrap().marks.clone()
    }

    fn openings(&self) -> usize {
        self.seen.lock().unwrap().opened.len()
    }
}

struct DeviceSink {
    device: Device,
    frame_bytes: usize,
    writes: usize,
    frames: u64,
    written_at: Instant,
}

impl Output for Device {
    fn capabilities(&mut self, _: u32) -> Result<Capabilities, DeviceError> {
        assert!(!self.dies, "the device of the test dies on purpose");
        Ok(self.caps.clone())
    }

    fn open(&mut self, format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        if self.cannot_open {
            return Err(DeviceError::new(
                DeviceErrorKind::Other,
                "open: Device or resource busy",
            ));
        }
        let mut line = String::from("open");
        if let Some(probe) = &self.probe {
            // the card is Onda's when the device opens, and an ask to let go is refused
            line = format!("open: the name is {}'s", probe.who());
            line += &format!(
                ", an ask is {}",
                if probe.asks_onda_to_let_go() {
                    "granted"
                } else {
                    "refused"
                }
            );
        }
        let mut seen = self.seen.lock().unwrap();
        seen.opened.push(format);
        seen.received.push(Vec::new());
        seen.log.push(line);
        Ok(Box::new(DeviceSink {
            device: self.clone(),
            frame_bytes: format.frame_bytes(),
            writes: 0,
            frames: 0,
            written_at: Instant::now(),
        }))
    }
}

impl Sink for DeviceSink {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        std::thread::sleep(self.device.delay);
        if let Some(room) = &self.device.room {
            let taken: usize = self.device.received().iter().map(Vec::len).sum();
            let room = room
                .1
                .wait_timeout_while(room.0.lock().unwrap(), Duration::from_secs(20), |room| {
                    taken + frames.len() >= *room
                });
            assert!(!room.unwrap().1.timed_out(), "nobody told the device of more");
        }
        let mut n = frames.len() / self.frame_bytes;
        if let Some(limit) = self.device.gone_after {
            if self.frames >= limit {
                return Err(DeviceError::new(DeviceErrorKind::Gone, "the device went away"));
            }
            n = n.min((limit - self.frames) as usize);
        }
        let underrun = self.device.underrun_at_write == Some(self.writes);
        self.writes += 1;
        self.written_at = Instant::now();
        self.frames += n as u64;
        self.device
            .seen
            .lock()
            .unwrap()
            .received
            .last_mut()
            .unwrap()
            .extend_from_slice(&frames[..n * self.frame_bytes]);
        Ok(Written { frames: n, underrun })
    }

    fn pause(&mut self, _: bool) -> Result<(), DeviceError> {
        Ok(())
    }

    fn delay(&mut self) -> Result<Option<u64>, DeviceError> {
        let played = self.written_at.elapsed().as_millis() as u64 * 441 / 10;
        Ok(Some(self.frames.min(self.device.holds).saturating_sub(played)))
    }

    fn drain(&mut self) -> Result<(), DeviceError> {
        while self.delay()? != Some(0) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn discard(&mut self) {
        let mut seen = self.device.seen.lock().unwrap();
        let at = seen.received.last().map_or(0, Vec::len);
        seen.marks.push(at);
    }
}

impl Drop for DeviceSink {
    fn drop(&mut self) {
        let who = self
            .device
            .probe
            .as_ref()
            .map(|probe| format!(": the name is {}'s", probe.who()));
        self.device
            .seen
            .lock()
            .unwrap()
            .log
            .push(format!("closed{}", who.unwrap_or_default()));
    }
}

// ---- the scene ----

type Events = Rc<RefCell<Vec<Event>>>;

struct Scene {
    context: glib::MainContext,
    player: Player,
    device: Device,
    events: Events,
    shared: Capture,
    dir: tempfile::TempDir,
    built: Rc<RefCell<Vec<String>>>,
}

/// A player on a private main context, with the device named `name` in the settings and `device` as
/// the one that is built for it (and `bus` as the application's connection).
fn scene(name: Option<&str>, device: Device, bus: Option<gio::DBusConnection>, body: impl FnOnce(&Scene)) {
    in_a_private_context(|context| scene_in(context, name, device, bus, body));
}

/// Runs `body` with a main context of its own as the thread-default one, under the barrier: what is
/// made inside it (a connection that is registered on, a player) is dispatched there and nowhere else.
fn in_a_private_context(body: impl FnOnce(&glib::MainContext)) {
    setup();
    let context = glib::MainContext::new();
    context.with_thread_default(|| body(&context)).unwrap();
}

fn scene_in(
    context: &glib::MainContext,
    name: Option<&str>,
    device: Device,
    bus: Option<gio::DBusConnection>,
    body: impl FnOnce(&Scene),
) {
    {
        {
            let (sink, shared) = sink();
            let player = Player::new(sink).unwrap();
            let built: Rc<RefCell<Vec<String>>> = Rc::default();
            let made = device.clone();
            let names = built.clone();
            player.set_output_factory(move |name| {
                names.borrow_mut().push(name.to_owned());
                Box::new(made.clone())
            });
            player.configure_exclusive(
                Settings {
                    device: name.map(str::to_owned),
                    dop: false,
                },
                bus,
            );
            let events: Events = Rc::default();
            let kept = events.clone();
            player.connect(move |event| kept.borrow_mut().push(event.clone()));
            let scene = Scene {
                context: context.clone(),
                player,
                device,
                events,
                shared,
                dir: temp(),
                built,
            };
            body(&scene);
        }
    }
}

impl Scene {
    /// A music file of `seconds` of a tone of 16-bit stereo at `rate`, with a title of its own.
    fn tone(&self, name: &str, rate: u32, seconds: u32, level: i16) -> (PathBuf, Vec<i16>) {
        let path = path_in(&self.dir, name);
        let samples: Vec<i16> = (0..rate * seconds)
            .map(|at| (((at % 200) as i32 - 100) * i32::from(level) / 100) as i16)
            .collect();
        write_wav(&path, rate, &samples);
        (path, samples)
    }

    /// Puts the files in the Fila already read, as the program has them once its reader has answered.
    fn add(&self, paths: &[&PathBuf]) {
        let cache = self.dir.path().join("cache");
        self.player.append(
            paths
                .iter()
                .map(|p| {
                    let mut track = Track::from_path(p);
                    koema_onda::probe::fill(&mut track, &cache);
                    track
                })
                .collect(),
        );
    }

    /// A reader that answers on the main loop, a moment after it is asked, as the program's does.
    fn read_when_asked(&self) {
        let player = self.player.clone();
        let cache = self.dir.path().join("cache");
        self.player.set_reader(move |mut track| {
            let (player, cache) = (player.clone(), cache.clone());
            glib::MainContext::ref_thread_default().spawn_local(async move {
                koema_onda::probe::fill(&mut track, &cache);
                player.update(track.id, |at| {
                    let (id, path) = (at.id, at.path.clone());
                    *at = track;
                    at.id = id;
                    at.path = path;
                });
            });
        });
    }

    /// Puts the files in the Fila as they are when they are opened: known by their names only.
    fn add_unread(&self, paths: &[&PathBuf]) {
        self.player
            .append(paths.iter().map(|p| Track::from_path(p)).collect());
    }

    fn wait(&self, what: &str, done: impl FnMut() -> bool) {
        wait(&self.context, 20, what, done);
    }

    fn saw(&self, check: impl Fn(&Event) -> bool) -> bool {
        self.events.borrow().iter().any(check)
    }

    fn notices(&self) -> Vec<Notice> {
        self.events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                Event::Notice(notice) => Some(notice.clone()),
                _ => None,
            })
            .collect()
    }

    /// Turns the mode on and confirms the warning, as a person would.
    fn turn_on_and_confirm(&self) {
        self.player.set_exclusive(true);
        self.player.confirm_exclusive();
    }
}

/// What a device receives for a stereo file of `samples` (both channels equal): 16 bits, little endian.
fn bytes_of(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|s| {
            let b = s.to_le_bytes();
            [b[0], b[1], b[0], b[1]]
        })
        .collect()
}

// ---- the tests ----

#[test]
fn with_no_device_named_the_button_stays_off_and_no_device_is_ever_built() {
    scene(None, Device::new(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 1, 3000);
        s.add(&[&a]);
        assert!(!s.player.exclusive_available());
        s.player.set_exclusive(true);
        assert_eq!(
            s.player.exclusive_button(),
            Button::Off,
            "the button cannot be turned on"
        );
        s.player.play();
        pump(&s.context, 300);
        assert_eq!(s.player.state(), State::Playing, "it plays in the shared mode");
        assert!(
            s.built.borrow().is_empty() && s.player.outputs_built() == 0,
            "no device was built"
        );
        assert_eq!(s.device.openings(), 0);
        assert!(!s.player.waiting_for_confirmation());
        assert!(s.player.volume_applies());
    });
}

#[test]
fn a_file_that_was_cut_gives_the_device_what_it_has_and_the_next_one_follows() {
    scene(Some("hw:4090"), Device::new(), None, |s| {
        let paths = [("a.wav", FORMATS[1]), ("b.flac", FORMATS[0])].map(|(name, format)| {
            let path = path_in(&s.dir, name);
            make_tone(&path, format, 4.0, 440, "");
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_len(file.metadata().unwrap().len() / 2).unwrap();
            path
        });
        let (last, samples) = s.tone("c.wav", 44100, 1, 3000);
        s.add(&[&paths[0], &paths[1], &last]);
        let cut: Vec<_> = s.player.tracks().iter().map(|track| track.cut).collect();
        assert_eq!(cut, [true, true, false]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.saw(|event| matches!(event, Event::Ended)));
        assert!(
            !s.saw(|event| matches!(event, Event::Failed(..))),
            "{:?}",
            s.events.borrow()
        );
        let received = s.device.received();
        assert_eq!(received.len(), 1, "the device is opened once");
        let seconds = received[0].len() as f64 / (44100.0 * 4.0);
        assert!(
            (4.6..5.2).contains(&seconds),
            "{seconds} s: both halves and the last"
        );
        assert!(received[0].ends_with(&bytes_of(&samples)), "the last one whole");
    });
}

#[test]
fn nothing_reaches_the_device_before_the_volume_warning_is_confirmed() {
    scene(Some("hw:4090"), Device::new().slow(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 3, 3000);
        s.add(&[&a]);
        s.player.set_exclusive(true);
        assert_eq!(
            s.player.exclusive_button(),
            Button::Asked,
            "asked, and the device is not Onda's"
        );
        // playing asks for the warning and starts nothing
        s.player.play();
        assert!(s.saw(|e| matches!(e, Event::NeedsConfirmation)));
        assert!(s.player.waiting_for_confirmation());
        pump(&s.context, 400);
        assert_eq!(
            s.player.outputs_built(),
            0,
            "no device was built before the answer"
        );
        assert_eq!(s.device.openings(), 0);
        assert_eq!(s.player.state(), State::Stopped);
        // the next, the previous, a chosen track, MPRIS's Play: none goes around the warning
        s.player.next();
        s.player.previous();
        s.player.play_index(0);
        s.player.toggle();
        pump(&s.context, 200);
        assert_eq!(s.player.outputs_built(), 0);
        assert_eq!(s.device.openings(), 0);
        // the person says continue: now it starts, at the device's own volume
        s.player.confirm_exclusive();
        s.wait("the device receives the file", || {
            s.device.received().first().is_some_and(|r| r.len() >= 8000)
        });
        assert_eq!(s.player.outputs_built(), 1);
        assert_eq!(
            s.built.borrow().as_slice(),
            ["hw:4090"],
            "the device the person named, and no other"
        );
        let got = s.device.received()[0].clone();
        assert_eq!(got[..], bytes_of(&samples)[..got.len()], "bit for bit");
        assert!(s.shared.frames() == 0, "the shared sink received nothing");
        // the warning is asked once per session: after the answer, playing again asks nothing
        let asked = s
            .events
            .borrow()
            .iter()
            .filter(|e| matches!(e, Event::NeedsConfirmation))
            .count();
        s.player.stop();
        s.player.play();
        assert_eq!(
            s.events
                .borrow()
                .iter()
                .filter(|e| matches!(e, Event::NeedsConfirmation))
                .count(),
            asked
        );
        assert!(!s.player.waiting_for_confirmation());
    });
}

#[test]
fn cancelling_the_warning_turns_the_button_off_and_nothing_starts() {
    scene(Some("hw:4090"), Device::new(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 1, 3000);
        s.add(&[&a]);
        s.player.set_exclusive(true);
        s.player.play();
        assert!(s.player.waiting_for_confirmation());
        s.player.cancel_exclusive();
        assert_eq!(s.player.exclusive_button(), Button::Off);
        assert!(!s.player.waiting_for_confirmation() && !s.player.exclusive_confirmed());
        pump(&s.context, 300);
        assert_eq!(s.player.outputs_built(), 0);
        assert_eq!(s.player.state(), State::Stopped, "nothing plays");
        // turned on while the shared mode plays, then cancelled: the shared mode goes on untouched
        s.player.play();
        assert_eq!(s.player.state(), State::Playing);
        s.player.set_exclusive(true);
        assert!(s.player.waiting_for_confirmation());
        assert_eq!(
            s.player.state(),
            State::Playing,
            "the shared mode plays until the person answers"
        );
        s.player.cancel_exclusive();
        assert_eq!(s.player.state(), State::Playing);
        pump(&s.context, 200);
        assert_eq!(s.player.outputs_built(), 0);
    });
}

/// The settings as the file would give them for `name`.
fn named(name: &str) -> Settings {
    Settings {
        device: Some(name.to_owned()),
        dop: false,
    }
}

#[test]
fn the_volume_confirmation_belongs_to_the_device_it_was_given_for() {
    scene(Some("test_a"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 3, 3000);
        s.add(&[&a]);
        // the first device: the warning, "Continuar", and the sound goes there
        s.player.set_exclusive(true);
        s.player.play();
        assert!(s.player.waiting_for_confirmation());
        s.player.confirm_exclusive();
        s.wait("the first device plays", || s.device.openings() == 1);
        assert_eq!(*s.built.borrow(), ["test_a"]);
        assert!(s.player.exclusive_confirmed());
        s.player.set_exclusive(false);
        pump(&s.context, 200);

        // another device: the confirmation was not given for it, and nothing reaches it before it is
        s.player.configure_exclusive(named("test_b"), None);
        assert!(
            !s.player.exclusive_confirmed(),
            "the answer was for the first device"
        );
        s.player.set_exclusive(true);
        s.player.play();
        assert!(
            s.player.waiting_for_confirmation(),
            "the warning is asked again for the new device"
        );
        pump(&s.context, 400);
        assert_eq!(s.device.openings(), 1, "nothing reached the new device");
        assert_eq!(s.built.borrow().len(), 1, "no output was built for it");
        s.player.confirm_exclusive();
        s.wait("the second device plays", || s.device.openings() == 2);
        assert_eq!(*s.built.borrow(), ["test_a", "test_b"]);
        s.player.set_exclusive(false);
        pump(&s.context, 200);

        // back to the first in the same session: no new question
        s.player.configure_exclusive(named("test_a"), None);
        assert!(s.player.exclusive_confirmed());
        s.player.set_exclusive(true);
        s.player.play();
        assert!(
            !s.player.waiting_for_confirmation(),
            "the first device was confirmed already"
        );
        s.wait("the first device plays again", || s.device.openings() == 3);
        assert_eq!(*s.built.borrow(), ["test_a", "test_b", "test_a"]);
    });
}

#[test]
fn choosing_writes_the_settings_file_and_holds_without_a_restart() {
    scene(None, Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 2, 3000);
        s.add(&[&a]);
        let home = temp();
        s.player.set_settings_home(home.path().to_path_buf());
        assert!(!s.player.exclusive_available());

        // no device to start with: choosing one writes the file and the button is there at once
        assert_eq!(s.player.choose_device("test_a").unwrap(), Choice::Now);
        assert_eq!(s.player.exclusive_device().as_deref(), Some("test_a"));
        assert!(s.player.exclusive_available());
        assert_eq!(
            Settings::read(home.path()).device.as_deref(),
            Some("test_a"),
            "a new start reads what was chosen"
        );
        // DoP is off for a device never seen, and is kept for each device
        assert!(!s.player.chosen_settings().dop);
        assert_eq!(s.player.set_dop(true).unwrap(), Choice::Now);
        assert!(s.player.chosen_settings().dop && Settings::read(home.path()).dop);
        assert_eq!(s.player.choose_device("test_b").unwrap(), Choice::Now);
        assert!(!s.player.chosen_settings().dop, "the second device starts off");
        assert!(koema_onda::config::remembered_dop(home.path(), "test_a"));
        assert_eq!(s.player.choose_device("test_a").unwrap(), Choice::Now);
        assert!(s.player.chosen_settings().dop, "the first one kept its choice");

        // the device the mode builds is the one chosen, and the mode is not turned on by choosing
        assert_eq!(s.player.exclusive_button(), Button::Off);
        s.player.choose_device("test_b").unwrap();
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays on the chosen device", || s.device.openings() == 1);
        assert_eq!(*s.built.borrow(), ["test_b"]);
    });
}

#[test]
fn choosing_while_the_exclusive_mode_is_on_is_kept_for_its_next_start_and_never_moves_the_sound() {
    scene(Some("test_a"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 4, 3000);
        s.add(&[&a]);
        let home = temp();
        s.player.set_settings_home(home.path().to_path_buf());
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays on the first device", || s.device.openings() == 1);

        // another device, and DoP for the playing one, while it plays: written, kept, and nothing moves
        assert_eq!(s.player.choose_device("test_b").unwrap(), Choice::AtNextStart);
        assert!(s.player.choice_waits());
        assert_eq!(Settings::read(home.path()).device.as_deref(), Some("test_b"));
        assert_eq!(s.player.chosen_settings().device.as_deref(), Some("test_b"));
        assert_eq!(
            s.player.exclusive_device().as_deref(),
            Some("test_a"),
            "the mode keeps the device that plays"
        );
        pump(&s.context, 300);
        assert_eq!(s.player.state(), State::Playing);
        assert_eq!(s.player.exclusive_button(), Button::On);
        assert_eq!(s.device.openings(), 1, "nothing else was opened");
        assert_eq!(*s.built.borrow(), ["test_a"]);

        // choosing the one that plays again takes the waiting choice back
        assert_eq!(s.player.choose_device("test_a").unwrap(), Choice::Now);
        assert!(!s.player.choice_waits());
        assert_eq!(s.player.choose_device("test_b").unwrap(), Choice::AtNextStart);

        // the person turns the mode off: the choice holds, and the next start asks about the volume again
        s.player.set_exclusive(false);
        assert!(!s.player.choice_waits());
        assert_eq!(s.player.exclusive_device().as_deref(), Some("test_b"));
        s.player.set_exclusive(true);
        s.player.play();
        assert!(
            s.player.waiting_for_confirmation(),
            "the new device was not confirmed"
        );
        pump(&s.context, 300);
        assert_eq!(
            s.built.borrow().len(),
            1,
            "nothing was built for it before the answer"
        );
    });
}

#[test]
fn a_file_that_cannot_be_written_says_so_and_changes_nothing() {
    scene(Some("test_a"), Device::new(), None, |s| {
        // no place told: nothing is written, nothing changes
        assert!(s.player.choose_device("test_b").is_err());
        assert_eq!(s.player.exclusive_device().as_deref(), Some("test_a"));
        // a place where the folder cannot be made
        let home = temp();
        std::fs::write(home.path().join("onda"), b"in the way").unwrap();
        s.player.set_settings_home(home.path().to_path_buf());
        assert!(s.player.choose_device("test_b").is_err());
        assert!(s.player.set_dop(true).is_err());
        assert_eq!(s.player.exclusive_device().as_deref(), Some("test_a"));
        assert!(!s.player.chosen_settings().dop);
        assert!(!s.player.choice_waits());
        assert_eq!(std::fs::read(home.path().join("onda")).unwrap(), b"in the way");
    });
}

#[test]
fn the_devices_to_choose_from_come_from_a_lister_the_player_is_handed_and_only_when_asked() {
    scene(Some("test_a"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 2, 3000);
        s.add(&[&a]);
        // playing, turning the mode on and the like never ask for the list
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the device plays", || s.device.openings() == 1);
        assert_eq!(s.player.listings(), 0, "nothing was listed by playing");
        // what Onda learned of the device it opened is kept; of one it never opened there is nothing
        assert_eq!(s.player.accepted_by("test_a"), Some(caps()));
        assert_eq!(s.player.accepted_by("test_b"), None);

        // with no lister handed over, no device is listed (the program hands over the real one)
        assert!(s.player.list_devices().is_empty());
        let invented = vec![
            onda_exclusivo::Listed {
                name: "hw:CARD=Example,DEV=0".into(),
                label: "DAC USB de exemplo".into(),
                kind: Some(onda_exclusivo::Kind::Usb),
            },
            onda_exclusivo::Listed {
                name: "hw:CARD=Desk,DEV=0".into(),
                label: "Conversor de mesa de exemplo".into(),
                kind: None,
            },
        ];
        let handed = invented.clone();
        s.player.set_device_lister(move || handed.clone());
        assert_eq!(s.player.list_devices(), invented);
        assert_eq!(s.player.listings(), 2);
    });
}

#[test]
fn music_plays_by_the_exclusive_piece_bit_for_bit_and_the_sinal_says_so() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 2, 8000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(s.device.received().len(), 1);
        assert!(
            s.device.received()[0] == bytes_of(&samples),
            "every sample, as the file has it"
        );
        assert_eq!(
            s.shared.frames(),
            0,
            "the shared sink received nothing for the track"
        );
        // the Sinal said what was true while it played
        let started = s
            .events
            .borrow()
            .iter()
            .filter(|e| matches!(e, Event::Mode))
            .count();
        assert!(started > 0);
        assert_eq!(
            s.player.signal(),
            Signal::Off,
            "and is off again once the device is given back"
        );
        assert_eq!(s.player.state(), State::Stopped);
    });
}

#[test]
fn the_sinal_shows_bit_a_bit_with_the_formats_while_the_track_plays() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 4, 5000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Sinal is on", || s.player.signal() != Signal::Off);
        let signal = s.player.signal();
        assert_eq!(signal.name(), "Bit a bit");
        assert_eq!(signal.format().as_deref(), Some("16 bits · 44,1 kHz"));
        assert_eq!(signal.chip(), None);
        assert_eq!(s.player.exclusive_button(), Button::On);
        assert!(
            !s.player.volume_applies(),
            "the program's volume does nothing here"
        );
        assert!(s.player.can_seek(), "and the position can be moved");
        // the position is the frames played
        s.wait("some of it played", || {
            s.player.position().is_some_and(|p| p > 200_000_000)
        });
        assert_eq!(
            s.player.duration(),
            Some(4_000_000_000),
            "the length is the one the reading of the file found"
        );
    });
}

#[test]
fn the_words_of_the_sinal_for_a_lossy_file_for_dsd_native_and_dop_and_for_a_broken_promise() {
    let pcm = |sample, rate| FileFormat {
        sample,
        rate,
        channels: 2,
    };
    let device = |sample, rate| DeviceFormat {
        sample,
        rate,
        channels: 2,
    };
    let agreement = |sample, rate, dsd| Agreement {
        device: device(sample, rate),
        zero_fill_bits: 0,
        mono_to_stereo: false,
        float_to_int: false,
        dsd,
    };
    // a lossy file: decoded as float, the device takes 16 bits: "Direto"
    let direct = Signal::started(
        pcm(Sample::F32, 44100),
        &agreement(Sample::S16, 44100, None),
        Guarantee::Direct,
    );
    assert_eq!(direct.name(), "Direto");
    assert_eq!(direct.format().as_deref(), Some("16 bits · 44,1 kHz"));
    // 24 bits at 96 kHz on a device that takes 32 bits: both are said
    let wide = Signal::started(
        pcm(Sample::S24, 96000),
        &agreement(Sample::S32, 96000, None),
        Guarantee::BitPerfect,
    );
    assert_eq!(wide.name(), "Bit a bit");
    assert_eq!(
        wide.format().as_deref(),
        Some("24 bits · 96 kHz · no aparelho 32 bits · 96 kHz")
    );
    // DSD, natively and as DoP
    let native = Signal::started(
        pcm(Sample::Dsd1, 2_822_400),
        &agreement(
            Sample::Dsd(DsdLayout::U32Be),
            88_200,
            Some(DsdMode::Native(DsdLayout::U32Be)),
        ),
        Guarantee::BitPerfect,
    );
    assert_eq!(native.name(), "Bit a bit");
    assert_eq!(native.format().as_deref(), Some("DSD64"));
    assert_eq!(native.chip().as_deref(), Some("DSD nativo"));
    let dop = Signal::started(
        pcm(Sample::Dsd1, 2_822_400),
        &agreement(Sample::S24, 176_400, Some(DsdMode::Dop)),
        Guarantee::BitPerfect,
    );
    assert_eq!(dop.chip().as_deref(), Some("DoP"));
    assert_eq!(
        dop.format().as_deref(),
        Some("DSD64 · no aparelho 24 bits · 176,4 kHz")
    );
    // the promise broken: said, for that track
    let Signal::On {
        guarantee,
        file,
        device,
        dsd,
        ..
    } = wide.clone()
    else {
        panic!()
    };
    let broken = Signal::On {
        guarantee,
        file,
        device,
        dsd,
        broken: true,
    };
    assert_eq!(broken.name(), "Falhou nesta faixa");
    assert!(broken.format().unwrap().contains("não foi bit a bit"));
    assert_eq!(Signal::Off.name(), "Modo compartilhado");
    assert_eq!(Signal::Off.format(), None);
}

#[test]
fn a_track_the_device_does_not_take_is_marked_with_the_reason_and_skipped_and_the_next_plays() {
    scene(Some("test_file"), Device::new(), None, |s| {
        // 96 kHz: the device takes 44.1 and 48 only
        let (high, _) = s.tone("alta.wav", 96000, 1, 4000);
        let (normal, samples) = s.tone("normal.wav", 44100, 1, 4000);
        s.add(&[&high, &normal]);
        s.turn_on_and_confirm();
        s.player.play();
        // nobody knew beforehand (the device had not been opened): the first track is refused when its
        // turn comes, and the person is asked, with nothing playing
        s.wait("the question", || s.player.question().is_some());
        assert!(s.device.received().concat().is_empty(), "nothing was written");
        s.player.answer_refused(OnRefusal::Skip);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        let tracks = s.player.tracks();
        let reason = tracks[0].refusal.clone().expect("the refused track is marked");
        assert_eq!(reason, "o arquivo é de 96 kHz e o aparelho aceita até 48 kHz");
        assert!(
            tracks[0].problem.is_none(),
            "it is not a track that failed: the shared mode plays it"
        );
        assert!(tracks[1].refusal.is_none());
        assert_eq!(
            s.device.received().concat(),
            bytes_of(&samples),
            "the next one played, bit for bit"
        );
        // turning the mode off clears the marks: the shared mode takes every track
        s.player.set_exclusive(false);
        assert!(s.player.tracks()[0].refusal.is_none());
    });
}

#[test]
fn a_file_that_cannot_be_decoded_fails_as_it_does_in_the_shared_mode() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let broken = path_in(&s.dir, "quebrada.wav");
        std::fs::write(&broken, b"RIFF this is not a sound at all").unwrap();
        let (good, _) = s.tone("boa.wav", 44100, 1, 4000);
        // unread, as when opened: the reading finds the broken one out, and the Fila goes on
        s.add_unread(&[&broken, &good]);
        s.read_when_asked();
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert!(s.player.tracks()[0].problem.is_some());
        assert!(s.saw(|e| matches!(e, Event::Failed(0, _))));
        assert_eq!(s.device.received().len(), 1, "the good one played");
    });
}

/// The same files that `no_network.rs` plays in the shared mode, given straight to the decoder of this one: as if
/// their reading had found nothing wrong.
#[test]
fn nothing_that_is_played_on_the_device_makes_a_request() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    let list = "#EXTM3U\n#EXTINF:3,Radio\nADDRESS/a.mp3\n";
    for (name, text) in [
        ("lista.mp3", list),
        ("hls.mp3", hostile::HLS),
        ("dash.mp4", hostile::DASH),
        ("smooth.wma", hostile::SMOOTH),
        ("sdp.mp3", hostile::SDP),
        ("asx.wma", hostile::ASX),
        ("filme.mov", ""),
    ] {
        scene(Some("test_file"), Device::new(), None, |s| {
            let path = path_in(&s.dir, name);
            let text = text.replace("ADDRESS", &address).into_bytes();
            let film = hostile::film(&format!("{address}/film.mov"));
            std::fs::write(&path, if text.is_empty() { film } else { text }).unwrap();
            let mut track = Track::from_path(&path);
            (track.read, track.video) = (true, false);
            s.player.append(vec![track]);
            s.turn_on_and_confirm();
            let before = hostile::sockets();
            assert!(before > 0, "the server of the test is seen");
            s.player.play();
            // long enough for a request, and then until it is refused
            let mut asked = 0;
            let start = Instant::now();
            let refused = || s.saw(|event| matches!(event, Event::Failed(0, _)));
            while start.elapsed() < Duration::from_secs(1)
                || (!refused() && start.elapsed() < Duration::from_secs(40))
            {
                pump(&s.context, 5);
                asked += usize::from(hostile::sockets() > before) + usize::from(server.accept().is_ok());
            }
            assert_eq!(asked, 0, "{name} reaches the network");
            assert!(refused(), "{name} is told");
            assert!(s.device.received().concat().is_empty(), "{name} gives no sound");
            assert_eq!(s.shared.frames(), 0, "{name} does not go to the shared mode");
        });
    }
}

#[test]
fn a_device_that_runs_dry_says_the_promise_was_broken_for_that_track() {
    let mut device = Device::new().slow();
    device.underrun_at_write = Some(2);
    scene(Some("test_file"), device, None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 3, 4000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Sinal says it broke", || {
            s.player.signal().name() == "Falhou nesta faixa"
        });
        assert!(s.player.signal().format().unwrap().contains("não foi bit a bit"));
        assert_eq!(s.player.state(), State::Playing, "the music goes on");
    });
}

#[test]
fn a_device_that_is_lost_pauses_says_so_and_does_not_start_again_by_itself() {
    let mut device = Device::new().slow();
    device.gone_after = Some(10_000);
    scene(Some("test_file"), device, None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 5, 4000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the device is lost", || {
            s.notices().iter().any(|n| matches!(n, Notice::DeviceLost(_)))
        });
        assert_eq!(s.player.state(), State::Paused);
        assert_eq!(
            s.player.exclusive_button(),
            Button::Asked,
            "the button stays on, the device is not Onda's"
        );
        assert_eq!(s.player.signal(), Signal::Off);
        pump(&s.context, 600);
        assert_eq!(s.player.state(), State::Paused, "nothing starts again by itself");
        assert_eq!(s.device.openings(), 1);
        assert_eq!(s.player.outputs_built(), 1);
        assert!(
            s.notices()
                .last()
                .unwrap()
                .say()
                .contains("O aparelho foi perdido")
        );
        // the technical reason goes to the program's log, never to the person
        assert!(s.notices().last().unwrap().detail().is_some());
        assert!(
            !s.notices().last().unwrap().say().contains('('),
            "no technical text in the words"
        );
    });
}

#[test]
fn a_device_that_cannot_be_opened_is_an_error_shown_and_nothing_else_plays() {
    let mut device = Device::new();
    device.cannot_open = true;
    scene(Some("test_file"), device, None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 1, 4000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the error", || {
            s.notices().iter().any(|n| matches!(n, Notice::CannotOpen(_)))
        });
        assert_eq!(s.player.state(), State::Paused);
        assert_eq!(s.shared.frames(), 0, "the shared mode did not play it");
        assert_eq!(
            s.built.borrow().as_slice(),
            ["test_file"],
            "only the device that was named"
        );
        assert!(
            s.notices()
                .last()
                .unwrap()
                .say()
                .contains("Não foi possível abrir o aparelho")
        );
        assert_eq!(s.player.exclusive_button(), Button::Asked);
    });
}

#[test]
fn the_thread_of_the_piece_that_dies_pauses_and_says_so() {
    let mut device = Device::new();
    device.dies = true;
    scene(Some("test_file"), device, None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 1, 4000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the notice", || s.notices().contains(&Notice::Stopped));
        assert_eq!(s.player.state(), State::Paused);
        assert_eq!(s.shared.frames(), 0);
        pump(&s.context, 300);
        assert_eq!(s.player.state(), State::Paused, "it does not start again");
    });
}

#[test]
fn next_previous_and_a_chosen_track_stop_the_exclusive_player_and_start_one_at_that_track() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, sa) = s.tone("a.wav", 44100, 20, 2000);
        let (b, sb) = s.tone("b.wav", 44100, 20, 5000);
        let (c, sc) = s.tone("c.wav", 44100, 20, 7000);
        s.add(&[&a, &b, &c]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("a plays", || {
            s.device.received().first().is_some_and(|r| r.len() > 4000)
        });
        assert_eq!(s.player.current(), Some(0));
        s.player.next();
        s.wait("b plays", || {
            s.device.received().get(1).is_some_and(|r| r.len() > 4000)
        });
        assert_eq!(s.player.current(), Some(1));
        let second = s.device.received()[1].clone();
        assert_eq!(second[..], bytes_of(&sb)[..second.len()], "b from its beginning");
        s.player.play_index(2);
        s.wait("c plays", || {
            s.device.received().get(2).is_some_and(|r| r.len() > 4000)
        });
        assert_eq!(s.player.current(), Some(2));
        let third = s.device.received()[2].clone();
        assert_eq!(third[..], bytes_of(&sc)[..third.len()]);
        // previous, within the first seconds of the track, goes back one
        s.player.previous();
        s.wait("b plays again", || {
            s.device.received().get(3).is_some_and(|r| r.len() > 4000)
        });
        assert_eq!(s.player.current(), Some(1));
        let fourth = s.device.received()[3].clone();
        assert_eq!(fourth[..], bytes_of(&sb)[..fourth.len()]);
        assert_eq!(
            s.device.openings(),
            4,
            "each a new exclusive player, one device at a time"
        );
        assert_eq!(s.shared.frames(), 0);
        let _ = sa;
    });
}

#[test]
fn tracks_of_the_same_format_keep_their_joint_with_no_gap_and_the_fila_follows() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (a, sa) = s.tone("a.wav", 44100, 1, 2000);
        let (b, sb) = s.tone("b.wav", 44100, 1, 6000);
        s.add(&[&a, &b]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(s.device.openings(), 1, "one open stream for both");
        let both: Vec<u8> = [bytes_of(&sa), bytes_of(&sb)].concat();
        assert!(s.device.received()[0] == both);
        let currents: Vec<Option<usize>> = s
            .events
            .borrow()
            .iter()
            .filter_map(|e| match e {
                Event::Current(c) => Some(*c),
                _ => None,
            })
            .collect();
        assert!(
            currents.contains(&Some(1)),
            "the Fila moved to the second track: {currents:?}"
        );
        assert_eq!(
            s.player.current(),
            Some(0),
            "and at the end goes back to the first"
        );
    });
}

#[test]
fn the_device_gets_every_sample_while_the_folders_of_the_library_are_read() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, sa) = s.tone("a.wav", 44100, 4, 2000);
        let music = path_in(&s.dir, "home/library");
        std::fs::create_dir_all(&music).unwrap();
        let model = path_in(&s.dir, "model.flac");
        make_tone(&model, FORMATS[0], 5.0, 440, "");
        for at in 0..3000 {
            std::fs::copy(&model, music.join(format!("{at:04}.flac"))).unwrap();
        }
        s.add(&[&a]);
        s.turn_on_and_confirm();
        let (data, home) = (path_in(&s.dir, "data"), path_in(&s.dir, "home"));
        let indexer = koema_onda::indexer::Indexer::start(&data, &home, &[music]);
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert!(indexer.report().is_none(), "the library was still being read");
        assert_eq!(s.device.openings(), 1);
        assert!(s.device.received()[0] == bytes_of(&sa));
    });
}

#[test]
fn music_added_while_it_plays_plays_after_the_ones_the_piece_was_given() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, sa) = s.tone("a.wav", 44100, 2, 2000);
        let (b, sb) = s.tone("b.wav", 44100, 1, 6000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("a plays", || {
            s.device.received().first().is_some_and(|r| r.len() > 4000)
        });
        s.add(&[&b]);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        let whole = [bytes_of(&sa), bytes_of(&sb)].concat();
        assert!(
            s.device.received() == [whole],
            "b played, from its beginning, with no gap after a"
        );
    });
}

#[test]
fn turning_the_button_off_while_it_plays_goes_on_in_the_shared_mode_from_where_it_was() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 6, 3000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays on the device", || {
            s.device.received().first().is_some_and(|r| r.len() > 4000)
        });
        let place = s.player.position();
        s.player.set_exclusive(false);
        assert_eq!(s.player.exclusive_button(), Button::Off);
        assert_eq!(s.player.signal(), Signal::Off);
        assert_eq!(s.player.state(), State::Playing);
        assert!(s.player.position() >= place && place > Some(0));
        s.wait("the shared sink plays it", || s.shared.frames() > 1000);
        let at = s.device.received()[0].len();
        pump(&s.context, 200);
        assert_eq!(s.device.received()[0].len(), at, "the device got nothing more");
        assert_ne!(
            s.shared.left()[..20],
            samples[..20],
            "not again from the beginning"
        );
        assert!(s.player.volume_applies() && s.player.can_seek());
    });
}

#[test]
fn turned_on_while_the_shared_mode_plays_the_current_track_goes_on_on_the_device() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 6, 3000);
        s.add(&[&a]);
        s.player.play();
        s.wait("the shared mode plays", || s.shared.frames() > 4000);
        s.player.set_exclusive(true);
        assert!(s.player.waiting_for_confirmation(), "the warning first");
        assert_eq!(s.device.openings(), 0);
        s.player.confirm_exclusive();
        s.wait("the device plays it", || {
            s.device.received().first().is_some_and(|r| r.len() > 4000)
        });
        assert_ne!(
            s.device.received()[0][..80],
            bytes_of(&samples)[..80],
            "not again from its beginning"
        );
        let frames = s.shared.frames();
        pump(&s.context, 200);
        assert_eq!(s.shared.frames(), frames, "the shared mode stopped");
    });
}

/// A private bus with a make-believe sound server for `card`, and a device that looks at who owns the
/// card's name when it opens and when it closes. Everything is made inside the private main context.
fn with_server(
    tag: &str,
    card: u32,
    answer: Answer,
    body: impl FnOnce(&glib::MainContext, &Bus, &Fake, gio::DBusConnection, Device),
) {
    in_a_private_context(|context| {
        let bus = Bus::start(tag);
        let server = Fake::start(&bus, card, answer);
        let onda = bus.connect();
        let mut device = Device::new().slow();
        device.probe = Some(Probe {
            address: bus.address.clone(),
            name: format!("org.freedesktop.ReserveDevice1.Audio{card}"),
            onda: onda.unique_name().unwrap().to_string(),
        });
        body(context, &bus, &server, onda, device);
    });
}

/// The ways of giving the device back all leave this: opened while the card was Onda's and any ask was
/// refused, closed while it still was Onda's, and only then let go of (the server takes it again).
const CLOSED_FIRST: [&str; 2] = [
    "open: the name is onda's, an ask is refused",
    "closed: the name is onda's",
];

/// A scene with the mode on and confirmed, for the ways of giving the device back.
fn giving_back(tag: &str, card: u32, body: impl FnOnce(&Scene, &Fake)) {
    with_server(tag, card, Answer::Yes, |context, _bus, server, onda, device| {
        scene_in(context, Some(&format!("hw:{card}")), device, Some(onda), |s| {
            s.turn_on_and_confirm();
            body(s, server);
        });
    });
}

#[test]
fn the_card_is_asked_before_the_device_opens_and_given_back_after_it_closes() {
    giving_back("order", 4010, |s, server| {
        let (a, _) = s.tone("a.wav", 44100, 8, 3000);
        s.add(&[&a]);
        s.player.play();
        assert_eq!(
            s.player.outputs_built(),
            0,
            "the card is asked of the sound server first"
        );
        s.wait("the device opens", || s.device.openings() == 1);
        assert_eq!(
            *server.asked.borrow(),
            vec![10],
            "the sound server was asked to let go"
        );
        assert_eq!(s.player.exclusive_button(), Button::On);
        s.player.stop();
        s.wait("the sound server takes the card again", || {
            server.retaken.get() == 1
        });
        assert_eq!(s.device.log(), CLOSED_FIRST);
        assert_eq!(s.player.exclusive_button(), Button::Asked);
    });
}

#[test]
fn a_chosen_track_on_the_same_device_keeps_the_card_and_never_asks_the_server_again() {
    giving_back("keep", 4019, |s, server| {
        let (a, _) = s.tone("a.wav", 44100, 8, 3000);
        let (b, _) = s.tone("b.wav", 44100, 8, 5000);
        s.add(&[&a, &b]);
        s.player.play();
        s.wait("the device opens", || s.device.openings() == 1);
        s.player.play_index(1);
        s.wait("the device opens again for b", || s.device.openings() == 2);
        assert_eq!(s.player.current(), Some(1));
        // the card was never Onda's to lose in between: the server was asked once and never took it back
        assert_eq!(
            *server.asked.borrow(),
            vec![10],
            "the sound server was asked once"
        );
        assert_eq!(
            server.retaken.get(),
            0,
            "the sound server never had the card between the tracks"
        );
        s.player.stop();
        s.wait("the sound server takes the card again", || {
            server.retaken.get() == 1
        });
    });
}

#[test]
fn giving_back_at_the_end_of_the_fila() {
    giving_back("endq", 4011, |s, server| {
        let (a, _) = s.tone("a.wav", 44100, 1, 3000);
        s.add(&[&a]);
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        s.wait("the card is taken again", || server.retaken.get() == 1);
        assert_eq!(s.device.log(), CLOSED_FIRST);
        assert_eq!(s.player.state(), State::Stopped);
    });
}

#[test]
fn giving_back_when_the_program_closes() {
    with_server(
        "close",
        4012,
        Answer::Yes,
        |context, _bus, server, onda, device| {
            let (sink, _) = common::sink();
            let player = Player::new(sink).unwrap();
            let made = device.clone();
            player.set_output_factory(move |_| Box::new(made.clone()));
            player.configure_exclusive(
                Settings {
                    device: Some("hw:4012".into()),
                    dop: false,
                },
                Some(onda),
            );
            let dir = temp();
            let path = path_in(&dir, "a.wav");
            write_wav(&path, 44100, &vec![300; 44100 * 8]);
            let mut track = Track::from_path(&path);
            koema_onda::probe::fill(&mut track, &dir.path().join("cache"));
            player.append(vec![track]);
            player.set_exclusive(true);
            player.confirm_exclusive();
            player.play();
            wait(context, 20, "it plays", || device.openings() == 1);
            drop(player);
            wait(context, 20, "the card is taken again", || {
                server.retaken.get() == 1
            });
            assert_eq!(device.log(), CLOSED_FIRST);
        },
    );
}

#[test]
fn giving_back_when_a_video_starts_and_asking_again_for_the_music_after_it() {
    giving_back("video", 4013, |s, server| {
        let (a, _) = s.tone("a.wav", 44100, 8, 3000);
        let (b, _) = s.tone("b.wav", 44100, 8, 3000);
        let clip = path_in(&s.dir, "clip.webm");
        make_video(&clip, VIDEO_FORMATS[1], 2.0, true);
        s.add(&[&a, &clip, &b]);
        s.player.play();
        s.wait("a plays on the device", || s.device.openings() == 1);
        s.player.next();
        assert_eq!(s.player.current(), Some(1));
        // the video plays in the shared mode: the device was closed before the name was let go of
        s.wait("the sound server takes the card again", || {
            server.retaken.get() == 1
        });
        assert_eq!(s.device.log(), CLOSED_FIRST);
        assert_eq!(s.player.exclusive_button(), Button::Asked);
        assert_eq!(s.player.signal(), Signal::Off, "the Sinal is off for a video");
        assert!(
            s.player.volume_applies(),
            "the program's volume works for a video"
        );
        // after it, the music goes back to the exclusive mode, asking for the card again
        s.player.next();
        s.wait("b plays on the device", || s.device.openings() == 2);
        assert_eq!(
            *server.asked.borrow(),
            vec![10, 10],
            "the card was asked for again"
        );
        assert_eq!(s.player.current(), Some(2));
        assert_eq!(s.player.exclusive_button(), Button::On);
    });
}

#[test]
fn pausing_gives_the_device_back_at_once_and_going_on_is_from_where_it_was() {
    giving_back("minute", 4014, |s, server| {
        let (a, samples) = s.tone("a.wav", 44100, 8, 3000);
        s.add(&[&a]);
        s.player.play();
        s.wait("it plays", || {
            s.device.received().first().is_some_and(|r| r.len() > 8000)
        });
        s.player.pause();
        assert_eq!(s.player.state(), State::Paused);
        pump(&s.context, 200);
        let place = s.player.position().unwrap();
        let frame = (u128::from(place) * 44100 / 1_000_000_000) as usize;
        assert!(frame > 1000, "it was well into the track: frame {frame}");
        // given back at once, closed first
        s.wait("the card is taken again", || server.retaken.get() == 1);
        assert_eq!(s.device.log(), CLOSED_FIRST);
        assert_eq!(s.player.exclusive_button(), Button::Asked);
        assert_eq!(s.player.state(), State::Paused);
        assert!(
            s.notices().is_empty(),
            "giving the device back after a pause is said to nobody"
        );
        // while the device is given back the track is still where it was, and can be moved
        assert_eq!(s.player.position(), Some(place));
        assert!(s.player.can_seek());
        // going on: the card is asked for again, and the track goes on from the same frame
        s.player.play();
        s.wait("it plays again", || {
            s.device.received().get(1).is_some_and(|r| r.len() > 8000)
        });
        assert_eq!(*server.asked.borrow(), vec![10, 10]);
        let again = s.device.received()[1].clone();
        let from = frame * 4;
        assert_eq!(
            again[..],
            bytes_of(&samples)[from..from + again.len()],
            "from where it was"
        );
        assert_eq!(s.player.state(), State::Playing);
        assert_eq!(
            s.device.marks().last(),
            Some(&0),
            "and nothing before it was written on the new opening"
        );
    });
}

/// A device whose name is not a card (no card is asked of the sound server, the device opens at once):
/// a pause gives it back, going on starts the track where it was, and a seek made while
/// it is given back is where it goes on from. `bytes_at(opening)` is what an opening received, once
/// the device is closed; each is compared with the file from the place.
fn long_pause_without_a_card(s: &Scene, bytes_at: &dyn Fn(usize) -> Vec<u8>, seconds: u32) {
    let (a, samples) = s.tone("a.wav", 44100, seconds, 3000);
    s.add(&[&a]);
    s.player.update(s.player.tracks()[0].id, |track| {
        track.duration = Some(u64::from(seconds) * 1_000_000_000)
    });
    s.turn_on_and_confirm();
    s.player.play();
    s.wait("it plays", || s.player.position().is_some_and(|p| p > 50_000_000));
    s.player.pause();
    pump(&s.context, 200);
    let place = s.player.position().unwrap();
    let frame = (u128::from(place) * 44100 / 1_000_000_000) as usize;
    assert!(frame > 1000, "frame {frame}");
    assert_eq!(
        s.player.exclusive_button(),
        Button::Asked,
        "the device was given back"
    );
    assert!(
        s.notices().is_empty(),
        "giving the device back after a pause is said to nobody"
    );
    assert_eq!(s.player.position(), Some(place));
    s.player.play();
    s.wait("it plays again", || {
        s.player.position().is_some_and(|p| p > place + 50_000_000)
    });
    // paused again, given back again, moved while it is given back, and gone on
    s.player.pause();
    pump(&s.context, 200);
    assert_eq!(s.player.exclusive_button(), Button::Asked);
    s.player.seek(2_000_000_000);
    assert_eq!(s.player.position(), Some(2_000_000_000));
    s.player.play();
    s.wait("it plays from the place", || {
        s.player.position().is_some_and(|p| p > 2_050_000_000)
    });
    s.player.stop();
    // the device is closed: what each opening got is whole
    let all = bytes_of(&samples);
    for (opening, from, what) in [(1, frame, "from where it was"), (2, 88200, "from 2 s")] {
        let got = bytes_at(opening);
        assert!(got.len() > 4000, "{what}: {} bytes", got.len());
        assert_eq!(got[..], all[from * 4..from * 4 + got.len()], "{what}");
    }
}

#[test]
fn a_long_pause_without_a_card_goes_on_from_where_it_was_and_a_seek_while_given_back_counts() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let device = s.device.clone();
        long_pause_without_a_card(s, &|opening| device.received()[opening].clone(), 8);
    });
}

#[test]
fn the_same_on_a_file_device_of_the_alsa_configuration() {
    use std::io::Write;
    scene(Some("onda_resume"), Device::new(), None, |s| {
        let dir = s.dir.path().to_path_buf();
        let files: Vec<PathBuf> = (0..3).map(|n| dir.join(format!("out{n}.raw"))).collect();
        let mut conf = std::fs::OpenOptions::new()
            .append(true)
            .open(barrier_root().join("alsa.conf"))
            .unwrap();
        for (n, file) in files.iter().enumerate() {
            writeln!(
                conf,
                "pcm.onda_resume{n} {{ type file\n slave.pcm \"test_null\"\n file \"{}\"\n format raw }}",
                file.display()
            )
            .unwrap();
        }
        let opened = Rc::new(std::cell::Cell::new(0));
        let counter = opened.clone();
        // each opening of the device is a file of its own
        s.player.set_output_factory(move |_| {
            let n = counter.get();
            counter.set(n + 1);
            Box::new(onda_exclusivo::AlsaOutput::new(format!("onda_resume{n}")))
        });
        // the file device takes sound as fast as it is given: a long track is still playing when the
        // test pauses it
        long_pause_without_a_card(
            s,
            &|opening| std::fs::read(&files[opening]).unwrap_or_default(),
            300,
        );
    });
}

#[test]
fn a_holder_that_refuses_or_is_silent_is_said_and_the_device_is_never_opened() {
    for (answer, tag, expected) in [
        (Answer::No, "no", Notice::Busy),
        (Answer::Silence, "silence", Notice::NoAnswer),
    ] {
        with_server(tag, 4015, answer, |context, _bus, _server, onda, device| {
            scene_in(context, Some("hw:4015"), device, Some(onda), |s| {
                let (a, _) = s.tone("a.wav", 44100, 1, 3000);
                s.add(&[&a]);
                s.turn_on_and_confirm();
                s.player.play();
                s.wait("the notice", || !s.notices().is_empty());
                assert_eq!(s.notices(), vec![expected.clone()]);
                assert_eq!(s.player.state(), State::Stopped, "nothing plays");
                assert_eq!(s.player.exclusive_button(), Button::Asked, "the button stays on");
                assert_eq!(s.player.outputs_built(), 0, "the device was never opened");
                assert_eq!(s.shared.frames(), 0, "and the shared mode did not take over");
                pump(&s.context, 300);
                assert_eq!(s.player.state(), State::Stopped);
            });
        });
    }
}

#[test]
fn a_bus_that_fails_is_said_and_the_device_is_never_opened() {
    in_a_private_context(|context| {
        let bus = Bus::start("fails");
        let onda = bus.connect();
        onda.close_sync(None::<&gio::Cancellable>).unwrap();
        scene_in(context, Some("hw:4016"), Device::new(), Some(onda), |s| {
            let (a, _) = s.tone("a.wav", 44100, 1, 3000);
            s.add(&[&a]);
            s.turn_on_and_confirm();
            s.player.play();
            s.wait("the notice", || !s.notices().is_empty());
            assert!(
                matches!(s.notices()[0], Notice::BusFailed(_)),
                "{:?}",
                s.notices()
            );
            assert_eq!(s.player.outputs_built(), 0);
            assert_eq!(s.player.state(), State::Stopped);
        });
    });
}

#[test]
fn with_no_bus_the_device_opens_without_asking() {
    scene(Some("hw:4017"), Device::new(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 1, 3000);
        s.add(&[&a]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(s.device.received().concat(), bytes_of(&samples));
        assert!(s.notices().is_empty());
    });
}

#[test]
fn the_card_taken_away_by_force_closes_the_device_and_pauses() {
    with_server(
        "taken",
        4019,
        Answer::Yes,
        |context, bus, _server, onda, device| {
            let thief = bus.connect();
            scene_in(context, Some("hw:4019"), device, Some(onda), |s| {
                let (a, _) = s.tone("a.wav", 44100, 8, 3000);
                s.add(&[&a]);
                s.turn_on_and_confirm();
                s.player.play();
                s.wait("it plays", || s.device.openings() == 1);
                // a program that takes the name by force: Onda allowed replacement, and this one asks for it
                let _ = thief.call_sync(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "RequestName",
                    Some(&("org.freedesktop.ReserveDevice1.Audio4019", 2u32).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    1000,
                    None::<&gio::Cancellable>,
                );
                s.wait("the notice", || s.notices().contains(&Notice::Taken));
                assert_eq!(s.player.state(), State::Paused);
                assert_eq!(s.player.signal(), Signal::Off);
                pump(&s.context, 300);
                assert_eq!(
                    s.player.state(),
                    State::Paused,
                    "it does not start again by itself"
                );
            });
        },
    );
}

#[test]
fn the_position_follows_the_device_and_can_be_moved_in_this_mode() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 8, 3000);
        s.add(&[&a]);
        s.player.update(s.player.tracks()[0].id, |track| {
            track.duration = Some(8_000_000_000)
        });
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays", || {
            s.player.position().is_some_and(|p| p > 100_000_000)
        });
        let first = s.player.position().unwrap();
        pump(&s.context, 300);
        assert!(s.player.position().unwrap() > first, "it moves with the sound");
        assert_eq!(s.player.duration(), Some(8_000_000_000));
        assert!(s.player.can_seek(), "CanSeek is true in this mode");
        s.player.set_exclusive(false);
        s.player.stop();
        assert!(s.player.volume_applies());
    });
}

/// What a stereo file of `samples` gives a device from the frame `from` on.
fn bytes_from(samples: &[i16], from: usize) -> Vec<u8> {
    bytes_of(&samples[from..])
}

#[test]
fn a_seek_in_the_exclusive_mode_moves_the_sound_and_the_device_gets_the_file_from_there() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 8, 3000);
        s.add(&[&a]);
        s.player.update(s.player.tracks()[0].id, |track| {
            track.duration = Some(8_000_000_000)
        });
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays", || {
            s.player.position().is_some_and(|p| p > 100_000_000)
        });
        // forward, at once: the position is the place asked for
        s.player.seek(5_000_000_000);
        assert!(s.saw(|e| matches!(e, Event::Seeked(5_000_000_000))));
        let at = s.player.position().unwrap();
        assert!((5_000_000_000..5_300_000_000).contains(&at), "{at}");
        s.wait("it plays on from there", || {
            s.player.position().is_some_and(|p| p > 5_500_000_000)
        });
        // and back
        s.player.seek(1_000_000_000);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        let received = s.device.received();
        assert_eq!(received.len(), 1, "one opening of the device");
        let marks = s.device.marks();
        assert_eq!(marks.len(), 2, "two seeks, two discards");
        let all = &received[0];
        let (first, rest) = all.split_at(marks[0]);
        let (second, third) = rest.split_at(marks[1] - marks[0]);
        assert_eq!(
            first,
            &bytes_from(&samples, 0)[..first.len()],
            "before the first seek"
        );
        assert_eq!(
            second,
            &bytes_from(&samples, 5 * 44100)[..second.len()],
            "from 5 s"
        );
        assert_eq!(third, &bytes_from(&samples, 44100)[..], "from 1 s, to the end");
    });
}

#[test]
fn a_seek_while_paused_stays_paused_and_going_on_plays_from_the_place() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, samples) = s.tone("a.wav", 44100, 8, 3000);
        s.add(&[&a]);
        s.player.update(s.player.tracks()[0].id, |track| {
            track.duration = Some(8_000_000_000)
        });
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays", || {
            s.player.position().is_some_and(|p| p > 100_000_000)
        });
        s.player.pause();
        pump(&s.context, 200);
        let held = s.device.received()[0].len();
        s.player.seek(4_000_000_000);
        pump(&s.context, 300);
        assert_eq!(s.player.state(), State::Paused);
        assert_eq!(
            s.device.received()[0].len(),
            held,
            "nothing is written while paused"
        );
        let at = s.player.position().unwrap();
        assert!((4_000_000_000..4_100_000_000).contains(&at), "{at}");
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        // the pause gave the device back: going on opened it again, from the place
        let received = s.device.received();
        assert_eq!(s.device.marks(), vec![held, 0]);
        assert_eq!(&received[1][..], &bytes_from(&samples, 4 * 44100)[..]);
    });
}

#[test]
fn pausing_in_the_exclusive_mode_never_wakes_the_shared_pipeline() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 8, 3000);
        s.add(&[&a]);
        // the shared mode played it first, so its pipeline has an address it could preroll
        s.player.play();
        s.wait("the shared mode plays", || s.shared.frames() > 4000);
        s.turn_on_and_confirm();
        s.wait("the device plays", || {
            s.device.received().first().is_some_and(|r| r.len() > 4000)
        });
        let frames = s.shared.frames();
        s.player.pause();
        assert_eq!(s.player.state(), State::Paused);
        pump(&s.context, 300);
        assert_eq!(
            s.player.playbin().current_state(),
            gstreamer::State::Null,
            "the shared pipeline stays down"
        );
        assert_eq!(s.shared.frames(), frames);
        s.player.play();
        s.wait("it goes on", || s.player.state() == State::Playing);
        assert_eq!(s.player.playbin().current_state(), gstreamer::State::Null);
    });
}

// ---- the kind of a track is known before it starts ----

/// A file of a made video (with sound) whose name is `name`, whatever the name says.
fn clip(dir: &tempfile::TempDir, name: &str, seconds: f64) -> PathBuf {
    for format in [VIDEO_FORMATS[1], VIDEO_FORMATS[0]] {
        let made = path_in(dir, &format!("made.{}", format.extension));
        if try_make_video(&made, format, seconds, true).is_ok() {
            let path = path_in(dir, name);
            std::fs::rename(&made, &path).unwrap();
            return path;
        }
    }
    panic!("no format to make a video in");
}

#[test]
fn a_file_with_only_sound_and_a_video_name_plays_on_the_device_and_never_in_the_shared_mix() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (wav, samples) = s.tone("sound.wav", 44100, 2, 6000);
        let named_as_video = path_in(&s.dir, "sound.mkv");
        std::fs::rename(&wav, &named_as_video).unwrap();
        s.turn_on_and_confirm();
        let opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        open(&opener, &[named_as_video]);
        assert!(
            s.player.tracks()[0].video,
            "the name says video until the file is read"
        );
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(
            s.shared.frames(),
            0,
            "the shared mix received nothing, not for a moment"
        );
        assert_eq!(s.device.received().len(), 1);
        assert!(
            s.device.received()[0] == bytes_of(&samples),
            "the device received it all"
        );
        assert!(!s.player.tracks()[0].video, "and now the file says what it is");
    });
}

#[test]
fn a_video_with_a_music_name_never_goes_to_the_device_and_its_picture_arrives() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let video = clip(&s.dir, "film.flac", 3.0);
        let (picture, frames) = video_sink();
        s.player.set_video_sink(&picture);
        s.turn_on_and_confirm();
        let opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        open(&opener, &[video]);
        assert!(
            !s.player.tracks()[0].video,
            "the name says music until the file is read"
        );
        s.player.play();
        s.wait("the picture arrives", || frames.count() > 3);
        assert_eq!(s.device.openings(), 0, "the device never opened for a video");
        assert!(s.device.received().is_empty());
        assert!(s.player.tracks()[0].video);
        assert_eq!(
            s.player.exclusive_button(),
            Button::Asked,
            "the mode stays on, with nothing on the device"
        );
    });
}

#[test]
fn the_piece_is_given_only_tracks_read_as_music_and_the_fila_goes_on_from_there() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (a, a_samples) = s.tone("a.wav", 44100, 1, 4000);
        let (b, b_samples) = s.tone("b.wav", 44100, 1, 5000);
        let (c, c_samples) = s.tone("c.wav", 44100, 1, 6000);
        s.add(&[&a, &b]);
        s.add_unread(&[&c]);
        let asked: Rc<RefCell<Vec<u64>>> = Rc::default();
        let kept = asked.clone();
        s.player.set_reader(move |track| kept.borrow_mut().push(track.id));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila reaches the third", || s.player.waiting_for_reading());
        assert_eq!(s.player.current(), Some(2));
        let received = s.device.received();
        assert_eq!(
            received.len(),
            1,
            "the piece was given the two that were read, no more"
        );
        assert!(received[0] == [bytes_of(&a_samples), bytes_of(&b_samples)].concat());
        let third = s.player.tracks()[2].id;
        assert_eq!(
            *asked.borrow(),
            vec![third],
            "the third was asked to be read, once"
        );
        assert_eq!(
            s.player.state(),
            State::Playing,
            "the person asked for the Fila: it says playing"
        );
        assert_eq!(
            s.player.exclusive_button(),
            Button::Asked,
            "and the device is not Onda's now"
        );
        assert_eq!(s.player.signal(), Signal::Off);
        assert_eq!(s.player.position(), None);
        pump(&s.context, 300);
        assert_eq!(
            s.device.openings(),
            1,
            "nothing started while the file is not read"
        );
        // the reading answers: the third plays, on the device, by a piece of its own
        let cache = s.dir.path().join("cache");
        s.player
            .update(third, |track| koema_onda::probe::fill(track, &cache));
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        let received = s.device.received();
        assert_eq!(received.len(), 2);
        assert!(received[1] == bytes_of(&c_samples));
        assert_eq!(s.shared.frames(), 0);
    });
}

#[test]
fn while_a_file_is_read_nothing_sounds_and_changing_the_track_or_the_mode_or_pausing_is_honest() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 2, 4000);
        let (b, b_samples) = s.tone("b.wav", 44100, 1, 5000);
        s.add_unread(&[&a, &b]);
        let asked: Rc<RefCell<Vec<u64>>> = Rc::default();
        let kept = asked.clone();
        // a reader that never answers by itself: the test answers
        s.player.set_reader(move |track| kept.borrow_mut().push(track.id));
        let ids: Vec<u64> = s.player.tracks().iter().map(|track| track.id).collect();
        s.turn_on_and_confirm();
        s.player.play();
        assert!(s.player.waiting_for_reading());
        assert_eq!(*asked.borrow(), vec![ids[0]]);
        assert_eq!(s.player.current(), Some(0));
        assert_eq!(s.player.exclusive_button(), Button::Asked);
        assert_eq!(s.player.signal(), Signal::Off);
        // another track chosen meanwhile: the first one's answer, when it comes, starts nothing
        s.player.next();
        assert_eq!(*asked.borrow(), vec![ids[0], ids[1]]);
        assert_eq!(s.player.current(), Some(1));
        let cache = s.dir.path().join("cache");
        s.player
            .update(ids[0], |track| koema_onda::probe::fill(track, &cache));
        pump(&s.context, 300);
        assert!(s.player.waiting_for_reading(), "still waiting for the second");
        assert_eq!(s.player.current(), Some(1));
        assert_eq!(s.device.openings(), 0);
        // pausing while it waits: it does not start, and playing asks again (the second is still unread)
        s.player.pause();
        assert!(!s.player.waiting_for_reading());
        assert_eq!(s.player.state(), State::Stopped);
        s.player
            .update(ids[1], |track| koema_onda::probe::fill(track, &cache));
        pump(&s.context, 300);
        assert_eq!(
            s.device.openings(),
            0,
            "the answer after the pause starts nothing"
        );
        s.player.play();
        s.wait("the second plays on the device", || {
            s.saw(|e| matches!(e, Event::Ended))
        });
        assert!(s.device.received()[0] == bytes_of(&b_samples));
        assert_eq!(
            s.shared.frames(),
            0,
            "nothing sounded in the shared mix, at any moment"
        );
        // turning the mode off while a file waits: the track starts in the shared mode, as what it is
        let (c, _) = s.tone("c.wav", 44100, 2, 4000);
        s.add_unread(&[&c]);
        s.player.play_index(2);
        assert!(s.player.waiting_for_reading());
        s.player.set_exclusive(false);
        assert!(!s.player.waiting_for_reading());
        assert_eq!(s.player.state(), State::Playing);
        s.wait("the shared mode plays it", || s.shared.frames() > 4000);
        assert_eq!(s.device.openings(), 1);
    });
}

// ---- keeping the kind of a failure on a track does nothing else ----

/// What the player says about itself that keeping a kind of failure must leave alone.
fn standing(s: &Scene) -> (Option<usize>, State, bool, Button, Signal, usize, usize) {
    (
        s.player.current(),
        s.player.state(),
        s.player.waiting_for_reading(),
        s.player.exclusive_button(),
        s.player.signal(),
        s.device.openings(),
        s.player.outputs_built(),
    )
}

/// Keeps a failure on the track `id`, and says: it is kept, the Fila is told to draw, and nothing else
/// was said or done: no state, no current track, no reading asked, nothing opened, nothing started again.
fn keeping_changes_nothing(s: &Scene, id: u64, asked: &Rc<RefCell<Vec<u64>>>) {
    pump(&s.context, 150);
    let (before, said, reads) = (standing(s), s.events.borrow().len(), asked.borrow().len());
    s.player.set_failure(id, Failure::Damaged);
    pump(&s.context, 150);
    let track = s.player.tracks().into_iter().find(|t| t.id == id).unwrap();
    assert_eq!(track.failure, Some(Failure::Damaged));
    assert_eq!(standing(s), before);
    assert_eq!(asked.borrow().len(), reads, "no reading was asked");
    let new: Vec<Event> = s.events.borrow()[said..].to_vec();
    assert_eq!(new, vec![Event::Queue], "only the Fila is told to draw");
}

/// Both the current track and another one.
fn keeping_on_both(s: &Scene, asked: &Rc<RefCell<Vec<u64>>>) {
    let ids: Vec<u64> = s.player.tracks().iter().map(|t| t.id).collect();
    keeping_changes_nothing(s, ids[1], asked);
    keeping_changes_nothing(s, ids[0], asked);
    // a track that is gone from the Fila is no one's business
    s.player.set_failure(u64::MAX, Failure::Damaged);
}

#[test]
fn keeping_the_kind_of_a_failure_in_the_shared_mode_does_nothing_else() {
    scene(None, Device::new(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 4, 4000);
        let (b, _) = s.tone("b.wav", 44100, 4, 5000);
        let film = clip(&s.dir, "film.mp4", 4.0);
        let (picture, frames) = video_sink();
        s.player.set_video_sink(&picture);
        let asked: Rc<RefCell<Vec<u64>>> = Rc::default();
        let kept = asked.clone();
        s.player.set_reader(move |track| kept.borrow_mut().push(track.id));
        s.add(&[&a, &b, &film]);
        // stopped
        keeping_on_both(s, &asked);
        // music playing
        s.player.play();
        s.wait("the music sounds", || s.shared.frames() > 4000);
        keeping_on_both(s, &asked);
        // paused
        s.player.pause();
        assert_eq!(s.player.state(), State::Paused);
        keeping_on_both(s, &asked);
        // a video playing
        s.player.play_index(2);
        s.wait("the picture arrives", || frames.count() > 3);
        keeping_on_both(s, &asked);
        assert!(s.player.pipeline_has_picture());
        assert_eq!(s.player.state(), State::Playing);
    });
}

#[test]
fn keeping_the_kind_of_a_failure_with_the_exclusive_mode_on_does_nothing_else() {
    let asked: Rc<RefCell<Vec<u64>>> = Rc::default();
    // playing on the device
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 4, 4000);
        let (b, _) = s.tone("b.wav", 44100, 4, 5000);
        s.add(&[&a, &b]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the device opens", || s.device.openings() == 1);
        assert_eq!(s.player.exclusive_button(), Button::On);
        keeping_on_both(s, &asked);
        assert_eq!(s.device.openings(), 1, "and it is not opened again");
    });
    // waiting for the device: its holder refuses
    with_server(
        "kept",
        4016,
        Answer::No,
        |context, _bus, _server, onda, device| {
            scene_in(context, Some("hw:4016"), device, Some(onda), |s| {
                let (a, _) = s.tone("a.wav", 44100, 1, 3000);
                let (b, _) = s.tone("b.wav", 44100, 1, 3000);
                s.add(&[&a, &b]);
                s.turn_on_and_confirm();
                s.player.play();
                s.wait("the notice", || !s.notices().is_empty());
                assert_eq!(s.player.outputs_built(), 0);
                keeping_on_both(s, &asked);
            });
        },
    );
    // a track waits for its file to be read: that same track, and another one
    scene(Some("test_file"), Device::new(), None, |s| {
        let (a, _) = s.tone("a.wav", 44100, 2, 4000);
        let (b, _) = s.tone("b.wav", 44100, 2, 5000);
        s.add_unread(&[&a, &b]);
        let asked: Rc<RefCell<Vec<u64>>> = Rc::default();
        let kept = asked.clone();
        s.player.set_reader(move |track| kept.borrow_mut().push(track.id));
        s.turn_on_and_confirm();
        s.player.play();
        assert!(s.player.waiting_for_reading());
        keeping_on_both(s, &asked);
        assert!(s.player.waiting_for_reading(), "it waits still");
        assert_eq!(asked.borrow().len(), 1, "and the reading was asked once");
        assert_eq!(s.device.openings(), 0);
    });
}

// ---- the second look at a file that does not play never stands in front of the track asked for ----

#[test]
fn a_slow_second_look_at_files_that_do_not_play_never_delays_the_track_asked_for() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let mut bad = Vec::new();
        for (name, content) in [
            ("a.mp3", "not sound"),
            ("b.flac", ""),
            ("c.ogg", "also not sound"),
        ] {
            let path = path_in(&s.dir, name);
            std::fs::write(&path, content).unwrap();
            bad.push(path);
        }
        let (good, good_samples) = s.tone("good.wav", 44100, 1, 4000);
        let looks = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let seen = looks.clone();
        let said: Rc<RefCell<Vec<String>>> = Rc::default();
        let kept = said.clone();
        let opener = Opener::with_look(
            &s.player,
            &s.dir.path().join("cache"),
            move |_, text, _| kept.borrow_mut().push(text),
            move |_| {
                seen.lock().unwrap().push(Instant::now());
                std::thread::sleep(Duration::from_millis(1500));
                Failure::NotMedia
            },
        );
        let mut files = bad.clone();
        files.push(good);
        open(&opener, &files);
        s.turn_on_and_confirm();
        // the reader is in its first second look when the track is asked for
        s.wait("a second look starts", || !looks.lock().unwrap().is_empty());
        let asked = Instant::now();
        s.player.play_index(3);
        s.wait("the device opens", || s.device.openings() == 1);
        let until_open = asked.elapsed();
        eprintln!("until the device opens: {until_open:?}");
        assert!(
            until_open < Duration::from_millis(500),
            "the asked-for track waited for a second look: {until_open:?}"
        );
        // the kind still reaches the Fila's line and the message when each look ends
        s.wait("all three looks end", || said.borrow().len() == 3);
        let tracks = s.player.tracks();
        assert!(tracks[..3].iter().all(|t| t.failure == Some(Failure::NotMedia)));
        assert!(tracks[3].failure.is_none() && tracks[3].problem.is_none());
        assert!(
            said.borrow()
                .iter()
                .all(|text| text.contains(&Failure::NotMedia.sentence()))
        );
        s.wait("the track plays to its end", || {
            s.saw(|e| matches!(e, Event::Ended))
        });
        assert!(s.device.received()[0] == bytes_of(&good_samples));
    });
}

// ---- the tracks the device does not take: marked beforehand, asked once for the Fila ----

use common::formats::{dsd_bits, write_dff, write_dsd, write_pcm};

/// A short file of PCM (16 bits, stereo unless said) in the scene's folder.
fn pcm(s: &Scene, name: &str, rate: u32, channels: u16, bits: u16) -> PathBuf {
    let path = path_in(&s.dir, name);
    write_pcm(&path, rate, channels, bits, rate / 20);
    path
}

/// What the piece itself refuses, asked of it the way it asks the device when each track's turn comes.
fn refused_by_the_piece(device: &Device, paths: &[&PathBuf], dop: bool) -> Vec<usize> {
    let alone = Device {
        seen: Arc::default(),
        ..device.clone()
    };
    let player = onda_exclusivo::Player::start_with(
        Box::new(alone),
        paths.iter().map(|p| (*p).clone()).collect(),
        onda_exclusivo::Options { dop },
    );
    let mut refused = Vec::new();
    loop {
        match player
            .events()
            .recv_timeout(Duration::from_secs(20))
            .expect("the piece answers")
        {
            onda_exclusivo::Event::Refused { index, .. } => refused.push(index),
            onda_exclusivo::Event::Ended(_) => return refused,
            _ => {}
        }
    }
}

#[test]
fn the_tracks_marked_beforehand_are_exactly_the_ones_the_piece_refuses_for_pcm_and_dsd() {
    let caps = |dsd: Vec<DsdLayout>, more: &[u32]| Capabilities {
        samples: vec![Sample::S16, Sample::S24, Sample::S32],
        rates: [&[44100, 48000, 88200, 176400][..], more].concat(),
        channels: vec![2],
        dsd,
    };
    for (label, caps, dop) in [
        ("a device with no DSD", caps(vec![], &[]), false),
        (
            "a device with native DSD",
            caps(vec![DsdLayout::U32Be], &[]),
            false,
        ),
        ("DSD through DoP", caps(vec![], &[352800]), true),
    ] {
        let mut device = Device::new();
        device.caps = caps;
        scene(Some("test_file"), device, None, |s| {
            s.player.configure_exclusive(
                Settings {
                    device: Some("test_file".into()),
                    dop,
                },
                None,
            );
            let dsd = |name: &str, rate: u32| {
                let path = path_in(&s.dir, name);
                write_dsd(&path, rate);
                path
            };
            let files = [
                pcm(s, "a.wav", 44100, 2, 16),
                pcm(s, "b.wav", 96000, 2, 16),
                pcm(s, "c.wav", 22050, 2, 16),
                pcm(s, "d.wav", 44100, 1, 16),
                pcm(s, "e.wav", 44100, 3, 16),
                pcm(s, "f.wav", 48000, 2, 24),
                // a rate that is not a standard one: the device is never asked about it beforehand
                pcm(s, "g.wav", 50000, 2, 16),
                dsd("h.dsf", 2_822_400),
                dsd("i.dsf", 5_644_800),
                dsd("j.dsf", 11_289_600),
                {
                    let path = path_in(&s.dir, "k.dff");
                    write_dff(&path, &dsd_bits(2, 8192, 1), 2_822_400);
                    path
                },
            ];
            let all: Vec<&PathBuf> = files.iter().collect();
            s.add(&all);
            assert!(
                s.player.tracks().iter().all(|t| t.sound.is_some()),
                "{label}: every file was read"
            );
            // nothing is marked before the device was opened in this session
            assert!(s.player.tracks().iter().all(|t| t.refusal.is_none()), "{label}");
            s.turn_on_and_confirm();
            s.player.play();
            s.wait("the question", || s.player.question().is_some());
            let marked: Vec<usize> = (0..files.len())
                .filter(|&at| s.player.tracks()[at].refusal.is_some())
                .collect();
            let refused = refused_by_the_piece(&s.device, &all, dop);
            assert!(
                !marked.is_empty() && marked.len() < files.len(),
                "{label}: {marked:?}"
            );
            for at in &marked {
                assert!(
                    refused.contains(at),
                    "{label}: {at} is marked, the piece takes it"
                );
            }
            let unknown: Vec<usize> = refused
                .iter()
                .copied()
                .filter(|at| !marked.contains(at))
                .collect();
            assert_eq!(
                unknown,
                [6],
                "{label}: only the rate the device was never asked about is left"
            );
            // the answer "Pular estas" runs the Fila: the piece refuses the one left, and then the marks are
            // exactly what the piece refuses
            s.player.answer_refused(OnRefusal::Skip);
            s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
            let at_the_end: Vec<usize> = (0..files.len())
                .filter(|&at| s.player.tracks()[at].refusal.is_some())
                .collect();
            assert_eq!(at_the_end, refused, "{label}");
        });
    }
}

#[test]
fn many_files_the_device_does_not_take_are_marked_at_once_and_told_once() {
    scene(Some("hw:4090"), Device::new(), None, |s| {
        let files = [pcm(s, "a.wav", 44100, 2, 16), pcm(s, "b.wav", 96000, 2, 16)];
        s.add(&[&files[0]]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the device plays", || s.device.openings() > 0);
        s.add(&vec![&files[1]; 30]);
        let refused = |s: &Scene| s.player.tracks().iter().filter(|t| t.refusal.is_some()).count();
        assert_eq!(refused(s), 30);
        // the same files read again, all in one turn
        let ids: Vec<u64> = s.player.tracks().iter().skip(1).map(|t| t.id).collect();
        let said = s.events.borrow().len();
        s.player.update_all(
            ids.into_iter()
                .map(|id| (id, |track: &mut Track| track.refusal = None)),
        );
        assert_eq!(refused(s), 30);
        let told = s.events.borrow()[said..]
            .iter()
            .filter(|event| matches!(event, Event::Queue))
            .count();
        assert!(
            told <= 2,
            "once for the marks and once for the files, not {told} times"
        );
    });
}

/// The scene for the tests of the answers: a device that takes 16 and 32 bits at 44.1 and 48 kHz.
fn fila_of_four(s: &Scene) -> [PathBuf; 4] {
    [
        pcm(s, "a.wav", 44100, 2, 16),
        pcm(s, "b.wav", 96000, 2, 16),
        pcm(s, "c.wav", 48000, 2, 16),
        pcm(s, "d.wav", 88200, 2, 16),
    ]
}

fn count(s: &Scene, wanted: impl Fn(&Event) -> bool) -> usize {
    s.events.borrow().iter().filter(|e| wanted(e)).count()
}

#[test]
fn the_question_is_asked_once_nothing_plays_while_it_waits_and_the_answer_holds_for_the_fila() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let [a, b, c, d] = fila_of_four(s);
        s.add(&[&a, &b, &c, &d]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        let question = s.player.question().unwrap();
        assert_eq!(question.count, 2, "b and d");
        assert_eq!(question.title, "b");
        assert_eq!(question.has, "16 bits · 96 kHz · 2 canais");
        assert_eq!(question.accepts, "até 32 bits · 48 kHz · 2 canais");
        // marked in the Fila with the reason
        assert_eq!(
            s.player.tracks()[1].refusal.as_deref(),
            Some("o arquivo é de 96 kHz e o aparelho aceita até 48 kHz")
        );
        assert!(s.player.tracks()[3].refusal.is_some() && s.player.tracks()[2].refusal.is_none());
        // nothing plays while it waits, not on the device and not in the shared mode
        pump(&s.context, 400);
        assert_eq!(s.player.state(), State::Stopped);
        assert_eq!(
            s.player.current(),
            Some(1),
            "the Fila stands at the track that has its turn"
        );
        assert_eq!(
            s.device.received().concat(),
            data_of(&a),
            "only a reached the device"
        );
        assert_eq!(s.shared.frames(), 0);
        assert_eq!(
            s.player.exclusive_button(),
            Button::Asked,
            "the device was given back"
        );
        assert_eq!(count(s, |e| matches!(e, Event::NeedsAnswer)), 1);
        // a track added meanwhile, one the device does not take: marked as soon as it is read
        let e = pcm(s, "e.wav", 96000, 2, 16);
        s.add(&[&e]);
        assert!(s.player.tracks()[4].refusal.is_some());
        assert_eq!(s.player.question().unwrap().count, 3);

        // "Tocar estas pelo modo compartilhado"
        s.player.answer_refused(OnRefusal::Shared);
        s.wait("b plays in the shared mode", || s.shared.frames() > 1000);
        assert_eq!(s.player.current(), Some(1));
        assert_eq!(s.player.signal(), Signal::Off);
        assert_eq!(s.player.exclusive_button(), Button::Asked);
        assert!(
            s.player.volume_applies(),
            "the program's volume is the shared mode's while it plays"
        );
        assert_eq!(s.device.openings(), 1, "the device was not opened for it");
        s.wait("c is back on the device", || s.device.openings() == 2);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        // b, d and e (50 ms each, 44.1 kHz in the shared sink) went through the mixing; a and c did not
        let heard = s.shared.frames();
        assert!((6000..7400).contains(&heard), "{heard} frames in the shared sink");
        // only a and c reached the device, bit for bit; the refused ones never did
        let got = s.device.received();
        assert_eq!(got.len(), 2, "two runs on the device: before and after b");
        assert_eq!(got[0], data_of(&a));
        assert_eq!(got[1], data_of(&c));
        // the same answer for d and e, with no new question and no new warning
        assert_eq!(count(s, |e| matches!(e, Event::NeedsAnswer)), 1);
        // the confirmation given for the device before the first sound holds: it is never asked again
        assert_eq!(
            count(s, |e| matches!(e, Event::NeedsConfirmation)),
            0,
            "no new volume warning"
        );
        assert_eq!(s.player.refusal_answer(), Some(OnRefusal::Shared));
        assert!(s.player.exclusive_wanted(), "the mode never changed by itself");

        // cleared: a new Fila is asked again, now before anything plays (the device is known)
        s.player.clear();
        assert_eq!(s.player.refusal_answer(), None);
        let again = pcm(s, "f.wav", 96000, 2, 16);
        s.add(&[&again]);
        s.player.play();
        assert_eq!(s.player.question().unwrap().count, 1);
        assert_eq!(count(s, |e| matches!(e, Event::NeedsAnswer)), 2);
        assert_eq!(s.device.openings(), 2, "asked without opening the device again");
    });
}

/// What the file `path` holds, as the device receives it: the data of a 16-bit stereo WAV written by
/// `write_pcm`, after its 44-byte header.
fn data_of(path: &PathBuf) -> Vec<u8> {
    std::fs::read(path).unwrap()[44..].to_vec()
}

#[test]
fn skipping_leaves_the_tracks_marked_and_goes_on_and_a_fila_of_refused_tracks_ends_with_the_device_given_back()
 {
    scene(Some("test_file"), Device::new(), None, |s| {
        let [a, b, c, d] = fila_of_four(s);
        s.add(&[&a, &b, &c, &d]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        s.player.answer_refused(OnRefusal::Skip);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(s.shared.frames(), 0, "nothing went through the mixing");
        let got = s.device.received();
        assert_eq!(got.concat(), [data_of(&a), data_of(&c)].concat(), "a and c only");
        let tracks = s.player.tracks();
        assert!(
            tracks[1].refusal.is_some() && tracks[3].refusal.is_some(),
            "they stay marked"
        );
        assert_eq!(count(s, |e| matches!(e, Event::NeedsAnswer)), 1, "asked once");
        assert_eq!(s.player.refusal_answer(), Some(OnRefusal::Skip));
        // a track added later that the device does not take follows the answer with no question
        let e = pcm(s, "e.wav", 96000, 2, 16);
        let f = pcm(s, "f.wav", 44100, 2, 16);
        s.add(&[&e, &f]);
        s.player.play_index(4);
        s.wait("the Fila ends again", || {
            count(s, |e| matches!(e, Event::Ended)) == 2
        });
        assert_eq!(count(s, |e| matches!(e, Event::NeedsAnswer)), 1);
        assert_eq!(s.device.received().last().unwrap(), &data_of(&f));

        // a Fila of refused tracks only: nothing opens the device, and it says so
        s.player.clear();
        assert_eq!(s.player.refusal_answer(), None);
        let (g, h) = (pcm(s, "g.wav", 96000, 2, 16), pcm(s, "h.wav", 88200, 2, 16));
        s.add(&[&g, &h]);
        let openings = s.device.openings();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        s.player.answer_refused(OnRefusal::Skip);
        s.wait("the Fila ends", || count(s, |e| matches!(e, Event::Ended)) == 3);
        assert_eq!(
            s.device.openings(),
            openings,
            "the device was not opened for them"
        );
        assert_eq!(s.player.exclusive_button(), Button::Asked);
        assert!(s.player.exclusive_wanted(), "the mode never changed by itself");
        assert_eq!(s.player.last_notice(), Some(Notice::NothingLeft));
        assert_eq!(s.player.state(), State::Stopped);
    });
}

#[test]
fn a_fila_of_refused_tracks_on_a_device_not_opened_yet_is_found_out_by_the_piece_and_given_back() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (g, h) = (pcm(s, "g.wav", 96000, 2, 16), pcm(s, "h.wav", 88200, 2, 16));
        s.add(&[&g, &h]);
        assert!(
            s.player.tracks().iter().all(|t| t.refusal.is_none()),
            "nothing is known yet"
        );
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        assert_eq!(
            s.player.question().unwrap().count,
            2,
            "both are marked once the device has spoken"
        );
        s.player.answer_refused(OnRefusal::Skip);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(
            s.device.openings(),
            0,
            "the device was asked what it takes, and never opened"
        );
        assert_eq!(s.player.last_notice(), Some(Notice::NothingLeft));
        assert_eq!(s.player.signal(), Signal::Off);
    });
}

#[test]
fn what_goes_to_the_shared_mode_never_reaches_the_file_device_and_the_next_track_does_bit_for_bit() {
    scene(Some("onda_two_0"), Device::new(), None, |s| {
        // the devices that take two channels and no other count are in the private configuration
        // (tests/common): the library reads it once, so none is added here
        let files: Vec<PathBuf> = (0..3)
            .map(|n| barrier_root().join(format!("two{n}.raw")))
            .collect();
        let opened = Rc::new(std::cell::Cell::new(0));
        let counter = opened.clone();
        // each run on the device is a file of its own
        s.player.set_output_factory(move |_| {
            let n = counter.get();
            counter.set(n + 1);
            Box::new(onda_exclusivo::AlsaOutput::new(format!("onda_two_{n}")))
        });
        let [a, b, c] = [
            pcm(s, "a.wav", 44100, 2, 16),
            pcm(s, "b.wav", 44100, 3, 16),
            pcm(s, "c.wav", 44100, 2, 16),
        ];
        s.add(&[&a, &b, &c]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        assert_eq!(
            s.player.tracks()[1].refusal.as_deref(),
            Some("o arquivo tem 3 canais e o aparelho aceita até 2"),
            "marked beforehand with the reason"
        );
        s.player.answer_refused(OnRefusal::Shared);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(
            opened.get(),
            2,
            "the device was built for a, and again for c after b"
        );
        assert_eq!(std::fs::read(&files[0]).unwrap(), data_of(&a), "a, bit for bit");
        assert_eq!(
            std::fs::read(&files[1]).unwrap(),
            data_of(&c),
            "c, bit for bit, after the shared mode"
        );
        assert!(!std::fs::read(&files[1]).unwrap().is_empty());
        assert!(s.shared.frames() > 1000, "b went through the mixing");
        assert_eq!(count(s, |e| matches!(e, Event::NeedsConfirmation)), 0);
    });
}

#[test]
fn a_refused_track_in_the_shared_mode_lets_the_card_go_to_the_sound_server_and_the_next_one_asks_for_it_again()
 {
    giving_back("refused", 4017, |s, server| {
        let (a, _) = s.tone("a.wav", 44100, 2, 3000);
        let (b, _) = s.tone("b.wav", 96000, 1, 3000);
        let (c, _) = s.tone("c.wav", 44100, 1, 3000);
        s.add(&[&a, &b, &c]);
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        // asked: the device was closed while the card was Onda's, and only then let go of
        s.wait("the sound server takes the card again", || {
            server.retaken.get() == 1
        });
        assert_eq!(s.device.log(), CLOSED_FIRST);
        assert_eq!(*server.asked.borrow(), vec![10]);
        assert_eq!(s.shared.frames(), 0, "nothing plays while the question waits");
        s.player.answer_refused(OnRefusal::Shared);
        s.wait("b plays in the shared mode", || s.shared.frames() > 1000);
        assert_eq!(s.device.openings(), 1, "the device was not opened for b");
        assert_eq!(
            server.retaken.get(),
            1,
            "the card stayed with the sound server while b played"
        );
        // c goes back to the device through the same gate: the card is asked for again, and Onda holds it
        s.wait("c plays on the device", || s.device.openings() == 2);
        assert_eq!(*server.asked.borrow(), vec![10, 10]);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        s.wait("the sound server takes the card again", || {
            server.retaken.get() == 2
        });
        assert_eq!(
            s.device.log(),
            [CLOSED_FIRST.to_vec(), CLOSED_FIRST.to_vec()].concat(),
            "both times: opened while the card was Onda's, closed before it was let go of"
        );
        assert_eq!(
            count(s, |e| matches!(e, Event::NeedsConfirmation)),
            0,
            "the volume warning was not asked again"
        );
    });
}

// ---- repeat, shuffle and the 10 seconds, on a file device of the private ALSA configuration ----

/// Has the player open, one after the other, `count` file devices of the private ALSA configuration
/// (each opening of the device is a file of its own). Answers the files, in the order they are opened.
fn alsa_files(s: &Scene, count: usize) -> Vec<PathBuf> {
    let devices: Vec<(String, PathBuf)> = (0..count).map(|_| file_device()).collect();
    let names: Vec<String> = devices.iter().map(|(name, _)| name.clone()).collect();
    let opened = Rc::new(std::cell::Cell::new(0));
    s.player.set_output_factory(move |_| {
        let n = opened.get();
        opened.set(n + 1);
        Box::new(onda_exclusivo::AlsaOutput::new(names[n].clone()))
    });
    devices.into_iter().map(|(_, file)| file).collect()
}

fn currents(s: &Scene) -> Vec<usize> {
    s.events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            Event::Current(Some(at)) => Some(*at),
            _ => None,
        })
        .collect()
}

#[test]
fn with_the_shuffle_on_the_piece_is_handed_the_drawn_order_each_track_once_and_the_fila_does_not_move() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let files = alsa_files(s, 2);
        let tones: Vec<(PathBuf, Vec<i16>)> = (0..5)
            .map(|n| s.tone(&format!("t{n}.wav"), 44100, 1, 1000 * (n as i16 + 1)))
            .collect();
        s.add(&tones.iter().map(|(path, _)| path).collect::<Vec<_>>());
        let shown: Vec<String> = s.player.tracks().iter().map(|t| t.title.clone()).collect();
        s.player.set_shuffle(true);
        assert!(s.player.shuffle());
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
        // the tracks the piece got, in the order it got them: the order of the events, each once
        let mut order: Vec<usize> = Vec::new();
        for at in currents(s) {
            if order.last() != Some(&at) {
                order.push(at);
            }
        }
        order.truncate(5);
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, vec![0, 1, 2, 3, 4], "every track once: {order:?}");
        let expected: Vec<u8> = order.iter().flat_map(|&at| bytes_of(&tones[at].1)).collect();
        let got = std::fs::read(&files[0]).unwrap();
        assert!(
            got == expected,
            "the device got the files' bytes in the drawn order {order:?}"
        );
        let after: Vec<String> = s.player.tracks().iter().map(|t| t.title.clone()).collect();
        assert_eq!(shown, after, "the Fila shows the same order");
    });
}

#[test]
fn repeating_the_track_hands_the_piece_the_same_file_again_with_no_gap_and_repeating_the_fila_goes_round() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let files = alsa_files(s, 3);
        let (a, sa) = s.tone("a.wav", 44100, 1, 2000);
        let (b, sb) = s.tone("b.wav", 44100, 1, 6000);
        s.add(&[&a, &b]);
        s.turn_on_and_confirm();
        s.player.set_repeat(Repeat::Track);
        s.player.play();
        let one = bytes_of(&sa).len();
        // the file is written when the device closes, and it does not close by itself: each song that starts says Mode
        let told = |what: fn(&Event) -> bool| s.events.borrow().iter().filter(|e| what(e)).count();
        s.wait("the first track many times", || {
            told(|e| matches!(e, Event::Mode)) >= 80
        });
        s.player.stop();
        let got = std::fs::read(&files[0]).unwrap();
        assert!(
            got.len() > 64 * one,
            "more than is handed at a time: {}",
            got.len()
        );
        assert!(
            got.chunks(one)
                .all(|chunk| chunk == &bytes_of(&sa)[..chunk.len()]),
            "a, a, a"
        );
        assert!(
            s.saw(|e| matches!(e, Event::Current(Some(0))))
                && !s.saw(|e| matches!(e, Event::Current(Some(1))))
        );
        // the Fila going round: a, b, a, b
        s.player.set_repeat(Repeat::Queue);
        s.events.borrow_mut().clear();
        s.player.play_index(0);
        let two = one + bytes_of(&sb).len();
        s.wait("two rounds", || {
            told(|e| matches!(e, Event::Current(Some(1)))) >= 4
        });
        s.player.stop();
        let got = std::fs::read(&files[1]).unwrap();
        let round: Vec<u8> = [bytes_of(&sa), bytes_of(&sb)].concat();
        assert!(
            got[..2 * two] == [round.clone(), round].concat()[..],
            "a, b, a, b with the one open stream"
        );
        // repeat off: the Fila ends after its last track
        s.player.set_repeat(Repeat::Off);
        s.events.borrow_mut().clear();
        s.player.play_index(0);
        s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
    });
}

#[test]
fn the_repeat_and_the_shuffle_clicked_while_playing_never_close_the_device_nor_cut_the_track() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, sa) = s.tone("a.wav", 44100, 1, 2000);
        let (b, sb) = s.tone("b.wav", 44100, 1, 6000);
        let (c, sc) = s.tone("c.wav", 44100, 1, 7000);
        s.add(&[&a, &b, &c]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("a plays", || {
            s.device.received().first().is_some_and(|r| r.len() > 4000)
        });
        s.player.set_shuffle(true);
        s.player.set_shuffle(false);
        s.player.set_repeat(Repeat::Track);
        let one = bytes_of(&sa).len();
        s.wait("a twice", || {
            s.device.received().first().is_some_and(|r| r.len() >= 2 * one)
        });
        s.player.set_repeat(Repeat::Off);
        // the round of a under way when the repeat was let go of plays whole, then b
        s.wait("b plays", || s.saw(|e| matches!(e, Event::Current(Some(1)))));
        // counted from where b starts, and not from now: when this thread is late, b and c have played already
        let ba = bytes_of(&sa);
        let rounds = |got: &[u8]| got.chunks(one).take_while(|chunk| *chunk == &ba[..]).count();
        s.wait("some of b", || {
            let got = &s.device.received()[0];
            got.len() >= rounds(got) * one + 4000
        });
        s.player.stop();
        assert_eq!(s.device.openings(), 1, "the device stayed open");
        assert_eq!(s.player.outputs_built(), 1, "the piece was never started again");
        // a whole as many times as it went round before the repeat was let go of, then b: nothing cut
        let got = s.device.received()[0].clone();
        let after = [bytes_of(&sb), bytes_of(&sc)].concat();
        let rounds = rounds(&got);
        assert!(rounds >= 2, "a at least twice, each whole: {rounds}");
        let rest = &got[rounds * one..];
        assert!(
            !rest.is_empty() && after.starts_with(rest),
            "then b from its beginning"
        );
    });
}

#[test]
fn skipping_ten_seconds_moves_the_sound_on_the_device_and_stays_inside_the_track() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let files = alsa_files(s, 4);
        let (a, sa) = s.tone("a.wav", 44100, 25, 3000);
        s.add(&[&a]);
        s.player
            .update(s.player.tracks()[0].id, |t| t.duration = Some(25_000_000_000));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays", || s.player.position().is_some_and(|p| p > 50_000_000));
        s.player.pause();
        pump(&s.context, 200);
        let before = s.player.position().unwrap();
        s.player.skip(10);
        let now = s.player.position().unwrap();
        assert!(
            now.abs_diff(before + 10_000_000_000) < 200_000_000,
            "forward 10 s: {before} to {now}"
        );
        s.player.skip(-10);
        let back = s.player.position().unwrap();
        assert!(back.abs_diff(before) < 200_000_000, "back 10 s: {back}");
        // never before the start, never past the end
        s.player.skip(-10);
        s.player.skip(-10);
        assert!(s.player.position().unwrap() < 500_000_000);
        s.player.skip(10);
        s.player.skip(10);
        s.player.skip(10);
        let end = s.player.position().unwrap();
        assert!(end <= 25_000_000_000, "clamped at the end: {end}");
        s.player.stop();
        assert!(std::fs::read(&files[0]).is_ok_and(|got| got.len() < bytes_of(&sa).len()));
    });
}

#[test]
fn a_list_takes_the_place_of_the_fila_on_the_device_and_the_one_before_comes_back_where_it_was() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|name| s.tone(name, 44100, 20, 5000).0);
        s.add(&[&a, &b]);
        s.turn_on_and_confirm();
        s.player.play_index(1);
        let plays = |what: &str, place: u64| {
            s.wait(what, || {
                let near = place..place + 5_000_000_000;
                s.player.signal() != Signal::Off && s.player.position().is_some_and(|at| near.contains(&at))
            });
        };
        plays("the second plays", 1);
        s.player.seek(10_000_000_000);
        plays("from the middle", 10_000_000_000);
        let mut other = Track::from_path(&c);
        koema_onda::probe::fill(&mut other, &s.dir.path().join("cache"));
        let before = s.player.replace(vec![other], 0);
        plays("the other list plays", 1);
        assert_eq!((s.player.len(), s.player.current()), (1, Some(0)));
        s.player.restore(before);
        assert_eq!((s.player.len(), s.player.current()), (2, Some(1)));
        plays("the one before goes on", 10_000_000_000);
        assert_eq!(s.player.exclusive_button(), Button::On);
        // in a pause it comes back in a pause
        s.player.pause();
        let place = s.player.position();
        let mut other = Track::from_path(&c);
        koema_onda::probe::fill(&mut other, &s.dir.path().join("cache"));
        let before = s.player.replace(vec![other], 0);
        plays("the other list plays again", 1);
        s.player.restore(before);
        assert_eq!((s.player.state(), s.player.position()), (State::Paused, place));
        s.player.play();
        plays("it goes on from the pause", place.unwrap());
        assert_eq!(s.shared.frames(), 0, "nothing went by the shared way");
    });
}

/// The songs of the library come to the Fila unread, and only the one that starts and the next are read ahead.
#[test]
fn songs_read_while_the_one_before_plays_follow_it_with_no_gap() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let names = ["a.wav", "b.wav", "c.wav"];
        let made: Vec<_> = (1..)
            .zip(names)
            .map(|(at, name)| s.tone(name, 44100, 1, 3000 * at))
            .collect();
        s.add_unread(&made.iter().map(|(path, _)| path).collect::<Vec<_>>());
        s.read_when_asked();
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the first plays", || s.device.openings() == 1);
        for mut track in s.player.tracks().into_iter().skip(1) {
            koema_onda::probe::fill(&mut track, &s.dir.path().join("cache"));
            s.player.update(track.id, |at| *at = track);
        }
        s.wait("it ends", || s.player.state() == State::Stopped);
        assert_eq!(s.device.openings(), 1, "one stream for the three");
        let whole: Vec<u8> = made.iter().flat_map(|(_, samples)| bytes_of(samples)).collect();
        assert!(s.device.received() == [whole], "every sample, in order");
    });
}

/// Songs as the library gives them to the Fila: their files are not read, and the opener reads them when it must.
fn of_the_library(paths: &[&PathBuf]) -> Vec<Track> {
    let song = |path: &&PathBuf| Track {
        of_library: true,
        ..Track::from_path(path)
    };
    paths.iter().map(song).collect()
}

/// Songs of `frames` of 44100 Hz, no stretch of them like another, and what the device gets of each: the bytes of the
/// file after its header.
fn songs_of(s: &Scene, count: usize, frames: usize) -> (Vec<PathBuf>, Vec<Vec<u8>>) {
    let mut noise = frames as u32;
    let song = |at: usize| {
        let samples: Vec<i16> = (0..frames)
            .map(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (noise >> 16) as i16 / 8
            })
            .collect();
        let path = path_in(&s.dir, &format!("{at} of {frames}.wav"));
        write_wav(&path, 44100, &samples);
        let bytes = std::fs::read(&path).unwrap()[44..].to_vec();
        (path, bytes)
    };
    (0..count).map(song).unzip()
}

/// Songs of one second.
fn songs(s: &Scene, count: usize) -> (Vec<PathBuf>, Vec<Vec<u8>>) {
    songs_of(s, count, 44100)
}

/// A device that waits for the program, however late it is: it takes the end of a song only when the player was handed
/// what follows it. `heard` is what it gets of each song of the Fila, in the Fila's order, with the ones still to come.
fn waits_for_the_program(s: &Scene, heard: &[Vec<u8>]) {
    let room = s.device.room.clone().expect("a device with a room");
    let ends: Vec<usize> = heard
        .iter()
        .scan(0, |end, song| {
            *end += song.len();
            Some(*end)
        })
        .collect();
    let player = s.player.clone();
    s.player.connect(move |event| {
        // both are told after the player was handed what is known
        if !matches!(event, Event::Queue | Event::Mode) {
            return;
        }
        let read = player.tracks().iter().take_while(|track| track.read).count();
        let known = read.min(player.current().unwrap_or(0) + koema_onda::track::RUN_LIMIT / 2);
        *room.0.lock().unwrap() = match known {
            0 => 0,
            known if known == ends.len() => usize::MAX,
            known => ends[known - 1],
        };
        room.1.notify_all();
    });
}

/// The device opened once from the opening `from` on, and got `whole` there: as many bytes, and the same.
fn assert_one_stream(s: &Scene, from: usize, whole: &[&Vec<u8>], what: &str) {
    s.wait("the Fila ends", || s.player.state() == State::Stopped);
    let received = s.device.received();
    let sizes: Vec<usize> = received[from..].iter().map(Vec::len).collect();
    let whole: Vec<u8> = whole.iter().flat_map(|song| song.iter().copied()).collect();
    assert_eq!(
        sizes,
        [whole.len()],
        "{what}: one stream, no sample lost or doubled"
    );
    assert!(received[from] == whole, "{what}: every sample in its place");
}

#[test]
fn songs_of_the_library_follow_each_other_with_no_gap() {
    scene(Some("test_file"), Device::new().waiting(), None, |s| {
        let (paths, heard) = songs(s, 4);
        waits_for_the_program(s, &heard);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&paths.iter().collect::<Vec<_>>()));
        s.turn_on_and_confirm();
        s.player.play();
        assert_one_stream(s, 0, &heard.iter().collect::<Vec<_>>(), "an album");
        // each once, in order, from its first sample to its last
        let got = s.device.received().remove(0);
        for (at, song) in heard.iter().enumerate() {
            let place = &got[at * song.len()..][..song.len()];
            assert_eq!(place[..4], song[..4], "the first sample of {at}");
            assert_eq!(
                place[song.len() - 4..],
                song[song.len() - 4..],
                "the last of {at}"
            );
            assert!(place == &song[..], "all of {at}");
        }
        let mut told = currents(s);
        told.dedup();
        assert_eq!(
            told,
            [0, 1, 2, 3, 0],
            "the Fila followed, and went back to its start"
        );
    });
}

#[test]
fn a_fila_that_comes_back_does_not_ask_for_the_device_until_the_person_plays() {
    scene(Some("test_file"), Device::new(), None, |s| {
        let (paths, heard) = songs_of(s, 2, 44100);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.bring_back(KeptFila {
            tracks: of_the_library(&paths.iter().collect::<Vec<_>>()),
            current: Some(1),
            position: 500_000_000,
            ..KeptFila::default()
        });
        assert!(!s.player.exclusive_wanted(), "Onda opens in the shared mode");
        s.turn_on_and_confirm();
        pump(&s.context, 700);
        assert_eq!(s.device.openings(), 0, "paused: the device is not asked for");
        assert_eq!(s.player.position(), Some(500_000_000));
        s.player.play();
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        assert_eq!(s.device.openings(), 1);
        assert!(
            s.device.received()[0] == heard[1][22050 * 4..],
            "from its place, to its last sample"
        );
    });
}

#[test]
fn a_song_added_while_the_last_one_plays_follows_it_with_no_gap() {
    for of_library in [true, false] {
        scene(Some("test_file"), Device::new().waiting(), None, |s| {
            let (paths, heard) = songs(s, 2);
            waits_for_the_program(s, &heard);
            let opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
            s.player.append(of_the_library(&[&paths[0]]));
            s.turn_on_and_confirm();
            s.player.play();
            s.wait("the last one plays", || s.device.openings() == 1);
            if of_library {
                s.player.append(of_the_library(&[&paths[1]]));
            } else {
                // a file, a folder and a list come this way
                open(&opener, &[paths[1].clone()]);
            }
            let what = format!("of the library {of_library}");
            assert_one_stream(s, 0, &[&heard[0], &heard[1]], &what);
        });
    }
}

/// The piece is handed [`RUN_LIMIT`](koema_onda::track::RUN_LIMIT) songs at a time, and more as it goes on.
#[test]
fn a_fila_of_two_hundred_songs_has_no_gap() {
    scene(Some("test_file"), Device::new().waiting(), None, |s| {
        let (paths, heard) = songs_of(s, 200, 3000);
        waits_for_the_program(s, &heard);
        s.add(&paths.iter().collect::<Vec<_>>());
        s.turn_on_and_confirm();
        s.player.play();
        wait(&s.context, 60, "the Fila ends", || {
            s.player.state() == State::Stopped
        });
        assert_one_stream(s, 0, &heard.iter().collect::<Vec<_>>(), "two hundred songs");
    });
}

#[test]
fn a_fila_that_repeats_goes_round_two_hundred_joints_with_no_gap() {
    let mut device = Device::new();
    device.delay = Duration::from_millis(3);
    scene(Some("test_file"), device, None, |s| {
        let (paths, heard) = songs_of(s, 3, 3000);
        s.add(&paths.iter().collect::<Vec<_>>());
        s.turn_on_and_confirm();
        s.player.set_repeat(Repeat::Queue);
        s.player.play();
        let whole: Vec<u8> = heard.iter().cycle().take(201).flatten().copied().collect();
        wait(&s.context, 60, "two hundred joints", || {
            s.device.seen.lock().unwrap().received.first().map_or(0, Vec::len) >= whole.len()
        });
        s.player.stop();
        assert_eq!(s.device.openings(), 1);
        assert!(s.device.received()[0][..whole.len()] == whole, "round and round");
    });
}

#[test]
fn a_song_of_another_format_read_late_still_has_the_device_opened_for_it() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (paths, heard) = songs(s, 1);
        let [b, c] = ["b.wav", "c.wav"].map(|name| {
            let path = path_in(&s.dir, name);
            write_pcm(&path, 44100, 2, 24, 44100);
            path
        });
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&[&paths[0], &b, &c]));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let seen = s.device.seen.lock().unwrap();
        let opened: Vec<Sample> = seen.opened.iter().map(|format| format.sample).collect();
        assert_eq!(opened, [Sample::S16, Sample::S32], "closed and opened, once");
        assert!(seen.received[0] == heard[0]);
        assert_eq!(seen.received[1].len(), 2 * 44100 * 8, "both of 24 bits, whole");
    });
}

#[test]
fn after_a_long_pause_the_device_is_opened_again_and_the_album_goes_on_with_no_gap() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (paths, heard) = songs(s, 3);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&paths.iter().collect::<Vec<_>>()));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("it plays", || s.player.position().is_some_and(|p| p > 50_000_000));
        s.player.pause();
        s.wait("the device is given back", || {
            s.device.log().iter().any(|line| line.starts_with("closed"))
        });
        pump(&s.context, 300);
        assert_eq!(s.device.openings(), 1, "nothing is opened in the pause");
        s.player.play();
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let received = s.device.received();
        assert_eq!(received.len(), 2, "one more opening, for all that was left");
        let whole = heard.concat();
        assert!(received[1].len() > 2 * heard[0].len(), "from the first song on");
        assert!(whole.ends_with(&received[1]), "from its place to the end");
        assert!(whole.starts_with(&received[0]));
    });
}

#[test]
fn a_device_lost_in_the_second_song_is_not_opened_again_until_the_person_plays() {
    let mut device = Device::new().slow();
    device.gone_after = Some(44_100 + 16_000);
    scene(Some("test_file"), device, None, |s| {
        let (paths, heard) = songs(s, 2);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&paths.iter().collect::<Vec<_>>()));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the device is lost", || {
            s.notices().iter().any(|n| matches!(n, Notice::DeviceLost(_)))
        });
        assert_eq!(s.player.state(), State::Paused);
        // a song that arrives then opens nothing
        s.add(&[&paths[0]]);
        pump(&s.context, 600);
        assert_eq!((s.device.openings(), s.player.state()), (1, State::Paused));
        s.player.play();
        s.wait("the device is opened again", || s.device.openings() == 2);
        s.player.stop();
        assert!(heard.concat().starts_with(&s.device.received()[0]));
    });
}

#[test]
fn a_song_after_one_that_does_not_play_follows_with_no_gap() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (paths, heard) = songs(s, 2);
        let bad = path_in(&s.dir, "bad.flac");
        std::fs::write(&bad, "not sound").unwrap();
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player
            .append(of_the_library(&[&paths[0], &bad, &bad, &paths[1]]));
        s.turn_on_and_confirm();
        s.player.play();
        assert_one_stream(s, 0, &[&heard[0], &heard[1]], "over two that do not play");
    });
}

#[test]
fn songs_that_another_order_brings_next_follow_with_no_gap() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (paths, heard) = songs(s, 5);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&paths.iter().collect::<Vec<_>>()));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the first plays", || s.device.openings() == 1);
        let playing: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(vec![0]));
        let (kept, player) = (playing.clone(), s.player.clone());
        s.player.connect(move |event| {
            if let (Event::Current(Some(at)), State::Playing) = (event, player.state())
                && kept.borrow().last() != Some(at)
            {
                kept.borrow_mut().push(*at);
            }
        });
        s.player.set_shuffle(true);
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let playing = playing.borrow();
        assert_eq!(playing.len(), 5, "{playing:?}");
        let order: Vec<_> = playing.iter().map(|&at| &heard[at]).collect();
        assert_one_stream(s, 0, &order, &format!("in the order {playing:?}"));
    });
}

#[test]
fn songs_of_a_fila_that_comes_back_follow_each_other_with_no_gap() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (paths, heard) = songs(s, 3);
        let opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&[&paths[0], &paths[1]]));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the first plays", || s.device.openings() == 1);
        let before = s.player.replace(of_the_library(&[&paths[2]]), 0);
        s.wait("the other plays", || s.device.openings() == 2);
        opener.restore(before);
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let received = s.device.received();
        assert_eq!(received.len(), 3, "one stream for all of the Fila that came back");
        let whole = [&heard[0][..], &heard[1]].concat();
        assert!(
            received[2].len() > heard[1].len() && whole.ends_with(&received[2]),
            "from its place to its end"
        );
    });
}

#[test]
fn a_song_of_another_rate_read_late_still_has_the_device_opened_for_it() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, a_samples) = s.tone("a.wav", 44100, 1, 3000);
        let (b, b_samples) = s.tone("b.wav", 48000, 1, 6000);
        let (c, c_samples) = s.tone("c.wav", 48000, 1, 9000);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&[&a, &b, &c]));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let rates: Vec<u32> = s
            .device
            .seen
            .lock()
            .unwrap()
            .opened
            .iter()
            .map(|it| it.rate)
            .collect();
        assert_eq!(
            rates,
            [44100, 48000],
            "closed and opened for the other rate, once"
        );
        let after = [bytes_of(&b_samples), bytes_of(&c_samples)].concat();
        assert!(s.device.received() == [bytes_of(&a_samples), after]);
    });
}

/// The songs of `got`, by their number in `heard`, all as long as each other: each whole.
fn songs_in(got: &[u8], heard: &[Vec<u8>]) -> Vec<usize> {
    got.chunks(heard[0].len())
        .map(|song| {
            heard
                .iter()
                .position(|it| it == song)
                .expect("a whole song, from its first sample to its last")
        })
        .collect()
}

#[test]
fn songs_added_with_the_shuffle_on_in_the_last_moments_of_one_all_play_in_that_round() {
    for round in 0..4 {
        let mut device = Device::new().slow();
        device.holds = 22_050;
        scene(Some("test_file"), device, None, |s| {
            let (paths, heard) = songs(s, 3);
            let (late, late_heard) = songs_of(s, 12, 3000);
            s.add(&paths.iter().collect::<Vec<_>>());
            s.turn_on_and_confirm();
            s.player.set_shuffle(true);
            s.player.play();
            // the first still sounds, and the one after it is being written
            s.wait("the one after is being written", || {
                s.device
                    .received()
                    .first()
                    .is_some_and(|got| got.len() > heard[0].len())
            });
            assert_eq!(s.player.current(), Some(0), "the first still sounds");
            s.add(&late.iter().collect::<Vec<_>>());
            s.wait("the Fila ends", || s.player.state() == State::Stopped);
            let got = s.device.received().concat();
            let times = |song: &Vec<u8>| got.windows(song.len()).step_by(4).filter(|it| it == song).count();
            let whole: Vec<usize> = heard.iter().chain(&late_heard).map(times).collect();
            assert_eq!(whole, [1; 15], "round {round}: each once");
        });
    }
}

#[test]
fn songs_added_with_the_shuffle_on_in_the_shared_mode_all_play_in_that_round() {
    for round in 0..4 {
        scene(None, Device::new(), None, |s| {
            let (paths, _) = songs(s, 3);
            let (late, _) = songs_of(s, 12, 3000);
            s.add(&paths.iter().collect::<Vec<_>>());
            s.player.set_shuffle(true);
            s.player.play();
            s.wait("it sounds", || s.shared.frames() > 0);
            // the pipeline has the next one already, and nobody was told
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(s.player.current(), Some(0), "the first still sounds");
            s.add(&late.iter().collect::<Vec<_>>());
            s.wait("the Fila ends", || s.player.state() == State::Stopped);
            let mut told = currents(s);
            told.dedup();
            told.pop();
            told.sort();
            assert_eq!(told, (0..15).collect::<Vec<_>>(), "round {round}: each once");
        });
    }
}

/// What the pipeline or the device has already when the shuffle is turned on is the next one, and nothing is left behind.
#[test]
fn the_shuffle_turned_on_in_the_last_moments_of_a_song_leaves_none_out_of_the_round() {
    for round in 0..3 {
        scene(None, Device::new(), None, |s| {
            let (paths, heard) = songs(s, 8);
            s.add(&paths.iter().collect::<Vec<_>>());
            s.player.play();
            s.wait("it sounds", || s.shared.frames() > 0);
            // the pipeline has the next one already, and nobody was told
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(s.player.current(), Some(0), "the first still sounds");
            s.player.set_shuffle(true);
            s.wait("the Fila ends", || s.player.state() == State::Stopped);
            let mut told = currents(s);
            told.dedup();
            told.pop();
            assert_eq!(told[..2], [0, 1], "round {round}: the one it had");
            told.sort();
            assert_eq!(told, (0..8).collect::<Vec<_>>(), "round {round}: each once");
            let all: usize = heard.iter().map(|song| song.len() / 4).sum();
            assert_eq!(
                s.shared.frames(),
                all,
                "round {round}: nothing twice, cut or added"
            );
        });
    }
    let mut device = Device::new().slow();
    device.holds = 22_050;
    scene(Some("test_file"), device, None, |s| {
        let (paths, heard) = songs(s, 8);
        s.add(&paths.iter().collect::<Vec<_>>());
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the one after is being written", || {
            let received = s.device.received();
            received.first().is_some_and(|got| got.len() > heard[0].len())
        });
        assert_eq!(s.player.current(), Some(0), "the first still sounds");
        s.player.set_shuffle(true);
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let mut told = currents(s);
        told.dedup();
        told.pop();
        told.sort();
        assert_eq!(told, (0..8).collect::<Vec<_>>(), "on the device: each once");
    });
}

/// Songs the device takes and songs it does not, of the library, in the drawn order: the ones it takes, by their number,
/// as they reached it once the answer is to skip the others. `next` asks for each next one instead of waiting for it.
fn skipped_in_the_drawn_order(repeat: bool, next: bool) {
    for round in 0..6 {
        scene(Some("test_file"), Device::new().slow(), None, |s| {
            let (good, heard) = songs_of(s, 6, 6000);
            let bad: Vec<PathBuf> = (0..4)
                .map(|at| pcm(s, &format!("bad{at}.wav"), 96000, 2, 16))
                .collect();
            let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
            let mixed: Vec<&PathBuf> = vec![
                &good[0], &bad[0], &good[1], &bad[1], &good[2], &good[3], &bad[2], &good[4], &bad[3],
                &good[5],
            ];
            s.player.append(of_the_library(&mixed));
            s.turn_on_and_confirm();
            s.player.set_shuffle(true);
            if repeat {
                s.player.set_repeat(Repeat::Queue);
            }
            s.player.play();
            s.wait("the question", || s.player.question().is_some());
            s.player.answer_refused(OnRefusal::Skip);
            if next {
                let mut at = s.player.current();
                while s.player.state() != State::Stopped {
                    s.wait("another plays", || {
                        s.player.state() == State::Stopped
                            || s.player.current() != at && s.player.signal() != Signal::Off
                    });
                    at = s.player.current();
                    if s.player.state() != State::Stopped {
                        s.player.next();
                    }
                }
                let taken: Vec<usize> = (0..mixed.len()).filter(|at| good.contains(mixed[*at])).collect();
                let mut told: Vec<usize> = currents(s).into_iter().filter(|at| taken.contains(at)).collect();
                told.dedup();
                told.pop();
                told.sort();
                assert_eq!(told, taken, "round {round}: each once");
                return;
            }
            if repeat {
                s.wait("three rounds", || {
                    let seen = s.device.seen.lock().unwrap();
                    let got: usize = seen.received.iter().map(Vec::len).sum();
                    got > 18 * heard[0].len() || s.saw(|e| matches!(e, Event::Ended))
                });
                assert!(
                    !s.saw(|e| matches!(e, Event::Ended)),
                    "round {round}: it goes round"
                );
                s.player.stop();
            } else {
                s.wait("the Fila ends", || s.saw(|e| matches!(e, Event::Ended)));
            }
            let mut got = s.device.received().concat();
            got.truncate(got.len() / heard[0].len() * heard[0].len());
            let played = songs_in(&got, &heard);
            let mut once = played[..6].to_vec();
            once.sort();
            assert_eq!(
                once,
                [0, 1, 2, 3, 4, 5],
                "round {round}: each once, in {played:?}"
            );
            assert_eq!(played.len() > 6, repeat, "round {round}: {played:?}");
            for (at, song) in played.iter().enumerate().skip(6) {
                assert_eq!(
                    *song,
                    played[at - 6],
                    "round {round}: the same order again, in {played:?}"
                );
            }
        });
    }
}

#[test]
fn with_the_shuffle_on_skipping_the_refused_plays_each_other_one_once() {
    skipped_in_the_drawn_order(false, false);
}

#[test]
fn with_the_shuffle_and_the_repeat_on_skipping_the_refused_goes_round_in_the_drawn_order() {
    skipped_in_the_drawn_order(true, false);
}

#[test]
fn with_the_shuffle_on_asking_for_the_next_skips_the_refused_in_the_drawn_order() {
    skipped_in_the_drawn_order(false, true);
}

/// Too late to follow with no gap: all of the last one is written, and it still sounds.
#[test]
fn a_song_added_too_late_plays_all_the_same_after_a_gap() {
    let mut device = Device::new().slow();
    device.holds = 22_050;
    scene(Some("test_file"), device, None, |s| {
        let (paths, heard) = songs(s, 2);
        s.add(&[&paths[0]]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("all of it is written", || {
            s.device.received().first() == Some(&heard[0])
        });
        assert_eq!(s.player.state(), State::Playing, "it still sounds");
        s.add(&[&paths[1]]);
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        assert!(s.device.received() == heard, "each whole, once");
    });
}

#[test]
fn a_song_of_the_library_added_in_the_shared_mode_follows_with_no_gap() {
    scene(None, Device::new(), None, |s| {
        let (paths, heard) = songs(s, 2);
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        s.player.append(of_the_library(&[&paths[0]]));
        s.player.play();
        s.wait("it sounds", || s.shared.frames() > 0);
        s.player.append(of_the_library(&[&paths[1]]));
        s.wait("the Fila ends", || s.player.state() == State::Stopped);
        let made: Vec<i16> = heard
            .iter()
            .flat_map(|song| song.chunks(4))
            .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
            .collect();
        let got = s.shared.left();
        assert_eq!(got.len(), made.len(), "no more and no less than both");
        assert!(got == made, "one after the other");
        assert_eq!(s.device.openings(), 0);
    });
}

/// "Previous" goes to the song before in the Fila that has its turn: past the refused ones when they are skipped, and to
/// them when they are played in the shared mode.
#[test]
fn previous_goes_past_the_refused_songs_that_are_skipped_and_only_those() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let paths = ["a.wav", "b.wav"].map(|name| s.tone(name, 44100, 20, 2000).0);
        let bad = ["w.wav", "x.wav", "y.wav"].map(|name| pcm(s, name, 96000, 2, 16));
        // refused, a, refused, refused, b
        s.add(&[&bad[0], &paths[0], &bad[1], &bad[2], &paths[1]]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        s.player.answer_refused(OnRefusal::Skip);
        let plays = |what: &str, at: usize, openings: usize| {
            s.wait(what, || {
                let sounds = s.device.received().last().is_some_and(|r| r.len() > 4000);
                s.device.openings() == openings && sounds
            });
            assert_eq!(s.player.current(), Some(at), "{what}");
        };
        plays("a plays", 1, 1);
        s.player.next();
        plays("b plays", 4, 2);
        s.player.previous();
        plays("a plays again, over the two between", 1, 3);
        // with only refused ones before it, it is as the first of the Fila: it starts again
        s.player.previous();
        plays("a starts again", 1, 4);
        assert_eq!(s.shared.frames(), 0, "nothing went through the mixing");
    });
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (a, b) = (
            s.tone("a.wav", 44100, 20, 2000).0,
            s.tone("b.wav", 44100, 20, 2000).0,
        );
        let bad = pcm(s, "x.wav", 96000, 2, 16);
        s.add(&[&bad, &a, &b]);
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        s.player.answer_refused(OnRefusal::Shared);
        s.wait("it goes through the mixing", || s.shared.frames() > 0);
        s.player.play_index(1);
        s.wait("a plays", || {
            s.device.received().last().is_some_and(|r| r.len() > 4000)
        });
        s.player.previous();
        assert_eq!(
            s.player.current(),
            Some(0),
            "the refused one plays in the shared mode"
        );
    });
}

#[test]
fn a_refused_song_in_the_middle_of_an_album_does_not_close_the_device() {
    scene(Some("test_file"), Device::new().slow(), None, |s| {
        let (paths, heard) = songs(s, 3);
        let bad = [pcm(s, "bad.wav", 96000, 2, 16), pcm(s, "worse.wav", 96000, 2, 16)];
        let _opener = Opener::new(&s.player, &s.dir.path().join("cache"), |_| {});
        // the answer is given once, before
        s.player.append(of_the_library(&[
            &bad[0], &paths[0], &paths[1], &bad[1], &paths[2],
        ]));
        s.turn_on_and_confirm();
        s.player.play();
        s.wait("the question", || s.player.question().is_some());
        s.player.answer_refused(OnRefusal::Skip);
        s.wait("the first plays", || {
            s.player.current() == Some(1) && !s.device.received().concat().is_empty()
        });
        let from = s.device.openings() - 1;
        assert_one_stream(
            s,
            from,
            &heard.iter().collect::<Vec<_>>(),
            "over one that is refused",
        );
    });
}

/// The question is on the screen, and the person paused: the answer moves the Fila and nothing sounds.
#[test]
fn skipping_after_a_pause_at_the_question_leaves_the_next_song_paused_at_its_beginning() {
    for repeat in [Repeat::Off, Repeat::Queue] {
        scene(Some("test_file"), Device::new().slow(), None, |s| {
            let (paths, heard) = songs(s, 2);
            let bad = [pcm(s, "bad.wav", 96000, 2, 16), pcm(s, "worse.wav", 96000, 2, 16)];
            s.add(&[&paths[0], &bad[0], &bad[1], &paths[1]]);
            s.player.set_repeat(repeat);
            s.turn_on_and_confirm();
            s.player.play_index(1);
            s.wait("the question", || s.player.question().is_some());
            let before = s.device.received().concat().len();
            s.player.pause();
            s.player.answer_refused(OnRefusal::Skip);
            pump(&s.context, 400);
            assert_eq!((s.player.state(), s.player.current()), (State::Paused, Some(3)));
            assert_eq!(s.player.position(), Some(0));
            assert_eq!(s.device.received().concat().len(), before, "nothing sounds");
            assert_eq!(s.shared.frames(), 0);
            s.player.play();
            s.wait("it plays from its beginning", || {
                s.device.received().concat().len() >= before + heard[1].len()
            });
            assert!(s.device.received().concat()[before..].starts_with(&heard[1]));
        });
    }
}

#[test]
fn skipping_after_a_pause_with_the_refused_song_the_last_one_ends_the_fila_or_goes_round() {
    for repeat in [Repeat::Off, Repeat::Queue] {
        scene(Some("test_file"), Device::new().slow(), None, |s| {
            let (paths, _) = songs(s, 1);
            let bad = pcm(s, "bad.wav", 96000, 2, 16);
            s.add(&[&paths[0], &bad]);
            s.player.set_repeat(repeat);
            s.turn_on_and_confirm();
            s.player.play_index(1);
            s.wait("the question", || s.player.question().is_some());
            s.player.pause();
            s.player.answer_refused(OnRefusal::Skip);
            pump(&s.context, 400);
            let there = match repeat {
                Repeat::Off => State::Stopped,
                _ => State::Paused,
            };
            assert_eq!((s.player.state(), s.player.current()), (there, Some(0)));
            assert!(s.device.received().concat().is_empty(), "nothing sounds");
        });
    }
}
