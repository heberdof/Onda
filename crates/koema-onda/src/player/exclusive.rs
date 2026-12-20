//! The exclusive mode inside the player: the sound written straight to the device the person named,
//! bit for bit, by the piece in `onda-exclusivo`.
//!
//! What this module keeps true, whatever the way a track is started:
//!
//! * **The mode never changes by itself.** Only the person's button turns it on or off. A device that
//!   is busy, silent or is lost stops the music and says why; it never falls back to the shared mode,
//!   nor to another device. The one thing that plays a track in the shared mode while the button is
//!   on is the person's answer "Tocar estas pelo modo compartilhado" to the question about the tracks
//!   the device does not take (asked once for a Fila, see [`OnRefusal`]); the next track goes back to the
//!   device through the same gate as any other. The device is the one the person named, built in one place
//!   ([`Player::set_output_factory`]), and with no device named no `Output` is ever built.
//! * **Nothing reaches the device before the person confirmed the volume warning** (one place makes
//!   the exclusive player: `open`, and it refuses to run before the confirmation).
//! * **The card is asked of the sound server before the device is opened, and given back after it is
//!   closed.** The reservation is held exactly while the device is open: `set_playing(true)` from
//!   before the device opens, and the device is closed (the exclusive player is dropped, which joins
//!   its thread) before the name is let go of.
//! * Events of the exclusive player arrive on its thread; it wakes the main loop through a socket
//!   that GTK's loop watches (no polling, no blocking), and they are read here on the main thread.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    io::Write,
    os::unix::net::UnixStream,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Instant,
};

use gio::prelude::*;
use gstreamer::prelude::*;
use onda_exclusivo::{self as ex, mixer::Volume};

use super::{Event, Inner, Player, State};
use crate::{
    config::{self, SaveError, Settings},
    i18n::{fill, gettext},
    signal::{Signal, refusal_text},
    track::{Take, Track},
};

/// The name other programs are shown for whoever holds the card, and the priority it asks with
/// (only others compare it: Onda says yes when idle and no when playing, whatever is asked).
const APPLICATION: &str = "Onda";
const PRIORITY: i32 = 10;

/// The three states of the button of the exclusive mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// The shared mode.
    Off,
    /// Asked for, and the device is not Onda's yet (or is not any more): nothing plays on it.
    Asked,
    /// The device is Onda's.
    On,
}

/// What choosing a device (or the DoP switch) did to the exclusive mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// It holds from now on.
    Now,
    /// It is written in the file, and the player keeps the device it has until the person turns the
    /// exclusive mode off: the sound never moves to another device, nor changes how it is sent, in
    /// the middle of what the person asked for. The next start of the mode uses it.
    AtNextStart,
}

/// What the program says about the exclusive mode, in words, when something is not as the person
/// wanted. None of these changes the mode.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// Another program holds the card and would not let go.
    Busy,
    /// The holder of the card did not answer.
    NoAnswer,
    /// The sound server could not be asked.
    BusFailed(String),
    /// The device could not be opened.
    CannotOpen(String),
    /// The device went away while playing.
    DeviceLost(String),
    /// The exclusive player's thread ended with no word.
    Stopped,
    /// The device does not take this track as it is (the track's number in the Fila, its title and why).
    Refused {
        index: usize,
        title: String,
        reason: String,
    },
    /// No track of what is left in the Fila is one the device takes, and the person chose to skip them.
    NothingLeft,
    /// Another program asked for the card and Onda, idle, gave it.
    Released,
    /// The card was taken away by force.
    Taken,
}

impl Notice {
    /// The technical reason behind the words, for the program's log only: the person reads the words.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Notice::BusFailed(why) | Notice::CannotOpen(why) | Notice::DeviceLost(why) => Some(why),
            _ => None,
        }
    }

    /// The words for the person.
    pub fn say(&self) -> String {
        match self {
            Notice::Busy => gettext(
                "O aparelho está em uso por outro programa, que não quis soltá-lo. Nada foi tocado. Desligue o modo exclusivo para tocar pela mistura do sistema.",
            ),
            Notice::NoAnswer => gettext(
                "O programa que está com o aparelho não respondeu ao pedido para soltá-lo. Nada foi tocado. Desligue o modo exclusivo para tocar pela mistura do sistema.",
            ),
            Notice::BusFailed(_) => gettext(
                "Não foi possível pedir o aparelho ao servidor de som. Nada foi tocado. Desligue o modo exclusivo para tocar pela mistura do sistema.",
            ),
            Notice::CannotOpen(_) => gettext(
                "Não foi possível abrir o aparelho. Nada foi tocado. Desligue o modo exclusivo para tocar pela mistura do sistema.",
            ),
            Notice::DeviceLost(_) => gettext(
                "O aparelho foi perdido. A música está em pausa: toque de novo para recomeçar a faixa ou desligue o modo exclusivo.",
            ),
            Notice::Stopped => gettext(
                "O som do modo exclusivo parou por um erro do programa. A música está em pausa: toque de novo para recomeçar a faixa ou desligue o modo exclusivo.",
            ),
            Notice::Refused { title, reason, .. } => fill(
                gettext("Não toca no modo exclusivo: {} ({}). A Fila segue para a próxima."),
                &[title, reason],
            ),
            Notice::NothingLeft => {
                gettext("Não sobrou nenhuma faixa que o aparelho aceite. O aparelho foi devolvido.")
            }
            Notice::Released => gettext(
                "Outro programa pediu o aparelho e ele foi devolvido. A música está em pausa: toque de novo para recomeçar a faixa.",
            ),
            Notice::Taken => gettext(
                "Outro programa tomou o aparelho. A música está em pausa: toque de novo para recomeçar a faixa.",
            ),
        }
    }
}

/// What the person said to do with the tracks of a Fila that the device does not take. It holds for
/// that Fila until it is cleared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnRefusal {
    /// "Pular estas": they stay marked and the Fila goes on without them.
    Skip,
    /// "Tocar estas pelo modo compartilhado": only they go through the system's mixing; the next
    /// track is on the device again.
    Shared,
}

/// What the question about the tracks the device does not take says, once per Fila.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// How many tracks of the Fila the device does not take.
    pub count: usize,
    pub title: String,
    pub artist: String,
    /// What the first one has.
    pub has: String,
    /// What the device accepts.
    pub accepts: String,
}

/// Why the system's step of the device's volume was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepRefused {
    /// Onda does not hold a device in the exclusive mode.
    NotHolding,
    /// The device has no volume control that can be moved.
    NoControl,
}

impl StepRefused {
    /// The plain words of the refusal.
    pub fn say(&self) -> &'static str {
        match self {
            Self::NotHolding => "Onda does not hold a device in the exclusive mode",
            Self::NoControl => "the device has no volume control",
        }
    }
}

/// What the person's answer to the volume warning is waited for to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waiting {
    /// The track that is current when the answer comes (the button was turned on while music played).
    Current,
    /// This track (it was asked for, with the mode on).
    Index(usize),
}

/// The device of the program with a memory: what it says it accepts is kept, for the settings page
/// to show once the device was opened. It asks nothing more of the device than the piece does.
struct Learning {
    inner: Box<dyn ex::Output>,
    device: String,
    into: Arc<Mutex<HashMap<String, Learned>>>,
}

/// What a device said it takes, and the rates it was asked about when it said so (a rate that is not
/// a standard one is listed only when the device was asked about it).
#[derive(Clone)]
struct Learned {
    caps: ex::Capabilities,
    asked: Vec<u32>,
}

impl ex::Output for Learning {
    fn capabilities(&mut self, file_rate: u32) -> Result<ex::Capabilities, ex::DeviceError> {
        let caps = self.inner.capabilities(file_rate)?;
        let mut learned = self.into.lock().expect("the lock of what devices took");
        match learned.get_mut(&self.device) {
            Some(known) => {
                // what the device lists for a rate it lists again, whatever the file that asked
                let mut rates = known.caps.rates.clone();
                rates.extend(&caps.rates);
                rates.sort_unstable();
                rates.dedup();
                known.caps = ex::Capabilities {
                    rates,
                    ..caps.clone()
                };
                known.asked.push(file_rate);
            }
            None => {
                learned.insert(
                    self.device.clone(),
                    Learned {
                        caps: caps.clone(),
                        asked: vec![file_rate],
                    },
                );
            }
        }
        Ok(caps)
    }

    fn open(&mut self, format: ex::DeviceFormat) -> Result<Box<dyn ex::Sink>, ex::DeviceError> {
        self.inner.open(format)
    }

    fn give_up_when(&mut self, stopped: ex::Stopped) {
        self.inner.give_up_when(stopped);
    }
}

/// The exclusive player and the card, while the device is Onda's. The device is closed before the
/// name is let go of, whatever way this goes away.
struct Run {
    player: Option<ex::Player>,
    reservation: Option<ex::reserve::Reservation>,
    /// The start the reservation's events belong to; moved on when the reservation goes on to the
    /// next start.
    owner: Rc<Cell<u64>>,
    /// The device opened, as the settings name it.
    device: String,
    /// The index in the Fila of each track the exclusive player was given, in its order.
    map: Vec<usize>,
    /// Whether a track has started on the device since it was opened.
    started: bool,
    /// The name to show for the device, as the settings page names it.
    label: String,
}

impl Drop for Run {
    fn drop(&mut self) {
        // dropping the exclusive player stops it and joins its thread, which closes the device
        drop(self.player.take());
        if let Some(reservation) = self.reservation.take() {
            reservation.set_playing(false);
            drop(reservation);
        }
    }
}

pub(super) struct Exclusive {
    settings: RefCell<Settings>,
    /// What the file says now when it was changed while the mode is on: it holds from the next start.
    pending: RefCell<Option<Settings>>,
    /// The person's configuration folder, where `onda/config.toml` is written.
    home: RefCell<Option<PathBuf>>,
    bus: RefCell<Option<gio::DBusConnection>>,
    factory: RefCell<Rc<dyn Fn(&str) -> Box<dyn ex::Output>>>,
    /// How many times the factory was asked for an output.
    built: Cell<usize>,
    /// Where the devices to choose from come from. The default lists none: only the program hands
    /// over the one that asks the sound library.
    lister: RefCell<Rc<dyn Fn() -> Vec<ex::Listed>>>,
    /// How many times the lister was asked.
    listed: Cell<usize>,
    /// Where the volume control of a device comes from. The default finds none: only the program
    /// hands over the one that reads the card's mixer.
    finder: RefCell<Rc<dyn Fn(&str) -> Option<Volume>>>,
    /// The volume control of the device of the exclusive mode, found once the warning was confirmed
    /// for it: the device it was looked for, and what was found (nothing, or what went wrong with it).
    control: RefCell<Option<(String, Option<Volume>)>>,
    /// The level the device was last known to have, to tell what changes.
    level: Cell<Option<f64>>,
    /// What each device took, as Onda learned it when it opened that device in this session.
    accepts: Arc<Mutex<HashMap<String, Learned>>>,
    /// The person turned the button on.
    wanted: Cell<bool>,
    /// What the person said about the tracks of this Fila the device does not take; none until asked.
    answer: Cell<Option<OnRefusal>>,
    /// The track whose turn came before the question was answered: nothing plays until it is.
    asking: Cell<Option<usize>>,
    /// The current track plays in the shared mode because of the answer; the device is not Onda's.
    diverted: Cell<bool>,
    /// The devices for which the person confirmed that the sound goes out at the device's own volume
    /// (once per device in a session: the answer is for the device the warning was about).
    confirmed: RefCell<HashSet<String>>,
    waiting: Cell<Option<Waiting>>,
    /// The track (its id) that was asked for while the mode is on and whose file has not been read: it
    /// starts when the reading answers, as what it turns out to be.
    reading: Cell<Option<u64>>,
    /// Where a track is asked to be read ahead of the others waiting (the program's reader).
    reader: RefCell<Option<Rc<dyn Fn(Track)>>>,
    /// Told apart each time the device is asked for, so that an answer that comes late is dropped.
    generation: Cell<u64>,
    run: RefCell<Option<Run>>,
    signal: RefCell<Signal>,
    /// Where the track is, in nanoseconds, while it is paused with the device given back: it goes on
    /// from there when the device is asked for again.
    held_at: Cell<Option<u64>>,
    /// Where the track being started on the device begins (the track's number in the Fila and the
    /// time): set by going on after the device was given back, taken when the device opens.
    start_at: Cell<Option<(usize, u64)>>,
    last_notice: RefCell<Option<Notice>>,
    /// The end of the socket the exclusive player's thread writes to; its other end is watched.
    wake: UnixStream,
}

impl Exclusive {
    pub(super) fn new() -> (Exclusive, UnixStream) {
        let (wake, watched) = UnixStream::pair().expect("a pair of sockets");
        wake.set_nonblocking(true)
            .expect("the socket is made non-blocking");
        watched
            .set_nonblocking(true)
            .expect("the socket is made non-blocking");
        (
            Exclusive {
                settings: RefCell::default(),
                pending: RefCell::default(),
                home: RefCell::default(),
                bus: RefCell::default(),
                factory: RefCell::new(Rc::new(|name| Box::new(ex::AlsaOutput::new(name)))),
                built: Cell::new(0),
                lister: RefCell::new(Rc::new(Vec::new)),
                listed: Cell::new(0),
                finder: RefCell::new(Rc::new(|_| None)),
                control: RefCell::default(),
                level: Cell::new(None),
                accepts: Arc::default(),
                wanted: Cell::new(false),
                answer: Cell::new(None),
                asking: Cell::new(None),
                diverted: Cell::new(false),
                confirmed: RefCell::default(),
                waiting: Cell::new(None),
                reading: Cell::new(None),
                reader: RefCell::new(None),
                generation: Cell::new(0),
                run: RefCell::default(),
                signal: RefCell::new(Signal::Off),
                held_at: Cell::new(None),
                start_at: Cell::new(None),
                last_notice: RefCell::default(),
                wake,
            },
            watched,
        )
    }
}

/// Watches `watched` on the main loop: each time the exclusive player's thread wrote to it, reads
/// what the player says. The task ends when the program's player does.
pub(super) fn watch(inner: &Rc<Inner>, watched: UnixStream) {
    let Ok(socket) = gio::Socket::from_fd(std::os::fd::OwnedFd::from(watched)) else {
        return;
    };
    socket.set_blocking(false);
    let weak = Rc::downgrade(inner);
    glib::MainContext::ref_thread_default().spawn_local(async move {
        let nobody = None::<&gio::Cancellable>;
        loop {
            let condition = glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR;
            SocketExtManual::create_source_future(&socket, condition, nobody, glib::Priority::DEFAULT).await;
            let mut closed = false;
            let mut sink = [0u8; 64];
            loop {
                match socket.receive(&mut sink, nobody) {
                    Ok(0) => {
                        closed = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            match weak.upgrade() {
                Some(inner) if !closed => Player(inner).exclusive_events(),
                _ => return,
            }
        }
    });
}

/// Once a second: whether the music was paused long enough to give the device back.
pub(super) fn keep_time(inner: &Rc<Inner>) {
    let weak = Rc::downgrade(inner);
    glib::MainContext::ref_thread_default().spawn_local(async move {
        loop {
            glib::timeout_future_seconds(1).await;
            match weak.upgrade() {
                Some(inner) => Player(inner).tick(Instant::now()),
                None => return,
            }
        }
    });
}

impl Player {
    fn ex(&self) -> &Exclusive {
        &self.0.exclusive
    }

    /// What the exclusive mode needs: the device the person named, and the connection to the bus of
    /// the session to ask the sound server for its card (none: the device is opened without asking).
    pub fn configure_exclusive(&self, settings: Settings, bus: Option<gio::DBusConnection>) {
        *self.ex().settings.borrow_mut() = settings;
        *self.ex().pending.borrow_mut() = None;
        *self.ex().bus.borrow_mut() = bus;
        self.emit(Event::Mode);
    }

    /// Where the settings file is written, when the program told where.
    pub(super) fn playback_home(&self) -> Option<PathBuf> {
        self.ex().home.borrow().clone()
    }

    /// The repeat or the shuffle changed while the device is Onda's: the piece is handed what follows
    /// the track it plays in the new order, with the device open and that track untouched. Only when
    /// the piece has already gone on to the next track (its last moments) is it started again from
    /// the track playing, from where it is (a short gap, once); paused, the device is then given back
    /// and going on starts it the same way.
    pub(super) fn reorder_exclusive(&self) {
        if !self.device_is_open() || self.follow_in_the_new_order() {
            return;
        }
        match self.state() {
            State::Playing => {
                if let Some(at) = self.current() {
                    let place = self.exclusive_position();
                    self.play_index_from(at, place);
                }
            }
            State::Paused => {
                let at = self.exclusive_position();
                self.give_back();
                self.ex().held_at.set(at);
            }
            State::Stopped => {}
        }
    }

    /// Hands the piece what follows the track it plays, in the play order of now; whether it took it.
    fn follow_in_the_new_order(&self) -> bool {
        let ex = self.ex();
        let Some((playing, at)) = ex.run.borrow().as_ref().and_then(|run| {
            let playing = run.player.as_ref()?.position().index;
            Some((playing, *run.map.get(playing)?))
        }) else {
            return false;
        };
        let (mut paths, mut map) = self.exclusive_run_from(at);
        if map.first() != Some(&at) {
            return false;
        }
        paths.remove(0);
        map.remove(0);
        let mut run = ex.run.borrow_mut();
        let Some(run) = run.as_mut() else {
            return false;
        };
        if !run.player.as_ref().is_some_and(|player| player.follow_with(playing, paths)) {
            return false;
        }
        run.map.truncate(playing + 1);
        run.map.extend(map);
        true
    }

    /// Where the settings file is written: `onda/config.toml` under `config_home`.
    pub fn set_settings_home(&self, config_home: PathBuf) {
        *self.ex().home.borrow_mut() = Some(config_home);
    }

    /// The settings as the file gives them: what the person chose last, even when the mode on now
    /// still plays on the device it had.
    pub fn chosen_settings(&self) -> Settings {
        let ex = self.ex();
        let pending = ex.pending.borrow().clone();
        pending.unwrap_or_else(|| ex.settings.borrow().clone())
    }

    /// Whether what was chosen waits for the next start of the exclusive mode.
    pub fn choice_waits(&self) -> bool {
        self.ex().pending.borrow().is_some()
    }

    /// Chooses the device of the exclusive mode: written in `onda/config.toml` whole and safely.
    /// Nothing is changed when the file cannot be written. While the mode is on the choice is kept
    /// for its next start (see [`Choice`]).
    pub fn choose_device(&self, name: &str) -> Result<Choice, SaveError> {
        if self.chosen_settings().device.as_deref() == Some(name) {
            return Ok(self.choice_now());
        }
        let home = self.settings_home()?;
        self.took(config::choose_device(&home, name)?)
    }

    /// Whether the chosen device takes DoP, kept for that device in the file.
    pub fn set_dop(&self, on: bool) -> Result<Choice, SaveError> {
        if self.chosen_settings().dop == on {
            return Ok(self.choice_now());
        }
        let home = self.settings_home()?;
        self.took(config::set_dop(&home, on)?)
    }

    fn settings_home(&self) -> Result<PathBuf, SaveError> {
        self.ex().home.borrow().clone().ok_or(SaveError::NoFolder)
    }

    fn choice_now(&self) -> Choice {
        if self.choice_waits() {
            Choice::AtNextStart
        } else {
            Choice::Now
        }
    }

    /// What the file now says: it holds at once with the mode off, and at the next start with it on.
    fn took(&self, settings: Settings) -> Result<Choice, SaveError> {
        let ex = self.ex();
        let waits = ex.wanted.get() && *ex.settings.borrow() != settings;
        if waits {
            *ex.pending.borrow_mut() = Some(settings);
        } else {
            *ex.settings.borrow_mut() = settings;
            *ex.pending.borrow_mut() = None;
        }
        self.emit(Event::Mode);
        Ok(if waits { Choice::AtNextStart } else { Choice::Now })
    }

    /// Who reads files: when a track is asked for while the exclusive mode is on and its file has not
    /// been read, `reader` is handed the track and must have it read ahead of the others waiting, and
    /// then give the answer to [`Player::update`]. Nothing starts before that.
    pub fn set_reader(&self, reader: impl Fn(Track) + 'static) {
        *self.ex().reader.borrow_mut() = Some(Rc::new(reader));
    }

    /// Whether a track is waiting for its file to be read before it starts.
    pub fn waiting_for_reading(&self) -> bool {
        self.ex().reading.get().is_some()
    }

    pub(super) fn reading_id(&self) -> Option<u64> {
        self.ex().reading.get()
    }

    /// No track waits for its file any more (something else was asked for, or everything stopped).
    pub(super) fn stop_waiting_for_reading(&self) {
        self.ex().reading.set(None);
    }

    /// A track asked for while the mode is on, whose file is not read: its kind is only a guess from
    /// its name, so nothing starts, in any mode. It is the current one and the state says playing
    /// (the person asked), the button says the device is not Onda's yet, the Sinal is off and there is
    /// no position; the reader is asked for this file first.
    pub(super) fn wait_for_reading(&self, index: usize) {
        let track = {
            let mut shared = self.0.shared.lock().expect("the Fila's lock");
            shared.pending.clear();
            shared.queue.current = Some(index);
            shared.built_video = false;
            shared.queue.tracks[index].clone()
        };
        let _ = self.0.playbin.set_state(gstreamer::State::Null);
        self.give_back();
        self.ex().reading.set(Some(track.id));
        self.emit(Event::Current(Some(index)));
        self.set_state(State::Playing);
        self.emit(Event::Mode);
        let reader = self.ex().reader.borrow().clone();
        if let Some(reader) = reader {
            reader(track);
        }
    }

    /// The file of the track that waited was read: it starts as what it is, or, when it does not play,
    /// the Fila goes on.
    pub(super) fn reading_answered(&self, at: usize) {
        self.ex().reading.set(None);
        let failed = self.0.shared.lock().expect("the Fila's lock").queue.tracks[at]
            .problem
            .clone();
        self.emit(Event::Queue);
        let Some(reason) = failed else {
            return self.play_index(at);
        };
        self.emit(Event::Failed(at, reason));
        let next = self.0.shared.lock().expect("the Fila's lock").queue.following(at);
        match next {
            Some(next) => self.play_index(next),
            None => self.end_of_queue(),
        }
    }

    pub(super) fn set_diverted(&self, on: bool) {
        self.ex().diverted.set(on);
    }

    /// Something else was asked for: a question that waited is no longer waiting for its track.
    pub(super) fn stop_asking(&self) {
        self.ex().asking.set(None);
    }

    /// Whether the exclusive mode is on and the device does not take this track (it was compared with
    /// what the device said, or the player said so when its turn came).
    pub(super) fn refused_by_device(&self, index: usize) -> bool {
        self.ex().wanted.get()
            && self
                .0
                .shared
                .lock()
                .expect("the Fila's lock")
                .queue
                .tracks
                .get(index)
                .is_some_and(|track| track.refusal.is_some() && track.problem.is_none() && !track.video)
    }

    /// Compares every track that has been read with what the device said it takes, with the rules the
    /// player itself uses when the track's turn comes ([`ex::judge`]), and marks the ones it refuses.
    /// Nothing is asked of the device: before it was opened in this session there is nothing to compare
    /// with, and a rate the device was never asked about is not judged. A mark the player put is never
    /// taken away here.
    pub(super) fn mark_refused(&self) {
        let ex = self.ex();
        if !ex.wanted.get() {
            return;
        }
        let (device, dop) = {
            let settings = ex.settings.borrow();
            (settings.device.clone(), settings.dop)
        };
        let Some(learned) = device.and_then(|device| {
            ex.accepts
                .lock()
                .expect("the lock of what devices took")
                .get(&device)
                .cloned()
        }) else {
            return;
        };
        let mut changed = false;
        for track in self
            .0
            .shared
            .lock()
            .expect("the Fila's lock")
            .queue
            .tracks
            .iter_mut()
        {
            let Some(file) = track
                .sound
                .filter(|_| track.read && !track.video && track.problem.is_none() && track.refusal.is_none())
            else {
                continue;
            };
            if !ex::judged_by(file, &learned.asked) {
                continue;
            }
            if let Err(refusal) = ex::judge(file, &learned.caps, dop, false) {
                track.refusal = Some(refusal_text(&refusal));
                changed = true;
            }
        }
        if changed {
            self.emit(Event::Queue);
        }
    }

    /// The Fila is another one (it was cleared) or the mode is off: what was answered is forgotten.
    pub(super) fn forget_answer(&self) {
        let ex = self.ex();
        ex.answer.set(None);
        ex.asking.set(None);
        ex.diverted.set(false);
    }

    /// What the person answered about the tracks the device does not take, for this Fila.
    pub fn refusal_answer(&self) -> Option<OnRefusal> {
        self.ex().answer.get()
    }

    /// The question about the tracks the device does not take, while it waits for the person.
    pub fn question(&self) -> Option<Question> {
        let ex = self.ex();
        let at = ex.asking.get()?;
        let device = self.exclusive_device()?;
        let accepts = self.accepted_by(&device)?;
        let shared = self.0.shared.lock().expect("the Fila's lock");
        let first = shared.queue.tracks.get(at)?;
        let count = shared
            .queue
            .tracks
            .iter()
            .filter(|track| track.refusal.is_some() && track.problem.is_none() && !track.video)
            .count();
        Some(Question {
            count,
            title: first.title.clone(),
            artist: first.artist.clone(),
            has: first
                .sound
                .as_ref()
                .map(crate::signal::describe_file)
                .unwrap_or_default(),
            accepts: crate::signal::describe_device(&accepts),
        })
    }

    /// A track the device does not take has its turn and the person was not asked yet: nothing plays,
    /// the device is given back, and the question waits.
    pub(super) fn ask_refused(&self, index: usize) {
        {
            let mut shared = self.0.shared.lock().expect("the Fila's lock");
            shared.pending.clear();
            shared.queue.current = Some(index);
            shared.built_video = false;
        }
        let _ = self.0.playbin.set_state(gstreamer::State::Null);
        self.give_back();
        self.ex().diverted.set(false);
        self.ex().asking.set(Some(index));
        self.emit(Event::Current(Some(index)));
        self.set_state(State::Stopped);
        self.emit(Event::Mode);
        self.emit(Event::NeedsAnswer);
    }

    /// The answer to the question about the tracks the device does not take: it holds for the Fila
    /// until it is cleared, and what waited goes on.
    pub fn answer_refused(&self, answer: OnRefusal) {
        let ex = self.ex();
        let Some(at) = ex.asking.take() else {
            return;
        };
        ex.answer.set(Some(answer));
        self.play_index(at);
        self.emit(Event::Queue);
    }

    /// "Pular estas": the Fila goes on to the next track the device takes after `index`, or ends.
    pub(super) fn skip_refused(&self, index: usize) {
        let next = {
            let shared = self.0.shared.lock().expect("the Fila's lock");
            (index + 1..shared.queue.tracks.len()).find(|&at| {
                let track = &shared.queue.tracks[at];
                track.problem.is_none() && (track.refusal.is_none() || track.video)
            })
        };
        match next {
            Some(at) => self.play_index(at),
            None => {
                self.end_of_queue();
                self.say(Notice::NothingLeft);
            }
        }
    }

    /// Where the device is built: the one place. It is given the name the person wrote. The default
    /// opens that name through ALSA; a test hands over a device of its own.
    pub fn set_output_factory(&self, factory: impl Fn(&str) -> Box<dyn ex::Output> + 'static) {
        *self.ex().factory.borrow_mut() = Rc::new(factory);
    }

    /// Where the devices to choose from come from: called when the settings page is shown, and once
    /// when the device of the exclusive mode is opened, to know its name to show. The program hands over the one that asks the sound library; a test hands over a list
    /// of its own.
    pub fn set_device_lister(&self, lister: impl Fn() -> Vec<ex::Listed> + 'static) {
        *self.ex().lister.borrow_mut() = Rc::new(lister);
    }

    /// The devices to choose from, as the lister gives them now.
    pub fn list_devices(&self) -> Vec<ex::Listed> {
        let ex = self.ex();
        ex.listed.set(ex.listed.get() + 1);
        let lister = ex.lister.borrow().clone();
        lister()
    }

    /// How many times the lister was asked since the program started.
    pub fn listings(&self) -> usize {
        self.ex().listed.get()
    }

    /// What `device` took when Onda opened it in this session, if it was opened.
    pub fn accepted_by(&self, device: &str) -> Option<ex::Capabilities> {
        self.ex()
            .accepts
            .lock()
            .expect("the lock of what devices took")
            .get(device)
            .map(|learned| learned.caps.clone())
    }

    /// How many times a device was built since the program started.
    pub fn outputs_built(&self) -> usize {
        self.ex().built.get()
    }

    /// The device of the exclusive mode, when the person named one.
    pub fn exclusive_device(&self) -> Option<String> {
        self.ex().settings.borrow().device.clone()
    }

    /// Whether the exclusive mode can be turned on: a device was named.
    pub fn exclusive_available(&self) -> bool {
        self.exclusive_device().is_some()
    }

    pub fn exclusive_wanted(&self) -> bool {
        self.ex().wanted.get()
    }

    /// Whether the volume warning was confirmed in this session for the device of the exclusive mode.
    pub fn exclusive_confirmed(&self) -> bool {
        self.exclusive_device()
            .is_some_and(|device| self.ex().confirmed.borrow().contains(&device))
    }

    /// Where the volume control of a device is found: called with the name of the device of the
    /// exclusive mode, once the person confirmed the volume warning for it, never before. The program
    /// hands over the one that reads the card's mixer; a test hands over a control of its own.
    pub fn set_volume_finder(&self, finder: impl Fn(&str) -> Option<Volume> + 'static) {
        *self.ex().finder.borrow_mut() = Rc::new(finder);
    }

    /// Runs `then` on the volume control of the exclusive mode's device, looking for it the first
    /// time. None before the warning was confirmed for the device, and where it has no control.
    fn with_control<T>(&self, then: impl FnOnce(&mut Volume) -> T) -> Option<T> {
        let ex = self.ex();
        if !ex.wanted.get() || !self.exclusive_confirmed() {
            return None;
        }
        let device = self.exclusive_device()?;
        let found = ex
            .control
            .borrow()
            .as_ref()
            .is_some_and(|(looked_for, _)| *looked_for == device);
        if !found {
            let finder = ex.finder.borrow().clone();
            *ex.control.borrow_mut() = Some((device.clone(), finder(&device)));
            ex.level.set(None);
        }
        let mut control = ex.control.borrow_mut();
        let (_, volume) = control.as_mut()?;
        volume.as_mut().map(then)
    }

    /// The control stopped answering (the device went away): it is not used again in this session of
    /// the mode, and the screen and the bus are told.
    fn control_lost(&self) {
        let ex = self.ex();
        if let Some((_, volume)) = ex.control.borrow_mut().as_mut() {
            *volume = None;
        }
        ex.level.set(None);
        self.emit(Event::DeviceVolume);
        self.emit(Event::Mode);
    }

    /// The device's own volume, from 0 to 1, when the slider of the bar is the device's: in the
    /// exclusive mode, on a device whose control was found. Reading it changes nothing.
    pub fn device_volume(&self) -> Option<f64> {
        if self.volume_applies() {
            return None;
        }
        match self.with_control(|volume| volume.level())? {
            Ok(level) => {
                self.ex().level.set(Some(level));
                Some(level)
            }
            Err(_) => {
                self.control_lost();
                None
            }
        }
    }

    /// Moves the device's volume to the control's step nearest `level` (0 to 1), when the slider is the
    /// device's; false when it is not.
    pub fn set_device_volume(&self, level: f64) -> bool {
        if self.volume_applies() {
            return false;
        }
        match self.with_control(|volume| volume.set_level(level)) {
            Some(Ok(level)) => {
                self.ex().level.set(Some(level));
                self.emit(Event::DeviceVolume);
                true
            }
            Some(Err(_)) => {
                self.control_lost();
                false
            }
            None => false,
        }
    }

    /// One step of the device's volume, up or down, for the system to ask. Refused unless Onda holds
    /// the device and it has a control; never more than one step.
    pub fn step_device_volume(&self, up: bool) -> Result<f64, StepRefused> {
        if !self.holds_device() {
            return Err(StepRefused::NotHolding);
        }
        match self.with_control(|volume| volume.step(up)) {
            None => Err(StepRefused::NoControl),
            Some(Ok(level)) => {
                self.ex().level.set(Some(level));
                self.emit(Event::DeviceVolume);
                Ok(level)
            }
            Some(Err(_)) => {
                self.control_lost();
                Err(StepRefused::NoControl)
            }
        }
    }

    /// Whether the device of the exclusive mode is Onda's now.
    pub fn holds_device(&self) -> bool {
        self.ex().run.borrow().is_some()
    }

    /// The name to show for the device Onda holds.
    pub fn held_device_label(&self) -> Option<String> {
        self.ex().run.borrow().as_ref().map(|run| run.label.clone())
    }

    /// Whether the device Onda holds has a volume control that can be moved.
    pub fn held_device_has_volume(&self) -> bool {
        self.holds_device() && self.with_control(|_| ()).is_some()
    }

    /// The level of the held device (0 to 1), when it has a control. Reading it changes nothing.
    pub fn held_device_level(&self) -> Option<f64> {
        if !self.holds_device() {
            return None;
        }
        match self.with_control(|volume| volume.level())? {
            Ok(level) => Some(level),
            Err(_) => {
                self.control_lost();
                None
            }
        }
    }

    /// Once a second, while the mode is on: the device's volume may have been moved from outside (a
    /// knob, another program), and the screen and the bus follow it.
    fn follow_device_volume(&self) {
        let ex = self.ex();
        if !ex.wanted.get() {
            return;
        }
        let known = ex.level.get();
        if let Some(now) = self.held_device_level().or_else(|| self.device_volume())
            && known.is_some_and(|known| (known - now).abs() > 1e-9)
        {
            ex.level.set(Some(now));
            self.emit(Event::DeviceVolume);
        }
    }

    /// Whether the volume warning is waiting for an answer.
    pub fn waiting_for_confirmation(&self) -> bool {
        self.ex().waiting.get().is_some()
    }

    pub fn exclusive_button(&self) -> Button {
        if !self.ex().wanted.get() {
            Button::Off
        } else if self.ex().run.borrow().is_some() {
            Button::On
        } else {
            Button::Asked
        }
    }

    /// The Sinal: what is true of the sound now.
    pub fn signal(&self) -> Signal {
        self.ex().signal.borrow().clone()
    }

    /// The last thing the exclusive mode said (a notice), for whoever looks later.
    pub fn last_notice(&self) -> Option<Notice> {
        self.ex().last_notice.borrow().clone()
    }

    /// Whether the program's volume does anything now: not while the exclusive mode is the person's
    /// choice for music (a video always plays in the shared mode).
    pub fn volume_applies(&self) -> bool {
        !(self.on_device_mode() || self.ex().wanted.get() && self.current_track().is_none())
    }

    /// Whether the current track is the device's to play: the mode is on, it is music, and it is not
    /// one the person sent to the shared mode.
    pub(super) fn on_device_mode(&self) -> bool {
        self.ex().wanted.get()
            && !self.ex().diverted.get()
            && self.current_track().is_some_and(|track| !track.video)
    }

    /// Whether the position of the current track can be moved.
    pub fn can_seek(&self) -> bool {
        self.state() != State::Stopped && self.duration().is_some()
    }

    fn say(&self, notice: Notice) {
        if let Some(why) = notice.detail() {
            eprintln!("koema-onda: the exclusive mode: {why}");
        }
        *self.ex().last_notice.borrow_mut() = Some(notice.clone());
        self.emit(Event::Notice(notice));
    }

    /// The button: turns the exclusive mode on or off. Turning it on while music plays stops that and
    /// starts the current track again from its beginning on the device (after the person confirmed
    /// the volume warning); turning it off while the device plays does the same in the shared mode.
    pub fn set_exclusive(&self, on: bool) {
        let ex = self.ex();
        if on == ex.wanted.get() || (on && !self.exclusive_available()) {
            return;
        }
        ex.wanted.set(on);
        // a place kept for going on belongs to the mode as it was
        ex.held_at.set(None);
        ex.start_at.set(None);
        if on {
            // what the device took earlier in this session is known: the Fila is compared with it now
            self.mark_refused();
            self.emit(Event::Mode);
            let current = self.current();
            let music = self.current_track().is_some_and(|track| !track.video);
            let unread = self.current_track().is_some_and(|track| !track.read);
            match (self.state(), current) {
                // what plays has not been read: it does not go on, it starts again once it has been
                (State::Playing, Some(at)) if unread => self.play_index(at),
                (State::Playing, Some(_)) if music => self.start_exclusive(Waiting::Current, true),
                (State::Paused, Some(_)) if music => {
                    // a paused track of the shared mode does not go on there: the next play starts it
                    // again from its beginning on the device
                    let _ = self.0.playbin.set_state(gstreamer::State::Null);
                    self.set_state(State::Stopped);
                }
                _ => {}
            }
        } else {
            // a track that waited for its file to be read starts now, in the shared mode, as what it is
            let was_reading = self.waiting_for_reading();
            let was_playing = was_reading
                || (self.state() == State::Playing && self.current_track().is_some_and(|t| !t.video));
            let was_paused = self.state() == State::Paused && self.current_track().is_some_and(|t| !t.video);
            // what was chosen while the mode was on holds from here: the next start uses it
            if let Some(chosen) = ex.pending.take() {
                *ex.settings.borrow_mut() = chosen;
            }
            ex.waiting.set(None);
            *ex.control.borrow_mut() = None;
            ex.level.set(None);
            self.forget_answer();
            self.give_back();
            for track in self
                .0
                .shared
                .lock()
                .expect("the Fila's lock")
                .queue
                .tracks
                .iter_mut()
            {
                track.refusal = None;
            }
            self.emit(Event::Queue);
            self.emit(Event::Mode);
            if was_playing {
                // the same track, from its beginning, in the shared mode
                if let Some(at) = self.current() {
                    self.play_index(at);
                }
            } else if was_paused {
                let _ = self.0.playbin.set_state(gstreamer::State::Null);
                self.set_state(State::Stopped);
            }
        }
    }

    /// The answer "continue" to the volume warning: from now on, in this session, the warning is not
    /// asked again for this device (another one is asked for on its own), and what waited for it starts.
    pub fn confirm_exclusive(&self) {
        let ex = self.ex();
        if let Some(device) = self.exclusive_device() {
            ex.confirmed.borrow_mut().insert(device);
        }
        if let Some(waiting) = ex.waiting.take() {
            let at = match waiting {
                Waiting::Index(at) => Some(at),
                Waiting::Current => self.current(),
            };
            if let Some(at) = at.filter(|_| ex.wanted.get()) {
                self.begin(at);
            }
        }
    }

    /// The answer "cancel": the button goes back to off and nothing starts.
    pub fn cancel_exclusive(&self) {
        self.ex().waiting.set(None);
        self.set_exclusive(false);
    }

    /// A track of music asked for while the mode is on: the warning first, if it was not given yet.
    /// `keep_shared` leaves what plays in the shared mode playing until the person answers.
    pub(super) fn start_exclusive(&self, what: Waiting, keep_shared: bool) {
        let ex = self.ex();
        if self.exclusive_confirmed() {
            let at = match what {
                Waiting::Index(at) => Some(at),
                Waiting::Current => self.current(),
            };
            if let Some(at) = at {
                self.begin(at);
            }
            return;
        }
        if !keep_shared {
            let _ = self.0.playbin.set_state(gstreamer::State::Null);
            self.0.shared.lock().expect("the Fila's lock").pending.clear();
            self.set_state(State::Stopped);
        }
        ex.waiting.set(Some(what));
        self.emit(Event::NeedsConfirmation);
    }

    /// The part of `play_index` for music while the mode is on. Always through the warning.
    pub(super) fn play_exclusive(&self, index: usize) {
        {
            let mut shared = self.0.shared.lock().expect("the Fila's lock");
            shared.pending.clear();
            shared.queue.current = Some(index);
        }
        self.emit(Event::Current(Some(index)));
        self.start_exclusive(Waiting::Index(index), false);
    }

    /// Starts the exclusive player at `index`: closes what was open, asks for the card, opens the device.
    fn begin(&self, index: usize) {
        let ex = self.ex();
        if !self.0.shared.lock().expect("the Fila's lock").queue.tracks[index].read {
            // the kind of this one is still a guess: it is read first
            return self.play_index(index);
        }
        if self.refused_by_device(index) {
            // what the person answered about the tracks the device does not take decides
            return self.play_index(index);
        }
        // nothing plays in the shared mode from here on
        let _ = self.0.playbin.set_state(gstreamer::State::Null);
        self.0.shared.lock().expect("the Fila's lock").pending.clear();
        // the card stays Onda's from one start to the next on the same device: let go of in between,
        // the sound server takes it back at once and may not let go again in time
        let kept = self.exclusive_device().and_then(|device| {
            let mut run = ex.run.borrow_mut();
            let run = run.as_mut().filter(|run| run.device == device)?;
            Some((run.reservation.take()?, run.owner.clone()))
        });
        self.give_back();
        let generation = ex.generation.get() + 1;
        ex.generation.set(generation);
        {
            let mut shared = self.0.shared.lock().expect("the Fila's lock");
            shared.queue.current = Some(index);
            // the shared pipeline is down: no picture is built in it, so a track read as music is not "wrong"
            shared.built_video = false;
        }
        self.emit(Event::Current(Some(index)));
        self.set_state(State::Playing);
        self.emit(Event::Mode);
        let Some(device) = self.exclusive_device() else {
            return;
        };
        if let Some((reservation, owner)) = kept {
            owner.set(generation);
            return self.open(index, device, Some(reservation), owner, generation);
        }
        let owner = Rc::new(Cell::new(generation));
        match ex::card_of(&device, ex::card_by_id) {
            None => self.open(index, device, None, owner, generation),
            Some(card) => {
                let bus = ex.bus.borrow().clone();
                let weak = Rc::downgrade(&self.0);
                let on_event = self.reservation_events(owner.clone());
                glib::MainContext::ref_thread_default().spawn_local(async move {
                    let outcome =
                        ex::reserve::reserve(bus.as_ref(), card, APPLICATION, PRIORITY, on_event).await;
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    let player = Player(inner);
                    if player.ex().generation.get() != generation {
                        // the person went on to something else while the server was asked: the
                        // reservation, if one was made, is given back by dropping it here
                        return;
                    }
                    match outcome {
                        ex::reserve::Outcome::Held(reservation) => {
                            // held from before the device opens, so that any ask in between is refused
                            reservation.set_playing(true);
                            player.open(index, device, Some(reservation), owner, generation);
                        }
                        ex::reserve::Outcome::NoBus => player.open(index, device, None, owner, generation),
                        ex::reserve::Outcome::Busy => player.cannot_play(Notice::Busy),
                        ex::reserve::Outcome::NoAnswer => player.cannot_play(Notice::NoAnswer),
                        ex::reserve::Outcome::Failed(why) => player.cannot_play(Notice::BusFailed(why)),
                    }
                });
            }
        }
    }

    /// What happens to a reservation without the program asking, while the start `owner` names is
    /// the current one.
    fn reservation_events(&self, owner: Rc<Cell<u64>>) -> impl Fn(ex::reserve::Event) + 'static {
        let weak = Rc::downgrade(&self.0);
        move |event| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let player = Player(inner);
            if player.ex().generation.get() != owner.get() {
                return;
            }
            // told first, before the name is let go of: the device is closed here, in the callback
            let mut run = player.ex().run.borrow_mut().take();
            let reservation = run.as_mut().and_then(|run| run.reservation.take());
            drop(run);
            // the reservation is dropped after its own callback has returned
            if let Some(reservation) = reservation {
                glib::MainContext::ref_thread_default().spawn_local(async move { drop(reservation) });
            }
            *player.ex().signal.borrow_mut() = Signal::Off;
            player.stopped_by_the_device(match event {
                ex::reserve::Event::Released => Notice::Released,
                ex::reserve::Event::Lost => Notice::Taken,
            });
        }
    }

    /// What the exclusive player is handed from the track `index` of the Fila: the files, and the
    /// index in the Fila of each.
    fn exclusive_run_from(&self, index: usize) -> (Vec<PathBuf>, Vec<usize>) {
        let ex = self.ex();
        let shared = self.0.shared.lock().expect("the Fila's lock");
        // from this track on, in the play order (the Fila's, or the drawn one), going round or
        // repeating the track when that is what the person chose, up to the next video (which
        // plays in the shared mode) or the end
        let map = shared.queue.run_from(index, |track| {
            // only what has been read as music: the Fila goes on from the first one not read yet
            if track.video || !track.read {
                return Take::Stop;
            }
            if track.problem.is_some() {
                return Take::Skip;
            }
            if track.refusal.is_some() {
                return match ex.answer.get() {
                    // skipped, and marked all the same
                    Some(OnRefusal::Skip) => Take::Skip,
                    // its turn is when the question is asked, or when it plays in the shared mode
                    _ => Take::Stop,
                };
            }
            Take::Yes
        });
        let paths: Vec<PathBuf> = map
            .iter()
            .map(|&at| shared.queue.tracks[at].path.clone())
            .collect();
        (paths, map)
    }

    /// The only place that starts the exclusive player, and only after the volume warning was confirmed
    /// for `device`, the one the card was asked for (and still the one of the settings).
    fn open(
        &self,
        index: usize,
        device: String,
        reservation: Option<ex::reserve::Reservation>,
        owner: Rc<Cell<u64>>,
        generation: u64,
    ) {
        let ex = self.ex();
        if !ex.confirmed.borrow().contains(&device)
            || self.exclusive_device().as_ref() != Some(&device)
            || ex.generation.get() != generation
            || !ex.wanted.get()
        {
            drop(reservation);
            return;
        }
        let (paths, map) = self.exclusive_run_from(index);
        if paths.is_empty() {
            drop(reservation);
            self.end_of_queue();
            return;
        }
        let output = Box::new(Learning {
            inner: (ex.factory.borrow().clone())(&device),
            device: device.clone(),
            into: ex.accepts.clone(),
        });
        ex.built.set(ex.built.get() + 1);
        let options = ex::Options {
            dop: ex.settings.borrow().dop,
        };
        let wake = ex.wake.try_clone().expect("the socket is cloned");
        // going on after the device was given back: the track starts where it was, by the start itself
        let from = ex
            .start_at
            .take()
            .filter(|(at, _)| *at == index)
            .map(|(_, ns)| (0, ns));
        // unless the person said to skip them, the player ends at a track the device refuses that was not
        // known beforehand, so that nothing after it is written before the question is answered
        let stop_at_refusal = ex.answer.get() != Some(OnRefusal::Skip);
        let player = ex::Player::start_guarded(output, paths, options, from, stop_at_refusal, move || {
            let _ = (&wake).write(&[1]);
        });
        // the name the settings page shows, asked of the same lister (it reads the cards' names only)
        let label = (ex.lister.borrow().clone())()
            .into_iter()
            .find(|listed| listed.name == device)
            .map_or_else(|| device.clone(), |listed| listed.label);
        *ex.run.borrow_mut() = Some(Run {
            player: Some(player),
            reservation,
            owner,
            device,
            map,
            started: false,
            label,
        });
        *ex.signal.borrow_mut() = Signal::Off;
        self.emit(Event::Mode);
    }

    /// The device could not be had: nothing plays, the button stays on, and the program says why.
    fn cannot_play(&self, notice: Notice) {
        self.set_state(State::Stopped);
        self.emit(Event::Mode);
        self.say(notice);
    }

    /// The device is gone from the program (taken, lost, dead): the music pauses and says so, and
    /// nothing starts again by itself.
    fn stopped_by_the_device(&self, notice: Notice) {
        self.set_state(State::Paused);
        self.emit(Event::Mode);
        self.say(notice);
    }

    /// Closes the device, then lets go of the card (in this order); the exclusive player is no more.
    /// Also cancels a request for the card that has not been answered.
    pub(super) fn give_back(&self) {
        let ex = self.ex();
        ex.generation.set(ex.generation.get() + 1);
        let run = ex.run.borrow_mut().take();
        let was_open = run.is_some();
        drop(run);
        if was_open || *ex.signal.borrow() != Signal::Off {
            *ex.signal.borrow_mut() = Signal::Off;
            self.emit(Event::Mode);
        }
    }

    /// Whether the device is Onda's now.
    pub(super) fn device_is_open(&self) -> bool {
        self.ex().run.borrow().is_some()
    }

    /// Pauses the device; if it is not Onda's yet (the card is being asked for), the request is dropped
    /// and going on asks again.
    pub(super) fn exclusive_pause(&self) {
        let paused = self
            .ex()
            .run
            .borrow()
            .as_ref()
            .and_then(|run| run.player.as_ref())
            .map(|player| player.pause())
            .is_some();
        if !paused {
            self.give_back();
            return;
        }
        // the device goes back to the system at once, so that its other sounds play while the music
        // waits; going on asks for it again and the track goes on where it was
        let at = self.exclusive_position();
        self.give_back();
        self.ex().held_at.set(at);
    }

    /// Goes on after a pause: on the device if it is still Onda's, else from where the track was (the
    /// card is asked for again, the device opened, and the track starts at that place).
    pub(super) fn exclusive_resume(&self) {
        let resumed = {
            let run = self.ex().run.borrow();
            match run.as_ref().and_then(|run| run.player.as_ref()) {
                Some(player) => {
                    player.resume();
                    true
                }
                None => false,
            }
        };
        if resumed {
            self.set_state(State::Playing);
        } else if let Some(at) = self.current() {
            let from = self.ex().held_at.take();
            self.play_index_from(at, from);
        }
    }

    /// Moves to `nanoseconds` in the current track of the exclusive mode: on the device if it is
    /// Onda's (it keeps playing or stays paused, as it was), else the place the track goes on from.
    pub(super) fn exclusive_seek(&self, nanoseconds: u64) {
        let moved = {
            let run = self.ex().run.borrow();
            match run.as_ref().and_then(|run| run.player.as_ref()) {
                Some(player) => {
                    player.seek_time(player.position().index, nanoseconds);
                    true
                }
                None if self.ex().held_at.get().is_some() => {
                    self.ex().held_at.set(Some(nanoseconds));
                    true
                }
                None => false,
            }
        };
        if moved {
            self.emit(Event::Seeked(nanoseconds));
        }
    }

    /// Something else was asked for: the place a paused track would have gone on from is forgotten.
    pub(super) fn forget_held_position(&self) {
        self.ex().held_at.set(None);
        self.ex().start_at.set(None);
    }

    /// The place the track starts from when the device opens for it (see `play_index_from`).
    pub(super) fn set_start_place(&self, index: usize, place: Option<u64>) {
        self.ex().start_at.set(place.map(|ns| (index, ns)));
    }

    /// Where the track is while the device is not Onda's, paused: where it goes on from.
    pub(super) fn held_position(&self) -> Option<u64> {
        self.ex().held_at.get()
    }

    /// The clock: the device's volume moved from outside is followed. The program calls this once
    /// a second with the time now; a test calls it with the time it wants.
    pub fn tick(&self, _now: Instant) {
        self.follow_device_volume();
    }

    /// Where the current track is on the device, in nanoseconds.
    pub(super) fn exclusive_position(&self) -> Option<u64> {
        let run = self.ex().run.borrow();
        let player = run.as_ref()?.player.as_ref()?;
        let position = player.position();
        Some(match position.rate {
            0 => 0,
            rate => (u128::from(position.frames) * 1_000_000_000 / u128::from(rate)) as u64,
        })
    }

    /// Reads what the exclusive player has said, on the main thread.
    pub(super) fn exclusive_events(&self) {
        loop {
            let next = {
                let run = self.ex().run.borrow();
                let Some(player) = run.as_ref().and_then(|run| run.player.as_ref()) else {
                    return;
                };
                player.events().try_recv()
            };
            match next {
                Ok(event) => self.on_exclusive_event(event),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // the thread ended and said nothing: it died
                    self.give_back();
                    self.stopped_by_the_device(Notice::Stopped);
                    return;
                }
            }
        }
    }

    fn on_exclusive_event(&self, event: ex::Event) {
        let at = |index: usize| {
            self.ex()
                .run
                .borrow()
                .as_ref()
                .and_then(|run| run.map.get(index).copied())
        };
        match event {
            ex::Event::TrackStarted {
                index,
                file,
                agreement,
                guarantee,
                ..
            } => {
                let Some(at) = at(index) else { return };
                if let Some(run) = self.ex().run.borrow_mut().as_mut() {
                    run.started = true;
                }
                let changed = {
                    let mut shared = self.0.shared.lock().expect("the Fila's lock");
                    shared.queue.current.replace(at) != Some(at)
                };
                if changed {
                    self.emit(Event::Current(Some(at)));
                }
                *self.ex().signal.borrow_mut() = Signal::started(file, &agreement, guarantee);
                // the device has said what it takes: what is left of the Fila is compared with it
                self.mark_refused();
                self.emit(Event::Mode);
            }
            ex::Event::Refused { index, refusal } => {
                let Some(at) = at(index) else { return };
                let reason = refusal_text(&refusal);
                let title = {
                    let mut shared = self.0.shared.lock().expect("the Fila's lock");
                    shared.queue.tracks[at].refusal = Some(reason.clone());
                    shared.queue.tracks[at].title.clone()
                };
                self.emit(Event::Queue);
                self.mark_refused();
                match self.ex().answer.get() {
                    Some(OnRefusal::Skip) => self.say(Notice::Refused {
                        index: at,
                        title,
                        reason,
                    }),
                    // the player stopped here: the person's answer (or the question) comes first
                    _ => {
                        self.give_back();
                        self.play_index(at);
                    }
                }
            }
            ex::Event::TrackFailed { index, error } => {
                let Some(at) = at(index) else { return };
                self.0.shared.lock().expect("the Fila's lock").queue.tracks[at].problem = Some(error.clone());
                self.emit(Event::Queue);
                self.emit(Event::Failed(at, error));
            }
            ex::Event::Underrun { .. } => {
                if let Signal::On { broken, .. } = &mut *self.ex().signal.borrow_mut() {
                    *broken = true;
                }
                self.emit(Event::Mode);
            }
            ex::Event::Paused | ex::Event::Resumed | ex::Event::TrackFinished { .. } => {}
            ex::Event::Ended(ex::EndReason::Stopped) => {}
            ex::Event::Ended(ex::EndReason::QueueDone) => self.exclusive_queue_done(),
            ex::Event::Ended(ex::EndReason::DeviceLost { error, .. }) => {
                let started = self.ex().run.borrow().as_ref().is_some_and(|run| run.started);
                self.give_back();
                self.stopped_by_the_device(if started {
                    Notice::DeviceLost(error.message)
                } else {
                    Notice::CannotOpen(error.message)
                });
            }
        }
    }

    /// The tracks the exclusive player was given are over: the device is given back, and what
    /// follows in the Fila (a video, or music added meanwhile) plays, or the Fila ends.
    fn exclusive_queue_done(&self) {
        let last = self
            .ex()
            .run
            .borrow()
            .as_ref()
            .and_then(|run| run.map.last().copied());
        self.give_back();
        let next = {
            let shared = self.0.shared.lock().expect("the Fila's lock");
            last.and_then(|last| shared.queue.after_end(last))
        };
        match next {
            Some(at) => self.play_index(at),
            None => self.end_of_queue(),
        }
    }
}

impl Inner {
    /// The player of the program goes away: the device is closed, then the card is let go of.
    pub(super) fn shut_exclusive(&self) {
        drop(self.exclusive.run.borrow_mut().take());
    }
}
